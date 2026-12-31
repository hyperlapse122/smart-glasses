//! Live transport contract. Requires Renode and original G2/R1 firmware.
#[path = "session/recovery.rs"]
mod recovery;
use base64::{Engine, engine::general_purpose::STANDARD};
use even_sdk::{CompanionSession, DeviceRole as Role, EffectKind, LinkPhase, classify_device};
use even_testing::Emulator;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::TcpStream,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

struct Phone {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    session: CompanionSession,
    connections: HashMap<Role, (Value, u64)>,
    id: u64,
    start: Instant,
    deadline: Instant,
    server_clock: bool,
    corrupt_blocks: usize,
    batch_writes: usize,
    negotiate_ota: bool,
}

impl Phone {
    fn receive(&mut self) -> Value {
        assert!(
            Instant::now() < self.deadline,
            "timeout: {:?}",
            self.session.snapshot()
        );
        let msg: Value = loop {
            match self.socket.read().unwrap() {
                Message::Ping(_) | Message::Pong(_) => {
                    assert!(
                        Instant::now() < self.deadline,
                        "bridge client deadline elapsed"
                    );
                    continue;
                }
                Message::Text(data) => break serde_json::from_str(&data).unwrap(),
                other => panic!("unexpected bridge packet: {other:?}"),
            }
        };
        assert!(
            even_emulator_bridge::protocol::valid_server_message(&msg),
            "unexpected GATT {} message for {}",
            msg["type"],
            msg["command"]
        );
        match msg["type"].as_str().unwrap() {
            "error" => panic!("bridge failed: {msg}"),
            "advertisement" => {
                let adv = &msg["advertisement"];
                let name = adv["name"].as_str().unwrap().to_owned();
                self.session
                    .report_discovered(
                        classify_device(name.clone()).unwrap(),
                        adv["peer"].as_str().unwrap().into(),
                        name,
                        0,
                    )
                    .unwrap();
            }
            "notification" => {
                if let Some((role, (_, generation))) = self
                    .connections
                    .iter()
                    .find(|(_, (conn, _))| conn == &msg["connectionId"])
                {
                    let data = STANDARD.decode(msg["data"].as_str().unwrap()).unwrap();
                    eprintln!("notify {role:?} seq={} {} bytes", msg["seq"], data.len());
                    self.session
                        .receive_notification(
                            *role,
                            *generation,
                            msg["characteristic"].as_str().unwrap().into(),
                            data,
                            // G2 and R1 boot before the bridge starts. Their timestamps
                            // cannot be compared with the time on the host.
                            if self.server_clock {
                                msg["timeMs"].as_i64().expect("bridge event time")
                            } else {
                                self.start.elapsed().as_millis() as i64
                            },
                        )
                        .unwrap();
                }
            }
            "disconnected" => {
                eprintln!("peer disconnected {msg}");
                if let Some((role, (_, generation))) = self
                    .connections
                    .iter()
                    .find(|(_, (conn, _))| conn == &msg["connectionId"])
                {
                    self.session
                        .report_disconnected(*role, *generation, Some(msg["reason"].to_string()))
                        .unwrap();
                }
            }
            "response" => (),
            _ => panic!("unknown message: {msg}"),
        }
        msg
    }
    fn request(&mut self, mut command: Value) -> Value {
        self.id += 1;
        command["requestId"] = json!(self.id);
        self.socket
            .send(Message::text(command.to_string()))
            .unwrap();
        loop {
            let reply = self.receive();
            if reply["requestId"] == self.id {
                return reply["result"].clone();
            }
        }
    }
    fn dispatch(&mut self) {
        loop {
            let effects = self.session.drain_effects();
            if effects.is_empty() {
                return;
            }
            for e in effects {
                match e.kind {
                    EffectKind::StartScan | EffectKind::StopScan => {
                        self.request(json!({"type":if e.kind==EffectKind::StartScan {"scan_start"} else {"scan_stop"}}));
                    }
                    EffectKind::Connect => {
                        let role = e.role.unwrap();
                        let result = self.request(json!({"type":"connect","peer":e.device_id}));
                        assert_eq!(result["emulator"]["executesFirmware"], true);
                        let connection = &result["connectionId"];
                        self.connections
                            .insert(role, (connection.clone(), e.generation));
                        let mtu = self.request(
                            json!({"type":"request_mtu","connectionId":connection,"mtu":247}),
                        );
                        self.session
                            .report_connected(
                                role,
                                e.generation,
                                mtu["mtu"].as_u64().unwrap() as u16,
                            )
                            .unwrap();
                        if self.negotiate_ota && role != Role::R1 {
                            assert_eq!(result["otaBlock"], true);
                            self.session
                                .report_g2_ota_capability(role, e.generation, true, true)
                                .unwrap();
                        }
                    }
                    EffectKind::Subscribe => {
                        let role = e.role.unwrap();
                        self.request(json!({"type":"subscribe","connectionId":self.connections[&role].0,"characteristic":e.characteristic,"enable":true}));
                        self.session
                            .report_subscribed(role, e.generation, None)
                            .unwrap();
                    }
                    EffectKind::Write => {
                        let role = e.role.unwrap();
                        eprintln!("write {role:?} {} bytes", e.data.len());
                        let mut bytes = e.data;
                        if self.corrupt_blocks > 0
                            && e.characteristic.ends_with("0001")
                            && bytes.len() > 8
                            && bytes[6] == even_emulator_core::g2::ota::OTA_SID_BLOCK
                            && bytes[5] == 1
                        {
                            self.corrupt_blocks -= 1;
                            bytes[8] ^= 0x40;
                        }
                        let mut command = json!({"type":"write","connectionId":self.connections[&role].0,"characteristic":e.characteristic,"data":STANDARD.encode(&bytes),"withResponse":e.with_response});
                        if e.ota_block {
                            assert!(even_sdk::validate_g2_ota_block(bytes, 247));
                            assert!(!e.with_response);
                            command["otaBlock"] = json!(true);
                            self.batch_writes += 1;
                        }
                        self.request(command);
                        self.session
                            .report_effect_result(e.effect_id, e.generation, None)
                            .unwrap();
                    }
                    EffectKind::Bond | EffectKind::Unbond => {
                        panic!("virtual devices have no OS bonding")
                    }
                    EffectKind::Disconnect => {
                        let (connection, _) = self.connections.remove(&e.role.unwrap()).unwrap();
                        self.request(json!({"type":"disconnect","connectionId":connection}));
                        if e.firmware_profile {
                            self.session
                                .report_g2_firmware_release(e.effect_id, None)
                                .unwrap();
                        }
                    }
                }
            }
        }
    }
}

