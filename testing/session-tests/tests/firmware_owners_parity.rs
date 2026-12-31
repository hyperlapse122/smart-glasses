use even_protocol::{
    g2::ota,
    r1::{dfu, frame},
};
use even_sdk::DeviceRole::{G2Left, G2Right, R1};
use even_sdk::firmware::cache::OfficialRelease;
use even_sdk::firmware::request::{FirmwareFiles, FirmwareRequest, FirmwareRequestError};
use even_sdk::gomore::{go_more_frame_from_wire, go_more_observed_health};
use even_sdk::r1_dfu::{
    R1DfuEntry, R1DfuEntryEffectKind, R1DfuEntryOutcome, R1DfuEntryPhase, R1DfuPhase,
    R1FirmwareTransfer,
};
use even_sdk::{CompanionSession, DeviceRole, EffectKind, LinkPhase, SdkError, TransportEffect};
use std::future::Future;
use std::path::PathBuf;
use std::task::{Context, Poll, Waker};

const LEFT_ID: &str = "parity-left";
const RIGHT_ID: &str = "parity-right";
const AT: i64 = 2500;
const RELEASE_FAILURE: &str =
    "session_release_failed: Could not release the session g2_r+g2_l link: link busy";
const RING_NOTIFY: &str = "bae80013-4f05-4503-8e65-3af1f7329d1f";
const OTA_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e0002";

fn pinned_files(role: DeviceRole, release: OfficialRelease) -> FirmwareFiles {
    FirmwareRequest::new(
        std::env::var("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE to a local cache"),
        role,
        release.spec().version.into(),
    )
    .unwrap()
    .read_offline()
    .unwrap()
}

fn g2_session() -> CompanionSession {
    let session = CompanionSession::new();
    session.start_scan().unwrap();
    for (role, id, name) in [
        (G2Left, LEFT_ID, "S20_123_L"),
        (G2Right, RIGHT_ID, "S20_123_R"),
    ] {
        session
            .report_discovered(role, id.into(), name.into(), -60)
            .unwrap();
    }
    session.stop_scan().unwrap();
    session.drain_effects();
    session.tick(0).unwrap();
    session
}

fn take_effect(session: &CompanionSession, kind: EffectKind, role: DeviceRole) -> TransportEffect {
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1, "{effects:?}");
    let effect = effects.into_iter().next().unwrap();
    assert_eq!(effect.kind, kind);
    assert_eq!(effect.role, Some(role));
    effect
}

fn open_session_link(session: &CompanionSession, role: DeviceRole, id: &str, mtu: u16) -> u64 {
    session.connect(role, id.into()).unwrap();
    let connect = take_effect(session, EffectKind::Connect, role);
    assert!(!connect.firmware_profile);
    session
        .report_connected(role, connect.generation, mtu)
        .unwrap();
    connect.generation
}

fn ready_left(session: &CompanionSession) -> u64 {
    let generation = open_session_link(session, G2Left, LEFT_ID, 247);
    for _ in 0..2 {
        take_effect(session, EffectKind::Subscribe, G2Left);
        session.report_subscribed(G2Left, generation, None).unwrap();
    }
    assert_eq!(
        session
            .snapshot()
            .links
            .iter()
            .find(|link| link.role == G2Left)
            .unwrap()
            .phase,
        LinkPhase::Ready
    );
    assert!(session.drain_effects().is_empty());
    generation
}

fn install(
    session: &CompanionSession,
    files: &FirmwareFiles,
    role: DeviceRole,
    id: &str,
) -> Result<(), SdkError> {
    session.start_g2_firmware_install(role, id.into(), files.version.clone(), files.bundle.clone())
}

fn action(session: &CompanionSession, name: &str) {
    session.perform_action(name.into(), "{}".into()).unwrap();
}

fn reset(session: &CompanionSession) {
    action(session, "action.glassapps.clear-ota-state");
    assert_idle(session);
}

fn assert_idle(session: &CompanionSession) {
    let state = session.snapshot();
    assert!(state.g2_ota_phase.is_none());
    assert!(state.g2_ota_error.is_none());
    assert!(state.g2_installation.is_none());
    assert_eq!(
        (
            state.g2_ota_component,
            state.g2_ota_component_count,
            state.g2_ota_offset
        ),
        (0, 0, 0)
    );
}

