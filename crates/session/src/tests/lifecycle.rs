use super::*;
use serde_json::Value;

const RIGHT: DeviceRole = DeviceRole::G2Right;
const LEFT: DeviceRole = DeviceRole::G2Left;
const RETRY_AUTH: &str = "action.dashboard.g2-retry-auth";

fn attach(session: &CompanionSession, role: DeviceRole, peer: &str) -> u64 {
    session.connect(role, peer.into()).unwrap();
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Connect);
    let generation = effects[0].generation;
    session.report_connected(role, generation, 247).unwrap();
    for characteristic in [
        G2_NOTIFY,
        if role == RIGHT {
            G2_FILE_NOTIFY
        } else {
            G2_RENDER_NOTIFY
        },
    ] {
        let effects = session.drain_effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].kind, EffectKind::Subscribe);
        assert_eq!(effects[0].characteristic, characteristic);
        session.report_subscribed(role, generation, None).unwrap();
    }
    generation
}

fn complete_handshake(session: &CompanionSession, generation: u64, start: i64) {
    for (offset, body) in [&[][..], &[], &[], &[8, 1]].into_iter().enumerate() {
        reply_g2(
            session,
            generation,
            write(session),
            body,
            start + offset as i64,
        );
    }
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
}

fn ready() -> (CompanionSession, u64) {
    let (session, generation) = connected(RIGHT);
    complete_handshake(&session, generation, 100);
    session.drain_events();
    (session, generation)
}

fn inbound(
    session: &CompanionSession,
    role: DeviceRole,
    generation: u64,
    service: u8,
    payload: &[u8],
    result: u8,
) {
    for frame in g2::encode_frame(
        payload,
        service,
        g2::encode_flags(true, result, false, 0),
        247,
        6,
        2,
        1,
    ) {
        session
            .receive_notification(role, generation, G2_NOTIFY.into(), frame, 200)
            .unwrap();
    }
}

fn magic(effect: &TransportEffect) -> u8 {
    let frame = g2::parse_frame(&effect.data).unwrap();
    get_varint(&parse_fields(&frame.payload).unwrap(), 2).unwrap() as u8
}

#[test]
fn replaced_generation_drops_successes_rejections_and_setup_failures() {
    let (session, old_generation) = ready();
    session.disconnect(RIGHT).unwrap();
    let close = session.drain_effects();
    assert_eq!(close.len(), 1);
    assert_eq!(close[0].kind, EffectKind::Disconnect);
    assert_eq!(close[0].generation, old_generation);

    session.connect(RIGHT, "new-peer".into()).unwrap();
    let replacement = session.drain_effects();
    assert_eq!(replacement.len(), 1);
    assert_eq!(replacement[0].kind, EffectKind::Connect);
    let generation = replacement[0].generation;
    session.report_connected(RIGHT, generation, 247).unwrap();
    assert_eq!(session.drain_effects()[0].characteristic, G2_NOTIFY);
    session
        .report_subscribed(RIGHT, old_generation, Some("late setup failure".into()))
        .unwrap();
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Subscribing);
    assert!(session.snapshot().error.is_none());
    assert!(session.drain_effects().is_empty());
    session.report_subscribed(RIGHT, generation, None).unwrap();
    assert_eq!(session.drain_effects()[0].characteristic, G2_FILE_NOTIFY);
    session.report_subscribed(RIGHT, generation, None).unwrap();
    complete_handshake(&session, generation, 110);
    session.drain_events();

    for result in [0, 9] {
        inbound(
            &session,
            RIGHT,
            old_generation,
            0x80,
            &package(4, 119, 3, &[24, 9]),
            result,
        );
        assert!(session.drain_events().is_empty());
        assert!(session.drain_effects().is_empty());
        let state = session.snapshot();
        assert!(state.error.is_none());
        assert_eq!(state.links[0].generation, generation);
        assert!(state.links[0].authenticated);
    }
}

