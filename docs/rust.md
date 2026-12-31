# Rust

Run `cargo run --locked --manifest-path testing/app/Cargo.toml --example hello`. Change the constructor to
`glasses_app::dual()` for the simulated G2. Both fixtures schedule one tap.
In an app, poll from the event loop until input arrives. Close even on error.

```rust
fn main() -> Result<(), glasses_app::Failure> {
    let device = glasses_app::single();
    device.connect()?;
    let result = device.show("Hello".into()).and_then(|_| device.poll_tap());
    device.disconnect()?;
    assert!(result?);
    Ok(())
}
```