fn assert_phase(session: &CompanionSession, phase: &str) {
    assert_eq!(session.snapshot().g2_ota_phase.as_deref(), Some(phase));
}

fn open_firmware_link(session: &CompanionSession, role: DeviceRole, id: &str) -> u64 {
    let connect = take_effect(session, EffectKind::Connect, role);
    assert!(connect.firmware_profile);
    assert_eq!(connect.device_id, id);
    let generation = connect.generation;
    session.report_connected(role, generation, 247).unwrap();
    session
        .report_g2_ota_capability(role, generation, true, true)
        .unwrap();
    for characteristic in [OTA_NOTIFY, "00002760-08c2-11e1-9073-0e8ac72e5402"] {
        let subscribe = take_effect(session, EffectKind::Subscribe, role);
        assert_eq!(subscribe.characteristic, characteristic);
        assert_eq!(subscribe.generation, generation);
        session.report_subscribed(role, generation, None).unwrap();
    }
    session.tick(AT).unwrap();
    generation
}

fn ota_write(session: &CompanionSession, generation: u64) -> TransportEffect {
    ota_write_to(session, G2Left, generation)
}

fn ota_write_to(session: &CompanionSession, role: DeviceRole, generation: u64) -> TransportEffect {
    let write = take_effect(session, EffectKind::Write, role);
    assert_eq!(write.generation, generation);
    assert_eq!(write.data[6], ota::OTA_SID_CONTROL);
    write
}

fn accept(session: &CompanionSession, write: &TransportEffect) {
    session
        .report_effect_result(write.effect_id, write.generation, None)
        .unwrap();
    ack(session, write);
}

fn ack(session: &CompanionSession, write: &TransportEffect) {
    let opcode = write.data[8];
    let sid = if opcode == ota::OP_BLOCK {
        ota::OTA_SID_BLOCK
    } else {
        ota::OTA_SID_CONTROL
    };
    session
        .receive_notification(
            write.role.unwrap(),
            write.generation,
            OTA_NOTIFY.into(),
            ota::ota_ack_frame(write.data[2], sid, opcode, 0, 0),
            AT,
        )
        .unwrap();
}

fn await_block(session: &CompanionSession, generation: u64) -> TransportEffect {
    for opcode in [ota::OP_BEGIN, ota::OP_FILE_CHECK] {
        let write = ota_write(session, generation);
        assert_eq!(write.data[8], opcode);
        accept(session, &write);
    }
    let block = ota_write(session, generation);
    assert_eq!(block.data[8], ota::OP_BLOCK);
    session
        .report_effect_result(block.effect_id, generation, None)
        .unwrap();
    assert_phase(session, "Block");
    assert!(session.drain_effects().is_empty());
    block
}

#[test]
#[ignore = "requires a local pinned G2 bundle in EVEN_FIRMWARE_CACHE"]
fn g2_releases_both_lenses_and_refuses_duplicate_start_until_release_completes() {
    let files = pinned_files(G2Left, OfficialRelease::G2);
    let session = g2_session();
    let left = ready_left(&session);
    let right = open_session_link(&session, G2Right, RIGHT_ID, 247);
    take_effect(&session, EffectKind::Subscribe, G2Right);

    install(&session, &files, G2Left, "").unwrap();
    let [release_right, release_left]: [TransportEffect; 2] =
        session.drain_effects().try_into().unwrap();
    for (effect, role, generation) in [
        (&release_right, G2Right, right),
        (&release_left, G2Left, left),
    ] {
        assert_eq!(effect.kind, EffectKind::Disconnect);
        assert!(effect.firmware_profile);
        assert_eq!(effect.role, Some(role));
        assert_eq!(effect.generation, generation);
    }
    assert!(matches!(
        install(&session, &files, G2Right, RIGHT_ID),
        Err(SdkError::InvalidState { detail }) if detail == "g2_ota_busy: A G2 OTA transfer is already running"
    ));
    for _ in 0..2 {
        session
            .report_g2_firmware_release(release_left.effect_id, None)
            .unwrap();
        assert!(session.drain_effects().is_empty());
    }
    session
        .report_g2_firmware_release(release_right.effect_id, None)
        .unwrap();
    let generation = open_firmware_link(&session, G2Left, LEFT_ID);
    assert!(generation > left);
    await_block(&session, generation);
    assert!(matches!(
        install(&session, &files, G2Left, LEFT_ID),
        Err(SdkError::InvalidState { detail }) if detail == "g2_ota_busy: A G2 OTA transfer is already running"
    ));
    assert!(session.drain_effects().is_empty());
}

