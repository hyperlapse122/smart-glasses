#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
src=${EVEN_SOURCE:-../even-realities}
rev=09bc6bb882c6cb784ed14bacde525220381fe07a
dir="$PWD/target/ref"
mkdir -p "$dir"
mkdir "$dir/running" || exit 1
trap 'rmdir "$dir/running"' EXIT
git -C "$src" archive "$rev" crates/{even-emulator-core,even-emulator-bridge,even-emulator-cli,even-protocol,even-sdk,even-lc3,even-testing} Cargo.toml Cargo.lock LICENSE NOTICE scenarios scripts/emulator/verify-g2-storage.py | tar -x -C "$dir"
cp -R testing/g2-firmware/assets "$dir/"
cp -R testing/g2-firmware/src/harness "$dir/crates/even-emulator-core/src/"
cp testing/contract.rs "$dir/contract_shared.rs"
cp testing/g2-firmware/contract.rs "$dir/board.rs"
cp testing/g2-firmware/tests/common.rs "$dir/crates/even-emulator-core/tests/common/mod.rs"
cp testing/{g2,r1}-firmware/tests/renode_*.rs "$dir/crates/even-emulator-core/tests/"
cd "$dir"
export EVEN_REQUIRE_RENODE=1
python3 - "${1:-contract}" <<'PY'
import sys
from pathlib import Path
suite = sys.argv[1]
for name in ("session", "wire_events"):
    test = Path(f"crates/even-emulator-core/tests/{name}.rs")
    source = test.read_text().replace("use std::sync::MutexGuard;", "")
    source = source.replace("MutexGuard<'static, EmulatorSession>", "common::ScopedSession")
    source = source.replace("{Shared, shared}", "{Shared, isolated as shared}")
    if "common::ScopedSession" not in source or "isolated as shared" not in source:
        raise SystemExit(f"Cannot isolate {test}")
    if name == "wire_events":
        source = source.replace("use even_emulator_core::session::EmulatorSession;", "")
        pair = "let (Some(g2), Some(r1)) = (g2(), r1()) else {"
        if source.count(pair) != 2:
            raise SystemExit("Unexpected wire event session setup")
        source = source.replace(pair, "let Some(g2) = g2() else {")
        for marker in ("    let seq = r1.last_event_seq();", '    r1.inject("r1", "connected",'):
            if marker not in source:
                raise SystemExit("Missing ring boundary")
            source = source.replace(marker, "    drop(g2);\n    let Some(r1) = r1() else { return; };\n" + marker, 1)
    test.write_text(source)
for name, case in [("core", "schema_has_all_messages_and_auth_vector"),
                   ("g2_protocol", "full_research_schema_covers_all_original_messages")]:
    test = Path(f"crates/even-emulator-core/tests/{name}.rs")
    source = test.read_text()
    start = source.index("#[test]\nfn " + case + "(")
    source = source[:start] + source[source.index("#[test]", start + 1):]
    if name == "core":
        source = source[:source.index("/// The complete message table")] + source[source.index("#[test]"):]
    source = source.replace('eprintln!("Skipping missing firmware fixture {}", path.display());\n            continue;',
                            'panic!("Missing firmware fixture {}", path.display());')
    test.write_text(source)
p=Path("Cargo.toml")
p.write_text(p.read_text().replace('"crates/*"',','.join('"crates/even-'+x+'"' for x in ['testing','sdk','lc3','protocol','emulator-core','emulator-bridge','emulator-cli'])).replace('gpui-kit = "1"',''))
p=Path('crates/even-testing/Cargo.toml')
with p.open('a') as f:
 for name,path in [('smart-glasses','smart-glasses'),('g2-driver','drivers/g2')]:
  print(name+' = { path = "' + str(Path('../..').resolve()/path) + '" }',file=f)
 print('sha2.workspace = true',file=f)
if suite == 'updates':
    # Use one type identity for OtaAck in the board and local host.
    with Path('Cargo.toml').open('a') as manifest:
        print('\n[patch."https://github.com/hyperlapse122/even-realities.git"]', file=manifest)
        print('even-protocol = { path = "crates/even-protocol" }', file=manifest)
if suite in ('live', 'tools', 'contract', 'updates'):
    p = Path('crates/even-testing/Cargo.toml')
    local = Path('../../drivers/session').resolve()
    old = 'even-sdk = { path = "../even-sdk", features = ["renode-test-fixtures"] }'
    assert old in p.read_text()
    p.write_text(p.read_text().replace(old, 'even-sdk = { package = "glasses-session", features = ["renode-test-fixtures"], path = "' + str(local) + '" }'))

