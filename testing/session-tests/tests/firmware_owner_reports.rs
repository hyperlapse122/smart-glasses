//! What a refused or failed firmware update leaves in the session: the update
//! state, the error of the session and its link, and the log.
use even_sdk::DeviceRole::{G2Left, G2Right, R1};
use even_sdk::firmware::R1FirmwareResult;
use even_sdk::{
    ActionPhase, CompanionSession, DeviceRole, EffectKind, LinkPhase, SdkError, TransportBackend,
    TransportEnvironment,
};

const VERSION: &str = "2.2.4.38";

fn session(devices: &[(DeviceRole, &str, &str)]) -> CompanionSession {
    let session = CompanionSession::new();
    session
        .report_environment(TransportEnvironment {
            backend: Some(TransportBackend::Renode),
            executes_firmware: Some(true),
            ..Default::default()
        })
        .unwrap();
    session.start_scan().unwrap();
    for (role, id, name) in devices {
        session
            .report_discovered(*role, (*id).into(), (*name).into(), -50)
            .unwrap();
    }
    session.stop_scan().unwrap();
    session.drain_effects();
    session
}

fn all() -> CompanionSession {
    session(&[
        (G2Left, "left", "S20_123_L"),
        (G2Right, "right", "S20_123_R"),
        (R1, "ring", "EVEN R1_000101"),
    ])
}

/// The last log entry and every place that shows the same failure.
fn assert_reported(session: &CompanionSession, role: DeviceRole, label: &str, detail: &str) {
    let snapshot = session.snapshot();
    assert_eq!(snapshot.error.as_deref(), Some(detail));
    let link = snapshot.links.iter().find(|l| l.role == role).unwrap();
    assert_eq!(link.error.as_deref(), Some(detail));
    let last = session.session_log().pop().unwrap();
    assert_eq!(
        (last.label.as_str(), last.role, last.summary.as_str()),
        (label, role, detail)
    );
}

fn update(session: &CompanionSession, role: DeviceRole, bundle: Vec<u8>) -> SdkError {
    session
        .start_g2_firmware_install(role, String::new(), VERSION.into(), bundle)
        .unwrap_err()
}

#[test]
fn a_bundle_that_is_not_firmware_fails_before_any_link_is_touched() {
    let session = all();
    session.connect(G2Right, "right".into()).unwrap();
    session.drain_effects();
    let error = update(&session, G2Right, vec![0; 35]).to_string();
    assert!(error.starts_with("invalid_g2_bundle: "), "{error}");
    assert_reported(&session, G2Right, "G2_OTA_FAILED", &error);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.g2_ota_phase.as_deref(), Some("Failed"));
    assert_eq!(snapshot.g2_ota_error, Some(error));
    assert!(session.drain_effects().is_empty());

    session
        .perform_action("action.glassapps.clear-ota-state".into(), "{}".into())
        .unwrap();
    assert_eq!(session.snapshot().g2_ota_phase, None);
}

#[test]
fn a_missing_ring_and_a_failed_bond_are_reported_by_their_code() {
    let missing = session(&[]);
    let error = missing.r1_firmware_target(String::new()).unwrap_err();
    assert!(error.to_string().starts_with("device_not_found: "));
    assert_reported(&missing, R1, "R1_DFU_REJECTED", &error.to_string());

    let session = session(&[(R1, "ring", "EVEN R1_000101")]);
    session.set_bond_supported(true).unwrap();
    session.set_clock(1, 0).unwrap();
    session.connect(R1, "ring".into()).unwrap();
    let generation = session.drain_effects()[0].generation;
    session.report_connected(R1, generation, 247).unwrap();
    session.report_subscribed(R1, generation, None).unwrap();
    session
        .report_bonded(R1, generation, Some("OS bond rejected".into()))
        .unwrap();
    let error = session.r1_firmware_target(String::new()).unwrap_err();
    let error = error.to_string();
    assert!(error.starts_with("r1_dfu_bond_failed: "), "{error}");
    assert!(error.contains("OS bond rejected"), "{error}");
    assert_reported(&session, R1, "R1_DFU_REJECTED", &error);
}

