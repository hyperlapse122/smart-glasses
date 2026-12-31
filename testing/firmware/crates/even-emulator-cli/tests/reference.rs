use even_emulator_core::session::SCENARIO_FILES;
use even_emulator_core::util::create_private_temp_dir;
use serde_json::Value;
use std::process::Command;

#[path = "../../even-emulator-core/tests/common/mod.rs"]
mod common;

fn emulator() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_even-emu"));
    command.env_remove("ODD_EMULATOR_WIRE_SCHEMA");
    command
}

fn json(command: &mut Command) -> Value {
    let output = command.output().expect("start even-emu");
    assert!(
        output.status.success(),
        "even-emu failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("even-emu JSON")
}

#[test]
fn bundled_scenarios_are_visible_to_cli_users() {
    let catalog = json(emulator().arg("scenarios"));
    let entries = catalog["scenarios"].as_array().unwrap();
    assert_eq!(entries.len(), 6);
    for (name, _) in SCENARIO_FILES {
        let file = format!("{name}.json");
        assert!(entries.iter().any(|entry| entry["file"] == file), "{file}");
    }
}

#[test]
#[ignore = "requires the official G2 and R1 files"]
fn inspect_official_releases() {
    let g2 = json(
        emulator()
            .args(["firmware", "inspect"])
            .arg(common::g2_bundle()),
    );
    assert_eq!(g2["kind"], "EVENOTA");
    assert_eq!(g2["bundle"]["version"], "2.5.0.14");
    assert_eq!(g2["bundle"]["components"].as_array().unwrap().len(), 6);
    let init = common::cache_root().join("r1/2.5.1.0007/application.dat");
    let ring = json(emulator().args(["firmware", "inspect"]).arg(init));
    assert_eq!(ring["kind"], "NordicDFUInitPacket");
    assert_eq!(ring["init"]["firmware_size"], 624_852);
}

#[test]
#[ignore = "requires a dedicated Renode session"]
fn send_a_message_and_run_all_bundled_scenarios() {
    let reply = json(emulator().args([
        "send",
        "--message",
        "DevCfgDataPackage",
        "--sid",
        "0x80",
        "--fields",
        r#"{"commandId":4,"magicRandom":101,"authMgr":{"secAuth":true,"phoneType":4}}"#,
    ]));
    assert_eq!(reply["result"]["payload_hex"], "080410651a0408011004");

    let out = create_private_temp_dir("even-cli-scenarios").unwrap();
    let status = emulator()
        .args(["test", "--all", "--out"])
        .arg(&out)
        .status()
        .expect("run even-emu test");
    assert!(
        status.success(),
        "Check local evidence at {}",
        out.display()
    );
    for (name, _) in SCENARIO_FILES {
        let path = out.join(name).join("report.json");
        let report: Value = serde_json::from_slice(&common::read_fixture(&path)).unwrap();
        assert_eq!(report["verdict"], "passed", "{}", path.display());
        assert_eq!(report["exit_code"], 0, "{}", path.display());
    }
    std::fs::remove_dir_all(out).unwrap();
}
