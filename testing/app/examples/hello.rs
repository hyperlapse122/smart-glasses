fn main() -> Result<(), glasses_app::Failure> {
    let device = glasses_app::single();
    device.connect()?;
    let result = device.show("Hello".into()).and_then(|_| device.poll_tap());
    device.disconnect()?;
    assert!(result?);
    Ok(())
}
