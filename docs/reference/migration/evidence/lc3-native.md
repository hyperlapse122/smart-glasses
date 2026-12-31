> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# LC3 SDK host evidence

Verified on macOS arm64 with the Apple Swift 6.4.4 toolchain and Zulu JDK 21.0.13. The SwiftPM tests import `EvenRealities` and link the macOS slice of `apple/Generated/EvenRealitiesCoreFFI.xcframework`. The Android Gradle unit tests use the SDK's generated Kotlin bindings and load `target/dist/android/jvm/libeven_sdk.dylib` through JNA.

| Command from the repository root | Result |
| --- | --- |
| `xcrun swift test --package-path apple --scratch-path /tmp/even-lc3-native-swift-xcode --filter Lc3SourceProbeTests` | 6 passed, 0 failures. |
| `ANDROID_HOME="$HOME/Library/Android/sdk" ./android/gradlew -p android --offline --max-workers=2 :sdk:testDebugUnitTest --tests dev.h82.evenrealities.Lc3SourceProbeTest` | 6 passed, 0 failures or skips. |

Both suites read the three JSON files in `crates/even-lc3/fixtures`. All three files matched the copy in `packages/lc3/fixtures` byte for byte. The tests decode the full 204-byte and 205-byte packets, the 200-byte stream without a metadata trailer, and the full packet loss concealment (PLC) fixture. They check all five 320-byte PCM frame digests and statuses, the successful and concealed frame counts, and exact raw, stream and trailer bytes.

| Input | Expected PCM SHA-256 |
| --- | --- |
| Valid 204-byte and 205-byte packets and the 200-byte stream | `b9c4867731fcabf2be4bea2b8605a2e3f73fe0a02d206ac76fe2e8401530e492` |
| PLC packet | `e61f41d57db208c5f92a35c4ce7198570924a3fc87eeba83441fceee5d6a2865` |

Both bindings return codec error 4 for 0, 199, 203, 206 and 1000 bytes. A valid decode after these errors yields the pinned PCM. Both bindings also decode a valid packet after PLC and restore the pinned PCM and packet metrics on reset. The concurrency tests make 25 calls from each of four workers. With a shared decoder, they verify each returned packet and compare PCM after reset. With separate decoders, they compare each reset and decode against the pinned PCM.

## Pinned source replacements

Paths in the first column are relative to the pinned repository.

| Pinned source | Replacement and evidence |
| --- | --- |
| `packages/lc3/probes/ios/main.swift` | Removed the obsolete copy at `crates/even-lc3/probes/ios/main.swift`. Swift SDK tests replace the `EvenLc3Core` CLI with SwiftPM assertions for packet decode, typed errors, reset and concurrency. They also verify that a stopped SDK microphone stream rejects packets across repeated stops and after a fresh stream has decoded the same packet. |
| `packages/lc3/probes/ios/BridgingHeader.h` | Removed the obsolete copy at `crates/even-lc3/probes/ios/BridgingHeader.h`. Its sole include, `even_lc3.h`, supported direct C calls from the old CLI. The SwiftPM tests use the generated Swift binding and exercise the 1000-byte error with an actual 1000-byte input. |
| `packages/lc3/android/src/androidTest/java/expo/modules/evenlc3/EvenLc3Instrumentation.kt` | Kotlin SDK tests replace the decode, typed length error, reset, close and reopen, and concurrent-call assertions for the JVM binding. They check that a closed decoder rejects reset and decode and stays closed after another decoder has opened. Android instrumentation remains unverified. |
| `packages/lc3/scripts/verify-lc3.mjs` | These two SDK suites cover the synthetic fixture PCM, packet metrics, error, recovery and concurrency assertions at the language binding boundaries. The existing [host evidence](lc3-host.md) records fixture regeneration, the planted digest failure control and the C and Rust checks for raw handle identity, stale and malformed handles, invalid native configuration and the native handle limit. |

## Remaining gaps

The host runs leave iOS simulator execution, iOS simulator and device architecture builds, Android APK and native ABI loading, Android instrumentation, and mobile firmware speech replay unverified. They use only the pinned synthetic JSON fixtures. The old flags, probe JSON output and Expo registration checks belong to the retired runners. Neither SDK exposes caller-supplied numeric handles or decoder configuration through these APIs. Swift tests the public microphone stream stop and reopen behavior. Swift object deinitialization and release of its native handle were not independently measured.
