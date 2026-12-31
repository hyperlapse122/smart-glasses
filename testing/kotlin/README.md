# Kotlin test clients

Run `testing/run.sh bindings` to generate Kotlin and Swift from the same
Rust app crate and exercise both device configurations.

## Test the Android adapters on the JVM

Use JDK 21, Python 3.11 or later, Rust and Android SDK Platform 36.
Set `ANDROID_HOME` to the SDK directory. From the repository root, run

```sh
python3 testing/kotlin/test-tools/run-jvm.py
```

This builds the local session library, generates Kotlin, compiles the
retained SDK, control client and tests, then runs JUnit. The runner checks
Maven Central downloads against [jvm.lock](test-tools/jvm.lock) and caches
them under Cargo's target directory. Use `--offline` after the first build.
The Android platform JAR supplies compile-time types. These host tests
do not exercise Bluetooth on an Android device.

By default the runner ignores private test inputs. To include the file-based
update tests, point `EVEN_TEST_G2_BUNDLE` to the 2.5.1.12 bundle and
`EVEN_TEST_R1_INIT` and `EVEN_TEST_R1_APPLICATION` to the 2.5.1.0007 DAT
and BIN files. Pass `--fixtures` to require those files. Tests that need
a live bridge still report a skip.

## Run the live SDK tests

Follow the [firmware setup](../../docs/firmware.md), then run

```sh
bash scripts/native-reference.sh list android-live
bash scripts/native-reference.sh run android-live
```

Each method in a test class with `Renode` in its name gets a new test host.
A missing prerequisite or skipped method fails the live run.
The separate `android-host` and `android-consumer` suites check the fixture
and its packaged native library.

## Use the retained adapters

A consumer supplies the requested Bluetooth permissions before scanning and owns the session:

```kotlin
val even = EvenRealities(AndroidBleTransport(context))
// Observe even.snapshot, even.error and even.events in a lifecycle-aware coroutine.
even.startScan()
// Choose a device from even.snapshot.value.devices and connect its role and deviceId.
// Call even.close() when the session is no longer needed.
```

To connect the firmware emulator, use `EvenRealities(EmulatorGattTransport(url, token))`.
The bridge requires a token or pairing code and reports only a Renode firmware backend.
Supply the token at runtime.

The [host fixture](host-testing) loads the local native library for the
current host. Supply Renode and the firmware images separately. Leaving
the fixture scope closes the emulator and bridge.

```kotlin
EmulatorFixture("{\"g2DualFirmware\":true}").use { fixture ->
    val statusJson = fixture.command("status")
    val bridgeStartupJson = fixture.startBridge()
    // Use the generated URL and tokens in the instrumentation process.
}
```

The [control client](testing) provides `EmulatorControl` for a host
fixture's control URL and token. Its blocking `command` method
returns JSON text and must run off the main thread.

Settings actions submitted through `performAction` or `submitAction` are queued in order.
Submission means accepted, not acknowledged by the glasses. Observe `deviceSettings.pending`
and the final settings/error state to determine when a batch settles. On failure the remaining
queued settings requests are discarded. Other action types retain their existing semantics.

Android OS bond removal waits for the matching `BOND_NONE` broadcast before the SDK reports
success, with a 25-second timeout. Some Android builds may restrict the platform's bond-removal
method; that condition is reported as an error. Hardware pairing and removal remain unverified.

Use `applySetting(actionId, payloadJson)` when a caller needs that individual G2 setting's firmware
acknowledgement; it returns a `SettingAcknowledgement`, including rejection or timeout details.
Cancelling the coroutine cancels its pending ticket. A GATT write already dispatched cannot be
recalled, and a later response can still update the shared device state.

For direct emulator GATT work, `EmulatorGattTransport.connectionHandle(peer)` returns a view of
one connected generation. Its notification flow has no replay; after an explicit disconnect,
writes fail with `disconnected`, after replacement they fail with `stale_connection`, and after
transport shutdown they fail with `transport_disposed`. The role-based companion session remains
the primary API. Handles for the same connection share a FIFO with one active and up to 32
waiting operations; further calls fail with `queue_overflow`. Cancelling a waiting call removes it;
a request already sent remains in flight until its reply, timeout, or disconnection before the next
operation starts. Direct handle operations do not share the companion session's GATT operation
queue; avoid issuing them concurrently with session operations on the same connection.

`EvenRealities.readCharacteristic(role, uuid)`, `requestMtu(role, mtu)`, and
`discoveredGatt(role)` use the current session link. Read and MTU requests share the same
bounded per-role queue as writes. The transport checks characteristic readability; a successful
MTU request returns and records the negotiated value, which may differ from the requested one.
The inventory is available only when the transport can provide a discovered profile.
`sessionDiagnostics` exposes a bounded set of session labels and metadata with payloads redacted.

`clearFirmwareState()` cancels and clears the G2 firmware state and retires the R1 update active
when the reset begins. A later R1 update is not cancelled by the earlier reset and waits for the
previous update's transport cleanup before starting. Ordinary session disconnect does not cancel
a separate R1 firmware update.

After a dedicated G2 firmware installation, `reconnectG2AndVerifyInstallation()` reconnects the
same left and right peers that were ready when the update started, then requests a fresh
right-lens settings report. It returns the Rust SDK's installation result: accepted, unavailable,
mismatch, or confirmed. Keep both lenses connected and authenticated before starting a dedicated
update so their identities can be retained. A failed or cancelled readback does not confirm the
installed version.

The LC3 tests use `crates/audio/fixtures` or the absolute path set by
`EVEN_LC3_FIXTURES`. Run `python3 testing/kotlin/test-tools/check-parity.py`
to check the Android action inventory against its pinned catalog.

[Source attribution and licenses](../swift/NOTICE)
