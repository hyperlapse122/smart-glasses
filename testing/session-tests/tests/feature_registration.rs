use even_protocol::{
    g2::{frame as g2, services::evenai_ctrl},
    gatt::uuid::{
        G2_CONTROL_NOTIFY, G2_CONTROL_WRITE, G2_FILE_NOTIFY, R1_MAIN_NOTIFY, R1_MAIN_WRITE,
    },
    proto::fields::{Reader, Scalar, Writer},
    r1::frame as r1,
};
use even_sdk::{
    CompanionSession, DeviceRole, EffectKind, LinkPhase, LinkSnapshot, R1ActionPhase, SdkError,
    TransportEffect,
};
use serde_json::Value;

const RIGHT: DeviceRole = DeviceRole::G2Right;
const RING: DeviceRole = DeviceRole::R1;
const AI: u8 = 7;
const MTU: u16 = 247;
const RETRY_AUTH: &str = "action.dashboard.g2-retry-auth";
const INITIALIZE_AI: &str = "action.ai.g2-even-ai-initialize";
const RING_HEALTH: &str = "action.glassapps.r1-health-request-history";
const RING_HEALTH_ARGS: &str = r#"{"firmwareVersion":"2.5.1.0007"}"#;

fn session() -> CompanionSession {
    let session = CompanionSession::new();
    session.set_clock(1_797_563_045, 0).unwrap();
    session
}

fn link(session: &CompanionSession, role: DeviceRole) -> LinkSnapshot {
    session
        .snapshot()
        .links
        .into_iter()
        .find(|link| link.role == role)
        .unwrap()
}

fn effect(session: &CompanionSession, role: DeviceRole, kind: EffectKind) -> TransportEffect {
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1, "{effects:?}");
    let effect = effects.into_iter().next().unwrap();
    assert_eq!(effect.role, Some(role));
    assert_eq!(effect.kind, kind);
    effect
}

fn attach(session: &CompanionSession, role: DeviceRole) -> u64 {
    let subscriptions: &[&str] = match role {
        RIGHT => &[G2_CONTROL_NOTIFY, G2_FILE_NOTIFY],
        RING => &[R1_MAIN_NOTIFY],
        _ => unreachable!(),
    };
    session.connect(role, format!("{role:?}")).unwrap();
    let generation = effect(session, role, EffectKind::Connect).generation;
    session.report_connected(role, generation, MTU).unwrap();
    for characteristic in subscriptions {
        let subscribe = effect(session, role, EffectKind::Subscribe);
        assert_eq!(subscribe.generation, generation);
        assert_eq!(subscribe.characteristic, *characteristic);
        session.report_subscribed(role, generation, None).unwrap();
    }
    generation
}

fn complete_write(session: &CompanionSession, write: &TransportEffect) {
    session
        .report_effect_result(write.effect_id, write.generation, None)
        .unwrap();
}

fn g2_frames(sid: u8, payload: &[u8], result: u8, sequence: u8) -> Vec<Vec<u8>> {
    g2::encode_frame(
        payload,
        sid,
        g2::encode_flags(true, result, false, 0),
        MTU.into(),
        sequence,
        g2::GLASSES_SOURCE,
        g2::GLASSES_DEST,
    )
}

fn receive_g2(session: &CompanionSession, generation: u64, frame: Vec<u8>, now: i64) {
    session
        .receive_notification(RIGHT, generation, G2_CONTROL_NOTIFY.into(), frame, now)
        .unwrap();
}

fn g2_reply(
    session: &CompanionSession,
    sid: u8,
    command: i64,
    field: u32,
    body: &[u8],
    now: u8,
) -> (u64, Vec<u8>) {
    let write = effect(session, RIGHT, EffectKind::Write);
    assert_eq!(write.characteristic, G2_CONTROL_WRITE);
    let request = g2::parse_frame(&write.data).unwrap();
    assert_eq!(request.sid, sid);
    let packet = Reader::new(&request.payload);
    assert_eq!(packet.int(1), Some(command));
    let mut response = Writer::default();
    for (tag, value) in [
        (1, Scalar::Int(command)),
        (2, Scalar::Int(packet.int(2).unwrap())),
        (field, Scalar::Bytes(body)),
    ] {
        response.put(tag, value, true).unwrap();
    }
    complete_write(session, &write);
    let mut frames = g2_frames(sid, &response.finish(), 0, now);
    assert_eq!(frames.len(), 1);
    (write.generation, frames.pop().unwrap())
}

