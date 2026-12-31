//! Original public ring protocol vectors; vectors are independent source fixtures.
use even_protocol::crc::{crc16_modbus_default, crc32_ieee_default};
use even_protocol::r1::frame as ring;
fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn legacy_pair_roundtrip() {
    let bytes =
        ring::encode_legacy(8, 13, &[0x3f, 1, 1], 1, 0, 1, &[0x97, 0x19, 0x53, 0xf9]).unwrap();
    assert_eq!(bytes, hex("00971953f964016401000000080d003f0101"));
    let ring::DecodedFrame::Legacy(frame) = ring::decode(&bytes, None, true).unwrap() else {
        panic!("expected legacy")
    };
    assert!(!frame.v2);
    assert_eq!(
        (frame.seq, frame.cmd, frame.sub, frame.flags),
        (1, 8, 13, 0)
    );
    assert_eq!(frame.payload, [0x3f, 1, 1]);
}
#[test]
fn v2_pair_and_crc_validation() {
    let frame = ring::encode_v2(1, 0, 8, &[1], 1, 0, "app").unwrap();
    assert_eq!(frame[0], 0);
    assert_eq!(frame[5], 0x64);
    let parsed = ring::decode_frame_struct(&frame, None, true, true).unwrap();
    assert_eq!(parsed.variant, "app");
    assert!(parsed.crc16_ok);
    assert_eq!(
        (
            parsed.serial,
            parsed.module,
            parsed.cmd,
            parsed.sub,
            parsed.status,
            parsed.declared_length
        ),
        (1, 1, 0, 8, 0, 13)
    );
    assert_eq!(parsed.payload, [1]);
    assert_eq!(ring::encode_v2(1, 0, 8, &[1], 1, 0, "app").unwrap(), frame);
    assert_eq!(crc16_modbus_default(b"123456789"), 0x4b37);
    assert_eq!(crc32_ieee_default(b"123456789"), 0xcbf43926);
    let frame = ring::encode_v2(1, 0, 5, &[], 7, 0, "app").unwrap();
    assert!(
        ring::decode_frame_struct(&frame, None, true, true)
            .unwrap()
            .crc16_ok
    );
    let mut bad = frame;
    bad[12] ^= 1;
    assert!(!matches!(
        ring::decode(&bad, None, true),
        Ok(ring::DecodedFrame::V2(_))
    ));
}
#[test]
fn ack_and_wire_tables() {
    for (status, expected) in [
        (0, false),
        (2, false),
        (1, true),
        (3, true),
        (5, false),
        (9, false),
        (13, false),
    ] {
        assert_eq!(ring::is_ack(status) && ring::is_ok(status), expected);
    }
    assert_eq!(
        (
            ring::module_wire(0),
            ring::module_wire(1),
            ring::module_wire(2)
        ),
        (1, 2, 3)
    );
    assert_eq!(
        (ring::cmd_wire(1), ring::cmd_wire(9), ring::cmd_wire(10)),
        (1, 8, 9)
    );
    // Source uses ordinal lookup; compare the actual public lookup tables.
    assert_eq!(ring::sub_wire(1, 24), Some(1));
    assert_eq!(ring::sub_wire(1, 37), Some(4));
    assert_eq!(ring::sub_wire(7, 31), Some(0));
    assert_eq!(ring::sub_name(1, 1), "daily");
}
#[test]
fn malformed_and_firmware_vectors() {
    for bytes in [vec![], vec![1, 2, 3], vec![0; 18]] {
        assert!(ring::decode(&bytes, None, true).is_err());
    }
    let firmware = hex("00a25aac9264016401000300080d00a76400");
    let parsed = ring::decode_frame_struct(&firmware, None, true, true).unwrap();
    assert_eq!(parsed.variant, "firmware");
    assert_eq!((parsed.status, parsed.serial), (3, 1));
    assert_eq!(parsed.payload, [0]);
    assert!(parsed.crc16_ok);
    assert_eq!(
        ring::encode_v2(1, 0, 8, &[0], 1, 3, "firmware").unwrap(),
        firmware
    );
    let app = ring::encode_v2(1, 0, 8, &[1], 1, 0, "app").unwrap();
    assert_eq!(
        ring::decode_frame_struct(&app, None, true, true)
            .unwrap()
            .variant,
        "app"
    );
}
#[test]
fn captured_health_and_time_frame_vectors() {
    assert_eq!(
        HealthCommand::SportRunStart(&[1, 2, 3, 4])
            .encode_app(262)
            .unwrap(),
        hex("0045e1614d64036406010007001000576201020304")
    );
    assert_eq!(
        HealthCommand::TemperatureDaily(&day_selector_payload(3))
            .encode_app(260)
            .unwrap(),
        hex("00f7737055640264040100030110007c2e03000000")
    );
    let mut data = [0; 12];
    data[2..6].copy_from_slice(&1765000123u32.to_le_bytes());
    let frame = ring::encode_v2(1, 0, 5, &data, 6699, 2, "app").unwrap();
    assert_eq!(
        frame,
        hex("0080bfe9516401642b1a0200051800621d0000bbc33369000000000000")
    );
    for i in 5..frame.len() {
        let mut damaged = frame.clone();
        damaged[i] ^= 1;
        assert!(
            !matches!(
                ring::decode(&damaged, None, true),
                Ok(ring::DecodedFrame::V2(_))
            ),
            "byte {i}"
        );
    }
}

