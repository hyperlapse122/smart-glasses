# Test G2 and R1 without Renode

Add the test kit as a development dependency. This example uses a path
relative to a sibling crate under `testing/`.

```toml
[dev-dependencies]
even-testkit = { path = "../even-testkit" }
```

Use `Board` for the common display and input API. Use `Rig` to exercise
the same `CompanionSession` your Bluetooth adapter uses. Give each test
a fresh fixture. Each instance owns its connections, pending notifications
and clock, so tests can run in parallel without a radio, firmware files
or a bridge process.

## Show a page and inject a tap

This test uses the `even` feature of `smart-glasses`. The tutorial fixture
accepts one `Hello` page per session and up to two taps. The test controls
when each tap becomes visible to the driver.

```rust
use even_testkit::Board;
use smart_glasses::{Glasses, Input, even::Driver};

let mut glasses = Driver::new(Board::default());
glasses.connect().unwrap();
glasses.show("Hello").unwrap();
assert!(glasses.board.visible());
glasses.board.click().unwrap();
assert_eq!(glasses.poll().unwrap(), None);
glasses.board.advance(500);
assert_eq!(glasses.poll().unwrap(), Some(Input::Tap));
glasses.disconnect().unwrap();
assert_eq!(glasses.board.links(), [false, false]);
```

## Change brightness while the left lens is offline

```rust
use even_testkit::{DeviceRole, Rig};

let mut rig = Rig::new();
rig.connect_all().unwrap();

rig.session().disconnect(DeviceRole::G2Left).unwrap();
rig.settle().unwrap();
rig.session().perform_action(
    "action.settings.g2-set-brightness".into(),
    r#"{"level":81}"#.into(),
).unwrap();
assert!(rig.session().device_settings().pending);

rig.dispatch().unwrap();
assert_eq!(rig.session().device_settings().brightness, Some(50));
rig.advance(1).unwrap();
let settings = rig.session().device_settings();
assert_eq!(settings.brightness, Some(81));
assert!(!settings.pending);
assert!(settings.last_ack.unwrap().ok);

rig.session().perform_action(
    "action.settings.g2-refresh-config".into(),
    "{}".into(),
).unwrap();
rig.settle().unwrap();
assert_eq!(rig.session().device_settings().brightness, Some(80));
```

A successful action submission only queues the change. Read the result
after the device replies. Use a separate ticket from `submit_setting` for
each change if you queue several at once. The brightness acknowledgement
echoes the requested level. A later query reports the nearest even level
at or below it. This distinction matters when testing a settings screen.

## Drive the clock

- `now_ms()` reads the milliseconds elapsed since you created the rig.
  The device time sync uses the firmware test clock of 1,781,900,000
  Unix seconds and a UTC offset of +09:00.
- `dispatch()` completes transport work at the current instant. A successful
  Bluetooth write still needs its matching notification.
- `advance(1)` moves the virtual clock one millisecond. A reply takes one
  virtual millisecond in this fixture. This delay lets a test inspect a
  pending request and does not model radio latency. Advance at most one
  virtual day per call to bound the queued heartbeat traffic. Longer
  simulations can drain the traffic between calls.
- `settle()` runs through pending notifications. It stops before the next
  background timer when nothing else is in flight.
- `take_traffic()` drains the writes and delivered notifications in order.
  Each transfer includes its virtual timestamp, direction, role,
  generation, characteristic and bytes.

To test unexpected transport loss, pass the current role and generation
to `session().report_transport_lost` and call `settle()`. A retryable
socket loss starts a new connection. Replies still in flight on the
previous generation are dropped. For an intentional disconnect use
`session().disconnect` and reconnect with `session().retry`.

The rig handles the G2 setup exchange, heartbeats, settings reports,
brightness from 2 through 100 with automatic adjustment enabled, silent
mode, wear detection and the R1 pairing and clock exchanges. A right-side
authorization or heartbeat request can also produce a reply on the left
link. Pairing produces a ring acknowledgement and a separate status.
Unknown commands and malformed frames return errors. OS bonding, radio
timing, updates and microphone data need separate tests.

Run `cargo test --locked -p even-testkit -p g2-simulator` to test both
fixtures and these examples.

## Check the mock against firmware

`cargo test --locked -p even-testkit --test parity` checks fixed expectations
offline. `bash scripts/firmware.sh contract` also exercises the same scenario
on the [pinned firmware](../../docs/firmware.md). It checks each link in
isolation, all 99 supported brightness echoes and readbacks, both switch
values and the setting replies. The comparison covers those operations
and observations. The kit omits periodic device telemetry and uses
deterministic packet identifiers. It does not certify the entire firmware.