fn g2_until_settings(session: &CompanionSession, generation: u64, now: u8) {
    for (offset, command, field) in [(0, 4, 3), (1, 5, 4), (2, 128, 128)] {
        let (request_generation, reply) =
            g2_reply(session, 0x80, command, field, &[], now + offset);
        assert_eq!(request_generation, generation);
        receive_g2(session, generation, reply, i64::from(now + offset));
    }
    assert_eq!(link(session, RIGHT).phase, LinkPhase::Configuring);
}

fn settings_reply(session: &CompanionSession, generation: u64, now: u8) -> Vec<u8> {
    let (request_generation, reply) = g2_reply(session, 9, 2, 4, &[8, 1], now);
    assert_eq!(request_generation, generation);
    reply
}

fn ready_g2(session: &CompanionSession, generation: u64, now: u8) {
    g2_until_settings(session, generation, now);
    let reply = settings_reply(session, generation, now + 3);
    receive_g2(session, generation, reply, i64::from(now + 3));
    assert_eq!(link(session, RIGHT).phase, LinkPhase::Ready);
}

fn ring_reply(session: &CompanionSession, generation: u64, subcommand: u8, error: u8, now: i64) {
    let write = effect(session, RING, EffectKind::Write);
    assert_eq!(write.generation, generation);
    assert_eq!(write.characteristic, R1_MAIN_WRITE);
    let request = r1::decode_frame_struct(&write.data, None, true, true).unwrap();
    assert_eq!(
        (request.module, request.cmd, request.sub),
        (1, 0, subcommand)
    );
    complete_write(session, &write);
    let reply = r1::encode_ack(&request, &[], error, "app", None).unwrap();
    session
        .receive_notification(RING, generation, R1_MAIN_NOTIFY.into(), reply, now)
        .unwrap();
}

fn ai_snapshot(session: &CompanionSession) -> Value {
    serde_json::from_str(&session.even_ai_snapshot()).unwrap()
}

#[test]
fn routes_reassembled_g2_to_ai_and_protocol_events_alongside_r1_packets() {
    let session = session();
    let right = attach(&session, RIGHT);
    ready_g2(&session, right, 10);
    let ring = attach(&session, RING);
    ring_reply(&session, ring, 8, 0, 20);
    ring_reply(&session, ring, 5, 0, 21);
    session.drain_events();

    let mut payload = evenai_ctrl(200, 1, 23, None, None, 0);
    let mut padding = Writer::default();
    let bytes = (0..600).map(|i| (i & 0xff) as u8).collect::<Vec<_>>();
    padding.put(100, Scalar::Bytes(&bytes), true).unwrap();
    payload.extend(padding.finish());
    let mut frames = g2_frames(AI, &payload, 0, 200);
    assert!(frames.len() > 1);
    let final_frame = frames.pop().unwrap();
    for frame in frames {
        receive_g2(&session, right, frame, 200);
        assert!(session.drain_events().is_empty());
        assert_eq!(ai_snapshot(&session)["active"], false);
    }

    let packet = r1::encode_v2(0, 0, 9, &[4], 55, 0, "app").unwrap();
    session
        .receive_notification(RING, ring, R1_MAIN_NOTIFY.into(), packet.clone(), 201)
        .unwrap();
    receive_g2(&session, right, final_frame, 202);

    let events = session.drain_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].role, RING);
    assert_eq!(events[0].generation, ring);
    assert_eq!(events[0].payload, packet);
    assert_eq!(events[1].role, RIGHT);
    assert_eq!(events[1].generation, right);
    assert_eq!(events[1].service, Some(AI));
    assert_eq!(events[1].payload, payload);
    assert_eq!(ai_snapshot(&session)["sessionId"], 23);
}

