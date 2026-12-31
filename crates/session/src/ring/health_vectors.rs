//! Original R1 health-owner wire correlation and cancellation vectors.
use super::*;
use crate::{CompanionSession, R1_NOTIFY};
use even_protocol::r1::frame;
fn ready() -> CompanionSession {
    let session = CompanionSession::new();
    {
        let mut s = session.inner.lock().unwrap();
        s.links[2].snapshot.phase = LinkPhase::Ready;
        s.links[2].snapshot.generation = 5;
        s.links[2].transport_open = true;
        s.ring_state.firmware = Some((5, "9.0.0.0001".into()));
    }
    session
}
fn request(s: &CompanionSession, action: &str) -> frame::R1Frame {
    s.perform_action(action.into(), "{}".into()).unwrap();
    let effect = s.drain_effects().pop().unwrap();
    frame::decode_frame_struct(&effect.data, None, true, true).unwrap()
}
fn ack(s: &CompanionSession, module: u8, cmd: u8, sub: u8, serial: u16, status: u8) {
    let bytes = frame::encode_v2(module, cmd, sub, &[], serial, status, "firmware").unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), bytes, 1)
        .unwrap();
}
#[test]
fn exact_module_command_subcommand_serial_and_ack_are_required() {
    let s = ready();
    let sent = request(&s, "action.glassapps.r1-health-heart-rate-test");
    assert_eq!((sent.module, sent.cmd, sent.sub), (2, 1, 4));
    let state = s.snapshot().r1_action;
    assert_eq!(
        (
            state.generation,
            state.module,
            state.cmd,
            state.sub,
            state.serial,
            state.phase
        ),
        (5, 2, 1, 4, sent.serial, R1ActionPhase::Pending)
    );
    for (module, cmd, sub, serial, status) in [
        (1, 1, 4, sent.serial, 7),
        (2, 2, 4, sent.serial, 7),
        (2, 1, 5, sent.serial, 7),
        (2, 1, 4, sent.serial + 1, 7),
        (2, 1, 4, sent.serial, 2),
    ] {
        ack(&s, module, cmd, sub, serial, status);
        assert!(s.snapshot().error.is_none());
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
    }
    ack(&s, 2, 1, 4, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    assert!(s.snapshot().error.is_none());
    assert!(
        s.perform_action(
            "action.glassapps.r1-health-heart-rate-stop".into(),
            "{}".into()
        )
        .is_ok()
    );
}

#[test]
fn stale_health_ack_is_ignored_and_later_missing_ack_times_out() {
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = None;
    s.perform_action(
        "action.glassapps.r1-health-heart-rate-test".into(),
        "{}".into(),
    )
    .unwrap();
    let info = s.drain_effects().pop().unwrap();
    let info = frame::decode_frame_struct(&info.data, None, true, true).unwrap();
    let version = frame::encode_v2(1, 0, 2, b"9.0.0.0001", info.serial, 3, "firmware").unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), version, 1)
        .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let sent = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    assert_eq!((sent.module, sent.cmd, sent.sub, sent.serial), (2, 1, 4, 2));
    ack(&s, 2, 1, 4, sent.serial - 1, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
    ack(&s, 2, 1, 4, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    let stop = request(&s, "action.glassapps.r1-health-heart-rate-stop");
    assert_eq!((stop.module, stop.cmd, stop.sub), (2, 1, 5));
    s.tick(1).unwrap();
    s.tick(10_001).unwrap();
    let snapshot = s.snapshot();
    assert_eq!(snapshot.r1_action.phase, R1ActionPhase::Failed);
    assert_eq!(
        snapshot.r1_action.error_code,
        Some(R1ActionErrorCode::AckTimeout)
    );
    assert!(snapshot.r1_action.error.unwrap().contains("Timed out"));
    assert!(
        snapshot.links[2]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("Timed out")
    );
}
#[test]
fn rejected_ack_and_missing_response_are_not_success() {
    let s = ready();
    let sent = request(&s, "action.glassapps.r1-health-heart-rate-test");
    ack(&s, sent.module, sent.cmd, sent.sub, sent.serial, 7);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert_eq!(
        s.snapshot().r1_action.error_code,
        Some(R1ActionErrorCode::AckRejected)
    );
    assert!(
        s.snapshot().links[2]
            .error
            .as_deref()
            .is_some_and(|s| s.contains("rejected"))
    );
    let s = ready();
    let sent = request(&s, "action.glassapps.r1-health-heart-rate-test");
    ack(&s, sent.module, sent.cmd, sent.sub, sent.serial + 1, 3);
    s.tick(1).unwrap();
    s.tick(10_001).unwrap();
    let snap = s.snapshot();
    assert_eq!(snap.r1_action.phase, R1ActionPhase::Failed);
    assert_eq!(
        snap.r1_action.error_code,
        Some(R1ActionErrorCode::AckTimeout)
    );
    assert!(
        snap.links[2]
            .error
            .as_deref()
            .is_some_and(|s| s.contains("Timed out")),
        "{snap:?}"
    );
}
#[test]
fn disconnect_cancels_pending_and_stale_ack_cannot_finish_new_generation() {
    let s = ready();
    let old = request(&s, "action.glassapps.r1-health-heart-rate-test");
    s.disconnect(DeviceRole::R1).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
    assert_eq!(
        s.snapshot().r1_action.error_code,
        Some(R1ActionErrorCode::Cancelled)
    );
    s.drain_effects();
    {
        let mut state = s.inner.lock().unwrap();
        state.links[2].snapshot.phase = LinkPhase::Ready;
        state.links[2].snapshot.generation = 6;
        state.ring_state.firmware = Some((6, "9.0.0.0001".into()));
    }
    let _new = request(&s, "action.glassapps.r1-health-heart-rate-test");
    let bytes =
        frame::encode_v2(old.module, old.cmd, old.sub, &[], old.serial, 3, "firmware").unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), bytes, 1)
        .unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
}