#[test]
fn health_commands_preserve_wire_coordinates_and_method() {
    let body: &[u8] = &[0x12, 0x34];
    for (command, coordinates, status, payload) in [
        (
            HealthCommand::HeartRateTestOpen { set_method: false },
            [2, 1, 4],
            0,
            &[][..],
        ),
        (
            HealthCommand::HeartRateTestOpen { set_method: true },
            [2, 1, 4],
            2,
            &[][..],
        ),
        (
            HealthCommand::HeartRateTestClose { set_method: true },
            [2, 1, 5],
            2,
            &[][..],
        ),
        (
            HealthCommand::Spo2TestOpen { set_method: false },
            [2, 2, 4],
            0,
            &[][..],
        ),
        (
            HealthCommand::HrvTestOpen { set_method: true },
            [2, 4, 4],
            2,
            &[][..],
        ),
        (HealthCommand::ActivityDaily(body), [2, 5, 1], 0, body),
        (HealthCommand::ActivityAllDay(body), [2, 5, 2], 0, body),
        (HealthCommand::SleepDaily(body), [2, 6, 1], 0, body),
        (
            HealthCommand::ForceAwakeSleep { set_method: true },
            [2, 6, 2],
            2,
            &[][..],
        ),
        (HealthCommand::SportRunStop(body), [3, 7, 1], 0, body),
        (
            HealthCommand::VivoTestOpen { set_method: false },
            [2, 8, 2],
            0,
            &[][..],
        ),
    ] {
        let bytes = command.encode_app(0x1234).unwrap();
        let frame = ring::decode_frame_struct(&bytes, Some("app"), true, true).unwrap();
        assert_eq!(
            [frame.module, frame.cmd, frame.sub],
            coordinates,
            "{command:?}"
        );
        assert_eq!(frame.status, status, "{command:?}");
        assert_eq!(frame.serial, 0x1234, "{command:?}");
        assert_eq!(frame.payload, payload, "{command:?}");
    }
    assert_eq!(day_selector_payload(0x8123_4567), [0x67, 0x45, 0x23, 0x81]);
}
#[test]
fn dfu_calc_crc_receipt_and_packet_range() {
    use even_protocol::r1::dfu;
    let calc = dfu::parse_response(&[0x60, 3, 1, 0x10, 0, 0, 0, 0x78, 0x56, 0x34, 0x12]).unwrap();
    assert_eq!(dfu::parse_calc_crc_response(&calc), Some((16, 0x12345678)));
    let receipt = dfu::DfuResponse {
        op: 5,
        status: 1,
        payload: vec![5, 0, 0, 0, 1, 2, 3, 4],
    };
    assert_eq!(dfu::parse_receipt(&receipt), Some((5, 0x04030201)));
    assert_eq!(
        dfu::packets(&[1, 2, 3, 4], 1, Some(4), dfu::PACKET_SIZE),
        vec![vec![2, 3, 4]]
    );
}
#[test]
fn evenota_rejects_malformed_bundle_boundaries() {
    use even_protocol::g2::ota::{EVENOTA_MAGIC, parse_bundle_typed};
    assert!(
        parse_bundle_typed(&[])
            .unwrap_err()
            .to_string()
            .contains("Not an EVENOTA firmware bundle")
    );
    let mut header = vec![0; 0x40];
    header[..EVENOTA_MAGIC.len()].copy_from_slice(EVENOTA_MAGIC);
    assert!(
        parse_bundle_typed(&header)
            .unwrap_err()
            .to_string()
            .contains("Expected 5 or 6 G2 components")
    );
    assert!(
        parse_bundle_typed(EVENOTA_MAGIC)
            .unwrap_err()
            .to_string()
            .contains("EVENOTA header truncated")
    );
}

