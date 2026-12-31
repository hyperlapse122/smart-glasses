# Android SDK and test tools

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `android/README.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

EvenRealities is an independent, unofficial project and is not affiliated with Even Realities.
The Android SDK lives in `sdk`. `testing` provides the Android test-control client and
`host-testing` provides the host-side Kotlin/JVM fixture. The native example app lives in `app`.
The feature and verification status is in [VERIFICATION.md](VERIFICATION.md).

Generate the native libraries and Kotlin bindings with the repository's build tooling, then run:

```sh
./gradlew :sdk:publishReleasePublicationToMavenRepository \
  :testing:publishReleasePublicationToMavenRepository \
  :host-testing:publishReleasePublicationToMavenRepository
./gradlew :app:assembleDebug :app:assembleDebugAndroidTest
```

The `0.2.0` SDK artifact is `dev.h82.evenrealities:evenrealities`. In a consumer's Gradle
settings, add the local Maven repository, then add the dependency:

```kotlin
// settings.gradle.kts
dependencyResolutionManagement {
    repositories { maven { url = uri("/absolute/path/to/android/sdk/build/repo") }; google(); mavenCentral() }
}

// app/build.gradle.kts
dependencies { implementation("dev.h82.evenrealities:evenrealities:0.2.0") }
```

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
The token is sensitive and should be supplied at runtime. The example app has a connection
screen for selecting Bluetooth or entering the bridge URL and token.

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
returns JSON text and must run off the main thread. The debug-only TestControlActivity exercises
this artifact on a device. The instrumentation test additionally expects `bridgeUrl`,
`bridgeToken`, `controlUrl` and `controlToken` arguments and requires a running host fixture.
The app, test controller and host fixture share one firmware session.

`consumer` and `host-consumer` are separate Gradle projects. They accept `-PevenRepository`
for the absolute local Maven repository and `-PevenVersion` for the published version. They do
not read the workspace or require Rust. On an Android emulator, the host loopback is normally
reachable at `10.0.2.2`. Use a safely configured network route for a physical device.

The Android example can expose the currently selected session through its manually started
ADB BLE bridge in **Gear → Tools → Bridge**. It listens only on `127.0.0.1` and stops when the
session closes. Traffic may contain personal information. The bridge is disabled by default.
For an already running app with an active session, the ADB shell can also explicitly start or
stop it; the receiver requires `android.permission.DUMP`:

```sh
adb shell am broadcast -n dev.h82.evenrealities.example/.LocalBridgeReceiver -a dev.h82.evenrealities.example.DEBUG_BLE_BRIDGE_START --ei port 8765
adb forward tcp:8765 tcp:8765
adb shell am broadcast -n dev.h82.evenrealities.example/.LocalBridgeReceiver -a dev.h82.evenrealities.example.DEBUG_BLE_BRIDGE_STOP
```

It uses newline-delimited JSON commands `ping`, `status`, `connections`, `logs`, and `send`.
Raw sends share the app's existing role queue and report the native GATT write completion.
The server accepts at most four clients and bounds request lines and traffic queues.

Settings actions submitted through `performAction` or `submitAction` are queued in order.
Submission means accepted, not acknowledged by the glasses. Observe `deviceSettings.pending`
and the final settings/error state to determine when a batch settles. On failure the remaining
queued settings requests are discarded. Other action types retain their existing semantics.

In the firmware screen, **Get official firmware** explicitly requests the pinned G2 or R1 release.
It first checks the app-private cache; on a miss it downloads over HTTPS without following redirects,
then the Rust firmware cache validates pinned size, SHA-256 and archive members before publication.
Preparing firmware does not start an update. The separate update confirmation initiates a transfer.
A preparation can be cancelled; cancellation closes the HTTP call and tells the cache to stop. A
user-selected file remains an alternative. Firmware itself is not distributed in this repository.

Android OS bond removal waits for the matching `BOND_NONE` broadcast before the SDK reports
success, with a 25-second timeout. Some Android builds may restrict the platform's bond-removal
method; that condition is reported as an error. Hardware pairing and removal remain unverified.

Use `applySetting(actionId, payloadJson)` when a caller needs that individual G2 setting's firmware
acknowledgement; it returns a `SettingAcknowledgement`, including rejection or timeout details.
Cancelling the coroutine cancels its pending ticket. A GATT write already dispatched cannot be
recalled, and a later response can still update the shared device state.

**Use cached firmware offline** verifies the cached release without network access. A missing or
invalid cache is reported separately. The online preparation path can repair a cache that fails
verification. HTTP status, retryability, timeout and source-size mismatch are retained as distinct
errors; redirects are not followed.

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
installed version. The example app exposes this as **Reconnect lenses and verify version**.
