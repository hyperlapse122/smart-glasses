use super::{G2OtaTransfer, ota};
use crate::{
    CompanionSession, DeviceRole, EffectKind, LinkPhase, Result, SdkError, TransportEffect,
};
use even_protocol::crc::crc16_ccitt_false_default;

const ROLE: DeviceRole = DeviceRole::G2Left;
const DEVICE: &str = "left-test-device";
const LEFT_NAME: &str = "S20_123_L";
const DATA_WRITE: &str = "00002760-08c2-11e1-9073-0e8ac72e0001";
const DATA_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e0002";
const CTRL_WRITE: &str = "00002760-08c2-11e1-9073-0e8ac72e5401";
const RELEASE_FAILURE: &str =
    "session_release_failed: Could not release the session g2_r+g2_l link: release failed";
const START: i64 = 1_700_000_000_000;

fn payloads(first_size: usize) -> [Vec<u8>; 6] {
    [
        (0..first_size).map(|i| i as u8).collect(),
        vec![9, 10, 11, 12],
        vec![13, 14, 15],
        vec![16, 17],
        vec![18, 19],
        vec![20, 21],
    ]
}

fn header(index: usize) -> Vec<u8> {
    (0..128).map(|byte| (byte + index * 13) as u8).collect()
}

// Inject the synthetic components after the release validation boundary. All
// transport effects, callbacks, and timer transitions below come from the SDK.
fn transfer(first_size: usize) -> G2OtaTransfer {
    let components = payloads(first_size)
        .into_iter()
        .enumerate()
        .map(|(index, payload)| ota::Component {
            index,
            entry_id: index as u32 + 1,
            type_id: ota::EXPECTED_TYPES[index],
            name: ota::EXPECTED_COMPONENTS[index].into(),
            offset: 0,
            payload_size: payload.len(),
            crc32c: ota::crc32c(&payload),
            header: header(index),
            payload,
            main: None,
            bootloader_run_base: None,
            case_image_size: None,
        })
        .collect();
    G2OtaTransfer::from_verified_bundle(ota::Bundle {
        components,
        version: String::new(),
        bytes: vec![],
        sha256: String::new(),
        main: None,
        case_image_size: None,
        case_version: String::new(),
        build_date: String::new(),
        build_time: String::new(),
        image_name: String::new(),
    })
}

struct Lens {
    role: DeviceRole,
    session: CompanionSession,
    generation: u64,
}

impl Lens {
    fn connecting(name: Option<&str>) -> Self {
        let session = CompanionSession::new();
        if let Some(name) = name {
            session.start_scan().unwrap();
            session
                .report_discovered(ROLE, DEVICE.into(), name.into(), 0)
                .unwrap();
            session.stop_scan().unwrap();
            session.drain_effects();
        }
        session.connect(ROLE, DEVICE.into()).unwrap();
        let [connect]: [TransportEffect; 1] = session.drain_effects().try_into().unwrap();
        assert_eq!(connect.kind, EffectKind::Connect);
        Self {
            role: ROLE,
            session,
            generation: connect.generation,
        }
    }

    fn ready(name: Option<&str>, mtu: u16, capabilities: Option<(bool, bool)>) -> Self {
        let lens = Self::connecting(name);
        lens.session
            .report_connected(ROLE, lens.generation, mtu)
            .unwrap();
        if let Some((supported, grouped)) = capabilities {
            lens.session
                .report_g2_ota_capability(ROLE, lens.generation, supported, grouped)
                .unwrap();
        }
        for _ in 0..2 {
            let effects = lens.session.drain_effects();
            assert_eq!(effects.len(), 1);
            assert_eq!(effects[0].kind, EffectKind::Subscribe);
            lens.subscribed(None);
        }
        assert_eq!(lens.link_phase(), LinkPhase::Ready);
        assert!(lens.session.drain_effects().is_empty());
        lens.session.tick(START).unwrap();
        lens
    }

    fn link_phase(&self) -> LinkPhase {
        self.session
            .snapshot()
            .links
            .iter()
            .find(|link| link.role == self.role)
            .unwrap()
            .phase
    }

    fn start(&self, first_size: usize) -> Result<()> {
        self.session
            .inner
            .lock()
            .unwrap()
            .start_ota(self.role, transfer(first_size))
    }

    fn subscribe_ota(&self, error: Option<&str>) {
        let effects = self.session.drain_effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].kind, EffectKind::Subscribe);
        assert_eq!(effects[0].characteristic, DATA_NOTIFY);
        self.subscribed(error);
    }

    fn subscribed(&self, error: Option<&str>) {
        self.session
            .report_subscribed(self.role, self.generation, error.map(String::from))
            .unwrap();
    }

    fn begin(first_size: usize, grouped: bool) -> Self {
        let lens = Self::ready(Some(LEFT_NAME), 247, grouped.then_some((true, true)));
        lens.start(first_size).unwrap();
        lens.subscribe_ota(None);
        lens
    }

    fn request(&self, opcode: u8) -> Request {
        let effects = self.session.drain_effects();
        assert!(!effects.is_empty(), "missing request for opcode {opcode}");
        for effect in &effects {
            assert_eq!(effect.kind, EffectKind::Write);
            assert_eq!(effect.role, Some(self.role));
            assert_eq!(effect.generation, self.generation);
            assert_eq!(effect.characteristic, DATA_WRITE);
            assert!(!effect.with_response);
        }
        let bytes: Vec<_> = effects
            .iter()
            .flat_map(|effect| effect.data.iter().copied())
            .collect();
        let (control, data) = bytes.split_at(8 + usize::from(bytes[3]));
        let sequence = control[2];
        let (_, command) = decode_envelope(control, 0xc0, sequence);
        assert_eq!(command[0], opcode);
        let (fragments, payload) = if opcode == 2 {
            assert_eq!(command, [2]);
            decode_envelope(data, 0xc1, sequence)
        } else {
            assert!(data.is_empty());
            (vec![], command[1..].to_vec())
        };
        Request {
            opcode,
            sequence,
            effects,
            fragments,
            payload,
        }
    }

    fn sent(&self, request: &Request) {
        for effect in &request.effects {
            self.session
                .report_effect_result(effect.effect_id, self.generation, None)
                .unwrap();
        }
    }

    fn ack(&self, request: &Request, status: u8, at: i64) {
        self.reply(request.opcode, request.sequence, status, at);
    }

    fn reply(&self, opcode: u8, sequence: u8, status: u8, at: i64) {
        let sid = if opcode == 2 { 0xc1 } else { 0xc0 };
        let ack = ota::ota_ack_frame(sequence, sid, opcode, status, 0);
        self.session
            .receive_notification(self.role, self.generation, DATA_NOTIFY.into(), ack, at)
            .unwrap();
    }

    fn accept(&self, opcode: u8, at: i64) {
        let request = self.request(opcode);
        self.sent(&request);
        self.ack(&request, 0, at);
    }

    fn first_block(&self) -> Request {
        self.accept(0, START);
        self.accept(1, START);
        let block = self.request(2);
        self.sent(&block);
        block
    }

    fn finish(&self, at: i64) {
        for _ in 1..6 {
            for opcode in [1, 2, 3] {
                self.accept(opcode, at);
            }
        }
        self.assert_complete();
    }

    fn assert_complete(&self) {
        let state = self.session.snapshot();
        assert_eq!(state.g2_ota_phase.as_deref(), Some("Complete"));
        assert_eq!(state.g2_ota_component, 6);
        assert_eq!(state.g2_ota_component_count, 6);
        assert!(state.g2_ota_error.is_none());
        assert!(self.session.drain_effects().is_empty());
    }
}

