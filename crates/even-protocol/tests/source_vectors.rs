use even_protocol::crc::{
    crc16_ccitt_false, crc16_ccitt_false_default as crc16, crc32_ieee_default, crc32c_default,
};
use even_protocol::g2::frame::{G2Reassembler, encode_frame, parse_frame, try_encode_frame};

#[test]
fn crc_vectors_and_multipart() {
    assert_eq!(crc16(b"123456789"), 0x29b1);
    assert_eq!(crc16(&[0x08, 0x0c, 0x10, 0x4f, 0x72, 0]), 0xcc79);
    assert_eq!(crc16(&[]), 0xffff);
    assert_eq!(
        crc16(
            &[
                0xff, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', 0xee
            ][1..10]
        ),
        0x29b1
    );
    assert_eq!(crc16_ccitt_false(b"56789", crc16(b"1234")), 0x29b1);
    assert_eq!(
        crc16_ccitt_false(b"56789", crc16_ccitt_false(&[], crc16(b"1234"))),
        0x29b1
    );
    let bytes: Vec<u8> = (0..1024)
        .map(|i| ((i * 197 + (i >> 2)) & 255) as u8)
        .collect();
    for length in 0..=bytes.len() {
        let payload = &bytes[..length];
        let mut expected = 0xffffu16;
        for byte in payload {
            expected ^= (*byte as u16) << 8;
            for _ in 0..8 {
                expected = if expected & 0x8000 != 0 {
                    (expected << 1) ^ 0x1021
                } else {
                    expected << 1
                };
            }
        }
        assert_eq!(crc16(payload), expected);
        let mid = length / 2;
        assert_eq!(
            crc16_ccitt_false(&payload[mid..], crc16(&payload[..mid])),
            expected
        );
    }
    assert_eq!(crc32_ieee_default(b"123456789"), 0xcbf43926);
    assert_eq!(crc32c_default(&[]), 0);
    assert_eq!(crc32c_default(&[0]), 0);
    assert_eq!(crc32c_default(b"123456789"), 0xc052a8c8);
}

#[test]
fn unicode_fragmentation_preserves_original_text_at_every_mtu() {
    let text = "알림 👨‍👩‍👧‍👦 🇰🇷 e\u{301} ".repeat(4);
    let payload = text.as_bytes();
    for mtu in [23, 24, 29, 30, 247, 517] {
        let frames = try_encode_frame(payload, 0xe0, 0x20, mtu, 19, 1, 2).unwrap();
        let mut r = G2Reassembler::default();
        let mut message = None;
        for frame in frames {
            assert!(frame.len() <= mtu - 3);
            message = r.feed(&frame, None).or(message);
        }
        let m = message.unwrap();
        assert!(m.crc_ok);
        assert_eq!(std::str::from_utf8(&m.payload).unwrap(), text);
    }
}

#[test]
fn frame_limits_and_captured_single_packet() {
    let frames = try_encode_frame(&vec![0; 2038], 0xe0, 0x20, 23, 1, 1, 2).unwrap();
    assert_eq!(frames.len(), 255);
    let mut r = G2Reassembler::default();
    let mut complete = None;
    for frame in frames {
        complete = r.feed(&frame, None).or(complete);
    }
    assert!(complete.unwrap().crc_ok);
    assert!(try_encode_frame(&vec![0; 2100], 0xe0, 0x20, 23, 1, 1, 2).is_err());
    let payload = [8, 12, 16, 79, 114, 0];
    let frames = encode_frame(&payload, 0xe0, 0x20, 247, 7, 1, 2);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0],
        [
            0xaa, 0x21, 7, 8, 1, 1, 0xe0, 0x20, 8, 12, 16, 79, 114, 0, 0x79, 0xcc
        ]
    );
    let frame = parse_frame(&frames[0]).unwrap();
    assert_eq!(frame.payload, payload);
    assert_eq!(frame.crc, Some(0xcc79));
    assert_eq!((frame.src, frame.dest), (1, 2));
    let heartbeat = encode_frame(&[8, 14, 16, 79, 106, 0], 0x80, 0, 247, 9, 1, 2);
    assert_eq!(heartbeat[0][7], 0);
    assert!(!parse_frame(&heartbeat[0]).unwrap().sync_both);
}

