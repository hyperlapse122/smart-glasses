//! Public command contracts shared by the in-process fixture and HTTP control.
use base64::{Engine, engine::general_purpose::STANDARD};
use even_emulator_bridge::gatt::uuid;
use even_testing::{Emulator, TestError};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    time::Duration,
};
use tungstenite::{Message, stream::MaybeTlsStream};

fn run(emulator: &Emulator, method: &str, params: Value) -> Value {
    let result = emulator
        .command(method.into(), params.to_string())
        .unwrap_or_else(|error| panic!("{method}: {error}"));
    serde_json::from_str(&result).unwrap()
}

fn post(startup: &Value, method: &str, params: Value) -> (String, Value) {
    let address = startup["controlUrl"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap();
    let token = startup["controlToken"].as_str().unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let body = json!({"method":method,"params":params}).to_string();
    write!(
        stream,
        "POST /command HTTP/1.0\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    let status = headers.lines().next().unwrap().to_owned();
    (status, serde_json::from_str(body).unwrap())
}

#[test]
#[ignore = "requires Renode and original G2 + R1 firmware"]
fn native_command_requests_and_results() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        });
    let ring = cache.join("r1/2.5.0.0005");
    let storage = tempfile::tempdir().unwrap();
    let emulator = Emulator::new(
        json!({
            "g2Bundle":cache.join("g2/2.5.0.14/bundle.bin"),
            "r1App":ring.join("application.bin"),
            "r1Dat":ring.join("application.dat"),
            "storageDir":storage.path(),
        })
        .to_string(),
    )
    .unwrap();
    let booted = run(&emulator, "last_event_seq", json!({}));
    let auth = run(&emulator, "g2.auth", json!({"syncId":37}));
    assert_eq!(auth["payload_hex"], "080410011a0408011004");
    assert_eq!(&auth["frames_sent"][0].as_str().unwrap()[4..6], "25");
    let heartbeat = run(&emulator, "g2.heartbeat", json!({"sync_id":46}));
    assert_eq!(heartbeat["payload_hex"], "080e1004");
    assert_eq!(&heartbeat["frames_sent"][0].as_str().unwrap()[4..6], "2e");

    let sent = run(
        &emulator,
        "g2_send",
        json!({"sid":"DevCfg","payload":"080e1004","syncId":53,"sync_id":53}),
    );
    assert_eq!(&sent["frames_sent"][0].as_str().unwrap()[4..6], "35");
    run(&emulator, "r1.pairAuth", json!({}));
    let ring_status = run(&emulator, "r1.deviceStatus", json!({}));
    assert!(
        ring_status["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["decoded"]["command"] == "deviceStatus" && item["decoded"]["serial"] == 0x1234
            })
    );

    let before = run(&emulator, "last_event_seq", json!({}));
    for (method, params, field) in [
        ("g2.auth", json!({"syncId":1,"sync_id":2}), "syncId"),
        ("g2.auth", json!({"magic":true}), "magic"),
        ("g2.createTextPage", json!({"text":42}), "text"),
        ("r1.wear", json!({"worn":0}), "worn"),
        ("r1.setSteps", json!({"value":2.5}), "value"),
        (
            "r1_send",
            json!({"module":"system","status":true}),
            "status",
        ),
        ("r1.deviceStatus", json!({"serial":false}), "serial"),
        (
            "g2_message",
            json!({"message":"DevCfgDataPackage","fields":[]}),
            "fields",
        ),
        ("g2_send", json!({"sid":128,"mtu":2.5}), "mtu"),
        ("inject", json!({"kind":"gesture","payload":[]}), "payload"),
        ("events", json!({"since":false}), "since"),
        ("events", json!({"limit":100001}), "limit"),
        ("reset", json!({"device":0}), "device"),
        ("send_wire", json!({"data":false}), "data"),
        ("file_put", json!({"path":"bad.bin","hex":42}), "hex"),
    ] {
        let result = emulator.command(method.into(), params.to_string());
        assert!(
            matches!(result, Err(TestError::Invalid { ref reason }) if reason.contains(field)),
            "{method} ({params}): {result:?}"
        );
    }
    assert_eq!(run(&emulator, "last_event_seq", json!({})), before);

    assert_eq!(run(&emulator, "status", json!({}))["backend"], "renode");
    assert_eq!(run(&emulator, "snapshot", json!({}))["g2"]["auth"], true);
    let events = run(&emulator, "events", json!({"device":"g2","since":booted}));
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "wire_in")
    );
    let schema = run(
        &emulator,
        "schema_message",
        json!({"message":"DevCfgDataPackage"}),
    );
    assert!(
        schema["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "authMgr")
    );
    let scenarios = run(&emulator, "scenarios", json!({}));
    assert!(
        scenarios["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["file"] == "g2_boot_touch.json")
    );
    assert_eq!(
        run(&emulator, "scenario_list", json!({})),
        scenarios["scenarios"]
    );

    let files = run(&emulator, "files", json!({}));
    assert!(
        files["files"]
            .as_array()
            .unwrap()
            .contains(&json!("r1/flash.bin"))
    );
    assert_eq!(run(&emulator, "file_list", json!({})), files["files"]);
    let file = run(&emulator, "file_get", json!({"path":"r1/flash.bin"}));
    let bytes = STANDARD.decode(file["base64"].as_str().unwrap()).unwrap();
    assert_eq!(file["path"], "r1/flash.bin");
    assert_eq!(file["length"], bytes.len());
    assert_eq!(file["hex"], even_emulator_core::util::bytes_to_hex(&bytes));
    assert!(!bytes.is_empty());

    let scenario = run(
        &emulator,
        "scenario_run_file",
        json!({"name":"g2_boot_touch.txt"}),
    );
    assert!(scenario["steps"].as_array().unwrap().len() >= 4);
    assert!(
        emulator
            .command(
                "scenario_run_file".into(),
                json!({"name":"../g2_boot_touch.json"}).to_string()
            )
            .is_err()
    );

    let startup: Value = serde_json::from_str(&emulator.start_bridge().unwrap()).unwrap();
    let (status, reply) = post(&startup, "scenario_list", json!({}));
    assert!(status.contains(" 200 "));
    assert_eq!(reply, scenarios["scenarios"]);
    let (status, reply) = post(&startup, "g2.auth", json!({"syncId":256}));
    assert!(status.contains(" 400 "));
    assert!(reply["error"].as_str().unwrap().contains("syncId"));
}

#[test]
#[ignore = "requires Renode and original dual G2 + R1 firmware"]
fn drop_peer_is_private_and_reopens_only_the_selected_firmware_link() {
    let emulator = Emulator::new(r#"{"g2DualFirmware":true}"#.into()).unwrap();
    let startup: Value = serde_json::from_str(&emulator.start_bridge().unwrap()).unwrap();
    assert_eq!(startup["emulator"]["executesFirmware"], true);
    assert_eq!(startup["emulator"]["g2LeftMic"], true);
    let (mut socket, _) = tungstenite::connect(format!(
        "{}?token={}",
        startup["url"].as_str().unwrap(),
        startup["token"].as_str().unwrap()
    ))
    .unwrap();
    if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
    }
    let receive = |socket: &mut tungstenite::WebSocket<_>| loop {
        match socket.read().unwrap() {
            Message::Text(text) => break serde_json::from_str::<Value>(&text).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected WebSocket message: {other:?}"),
        }
    };
    let command = |socket: &mut tungstenite::WebSocket<_>, mut command: Value| {
        command["requestId"] = json!("request");
        socket
            .send(Message::Text(command.to_string().into()))
            .unwrap();
        let reply = receive(socket);
        assert_eq!(reply["requestId"], "request", "{reply}");
        reply
    };
    let connect = |socket: &mut tungstenite::WebSocket<_>, peer| {
        let reply = command(socket, json!({"type":"connect","peer":peer}));
        assert_eq!(reply["type"], "response", "{reply}");
        reply["result"]["connectionId"].clone()
    };
    let mut sequence = 0;
    let mut write = |socket: &mut tungstenite::WebSocket<_>, index, connection| {
        sequence += 1;
        let (characteristic, data) = if index == 2 {
            (
                uuid::R1_MAIN_WRITE,
                even_emulator_core::r1::frame::encode_v2(
                    1,
                    0,
                    8,
                    &[1],
                    sequence.into(),
                    0,
                    "firmware",
                )
                .unwrap(),
            )
        } else {
            (
                uuid::G2_CONTROL_WRITE,
                even_emulator_core::g2::frame::encode_single(
                    &[8, 14, 16, 4],
                    0x80,
                    0x20,
                    247,
                    sequence,
                    1,
                    2,
                )
                .unwrap(),
            )
        };
        let reply = command(
            socket,
            json!({"type":"write","connectionId":connection,"characteristic":characteristic,"data":STANDARD.encode(data),"withResponse":false}),
        );
        assert_eq!(reply["type"], "response", "{reply}");
    };
    // One reply holds at most 500 events, fewer than the boot writes.
    let g2_link_ups = |mut since: u64| {
        let mut count = 0;
        loop {
            let page = post(&startup, "events", json!({"since":since})).1;
            let page = page.as_array().unwrap();
            let Some(last) = page.last() else {
                break count;
            };
            since = last["seq"].as_u64().unwrap();
            count += page
                .iter()
                .filter(|e| e["device"] == "g2" && e["kind"] == "phone_link_up")
                .count();
        }
    };
    let ring_connected = || post(&startup, "snapshot", json!({})).1["r1"]["connected"].clone();
    let peers = ["g2_r", "g2_l", "r1"];
    let mut ids = peers.map(|peer| connect(&mut socket, peer));
    for (index, id) in ids.iter().enumerate() {
        write(&mut socket, index, id.clone());
    }
    assert!(g2_link_ups(0) > 0);
    assert_eq!(ring_connected(), true);

    let mut unauthorized = startup.clone();
    unauthorized["controlToken"] = startup["token"].clone();
    assert!(
        post(&unauthorized, "drop_peer", json!({"peer":"g2_r"}))
            .0
            .contains(" 401 ")
    );
    assert_eq!(
        command(&mut socket, json!({"type":"drop_peer","peer":"g2_r"}))["type"],
        "error"
    );
    for params in [
        json!({"peer":"g2"}),
        json!({"peer":["g2_r","g2_l"]}),
        json!({"peer":"g2_r","connectionId":ids[1]}),
    ] {
        let (status, reply) = post(&startup, "drop_peer", params);
        assert!(status.contains(" 400 "), "{status}: {reply}");
    }

    for (index, peer) in peers.into_iter().enumerate() {
        let since = run(&emulator, "last_event_seq", json!({}))
            .as_u64()
            .unwrap();
        let params = json!({"peer":peer});
        let (status, reply) = post(&startup, "drop_peer", params.clone());
        assert!(status.contains(" 200 "), "{status}: {reply}");
        assert_eq!(reply, json!({"peer":peer,"dropped":1}));
        let event = receive(&mut socket);
        assert_eq!(event["type"], "disconnected");
        assert_eq!(event["peer"], peer);
        assert_eq!(event["connectionId"], ids[index]);
        assert_eq!(event["reason"], "peer_disconnected");
        assert_eq!(ring_connected(), index != 2);
        let (status, reply) = post(&startup, "drop_peer", params);
        assert!(
            status.contains(" 400 ")
                && reply["error"]
                    .as_str()
                    .unwrap()
                    .contains("no open GATT connection")
        );
        let stale = command(
            &mut socket,
            json!({"type":"read","connectionId":ids[index],"characteristic":uuid::DEVICE_NAME}),
        );
        assert_eq!(stale["code"], "STALE_CONNECTION", "{stale}");
        for (other, id) in ids.iter().enumerate().filter(|(other, _)| *other != index) {
            write(&mut socket, other, id.clone());
        }
        assert_eq!(g2_link_ups(since), 0, "a surviving lens had to reconnect");
        let replacement = connect(&mut socket, peer);
        assert_ne!(replacement, ids[index]);
        write(&mut socket, index, replacement.clone());
        assert_eq!(g2_link_ups(since), usize::from(index != 2));
        assert_eq!(ring_connected(), true);
        ids[index] = replacement;
    }
}