#[test]
fn malformed_control_frame_is_reported_synchronously_and_link_stays_ready() {
    let (session, generation) = ready();
    session
        .receive_notification(RIGHT, generation, G2_NOTIFY.into(), vec![0, 1], 200)
        .unwrap();
    let state = session.snapshot();
    assert!(state.error.unwrap().contains("g2_frame_parse"));
    assert_eq!(state.links[0].phase, LinkPhase::Ready);
    assert!(session.drain_events().is_empty());
    let payload = package(4, 119, 3, &[24, 0]);
    inbound(&session, RIGHT, generation, 0x80, &payload, 0);
    assert_eq!(session.drain_events()[0].payload, payload);
}

#[test]
fn only_the_matching_outer_rejection_can_fail_auth_and_retry_uses_the_open_link() {
    let (session, generation) = connected(RIGHT);
    let auth = write(&session);
    let request_magic = magic(&auth);

    for (role, generation, command, magic) in [
        (RIGHT, generation, 4, request_magic + 1),
        (RIGHT, generation, 5, request_magic),
        (LEFT, attach(&session, LEFT, "left-peer"), 4, request_magic),
    ] {
        inbound(
            &session,
            role,
            generation,
            0x80,
            &package(command, magic, 3, &[]),
            9,
        );
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Authenticating);
        assert!(session.drain_events().is_empty());
        assert!(session.drain_effects().is_empty());
    }

    inbound(
        &session,
        RIGHT,
        generation,
        0x80,
        &package(4, request_magic, 3, &[]),
        9,
    );
    let state = session.snapshot();
    assert_eq!(state.links[0].phase, LinkPhase::Failed);
    assert!(!state.links[0].authenticated);
    assert!(
        state.links[0]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("result code 9")
    );
    assert!(session.drain_events().is_empty());
    assert!(session.drain_effects().is_empty());

    session
        .perform_action(RETRY_AUTH.into(), "{}".into())
        .unwrap();
    let retried = write(&session);
    assert_eq!(retried.generation, generation);
    assert_ne!(magic(&retried), request_magic);
    inbound(
        &session,
        RIGHT,
        generation,
        0x80,
        &package(4, request_magic, 3, &[]),
        9,
    );
    reply_g2(&session, generation, retried, &[], 210);
    for body in [&[][..], &[], &[8, 1]] {
        reply_g2(&session, generation, write(&session), body, 211);
    }
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
    assert!(session.snapshot().links[0].error.is_none());
}

#[test]
fn three_auth_timeouts_allow_manual_recovery_without_a_transport_reconnect() {
    let (session, generation) = connected(RIGHT);
    let first = write(&session);
    session.tick(10).unwrap();
    session.tick(10_010).unwrap();
    let second = write(&session);
    session.tick(10_011).unwrap();
    session.tick(20_011).unwrap();
    let third = write(&session);
    assert_eq!(
        HashSet::from([magic(&first), magic(&second), magic(&third)]).len(),
        3
    );
    session.tick(20_012).unwrap();
    session.tick(30_012).unwrap();
    assert!(session.drain_effects().is_empty());
    let state = session.snapshot();
    assert_eq!(state.links[0].phase, LinkPhase::Failed);
    assert!(!state.links[0].authenticated);
    assert!(state.error.unwrap().contains("Timed out"));

    session
        .perform_action(RETRY_AUTH.into(), "{}".into())
        .unwrap();
    complete_handshake(&session, generation, 30_013);
    assert!(session.snapshot().error.is_none());
}

#[test]
fn bridge_setup_reissues_only_the_settings_read_with_a_fresh_magic() {
    for recover in [true, false] {
        let session = CompanionSession::new();
        session.set_clock(1_797_504_000, 540).unwrap();
        let generation = attach(&session, RIGHT, "g2_r");
        for now in 1..=3 {
            reply_g2(&session, generation, write(&session), &[], now);
        }
        let first = write(&session);
        assert_eq!(g2::parse_frame(&first.data).unwrap().sid, 9);
        session.tick(3).unwrap();
        session.tick(10_003).unwrap();
        let retry = write(&session);
        assert_eq!(g2::parse_frame(&retry.data).unwrap().sid, 9);
        assert_eq!(retry.generation, generation);
        assert_ne!(magic(&retry), magic(&first));
        reply_g2(&session, generation, first, &[16, 99], 10_004);
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Configuring);
        assert_ne!(session.device_settings().brightness, Some(99));

        if recover {
            reply_g2(&session, generation, retry, &[16, 42], 10_005);
            assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
            assert_eq!(session.device_settings().brightness, Some(42));
        } else {
            session.tick(20_003).unwrap();
            assert_eq!(session.snapshot().links[0].phase, LinkPhase::Failed);
            assert!(session.drain_effects().is_empty());
        }
    }
}

