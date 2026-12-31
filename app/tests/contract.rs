include!("../../testing/contract.rs");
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
#[test]
fn both_factories() {
    for device in [glasses_app::single(), glasses_app::dual()] {
        device.connect().unwrap();
        device.show("Hello".into()).unwrap();
        assert!(device.poll_tap().unwrap());
        device.disconnect().unwrap();
    }
}
