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
