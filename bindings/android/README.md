# Android SDK and test tools

EvenRealities is an independent project. The Android Gradle build includes the
SDK in `sdk`, an Android test-control client in `testing`, and a JVM fixture in
`host-testing`. Use Gradle 8.13, JDK 17, and Android SDK and Build Tools 36.

Generate the Kotlin sources from locally built Rust dynamic libraries. This
example runs from the workspace root on macOS with the Cargo debug outputs in
`target/debug`.

```sh
python3 bindings/android/generate-kotlin.py target/debug/even-bindgen \
  target/debug/libeven_sdk.dylib target/dist/android/kotlin
python3 bindings/android/generate-kotlin.py target/debug/even-bindgen \
  target/debug/libeven_testing.dylib target/dist/host/kotlin
mkdir -p target/dist/android/jvm
cp target/debug/libeven_sdk.dylib target/dist/android/jvm/
cp target/debug/libeven_testing.dylib target/dist/host/
```

Use the host SDK library in `android/jvm` for Android JVM tests. Add each
NDK-built `libeven_sdk.so` to its ABI directory under `android/jniLibs` before
packaging the AAR. For a host fixture that supports both Intel and Arm Macs,
supply a universal `libeven_testing.dylib`. To override the distribution
directory, pass `-PnativeBindingsDir=/absolute/path` to Gradle.

Publish the SDKs to the local Maven repository, then verify the standalone
JVM consumer against the local fixture artifact.

```sh
gradle -p bindings/android :sdk:publishReleasePublicationToMavenRepository \
  :testing:publishReleasePublicationToMavenRepository \
  :host-testing:publishReleasePublicationToMavenRepository
gradle -p bindings/android/host-consumer test
```

The local Maven repository is `bindings/android/sdk/build/repo`. The packages
default to version `0.2.0`. Use `-PevenVersion` in both builds for a different
version, and `-PevenRepository` on the consumer to use another local repository.
The early binding and consumer checks can also run through the macOS native
reference runner's `android-host` and `android-consumer` suites.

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

`dev.h82.evenrealities:evenrealitieshosttesting:0.2.0` bundles a universal macOS native
library. Renode and the firmware images are external inputs. The fixture closes both emulator
and bridge when its scope ends:

```kotlin
EmulatorFixture("{\"g2DualFirmware\":true}").use { fixture ->
    val statusJson = fixture.command("status")
    val bridgeStartupJson = fixture.startBridge()
    // Use the generated URL and tokens in the instrumentation process.
}
```

The Android artifact `dev.h82.evenrealities:evenrealitiestesting:0.2.0` provides
`EmulatorControl` for a host fixture's control URL and token. Its blocking `command` method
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
`EVEN_LC3_FIXTURES`. Run `python3 bindings/android/test-tools/check-parity.py`
to check the Android action inventory against its pinned catalog.

[Source attribution and licenses](../apple/NOTICE)