#[test]
#[ignore = "requires a local pinned G2 bundle in EVEN_FIRMWARE_CACHE"]
fn g2_skips_connection_after_cancel_shutdown_or_failed_release() {
    let files = pinned_files(G2Left, OfficialRelease::G2);
    for stop in ["cancel", "shutdown", "failure"] {
        let session = g2_session();
        ready_left(&session);
        install(&session, &files, G2Left, "").unwrap();
        let release = take_effect(&session, EffectKind::Disconnect, G2Left);
        assert!(release.firmware_profile);
        match stop {
            "cancel" => action(&session, "action.firmware.cancel"),
            "shutdown" => session.shutdown(),
            _ => {
                session
                    .report_g2_firmware_release(release.effect_id, Some("link busy".into()))
                    .unwrap();
                assert_eq!(
                    session.snapshot().g2_ota_error.as_deref(),
                    Some(RELEASE_FAILURE)
                );
                assert_eq!(session.snapshot().error.as_deref(), Some(RELEASE_FAILURE));
                let last = session.session_log().pop().unwrap();
                assert_eq!(
                    (last.label.as_str(), last.role, last.summary.as_str()),
                    ("G2_OTA_REJECTED", G2Left, RELEASE_FAILURE)
                );
            }
        }
        assert_phase(
            &session,
            if stop == "failure" {
                "Failed"
            } else {
                "Cancelled"
            },
        );
        let late = session.report_g2_firmware_release(release.effect_id, None);
        if stop == "shutdown" {
            assert!(matches!(late, Err(SdkError::Closed)));
            assert!(matches!(
                install(&session, &files, G2Left, LEFT_ID),
                Err(SdkError::Closed)
            ));
        } else {
            late.unwrap();
        }
        assert!(session.drain_effects().is_empty(), "{stop}");
        if stop == "failure" {
            reset(&session);
            session
                .report_g2_firmware_release(release.effect_id, None)
                .unwrap();
            assert_idle(&session);
            assert!(session.drain_effects().is_empty());
        }
    }
}

#[test]
#[ignore = "requires a local pinned G2 bundle in EVEN_FIRMWARE_CACHE"]
fn session_role_release_does_not_end_g2_ota_but_cancel_and_reset_do() {
    let files = pinned_files(G2Left, OfficialRelease::G2);
    for stop in ["action.firmware.cancel", "action.glassapps.clear-ota-state"] {
        let session = g2_session();
        install(&session, &files, G2Left, "").unwrap();
        let generation = open_firmware_link(&session, G2Left, LEFT_ID);
        let block = await_block(&session, generation);

        session.disconnect(G2Right).unwrap();
        session.disconnect(G2Left).unwrap();
        assert_phase(&session, "Block");
        assert!(session.drain_effects().is_empty());
        action(&session, stop);
        let disconnect = take_effect(&session, EffectKind::Disconnect, G2Left);
        assert_eq!(disconnect.generation, generation);
        // A late response, even after the former deadline elapses, cannot
        // revive the transfer or enqueue a new write.
        ack(&session, &block);
        session.tick(AT + 20_000).unwrap();
        assert!(session.drain_effects().is_empty());
        if stop == "action.firmware.cancel" {
            assert_phase(&session, "Cancelled");
        } else {
            assert_idle(&session);
        }
    }
}

