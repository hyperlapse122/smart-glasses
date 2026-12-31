# EvenRealities for Apple platforms

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `apple/README.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

EvenRealities is an independent project and is not affiliated with Even
Realities. The Swift package exposes the shared Rust session, native
CoreBluetooth and firmware bridge transports, and a separate test-control
library. The package supports iOS 16 and macOS 13 or later.

From the repository root, generate the local frameworks before building.

```sh
python3 tools/bindings.py apple
python3 tools/bindings.py host
xcrun swift test --package-path apple
xcrun swift test --package-path apple/ExampleData
xcrun swift test --package-path apple/HostTesting
xcrun swift run --package-path apple/Consumer
```

`EvenRealities` contains the SDK. `EvenRealitiesTesting` connects mobile tests
to a host emulator control endpoint. The separate `apple/HostTesting` package
contains `EvenRealitiesHostTesting`, which owns a local Renode session. The
test packages are not dependencies of the normal SDK.

```swift
import EvenRealities

@MainActor
func scanForDevices() -> EvenRealitiesClient {
    let client = EvenRealitiesClient(transport: BluetoothTransport())
    client.startScan()
    return client
}
```

Keep the client alive while using the session. Observe its `snapshot` and
`error` properties, connect a discovered `Device`, then call `close()` when
finished. Device addresses on iOS are opaque CoreBluetooth UUIDs. The system
owns Bluetooth pairing.

The firmware bridge uses the same client with an `EmulatorTransport` created
from the host's WebSocket URL and pairing token. Its server must run the
original firmware on Renode. The token is a secret and should not be logged.
The example validates the address and probes the bridge before switching. A
successful selected target is kept in iOS Keychain when available; if an
unsigned simulator lacks the required Keychain entitlement, the example reports
the error and keeps the connection for the current process only.

The shared SDK also exports a type named `AppStorage`. In SwiftUI code, spell
the system property wrapper as `@SwiftUI.AppStorage` to disambiguate it.

```swift
import EvenRealitiesHostTesting

try withEmulator { emulator in
    let bridge = try emulator.startBridge()
    let status = try emulator.command("status")
    print(status)
    // Pass bridge.url and bridge.token to the SDK under test.
}
```

For mobile tests, create `EmulatorControl` from the host's `controlUrl` and
`controlToken`. It can issue test commands while the app uses the GATT bridge.
The control endpoint can operate the emulated devices, so keep it private.

Generate the native example project with XcodeGen.

```sh
cd apple/Example
xcodegen generate
open EvenRealitiesExample.xcodeproj
```

The `EvenRealitiesExample` scheme builds the example app. The separate
`EvenRealitiesTestHarness` Debug scheme exercises the mobile test-control
package. The example's separate `ExampleData` package contains its local data
and preview state; it is not part of the public SDK distribution. See
[VERIFICATION.md](VERIFICATION.md) for completed checks and gaps.

A firmware update uses its own transport so the ordinary session can release
its R1 link before bootloader entry. The firmware bytes are external inputs;
they are never included in this repository. For example, with a private test
bridge and a locally acquired matching signed init packet and application:

```swift
@MainActor
func updateEmulatedRing(client: EvenRealitiesClient, url: URL, token: String,
                        peer: String, signedInit: Data, application: Data) async throws {
    let transport = try EmulatorTransport(url: url, token: token)
    let updater = R1FirmwareUpdater(transport: transport, releaseSession: {
        try await client.releaseForFirmware(.ring)
    })
    updater.onResult = { client.reportR1FirmwareResult($0) }
    try await updater.update(peer: peer, version: "2.5.0.0005",
                             initPacket: signedInit, application: application,
                             emulated: true)
}
```

The coordinator validates the pinned input before releasing the SDK session,
handles bootloader entry and cancellation, and closes its dedicated transport.
The example UI permits R1 updates only against the firmware emulator. The
vendor bootloader is not included in the release; the Renode Nordic endpoint
is modeled. No physical R1 firmware update has been verified. For physical
transport, supply an appropriate peer rediscovery resolver; do not assume an
iOS peripheral identifier or Bluetooth address remains the same in DFU mode.

The `EvenRealitiesExample` scheme also builds native UI tests for local
persistence and for firmware-backed three-device traffic. The firmware test
requires `EVEN_UI_BRIDGE_URL`, `EVEN_UI_BRIDGE_TOKEN`, `EVEN_TEST_CONTROL_URL`,
and `EVEN_TEST_CONTROL_TOKEN` in the test environment. Those values are
private credentials; do not publish an unreviewed test result bundle or
capture the address/token controls. A Debug-only launch hook reads the bridge
values for that test. Missing values cause an explicit skip, not a pass.

`EvenRealitiesClient.performAction` enqueues G2 settings changes in call order.
Enqueueing means that the request was accepted for processing, not that the
firmware accepted it. Observe `deviceSettings.pending` and the last
acknowledgement or error before treating the change as complete. A failed
settings operation discards later queued changes. Other actions continue to use
the SDK's immediate action path.

The native example can request supported pinned vendor firmware explicitly from
its Firmware screen. A cache hit is verified again; a miss uses HTTPS without
redirects and verifies the downloaded bytes in the Rust SDK before caching.
Requesting firmware does not start an update. Users can cancel a request, and
update transfer still requires a separate confirmation. Firmware is not part
of this repository or package.

For an individual firmware acknowledgement, call
`try await client.applySetting("action.settings.g2-set-brightness", payload: #"{"level":80}"#)`
and inspect the returned `SettingAcknowledgement.ok` and `error`. Cancelling
the Swift task cancels its ticket; a write already dispatched to GATT cannot
be recalled and may still change device state.

For a standalone emulator transport, `lastNotificationSequence(for:)` can be
read inside the notification callback to correlate the current notification
with the host's firmware event. This sequence is bridge metadata and is not a
physical Bluetooth sequence number. An MTU changed directly on a transport
must not be changed behind an active `EvenRealitiesClient` session.