#[test]
fn replaced_g2_generation_cannot_complete_setup_or_deliver_ai_notification() {
    let session = session();
    let old = attach(&session, RIGHT);
    g2_until_settings(&session, old, 10);
    let stale_settings = settings_reply(&session, old, 13);
    session.disconnect(RIGHT).unwrap();
    assert_eq!(
        effect(&session, RIGHT, EffectKind::Disconnect).generation,
        old
    );

    let current = attach(&session, RIGHT);
    assert_ne!(current, old);
    g2_until_settings(&session, current, 20);
    let current_settings = settings_reply(&session, current, 23);
    session.drain_events();

    receive_g2(&session, old, stale_settings, 23);
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Configuring);
    assert!(matches!(
        session.perform_action(INITIALIZE_AI.into(), "{}".into()),
        Err(SdkError::InvalidState { .. })
    ));
    assert!(session.drain_events().is_empty());
    assert!(session.drain_effects().is_empty());

    receive_g2(&session, current, current_settings, 24);
    session.drain_events();
    let frame = g2_frames(AI, &evenai_ctrl(201, 1, 24, None, None, 0), 0, 201)
        .pop()
        .unwrap();
    receive_g2(&session, old, frame.clone(), 25);
    assert!(session.drain_events().is_empty());
    assert_eq!(ai_snapshot(&session)["active"], false);

    receive_g2(&session, current, frame, 26);
    let events = session.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].generation, current);
    assert_eq!(ai_snapshot(&session)["sessionId"], 24);
}

#[test]
fn outer_rejected_ai_control_cannot_start_a_conversation_or_publish_a_success_event() {
    let session = session();
    let right = attach(&session, RIGHT);
    ready_g2(&session, right, 10);
    session.drain_events();
    let payload = evenai_ctrl(200, 1, 23, None, None, 0);

    let rejected = g2_frames(AI, &payload, 9, 200).pop().unwrap();
    receive_g2(&session, right, rejected, 200);
    let entry = session.session_log().pop().unwrap();
    assert_eq!(entry.label, "G2_RESULT_REJECTED");
    assert_eq!(entry.summary, "G2 service 0x07 returned result code 9");
    let error = session.snapshot().error.unwrap();
    assert!(error.starts_with("g2_result_code:"), "{error}");
    assert_eq!(ai_snapshot(&session)["active"], false);
    assert!(session.drain_events().is_empty());
    assert!(session.drain_effects().is_empty());
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Ready);

    let accepted = g2_frames(AI, &payload, 0, 201).pop().unwrap();
    receive_g2(&session, right, accepted, 201);
    assert_eq!(ai_snapshot(&session)["sessionId"], 23);
    assert_eq!(session.drain_events()[0].payload, payload);
}

fn assert_blocked(session: &CompanionSession, action: &str, args: &str) {
    assert!(matches!(
        session.perform_action(action.into(), args.into()),
        Err(SdkError::InvalidState { .. })
    ));
    assert!(session.drain_effects().is_empty());
}

