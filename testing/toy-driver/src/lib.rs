use smart_glasses_core::{Ble, Capabilities, Error, Glasses, Input};

pub struct Single<B> {
    transport: B,
    connected: bool,
}

impl<B> Single<B> {
    pub fn new(transport: B) -> Self {
        Self {
            transport,
            connected: false,
        }
    }

    fn ready(&self) -> Result<(), Error> {
        self.connected.then_some(()).ok_or(Error::InvalidState)
    }
}

impl<B: Ble> Glasses for Single<B> {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            width: 320,
            height: 160,
            microphone: false,
        }
    }

    fn connect(&mut self) -> Result<(), Error> {
        if self.connected {
            return Err(Error::InvalidState);
        }
        self.transport.connect(0, false, 2)?;
        self.connected = true;
        Ok(())
    }

    fn show(&mut self, text: &str) -> Result<(), Error> {
        self.ready()?;
        self.transport.write(0, 1, text.as_bytes())
    }

    fn poll(&mut self) -> Result<Option<Input>, Error> {
        self.ready()?;
        match self.transport.receive(0, 2)?.as_deref() {
            None => Ok(None),
            Some([1]) => Ok(Some(Input::Tap)),
            _ => Err(Error::Unsupported),
        }
    }

    fn disconnect(&mut self) -> Result<(), Error> {
        if self.connected {
            self.transport.disconnect(0)?;
            self.connected = false;
        }
        Ok(())
    }
}
