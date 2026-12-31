use smart_glasses::{Ble, Capabilities, Error, Glasses, Input, even::Driver};
use std::sync::{Arc, Mutex};
use toy_driver::Single;
use toy_simulator::Display;

uniffi::setup_scaffolding!();
smart_glasses::export_bindings!();
unrelated::uniffi_reexport_scaffolding!();

#[derive(uniffi::Object)]
pub struct Device(Mutex<Box<dyn Glasses>>);
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum Failure {
    #[error("Device operation failed: {reason}")]
    Device { reason: String },
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Device {
            reason: format!("{e:?}"),
        }
    }
}
impl Device {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Box<dyn Glasses>>, Failure> {
        self.0.lock().map_err(|_| Error::Transport.into())
    }
}
#[uniffi::export]
impl Device {
    pub fn capabilities(&self) -> Result<Capabilities, Failure> {
        Ok(self.lock()?.capabilities())
    }
    pub fn width(&self) -> Result<u16, Failure> {
        Ok(self.capabilities()?.width)
    }
    pub fn height(&self) -> Result<u16, Failure> {
        Ok(self.capabilities()?.height)
    }
    pub fn microphone(&self) -> Result<bool, Failure> {
        Ok(self.capabilities()?.microphone)
    }
    pub fn connect(&self) -> Result<(), Failure> {
        Ok(self.lock()?.connect()?)
    }
    pub fn show(&self, text: String) -> Result<(), Failure> {
        Ok(self.lock()?.show(&text)?)
    }
    pub fn poll_tap(&self) -> Result<bool, Failure> {
        Ok(self.lock()?.poll()? == Some(Input::Tap))
    }
    pub fn disconnect(&self) -> Result<(), Failure> {
        let mut driver = self.lock()?;
        match driver.disconnect() {
            Err(Error::Transport) => driver.disconnect().map_err(Into::into),
            result => result.map_err(Into::into),
        }
    }
}
#[uniffi::export]
pub fn single() -> Arc<Device> {
    from_driver(Single::new(Display::default()))
}
pub fn from_driver(driver: impl Glasses + 'static) -> Arc<Device> {
    Arc::new(Device(Mutex::new(Box::new(driver))))
}
pub fn with_transport(transport: impl Ble + 'static) -> Arc<Device> {
    from_driver(Driver::new(transport))
}
#[uniffi::export]
pub fn dual() -> Arc<Device> {
    with_transport(g2_simulator::Board::tutorial())
}