struct Request {
    opcode: u8,
    sequence: u8,
    effects: Vec<TransportEffect>,
    fragments: Vec<usize>,
    payload: Vec<u8>,
}

fn decode_envelope(mut bytes: &[u8], sid: u8, sequence: u8) -> (Vec<usize>, Vec<u8>) {
    let total = bytes[4];
    let mut body = Vec::new();
    let mut sizes = Vec::new();
    for index in 1..=total {
        let len = bytes[3];
        assert_eq!(
            bytes[..8],
            [0xaa, 0x21, sequence, len, total, index, sid, 0]
        );
        let (frame, remaining) = bytes.split_at(8 + usize::from(len));
        body.extend_from_slice(&frame[8..]);
        sizes.push(usize::from(len));
        bytes = remaining;
    }
    assert!(bytes.is_empty());
    let crc = body.split_off(body.len() - 2);
    assert_eq!(crc, crc16_ccitt_false_default(&body).to_le_bytes());
    (sizes, body)
}

#[test]
fn negotiated_batches_preserve_controls_and_wait_for_write_completion() {
    for grouped in [false, true] {
        let lens = Lens::begin(8, grouped);
        let begin = lens.request(0);
        assert_eq!(begin.sequence, 1);
        assert_eq!(begin.effects.len(), 1);
        assert!(!begin.effects[0].ota_block);
        lens.sent(&begin);
        lens.ack(&begin, 0, START);
        for (index, expected_payload) in payloads(8).into_iter().enumerate() {
            let file = lens.request(1);
            assert_eq!(file.payload, header(index));
            assert_eq!(file.effects.len(), 1);
            assert!(!file.effects[0].ota_block);
            lens.sent(&file);
            lens.ack(&file, 0, START);

            let block = lens.request(2);
            assert_eq!(block.payload, expected_payload);
            assert_eq!(block.effects.len(), if grouped { 1 } else { 2 });
            assert!(
                block
                    .effects
                    .iter()
                    .all(|effect| effect.ota_block == grouped)
            );
            assert!(block.fragments.len() + 1 >= 2);
            assert_eq!(
                lens.session.snapshot().g2_ota_phase.as_deref(),
                Some("Block")
            );
            lens.ack(&block, 0, START);
            assert!(lens.session.drain_effects().is_empty());
            lens.sent(&block);

            let end = lens.request(3);
            assert_eq!(end.effects.len(), 1);
            assert!(!end.effects[0].ota_block);
            lens.sent(&end);
            lens.ack(&end, 0, START);
        }
        lens.assert_complete();
    }
}

#[test]
#[ignore = "requires the latest official G2 bundle in a local firmware cache"]
fn pinned_start_writes_all_components_in_order() {
    use super::cache::{FirmwareCache, OfficialRelease};

    let root = std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE");
    let cache = FirmwareCache::new(root);
    let spec = OfficialRelease::G2.spec();
    let mut artifacts = cache.read(&spec, None).unwrap();
    let bytes = artifacts.remove("bundle.bin").unwrap();
    let expected = ota::parse_bundle_typed(&bytes).unwrap();
    assert_eq!(expected.components.len(), 6);

    let lens = Lens::ready(Some(LEFT_NAME), 247, Some((true, true)));
    assert!(matches!(
        lens.session
            .start_g2_firmware_update(ROLE, ota::PREVIOUS_VERSION.into(), bytes.clone()),
        Err(SdkError::InvalidInput { .. })
    ));
    assert!(lens.session.drain_effects().is_empty());
    assert_eq!(
        lens.session.snapshot().g2_ota_phase.as_deref(),
        Some("Failed")
    );

    lens.session
        .start_g2_firmware_update(ROLE, spec.version.into(), bytes)
        .unwrap();
    lens.subscribe_ota(None);
    lens.accept(0, START);
    for (index, component) in expected.components.into_iter().enumerate() {
        let check = lens.request(1);
        assert_eq!(check.payload, component.header);
        lens.sent(&check);
        lens.ack(&check, 0, START);

        let mut offset = 0;
        for bytes in component.payload.chunks(4096) {
            let block = lens.request(2);
            assert_eq!(block.payload, bytes);
            assert_eq!(lens.session.snapshot().g2_ota_offset, offset);
            lens.sent(&block);
            lens.ack(&block, 0, START);
            offset += bytes.len() as u64;
        }
        let state = lens.session.snapshot();
        assert_eq!(state.g2_ota_component, index as u32);
        assert_eq!(state.g2_ota_phase.as_deref(), Some("End"));
        lens.accept(3, START);
    }
    lens.assert_complete();
}

#[test]
fn splits_5000_byte_payload_into_rigid_fragments_and_two_blocks() {
    let lens = Lens::begin(5000, false);
    let first = lens.first_block();
    let payload = &payloads(5000)[0];
    assert_eq!(first.payload, payload[..4096]);
    let mut expected_sizes = vec![232; 17];
    expected_sizes.push(154);
    assert_eq!(first.fragments, expected_sizes);
    lens.ack(&first, 0, START);
    let second = lens.request(2);
    assert_eq!(second.payload, payload[4096..]);
    assert_eq!(second.payload.len(), 904);
    lens.sent(&second);
    lens.ack(&second, 0, START);
    lens.accept(3, START);
    lens.finish(START);
}

#[test]
fn nak_retries_the_same_block_after_delay_with_a_new_sequence() {
    let lens = Lens::begin(8, false);
    let block = lens.first_block();
    lens.session.tick(START).unwrap();
    let heartbeat = lens.session.drain_effects();
    assert_eq!(heartbeat.len(), 1);
    assert_eq!(heartbeat[0].characteristic, CTRL_WRITE);
    lens.ack(&block, 3, START);
    lens.session.tick(START + 79).unwrap();
    assert!(lens.session.drain_effects().is_empty());
    lens.session.tick(START + 80).unwrap();
    let retry = lens.request(2);
    assert_ne!(retry.sequence, block.sequence);
    assert_eq!(retry.payload, block.payload);
    lens.sent(&retry);
    lens.ack(&retry, 0, START + 80);
    lens.accept(3, START + 80);
    lens.finish(START + 80);
}

