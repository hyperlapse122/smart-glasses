# smart-glasses

Write one Rust interaction for glasses with different displays and inputs.
The review prototype shows one text page, receives a tap and closes the session.
It runs locally without a radio. The G2 example uses a narrow test device.
It does not pair with physical glasses.

1. Follow the [Rust](docs/rust.md), [Swift](docs/swift.md) or [Kotlin](docs/kotlin.md) tutorial.
2. Run `cargo test --workspace` for isolated device tests.
3. Read the [driver contract](docs/design.md) before adding a device.

The app owns both language bindings. Only the composition root selects a driver.
The optional firmware check needs a local firmware cache and Renode.
Original work is MIT licensed. Imported material retains its own notices.
