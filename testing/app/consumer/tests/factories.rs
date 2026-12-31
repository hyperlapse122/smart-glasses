mod tutorial {
    use smart_glasses::{Ble, Error};
    use std::sync::{Arc, Mutex};

    include!("../../../../examples/hello.rs");

    #[test]
    fn both_factories() {
        main().unwrap();
        greet(&glasses_app::dual()).unwrap();
    }

    struct FlakyLinks {
        fail_connect: bool,
        failed_closes: usize,
        closes: Arc<Mutex<Vec<u8>>>,
    }

    impl Ble for FlakyLinks {
        fn connect(&mut self, peer: u8, _: bool, _: u16) -> Result<(), Error> {
            if self.fail_connect && peer == 1 {
                return Err(Error::Transport);
            }
            Ok(())
        }
        fn disconnect(&mut self, peer: u8) -> Result<(), Error> {
            self.closes.lock().unwrap().push(peer);
            if self.failed_closes > 0 {
                self.failed_closes -= 1;
                return Err(Error::Transport);
            }
            Ok(())
        }
        fn write(&mut self, _: u8, _: u16, _: &[u8]) -> Result<(), Error> {
            panic!("unexpected write")
        }
        fn receive(&mut self, _: u8, _: u16) -> Result<Option<Vec<u8>>, Error> {
            panic!("unexpected read")
        }
    }

    #[test]
    fn tutorial_releases_the_first_link_after_rollback_fails() {
        let closes = Arc::new(Mutex::new(Vec::new()));
        let device = glasses_app::with_transport(FlakyLinks {
            fail_connect: true,
            failed_closes: 1,
            closes: closes.clone(),
        });
        assert!(greet(&device).is_err());
        assert_eq!(*closes.lock().unwrap(), [0, 0]);
    }

    #[test]
    fn cleanup_retries_unreleased_links_once_and_reports_persistent_failure() {
        for (failures, expected) in [(1, vec![1, 0, 1]), (4, vec![1, 0, 1, 0])] {
            let closes = Arc::new(Mutex::new(Vec::new()));
            let device = glasses_app::with_transport(FlakyLinks {
                fail_connect: false,
                failed_closes: failures,
                closes: closes.clone(),
            });
            device.connect().unwrap();
            let result = device.disconnect();
            assert_eq!(*closes.lock().unwrap(), expected);
            assert_eq!(result.is_ok(), failures == 1);
            if result.is_err() {
                assert!(device.connect().is_err());
                device.disconnect().unwrap();
            }
            device.connect().unwrap();
            device.disconnect().unwrap();
        }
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