#[test]
fn fragmentation_bad_crc_and_threshold() {
    let payload: Vec<u8> = (0..500).map(|i| ((i * 31 + 7) & 255) as u8).collect();
    let frames = encode_frame(&payload, 0xe0, 0x20, 247, 42, 1, 2);
    assert!(frames.len() > 1);
    let mut r = G2Reassembler::default();
    let mut complete = None;
    for (i, frame) in frames.iter().enumerate() {
        assert!(frame.len() <= 247);
        assert_eq!(frame[2], 42);
        assert_eq!(frame[4] as usize, frames.len());
        assert_eq!(frame[5] as usize, i + 1);
        assert_eq!(frame.len(), 8 + frame[3] as usize);
        if i == frames.len() - 1 {
            assert!((1..=230).contains(&(frame[3] - 2)));
        } else {
            assert!(frame[3] <= 232);
        }
        complete = r.feed(frame, None).or(complete);
    }
    let m = complete.unwrap();
    assert_eq!(m.payload, payload);
    assert!(m.crc_ok);
    let mut frames = encode_frame(&vec![0; 400], 0xe0, 0x20, 247, 3, 1, 2);
    let last = frames.last_mut().unwrap();
    let n = last.len();
    last[n - 1] ^= 0xff;
    let mut r = G2Reassembler::default();
    let mut complete = None;
    for f in frames {
        complete = r.feed(&f, None).or(complete);
    }
    assert!(!complete.unwrap().crc_ok);
    let frames = encode_frame(&vec![1; 231], 0xe0, 0x20, 247, 1, 1, 2);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0][3], 2);
    assert_eq!(frames[1][3], 231);
}

#[test]
fn malformed_and_flag_fields() {
    for invalid in [
        vec![],
        vec![0xaa, 0x21, 1, 1, 1, 1, 9, 0x20],
        vec![0xbb, 0x21, 1, 1, 1, 1, 9, 0x20, 0, 0],
    ] {
        assert!(parse_frame(&invalid).is_err());
    }
    let valid = encode_frame(&[1, 2], 0xe0, 0x20, 247, 1, 1, 2)
        .pop()
        .unwrap();
    for (index, value) in [(4, 0), (5, 0), (5, 2), (3, 1), (3, 5)] {
        let mut invalid = valid.clone();
        invalid[index] = value;
        assert!(parse_frame(&invalid).is_err());
    }
    let mut frame = encode_frame(&[1, 2, 3, 4, 5], 0xe0, 0xd5, 247, 0xfe, 3, 5)
        .pop()
        .unwrap();
    assert_eq!(&frame[..8], &[0xaa, 0x53, 0xfe, 7, 1, 1, 0xe0, 0xd5]);
    frame.extend_from_slice(&[9, 8, 7]);
    let f = parse_frame(&frame).unwrap();
    assert_eq!(
        (
            f.src,
            f.dest,
            f.sync_id,
            f.packet_len,
            f.total,
            f.serial,
            f.sid
        ),
        (3, 5, 0xfe, 7, 1, 1, 0xe0)
    );
    assert!(f.notify);
    assert_eq!(f.result_code, 10);
    assert!(!f.sync_both);
    assert_eq!(f.version, 3);
    assert_eq!(f.payload, [1, 2, 3, 4, 5]);
}

#[test]
fn reassembler_interleaved_and_total_change() {
    let mut r = G2Reassembler::default();
    assert!(r.feed(&[], None).is_none());
    assert_eq!(r.dropped_bad_frames, 1);
    let a: Vec<u8> = (0..500).map(|i| ((i * 7) & 255) as u8).collect();
    let b: Vec<u8> = (0..231).map(|i| ((i * 5 + 1) & 255) as u8).collect();
    let fa = encode_frame(&a, 0xe0, 0x20, 247, 5, 1, 2);
    let fb = encode_frame(&b, 9, 0x20, 247, 5, 1, 2);
    assert!(r.feed(&fa[0], None).is_none());
    assert!(r.feed(&fb[0], None).is_none());
    assert!(r.feed(&fa[1], None).is_none());
    let mb = r.feed(&fb[1], None).unwrap();
    let ma = r.feed(&fa[2], None).unwrap();
    assert_eq!((mb.sid, mb.sync_id, mb.packet_count), (9, 5, 2));
    assert_eq!(mb.payload, b);
    assert!(mb.crc_ok);
    assert_eq!((ma.sid, ma.sync_id, ma.packet_count), (0xe0, 5, 3));
    assert_eq!(ma.payload, a);
    assert!(ma.crc_ok);
    r.clear();
    assert_eq!(r.dropped_bad_frames, 1);
    let large: Vec<u8> = (0..500).map(|i| ((i * 3) & 255) as u8).collect();
    let small: Vec<u8> = (0..231).map(|i| ((i * 11) & 255) as u8).collect();
    let large = encode_frame(&large, 0xe0, 0x20, 247, 8, 1, 2);
    let smaller = encode_frame(&small, 0xe0, 0x20, 247, 8, 1, 2);
    assert!(r.feed(&large[0], None).is_none());
    assert!(r.feed(&smaller[0], None).is_none());
    let m = r.feed(&smaller[1], None).unwrap();
    assert_eq!(m.payload, small);
    assert!(m.crc_ok);
    assert_eq!(m.packet_count, 2);
}

