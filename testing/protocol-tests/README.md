# Portable protocol tests

This workspace package adapts tests from EvenRealities revision
`09bc6bb882c6cb784ed14bacde525220381fe07a`. It pins `even-protocol` to the
same revision. See [NOTICE](NOTICE), [LICENSE](LICENSE), and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for upstream attribution and
terms.

Run `cargo test --locked -p protocol-tests` from the repository root.

Schema tests use the bundled independent definitions and an inline toy
definition for integer signedness. Service tests that use the dependency's
global schema reject an external schema override. The suite uses inline
synthetic data and runs without a device or emulator.

## Omitted tests

| Upstream test file | Test | Reason |
| --- | --- | --- |
| `core.rs` | `schema_has_all_messages_and_auth_vector` | Counts entries in the app-derived schema. Independent encoding coverage is in `auth_vector_matches_sdk_codec` with synthetic input. |
| `core.rs` | `canvas_png_and_4bpp` | Exercises emulator canvas rendering and PNG output. |
| `core.rs` | `event_log_limit_and_sequence` | Exercises emulator event-log retention and sequence numbers. |
| `core.rs` | `missing_firmware_is_explicit` | Exercises emulator firmware lookup, including missing-file diagnostics. |
| `core.rs` | `explicit_firmware_directory_picks_the_newest_versioned_g2_bundle` | Tests version selection and override precedence for a local firmware directory. |
| `core.rs` | `firmware_cache_supplies_newest_version_only_when_nothing_is_named` | Tests firmware-cache selection and emulator diagnostics. |
| `core.rs` | `doctor_report_sees_loaded_schema_and_scenarios` | Exercises emulator diagnostics, scenarios, and the external schema override. |
| `g2_protocol.rs` | `ota_golden_envelopes_and_ack` | Tests firmware-update envelopes and acknowledgments. |
| `g2_protocol.rs` | `ota_bundle_parse_verify_extract_and_tamper` | Constructs, validates, extracts, and modifies a synthetic firmware-update bundle. |
| `g2_protocol.rs` | `ota_efs_start_and_chunks` | Tests firmware-update file transfer setup and chunking. |
| `g2_protocol.rs` | `ota_shipped_bundle_inspect_and_extract_main` | Opens a shipped firmware bundle and extracts its main image. |
| `g2_protocol.rs` | `ota_latest_and_previous_bundle_pins_are_version_specific` | Depends on current and previous firmware bundles and their version pins. |
| `g2_protocol.rs` | `full_research_schema_covers_all_original_messages` | Counts entries in the app-derived schema. |
| `g2_protocol.rs` | `a_test_report_names_the_firmware_version_that_runs` | Tests firmware identity reporting and main-image selection in the emulator. |
| `source_hub.rs` | `original_evenhub_packets_and_events` | Replays fixtures captured from the vendor's EvenHub test methods. |

## Adapted assertions

- The G2 image tests use the public `g2::image` API for BMP bytes, tiles, and
  fragments. BMP decoding, gray-buffer conversion, and stateful image
  reconstruction belong to the emulator. The fragment test checks offsets
  and reconstructs the original bytes by joining the emitted chunks.
- `services_catalog_and_helpers` checks the non-update service entries and
  their lookups. The exhaustive inventory size and the OTA and EFS entries
  are outside this suite.
- The G2 frame golden, independent authentication and settings examples,
  and the R1 fixed and legacy frame examples use synthetic input values.
  R1 fixed-frame coverage includes acknowledgment handling with a synthetic
  payload.

The monitor tests use loopback TCP and no Renode process. The interrupted
read regression runs on Linux only. It suspends its own test process
briefly to reproduce a Linux socket timeout interrupted by SIGCONT.
The implementation comes from the pinned core with its error import
redirected to even-protocol.
