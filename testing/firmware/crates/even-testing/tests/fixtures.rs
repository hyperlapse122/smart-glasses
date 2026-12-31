//! Firmware assertions carried over from the G2, R1 and lifecycle fixtures.
use base64::{Engine, engine::general_purpose::STANDARD};
use even_testing::Emulator;
use serde_json::{Value, json};

fn run(e: &Emulator, name: &str, args: Value) -> Value {
    let result = e
        .command(name.to_owned(), args.to_string())
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    serde_json::from_str(&result).unwrap()
}
fn bytes(e: &Emulator, name: &str, args: Value) -> Vec<u8> {
    STANDARD
        .decode(run(e, name, args).as_str().unwrap())
        .unwrap()
}
fn payloads(result: &Value) -> Vec<&str> {
    result["outgoing"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|frame| frame["decoded"].as_array().into_iter().flatten())
        .filter_map(|packet| packet["payload"].as_str())
        .collect()
}

#[test]
#[ignore = "requires original firmware and Renode"]
fn devcfg_lens_and_ring() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let e = Emulator::new(
        json!({"seed":7,
            "g2Bundle":cache.join("g2/2.5.0.14/bundle.bin"),
            "r1App":cache.join("r1/2.5.0.0005/application.bin"),
            "r1Dat":cache.join("r1/2.5.0.0005/application.dat")
        })
        .to_string(),
    )
    .unwrap();
    let status = run(&e, "status", json!({}));
    assert_eq!(status["backend"], "renode");
    assert_eq!(status["executes_firmware"], true);
    let messages = run(&e, "schema_messages", json!({}));
    assert_eq!(
        messages.as_array().unwrap().len(),
        if std::env::var_os("ODD_EMULATOR_WIRE_SCHEMA").is_some() {
            362
        } else {
            even_emulator_core::proto::Schema::bundled()
                .unwrap()
                .messages
                .len()
        }
    );
    assert_eq!(
        run(&e, "schema_message", json!({"message":"DevCfgDataPackage"}))["name"],
        "DevCfgDataPackage"
    );
    let auth = run(&e, "g2.auth", json!({"magic":101}));
    assert_eq!(auth["payload_hex"], "080410651a0408011004");
    assert!(!auth["frames_sent"].as_array().unwrap().is_empty());
    for expected in ["080410651a00", "080410fd011a020801"] {
        assert!(payloads(&auth).contains(&expected), "{:?}", payloads(&auth));
    }
    assert_eq!(run(&e, "snapshot", json!({}))["g2"]["auth"], true);
    for (cmd, args, prefix) in [
        ("g2.setRole", json!({}), "08051002"),
        (
            "g2.timeSync",
            json!({"timestamp":1797504000,"timezone":9}),
            "0880011003",
        ),
    ] {
        assert!(
            payloads(&run(&e, cmd, args))
                .iter()
                .any(|p| p.starts_with(prefix))
        );
    }
    let booted = run(&e, "status", json!({}))["time_ms"].as_i64().unwrap();
    run(&e, "advance", json!({"ms":250}));
    assert!(run(&e, "status", json!({}))["time_ms"].as_i64().unwrap() >= booted + 250);
    let before = bytes(&e, "screenshot_4bpp", json!({}));
    let page = run(
        &e,
        "g2.createTextPage",
        json!({"text":"Even Emulator\nHello from the lens","magic":3}),
    );
    assert!(!page["outgoing"].as_array().unwrap().is_empty());
    run(&e, "advance", json!({"ms":1000}));
    assert_eq!(run(&e, "snapshot", json!({}))["g2"]["display_on"], true);
    assert_eq!(before.len(), 576 * 288 / 2);
    assert!(before.as_slice() != bytes(&e, "screenshot_4bpp", json!({})));
    let since = run(&e, "last_event_seq", json!({}));
    run(&e, "g2.click", json!({}));
    run(&e, "advance", json!({"ms":100}));
    let events = run(&e, "events", json!({"since":since}));
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|ev| ev["channel"] == "input" || ev["kind"].as_str().unwrap().contains("event"))
    );
    assert!(bytes(&e, "screenshot_png", json!({"scale":2})).starts_with(b"\x89PNG\r\n\x1a\n"));
    for command in [
        "pairAuth",
        "deviceStatus",
        "healthSettingsStatus",
        "systemSettingsStatus",
    ] {
        let result = run(&e, &format!("r1.{command}"), json!({}));
        let ack = result["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| &v["decoded"])
            .find(|v| v["command"] == command && v["ack"] == true)
            .unwrap();
        assert_eq!(ack["ok"], true);
        if command == "deviceStatus" {
            assert_eq!(ack["serial"], 0x1234);
        }
        if command == "pairAuth" {
            assert_eq!(ack["payload_hex"], "00");
        }
    }
    for (method, args) in [
        ("unknown", json!({})),
        ("scenario_run_file", json!({"name":"missing.json"})),
        ("screenshot_png", json!({"scale":0})),
        ("advance", json!({"ms":-1})),
        ("advance", json!({"ms":86400001})),
        ("g2_send", json!({"sid":"0x1ff","payload":"01"})),
        ("screenshot_png", json!({"scale":17})),
        ("r1_send", json!({"serial":65536})),
        ("events", json!({"limit":100001})),
    ] {
        assert!(
            e.command(method.into(), args.to_string()).is_err(),
            "{method}"
        );
    }
    for (sid, data) in [(128, "80".repeat(24)), (224, "0a ffffffff 7f".into())] {
        run(&e, "g2_send", json!({"sid":sid,"payload":data}));
    }
    assert_eq!(run(&e, "status", json!({}))["backend"], "renode");
    let literal = "not-a-file.dat";
    run(
        &e,
        "inject",
        json!({"device":"r1","kind":"firmware","payload":{"data":literal}}),
    );
    assert_eq!(
        run(&e, "snapshot", json!({}))["r1"]["dfu"]["expected_firmware_size"],
        literal.len()
    );
    e.shutdown();
    e.shutdown();
    assert!(e.command("status".into(), "{}".into()).is_err());
}