#[test]
fn block_timeout_rewinds_to_file_check_and_resends_the_component() {
    let lens = Lens::begin(5000, false);
    let first = lens.first_block();
    lens.ack(&first, 0, START);
    let second = lens.request(2);
    lens.sent(&second);

    lens.session.tick(START + 3_999).unwrap();
    let heartbeat = lens.session.drain_effects();
    assert_eq!(heartbeat.len(), 1);
    assert_eq!(heartbeat[0].characteristic, CTRL_WRITE);
    lens.session.tick(START + 4_000).unwrap();
    let file_check = lens.request(1);
    assert_eq!(file_check.payload, header(0));
    lens.sent(&file_check);
    lens.ack(&second, 0, START + 4_000);
    assert!(
        lens.session.drain_effects().is_empty(),
        "late BLOCK ACK advanced FILE_CHECK"
    );
    lens.ack(&file_check, 0, START + 4_000);

    let retry = lens.request(2);
    assert_eq!(retry.payload, first.payload);
    assert_ne!(retry.sequence, first.sequence);
    lens.sent(&retry);
    lens.ack(&retry, 0, START + 4_000);
    let tail = lens.request(2);
    assert_eq!(tail.payload, second.payload);
    lens.sent(&tail);
    lens.ack(&tail, 0, START + 4_000);
    lens.accept(3, START + 4_000);
    lens.finish(START + 4_000);
}

#[test]
fn exhausts_three_component_attempts_without_end_or_completion() {
    let lens = Lens::begin(8, true);
    lens.first_block();
    lens.session.tick(START).unwrap();
    assert_eq!(lens.session.drain_effects()[0].characteristic, CTRL_WRITE);

    lens.session.tick(START + 4_000).unwrap();
    lens.accept(1, START + 4_000);
    lens.sent(&lens.request(2));
    lens.session.tick(START + 8_000).unwrap();
    lens.accept(1, START + 8_000);
    let last_block = lens.request(2);
    lens.sent(&last_block);
    // The matching late ACK cannot win solely because the next tick has not run.
    lens.ack(&last_block, 0, START + 12_000);
    let state = lens.session.snapshot();
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
    let error = state.g2_ota_error.unwrap();
    assert!(error.starts_with("component_failed"));
    assert!(error.contains("ACK timeout"));
    assert_eq!(state.error.as_deref(), Some(error.as_str()));
    assert_eq!(
        state
            .links
            .iter()
            .find(|link| link.role == ROLE)
            .unwrap()
            .error
            .as_deref(),
        Some(error.as_str())
    );
    assert!(state.g2_ota_component < state.g2_ota_component_count);
    assert!(lens.session.drain_effects().is_empty());
}

#[test]
fn end_can_take_longer_than_the_control_deadline() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    lens.ack(&block, 0, START);
    let end = lens.request(3);
    lens.sent(&end);

    lens.session.tick(START + 8_001).unwrap();
    let effects = lens.session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].characteristic, CTRL_WRITE);
    assert_eq!(lens.session.snapshot().g2_ota_phase.as_deref(), Some("End"));
    lens.ack(&end, 0, START + 8_001);
    lens.finish(START + 8_001);
}

#[test]
fn missing_end_ack_fails_at_the_end_deadline_without_replay() {
    let lens = Lens::begin(8, false);
    let block = lens.first_block();
    lens.ack(&block, 0, START);
    let end = lens.request(3);
    lens.sent(&end);

    lens.session.tick(START + 299_999).unwrap();
    let effects = lens.session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].characteristic, CTRL_WRITE);
    assert_eq!(lens.session.snapshot().g2_ota_phase.as_deref(), Some("End"));
    lens.session.tick(START + 300_000).unwrap();
    lens.ack(&end, 0, START + 300_001);
    let state = lens.session.snapshot();
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
    assert!(state.g2_ota_error.unwrap().starts_with("ack_timeout"));
    assert_eq!(state.g2_ota_component, 0);
    assert!(lens.session.drain_effects().is_empty());
}

#[test]
fn final_restart_waits_without_writes_and_survives_reboot_link_loss() {
    for status in [8, 9] {
        let lens = Lens::begin(8, true);
        lens.accept(0, START);
        for _ in 0..5 {
            for opcode in [1, 2, 3] {
                lens.accept(opcode, START);
            }
        }
        lens.accept(1, START);
        lens.accept(2, START);
        let final_end = lens.request(3);
        lens.sent(&final_end);
        lens.session.tick(START).unwrap();
        lens.ack(&final_end, status, START + 1);
        assert_eq!(
            lens.session.snapshot().g2_ota_phase.as_deref(),
            Some("Restarting")
        );
        assert!(
            lens.session.drain_effects().is_empty(),
            "queued heartbeat during reboot"
        );
        lens.session
            .report_disconnected(ROLE, lens.generation, None)
            .unwrap();
        assert_eq!(lens.link_phase(), LinkPhase::Idle);

        lens.session.tick(START + 10_000).unwrap();
        assert_eq!(
            lens.session.snapshot().g2_ota_phase.as_deref(),
            Some("Restarting")
        );
        assert!(lens.session.drain_effects().is_empty());
        lens.session.tick(START + 10_001).unwrap();
        lens.assert_complete();
    }
}

#[test]
fn ignores_a_wrong_sequence_block_ack_and_accepts_the_matching_one() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    lens.reply(2, block.sequence.wrapping_add(7), 0, START);
    assert!(lens.session.drain_effects().is_empty());
    assert_eq!(lens.session.snapshot().g2_ota_offset, 0);
    lens.ack(&block, 0, START);
    lens.accept(3, START);
    lens.finish(START);
}

#[test]
fn public_start_rejects_invalid_firmware_without_any_transport_effect() {
    let lens = Lens::ready(Some(LEFT_NAME), 247, Some((true, false)));
    assert!(matches!(
        lens.session
            .start_g2_firmware_update(ROLE, ota::VERSION.into(), vec![0; 128]),
        Err(SdkError::InvalidInput { .. })
    ));
    assert!(lens.session.drain_effects().is_empty());
    let snapshot = lens.session.snapshot();
    assert_eq!(snapshot.g2_ota_phase.as_deref(), Some("Failed"));
    let error = snapshot.g2_ota_error.unwrap();
    assert!(error.starts_with("invalid_g2_bundle: "), "{error}");
}

#[test]
fn rejects_wrong_missing_and_unverifiable_side_and_unsupported_transport_before_ota() {
    for name in [Some("S20_123_R"), Some("Mystery Device"), None] {
        let lens = Lens::ready(name, 247, Some((true, false)));
        assert!(matches!(
            lens.start(8),
            Err(SdkError::InvalidInput { detail }) if detail.contains("matching advertised lens side")
        ));
        assert!(lens.session.drain_effects().is_empty());
    }
    let lens = Lens::ready(Some(LEFT_NAME), 247, Some((false, false)));
    assert!(matches!(
        lens.start(8),
        Err(SdkError::InvalidState { detail }) if detail.contains("OTA service unavailable")
    ));
    assert!(lens.session.drain_effects().is_empty());
}

#[test]
fn requires_mtu_243_before_subscribing_or_writing_ota_frames() {
    for mtu in [200, 242] {
        let lens = Lens::ready(Some(LEFT_NAME), mtu, Some((true, true)));
        assert!(matches!(
            lens.start(5000),
            Err(SdkError::InvalidState { detail }) if detail.contains("at least 243")
        ));
        assert!(lens.session.drain_effects().is_empty());
    }
    let lens = Lens::ready(Some(LEFT_NAME), 243, Some((true, true)));
    lens.start(5000).unwrap();
    lens.subscribe_ota(None);
    let block = lens.first_block();
    assert_eq!(block.payload.len(), 4096);
    assert!(block.effects[0].ota_block);
}

