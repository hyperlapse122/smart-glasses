use even_emulator_bridge::{Bind, BridgeConfig, Clock};
use even_testing::{BridgeClock, BridgeOptions, Emulator, TestError};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tungstenite::{Message, stream::MaybeTlsStream};

#[test]
fn explicit_bridge_settings_have_fixture_defaults_and_validate_before_listening() {
    let defaults = BridgeConfig::try_from(BridgeOptions::default()).unwrap();
    assert_eq!(defaults.port, Some(0));
    assert!(defaults.bind == Bind::Loopback);
    assert_eq!(defaults.clock, BridgeConfig::default().clock);
    assert!(defaults.token.is_none());
    assert!(!defaults.strict_notification_mtu);

    let configured = BridgeConfig::try_from(BridgeOptions {
        port: Some(65535),
        lan: true,
        clock: Some(BridgeClock::Bridge),
        pump_interval_ms: Some(1),
        pump_step_ms: Some(1000),
        max_write_queue: Some(1024),
        event_page_size: Some(2000),
        strict_notification_mtu: true,
        ..BridgeOptions::default()
    })
    .unwrap();
    assert!(configured.bind == Bind::Lan);
    assert_eq!(configured.port, Some(65535));
    assert_eq!(
        configured.clock,
        Clock::Bridge {
            interval: Duration::from_millis(1),
            step_ms: 1000,
        }
    );
    assert_eq!(configured.max_write_queue, 1024);
    assert_eq!(configured.event_page_size, 2000);
    assert!(configured.strict_notification_mtu);
    assert!(configured.service_support.is_none());

    for options in [
        BridgeOptions {
            pump_interval_ms: Some(0),
            ..Default::default()
        },
        BridgeOptions {
            pump_step_ms: Some(1001),
            ..Default::default()
        },
        BridgeOptions {
            max_write_queue: Some(1025),
            ..Default::default()
        },
        BridgeOptions {
            event_page_size: Some(u32::MAX),
            ..Default::default()
        },
        BridgeOptions {
            token: Some("invalid token".into()),
            ..Default::default()
        },
        BridgeOptions {
            clock: Some(BridgeClock::Host),
            pump_interval_ms: Some(10),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            BridgeConfig::try_from(options),
            Err(TestError::Invalid { .. })
        ));
    }
}

#[test]
#[ignore = "requires Renode and original R1 firmware"]
fn host_services_clock_and_observes_ordered_bridge_evidence() {
    let firmware =
        PathBuf::from(std::env::var_os("EVEN_FIRMWARE_CACHE").unwrap()).join("r1/2.5.0.0005");
    let emulator = Emulator::new(
        json!({
            "r1App": firmware.join("application.bin"),
            "r1Dat": firmware.join("application.dat"),
        })
        .to_string(),
    )
    .unwrap();
    assert!(matches!(
        emulator.bridge_service(),
        Err(TestError::Invalid { .. })
    ));
    assert!(matches!(
        emulator.start_bridge_with_options(BridgeOptions {
            event_page_size: Some(0),
            ..Default::default()
        }),
        Err(TestError::Invalid { .. })
    ));

    let startup: Value = serde_json::from_str(
        &emulator
            .start_bridge_with_options(BridgeOptions {
                clock: Some(BridgeClock::Host),
                token: Some("local-bridge-test-token".into()),
                max_write_queue: Some(8),
                event_page_size: Some(4),
                ..Default::default()
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(startup["bind"], "loopback");
    let url = startup["url"].as_str().unwrap();
    let token = startup["token"].as_str().unwrap();
    assert!(url.starts_with("ws://127.0.0.1:"));
    assert!(
        token == "local-bridge-test-token",
        "explicit token was ignored"
    );
    assert!(matches!(
        emulator.drive_clock(Some(-1)),
        Err(TestError::Invalid { .. })
    ));
    assert_eq!(emulator.drive_clock(Some(50)).unwrap(), 0);

    let (mut client, _) = tungstenite::connect(format!("{url}?token={token}"))
        .expect("local authenticated handshake");
    let MaybeTlsStream::Plain(tcp) = client.get_ref() else {
        panic!("expected a loopback TCP connection");
    };
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for request in [
        json!({"type":"wait_clock", "requestId":1, "untilMs":50}),
        json!({"type":"scan_stop", "requestId":2}),
    ] {
        client.send(Message::text(request.to_string())).unwrap();
    }
    let reply: Value = serde_json::from_str(client.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(reply["requestId"], 2);
    emulator
        .command("advance".into(), r#"{"ms":50}"#.into())
        .unwrap();
    assert_eq!(emulator.drive_clock(Some(50)).unwrap(), 0);
    emulator.bridge_service().unwrap();
    let reply: Value = serde_json::from_str(client.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(reply["requestId"], 1);
    assert_eq!(reply["result"]["timeMs"], 50);
    assert_eq!(emulator.drive_clock(None).unwrap(), 50);

    let raw = emulator.bridge_evidence(0, Some(0)).unwrap();
    for field in ["token", "pairingCode", "controlToken"] {
        let credential = startup[field].as_str().unwrap();
        assert!(!raw.contains(credential), "evidence exposed {field}");
    }
    let evidence: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(evidence["url"], startup["url"]);
    assert_eq!(evidence["port"], startup["port"]);
    assert_eq!(evidence["emulator"]["executesFirmware"], true);
    assert_eq!(evidence["status"]["backend"], "renode");
    assert!(evidence["snapshot"].is_object());
    let events = evidence["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    let next = events[0]["seq"].as_u64().unwrap();
    let last = evidence["lastEventSeq"].as_u64().unwrap();
    let remaining: Value =
        serde_json::from_str(&emulator.bridge_evidence(next, None).unwrap()).unwrap();
    let remaining = remaining["events"].as_array().unwrap();
    assert!(!remaining.is_empty());
    let mut prior = next;
    for item in remaining {
        let seq = item["seq"].as_u64().unwrap();
        assert!(seq > prior && seq <= last);
        prior = seq;
    }
    let commands: Value = serde_json::from_str(&emulator.bridge_commands().unwrap()).unwrap();
    assert_eq!(commands.as_array().unwrap().len(), 1);
    assert_eq!(commands[0]["type"], "scan_stop");
    assert_eq!(evidence["commands"], commands);

    drop(client);
    emulator.stop_bridge();
    assert!(matches!(
        emulator.bridge_evidence(0, None),
        Err(TestError::Invalid { .. })
    ));
    emulator.shutdown();
    assert!(matches!(emulator.bridge_commands(), Err(TestError::Closed)));
}
