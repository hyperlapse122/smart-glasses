> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# Consumer scripts

The source map records the disposition of the five top-level scripts and the T3 worktree action from the pinned checkout.

## Protocol benchmark

Build a release benchmark worker for each revision you plan to compare. Both revisions need the same benchmark worker source, Rust toolchain and build profile. Keep the binaries at separate paths.

```sh
cargo build --offline --locked --release -p even-protocol --example bench-sdk
python3 tools/bench-sdk.py --current target/release/examples/bench-sdk > sdk-benchmark.json
python3 tools/bench-sdk.py --baseline /path/to/baseline/bench-sdk \
  --current target/release/examples/bench-sdk > sdk-comparison.json
```

The worker checks a reference CRC-16 value, fragments and reassembles multilingual notification JSON, decodes a fixed R1 gesture frame with both CRC checks, and round-trips text and end flags for Transcribe and Conversate. The runner starts a fresh process for each side on every round and alternates which side runs first. It records raw nanosecond samples and total payload bytes per workload. The default is five rounds with 500 warmups and 1,000 measured samples per workload. Any failed worker or malformed report fails the run. Compare two native release builds on the same host. The [firmware benchmark](../../emulator/benchmark.md) measures a different path.

## Local package consumers

Follow verify and install the local distribution for AAR, host JAR and XCFramework inspection, independent Android app and test APK assembly, SwiftPM consumer execution, and the Kotlin/JVM and Swift host suites. The package verifier reads the locally published Maven components and stages the SwiftPM packages. Archive checks and package assembly cover the package boundary. The Android and Apple platform tests cover Bluetooth state mapping, and the Android bond tests cover invalid addresses. Platform permission prompts and Bluetooth hardware checks need a platform run.

The staged distribution also supports a firmware-free smoke check on macOS with Xcode and Python. Use a distribution produced from the same revision so its embedded board definition matches the source file.

```sh
python3 tools/consumer-smoke.py --packages target/dist/packages
```

The check inspects the Swift host archive and both macOS libraries in the Maven host JAR for the embedded R1 board definition. It then builds a separate SwiftPM executable with just the copied local packages and system tools on its search path. The executable observes scan and stop effects, checks that the closed session rejects a new scan, and requires a fresh fixture to report `FirmwareUnavailable` with an empty firmware directory.

For the original live R1 discovery and connection scenario, supply matching, authorized R1 application and init files and a Renode executable.

```sh
python3 tools/consumer-smoke.py --packages target/dist/packages \
  --r1-app /path/to/application.bin --r1-dat /path/to/application.dat \
  --renode /path/to/renode
```

This adds a Swift host check that requires a firmware-backed Renode bridge, discovers the R1 over the SDK WebSocket transport, connects and disconnects, and closes the transport and fixture. The npm registry installation and dual Vitest/Bun test are specific to the retired JavaScript distribution. The TypeScript compiler, Expo export and autolinking, CocoaPods prebuild and the JavaScript transport's base64/subpath and configuration-error checks exercised that retired distribution's APIs. SwiftPM and Maven consume native products with their own link, build and error contracts. The temporary projects use local packages and require no registry credentials.

## T3 worktree action

Run **Check native tools** in T3 Code or run `mise run check-native-tools` in the checkout. The task prints the Cargo and Python versions. The original automatic `mise trust` and dependency installation configured the JavaScript workspace. Native development tools now follow the project-specific setup in the README.

## Verification

- The isolated offline, locked Rust release build passed. The protocol crate tests reported 148 passed and 3 ignored. Comparing that binary against itself exercised both process orders across five rounds and yielded 50,000 samples. This verifies the benchmark and comparison command. A performance change requires two distinct builds. A worker that returned no JSON failed the command.
- A read-only copy of the local staged distribution passed the board checks and the independent SwiftPM executable on macOS. A temporary copy of the Swift archive with the R1 definition removed failed at the board check. Passing only one live firmware option failed before the package checks.
- `mise run check-native-tools` passed with Cargo 1.100.1 and Python 3.14.11. The T3 action was checked in its configuration and its command was run in the checkout.
- The live R1 check compiled with the smoke executable. Live firmware, Gradle builds, Android instrumentation, platform simulator launches, Bluetooth hardware and registry publication were outside this verification run.

The subsequent standalone verification used an installed local package and the authorized R1 2.5.0.0005 application and init files. The Swift consumer passed the shutdown and missing-input checks and performed discovery, connection and disconnection through Renode. Its environment contained the system tools and Xcode. The JVM test from the published JAR also passed in the distribution verifier. The Android app and instrumentation APKs compiled separately. This run did not select an Android device.
