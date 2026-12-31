// Adapted from even-sdk at 09bc6bb. The imports target glasses-connection.
use glasses_connection::connection::*;
use serde_json::{Value, json};

fn manual_target() -> ConnectionTarget {
    ConnectionTarget::Emulator {
        url: "ws://192.168.1.20:47811/".into(),
        token: "ABCD2345".into(),
        label: "192.168.1.20:47811".into(),
        source: ConnectionEmulatorSource::Manual,
    }
}

fn build(url: Option<&str>, token: Option<&str>) -> BuildEmulatorOverride {
    BuildEmulatorOverride {
        url: url.map(str::to_owned),
        token: token.map(str::to_owned),
    }
}

#[test]
fn build_override_locks_selection_over_the_saved_target() {
    let selection = select_connection(
        Some(build(Some("ws://127.0.0.1:9000/"), Some("build-token"))),
        encode_user_target(manual_target()),
    );
    assert!(selection.locked);
    assert!(matches!(
        selection.target,
        ConnectionTarget::Emulator {
            url,
            source: ConnectionEmulatorSource::Build,
            ..
        } if url == "ws://127.0.0.1:9000/"
    ));
}

#[test]
fn partial_build_override_locks_to_a_visible_error() {
    let selection = select_connection(
        Some(build(Some("ws://127.0.0.1:9000/"), None)),
        encode_user_target(manual_target()),
    );
    assert!(selection.locked);
    assert!(matches!(
        selection.target,
        ConnectionTarget::Invalid { message } if message.contains("EVEN_EMULATOR_TOKEN")
    ));
}

#[test]
fn saved_target_is_selected_without_a_build_override() {
    let selection = select_connection(None, encode_user_target(manual_target()));
    assert!(!selection.locked);
    assert!(selection.target == manual_target());
}

#[test]
fn absent_or_unreadable_saved_value_defaults_to_hardware() {
    for persisted in [None, Some("{not json".into())] {
        let selection = select_connection(None, persisted);
        assert!(!selection.locked);
        assert!(matches!(selection.target, ConnectionTarget::Hardware));
    }
}

#[test]
fn saved_hardware_and_emulator_round_trip() {
    for target in [ConnectionTarget::Hardware, manual_target()] {
        let encoded = encode_user_target(target.clone()).expect("valid user target");
        assert!(decode_user_target(Some(encoded)) == Some(target));
    }
}

#[test]
fn rejects_invalid_saved_targets() {
    let original = json!({
        "v": 1,
        "target": {
            "kind": "emulator",
            "url": "ws://192.168.1.20:47811/",
            "token": "ABCD2345",
            "label": "192.168.1.20:47811",
            "source": "manual"
        }
    });
    for (field, value) in [
        ("/target/source", json!("build")),
        ("/v", json!(2)),
        ("/target/token", json!("ABCD 2345")),
        ("/target/url", json!("http://192.168.1.20/")),
    ] {
        let mut saved = original.clone();
        *saved.pointer_mut(field).unwrap() = value;
        assert!(
            decode_user_target(Some(saved.to_string())).is_none(),
            "{field}"
        );
    }
}

#[test]
fn normalizes_human_input_to_a_crockford_code() {
    for (input, expected) in [("abcd-2345", "ABCD2345"), (" oil0 1234 ", "01101234")] {
        assert_eq!(parse_pairing_code(input.into()).as_deref(), Some(expected));
    }
}

#[test]
fn rejects_invalid_pairing_codes() {
    for input in ["ABCD234", "ABCD23456", "ABCU2345", "ABCD!345", ""] {
        assert!(parse_pairing_code(input.into()).is_none());
    }
}

