//! R1 app-originated DFU over the real GATT bridge and Renode bootloader model.
use base64::{Engine, engine::general_purpose::STANDARD};
use even_emulator_bridge::{Bind, Bridge, BridgeConfig, Clock, gatt::uuid};
use even_emulator_core::{config::EmulatorConfig, session::EmulatorSession};
use even_sdk::r1_dfu::{
    R1DfuEntry, R1DfuEntryEffectKind, R1DfuEntryOutcome, R1DfuEntryPhase, R1DfuErrorCode,
    R1DfuEventKind, R1DfuPhase, R1FirmwareTransfer,
};
use serde_json::{Value, json};
use std::{
    net::TcpStream,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};
type Socket = WebSocket<MaybeTlsStream<TcpStream>>;
struct Rig {
    session: Arc<EmulatorSession>,
    bridge: Bridge,
    socket: Socket,
    id: u64,
    messages: Vec<Value>,
    deadline: Instant,
}
impl Rig {
    fn recv(&mut self) -> Value {
        assert!(Instant::now() < self.deadline, "DFU test deadline");
        loop {
            match self.socket.read().unwrap() {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Ping(_) | Message::Pong(_) => continue,
                other => panic!("unexpected WebSocket message: {other:?}"),
            }
        }
    }
    fn send(&mut self, mut v: Value) -> u64 {
        self.id += 1;
        v["requestId"] = json!(self.id);
        self.socket.send(Message::text(v.to_string())).unwrap();
        self.id
    }
    fn wait_id(&mut self, id: u64) -> Value {
        if let Some(index) = self.messages.iter().position(|v| v["requestId"] == id) {
            return self.messages.remove(index);
        }
        loop {
            let v = self.recv();
            if v["requestId"] == id {
                return v;
            }
            self.messages.push(v);
        }
    }
    fn request(&mut self, v: Value) -> Value {
        let id = self.send(v);
        let r = self.wait_id(id);
        assert_eq!(r["type"], "response", "{r}");
        r["result"].clone()
    }
    fn write(&mut self, connection: &str, characteristic: &str, data: &[u8], with_response: bool) {
        let id=self.send(json!({"type":"write","connectionId":connection,"characteristic":characteristic,"data":STANDARD.encode(data),"withResponse":with_response}));
        // An ordered non-write reply proves the request is queued before service().
        self.request(json!({"type":"scan_stop"}));
        self.bridge.service();
        self.bridge.service();
        let r = self.wait_id(id);
        assert_eq!(r["type"], "response", "{r}");
    }
    fn connect(&mut self) -> String {
        self.request(json!({"type":"connect","peer":"r1"}))["connectionId"]
            .as_str()
            .unwrap()
            .into()
    }
    fn subscribe(&mut self, id: &str, characteristic: &str) {
        let v=self.request(json!({"type":"subscribe","connectionId":id,"characteristic":characteristic,"enable":true}));
        assert_eq!(v["subscribed"], true);
    }
    fn drain_upload_notifications(
        &mut self,
        upload: &R1FirmwareTransfer,
        connection: &str,
        now: u64,
    ) {
        let items = std::mem::take(&mut self.messages);
        for event in items {
            if event["type"] == "notification" && event["connectionId"] == connection {
                let data = STANDARD.decode(event["data"].as_str().unwrap()).unwrap();
                assert!(
                    upload.notification(data, now).unwrap(),
                    "unexpected DFU notification: {event}"
                );
            }
        }
    }
}
fn cache() -> PathBuf {
    std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        })
}
fn start() -> (Rig, Vec<u8>, Vec<u8>) {
    let folder = cache().join("r1/2.5.0.0005");
    let init = std::fs::read(folder.join("application.dat")).expect("pinned R1 init fixture");
    let image =
        std::fs::read(folder.join("application.bin")).expect("pinned R1 application fixture");
    let session = Arc::new(
        EmulatorSession::new(EmulatorConfig {
            r1_app: Some(folder.join("application.bin")),
            r1_dat: Some(folder.join("application.dat")),
            ..Default::default()
        })
        .unwrap(),
    );
    session.start().unwrap();
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let url = format!("{}?token={}", startup.url, startup.token);
    let (mut socket, _) = tungstenite::connect(url).unwrap();
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
    }
    (
        Rig {
            session,
            bridge,
            socket,
            id: 0,
            messages: vec![],
            deadline: Instant::now() + Duration::from_secs(900),
        },
        init,
        image,
    )
}
fn enter_bootloader(r: &mut Rig) -> String {
    let entry = R1DfuEntry::with_timing("r1".into(), 0, 300, 0, 0).unwrap();
    let report = |kind, now| {
        let e = entry.effect(now).unwrap().unwrap();
        assert_eq!(e.kind, kind);
        assert!(
            entry
                .complete(
                    e.ticket,
                    e.generation,
                    R1DfuEntryOutcome::Succeeded,
                    None,
                    None,
                    now
                )
                .unwrap()
        );
    };
    report(R1DfuEntryEffectKind::DisconnectSession, 1);
    let app = r.connect();
    report(R1DfuEntryEffectKind::ConnectButtonless, 2);
    r.subscribe(&app, uuid::R1_DFU_BUTTONLESS);
    report(R1DfuEntryEffectKind::SubscribeButtonless, 3);
    let write = entry.effect(4).unwrap().unwrap();
    assert_eq!(write.kind, R1DfuEntryEffectKind::EnterButtonless);
    r.write(
        &app,
        &write.characteristic.clone().unwrap(),
        &write.data,
        write.with_response,
    );
    while !r
        .messages
        .iter()
        .any(|v| v["type"] == "disconnected" && v["connectionId"] == app)
    {
        let event = r.recv();
        r.messages.push(event);
    }
    let indication = r
        .messages
        .iter()
        .find(|v| v["type"] == "notification" && v["connectionId"] == app)
        .expect("buttonless indication");
    assert_eq!(indication["characteristic"], uuid::R1_DFU_BUTTONLESS);
    assert_eq!(
        STANDARD
            .decode(indication["data"].as_str().unwrap())
            .unwrap(),
        [0x20, 1, 1]
    );
    assert!(entry.disconnected(write.generation, 5).unwrap());
    assert!(
        !entry
            .complete(
                write.ticket,
                write.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                6
            )
            .unwrap()
    );
    report(R1DfuEntryEffectKind::DisconnectButtonless, 7);
    let boot = r.connect();
    report(R1DfuEntryEffectKind::ConnectBootloader, 8);
    r.subscribe(&boot, uuid::R1_DFU_CONTROL);
    report(R1DfuEntryEffectKind::SubscribeBootloader, 9);
    report(R1DfuEntryEffectKind::VerifyMtu, 10);
    assert_eq!(entry.progress().unwrap().phase, R1DfuEntryPhase::Ready);
    let events = entry.drain_events().unwrap();
    assert!(events.iter().any(|e| e.label == "R1_DFU_BUTTONLESS"));
    r.messages.clear();
    boot
}