#[test]
fn cancelling_while_waiting_for_block_ack_clears_deadline_and_heartbeat() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    lens.session.tick(START).unwrap();
    lens.session
        .perform_action("action.firmware.cancel".into(), "{}".into())
        .unwrap();
    lens.ack(&block, 0, START + 1);
    lens.session.tick(START + 24_000).unwrap();

    let state = lens.session.snapshot();
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Cancelled"));
    assert!(state.g2_ota_error.is_none());
    assert!(
        lens.session
            .drain_effects()
            .iter()
            .all(|effect| effect.kind != EffectKind::Write)
    );
}

#[test]
fn shutdown_cancels_active_ack_wait_and_queues_disconnect_only() {
    let lens = Lens::begin(8, true);
    lens.first_block();
    lens.session.tick(START).unwrap();
    lens.session.shutdown();

    let state = lens.session.snapshot();
    assert!(state.closed);
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Cancelled"));
    assert!(state.g2_ota_error.is_none());
    assert_eq!(lens.link_phase(), LinkPhase::Idle);
    let effects = lens.session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Disconnect);
    assert_eq!(effects[0].role, Some(ROLE));
}

#[test]
fn heartbeat_uses_the_control_characteristic_and_stops_at_completion() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    lens.session.tick(START).unwrap();
    let heartbeat = lens.session.drain_effects();
    assert_eq!(heartbeat.len(), 1);
    assert_eq!(heartbeat[0].characteristic, CTRL_WRITE);
    assert!(!heartbeat[0].with_response);
    let (_, heartbeat_payload) = decode_envelope(&heartbeat[0].data, 0x80, heartbeat[0].data[2]);
    assert_eq!(heartbeat_payload, [8, 14, 16, 38, 106, 0]);
    lens.session
        .report_effect_result(
            heartbeat[0].effect_id,
            lens.generation,
            Some("heartbeat dropped".into()),
        )
        .unwrap();
    lens.ack(&block, 0, START + 1);
    let end = lens.request(3);
    lens.sent(&end);
    lens.session.tick(START + 11_999).unwrap();
    assert!(lens.session.drain_effects().is_empty());
    lens.session.tick(START + 12_000).unwrap();
    let effects = lens.session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].characteristic, CTRL_WRITE);
    lens.ack(&end, 0, START + 12_000);
    lens.finish(START + 12_000);
    lens.session.tick(START + 36_000).unwrap();
    assert!(lens.session.drain_effects().is_empty());
}

#[test]
fn concurrent_start_reports_busy_without_replacing_active_transfer() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    assert!(matches!(
        lens.start(5000),
        Err(SdkError::InvalidState { detail }) if detail.starts_with("g2_ota_busy: ")
    ));
    assert!(lens.session.drain_effects().is_empty());
    lens.ack(&block, 0, START);
    lens.accept(3, START);
    lens.finish(START);
}

#[test]
fn failed_ota_subscription_preserves_transport_error_without_writes() {
    let lens = Lens::ready(Some(LEFT_NAME), 247, None);
    lens.start(8).unwrap();
    lens.subscribe_ota(Some("G2 OTA service missing"));
    let state = lens.session.snapshot();
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
    assert_eq!(
        state.g2_ota_error.as_deref(),
        Some("G2 OTA service missing")
    );
    assert!(lens.session.drain_effects().is_empty());
}

#[test]
fn begin_rejection_and_timeout_have_a_bounded_retry_budget() {
    for reject_first in [false, true] {
        let lens = Lens::begin(8, false);
        let first = lens.request(0);
        lens.sent(&first);
        assert_eq!(first.sequence, 1);

        if reject_first {
            lens.ack(&first, 10, START);
        } else {
            lens.session.tick(START + 7_999).unwrap();
            let effects = lens.session.drain_effects();
            assert_eq!(effects.len(), 1);
            assert_eq!(effects[0].characteristic, CTRL_WRITE);
            lens.session.tick(START + 8_000).unwrap();
        }

        let retry = lens.request(0);
        assert_ne!(retry.sequence, first.sequence);
        lens.sent(&retry);
        lens.ack(&retry, 10, START + 8_000);
        let last = lens.request(0);
        assert_ne!(last.sequence, retry.sequence);
        lens.sent(&last);
        if reject_first {
            lens.ack(&last, 10, START + 8_000);
        } else {
            lens.session.tick(START + 16_000).unwrap();
        }
        let state = lens.session.snapshot();
        assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
        assert_eq!(state.g2_ota_component, 0);
        assert!(state.g2_ota_error.is_some());
        assert!(lens.session.drain_effects().is_empty());
    }
}

#[test]
fn a_missing_block_write_receipt_times_out_even_with_an_early_ack() {
    for early_ack in [false, true] {
        let lens = Lens::begin(8, false);
        lens.accept(0, START);
        lens.accept(1, START);
        let block = lens.request(2);
        assert_eq!(block.effects.len(), 2);
        lens.session
            .report_effect_result(block.effects[0].effect_id, lens.generation, None)
            .unwrap();
        if early_ack {
            lens.ack(&block, 0, START + 1);
        }
        assert!(lens.session.drain_effects().is_empty());

        lens.session.tick(START + 3_999).unwrap();
        let effects = lens.session.drain_effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].characteristic, CTRL_WRITE);
        assert_eq!(
            lens.session.snapshot().g2_ota_phase.as_deref(),
            Some("Block")
        );
        lens.session.tick(START + 4_000).unwrap();
        let state = lens.session.snapshot();
        assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
        assert!(state.g2_ota_error.unwrap().starts_with("write_timeout"));

        lens.session
            .report_effect_result(block.effects[1].effect_id, lens.generation, None)
            .unwrap();
        lens.ack(&block, 0, START + 4_001);
        assert_eq!(
            lens.session.snapshot().g2_ota_phase.as_deref(),
            Some("Failed")
        );
        assert!(lens.session.drain_effects().is_empty());
    }
}

#[test]
fn link_loss_between_components_stops_writes_and_fences_the_old_generation() {
    let lens = Lens::begin(8, true);
    let block = lens.first_block();
    lens.ack(&block, 0, START);
    lens.accept(3, START);
    let next_component = lens.request(1);
    assert_eq!(next_component.payload, header(1));

    lens.session
        .report_transport_lost(ROLE, lens.generation, "data link lost".into(), true)
        .unwrap();
    let state = lens.session.snapshot();
    assert_eq!(state.g2_ota_component, 1);
    assert_eq!(state.g2_ota_phase.as_deref(), Some("Failed"));
    let effects = lens.session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Connect);
    assert_ne!(effects[0].generation, lens.generation);

    lens.sent(&next_component);
    lens.ack(&next_component, 0, START + 1);
    assert!(lens.session.drain_effects().is_empty());
}

