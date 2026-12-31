# Running the firmware reference tests

Different hosts can run Renode tests in parallel. On each host, run one
session at a time and wait for all of its device processes to exit before
starting the next session there. A session can start one Renode process
per device. Use a single runner account on each machine so both scripts
share the same lock across checkouts. The GitHub workflow still serializes
scheduled and manual runs.

Use one dedicated macOS runner with Renode, Xcode, Python 3.11 or later,
Rust, JDK 21, Kotlin, Android SDK Platform 36 and the dependency caches listed by
`scripts/native-reference.sh --help`. Set `ANDROID_HOME` to the Android SDK directory. The local Rust workspace uses its own lockfile.
The tests do not download release files. The bridge suite needs a local
network interface with a non-loopback IPv4 address. The reference job
fails when that prerequisite is missing.

To check the bundled schema and scenarios without starting a board,
run `testing/firmware/bin/even-emu doctor`. The launcher uses Cargo's
target directory. Set `EVEN_EMU_BIN` to use an existing executable.
The benchmark and remote host scripts honor `CARGO_TARGET_DIR`.
Run the local host lifecycle tests with
`python3 -m unittest discover -s testing/firmware/tools -v`.
They use a stand-in process and require no device files.

The ordinary CI job also runs the emulator's codecs, independent schema,
image reconstruction and synthetic update tests. Run the same tests with

```sh
cargo test --locked --manifest-path testing/firmware/Cargo.toml -p even-emulator-core \
    --test core --test independent_schema --test g2_protocol --test r1_frame --test r1_dfu
```

The four official-file cases report as ignored here. The `fixtures` suite
requires the files and runs those cases.

Set `EVEN_FIRMWARE_CACHE` to a private directory. The default is
`$HOME/.cache/odd-realities/firmware`. Supply these files under that root.

| Device | Release | Files |
| --- | --- | --- |
| g2 | 2.4.1.4, 2.5.0.14 and 2.5.1.12 | bundle.bin |
| r1 | 2.5.0.0005 and 2.5.1.0007 | application.bin, application.dat and source.zip |

Use the original ZIPs. Repacking extracted files changes their hash.

## Check the fixtures

Run `cargo test --locked -p g2-simulator -p even-testkit` for both software
contracts. The firmware comparison needs only three files under
`EVEN_FIRMWARE_CACHE`.

```text
g2/2.5.0.14/bundle.bin
r1/2.5.0.0005/application.bin
r1/2.5.0.0005/application.dat
```

Unset `EVEN_G2_BOOT` and `EVEN_G2_MAIN` before running
`bash scripts/firmware.sh contract`. The tests check the file hashes and
stage each board in a fresh temporary directory. Missing or altered files
fail before boot. Both tests require the Renode backend.

The first contract exercises the tutorial page and taps. The second
runs the same session scenario on the [in-memory peers](../testing/even-testkit/README.md)
and on two G2 boards and an R1. It checks the GATT exchanges and compares
session observations, including all 99 brightness echoes and readbacks.
See the [comparison rules](design.md#test-the-host-session) for which
fields must match. The manual and scheduled firmware job runs both.

## Additional suites

The optional arguments select additional suites.

| Command argument | Evidence |
| --- | --- |
| displays, ring, boards | Board and peripheral behavior |
| host, fixtures | Host helper tests and local release validation |
| bridge, gatt | Transport server and peer routing |
| live | Local host session against the pinned board |
| updates | G2 installation, R1 DFU, recovery, boot and storage verification |
| tools | CLI, synthetic audio and offline health checks |
| scenarios | CLI inspection of G2 and R1 files, a G2 message and six bundled Renode scenarios |

The scenario suite checks every report and removes its private output on
success. If a scenario fails, the runner prints a local evidence path.
That folder may contain lens images. Keep it private and delete it after
diagnosis.

On macOS, `bash scripts/native-reference.sh list` builds and lists all the
native reference tests. Use `run` in place of `list` to execute them.
The Swift host package and live installations require macOS. The
[Swift SDK suite](../testing/swift/README.md) can run on macOS without
private inputs. The [Kotlin adapter tests](../testing/kotlin/README.md)
also run without Renode.

Both Linux and macOS can run the Kotlin firmware clients with JDK 21,
Kotlin, JNA, JUnit 4 and Hamcrest. Use the paths in
`scripts/native-reference.sh --help` to override the local Gradle cache.
The host suite exercises the bridge, clock and fixture lifecycle. The
consumer loads the native library from a temporary JAR for the host CPU.

```sh
bash scripts/native-reference.sh list android-host
bash scripts/native-reference.sh run android-host
bash scripts/native-reference.sh run android-consumer
bash scripts/native-reference.sh list android-live
bash scripts/native-reference.sh run android-live
```

The live Android SDK suite starts a fresh private host for each JUnit method.
The tests cover concurrent settings, three active peers, microphone capture
and unpairing each device type. A skipped live test fails the command.
The host sends connection details directly to the runner. Keep its startup
line out of logs.

The scripts hold an advisory lock on `~/.cache/smart-glasses/firmware.lock`
until the session exits. The file can remain after a run. Do not delete
it to start a second session. Direct Cargo invocations do not acquire
the lock. Keep private test outputs under the target directory and out of
CI artifacts.

For updates, install uv and make littlefs-python 0.19.2 available to
the pinned storage verifier. The board runner enables capture in the
temporary test workspace. The default G2 upgrade goes from 2.4.1.4 to
2.5.0.14. Set `EVEN_TEST_G2_TARGET=2.5.1.12` to test the next upgrade.
The Apple live suite enables both installation tests. It uses the
reference client. The Rust host tests use the local session.

Run the tests that need private release files without starting Renode
by setting `EVEN_FIRMWARE_CACHE` to the absolute cache path and running
`cargo test --locked -p smart-glasses-even-session -p session-tests -- --ignored --test-threads=1`.

## Verify the microphone with synthetic speech

Use one to four seconds of synthetic English speech in signed 16-bit
little-endian mono PCM at 16 kHz. Keep the input, packets, and decoded
audio in a private temporary directory. Both output files must be new.
The commands below assume the input is `target/input.pcm`.

```sh
EVEN_G2_SPEECH_PCM="$PWD/target/input.pcm" \
EVEN_G2_SPEECH_PACKETS="$PWD/target/mic.packets" \
    bash scripts/firmware.sh speech
uv run scripts/lc3-speech-check.py target/input.pcm target/mic.packets \
    target/decoded.wav --phrase "The quick brown fox jumps over the lazy dog" \
    --model /path/to/local/faster-whisper-model
```

The board test injects the PCM and verifies the ordered notifications.
The checker compiles the local C decoder, rejects incomplete or concealed
frames, and requires a waveform correlation of at least 0.90. Both
transcripts must match the supplied phrase. The model stays local.
The ordinary workspace and firmware contract tests need no speech model.
