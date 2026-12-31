//! Original G2 application firmware and typed SDK coordinator. Corrupt the
//! first payload byte, leaving the original checksum untouched.
use even_emulator_core::{
    config::EmulatorConfig, g2::ota, session::EmulatorSession, util::hex_to_bytes,
};
use even_sdk::firmware::{G2OtaTransfer, Stage};
use std::path::PathBuf;

#[test]
#[ignore = "requires Renode and the G2 2.5.1.12 bundle"]
fn lens_rejects_damaged_blocks_and_sdk_honors_retry_limit() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let path = cache.join("g2/2.5.1.12/bundle.bin");
    let bundle = std::fs::read(&path).unwrap();
    let session = EmulatorSession::new(EmulatorConfig {
        g2_bundle: Some(path),
        g2_start_ui: false,
        ..Default::default()
    })
    .unwrap();
    session.start().unwrap();
    session
        .g2_send(
            &serde_json::json!("0x80"),
            Some("080410651a0408011004"),
            0,
            None,
            247,
            "g2_r",
        )
        .unwrap();
    let mut transfer = G2OtaTransfer::from_pinned_bundle(&bundle, "2.5.1.12").unwrap();
    let mut now = 0;
    let mut bad = 0;
    let mut accepted = 0;
    for _ in 0..32 {
        if transfer.stage() == Stage::Failed {
            break;
        }
        if transfer.stage() == Stage::RetryDelay {
            assert!(transfer.poll(now + 79).is_none());
            now += 80;
        }
        let mut batch = transfer.poll(now).expect("next OTA operation");
        // One damaged block retries and then succeeds. The following block
        // exhausts the per-block and per-component budgets.
        let corrupt = batch.opcode == ota::OP_BLOCK && (bad == 0 || accepted > 0);
        if corrupt {
            let first = batch
                .frames
                .iter_mut()
                .find(|f| f[6] == ota::OTA_SID_BLOCK && f[5] == 1)
                .expect("first OTA data fragment");
            first[8] ^= 0x40;
        }
        let reply = session
            .send_wire("g2", "g2_r_ota", &batch.frames.concat())
            .unwrap();
        let ack = reply["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["channel"] == "g2_r_ota")
            .filter_map(|item| ota::parse_ota_ack(&hex_to_bytes(item["hex"].as_str()?).ok()?))
            .find(|ack| ack.sequence == batch.sequence && ack.opcode == batch.opcode)
            .unwrap_or_else(|| panic!("missing OTA ACK for {} at step {now}", batch.opcode));
        if corrupt {
            assert_eq!(ack.status, 3, "expected CRC_ERR");
            bad += 1;
        } else {
            assert!(ack.ok(), "{ack:?}");
            if batch.opcode == ota::OP_BLOCK {
                accepted += 1;
            }
        }
        eprintln!("G2 OTA reply {ack:?}");
        assert!(transfer.acknowledge(&ack, now), "{ack:?}");
    }
    assert_eq!(bad, 10);
    assert_eq!(accepted, 1);
    assert_eq!(transfer.stage(), Stage::Failed);
    assert_eq!(transfer.progress().0, 0);
    assert!(transfer.poll(now + 20_000).is_none());
    session.stop();
}
