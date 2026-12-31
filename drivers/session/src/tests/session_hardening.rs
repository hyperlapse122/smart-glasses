use super::*;

const RIGHT: DeviceRole = DeviceRole::G2Right;
const LEFT: DeviceRole = DeviceRole::G2Left;

#[test]
fn magic_exhaustion_is_retryable_and_only_the_released_id_can_be_reused() {
    let mut held = std::collections::HashSet::new();
    let mut last = 0;
    for _ in 1..=255 {
        last = next_available_magic(last, |m| held.contains(&m)).unwrap();
        assert_ne!(last, 0);
        assert!(held.insert(last));
    }
    for start in [0, 42, last] {
        let error = next_available_magic(start, |m| held.contains(&m)).unwrap_err();
        assert!(matches!(
            error,
            SdkError::G2MagicExhausted { retryable: true }
        ));
        assert!(error.to_string().starts_with("g2_magic_exhausted"));
    }
    assert!(held.remove(&42));
    let next = next_available_magic(last, |m| held.contains(&m)).unwrap();
    assert_eq!(next, 42);
    assert_eq!(
        next_available_magic(next, |m| held.contains(&m)).unwrap(),
        42
    );
}

#[test]
fn translation_reports_saturation_before_writing_and_recovers_when_an_id_is_free() {
    let (session, _) = ready();
    let action = "action.glassapps.g2-translate-control";
    let payload = serde_json::json!({"command": 1});
    let held = (1..=u8::MAX).collect::<std::collections::HashSet<_>>();
    let failure = session
        .inner
        .lock()
        .unwrap()
        .translate_with_allocator(action, &payload, |state| {
            next_available_magic(state.magic, |m| held.contains(&m))
        })
        .unwrap_err();
    assert!(matches!(
        failure,
        SdkError::G2MagicExhausted { retryable: true }
    ));
    assert!(session.drain_effects().is_empty());
    let snapshot = session.snapshot();
    assert_eq!(snapshot.pending_app_service, None);
    assert_eq!(snapshot.translation.error, Some(failure.to_string()));
    assert_eq!(snapshot.error, snapshot.translation.error);
    assert!(!snapshot.translation.active);
    drop(held);
    session
        .perform_action(action.into(), payload.to_string())
        .unwrap();
    assert_ne!(magic(&write(&session)), 0);
    assert!(session.snapshot().translation.error.is_none());
}

#[test]
fn display_and_whitelist_writes_are_refused_while_every_magic_is_in_flight() {
    for (action, payload) in [
        (
            "action.console.g2-even-hub-show",
            r#"{"title":"Title","body":"Body"}"#,
        ),
        (
            "action.glassapps.g2-set-whitelist-disabled",
            r#"{"disabled":true}"#,
        ),
    ] {
        let (session, _) = ready();
        let notifications = || -> serde_json::Value {
            serde_json::from_str(&session.notification_snapshot_json()).unwrap()
        };
        session.drain_effects();
        session.inner.lock().unwrap().ai.all_magics_held = true;
        let failure = session
            .perform_action(action.into(), payload.into())
            .unwrap_err();
        assert!(matches!(
            failure,
            SdkError::G2MagicExhausted { retryable: true }
        ));
        assert!(session.drain_effects().is_empty(), "{action}");
        let progress = session.snapshot().action;
        assert_eq!(progress.phase, ActionPhase::Failed);
        assert_eq!(progress.action_id, action);
        assert_eq!(progress.error, Some(failure.to_string()));
        assert_eq!(notifications()["whitelistDisabled"], false);
        assert!(
            session
                .session_log()
                .iter()
                .any(|entry| entry.label == "g2_magic_exhausted"),
            "{action}"
        );

        session.inner.lock().unwrap().ai.all_magics_held = false;
        session
            .perform_action(action.into(), payload.into())
            .unwrap();
        let writes = session.drain_effects();
        assert!(!writes.is_empty(), "{action}");
        assert!(writes.iter().all(|e| e.kind == EffectKind::Write));
    }
}