#[test]
#[ignore = "requires R1 firmware and Renode"]
fn scoped_ring_clock() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let config = json!({"seed":11,"r1App":cache.join("r1/2.5.0.0005/application.bin"),"r1Dat":cache.join("r1/2.5.0.0005/application.dat")});
    for ms in [100, 250] {
        let e = Emulator::new(config.to_string()).unwrap();
        let booted = run(&e, "status", json!({}))["time_ms"].as_i64().unwrap();
        run(&e, "advance", json!({"ms":ms}));
        assert_eq!(run(&e, "status", json!({}))["time_ms"], booted + ms);
    }
}

#[test]
fn rejects_an_empty_firmware_directory() {
    let dir = tempfile::tempdir().unwrap();
    let result = Emulator::new(json!({"firmwareDir":dir.path()}).to_string());
    assert!(
        result
            .err()
            .unwrap()
            .to_string()
            .to_lowercase()
            .contains("firmware")
    );
}

fn cached(device: &str, version: &str) -> std::path::PathBuf {
    std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        })
        .join(device)
        .join(version)
}

fn ring(version: &str) -> Emulator {
    let firmware = cached("r1", version);
    Emulator::new(json!({"seed":3,"r1App":firmware.join("application.bin"),"r1Dat":firmware.join("application.dat")}).to_string()).unwrap()
}

