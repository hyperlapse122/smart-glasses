# Rust

Run `cargo run -p glasses-app --example hello`. Change the constructor to
`glasses_app::dual()` for the simulated G2. Both fixtures schedule one tap.
In an app, poll from the event loop until input arrives. Close even on error.

```rust
fn main() -> Result<(), smart_glasses::Error> {
    let mut device = glasses_app::single();
    device.connect()?;
    let result = device.show("Hello").and_then(|_| device.poll());
    device.disconnect()?;
    assert_eq!(result?, Some(smart_glasses::Input::Tap));
    Ok(())
}
```
