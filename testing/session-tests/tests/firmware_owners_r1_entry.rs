use even_sdk::r1_dfu::{
    R1DfuEntry, R1DfuEntryEffect, R1DfuEntryEffectKind as Effect, R1DfuEntryOutcome as Outcome,
    R1DfuEntryPhase,
};
use even_sdk::{
    BluetoothStatus, BondState, CompanionSession, DeviceRole, SdkError, TransportBackend,
    TransportEnvironment,
};

const NOW: u64 = 100;
const BUTTONLESS: &str = "8ec90003-f315-4f60-9fb8-838830daea50";

fn pending(entry: &R1DfuEntry, kind: Effect) -> R1DfuEntryEffect {
    let effect = entry.effect(NOW).unwrap().unwrap();
    assert_eq!(effect.kind, kind);
    effect
}

fn succeeds(entry: &R1DfuEntry, effect: &R1DfuEntryEffect) {
    assert!(
        entry
            .complete(
                effect.ticket,
                effect.generation,
                Outcome::Succeeded,
                None,
                None,
                NOW,
            )
            .unwrap()
    );
}

#[test]
fn entry_waits_for_indications_before_sending_enter_bootloader() {
    let entry = R1DfuEntry::new("ring".into(), NOW).unwrap();
    let release = pending(&entry, Effect::DisconnectSession);
    succeeds(&entry, &release);
    let probe = pending(&entry, Effect::ConnectButtonless);
    succeeds(&entry, &probe);

    let subscribe = pending(&entry, Effect::SubscribeButtonless);
    assert_eq!(subscribe.characteristic.as_deref(), Some(BUTTONLESS));
    assert_eq!(subscribe.generation, probe.generation);
    assert!(subscribe.data.is_empty());
    // A duplicate result from the probe cannot substitute for the subscription.
    assert!(
        !entry
            .complete(
                probe.ticket,
                probe.generation,
                Outcome::Succeeded,
                None,
                None,
                NOW,
            )
            .unwrap()
    );
    assert_eq!(
        pending(&entry, Effect::SubscribeButtonless).ticket,
        subscribe.ticket
    );
    succeeds(&entry, &subscribe);

    let enter = pending(&entry, Effect::EnterButtonless);
    assert_eq!(enter.characteristic, subscribe.characteristic);
    assert_eq!(enter.generation, subscribe.generation);
    assert_eq!(enter.data, [1]);
    assert!(enter.with_response);
    assert_eq!(entry.drain_events().unwrap()[0].label, "R1_DFU_BUTTONLESS");
}

#[test]
fn entry_stops_after_probe_or_indication_failure() {
    for (failure, detail) in [
        (Effect::ConnectButtonless, "BLE connect timed out"),
        (Effect::SubscribeButtonless, "characteristic not available"),
    ] {
        let entry = R1DfuEntry::new("ring".into(), NOW).unwrap();
        succeeds(&entry, &pending(&entry, Effect::DisconnectSession));
        if failure == Effect::SubscribeButtonless {
            succeeds(&entry, &pending(&entry, Effect::ConnectButtonless));
        }
        let effect = pending(&entry, failure);
        assert!(
            entry
                .complete(
                    effect.ticket,
                    effect.generation,
                    Outcome::Failed,
                    None,
                    Some(detail.into()),
                    NOW,
                )
                .unwrap()
        );
        let state = entry.progress().unwrap();
        assert_eq!(state.phase, R1DfuEntryPhase::Failed);
        assert_eq!(state.error.as_deref(), Some(detail));
        assert!(entry.effect(effect.deadline_ms).unwrap().is_none());
        assert!(entry.drain_events().unwrap().is_empty());
    }
}

const RING_MAC: &str = "AA:BB:CC:DD:EE:03";
const LENS_MAC: &str = "AA:BB:CC:DD:EE:02";

fn scanned(backend: Option<TransportBackend>) -> CompanionSession {
    let session = CompanionSession::new();
    session
        .report_environment(TransportEnvironment {
            backend,
            executes_firmware: backend.map(|b| b == TransportBackend::Renode),
            bluetooth: BluetoothStatus::Ready,
        })
        .unwrap();
    session.start_scan().unwrap();
    for (role, id, name, mac) in [
        (DeviceRole::G2Right, "right", "Even G2_S21_R_0201", LENS_MAC),
        (DeviceRole::R1, "ring", "EVEN R1_000101", RING_MAC),
    ] {
        session
            .report_discovered(role, id.into(), name.into(), -30)
            .unwrap();
        session
            .report_device_address(role, id.into(), mac.into())
            .unwrap();
    }
    session.drain_effects();
    session
}