#[test]
fn supplied_key_ack_status_is_correlated_and_snapshot_contains_no_key() {
    let s = ready();
    let key = "x".repeat(64);
    s.perform_action(
        "action.glassapps.ring-set-go-more-pkey".into(),
        serde_json::json!({"pkey":key}).to_string(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let sent = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    assert_eq!((sent.module, sent.cmd, sent.sub), (1, 0, 12));
    let pending = s.snapshot().r1_action;
    assert_eq!(
        (pending.generation, pending.serial, pending.phase),
        (5, sent.serial, R1ActionPhase::Pending)
    );
    assert!(!format!("{:?}", s.snapshot()).contains(&key));
    ack(&s, 1, 0, 12, sent.serial + 1, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
    ack(&s, 1, 0, 12, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    assert!(!format!("{:?}", s.snapshot()).contains(&key));
}

#[test]
fn supplied_key_rejection_and_validation_do_not_publish_success_or_log_input() {
    let s = ready();
    let supplied = "x".repeat(64);
    s.perform_action(
        "action.glassapps.ring-set-go-more-pkey".into(),
        serde_json::json!({"pkey": supplied}).to_string(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let request = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    ack(&s, 1, 0, 12, request.serial, 7);
    let state = s.snapshot();
    assert_eq!(state.r1_action.phase, R1ActionPhase::Failed);
    assert_eq!(
        state.r1_action.error_code,
        Some(R1ActionErrorCode::AckRejected)
    );
    assert!(!format!("{state:?}").contains(&supplied));
    assert!(!format!("{:?}", s.session_diagnostics()).contains(&supplied));
    assert!(
        s.perform_action(
            "action.glassapps.ring-set-go-more-pkey".into(),
            r#"{"pkey":"short"}"#.into()
        )
        .is_err()
    );
    assert!(s.drain_effects().is_empty());
    assert!(!format!("{:?}", s.session_diagnostics()).contains("short"));
    s.perform_action(
        "action.glassapps.ring-set-go-more-pkey".into(),
        serde_json::json!({"pkey": supplied}).to_string(),
    )
    .unwrap();
    let accepted = s.drain_effects().pop().unwrap();
    let request = frame::decode_frame_struct(&accepted.data, None, true, true).unwrap();
    ack(&s, 1, 0, 12, request.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    assert_eq!(s.snapshot().r1_action.error_code, None);
    assert!(!format!("{:?}", s.snapshot()).contains(&supplied));
}

#[test]
fn provisioning_status_requires_matching_ack_and_returns_only_metadata() {
    let s = ready();
    let sent = request(&s, "action.glassapps.ring-request-go-more-status");
    assert_eq!((sent.module, sent.cmd, sent.sub), (1, 0, 11));
    let response = frame::encode_v2(
        1,
        0,
        11,
        b"\x01\x42ring-uuid-001\0",
        sent.serial,
        3,
        "firmware",
    )
    .unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), response, 1)
        .unwrap();
    let state = s.snapshot().r1_action;
    assert_eq!(state.phase, R1ActionPhase::Succeeded);
    let info = state.provisioning.unwrap();
    assert_eq!(
        (info.status, info.prefix_byte, info.uuid.as_str()),
        (1, 0x42, "ring-uuid-001")
    );
    let s = ready();
    let sent = request(&s, "action.glassapps.ring-request-go-more-status");
    ack(&s, 1, 0, 11, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.snapshot().r1_action.provisioning.is_none());
}

#[test]
fn source_history_queries_are_ordered_and_continue_after_failure() {
    for (version, expected) in [
        (
            "other",
            vec![(1, 1), (2, 1), (4, 1), (5, 1), (6, 1), (3, 1), (5, 2)],
        ),
        (
            "2.5.0.0005",
            vec![(1, 1), (2, 1), (4, 1), (5, 1), (6, 1), (5, 2)],
        ),
    ] {
        let s = ready();
        s.perform_action(
            "action.glassapps.r1-health-request-history".into(),
            serde_json::json!({"firmwareVersion":version}).to_string(),
        )
        .unwrap();
        let mut serials = Vec::new();
        for (index, (cmd, sub)) in expected.iter().copied().enumerate() {
            let e = s.drain_effects().pop().expect("history query");
            let sent = frame::decode_frame_struct(&e.data, None, true, true).unwrap();
            assert_eq!(
                (sent.module, sent.cmd, sent.sub, sent.payload.as_slice()),
                (2, cmd, sub, &[0, 0, 0, 0][..])
            );
            serials.push(sent.serial);
            ack(&s, 2, cmd, sub, sent.serial + 1, 3);
            assert!(s.drain_effects().is_empty());
            if version == "2.5.0.0005" && (cmd, sub) == (5, 2) {
                s.report_effect_result(e.effect_id, 5, None).unwrap();
            } else {
                ack(&s, 2, cmd, sub, sent.serial, if index == 1 { 7 } else { 3 });
            }
            if index + 1 < expected.len() {
                assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
            }
        }
        assert_eq!(
            serials
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            expected.len()
        );
        let status = s.snapshot().r1_action;
        assert_eq!(status.phase, R1ActionPhase::Failed);
        assert!(status.error.unwrap().contains("history incomplete"));
        assert!(s.drain_effects().is_empty());
    }
}
#[test]
fn source_history_all_acknowledged_finishes_and_cancel_stops_queue() {
    let s = ready();
    s.perform_action(
        "action.glassapps.r1-health-request-history".into(),
        "{\"firmwareVersion\":\"2.5.1.0007\"}".into(),
    )
    .unwrap();
    for _ in 0..6 {
        let e = s.drain_effects().pop().unwrap();
        let f = frame::decode_frame_struct(&e.data, None, true, true).unwrap();
        ack(&s, f.module, f.cmd, f.sub, f.serial, 3);
    }
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    let s = ready();
    s.perform_action(
        "action.glassapps.r1-health-request-history".into(),
        "{\"firmwareVersion\":\"other\"}".into(),
    )
    .unwrap();
    let e = s.drain_effects().pop().unwrap();
    let f = frame::decode_frame_struct(&e.data, None, true, true).unwrap();
    s.disconnect(DeviceRole::R1).unwrap();
    s.drain_effects();
    ack(&s, f.module, f.cmd, f.sub, f.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
    assert!(s.drain_effects().is_empty());
}

#[test]
fn released_firmware_history_skips_unacknowledged_temperature() {
    for version in ["2.5.0.0005", "2.5.1.0007"] {
        let s = ready();
        s.perform_action(
            "action.glassapps.r1-health-request-history".into(),
            serde_json::json!({"firmwareVersion":version}).to_string(),
        )
        .unwrap();
        let mut commands = Vec::new();
        while s.snapshot().r1_action.phase == R1ActionPhase::Pending {
            let effect = s.drain_effects().pop().expect("pending history query");
            let frame = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
            commands.push((frame.module, frame.cmd, frame.sub));
            if version == "2.5.0.0005" && (frame.cmd, frame.sub) == (5, 2) {
                s.report_effect_result(effect.effect_id, 5, None).unwrap();
            } else {
                ack(&s, frame.module, frame.cmd, frame.sub, frame.serial, 3);
            }
        }
        assert_eq!(
            commands,
            [
                (2, 1, 1),
                (2, 2, 1),
                (2, 4, 1),
                (2, 5, 1),
                (2, 6, 1),
                (2, 5, 2)
            ]
        );
        let status = s.snapshot().r1_action;
        assert_eq!(status.phase, R1ActionPhase::Succeeded);
        assert!(status.error.is_none());
        assert!(s.drain_effects().is_empty());
    }
}

#[test]
fn stock_history_all_day_write_failure_is_not_reported_as_success() {
    let s = ready();
    s.perform_action(
        "action.glassapps.r1-health-request-history".into(),
        "{\"firmwareVersion\":\"2.5.0.0005\"}".into(),
    )
    .unwrap();
    for _ in 0..5 {
        let effect = s.drain_effects().pop().unwrap();
        let frame = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
        ack(&s, frame.module, frame.cmd, frame.sub, frame.serial, 3);
    }
    let effect = s.drain_effects().pop().unwrap();
    let frame = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    assert_eq!((frame.cmd, frame.sub), (5, 2));
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
    s.report_effect_result(effect.effect_id, 5, Some("GATT write failed".into()))
        .unwrap();
    let status = s.snapshot().r1_action;
    assert_eq!(status.phase, R1ActionPhase::Failed);
    assert!(status.error.unwrap().contains("GATT write failed"));
}

#[test]
fn source_history_timeout_is_accumulated_and_next_query_continues() {
    let s = ready();
    s.perform_action(
        "action.glassapps.r1-health-request-history".into(),
        "{\"firmwareVersion\":\"other\"}".into(),
    )
    .unwrap();
    let first = s.drain_effects().pop().unwrap();
    let first = frame::decode_frame_struct(&first.data, None, true, true).unwrap();
    assert_eq!((first.cmd, first.sub), (1, 1));
    s.tick(1).unwrap();
    s.tick(10_001).unwrap();
    let next = s.drain_effects().pop().unwrap();
    let next = frame::decode_frame_struct(&next.data, None, true, true).unwrap();
    assert_eq!((next.cmd, next.sub), (2, 1));
    ack(&s, first.module, first.cmd, first.sub, first.serial, 3);
    assert_eq!(s.snapshot().r1_action.serial, next.serial);
    for _ in 0..6 {
        let current = s.snapshot().r1_action;
        ack(
            &s,
            current.module,
            current.cmd,
            current.sub,
            current.serial,
            3,
        );
        s.drain_effects();
    }
    let status = s.snapshot().r1_action;
    assert_eq!(status.phase, R1ActionPhase::Failed);
    assert!(status.error.unwrap().contains("Timed out"));
}

#[test]
fn retryable_transport_loss_uses_bounded_backoff_and_fences_old_generations() {
    let s = CompanionSession::new();
    {
        let mut state = s.inner.lock().unwrap();
        state.links[1].snapshot.phase = LinkPhase::Ready;
        state.links[1].snapshot.generation = 5;
        state.links[1].snapshot.device_id = "g2_l".into();
    }
    s.tick(0).unwrap();
    s.report_transport_lost(DeviceRole::G2Left, 5, "socket closed".into(), true)
        .unwrap();
    assert!(s.snapshot().reconnect_pending);
    let mut generation = s
        .drain_effects()
        .into_iter()
        .find(|e| e.kind == crate::EffectKind::Connect)
        .unwrap()
        .generation;
    for (before, at) in [(999, 1000), (3999, 4000), (11999, 12000)] {
        s.report_disconnected(DeviceRole::G2Left, generation, Some("unreachable".into()))
            .unwrap();
        s.report_transport_lost(DeviceRole::G2Left, 5, "old socket".into(), true)
            .unwrap();
        s.tick(before).unwrap();
        assert!(
            !s.drain_effects()
                .iter()
                .any(|e| e.kind == crate::EffectKind::Connect)
        );
        s.tick(at).unwrap();
        let e = s
            .drain_effects()
            .into_iter()
            .find(|e| e.kind == crate::EffectKind::Connect)
            .expect("scheduled retry");
        assert!(e.generation > generation);
        generation = e.generation;
    }
    s.report_disconnected(DeviceRole::G2Left, generation, Some("unreachable".into()))
        .unwrap();
    assert!(!s.snapshot().reconnect_pending);
    assert_eq!(s.snapshot().links[1].phase, LinkPhase::Failed);
    s.tick(30_000).unwrap();
    assert!(
        !s.drain_effects()
            .iter()
            .any(|e| e.kind == crate::EffectKind::Connect)
    );
}

#[test]
fn time_sync_waits_for_a_pending_correlated_health_command() {
    let s = ready();
    s.set_clock(1_765_000_000, 0).unwrap();
    let sent = request(&s, "action.glassapps.r1-health-heart-rate-test");
    s.perform_action("action.console.ring-time-sync".into(), "{}".into())
        .unwrap();
    s.tick(1).unwrap();
    assert!(s.drain_effects().is_empty());
    ack(&s, sent.module, sent.cmd, sent.sub, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    s.tick(2).unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let sync = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    assert_eq!((sync.module, sync.cmd, sync.sub), (1, 0, 5));
}

#[test]
fn device_info_exposes_only_matching_nonempty_firmware_version() {
    let s = ready();
    let sent = request(&s, "action.console.ring-read-firmware-version");
    assert_eq!((sent.module, sent.cmd, sent.sub), (1, 0, 2));
    let reply =
        frame::encode_v2(1, 0, 2, b"2.5.0.0005\0unused", sent.serial, 3, "firmware").unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), reply, 1)
        .unwrap();
    let status = s.snapshot().r1_action;
    assert_eq!(status.phase, R1ActionPhase::Succeeded);
    assert_eq!(status.firmware_version.as_deref(), Some("2.5.0.0005"));
    let s = ready();
    let sent = request(&s, "action.console.ring-read-firmware-version");
    ack(&s, 1, 0, 2, sent.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.snapshot().r1_action.firmware_version.is_none());
}

#[test]
fn health_and_supported_sport_actions_emit_documented_wire_commands() {
    let s = ready();
    for (action, module, cmd, sub) in [
        ("action.glassapps.r1-health-heart-rate-test", 2, 1, 4),
        ("action.glassapps.r1-health-heart-rate-stop", 2, 1, 5),
        ("action.glassapps.r1-health-hrv-test", 2, 4, 4),
        ("action.glassapps.r1-health-spo2-test", 2, 2, 4),
        ("action.glassapps.r1-health-vivo-test", 2, 8, 2),
        ("action.glassapps.r1-health-force-awake-sleep", 2, 6, 2),
    ] {
        let f = request(&s, action);
        assert_eq!((f.module, f.cmd, f.sub), (module, cmd, sub));
        ack(&s, module, cmd, sub, f.serial, 3);
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    }
    for (action, sub) in [
        ("action.glassapps.r1-health-sport-start", 0),
        ("action.glassapps.r1-health-sport-stop", 1),
    ] {
        s.inner.lock().unwrap().ring_state.firmware = None;
        let probe = request(&s, action);
        assert_eq!((probe.module, probe.cmd, probe.sub), (1, 0, 2));
        let version =
            frame::encode_v2(1, 0, 2, b"9.0.0.0001\0", probe.serial, 3, "firmware").unwrap();
        s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), version, 1)
            .unwrap();
        let effect = s.drain_effects().pop().unwrap();
        let f = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
        assert_eq!((f.module, f.cmd, f.sub), (3, 7, sub));
        ack(&s, 3, 7, sub, f.serial, 3);
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    }
}

#[test]
fn health_actions_use_firmware_specific_method_and_write_completion() {
    for version in ["2.5.0.0005", "2.5.1.0007", "9.0.0.0001"] {
        let s = ready();
        s.inner.lock().unwrap().ring_state.firmware = None;
        s.perform_action(
            "action.glassapps.r1-health-heart-rate-test".into(),
            "{}".into(),
        )
        .unwrap();
        let query = s.drain_effects().pop().unwrap();
        let query = frame::decode_frame_struct(&query.data, None, true, true).unwrap();
        assert_eq!((query.module, query.cmd, query.sub), (1, 0, 2));
        let attempt = s.snapshot().r1_action.attempt_id;
        let response =
            frame::encode_v2(1, 0, 2, version.as_bytes(), query.serial, 3, "firmware").unwrap();
        s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), response, 1)
            .unwrap();
        let effect = s.drain_effects().pop().unwrap();
        let sent = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
        let known = version.starts_with('2');
        assert_eq!(
            (sent.module, sent.cmd, sent.sub, sent.status),
            (2, 1, 4, if known { 2 } else { 0 })
        );
        assert_eq!(s.snapshot().r1_action.attempt_id, attempt);
        ack(&s, 2, 1, 4, sent.serial, 3);
        for (action, cmd, sub) in [
            ("action.glassapps.r1-health-heart-rate-stop", 1, 5),
            ("action.glassapps.r1-health-spo2-test", 2, 4),
            ("action.glassapps.r1-health-hrv-test", 4, 4),
            ("action.glassapps.r1-health-vivo-test", 8, 2),
        ] {
            s.perform_action(action.into(), "{}".into()).unwrap();
            let effect = s.drain_effects().pop().unwrap();
            let sent = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
            assert_eq!(
                (sent.module, sent.cmd, sent.sub, sent.status),
                (2, cmd, sub, if known { 2 } else { 0 })
            );
            ack(&s, 2, cmd, sub, sent.serial, 3);
        }
        s.perform_action(
            "action.glassapps.r1-health-force-awake-sleep".into(),
            "{}".into(),
        )
        .unwrap();
        let effect = s.drain_effects().pop().unwrap();
        let sent = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
        assert_eq!(
            (sent.cmd, sent.sub, sent.status),
            (6, 2, if known { 2 } else { 0 })
        );
        if known {
            assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
            s.report_effect_result(effect.effect_id, 5, None).unwrap();
        } else {
            ack(&s, 2, 6, 2, sent.serial, 3);
        }
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
        if known {
            s.perform_action("action.glassapps.r1-health-sport-start".into(), "{}".into())
                .unwrap();
            assert!(s.drain_effects().is_empty());
            assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
            assert!(
                s.snapshot()
                    .r1_action
                    .error
                    .unwrap()
                    .contains("unsupported")
            );
        }
    }
}

#[test]
fn health_firmware_cache_is_fenced_by_generation() {
    let s = ready();
    {
        let mut state = s.inner.lock().unwrap();
        state.ring_state.firmware = Some((4, "2.5.0.0005".into()));
    }
    s.perform_action(
        "action.glassapps.r1-health-heart-rate-test".into(),
        "{}".into(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let frame = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    assert_eq!((frame.module, frame.cmd, frame.sub), (1, 0, 2));
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
}

#[test]
fn health_version_failure_and_unacknowledged_write_fail_without_guessing() {
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = None;
    s.perform_action(
        "action.glassapps.r1-health-heart-rate-test".into(),
        "{}".into(),
    )
    .unwrap();
    let query = s.drain_effects().pop().unwrap();
    let query = frame::decode_frame_struct(&query.data, None, true, true).unwrap();
    ack(&s, 1, 0, 2, query.serial, 7);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.drain_effects().is_empty());
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = None;
    s.perform_action(
        "action.glassapps.r1-health-heart-rate-test".into(),
        "{}".into(),
    )
    .unwrap();
    let query = s.drain_effects().pop().unwrap();
    s.tick(1).unwrap();
    s.tick(10_001).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.snapshot().r1_action.error.unwrap().contains("Timed out"));
    let query = frame::decode_frame_struct(&query.data, None, true, true).unwrap();
    let late = frame::encode_v2(1, 0, 2, b"2.5.0.0005", query.serial, 3, "firmware").unwrap();
    s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), late, 10_002)
        .unwrap();
    assert!(s.drain_effects().is_empty());
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = None;
    s.perform_action("action.glassapps.r1-health-sport-start".into(), "{}".into())
        .unwrap();
    let query = s.drain_effects().pop().unwrap();
    let query = frame::decode_frame_struct(&query.data, None, true, true).unwrap();
    ack(&s, 1, 0, 2, query.serial, 3);
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.drain_effects().is_empty());
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = Some((5, "2.5.0.0005".into()));
    s.perform_action(
        "action.glassapps.r1-health-force-awake-sleep".into(),
        "{}".into(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    s.report_effect_result(effect.effect_id, 5, Some("write rejected".into()))
        .unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(
        s.snapshot()
            .r1_action
            .error
            .unwrap()
            .contains("write rejected")
    );
}

#[test]
fn stock_write_requires_current_generation_and_disconnect_cancels_it() {
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = Some((5, "2.5.1.0007".into()));
    s.perform_action(
        "action.glassapps.r1-health-force-awake-sleep".into(),
        "{}".into(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    s.report_effect_result(effect.effect_id, 4, None).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
    s.disconnect(DeviceRole::R1).unwrap();
    s.report_effect_result(effect.effect_id, 5, None).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
}

#[test]
fn stock_write_timeout_fails_and_fences_late_completion() {
    let s = ready();
    s.inner.lock().unwrap().ring_state.firmware = Some((5, "2.5.1.0007".into()));
    s.perform_action(
        "action.glassapps.r1-health-force-awake-sleep".into(),
        "{}".into(),
    )
    .unwrap();
    let effect = s.drain_effects().pop().unwrap();
    s.tick(1).unwrap();
    s.tick(10_001).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
    assert!(s.snapshot().r1_action.error.unwrap().contains("Timed out"));
    s.report_effect_result(effect.effect_id, 5, None).unwrap();
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
}

#[test]
fn action_attempt_id_stays_distinct_across_serial_wrap() {
    let s = ready();
    let mut first = None;
    for expected in 1..=257 {
        let f = request(&s, "action.glassapps.r1-health-heart-rate-test");
        let pending = s.snapshot().r1_action;
        assert_eq!(pending.attempt_id, expected);
        assert_eq!(pending.phase, R1ActionPhase::Pending);
        if expected == 1 {
            first = Some((pending.serial, pending.generation));
        }
        if expected == 257 {
            assert_eq!(Some((pending.serial, pending.generation)), first);
        }
        ack(&s, f.module, f.cmd, f.sub, f.serial, 3);
        let done = s.snapshot().r1_action;
        assert_eq!(done.attempt_id, expected);
        assert_eq!(done.phase, R1ActionPhase::Succeeded);
    }
}

#[test]
fn exhausted_attempt_id_fails_before_any_wire_write() {
    let s = ready();
    s.inner.lock().unwrap().ring_state.action.attempt_id = u64::MAX;
    assert!(
        s.perform_action(
            "action.glassapps.r1-health-heart-rate-test".into(),
            "{}".into()
        )
        .is_err()
    );
    assert!(s.drain_effects().is_empty());
    assert_eq!(s.snapshot().r1_action.attempt_id, u64::MAX);
    assert!(
        s.perform_action(
            "action.glassapps.r1-health-request-daily".into(),
            "{\"firmwareVersion\":\"2.5.0.0005\"}".into()
        )
        .is_err()
    );
    assert!(s.drain_effects().is_empty());
}

#[test]
fn daily_queries_use_distinct_serials_and_source_order() {
    let s = ready();
    s.perform_action(
        "action.glassapps.r1-health-request-daily".into(),
        "{\"firmwareVersion\":\"other\"}".into(),
    )
    .unwrap();
    let mut seqs = Vec::new();
    for cmd in [5, 6, 3] {
        let e = s.drain_effects().pop().unwrap();
        let f = frame::decode_frame_struct(&e.data, None, true, true).unwrap();
        assert_eq!(
            (f.module, f.cmd, f.sub, f.payload.as_slice()),
            (2, cmd, 1, &[0, 0, 0, 0][..])
        );
        seqs.push(f.serial);
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
        ack(&s, 2, cmd, 1, f.serial, 3);
    }
    assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
    assert_eq!(
        seqs.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );
    assert!(s.drain_effects().is_empty());
}

#[test]
fn retry_pair_requires_same_open_generation_and_reuses_link() {
    let s = ready();
    s.set_clock(1_800_000_000, 0).unwrap();
    assert!(s.retry_r1_pair(4).is_err());
    s.retry_r1_pair(5).unwrap();
    let first = s.drain_effects().pop().unwrap();
    assert_eq!(first.generation, 5);
    let pair = frame::decode_frame_struct(&first.data, None, true, true).unwrap();
    assert_eq!((pair.module, pair.cmd, pair.sub), (1, 0, 8));
    ack(&s, 1, 0, 8, pair.serial, 3);
    let sync = s.drain_effects().pop().unwrap();
    assert_eq!(sync.generation, 5);
    let sync = frame::decode_frame_struct(&sync.data, None, true, true).unwrap();
    assert_eq!(sync.sub, 5);
    ack(&s, 1, 0, 5, sync.serial, 3);
    assert_eq!(s.snapshot().links[2].phase, LinkPhase::Ready);
    s.retry_r1_pair(5).unwrap();
    let effect = s.drain_effects().pop().unwrap();
    let failed = frame::decode_frame_struct(&effect.data, None, true, true).unwrap();
    ack(&s, 1, 0, 8, failed.serial, 7);
    assert_eq!(s.snapshot().links[2].phase, LinkPhase::Failed);
    s.retry_r1_pair(5).unwrap();
    assert_eq!(s.drain_effects().pop().unwrap().generation, 5);
    s.report_disconnected(DeviceRole::R1, 5, Some("lost".into()))
        .unwrap();
    assert!(s.retry_r1_pair(5).is_err());
}
#[test]
fn retry_pair_rechecks_bond_and_rejects_partial_or_closed_link() {
    let s = ready();
    s.set_clock(1_800_000_000, 0).unwrap();
    s.inner.lock().unwrap().bond_supported = true;
    s.retry_r1_pair(5).unwrap();
    let effect = s.drain_effects().pop().unwrap();
    assert_eq!(effect.kind, crate::EffectKind::Bond);
    assert_eq!(effect.generation, 5);
    s.report_bonded(DeviceRole::R1, 5, None).unwrap();
    let pair = s.drain_effects().pop().unwrap();
    assert_eq!(
        frame::decode_frame_struct(&pair.data, None, true, true)
            .unwrap()
            .sub,
        8
    );
    let s = CompanionSession::new();
    s.set_clock(1_800_000_000, 0).unwrap();
    s.connect(DeviceRole::R1, "ring".into()).unwrap();
    let generation = s.drain_effects().pop().unwrap().generation;
    s.report_connected(DeviceRole::R1, generation, 247).unwrap();
    s.drain_effects();
    s.report_subscribed(DeviceRole::R1, generation, Some("subscribe failed".into()))
        .unwrap();
    s.drain_effects();
    assert!(s.retry_r1_pair(generation).is_err());
}

#[test]
fn transport_close_after_pair_failure_blocks_same_generation_retry() {
    let s = ready();
    s.retry_r1_pair(5).unwrap();
    let write = s.drain_effects().pop().unwrap();
    let pair = frame::decode_frame_struct(&write.data, None, true, true).unwrap();
    ack(&s, 1, 0, 8, pair.serial, 7);
    assert_eq!(s.snapshot().links[2].phase, LinkPhase::Failed);
    s.report_disconnected(DeviceRole::R1, 5, Some("transport closed".into()))
        .unwrap();
    assert!(s.retry_r1_pair(5).is_err());
}
