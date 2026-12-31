//! Adapted from the pinned recovery test to use one board at a time.

use even_emulator_core::config::EmulatorConfig;
use even_emulator_core::session::EmulatorSession;
use serde_json::json;

mod common;

fn config() -> Option<EmulatorConfig> {
    let config = EmulatorConfig {
        g2_bundle: Some(common::g2_bundle_fixture("G2 recovery")?),
        g2_delay_patch: true,
        g2_start_ui: false,
        ..Default::default()
    };
    if config.find_renode().is_none() {
        common::skip_or_fail("G2 recovery: renode executable not found");
        return None;
    }
    Some(config)
}

fn start(config: EmulatorConfig) -> EmulatorSession {
    let session = EmulatorSession::new(config).expect("create G2 session");
    session.start().expect("cold-start G2");
    session
}

fn assert_ready(session: &EmulatorSession) {
    let snapshot = session.snapshot();
    assert_eq!(snapshot["g2"]["fault"], serde_json::Value::Null);
    assert_eq!(
        snapshot["g2"]["executor"]["checkpoints"]["hci_reset_complete"],
        true
    );
}

fn open_codec(session: &mut EmulatorSession) {
    session
        .inject("g2", "shell", json!({"line": "codec open"}))
        .expect("open codec");
    common::wait_until(session, "codec UART output", 1500, 50, |session| {
        session
            .get_file("g2/uart3.bin")
            .is_some_and(|bytes| bytes.starts_with(b"BUXX"))
    });
}

#[test]
fn g2_snapshot_recovery_clears_the_codec_capture() {
    let Some(config) = config() else {
        return;
    };
    let mut board = start(config);
    assert_ready(&board);
    for _ in 0..2 {
        open_codec(&mut board);
        assert!(
            !board
                .get_file("g2/uart3.bin")
                .unwrap_or_default()
                .is_empty()
        );
        board.reset(Some("g2")).expect("restore G2 boot snapshot");
        assert_ready(&board);
        assert!(
            board
                .get_file("g2/uart3.bin")
                .unwrap_or_default()
                .is_empty()
        );
    }
    board.stop();
}