#[test]
#[ignore = "requires a local pinned G2 bundle in EVEN_FIRMWARE_CACHE"]
fn g2_reset_returns_before_transport_completion_and_preserves_the_next_install() {
    let files = pinned_files(G2Left, OfficialRelease::G2);
    let session = g2_session();
    ready_left(&session);
    install(&session, &files, G2Left, "").unwrap();
    let old_release = take_effect(&session, EffectKind::Disconnect, G2Left);
    reset(&session);

    // Keep the old release unresolved until the successor has entered OTA.
    install(&session, &files, G2Left, LEFT_ID).unwrap();
    let generation = open_firmware_link(&session, G2Left, LEFT_ID);
    assert!(generation > old_release.generation);
    let block = await_block(&session, generation);
    session
        .report_g2_firmware_release(old_release.effect_id, Some("obsolete release".into()))
        .unwrap();
    session
        .report_disconnected(G2Left, old_release.generation, None)
        .unwrap();
    assert_phase(&session, "Block");
    assert!(session.drain_effects().is_empty());
    ack(&session, &block);

    // Acknowledge the real pinned bundle's remaining transfer operations.
    // The bound also catches an accidental replay loop.
    for _ in 0..files.bundle.len().div_ceil(ota::OTA_BLOCK_BYTES) + 30 {
        if session.snapshot().g2_ota_phase.as_deref() == Some("Complete") {
            break;
        }
        accept(&session, &ota_write(&session, generation));
    }
    assert_phase(&session, "Complete");
    assert_eq!(session.snapshot().g2_ota_component, 6);
    take_effect(&session, EffectKind::Disconnect, G2Left);
    session
        .report_g2_firmware_release(old_release.effect_id, None)
        .unwrap();
    assert_phase(&session, "Complete");
    assert!(session.drain_effects().is_empty());
}

#[test]
#[ignore = "requires a local pinned G2 bundle in EVEN_FIRMWARE_CACHE"]
fn g2_rejects_missing_and_unknown_targets_without_releasing_the_session_link() {
    let files = pinned_files(G2Left, OfficialRelease::G2);
    let session = CompanionSession::new();
    assert!(matches!(
        install(&session, &files, G2Left, ""),
        Err(SdkError::InvalidInput { detail }) if detail.starts_with("device_not_found:")
    ));
    assert!(session.drain_effects().is_empty());

    let session = g2_session();
    let generation = ready_left(&session);
    assert!(matches!(
        install(&session, &files, G2Left, "AA:BB:CC:DD:EE:FF"),
        Err(SdkError::InvalidInput { detail })
            if detail.starts_with("device_not_found:") && detail.contains("AA:BB:CC:DD:EE:FF")
    ));
    assert!(session.drain_effects().is_empty());
    let snapshot = session.snapshot();
    assert_eq!(snapshot.g2_ota_phase.as_deref(), Some("Failed"));
    let error = snapshot.g2_ota_error.as_ref().unwrap();
    assert!(error.starts_with("device_not_found: "));
    assert_eq!(snapshot.error.as_ref(), Some(error));
    let last = session.session_log().pop().unwrap();
    assert_eq!(
        (last.label.as_str(), &last.summary),
        ("G2_OTA_REJECTED", error)
    );
    reset(&session);
    let left = snapshot
        .links
        .iter()
        .find(|link| link.role == G2Left)
        .unwrap();
    assert_eq!(
        (left.phase, left.generation),
        (LinkPhase::Ready, generation)
    );
}

#[test]
fn r1_entry_waits_for_session_release_and_ignores_late_success_after_cancel_or_failure() {
    for stop in ["success", "cancel", "failure"] {
        let session = CompanionSession::new();
        let generation = open_session_link(&session, R1, "parity-ring", 23);
        take_effect(&session, EffectKind::Subscribe, R1);
        let entry = R1DfuEntry::new("parity-ring".into(), 0).unwrap();
        let release = entry.effect(0).unwrap().unwrap();
        assert_eq!(release.kind, R1DfuEntryEffectKind::DisconnectSession);
        session.disconnect(R1).unwrap();
        let disconnect = take_effect(&session, EffectKind::Disconnect, R1);
        assert_eq!(disconnect.device_id, release.peer);
        assert_eq!(disconnect.generation, generation);
        assert_eq!(entry.effect(1).unwrap().unwrap().ticket, release.ticket);
        if stop == "cancel" {
            entry.cancel().unwrap();
        }
        let (outcome, error) = if stop == "failure" {
            (R1DfuEntryOutcome::Failed, Some("link busy".into()))
        } else {
            (R1DfuEntryOutcome::Succeeded, None)
        };
        assert_eq!(
            entry
                .complete(release.ticket, release.generation, outcome, None, error, 1)
                .unwrap(),
            stop != "cancel"
        );
        if stop == "success" {
            assert_eq!(
                entry.effect(1).unwrap().unwrap().kind,
                R1DfuEntryEffectKind::ConnectButtonless
            );
        } else {
            let progress = entry.progress().unwrap();
            if stop == "failure" {
                assert_eq!(progress.phase, R1DfuEntryPhase::Failed);
                assert_eq!(progress.error.as_deref(), Some("link busy"));
            } else {
                assert_eq!(progress.phase, R1DfuEntryPhase::Cancelled);
            }
            assert!(
                !entry
                    .complete(
                        release.ticket,
                        release.generation,
                        R1DfuEntryOutcome::Succeeded,
                        None,
                        None,
                        2
                    )
                    .unwrap()
            );
            assert!(entry.effect(2).unwrap().is_none());
        }
    }
}

