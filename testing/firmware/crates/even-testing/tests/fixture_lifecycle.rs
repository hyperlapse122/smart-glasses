//! The public fixture remains usable after a bridge is stopped repeatedly.
use even_testing::Emulator;
use serde_json::{Value, json};
#[test]
#[ignore = "requires Renode and original R1 firmware"]
fn live_fixture_reports_startup_and_idempotently_stops_bridge() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let ring = cache.join("r1/2.5.0.0005");
    let e = Emulator::new(
        json!({"r1App":ring.join("application.bin"),"r1Dat":ring.join("application.dat")})
            .to_string(),
    )
    .unwrap();
    let startup: Value = serde_json::from_str(&e.start_bridge().unwrap()).unwrap();
    let port = startup["port"].as_u64().unwrap();
    assert!(port > 0);
    assert_eq!(startup["url"], format!("ws://127.0.0.1:{port}/"));
    assert!(!startup["token"].as_str().unwrap().is_empty());
    assert_eq!(startup["emulator"]["backend"], "renode");
    assert_eq!(startup["emulator"]["executesFirmware"], true);
    let status: Value =
        serde_json::from_str(&e.command("status".into(), "{}".into()).unwrap()).unwrap();
    assert_eq!(status["backend"], "renode");
    assert_eq!(status["executes_firmware"], true);
    let snapshot: Value =
        serde_json::from_str(&e.command("snapshot".into(), "{}".into()).unwrap()).unwrap();
    assert!(snapshot.is_object());
    let events: Value =
        serde_json::from_str(&e.command("events".into(), "{}".into()).unwrap()).unwrap();
    assert!(events.is_array());
    e.stop_bridge();
    e.stop_bridge();
    assert!(std::net::TcpStream::connect(("127.0.0.1", port as u16)).is_err());
    e.shutdown();
    e.shutdown();
    assert!(e.command("status".into(), "{}".into()).is_err());
}