#[test]
fn original_utf8_multibyte_vector() {
    let text = "Aé안녕😀";
    let bytes = [
        0x41, 0xc3, 0xa9, 0xec, 0x95, 0x88, 0xeb, 0x85, 0x95, 0xf0, 0x9f, 0x98, 0x80,
    ];
    assert_eq!(text.as_bytes(), bytes);
    assert_eq!(std::str::from_utf8(&bytes).unwrap(), text);
}

#[test]
fn g2_ota_webflasher_vectors_and_fragmentation() {
    use even_protocol::g2::ota::*;
    assert_eq!(crc16(&[0]), 0xe1f0);
    assert_eq!(crc16(&[2, 7]), 0x0b8a);
    assert_eq!(
        ota_begin(1)[0],
        [0xaa, 0x21, 1, 3, 1, 1, 0xc0, 0, 0, 0xf0, 0xe1]
    );
    assert_eq!(
        ota_heartbeat(2)[0],
        [
            0xaa, 0x21, 2, 8, 1, 1, 0x80, 0, 8, 14, 0x10, 0x26, 0x6a, 0, 0xda, 7
        ]
    );
    assert_eq!(
        ota_control(OP_BLOCK, &[], 2)[0],
        [0xaa, 0x21, 2, 3, 1, 1, 0xc0, 0, 2, 0xb2, 0xc1]
    );
    let frames = ota_envelope(
        OTA_SID_BLOCK,
        &(0..233).map(|x| x as u8).collect::<Vec<_>>(),
        0xfe,
    );
    assert_eq!(frames.len(), 2);
    assert_eq!(
        (
            frames[0][2],
            frames[0][3],
            frames[0][4],
            frames[0][5],
            frames[0][6]
        ),
        (0xfe, 232, 2, 1, 0xc1)
    );
    assert_eq!((frames[1][2], frames[1][3], frames[1][5]), (0xfe, 3, 2));
    let block = ota_block(&[0; 4096], 2);
    assert_eq!(block.len(), 19);
    assert!(block[1..].iter().all(|f| f[2] == 2));
}
#[test]
fn g2_ota_ack_fixture_and_rejected_frames() {
    use even_protocol::g2::ota::*;
    let ack = parse_ota_ack(&[0xaa, 0x12, 0x44, 4, 1, 1, 0xc0, 0, 2, 7, 0, 0]).unwrap();
    assert_eq!(
        (ack.sequence, ack.sid, ack.opcode, ack.status),
        (0x44, 0xc0, 2, 7)
    );
    assert!(parse_ota_ack(&[1, 2, 3]).is_none());
    assert_eq!(&ota_control(OP_BEGIN, &[], 0)[0][8..9], &[0]);
    assert!(parse_ota_ack(&[0; 10]).is_none());
    assert!(parse_ota_ack(&ota_begin(1)[0]).is_none());
}
#[test]
fn r1_dfu_command_and_response_vectors() {
    use even_protocol::r1::dfu::*;
    assert_eq!(dfu_crc32(b"123456789", None), 0xcbf43926);
    assert_eq!(encode_create(2, 4096), [1, 2, 0, 0x10, 0, 0]);
    assert_eq!(encode_set_prn(12), [2, 12, 0]);
    assert_eq!(encode_select(1), [6, 1]);
    assert_eq!(encode_calc_crc(), [3]);
    assert_eq!(encode_execute(), [4]);
    assert_eq!(enter_bootloader_payload(), [1]);
    let response = parse_response(&[
        0x60, 6, 1, 0, 0x10, 0, 0, 0x10, 0, 0, 0, 0x78, 0x56, 0x34, 0x12,
    ])
    .unwrap();
    assert!(response.ok());
    let result = parse_select_response(&response).unwrap();
    assert_eq!(
        (result.max_size, result.offset, result.crc),
        (4096, 16, 0x12345678)
    );
    assert_eq!(parse_response(&[0x60, 4, 1]).unwrap().op, 4);
    assert!(packets_default(&[]).is_empty());
    let chunks = packets_default(&[0; 141]);
    assert_eq!(chunks.len(), 8);
    assert_eq!(chunks.last().unwrap().len(), 1);
}

