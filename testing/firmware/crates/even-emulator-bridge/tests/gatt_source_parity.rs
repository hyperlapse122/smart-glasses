//! Source GATT transport parity against Renode, with real WebSocket messages.
use even_emulator_bridge::{Bind, Bridge, BridgeConfig, Clock, gatt::uuid};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::Message;
#[path = "../../even-emulator-core/tests/common/mod.rs"]
mod common;
type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
// The firmware-backed client grants each predicate at least two minutes.
// Keep a single deadline even when unrelated frames arrive continuously.
const FIRMWARE_WAIT: Duration = Duration::from_secs(120);

async fn recv(client: &mut Client) -> Value {
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    loop {
        let frame = tokio::time::timeout_at(deadline, client.next())
            .await
            .expect("WebSocket deadline")
            .expect("closed")
            .expect("frame");
        if let Message::Text(text) = frame {
            return serde_json::from_str(text.as_str()).expect("server JSON");
        }
    }
}
async fn command(client: &mut Client, body: Value, events: &mut Vec<Value>) -> Value {
    let id = body["requestId"].clone();
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    client.send(Message::text(body.to_string())).await.unwrap();
    loop {
        let event = tokio::time::timeout_at(deadline, recv(client))
            .await
            .expect("firmware command response deadline");
        if event["requestId"] == id {
            return event;
        }
        events.push(event);
    }
}
fn assert_error(value: &Value, id: &str, code: &str) {
    assert_eq!(value["type"], "error", "{value}");
    assert_eq!(value["requestId"], id, "{value}");
    assert_eq!(value["code"], code, "{value}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and a separately supplied G2 firmware bundle"]
async fn errors_keep_request_ids_and_closed_connections_stay_stale() {
    let config = common::g2_config("GATT source parity").expect("G2 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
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
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let mut events = vec![];
    let connected = command(
        &mut c,
        json!({"type":"connect","requestId":"connect","peer":"g2_r"}),
        &mut events,
    )
    .await;
    assert_eq!(connected["command"], "connect");
    assert_eq!(connected["result"]["emulator"]["modeledRingBinding"], false);
    let conn = connected["result"]["connectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let unknown = command(
        &mut c,
        json!({"type":"no_such_command","requestId":"unknown-1"}),
        &mut events,
    )
    .await;
    assert_error(&unknown, "unknown-1", "UNKNOWN_COMMAND");
    c.send(Message::text("{not-json")).await.unwrap();
    let invalid = recv(&mut c).await;
    assert_eq!(invalid["type"], "error");
    assert_eq!(invalid["code"], "INVALID_JSON");
    assert!(invalid["requestId"].is_null());
    let bad64=command(&mut c,json!({"type":"write","requestId":"bad64","connectionId":conn,"characteristic":uuid::G2_CONTROL_WRITE,"data":"***not-base64***","withResponse":false}),&mut events).await;
    assert_error(&bad64, "bad64", "INVALID_BASE64");
    let unknown_char=command(&mut c,json!({"type":"write","requestId":"bad-char","connectionId":conn,"characteristic":"00000000-0000-4000-8000-000000000000","data":"","withResponse":false}),&mut events).await;
    assert_error(&unknown_char, "bad-char", "UNKNOWN_CHARACTERISTIC");
    let missing = command(
        &mut c,
        json!({"type":"disconnect","requestId":"missing","connectionId":"conn-g2_r-999"}),
        &mut events,
    )
    .await;
    assert_error(&missing, "missing", "UNKNOWN_CONNECTION");
    let bad_conn = command(
        &mut c,
        json!({"type":"disconnect","requestId":"bad-conn","connectionId":"nope"}),
        &mut events,
    )
    .await;
    assert_error(&bad_conn, "bad-conn", "INVALID_CONNECTION_ID");
    let disconnected = command(
        &mut c,
        json!({"type":"disconnect","requestId":"close","connectionId":conn}),
        &mut events,
    )
    .await;
    assert_eq!(disconnected["command"], "disconnect");
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == conn)
    {
        events.push(recv(&mut c).await);
    }
    let event = events
        .iter()
        .find(|e| e["type"] == "disconnected" && e["connectionId"] == conn)
        .unwrap();
    assert_eq!(event["reason"], "requested");
    let stale_write=command(&mut c,json!({"type":"write","requestId":"stale-write","connectionId":conn,"characteristic":uuid::G2_CONTROL_WRITE,"data":"","withResponse":false}),&mut events).await;
    assert_error(&stale_write, "stale-write", "STALE_CONNECTION");
    let stale_disconnect = command(
        &mut c,
        json!({"type":"disconnect","requestId":"stale-disconnect","connectionId":conn}),
        &mut events,
    )
    .await;
    assert_error(&stale_disconnect, "stale-disconnect", "STALE_CONNECTION");
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and a separately supplied G2 firmware bundle"]
async fn websocket_auth_accepts_bearer_and_query_tokens() {
    use tokio_tungstenite::tungstenite::{Error, client::IntoClientRequest};
    let config =
        common::g2_config("GATT authentication parity").expect("G2 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    assert!(startup.url.starts_with("ws://127.0.0.1:"));
    assert!(startup.token.len() > 20);
    for url in [
        startup.url.clone(),
        format!("{}?token=wrong-token", startup.url),
    ] {
        let err = tokio_tungstenite::connect_async(url).await.unwrap_err();
        assert!(
            matches!(err,Error::Http(ref r) if r.status().as_u16()==401),
            "{err:?}"
        );
    }
    let mut bad = startup.url.as_str().into_client_request().unwrap();
    bad.headers_mut()
        .insert("Authorization", "Bearer wrong-token".parse().unwrap());
    let err = tokio_tungstenite::connect_async(bad).await.unwrap_err();
    assert!(
        matches!(err,Error::Http(ref r) if r.status().as_u16()==401),
        "{err:?}"
    );
    let mut good = startup.url.as_str().into_client_request().unwrap();
    good.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", startup.token).parse().unwrap(),
    );
    let (mut header, _) = tokio_tungstenite::connect_async(good).await.unwrap();
    let mut events = vec![];
    let scan = command(
        &mut header,
        json!({"type":"scan_start","requestId":"scan"}),
        &mut events,
    )
    .await;
    assert_eq!(scan["command"], "scan_start");
    let (mut query, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let stop = command(
        &mut query,
        json!({"type":"scan_stop","requestId":"stop"}),
        &mut events,
    )
    .await;
    assert_eq!(stop["command"], "scan_stop");
    header.close(None).await.unwrap();
    query.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 and R1 firmware"]
async fn three_connections_expose_original_characteristic_mappings() {
    let mut config =
        common::both_config("three peer mappings").expect("firmware and Renode required");
    config.g2_dual_firmware = true;
    config.g2_ota_reboot = true;
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    for (peer, expected) in [
        (
            "g2_r",
            vec![
                uuid::DEVICE_NAME,
                uuid::G2_CONTROL_WRITE,
                uuid::G2_CONTROL_NOTIFY,
                uuid::G2_FILE_WRITE,
                uuid::G2_FILE_NOTIFY,
                uuid::G2_OTA_WRITE,
                uuid::G2_OTA_NOTIFY,
            ],
        ),
        (
            "g2_l",
            vec![
                uuid::DEVICE_NAME,
                uuid::G2_CONTROL_WRITE,
                uuid::G2_CONTROL_NOTIFY,
                uuid::G2_RENDER_NOTIFY,
                uuid::G2_FILE_WRITE,
                uuid::G2_FILE_NOTIFY,
                uuid::G2_OTA_WRITE,
                uuid::G2_OTA_NOTIFY,
            ],
        ),
        (
            "r1",
            vec![
                uuid::DEVICE_NAME,
                uuid::R1_MAIN_WRITE,
                uuid::R1_MAIN_NOTIFY,
                uuid::R1_DFU_BUTTONLESS,
            ],
        ),
    ] {
        let response = command(
            &mut c,
            json!({"type":"connect","requestId":peer,"peer":peer}),
            &mut events,
        )
        .await;
        assert_eq!(response["command"], "connect");
        let info = &response["result"];
        assert_eq!(info["peer"], peer);
        assert_eq!(info["generation"], 1);
        assert_eq!(info["mtu"], 23);
        assert_eq!(
            info["emulator"],
            json!({"backend":"renode","executesFirmware":true,"g2LeftMic":true,"modeledRingBinding":true})
        );
        let name = info["name"].as_str().unwrap();
        match peer {
            "g2_r" => assert!(name.contains("_R_")),
            "g2_l" => assert!(name.contains("_L_")),
            _ => assert!(!name.contains("_R_") && !name.contains("_L_")),
        }
        let got: Vec<&str> = info["services"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|service| service["characteristics"].as_array().unwrap())
            .map(|v| v["uuid"].as_str().unwrap())
            .collect();
        assert_eq!(got, expected, "peer={peer}");
    }
    c.close(None).await.unwrap();
}

async fn dual_scan_parity() -> Vec<(String, String, String)> {
    let mut config =
        common::both_config("GATT advertising parity").expect("firmware and Renode required");
    config.g2_dual_firmware = true;
    config.g2_ota_reboot = true;
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let scan = command(
        &mut c,
        json!({"type":"scan_start","requestId":"scan"}),
        &mut events,
    )
    .await;
    assert_eq!(scan["command"], "scan_start");
    assert_eq!(scan["result"]["scanning"], true);
    let ads = scan["result"]["advertisements"].as_array().unwrap();
    assert_eq!(ads.len(), 3);
    let mut ids = std::collections::HashSet::new();
    let mut summary = vec![];
    for ad in ads {
        let peer = ad["peer"].as_str().unwrap();
        let name = ad["name"].as_str().unwrap();
        let address = ad["address"].as_str().unwrap();
        let parts: Vec<_> = address.split(':').collect();
        assert_eq!(parts.len(), 6);
        for part in &parts {
            assert_eq!(part.len(), 2);
            assert!(
                part.bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
            );
        }
        let first = u8::from_str_radix(parts[0], 16).unwrap();
        assert_eq!(first & 3, 2);
        assert!(ids.insert(address.to_owned()));
        assert_eq!(ad["connectable"], true);
        assert_eq!(
            ad["emulator"],
            json!({"backend":"renode","executesFirmware":true,"g2LeftMic":true,"modeledRingBinding":true})
        );
        let expected = match peer {
            "g2_r" => {
                assert!(name.contains("_R_"));
                vec![
                    uuid::G2_CONTROL_SERVICE,
                    uuid::G2_FILE_SERVICE,
                    uuid::G2_OTA_SERVICE,
                ]
            }
            "g2_l" => {
                assert!(name.contains("_L_"));
                vec![
                    uuid::G2_CONTROL_SERVICE,
                    uuid::G2_RENDER_SERVICE,
                    uuid::G2_FILE_SERVICE,
                    uuid::G2_OTA_SERVICE,
                ]
            }
            "r1" => {
                assert!(name.to_uppercase().contains("R1"));
                vec![uuid::R1_MAIN_SERVICE, uuid::R1_DFU_SERVICE]
            }
            _ => panic!("unknown peer"),
        };
        let actual: Vec<&str> = ad["serviceUuids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
        summary.push((peer.to_owned(), address.to_owned(), name.to_owned()));
    }
    let right = &summary.iter().find(|x| x.0 == "g2_r").unwrap().2;
    let left = &summary.iter().find(|x| x.0 == "g2_l").unwrap().2;
    assert_eq!(right.replace("_R_", "_?_"), left.replace("_L_", "_?_"));
    while events
        .iter()
        .filter(|e| e["type"] == "advertisement")
        .count()
        < 3
    {
        events.push(recv(&mut c).await);
    }
    let advertised: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "advertisement")
        .map(|e| e["advertisement"]["peer"].as_str().unwrap())
        .collect();
    assert_eq!(advertised, ["g2_r", "g2_l", "r1"]);
    c.close(None).await.unwrap();
    summary
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 and R1 firmware"]
async fn advertising_is_stable_classifiable_and_indicates_real_firmware() {
    let first = dual_scan_parity().await;
    let second = dual_scan_parity().await;
    assert_eq!(first, second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 and R1 firmware"]
async fn subscriptions_mtu_and_dfu_write_modes_match_source() {
    let config =
        common::both_config("GATT subscription parity").expect("firmware and Renode required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let g = command(
        &mut c,
        json!({"type":"connect","requestId":"g","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let g = g["result"]["connectionId"].as_str().unwrap().to_owned();
    let on=command(&mut c,json!({"type":"subscribe","requestId":"on","connectionId":g,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(on["result"]["subscribed"], true);
    let off=command(&mut c,json!({"type":"subscribe","requestId":"off","connectionId":g,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":false}),&mut events).await;
    assert_eq!(off["result"]["subscribed"], false);
    let bad=command(&mut c,json!({"type":"subscribe","requestId":"nonotify","connectionId":g,"characteristic":uuid::G2_CONTROL_WRITE,"enable":true}),&mut events).await;
    assert_error(&bad, "nonotify", "CHARACTERISTIC_NOT_NOTIFIABLE");
    let bad=command(&mut c,json!({"type":"subscribe","requestId":"wrongpeer","connectionId":g,"characteristic":uuid::R1_MAIN_NOTIFY,"enable":true}),&mut events).await;
    assert_error(&bad, "wrongpeer", "CHARACTERISTIC_NOT_AVAILABLE");
    let mtu = command(
        &mut c,
        json!({"type":"request_mtu","requestId":"mtu","connectionId":g,"mtu":247}),
        &mut events,
    )
    .await;
    assert_eq!(
        mtu["result"],
        json!({"connectionId":g,"mtu":247,"previousMtu":23})
    );
    for (id, mtu) in [("low", 22), ("high", 518)] {
        let bad = command(
            &mut c,
            json!({"type":"request_mtu","requestId":id,"connectionId":g,"mtu":mtu}),
            &mut events,
        )
        .await;
        assert_error(&bad, id, "INVALID_MTU");
    }
    let bad=command(&mut c,json!({"type":"write","requestId":"g2-response","connectionId":g,"characteristic":uuid::G2_CONTROL_WRITE,"data":"AQ==","withResponse":true}),&mut events).await;
    assert_error(&bad, "g2-response", "WRITE_TYPE_NOT_SUPPORTED");
    let app = command(
        &mut c,
        json!({"type":"connect","requestId":"r1","peer":"r1"}),
        &mut events,
    )
    .await;
    let app = app["result"]["connectionId"].as_str().unwrap().to_owned();
    let bad=command(&mut c,json!({"type":"subscribe","requestId":"dfu-unavailable","connectionId":app,"characteristic":uuid::R1_DFU_CONTROL,"enable":true}),&mut events).await;
    assert_error(&bad, "dfu-unavailable", "CHARACTERISTIC_NOT_AVAILABLE");
    let bad=command(&mut c,json!({"type":"write","requestId":"no-cccd","connectionId":app,"characteristic":uuid::R1_DFU_BUTTONLESS,"data":"AQ==","withResponse":true}),&mut events).await;
    assert_error(&bad, "no-cccd", "ATT_ERROR");
    assert!(bad["message"].as_str().unwrap().contains("0xFD"));
    let on=command(&mut c,json!({"type":"subscribe","requestId":"cccd","connectionId":app,"characteristic":uuid::R1_DFU_BUTTONLESS,"enable":true}),&mut events).await;
    assert_eq!(on["result"]["subscribed"], true);
    let sent=command(&mut c,json!({"type":"write","requestId":"boot","connectionId":app,"characteristic":uuid::R1_DFU_BUTTONLESS,"data":"AQ==","withResponse":true}),&mut events).await;
    assert_eq!(sent["command"], "write");
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == app)
    {
        events.push(recv(&mut c).await);
    }
    let r = command(
        &mut c,
        json!({"type":"connect","requestId":"r1-boot","peer":"r1"}),
        &mut events,
    )
    .await;
    let r = r["result"]["connectionId"].as_str().unwrap().to_owned();
    let on=command(&mut c,json!({"type":"subscribe","requestId":"dfu-sub","connectionId":r,"characteristic":uuid::R1_DFU_CONTROL,"enable":true}),&mut events).await;
    assert_eq!(on["result"]["subscribed"], true);
    for (id, characteristic, with_response, code) in [
        (
            "old-main",
            uuid::R1_MAIN_WRITE,
            true,
            "CHARACTERISTIC_NOT_AVAILABLE",
        ),
        (
            "bad-control",
            uuid::R1_DFU_CONTROL,
            false,
            "WRITE_TYPE_NOT_SUPPORTED",
        ),
        (
            "bad-packet",
            uuid::R1_DFU_PACKET,
            true,
            "WRITE_TYPE_NOT_SUPPORTED",
        ),
    ] {
        let bad=command(&mut c,json!({"type":"write","requestId":id,"connectionId":r,"characteristic":characteristic,"data":"AQ==","withResponse":with_response}),&mut events).await;
        assert_error(&bad, id, code);
    }
    let wrote=command(&mut c,json!({"type":"write","requestId":"packet","connectionId":r,"characteristic":uuid::R1_DFU_PACKET,"data":"AQ==","withResponse":false}),&mut events).await;
    assert_eq!(wrote["result"]["written"], 1);
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 and R1 firmware"]
async fn firmware_services_hidden_when_capabilities_disabled() {
    use even_emulator_bridge::ServiceSupport;
    let mut config =
        common::both_config("GATT capability filtering").expect("firmware and Renode required");
    config.g2_dual_firmware = true;
    config.g2_ota_reboot = true;
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            service_support: Some(ServiceSupport {
                g2_ota: false,
                r1_dfu: false,
            }),
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let scan = command(
        &mut c,
        json!({"type":"scan_start","requestId":"scan"}),
        &mut events,
    )
    .await;
    let ads = scan["result"]["advertisements"].as_array().unwrap();
    for (peer, expected) in [
        (
            "g2_r",
            vec![uuid::G2_CONTROL_SERVICE, uuid::G2_FILE_SERVICE],
        ),
        ("r1", vec![uuid::R1_MAIN_SERVICE]),
    ] {
        let ad = ads.iter().find(|ad| ad["peer"] == peer).unwrap();
        let actual: Vec<_> = ad["serviceUuids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
    }
    for (peer, expected) in [
        (
            "g2_r",
            vec![
                uuid::GAP_SERVICE,
                uuid::G2_CONTROL_SERVICE,
                uuid::G2_FILE_SERVICE,
            ],
        ),
        ("r1", vec![uuid::GAP_SERVICE, uuid::R1_MAIN_SERVICE]),
    ] {
        let response = command(
            &mut c,
            json!({"type":"connect","requestId":peer,"peer":peer}),
            &mut events,
        )
        .await;
        let actual: Vec<_> = response["result"]["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["uuid"].as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
    }
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied R1 firmware"]
async fn ring_mode_tracks_bootloader_and_reset_transitions() {
    let config = common::r1_config("R1 mode fidelity").expect("R1 firmware and Renode required");
    let session = Arc::new(common::started(config));
    session.send_wire("r1", "buttonless", &[1]).unwrap();
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let boot = command(
        &mut c,
        json!({"type":"connect","requestId":"boot","peer":"r1"}),
        &mut events,
    )
    .await;
    let info = &boot["result"];
    let first = info["connectionId"].as_str().unwrap().to_owned();
    let services = info["services"].as_array().unwrap();
    assert_eq!(services.len(), 1);
    assert_eq!(services[0]["uuid"], uuid::R1_DFU_SERVICE);
    let chars: Vec<_> = services[0]["characteristics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["uuid"].as_str().unwrap())
        .collect();
    assert_eq!(chars, [uuid::R1_DFU_CONTROL, uuid::R1_DFU_PACKET]);
    session.reset(Some("r1")).unwrap();
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == first)
    {
        events.push(recv(&mut c).await);
    }
    let app = command(
        &mut c,
        json!({"type":"connect","requestId":"app","peer":"r1"}),
        &mut events,
    )
    .await;
    let app_id = app["result"]["connectionId"].as_str().unwrap().to_owned();
    let app_services: Vec<_> = app["result"]["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["uuid"].as_str().unwrap())
        .collect();
    assert_eq!(
        app_services,
        [
            uuid::GAP_SERVICE,
            uuid::R1_MAIN_SERVICE,
            uuid::R1_DFU_SERVICE
        ]
    );
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub","connectionId":app_id,"characteristic":uuid::R1_DFU_BUTTONLESS,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let write=command(&mut c,json!({"type":"write","requestId":"enter","connectionId":app_id,"characteristic":uuid::R1_DFU_BUTTONLESS,"data":"AQ==","withResponse":true}),&mut events).await;
    assert_eq!(write["command"], "write");
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == app_id)
    {
        events.push(recv(&mut c).await);
    }
    let boot = command(
        &mut c,
        json!({"type":"connect","requestId":"boot-again","peer":"r1"}),
        &mut events,
    )
    .await;
    let second = boot["result"]["connectionId"].as_str().unwrap().to_owned();
    let boot_services: Vec<_> = boot["result"]["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["uuid"].as_str().unwrap())
        .collect();
    assert_eq!(boot_services, [uuid::R1_DFU_SERVICE]);
    session.reset(Some("r1")).unwrap();
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == second)
    {
        events.push(recv(&mut c).await);
    }
    let app = command(
        &mut c,
        json!({"type":"connect","requestId":"app-again","peer":"r1"}),
        &mut events,
    )
    .await;
    let app_services: Vec<_> = app["result"]["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["uuid"].as_str().unwrap())
        .collect();
    assert_eq!(
        app_services,
        [
            uuid::GAP_SERVICE,
            uuid::R1_MAIN_SERVICE,
            uuid::R1_DFU_SERVICE
        ]
    );
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied R1 firmware"]
async fn ring_reset_fails_queued_write_without_delivering_it() {
    let config =
        common::r1_config("R1 queued write reset").expect("R1 firmware and Renode required");
    let session = Arc::new(common::started(config));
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
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let ring = command(
        &mut c,
        json!({"type":"connect","requestId":"ring","peer":"r1"}),
        &mut events,
    )
    .await;
    let id = ring["result"]["connectionId"].as_str().unwrap().to_owned();
    let since = session.last_event_seq();
    c.send(Message::text(json!({"type":"write","requestId":"queued","connectionId":id,"characteristic":uuid::R1_MAIN_WRITE,"data":"AQI=","withResponse":true}).to_string())).await.unwrap();
    let marker = command(
        &mut c,
        json!({"type":"request_mtu","requestId":"marker","connectionId":id,"mtu":100}),
        &mut events,
    )
    .await;
    assert_eq!(marker["command"], "request_mtu");
    assert!(!events.iter().any(|v| v["requestId"] == "queued"));
    session.reset(Some("r1")).unwrap();
    bridge.service();
    let reply = loop {
        let event = recv(&mut c).await;
        if event["requestId"] == "queued" {
            break event;
        }
    };
    assert_error(&reply, "queued", "CONNECTION_CLOSED");
    let writes: Vec<_> = session
        .events_since(since, Some("r1"), 1000)
        .into_iter()
        .filter(|e| e["kind"] == "wire_in")
        .collect();
    assert!(
        writes.is_empty(),
        "old write reached reset firmware: {writes:?}"
    );
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and a separately supplied G2 firmware bundle"]
async fn queue_bound_returns_two_successes_and_four_explicit_overflows() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::g2::frame;
    let config = common::g2_config("GATT queue bound").expect("G2 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            clock: Clock::Host,
            max_write_queue: 2,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let connect = command(
        &mut c,
        json!({"type":"connect","requestId":"connect","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let id = connect["result"]["connectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let frames = frame::encode_frame(&[0; 10], 0x70, 0x20, 517, 1, 1, 2);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].len(), 20);
    let data = STANDARD.encode(&frames[0]);
    for i in 0..6 {
        c.send(Message::text(json!({"type":"write","requestId":format!("q{i}"),"connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":data,"withResponse":false}).to_string())).await.unwrap();
    }
    let marker = command(
        &mut c,
        json!({"type":"scan_stop","requestId":"marker"}),
        &mut events,
    )
    .await;
    assert_eq!(marker["command"], "scan_stop");
    bridge.service();
    while events
        .iter()
        .filter(|e| e["requestId"].as_str().is_some_and(|s| s.starts_with('q')))
        .count()
        < 6
    {
        events.push(recv(&mut c).await);
    }
    let replies: Vec<_> = events
        .iter()
        .filter(|e| e["requestId"].as_str().is_some_and(|s| s.starts_with('q')))
        .collect();
    assert_eq!(replies.len(), 6);
    assert_eq!(
        replies.iter().filter(|e| e["type"] == "response").count(),
        2
    );
    let errors: Vec<_> = replies.iter().filter(|e| e["type"] == "error").collect();
    assert_eq!(errors.len(), 4);
    assert!(
        errors
            .iter()
            .all(|e| e["code"] == "QUEUE_OVERFLOW" && !e["requestId"].is_null())
    );
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and a separately supplied G2 firmware bundle"]
async fn records_non_write_commands_with_peer_in_original_order() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::g2::frame;
    let config =
        common::g2_config("GATT command evidence").expect("G2 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        session,
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    assert_eq!(
        command(
            &mut c,
            json!({"type":"scan_start","requestId":"scan"}),
            &mut events
        )
        .await["command"],
        "scan_start"
    );
    let g = command(
        &mut c,
        json!({"type":"connect","requestId":"g","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let id = g["result"]["connectionId"].as_str().unwrap().to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub","connectionId":id,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let frame = frame::encode_frame(&[8, 4], 0x80, 0x20, 247, 4, 1, 2);
    let wrote=command(&mut c,json!({"type":"write","requestId":"write","connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(&frame[0]),"withResponse":false}),&mut events).await;
    assert_eq!(wrote["command"], "write");
    let disconnected = command(
        &mut c,
        json!({"type":"disconnect","requestId":"disconnect","connectionId":id}),
        &mut events,
    )
    .await;
    assert_eq!(disconnected["command"], "disconnect");
    let commands:Vec<_>=bridge.commands().iter().map(|c|{let v=c.to_json();json!({"index":v["index"],"type":v["type"],"peer":v["peer"],"characteristic":v["characteristic"],"enable":v["enable"]})}).collect();
    assert_eq!(
        commands,
        vec![
            json!({"index":0,"type":"scan_start","peer":null,"characteristic":null,"enable":null}),
            json!({"index":1,"type":"connect","peer":"g2_r","characteristic":null,"enable":null}),
            json!({"index":2,"type":"subscribe","peer":"g2_r","characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),
            json!({"index":3,"type":"disconnect","peer":"g2_r","characteristic":null,"enable":null})
        ]
    );
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied R1 firmware"]
async fn full_dfu_uuids_route_wire_and_notifications() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::r1::dfu;
    let config = common::r1_config("DFU UUID routing").expect("R1 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let since = session.last_event_seq();
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let app = command(
        &mut c,
        json!({"type":"connect","requestId":"app","peer":"r1"}),
        &mut events,
    )
    .await;
    let id = app["result"]["connectionId"].as_str().unwrap().to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub-buttonless","connectionId":id,"characteristic":uuid::R1_DFU_BUTTONLESS,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let write=command(&mut c,json!({"type":"write","requestId":"buttonless","connectionId":id,"characteristic":uuid::R1_DFU_BUTTONLESS,"data":"AQ==","withResponse":true}),&mut events).await;
    assert_eq!(write["command"], "write");
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == id)
        || !events
            .iter()
            .any(|e| e["type"] == "disconnected" && e["connectionId"] == id)
    {
        events.push(recv(&mut c).await);
    }
    let indication = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == id)
        .unwrap();
    assert_eq!(indication["characteristic"], uuid::R1_DFU_BUTTONLESS);
    assert_eq!(
        STANDARD
            .decode(indication["data"].as_str().unwrap())
            .unwrap(),
        [0x20, 1, 1]
    );
    let dropped = events
        .iter()
        .find(|e| e["type"] == "disconnected" && e["connectionId"] == id)
        .unwrap();
    assert_eq!(dropped["reason"], "peer_disconnected");
    let boot = command(
        &mut c,
        json!({"type":"connect","requestId":"boot","peer":"r1"}),
        &mut events,
    )
    .await;
    let boot_id = boot["result"]["connectionId"].as_str().unwrap().to_owned();
    assert_eq!(
        boot["result"]["services"],
        json!([{"uuid":uuid::R1_DFU_SERVICE,"characteristics":[{"uuid":uuid::R1_DFU_CONTROL,"properties":["write","notify"]},{"uuid":uuid::R1_DFU_PACKET,"properties":["writeWithoutResponse"]}]}])
    );
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub-control","connectionId":boot_id,"characteristic":uuid::R1_DFU_CONTROL,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let select = dfu::encode_select(dfu::OBJECT_TYPE_COMMAND);
    let encoded = STANDARD.encode(&select);
    let sent=command(&mut c,json!({"type":"write","requestId":"select","connectionId":boot_id,"characteristic":uuid::R1_DFU_CONTROL,"data":encoded,"withResponse":true}),&mut events).await;
    assert_eq!(sent["command"], "write");
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == boot_id)
    {
        events.push(recv(&mut c).await);
    }
    let n = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == boot_id)
        .unwrap();
    assert_eq!(n["peer"], "r1");
    assert_eq!(n["service"], uuid::R1_DFU_SERVICE);
    assert_eq!(n["characteristic"], uuid::R1_DFU_CONTROL);
    let bytes = STANDARD.decode(n["data"].as_str().unwrap()).unwrap();
    let response = dfu::parse_response(&bytes).unwrap();
    assert!(response.ok());
    assert_eq!(response.op, dfu::OP_SELECT);
    let selected = dfu::parse_select_response(&response).unwrap();
    assert_eq!(selected.offset, 0);
    assert!(selected.max_size > 0);
    let wire = session.events_since(since, Some("r1"), 20000);
    assert!(
        wire.iter().any(|e| e["kind"] == "wire_in"
            && e["data"]["channel"] == uuid::R1_DFU_CONTROL
            && e["data"]["hex"] == "0601"),
        "{wire:?}"
    );
    assert_eq!(session.snapshot()["r1"]["dfu"]["active"], true);
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied R1 firmware"]
async fn r1_pair_auth_is_raw_wire_and_preserves_notification() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::r1::frame;
    let config =
        common::r1_config("R1 raw pair authentication").expect("R1 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let since = session.last_event_seq();
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let r = command(
        &mut c,
        json!({"type":"connect","requestId":"ring","peer":"r1"}),
        &mut events,
    )
    .await;
    let id = r["result"]["connectionId"].as_str().unwrap().to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub","connectionId":id,"characteristic":uuid::R1_MAIN_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let pair = frame::encode_v2(1, 0, 8, &[1], 9, 0, "firmware").unwrap();
    let request = frame::decode_frame_struct(&pair, None, true, true).unwrap();
    assert_eq!(
        (
            request.module,
            request.cmd,
            request.sub,
            request.variant.as_str()
        ),
        (1, 0, 8, "firmware")
    );
    assert!(request.crc16_ok);
    let written=command(&mut c,json!({"type":"write","requestId":"pair","connectionId":id,"characteristic":uuid::R1_MAIN_WRITE,"data":STANDARD.encode(&pair),"withResponse":false}),&mut events).await;
    assert_eq!(written["command"], "write");
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == id)
    {
        events.push(recv(&mut c).await);
    }
    let n = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == id)
        .unwrap();
    assert_eq!(n["peer"], "r1");
    assert_eq!(n["service"], uuid::R1_MAIN_SERVICE);
    assert_eq!(n["characteristic"], uuid::R1_MAIN_NOTIFY);
    let bytes = STANDARD.decode(n["data"].as_str().unwrap()).unwrap();
    let response = frame::decode_frame_struct(&bytes, None, true, true).unwrap();
    assert_eq!(
        (response.module, response.cmd, response.sub, response.serial),
        (1, 0, 8, 9)
    );
    assert!(response.ack());
    assert_eq!(response.status, frame::STATUS_ACK_OK);
    assert_eq!(response.payload, [0]);
    let wire = session.events_since(since, None, 20000);
    let seq = n["seq"].as_u64().expect("notification sequence");
    assert!(wire.iter().any(|e| e["kind"] == "wire_out"
        && e["seq"] == seq
        && e["data"]["hex"] == even_emulator_core::util::bytes_to_hex(&bytes)));
    let sent_hex = even_emulator_core::util::bytes_to_hex(&pair);
    assert!(
        wire.iter().any(|e| e["kind"] == "wire_in"
            && e["device"] == "r1"
            && e["data"]["channel"] == "r1"
            && e["data"]["hex"] == sent_hex),
        "{wire:?}"
    );
    assert!(
        wire.iter().any(|e| e["data"]["message"]
            .as_str()
            .is_some_and(|s| s.contains("CMD_SYSTEM_PAIR_AUTH type = 1 PHONE"))),
        "missing firmware pair log: {wire:?}"
    );
    c.close(None).await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 firmware"]
async fn g2_devcfg_auth_routes_exact_firmware_notifications() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::g2::{frame, services};
    let config = common::g2_config("G2 raw auth").expect("G2 firmware and Renode required");
    let session = Arc::new(common::started(config));
    let since = session.last_event_seq();
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let startup = bridge.startup();
    let (mut c, _) =
        tokio_tungstenite::connect_async(format!("{}?token={}", startup.url, startup.token))
            .await
            .unwrap();
    let mut events = vec![];
    let g = command(
        &mut c,
        json!({"type":"connect","requestId":"g","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let id = g["result"]["connectionId"].as_str().unwrap().to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub","connectionId":id,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let mtu = command(
        &mut c,
        json!({"type":"request_mtu","requestId":"mtu","connectionId":id,"mtu":247}),
        &mut events,
    )
    .await;
    assert_eq!(mtu["result"]["mtu"], 247);
    let payload = [8, 4, 16, 0x65, 0x1a, 4, 8, 1, 16, 4];
    let frames = frame::encode_frame(&payload, 0x80, 0x20, 247, 0x65, 1, 2);
    assert!(!frames.is_empty());
    let marker = session.last_event_seq();
    for (index, frame) in frames.iter().enumerate() {
        let response=command(&mut c,json!({"type":"write","requestId":format!("write-{index}"),"connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(frame),"withResponse":false}),&mut events).await;
        assert_eq!(response["command"], "write");
    }
    while events
        .iter()
        .filter(|e| e["type"] == "notification" && e["connectionId"] == id)
        .count()
        < 2
    {
        events.push(recv(&mut c).await);
    }
    let mut r = frame::G2Reassembler::default();
    let mut parsed = vec![];
    let notifications: Vec<_> = events
        .iter()
        .filter(|e| e["type"] == "notification" && e["connectionId"] == id)
        .collect();
    assert_eq!(notifications.len(), 2);
    let wire = session.events_since(marker, None, 20000);
    let all = session.events_since(since, None, 20000);
    let expected: Vec<_> = frames
        .iter()
        .map(|b| even_emulator_core::util::bytes_to_hex(b))
        .collect();
    let inputs: Vec<_> = wire
        .iter()
        .filter(|e| e["kind"] == "wire_in" && e["data"]["peer"] == "g2_r")
        .map(|e| e["data"]["hex"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(inputs, expected);
    assert!(all.iter().any(|e| e["kind"] == "wire_in"
        && e["device"] == "g2"
        && e["data"]["channel"] == "g2_r"
        && e["data"]["hex"] == expected[0]));
    for n in notifications {
        assert_eq!(n["peer"], "g2_r");
        assert_eq!(n["service"], uuid::G2_CONTROL_SERVICE);
        assert_eq!(n["characteristic"], uuid::G2_CONTROL_NOTIFY);
        let bytes = STANDARD.decode(n["data"].as_str().unwrap()).unwrap();
        let outbound = wire
            .iter()
            .find(|e| e["kind"] == "wire_out" && e["seq"] == n["seq"])
            .unwrap();
        assert_eq!(
            even_emulator_core::util::bytes_to_hex(&bytes),
            outbound["data"]["hex"]
        );
        let message = r.feed(&bytes, None).unwrap();
        assert_eq!(message.sid, 0x80);
        assert!(message.crc_ok);
        let value = services::parse_devcfg(&message.payload);
        assert_eq!(value["command_id"], 4);
        assert_eq!(value["auth_mgr"]["result"], 0);
        parsed.push((
            value["magic"].as_i64().unwrap(),
            value["auth_mgr"]["sec_auth"].as_bool().unwrap(),
        ));
    }
    assert_eq!(
        parsed.iter().map(|v| v.1).collect::<Vec<_>>(),
        [false, true]
    );
    assert_ne!(parsed[0].0, parsed[1].0);
    assert_eq!(session.snapshot()["g2"]["auth"], true);
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and original dual G2 firmware"]
async fn mtu_limits_writes_but_not_real_firmware_microphone_notifications() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::frame,
        util::{bytes_to_hex, hex_to_bytes},
    };
    let mut config =
        common::g2_config("MTU microphone source parity").expect("G2 firmware and Renode required");
    config.g2_dual_firmware = true;
    let session = Arc::new(common::started(config));
    let auth = frame::encode_single(
        &hex_to_bytes("080410651a0408011004").unwrap(),
        0x80,
        0,
        247,
        1,
        1,
        2,
    )
    .unwrap();
    session.send_wire("g2", "g2_r", &auth).unwrap();
    let page = json!({"Cmd":0,"MagicRandom":7,"CreateMessage":{"ContainerTotalNum":1,"TextObject":[{"ContainerID":1,"ContainerName":"text1","IsEventCapture":1,"Content":"Audio","XPosition":0,"YPosition":0,"Width":300,"Height":100}],"widgetId":10000}});
    let page = even_emulator_core::proto::encode_message(
        &page,
        Some("evenhub_main_msg_ctx"),
        even_emulator_core::proto::schema(),
    )
    .unwrap();
    let page = frame::encode_single(&page, 0xe0, 0x20, 247, 2, 1, 2).unwrap();
    session.send_wire("g2", "g2_r", &page).unwrap();
    session.advance(500).unwrap();
    let audio = frame::encode_single(
        &hex_to_bytes("080f10669201020801").unwrap(),
        0xe0,
        0x20,
        247,
        3,
        1,
        2,
    )
    .unwrap();
    let reply = session.send_wire("g2", "g2_r", &audio).unwrap();
    assert!(
        reply["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["hex"].as_str().unwrap().contains("081010669a01020801")),
        "{reply}"
    );
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let (mut c, _) = tokio_tungstenite::connect_async(format!(
        "{}?token={}",
        bridge.startup().url,
        bridge.startup().token
    ))
    .await
    .unwrap();
    let mut events = Vec::new();
    let right = command(
        &mut c,
        json!({"type":"connect","requestId":"right","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let right = right["result"]["connectionId"].as_str().unwrap().to_owned();
    command(&mut c,json!({"type":"subscribe","requestId":"right-sub","connectionId":right,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    let too_long=command(&mut c,json!({"type":"write","requestId":"oversize23","connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode([0u8;21]),"withResponse":false}),&mut events).await;
    assert_error(&too_long, "oversize23", "MTU_EXCEEDED");
    let framed = |length: usize| {
        frame::encode_single(&vec![0; length - 10], 0x70, 0x20, 517, 1, 1, 2).unwrap()
    };
    let accepted=command(&mut c,json!({"type":"write","requestId":"accepted23","connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(framed(20)),"withResponse":false}),&mut events).await;
    assert_eq!(accepted["result"]["written"], 20);
    command(
        &mut c,
        json!({"type":"request_mtu","requestId":"mtu247","connectionId":right,"mtu":247}),
        &mut events,
    )
    .await;
    let too_long=command(&mut c,json!({"type":"write","requestId":"oversize247","connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode([0u8;245]),"withResponse":false}),&mut events).await;
    assert_error(&too_long, "oversize247", "MTU_EXCEEDED");
    let accepted=command(&mut c,json!({"type":"write","requestId":"accepted247","connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(framed(244)),"withResponse":false}),&mut events).await;
    assert_eq!(accepted["result"]["written"], 244);
    let left = command(
        &mut c,
        json!({"type":"connect","requestId":"left","peer":"g2_l"}),
        &mut events,
    )
    .await;
    let left = left["result"]["connectionId"].as_str().unwrap().to_owned();
    command(
        &mut c,
        json!({"type":"request_mtu","requestId":"mtu23","connectionId":left,"mtu":23}),
        &mut events,
    )
    .await;
    command(&mut c,json!({"type":"subscribe","requestId":"left-sub","connectionId":left,"characteristic":uuid::G2_RENDER_NOTIFY,"enable":true}),&mut events).await;
    let copy = Arc::clone(&session);
    let operation = tokio::task::spawn_blocking(move || {
        copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
    });
    tokio::pin!(operation);
    loop {
        tokio::select! { result=&mut operation=>{result.unwrap();break}, _=tokio::time::sleep(Duration::from_secs(10))=>{c.send(Message::Ping(vec![].into())).await.unwrap();}}
    }
    let notification = tokio::time::timeout(FIRMWARE_WAIT, async {
        loop {
            let event = recv(&mut c).await;
            if event["type"] == "notification" && event["connectionId"] == left {
                break event;
            }
        }
    })
    .await
    .expect("left firmware microphone notification");
    assert_eq!(notification["peer"], "g2_l");
    assert_eq!(notification["service"], uuid::G2_RENDER_SERVICE);
    assert_eq!(notification["characteristic"], uuid::G2_RENDER_NOTIFY);
    assert_eq!(notification["length"], 205);
    let bytes = STANDARD
        .decode(notification["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(bytes.len(), 205);
    let seq = notification["seq"].as_u64().unwrap();
    let event = session
        .events_since(seq - 1, None, 1)
        .into_iter()
        .find(|e| e["seq"] == seq)
        .expect("notification firmware event");
    assert_eq!(event["kind"], "wire_out");
    assert_eq!(event["data"]["hex"], bytes_to_hex(&bytes));
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and separately supplied G2 and R1 firmware"]
async fn fragmented_g2_auth_and_r1_pair_interleave_without_crossing_peers() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::{frame as g2, services},
        r1::frame as r1,
        util::bytes_to_hex,
    };
    let config =
        common::both_config("interleaved G2 and R1 frames").expect("G2 and R1 firmware required");
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let (mut c, _) = tokio_tungstenite::connect_async(format!(
        "{}?token={}",
        bridge.startup().url,
        bridge.startup().token
    ))
    .await
    .unwrap();
    let mut events = Vec::new();
    let right = command(
        &mut c,
        json!({"type":"connect","requestId":"right","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let right = right["result"]["connectionId"].as_str().unwrap().to_owned();
    command(&mut c,json!({"type":"subscribe","requestId":"right-sub","connectionId":right,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    command(
        &mut c,
        json!({"type":"request_mtu","requestId":"right-mtu","connectionId":right,"mtu":247}),
        &mut events,
    )
    .await;
    let ring = command(
        &mut c,
        json!({"type":"connect","requestId":"ring","peer":"r1"}),
        &mut events,
    )
    .await;
    let ring = ring["result"]["connectionId"].as_str().unwrap().to_owned();
    command(&mut c,json!({"type":"subscribe","requestId":"ring-sub","connectionId":ring,"characteristic":uuid::R1_MAIN_NOTIFY,"enable":true}),&mut events).await;
    let mut payload = services::devcfg_auth(101, true, 4, 0);
    payload.extend_from_slice(&[0xe2, 0x03, 0xd8, 0x04]);
    payload.extend_from_slice(&[0x5a; 600]);
    let fragments = g2::encode_frame(&payload, 0x80, 0x20, 247, 11, 1, 2);
    assert!(fragments.len() >= 3);
    let pair = r1::encode_v2(1, 0, 8, &[1], 12, 0, "firmware").unwrap();
    let marker = session.last_event_seq();
    let mut ids = Vec::new();
    for (i, frame) in fragments.iter().enumerate() {
        let id = format!("g2-{i}");
        ids.push(id.clone());
        c.send(Message::text(json!({"type":"write","requestId":id,"connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(frame),"withResponse":false}).to_string())).await.unwrap();
        if i == 1 {
            ids.push("r1-pair".into());
            c.send(Message::text(json!({"type":"write","requestId":"r1-pair","connectionId":ring,"characteristic":uuid::R1_MAIN_WRITE,"data":STANDARD.encode(&pair),"withResponse":false}).to_string())).await.unwrap();
        }
    }
    let mut replies = std::collections::HashSet::new();
    let is_pair_reply = |event: &Value| {
        event["type"] == "notification"
            && event["connectionId"] == ring
            && event["data"]
                .as_str()
                .and_then(|s| STANDARD.decode(s).ok())
                .and_then(|bytes| r1::decode_frame_struct(&bytes, None, true, true).ok())
                .is_some_and(|frame| {
                    frame.module == 1
                        && frame.cmd == 0
                        && frame.sub == 8
                        && frame.serial == 12
                        && frame.ack()
                })
    };
    while replies.len() < ids.len()
        || !events
            .iter()
            .any(|e| e["type"] == "notification" && e["connectionId"] == right)
        || !events.iter().any(&is_pair_reply)
    {
        let e = recv(&mut c).await;
        if e["type"] == "response" && e["command"] == "write" {
            let id = e["requestId"].as_str().unwrap();
            if ids.iter().any(|x| x == id) {
                replies.insert(id.to_owned());
            }
        } else {
            assert_ne!(e["type"], "error", "{e}");
            events.push(e);
        }
    }
    let wire = session.events_since(marker, None, 20000);
    let actual: Vec<_> = wire
        .iter()
        .filter(|e| e["kind"] == "wire_in" && e["data"]["peer"] == "g2_r")
        .map(|e| e["data"]["hex"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        actual,
        fragments
            .iter()
            .map(|f| bytes_to_hex(f))
            .collect::<Vec<_>>()
    );
    let ring_wire: Vec<_> = wire
        .iter()
        .filter(|e| e["kind"] == "wire_in" && e["data"]["peer"] == "r1")
        .map(|e| e["data"]["hex"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ring_wire, vec![bytes_to_hex(&pair)]);
    assert_eq!(session.snapshot()["g2"]["auth"], true);
    let mut reassembler = g2::G2Reassembler::default();
    let mut g2_ack = false;
    let mut ring_ack = false;
    for n in events.iter().filter(|e| e["type"] == "notification") {
        let data = STANDARD.decode(n["data"].as_str().unwrap()).unwrap();
        if n["connectionId"] == right {
            assert_eq!(n["peer"], "g2_r");
            if let Some(message) = reassembler.feed(&data, None)
                && message.sid == 0x80
            {
                let p = services::parse_devcfg(&message.payload);
                if p["command_id"] == 4 {
                    assert_eq!(p["auth_mgr"]["result"], 0);
                    g2_ack = true;
                }
            }
        } else if n["connectionId"] == ring {
            assert_eq!(n["peer"], "r1");
            assert_eq!(n["service"], uuid::R1_MAIN_SERVICE);
            let frame = r1::decode_frame_struct(&data, None, true, true).unwrap();
            if (frame.module, frame.cmd, frame.sub, frame.serial) == (1, 0, 8, 12) {
                assert!(frame.ack());
                ring_ack = true;
            }
        }
    }
    assert!(g2_ack && ring_ack);
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and original dual G2 firmware"]
async fn subscriptions_gate_firmware_notifications_and_isolate_lenses() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::{frame, services},
        util::hex_to_bytes,
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    let mut config = common::g2_config("CCCD and peer isolation").expect("G2 firmware required");
    config.g2_dual_firmware = true;
    let session = Arc::new(common::started(config));
    eprintln!("CCCD isolation: dual firmware started");
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let (mut c, _) = tokio_tungstenite::connect_async(format!(
        "{}?token={}",
        bridge.startup().url,
        bridge.startup().token
    ))
    .await
    .unwrap();
    let mut events = Vec::new();
    let right = command(
        &mut c,
        json!({"type":"connect","requestId":"right","peer":"g2_r"}),
        &mut events,
    )
    .await;
    let right = right["result"]["connectionId"].as_str().unwrap().to_owned();
    let left = command(
        &mut c,
        json!({"type":"connect","requestId":"left","peer":"g2_l"}),
        &mut events,
    )
    .await;
    let left = left["result"]["connectionId"].as_str().unwrap().to_owned();
    for (id, request_id) in [(&right, "right-mtu"), (&left, "left-mtu")] {
        let response = command(
            &mut c,
            json!({"type":"request_mtu","requestId":request_id,"connectionId":id,"mtu":247}),
            &mut events,
        )
        .await;
        assert_eq!(
            response["result"]["mtu"], 247,
            "MTU negotiation: {response}"
        );
    }
    eprintln!("CCCD isolation: both peers connected");
    let initial = frame::encode_single(
        &services::devcfg_auth(101, true, 4, 0),
        0x80,
        0x20,
        247,
        1,
        1,
        2,
    )
    .unwrap();
    session.send_wire("g2", "g2_r", &initial).unwrap();
    bridge.service();
    command(
        &mut c,
        json!({"type":"scan_stop","requestId":"barrier1"}),
        &mut events,
    )
    .await;
    assert!(!events.iter().any(|e| e["type"] == "notification"));
    eprintln!("CCCD isolation: unsubscribed and cross-peer gates verified");
    command(&mut c,json!({"type":"subscribe","requestId":"left-sub","connectionId":left,"characteristic":uuid::G2_RENDER_NOTIFY,"enable":true}),&mut events).await;
    eprintln!("CCCD isolation: left subscribed");
    bridge.service();
    command(
        &mut c,
        json!({"type":"scan_stop","requestId":"barrier2"}),
        &mut events,
    )
    .await;
    assert!(!events.iter().any(|e| e["type"] == "notification"));
    command(&mut c,json!({"type":"subscribe","requestId":"right-sub","connectionId":right,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),&mut events).await;
    eprintln!("CCCD isolation: right subscribed");
    let auth = frame::encode_single(
        &services::devcfg_auth(41, true, 4, 0),
        0x80,
        0x20,
        247,
        4,
        1,
        2,
    )
    .unwrap();
    let write = command(&mut c, json!({"type":"write","requestId":"auth","connectionId":right,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(auth),"withResponse":false}), &mut events).await;
    assert_eq!(write["command"], "write", "auth write failed: {write}");
    bridge.service();
    bridge.service();
    eprintln!("CCCD isolation: auth delivered, waiting for right notification");
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == right)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "right firmware notification deadline"
        );
        events.push(recv(&mut c).await)
    }
    let n = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == right)
        .unwrap();
    assert_eq!(n["peer"], "g2_r");
    assert_eq!(n["characteristic"], uuid::G2_CONTROL_NOTIFY);
    eprintln!("CCCD isolation: right firmware notification verified");
    assert!(
        !events
            .iter()
            .any(|e| e["type"] == "notification" && e["connectionId"] == left)
    );
    // Perform long firmware calls on a blocking worker; keep the bridge socket alive.
    let copy = Arc::clone(&session);
    let operation = tokio::task::spawn_blocking(move || {
        let page = json!({"Cmd":0,"MagicRandom":7,"CreateMessage":{"ContainerTotalNum":1,"TextObject":[{"ContainerID":1,"ContainerName":"text1","IsEventCapture":1,"Content":"Audio","XPosition":0,"YPosition":0,"Width":300,"Height":100}],"widgetId":10000}});
        let page = even_emulator_core::proto::encode_message(
            &page,
            Some("evenhub_main_msg_ctx"),
            even_emulator_core::proto::schema(),
        )
        .unwrap();
        copy.send_wire(
            "g2",
            "g2_r",
            &frame::encode_single(&page, 0xe0, 0x20, 247, 2, 1, 2).unwrap(),
        )
        .unwrap();
        eprintln!("CCCD isolation: page sent");
        copy.advance(500).unwrap();
        eprintln!("CCCD isolation: page settled");
        let audio = frame::encode_single(
            &hex_to_bytes("080f10669201020801").unwrap(),
            0xe0,
            0x20,
            247,
            3,
            1,
            2,
        )
        .unwrap();
        let reply = copy.send_wire("g2", "g2_r", &audio).unwrap();
        eprintln!("CCCD isolation: audio command returned");
        assert!(
            reply["outgoing"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["hex"].as_str().unwrap().contains("081010669a01020801"))
        );
        copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
        eprintln!("CCCD isolation: microphone injection advanced");
    });
    tokio::pin!(operation);
    loop {
        tokio::select! {result=&mut operation=>{result.unwrap();break},_=tokio::time::sleep_until(deadline)=>{panic!("firmware microphone operation exceeded deadline")},_=tokio::time::sleep(Duration::from_secs(10))=>{c.send(Message::Ping(vec![].into())).await.unwrap();}}
    }
    bridge.service();
    bridge.service();
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == left)
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "left firmware microphone notification deadline"
        );
        events.push(recv(&mut c).await)
    }
    let mic = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == left)
        .unwrap();
    assert_eq!(mic["peer"], "g2_l");
    assert_eq!(mic["characteristic"], uuid::G2_RENDER_NOTIFY);
    assert!(!events.iter().any(|e| e["type"] == "notification"
        && e["connectionId"] == right
        && e["characteristic"] == uuid::G2_RENDER_NOTIFY));
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and original dual G2 and R1 firmware"]
async fn autonomous_firmware_notifications_preserve_bytes_across_pages_and_mtu() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::frame,
        util::{bytes_to_hex, hex_to_bytes},
    };
    let mut config =
        common::both_config("autonomous notification paging").expect("G2 and R1 firmware required");
    config.g2_dual_firmware = true;
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            event_page_size: 2,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let (mut c, _) = tokio_tungstenite::connect_async(format!(
        "{}?token={}",
        bridge.startup().url,
        bridge.startup().token
    ))
    .await
    .unwrap();
    let mut events = Vec::new();
    let mut ids = Vec::new();
    for (peer, characteristic) in [
        ("r1", uuid::R1_MAIN_NOTIFY),
        ("g2_l", uuid::G2_RENDER_NOTIFY),
    ] {
        let response = command(
            &mut c,
            json!({"type":"connect","requestId":format!("connect-{peer}"),"peer":peer}),
            &mut events,
        )
        .await;
        let id = response["result"]["connectionId"]
            .as_str()
            .unwrap()
            .to_owned();
        let sub = command(&mut c, json!({"type":"subscribe","requestId":format!("sub-{peer}"),"connectionId":id,"characteristic":characteristic,"enable":true}), &mut events).await;
        assert_eq!(sub["result"]["subscribed"], true);
        let mtu = command(&mut c, json!({"type":"request_mtu","requestId":format!("mtu-{peer}"),"connectionId":id,"mtu":23}), &mut events).await;
        assert_eq!(mtu["result"]["mtu"], 23);
        ids.push(id);
    }
    let marker = session.last_event_seq();
    let copy = Arc::clone(&session);
    let operation = tokio::task::spawn_blocking(move || {
        let send = |module: &str, cmd: u8, sub: &str, payload: &str, status: u8, serial: u16| {
            copy.r1_send(
                &json!(module),
                &json!(cmd),
                &json!(sub),
                Some(payload),
                status,
                serial,
                "firmware",
                "r1",
            )
            .unwrap();
        };
        send("system", 0, "pairAuth", "01", 2, 1);
        send("health", 1, "heartRateTestOpen", "", 2, 2);
        send("health", 2, "spo2TestOpen", "", 2, 3);
        copy.inject("r1", "wear", json!({"worn":true})).unwrap();
        copy.inject("r1", "set_hr", json!({"value":77})).unwrap();
        copy.inject("r1", "set_spo2", json!({"value":97})).unwrap();
        copy.advance(5000).unwrap();
        send("system", 0, "deviceStatus", "", 0, 0x1234);
        let page = json!({"Cmd":0,"MagicRandom":7,"CreateMessage":{"ContainerTotalNum":1,"TextObject":[{"ContainerID":1,"ContainerName":"text1","IsEventCapture":1,"Content":"Audio","XPosition":0,"YPosition":0,"Width":300,"Height":100}],"widgetId":10000}});
        let page = even_emulator_core::proto::encode_message(
            &page,
            Some("evenhub_main_msg_ctx"),
            even_emulator_core::proto::schema(),
        )
        .unwrap();
        copy.send_wire(
            "g2",
            "g2_r",
            &frame::encode_single(&page, 0xe0, 0x20, 247, 2, 1, 2).unwrap(),
        )
        .unwrap();
        copy.advance(500).unwrap();
        let audio = frame::encode_single(
            &hex_to_bytes("080f10669201020801").unwrap(),
            0xe0,
            0x20,
            247,
            3,
            1,
            2,
        )
        .unwrap();
        copy.send_wire("g2", "g2_r", &audio).unwrap();
        copy.inject("g2", "mic_pcm", json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
    });
    tokio::pin!(operation);
    loop {
        tokio::select! {
            result = &mut operation => { result.unwrap(); break; }
            _ = tokio::time::sleep(Duration::from_secs(10)) => {
                c.send(Message::Ping(Vec::new().into())).await.unwrap();
            }
        }
    }
    let expected: Vec<_> = session
        .events_since(marker, None, 20000)
        .into_iter()
        .filter(|e| {
            e["kind"] == "wire_out"
                && e["data"]["peer"] == "r1"
                && e["data"]["service"] == "BAE80001"
                && e["data"]["characteristic"] == "BAE80013"
        })
        .collect();
    assert!(
        expected.len() >= 4,
        "expected at least four firmware R1 events, got {}",
        expected.len()
    );
    assert!(
        expected
            .iter()
            .filter(|e| e["data"]["length"].as_u64().unwrap() > 20)
            .count()
            >= 4
    );
    let mut outstanding: std::collections::HashSet<_> = expected
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    let mut mic = false;
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !outstanding.is_empty() || !mic {
        let event = tokio::time::timeout_at(deadline, recv(&mut c))
            .await
            .expect("firmware notification deadline");
        if event["type"] != "notification" {
            continue;
        }
        let seq = event["seq"].as_u64().unwrap();
        if event["connectionId"] == ids[0] && outstanding.remove(&seq) {
            let source = expected.iter().find(|e| e["seq"] == seq).unwrap();
            assert_eq!(event["peer"], "r1");
            assert_eq!(event["service"], uuid::R1_MAIN_SERVICE);
            assert_eq!(event["characteristic"], uuid::R1_MAIN_NOTIFY);
            assert_eq!(event["length"], source["data"]["length"]);
            assert_eq!(
                bytes_to_hex(&STANDARD.decode(event["data"].as_str().unwrap()).unwrap()),
                source["data"]["hex"]
            );
        } else if event["connectionId"] == ids[1] {
            let source = session
                .events_since(seq - 1, None, 1)
                .into_iter()
                .find(|e| e["seq"] == seq)
                .expect("microphone source event");
            assert_eq!(source["data"]["peer"], "g2_l");
            assert_eq!(source["data"]["service"], "6450");
            assert_eq!(source["data"]["characteristic"], "6402");
            assert_eq!(event["peer"], "g2_l");
            assert_eq!(event["service"], uuid::G2_RENDER_SERVICE);
            assert_eq!(event["characteristic"], uuid::G2_RENDER_NOTIFY);
            assert_eq!(event["length"], 205);
            assert_eq!(
                bytes_to_hex(&STANDARD.decode(event["data"].as_str().unwrap()).unwrap()),
                source["data"]["hex"]
            );
            mic = true;
        }
    }
    c.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and original dual G2 and R1 firmware"]
async fn three_peer_lifecycles_and_client_replacement_are_isolated() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::{frame as g2, services},
        r1::frame as r1,
        util::hex_to_bytes,
    };
    let mut config =
        common::both_config("three peer multi-client").expect("G2 and R1 firmware required");
    config.g2_dual_firmware = true;
    let session = Arc::new(common::started(config));
    let bridge = Bridge::start(
        Arc::clone(&session),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let url = format!("{}?token={}", bridge.startup().url, bridge.startup().token);
    let (mut first, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let mut events = Vec::new();
    let mut ids = Vec::new();
    for (peer, ch) in [
        ("g2_r", uuid::G2_CONTROL_NOTIFY),
        ("g2_l", uuid::G2_RENDER_NOTIFY),
        ("r1", uuid::R1_MAIN_NOTIFY),
    ] {
        let result = command(
            &mut first,
            json!({"type":"connect","requestId":format!("connect-{peer}"),"peer":peer}),
            &mut events,
        )
        .await;
        let id = result["result"]["connectionId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(result["result"]["generation"], 1);
        let sub=command(&mut first,json!({"type":"subscribe","requestId":format!("sub-{peer}"),"connectionId":id,"characteristic":ch,"enable":true}),&mut events).await;
        assert_eq!(sub["result"]["subscribed"], true);
        assert_eq!(command(&mut first,json!({"type":"request_mtu","requestId":format!("mtu-{peer}"),"connectionId":id,"mtu":247}),&mut events).await["result"]["mtu"],247);
        ids.push(id);
    }
    let auth = g2::encode_single(
        &services::devcfg_auth(21, true, 4, 0),
        0x80,
        0x20,
        247,
        5,
        1,
        2,
    )
    .unwrap();
    let pair = r1::encode_v2(1, 0, 8, &[1], 3, 0, "firmware").unwrap();
    for (request, id, ch, data) in [
        ("auth", &ids[0], uuid::G2_CONTROL_WRITE, auth),
        ("pair", &ids[2], uuid::R1_MAIN_WRITE, pair),
    ] {
        first.send(Message::text(json!({"type":"write","requestId":request,"connectionId":id,"characteristic":ch,"data":STANDARD.encode(data),"withResponse":false}).to_string())).await.unwrap();
    }
    let copy = Arc::clone(&session);
    let operation = tokio::task::spawn_blocking(move || {
        let page = json!({"Cmd":0,"MagicRandom":7,"CreateMessage":{"ContainerTotalNum":1,"TextObject":[{"ContainerID":1,"ContainerName":"text1","IsEventCapture":1,"Content":"Audio","XPosition":0,"YPosition":0,"Width":300,"Height":100}],"widgetId":10000}});
        let data = even_emulator_core::proto::encode_message(
            &page,
            Some("evenhub_main_msg_ctx"),
            even_emulator_core::proto::schema(),
        )
        .unwrap();
        copy.send_wire(
            "g2",
            "g2_r",
            &g2::encode_single(&data, 0xe0, 0x20, 247, 2, 1, 2).unwrap(),
        )
        .unwrap();
        copy.advance(500).unwrap();
        let audio = g2::encode_single(
            &hex_to_bytes("080f10669201020801").unwrap(),
            0xe0,
            0x20,
            247,
            3,
            1,
            2,
        )
        .unwrap();
        copy.send_wire("g2", "g2_r", &audio).unwrap();
        copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
    });
    tokio::pin!(operation);
    loop {
        tokio::select! {res=&mut operation=>{res.unwrap();break},_=tokio::time::sleep(Duration::from_secs(10))=>{first.send(Message::Ping(Vec::new().into())).await.unwrap();}}
    }
    let until = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !(0..3).all(|i| {
        events
            .iter()
            .any(|e| e["type"] == "notification" && e["connectionId"] == ids[i])
    }) {
        events.push(
            tokio::time::timeout_at(until, recv(&mut first))
                .await
                .expect("peer notification deadline"),
        );
    }
    for (i, peer) in ["g2_r", "g2_l", "r1"].iter().enumerate() {
        let event = events
            .iter()
            .find(|e| e["type"] == "notification" && e["connectionId"] == ids[i])
            .unwrap();
        assert_eq!(event["peer"], *peer);
        if i == 1 {
            assert_eq!(event["characteristic"], uuid::G2_RENDER_NOTIFY);
        }
    }
    let disconnected = command(
        &mut first,
        json!({"type":"disconnect","requestId":"ring-disconnect","connectionId":ids[2]}),
        &mut events,
    )
    .await;
    assert_eq!(disconnected["command"], "disconnect");
    let stale=command(&mut first,json!({"type":"write","requestId":"stale-write","connectionId":ids[2],"characteristic":uuid::R1_MAIN_WRITE,"data":"","withResponse":false}),&mut events).await;
    assert_error(&stale, "stale-write", "STALE_CONNECTION");
    let replacement = command(
        &mut first,
        json!({"type":"connect","requestId":"ring-replace","peer":"r1"}),
        &mut events,
    )
    .await;
    assert_eq!(replacement["result"]["generation"], 2);
    let replacement_id = replacement["result"]["connectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let stale = command(
        &mut first,
        json!({"type":"disconnect","requestId":"stale-disconnect","connectionId":ids[2]}),
        &mut events,
    )
    .await;
    assert_error(&stale, "stale-disconnect", "STALE_CONNECTION");
    let (mut second, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let mut second_events = Vec::new();
    let takeover = command(
        &mut second,
        json!({"type":"connect","requestId":"takeover","peer":"g2_r"}),
        &mut second_events,
    )
    .await;
    assert_eq!(takeover["result"]["generation"], 2);
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == ids[0])
    {
        events.push(
            tokio::time::timeout_at(until, recv(&mut first))
                .await
                .expect("replacement event deadline"),
        );
    }
    assert_eq!(
        events
            .iter()
            .find(|e| e["type"] == "disconnected" && e["connectionId"] == ids[0])
            .unwrap()["reason"],
        "replaced"
    );
    let marker = session.last_event_seq();
    let copy = Arc::clone(&session);
    let operation = tokio::task::spawn_blocking(move || {
        copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
    });
    tokio::pin!(operation);
    loop {
        tokio::select! {res=&mut operation=>{res.unwrap();break},_=tokio::time::sleep(Duration::from_secs(10))=>{first.send(Message::Ping(Vec::new().into())).await.unwrap();second.send(Message::Ping(Vec::new().into())).await.unwrap();}}
    }
    let until = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !events.iter().any(|e| {
        e["type"] == "notification"
            && e["connectionId"] == ids[1]
            && e["seq"].as_u64().is_some_and(|s| s > marker)
    }) {
        events.push(
            tokio::time::timeout_at(until, recv(&mut first))
                .await
                .expect("microphone after replacement"),
        );
    }
    let mic = events
        .iter()
        .find(|e| {
            e["type"] == "notification"
                && e["connectionId"] == ids[1]
                && e["seq"].as_u64().is_some_and(|s| s > marker)
        })
        .unwrap();
    assert_eq!(mic["peer"], "g2_l");
    first.close(None).await.unwrap();
    session.inject("r1", "set_hr", json!({"value":66})).unwrap();
    let stale = command(
        &mut second,
        json!({"type":"disconnect","requestId":"other-stale","connectionId":replacement_id}),
        &mut second_events,
    )
    .await;
    assert_error(&stale, "other-stale", "STALE_CONNECTION");
    let third = command(
        &mut second,
        json!({"type":"connect","requestId":"third-ring","peer":"r1"}),
        &mut second_events,
    )
    .await;
    assert_eq!(third["result"]["generation"], 3);
    second.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Renode and original dual G2 firmware"]
async fn reconnect_starts_at_current_sequence_and_fences_stale_generations() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use even_emulator_core::{
        g2::frame,
        util::{bytes_to_hex, hex_to_bytes},
    };
    async fn microphone(
        s: &Arc<even_emulator_core::session::EmulatorSession>,
        client: &mut Client,
    ) {
        let copy = Arc::clone(s);
        let op = tokio::task::spawn_blocking(move || {
            let page = json!({"Cmd":0,"MagicRandom":7,"CreateMessage":{"ContainerTotalNum":1,"TextObject":[{"ContainerID":1,"ContainerName":"text1","IsEventCapture":1,"Content":"Audio","XPosition":0,"YPosition":0,"Width":300,"Height":100}],"widgetId":10000}});
            let data = even_emulator_core::proto::encode_message(
                &page,
                Some("evenhub_main_msg_ctx"),
                even_emulator_core::proto::schema(),
            )
            .unwrap();
            copy.send_wire(
                "g2",
                "g2_r",
                &frame::encode_single(&data, 0xe0, 0x20, 247, 2, 1, 2).unwrap(),
            )
            .unwrap();
            copy.advance(500).unwrap();
            let audio = frame::encode_single(
                &hex_to_bytes("080f10669201020801").unwrap(),
                0xe0,
                0x20,
                247,
                3,
                1,
                2,
            )
            .unwrap();
            copy.send_wire("g2", "g2_r", &audio).unwrap();
            copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
            copy.advance(100).unwrap();
        });
        tokio::pin!(op);
        loop {
            tokio::select! {r=&mut op=>{r.unwrap();break},_=tokio::time::sleep(Duration::from_secs(10))=>{client.send(Message::Ping(Vec::new().into())).await.unwrap();}}
        }
    }
    let mut config =
        common::g2_config("microphone generation fencing").expect("G2 firmware required");
    config.g2_dual_firmware = true;
    let s = Arc::new(common::started(config));
    let bridge = Bridge::start(
        Arc::clone(&s),
        BridgeConfig {
            port: Some(0),
            bind: Bind::Loopback,
            ..BridgeConfig::default()
        },
    )
    .unwrap();
    let (mut c, _) = tokio_tungstenite::connect_async(format!(
        "{}?token={}",
        bridge.startup().url,
        bridge.startup().token
    ))
    .await
    .unwrap();
    let mut events = Vec::new();
    let first = command(
        &mut c,
        json!({"type":"connect","requestId":"first","peer":"g2_l"}),
        &mut events,
    )
    .await;
    assert_eq!(first["result"]["generation"], 1);
    let first = first["result"]["connectionId"].as_str().unwrap().to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub1","connectionId":first,"characteristic":uuid::G2_RENDER_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    microphone(&s, &mut c).await;
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == first)
    {
        events.push(
            tokio::time::timeout_at(deadline, recv(&mut c))
                .await
                .expect("first microphone"),
        );
    }
    let notification = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == first)
        .unwrap();
    assert_eq!(notification["generation"], 1);
    let first_seq = notification["seq"].as_u64().unwrap();
    let disconnected = command(
        &mut c,
        json!({"type":"disconnect","requestId":"disconnect","connectionId":first}),
        &mut events,
    )
    .await;
    assert_eq!(disconnected["command"], "disconnect");
    let copy = Arc::clone(&s);
    let op = tokio::task::spawn_blocking(move || {
        copy.inject("g2","mic_pcm",json!({"lens":"left","path":"i2s0","format":"pcm16le","clear":true,"data":([0,36,0,220].repeat(800))})).unwrap();
        copy.advance(100).unwrap();
    });
    op.await.unwrap();
    let before = s.last_event_seq();
    let second = command(
        &mut c,
        json!({"type":"connect","requestId":"second","peer":"g2_l"}),
        &mut events,
    )
    .await;
    assert_eq!(second["result"]["generation"], 2);
    let second = second["result"]["connectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let sub=command(&mut c,json!({"type":"subscribe","requestId":"sub2","connectionId":second,"characteristic":uuid::G2_RENDER_NOTIFY,"enable":true}),&mut events).await;
    assert_eq!(sub["result"]["subscribed"], true);
    let stale=command(&mut c,json!({"type":"subscribe","requestId":"old-sub","connectionId":first,"characteristic":uuid::G2_RENDER_NOTIFY,"enable":true}),&mut events).await;
    assert_error(&stale, "old-sub", "STALE_CONNECTION");
    microphone(&s, &mut c).await;
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !events
        .iter()
        .any(|e| e["type"] == "notification" && e["connectionId"] == second)
    {
        events.push(
            tokio::time::timeout_at(deadline, recv(&mut c))
                .await
                .expect("second microphone"),
        );
    }
    let n = events
        .iter()
        .find(|e| e["type"] == "notification" && e["connectionId"] == second)
        .unwrap();
    assert_eq!(n["generation"], 2);
    let seq = n["seq"].as_u64().unwrap();
    assert!(seq > before && seq > first_seq);
    let bytes = STANDARD.decode(n["data"].as_str().unwrap()).unwrap();
    assert_eq!(bytes.len(), 205);
    let source = s
        .events_since(seq - 1, None, 1)
        .into_iter()
        .find(|e| e["seq"] == seq)
        .unwrap();
    assert_eq!(bytes_to_hex(&bytes), source["data"]["hex"]);
    let replaced = command(
        &mut c,
        json!({"type":"connect","requestId":"third","peer":"g2_l"}),
        &mut events,
    )
    .await;
    assert_eq!(replaced["result"]["generation"], 3);
    let third = replaced["result"]["connectionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let deadline = tokio::time::Instant::now() + FIRMWARE_WAIT;
    while !events
        .iter()
        .any(|e| e["type"] == "disconnected" && e["connectionId"] == second)
    {
        events.push(
            tokio::time::timeout_at(deadline, recv(&mut c))
                .await
                .expect("replacement event"),
        );
    }
    assert_eq!(
        events
            .iter()
            .find(|e| e["type"] == "disconnected" && e["connectionId"] == second)
            .unwrap()["reason"],
        "replaced"
    );
    let stale=command(&mut c,json!({"type":"write","requestId":"old-write","connectionId":second,"characteristic":uuid::G2_CONTROL_WRITE,"data":"","withResponse":false}),&mut events).await;
    assert_error(&stale, "old-write", "STALE_CONNECTION");
    let wrong=command(&mut c,json!({"type":"write","requestId":"wrong-char","connectionId":third,"characteristic":uuid::R1_MAIN_WRITE,"data":"","withResponse":false}),&mut events).await;
    assert_error(&wrong, "wrong-char", "CHARACTERISTIC_NOT_AVAILABLE");
    c.close(None).await.unwrap();
}
