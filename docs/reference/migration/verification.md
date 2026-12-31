# Verification record

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/verification.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

## How to interpret this import

The migration is **incomplete**. Run `python3 tools/migration.py` for consistency checks. Run `python3 tools/migration.py --require-complete` to check incomplete files, test declarations and application actions. The command currently exits 1. The checks below do not waive those gaps. A declaration can contain several parameterized cases. Historical records, navigation IDs, protocol-level tests and exercised UI operations answer different questions.

| Check | Observed result and scope |
| --- | --- |
| Pinned import | All 938 blobs matched their Git IDs. Files preserves every source name, mode, ID, decision and destination. Both native catalogs have the 43 paths and 154 action IDs. |
| Standalone distribution | Builder checks archive contents and installs from a temporary copy. The host tests require a separate Renode executable and firmware cache. The Android JVM native host and macOS Swift host were run on Apple Silicon. Intel host slices are built, their execution is unverified. |
| Framework removal | Cargo dependency checks exclude the host engine, GPUI, test bindings and N-API from the mobile SDK. Historical text includes retired technologies for provenance. |
| Native applications | Read [Android verification](../bindings/android/VERIFICATION.md) and [iOS verification](../bindings/apple/VERIFICATION.md) alongside the Android action ledger and Swift action ledger. Both ledgers list all 154 original actions as exercised, with the screen, the bridge frames, the firmware reply and the emulator state compared for each. The new identifiers are checked independently. |
| Firmware | Scenario evidence lists the firmware hashes and the successful steps for each scenario. Generate it from six fresh report directories using `python3 scripts/emulator/scenario-evidence.py target/evidence/scenarios --compare docs/migration/evidence/scenarios.json`. The baseline was extended only after replaying the prior G2 release. R1 sleep now uses an isolated ring when the cache supplies the firmware. Explicit inputs remain under caller control. |
| Firmware fixture tests | `cargo test --locked -p even-testing --test fixtures -- --include-ignored` passed six tests. They include screenshot changes and G2 auth, two versions of R1 health requests including expected silence, and injected wear, sleep, vitals and step reports. |
| Shared session | `cargo test --locked -p even-testing --test session -- --ignored` passed. Two generations of three peers reached ready. The first exchange checked authenticated firmware, role, both clocks, three setting writes and matching echoes. Rejection tests removed specific wire events, supplied a wrong backend and damaged a frame. A second run also transferred a multi-frame notification whitelist through the SDK and checked successful START, DATA and RESULT replies from the right lens. |
| Test host | `cargo test --locked -p even-testing --test host -- --ignored` passed. A real subprocess served raw WebSocket scans, connections and subscriptions, handled SIGINT and SIGTERM and wrote credential-free evidence. |
| GPUI | The driver captured Device, 2x zoom, Events, Protocol Console, Logs, Inspector and Scenarios after moving the assets. The wall-clock pacing test failed during concurrent Renode work and passed in isolation and during a serial repeat. The virtual-time test also failed during a run with multiple active Renode processes. Both tests later passed in isolation and in a serial workspace library and binary run. Their time limits were unchanged. |
| Previous runs | The original two-board R1 health run exceeded the scenario deadline. A workspace test with the old paths was interrupted after 228 earlier passes and 27 ignores. Neither counts as a passing workspace run. |

Three `renode_g2_files` tests were deliberately run without the external schema. All three timed out waiting for a settings report. The previous service encoder silently returned an empty payload without that schema. Typed service definitions now encode and parse settings, reports, explicit zeroes, and acknowledgements from the independent numeric builders. After the repair, all three passed with the independent schema, including a 244-byte write, good and damaged uploads, queued settings requests, a restart and a reset. They now run by default. Generic requests for absent schemas remain errors.

## What these results do not prove

* Hardware-specific behavior. [Physical BLE validation](physical-ble.md) is tracked in [issue 1](https://github.com/hyperlapse122/even-realities/issues/1).
* AI, speech and health inference with an external service. The app runs used local demo providers, which are chosen explicitly. They never supply firmware replies.
* Audio from a real phone microphone. The tests feed recorded samples on both platforms.
* An R1 update of a physical ring. The bootloader part is a model, as in the original. The application firmware before and after the update is real.
* Intel Macs. The host slices are built for them, but nothing was run on one.
