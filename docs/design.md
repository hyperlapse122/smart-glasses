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
