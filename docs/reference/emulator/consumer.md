# Native test SDK

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/emulator/consumer.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The host owns Renode, its private run directory and the two loopback listeners. Each fixture starts a new session. The host libraries include the board models and scenario definitions. Keep firmware and the Renode executable outside the package. Read the [setup instructions](README.md) first.

## Kotlin/JVM and JUnit

Use the local Maven repository and `testImplementation("dev.h82.evenrealities:evenrealitieshosttesting:0.2.0")`. The host JAR for macOS supplies a universal dylib. The fixture calls Rust through UniFFI directly.

```kotlin
import dev.h82.evenrealities.testing.EmulatorFixture
import org.junit.Test

class RingTest {
    @Test fun runsFirmware() {
        EmulatorFixture().use { fixture ->
            check("renode" in fixture.command("status"))
            fixture.command("advance", """{"ms":100}""")
            fixture.command("r1.pairAuth")
        }
    }
}
```

Use `use` for scoped ownership or construct a fresh fixture in setup and close it in teardown. A command can take as long as an actual firmware boot. Keep it off the main thread.

## macOS and Swift Testing or XCTest

Add the local `apple/HostTesting` package to the test target and link `EvenRealitiesHostTesting`. The package depends on its sibling Apple package for shared control types. Keep both directories in their original relative locations.

```swift
import EvenRealitiesHostTesting
import Testing

@Test func ring() throws {
    try withEmulator { fixture in
        _ = try fixture.command("r1.pairAuth")
        _ = try fixture.command("advance", params: ["ms": .number(100)])
    }
}
```

An XCTest method can use the same throwing closure. To share a session with an async test, construct `EmulatorFixture`, install `defer { fixture.close() }` and call `try fixture.startBridge()`. The fixture stops its bridge before releasing Renode. Cancellation unwinds the scope once an in-flight synchronous call returns.

## Manual bridge control from host tests

The default bridge advances the emulator automatically. To inspect individual
steps, start the bridge in host-clock mode. In that mode the host advances time
and services pending requests. Do not specify automatic pump intervals.

The JUnit test
uses the generated `BridgeClock` and `BridgeOptions` types from
`dev.h82.evenrealities.testing.bindings`.

```kotlin
fixture.startBridge(BridgeOptions(clock = BridgeClock.HOST, eventPageSize = 2u))
fixture.command("advance", """{"ms":25}""")
fixture.bridgeService()
check(fixture.driveClock(null) == 25L)
val page = fixture.bridgeEvidence(maxEvents = 1u)
```

The XCTest equivalent
uses the types exported by `EvenRealitiesHostTesting`.

```swift
let startup = try fixture.startBridge(options: BridgeOptions(clock: .host, eventPageSize: 2))
_ = try fixture.command("advance", params: ["ms": .number(25)])
try fixture.bridgeService()
let page = try fixture.bridgeEvidence(maxEvents: 1)
```

Evidence contains bridge metadata, a snapshot, event records and command
history. Treat it as private device data. Advance `since` to the last event in
the returned page. Use `lastEventSeq` only to skip to the latest observed
sequence. Status, events and command history are sampled separately.
Stopping the bridge preserves the fixture's emulated time until the fixture
closes.

## Android and iOS test targets

Start one host fixture per test and call `startBridge()`, or launch `even-test-host`. The app uses the raw GATT URL and token. The test runner connects to an independent control URL and token for the same firmware session. Replace only the loopback host with 10.0.2.2 on Android Emulator. Do not put the control token in the app's configuration.

Use `androidTestImplementation("dev.h82.evenrealities:evenrealitiestesting:0.2.0")` on Android. Run blocking calls on an instrumentation worker.

```kotlin
import dev.h82.evenrealities.testing.EmulatorControl
import org.json.JSONObject

val control = EmulatorControl(controlUrl, controlToken)
val status = JSONObject(control.command("status"))
check(status.getBoolean("executes_firmware"))
val events = control.command("events", JSONObject().put("since", 0))
```

Link the separate `EvenRealitiesTesting` product on iOS.

```swift
import EvenRealitiesTesting

let control = EmulatorControl(url: controlURL, token: controlToken)
let status = try await control.command("status")
let events = try await control.command("events", params: ["since": .number(0)])
```

The controller accepts a POST to `/command` with a bearer credential, Content-Length and an object such as `{"method":"advance","params":{"ms":100}}`. The body limit is 1 MiB. Only the host fixture starts and stops the bridge. A connection failure is a test error. A normal GATT pairing code never authorizes the control path.

## Notification faults

Start the bridge and arm a schedule before connecting a GATT client. Kotlin and Swift host fixtures can read the same records as the authenticated mobile test controller.

