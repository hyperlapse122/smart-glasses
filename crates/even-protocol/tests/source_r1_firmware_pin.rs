use even_protocol::r1::dfu::{CURRENT_FIRMWARE, PREVIOUS_FIRMWARE};

#[test]
fn official_archive_pins_remain_available() {
    assert_eq!(CURRENT_FIRMWARE.version, "2.5.1.0007");
    assert_eq!(CURRENT_FIRMWARE.application_size, 624_852);
    assert_eq!(
        CURRENT_FIRMWARE.archive_sha256,
        "488a941ab47afc04d63863e26285fc62a02e1f566a9c62b4b42c2cc2fe0435a6"
    );
    assert_eq!(PREVIOUS_FIRMWARE.version, "2.5.0.0005");
    assert_eq!(
        PREVIOUS_FIRMWARE.archive_sha256,
        "8f54bee3ae7eea0b3a442dd59201eedf07262a17e54130fa4e018f4cad94a0e8"
    );
}