PY
cp ../../testing/g2-firmware/phone.rs crates/even-testing/tests/board.rs
echo 'include!("../../../board.rs");' >> crates/even-testing/tests/board.rs
case ${1:-contract} in
  contract) cargo test -p even-testing --test board -- dual_lens_contract --exact ;;
  displays) cargo test -p even-emulator-core --test renode_g2_display --test renode_g2_evenhub --test renode_g2_lens_input -- --test-threads=1 ;;
  ring) cargo test -p even-emulator-core --test renode_r1_board --test renode_r1_touch --test renode_r1_sensors -- --test-threads=1 ;;
  harness) cargo test -p even-emulator-core --lib harness:: ;;
  fixtures)
    cargo test -p even-protocol --test source_g2_firmware_pin --test source_r1_firmware_pin -- --include-ignored --test-threads=1
    cargo test -p even-emulator-core --test core -- --test-threads=1
    cargo test -p even-emulator-core --test g2_protocol -- ota_bundle_parse ota_shipped ota_latest a_test_report_names --test-threads=1 ;;
  host)
    cargo test -p even-emulator-core --lib -- --test-threads=1
    cargo test -p even-emulator-bridge --lib --test gatt_source_guards --test source_client_guards -- --test-threads=1 ;;
  tools)
    cargo test -p even-testing --test gomore_demo_source
    cargo test -p even-emulator-cli --test cli -- --test-threads=1 --skip doctor_reports_schema_and_scenarios
    cargo test -p even-emulator-core --test g2_protocol -- ota_efs_start_and_chunks --exact
    export EVEN_G2_SPEECH_PCM="$dir/synthetic.pcm"
    export EVEN_G2_SPEECH_PACKETS="$dir/mic.packets"
    python3 - <<'PY'
import math, os, struct
with open(os.environ["EVEN_G2_SPEECH_PCM"], "wb") as f:
    for i in range(16000):
        f.write(struct.pack("<h", int(9000 * math.sin(math.tau * i / 80))))
PY
    cargo test -p even-emulator-core --test renode_g2_dual -- --ignored --test-threads=1 ;;
  updates)
    export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
    export EVEN_G2_CAPTURE_INSTALL=1
    cargo test -p even-emulator-core --test r1_dfu -- --include-ignored --test-threads=1
    cargo test -p even-emulator-core --test g2_protocol -- ota_golden_envelopes_and_ack --exact
    cargo test -p even-emulator-bridge --test gatt_source_parity -- full_dfu_uuids_route_wire_and_notifications --include-ignored --exact
    cargo test -p even-emulator-bridge --test server -- renode_ota_routes_both_lenses_over_websocket --include-ignored --exact
    cargo test -p even-testing --test session -- fixture_ota_ --include-ignored --test-threads=1
    for suite in r1_dfu_faults r1_update g2_update; do
      cargo test -p even-testing --test "$suite" -- --include-ignored --test-threads=1
    done
    for suite in renode_r1_dfu renode_g2_ota; do
      cargo test -p even-emulator-core --test "$suite" -- --include-ignored --test-threads=1
    done
    cargo test -p even-testing --test session -- official_ota:: --include-ignored --test-threads=1 ;;
  live)
    export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
    cargo test -p even-testing --lib -- --test-threads=1
    failed=0
    while read -r suite; do
      cargo test -p even-testing --test "$suite" -- --include-ignored --test-threads=1 --skip official_ota:: --skip fixture_ota_ || failed=1
    done < ../../testing/live-suites.txt
    exit "$failed" ;;
  bridge)
    # The reference binary caches two different boards. Run each case in a fresh process.
    tests=$(cargo test -p even-emulator-bridge --test server -- --list --skip renode_ota_routes_both_lenses_over_websocket)
    names=$(printf '%s\n' "$tests" | sed -n 's/: test$//p')
    test "$(printf '%s\n' "$names" | wc -l)" -eq 17
    while read -r name; do
      cargo test -p even-emulator-bridge --test server -- "$name" --exact --test-threads=1
    done <<< "$names" ;;
  gatt)
    cargo test -p even-emulator-bridge --test gatt_source_parity -- --include-ignored --test-threads=1 --skip full_dfu_uuids_route_wire_and_notifications ;;
  wire) cargo test -p even-emulator-core --test wire_events -- --test-threads=1 ;;
  recovery) cargo test -p even-emulator-core --test renode_g2_recovery ;;
  boards)
    failed=0
    while read -r suite; do
      cargo test -p even-emulator-core --test "$suite" -- --test-threads=1 || failed=1
    done < ../../testing/board-suites.txt
    exit "$failed" ;;
  *) echo "Unknown firmware suite: $1" >&2; exit 2 ;;
esac
