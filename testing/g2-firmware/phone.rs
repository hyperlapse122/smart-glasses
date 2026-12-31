// Adapted from even-testing/tests/session.rs at 09bc6bb under Apache-2.0. Captures hub notifications.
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
    tap: Option<Vec<u8>>,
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
                    if *role == Role::G2Right && data.len() == 18 && data[6..8] == [0xe0, 1] {
                        self.tap = Some(data[8..16].to_vec());
                    }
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
        tap: None,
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