#[test]
fn magic_allocator_checks_both_lens_owners_and_reuses_ids_after_their_release() {
    let session = CompanionSession::new();
    let mut state = session.inner.lock().unwrap();
    state.links[0].pending = Some(Pending::Setting { magic: 255 });
    state.links[1].pending = Some(Pending::G2 {
        command: 1,
        magic: 1,
    });
    state.magic = 254;
    assert_eq!(state.next_magic().unwrap(), 2);
    state.links[1].pending = None;
    state.magic = 254;
    assert_eq!(state.next_magic().unwrap(), 1);
    state.links[0].pending = None;
    state.magic = 254;
    assert_eq!(state.next_magic().unwrap(), 255);
}

fn handshake(s: &CompanionSession, generation: u64, time: i64) {
    for body in [&[][..], &[], &[], &[8, 1]] {
        reply_g2(s, generation, write(s), body, time);
    }
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);
    assert!(!s.snapshot().reconnect_pending);
}

fn expect_connect(s: &CompanionSession, previous: u64) -> u64 {
    let effects = s.drain_effects();
    assert_eq!(effects.len(), 1, "{effects:?}");
    let effect = &effects[0];
    assert_eq!(effect.kind, EffectKind::Connect);
    assert_eq!(effect.device_id, "peer");
    assert_ne!(effect.generation, previous);
    assert_eq!(effect.role, Some(RIGHT));
    assert!(s.snapshot().reconnect_pending);
    effect.generation
}

fn ready() -> (CompanionSession, u64) {
    let (s, generation) = connected(RIGHT);
    handshake(&s, generation, 100);
    (s, generation)
}

fn lost() -> (CompanionSession, u64) {
    let (s, original) = ready();
    s.report_transport_lost(RIGHT, original, "bridge closed".into(), true)
        .unwrap();
    let generation = expect_connect(&s, original);
    (s, generation)
}

fn connect_and_subscribe(s: &CompanionSession, generation: u64) {
    s.report_connected(RIGHT, generation, 247).unwrap();
    for characteristic in [G2_NOTIFY, G2_FILE_NOTIFY] {
        let effects = s.drain_effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].kind, EffectKind::Subscribe);
        assert_eq!(effects[0].characteristic, characteristic);
        s.report_subscribed(RIGHT, generation, None).unwrap();
    }
}

#[test]
fn recovery_respects_backoff_through_connection_and_subscription_loss() {
    for subscription_loss in [false, true] {
        let (s, first) = lost();
        s.report_disconnected(RIGHT, first, Some("refused".into()))
            .unwrap();
        s.tick(1099).unwrap();
        s.report_connected(RIGHT, first, 247).unwrap();
        assert!(s.drain_effects().is_empty());
        s.tick(1100).unwrap();
        let second = expect_connect(&s, first);
        if subscription_loss {
            s.report_connected(RIGHT, second, 247).unwrap();
            assert_eq!(s.drain_effects()[0].kind, EffectKind::Subscribe);
            s.report_transport_lost(RIGHT, second, "lost while subscribing".into(), true)
                .unwrap();
            s.report_subscribed(RIGHT, second, Some("stale".into()))
                .unwrap();
        } else {
            s.report_disconnected(RIGHT, second, Some("refused".into()))
                .unwrap();
        }
        s.tick(4099).unwrap();
        assert!(s.drain_effects().is_empty());
        s.tick(4100).unwrap();
        let third = expect_connect(&s, second);
        connect_and_subscribe(&s, third);
        handshake(&s, third, 4200);
        assert!(s.snapshot().error.is_none());
        s.report_disconnected(RIGHT, second, Some("late".into()))
            .unwrap();
        s.tick(20_100).unwrap();
        assert!(
            s.drain_effects()
                .iter()
                .all(|e| e.kind != EffectKind::Connect)
        );
        assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);
    }
}