use even_protocol::r1::phone::*;
fn system(bytes: &[u8], sub: u8, status: u8) -> ring::R1Frame {
    let f = ring::decode_frame_struct(bytes, None, true, true).unwrap();
    assert_eq!((f.module, f.cmd, f.sub, f.status), (1, 0, sub, status));
    assert!(f.crc16_ok);
    f
}
#[test]
fn settings_ordinals_and_signed_zone_offsets() {
    for (ordinal, sub) in [(12, 14), (13, 15)] {
        let request =
            ring::encode_v2(1, 0, ring::sub_wire(0, ordinal).unwrap(), &[], 2, 0, "app").unwrap();
        let f = system(&request, sub, 0);
        assert_eq!(ring::sub_ordinal(0, i64::from(f.sub)), Some(ordinal));
    }
    for (serial, timezone_hours, offset) in
        [(4, 0, [0, 0]), (41, 9, [9, 0]), (42, -5, [0xfb, 0xff])]
    {
        let c = even_protocol::mobile::DeviceTime {
            unix_sec: 0x69dd330c,
            timezone_hours,
        };
        let build = || ring::encode_v2(1, 0, 5, &c.r1_payload(), serial, 2, "app").unwrap();
        let b = build();
        assert_eq!(b, build());
        let f = system(&b, 5, 2);
        assert_eq!(f.payload.len(), 12);
        assert_eq!(&f.payload[..2], &offset);
        assert_eq!(&f.payload[2..6], &[0x0c, 0x33, 0xdd, 0x69]);
    }
    assert!("1.5".parse::<i16>().is_err());
}
#[test]
fn provisioning_value_encoding_and_status_prefix() {
    let request = ring::encode_v2(1, 0, 11, &[], 5, 0, "app").unwrap();
    let req = system(&request, 11, 0);
    assert!(req.payload.is_empty());
    assert!(provisioning_status(&req).is_none());
    let ascii = "x".repeat(64);
    let value = ProvisionedValue::Text(&ascii);
    assert!(value.matches_provisioning_size());
    assert!(!ProvisionedValue::Text("abc123").matches_provisioning_size());
    assert!(!ProvisionedValue::Text(&"€".repeat(64)).matches_provisioning_size());
    let bytes = system(&value.encode(6).unwrap(), 12, 2).payload;
    assert_eq!(bytes[0], 64);
    assert_eq!(&bytes[1..], ascii.as_bytes());
    let encoded = ProvisionedValue::Text("é").encode(7).unwrap();
    assert_eq!(system(&encoded, 12, 2).payload, [1, 0xc3, 0xa9]);
    let raw: Vec<u8> = (0x80..0xc0).collect();
    let encoded = ProvisionedValue::Raw(&raw).encode(8).unwrap();
    let p = system(&encoded, 12, 2).payload;
    assert_eq!(p[0], 64);
    assert_eq!(&p[1..], raw.as_slice());
    for (data, status, prefix, uuid) in [
        (
            b"\x01\x24ring-uuid-1234".as_slice(),
            1,
            0x24,
            "ring-uuid-1234",
        ),
        (&[0], 0, 0, ""),
        (b"\x01\x00abc\0\0", 1, 0, "abc"),
    ] {
        let f = system(
            &ring::encode_v2(1, 0, 11, data, 9, 0, "app").unwrap(),
            11,
            0,
        );
        let p = provisioning_status(&f).unwrap();
        assert_eq!(
            (p.status, p.prefix_byte, p.uuid.as_str()),
            (status, prefix, uuid)
        );
    }
}
#[test]
fn legacy_heart_rate_push() {
    let b =
        hex("001234567864016410000200012400670b0310ff406adc692331dd69510b5656560c5353530e515151");
    let ring::DecodedFrame::Legacy(f) = ring::decode(&b, None, true).unwrap() else {
        panic!()
    };
    let push = LegacyHealthPush::parse(&f).unwrap();
    assert_eq!(push.kind, "heartRate");
    assert_eq!(push.estimated_bpm(), Some(86));
}
#[test]
fn both_lenses_in_order_and_delete_info() {
    let right = "02:10:20:80:FE:40";
    assert_eq!(mac_reversed(right), Some([0x40, 0xfe, 0x80, 0x20, 0x10, 2]));
    assert!(mac_reversed("not-a-mac").is_none());
    let body = system(
        &link_to_glasses(right, "11:22:33:44:55:66", 7).unwrap(),
        10,
        0,
    )
    .payload;
    assert_eq!(body, hex("40fe80201002665544332211"));
    let f = system(&delete_info(9, 2).unwrap(), 132, 2);
    assert_eq!(ring::sub_ordinal(0, 132), Some(23));
    assert_eq!(f.payload, [2]);
    assert!(delete_info(10, 3).is_err());
}
#[test]
fn settings_payload_layout_and_display() {
    let health = health_settings(0x69dd330c, true);
    assert_eq!(&health[..5], &[0x0c, 0x33, 0xdd, 0x69, 1]);
    assert_eq!(&health[5..], &[0; 19]);
    let describe =
        |b: &[u8], sys| describe_settings(&even_protocol::mobile::encode_hex(&b[..12], ""), sys);
    assert!(describe(&health, false).contains("health_enable=1"));
    let cfg = system_settings(0x69dd330c, 0, 1, [1, 2, 3, 4, 5, 6]);
    assert_eq!(&cfg[4..12], &[0, 1, 1, 2, 3, 4, 5, 6]);
    assert_eq!(&cfg[12..], &[0; 12]);
    assert!(describe(&cfg, true).contains("sw_type=0 sw_status=1"));
}
#[test]
fn convert_only_complete_v2_frames() {
    let app = ring::encode_v2(1, 0, 8, &[1], 1, 0, "app").unwrap();
    let expected = hex("00570e230164016401000000080d0026b101");
    let converted = firmware_variant(&app).unwrap();
    assert_eq!(converted, expected);
    let f = system(&converted, 8, 0);
    assert_eq!(f.variant, "firmware");
    assert_eq!(f.serial, 1);
    assert_eq!(f.payload, [1]);
    for b in [
        expected,
        hex("00971953f964016401000000080d003f0101"),
        vec![0, 0x11, 0x22],
    ] {
        assert_eq!(firmware_variant(&b).unwrap(), b);
    }
}
