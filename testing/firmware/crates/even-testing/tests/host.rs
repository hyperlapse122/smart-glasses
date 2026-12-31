//! Live subprocess tests of the public fixture command.
#![cfg(unix)]
use even_emulator_bridge::gatt::uuid;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read},
    net::TcpStream,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn request(client: &mut WebSocket<MaybeTlsStream<TcpStream>>, mut cmd: Value) -> Value {
    cmd["requestId"] = cmd["type"].clone();
    client.send(Message::Text(cmd.to_string().into())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "no response to {}", cmd["type"]);
        let Message::Text(t) = client.read().unwrap() else {
            continue;
        };
        let msg: Value = serde_json::from_str(&t).unwrap();
        assert_ne!(msg["type"], "error", "{msg}");
        if msg["requestId"] == cmd["requestId"] {
            assert_eq!(msg["type"], "response");
            assert_eq!(msg["command"], cmd["type"]);
            return msg["result"].clone();
        }
    }
}
#[test]
#[ignore = "requires Renode and G2 + R1 firmware"]
fn signal_shutdown_and_private_evidence() {
    for signal in ["-TERM", "-INT"] {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("evidence.json");
        let mut child = Process(
            Command::new(env!("CARGO_BIN_EXE_even-test-host"))
                .args([
                    "--seed",
                    "7",
                    "--port",
                    "0",
                    "--pump-ms",
                    "10",
                    "--evidence-file",
                ])
                .arg(&file)
                .arg("{}")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut reader = BufReader::new(child.0.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        let output = thread::spawn(move || {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            tx.send(line).unwrap();
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            rest
        });
        let line = rx
            .recv_timeout(Duration::from_secs(240))
            .expect("fixture startup");
        let start: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(start["emulator"]["executesFirmware"], true);
        assert_eq!(start["emulator"]["backend"], "renode");
        let read = || {
            let data = std::fs::read_to_string(&file).unwrap();
            for key in ["controlToken", "token"] {
                assert!(
                    !data.contains(start[key].as_str().unwrap()),
                    "credential in evidence"
                );
            }
            let report: Value = serde_json::from_str(&data).unwrap();
            assert_eq!(report["status"]["backend"], "renode");
            assert_eq!(report["status"]["executes_firmware"], true);
            assert!(report["snapshot"].is_object() && report["events"].is_array());
            report
        };
        read();
        let base = start["url"].as_str().unwrap();
        assert!(base.starts_with("ws://127.0.0.1:"));
        let url = format!("{}?token={}", base, start["token"].as_str().unwrap());
        let (mut socket, _) = tungstenite::connect(url).unwrap();
        if let MaybeTlsStream::Plain(stream) = socket.get_mut() {
            stream
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
        }
        let scan = request(&mut socket, json!({"type":"scan_start"}));
        assert_eq!(scan["advertisements"].as_array().unwrap().len(), 3);
        let conn =
            request(&mut socket, json!({"type":"connect","peer":"g2_r"}))["connectionId"].clone();
        request(
            &mut socket,
            json!({"type":"subscribe","connectionId":conn,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),
        );
        if signal == "-TERM" {
            use base64::{Engine, engine::general_purpose::STANDARD};
            let frame =
                even_emulator_core::g2::frame::encode_frame(&[8, 4], 0x80, 0x20, 247, 4, 1, 2);
            request(
                &mut socket,
                json!({"type":"write","connectionId":conn,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(&frame[0]),"withResponse":false}),
            );
            request(
                &mut socket,
                json!({"type":"disconnect","connectionId":conn}),
            );
            socket.close(None).unwrap();
        }
        assert!(
            Command::new("kill")
                .args([signal, &child.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        if signal == "-INT" {
            let mut disconnected = false;
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                assert!(Instant::now() < deadline);
                match socket.read().unwrap() {
                    Message::Text(text) => {
                        let msg: Value = serde_json::from_str(&text).unwrap();
                        if msg["type"] == "disconnected" {
                            assert_eq!(msg["connectionId"], conn);
                            assert_eq!(msg["reason"], "bridge_closed");
                            disconnected = true;
                        }
                    }
                    Message::Close(Some(close)) => {
                        assert_eq!(u16::from(close.code), 1001);
                        break;
                    }
                    _ => {}
                }
            }
            assert!(disconnected);
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "fixture did not stop");
            thread::park_timeout(Duration::from_millis(25));
        }
        let mut errors = String::new();
        child
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut errors)
            .unwrap();
        assert!(
            child.0.wait().unwrap().success() && errors.is_empty(),
            "{errors}"
        );
        assert!(output.join().unwrap().is_empty());
        let report = read();
        let commands = report["commands"].as_array().unwrap();
        for (n, name) in ["scan_start", "connect", "subscribe"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(commands[n]["type"], name);
        }
        assert_eq!(commands[1]["peer"], "g2_r");
        assert_eq!(commands[2]["peer"], "g2_r");
        assert_eq!(commands[2]["characteristic"], uuid::G2_CONTROL_NOTIFY);
        assert_eq!(commands[2]["enable"], true);
        if signal == "-TERM" {
            let rows:Vec<Value>=commands.iter().map(|v|json!({"index":v["index"],"type":v["type"],"peer":v["peer"],"characteristic":v["characteristic"],"enable":v["enable"]})).collect();
            assert_eq!(
                rows,
                vec![
                    json!({"index":0,"type":"scan_start","peer":null,"characteristic":null,"enable":null}),
                    json!({"index":1,"type":"connect","peer":"g2_r","characteristic":null,"enable":null}),
                    json!({"index":2,"type":"subscribe","peer":"g2_r","characteristic":uuid::G2_CONTROL_NOTIFY,"enable":true}),
                    json!({"index":3,"type":"disconnect","peer":"g2_r","characteristic":null,"enable":null})
                ]
            );
            assert_eq!(commands.len(), 4);
            assert_eq!(commands[3]["index"], 3);
            assert_eq!(commands[3]["type"], "disconnect");
            assert_eq!(commands[3]["peer"], "g2_r");
            assert!(commands[3]["characteristic"].is_null());
            assert!(commands[3]["enable"].is_null());
        }
    }
}
