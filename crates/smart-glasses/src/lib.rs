#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub width: u16,
    pub height: u16,
    pub microphone: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    Tap,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidState,
    Unsupported,
    Transport,
}
pub trait Glasses: Send {
    fn capabilities(&self) -> Capabilities;
    fn connect(&mut self) -> Result<(), Error>;
    fn show(&mut self, text: &str) -> Result<(), Error>;
    fn poll(&mut self) -> Result<Option<Input>, Error>;
    fn disconnect(&mut self) -> Result<(), Error>;
}
pub trait Ble: Send {
    fn connect(&mut self, peer: u8, bond: bool, notify: u16) -> Result<(), Error>;
    fn write(&mut self, peer: u8, characteristic: u16, bytes: &[u8]) -> Result<(), Error>;
    fn receive(&mut self, peer: u8, characteristic: u16) -> Result<Option<Vec<u8>>, Error>;
    fn disconnect(&mut self, peer: u8) -> Result<(), Error>;
}
