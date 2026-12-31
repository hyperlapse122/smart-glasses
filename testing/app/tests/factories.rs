#![cfg(feature = "simulator")]

#[test]
fn both_factories() {
    for device in [glasses_app::single(), glasses_app::dual()] {
        device.connect().unwrap();
        device.show("Hello".into()).unwrap();
        assert!(device.poll_tap().unwrap());
        device.disconnect().unwrap();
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
