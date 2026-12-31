pub use even_sdk as session;
use smart_glasses_core::{Ble, Capabilities, Error, Glasses, Input};

pub struct Driver<B> {
    pub board: B,
    open: [bool; 2],
    closing: bool,
}
impl<B> Driver<B> {
    pub fn new(board: B) -> Self {
        Self {
            board,
            open: [false; 2],
            closing: false,
        }
    }
    fn ready(&self) -> Result<(), Error> {
        (!self.closing && self.open == [true; 2])
            .then_some(())
            .ok_or(Error::InvalidState)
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
        if self.open.contains(&true) {
            return Err(Error::InvalidState);
        }
        self.board.connect(0, true, 0x5402)?;
        self.open[0] = true;
        if let Err(error) = self.board.connect(1, true, 0x5402) {
            self.disconnect()?;
            return Err(error);
        }
        self.open[1] = true;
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
        let mut frame = vec![0xaa, 0x21, 42, (page.len() + 2) as u8, 1, 1, 0xe0, 0x20];
        frame.extend(&page);
        frame.extend(crc(&page));
        self.board.write(1, 0x5401, &frame)
    }
    fn poll(&mut self) -> Result<Option<Input>, Error> {
        self.ready()?;
        match self.board.receive(1, 0x5402)?.as_deref() {
            None => Ok(None),
            Some(
                frame @ [
                    0xaa,
                    0x12,
                    _,
                    10,
                    1,
                    1,
                    0xe0,
                    1,
                    8,
                    2,
                    106,
                    4,
                    26,
                    2,
                    16,
                    1,
                    _,
                    _,
                ],
            ) if crc(&frame[8..16]) == frame[16..] => Ok(Some(Input::Tap)),
            _ => Err(Error::Unsupported),
        }
    }
    fn disconnect(&mut self) -> Result<(), Error> {
        self.closing = true;
        let mut result = Ok(());
        for peer in [1, 0] {
            if self.open[peer] {
                match self.board.disconnect(peer as u8) {
                    Ok(()) => self.open[peer] = false,
                    Err(e) => result = Err(e),
                }
            }
        }
        self.closing = self.open.contains(&true);
        result
    }
}
fn crc(bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xffffu16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc.to_le_bytes()
}
