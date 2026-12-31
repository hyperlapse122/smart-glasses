include!("../../contract.rs");
use g2_simulator::Board;
impl Fixture for Board {
    fn connected(&self) -> [bool; 2] {
        self.links()
    }
    fn page_visible(&self) -> bool {
        self.visible()
    }
    fn tap_and_advance(&mut self) {
        self.click().unwrap();
        self.advance(500)
    }
}
#[test]
fn dual_lens_contract() {
    contract(Board::default())
}
#[test]
fn release_rejects_unknown_and_unused_peers() {
    let mut board = Board::default();
    for peer in [0, 1, 2, u8::MAX] {
        assert_eq!(board.disconnect(peer), Err(Error::Unsupported));
    }
    board.connect(0, true, 0x5402).unwrap();
    assert_eq!(board.disconnect(1), Err(Error::Unsupported));
    assert_eq!(board.links(), [true, false]);
}

#[test]
fn unsupported_and_isolated() {
    let mut a = Driver::new(Board::default());
    let mut b = Driver::new(Board::default());
    a.connect().unwrap();
    b.connect().unwrap();
    assert_eq!(a.show("Other"), Err(smart_glasses::Error::Unsupported));
    a.show("Hello").unwrap();
    a.board.click().unwrap();
    b.board.advance(500);
    assert_eq!(a.poll().unwrap(), None);
    a.board.advance(500);
    assert_eq!(a.poll().unwrap(), Some(Input::Tap));
    assert!(!b.board.visible());
}

use smart_glasses::Error;
struct Fault {
    fail_second: bool,
    fail_close: Option<u8>,
    closed: Vec<u8>,
}
impl Ble for Fault {
    fn connect(&mut self, peer: u8, _: bool, _: u16) -> Result<(), Error> {
        if peer == 1 && self.fail_second {
            Err(Error::Transport)
        } else {
            Ok(())
        }
    }
    fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
        self.closed.push(peer);
        if self.fail_close == Some(peer) {
            self.fail_close = None;
            return Err(Error::Transport);
        }
        Ok(())
    }
    fn write(&mut self, _: u8, _: u16, _: &[u8]) -> Result<(), Error> {
        panic!("closed")
    }
    fn receive(&mut self, _: u8, _: u16) -> Result<Option<Vec<u8>>, Error> {
        panic!("closed")
    }
}
#[test]
fn retry_only_unreleased_links() {
    for rollback in [true, false] {
        let mut d = Driver::new(Fault {
            fail_second: rollback,
            fail_close: Some(if rollback { 0 } else { 1 }),
            closed: vec![],
        });
        if rollback {
            assert_eq!(d.connect(), Err(Error::Transport))
        } else {
            d.connect().unwrap();
            assert_eq!(d.disconnect(), Err(Error::Transport))
        }
        assert_eq!(d.connect(), Err(Error::InvalidState));
        assert_eq!(d.poll(), Err(Error::InvalidState));
        d.disconnect().unwrap();
        d.disconnect().unwrap();
        assert_eq!(
            d.board.closed,
            if rollback { vec![0, 0] } else { vec![1, 0, 1] }
        );
    }
}

#[test]
fn unverified_repetitions_fail() {
    let mut d = Driver::new(Board::default());
    d.connect().unwrap();
    d.show("Hello").unwrap();
    assert_eq!(d.show("Hello"), Err(Error::Unsupported));
    d.board.tap_and_advance();
    assert_eq!(d.poll().unwrap(), Some(Input::Tap));
    d.board.tap_and_advance();
    assert_eq!(d.poll().unwrap(), Some(Input::Tap));
    assert_eq!(d.board.click(), Err(Error::Unsupported));
    d.disconnect().unwrap();
    assert_eq!(d.poll(), Err(Error::InvalidState));
}
