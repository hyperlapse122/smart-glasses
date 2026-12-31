# Rust

Run `cargo run --locked --manifest-path testing/app/Cargo.toml --example hello`. Change the constructor to
`glasses_app::dual()` for the simulated G2. Both fixtures schedule one tap.
In an app, poll from the event loop until input arrives. Call `disconnect` even if `connect` fails. A multi-link driver may still
need to release the first link when the second one fails.

```rust
fn main() -> Result<(), glasses_app::Failure> {
    greet(&glasses_app::single())
}

fn greet(device: &glasses_app::Device) -> Result<(), glasses_app::Failure> {
    let result = device
        .connect()
        .and_then(|_| device.show("Hello".into()))
        .and_then(|_| device.poll_tap());
    device.disconnect()?;
    assert!(result?);
    Ok(())
}
```
