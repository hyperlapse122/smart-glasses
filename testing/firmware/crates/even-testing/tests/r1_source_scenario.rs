//! Original bundled R1 scenario followed by a raw device-status frame.
use even_emulator_core::{r1::frame::encode_command, util::bytes_to_hex};
use even_testing::Emulator;
use serde_json::{Value, json};
fn run(e: &Emulator, name: &str, args: Value) -> Value {
    serde_json::from_str(&e.command(name.into(), args.to_string()).unwrap()).unwrap()
}
#[test]
#[ignore = "requires Renode and R1 2.5.0.0005 firmware"]
fn r1_bundled_health_scenario_and_raw_status_after_reauthorization() {
    let cache = std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/odd-realities/firmware")
        });
    let dir = cache.join("r1/2.5.0.0005");
    let e = Emulator::new(
        json!({"seed":7,"r1App":dir.join("application.bin"),"r1Dat":dir.join("application.dat")})
            .to_string(),
    )
    .unwrap();
    let result = run(
        &e,
        "scenario_run_file",
        json!({"name":"r1_health_roundtrip.json"}),
    );
    assert!(result["snapshot"]["r1"].is_object(), "{result}");
    let pair = run(&e, "r1.pairAuth", json!({}));
    assert!(
        pair["outgoing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["decoded"]["command"] == "pairAuth" && v["decoded"]["ok"] == true)
    );
    let bytes = encode_command(0, 0, 0, &[], 0x4321, 0, "firmware").unwrap();
    let raw = run(
        &e,
        "send_wire",
        json!({"device":"r1","channel":"r1","data":bytes_to_hex(&bytes)}),
    );
    let frames = raw["outgoing"].as_array().unwrap();
    assert!(frames[0]["hex"].as_str().unwrap().starts_with("00"));
    assert!(
        frames
            .iter()
            .any(|v| v["decoded"]["command"] == "deviceStatus"
                && v["decoded"]["ack"] == true
                && v["decoded"]["serial"] == 0x4321),
        "{raw}"
    );
    e.shutdown();
}