fn live_phone() -> (Emulator, Phone) {
    live_phone_with_ota(false)
}
fn live_phone_with_ota(reboot: bool) -> (Emulator, Phone) {
    configured_phone(json!({"g2DualFirmware":true,"g2OtaReboot":reboot}))
}

fn configured_phone(config: Value) -> (Emulator, Phone) {
    let host = Emulator::new(config.to_string()).unwrap();
    let setup: Value = serde_json::from_str(&host.start_bridge().unwrap()).unwrap();
    let url = format!(
        "{}?token={}",
        setup["url"].as_str().unwrap(),
        setup["token"].as_str().unwrap()
    );
    let (mut socket, _) = tungstenite::connect(url).unwrap();
    if let MaybeTlsStream::Plain(tcp) = socket.get_mut() {
        tcp.set_nodelay(true).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(100)))
            .unwrap();
    }
    let mut phone = Phone {
        socket,
        session: CompanionSession::new(),
        connections: HashMap::new(),
        id: 0,
        start: Instant::now(),
        server_clock: false,
        corrupt_blocks: 0,
        batch_writes: 0,
        negotiate_ota: false,
        deadline: Instant::now() + Duration::from_secs(300),
    };
    phone.session.set_clock(1781900000, 540).unwrap();
    phone.session.start_scan().unwrap();
    phone.dispatch();
    while phone.session.snapshot().devices.len() < 3 {
        phone.receive();
    }
    phone.session.stop_scan().unwrap();
    (host, phone)
}