#[test]
fn permanent_refusal_is_bounded_to_four_attempts() {
    let (s, mut generation) = lost();
    for next in [1100, 4100, 12100] {
        s.report_transport_lost(RIGHT, generation, "refused".into(), true)
            .unwrap();
        s.tick(next - 1).unwrap();
        assert!(s.drain_effects().is_empty());
        s.tick(next).unwrap();
        generation = expect_connect(&s, generation);
    }
    s.report_transport_lost(RIGHT, generation, "refused".into(), true)
        .unwrap();
    s.tick(120_100).unwrap();
    assert!(!s.snapshot().reconnect_pending);
    assert!(s.drain_effects().is_empty());
    let link = &s.snapshot().links[0];
    assert_eq!(link.phase, LinkPhase::Failed);
    assert_eq!(link.error.as_deref(), Some("refused"));
}

#[test]
fn explicit_close_supersedes_queued_connection_and_delayed_recovery() {
    for delay in [false, true] {
        let (s, original) = ready();
        s.report_transport_lost(RIGHT, original, "lost".into(), true)
            .unwrap();
        if delay {
            let first = expect_connect(&s, original);
            s.report_disconnected(RIGHT, first, Some("refused".into()))
                .unwrap();
            s.tick(600).unwrap();
        }
        s.disconnect(RIGHT).unwrap();
        s.tick(120_100).unwrap();
        assert!(
            s.drain_effects()
                .iter()
                .all(|e| e.kind == EffectKind::Disconnect)
        );
        assert_eq!(s.snapshot().links[0].phase, LinkPhase::Idle);
        assert!(!s.snapshot().reconnect_pending);
    }
}

#[test]
fn shutdown_and_manual_replacement_cancel_recovery() {
    let (s, first) = lost();
    s.report_disconnected(RIGHT, first, Some("failed".into()))
        .unwrap();
    s.connect(RIGHT, "replacement".into()).unwrap();
    let effects = s.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].device_id, "replacement");
    s.tick(120_100).unwrap();
    assert!(s.drain_effects().is_empty());
    assert!(!s.snapshot().reconnect_pending);

    let (s, first) = lost();
    s.report_disconnected(RIGHT, first, Some("failed".into()))
        .unwrap();
    s.shutdown();
    assert!(s.tick(120_100).is_err());
    assert!(
        s.drain_effects()
            .iter()
            .all(|e| e.kind == EffectKind::Disconnect)
    );
    assert!(!s.snapshot().reconnect_pending);
    assert!(s.connect(LEFT, "ignored".into()).is_err());
}

#[test]
fn non_retryable_close_never_reopens_a_socket() {
    for (reason, retryable) in [
        ("connection_closed", true),
        ("connection_closed: Bridge disconnected (1011)", true),
        ("disconnected", true),
        ("connection_closed", false),
        ("socket_closed", false),
    ] {
        let (s, generation) = ready();
        s.report_transport_lost(RIGHT, generation, reason.into(), retryable)
            .unwrap();
        s.tick(120_100).unwrap();
        assert!(s.drain_effects().is_empty());
        assert!(!s.snapshot().reconnect_pending);
        assert_eq!(s.snapshot().links[0].phase, LinkPhase::Failed);
    }
}

#[test]
fn subscription_failure_releases_link_exactly_once_and_allows_retry() {
    let (s, generation) = lost();
    s.report_connected(RIGHT, generation, 247).unwrap();
    s.drain_effects();
    s.report_subscribed(RIGHT, generation, Some("setup failed".into()))
        .unwrap();
    let effects = s.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Disconnect);
    assert_eq!(effects[0].generation, generation);
    s.report_disconnected(RIGHT, generation, None).unwrap();
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Failed);
    s.retry(RIGHT).unwrap();
    let second = s.drain_effects()[0].generation;
    connect_and_subscribe(&s, second);
    s.report_subscribed(RIGHT, generation, Some("late".into()))
        .unwrap();
    handshake(&s, second, 1300);
}

fn magic(effect: &TransportEffect) -> u8 {
    let packet = g2::parse_frame(&effect.data).unwrap();
    get_varint(&parse_fields(&packet.payload).unwrap(), 2).unwrap() as u8
}

fn inbound(
    s: &CompanionSession,
    role: DeviceRole,
    generation: u64,
    service: u8,
    payload: &[u8],
    time: i64,
) {
    for f in g2::encode_frame(payload, service, 0, 247, 4, 2, 1) {
        s.receive_notification(role, generation, G2_NOTIFY.into(), f, time)
            .unwrap();
    }
}

