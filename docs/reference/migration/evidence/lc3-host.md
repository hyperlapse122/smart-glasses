> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# LC3 migration host evidence

Verified on Darwin arm64 with Rust 1.100.1, the local offline Cargo cache, and the pinned previous package at `packages/lc3`.

The host checks compile the existing C generator and probe, then link both against the archive from `even-lc3/build.rs`. Regeneration uses the deterministic integer test signal in the supplied C generator and an all-`0xff` packet for packet loss concealment (PLC). It requires no recordings, media downloads, or firmware. The checked-in fixtures and license files were retained. The generated JSON retains the original generator's provenance field. The comparison checks every field and ignores formatting and key order.

| Command | Result |
| --- | --- |
| `cargo test --locked -p even-lc3` | 8 passed. One opt-in generation test was skipped by default. |
| `EVEN_LC3_FIXTURE_OUT="$output_dir" cargo test --locked -p even-lc3 --test native_fixtures regenerate_fixture_json -- --ignored --exact` | 1 passed. The three generated JSON files matched the checked-in values. Pass a path to a new directory under an existing parent. |
| `PLANT_FAILURE=1 cargo test --locked -p even-lc3 --test native_fixtures host_probe_matches_pinned_pcm_and_native_contract -- --exact` | Expected exit 101 at `valid204: PCM digest` with the planted all-`f` digest. |
| `cargo test --locked -p even-sdk --lib lc3::stream_tests` | 3 passed. |
| `cargo test --locked -p even-sdk --test even_ai_source` | 3 passed. |


The native probe matched the 204- and 205-byte fixture PCM SHA-256 `b9c4867731fcabf2be4bea2b8605a2e3f73fe0a02d206ac76fe2e8401530e492` and the PLC PCM SHA-256 `e61f41d57db208c5f92a35c4ce7198570924a3fc87eeba83441fceee5d6a2865`. It checked each frame digest, exact packet boundaries, native status and frame counts, malformed configuration and lengths, stale handles, the 16-handle limit, reset, recovery from invalid lengths and PLC, and concurrent calls. For concurrent calls sharing one handle it checks successful calls and PCM equality after reset. It checks each decode against the baseline when using distinct handles reset before each call.

The old optional Expo module lookup and React Native platform filter had their own test at `packages/lc3/tests/even-lc3.test.ts:84`. The SDK links the codec. Its `AudioError::Unavailable` represents a failed mutex lock, so it supplies no replacement assertion for Expo lookup. The portable module lookup has been retired. Its original assertion is not counted as a native test pass.

[SwiftPM and Kotlin/JVM probes](lc3-native.md) exercise the public SDK with these fixtures. The legacy standalone Swift wrapper and its bridging header have been removed. Mobile execution and firmware speech replay remain separate checks.