#[test]
#[ignore = "requires Renode and both firmware inputs"]
fn live_three_peers_reconnect() {
    let (host, mut phone) = live_phone();
    let mut previous = HashMap::new();
    for round in 0..2 {
        for d in phone.session.snapshot().devices {
            phone.session.connect(d.role, d.device_id).unwrap();
        }
        loop {
            phone.dispatch();
            let snap = phone.session.snapshot();
            assert!(snap.error.is_none(), "{snap:?}");
            if snap.links.iter().all(|l| l.phase == LinkPhase::Ready) {
                for link in snap.links {
                    assert_eq!(phone.connections[&link.role].1, link.generation);
                    if let Some(stale) = previous.insert(link.role, link.generation) {
                        assert!(link.generation > stale);
                        phone
                            .session
                            .report_disconnected(link.role, stale, Some("late".into()))
                            .unwrap();
                        assert!(
                            phone
                                .session
                                .snapshot()
                                .links
                                .iter()
                                .all(|l| l.phase == LinkPhase::Ready)
                        );
                    }
                    if link.role != Role::G2Left {
                        assert!(link.authenticated && link.time_synced);
                    }
                }
                break;
            }
            phone.receive();
        }
        let step = |phone: &mut Phone, ms: u64| {
            let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
                .as_u64()
                .unwrap();
            phone.request(json!({"type":"wait_clock","untilMs":now+ms}));
            let elapsed = phone.start.elapsed().as_millis() as i64;
            phone.session.tick(elapsed).unwrap();
            phone.dispatch();
        };
        step(&mut phone, 1000);
        let device: Value =
            serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
        assert_eq!(device["g2"]["auth"], true);
        if round == 0 {
            for (name, params) in [
                ("brightness", json!({"level":80})),
                ("silent-mode", json!({"enabled":true})),
                ("wear-detection", json!({"enabled":false})),
            ] {
                phone
                    .session
                    .perform_action(format!("action.settings.g2-set-{name}"), params.to_string())
                    .unwrap();
                phone.dispatch();
                step(&mut phone, 500);
                assert!(
                    phone.session.snapshot().error.is_none(),
                    "{:?}",
                    phone.session.snapshot()
                );
            }
        }
        if round == 0 {
            let check: Value = serde_json::from_str(
                &host
                    .command(
                        "verify_exchange".into(),
                        json!({"unixSec":1781900000,"settings":true}).to_string(),
                    )
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(check["backend"], "renode");
            for key in [
                "g2AuthWrites",
                "g2PipeRoleWrites",
                "g2TimeSyncWrites",
                "r1PairAuthWrites",
                "r1TimeSyncWrites",
                "g2BrightnessWrites",
                "g2SilentModeWrites",
                "g2WearDetectionWrites",
            ] {
                assert_eq!(check[key], 1, "{key}: {check}");
            }
            assert_eq!(
                check["g2TimeSync"],
                json!({"timestamp":1781900000,"timezone":36})
            );
            assert_eq!(
                check["r1TimeSync"],
                json!({"unixSec":1781900000,"timezoneHours":9})
            );
            assert_eq!(check["g2SettingReplies"], 3);
            assert_eq!(check["r1Replies"], 2);
            let trace: Vec<Value> = serde_json::from_str(
                &host
                    .command("events".into(), json!({"limit":100000}).to_string())
                    .unwrap(),
            )
            .unwrap();
            assert!(
                even_testing::evidence::verify_report(
                    &json!({"backend":"hardware","executes_firmware":true}),
                    &device,
                    &trace,
                    1781900000,
                    true
                )
                .is_err()
            );
            let without_clock: Vec<_> = trace
                .iter()
                .filter(|e| {
                    !(e["kind"] == "wire_in"
                        && e["data"]["peer"] == "r1"
                        && e["data"]["hex"].as_str().and_then(|h| h.get(24..26)) == Some("05"))
                })
                .cloned()
                .collect();
            assert!(even_testing::evidence::verify(&without_clock, 1781900000, true).is_err());
            let mut no_echo = trace;
            let i = no_echo
                .iter()
                .position(|e| {
                    e["kind"] == "wire_out"
                        && e["data"]["peer"] == "g2_r"
                        && e["data"]["hex"]
                            .as_str()
                            .is_some_and(|h| h.get(12..14) == Some("09") && h.contains("1050"))
                })
                .unwrap();
            no_echo.remove(i);
            assert!(even_testing::evidence::verify(&no_echo, 1781900000, true).is_err());
        }
        if round == 0 {
            let apps: Vec<_>=(0..30).map(|i|json!({"id":format!("dev.h82.evenrealities.sample{i}"),"name":format!("Application {i}")})).collect();
            assert!(serde_json::to_vec(&apps).unwrap().len() > 5 * 247);
            let cursor = host
                .command("last_event_seq".into(), "{}".into())
                .unwrap()
                .parse::<u64>()
                .unwrap();
            phone
                .session
                .perform_action(
                    "action.glassapps.g2-push-notification-settings".into(),
                    json!({"apps":apps}).to_string(),
                )
                .unwrap();
            phone.dispatch();
            let mut replies = Vec::new();
            for _ in 0..30 {
                step(&mut phone, 200);
                let snap = phone.session.snapshot();
                assert!(snap.error.is_none(), "{snap:?}");
                let recorded: Vec<Value> = serde_json::from_str(
                    &host
                        .command(
                            "events".into(),
                            json!({"since":cursor,"limit":100000}).to_string(),
                        )
                        .unwrap(),
                )
                .unwrap();
                replies = recorded
                    .iter()
                    .filter(|e| e["kind"] == "wire_out" && e["data"]["characteristic"] == "7402")
                    .map(|e| {
                        even_emulator_core::util::hex_to_bytes(e["data"]["hex"].as_str().unwrap())
                            .unwrap()
                    })
                    .map(|b| even_emulator_core::g2::frame::parse_frame(&b).unwrap())
                    .filter(|f| matches!(f.sid, 0xc4 | 0xc5))
                    .map(|f| (f.sid, f.payload[0], f.payload[1]))
                    .collect();
                if replies.len() >= 3 {
                    break;
                }
            }
            assert_eq!(replies, [(0xc4, 0, 0), (0xc5, 1, 0), (0xc4, 2, 0)]);
        }
        if round == 1 {
            let identity = phone.connections[&Role::G2Right].clone();
            phone
                .session
                .perform_action("action.dashboard.g2-retry-auth".into(), "{}".into())
                .unwrap();
            assert_eq!(
                phone.session.snapshot().links[0].phase,
                LinkPhase::Authenticating
            );
            loop {
                phone.dispatch();
                let snap = phone.session.snapshot();
                assert!(snap.error.is_none(), "{snap:?}");
                if snap.links[0].phase == LinkPhase::Ready {
                    assert!(snap.links[0].authenticated && snap.links[0].time_synced);
                    assert_eq!(phone.connections[&Role::G2Right], identity);
                    assert_eq!(snap.links[0].generation, identity.1);
                    break;
                }
                phone.receive();
            }
        }
        let events = phone.session.drain_events();
        for role in [Role::G2Right, Role::R1] {
            assert!(
                events
                    .iter()
                    .any(|e| e.role == role && e.generation == previous[&role])
            );
        }
        for link in phone.session.snapshot().links {
            phone.session.disconnect(link.role).unwrap();
        }
        phone.dispatch();
        assert!(
            phone
                .session
                .snapshot()
                .links
                .iter()
                .all(|l| l.phase == LinkPhase::Idle)
        );
    }
    let recorded: Vec<Value> = serde_json::from_str(
        &host
            .command("events".into(), json!({"limit":100000}).to_string())
            .unwrap(),
    )
    .unwrap();
    let report = even_testing::evidence::verify(&recorded, 1781900000, true).unwrap();
    assert_eq!(report["settingEchoes"], 3);
    assert_eq!(report["g2Replies"], 3);
    let no_replies: Vec<_> = recorded
        .iter()
        .filter(|e| e["kind"] != "wire_out")
        .cloned()
        .collect();
    assert!(even_testing::evidence::verify(&no_replies, 1781900000, false).is_err());
    let no_settings: Vec<_> = recorded
        .iter()
        .filter(|e| {
            !(e["kind"] == "wire_in"
                && e["data"]["peer"] == "g2_r"
                && e["data"]["hex"].as_str().and_then(|s| s.get(12..14)) == Some("09"))
        })
        .cloned()
        .collect();
    assert!(even_testing::evidence::verify(&no_settings, 1781900000, true).is_err());
    let mut corrupt = recorded.clone();
    let data = &mut corrupt
        .iter_mut()
        .find(|e| e["kind"] == "wire_in" && e["data"]["peer"] == "r1")
        .unwrap()["data"];
    let mut raw = data["hex"].as_str().unwrap().to_owned();
    raw.replace_range(2..3, if &raw[2..3] == "0" { "1" } else { "0" });
    data["hex"] = json!(raw);
    assert!(even_testing::evidence::verify(&corrupt, 1781900000, false).is_err());
    let cmds: Value =
        serde_json::from_str(&host.command("bridge_commands".into(), "{}".into()).unwrap())
            .unwrap();
    for (kind, at_least) in [("connect", 6), ("disconnect", 6), ("subscribe", 10)] {
        assert!(
            cmds.as_array()
                .unwrap()
                .iter()
                .filter(|c| c["type"] == kind)
                .count()
                >= at_least,
            "{kind}"
        );
    }
    let clock = |until: Value| -> Value {
        serde_json::from_str(
            &host
                .command("drive_clock".into(), json!({"untilMs":until}).to_string())
                .unwrap(),
        )
        .unwrap()
    };
    let paused = clock(json!(0))["timeMs"].as_i64().unwrap();
    assert_eq!(clock(json!(0))["timeMs"], paused);
    assert!(clock(Value::Null)["timeMs"].as_i64().unwrap() >= paused);
    phone.session.shutdown();
    assert!(phone.session.snapshot().closed);
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
    assert!(host.command("status".into(), "{}".into()).is_err());
}

#[test]
#[ignore = "requires Renode and both firmware inputs"]
fn sdk_hub_transfer_observes_each_firmware_ack_and_rebuilds() {
    let (host, mut phone) = live_phone();
    phone.deadline = Instant::now() + Duration::from_secs(900);
    for d in phone.session.snapshot().devices {
        phone.session.connect(d.role, d.device_id).unwrap();
    }
    loop {
        phone.dispatch();
        let snap = phone.session.snapshot();
        assert!(snap.error.is_none(), "{snap:?}");
        if snap.links.iter().all(|link| link.phase == LinkPhase::Ready) {
            break;
        }
        phone.receive();
    }
    let status: Value =
        serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
    assert_eq!(status["g2"]["auth"], true);
    phone.session.drain_events();
    for (name, field) in [("show-sample-image", 4), ("rebuild-image", 8)] {
        phone
            .session
            .perform_action(
                format!("action.glassapps.g2-even-hub-{name}"),
                json!({"title":"Test image"}).to_string(),
            )
            .unwrap();
        let mut ack_fields = Vec::new();
        let mut count = 0;
        for _ in 0..480 {
            phone.dispatch();
            let now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
                .as_i64()
                .unwrap();
            let time = phone.request(json!({"type":"wait_clock","untilMs":now+100}))["timeMs"]
                .as_i64()
                .unwrap();
            phone
                .session
                .tick(phone.start.elapsed().as_millis() as i64)
                .unwrap();
            for event in phone.session.drain_events() {
                if event.service == Some(0xe0) {
                    let packet = even_emulator_core::g2::services::parse_evenhub(&event.payload);
                    eprintln!("HUB {name} {packet}");
                    if let Some(field @ (4 | 6 | 8)) = packet["response_field"].as_i64() {
                        assert_eq!(packet["is_success"], true, "{packet}");
                        ack_fields.push(field);
                    }
                }
            }
            let snap = phone.session.snapshot();
            assert!(snap.hub_error.is_none() && snap.error.is_none(), "{snap:?}");
            if snap.hub_fragments_sent < count || snap.links[0].phase != LinkPhase::Ready {
                let events: Value = serde_json::from_str(
                    &host
                        .command("events".into(), r#"{"device":"g2","limit":100000}"#.into())
                        .unwrap(),
                )
                .unwrap();
                let at_failure: Value =
                    serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap())
                        .unwrap();
                eprintln!(
                    "UART at disconnect {}",
                    at_failure["g2"]["executor"]["uart_tail"]
                );
                for event in events
                    .as_array()
                    .unwrap()
                    .iter()
                    .rev()
                    .filter(|ev| {
                        matches!(
                            ev["kind"].as_str(),
                            Some(
                                "phone_link_down"
                                    | "reboot"
                                    | "ota_reboot"
                                    | "fault"
                                    | "controller_reset"
                                    | "wire_out"
                                    | "phone_att_write"
                            )
                        )
                    })
                    .take(15)
                {
                    eprintln!(
                        "transport event {} {} {} {}",
                        event["seq"],
                        event["time_ms"],
                        event["kind"],
                        event["data"]
                            .to_string()
                            .chars()
                            .take(160)
                            .collect::<String>()
                    );
                }
            }
            assert!(
                snap.hub_fragments_sent >= count && snap.links[0].phase == LinkPhase::Ready,
                "progress regressed after {count} ACKs at {time}: {snap:?}"
            );
            if snap.hub_fragments_sent > count {
                eprintln!("confirmed {} at {time}", snap.hub_fragments_sent);
            }
            count = snap.hub_fragments_sent;
            if !snap.hub_image_active {
                assert!(snap.hub_page_open);
                assert_eq!(snap.hub_fragments_total, 20);
                assert_eq!(count, 20);
                assert_eq!(snap.hub_bytes_sent, 4 * (118 + 128 * 144));
                break;
            }
        }
        assert_eq!(ack_fields.first(), Some(&field), "{name}");
        assert_eq!(ack_fields[1..], [6; 20], "{name}");
    }
    phone
        .session
        .perform_action("action.console.g2-even-hub-close".into(), "{}".into())
        .unwrap();
    phone.dispatch();
    while phone.session.snapshot().hub_page_open {
        phone.receive();
        assert!(phone.session.snapshot().error.is_none());
    }
    phone.session.shutdown();
    phone.dispatch();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and both firmware inputs"]
fn sustained_connection_survives_multiple_controller_deadlines() {
    let (host, mut phone) = live_phone();
    // Drive the SDK on the same virtual timeline as the firmware. Host load
    // must not cause extra heartbeats between two successive firmware ticks.
    phone.server_clock = true;
    phone.deadline = Instant::now() + Duration::from_secs(1800);
    for device in phone.session.snapshot().devices {
        phone
            .session
            .connect(device.role, device.device_id)
            .unwrap();
    }
    loop {
        phone.dispatch();
        let snap = phone.session.snapshot();
        assert!(snap.error.is_none(), "{snap:?}");
        if snap.links.iter().all(|link| link.phase == LinkPhase::Ready) {
            break;
        }
        phone.receive();
    }
    let initial = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
        .as_i64()
        .unwrap();
    let mut now = initial;
    let mut next = initial;
    while now - initial < 65_000 {
        if now >= next {
            eprintln!("elapsed={} host={:?}", now - initial, phone.start.elapsed());
            next = now + 5_000;
        }
        phone.session.tick(now).unwrap();
        phone.dispatch();
        now = phone.request(json!({"type":"wait_clock","untilMs":now+500}))["timeMs"]
            .as_i64()
            .unwrap();
        let snap = phone.session.snapshot();
        if !snap.links.iter().all(|link| link.phase == LinkPhase::Ready) {
            let data: Value = serde_json::from_str(
                &host
                    .command("events".into(), r#"{"device":"g2","limit":100000}"#.into())
                    .unwrap(),
            )
            .unwrap();
            for ev in data
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .filter(|v| {
                    matches!(
                        v["kind"].as_str(),
                        Some("phone_link_down" | "wire_out" | "wire_in" | "reboot" | "fault")
                    )
                })
                .take(12)
            {
                eprintln!(
                    "event {}",
                    ev.to_string().chars().take(235).collect::<String>()
                );
            }
            panic!(
                "lost link after {} virtual ms: {:?}",
                now - initial,
                snap.links
            );
        }
    }
    let status: Value =
        serde_json::from_str(&host.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
    assert_eq!(status["g2"]["auth"], true);
    eprintln!("G2 and R1 stayed ready for {} virtual ms", now - initial);
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}

/// Original Vitest transfer fixtures test receiver acceptance over the mobile
/// transport. They do not establish that there is an installable new image, so
/// the test stops before the reboot. `official_ota` covers the installation.
fn run_fixture_ota(target: Role, corrupt: usize) {
    use even_emulator_core::g2::ota;
    let (host, mut phone) = live_phone_with_ota(true);
    phone.deadline = Instant::now() + Duration::from_secs(1200);
    phone.server_clock = true;
    for device in phone
        .session
        .snapshot()
        .devices
        .into_iter()
        .filter(|d| d.role != Role::R1)
    {
        phone
            .session
            .connect(device.role, device.device_id)
            .unwrap();
    }
    loop {
        phone.dispatch();
        let snap = phone.session.snapshot();
        assert!(snap.error.is_none(), "{:?}", snap.error);
        if snap
            .links
            .iter()
            .filter(|l| l.role != Role::R1)
            .all(|l| l.phase == LinkPhase::Ready)
        {
            break;
        }
        phone.receive();
    }
    let mut now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
        .as_i64()
        .unwrap();
    phone.session.tick(now).unwrap();
    phone.session.drain_events();
    phone.corrupt_blocks = corrupt;
    phone
        .session
        .start_renode_fixture(target, corrupt == 0)
        .unwrap();
    let mut rejected = 0;
    let mut accepted = 0;
    let mut acks = 0;
    let mut current = None;
    for _ in 0..360 {
        phone.dispatch();
        for event in phone.session.drain_events() {
            if event.role != target
                || !matches!(
                    event.service,
                    Some(ota::OTA_SID_CONTROL | ota::OTA_SID_BLOCK)
                )
            {
                continue;
            }
            let ack = ota::parse_ota_ack(&event.payload).unwrap();
            eprintln!("firmware ACK {target:?} {ack:?}");
            acks += 1;
            if ack.opcode == ota::OP_BLOCK && ack.status == 3 {
                rejected += 1;
            }
            if ack.opcode == ota::OP_END && ota::OTA_END_OK.contains(&ack.status) {
                eprintln!("accepted {}", ota::EXPECTED_COMPONENTS[accepted]);
                accepted += 1;
            }
        }
        let snap = phone.session.snapshot();
        let phase = snap.g2_ota_phase.as_deref().unwrap();
        if current.as_deref() != Some(phase) {
            eprintln!(
                "{phase} component={} offset={} time={now}",
                snap.g2_ota_component, snap.g2_ota_offset
            );
            current = Some(phase.to_string());
        }
        if matches!(phase, "Failed" | "Restarting") {
            break;
        }
        now = phone.request(json!({"type":"wait_clock","untilMs":now+100}))["timeMs"]
            .as_i64()
            .unwrap();
        phone.session.tick(now).unwrap();
    }
    let snap = phone.session.snapshot();
    eprintln!(
        "phase {:?} err {:?} accepted {accepted} CRC_ERR {rejected}",
        snap.g2_ota_phase, snap.g2_ota_error
    );
    if corrupt == usize::MAX {
        assert_eq!(snap.g2_ota_phase.as_deref(), Some("Failed"));
        let error = snap.g2_ota_error.unwrap();
        assert!(
            error.contains("component_failed") && error.contains("CRC_ERR"),
            "{error}"
        );
        assert_eq!((accepted, snap.g2_ota_component), (0, 0));
        assert!(rejected > 1);
    } else {
        assert_eq!(snap.g2_ota_phase.as_deref(), Some("Restarting"));
        assert_eq!(snap.g2_ota_error, None);
        assert_eq!((accepted, snap.g2_ota_component), (6, 6));
        assert_eq!(rejected, corrupt);
        assert!(acks > 3 * 6);
    }
    phone.session.shutdown();
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
}
#[test]
#[ignore = "requires Renode and original G2/R1 firmware"]
fn fixture_ota_right_six_components() {
    run_fixture_ota(Role::G2Right, 0)
}
#[test]
#[ignore = "requires Renode and original G2/R1 firmware"]
fn fixture_ota_left_recovers_from_one_corrupt_block() {
    run_fixture_ota(Role::G2Left, 1)
}
#[test]
#[ignore = "requires Renode and original G2/R1 firmware"]
fn fixture_ota_right_detects_persistent_crc_error() {
    run_fixture_ota(Role::G2Right, usize::MAX)
}

#[path = "session/official_ota.rs"]
mod official_ota;
