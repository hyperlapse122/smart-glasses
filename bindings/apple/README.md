# EvenRealities for Apple platforms

EvenRealities is an independent project and is not affiliated with Even
Realities. The Swift package exposes the shared Rust session, native
CoreBluetooth and firmware bridge transports, and a separate test-control
library. The package supports iOS 16 and macOS 13 or later.

Generate the Swift modules and XCFrameworks from the local Rust SDK and host
testing libraries before building. From the workspace root, run the macOS
reference suites with the local runner.

```sh
scripts/native-reference.sh build apple-host
scripts/native-reference.sh build apple-live
```

For a direct SwiftPM build, put the generated inputs in `bindings/apple/Generated`.
Both packages share that directory through `HostTesting/Generated`. Each
XCFramework must include the static library and FFI headers for the intended
Apple target. The iOS SDK requires device or simulator slices as appropriate.

| Rust library | Swift source | Static XCFramework |
| --- | --- | --- |
| `even_sdk` | `EvenRealitiesCore/EvenRealitiesCore.swift` | `EvenRealitiesCoreFFI.xcframework` |
| `even_testing` | `EvenTesting/EvenTesting.swift` | `EvenTestingFFI.xcframework` |

```sh
xcrun swift test --package-path bindings/apple
xcrun swift test --package-path bindings/apple/HostTesting
```

The LC3 tests find `crates/audio/fixtures` in the workspace or use the
absolute path in `EVEN_LC3_FIXTURES`.

`EvenRealities` contains the SDK. `EvenRealitiesTesting` connects mobile tests
to a host emulator control endpoint. The separate `HostTesting` package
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

`EvenRealitiesClient.performAction` enqueues G2 settings changes in call order.
Enqueueing means that the request was accepted for processing, not that the
firmware accepted it. Observe `deviceSettings.pending` and the last
acknowledgement or error before treating the change as complete. A failed
settings operation discards later queued changes. Other actions continue to use
the SDK's immediate action path.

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

The coverage helper takes a route catalog and destination source as explicit
inputs. Pass `--live-evidence` to include recorded action results. It writes the
report to standard output.

[Source attribution and licenses](NOTICE)
