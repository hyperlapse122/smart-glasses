# Driver contract

A boxed Glasses driver owns one logical session. It reports display size and
microphone presence before connection. Connect succeeds only when all required
links are ready. Close releases every link. Poll returns no input for an empty
queue. Hardware capability does not imply a recording API.

The G2 driver owns two endpoints. A platform adapter selects peripherals,
requests bonding and routes characteristic operations. Keep the optional R1
as a separate accessory with its own lifetime. Removing it must leave text and
touch usable. A one-link driver needs no synthetic second endpoint.

Keep the test device below the driver. Give each instance a clock, peer state
and an input queue. Reject interactions outside the observed fixture.
A full reducer and reconnect snapshots can wait until retries are observable.
The app crate wraps one trait object for UniFFI. No vendor SDK types cross it.

## What the prototype proves

The driver and both fixtures exchange decoded control payloads. The u16 values
are characteristic suffixes in the fixture, not complete Bluetooth addresses.
The firmware adapter uses the upstream CompanionSession for setup and teardown.
It creates a page through the emulator command and compares the generated payload
with the driver's bytes. A framebuffer digest pins the inspected Hello page.
The adapter reads a right-side notification after an injected click.
The simulator matches one request and returns one observed payload. It does
not emulate the handshake, radio timing or OS bonding. The 500 ms advance is
a test window, not a measured latency. Other text fails with Unsupported.

Run `bash scripts/shared-ble.sh` with a sibling recorders checkout (tested at
583bfbee63e0fecb2dedc5662e0df3b10683df06187d6f4ddfd9155d2cf7034e).
One radio can back both adapters. The probe implements the real Peripheral
trait and routes writes only. Its other operations are stubs. GattProfile
selects one write and notify pair and receive drops the characteristic.
Keep the existing recorder adapter. For direct reuse, propose a lower-level
platform trait with full service and characteristic UUIDs, tagged notifications,
per-peer bonding and cancellation. Keep OS calls in one implementation.

## Reproduce

Run `python3 scripts/check.py` and then `python3 scripts/mutation.py`.
The second command removes a tap in a temporary copy and expects a specific
assertion failure. It never edits the checkout.

Run `bash scripts/firmware.sh` on the Renode runner with a local
EVEN_SOURCE checkout (default ../even-realities) and the original firmware
cache for both devices. The upstream discovery helper expects an R1 advertisement.
Only the two glasses links connect. The runner extracts the Apache-2.0 host,
SDK, protocol and liblc3 from 09bc6bb into target, then builds against the local
board models. This avoids redistributing source fixtures and app-derived data.
The private runner needs the renode label. Never upload its temporary files.

See the [SDK](inventory-sdk.md), [actions](inventory-actions.md) and
[test inventory](inventory-firmware-tests.md) for migration scope. Assignment
to a future layer does not imply prototype support.
