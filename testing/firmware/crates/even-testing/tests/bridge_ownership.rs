//! Bridge/session ownership after repeated close and owner release.
use even_emulator_bridge::{Bind, Bridge, BridgeConfig, Clock};
use even_emulator_core::{config::EmulatorConfig, session::EmulatorSession};
use std::sync::Arc;
#[test]
#[ignore = "requires Renode and original R1 firmware"]
fn close_is_idempotent_and_bridge_owns_its_session() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let folder = cache.join("r1/2.5.0.0005");
    let session = Arc::new(
        EmulatorSession::new(EmulatorConfig {
            r1_app: Some(folder.join("application.bin")),
            r1_dat: Some(folder.join("application.dat")),
            ..Default::default()
        })
        .unwrap(),
    );
    session.start().unwrap();
    let config = || BridgeConfig {
        port: Some(0),
        bind: Bind::Loopback,
        clock: Clock::Host,
        ..BridgeConfig::default()
    };
    for _ in 0..3 {
        let mut bridge = Bridge::start(Arc::clone(&session), config()).unwrap();
        assert!(bridge.startup().url.starts_with("ws://127.0.0.1:"));
        bridge.service();
        bridge.close();
        bridge.close();
        assert!(bridge.commands().is_empty());
    }
    {
        let abandoned = Bridge::start(Arc::clone(&session), config()).unwrap();
        drop(abandoned);
    }
    assert_eq!(session.status()["backend"], "renode");
    let mut stopped = Bridge::start(Arc::clone(&session), config()).unwrap();
    session.stop();
    session.stop();
    stopped.service();
    stopped.close();
    stopped.close();
    drop(stopped);
    drop(session);
    let orphan = Arc::new(
        EmulatorSession::new(EmulatorConfig {
            r1_app: Some(folder.join("application.bin")),
            r1_dat: Some(folder.join("application.dat")),
            ..Default::default()
        })
        .unwrap(),
    );
    orphan.start().unwrap();
    let weak = Arc::downgrade(&orphan);
    let mut bridge = Bridge::start(Arc::clone(&orphan), config()).unwrap();
    drop(orphan);
    assert!(weak.upgrade().is_some());
    bridge.service();
    bridge.close();
    drop(bridge);
    assert!(weak.upgrade().is_none());
}