#[test]
fn bridge_address_builds_a_websocket_url() {
    for (input, expected) in [
        ("192.168.1.20", "ws://192.168.1.20:47811/"),
        (" mac-studio.local:9000 ", "ws://mac-studio.local:9000/"),
        ("[fe80::1]:9000", "ws://[fe80::1]:9000/"),
        ("wss://emu.example:443/", "wss://emu.example:443/"),
    ] {
        assert_eq!(
            parse_bridge_address(input.into()).as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn bridge_address_rejects_other_schemes_paths_and_invalid_ports() {
    for input in [
        "http://host:1",
        "host:0",
        "host:70000",
        "host/path",
        "",
        "host:12:13",
    ] {
        assert!(parse_bridge_address(input.into()).is_none(), "{input}");
    }
}

#[test]
fn accepts_a_complete_emulator_override() {
    let selection = select_connection(
        Some(build(Some("ws://127.0.0.1:12345/"), Some("token-123"))),
        None,
    );
    assert!(matches!(
        selection.target,
        ConnectionTarget::Emulator { url, token, .. }
            if url == "ws://127.0.0.1:12345/" && token == "token-123"
    ));
}

#[test]
fn invalid_emulator_override_reports_an_error() {
    for build in [
        build(Some("ws://127.0.0.1:1/"), None),
        build(None, Some("tok")),
        build(Some("http://127.0.0.1:1/"), Some("tok")),
        build(Some("not a url"), Some("tok")),
        build(Some("ws://127.0.0.1:1/"), Some("tok en")),
        build(Some("ws://name:secret@127.0.0.1:1/"), Some("tok")),
        build(Some("ws://127.0.0.1:1/"), Some("tok\r\nen")),
    ] {
        let selection = select_connection(Some(build), None);
        assert!(selection.locked);
        assert!(
            matches!(selection.target, ConnectionTarget::Invalid { message } if
            !message.contains("secret") && !message.contains("tok en"))
        );
    }
}

fn service(id: &str, host: &str, port: i32) -> ResolvedEmulatorService {
    ResolvedEmulatorService {
        id: id.into(),
        host: host.into(),
        port,
        txt: [
            ("v", "1"),
            ("path", "/"),
            ("backend", "renode"),
            ("fw", "1"),
            ("peers", "g2_r,g2_l,r1"),
            ("auth", "code"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect(),
    }
}

fn browse() -> EmulatorDiscoveryRun {
    let run = EmulatorDiscoveryRun::new();
    assert_eq!(run.start(true).as_deref(), Some("_even-emu._tcp"));
    run
}

fn found(run: &EmulatorDiscoveryRun, id: &str, host: &str, port: i32) {
    run.report(EmulatorDiscoveryEvent::Found {
        service: service(id, host, port),
    });
}

#[test]
fn discovery_lists_a_bridge_using_the_advertised_endpoint() {
    let run = browse();
    found(&run, "Even Emulator (studio)", "192.168.1.20", 47811);
    assert_eq!(
        run.snapshot().emulators,
        [DiscoveredEmulator {
            id: "Even Emulator (studio)".into(),
            url: "ws://192.168.1.20:47811/".into(),
        }]
    );
}

#[test]
fn discovery_replaces_in_place_and_removes_lost_rows() {
    let run = browse();
    found(&run, "a", "10.0.0.2", 1);
    found(&run, "b", "fe80::2%en0", 2);
    found(&run, "a", "10.0.0.3", 1);
    let snapshot = run.snapshot();
    assert_eq!(
        snapshot
            .emulators
            .iter()
            .map(|entry| entry.url.as_str())
            .collect::<Vec<_>>(),
        ["ws://10.0.0.3:1/", "ws://[fe80::2%25en0]:2/"]
    );
    run.report(EmulatorDiscoveryEvent::Lost { id: "b".into() });
    assert_eq!(
        run.snapshot()
            .emulators
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["a"]
    );
}

#[test]
fn discovery_ignores_invalid_resolved_services() {
    let run = browse();
    for (id, key, value) in [
        ("v2", "v", "2"),
        ("qemu", "backend", "qemu"),
        ("nofw", "fw", "yes"),
        ("idle", "fw", "0"),
    ] {
        let mut service = service(id, "h", 1);
        service.txt.insert(key.into(), value.into());
        run.report(EmulatorDiscoveryEvent::Found { service });
    }
    for (id, host, port) in [
        ("port", "h", 0),
        ("invalid", "host@other", 1),
        ("zones", "fe80::2%en0%extra", 1),
        ("", "h", 1),
    ] {
        found(&run, id, host, port);
    }
    assert!(run.snapshot().emulators.is_empty());
}

#[test]
fn discovery_clears_errors_when_ready_or_after_a_resolution() {
    let run = browse();
    run.report(EmulatorDiscoveryEvent::Error {
        message: "waiting: NoAuth".into(),
    });
    run.report(EmulatorDiscoveryEvent::Ready);
    assert_eq!(run.snapshot().error, None);

    run.report(EmulatorDiscoveryEvent::Error {
        message: "waiting: NoAuth".into(),
    });
    found(&run, "a", "10.0.0.2", 1);
    let snapshot = run.snapshot();
    assert_eq!(snapshot.error, None);
    assert_eq!(snapshot.emulators[0].id, "a");
}

#[test]
fn discovery_reports_errors_and_stops_once() {
    let run = browse();
    run.report(EmulatorDiscoveryEvent::Error {
        message: "NoAuth".into(),
    });
    assert_eq!(run.snapshot().error.as_deref(), Some("NoAuth"));
    assert!(run.stop());
    assert!(!run.stop());
    found(&run, "late", "h", 1);
    assert!(run.snapshot().emulators.is_empty());
}

#[test]
fn discovery_without_platform_support_reports_unavailable() {
    let run = EmulatorDiscoveryRun::new();
    assert!(run.start(false).is_none());
    assert_eq!(
        run.snapshot().error.as_deref(),
        Some("Discovery is not available in this build")
    );
    assert!(!run.stop());
}

const PROBE_URL: &str = "ws://10.0.0.2:47811/";

fn start_probe() -> EmulatorBridgeProbe {
    let probe = EmulatorBridgeProbe::new();
    assert!(matches!(
        probe.start(PROBE_URL.into(), "ABCD2345".into()),
        Some(BridgeProbeEffect::Open { url, authorization })
            if url == PROBE_URL && authorization == "Bearer ABCD2345"
    ));
    probe
}

fn sent(effect: Option<BridgeProbeEffect>) -> Value {
    let Some(BridgeProbeEffect::Send { text }) = effect else {
        panic!("expected command")
    };
    serde_json::from_str(&text).unwrap()
}

fn close_result(effect: Option<BridgeProbeEffect>) -> BridgeProbeResult {
    let Some(BridgeProbeEffect::Close { result }) = effect else {
        panic!("expected close")
    };
    result
}

fn reply(probe: &EmulatorBridgeProbe, command: &Value, result: Value) -> Option<BridgeProbeEffect> {
    probe.report(BridgeProbeEvent::Message {
        text: json!({
            "type": "response",
            "command": command["type"],
            "requestId": command["requestId"],
            "result": result,
        })
        .to_string(),
    })
}

fn advertisement(backend: &str, firmware: bool) -> Value {
    json!({
        "peer": "g2_r",
        "name": "Even G2_EMU_R",
        "address": "AA:BB:CC:DD:EE:01",
        "connectable": true,
        "serviceUuids": [],
        "emulator": { "backend": backend, "executesFirmware": firmware }
    })
}

fn scan_probe(probe: &EmulatorBridgeProbe, advertisements: Vec<Value>) -> BridgeProbeResult {
    let start = sent(probe.report(BridgeProbeEvent::Opened));
    assert_eq!(start["type"], "scan_start");
    let stop = sent(reply(
        probe,
        &start,
        json!({ "scanning": true, "advertisements": advertisements }),
    ));
    assert_eq!(stop["type"], "scan_stop");
    assert_ne!(start["requestId"], stop["requestId"]);
    close_result(reply(probe, &stop, json!({ "scanning": false })))
}

#[test]
fn probe_accepts_firmware_and_closes_after_scan_stop() {
    let probe = start_probe();
    assert_eq!(
        scan_probe(&probe, vec![advertisement("renode", true)]),
        BridgeProbeResult::Accepted
    );
    assert!(probe.report(BridgeProbeEvent::SocketFailed).is_none());
}

#[test]
fn probe_rejects_other_backends_or_nonexecuting_firmware() {
    for (backend, firmware) in [("qemu", true), ("renode", false)] {
        let result = scan_probe(&start_probe(), vec![advertisement(backend, firmware)]);
        let expected = format!("backend \"{backend}\" with executesFirmware={firmware}");
        assert!(
            matches!(result, BridgeProbeResult::Rejected { message } if message.contains(&expected))
        );
    }
}

#[test]
fn probe_reports_rejected_codes_and_rate_limits() {
    for (status, expected) in [
        (401, "The bridge rejected the pairing code."),
        (
            429,
            "Too many wrong pairing codes. Wait a minute, then try again.",
        ),
    ] {
        let probe = start_probe();
        assert_eq!(
            close_result(probe.report(BridgeProbeEvent::HandshakeRejected { status })),
            BridgeProbeResult::Rejected {
                message: expected.into()
            },
        );
    }
}

#[test]
fn probe_fails_without_advertisements() {
    assert_eq!(
        scan_probe(&start_probe(), vec![]),
        BridgeProbeResult::Rejected {
            message: "The bridge advertised no devices.".into(),
        }
    );
}

#[test]
fn aborting_while_opening_closes_without_sending_commands() {
    let probe = start_probe();
    assert!(matches!(
        close_result(probe.report(BridgeProbeEvent::Aborted)),
        BridgeProbeResult::Rejected { .. }
    ));
    assert!(probe.report(BridgeProbeEvent::Opened).is_none());
    assert!(probe.report(BridgeProbeEvent::Aborted).is_none());
}

#[test]
fn probe_ignores_unrelated_replies_and_closes_if_scan_stop_times_out() {
    let probe = start_probe();
    let start = sent(probe.report(BridgeProbeEvent::Opened));
    let mut unrelated = start.clone();
    unrelated["requestId"] = json!("unrelated");
    let result = json!({ "scanning": true, "advertisements": [advertisement("renode", true)] });
    assert!(reply(&probe, &unrelated, result.clone()).is_none());
    let stop = sent(reply(&probe, &start, result.clone()));
    assert_eq!(stop["type"], "scan_stop");
    assert!(reply(&probe, &start, result).is_none());
    assert_eq!(
        close_result(probe.report(BridgeProbeEvent::TimedOut)),
        BridgeProbeResult::Accepted
    );
}
