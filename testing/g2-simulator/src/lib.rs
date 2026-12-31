use smart_glasses::{Ble, Error};

pub mod peers;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Link {
    #[default]
    Unused,
    Connected,
    Released,
}

#[derive(Default)]
pub struct Board {
    links: [Link; 2],
    now: u64,
    due: Option<u64>,
    visible: bool,
    auto: bool,
    clicks: u8,
}
impl Board {
    pub fn tutorial() -> Self {
        Self {
            auto: true,
            ..Self::default()
        }
    }
    pub fn links(&self) -> [bool; 2] {
        self.links.map(|link| link == Link::Connected)
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn advance(&mut self, ms: u64) {
        self.now = self.now.saturating_add(ms);
    }
    pub fn click(&mut self) -> Result<(), Error> {
        if !self.visible || self.due.is_some() || self.clicks >= 2 {
            return Err(Error::Unsupported);
        }
        self.clicks += 1;
        self.due = Some(self.now.saturating_add(500));
        Ok(())
    }
}
impl Ble for Board {
    fn connect(&mut self, peer: u8, bond: bool, notify: u16) -> Result<(), Error> {
        if !bond
            || notify != 0x5402
            || peer > 1
            || self.links[peer as usize] == Link::Connected
            || (peer == 1 && self.links[0] != Link::Connected)
        {
            return Err(Error::Unsupported);
        }
        self.links[peer as usize] = Link::Connected;
        Ok(())
    }
    fn write(&mut self, peer: u8, ch: u16, bytes: &[u8]) -> Result<(), Error> {
        if self.links() != [true, true]
            || self.visible
            || (peer, ch) != (1, 0x5401)
            || bytes
                != [
                    170, 33, 42, 41, 1, 1, 224, 32, 8, 0, 16, 3, 26, 33, 8, 1, 26, 26, 8, 12, 16,
                    12, 24, 152, 2, 32, 80, 72, 1, 82, 4, 109, 97, 105, 110, 88, 1, 98, 5, 72, 101,
                    108, 108, 111, 40, 144, 78, 18, 42,
                ]
        {
            return Err(Error::Unsupported);
        }
        self.visible = true;
        if self.auto {
            self.click()?;
            self.advance(500)
        }
        Ok(())
    }
    fn receive(&mut self, peer: u8, ch: u16) -> Result<Option<Vec<u8>>, Error> {
        if self.links() != [true, true] || (peer, ch) != (1, 0x5402) {
            return Err(Error::Unsupported);
        }
        if self.due.is_some_and(|t| t <= self.now) {
            self.due = None;
            return Ok(Some(TAP.to_vec()));
        }
        Ok(None)
    }
    fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
        let link = self
            .links
            .get_mut(usize::from(peer))
            .ok_or(Error::Unsupported)?;
        match link {
            Link::Unused => return Err(Error::Unsupported),
            Link::Released => return Ok(()),
            Link::Connected => *link = Link::Released,
        }
        self.visible = false;
        self.clicks = 0;
        self.due = None;
        Ok(())
    }
}

const TAP: &[u8] = &[
    170, 18, 164, 10, 1, 1, 224, 1, 8, 2, 106, 4, 26, 2, 16, 1, 37, 17,
];
