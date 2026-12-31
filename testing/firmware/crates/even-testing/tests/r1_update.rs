//! Renode runs both real R1 applications. The release archive omits the
//! bootloader, so the emulator handles its Nordic endpoint with DfuTarget.
use even_emulator_core::{
    config::EmulatorConfig,
    r1::dfu,
    session::EmulatorSession,
    util::{bytes_to_hex, hex_to_bytes},
};
use even_sdk::r1_dfu::{R1DfuPhase, R1FirmwareTransfer};
use serde_json::json;
use std::path::PathBuf;

fn confirm_pair(session: &EmulatorSession) {
    session.inject("r1", "connected", json!({})).unwrap();
    let pair = session
        .send_wire(
            "r1",
            "r1",
            &hex_to_bytes("00cd13d2fa64016434120200080d00632701").unwrap(),
        )
        .unwrap();
    assert!(
        pair["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["hex"] == "00a28e2f0364016434120300080d00632b00")
    );
}

#[test]
#[ignore = "requires Renode and the original 2.5.0.0005 and 2.5.1.0007 R1 applications"]
fn sdk_updates_pinned_r1_and_authenticates_after_reopen() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let old = cache.join("r1/2.5.0.0005");
    let new = cache.join("r1/2.5.1.0007");
    let read = |base: &PathBuf, file: &str| std::fs::read(base.join(file)).unwrap();
    let init = read(&new, "application.dat");
    let app = read(&new, "application.bin");
    let storage = tempfile::tempdir().unwrap();
    let session = EmulatorSession::new(EmulatorConfig {
        r1_app: Some(old.join("application.bin")),
        r1_dat: Some(old.join("application.dat")),
        storage_dir: Some(storage.path().to_owned()),
        ..Default::default()
    })
    .unwrap();
    let config = session.config();
    session.start().unwrap();
    assert_eq!(
        session.snapshot()["r1"]["firmware"]["version"],
        "2.5.0.0005"
    );
    let upload = R1FirmwareTransfer::new("2.5.1.0007".into(), init.clone(), app.clone()).unwrap();
    assert!(
        R1FirmwareTransfer::new(
            "2.5.1.0007".into(),
            read(&old, "application.dat"),
            app.clone()
        )
        .is_err()
    );
    session
        .inject(
            "r1",
            "dfu_mode",
            json!({"init":bytes_to_hex(&init),"firmware":bytes_to_hex(&app)}),
        )
        .unwrap();
    let mut packets = 0;
    let mut now = 0;
    for _ in 0..40_000 {
        let progress = upload.progress().unwrap();
        if progress.phase == R1DfuPhase::Complete {
            break;
        }
        assert_ne!(progress.phase, R1DfuPhase::Failed, "{progress:?}");
        now = (now + 1).max(progress.ready_at_ms);
        let write = upload
            .next_write(now)
            .unwrap()
            .unwrap_or_else(|| panic!("missing write: {progress:?}"));
        let endpoint = match write.characteristic.as_str() {
            dfu::DFU_CONTROL_UUID => {
                assert!(write.with_response);
                "dfu_control"
            }
            dfu::DFU_PACKET_UUID => {
                assert!(!write.with_response);
                assert!(write.data.len() <= 20);
                packets += 1;
                "dfu_packet"
            }
            other => panic!("unexpected endpoint {other}"),
        };
        let response = session.send_wire("r1", endpoint, &write.data).unwrap();
        if now % 2 == 0 {
            assert!(upload.write_completed(write.ticket, None, now).unwrap());
        }
        for item in response["outgoing"].as_array().unwrap() {
            let bytes = hex_to_bytes(item["hex"].as_str().unwrap()).unwrap();
            assert!(
                upload.notification(bytes, now).unwrap(),
                "{progress:?} {item}"
            );
        }
        if now % 2 != 0 {
            assert!(upload.write_completed(write.ticket, None, now).unwrap());
        }
    }
    assert_eq!(upload.progress().unwrap().phase, R1DfuPhase::Complete);
    assert!(packets > 31_000);
    let snapshot = session.snapshot();
    assert_eq!(snapshot["r1"]["dfu"]["rebooted"], true);
    assert_eq!(snapshot["r1"]["firmware"]["version"], "2.5.1.0007");
    assert_eq!(
        std::fs::read(
            snapshot["r1"]["executor"]["firmware_path"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        app
    );
    confirm_pair(&session);
    session.stop();
    drop(session);
    let session = EmulatorSession::new(config).unwrap();
    session.start().unwrap();
    assert_eq!(
        session.snapshot()["r1"]["firmware"]["version"],
        "2.5.1.0007"
    );
    confirm_pair(&session);
    session.stop();
    eprintln!(
        "DFU data packets: {packets}, image size: {}, reopen authenticated",
        app.len()
    );
}