/// Feed serialized firmware settings through the same generation check and
/// command matcher as the real transport.
fn right_report(
    session: &CompanionSession,
    name: &str,
    id: &str,
    left: Option<&str>,
    right: Option<&str>,
) -> u64 {
    use crate::DeviceRole::G2Right;
    use even_protocol::{
        g2::frame,
        proto::fields::{Reader, Scalar, Writer},
    };
    if session.snapshot().links[0].phase != LinkPhase::Idle {
        session.disconnect(G2Right).unwrap();
        session.drain_effects();
    }
    session.start_scan().unwrap();
    session
        .report_discovered(G2Right, id.into(), name.into(), 0)
        .unwrap();
    session.stop_scan().unwrap();
    session.drain_effects();
    session.set_clock(1_797_504_000, 540).unwrap();
    session.connect(G2Right, id.into()).unwrap();
    let generation = session.drain_effects()[0].generation;
    session.report_connected(G2Right, generation, 247).unwrap();
    for _ in 0..2 {
        session
            .report_subscribed(G2Right, generation, None)
            .unwrap();
    }
    let mut info = Writer::default();
    for (field, version) in [(5, left), (6, right)] {
        if let Some(v) = version {
            info.put(field, Scalar::Bytes(v.as_bytes()), true).unwrap();
        }
    }
    let report = info.finish();
    for (sid, cmd, field) in [(0x80, 4, 3), (0x80, 5, 4), (0x80, 128, 128), (9, 2, 4)] {
        let mut stream = frame::G2Reassembler::default();
        let mut delayed = Vec::new();
        let mut requests = vec![];
        for effect in session
            .drain_effects()
            .into_iter()
            .filter(|e| e.kind == EffectKind::Write)
        {
            if let Some(packet) = stream.feed(&effect.data, None) {
                requests.push(packet);
            }
            if sid == 9 {
                delayed.push(effect.effect_id);
                continue;
            }
            session
                .report_effect_result(effect.effect_id, effect.generation, None)
                .unwrap();
        }
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.sid, sid);
        let r = Reader::new(&request.payload);
        assert_eq!(r.int(1), Some(cmd));
        let mut reply = Writer::default();
        reply.put(1, Scalar::Int(cmd), true).unwrap();
        reply.put(2, Scalar::Int(r.int(2).unwrap()), true).unwrap();
        reply
            .put(
                field,
                Scalar::Bytes(if sid == 9 { &report } else { &[] }),
                true,
            )
            .unwrap();
        for raw in frame::encode_frame(&reply.finish(), sid, 0, 247, 8, 2, 1) {
            session
                .receive_notification(G2Right, generation, crate::G2_NOTIFY.into(), raw, START + 2)
                .unwrap();
        }
        for id in delayed {
            session
                .report_effect_result(id, generation, Some("late timeout".into()))
                .unwrap();
        }
    }
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
    generation
}

fn finish_transfer_with_reboot(lens: &Lens, status: u8) {
    transfer_with_hook(lens, status, || {});
}

fn transfer_with_hook(lens: &Lens, status: u8, before_end: impl FnOnce()) {
    let mut image = transfer(8);
    image.version = "2.5.1.12".into();
    lens.session
        .inner
        .lock()
        .unwrap()
        .start_ota(lens.role, image)
        .unwrap();
    lens.subscribe_ota(None);
    lens.accept(0, START);
    let mut hook = Some(before_end);
    for index in 0..6 {
        lens.accept(1, START);
        lens.accept(2, START);
        let end = lens.request(3);
        if index == 5 {
            hook.take().unwrap()();
        }
        lens.sent(&end);
        lens.ack(&end, if index == 5 { status } else { 0 }, START + 1);
    }
}

#[test]
fn a_right_connection_opened_during_transfer_cannot_verify_the_reboot() {
    let lens = Lens::ready(Some("Even G2_S21_L_0201"), 247, Some((true, true)));
    transfer_with_hook(&lens, 8, || {
        right_report(
            &lens.session,
            "Even G2_S21_R_0201",
            "right",
            Some("2.5.1.12"),
            Some("other"),
        );
    });
    lens.session.tick(START + 10001).unwrap();
    assert_eq!(lens.session.snapshot().links[0].phase, LinkPhase::Idle);
}

#[test]
fn fresh_right_settings_verify_left_install_without_reusing_old_versions() {
    use super::G2InstallationStatus::*;
    let lens = Lens::ready(Some("Even G2_S21_L_0201"), 247, Some((true, true)));
    let session = &lens.session;
    let report = |name: &str, id: &str, left: Option<&str>| {
        right_report(session, name, id, left, Some("other"))
    };
    let right = "even g2_s21_r_0201";
    report(right, "right", Some("2.5.1.12"));
    finish_transfer_with_reboot(&lens, 0);
    let last = || session.snapshot().g2_installation.unwrap();
    assert_eq!(last().status, Accepted);
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Idle);
    let [disconnect]: [_; 1] = session.drain_effects().try_into().unwrap();
    assert_eq!(disconnect.kind, EffectKind::Disconnect);
    assert_eq!(disconnect.role, Some(DeviceRole::G2Right));
    report("Even G2_S21_R_9999", "unrelated", Some("2.5.1.12"));
    assert_eq!(last().status, Accepted);
    report(right, "right", None);
    assert_eq!(last().status, Unavailable);
    assert_eq!(last().observed_version, None);
    report(right, "right", Some("2.4.1.4"));
    assert_eq!(last().status, Mismatch);
    assert_eq!(last().observed_version.as_deref(), Some("2.4.1.4"));
    report(right, "right", Some("2.5.1.12"));
    assert_eq!(last().status, Confirmed);
    assert_eq!(last().observed_version.as_deref(), Some("2.5.1.12"));
    session
        .perform_action("action.glassapps.clear-ota-state".into(), "{}".into())
        .unwrap();
    assert!(session.snapshot().g2_installation.is_none());
}

#[test]
fn a_right_lens_can_reconnect_during_its_final_reboot_wait() {
    use crate::DeviceRole::G2Right;
    let session = CompanionSession::new();
    let right = "Even G2_S21_R_0201";
    let generation = right_report(&session, right, "right", Some("other"), Some("2.4.1.4"));
    session.drain_effects();
    let lens = Lens {
        role: G2Right,
        session,
        generation,
    };
    finish_transfer_with_reboot(&lens, 9);
    let session = &lens.session;
    session
        .report_disconnected(G2Right, generation, None)
        .unwrap();
    let replacement = right_report(session, right, "right", Some("other"), Some("2.5.1.12"));
    assert!(replacement > generation);
    assert!(session.snapshot().g2_installation.is_none());
    assert_eq!(
        session.snapshot().g2_ota_phase.as_deref(),
        Some("Restarting")
    );
    session.tick(START + 10001).unwrap();
    let result = session.snapshot().g2_installation.unwrap();
    assert_eq!(result.status, super::G2InstallationStatus::Confirmed);
    assert_eq!(result.observed_version.as_deref(), Some("2.5.1.12"));
}