#[test]
fn efs_start_metadata_and_responses() {
    use even_protocol::g2::{efs, ota};
    let data = br#"{"app":{}}"#;
    let start = efs::start_payload(0, data, "").unwrap();
    assert_eq!(start.len(), 93);
    assert_eq!(start[0], 0);
    assert_eq!(
        u32::from_le_bytes(start[5..9].try_into().unwrap()),
        data.len() as u32
    );
    assert_eq!(
        u32::from_le_bytes(start[9..13].try_into().unwrap()),
        ota::efs_crc(data)
    );
    assert_eq!(&start[13..39], b"user/notify_whitelist.json");
    assert_eq!(start[77], 0);
    assert_eq!(
        u32::from_le_bytes(
            efs::start_payload(1, data, "").unwrap()[1..5]
                .try_into()
                .unwrap()
        ),
        1
    );
    assert_eq!(ota::build_efs_send_data_header(), [1]);
    assert_eq!(ota::build_efs_result_check(), [2]);
    assert_eq!(
        efs::chunks(&[0; 9000], 4096)
            .unwrap()
            .iter()
            .map(Vec::len)
            .collect::<Vec<_>>(),
        [4096, 4096, 808]
    );
    let response = ota::parse_efs_send_response(&[0, 7]).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(response["rsp"], 7);
    let export = ota::parse_efs_export_response(&[1, 0, 0xaa, 0xbb]).unwrap();
    assert_eq!(export["ok"], true);
    assert_eq!(export["cid"], 1);
    assert_eq!(export["extra"].as_array().unwrap().len(), 2);
    assert!(ota::parse_efs_send_response(&[0]).is_none());
}

#[test]
fn device_classification_and_counterpart_source_vectors() {
    use even_protocol::device::{Family, Side, classify, counterpart_name, pair_key};
    let left = "Even G2_XX_L_123456";
    let right = "Even G2_XX_R_123456";
    assert_eq!(classify(right), (Family::G2, Some(Side::Right)));
    assert_eq!(classify(left), (Family::G2, Some(Side::Left)));
    assert_eq!(classify("Even_G2_L_Debug"), (Family::G2, Some(Side::Left)));
    assert_eq!(
        counterpart_name(left, Some(Side::Left)).as_deref(),
        Some(right)
    );
    assert_eq!(classify("EVEN R1").0, Family::R1);
    let (family, side) = classify(left);
    assert_eq!(family, Family::G2);
    assert_eq!(counterpart_name(left, side).as_deref(), Some(right));
    assert_eq!(counterpart_name("EVEN R1", None), None);
    assert_eq!(classify("Even G1_12_R_ABC123").0, Family::Unknown);
    assert_eq!(classify("S100_L_XYZ").0, Family::Unknown);
    assert_eq!(pair_key(left), pair_key(right));
}

#[test]
fn source_ota_checksums_and_labels() {
    use even_protocol::g2::ota;
    assert_eq!(ota::crc32c(&[]), 0);
    assert_eq!(ota::crc32c(&[0]), 0);
    assert_eq!(ota::crc32c(b"123456789"), 0xc052a8c8);
    assert_eq!(ota::crc32(b"123456789"), 0xcbf43926);
    assert_eq!(
        ota::sha256_hex(&[]),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        ota::sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(ota::ota_status_label(0), "SUCCESS");
    assert_eq!(ota::ota_status_label(7), "CHECK_FAIL");
    assert_eq!(ota::ota_status_label(10), "FAIL");
    assert_eq!(ota::ota_status_label(99), "UNKNOWN(99)");
    assert_eq!(ota::OTA_END_OK, [0, 8, 9]);
    assert!(ota::ota_file_check(&[0; 127], 1).is_err());
}
