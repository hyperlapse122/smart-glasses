# Swift emulator transport lifecycle tests

Run on macOS with the Xcode Swift toolchain and Cargo.

```sh
testing/swift-transport/run.sh
```

The script builds the pinned Rust protocol library, then runs the SwiftPM
XCTest suite. Build output goes in `target/swift-transport`. Cargo needs access
to the Git and registry dependencies in `ProtocolSupport/Cargo.lock` on the
first run. No neighboring checkout is required.

The package uses `EmulatorTransport.swift` and `DeviceClock.swift` verbatim
from the `even-realities` Git archive at
`09bc6bb882c6cb784ed14bacde525220381fe07a`. The tests inject the original
synthetic WebSocket and use explicit phone time where needed. A small C
interface calls the pinned `even-protocol` crate for server-message
validation, characteristic lookup, device classification and OTA frame
validation. The test package does not build the SDK, firmware installer
or emulator.

The port runs 40 transport lifecycle tests. The MTU refusal test asserts
the transport error, disconnect, inventory cleanup and explicit retry. The
upstream test's client snapshot, reconnect scheduling and session write
assertions need `EvenRealitiesClient`. The snapshot token test requires the full client package. The upstream live bridge suite also needs
the full client and firmware tooling. The synthetic tests cover transport
behavior and provide no live bridge or firmware execution evidence.

`Transport.swift` omits the Bluetooth transport extension. The Bluetooth
error enum, device role conversions and manual clock fixture were taken
from their upstream files. See [LICENSE](LICENSE), [NOTICE](NOTICE) and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