fn brightness(s: &CompanionSession, level: u8) -> Result<()> {
    s.perform_action(
        "action.settings.g2-set-brightness".into(),
        format!("{{\"level\":{level},\"auto\":false}}"),
    )
}

fn ready_with_brightness() -> (CompanionSession, u64) {
    let (s, generation) = connected(RIGHT);
    for body in [&[][..], &[], &[], &[8, 1, 16, 60]] {
        reply_g2(&s, generation, write(&s), body, 100);
    }
    assert_eq!(s.device_settings().brightness, Some(60));
    s.drain_events();
    (s, generation)
}

fn send_time(s: &CompanionSession) -> Result<()> {
    s.perform_action("action.dashboard.g2-send-time-sync".into(), "{}".into())
}

#[test]
fn wrong_magic_time_is_observable_but_does_not_complete_a_sync() {
    let (s, generation) = ready();
    s.drain_events();
    send_time(&s).unwrap();
    let request = write(&s);
    let wrong = magic(&request).wrapping_add(1);
    s.tick(100).unwrap();
    let payload = package(128, wrong, 128, &[24, 0]);
    inbound(&s, RIGHT, generation, 0x80, &payload, 101);
    let events = s.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload, payload);
    assert!(!s.snapshot().links[0].time_synced);
    assert!(matches!(
        s.inner.lock().unwrap().links[0].pending,
        Some(Pending::G2 { command: 128, .. })
    ));
    s.tick(10100).unwrap();
    let snap = s.snapshot();
    assert!(snap.links[0].authenticated);
    assert!(!snap.links[0].time_synced);
    assert!(
        snap.links[0]
            .error
            .as_deref()
            .unwrap()
            .contains("Timed out")
    );
    assert_eq!(snap.links[0].error, snap.error);
}

#[test]
fn manual_time_success_does_not_start_a_new_handshake_or_overwrite_settings() {
    let (s, generation) = ready_with_brightness();
    send_time(&s).unwrap();
    reply_g2(&s, generation, write(&s), &[], 201);
    assert!(s.snapshot().links[0].time_synced);
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);
    assert!(s.drain_effects().is_empty());
    brightness(&s, 80).unwrap();
    let setting = write(&s);
    assert!(send_time(&s).is_err());
    assert!(s.drain_effects().is_empty());
    assert!(s.device_settings().pending);
    inbound(
        &s,
        RIGHT,
        generation,
        9,
        &package(4, 99, 6, &[8, magic(&setting), 16, 0]),
        202,
    );
    assert_eq!(s.device_settings().brightness, Some(80));
}

#[test]
fn late_auth_denial_is_observable_but_cannot_fail_the_second_attempt() {
    let (s, generation) = connected(RIGHT);
    let first = write(&s);
    s.tick(100).unwrap();
    s.tick(10100).unwrap();
    let second = write(&s);
    assert_ne!(magic(&first), magic(&second));
    reply_g2(&s, generation, first, &[24, 9], 10101);
    assert!(!s.snapshot().links[0].authenticated);
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Authenticating);
    let received = s.drain_events();
    let fields = parse_fields(&received[0].payload).unwrap();
    assert_eq!(
        get_varint(&parse_fields(get_bytes(&fields, 3).unwrap()).unwrap(), 3),
        Some(9)
    );
    reply_g2(&s, generation, second, &[24, 0], 10102);
    for _ in 0..3 {
        reply_g2(&s, generation, write(&s), &[], 10103);
    }
    let snap = s.snapshot();
    assert!(snap.links[0].authenticated);
    assert_eq!(snap.links[0].phase, LinkPhase::Ready);
    assert!(snap.error.is_none());
}

