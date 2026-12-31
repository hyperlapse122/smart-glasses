//! Boundary vectors from the public mobile protocol package at the pinned revision.
use even_protocol::{
    crc,
    g2::{frame as g2, services as wire},
    mobile::*,
    util::hex_to_bytes,
};

#[test]
fn one_frame_is_exactly_one() {
    let encode = |bytes: &[u8]| g2::encode_single(bytes, 0xe0, 0x20, 247, 7, 1, 2);
    assert!(encode(&[0; 231]).is_err());
    assert!(encode(&[0; 230]).is_ok());
    assert!(encode(&[]).is_err());
    assert!(g2::encode_frame(&[], 0xe0, 0, 247, 1, 1, 2).is_empty());
    let payload = [8, 12, 16, 79, 114, 0];
    assert_eq!(
        g2::parse_frame(&encode(&payload).unwrap()).unwrap().payload,
        payload
    );
}

#[test]
fn setting_report_from_2_5_0_14() {
    let frame = hex_to_bytes(
        "aa123d210101090008021004221908011064180620013208322e352e302e31343801401e900101968f",
    )
    .unwrap();
    let msg = g2::G2Reassembler::default().feed(&frame, None).unwrap();
    assert!(msg.crc_ok);
    assert_eq!(msg.sid, 9);
    let setting = wire::parse_g2setting(&msg.payload);
    let report = &setting["report"];
    assert_eq!(report["settingInfoType"], 1, "{setting}");
    assert_eq!(report["rightSoftwareVersion"], "2.5.0.14");
    assert!(g2::parse_frame(&frame[..36]).is_err());
}

#[test]
fn checked_crc_ranges() {
    let bytes = b"_123456789_";
    assert_eq!(
        crc::crc32_ieee_default(input_slice(bytes, 1, 9).unwrap()),
        0xcbf43926
    );
    assert!(input_slice(bytes, -1, 1).is_none());
    assert!(input_slice(bytes, 0, bytes.len() + 1).is_none());
    assert!(input_slice(bytes, 1, usize::MAX).is_none());
}

#[test]
fn mobile_hex_and_legacy_scan_separators() {
    let bytes = [0, 1, 15, 16, 127, 128, 255];
    assert_eq!(encode_hex(&bytes, ""), "00010F107F80FF");
    assert_eq!(encode_hex(&bytes, " "), "00 01 0F 10 7F 80 FF");
    assert_eq!(
        decode_hex("08 0c:10,4f-72_00").unwrap(),
        [8, 12, 16, 79, 114, 0]
    );
    for invalid in ["0", "gg", "00 11 2"] {
        assert!(decode_hex(invalid).is_none());
    }
}
#[test]
fn java_malformed_text_rules() {
    assert_eq!(encode_utf16_units(&[97, 0xd83d, 98]), [97, 63, 98]);
    assert_eq!(encode_utf16_units(&[0xde00]), [63]);
    for (bytes, expected) in [
        (&[0xc0, 0xaf][..], "��"),
        (&[0xe2, 0x82], "�"),
        (&[0xf0, 0x90, 0x80], "�"),
        (&[0xed, 0xa0, 0x80], "�"),
        (&[0xf0, 0x90, 0x80, 65], "�A"),
        (&[0xe2, 40, 0xa1], "�(�"),
    ] {
        assert_eq!(decode_mobile_utf8(bytes), expected);
    }
    let text = "Aé안녕😀";
    assert_eq!(
        decode_mobile_utf8(&encode_utf16_units(
            &text.encode_utf16().collect::<Vec<_>>()
        )),
        text
    );
}

#[test]
fn mic_packet_uses_exact_stream_and_keeps_original_bytes() {
    assert!(MicPacket::parse(&[]).is_none());
    assert!(MicPacket::parse(&[0; 199]).is_none());
    for n in [200, 203, 204, 205, 206] {
        let raw: Vec<u8> = (0..n as u8).collect();
        let p = MicPacket::parse(&raw).unwrap();
        assert_eq!(p.stream, &raw[..200]);
        assert_eq!(p.trailing, &raw[200..]);
        assert!(std::ptr::eq(p.raw, raw.as_slice()));
        assert_eq!(p.official_length(), matches!(n, 204 | 205));
        assert_eq!(p.frames().count(), 5);
    }
    assert_eq!(PCM_FRAME_BYTES, 320);
    assert_eq!(PCM_PACKET_BYTES, 1600);
}

#[test]
fn civil_dates_use_the_offset_at_the_selected_instant() {
    let at = 1734508800000;
    let earlier = at - 6 * 3_600_000;
    for (time, offset, day, hm, label) in [
        (at, 0, "2024-12-18", "08:00", "Dec 18, Wed"),
        (at, 540, "2024-12-18", "17:00", "Dec 18, Wed"),
        (earlier, -300, "2024-12-17", "21:00", "Dec 17, Tue"),
        (earlier, -570, "2024-12-17", "16:30", "Dec 17, Tue"),
        (earlier, 330, "2024-12-18", "07:30", "Dec 18, Wed"),
    ] {
        let fields = civil_date(time, offset).unwrap();
        assert_eq!(fields.day, day);
        assert_eq!(fields.clock, hm);
        assert_eq!(fields.weekday, label);
        assert_eq!(fields.month_day_time, format!("{} {hm}", &day[5..]));
    }
}
#[test]
fn clock_provider_observes_instant_and_transmits_whole_hours() {
    let when = 1765000123456;
    for (off, hour) in [(540, 9), (-300, -5), (330, 5)] {
        let mut seen = vec![];
        let clock = system_time(Some(when), |n| {
            seen.push(n);
            Some(off)
        })
        .unwrap();
        assert_eq!(seen, vec![when]);
        assert_eq!(clock.unix_sec, 1765000123);
        assert_eq!(clock.timezone_hours, hour);
        use even_protocol::r1::frame::{decode_frame_struct, encode_v2};
        let packet = encode_v2(1, 0, 5, &clock.r1_payload(), 4, 2, "app").unwrap();
        let frame = decode_frame_struct(&packet, None, true, true).unwrap();
        assert_eq!((frame.cmd, frame.sub, frame.status), (0, 5, 2));
        assert_eq!(&frame.payload[..2], &hour.to_le_bytes());
        assert_eq!(&frame.payload[2..6], &1765000123u32.to_le_bytes());
    }
    assert!(system_time(None, |_| Some(0)).is_err());
    assert!(system_time(Some(when), |_| None).is_err());
}