#[test]
fn a_disposed_session_reports_both_updates_and_opens_nothing() {
    let session = all();
    session.shutdown();
    session.drain_effects();
    let disposed = "session_disposed: Session was disposed";
    assert!(matches!(
        update(&session, G2Right, vec![0; 35]),
        SdkError::Closed
    ));
    assert_reported(&session, G2Right, "G2_OTA_REJECTED", disposed);
    assert!(matches!(
        session.r1_firmware_target(String::new()),
        Err(SdkError::Closed)
    ));
    assert_reported(&session, R1, "R1_DFU_REJECTED", disposed);
    assert!(session.drain_effects().is_empty());
}

#[test]
fn the_ring_link_is_released_through_the_session() {
    let session = all();
    session.connect(R1, "ring".into()).unwrap();
    session.drain_effects();
    session.release_ring_for_firmware().unwrap();
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(
        (effects[0].kind, effects[0].role),
        (EffectKind::Disconnect, Some(R1))
    );
    let entries = || -> Vec<_> {
        let log = session.session_log().into_iter();
        log.map(|entry| (entry.label, entry.summary)).collect()
    };
    let released = (
        "DISCONNECTED".into(),
        "Released for firmware update (r1)".into(),
    );
    assert_eq!(entries().last(), Some(&released));
    assert_eq!(entries()[entries().len() - 2].0, "R1_DFU_RELEASE_SESSION");
    let ring = |session: &CompanionSession| session.snapshot().links[2].phase;
    assert_eq!(ring(&session), LinkPhase::Idle);

    // Without a link there is nothing to release.
    session.release_ring_for_firmware().unwrap();
    assert!(session.drain_effects().is_empty());
    assert_eq!(entries().last().unwrap().0, "R1_DFU_RELEASE_SESSION");
}

#[test]
fn ring_results_reach_the_session_error_and_the_log_without_secrets() {
    let session = all();
    session
        .set_redacted_secrets(vec!["bridge-token".into()])
        .unwrap();
    session.report_r1_firmware_result(R1FirmwareResult::Rejected {
        code: "r1_dfu_busy".into(),
        message: "An R1 DFU transfer is already running".into(),
    });
    let busy = "r1_dfu_busy: An R1 DFU transfer is already running";
    assert_reported(&session, R1, "R1_DFU_REJECTED", busy);
    session.report_r1_firmware_result(R1FirmwareResult::Failed {
        code: "r1_pin_mismatch".into(),
        message: "refused bridge-token".into(),
    });
    let error = session.snapshot().error.unwrap();
    assert!(error.starts_with("r1_pin_mismatch: refused "), "{error}");
    assert!(!error.contains("bridge-token"));
    assert_reported(&session, R1, "R1_DFU_FAILED", &error);
    for (result, label, summary) in [
        (
            R1FirmwareResult::Cancelled,
            "R1_DFU_CANCELLED",
            "R1 DFU cancelled by user",
        ),
        (
            R1FirmwareResult::Complete {
                version: "2.5.1.0007".into(),
            },
            "R1_DFU_COMPLETE",
            "R1 2.5.1.0007 transferred; ring restarts",
        ),
    ] {
        session.report_r1_firmware_result(result);
        let last = session.session_log().pop().unwrap();
        assert_eq!(
            (last.label.as_str(), last.summary.as_str()),
            (label, summary)
        );
        assert_eq!(session.snapshot().error.as_ref(), Some(&error));
    }
}

#[test]
fn a_refused_action_starts_no_update() {
    let session = session(&[]);
    let payload = r#"{"role":"right","version":"2.2.4.38","data":[1,2,3]}"#;
    let error = session
        .perform_action("action.firmware.g2-ota".into(), payload.into())
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("invalid_g2_bundle: "), "{error}");
    assert_eq!(session.snapshot().action.phase, ActionPhase::Failed);
    assert_eq!(session.snapshot().action.error, Some(error));
    assert!(session.drain_effects().is_empty());
}
