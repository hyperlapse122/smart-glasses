//! End-to-end, independently pinned WebSocket installation. No simulated ACKs.
use super::*;
use even_emulator_core::g2::ota;
use std::{env, fs, path::PathBuf, process::Command};

fn connect_lens(phone: &mut Phone, role: Role, peer: &str) {
    phone.session.connect(role, peer.into()).unwrap();
    loop {
        phone.dispatch();
        let snap = phone.session.snapshot();
        assert!(snap.error.is_none(), "{snap:?}");
        if snap
            .links
            .iter()
            .any(|l| l.role == role && l.phase == LinkPhase::Ready)
        {
            return;
        }
        phone.receive();
    }
}

fn install(target: Role) {
    assert_eq!(env::var("EVEN_G2_CAPTURE_INSTALL").as_deref(), Ok("1"));
    let cache = env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let version = env::var("EVEN_TEST_G2_TARGET").unwrap_or_else(|_| ota::PREVIOUS_VERSION.into());
    let (baseline, digest) = match version.as_str() {
        ota::VERSION => (ota::PREVIOUS_VERSION, ota::PREVIOUS_BUNDLE_SHA256),
        ota::PREVIOUS_VERSION => (
            "2.4.1.4",
            "1706cf2fecf787a101a97e0abeb7646b55a5964cbcf1cb1c2015564d48bbe306",
        ),
        _ => panic!("unsupported target"),
    };
    let bundle = |v: &str| cache.join("g2").join(v).join("bundle.bin");
    let source = bundle(baseline);
    assert_eq!(ota::sha256_hex(&fs::read(&source).unwrap()), digest);
    let destination = bundle(&version);
    let data = fs::read(&destination).unwrap();
    let image = ota::parse_bundle_typed(&data).unwrap();
    ota::assert_pinned(&image, &version).unwrap();
    let blocks: usize = image
        .components
        .iter()
        .map(|c| c.payload.len().div_ceil(ota::OTA_BLOCK_BYTES))
        .sum();
    let work = tempfile::tempdir().unwrap();
    let (peer, folder) = match target {
        Role::G2Left => ("g2_l", "g2/left"),
        Role::G2Right => ("g2_r", "g2"),
        Role::R1 => unreachable!(),
    };
    eprintln!("{peer}: {baseline} -> {version}, {blocks} expected blocks");
    let (host, mut phone) = configured_phone(json!({
        "storageDir": work.path(), "g2Bundle":source, "g2DualFirmware":true,
        "g2OtaReboot":true, "g2StartUi":false
    }));
    phone.deadline = Instant::now() + Duration::from_secs(7200);
    phone.negotiate_ota = true;
    phone.server_clock = true;
    if let MaybeTlsStream::Plain(tcp) = phone.socket.get_mut() {
        tcp.set_read_timeout(Some(Duration::from_secs(300)))
            .unwrap();
    }
    let devices = phone.session.snapshot().devices;
    for id in ["g2_l", "g2_r"] {
        assert!(devices.iter().any(|d| d.device_id == id));
    }
    connect_lens(&mut phone, Role::G2Right, "g2_r");
    phone.session.disconnect(Role::G2Right).unwrap();
    phone.dispatch();
    connect_lens(&mut phone, target, peer);
    let capture = work.path().join(folder);
    let uart = capture.join("uart1.txt");
    let mut now = phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
        .as_i64()
        .unwrap();
    // The right emulator can start with its UART attached after the boot
    // banner. The SHA-256 pin above identifies the exact input in both modes.
    // Reject conflicting banners and only count new output after the transfer.
    let original = fs::read(&uart).unwrap();
    let text = String::from_utf8_lossy(&original);
    let banner = text
        .lines()
        .find(|line| line.contains("software version: V"));
    if let Some(line) = banner {
        assert!(
            line.contains(&format!("software version: V{baseline}")),
            "unexpected source banner {line}"
        );
    }
    eprintln!(
        "{peer}: pinned input {digest}, baseline UART present={}, offset={}",
        banner.is_some(),
        original.len()
    );
    phone.session.tick(now).unwrap();
    phone.session.drain_events();
    if env::var("EVEN_G2_DEDICATED_LINK").as_deref() == Ok("1") {
        let original_generation = phone.connections[&target].1;
        phone
            .session
            .start_g2_firmware_install(target, peer.into(), version.clone(), data)
            .unwrap();
        phone.dispatch();
        assert_ne!(phone.connections[&target].1, original_generation);
        eprintln!("{peer}: dedicated OTA connection established");
    } else {
        phone
            .session
            .start_g2_firmware_update(target, version.clone(), data)
            .unwrap();
    }
    let mut accepted = 0;
    let mut log_at = 0;
    loop {
        phone.dispatch();
        for ev in phone.session.drain_events() {
            if ev.role == target
                && let Some(ack) = ota::parse_ota_ack(&ev.payload)
                && ack.opcode == ota::OP_END
                && ota::OTA_END_OK.contains(&ack.status)
            {
                eprintln!(
                    "component {} accepted at {now} ms",
                    ota::EXPECTED_COMPONENTS[accepted]
                );
                accepted += 1;
            }
        }
        let snap = phone.session.snapshot();
        if phone.batch_writes >= log_at {
            eprintln!(
                "batch={} phase={:?} elapsed={:?}",
                phone.batch_writes,
                snap.g2_ota_phase,
                phone.start.elapsed()
            );
            log_at += 100;
        }
        match snap.g2_ota_phase.as_deref() {
            Some("Complete") => break,
            Some("Failed" | "Cancelled") | None => panic!("{snap:?}"),
            _ => {}
        }
        now = phone.request(json!({"type":"wait_clock","untilMs":now+100}))["timeMs"]
            .as_i64()
            .unwrap();
        phone.session.tick(now).unwrap();
    }
    assert_eq!(accepted, 6);
    assert!(phone.batch_writes >= blocks);
    let boot = Instant::now();
    loop {
        let log = fs::read(&uart).unwrap();
        if log.get(original.len()..).is_some_and(|bytes| {
            String::from_utf8_lossy(bytes).contains(&format!("software version: V{version}"))
        }) && fs::metadata(capture.join("ota-mram.bin")).is_ok_and(|m| m.len() == 0x400000)
        {
            break;
        }
        assert!(
            boot.elapsed() < Duration::from_secs(240),
            "missing version or MRAM"
        );
        now = phone.request(json!({"type":"wait_clock","untilMs":now+250}))["timeMs"]
            .as_i64()
            .unwrap();
    }
    let verifier = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/emulator/verify-g2-storage.py");
    assert!(
        Command::new("uv")
            .arg("run")
            .arg(verifier)
            .arg(destination)
            .arg(capture)
            .arg("--installed")
            .status()
            .unwrap()
            .success()
    );
    let connection = phone.request(json!({"type":"connect","peer":peer}));
    assert_eq!(connection["otaBlock"], true);
    assert_eq!(connection["emulator"]["executesFirmware"], true);
    phone.request(json!({"type":"disconnect","connectionId":connection["connectionId"]}));
    phone.socket.close(None).unwrap();
    host.stop_bridge();
    host.shutdown();
    eprintln!(
        "{peer} verified UART {version}, installed storage, {} ordered block writes and reconnect",
        phone.batch_writes
    );
}

#[test]
#[ignore = "requires Renode, source and target firmware, EVEN_G2_CAPTURE_INSTALL=1 and uv"]
fn right() {
    install(Role::G2Right);
}
#[test]
#[ignore = "requires Renode, source and target firmware, EVEN_G2_CAPTURE_INSTALL=1 and uv"]
fn left() {
    install(Role::G2Left);
}