#[test]
#[ignore = "requires Renode and both R1 firmware versions"]
fn health_firmware_comparison() {
    use even_emulator_core::{
        r1::frame::{decode_frame_struct, encode_command},
        util::{bytes_to_hex, hex_to_bytes},
    };
    for version in ["2.5.0.0005", "2.5.1.0007"] {
        let e = ring(version);
        assert!(
            !run(&e, "r1.pairAuth", json!({}))["outgoing"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let mut serial = 30;
        let mut send = |module, cmd, sub, payload: &[u8], status| {
            let wire =
                encode_command(module, cmd, sub, payload, serial, status, "firmware").unwrap();
            serial += 1;
            let request = decode_frame_struct(&wire, None, true, true).unwrap();
            let frames = run(
                &e,
                "send_wire",
                json!({"device":"r1","channel":"r1","data":bytes_to_hex(&wire)}),
            );
            frames["outgoing"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    decode_frame_struct(
                        &hex_to_bytes(v["hex"].as_str().unwrap()).unwrap(),
                        None,
                        true,
                        true,
                    )
                    .unwrap()
                })
                .filter(|frame| {
                    (frame.serial, frame.module, frame.cmd, frame.sub)
                        == (request.serial, request.module, request.cmd, request.sub)
                })
                .collect::<Vec<_>>()
        };
        let info = send(0, 0, 1, &[], 0);
        assert_eq!(
            info[0].payload[..16].split(|b| *b == 0).next().unwrap(),
            version.as_bytes()
        );
        for (module, cmd, sub, status, expect_reply) in [
            (1, 3, 24, 0, false),
            (2, 7, 31, 0, false),
            (2, 7, 32, 0, false),
            (1, 1, 37, 0, false),
            (1, 1, 37, 2, true),
            (1, 1, 38, 0, false),
            (1, 1, 38, 2, true),
            (1, 2, 39, 0, false),
            (1, 2, 39, 2, true),
            (1, 4, 36, 0, false),
            (1, 4, 36, 2, true),
            (1, 9, 40, 0, false),
            (1, 9, 40, 2, true),
            (1, 6, 28, 0, false),
            (1, 6, 28, 2, false),
            (1, 5, 26, 0, true),
        ] {
            let data: &[u8] = if sub == 24 || sub == 26 { &[0; 4] } else { &[] };
            let replies = send(module, cmd, sub, data, status);
            assert_eq!(
                replies.len(),
                usize::from(expect_reply),
                "{version} command {cmd}/{sub}, status {status}"
            );
            if expect_reply {
                assert_eq!(replies[0].status, 3);
            }
        }
        e.shutdown();
    }
}

#[test]
#[ignore = "requires Renode and R1 firmware"]
fn injected_sleep_vitals_and_status() {
    use even_emulator_core::util::hex_to_bytes;
    for (hr, spo2, steps) in [(78, 97, 5120), (81, 98, 1234)] {
        let e = ring("2.5.0.0005");
        let ack = run(&e, "r1.pairAuth", json!({}));
        let first = &ack["outgoing"][0]["decoded"];
        assert_eq!(first["command"], "pairAuth");
        assert_eq!(first["ok"], true);
        assert_eq!(first["ack"], true);
        let status = run(&e, "r1.deviceStatus", json!({"serial":4660}));
        assert!(
            status["outgoing"][0]["hex"]
                .as_str()
                .unwrap()
                .starts_with("00")
        );
        assert_eq!(status["outgoing"][0]["decoded"]["serial"], 4660);
        let logs = |since: &Value, needle: &str| {
            run(&e, "events", json!({"since":since,"limit":100000}))
                .as_array()
                .unwrap()
                .iter()
                .any(|v| {
                    v["kind"] == "r1logs"
                        && v["data"]["message"]
                            .as_str()
                            .unwrap_or_default()
                            .contains(needle)
                })
        };
        if hr == 78 {
            run(
                &e,
                "r1.timeSync",
                json!({"timestamp":1797504000,"timezone":540}),
            );
            run(&e, "r1.wear", json!({"worn":true}));
            let asleep = run(&e, "last_event_seq", json!({}));
            run(&e, "r1.sleepStart", json!({}));
            run(&e, "advance", json!({"ms":5000}));
            assert!(logs(&asleep, "sleep candidate wear=1"));
            run(&e, "r1.sleepEnd", json!({}));
            run(&e, "advance", json!({"ms":5000}));
        }
        for (cmd, sub) in [(1, "heartRateTestOpen"), (2, "spo2TestOpen")] {
            run(
                &e,
                "r1_send",
                json!({"module":"health","cmd":cmd,"sub":sub,"payload":"","status":2}),
            );
        }
        let since = run(&e, "last_event_seq", json!({}));
        if hr == 81 {
            run(&e, "r1.wear", json!({"worn":true}));
        }
        for (name, value) in [("setHeartRate", hr), ("setSpO2", spo2), ("setSteps", steps)] {
            run(&e, &format!("r1.{name}"), json!({"value":value}));
        }
        run(&e, "advance", json!({"ms":5000}));
        let events = run(&e, "events", json!({"since":since,"limit":100000}));
        for (command, value) in [(1, hr), (2, spo2)] {
            assert!(
                events
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| v["kind"] == "wire_out")
                    .map(|v| hex_to_bytes(v["data"]["hex"].as_str().unwrap()).unwrap())
                    .any(|f| f.len() > 17
                        && f[6] == 2
                        && f[11] == command
                        && f[12] == 1
                        && f[17..].contains(&(value as u8))),
                "no health report for {command} with value {value}"
            );
        }
        assert!(logs(&since, &format!("steps:{steps}")));
        assert!(logs(&json!(0), "wear_status:1"));
        e.shutdown();
    }
}

#[test]
#[ignore = "requires Renode and G2 firmware"]
fn g2_text_and_bundled_scenario() {
    let e = Emulator::new(
        json!({"seed":3,"g2Bundle":cached("g2","2.5.0.14").join("bundle.bin")}).to_string(),
    )
    .unwrap();
    assert_eq!(
        run(&e, "g2.auth", json!({"magic":1}))["payload_hex"],
        "080410011a0408011004"
    );
    assert_eq!(run(&e, "snapshot", json!({}))["g2"]["auth"], true);
    let before = bytes(&e, "screenshot_4bpp", json!({}));
    let page = run(
        &e,
        "g2.createTextPage",
        json!({"magic":2,"text":"Bun test page"}),
    );
    assert!(!page["outgoing"].as_array().unwrap().is_empty());
    run(&e, "advance", json!({"ms":1000}));
    assert_eq!(run(&e, "snapshot", json!({}))["g2"]["display_on"], true);
    assert!(before.as_slice() != bytes(&e, "screenshot_4bpp", json!({})));
    assert!(bytes(&e, "screenshot_png", json!({"scale":1})).starts_with(b"\x89PNG"));
    let result = run(
        &e,
        "scenario_run_file",
        json!({"name":"g2_boot_touch.json"}),
    );
    assert!(result["steps"].as_array().unwrap().len() >= 4);
    assert!(e.command("unknown".into(), "{}".into()).is_err());
    e.shutdown();
}
