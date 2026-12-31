use g2_driver::Driver;
use smart_glasses::{Ble, Glasses, Input};
trait Fixture: Ble {
    fn connected(&self) -> [bool; 2];
    fn page_visible(&self) -> bool;
    fn tap_and_advance(&mut self);
}
fn contract(board: impl Fixture) {
    let mut glasses = Driver::new(board);
    glasses.connect().unwrap();
    assert_eq!(glasses.board.connected(), [true, true]);
    glasses.show("Hello").unwrap();
    assert!(glasses.board.page_visible());
    assert_eq!(glasses.poll().unwrap(), None);
    for _ in 0..2 {
        glasses.board.tap_and_advance();
        assert_eq!(glasses.poll().unwrap(), Some(Input::Tap));
        assert_eq!(glasses.poll().unwrap(), None);
    }
    glasses.disconnect().unwrap();
    assert_eq!(glasses.board.connected(), [false, false]);
}