#[test]
#[ignore = "requires local pinned G2 and R1 files in EVEN_FIRMWARE_CACHE"]
fn g2_reset_and_r1_dfu_cancel_are_independent() {
    let g2 = pinned_files(G2Left, OfficialRelease::G2);
    let r1 = pinned_files(R1, OfficialRelease::R1);
    let transfer = R1FirmwareTransfer::new(r1.version, r1.init_packet, r1.application).unwrap();
    let session = g2_session();
    install(&session, &g2, G2Left, "").unwrap();
    let generation = open_firmware_link(&session, G2Left, LEFT_ID);
    await_block(&session, generation);

    let now = AT as u64;
    let config = transfer.next_write(now).unwrap().unwrap();
    assert_eq!(config.data[0], dfu::OP_SET_PRN);
    assert!(transfer.write_completed(config.ticket, None, now).unwrap());
    assert!(
        transfer
            .notification(vec![dfu::RESPONSE_CODE, dfu::OP_SET_PRN, 1], now)
            .unwrap()
    );
    let select = transfer.next_write(now).unwrap().unwrap();
    assert_eq!(select.data, [dfu::OP_SELECT, dfu::OBJECT_TYPE_COMMAND]);
    assert!(transfer.write_completed(select.ticket, None, now).unwrap());
    assert_eq!(transfer.progress().unwrap().phase, R1DfuPhase::Select);
    assert_phase(&session, "Block");

    let normal_ring = open_session_link(&session, R1, "parity-ring", 23);
    take_effect(&session, EffectKind::Subscribe, R1);
    session.disconnect(R1).unwrap();
    assert_eq!(
        take_effect(&session, EffectKind::Disconnect, R1).generation,
        normal_ring
    );
    assert_eq!(transfer.progress().unwrap().phase, R1DfuPhase::Select);
    reset(&session);
    assert_eq!(transfer.progress().unwrap().phase, R1DfuPhase::Select);
    take_effect(&session, EffectKind::Disconnect, G2Left);

    transfer.cancel().unwrap();
    assert_eq!(transfer.progress().unwrap().phase, R1DfuPhase::Cancelled);
    let mut late_select = vec![dfu::RESPONSE_CODE, dfu::OP_SELECT, 1];
    late_select.extend(256u32.to_le_bytes());
    late_select.extend([0; 8]);
    assert!(!transfer.notification(late_select, now + 1).unwrap());
    assert!(transfer.next_write(now + 20_000).unwrap().is_none());
    assert_idle(&session);
}

