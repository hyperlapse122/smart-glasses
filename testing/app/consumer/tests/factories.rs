mod tutorial {
    use smart_glasses::{Ble, Error};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    include!("../../../../examples/hello.rs");

    #[test]
    fn both_factories() {
        main().unwrap();
        greet(&glasses_app::dual()).unwrap();
    }

    struct FailingConnection(Arc<AtomicUsize>);

    impl Ble for FailingConnection {
        fn connect(&mut self, peer: u8, _: bool, _: u16) -> Result<(), Error> {
            match peer {
                0 => Ok(()),
                _ => Err(Error::Transport),
            }
        }
        fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
            assert_eq!(peer, 0);
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Err(Error::Transport),
                _ => Ok(()),
            }
        }
        fn write(&mut self, _: u8, _: u16, _: &[u8]) -> Result<(), Error> {
            panic!("the second link failed")
        }
        fn receive(&mut self, _: u8, _: u16) -> Result<Option<Vec<u8>>, Error> {
            panic!("the second link failed")
        }
    }

    #[test]
    fn tutorial_releases_the_first_link_after_rollback_fails() {
        let closes = Arc::new(AtomicUsize::new(0));
        let device = glasses_app::with_transport(FailingConnection(closes.clone()));
        assert!(greet(&device).is_err());
        assert_eq!(closes.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn device_capabilities() {
    for (d, expected) in [
        (glasses_app::single(), (320, 160, false)),
        (glasses_app::dual(), (576, 288, true)),
    ] {
        assert_eq!(
            (
                d.width().unwrap(),
                d.height().unwrap(),
                d.microphone().unwrap()
            ),
            expected
        );
    }
}
