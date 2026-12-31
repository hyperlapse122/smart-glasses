# Android verification

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `android/VERIFICATION.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## Archived results

These results are from 2026-12-30, on Pixel 9 Android 37 emulators driven from a Linux host. Every
run used the example app, the shared Rust session and the original firmware in Renode.

| Check | Result |
| --- | --- |
| All 154 original actions, live.py | 154 passed. Each pass needs the user action, the bridge frames, the firmware reply and the emulator state to agree. The evidence comes from several runs. An action that failed was fixed and run again, and a later failure would have removed an earlier pass. |
| Release APK, release.py | Passed with complete evidence. The checker rejected a copy with one screenshot removed. |
| Two emulators at once, parallel.py | Passed with four actions on each device. The full selection was run on one device only. |
| Instrumentation tests on a device | `ConsolePanelUiTest`, `FirmwarePanelUiTest`, `SpeechControlsUiTest`, `MockBindingsTest`, `RawHealthFilesTest` and `SecureGoMoreKeyStoreTest` passed, seven tests in all. |
| AI, microphone and device actions after the last microphone fix | All 29 passed again. Canceling offline pairing failed once in the filtered run, because the ring was already connected and pairing finished at once. It passed on its own, without a connected ring. |
| Kotlin firmware suite, `python3 tools/firmware_tests.py --logs NEW_FOLDER --suite kotlin` | 480 passed, none failed or skipped, in 4 min 33 s. It covers the SDK suite, the app suite in a desktop JVM and the mounted driver. An earlier run the same day failed one microphone capture test. The cause was not found, and four later runs passed. |
| Unit tests with Java 17, as in CI | The SDK and app suites passed without firmware. |

Physical Bluetooth is not covered. It is tracked in
[issue 1](https://github.com/hyperlapse122/even-realities/issues/1). AI, speech and health inference
use local demo providers in these runs, not a real external service.
