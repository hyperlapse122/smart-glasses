use smart_glasses_core::{Ble, Error};

#[derive(Default)]
pub struct Display {
    connected: bool,
    pending_tap: bool,
}

impl Ble for Display {
    fn connect(&mut self, peer: u8, bond: bool, notify: u16) -> Result<(), Error> {
        if peer != 0 || bond || notify != 2 || self.connected {
            return Err(Error::Unsupported);
        }
        self.connected = true;
        Ok(())
    }

    fn write(&mut self, peer: u8, characteristic: u16, bytes: &[u8]) -> Result<(), Error> {
        if !self.connected || (peer, characteristic) != (0, 1) {
            return Err(Error::Unsupported);
        }
        std::str::from_utf8(bytes).map_err(|_| Error::Unsupported)?;
        self.pending_tap = true;
        Ok(())
    }

    fn receive(&mut self, peer: u8, characteristic: u16) -> Result<Option<Vec<u8>>, Error> {
        if !self.connected || (peer, characteristic) != (0, 2) {
            return Err(Error::Unsupported);
        }
        Ok(std::mem::take(&mut self.pending_tap).then(|| vec![1]))
    }

    fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
        if !self.connected || peer != 0 {
            return Err(Error::Unsupported);
        }
        *self = Self::default();
        Ok(())
    }
}