fn already_in_bootloader(r: &mut Rig) -> String {
    let initial = enter_bootloader(r);
    r.request(json!({"type":"disconnect","connectionId":initial}));
    let entry = R1DfuEntry::with_timing("r1".into(), 0, 300, 0, 0).unwrap();
    let report = |kind, now| {
        let effect = entry.effect(now).unwrap().unwrap();
        assert_eq!(effect.kind, kind);
        assert!(
            entry
                .complete(
                    effect.ticket,
                    effect.generation,
                    R1DfuEntryOutcome::Succeeded,
                    None,
                    None,
                    now
                )
                .unwrap()
        );
    };
    report(R1DfuEntryEffectKind::DisconnectSession, 1);
    let probe = r.connect();
    let req=r.send(json!({"type":"subscribe","connectionId":probe,"characteristic":uuid::R1_DFU_BUTTONLESS,"enable":true}));
    let missing = r.wait_id(req);
    assert_eq!(missing["type"], "error");
    assert_eq!(missing["code"], "CHARACTERISTIC_NOT_AVAILABLE");
    let effect = entry.effect(2).unwrap().unwrap();
    assert_eq!(effect.kind, R1DfuEntryEffectKind::ConnectButtonless);
    assert!(
        entry
            .complete(
                effect.ticket,
                effect.generation,
                R1DfuEntryOutcome::CharacteristicMissing,
                None,
                None,
                2
            )
            .unwrap()
    );
    r.request(json!({"type":"disconnect","connectionId":probe}));
    report(R1DfuEntryEffectKind::DisconnectButtonless, 3);
    let boot = r.connect();
    report(R1DfuEntryEffectKind::ConnectBootloader, 4);
    r.subscribe(&boot, uuid::R1_DFU_CONTROL);
    report(R1DfuEntryEffectKind::SubscribeBootloader, 5);
    report(R1DfuEntryEffectKind::VerifyMtu, 6);
    assert_eq!(entry.progress().unwrap().phase, R1DfuEntryPhase::Ready);
    let events = entry.drain_events().unwrap();
    assert!(events.iter().any(|e| e.label == "R1_DFU_BOOTLOADER_MODE"));
    assert!(!events.iter().any(|e| e.label == "R1_DFU_BUTTONLESS"));
    r.messages.clear();
    boot
}

