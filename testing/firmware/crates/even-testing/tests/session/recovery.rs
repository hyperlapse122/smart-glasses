//! Firmware proof for the adapter's recovery after a shared socket is lost.
use super::*;
use std::net::Shutdown;

fn matrix_phone() -> (Emulator, Phone, tempfile::TempDir) {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".cache/odd-realities/firmware")
        });
    let g2 = std::env::var("EVEN_TEST_G2_VERSION").unwrap_or_else(|_| "2.5.0.14".into());
    let r1 = std::env::var("EVEN_TEST_R1_VERSION").unwrap_or_else(|_| "2.5.0.0005".into());
    assert!(["2.5.0.14", "2.5.1.12"].contains(&g2.as_str()));
    assert!(["2.5.0.0005", "2.5.1.0007"].contains(&r1.as_str()));
    let storage = tempfile::tempdir().unwrap();
    let (host, phone) = configured_phone(json!({
        "g2DualFirmware":true,
        "g2Bundle": cache.join("g2").join(&g2).join("bundle.bin"),
        "r1App": cache.join("r1").join(&r1).join("application.bin"),
        "r1Dat": cache.join("r1").join(&r1).join("application.dat"),
        "storageDir": storage.path(),
    }));
    (host, phone, storage)
}

#[test]
#[ignore = "requires Renode and both G2 and R1 firmware"]
fn socket_loss_then_adapter_retry_restores_three_roles_and_brightness() {
    run_socket_recovery(false);
}

#[test]
#[ignore = "requires Renode and both G2 and R1 firmware"]
fn socket_loss_requests_automatic_retry_for_three_roles() {
    run_socket_recovery(true);
}

