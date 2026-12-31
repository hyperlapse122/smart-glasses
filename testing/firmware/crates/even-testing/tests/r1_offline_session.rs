//! Offline R1 pairing transport contract. Requires Renode and original G2/R1 firmware.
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
                Message::Ping(_) | Message::Pong(_) if Instant::now() < self.deadline => continue,
                Message::Text(data) => break serde_json::from_str(&data).unwrap(),
                other => panic!("unexpected bridge packet: {other:?}"),
            }
        };
        match msg["type"].as_str().unwrap() {
            "error" => panic!("bridge failed: {msg}"),
            "advertisement" => {
                let adv = &msg["advertisement"];
                assert_eq!(adv["emulator"]["modeledRingBinding"], true);
                self.session
                    .set_modeled_ring_binding_supported(
                        adv["emulator"]["modeledRingBinding"].as_bool().unwrap(),
                    )
                    .unwrap();
                let name = adv["name"].as_str().unwrap().to_owned();
                self.session
                    .report_discovered(
                        classify_device(name.clone()).unwrap(),
                        adv["peer"].as_str().unwrap().into(),
                        name.clone(),
                        0,
                    )
                    .unwrap();
                if let Some(address) = adv["address"].as_str() {
                    let _ = self.session.report_device_address(
                        classify_device(name).unwrap(),
                        adv["peer"].as_str().unwrap().into(),
                        address.into(),
                    );
                }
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
                            self.start.elapsed().as_millis() as i64,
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
                        assert_eq!(result["emulator"]["modeledRingBinding"], true);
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
                        self.request(json!({"type":"write","connectionId":self.connections[&role].0,"characteristic":e.characteristic,"data":STANDARD.encode(&e.data),"withResponse":e.with_response}));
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
                    }
                }
            }
        }
    }
}

fn live_phone() -> (Emulator, Phone) {
    let host = Emulator::new(r#"{"g2DualFirmware":true}"#.into()).unwrap();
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
#[ignore = "requires Renode and both G2/R1 firmware"]
fn modeled_offline_pairing_waits_for_real_ring_binding_ack() {
    let (host, mut phone) = live_phone();
    phone
        .session
        .perform_action(
            "action.devices.start-offline-pairing".into(),
            r#"{"modeled":true}"#.into(),
        )
        .unwrap();
    loop {
        phone.dispatch();
        phone
            .session
            .tick(phone.start.elapsed().as_millis() as i64)
            .unwrap();
        phone.dispatch();
        let snapshot = phone.session.snapshot();
        if snapshot.offline_pairing.phase == even_sdk::OfflinePairingPhase::Complete {
            assert!(snapshot.ring_ownership.linked_to_glasses);
            assert_eq!(
                snapshot.ring_ownership.paired_ring_address.as_deref(),
                Some("02:45:76:00:01:01")
            );
            assert!(snapshot.links.iter().all(|l| l.phase == LinkPhase::Ready));
            break;
        }
        assert!(
            !matches!(
                snapshot.offline_pairing.phase,
                even_sdk::OfflinePairingPhase::Partial | even_sdk::OfflinePairingPhase::Failed
            ),
            "{snapshot:?}"
        );
        phone.receive();
    }
    phone.session.shutdown();
    phone.dispatch();
    host.shutdown();
}

#[test]
#[ignore = "requires Renode and original G2/R1 firmware"]
fn r1_firmware_auto_health_setup_reports_actual_provisioning_status() {
    let (host, mut phone) = live_phone();
    phone.session.set_gomore_auto_setup_enabled(true).unwrap();
    phone.session.connect(Role::R1, "r1".into()).unwrap();
    let status = loop {
        phone.dispatch();
        phone
            .session
            .tick(phone.start.elapsed().as_millis() as i64)
            .unwrap();
        phone.dispatch();
        let status = phone.session.gomore_setup();
        match status.phase {
            even_sdk::GoMoreSetupPhase::WaitingForKey => {
                eprintln!("R1 reports that an existing key must be supplied");
                assert_eq!(status.confirmed_key_attempt_id, None);
                break status;
            }
            even_sdk::GoMoreSetupPhase::Complete => {
                eprintln!("R1 status, firmware version and daily health completed");
                break status;
            }
            even_sdk::GoMoreSetupPhase::Failed => {
                panic!("R1 firmware health setup failed: {:?}", status.error)
            }
            _ => phone.receive(),
        };
    };
    let health = status
        .health_settings
        .expect("health settings were not read");
    assert!(health.contains("health_enable="), "{health}");
    let system = status
        .system_settings
        .expect("system settings were not read");
    assert!(system.contains("sw_type="), "{system}");
    phone.session.shutdown();
    phone.dispatch();
    host.shutdown();
}