#[test]
fn a_disconnected_readback_cannot_confirm_and_a_confirmed_version_is_stable() {
    use super::G2InstallationStatus::*;
    use crate::DeviceRole::G2Right;
    let right = "Even G2_S21_R_0201";
    let session = CompanionSession::new();
    let generation = right_report(&session, right, "right", None, None);
    session.drain_effects();
    let lens = Lens {
        role: G2Right,
        session,
        generation,
    };
    finish_transfer_with_reboot(&lens, 9);
    let session = &lens.session;
    session
        .report_disconnected(G2Right, generation, None)
        .unwrap();
    let fresh = right_report(session, right, "right", None, Some("2.5.1.12"));
    session.report_disconnected(G2Right, fresh, None).unwrap();
    session.tick(START + 10001).unwrap();
    let last = || session.snapshot().g2_installation.unwrap();
    assert_eq!(last().status, Accepted);
    right_report(
        session,
        "Even G2_S21_R_9999",
        "other",
        None,
        Some("2.5.1.12"),
    );
    assert_eq!(last().status, Accepted);
    right_report(session, right, "right", Some("2.5.1.12"), None);
    assert_eq!(last().status, Unavailable);
    right_report(session, right, "right", None, Some("2.4.1.4"));
    assert_eq!(last().status, Mismatch);
    assert_eq!(last().observed_version.as_deref(), Some("2.4.1.4"));
    right_report(session, right, "right", None, Some("2.5.1.12"));
    assert_eq!(last().status, Confirmed);
    right_report(session, right, "right", None, None);
    assert_eq!(last().status, Confirmed);
    assert_eq!(last().observed_version.as_deref(), Some("2.5.1.12"));
}

#[test]
fn right_install_releases_only_the_original_connection_and_requires_new_versions() {
    use super::G2InstallationStatus::*;
    use DeviceRole::G2Right;
    let session = CompanionSession::new();
    let name = "Even G2_S21_R_0201";
    let generation = right_report(&session, name, "right", Some("other"), Some("2.5.1.12"));
    let lens = Lens {
        role: G2Right,
        session,
        generation,
    };
    finish_transfer_with_reboot(&lens, 0);
    let session = &lens.session;
    let last = || session.snapshot().g2_installation.unwrap();
    assert_eq!(last().status, Accepted);
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Idle);
    let [close]: [_; 1] = session.drain_effects().try_into().unwrap();
    assert_eq!(
        (close.kind, close.role, close.generation),
        (EffectKind::Disconnect, Some(G2Right), generation)
    );
    right_report(
        session,
        "Even G2_S21_R_9999",
        "other-right",
        None,
        Some("2.5.1.12"),
    );
    assert_eq!(last().status, Accepted);
    for (version, status) in [
        (None, Unavailable),
        (Some("2.4.1.4"), Mismatch),
        (Some("2.5.1.12"), Confirmed),
    ] {
        right_report(
            session,
            "even g2_s21_r_0201",
            "right",
            Some("other"),
            version,
        );
        assert_eq!(last().status, status);
        assert_eq!(last().observed_version.as_deref(), version);
    }
}

#[test]
fn left_install_never_closes_an_unrelated_right_lens() {
    let lens = Lens::ready(Some("Even G2_S21_L_0201"), 247, Some((true, true)));
    let generation = right_report(
        &lens.session,
        "Even G2_S21_R_9999",
        "other-right",
        None,
        None,
    );
    finish_transfer_with_reboot(&lens, 0);
    assert!(lens.session.drain_effects().is_empty());
    let after = lens.session.snapshot();
    assert_eq!(after.links[0].generation, generation);
    assert_eq!(after.links[0].phase, LinkPhase::Ready);
    assert_eq!(
        after.g2_installation.unwrap().status,
        super::G2InstallationStatus::Accepted
    );
}

mod dedicated {
    use super::*;

    fn install(id: &str) -> Lens {
        let lens = Lens::ready(Some(LEFT_NAME), 247, None);
        lens.session
            .inner
            .lock()
            .unwrap()
            .start_install(ROLE, id, transfer(8))
            .unwrap();
        lens
    }

    fn reconnect(lens: &mut Lens) {
        let mut effects = lens.session.drain_effects();
        if effects.len() == 1 {
            assert!(effects[0].firmware_profile);
            lens.session
                .report_g2_firmware_release(effects[0].effect_id, None)
                .unwrap();
            effects.extend(lens.session.drain_effects());
        }
        let [close, open]: [TransportEffect; 2] = effects.try_into().unwrap();
        assert_eq!(close.kind, EffectKind::Disconnect);
        assert_eq!(close.generation, lens.generation);
        assert_eq!(open.kind, EffectKind::Connect);
        assert!(open.firmware_profile);
        assert_eq!(open.device_id, DEVICE);
        assert!(open.generation > lens.generation);
        lens.session
            .report_disconnected(ROLE, close.generation, Some("late".into()))
            .unwrap();
        lens.generation = open.generation;
    }

    fn connect(lens: &mut Lens, now: i64) {
        reconnect(lens);
        subscribe(lens, now);
    }

    fn subscribe(lens: &Lens, now: i64) {
        lens.session
            .report_connected(ROLE, lens.generation, 247)
            .unwrap();
        lens.session
            .report_g2_ota_capability(ROLE, lens.generation, true, false)
            .unwrap();
        for characteristic in [DATA_NOTIFY, crate::G2_NOTIFY] {
            let [sub]: [TransportEffect; 1] = lens.session.drain_effects().try_into().unwrap();
            assert_eq!(sub.kind, EffectKind::Subscribe);
            assert_eq!(sub.characteristic, characteristic);
            lens.subscribed(None);
        }
        lens.session.tick(now + 2499).unwrap();
        assert!(lens.session.drain_effects().is_empty());
        lens.session.tick(now + 2500).unwrap();
    }

    fn terminal(lens: &Lens, phase: &str) {
        let [close]: [TransportEffect; 1] = lens.session.drain_effects().try_into().unwrap();
        assert_eq!(close.kind, EffectKind::Disconnect);
        assert_eq!(close.generation, lens.generation);
        assert_eq!(lens.link_phase(), LinkPhase::Idle);
        assert_eq!(lens.session.snapshot().g2_ota_phase.as_deref(), Some(phase));
    }

    fn finish(lens: &Lens, now: i64, offset: u8) {
        for (index, payload) in payloads(8).iter().enumerate() {
            for opcode in [1, 2, 3] {
                let r = lens.request(opcode);
                if opcode == 1 {
                    assert_eq!(r.payload, header(index));
                }
                if opcode == 2 {
                    assert_eq!(&r.payload, payload);
                }
                lens.sent(&r);
                lens.reply(opcode, r.sequence.wrapping_add(offset), 0, now);
            }
        }
        terminal(lens, "Complete");
        lens.assert_complete();
    }