#[test]
fn wrong_config_report_cannot_publish_battery_brightness_or_firmware() {
    let (s, generation) = connected(RIGHT);
    for _ in 0..3 {
        reply_g2(&s, generation, write(&s), &[], 100);
    }
    let query = write(&s);
    let report = package(
        2,
        magic(&query) + 1,
        4,
        b"\x10\x2a\x60\x21\x2a\x059.9.9\x32\x058.8.8",
    );
    s.tick(100).unwrap();
    inbound(&s, RIGHT, generation, 9, &report, 101);
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Configuring);
    assert_eq!(s.drain_events().last().unwrap().payload, report);
    s.tick(10100).unwrap();
    let observed = s.device_settings();
    assert!(observed.brightness.is_none() && observed.battery.is_none());
    assert!(observed.firmware_left.is_none() && observed.firmware_right.is_none());
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Failed);
    assert!(s.snapshot().error.unwrap().contains("Timed out"));
}

#[test]
fn wrong_id_and_matching_left_ack_both_leave_the_right_request_pending_until_timeout() {
    for left in [false, true] {
        let (s, generation) = ready_with_brightness();
        let (role, src_generation) = if left {
            s.connect(LEFT, "left".into()).unwrap();
            let left_generation = s.drain_effects()[0].generation;
            s.report_connected(LEFT, left_generation, 247).unwrap();
            for _ in 0..2 {
                assert_eq!(s.drain_effects()[0].kind, EffectKind::Subscribe);
                s.report_subscribed(LEFT, left_generation, None).unwrap();
            }
            (LEFT, left_generation)
        } else {
            (RIGHT, generation)
        };
        brightness(&s, if left { 90 } else { 88 }).unwrap();
        let package_id = magic(&write(&s));
        s.tick(100).unwrap();
        let ack = package(
            4,
            99,
            6,
            &[
                8,
                if left { package_id } else { package_id + 1 },
                16,
                u8::from(left),
            ],
        );
        inbound(&s, role, src_generation, 9, &ack, 103);
        let events = s.drain_events();
        assert_eq!(events[0].role, role);
        assert_eq!(events[0].payload, ack);
        let state = s.device_settings();
        assert!(state.pending && state.last_ack.is_none());
        assert_eq!(state.brightness, Some(60));
        assert!(s.snapshot().error.is_none());
        s.tick(10100).unwrap();
        let state = s.device_settings();
        assert!(!state.pending);
        assert_eq!(state.brightness, Some(60));
        let receipt = state.last_ack.unwrap();
        assert!(!receipt.ok);
        assert!(receipt.error.as_deref().unwrap().contains("Timed out"));
        assert_eq!(s.snapshot().error, receipt.error);
        assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);
        brightness(&s, 78).unwrap();
        let id = magic(&write(&s));
        inbound(
            &s,
            RIGHT,
            generation,
            9,
            &package(4, 98, 6, &[8, id, 16, 0]),
            10101,
        );
        let state = s.device_settings();
        assert!(state.last_ack.unwrap().ok && !state.pending);
        assert_eq!(state.brightness, Some(78));
        assert!(s.snapshot().error.is_none());
    }
}

#[test]
fn sixty_four_setting_changes_do_not_overwrite_the_first_pending_command() {
    let (s, _) = ready_with_brightness();
    let mut busy = 0;
    for level in 2..66 {
        if let Err(error) = brightness(&s, level) {
            assert!(error.to_string().contains("operation_busy"));
            busy += 1;
        }
    }
    assert_eq!(busy, 63);
    assert_eq!(s.device_settings().busy_rejections, busy);
    assert!(s.device_settings().pending);
    assert!(!s.device_settings().last_ack.unwrap().ok);
    assert!(s.snapshot().error.unwrap().contains("operation_busy"));
    let effect = write(&s);
    assert_eq!(g2::parse_frame(&effect.data).unwrap().sid, 9);
    s.disconnect(RIGHT).unwrap();
    assert_eq!(s.drain_effects()[0].kind, EffectKind::Disconnect);
    assert!(!s.device_settings().pending);
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Idle);
    assert!(s.snapshot().error.is_none());
    s.connect(RIGHT, "peer".into()).unwrap();
    let second = s.drain_effects()[0].generation;
    connect_and_subscribe(&s, second);
    handshake(&s, second, 200);
    brightness(&s, 77).unwrap();
    let id = magic(&write(&s));
    inbound(
        &s,
        RIGHT,
        second,
        9,
        &package(4, 100, 6, &[8, id, 16, 0]),
        201,
    );
    let state = s.device_settings();
    assert!(!state.pending && state.last_ack.unwrap().ok);
    assert_eq!(state.brightness, Some(77));
    assert!(s.snapshot().error.is_none());
}

