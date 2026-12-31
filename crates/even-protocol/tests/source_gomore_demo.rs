//! Pinned GoMore demo command and heuristic/strict parser vectors.
use even_protocol::r1::{frame, health};
fn wire(module: u8, cmd: u8, sub: u8, payload: &[u8], serial: u16) -> Vec<u8> {
    frame::encode_v2(module, cmd, sub, payload, serial, 0, "firmware").unwrap()
}
#[test]
fn r1_health_commands_and_parsers_match_source_demo() {
    for (serial, module, cmd, sub, ordinal) in [
        (1, 2, 1, 4, 37),
        (2, 2, 2, 4, 39),
        (3, 2, 4, 4, 36),
        (4, 3, 7, 0, 31),
    ] {
        let f = frame::decode_frame_struct(&wire(module, cmd, sub, &[], serial), None, true, true)
            .unwrap();
        assert_eq!(
            (f.module, f.cmd, f.sub, f.serial),
            (module, cmd, sub, serial)
        );
        assert_eq!(f.command().unwrap().sub, ordinal);
    }
    let state = health::parse(&wire(3, 9, 0, &[0, 0, 0, 0, 0, 3], 5), true).unwrap();
    assert_eq!(state.metric, "sportState");
    assert_eq!(state.values["stateCode"], 3);
    let run = wire(
        3,
        8,
        0,
        &[0, 0, 0, 0x10, 0x0e, 0, 0, 0x80, 0x0b, 0x40, 0x1f, 0, 0],
        6,
    );
    let parsed = health::parse(&run, true).unwrap();
    assert_eq!(parsed.metric, "sportRunData");
    assert!(parsed.summary.contains("duration="));
    let vivo = health::parse(&wire(2, 8, 2, &[0, 1, 2, 3, 4, 5, 2], 7), true).unwrap();
    assert_eq!(vivo.metric, "vivo");
    assert_eq!(vivo.values["resultType"], 2);
    let run12 = wire(3, 8, 0, &[0; 12], 8);
    assert_eq!(health::parse(&run12, true).unwrap().values["calories"], 0);
    assert!(
        !health::parse(&run12, false)
            .unwrap()
            .values
            .contains_key("calories")
    );
    assert_eq!(health::parse(&run, false).unwrap().values["calories"], 8000);
    let high = health::parse(&wire(3, 8, 0, &[255; 13], 9), false).unwrap();
    assert_eq!(high.values["duration"], u32::MAX as u64);
    assert_eq!(high.values["calories"], u32::MAX as u64);
    assert_eq!(
        health::parse(&wire(2, 3, 1, &[0x70, 0x0e], 9), true)
            .unwrap()
            .values["temperature"],
        3696
    );
    let hrv = wire(2, 4, 1, &[0x30, 0], 10);
    assert_eq!(health::parse(&hrv, true).unwrap().values["hrv"], 48);
    assert!(health::parse(&hrv, false).unwrap().values.is_empty());
    for (module, cmd, serial) in [(1, 8, 11), (1, 9, 12), (2, 9, 13)] {
        let f = frame::decode_frame_struct(&wire(module, cmd, 0, &[0], serial), None, true, true)
            .unwrap();
        assert!(f.command().is_none());
    }
}