#[test]
fn failed_setup_blocks_features_until_both_in_place_retries_finish() {
    let session = session();
    let right = attach(&session, RIGHT);
    // Consume the queued G2 auth exchange before attaching R1.
    let (generation, reply) = g2_reply(&session, 0x80, 4, 3, &[24, 1], 10);
    assert_eq!(generation, right);
    receive_g2(&session, right, reply, 10);
    let ring = attach(&session, RING);
    ring_reply(&session, ring, 8, 1, 11);
    for role in [RIGHT, RING] {
        let failed = link(&session, role);
        assert_eq!(failed.phase, LinkPhase::Failed);
        assert!(!failed.authenticated);
        assert!(!failed.time_synced);
    }
    assert_blocked(&session, INITIALIZE_AI, "{}");
    assert_blocked(&session, RING_HEALTH, RING_HEALTH_ARGS);

    session
        .perform_action(RETRY_AUTH.into(), "{}".into())
        .unwrap();
    g2_until_settings(&session, right, 20);
    let reply = settings_reply(&session, right, 23);
    assert_blocked(&session, INITIALIZE_AI, "{}");
    receive_g2(&session, right, reply, 23);
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Ready);
    session
        .perform_action(INITIALIZE_AI.into(), "{}".into())
        .unwrap();
    let config = effect(&session, RIGHT, EffectKind::Write);
    assert_eq!(config.generation, right);
    let message = g2::parse_frame(&config.data).unwrap();
    assert_eq!(message.sid, AI);
    assert_eq!(Reader::new(&message.payload).int(1), Some(10));
    complete_write(&session, &config);
    session
        .perform_action(INITIALIZE_AI.into(), "{}".into())
        .unwrap();
    assert!(session.drain_effects().is_empty());

    session.retry_r1_pair(ring).unwrap();
    ring_reply(&session, ring, 8, 0, 24);
    assert_eq!(link(&session, RING).phase, LinkPhase::SyncingTime);
    // The queued time-sync is the only write until its acknowledgement.
    assert!(matches!(
        session.perform_action(RING_HEALTH.into(), RING_HEALTH_ARGS.into()),
        Err(SdkError::InvalidState { .. })
    ));
    ring_reply(&session, ring, 5, 0, 25);
    assert_eq!(link(&session, RING).phase, LinkPhase::Ready);
    session
        .perform_action(RING_HEALTH.into(), RING_HEALTH_ARGS.into())
        .unwrap();
    let history = effect(&session, RING, EffectKind::Write);
    assert_eq!(history.generation, ring);
    let packet = r1::decode_frame_struct(&history.data, None, true, true).unwrap();
    assert_eq!((packet.module, packet.cmd, packet.sub), (2, 1, 1));
}

#[test]
fn ring_retry_that_is_rejected_keeps_health_unavailable() {
    let session = session();
    let ring = attach(&session, RING);
    for attempt in 0..2 {
        ring_reply(&session, ring, 8, 1, 10 + attempt);
        let failed = link(&session, RING);
        assert_eq!(failed.phase, LinkPhase::Failed);
        assert!(!failed.authenticated);
        assert!(!failed.time_synced);
        assert!(failed.error.unwrap().contains("status 0x07"));
        assert_blocked(&session, RING_HEALTH, RING_HEALTH_ARGS);
        if attempt == 0 {
            session.retry_r1_pair(ring).unwrap();
        }
    }
}

#[test]
fn ring_disconnect_cancels_only_ring_work_and_shutdown_is_idempotent() {
    let session = session();
    let right = attach(&session, RIGHT);
    ready_g2(&session, right, 10);
    receive_g2(
        &session,
        right,
        g2_frames(AI, &evenai_ctrl(200, 1, 23, None, None, 0), 0, 200)
            .pop()
            .unwrap(),
        20,
    );
    let ring = attach(&session, RING);
    ring_reply(&session, ring, 8, 0, 21);
    ring_reply(&session, ring, 5, 0, 22);
    session
        .perform_action(RING_HEALTH.into(), RING_HEALTH_ARGS.into())
        .unwrap();
    let history = effect(&session, RING, EffectKind::Write);
    let request = r1::decode_frame_struct(&history.data, None, true, true).unwrap();
    assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Pending);
    session.drain_events();

    session.disconnect(RING).unwrap();
    assert_eq!(
        effect(&session, RING, EffectKind::Disconnect).generation,
        ring
    );
    assert_eq!(link(&session, RING).phase, LinkPhase::Idle);
    assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
    complete_write(&session, &history);
    let late = r1::encode_ack(&request, &[], 0, "app", None).unwrap();
    session
        .receive_notification(RING, ring, R1_MAIN_NOTIFY.into(), late, 23)
        .unwrap();
    assert!(session.drain_events().is_empty());
    assert!(session.drain_effects().is_empty());
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Ready);
    assert_eq!(ai_snapshot(&session)["sessionId"], 23);

    session.shutdown();
    session.shutdown();
    assert_eq!(
        effect(&session, RIGHT, EffectKind::Disconnect).generation,
        right
    );
    assert!(session.snapshot().closed);
    assert_eq!(ai_snapshot(&session)["active"], false);
    assert!(matches!(
        session.perform_action(INITIALIZE_AI.into(), "{}".into()),
        Err(SdkError::Closed)
    ));
}