#[test]
#[ignore = "requires Renode and the original R1 2.5.0.0005 firmware"]
fn persistent_corruption_retries_and_leaves_no_committed_image() {
    let (mut r, init, image) = start();
    let boot = enter_bootloader(&mut r);
    let transfer = R1FirmwareTransfer::new("2.5.0.0005".into(), init, image).unwrap();
    let mut now = 0;
    let mut packets = 0;
    let mut corruptions = 0;
    let mut attempts = std::collections::BTreeSet::new();
    for _ in 0..1000 {
        let progress = transfer.progress().unwrap();
        if matches!(progress.phase, R1DfuPhase::Failed | R1DfuPhase::Complete) {
            break;
        }
        assert!(
            Instant::now() < r.deadline,
            "transfer stalled: {progress:?}"
        );
        now = (now + 1).max(progress.ready_at_ms);
        attempts.insert(progress.attempt);
        if let Some(write) = transfer.next_write(now).unwrap() {
            let mut bytes = write.data.clone();
            if write.characteristic == uuid::R1_DFU_PACKET {
                packets += 1;
                if packets >= 40 {
                    bytes[0] ^= 1;
                    corruptions += 1;
                }
            }
            r.write(&boot, &write.characteristic, &bytes, write.with_response);
            r.drain_upload_notifications(&transfer, &boot, now);
            assert!(transfer.write_completed(write.ticket, None, now).unwrap());
            r.drain_upload_notifications(&transfer, &boot, now);
        } else {
            r.drain_upload_notifications(&transfer, &boot, now);
            let event = r.recv();
            r.messages.push(event);
            r.drain_upload_notifications(&transfer, &boot, now);
        }
    }
    let progress = transfer.progress().unwrap();
    assert_eq!(progress.phase, R1DfuPhase::Failed, "{progress:?}");
    assert_eq!(progress.error_code, Some(R1DfuErrorCode::CrcMismatch));
    assert!(
        progress
            .error
            .as_deref()
            .unwrap_or("")
            .contains("CRC mismatch"),
        "{progress:?}"
    );
    assert!(corruptions >= 3);
    assert!(attempts.contains(&3));
    let snapshot = r.session.snapshot();
    assert_eq!(snapshot["r1"]["dfu"]["completed"], false);
    assert_eq!(snapshot["r1"]["dfu"]["target"]["firmware_offset"], 0);
    r.session.stop();
}

fn install_firmware(corrupt: bool, already: bool) {
    let (mut r, init, image) = start();
    let boot = if already {
        already_in_bootloader(&mut r)
    } else {
        enter_bootloader(&mut r)
    };
    let transfer = R1FirmwareTransfer::new("2.5.0.0005".into(), init, image.clone()).unwrap();
    let mut now = 0;
    let mut packets = 0usize;
    let mut corruptions = 0;
    let mut retry_events = 0;
    let mut notifications = Vec::new();
    let mut previous_attempt = 1;
    for _ in 0..40_000 {
        notifications.extend(transfer.drain_events().unwrap());
        let progress = transfer.progress().unwrap();
        if progress.phase == R1DfuPhase::Complete {
            break;
        }
        assert_ne!(progress.phase, R1DfuPhase::Failed, "{progress:?}");
        assert!(
            Instant::now() < r.deadline,
            "transfer stalled: {progress:?}"
        );
        if progress.application && progress.attempt > previous_attempt {
            retry_events += 1;
        }
        previous_attempt = progress.attempt;
        now = (now + 1).max(progress.ready_at_ms);
        if let Some(write) = transfer.next_write(now).unwrap() {
            let mut data = write.data.clone();
            if write.characteristic == uuid::R1_DFU_PACKET {
                packets += 1;
                if corrupt && packets == 40 {
                    data[0] ^= 1;
                    corruptions += 1;
                }
            }
            r.write(&boot, &write.characteristic, &data, write.with_response);
            r.drain_upload_notifications(&transfer, &boot, now);
            assert!(transfer.write_completed(write.ticket, None, now).unwrap());
            r.drain_upload_notifications(&transfer, &boot, now);
        } else {
            r.drain_upload_notifications(&transfer, &boot, now);
            let event = r.recv();
            r.messages.push(event);
            r.drain_upload_notifications(&transfer, &boot, now);
        }
    }
    let progress = transfer.progress().unwrap();
    assert_eq!(progress.phase, R1DfuPhase::Complete, "{progress:?}");
    assert_eq!(corruptions, usize::from(corrupt));
    assert_eq!(retry_events, usize::from(corrupt));
    assert_eq!(notifications.len(), usize::from(corrupt));
    if corrupt {
        assert_eq!(notifications[0].kind, R1DfuEventKind::ObjectRetry);
        assert_eq!(notifications[0].label, "R1_DFU_OBJECT_RETRY");
        assert_eq!(notifications[0].cause, R1DfuErrorCode::CrcMismatch);
        assert!(notifications[0].summary.contains("CRC mismatch"));
    }
    let snapshot = r.session.snapshot();
    assert_eq!(snapshot["r1"]["dfu"]["completed"], true);
    assert_eq!(snapshot["r1"]["dfu"]["mode"], "app");
    assert_eq!(
        snapshot["r1"]["dfu"]["target"]["firmware_offset"],
        image.len()
    );
    assert_eq!(
        snapshot["r1"]["dfu"]["target"]["firmware_crc32"],
        even_emulator_core::r1::dfu::dfu_crc32(&image, None)
    );
    r.session.stop();
}

#[test]
#[ignore = "requires Renode and the original R1 2.5.0.0005 firmware"]
fn one_corrupt_packet_retries_once_and_installs_full_firmware() {
    install_firmware(true, false);
}

#[test]
#[ignore = "requires Renode and the original R1 2.5.0.0005 firmware"]
fn buttonless_reconnect_installs_unmodified_firmware() {
    install_firmware(false, false);
}

#[test]
#[ignore = "requires Renode and the original R1 2.5.0.0005 firmware"]
fn already_in_bootloader_reconnects_without_buttonless_service() {
    install_firmware(false, true);
}
