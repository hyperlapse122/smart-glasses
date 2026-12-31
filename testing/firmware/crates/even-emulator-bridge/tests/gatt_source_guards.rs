//! Pure wire-contract guards migrated from the source GATT transport tests.
use even_emulator_bridge::protocol::{decode_base64, encode_base64};
#[test]
fn canonical_base64_vectors_and_rejected_encodings() {
    assert_eq!(encode_base64(&[]), "");
    assert_eq!(decode_base64(""), Some(vec![]));
    assert_eq!(encode_base64(&[0]), "AA==");
    assert_eq!(encode_base64(&[1, 2]), "AQI=");
    assert_eq!(encode_base64(b"123456789"), "MTIzNDU2Nzg5");
    for length in 0..=64 {
        let bytes: Vec<u8> = (0..length)
            .map(|i| ((i * 37 + length) & 255) as u8)
            .collect();
        let encoded = encode_base64(&bytes);
        assert_eq!(decode_base64(&encoded), Some(bytes));
    }
    for invalid in [
        "A", "AA", "AAA", "!!!!", "QQ=A", "AAAA===", "AB==", "AQ=", "éééé", "A===", "====",
    ] {
        assert_eq!(decode_base64(invalid), None, "{invalid}");
    }
}
#[test]
fn source_uuid_routes_properties_and_mode_services() {
    use even_emulator_bridge::gatt::{self, PeerId as P, R1Mode, ServiceSupport, uuid};
    for (peer, service, characteristic, expected_service, expected_char) in [
        (
            P::G2R,
            "5450",
            "5402",
            uuid::G2_CONTROL_SERVICE,
            uuid::G2_CONTROL_NOTIFY,
        ),
        (
            P::G2L,
            "5450",
            "5402",
            uuid::G2_CONTROL_SERVICE,
            uuid::G2_CONTROL_NOTIFY,
        ),
        (
            P::G2L,
            "6450",
            "6402",
            uuid::G2_RENDER_SERVICE,
            uuid::G2_RENDER_NOTIFY,
        ),
        (
            P::R1,
            "BAE80001",
            "BAE80013",
            uuid::R1_MAIN_SERVICE,
            uuid::R1_MAIN_NOTIFY,
        ),
        (
            P::R1,
            "FE59",
            "8EC90001",
            uuid::R1_DFU_SERVICE,
            uuid::R1_DFU_CONTROL,
        ),
        (
            P::R1,
            "FE59",
            "8EC90002",
            uuid::R1_DFU_SERVICE,
            uuid::R1_DFU_PACKET,
        ),
        (
            P::R1,
            "FE59",
            "8EC90003",
            uuid::R1_DFU_SERVICE,
            uuid::R1_DFU_BUTTONLESS,
        ),
        (
            P::R1,
            uuid::R1_MAIN_SERVICE,
            uuid::R1_MAIN_NOTIFY,
            uuid::R1_MAIN_SERVICE,
            uuid::R1_MAIN_NOTIFY,
        ),
        (
            P::G2L,
            "1001",
            "0002",
            uuid::G2_OTA_SERVICE,
            uuid::G2_OTA_NOTIFY,
        ),
    ] {
        assert_eq!(
            gatt::resolve_notification(peer, service, characteristic),
            Some((expected_service, expected_char))
        );
    }
    assert!(gatt::resolve_notification(P::G2R, "6450", "6402").is_none());
    assert!(gatt::resolve_notification(P::R1, "5450", "5402").is_none());
    for (peer, uuid, device, channel) in [
        (P::G2R, uuid::G2_CONTROL_WRITE, "g2", "g2_r"),
        (P::G2L, uuid::G2_CONTROL_WRITE, "g2", "g2_l"),
        (P::R1, uuid::R1_MAIN_WRITE, "r1", "r1"),
        (P::R1, uuid::R1_DFU_CONTROL, "r1", uuid::R1_DFU_CONTROL),
        (P::G2R, uuid::G2_OTA_WRITE, "g2", "g2_r_ota"),
        (P::G2L, uuid::G2_OTA_WRITE, "g2", "g2_l_ota"),
    ] {
        let c = gatt::resolve_peer_characteristic(peer, uuid)
            .unwrap()
            .characteristic;
        let route = c.write_route.unwrap();
        assert_eq!((route.device, route.channel), (device, channel));
    }
    let write = gatt::resolve_peer_characteristic(P::G2R, uuid::G2_CONTROL_WRITE)
        .unwrap()
        .characteristic
        .properties;
    assert!(!write.write && write.write_without_response && !write.notify && !write.read);
    assert!(gatt::resolve_peer_characteristic(P::G2R, uuid::G2_RENDER_NOTIFY).is_none());
    assert!(
        gatt::resolve_peer_characteristic(P::G2L, uuid::G2_RENDER_NOTIFY)
            .unwrap()
            .characteristic
            .properties
            .notify
    );
    assert!(gatt::resolve_peer_characteristic(P::G2R, uuid::R1_MAIN_WRITE).is_none());
    assert!(gatt::resolve_peer_characteristic(P::R1, uuid::G2_OTA_WRITE).is_none());
    let packet = gatt::resolve_peer_characteristic(P::R1, uuid::R1_DFU_PACKET)
        .unwrap()
        .characteristic
        .properties;
    assert!(packet.write_without_response && !packet.write && !packet.notify);
    let buttonless = gatt::resolve_peer_characteristic(P::R1, uuid::R1_DFU_BUTTONLESS)
        .unwrap()
        .characteristic
        .properties;
    assert!(buttonless.write && buttonless.notify && !buttonless.write_without_response);
    let all = ServiceSupport {
        g2_ota: true,
        r1_dfu: true,
    };
    let ids = |mode| {
        gatt::peer_services(P::R1, mode, all)
            .iter()
            .flat_map(|service| service.characteristics.iter().map(|c| c.uuid))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(R1Mode::Application),
        [
            uuid::DEVICE_NAME,
            uuid::R1_MAIN_WRITE,
            uuid::R1_MAIN_NOTIFY,
            uuid::R1_DFU_BUTTONLESS
        ]
    );
    assert_eq!(
        ids(R1Mode::Bootloader),
        [uuid::R1_DFU_CONTROL, uuid::R1_DFU_PACKET]
    );
}
