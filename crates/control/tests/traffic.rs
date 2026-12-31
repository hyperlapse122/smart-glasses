use even_protocol::{g2::frame as g2, gatt::uuid, r1::frame as r1};
use glasses_control::{DeviceRole::*, summarize_gatt_traffic as summary};

fn control(notify: bool) -> Vec<u8> {
    g2::encode_single(
        &[1, 2, 3],
        0x0b,
        g2::encode_flags(notify, 0, true, 0),
        247,
        5,
        1,
        2,
    )
    .unwrap()
}

#[test]
fn outgoing_g2_header_and_malformed_input() {
    let send = |data| summary(G2Right, true, uuid::G2_CONTROL_WRITE.into(), data);
    assert_eq!(
        send(control(false)),
        "svc=0x0b sync=5 pkt=1/1 len=3 syncBoth=true"
    );
    assert_eq!(send(vec![10, 11]), "raw 2B");
}

#[test]
fn incoming_g2_header_includes_only_the_last_fragments_crc() {
    let receive = |data| summary(G2Right, false, uuid::G2_CONTROL_NOTIFY.into(), data);
    assert_eq!(
        receive(control(true)),
        "svc=0x0b sync=5 pkt=1/1 flags=0x1 len=3 crc=0xadad"
    );
    assert_eq!(receive(vec![0xff]), "Frame parse failed (1B)");
    let pieces = g2::encode_frame(&[0; 60], 0x0b, 1, 23, 5, 1, 2);
    for (index, piece) in pieces.iter().enumerate() {
        assert_eq!(
            receive(piece.clone()).contains(" crc="),
            index + 1 == pieces.len()
        );
    }
}

#[test]
fn left_control_and_raw_microphone_packets_are_distinct() {
    let mic = |data| summary(G2Left, false, uuid::G2_RENDER_NOTIFY.to_uppercase(), data);
    assert_eq!(
        summary(G2Left, false, uuid::G2_CONTROL_NOTIFY.into(), vec![1, 2, 3]),
        "L lens notification 3B"
    );
    assert_eq!(
        summary(G2Left, true, uuid::G2_CONTROL_WRITE.into(), vec![1, 2]),
        "bridge raw 2B"
    );
    assert_eq!(mic(vec![0xcc, 9, 0, 0]), "mic marker=0xcc seq=9 len=4");
    assert_eq!(mic(vec![0xcd, 16]), "mic marker=0xcd seq=16 len=2");
    assert_eq!(mic(vec![0xcc]), "raw mic 1B");
    assert_eq!(mic(vec![1, 2]), "raw mic 2B");
}

fn ring(data: Vec<u8>, sent: &str, received: &str) {
    assert_eq!(
        summary(R1, true, uuid::R1_MAIN_WRITE.into(), data.clone()),
        sent
    );
    assert_eq!(
        summary(R1, false, uuid::R1_MAIN_NOTIFY.into(), data),
        received
    );
}

#[test]
fn both_r1_v2_variants_show_verified_checksums_only_for_received_frames() {
    for variant in ["app", "firmware"] {
        ring(
            r1::encode_v2(1, 0, 8, &[1], 9, 0, variant).unwrap(),
            "ring v2 serial=9 module=1 cmd=0 sub=8 (0x08) status=0x0 payload=1B",
            "ring v2 serial=9 module=1 cmd=0 sub=8(0x08) status=0x0 crc32=ok crc16=ok payload=1B",
        );
    }
}

#[test]
fn legacy_ring_directions_use_source_field_order() {
    ring(
        r1::encode_legacy(14, 1, &[1, 2], 7, 1, 0, &[0; 4]).unwrap(),
        "ring seq=7 cmd=0x0e sub=0x01 flags=0x1 payload=2B",
        "ring seq=7 flags=0x1 cmd=0x0e sub=0x01 payload=2B",
    );
}

