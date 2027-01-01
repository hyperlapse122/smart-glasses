use even_emulator_core::crc::{crc16_modbus, crc32_ieee_default, crc32c_default};
use even_emulator_core::r1::frame as f;

fn hex(s: &str) -> Vec<u8> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..clean.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn known_crc_vectors() {
    assert_eq!(crc16_modbus(b"123456789", 0xFFFF), 0x4B37);
    assert_eq!(crc32_ieee_default(b"123456789"), 0xCBF43926);
    assert_eq!(crc32c_default(b"123456789"), 0xC052A8C8);
}

#[test]
fn known_fixed_vectors() {
    let model = hex("64016434120000010c008b5e");
    let outer = hex("00565c87ff64016434120000010c008b5e");
    assert_eq!(
        f::encode_command(0, 0, 0, &[], 0x1234, 0, "firmware").unwrap(),
        outer
    );
    assert_eq!(f::encode_model(1, 0, 1, &[], 0x1234, 0).unwrap(), model);
    let dec = f::decode_frame_struct(&outer, None, true, true).unwrap();
    assert_eq!(dec.crc16, 0x5E8B);
    assert_eq!(dec.status, 0x00);
    assert_eq!(dec.serial, 0x1234);

    let resp_model = hex("640164341203000113007d7001010100000000");
    let resp = f::encode_v2(1, 0, 1, &[1, 1, 1, 0, 0, 0, 0], 0x1234, 0x03, "firmware").unwrap();
    assert_eq!(&resp[5..], &resp_model[..]);
    assert_eq!(u16::from_le_bytes([resp_model[10], resp_model[11]]), 0x707D);
    assert_eq!(&resp[1..5], &crc32c_default(&resp_model).to_le_bytes());

    let hs_req_model = hex("640164020000000e0c00202b");
    let hs_req_outer = hex("0053d8aa05640164020000000e0c00202b");
    assert_eq!(
        f::encode_command(0, 0, 12, &[], 2, 0, "firmware").unwrap(),
        hs_req_outer
    );
    assert_eq!(
        &f::encode_v2(1, 0, 0x0E, &[], 2, 0, "firmware").unwrap()[5..],
        &hs_req_model[..]
    );

    let hs_resp_model = hex("640164020003000e1800e598443322110100000000000000");
    let hs_resp = f::encode_v2(
        1,
        0,
        0x0E,
        &hex("443322110100000000000000"),
        2,
        0x03,
        "firmware",
    )
    .unwrap();
    assert_eq!(&hs_resp[5..], &hs_resp_model[..]);
    assert_eq!(
        u16::from_le_bytes([hs_resp_model[10], hs_resp_model[11]]),
        0x98E5
    );

    let ss_resp_model = hex("640164020003000f18000540000000000001000000000000");
    let ss_resp = f::encode_v2(
        1,
        0,
        0x0F,
        &hex("000000000001000000000000"),
        2,
        0x03,
        "firmware",
    )
    .unwrap();
    assert_eq!(&ss_resp[5..], &ss_resp_model[..]);
    assert_eq!(
        u16::from_le_bytes([ss_resp_model[10], ss_resp_model[11]]),
        0x4005
    );

    let mut algo_model = hex("640164020003000b2500f7c7");
    algo_model.extend_from_slice(&[0u8; 25]);
    let algo = f::encode_v2(1, 0, 0x0B, &[0u8; 25], 2, 0x03, "firmware").unwrap();
    assert_eq!(&algo[5..], &algo_model[..]);
    assert_eq!(u16::from_le_bytes([algo_model[10], algo_model[11]]), 0xC7F7);

    let mut set_key_payload = vec![64u8];
    set_key_payload.extend_from_slice(&[b'A'; 64]);
    let set_req = f::encode_command(0, 0, 11, &set_key_payload, 9, 0x02, "firmware").unwrap();
    let dec_key = f::decode_frame_struct(&set_req, None, true, true).unwrap();
    assert_eq!(dec_key.declared_length as usize, 12 + 65);
    let ack = f::encode_ack(&dec_key, &[], 0, "firmware", None).unwrap();
    let ack_frame = f::decode_frame_struct(&ack, None, true, true).unwrap();
    assert_eq!(ack_frame.module, 1);
    assert_eq!(ack_frame.cmd, 0);
    assert_eq!(ack_frame.sub, 0x0C);
    assert_eq!(ack_frame.serial, 9);
    assert_eq!(ack_frame.status, 0x03);
    assert_eq!(ack_frame.declared_length, 12);
}

#[test]
fn legacy_fallback_roundtrip() {
    let raw = f::encode_legacy(0x08, 0x0D, &hex("3f0101"), 1, 0, 1, &hex("971953f9")).unwrap();
    assert_eq!(raw, hex("00971953f964016401000000080d003f0101"));
    match f::decode(&raw, None, true).unwrap() {
        f::DecodedFrame::Legacy(legacy) => {
            assert_eq!(legacy.cmd, 0x08);
            assert_eq!(legacy.sub, 0x0D);
            assert_eq!(legacy.payload, hex("3f0101"));
            assert_eq!(legacy.seq, 1);
            assert_eq!(legacy.flags, 0);
            assert_eq!(legacy.seq_group, 1);
            assert_eq!(legacy.hash, hex("971953f9"));
            let d = legacy.to_dict();
            assert_eq!(d["v2"], false);
            assert_eq!(d["hash"], "971953f9");
            assert_eq!(d["payload"], "3f0101");
        }
        _ => panic!("expected legacy frame"),
    }
    let v2 = f::encode_command(0, 0, 0, &[], 1, 0, "firmware").unwrap();
    assert!(matches!(
        f::decode(&v2, None, true).unwrap(),
        f::DecodedFrame::V2(_)
    ));
}