#[test]
fn late_replies_are_ignored_after_transport_closure_in_the_same_generation() {
    for lost in [false, true] {
        let (session, generation) = ready();
        session
            .perform_action("action.dashboard.g2-send-time-sync".into(), "{}".into())
            .unwrap();
        let pending = write(&session);
        if lost {
            session
                .report_transport_lost(RIGHT, generation, "link lost".into(), false)
                .unwrap();
        } else {
            session
                .report_disconnected(RIGHT, generation, None)
                .unwrap();
        }
        let phase = session.snapshot().links[0].phase;
        assert_eq!(session.snapshot().links[0].generation, generation);
        reply_g2(&session, generation, pending, &[], 201);
        assert!(session.drain_events().is_empty());
        assert_eq!(session.session_report().links[0].ignored_notifications, 1);
        let state = session.snapshot();
        assert_eq!(state.links[0].phase, phase);
        assert!(!state.links[0].time_synced);
        assert!(session.drain_effects().is_empty());
    }
}

#[test]
fn disconnect_cancels_time_sync_and_preserves_the_other_lens() {
    let (session, generation) = ready();
    let left_generation = attach(&session, LEFT, "left-peer");
    session
        .perform_action("action.dashboard.g2-send-time-sync".into(), "{}".into())
        .unwrap();
    let pending = write(&session);
    assert!(!session.snapshot().links[0].time_synced);
    session.disconnect(RIGHT).unwrap();
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Disconnect);
    assert_eq!(effects[0].role, Some(RIGHT));
    reply_g2(&session, generation, pending, &[], 201);
    session.tick(30_000).unwrap();
    let state = session.snapshot();
    assert_eq!(state.links[0].phase, LinkPhase::Idle);
    assert_eq!(state.links[1].phase, LinkPhase::Ready);
    assert_eq!(state.links[1].generation, left_generation);
    assert!(!state.links[0].time_synced);
    assert!(state.error.is_none());
    assert!(session.device_settings().firmware_left.is_none());
    assert!(session.device_settings().firmware_right.is_none());
    assert!(session.drain_events().is_empty());
    assert!(session.drain_effects().is_empty());
}

#[test]
fn shutdown_terminates_scan_and_link_and_blocks_new_connections() {
    let (session, generation) = ready();
    session.start_scan().unwrap();
    assert_eq!(session.drain_effects()[0].kind, EffectKind::StartScan);
    session.shutdown();
    session.shutdown();

    let effects = session.drain_effects();
    assert_eq!(effects.len(), 2);
    assert_eq!(effects[0].kind, EffectKind::StopScan);
    assert_eq!(effects[1].kind, EffectKind::Disconnect);
    assert_eq!(effects[1].generation, generation);
    assert!(matches!(
        session.connect(RIGHT, "peer".into()),
        Err(SdkError::Closed)
    ));
    let state = session.snapshot();
    assert!(state.closed);
    assert!(!state.scanning);
    assert_eq!(state.links[0].phase, LinkPhase::Idle);
    assert!(session.device_settings().firmware_left.is_none());
    assert!(session.device_settings().firmware_right.is_none());
    assert!(session.drain_effects().is_empty());
}

#[test]
fn microphone_packets_bypass_frame_parsing_and_keep_exact_counts_between_publications() {
    let (session, generation) = connected(LEFT);
    let packet: Vec<_> = (0..205).map(|i| (i * 7) as u8).collect();
    for now in 200..250 {
        session
            .receive_notification(
                LEFT,
                generation,
                G2_RENDER_NOTIFY.into(),
                packet.clone(),
                now,
            )
            .unwrap();
    }
    let events = session.drain_events();
    assert_eq!(events.len(), 50);
    assert!(events.iter().all(|event| event.role == LEFT
        && event.characteristic == G2_RENDER_NOTIFY
        && event.service.is_none()
        && event.payload == packet));
    let exact: Value =
        serde_json::from_str(&session.even_ai_microphone_snapshot().unwrap()).unwrap();
    assert_eq!(exact["stats"]["packets"], 50);
    let published: Value = serde_json::from_str(&session.even_ai_snapshot()).unwrap();
    assert_eq!(published["mic"]["stats"]["packets"], 1);
    session.tick(300).unwrap();
    let exact: Value =
        serde_json::from_str(&session.even_ai_microphone_snapshot().unwrap()).unwrap();
    assert_eq!(exact["stats"]["packets"], 50);
    assert!(session.snapshot().error.is_none());
}