#[test]
fn malformed_ring_data_has_no_payload_or_success_summary() {
    ring(vec![1, 2, 3], "ring 3B", "Unknown ring packet 3B");
    let mut corrupt = r1::encode_v2(1, 0, 8, &[1], 9, 0, "app").unwrap();
    corrupt[1] ^= 1;
    // This particular damaged frame also has a valid legacy header.
    // The source display falls back to v1 without a v2 checksum claim.
    ring(
        corrupt,
        "ring seq=9 cmd=0x08 sub=0x0d flags=0x0 payload=3B",
        "ring seq=9 flags=0x0 cmd=0x08 sub=0x0d payload=3B",
    );
}

#[test]
fn strict_console_bytes_accept_only_ascii_digits_and_safe_separators() {
    use glasses_control::parse_console_hex;
    assert_eq!(
        parse_console_hex("  AA\t21\n01\r80 ".into()).unwrap(),
        [0xaa, 0x21, 1, 0x80]
    );
    for input in [
        "",
        "   ",
        "0",
        "abc",
        "GG",
        "0x12",
        "12 3",
        "１２",
        "00-1",
        "00_1",
        "AA\u{00a0}BB",
        "\u{000b}\u{000c}00",
    ] {
        assert!(parse_console_hex(input.into()).is_err());
    }
    assert!(
        parse_console_hex("123".into())
            .unwrap_err()
            .to_string()
            .contains("even")
    );
}

#[test]
fn utf8_console_payloads_escape_control_bytes_and_respect_redaction() {
    use glasses_control::log_payload_as_utf8;
    let display = |input: &str| log_payload_as_utf8(Some(input.into())).unwrap();
    assert_eq!(
        display("68690a740901ffe29c93"),
        "hi\\nt\\t\\x01\u{fffd}\u{2713}"
    );
    assert_eq!(display("007f0d"), "\\x00\\x7f\\r");
    assert_eq!(log_payload_as_utf8(None), None);
    assert_eq!(display("[redacted]"), "[redacted]");
    assert_eq!(display("zz"), "[invalid hex]");
    assert_eq!(display("6869..."), "hi...");
    assert_eq!(display("6869f..."), "hi...");
}

#[test]
fn diagnostics_mask_pair_auth_on_both_directions_and_unknown_bytes() {
    use glasses_control::{g2_device_auth_frames, should_redact_gatt_payload as redact};
    for role in [G2Right, G2Left] {
        for mtu in [23, 247] {
            for f in g2_device_auth_frames(101, mtu, 101).unwrap() {
                assert!(redact(role, f));
            }
        }
        for body in [
            vec![8, 4, 16, 7, 26, 0],
            vec![8, 4, 16, 7, 26, 2, 8, 1],
            vec![8, 5, 8, 4, 26, 0],
        ] {
            assert!(redact(
                role,
                g2::encode_single(&body, 0x80, 1, 247, 7, 2, 1).unwrap()
            ));
        }
        assert!(redact(role, control(false)));
        let sync_info = even_protocol::g2::services::syncinfo_request(7);
        assert!(!redact(
            role,
            g2::encode_single(&sync_info, 0x0d, 0x20, 247, 7, 1, 2).unwrap()
        ));
        let mut heartbeat =
            g2::encode_single(&[8, 14, 16, 38, 106, 0], 0x80, 0x20, 247, 38, 1, 2).unwrap();
        assert!(!redact(role, heartbeat.clone()));
        *heartbeat.last_mut().unwrap() ^= 1;
        assert!(redact(role, heartbeat));
    }
    for variant in ["app", "firmware"] {
        for sub in [7, 8] {
            assert!(redact(
                R1,
                r1::encode_v2(1, 0, sub, &[1], 9, 0, variant).unwrap()
            ));
        }
        assert!(!redact(
            R1,
            r1::encode_v2(1, 0, 12, &[1], 9, 0, variant).unwrap()
        ));
    }
    for role in [G2Left, G2Right, R1] {
        assert!(redact(role, vec![1, 2]));
    }
}
