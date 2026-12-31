//! GoMore RAW records from actual Renode R1 firmware events.
use even_sdk::gomore::{GoMoreRawStore, go_more_frame_from_wire, go_more_observed_health};
use even_testing::Emulator;
use serde_json::{Value, json};
fn run(e: &Emulator, method: &str, args: Value) -> Value {
    serde_json::from_str(&e.command(method.into(), args.to_string()).unwrap()).unwrap()
}
#[test]
#[ignore = "requires Renode and original R1 2.5.0.0005 firmware"]
fn firmware_reports_roundtrip_through_raw_store_without_synthetic_values() {
    let root = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let dir = root.join("r1/2.5.0.0005");
    let e = Emulator::new(
        json!({"seed":3,"r1App":dir.join("application.bin"),"r1Dat":dir.join("application.dat")})
            .to_string(),
    )
    .unwrap();
    assert!(
        !run(&e, "r1.pairAuth", json!({}))["outgoing"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    run(
        &e,
        "r1.timeSync",
        json!({"timestamp":1797504000,"timezone":540}),
    );
    run(&e, "r1.wear", json!({"worn":true}));
    for (cmd, sub) in [(1, "heartRateTestOpen"), (2, "spo2TestOpen")] {
        run(
            &e,
            "r1_send",
            json!({"module":"health","cmd":cmd,"sub":sub,"payload":"","status":2}),
        );
    }
    let since = run(&e, "last_event_seq", json!({}));
    for (name, value) in [("setHeartRate", 78), ("setSpO2", 97), ("setSteps", 5120)] {
        run(&e, &format!("r1.{name}"), json!({"value":value}));
    }
    run(&e, "advance", json!({"ms":5000}));
    let events = run(&e, "events", json!({"since":since,"limit":100000}));
    let store = GoMoreRawStore::new("".into());
    let mut count = 0;
    for event in events
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "wire_out" && v["device"] == "r1")
    {
        let hex = event["data"]["hex"].as_str().unwrap();
        let bytes = even_emulator_core::util::hex_to_bytes(hex).unwrap();
        if let Ok(frame) = go_more_frame_from_wire(bytes, 1_797_504_000_000, 540) {
            store.append(frame).unwrap();
            count += 1;
        }
    }
    assert!(count > 0, "no parsable original firmware health reports");
    let raw = store.raw_tsv().unwrap();
    let restored = GoMoreRawStore::new(raw);
    let frames = restored.load(200).unwrap();
    assert!(!frames.is_empty());
    assert_eq!(restored.count().unwrap() as usize, frames.len());
    let analysis = go_more_observed_health(
        1_797_504_000,
        frames.clone(),
        540,
        "R1 frames from Renode emulator".into(),
    );
    assert_eq!(analysis.raw_frame_count, frames.len() as u32);
    assert_eq!(analysis.source, "R1 frames from Renode emulator");
    if !frames
        .iter()
        .any(|f| f.status & 1 == 0 && f.values.iter().any(|v| v.key == "bpm"))
    {
        assert!(analysis.latest_hr.is_none());
    }
    assert!(
        restored
            .export_text()
            .unwrap()
            .unwrap()
            .contains("# GoMore local RAW export")
    );
    e.shutdown();
}
