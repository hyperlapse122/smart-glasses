# Workspace and CI

The layout follows recorders at `f71e626`.

| Area | smart-glasses | Reason for differences |
| --- | --- | --- |
| crates | Common API, drivers, protocol, audio and session | One G2 session coordinates multiple bonded links. |
| testing | Tutorial app crate, simulators, contract and host tests | The app and firmware harness each own a lockfile. The app cannot enable binding generator features in the library workspace. |
| [testing/even-testkit](../testing/even-testkit/README.md) | Test helpers for display, input and host sessions | The simulator uses the codec. The test kit connects it to the SDK and owns each test's virtual clock. |
| examples | Rust entry point and the [Swift](swift.md) and [Kotlin](kotlin.md) tutorial programs | CI extracts both native programs directly from the tutorials. Sample app screens are outside scope. |
| testing/swift and testing/kotlin | Native test clients | `testing/run.sh bindings` generates both languages from one app crate. Only Rust crates are distribution units. |
| docs | Guides, migration ledger and [historical reference](reference/README.md) | The reference retains separate licenses and original results. |
| Toolchain | Rust 1.101.0 and Apple clang | The LC3 codec includes C sources. |
| CI | Formatting, Clippy, documentation, repository inventory, tests, mobile builds, bindings and emulator compilation | The simulator suite runs 20 times offline after fetching dependencies. Firmware execution needs private inputs and a serialized runner. |
| Distribution | [Rust release workflow](maintenance.md) | One release-plz proposal covers six crates. Swift and Kotlin are binding checks only. No mirror runs. |

Run `python3 scripts/check.py` for the default suite and
`python3 scripts/mutation.py` to verify that the contracts catch a missing
tap or ring status, incorrect setting echoes and readbacks, and settings
lost on reconnect. See
[firmware verification](firmware.md) for opt-in tests.

The test job checks the common API and dependency rules before fetching crates.
It then runs the same default suite offline as the local check script.
The root test job runs on Linux to exercise the POSIX monitor and filesystem
cases. Apple and Android targets have separate builds. The binding job runs
on macOS. The checked examples are headless. The firmware workspace has
its own build job and lockfile so the default suite needs no board runtime.
