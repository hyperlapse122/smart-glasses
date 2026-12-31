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
A full reducer and reconnect snapshots can wait until retries are observable.
The app wraps one trait object for UniFFI. The optional vendor module exports its own types separately.

## What the prototype proves

The driver and both fixtures exchange complete control frames. The u16 values
are characteristic suffixes in the fixture, not complete Bluetooth addresses.
The firmware adapter uses the local CompanionSession for setup and teardown.
It forwards the driver frame to the control characteristic without re-encoding it. A framebuffer digest pins the inspected Hello page.
The adapter reads a right-side notification after an injected click.
The simulator accepts one page request and two sequential clicks. It does
not emulate the handshake, radio timing or OS bonding. The 500 ms advance is
a test window, not a measured latency. Other text fails with Unsupported.

The interoperability probe at commit d3da5b2 exercised writes through a single
radio adapter shared with recorders. It stubbed the other operations. GattProfile
selects one write and notify pair and receive drops the characteristic.
Keep the existing recorder adapter. For direct reuse, propose a lower-level
platform trait with full service and characteristic UUIDs, tagged notifications,
per-peer bonding and cancellation. Keep OS calls in one implementation.

## Reproduce

Run `python3 scripts/check.py` and then `python3 scripts/mutation.py`.
The second command removes a tap in a temporary copy and expects a specific
assertion failure. It never edits the checkout.

Run `bash scripts/firmware.sh` with Renode and the private firmware cache.
The local workspace in `testing/firmware` builds the host and board models
against the same protocol and session crates as the simulator tests.
Discovery uses an R1 advertisement. Only the two glasses links connect.
The private runner needs the renode label. Never upload its temporary files.

See the [SDK](inventory-sdk.md), [actions](inventory-actions.md) and
[test inventory](inventory-firmware-tests.md) for migration scope. Assignment
to a future layer does not imply prototype support.
