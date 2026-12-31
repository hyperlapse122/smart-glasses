use even_protocol::{
    g2::frame,
    gatt::uuid::{G2_CONTROL_NOTIFY, G2_CONTROL_WRITE},
    proto::fields::Reader,
};
use even_sdk::{CompanionSession, DeviceRole as Role, LinkPhase, device_settings::SettingTicket};
use even_testkit::{Direction, PeerError, PeerId, Rig, RigError};
use std::{
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};

fn connected() -> Rig {
    let mut rig = Rig::new();
    rig.connect_all().unwrap();
    assert_eq!(
        rig.session().session_report().environment.executes_firmware,
        Some(false)
    );
    assert!(
        rig.session()
            .snapshot()
            .links
            .iter()
            .all(|l| l.phase == LinkPhase::Ready && l.mtu == 247)
    );
    rig.take_traffic();
    rig
}

fn submit(session: &CompanionSession, setting: &str, json: &str) -> Arc<SettingTicket> {
    session
        .submit_setting(format!("action.settings.g2-set-{setting}"), json.into())
        .unwrap()
}

#[test]
fn transport_completion_does_not_complete_a_ticket() {
    let mut rig = connected();
    let now = rig.now_ms();
    let ticket = submit(rig.session(), "brightness", r#"{"level":81}"#);
    let mut result = pin!(ticket.await_result());
    let mut cx = Context::from_waker(Waker::noop());
    rig.dispatch().unwrap();
    let [write] = rig.take_traffic().try_into().unwrap();
    assert_eq!(write.at_ms, now);
    assert_eq!(write.direction, Direction::Outgoing);
    assert_eq!(write.characteristic, G2_CONTROL_WRITE);
    rig.advance(0).unwrap();
    assert_eq!(rig.now_ms(), now);
    assert!(result.as_mut().poll(&mut cx).is_pending());
    assert!(rig.take_traffic().is_empty());
    assert_eq!(rig.session().device_settings().brightness, Some(50));

    rig.advance(1).unwrap();
    assert!(matches!(result.as_mut().poll(&mut cx), Poll::Ready(Ok(ack)) if ack.ok));
    let [reply] = rig.take_traffic().try_into().unwrap();
    assert_eq!(reply.at_ms, now + 1);
    assert_eq!(rig.now_ms(), reply.at_ms);
    assert_eq!(reply.direction, Direction::Incoming);
    assert_eq!(reply.characteristic, G2_CONTROL_NOTIFY);
    assert_eq!(write.role, Role::G2Right);
    assert_eq!(
        (reply.role, reply.generation),
        (write.role, write.generation)
    );
    assert_eq!(rig.session().device_settings().brightness, Some(81));
}

#[test]
fn shutdown_cancels_inflight_settings_without_delivering_a_late_reply() {
    let mut rig = connected();
    let pending = submit(rig.session(), "wear-detection", r#"{"enabled":true}"#);
    let mut result = pin!(pending.await_result());
    let mut cx = Context::from_waker(Waker::noop());
    rig.dispatch().unwrap();
    assert!(result.as_mut().poll(&mut cx).is_pending());
    assert_eq!(rig.take_traffic().len(), 1);
    rig.session().shutdown();
    rig.settle().unwrap();
    assert!(rig.take_traffic().is_empty());
    assert!(matches!(result.as_mut().poll(&mut cx), Poll::Ready(Ok(ack)) if !ack.ok));
}

#[test]
fn refused_setting_has_a_failed_ticket_and_no_fabricated_notification() {
    let mut rig = connected();
    let ticket = submit(rig.session(), "brightness", r#"{"level":80,"auto":false}"#);
    let mut result = pin!(ticket.await_result());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(matches!(
        rig.settle(),
        Err(RigError::Peer {
            peer: PeerId::G2R,
            error: PeerError::Unsupported,
            ..
        })
    ));
    assert!(matches!(result.as_mut().poll(&mut cx), Poll::Ready(Ok(ack)) if !ack.ok));
    assert!(rig.take_traffic().is_empty());
    assert_eq!(rig.session().device_settings().brightness, Some(50));
    rig.session().retry(Role::G2Right).unwrap();
    rig.settle().unwrap();
    assert!(generation(&rig, Role::G2Right) > 1);
}

#[test]
fn a_malformed_write_has_no_notification_and_leaves_the_peer_usable() {
    let mut rig = connected();
    rig.session()
        .send_raw(Role::G2Right, G2_CONTROL_WRITE.into(), vec![0xaa], false)
        .unwrap();
    assert!(matches!(
        rig.dispatch(),
        Err(RigError::Peer {
            peer: PeerId::G2R,
            error: PeerError::InvalidMessage,
            ..
        })
    ));
    rig.settle().unwrap();
    assert!(rig.take_traffic().is_empty());
    submit(rig.session(), "wear-detection", r#"{"enabled":true}"#);
    rig.settle().unwrap();
    assert_eq!(rig.session().device_settings().wear_detection, Some(true));
}

#[test]
fn one_advance_drives_both_heartbeat_deadlines_without_sleeping() {
    let mut rig = connected();
    rig.advance(12_010).unwrap();
    let mut roles = Vec::new();
    for t in rig.take_traffic() {
        if t.direction == Direction::Outgoing {
            let packet = frame::parse_frame(&t.data).unwrap();
            assert_eq!(packet.sid, 128);
            assert_eq!(Reader::new(&packet.payload).int(1), Some(14));
            roles.push(t.role);
        }
    }
    assert_eq!(roles, [Role::G2Left, Role::G2Left, Role::G2Right]);
    assert!(matches!(
        rig.advance(u64::MAX),
        Err(RigError::ClockOverflow)
    ));
}

#[test]
fn parallel_rigs_keep_independent_settings_and_links() {
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|threads| {
        for level in [80, 81] {
            let barrier = &barrier;
            threads.spawn(move || {
                barrier.wait();
                let mut rig = connected();
                submit(
                    rig.session(),
                    "brightness",
                    &format!(r#"{{"level":{level}}}"#),
                );
                rig.settle().unwrap();
                assert_eq!(rig.session().device_settings().brightness, Some(level));
            });
        }
    });
}

fn generation(rig: &Rig, role: Role) -> u64 {
    rig.session()
        .session_report()
        .links
        .into_iter()
        .find(|link| link.role == role && link.ready)
        .unwrap()
        .generation
        .unwrap()
}

#[test]
fn a_mirrored_heartbeat_uses_the_receiving_lens_connection() {
    let mut rig = connected();
    let right = generation(&rig, Role::G2Right);
    let original_left = generation(&rig, Role::G2Left);
    rig.session().disconnect(Role::G2Left).unwrap();
    rig.settle().unwrap();
    rig.advance(12_010).unwrap();
    let alone = rig.take_traffic();
    assert_eq!(alone.len(), 2);
    assert!(
        alone
            .iter()
            .all(|t| (t.role, t.generation) == (Role::G2Right, right))
    );

    rig.session().retry(Role::G2Left).unwrap();
    rig.settle().unwrap();
    let left = generation(&rig, Role::G2Left);
    assert!(left > original_left);
    rig.take_traffic();
    rig.advance(12_010).unwrap();
    let traffic = rig.take_traffic();
    let write = traffic
        .iter()
        .find(|t| t.role == Role::G2Right && t.direction == Direction::Outgoing)
        .unwrap();
    let replies: Vec<_> = traffic
        .iter()
        .filter(|t| t.direction == Direction::Incoming && t.at_ms == write.at_ms + 1)
        .map(|t| (t.role, t.generation))
        .collect();
    assert_eq!(replies.len(), 2);
    assert!(replies.contains(&(Role::G2Left, left)));
    assert!(replies.contains(&(Role::G2Right, right)));
}

#[test]
fn lost_links_can_be_replaced_without_an_explicit_disconnect() {
    for role in [Role::G2Left, Role::G2Right, Role::R1] {
        let mut rig = connected();
        let original = generation(&rig, role);
        rig.session()
            .report_transport_lost(role, original, "socket closed".into(), true)
            .unwrap();
        rig.settle().unwrap();
        let automatic = generation(&rig, role);
        assert!(automatic > original);
        rig.session()
            .report_disconnected(role, automatic, None)
            .unwrap();
        rig.settle().unwrap();
        rig.session().retry(role).unwrap();
        rig.settle().unwrap();
        assert!(generation(&rig, role) > automatic);
    }
}

#[test]
fn replies_in_flight_are_discarded_when_the_transport_closes() {
    let mut rig = connected();
    let right = generation(&rig, Role::G2Right);
    let ticket = submit(rig.session(), "brightness", r#"{"level":81}"#);
    let mut result = pin!(ticket.await_result());
    let mut cx = Context::from_waker(Waker::noop());
    rig.dispatch().unwrap();
    rig.session()
        .report_disconnected(Role::G2Right, right, None)
        .unwrap();
    rig.settle().unwrap();
    assert!(matches!(result.as_mut().poll(&mut cx), Poll::Ready(Ok(ack)) if !ack.ok));
    let [write] = rig.take_traffic().try_into().unwrap();
    assert_eq!(write.direction, Direction::Outgoing);
}

#[test]
fn advancing_an_hour_in_one_call_preserves_every_transfer() {
    let run = |steps| {
        let mut rig = connected();
        for level in 80..83 {
            submit(
                rig.session(),
                "brightness",
                &format!(r#"{{"level":{level}}}"#),
            );
        }
        for _ in 0..steps {
            rig.advance(3_600_000 / steps).unwrap();
        }
        rig.settle().unwrap();
        let traffic = rig.take_traffic();
        assert!(traffic.is_sorted_by_key(|transfer| transfer.at_ms));
        traffic
    };
    let hour = run(1u64);
    let minutes = run(60);
    let left = hour
        .iter()
        .filter(|t| t.direction == Direction::Outgoing && t.role == Role::G2Left)
        .count();
    assert_eq!(left, 720);
    assert_eq!(hour.len(), minutes.len());
    for (a, b) in hour.iter().zip(minutes) {
        assert_eq!(a, &b);
    }
}

#[test]
fn unbounded_advances_fail_before_submitting_pending_writes() {
    let mut rig = connected();
    submit(rig.session(), "brightness", r#"{"level":81}"#);
    assert!(matches!(
        rig.advance(86_400_001),
        Err(RigError::AdvanceTooLong)
    ));
    assert!(rig.take_traffic().is_empty());
    rig.settle().unwrap();
    assert_eq!(rig.session().device_settings().brightness, Some(81));
}

#[test]
fn a_mismatched_peer_does_not_block_a_valid_selection() {
    let mut rig = Rig::new();
    let right = Role::G2Right;
    rig.session()
        .connect(right, PeerId::G2L.as_str().into())
        .unwrap();
    rig.session()
        .connect(Role::R1, PeerId::R1.as_str().into())
        .unwrap();
    assert!(matches!(rig.settle(), Err(RigError::PeerMismatch { .. })));
    rig.settle().unwrap();
    let ring = generation(&rig, Role::R1);
    rig.session()
        .connect(right, PeerId::G2R.as_str().into())
        .unwrap();
    rig.settle().unwrap();
    assert!(generation(&rig, right) > 1);
    assert_eq!(generation(&rig, Role::R1), ring);
}

#[test]
fn a_burst_of_left_writes_cannot_starve_an_unrelated_setting() {
    let mut rig = connected();
    for id in 0..1024 {
        let heartbeat = [8, 14, 16, 1 + (id % 127) as u8, 106, 2, 8, 0];
        let bytes = frame::encode_single(
            &heartbeat,
            128,
            0,
            247,
            128 + (id / 127) as u8,
            frame::PHONE_SOURCE,
            frame::PHONE_DEST,
        )
        .unwrap();
        rig.session()
            .send_raw(Role::G2Left, G2_CONTROL_WRITE.into(), bytes, false)
            .unwrap();
    }
    let ticket = submit(rig.session(), "brightness", r#"{"level":81}"#);
    let mut result = pin!(ticket.await_result());
    let mut cx = Context::from_waker(Waker::noop());
    rig.settle().unwrap();
    assert!(matches!(result.as_mut().poll(&mut cx), Poll::Ready(Ok(ack)) if ack.ok));
    assert_eq!(rig.session().device_settings().brightness, Some(81));
}