#[test]
fn failed_effect_makes_its_exact_request_id_available_again() {
    let (s, generation) = ready();
    s.perform_action(
        "action.glassapps.g2-translate-control".into(),
        r#"{"command":1}"#.into(),
    )
    .unwrap();
    let effect = write(&s);
    let request = magic(&effect);
    assert_ne!(request, 0);
    {
        let mut state = s.inner.lock().unwrap();
        state.magic = request - 1;
        assert_ne!(state.next_magic().unwrap(), request);
    }
    s.report_effect_result(effect.effect_id, generation, Some("write exploded".into()))
        .unwrap();
    assert_eq!(s.snapshot().error.as_deref(), Some("write exploded"));
    let mut state = s.inner.lock().unwrap();
    state.magic = request - 1;
    assert_eq!(state.next_magic().unwrap(), request);
}

/// Ticks at `now` until only later work is left, as a platform clock does.
fn settle(s: &CompanionSession, now: i64) {
    for _ in 0..4 {
        s.tick(now).unwrap();
        if s.next_deadline_ms().is_none_or(|next| next > now) {
            return;
        }
    }
    panic!("the clock spins at {now}");
}

/// Ticks one millisecond before each announced deadline and then at it.
fn next_work(s: &CompanionSession) -> (i64, Vec<TransportEffect>) {
    let due = s.next_deadline_ms().expect("a running timer");
    s.tick(due - 1).unwrap();
    assert!(
        s.drain_effects().is_empty(),
        "work before the deadline {due}"
    );
    assert_eq!(s.next_deadline_ms(), Some(due));
    s.tick(due).unwrap();
    let effects = s.drain_effects();
    settle(s, due);
    (due, effects)
}

#[test]
fn deadline_names_each_wait_and_nothing_happens_before_it() {
    let idle = CompanionSession::new();
    assert_eq!(idle.next_deadline_ms(), None);

    let (s, generation) = ready_with_brightness();
    settle(&s, 100);
    // The bridge heartbeat is the only timer of an idle right lens.
    let (due, effects) = next_work(&s);
    assert_eq!((due, effects.len()), (12_100, 1));
    assert_eq!(effects[0].kind, EffectKind::Write);
    s.report_effect_result(effects[0].effect_id, generation, None)
        .unwrap();

    // A request started now moves the deadline forward.
    brightness(&s, 70).unwrap();
    write(&s);
    settle(&s, 12_200);
    let (due, _) = next_work(&s);
    assert_eq!(due, 22_200);
    assert!(s.snapshot().error.unwrap().contains("Timed out"));

    // A lost socket waits its own delays between attempts.
    s.report_transport_lost(RIGHT, generation, "socket_closed".into(), true)
        .unwrap();
    let first = expect_connect(&s, generation);
    s.report_disconnected(RIGHT, first, Some("refused".into()))
        .unwrap();
    settle(&s, 22_200);
    let (due, effects) = next_work(&s);
    assert_eq!((due, effects[0].kind), (23_200, EffectKind::Connect));
    s.disconnect(RIGHT).unwrap();
    s.drain_effects();
    settle(&s, 23_300);
    assert_eq!(s.next_deadline_ms(), None);
    s.shutdown();
    assert_eq!(s.next_deadline_ms(), None);
}

#[test]
fn a_canceled_wait_no_longer_sets_the_deadline() {
    let (s, _) = ready();
    settle(&s, 1_000);
    let start = "action.glassapps.g2-navigation-start";
    s.perform_action(start.into(), r#"{"destination":"Seoul Station"}"#.into())
        .unwrap();
    s.drain_effects();
    settle(&s, 1_000);
    assert!(s.next_deadline_ms().unwrap() < 12_100);
    s.disconnect(RIGHT).unwrap();
    settle(&s, 1_000);
    assert_eq!(s.next_deadline_ms(), None);
}