#[test]
fn timed_out_raw_write_after_transport_loss_is_blocked_until_reconnect() {
    let session = session();
    let old = attach(&session, RIGHT);
    ready_g2(&session, old, 10);
    let send = |bytes: Vec<u8>| session.send_raw(RIGHT, G2_CONTROL_WRITE.into(), bytes, true);
    send(vec![1, 2]).unwrap();
    let first = effect(&session, RIGHT, EffectKind::Write);
    assert_eq!(first.data, [1, 2]);
    let timeout = "Write timed out";
    session
        .report_transport_lost(RIGHT, old, timeout.into(), false)
        .unwrap();
    session
        .report_effect_result(first.effect_id, old, Some(timeout.into()))
        .unwrap();
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Failed);
    assert_eq!(
        link(&session, RIGHT).error.as_deref(),
        Some("Write timed out. Reconnect the device before trying again.")
    );
    assert_eq!(session.snapshot().error, link(&session, RIGHT).error);
    assert!(matches!(
        send(vec![3, 4]),
        Err(SdkError::InvalidState { .. })
    ));
    assert!(session.drain_effects().is_empty());

    let current = attach(&session, RIGHT);
    assert_ne!(current, old);
    ready_g2(&session, current, 20);
    send(vec![3, 4]).unwrap();
    let second = effect(&session, RIGHT, EffectKind::Write);
    assert_eq!(second.generation, current);
    assert_eq!(second.characteristic, G2_CONTROL_WRITE);
    assert_eq!(second.data, [3, 4]);
    complete_write(&session, &second);
    assert_eq!(link(&session, RIGHT).phase, LinkPhase::Ready);
    assert!(link(&session, RIGHT).error.is_none());
    assert!(session.snapshot().error.is_none());
}

#[test]
fn a_feature_that_cannot_read_a_payload_does_not_stop_later_delivery() {
    let session = session();
    let right = attach(&session, RIGHT);
    ready_g2(&session, right, 10);
    session.drain_events();
    // Neither payload is a protobuf message. AI skips it, EvenHub reports it.
    for (sid, sequence, fails) in [(AI, 200, false), (0xe0, 201, true)] {
        let broken = vec![1, 2, 3];
        let frame = g2_frames(sid, &broken, 0, sequence).pop().unwrap();
        let result =
            session.receive_notification(RIGHT, right, G2_CONTROL_NOTIFY.into(), frame, 200);
        assert_eq!(result.is_err(), fails, "{result:?}");
        let events = session.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(
            (events[0].service, &events[0].payload),
            (Some(sid), &broken)
        );
        assert_eq!(link(&session, RIGHT).phase, LinkPhase::Ready);
    }

    let start = g2_frames(AI, &evenai_ctrl(200, 1, 23, None, None, 0), 0, 202)
        .pop()
        .unwrap();
    receive_g2(&session, right, start, 202);
    assert_eq!(session.drain_events().len(), 1);
    assert_eq!(ai_snapshot(&session)["sessionId"], 23);
}

#[test]
fn every_feature_is_readable_on_a_session_without_a_transport() {
    let session = CompanionSession::new();
    assert_eq!(ai_snapshot(&session)["active"], false);
    assert!(session.quicklist_items().is_empty());
    assert!(!session.conversate_snapshot().active);
    assert!(!session.snapshot().translation.active);
    assert_eq!(session.device_settings().brightness, None);
    session.local_tools_snapshot().unwrap();
    serde_json::from_str::<Value>(&session.notification_snapshot_json()).unwrap();
    assert!(!session.gomore_setup().enabled);
    assert!(session.drain_effects().is_empty());
    assert_blocked(&session, RING_HEALTH, RING_HEALTH_ARGS);
    session.connect(RIGHT, "right-peer".into()).unwrap();
    assert_eq!(session.drain_effects()[0].kind, EffectKind::Connect);
}
