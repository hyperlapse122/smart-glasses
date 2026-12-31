use even_emulator_bridge::{BridgeConfig, Clock};
use even_testing::{Emulator, TestError};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

fn listeners(startup: &Value) -> [SocketAddr; 2] {
    let gatt = startup["port"].as_u64().unwrap().try_into().unwrap();
    let control = startup["controlUrl"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .unwrap();
    [SocketAddr::from(([127, 0, 0, 1], gatt)), control]
}

fn assert_listeners(addresses: [SocketAddr; 2], open: bool) {
    for address in addresses {
        let result = TcpStream::connect_timeout(&address, Duration::from_secs(2));
        if open {
            result.expect("fixture listener should accept connections");
        } else {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionRefused);
        }
    }
}

#[test]
#[ignore = "requires Renode and original R1 firmware"]
fn bridge_can_restart_in_place_and_owner_drop_closes_both_listeners() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let ring = cache.join("r1/2.5.0.0005");
    let emulator = Emulator::new(
        json!({
            "r1App": ring.join("application.bin"),
            "r1Dat": ring.join("application.dat"),
        })
        .to_string(),
    )
    .unwrap();
    let start = || -> Value {
        let info = emulator
            .start_bridge_with(BridgeConfig {
                port: Some(0),
                clock: Clock::Host,
                ..Default::default()
            })
            .unwrap();
        serde_json::from_str(&info).unwrap()
    };
    let time = || {
        let status: Value =
            serde_json::from_str(&emulator.command("status".into(), "{}".into()).unwrap()).unwrap();
        status["time_ms"].as_u64().unwrap()
    };

    let startup = start();
    let addresses = listeners(&startup);
    assert_listeners(addresses, true);
    assert!(
        startup == start(),
        "repeated start should reuse both listeners and credentials"
    );
    let before = time();
    emulator.stop_bridge();
    assert_listeners(addresses, false);
    assert!(matches!(
        emulator.command("bridge_commands".into(), "{}".into()),
        Err(TestError::Invalid { .. })
    ));
    emulator
        .command("advance".into(), r#"{"ms":100}"#.into())
        .unwrap();
    let restarted = start();
    assert_eq!(time(), before + 100);
    assert_listeners(listeners(&restarted), true);
    drop(emulator);
    assert_listeners(listeners(&restarted), false);
}
