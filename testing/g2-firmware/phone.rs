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
                        self.tap = Some(data.clone());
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
                        let command = json!({"type":"write","connectionId":self.connections[&role].0,"characteristic":e.characteristic,"data":STANDARD.encode(&e.data),"withResponse":e.with_response});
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
                    }
                }
            }
        }
    }
}

fn firmware_storage() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("glasses-contract-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().unwrap()
}

fn pinned_devices(store: &std::path::Path) -> Value {
    use even_emulator_core::g2::ota;
    use even_sdk::firmware::cache::OfficialRelease;
    use std::{env, fs, path::PathBuf};

    for key in ["EVEN_G2_BOOT", "EVEN_G2_MAIN"] {
        assert!(
            env::var_os(key).is_none_or(|path| path.is_empty()),
            "unset {key} to run the pinned firmware contracts"
        );
    }
    let cache = env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let g2 = cache.join("g2").join(ota::PREVIOUS_VERSION);
    let release = OfficialRelease::PreviousR1.spec();
    let r1 = cache.join("r1").join(release.version);
    let stage = |root: &std::path::Path, name: &str, sha256: &str| {
        let bytes =
            fs::read(root.join(name)).unwrap_or_else(|e| panic!("cannot read pinned {name}: {e}"));
        assert_eq!(ota::sha256_hex(&bytes), sha256, "wrong firmware for {name}");
        fs::write(store.join(name), bytes).unwrap();
    };
    stage(&g2, "bundle.bin", ota::PREVIOUS_BUNDLE_SHA256);
    for file in release.artifacts {
        stage(&r1, file.name, file.pin.sha256);
    }
    json!({
        "storageDir": store.join("storage"),
        "firmwareDir": store,
        "g2DualFirmware": true,
        "g2Bundle": store.join("bundle.bin"),
        "r1App": store.join("application.bin"),
        "r1Dat": store.join("application.dat"),
    })
}

fn live_phone(store: &std::path::Path) -> (Emulator, Phone) {
    let config = pinned_devices(store);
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
