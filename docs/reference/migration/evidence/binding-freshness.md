> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# Host binding freshness

The pinned Vitest global setup checked the addon, CLI, build profile and stamped
inputs before running tests. To check a checkout's generated host bindings before
running SwiftPM or Gradle host tests, use the binding tool.

Run `bash tools/verify-host.sh` from a macOS checkout to enforce the preflight
before each suite and again after the final suite. Add `--debug` for debug builds.
This test entry point checks the binaries that the fixtures actually consume.
The standalone CLI has a separate Cargo build and is no longer loaded by the test SDK.

```sh
python3 tools/bindings.py host --check
python3 tools/bindings.py host --check --debug   # For a debug build
```

The check reads `target/binding-receipts/host.json` and exits with a nonzero status
if the receipt, profile, inputs or outputs differ. Rebuild with
`python3 tools/bindings.py host` and the matching profile flag.

The `host` and `all` builds write a receipt with checkout-relative input hashes
and output hashes. Inputs cover the host Rust crates, bindgen, shared Cargo files,
bundled scenarios, the embedded font and the Renode files selected by the build
script. The build compares the host inputs again before publication. Outputs cover
the Kotlin bindings and native library, plus the Swift bindings and XCFramework on
macOS. The existing publication step moves the receipt with the staged outputs.

Package staging checks the release receipt against the checkout and staged files
before copying any outputs. It compares both architecture resources in the Maven
host JAR and the generated Kotlin code in the sources JAR to the build receipt.
The packaged receipt is `host-build.json`.
Omit `source_root` to verify generated files without a checkout. Installed Swift
and JVM consumers still load the existing package formats without Python or Rust.

The checkout comparison is an explicit preflight. Direct SwiftPM and Gradle host
test invocations do not call it. The receipt tracks checkout bytes and the selected
profile. Compiler settings supplied outside the checkout and edits reverted during
the build are outside this comparison.

```sh
python3 -B -m unittest scripts.test_binding_inputs scripts.test_binding_stage
```