#[test]
#[ignore = "requires Renode and both original firmware bundles"]
fn three_peer_handshake_exposes_only_redacted_status_diagnostics() {
    let (host, mut phone, _storage) = matrix_phone();
    phone.deadline = Instant::now() + Duration::from_secs(300);
    for device in phone.session.snapshot().devices {
        phone
            .session
            .connect(device.role, device.device_id)
            .unwrap();
    }
    loop {
        phone.dispatch();
        if phone
            .session
            .snapshot()
            .links
            .iter()
            .all(|link| link.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    let logs = phone.session.session_diagnostics();
    for label in [
        "G2_AUTH_TX",
        "G2_AUTH_RX",
        "G2_PIPE_ROLE_TX",
        "G2_PIPE_ROLE_RX",
        "G2_TIME_SYNC_TX",
        "G2_TIME_SYNC_RX",
        "G2_CFG_REQUEST_TX",
        "G2_CFG_REPORT_RX",
        "R1_PAIR_AUTH_TX",
        "R1_PAIR_AUTH_RX",
        "R1_TIME_SYNC_TX",
        "R1_TIME_SYNC_RX",
    ] {
        assert!(
            logs.iter().any(|entry| entry.label == label
                && entry.hex == "[redacted]"
                && entry.byte_count > 0
                && entry.fragment_count > 0),
            "missing {label}"
        );
    }
    assert!(logs.iter().all(|entry| entry.hex == "[redacted]"));
    phone
        .session
        .perform_action("action.console.clear-logs".into(), "{}".into())
        .unwrap();
    assert!(phone.session.session_diagnostics().is_empty());
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and original R1 firmware"]
fn r1_health_checks_firmware_and_waits_for_real_write_completion() {
    use even_sdk::R1ActionPhase;
    let (host, mut phone) = live_phone();
    phone.deadline = Instant::now() + Duration::from_secs(300);
    let ring = phone
        .session
        .snapshot()
        .devices
        .into_iter()
        .find(|d| d.role == Role::R1)
        .unwrap();
    phone.session.connect(Role::R1, ring.device_id).unwrap();
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[2].phase == LinkPhase::Ready {
            break;
        }
        phone.receive();
    }
    let cursor: u64 = host
        .command("last_event_seq".into(), "{}".into())
        .unwrap()
        .parse()
        .unwrap();
    for action in [
        "action.glassapps.r1-health-heart-rate-test",
        "action.glassapps.r1-health-force-awake-sleep",
    ] {
        phone
            .session
            .perform_action(action.into(), "{}".into())
            .unwrap();
        loop {
            phone.dispatch();
            let status = phone.session.snapshot().r1_action;
            match status.phase {
                R1ActionPhase::Succeeded => break,
                R1ActionPhase::Failed | R1ActionPhase::Cancelled => {
                    panic!("{action}: {:?}", status.error)
                }
                _ => {
                    phone.receive();
                }
            }
        }
    }
    let wire: Value = serde_json::from_str(
        &host
            .command(
                "events".into(),
                json!({"since":cursor,"limit":20000}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    let mut commands = Vec::new();
    for e in wire.as_array().unwrap() {
        if e["kind"] != "wire_in" || e["data"]["peer"] != "r1" {
            continue;
        }
        let bytes =
            even_emulator_core::util::hex_to_bytes(e["data"]["hex"].as_str().unwrap()).unwrap();
        if let Ok(frame) =
            even_emulator_core::r1::frame::decode_frame_struct(&bytes, None, true, true)
        {
            commands.push((frame.module, frame.cmd, frame.sub, frame.status));
        }
    }
    assert!(commands.contains(&(1, 0, 2, 0)), "{commands:?}");
    assert!(commands.contains(&(2, 1, 4, 2)), "{commands:?}");
    assert!(commands.contains(&(2, 6, 2, 2)), "{commands:?}");
}

#[test]
#[ignore = "requires Renode and both G2 and R1 firmware"]
fn simultaneous_settings_queue_until_each_firmware_echo_and_keep_ring_ready() {
    let (host, mut phone, _storage) = matrix_phone();
    phone.deadline = Instant::now() + Duration::from_secs(600);
    for d in phone.session.snapshot().devices {
        phone.session.connect(d.role, d.device_id).unwrap();
    }
    loop {
        phone.dispatch();
        if phone
            .session
            .snapshot()
            .links
            .iter()
            .all(|link| link.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    let initial: HashMap<_, _> = phone
        .session
        .snapshot()
        .links
        .into_iter()
        .map(|l| (l.role, l.generation))
        .collect();
    let settings = phone.session.device_settings();
    let g2_version = std::env::var("EVEN_TEST_G2_VERSION").unwrap_or_else(|_| "2.5.0.14".into());
    let r1_version = std::env::var("EVEN_TEST_R1_VERSION").unwrap_or_else(|_| "2.5.0.0005".into());
    assert_eq!(settings.brightness, Some(50));
    assert_eq!(settings.firmware_left.as_deref(), Some(g2_version.as_str()));
    assert_eq!(
        settings.firmware_right.as_deref(),
        Some(g2_version.as_str())
    );
    assert_eq!(settings.silent_mode, None);
    assert_eq!(settings.wear_detection, None);
    let device: Value =
        serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
    assert_eq!(device["r1"]["firmware"]["version"], r1_version);
    let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
        .as_u64()
        .unwrap();
    phone.request(json!({"type":"wait_clock","untilMs":now+1000}));
    phone.dispatch();
    let proof: Value = serde_json::from_str(
        &host
            .command(
                "verify_exchange".into(),
                json!({"unixSec":1781900000,"settings":false}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        proof["g2TimeSync"],
        json!({"timestamp":1781900000,"timezone":36})
    );
    assert_eq!(
        proof["r1TimeSync"],
        json!({"unixSec":1781900000,"timezoneHours":9})
    );
    phone
        .session
        .enqueue_action(
            "action.settings.g2-set-wear-detection".into(),
            json!({"enabled":true}).to_string(),
        )
        .unwrap();
    for _ in 0..100 {
        phone.dispatch();
        let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
            .as_u64()
            .unwrap();
        phone.request(json!({"type":"wait_clock","untilMs":now+500}));
        phone.dispatch();
        if !phone.session.device_settings().pending {
            break;
        }
    }
    assert_eq!(phone.session.device_settings().wear_detection, Some(true));
    let cursor: u64 = host
        .command("last_event_seq".into(), "{}".into())
        .unwrap()
        .parse()
        .unwrap();
    let mut tickets = Vec::new();
    for (action, payload) in [
        ("action.settings.g2-set-brightness", json!({"level":81})),
        (
            "action.settings.g2-set-silent-mode",
            json!({"enabled":true}),
        ),
        (
            "action.settings.g2-set-wear-detection",
            json!({"enabled":false}),
        ),
    ] {
        tickets.push(
            phone
                .session
                .submit_setting(action.into(), payload.to_string())
                .unwrap(),
        );
    }
    let mut futures: Vec<_> = tickets
        .iter()
        .map(|ticket| Box::pin(ticket.await_result()))
        .collect();
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    for future in &mut futures {
        assert!(std::future::Future::poll(future.as_mut(), &mut cx).is_pending());
    }
    phone
        .session
        .perform_action("action.console.ring-time-sync".into(), "{}".into())
        .unwrap();
    for _ in 0..100 {
        phone.dispatch();
        let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
            .as_u64()
            .unwrap();
        phone.request(json!({"type":"wait_clock","untilMs":now+500}));
        phone.dispatch();
        if !phone.session.device_settings().pending
            && phone.session.snapshot().links[2].phase == LinkPhase::Ready
        {
            break;
        }
    }
    let settings = phone.session.device_settings();
    assert!(!settings.pending, "{settings:?}");
    assert_eq!(
        (
            settings.brightness,
            settings.silent_mode,
            settings.wear_detection
        ),
        (Some(81), Some(true), Some(false))
    );
    assert!(settings.last_ack.as_ref().is_some_and(|ack| ack.ok));
    let diagnostics = phone.session.session_diagnostics();
    for label in [
        "G2_BRIGHTNESS_TX",
        "G2_SILENT_TX",
        "G2_WEAR_TX",
        "G2_SETTING_INFO_RX",
    ] {
        assert!(
            diagnostics.iter().any(|entry| entry.label == label
                && entry.hex == "[redacted]"
                && entry.byte_count > 0
                && entry.fragment_count > 0),
            "missing {label}"
        );
    }
    for (future, label) in
        futures
            .iter_mut()
            .zip(["G2_BRIGHTNESS_TX", "G2_SILENT_TX", "G2_WEAR_TX"])
    {
        let std::task::Poll::Ready(Ok(ack)) = std::future::Future::poll(future.as_mut(), &mut cx)
        else {
            panic!("missing individual ACK for {label}")
        };
        assert!(ack.ok, "{ack:?}");
        assert_eq!(ack.label, label);
    }
    assert!(phone.session.snapshot().error.is_none());
    for link in phone.session.snapshot().links {
        assert_eq!(link.generation, initial[&link.role]);
    }
    let trace: Vec<Value> = serde_json::from_str(
        &host
            .command(
                "events".into(),
                json!({"since":cursor,"limit":20000}).to_string(),
            )
            .unwrap(),
    )
    .unwrap();
    let mut writes = Vec::new();
    let mut replies = Vec::new();
    for event in trace {
        if event["data"]["peer"] != "g2_r"
            || (event["kind"] != "wire_in" && event["kind"] != "wire_out")
        {
            continue;
        }
        let Some(hex) = event["data"]["hex"].as_str() else {
            continue;
        };
        let bytes = even_emulator_core::util::hex_to_bytes(hex).unwrap();
        let Ok(frame) = even_emulator_core::g2::frame::parse_frame(&bytes) else {
            continue;
        };
        if frame.sid != 9 {
            continue;
        }
        let packet = even_emulator_core::proto::decode_message(
            &frame.payload,
            None,
            even_emulator_core::proto::schema(),
            false,
        )
        .unwrap();
        if let (Some(magic), Some(body)) = (packet["2"].as_u64(), packet["3"].as_str()) {
            if event["kind"] == "wire_in" {
                writes.push((magic, body.to_owned()));
            } else {
                replies.push((magic, body.to_owned()));
            }
        }
    }
    for (body, echoed_body) in [
        ("0a0408011051", "0a021051"),
        ("32020801", "32020801"),
        ("2a020800", "2a00"),
    ] {
        let matching: Vec<_> = writes
            .iter()
            .filter(|(_, value)| value.eq_ignore_ascii_case(body))
            .collect();
        assert_eq!(matching.len(), 1, "{writes:?}");
        assert!(
            replies
                .iter()
                .any(|(magic, value)| *magic == matching[0].0
                    && value.eq_ignore_ascii_case(echoed_body)),
            "missing firmware echo for {body}: {replies:?}"
        );
    }
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and original dual G2/R1 firmware"]
fn cancelled_inflight_left_connection_does_not_revive_on_late_bridge_response() {
    let (host, mut phone, _storage) = matrix_phone();
    phone.deadline = Instant::now() + Duration::from_secs(600);
    let device = phone
        .session
        .snapshot()
        .devices
        .into_iter()
        .find(|d| d.role == Role::G2Left)
        .unwrap();
    for discovered in phone.session.snapshot().devices {
        phone
            .session
            .connect(discovered.role, discovered.device_id)
            .unwrap();
    }
    loop {
        phone.dispatch();
        if phone
            .session
            .snapshot()
            .links
            .iter()
            .all(|link| link.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    let old_right = phone.session.snapshot().links[0].generation;
    phone.session.disconnect(Role::G2Right).unwrap();
    phone.dispatch();
    assert_eq!(phone.session.snapshot().links[0].phase, LinkPhase::Idle);
    assert_eq!(phone.session.snapshot().links[2].phase, LinkPhase::Ready);
    phone.session.retry(Role::G2Right).unwrap();
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[0].phase == LinkPhase::Ready {
            break;
        }
        phone.receive();
    }
    assert!(phone.session.snapshot().links[0].generation > old_right);
    assert!(phone.session.snapshot().links[0].authenticated);
    assert_eq!(phone.session.snapshot().links[2].phase, LinkPhase::Ready);
    phone.session.disconnect(Role::G2Left).unwrap();
    phone.dispatch();
    phone
        .session
        .connect(Role::G2Left, device.device_id.clone())
        .unwrap();
    let connect = phone
        .session
        .drain_effects()
        .into_iter()
        .find(|e| e.kind == EffectKind::Connect)
        .unwrap();
    phone.id += 1;
    let request_id = phone.id;
    phone
        .socket
        .send(Message::text(
            json!({"type":"connect","peer":connect.device_id,"requestId":request_id}).to_string(),
        ))
        .unwrap();
    phone.session.disconnect(Role::G2Left).unwrap();
    let cancelled_generation = phone.session.snapshot().links[1].generation;
    let response = loop {
        let response = phone.receive();
        if response["requestId"] == request_id {
            break response["result"].clone();
        }
    };
    phone
        .session
        .report_connected(
            Role::G2Left,
            connect.generation,
            response["mtu"].as_u64().unwrap() as u16,
        )
        .unwrap();
    let left = &phone.session.snapshot().links[1];
    assert_eq!(left.phase, LinkPhase::Idle);
    assert_eq!(left.generation, cancelled_generation);
    assert!(!left.authenticated);
    let stale_disconnect = phone.session.drain_effects();
    assert!(
        stale_disconnect
            .iter()
            .any(|e| e.kind == EffectKind::Disconnect && e.role == Some(Role::G2Left))
    );
    phone.request(json!({"type":"disconnect","connectionId":response["connectionId"]}));
    phone
        .session
        .connect(Role::G2Left, device.device_id)
        .unwrap();
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[1].phase == LinkPhase::Ready {
            break;
        }
        phone.receive();
    }
    assert!(phone.session.snapshot().links[1].generation > connect.generation);
    let first_left = phone.session.snapshot().links[1].generation;
    phone.session.disconnect(Role::G2Left).unwrap();
    phone.dispatch();
    phone.session.retry(Role::G2Left).unwrap();
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[1].phase == LinkPhase::Ready {
            break;
        }
        phone.receive();
    }
    assert!(phone.session.snapshot().links[1].generation > first_left);
    assert_eq!(phone.session.snapshot().links[2].phase, LinkPhase::Ready);
    let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
        .as_u64()
        .unwrap();
    phone.request(json!({"type":"wait_clock","untilMs":now+1000}));
    phone.dispatch();
    let device: Value =
        serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
    assert_eq!(device["g2"]["auth"], true);
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}

fn run_socket_recovery(automatic: bool) {
    let (host, mut phone, _storage) = matrix_phone();
    phone.deadline = Instant::now() + Duration::from_secs(600);
    for d in phone.session.snapshot().devices {
        phone.session.connect(d.role, d.device_id).unwrap();
    }
    loop {
        phone.dispatch();
        let snapshot = phone.session.snapshot();
        assert!(snapshot.error.is_none(), "{snapshot:?}");
        if snapshot.links.iter().all(|l| l.phase == LinkPhase::Ready) {
            break;
        }
        phone.receive();
    }
    let before = phone.connections.clone();
    let MaybeTlsStream::Plain(tcp) = phone.socket.get_mut() else {
        panic!("loopback socket must be plain")
    };
    tcp.shutdown(Shutdown::Both).unwrap();
    for (role, (_, generation)) in &before {
        if automatic {
            phone
                .session
                .report_transport_lost(*role, *generation, "socket closed".into(), true)
                .unwrap();
        } else {
            phone
                .session
                .report_disconnected(*role, *generation, Some("socket closed".into()))
                .unwrap();
        }
    }
    assert!(phone.session.snapshot().links.iter().all(|l| l.phase
        == if automatic {
            LinkPhase::Connecting
        } else {
            LinkPhase::Failed
        }));
    let startup: Value = serde_json::from_str(&host.start_bridge().unwrap()).unwrap();
    let url = format!(
        "{}?token={}",
        startup["url"].as_str().unwrap(),
        startup["token"].as_str().unwrap()
    );
    let (socket, _) = tungstenite::connect(url).unwrap();
    phone.socket = socket;
    if let MaybeTlsStream::Plain(tcp) = phone.socket.get_mut() {
        tcp.set_nodelay(true).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(100)))
            .unwrap();
    }
    phone.connections.clear();
    if !automatic {
        for role in [Role::G2Right, Role::G2Left, Role::R1] {
            phone.session.retry(role).unwrap();
        }
    }
    loop {
        phone.dispatch();
        let snapshot = phone.session.snapshot();
        assert!(snapshot.error.is_none(), "{snapshot:?}");
        if snapshot.links.iter().all(|l| l.phase == LinkPhase::Ready) {
            break;
        }
        phone.receive();
    }
    for link in phone.session.snapshot().links {
        assert!(link.generation > before[&link.role].1);
        if link.role != Role::G2Left {
            assert!(link.authenticated && link.time_synced);
        }
        phone
            .session
            .report_disconnected(
                link.role,
                before[&link.role].1,
                Some("late old socket".into()),
            )
            .unwrap();
    }
    assert!(
        phone
            .session
            .snapshot()
            .links
            .iter()
            .all(|l| l.phase == LinkPhase::Ready)
    );
    let cursor: u64 = host
        .command("last_event_seq".into(), "{}".into())
        .unwrap()
        .parse()
        .unwrap();
    phone
        .session
        .perform_action(
            "action.settings.g2-set-brightness".into(),
            json!({"level":42}).to_string(),
        )
        .unwrap();
    phone.dispatch();
    let mut changed = false;
    let mut echoed = false;
    for _ in 0..20 {
        let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
            .as_u64()
            .unwrap();
        phone.request(json!({"type":"wait_clock","untilMs":now+500}));
        phone.dispatch();
        let trace: Vec<Value> = serde_json::from_str(
            &host
                .command(
                    "events".into(),
                    json!({"since":cursor,"limit":20000}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        for event in trace {
            let sending = event["kind"] == "wire_in";
            if !sending && event["kind"] != "wire_out" {
                continue;
            }
            if event["data"]["peer"] != "g2_r" {
                continue;
            }
            let Some(hex) = event["data"]["hex"].as_str() else {
                continue;
            };
            let bytes = even_emulator_core::util::hex_to_bytes(hex).unwrap();
            let Ok(frame) = even_emulator_core::g2::frame::parse_frame(&bytes) else {
                continue;
            };
            if frame.sid != 9 {
                continue;
            }
            let top = even_emulator_core::proto::decode_message(
                &frame.payload,
                None,
                even_emulator_core::proto::schema(),
                false,
            )
            .unwrap();
            let Some(body) = top["3"].as_str() else {
                continue;
            };
            let body = even_emulator_core::util::hex_to_bytes(body).unwrap();
            let body = even_emulator_core::proto::decode_message(
                &body,
                None,
                even_emulator_core::proto::schema(),
                false,
            )
            .unwrap();
            let Some(brightness) = body["1"].as_str() else {
                continue;
            };
            let brightness = even_emulator_core::util::hex_to_bytes(brightness).unwrap();
            let brightness = even_emulator_core::proto::decode_message(
                &brightness,
                None,
                even_emulator_core::proto::schema(),
                false,
            )
            .unwrap();
            if brightness["2"] == 42 {
                if sending {
                    changed = true
                } else {
                    echoed = true
                }
            }
        }
        if changed && echoed {
            break;
        }
    }
    assert!(
        changed && echoed,
        "expected brightness 42 write and firmware echo"
    );
    assert_eq!(phone.session.device_settings().brightness, Some(42));
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and original G2 firmware"]
fn quicklist_accepts_identifiers_from_the_whole_32_bit_range() {
    let (host, mut phone) = live_phone();
    phone.deadline = Instant::now() + Duration::from_secs(300);
    for role in [Role::G2Right, Role::G2Left] {
        let peer = phone
            .session
            .snapshot()
            .devices
            .into_iter()
            .find(|d| d.role == role)
            .unwrap();
        phone.session.connect(role, peer.device_id).unwrap();
    }
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[..2]
            .iter()
            .all(|link| link.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    for (action, uid) in [
        ("quicklist-sync", 7_i64),
        ("quicklist-add", -1),
        ("quicklist-add", i64::from(i32::MIN)),
        ("quicklist-add", i64::from(u32::MAX) - 1),
        ("quicklist-toggle", -1),
    ] {
        let mut item = json!({"uid":uid,"title":"Buy lenses","completed":false});
        if action == "quicklist-toggle" {
            item["index"] = json!(1);
        } else {
            item = json!({"items":[item]});
        }
        phone
            .session
            .perform_action(format!("action.glassapps.g2-{action}"), item.to_string())
            .unwrap();
        phone.dispatch();
        while phone.session.snapshot().pending_app_service.is_some() {
            phone.receive();
            phone.dispatch();
        }
        let error = phone.session.snapshot().error;
        assert_eq!(error, None, "{action} {uid}");
    }
    phone.session.shutdown();
    host.stop_bridge();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and original G2 firmware"]
fn glasses_microphone_capture_starts_after_connection() {
    let (host, mut phone) = live_phone();
    // The microphone answer has a deadline on the glasses' clock. A busy host is slower than that clock.
    phone.server_clock = true;
    phone.deadline = Instant::now() + Duration::from_secs(300);
    for (role, peer) in [(Role::G2Right, "g2_r"), (Role::G2Left, "g2_l")] {
        phone.session.connect(role, peer.into()).unwrap();
    }
    loop {
        phone.dispatch();
        if phone.session.snapshot().links[..2]
            .iter()
            .all(|link| link.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    phone
        .session
        .perform_action(
            "action.ai.g2-even-ai-start-capture".into(),
            json!({"durationMs":4000}).to_string(),
        )
        .unwrap();
    loop {
        phone.dispatch();
        let state: Value = serde_json::from_str(&phone.session.even_ai_snapshot()).unwrap();
        assert_eq!(state["error"], Value::Null);
        if state["mic"]["armed"] == true {
            break;
        }
        phone.receive();
    }
    phone.session.shutdown();
    host.stop_bridge();
    host.shutdown();
}