#[test]
fn core_ai_apps_and_tools_share_the_request_magic_allocator() {
    let (session, generation) = connected(RIGHT);
    let mut requests = Vec::new();
    for (offset, body) in [&[][..], &[], &[], &[8, 1]].into_iter().enumerate() {
        let effect = write(&session);
        requests.push(effect.clone());
        reply_g2(&session, generation, effect, body, 100 + offset as i64);
    }
    for (action, payload) in [
        ("action.ai.g2-even-ai-initialize", "{}"),
        ("action.glassapps.g2-request-sync-info", "{}"),
        (
            "action.console.g2-even-hub-show",
            r#"{"title":"Title","body":"Body"}"#,
        ),
        ("action.ai.g2-even-ai-send-event", r#"{"event":1}"#),
    ] {
        session
            .perform_action(action.into(), payload.into())
            .unwrap();
        requests.extend(session.drain_effects());
    }
    let mut reassembler = G2Reassembler::default();
    let writes: Vec<_> = requests
        .iter()
        .filter_map(|request| reassembler.feed(&request.data, Some(0)))
        .collect();
    let services: HashSet<_> = writes.iter().map(|write| write.sid).collect();
    assert_eq!(services, HashSet::from([0x80, 9, 7, 13, 0xe0]));
    let magics: HashSet<_> = writes
        .iter()
        .map(|write| get_varint(&parse_fields(&write.payload).unwrap(), 2).unwrap())
        .collect();
    assert_eq!(magics.len(), writes.len());
}

#[test]
fn a_pending_core_request_reserves_its_magic_across_wraparound() {
    let (session, generation) = ready();
    session
        .perform_action("action.dashboard.g2-send-time-sync".into(), "{}".into())
        .unwrap();
    let pending = write(&session);
    let reserved = magic(&pending);
    for _ in 0..255 {
        session
            .perform_action("action.console.g2-send-heartbeat-now".into(), "{}".into())
            .unwrap();
        assert_ne!(magic(&write(&session)), reserved);
    }
    reply_g2(&session, generation, pending, &[], 201);
    assert!(session.snapshot().links[0].time_synced);
}

#[test]
fn only_the_matching_outer_rejection_settles_tools_and_translate_requests() {
    for (action, args, service) in [
        (
            "action.glassapps.g2-set-whitelist-disabled",
            r#"{"disabled":true}"#,
            4,
        ),
        (
            "action.glassapps.g2-translate-control",
            r#"{"command":1}"#,
            5,
        ),
    ] {
        let (session, generation) = ready();
        session.perform_action(action.into(), args.into()).unwrap();
        let request = write(&session);
        let request_magic = magic(&request);
        let frame = g2::parse_frame(&request.data).unwrap();
        let rejection = if service == 4 {
            frame.payload
        } else {
            package(2, request_magic, 7, &[8, 0])
        };
        inbound(
            &session,
            RIGHT,
            generation,
            service,
            &package(2, request_magic + 1, 7, &[]),
            9,
        );
        assert_eq!(session.snapshot().pending_app_service, Some(service));

        inbound(&session, RIGHT, generation, service, &rejection, 9);
        let state = session.snapshot();
        assert_eq!(state.pending_app_service, None);
        assert_eq!(state.links[0].phase, LinkPhase::Ready);
        assert!(session.drain_events().is_empty());
        if service == 4 {
            let notification: Value =
                serde_json::from_str(&session.notification_snapshot_json()).unwrap();
            assert_eq!(notification["settingsError"], "g2_result_code: 9");
        } else {
            assert!(state.translation.error.unwrap().contains("result code 9"));
        }
        assert!(session.drain_effects().is_empty());
    }
}
