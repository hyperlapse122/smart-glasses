# Apple verification

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `apple/VERIFICATION.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

The SDK and test packages use locally generated UniFFI bindings and binary
artifacts. Generate the Apple and host artifacts before running these checks.

```sh
python3 tools/bindings.py apple
python3 tools/bindings.py host
xcrun swift test --package-path apple
xcrun swift test --package-path apple/ExampleData
xcrun swift test --package-path apple/HostTesting
xcrun swift run --package-path apple/Consumer
cd apple/Example
xcodegen generate
xcodebuild -project EvenRealitiesExample.xcodeproj \
  -scheme EvenRealitiesExample -configuration Debug -sdk iphonesimulator \
  -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO build
```

## Archived results

Checked on 2026-12-30 with Xcode 27.3, Swift 6.4.4, Rust 1.100.1 and Renode 1.17.1, on an iPhone 18 Pro simulator with iOS 27.3. No physical glasses or ring took part.

These ran on `2fac98d` or `018e273`. Both have the same SDK and app sources as `0e91e45`:

| Command | Result |
| --- | --- |
| `python3 tools/bindings.py apple`, `host` and `android` | exit 0 |
| `xcrun swift run --package-path apple/Consumer` | exit 0 |
| `xcodebuild … -configuration Debug -sdk iphonesimulator … build` | exit 0 |
| `xcodebuild … -configuration Release -destination 'generic/platform=iOS' … build` | exit 0 |
| `python3 tools/parity/release.py ios --udid …` | exit 0: 7 UI tests passed against real firmware, 0 failed, 0 skipped |
| The same with `--plant-failure` | exit 1, from the planted failure alone; the other 6 tests passed |
| `bash tools/verify-host.sh` | exit 0: 14 Swift host tests passed |
| `python3 tools/packages.py --verify` | exit 0: 14 Swift host tests passed; clean Swift and Gradle consumers built |
| `python3 tools/firmware_tests.py --suite swift --only testDedicatedG2Install --host tools/remote-test-host …` | 1 passed in 2,819 s: the complete G2 2.5.1.12 install and the installed version |
| `xcrun swift test --package-path apple` and `apple/ExampleData` | 233 passed, 0 failed. 21 tests that need firmware were skipped; the next row and the G2 install cover 15 of them |
| `python3 tools/firmware_tests.py --suite swift --only R1FirmwareInstallTests …` | 14 passed |
| App unit tests, without the voice tests | 70 passed, and `BridgeControlTests` passed with a host |
| `EvenAiVoiceTests`, each with a new host | 3 passed |
| App UI tests `ActionCatalogUITests` and `ConnectionSwitchUITests` | 6 passed |
| Four tests of `DeviceFlowsUITests`: a lost device, tabs, delegated actions, and an action from each tab | 4 passed |

`packages.py --verify` needs all bindings and the three Maven components first: `./gradlew :sdk:publish :testing:publish :host-testing:publish` in `android`. Otherwise it refuses the stale library.

The whole suite then ran once from start to end on `1f03c55`, on an iPhone 17 simulator with iOS 27.3: `python3 tools/firmware_tests.py --suite swift --host … --udid … --jobs 2 --logs …`. **382 passed, 0 failed, 1 not run.** The firmware hosts ran on a Linux computer through `tools/remote-test-host`, started by a wrapper that waits for a free host. The HostTesting package ran Renode on the Mac.

| Part | Passed |
| --- | --- |
| Swift SDK, with the complete G2 install (1,016 s) and the live R1 transfer (319 s) | 173 |
| `ExampleData` | 83 |
| `HostTesting` | 14 |
| `DocumentParityHost` | 6 |
| App unit tests | 74 |
| App voice tests, each with a new host | 3 |
| App UI tests | 29 |

The sources changed after that run. These ran on `4feece6`, and the complete suite has not been repeated there:

| Part | Result |
| --- | --- |
| Swift SDK, without `R1FirmwareInstallTests` | 154 passed, 7 skipped, 0 failed |
| `ExampleData` | 83 passed |
| App unit tests | 66 passed, 11 skipped, 0 failed |
| The ring update UI test with real firmware | Passed. It also checks that ring connections and offline pairing wait for the update. |
| All 154 actions in one run | Stopped by request after 27 passed and none failed. 127 were not run, so it does not count as a complete run. The action ledger combines earlier runs. |

`MatrixDriverTests` is the test not run in the complete suite. It is a driver for `tools/parity/live.py`. No test records real audio from the phone's microphone. apple-mac.tsv names the commit at which each migrated test passed.

An app must be signed, at least ad hoc with `CODE_SIGN_IDENTITY=-`, to use the simulator's Keychain. An unsigned app forgets the chosen emulator.
