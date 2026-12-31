use smart_glasses::{Ble, Capabilities, Error, Glasses, Input};

pub struct Driver<B> {
    pub board: B,
    online: bool,
}
impl<B> Driver<B> {
    pub fn new(board: B) -> Self {
        Self {
            board,
            online: false,
        }
    }
    fn ready(&self) -> Result<(), Error> {
        self.online.then_some(()).ok_or(Error::InvalidState)
    }
}
impl<B: Ble> Glasses for Driver<B> {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            width: 576,
            height: 288,
            microphone: true,
        }
    }
    fn connect(&mut self) -> Result<(), Error> {
        if self.online {
            return Err(Error::InvalidState);
        }
        self.board.connect(0, true, 0x5402)?;
        if let Err(error) = self.board.connect(1, true, 0x5402) {
            self.board.disconnect(0)?;
            return Err(error);
        }
        self.online = true;
        Ok(())
    }
    fn show(&mut self, text: &str) -> Result<(), Error> {
        self.ready()?;
        if text != "Hello" {
            return Err(Error::Unsupported);
        }
        let mut page=b"\x08\0\x10\x03\x1a\x21\x08\x01\x1a\x1a\x08\x0c\x10\x0c\x18\x98\x02\x20\x50\x48\x01\x52\x04main\x58\x01\x62\x05".to_vec();
        page.extend(text.as_bytes());
        page.extend([0x28, 0x90, 0x4e]);
        self.board.write(1, 0x5401, &page)
    }
    fn poll(&mut self) -> Result<Option<Input>, Error> {
        self.ready()?;
        match self.board.receive(1, 0x5402)?.as_deref() {
            None => Ok(None),
            Some([8, 2, 106, 4, 26, 2, 16, 1]) => Ok(Some(Input::Tap)),
            _ => Err(Error::Unsupported),
        }
    }
    fn disconnect(&mut self) -> Result<(), Error> {
        if !self.online {
            return Ok(());
        }
        self.online = false;
        let right = self.board.disconnect(1);
        right.and(self.board.disconnect(0))
    }
}
