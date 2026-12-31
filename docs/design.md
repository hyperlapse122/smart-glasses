# Driver contract

A boxed Glasses driver owns one logical session. It reports display size and
microphone presence before connection. Connect succeeds only when all required
links are ready. Close releases every link. Poll returns no input for an empty
queue. Hardware capability does not imply a recording API.

The G2 driver owns two endpoints. A platform adapter selects peripherals,
requests bonding and routes characteristic operations. When either G2 link
has already closed, the adapter acknowledges a second release of that link.
A failed release stays pending until the driver retries it on the next close.

Keep the optional R1 as a separate accessory with its own lifetime. Removing
it must leave text and touch usable. A one-link driver needs no synthetic
second endpoint.

Keep the test device below the driver. Give each instance a clock, peer state
and an input queue. Reject interactions outside the observed fixture.
The app wraps one trait object for UniFFI. The optional vendor module exports its own types separately.

## Display and input

The driver and both fixtures exchange complete control frames. The u16 values
are characteristic suffixes in the fixture, not complete Bluetooth addresses.
The firmware adapter uses the local CompanionSession for setup and teardown.
It forwards the driver frame to the control characteristic without re-encoding it. A framebuffer digest pins the inspected Hello page.
The adapter reads a right-side notification after an injected click.
The tutorial `Board` starts with the handshake complete. It accepts one
page request and two sequential clicks. The 500 ms window gives the test
control over delivery. Other text fails with `Unsupported`. Radio timing
and OS bonding require a platform test.

## Test the host session

The [test kit](../testing/even-testkit/README.md) connects the production
`CompanionSession` to three in-memory GATT peers. The peers own their link
state and device settings. They depend on the shared codec and core types.
Only the kit translates session effects into calls to the peers.

The [shared scenario](../testing/even-testkit/tests/profile/mod.rs) opens
all three links, checks setup and drives the clock through both lenses'
heartbeat deadlines. It retries each role separately and injects a stale
disconnect after every retry. The two other links must keep their
generations throughout.

With the left lens or ring offline, the right lens must still accept
settings. With the right lens offline, the ring must still synchronize
its clock. The test matches each setting ticket to a write and a
notification, checks their direction and correlation ID, then compares
their bodies. It reads a new settings report on reconnect and after each
brightness change from 2 through 100. The acknowledgement echoes the
request. The report rounds odd levels down to the next even level.

Both lenses acknowledge an authorization or heartbeat sent to the right
lens. The ring reports its pairing status separately from the response
with the request serial. The test checks these messages separately so a
status update cannot stand in for a missing acknowledgement.

The software test checks fixed expectations with no firmware present.
The [firmware test](../testing/g2-firmware/parity.rs) runs the same Rust
function twice, once with the kit and once against the pinned boards. It
compares the resulting link states, generations, operations and setting
exchanges. Each run validates its own correlation IDs. Background traffic
can change their absolute values. The comparison excludes radio latency,
unsolicited update frequency and the transient running indicator. The
mock emits a single authorization status per subscribed lens and leaves
out periodic reports.

## Sharing a radio

The interoperability probe at commit d3da5b2 exercised writes through a single
radio adapter shared with recorders. It stubbed the other operations. GattProfile
selects one write and notify pair and receive drops the characteristic.
Keep the existing recorder adapter. For direct reuse, propose a lower-level
platform trait with full service and characteristic UUIDs, tagged notifications,
per-peer bonding and cancellation. Keep OS calls in one implementation.

## Reproduce

Run `python3 scripts/check.py` and then `python3 scripts/mutation.py`.
The second command tries five mutations in a temporary copy. It drops a
tap, changes a brightness echo, resets settings on disconnect, returns
odd levels on refresh and drops the ring pairing status. Each mutation
must fail its own assertion.

Run `bash scripts/firmware.sh contract` with Renode and the
[private firmware cache](firmware.md).
The local workspace in `testing/firmware` builds the host and board models
against the same protocol and session crates as the simulator tests.
The display contract connects only the glasses. The host contract also
connects the ring.
The private runner needs the renode label. Never upload its temporary files.

See the [SDK](inventory-sdk.md), [actions](inventory-actions.md) and
[test inventory](inventory-firmware-tests.md) for migration scope. Assignment
to a future layer does not imply prototype support.