```kotlin
fixture.startBridge()
fixture.command("notification_faults", """{"delay-ms":30,"drop-every":2,"disconnect-after":3}""")
// Connect the SDK and drive firmware commands here.
val log = fixture.command("notification_fault_log")
```

```swift
let bridge = try fixture.startBridge()
_ = try fixture.command("notification_faults", params: [
    "delay-ms": .number(30), "drop-every": .number(2), "disconnect-after": .number(3)
])
// Connect the SDK and drive firmware commands here.
let log = try await bridge.control.command("notification_fault_log")
```

Only outgoing notifications to subscribers count. The third notification closes its socket exactly once. The count continues across reconnections. Disconnection takes priority over a drop, which takes priority over a delay. Delays use wall-clock milliseconds between 0 and 10,000. Write receipts remain eligible for immediate delivery. Sending an empty options object clears the schedule after clients disconnect. A log holds the last 512 fault records and an omitted count. Packets may contain private data. Keep the full log local and redact it before sharing.

## Single-peer link loss

Use the authenticated loopback test controller to simulate a peer losing its GATT link.

```python
control(startup, "drop_peer", {"peer": "g2_r"})
# {"peer": "g2_r", "dropped": 1}
```

Pass exactly one peer ID, `g2_r`, `g2_l`, or `r1`, with an open GATT connection. The controller rejects unknown IDs, ambiguous targets, and peers with no open connection. The bridge emits a `disconnected` event with reason `peer_disconnected` for that connection. The WebSocket and other peer connections stay open. The response confirms the firmware disconnect step completed. G2 needs dual firmware to drop the left lens independently. R1 link loss applies to the application firmware.

## Lifecycle evidence

```sh
cargo run --locked -p even-testing --bin even-test-host -- --port 0 --seed 7 --pump-ms 10 --evidence-file target/session.json
```

This writes the startup snapshot before printing the one-line private startup record. SIGINT and SIGTERM refresh the file with the latest status, device state, events and received commands. Both credentials are excluded. The file may include device identifiers, recordings, wire contents and local paths. Keep it private. To validate an app exchange, send `verify_exchange` with `unixSec` and optionally `since` to the test controller. Set `settings` to true when exercising brightness 80, silent mode on and wear detection off. Validation requires the Renode backend, successful G2 firmware authentication, matching time and role acknowledgements, the two R1 replies and any requested setting echoes.

## Source API correspondence

Both control modes use the same dispatch table. Kotlin returns JSON text and Swift decodes JSONValue. Methods below preserve command semantics in a string-based API. The source test inventory tracks assertion coverage separately.

| Source capability | Current call or parameters |
| --- | --- |
| open, close, dispose, scoped callback | EmulatorFixture, close, Kotlin use, Swift withEmulator |
| status, snapshot, features, capabilities, reset | Same method names. For reset supply an optional device |
| advance, events, lastEventSeq | advance with ms, events with since/device/limit, last_event_seq |
| raw, G2 and R1 send | send_wire, g2_send, g2_message, g2_service, r1_send. See [parameter names](agents.md) |
| G2 authentication, role and clock | g2.auth, g2.setRole, g2.timeSync, g2.heartbeat |
| EvenHub and input | g2.createTextPage with text, g2.gesture with action, g2.click, g2.headUp, g2.headDown |
| R1 state and time | r1.pairAuth, r1.deviceStatus, r1.healthSettingsStatus, r1.systemSettingsStatus, r1.timeSync |
| R1 pairing data | r1.linkToGlasses, r1.getAlgoKeyStatus, r1.setAlgoKey, r1.deleteRingInfo |
| Sensors and sleep | r1.wear, r1.setHeartRate, r1.setSpO2, r1.setHrv, r1.setTemperature, r1.setSteps, r1.sleepStart, r1.sleepEnd |
| Arbitrary supported inputs | inject with device, kind, payload |
| Lens | screenshot_png with device and scale 1–16, screenshot_4bpp with device. Results are base64 strings |
| Scenarios | scenarios, scenario_run with a scenario object, scenario_run_file with a bundled name. Supply custom scenarios as objects |
| Schema and files | schema_messages, schema_message, files, file_get, file_put, file_delete |
| GATT evidence | bridge_commands, events, snapshot, status. wire_in captures actual writes. wire_out captures firmware replies |
| Device clock | drive_clock with untilMs or null while a bridge is running. The [GATT client](gatt-bridge.md) uses wait_clock |

Executable tests cover fixture behavior and three live peers. Retired runtime-specific setup is recorded only as historical evidence.