    #[test]
    fn reboot_closes_the_dedicated_link_without_sending_a_second_disconnect() {
        for (status, lost) in [(8, false), (9, false), (8, true), (9, true)] {
            let mut lens = install("");
            connect(&mut lens, START);
            let now = START + 2500;
            lens.accept(0, now);
            for i in 0..6 {
                lens.accept(1, now);
                lens.accept(2, now);
                let end = lens.request(3);
                if i != 5 || status == 8 {
                    lens.sent(&end);
                }
                lens.ack(&end, if i == 5 { status } else { 0 }, now);
            }
            if lost {
                lens.session
                    .report_transport_lost(ROLE, lens.generation, "socket lost".into(), true)
                    .unwrap();
            } else {
                lens.session
                    .report_disconnected(ROLE, lens.generation, Some("peer_disconnected".into()))
                    .unwrap();
            }
            assert_eq!(
                lens.session.snapshot().g2_ota_phase.as_deref(),
                Some("Restarting")
            );
            assert_eq!(lens.link_phase(), LinkPhase::Idle);
            lens.session.tick(now + 9999).unwrap();
            assert!(lens.session.drain_effects().is_empty());
            lens.session.tick(now + 10000).unwrap();
            lens.assert_complete();
        }
    }

    #[test]
    fn fresh_link_opens_both_subscriptions_and_accepts_a_non_echoed_sequence() {
        let mut lens = install(&DEVICE.to_uppercase());
        connect(&mut lens, START);
        let begin = lens.request(0);
        assert_eq!(begin.sequence, 1);
        lens.sent(&begin);
        lens.reply(1, begin.sequence, 0, START + 2500);
        assert!(lens.session.drain_effects().is_empty());
        lens.reply(0, begin.sequence + 7, 0, START + 2500);
        finish(&lens, START + 2500, 7);
    }

    #[test]
    fn rejected_begin_creates_a_new_link_and_resets_the_sequence() {
        let mut lens = install("");
        connect(&mut lens, START);
        let begin = lens.request(0);
        assert_eq!(begin.sequence, 1);
        lens.sent(&begin);
        lens.ack(&begin, 1, START + 2500);
        connect(&mut lens, START + 2500);
        let retry = lens.request(0);
        assert_eq!(retry.sequence, 1);
        lens.sent(&retry);
        lens.ack(&retry, 0, START + 5000);
        finish(&lens, START + 5000, 0);
    }

    #[test]
    fn loss_between_components_restarts_from_the_first_file_only_once() {
        let mut lens = install("");
        connect(&mut lens, START);
        for op in [0, 1, 2, 3] {
            lens.accept(op, START + 2500);
        }
        let old = lens.request(1);
        assert_eq!(old.payload, header(1));
        lens.session
            .report_transport_lost(ROLE, lens.generation, "closed".into(), true)
            .unwrap();
        connect(&mut lens, START + 2500);
        for effect in old.effects {
            lens.session
                .report_effect_result(effect.effect_id, effect.generation, Some("stale".into()))
                .unwrap();
        }
        lens.accept(0, START + 5000);
        finish(&lens, START + 5000, 0);
    }

    #[test]
    fn reset_during_a_block_releases_once_and_discards_late_callbacks() {
        let mut lens = install("");
        connect(&mut lens, START);
        lens.accept(0, START + 2500);
        lens.accept(1, START + 2500);
        let block = lens.request(2);
        reset(&lens);
        let [close]: [_; 1] = lens.session.drain_effects().try_into().unwrap();
        assert_eq!(close.kind, EffectKind::Disconnect);
        assert_eq!(close.generation, lens.generation);
        lens.sent(&block);
        lens.ack(&block, 0, START + 2600);
        lens.session.tick(START + 200_000).unwrap();
        assert_idle(&lens);
        reset(&lens);
        assert!(lens.session.drain_effects().is_empty());
    }

    fn assert_idle(lens: &Lens) {
        let state = lens.session.snapshot();
        assert!(state.g2_ota_phase.is_none());
        assert!(state.g2_ota_error.is_none());
        assert!(state.g2_installation.is_none());
        assert_eq!(state.g2_ota_component_count, 0);
        assert_eq!(state.g2_ota_component, 0);
        assert_eq!(state.g2_ota_offset, 0);
        assert_eq!(lens.link_phase(), LinkPhase::Idle);
    }

    fn reset(lens: &Lens) {
        lens.session
            .perform_action("action.glassapps.clear-ota-state".into(), "{}".into())
            .unwrap();
        assert_idle(lens);
    }

    #[test]
    fn reset_does_not_wait_for_or_erase_the_next_install() {
        let mut lens = install("");
        let [old]: [_; 1] = lens.session.drain_effects().try_into().unwrap();
        assert!(old.firmware_profile);
        reset(&lens);
        lens.session
            .inner
            .lock()
            .unwrap()
            .start_install(ROLE, DEVICE, transfer(8))
            .unwrap();
        let [new]: [_; 1] = lens.session.drain_effects().try_into().unwrap();
        assert_eq!(new.kind, EffectKind::Connect);
        lens.generation = new.generation;
        lens.session
            .report_g2_firmware_release(old.effect_id, Some("late".into()))
            .unwrap();
        lens.session
            .report_disconnected(ROLE, old.generation, None)
            .unwrap();
        subscribe(&lens, START);
        lens.accept(0, START + 2500);
        finish(&lens, START + 2500, 0);
        lens.session
            .report_g2_firmware_release(old.effect_id, None)
            .unwrap();
        lens.assert_complete();
        assert!(lens.session.drain_effects().is_empty());
    }

    #[test]
    fn reset_clears_failed_release_without_reconnecting() {
        let lens = install("");
        let [release]: [_; 1] = lens.session.drain_effects().try_into().unwrap();
        lens.session
            .report_g2_firmware_release(release.effect_id, Some("release failed".into()))
            .unwrap();
        assert_eq!(
            lens.session.snapshot().g2_ota_error.as_deref(),
            Some(RELEASE_FAILURE)
        );
        reset(&lens);
        lens.session
            .report_g2_firmware_release(release.effect_id, None)
            .unwrap();
        assert!(lens.session.drain_effects().is_empty());
    }

    #[test]
    fn disconnect_role_does_not_cancel_the_transfer_but_explicit_cancel_releases_it() {
        let mut lens = install("");
        connect(&mut lens, START);
        lens.session.disconnect(ROLE).unwrap();
        lens.accept(0, START + 2500);
        lens.accept(1, START + 2500);
        let pending = lens.request(2);
        lens.sent(&pending);
        lens.session
            .perform_action("action.firmware.cancel".into(), "{}".into())
            .unwrap();
        terminal(&lens, "Cancelled");
        lens.ack(&pending, 0, START + 2600);
        lens.session.tick(START + 20000).unwrap();
        assert!(lens.session.drain_effects().is_empty());
    }

    #[test]
    fn connection_failure_is_bounded_and_preserves_the_cause() {
        let mut lens = install("");
        for _ in 0..3 {
            reconnect(&mut lens);
            lens.session
                .report_disconnected(ROLE, lens.generation, Some("G2 OTA service missing".into()))
                .unwrap();
        }
        terminal(&lens, "Failed");
        assert_eq!(
            lens.session.snapshot().g2_ota_error.as_deref(),
            Some("G2 OTA service missing")
        );
    }

