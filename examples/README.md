# Run a session without hardware

From the repository root, run
`cargo run --locked --manifest-path testing/app/Cargo.toml --example hello`.
[hello.rs](hello.rs) exercises the one-link device. Change only
`single()` to `dual()` to use the simulated G2.

Run `testing/run.sh bindings` for the [Swift](../docs/swift.md) and
[Kotlin](../docs/kotlin.md) examples. The runner extracts the tutorial
programs and executes each with both factories. See the
[app crate](../testing/app/consumer/src/lib.rs) for the shared implementation.
The examples use deterministic input. A real app must poll for input and
handle disconnects through its platform adapter.