fn refusal(session: &CompanionSession, address: &str) -> String {
    let error = session.r1_firmware_target(address.into()).unwrap_err();
    assert!(session.drain_effects().is_empty(), "{error}");
    error.to_string()
}

#[test]
fn ring_update_accepts_the_known_ring_and_names_every_refused_address() {
    let session = scanned(Some(TransportBackend::Renode));
    for address in ["", "  ", "ring", " aa:bb:cc:dd:ee:03 "] {
        assert_eq!(session.r1_firmware_target(address.into()).unwrap(), "ring");
    }
    assert_eq!(
        refusal(&session, "aa:bb:cc:dd:ee:02"),
        format!("wrong_device_role: {LENS_MAC} is the G2 right lens, not the R1 ring")
    );
    let unknown = refusal(&session, "aa:bb:cc:dd:ee:01");
    assert!(unknown.starts_with("device_not_found: AA:BB:CC:DD:EE:01 "));

    let empty = CompanionSession::new();
    empty
        .report_environment(TransportEnvironment {
            backend: Some(TransportBackend::Renode),
            executes_firmware: Some(true),
            bluetooth: BluetoothStatus::Ready,
        })
        .unwrap();
    assert!(refusal(&empty, "").starts_with("device_not_found: "));
    session.shutdown();
    assert!(matches!(
        session.r1_firmware_target(String::new()),
        Err(SdkError::Closed)
    ));
}

#[test]
fn physical_ring_keeps_its_link_because_no_image_is_approved_for_it() {
    for backend in [Some(TransportBackend::Hardware), None] {
        let session = scanned(backend);
        session.connect(DeviceRole::R1, "ring".into()).unwrap();
        session.drain_effects();
        let before = session.snapshot().links[2].clone();
        assert!(refusal(&session, "").starts_with("r1_image_unavailable: "));
        let after = session.snapshot().links[2].clone();
        assert_eq!(
            (after.phase, after.generation),
            (before.phase, before.generation)
        );
    }
}

#[test]
fn ring_update_needs_a_working_system_bond() {
    let session = CompanionSession::new();
    session
        .report_environment(TransportEnvironment {
            backend: Some(TransportBackend::Renode),
            executes_firmware: Some(true),
            bluetooth: BluetoothStatus::Ready,
        })
        .unwrap();
    session.set_bond_supported(true).unwrap();
    session.set_clock(1, 0).unwrap();
    session.connect(DeviceRole::R1, "ring".into()).unwrap();
    let generation = session.snapshot().links[2].generation;
    session
        .report_connected(DeviceRole::R1, generation, 247)
        .unwrap();
    session
        .report_subscribed(DeviceRole::R1, generation, None)
        .unwrap();
    session
        .report_bonded(DeviceRole::R1, generation, Some("OS bond rejected".into()))
        .unwrap();
    assert_eq!(session.snapshot().links[2].bond_state, BondState::Failed);
    session.drain_effects();
    let error = refusal(&session, "");
    assert!(error.starts_with("r1_dfu_bond_failed: "), "{error}");
    assert!(error.contains("OS bond rejected"), "{error}");
}

#[test]
fn entry_names_the_step_that_failed() {
    let entry = R1DfuEntry::new("ring".into(), NOW).unwrap();
    let release = pending(&entry, Effect::DisconnectSession);
    entry
        .complete(
            release.ticket,
            release.generation,
            Outcome::Failed,
            None,
            Some("link busy".into()),
            NOW,
        )
        .unwrap();
    let progress = entry.progress().unwrap();
    assert_eq!(progress.failed_step, Some(Effect::DisconnectSession));
    assert_eq!(progress.error.as_deref(), Some("link busy"));

    let entry = R1DfuEntry::new("ring".into(), NOW).unwrap();
    succeeds(&entry, &pending(&entry, Effect::DisconnectSession));
    let probe = pending(&entry, Effect::ConnectButtonless);
    assert!(entry.effect(probe.deadline_ms).unwrap().is_none());
    assert_eq!(
        entry.progress().unwrap().failed_step,
        Some(Effect::ConnectButtonless)
    );
}