/// CRC-32 (IEEE) of everything received so far. The image is too long to hash
/// again at every receipt.
fn continued_crc32(previous: u32, data: &[u8]) -> u32 {
    !data.iter().fold(!previous, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

/// Answers the bootloader's side of every step until the whole image arrived.
fn complete_ring_transfer(transfer: &R1FirmwareTransfer, now: u64) -> Vec<u8> {
    let mut received = [Vec::new(), Vec::new()];
    let mut checksums = [dfu::dfu_crc32(&[], None); 2];
    let (mut kind, mut receipts, mut since_receipt) = (0, 0, 0);
    let checksum = |data: &[u8], crc: u32| {
        let mut payload = (data.len() as u32).to_le_bytes().to_vec();
        payload.extend(crc.to_le_bytes());
        payload
    };
    let answer = |op: u8, payload: &[u8], at: u64| {
        let reply = dfu::encode_response(op, 1, payload);
        assert!(transfer.notification(reply, at).unwrap());
    };
    let mut at = now;
    loop {
        let progress = transfer.progress().unwrap();
        if progress.phase == R1DfuPhase::Complete {
            assert_eq!(progress.offset, progress.total);
            return received[1].clone();
        }
        assert_eq!(progress.error, None);
        at = at.max(progress.ready_at_ms);
        let write = transfer
            .next_write(at)
            .unwrap()
            .expect("the ring answered every step");
        assert!(transfer.write_completed(write.ticket, None, at).unwrap());
        if write.characteristic == dfu::DFU_PACKET_UUID {
            received[kind].extend(&write.data);
            checksums[kind] = continued_crc32(checksums[kind], &write.data);
            since_receipt += 1;
            if since_receipt == receipts {
                since_receipt = 0;
                answer(
                    dfu::OP_CALC_CRC,
                    &checksum(&received[kind], checksums[kind]),
                    at,
                );
            }
            continue;
        }
        let op = write.data[0];
        let payload = match op {
            dfu::OP_SET_PRN => {
                receipts = write.data[1];
                Vec::new()
            }
            dfu::OP_SELECT => {
                kind = usize::from(write.data[1] == 2);
                let mut payload = 4096u32.to_le_bytes().to_vec();
                payload.extend(checksum(&received[kind], checksums[kind]));
                payload
            }
            dfu::OP_CREATE => {
                since_receipt = 0;
                Vec::new()
            }
            dfu::OP_CALC_CRC => checksum(&received[kind], checksums[kind]),
            _ => Vec::new(),
        };
        answer(op, &payload, at);
    }
}

#[test]
#[ignore = "requires local pinned G2 and R1 files in EVEN_FIRMWARE_CACHE"]
fn ring_health_and_both_firmware_transfers_finish_side_by_side() {
    let g2 = pinned_files(G2Left, OfficialRelease::G2);
    let r1 = pinned_files(R1, OfficialRelease::R1);
    let session = g2_session();
    session.set_clock(1_700_000_000, 540).unwrap();
    session.set_gomore_auto_setup_enabled(true).unwrap();
    let ring = open_session_link(&session, R1, "parity-ring", 247);
    take_effect(&session, EffectKind::Subscribe, R1);
    session.report_subscribed(R1, ring, None).unwrap();
    answer_ring(&session, ring);
    let key = "k".repeat(64);
    let attempt = session.submit_gomore_setup_key(key.clone()).unwrap();
    answer_ring(&session, ring);
    let setup = session.gomore_setup();
    assert_eq!(setup.confirmed_key_attempt_id, Some(attempt));
    assert!(setup.key_active);
    session.drain_events();

    install(&session, &g2, G2Left, "").unwrap();
    let generation = open_firmware_link(&session, G2Left, LEFT_ID);
    let block = await_block(&session, generation);

    let mut heart_rate = vec![0; 8];
    heart_rate[6] = 1;
    heart_rate[7] = 88;
    let packet = frame::encode_v2(2, 1, 2, &heart_rate, 0, 0, "app").unwrap();
    session
        .receive_notification(R1, ring, RING_NOTIFY.into(), packet.clone(), AT)
        .unwrap();
    let events = session.drain_events();
    let frames: Vec<_> = events
        .iter()
        .filter(|event| event.role == R1)
        .map(|event| go_more_frame_from_wire(event.payload.clone(), AT, 0).unwrap())
        .collect();
    assert_eq!(frames.len(), 1);
    assert_eq!(
        go_more_observed_health(AT / 1000, frames, 0, String::new()).latest_hr,
        Some(88)
    );

    let image = r1.application.clone();
    let transfer = R1FirmwareTransfer::new(r1.version, r1.init_packet, r1.application).unwrap();
    assert_eq!(complete_ring_transfer(&transfer, AT as u64), image);
    assert_phase(&session, "Block");

    ack(&session, &block);
    for _ in 0..g2.bundle.len().div_ceil(ota::OTA_BLOCK_BYTES) + 30 {
        if session.snapshot().g2_ota_phase.as_deref() == Some("Complete") {
            break;
        }
        accept(&session, &ota_write(&session, generation));
    }
    assert_phase(&session, "Complete");
    assert_eq!(session.snapshot().g2_ota_component, 6);
    assert_eq!(transfer.progress().unwrap().phase, R1DfuPhase::Complete);
    let snapshot = session.snapshot();
    assert_eq!((snapshot.error, snapshot.g2_ota_error), (None, None));
    assert!(session.gomore_setup().key_active);
    assert_eq!(labels(&session, "G2_OTA_COMPLETE"), 1);

    // The other lens updates in the same session, on a link of its own.
    take_effect(&session, EffectKind::Disconnect, G2Left);
    install(&session, &g2, G2Right, "").unwrap();
    let right = open_firmware_link(&session, G2Right, RIGHT_ID);
    session.tick(AT * 2).unwrap();
    let mut begins = 0;
    for _ in 0..g2.bundle.len().div_ceil(ota::OTA_BLOCK_BYTES) + 30 {
        if session.snapshot().g2_ota_phase.as_deref() == Some("Complete") {
            break;
        }
        let write = ota_write_to(&session, G2Right, right);
        begins += usize::from(write.data[8] == ota::OP_BEGIN);
        accept(&session, &write);
    }
    assert_phase(&session, "Complete");
    assert_eq!(begins, 1);
    take_effect(&session, EffectKind::Disconnect, G2Right);
    assert_eq!(labels(&session, "G2_OTA_COMPLETE"), 2);
}

fn labels(session: &CompanionSession, label: &str) -> usize {
    let log = session.session_log();
    log.iter().filter(|entry| entry.label == label).count()
}

/// Accept every request of the ring until it has nothing more to ask.
fn answer_ring(session: &CompanionSession, generation: u64) {
    loop {
        session.tick(0).unwrap();
        let writes: Vec<_> = session
            .drain_effects()
            .into_iter()
            .filter(|effect| effect.kind == EffectKind::Write)
            .collect();
        if writes.is_empty() {
            return;
        }
        for write in writes {
            assert_eq!(write.role, Some(R1));
            session
                .report_effect_result(write.effect_id, generation, None)
                .unwrap();
            let request = frame::decode_frame_struct(&write.data, None, true, true).unwrap();
            let body: &[u8] = match (request.module, request.sub) {
                (1, 2) => b"2.5.1.0007",
                (1, 11) => b"\x01\x42ring-id\0",
                (1, 14 | 15) => &[0; 6],
                _ => &[],
            };
            let (module, cmd, sub) = (request.module, request.cmd, request.sub);
            let reply =
                frame::encode_v2(module, cmd, sub, body, request.serial, 3, "firmware").unwrap();
            session
                .receive_notification(R1, generation, RING_NOTIFY.into(), reply, 0)
                .unwrap();
        }
    }
}

#[test]
fn cancelling_each_download_request_signals_its_stalled_loader() {
    // No loader publishes to this synthetic cache root.
    let root: PathBuf =
        std::env::temp_dir().join(format!("even-owners-parity-{}", std::process::id()));
    for (role, release) in [(G2Left, OfficialRelease::G2), (R1, OfficialRelease::R1)] {
        let request = FirmwareRequest::new(
            root.display().to_string(),
            role,
            release.spec().version.into(),
        )
        .unwrap();
        let acquisition = request.begin_acquisition();
        let loader = acquisition.take_loader().unwrap();
        assert!(!loader.check_cache());

        let mut result = std::pin::pin!(acquisition.await_result());
        let mut stop = std::pin::pin!(loader.await_stop());
        let mut context = Context::from_waker(Waker::noop());
        assert!(result.as_mut().poll(&mut context).is_pending());
        assert!(stop.as_mut().poll(&mut context).is_pending());

        request.cancel();
        assert!(matches!(
            result.poll(&mut context),
            Poll::Ready(Err(FirmwareRequestError::Cancelled))
        ));
        assert_eq!(stop.poll(&mut context), Poll::Ready(true));
    }
}
