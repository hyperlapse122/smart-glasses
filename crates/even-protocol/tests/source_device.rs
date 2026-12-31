use even_protocol::device::{Family, Side, is_mac_address};

#[test]
fn model_names_and_labels_match_the_source() {
    assert_eq!(
        [Family::G2, Family::R1, Family::Unknown].map(|family| (family.as_str(), family.label())),
        [("G2", "Even G2"), ("R1", "Even R1"), ("UNKNOWN", "Other")]
    );
    assert_eq!(
        [Side::Left, Side::Right].map(|side| (side.as_str(), side.label())),
        [("LEFT", "Left"), ("RIGHT", "Right")]
    );
}

#[test]
fn gatt_mac_address_uses_six_colon_delimited_ascii_hex_octets() {
    assert!(is_mac_address("01:aB:2c:3D:ef:00"));
    for invalid in [
        "",
        "01:ab:2c:3d:ef",
        "01:ab:2c:3d:ef:00:42",
        "01-ab-2c-3d-ef-00",
        "01ab2c3def00",
        "01:ab:2c:3d:ef:0g",
        "01:ab:2c:3d:ef:0",
        "01:ab:2c:3d:ef:00\n",
        " 01:ab:2c:3d:ef:00",
    ] {
        assert!(!is_mac_address(invalid), "{invalid:?}");
    }
}
