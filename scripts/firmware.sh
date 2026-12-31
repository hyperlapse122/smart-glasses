#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
dir="$PWD/target/ref"
mkdir -p "$dir"
mkdir "$dir/running" || exit 1
trap 'rmdir "$dir/running"' EXIT
export EVEN_REQUIRE_RENODE=1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cd testing/firmware
case ${1:-contract} in
  contract) cargo test --locked -p even-testing --test board -- dual_lens_contract --exact ;;
  displays) cargo test --locked -p even-emulator-core --test renode_g2_display --test renode_g2_evenhub --test renode_g2_lens_input -- --test-threads=1 ;;
  ring) cargo test --locked -p even-emulator-core --test renode_r1_board --test renode_r1_touch --test renode_r1_sensors -- --test-threads=1 ;;
  harness) cargo test --locked -p even-emulator-core --lib harness:: ;;
  fixtures)
    cargo test --locked --manifest-path ../../Cargo.toml -p smart-glasses-even-protocol --test source_g2_firmware_pin --test source_r1_firmware_pin -- --include-ignored --test-threads=1
    cargo test --locked -p even-emulator-core --test core -- --test-threads=1
    cargo test --locked -p even-emulator-core --test g2_protocol -- ota_bundle_parse ota_shipped ota_latest a_test_report_names --test-threads=1 ;;
  host)
    cargo test --locked -p even-emulator-core --lib -- --test-threads=1
    cargo test --locked -p even-emulator-bridge --lib --test gatt_source_guards --test source_client_guards -- --test-threads=1 ;;
  tools)
    cargo test --locked -p even-testing --test gomore_demo_source
    cargo test --locked -p even-emulator-cli --test cli -- --test-threads=1
    cargo test --locked -p even-emulator-core --test g2_protocol -- ota_efs_start_and_chunks --exact
    export EVEN_G2_SPEECH_PCM="$dir/synthetic.pcm"
    export EVEN_G2_SPEECH_PACKETS="$dir/mic.packets"
    python3 - <<'PY'
import math, os, struct
with open(os.environ["EVEN_G2_SPEECH_PCM"], "wb") as f:
    for i in range(16000):
        f.write(struct.pack("<h", int(9000 * math.sin(math.tau * i / 80))))
PY
    cargo test --locked -p even-emulator-core --test renode_g2_dual -- --ignored --test-threads=1 ;;
  updates)
    export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
    export EVEN_G2_CAPTURE_INSTALL=1
    cargo test --locked -p even-emulator-core --test r1_dfu -- --include-ignored --test-threads=1
    cargo test --locked -p even-emulator-core --test g2_protocol -- ota_golden_envelopes_and_ack --exact
    cargo test --locked -p even-emulator-bridge --test gatt_source_parity -- full_dfu_uuids_route_wire_and_notifications --include-ignored --exact
    cargo test --locked -p even-emulator-bridge --test server -- renode_ota_routes_both_lenses_over_websocket --include-ignored --exact
    cargo test --locked -p even-testing --test session -- fixture_ota_ --include-ignored --test-threads=1
    for suite in r1_dfu_faults r1_update g2_update; do
      cargo test --locked -p even-testing --test "$suite" -- --include-ignored --test-threads=1
    done
    for suite in renode_r1_dfu renode_g2_ota; do
      cargo test --locked -p even-emulator-core --test "$suite" -- --include-ignored --test-threads=1
    done
    cargo test --locked -p even-testing --test session -- official_ota:: --include-ignored --test-threads=1 ;;
  live)
    export EVEN_FIRMWARE_CACHE="${EVEN_FIRMWARE_CACHE:-$HOME/.cache/odd-realities/firmware}"
    cargo test --locked -p even-testing --lib -- --test-threads=1
    failed=0
    while read -r suite; do
      cargo test --locked -p even-testing --test "$suite" -- --include-ignored --test-threads=1 --skip official_ota:: --skip fixture_ota_ || failed=1
    done < ../../testing/live-suites.txt
    exit "$failed" ;;
  bridge)
    # The reference binary caches two different boards. Run each case in a fresh process.
    tests=$(cargo test --locked -p even-emulator-bridge --test server -- --list --skip renode_ota_routes_both_lenses_over_websocket)
    names=$(printf '%s\n' "$tests" | sed -n 's/: test$//p')
    test "$(printf '%s\n' "$names" | wc -l)" -eq 17
    while read -r name; do
      cargo test --locked -p even-emulator-bridge --test server -- "$name" --exact --test-threads=1
    done <<< "$names" ;;
  gatt)
    cargo test --locked -p even-emulator-bridge --test gatt_source_parity -- --include-ignored --test-threads=1 --skip full_dfu_uuids_route_wire_and_notifications ;;
  wire) cargo test --locked -p even-emulator-core --test wire_events -- --test-threads=1 ;;
  recovery) cargo test --locked -p even-emulator-core --test renode_g2_recovery ;;
  boards)
    failed=0
    while read -r suite; do
      cargo test --locked -p even-emulator-core --test "$suite" -- --test-threads=1 || failed=1
    done < ../../testing/board-suites.txt
    exit "$failed" ;;
  *) echo "Unknown firmware suite: $1" >&2; exit 2 ;;
esac