    #[test]
    fn target_errors_and_invalid_pins_do_not_release_a_live_lens() {
        let lens = Lens::ready(Some(LEFT_NAME), 247, None);
        for (role, id) in [
            (ROLE, "unknown"),
            (DeviceRole::G2Right, DEVICE),
            (DeviceRole::R1, ""),
        ] {
            assert!(
                lens.session
                    .inner
                    .lock()
                    .unwrap()
                    .start_install(role, id, transfer(8))
                    .is_err()
            );
        }
        assert!(
            lens.session
                .start_g2_firmware_install(ROLE, DEVICE.into(), "2.5.1.12".into(), vec![0; 35])
                .is_err()
        );
        assert!(lens.session.drain_effects().is_empty());
        assert_eq!(lens.link_phase(), LinkPhase::Ready);
    }

    #[test]
    fn release_error_and_wrong_or_late_completions_do_not_open_a_link() {
        for stop in ["failure", "cancel", "dispose"] {
            let lens = install("");
            let [release]: [TransportEffect; 1] = lens.session.drain_effects().try_into().unwrap();
            assert_eq!(release.kind, EffectKind::Disconnect);
            assert!(release.firmware_profile);
            lens.session
                .report_g2_firmware_release(release.effect_id + 1, None)
                .unwrap();
            assert!(lens.session.drain_effects().is_empty());
            assert!(
                lens.session
                    .inner
                    .lock()
                    .unwrap()
                    .start_install(ROLE, DEVICE, transfer(8))
                    .is_err()
            );
            assert!(lens.session.retry(ROLE).is_err());
            assert!(lens.session.connect(ROLE, DEVICE.into()).is_err());
            match stop {
                "failure" => {
                    lens.session
                        .report_g2_firmware_release(
                            release.effect_id,
                            Some("release failed".into()),
                        )
                        .unwrap();
                    let result = lens.session.snapshot();
                    assert_eq!(result.g2_ota_phase.as_deref(), Some("Failed"));
                    assert_eq!(result.g2_ota_error.as_deref(), Some(RELEASE_FAILURE));
                }
                "cancel" => lens
                    .session
                    .perform_action("action.firmware.cancel".into(), "{}".into())
                    .unwrap(),
                _ => lens.session.shutdown(),
            }
            let late = lens
                .session
                .report_g2_firmware_release(release.effect_id, None);
            assert_eq!(late.is_err(), stop == "dispose");
            assert!(lens.session.drain_effects().is_empty());
        }
    }

    #[test]
    fn release_waits_for_both_lenses_and_ignores_repeated_callbacks() {
        let mut lens = Lens::ready(Some(LEFT_NAME), 247, None);
        let session = &lens.session;
        session
            .connect(DeviceRole::G2Right, "right".into())
            .unwrap();
        let [open]: [TransportEffect; 1] = session.drain_effects().try_into().unwrap();
        session
            .report_connected(DeviceRole::G2Right, open.generation, 247)
            .unwrap();
        session.drain_effects();
        session
            .inner
            .lock()
            .unwrap()
            .start_install(ROLE, "", transfer(8))
            .unwrap();
        let [r, l]: [TransportEffect; 2] = session.drain_effects().try_into().unwrap();
        assert_eq!((r.role, l.role), (Some(DeviceRole::G2Right), Some(ROLE)));
        assert!(r.firmware_profile && l.firmware_profile);
        for _ in 0..2 {
            session
                .report_g2_firmware_release(l.effect_id, None)
                .unwrap();
            assert!(session.drain_effects().is_empty());
        }
        session
            .report_g2_firmware_release(r.effect_id, None)
            .unwrap();
        let [start]: [TransportEffect; 1] = session.drain_effects().try_into().unwrap();
        assert_eq!(start.kind, EffectKind::Connect);
        assert_eq!(start.role, Some(lens.role));
        lens.generation = start.generation;
        lens.session
            .perform_action("action.firmware.cancel".into(), "{}".into())
            .unwrap();
        terminal(&lens, "Cancelled");
    }

    #[test]
    fn scanned_address_resolves_case_insensitively_without_substituting_another_side() {
        use DeviceRole::{G2Left, G2Right};
        for requested in ["", "  aa:BB:cc:DD:ee:01  "] {
            let session = CompanionSession::new();
            session.start_scan().unwrap();
            for (role, id, name, mac) in [
                (G2Right, "right", "S20_123_R", "AA:BB:CC:DD:EE:02"),
                (G2Left, DEVICE, LEFT_NAME, "AA:BB:CC:DD:EE:01"),
            ] {
                session
                    .report_discovered(role, id.into(), name.into(), -30)
                    .unwrap();
                session
                    .report_device_address(role, id.into(), mac.into())
                    .unwrap();
            }
            session.stop_scan().unwrap();
            session.drain_effects();
            for (address, kind) in [
                ("aa:bb:cc:dd:ee:02", "wrong_device_role"),
                ("aa:bb:cc:dd:ee:ff", "device_not_found"),
            ] {
                let err = session
                    .inner
                    .lock()
                    .unwrap()
                    .start_install(G2Left, address, transfer(8))
                    .unwrap_err();
                assert!(err.to_string().starts_with(kind));
                assert!(err.to_string().contains(&address.to_ascii_uppercase()));
                if kind == "wrong_device_role" {
                    assert!(
                        err.to_string().ends_with(
                            "AA:BB:CC:DD:EE:02 is the G2 right lens, not the G2 left lens"
                        )
                    );
                }
                assert!(session.drain_effects().is_empty());
            }
            session
                .inner
                .lock()
                .unwrap()
                .start_install(G2Left, requested, transfer(8))
                .unwrap();
            let [open]: [TransportEffect; 1] = session.drain_effects().try_into().unwrap();
            assert_eq!(open.kind, EffectKind::Connect);
            assert!(open.firmware_profile);
            assert_eq!(open.device_id, DEVICE);
            let lens = Lens {
                role: ROLE,
                session,
                generation: open.generation,
            };
            // This scan-only path has no prior authentication timestamp.
            lens.session.tick(START).unwrap();
            subscribe(&lens, START);
            lens.accept(0, START + 2500);
            finish(&lens, START + 2500, 0);
        }
    }
}

#[test]
fn navigation_and_shared_updates_cannot_compete_for_the_right_lens() {
    for navigation_first in [true, false] {
        let session = CompanionSession::new();
        let generation = right_report(&session, "Even G2_S21_R_0201", "right", None, None);
        session
            .report_g2_ota_capability(DeviceRole::G2Right, generation, true, true)
            .unwrap();
        let navigate = || {
            session.perform_action(
                "action.glassapps.g2-navigation-start".into(),
                r#"{"destination":"Office"}"#.into(),
            )
        };
        let update = || {
            session
                .inner
                .lock()
                .unwrap()
                .start_ota(DeviceRole::G2Right, transfer(8))
        };
        if navigation_first {
            navigate().unwrap();
            assert!(update().is_err());
        } else {
            update().unwrap();
            assert!(navigate().is_err());
        }
    }
}
