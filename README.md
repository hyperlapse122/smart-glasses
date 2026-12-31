# smart-glasses

Write one Rust interaction for glasses with different displays and inputs.
The common API example shows one text page, receives a tap and closes the session.
It runs locally without a radio. The G2 example uses a narrow test device.
It does not pair with physical glasses.

1. Follow the [Rust](docs/rust.md), [Swift](docs/swift.md) or [Kotlin](docs/kotlin.md) tutorial.
2. Run `cargo test --workspace` for isolated device tests.
3. Read the [driver contract](docs/design.md) before adding a device.

Run `testing/run.sh bindings` to check both languages from the separate
app workspace in `testing/app/consumer`. The app owns both language bindings. Only the composition root selects a driver.
The optional firmware check needs a local firmware cache and Renode.
Original work is MIT licensed. Imported material retains its own notices.

The app selects simulated drivers. Both examples script a tap.
The G2 fixture accepts exactly one `Hello` page per session. Other pages fail
explicitly. The one-link fixture has a 320 × 160 display and no microphone.
Use `glasses_app::from_driver` to inject another Rust implementation.
`glasses_app::with_transport` accepts a Rust BLE adapter that returns ready
links. Pairing and session negotiation remain the adapter's responsibility.

For a platform integration, follow the [G2 host session guide](docs/session.md).
The host runtime handles discovery reports, separate link generations, GATT
effects, settings, local pages, audio and optional ring operations. The
common tutorial uses a smaller fixture and does not expose the entire host SDK.

To test a host session without Renode, use the [Rust test kit](testing/even-testkit/README.md).
Each test gets two virtual lenses, a ring and its own clock. Run
`cargo test --locked -p even-testkit` to try it.

See [migration decisions](docs/decisions.md), [coverage](docs/migration.tsv)
and [firmware verification](docs/firmware.md).

The [source inventory](docs/source-inventory.tsv) maps the 1,165 paths in
EvenRealities at `09bc6bb882c6cb784ed14bacde525220381fe07a`. An empty
destination records an exclusion. The [historical reference](docs/reference/README.md)
preserves research notes and source attribution. Use the instructions in
this README and the firmware guide for current builds.

See [workspace and CI](docs/structure.md) for the recorders comparison.

## Choose a driver

The default `smart-glasses` build re-exports the traits from
`smart-glasses-core`. Enable `even` for `smart_glasses::even::Driver`
and its `session` module. Rust callers do not need UniFFI.

To generate native bindings, enable `uniffi` and call
`uniffi::setup_scaffolding!()` followed by `smart_glasses::export_bindings!()`
in your app library. See the [consumer manifest](testing/app/consumer/Cargo.toml)
and [examples](examples/README.md). Swift and Kotlin use the same app library.
Only the Rust crates participate in the [release workflow](docs/maintenance.md).

See [repository layout](docs/structure.md), [contributing](CONTRIBUTING.md)
and [security reporting](SECURITY.md).
