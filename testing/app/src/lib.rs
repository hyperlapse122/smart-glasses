use smart_glasses::{Error, Glasses, Input};
use std::sync::{Arc, Mutex};
uniffi::setup_scaffolding!();

use toy_driver::Single;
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
    pub fn width(&self) -> Result<u16, Failure> {
        Ok(self.lock()?.capabilities().width)
    }
    pub fn height(&self) -> Result<u16, Failure> {
        Ok(self.lock()?.capabilities().height)
    }
    pub fn microphone(&self) -> Result<bool, Failure> {
        Ok(self.lock()?.capabilities().microphone)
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
        Ok(self.lock()?.disconnect()?)
    }
}
#[uniffi::export]
pub fn single() -> Arc<Device> {
    from_driver(Single::default())
}
pub fn from_driver(driver: impl Glasses + 'static) -> Arc<Device> {
    Arc::new(Device(Mutex::new(Box::new(driver))))
}
pub fn with_transport(transport: impl smart_glasses::Ble + 'static) -> Arc<Device> {
    from_driver(g2_driver::Driver::new(transport))
}
#[cfg(feature = "simulator")]
#[uniffi::export]
pub fn dual() -> Arc<Device> {
    with_transport(g2_simulator::Board::tutorial())
}
