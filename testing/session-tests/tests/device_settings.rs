use even_protocol::{
    g2::frame::{self, G2Reassembler},
    proto::fields::{Reader, Scalar, Writer},
    r1::frame as ring,
};
use even_sdk::{
    CompanionSession, DeviceRole, EffectKind, LinkPhase, RingOwnership, TransportEffect,
};
use serde_json::{Value, json};

const RIGHT: DeviceRole = DeviceRole::G2Right;
const R1: DeviceRole = DeviceRole::R1;
const G2_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";
const R1_NOTIFY: &str = "bae80013-4f05-4503-8e65-3af1f7329d1f";
const SETTING: u8 = 9;

fn action(session: &CompanionSession, name: &str, value: Value) {
    session
        .perform_action(format!("action.{name}"), value.to_string())
        .unwrap();
}

fn connect(session: &CompanionSession, role: DeviceRole, name: &str) -> u64 {
    session.set_clock(1_797_504_000, 540).unwrap();
    session.connect(role, name.into()).unwrap();
    let generation = session.drain_effects()[0].generation;
    session.report_connected(role, generation, 247).unwrap();
    session.report_subscribed(role, generation, None).unwrap();
    if role == RIGHT {
        session.report_subscribed(role, generation, None).unwrap();
    }
    generation
}

fn write_effects(session: &CompanionSession) -> Vec<TransportEffect> {
    session
        .drain_effects()
        .into_iter()
        .filter(|effect| effect.kind == EffectKind::Write)
        .collect()
}

fn packet(session: &CompanionSession, sid: u8) -> Vec<u8> {
    let mut packets = packets(session, sid);
    assert_eq!(packets.len(), 1);
    packets.pop().unwrap()
}

/// The create request of a text page, after checking the text writes that follow it.
fn text_page(session: &CompanionSession) -> Vec<u8> {
    let mut packets = packets(session, 0xe0);
    assert_eq!(packets.len(), 3);
    for (id, update) in (1..).zip(packets.drain(1..)) {
        let update = Reader::new(&update);
        assert_eq!(update.int(1), Some(5));
        assert_eq!(update.message(9).unwrap().int(1), Some(id));
    }
    packets.pop().unwrap()
}

fn packets(session: &CompanionSession, sid: u8) -> Vec<Vec<u8>> {
    let mut reassembler = G2Reassembler::default();
    let mut packets = Vec::new();
    for effect in write_effects(session) {
        if let Some(packet) = reassembler.feed(&effect.data, None) {
            assert_eq!(packet.sid, sid);
            assert!(packet.crc_ok);
            packets.push(packet.payload);
        }
        session
            .report_effect_result(effect.effect_id, effect.generation, None)
            .unwrap();
    }
    packets
}

fn envelope(command: i64, magic: i64, field: u32, body: &[u8]) -> Vec<u8> {
    let mut writer = Writer::default();
    writer.put(1, Scalar::Int(command), true).unwrap();
    writer.put(2, Scalar::Int(magic), true).unwrap();
    writer.put(field, Scalar::Bytes(body), true).unwrap();
    writer.finish()
}

fn inbound(session: &CompanionSession, generation: u64, sid: u8, body: &[u8], result: u8) {
    let flags = frame::set_result_code(0, result);
    for raw in frame::encode_frame(body, sid, flags, 247, 8, 2, 1) {
        session
            .receive_notification(RIGHT, generation, G2_NOTIFY.into(), raw, 100)
            .unwrap();
    }
}

fn ready_g2(name: &str, report: &[u8]) -> (CompanionSession, u64) {
    let session = CompanionSession::new();
    let generation = finish_g2_handshake(&session, name, report);
    (session, generation)
}

fn finish_g2_handshake(session: &CompanionSession, name: &str, report: &[u8]) -> u64 {
    let generation = connect(session, RIGHT, name);
    for (sid, command, field, body) in [
        (0x80, 4, 3, &[][..]),
        (0x80, 5, 4, &[][..]),
        (0x80, 128, 128, &[][..]),
        (SETTING, 2, 4, report),
    ] {
        let request = packet(session, sid);
        let request = Reader::new(&request);
        assert_eq!(request.int(1), Some(command));
        inbound(
            session,
            generation,
            sid,
            &envelope(command, request.int(2).unwrap(), field, body),
            0,
        );
    }
    assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
    generation
}

fn ready_ring(session: &CompanionSession) -> u64 {
    let generation = connect(session, R1, "02:45:76:00:01:01");
    for sub in [8, 5] {
        let effect = &write_effects(session)[0];
        let request = ring::decode_frame_struct(&effect.data, None, true, true).unwrap();
        assert_eq!(request.sub, sub);
        session
            .report_effect_result(effect.effect_id, generation, None)
            .unwrap();
        let reply = ring::encode_v2(1, 0, sub, &[], request.serial, 3, "firmware").unwrap();
        session
            .receive_notification(R1, generation, R1_NOTIFY.into(), reply, 100)
            .unwrap();
    }
    assert_eq!(session.snapshot().links[2].phase, LinkPhase::Ready);
    generation
}

fn setting(session: &CompanionSession, name: &str, value: Value, info: &[u8]) -> i64 {
    action(session, &format!("settings.g2-set-{name}"), value);
    assert!(session.device_settings().pending);
    let packet = packet(session, SETTING);
    let request = Reader::new(&packet);
    assert_eq!(request.int(1), Some(1));
    assert_eq!(request.bytes(3), Some(info));
    request.int(2).unwrap()
}

fn ack(session: &CompanionSession, generation: u64, magic: i64, receive_flag: u8, result: u8) {
    // The envelope's magic is independent of the acknowledged package ID.
    inbound(
        session,
        generation,
        SETTING,
        &envelope(4, 252, 6, &[8, magic as u8, 16, receive_flag]),
        result,
    );
}

#[test]
fn setting_writes_preserve_companion_fields_and_confirm_only_after_ack() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    s.restore_ring_ownership(RingOwnership {
        paired_ring_address: Some("02:45:76:00:01:01".into()),
        paired_ring_name: Some("EVEN R1_000101".into()),
        ..Default::default()
    })
    .unwrap();
    let cases = [
        (
            "brightness",
            json!({"level": 73, "auto": true}),
            &b"\x0a\x04\x08\x01\x10\x49"[..],
        ),
        (
            "auto-brightness",
            json!({"enabled": false}),
            &b"\x0a\x04\x08\x00\x10\x49"[..],
        ),
        (
            "silent-mode",
            json!({"enabled": true}),
            &b"\x32\x02\x08\x01"[..],
        ),
        (
            "wear-detection",
            json!({"enabled": false}),
            &b"\x2a\x02\x08\x00"[..],
        ),
        (
            "head-up",
            json!({"enabled": true, "angle": 30}),
            &b"\x22\x04\x08\x01\x10\x1e"[..],
        ),
        (
            "head-up",
            json!({"angle": 45}),
            &b"\x22\x04\x08\x01\x10\x2d"[..],
        ),
        (
            "head-up-calibration",
            json!({"enabled": true}),
            &b"\x22\x02\x18\x01"[..],
        ),
        (
            "head-up-calibration",
            json!({"calibration": 200}),
            &b"\x22\x05\x18\x01\x20\xc8\x01"[..],
        ),
        (
            "x-coordinate",
            json!({"level": 4}),
            &b"\x1a\x02\x08\x04"[..],
        ),
        (
            "y-coordinate",
            json!({"level": 6}),
            &b"\x12\x02\x08\x06"[..],
        ),
        ("app-page", json!({"page": 3}), &b"\x3a\x02\x08\x03"[..]),
        (
            "dominant-hand",
            json!({"hand": 1}),
            &b"\x5a\x0a\x08\x01\x12\x06\x01\x01\x00\x76\x45\x02"[..],
        ),
        (
            "shortcut-glasses",
            json!({"application": 11}),
            &b"\x6a\x06\x0a\x04\x08\x02\x10\x0b"[..],
        ),
        (
            "shortcut-glasses",
            json!({"application": 12}),
            &b"\x6a\x06\x0a\x04\x08\x02\x10\x0c"[..],
        ),
        (
            "shortcut-ring",
            json!({"application": 5}),
            &b"\x6a\x04\x12\x02\x08\x05"[..],
        ),
        (
            "shortcut-ring",
            json!({"application": 5, "displayOffEnable": true}),
            &b"\x6a\x06\x12\x04\x08\x05\x10\x01"[..],
        ),
    ];
    for (index, (name, value, bytes)) in cases.into_iter().enumerate() {
        let magic = setting(&s, name, value, bytes);
        assert_eq!(magic, index as i64 + 5);
        if index == 0 {
            assert_eq!(s.device_settings().brightness, None);
        }
        ack(&s, generation, magic, 0, 0);
        assert!(!s.device_settings().pending);
        assert_eq!(s.device_settings().last_ack.unwrap().receive_flag, Some(0));
    }
    let state = s.device_settings();
    assert_eq!(
        (state.brightness, state.auto_brightness),
        (Some(73), Some(false))
    );
    assert_eq!(
        (state.silent_mode, state.wear_detection),
        (Some(true), Some(false))
    );
    assert_eq!(
        (state.head_up_switch, state.head_up_angle),
        (Some(true), Some(45))
    );
    assert_eq!(
        (state.head_up_calibration_switch, state.head_up_calibration),
        (Some(true), Some(200))
    );
    assert_eq!(
        (state.x_coordinate, state.y_coordinate, state.app_page),
        (Some(4), Some(6), Some(3))
    );
    assert_eq!(
        (state.dominant_hand, state.shortcut_glasses_app),
        (Some(1), Some(12))
    );
    assert_eq!(
        (state.shortcut_ring_app, state.shortcut_ring_display_off),
        (Some(5), Some(true))
    );
}

fn formats(codes: [u8; 5]) -> [u8; 12] {
    [
        0x4a, 10, 8, codes[0], 16, codes[1], 24, codes[2], 32, codes[3], 40, codes[4],
    ]
}

fn universe(codes: [u8; 5]) -> Value {
    json!({"unitFormat": codes[0], "distanceUnit": codes[1], "timeFormat": codes[2], "dateFormat": codes[3], "temperatureUnit": codes[4]})
}

fn assert_formats(s: &CompanionSession, codes: [u8; 5]) {
    let state = s.device_settings();
    assert_eq!(
        [
            state.unit_format,
            state.distance_unit,
            state.time_format,
            state.date_format,
            state.temperature_unit
        ],
        codes.map(|code| Some(u64::from(code))),
    );
}

#[test]
fn universe_codes_survive_writes_refresh_and_later_device_info() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let (reader, reader_generation) = ready_g2("reader", &[8, 1]);
    for codes in [
        [0, 0, 0, 0, 1],
        [1, 1, 1, 1, 2],
        [1, 1, 1, 2, 2],
        [2, 3, 1, 4, 5],
        [44, 45, 46, 44, 45],
        [44, 45, 1, 46, 2],
        [44, 45, 0, 46, 2],
    ] {
        let wire = formats(codes);
        let magic = setting(&s, "universe", universe(codes), &wire);
        ack(&s, generation, magic, 0, 0);
        assert_formats(&s, codes);
        inbound(
            &reader,
            reader_generation,
            SETTING,
            &envelope(1, 90, 3, &wire),
            0,
        );
        assert_formats(&reader, codes);
    }

    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, 90, 3, &formats([9, 7, 0, 6, 1])),
        0,
    );
    assert_formats(&s, [9, 7, 0, 6, 1]);
    let codes = [9, 7, 0, 6, 2];
    let magic = setting(&s, "universe", universe(codes), &formats(codes));
    ack(&s, generation, magic, 0, 0);
    action(&s, "console.g2-refresh-config", json!({}));
    let payload = packet(&s, SETTING);
    let request = Reader::new(&payload);
    assert_eq!(
        (request.int(1), request.bytes(4)),
        (Some(2), Some(&[8, 1][..]))
    );
    let magic = request.int(2).unwrap();
    let report = b"\x08\x01\x10\x32\x18\x06\x20\x01\x2a\x082.5.0.14\x32\x082.5.0.14\x38\x01\x40\x1e\x58\x01\x60\x54\x90\x01\x01";
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(2, magic + 1, 4, report),
        0,
    );
    assert!(s.device_settings().pending);
    assert_eq!(s.device_settings().battery, None);
    inbound(&s, generation, SETTING, &envelope(2, magic, 4, report), 0);
    assert_formats(&s, codes);
    let state = s.device_settings();
    assert_eq!(state.firmware_left.as_deref(), Some("2.5.0.14"));
    assert_eq!(state.firmware_right.as_deref(), Some("2.5.0.14"));
    assert_eq!(state.battery, Some(84));
    let receipt = state.last_refresh.unwrap();
    assert!(receipt.ok && receipt.console);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, 91, 3, &formats([9, 7, 0, 6, 1])),
        0,
    );
    assert_formats(&s, [9, 7, 0, 6, 1]);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, 92, 3, &formats(codes)),
        0,
    );
    assert_formats(&s, codes);
}

#[test]
fn settings_options_and_language_input_match_the_original_editor() {
    use even_sdk::device_settings::{parse_language_code, setting_options};
    let choices = |name: &str| {
        setting_options(name.into())
            .into_iter()
            .map(|option| (option.code, option.label))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        choices("language"),
        [
            (0, "English"),
            (1, "Deutsch"),
            (2, "Français"),
            (3, "Español"),
            (4, "Italiano"),
            (5, "日本語"),
            (6, "简体中文"),
            (7, "繁體中文"),
            (8, "한국어")
        ]
        .into_iter()
        .map(|(code, label)| (code, label.to_owned()))
        .collect::<Vec<_>>()
    );
    assert_eq!(
        choices("dashboard"),
        [
            (3, "3 seconds"),
            (5, "5 seconds"),
            (10, "10 seconds"),
            (15, "15 seconds"),
            (65365, "Never")
        ]
        .into_iter()
        .map(|(code, label)| (code, label.to_owned()))
        .collect::<Vec<_>>()
    );
    for (name, expected) in [
        ("unit", vec![(0, "Metric"), (1, "Imperial")]),
        ("distance", vec![(0, "Kilometers"), (1, "Miles")]),
        ("time", vec![(0, "24-hour"), (1, "12-hour")]),
        (
            "date",
            vec![(0, "YYYY/MM/DD"), (1, "MM/DD/YYYY"), (2, "DD/MM/YYYY")],
        ),
        (
            "temperature",
            vec![(1, "Celsius (°C)"), (2, "Fahrenheit (°F)")],
        ),
    ] {
        assert_eq!(
            choices(name),
            expected
                .into_iter()
                .map(|(code, label)| (code, label.to_owned()))
                .collect::<Vec<_>>()
        );
    }
    assert!(choices("unknown").is_empty());
    for (input, expected) in [
        ("0", Some(0)),
        ("00", Some(0)),
        ("255", Some(255)),
        ("256", None),
        ("", None),
        (" 1", None),
        ("1 ", None),
        ("+1", None),
        ("0000", None),
        ("１", None),
        ("١", None),
    ] {
        assert_eq!(parse_language_code(input.into()), expected, "{input:?}");
    }
}

#[test]
fn firmware_echo_matches_only_correlated_settings_with_firmware_defaults() {
    let (s, generation) = ready_g2("g2_r", &[8, 1]);
    let (hardware, hardware_generation) = ready_g2("glasses", &[8, 1]);
    let codes = [0, 0, 1, 0, 1];
    let sent = formats(codes);
    let compact = [0x4a, 4, 24, 1, 40, 1];
    let hardware_magic = setting(&hardware, "universe", universe(codes), &sent);
    inbound(
        &hardware,
        hardware_generation,
        SETTING,
        &envelope(1, hardware_magic, 3, &compact),
        0,
    );
    assert!(hardware.device_settings().pending);
    let magic = setting(&s, "universe", universe(codes), &sent);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x32, 0]),
        0,
    );
    assert!(s.device_settings().pending);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &formats([0, 1, 1, 0, 1])),
        0,
    );
    assert!(s.device_settings().pending);
    inbound(&s, generation, SETTING, &envelope(1, magic, 3, &compact), 0);
    assert_formats(&s, codes);

    let magic = setting(
        &s,
        "wear-detection",
        json!({"enabled": false}),
        &[0x2a, 2, 8, 0],
    );
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic + 1, 3, &[0x2a, 0]),
        0,
    );
    assert!(s.device_settings().pending);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x32, 0]),
        0,
    );
    assert!(s.device_settings().pending);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x2a, 0]),
        0,
    );
    assert_eq!(s.device_settings().wear_detection, Some(false));
    assert!(!s.device_settings().pending);

    let magic = setting(
        &s,
        "head-up",
        json!({"enabled": false, "angle": 30}),
        &[0x22, 4, 8, 0, 16, 30],
    );
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x22, 2, 16, 31]),
        0,
    );
    assert!(s.device_settings().pending);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x22, 2, 16, 30]),
        0,
    );
    assert_eq!(s.device_settings().head_up_switch, Some(false));
    assert_eq!(s.device_settings().head_up_angle, Some(30));

    let magic = setting(
        &s,
        "brightness",
        json!({"level": 73, "auto": true}),
        &[0x0a, 4, 8, 1, 16, 73],
    );
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x0a, 2, 16, 73]),
        0,
    );
    let state = s.device_settings();
    assert_eq!(state.brightness, Some(73));
    assert_eq!(state.last_ack.unwrap().label, "G2_BRIGHTNESS_TX");
}

#[test]
fn setting_diagnostics_record_only_matching_echoes_without_payloads() {
    let (s, generation) = ready_g2("g2_r", &[8, 1]);
    s.perform_action("action.console.clear-logs".into(), "{}".into())
        .unwrap();
    let magic = setting(&s, "brightness", json!({"level":73}), &[0x0a, 2, 16, 73]);
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic + 1, 3, &[0x0a, 2, 16, 73]),
        0,
    );
    assert!(
        !s.session_diagnostics()
            .iter()
            .any(|entry| entry.label == "G2_SETTING_INFO_RX")
    );
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(1, magic, 3, &[0x0a, 2, 16, 73]),
        0,
    );
    let diagnostics = s.session_diagnostics();
    for label in ["G2_BRIGHTNESS_TX", "G2_SETTING_INFO_RX"] {
        let entry = diagnostics
            .iter()
            .find(|entry| entry.label == label)
            .unwrap();
        assert_eq!(entry.hex, "[redacted]");
        assert!(entry.byte_count > 0 && entry.fragment_count > 0);
    }
}

#[test]
fn rejected_or_timed_out_settings_leave_confirmed_values_and_the_link_usable() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let magic = setting(
        &s,
        "silent-mode",
        json!({"enabled": true}),
        &[0x32, 2, 8, 1],
    );
    ack(&s, generation, magic + 1, 1, 9);
    assert!(s.device_settings().pending);
    ack(&s, generation, magic, 1, 0);
    let state = s.device_settings();
    let receipt = state.last_ack.unwrap();
    assert!(!receipt.ok);
    assert!(receipt.error.unwrap().contains("receiveFlag 1"));
    assert_eq!(state.silent_mode, None);

    let magic = setting(
        &s,
        "silent-mode",
        json!({"enabled": true}),
        &[0x32, 2, 8, 1],
    );
    ack(&s, generation, magic, 0, 9);
    let state = s.device_settings();
    assert!(!state.pending);
    assert_eq!(state.silent_mode, None);
    assert!(
        state
            .last_ack
            .unwrap()
            .error
            .unwrap()
            .contains("result code 9")
    );

    action(&s, "settings.g2-refresh-config", json!({}));
    let request = packet(&s, SETTING);
    let magic = Reader::new(&request).int(2).unwrap();
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(2, magic, 4, &[8, 1, 96, 77]),
        9,
    );
    let state = s.device_settings();
    assert_eq!(state.battery, None);
    let receipt = state.last_refresh.unwrap();
    assert!(!receipt.ok && !receipt.console);
    assert!(receipt.error.unwrap().contains("result code 9"));
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);

    action(&s, "settings.g2-refresh-config", json!({}));
    packet(&s, SETTING);
    s.tick(200).unwrap();
    s.tick(10_200).unwrap();
    let state = s.device_settings();
    assert!(!state.pending);
    assert!(
        state
            .last_refresh
            .unwrap()
            .error
            .unwrap()
            .contains("Timed out")
    );
    assert_eq!(s.snapshot().links[0].phase, LinkPhase::Ready);
}

#[test]
fn validation_refuses_invalid_inputs_and_unknown_ring_shortcut_toggle() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    for (name, value) in [
        ("brightness", json!({"level": null})),
        ("brightness", json!({"level": "Infinity"})),
        ("x-coordinate", json!({"level": null})),
        ("y-coordinate", json!({"level": "Infinity"})),
        ("app-page", json!({"page": null})),
        ("head-up", json!({"angle": "NaN"})),
        ("head-up", json!({"enabled": null, "angle": null})),
        ("head-up-calibration", json!({"calibration": 300})),
        ("head-up-calibration", json!({"calibration": 1.5})),
        ("shortcut-glasses", json!({"application": 13})),
        ("shortcut-glasses", json!({"application": 1.5})),
        ("shortcut-ring", json!({"application": 99})),
        ("dominant-hand", json!({"hand": 2})),
        (
            "universe",
            json!({"unitFormat": -1, "distanceUnit": 0, "timeFormat": 0, "dateFormat": 0, "temperatureUnit": 1}),
        ),
    ] {
        assert!(
            s.perform_action(format!("action.settings.g2-set-{name}"), value.to_string())
                .is_err(),
            "{name}"
        );
    }
    assert!(
        s.perform_action(
            "action.glassapps.g2-set-language-index".into(),
            r#"{"index":1.2}"#.into()
        )
        .is_err()
    );
    let error = s
        .perform_action(
            "action.settings.g2-set-shortcut-ring".into(),
            r#"{"application":5,"displayOffEnable":true}"#.into(),
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Select a ring shortcut app first")
    );
    assert!(s.drain_effects().is_empty());
    let magic = setting(
        &s,
        "shortcut-ring",
        json!({"application": 5, "displayOffEnable": null}),
        &[0x6a, 4, 0x12, 2, 8, 5],
    );
    ack(&s, generation, magic, 0, 0);
    assert_eq!(s.device_settings().shortcut_ring_app, Some(5));
}

#[test]
fn module_config_writes_independent_values_and_keeps_send_receipts_separate_from_readback() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    for (name, value, field, bytes) in [
        ("language-index", json!({"index": 7}), 3, &b"\x08\x07"[..]),
        (
            "dashboard-auto-close",
            json!({"value": 11}),
            4,
            &b"\x08\x0b"[..],
        ),
        ("language-index", json!({"index": 8}), 3, &b"\x08\x08"[..]),
        (
            "dashboard-auto-close",
            json!({"value": 65365}),
            4,
            &b"\x08\xd5\xfe\x03"[..],
        ),
    ] {
        action(&s, &format!("glassapps.g2-set-{name}"), value);
        let payload = packet(&s, 0x20);
        let packet = Reader::new(&payload);
        assert_eq!(packet.int(1), Some(0));
        assert_eq!(packet.bytes(field), Some(bytes));
        assert_eq!(packet.bytes(7 - field), None);
    }
    let state = s.device_settings();
    assert_eq!(
        (state.sent_language_index, state.sent_dashboard_auto_close),
        (Some(8), Some(65365))
    );
    assert_eq!(
        (state.language_index, state.dashboard_auto_close),
        (None, None)
    );
    for value in [json!(256), Value::Null] {
        assert!(
            s.perform_action(
                "action.glassapps.g2-set-dashboard-auto-close".into(),
                json!({"value": value}).to_string()
            )
            .is_err()
        );
    }
    assert!(s.drain_effects().is_empty());

    inbound(&s, generation, 0x20, &envelope(0, 44, 3, &[8, 7]), 0);
    let state = s.device_settings();
    assert_eq!(state.sent_language_index, Some(8));
    assert_eq!(state.language_index, Some(7));
}

#[test]
fn raw_console_validates_hex_and_uses_the_device_characteristics_after_connecting() {
    let (s, _) = ready_g2("glasses", &[8, 1]);
    ready_ring(&s);
    for invalid in ["", "abc", "zz", "0x12", "12 3", "12\u{00a0}34"] {
        assert!(
            s.perform_action(
                "action.console.g2-send-raw".into(),
                json!({"hex": invalid}).to_string()
            )
            .is_err()
        );
        assert!(s.console_raw_status().error.is_some());
    }
    assert!(s.drain_effects().is_empty());
    for (name, role, hex, characteristic, bytes) in [
        (
            "g2-send-raw",
            RIGHT,
            " AA 21\n01 80 ",
            "00002760-08c2-11e1-9073-0e8ac72e5401",
            &b"\xaa\x21\x01\x80"[..],
        ),
        (
            "ring-send-raw",
            R1,
            "00 11 22 33 44",
            "bae80012-4f05-4503-8e65-3af1f7329d1f",
            &b"\x00\x11\x22\x33\x44"[..],
        ),
    ] {
        action(&s, &format!("console.{name}"), json!({"hex": hex}));
        assert!(s.console_raw_status().pending);
        let effects = write_effects(&s);
        assert_eq!(effects.len(), 1);
        let effect = &effects[0];
        assert_eq!(effect.role, Some(role));
        assert_eq!(effect.characteristic, characteristic);
        assert_eq!(effect.data, bytes);
        s.report_effect_result(effect.effect_id, effect.generation, None)
            .unwrap();
        let status = s.console_raw_status();
        assert_eq!((status.pending, status.error), (false, None));
        assert_eq!(
            (status.last_tx_role, status.last_tx_bytes),
            (Some(role), Some(bytes.len() as u64))
        );
    }
    assert!(
        s.perform_action(
            "action.console.ring-send-raw".into(),
            r#"{"hex":"123"}"#.into()
        )
        .is_err()
    );
    assert!(s.drain_effects().is_empty());
}

#[test]
fn unavailable_devices_never_substitute_raw_or_display_output() {
    let s = CompanionSession::new();
    for name in [
        "console.g2-send-raw",
        "console.ring-send-raw",
        "tools.send-text-to-glasses",
    ] {
        let result = s.perform_action(
            format!("action.{name}"),
            r#"{"hex":"0102","title":"No","body":"Glasses"}"#.into(),
        );
        assert!(result.unwrap_err().to_string().contains("not ready"));
    }
    assert!(s.drain_effects().is_empty());
}

#[test]
fn tool_text_is_truncated_and_update_creates_a_page_when_no_page_is_open() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let title = format!("{}😀XYZ", "x".repeat(27));
    let body = "y".repeat(450);
    action(
        &s,
        "tools.send-text-to-glasses",
        json!({"title": title, "body": body}),
    );
    let payload = text_page(&s);
    let request = Reader::new(&payload);
    let magic = request.int(2).unwrap();
    let expected = even_protocol::g2::services::create_page(
        &format!("{}�", "x".repeat(27)),
        &"y".repeat(420),
        magic,
        0,
        10_000,
    );
    assert_eq!(payload, expected);
    inbound(&s, generation, 0xe0, &envelope(1, magic, 4, &[]), 0);
    assert!(s.snapshot().hub_page_open);
    action(&s, "console.g2-even-hub-close", json!({}));
    let payload = packet(&s, 0xe0);
    let request = Reader::new(&payload);
    assert_eq!(
        (request.int(1), request.bytes(11)),
        (Some(9), Some(&[8, 0][..]))
    );
    inbound(
        &s,
        generation,
        0xe0,
        &envelope(10, request.int(2).unwrap(), 12, &[8, 10]),
        0,
    );
    assert!(!s.snapshot().hub_page_open);
    action(
        &s,
        "console.g2-even-hub-update",
        json!({"body":"Fallback body"}),
    );
    let payload = text_page(&s);
    let magic = Reader::new(&payload).int(2).unwrap();
    assert_eq!(
        payload,
        even_protocol::g2::services::create_page(
            "Odd Realities",
            "Fallback body",
            magic,
            0,
            10_000
        )
    );
    inbound(&s, generation, 0xe0, &envelope(1, magic, 4, &[]), 9);
    let snapshot = s.snapshot();
    assert!(!snapshot.hub_page_open);
    assert!(snapshot.hub_error.unwrap().contains("result code 9"));
    assert_eq!(snapshot.links[0].phase, LinkPhase::Ready);
}

#[test]
fn refresh_restart_reset_ring_info_and_heartbeat_use_existing_protocol_owners() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    ready_ring(&s);
    action(&s, "settings.g2-refresh-config", json!({}));
    let refresh = packet(&s, SETTING);
    let magic = Reader::new(&refresh).int(2).unwrap();
    let report = b"\x08\x01\x10\x46\x2a\x082.5.0.14\x32\x082.5.0.15\x60\x4d";
    inbound(&s, generation, SETTING, &envelope(2, magic, 4, report), 0);
    let state = s.device_settings();
    assert_eq!((state.brightness, state.battery), (Some(70), Some(77)));
    assert_eq!(state.firmware_left.as_deref(), Some("2.5.0.14"));
    assert_eq!(state.firmware_right.as_deref(), Some("2.5.0.15"));
    assert!(state.last_ack.is_none());
    assert!(!state.last_refresh.unwrap().console);
    for (name, cmd, field) in [("g2-quick-restart", 15, 14), ("g2-restore-factory", 13, 12)] {
        action(&s, &format!("settings.{name}"), json!({}));
        let bytes = packet(&s, 0x80);
        let magic = Reader::new(&bytes).int(2).unwrap();
        assert_eq!(bytes, envelope(cmd, magic, field, &[]));
        inbound(&s, generation, 0x80, &envelope(cmd, magic, field, &[]), 0);
    }
    action(
        &s,
        "settings.g2-send-ring-info",
        json!({"address":"02:45:76:00:01:01","name":"EVEN R1_000101"}),
    );
    let bytes = packet(&s, 0x80);
    let magic = Reader::new(&bytes).int(2).unwrap();
    assert_eq!(
        bytes,
        envelope(
            6,
            magic,
            5,
            b"\x08\x01\x12\x06\x01\x01\x00\x76\x45\x02\x1a\x0eEVEN R1_000101"
        )
    );
    inbound(&s, generation, 0x80, &envelope(6, magic, 5, &[]), 0);
    action(&s, "console.g2-send-heartbeat-now", json!({}));
    let bytes = packet(&s, 0x80);
    let magic = Reader::new(&bytes).int(2).unwrap();
    assert_eq!(bytes, envelope(14, magic, 13, &[]));
    action(&s, "console.clear-logs", json!({}));
    assert!(s.drain_events().is_empty());
}

#[test]
fn ring_info_uses_saved_identity_after_the_ring_disconnects() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let ring_generation = ready_ring(&s);
    s.restore_ring_ownership(RingOwnership {
        paired_ring_address: Some("02:00:00:00:00:77".into()),
        paired_ring_name: Some("EVEN R1_0077".into()),
        ..Default::default()
    })
    .unwrap();
    action(
        &s,
        "tools.g2-send-ring-info",
        json!({"name":"EVEN R1_000101"}),
    );
    let bytes = packet(&s, 0x80);
    let magic = Reader::new(&bytes).int(2).unwrap();
    assert_eq!(
        bytes,
        envelope(
            6,
            magic,
            5,
            b"\x08\x01\x12\x06\x01\x01\x00\x76\x45\x02\x1a\x0eEVEN R1_000101"
        )
    );
    inbound(&s, generation, 0x80, &envelope(6, magic, 5, &[]), 0);
    s.report_disconnected(R1, ring_generation, None).unwrap();

    action(&s, "tools.g2-send-ring-info", json!({}));
    let bytes = packet(&s, 0x80);
    let magic = Reader::new(&bytes).int(2).unwrap();
    assert_eq!(
        bytes,
        envelope(
            6,
            magic,
            5,
            b"\x08\x00\x12\x06\x77\x00\x00\x00\x00\x02\x1a\x0cEVEN R1_0077"
        )
    );
}

fn expect_display(s: &CompanionSession, generation: u64, title: &str, body: &str) {
    let payload = text_page(s);
    let magic = Reader::new(&payload).int(2).unwrap();
    assert_eq!(
        payload,
        even_protocol::g2::services::create_page(title, body, magic, 0, 10_000)
    );
    inbound(s, generation, 0xe0, &envelope(1, magic, 4, &[]), 0);
}

#[test]
fn local_note_and_quicklist_mutations_persist_and_display_through_the_session() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    for (name, data) in [
        ("mock-add-note", json!({"title":"Title","body":"   "})),
        ("mock-add-quick-item", json!({"text":"   "})),
    ] {
        assert!(
            s.perform_action(format!("action.tools.{name}"), data.to_string())
                .is_err()
        );
    }
    let empty = s.local_tools_snapshot().unwrap();
    assert!(empty.notes.is_empty() && empty.quicklist.is_empty());
    action(
        &s,
        "tools.mock-add-note",
        json!({"title":"  Hello  ","body":" Body\nLine "}),
    );
    let view = s.local_tools_snapshot().unwrap();
    assert_eq!(view.notes[0].id, 1);
    assert_eq!(view.notes[0].title, "Hello");
    assert_eq!(view.notes[0].body, "Body\nLine");
    action(&s, "tools.mock-show-note", json!({"id":1}));
    expect_display(&s, generation, "Notes · Hello", "Body\nLine");
    assert!(
        s.perform_action("action.tools.mock-show-note".into(), r#"{"id":99}"#.into())
            .unwrap_err()
            .to_string()
            .contains("Note not found")
    );
    action(&s, "tools.mock-delete-note", json!({"id":1}));
    action(
        &s,
        "tools.mock-add-quick-item",
        json!({"text":" Task one "}),
    );
    action(&s, "tools.mock-add-quick-item", json!({"text":"Task two"}));
    action(&s, "tools.mock-toggle-quick-item", json!({"id":1}));
    let view = s.local_tools_snapshot().unwrap();
    assert_eq!(view.quicklist[0].id, 1);
    assert_eq!(view.quicklist[0].text, "Task one");
    assert!(view.quicklist[0].done);
    assert_eq!(view.quicklist[1].id, 2);
    assert!(!view.quicklist[1].done);
    action(&s, "tools.mock-show-quicklist", json!({}));
    expect_display(&s, generation, "Quicklist", "☑ Task one\n☐ Task two");
    let next = CompanionSession::new();
    next.restore_local_tools(s.export_local_tools().unwrap())
        .unwrap();
    let restored = next.local_tools_snapshot().unwrap();
    assert!(restored.notes.is_empty());
    assert_eq!(restored.quicklist, view.quicklist);
}

#[test]
fn local_briefing_edits_validate_and_refresh_before_displaying() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    for (name, data) in [
        (
            "set-weather",
            json!({"city":" ","condition":"Clear","tempC":20,"icon":1}),
        ),
        (
            "set-weather",
            json!({"city":"Busan","condition":"Rain","tempC":null,"icon":1}),
        ),
        (
            "add-calendar-event",
            json!({"title":"  ","time":"10:00","location":"Room"}),
        ),
        ("remove-calendar-event", json!({"index":5})),
    ] {
        assert!(
            s.perform_action(format!("action.tools.{name}"), data.to_string())
                .is_err()
        );
    }
    action(
        &s,
        "tools.set-weather",
        json!({"city":"  Busan ","condition":" Rain ","tempC":23.9,"icon":2.8}),
    );
    action(
        &s,
        "tools.add-calendar-event",
        json!({"title":" Review ","time":" 10:00 ","location":" Room A "}),
    );
    let view = s.local_tools_snapshot().unwrap();
    assert_eq!(
        (
            view.weather.city.as_str(),
            view.weather.condition.as_str(),
            view.weather.temp_c,
            view.weather.icon
        ),
        ("Busan", "Rain", 23, 2)
    );
    assert_eq!(
        (
            view.events[0].title.as_str(),
            view.events[0].time.as_str(),
            view.events[0].location.as_str()
        ),
        ("Review", "10:00", "Room A")
    );
    action(&s, "tools.remove-calendar-event", json!({"index":0}));
    assert!(s.local_tools_snapshot().unwrap().events.is_empty());
    action(&s, "tools.mock-refresh-briefing", json!({}));
    let state = s.local_tools_snapshot().unwrap();
    assert_eq!(
        (state.weather.city.as_str(), state.weather.temp_c),
        ("Seoul", 22)
    );
    assert_eq!(state.events[2].location, "Online");
    action(&s, "tools.mock-show-briefing", json!({}));
    expect_display(
        &s,
        generation,
        "Today's briefing",
        "Seoul Sunny 22°C\nToday's events: 3\n• 10:00-11:00 Design review\n• 12:30-13:00 Lunch walk\n• 15:00-16:00 Development meeting\n",
    );
}

#[test]
fn local_translation_and_edits_restore_alongside_ring_ownership() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let ownership = RingOwnership {
        paired_ring_address: Some("02:00:00:00:00:11".into()),
        paired_ring_name: Some("EVEN R1_0011".into()),
        last_g2_address: Some("02:00:00:00:00:22".into()),
        last_g2_name: Some("Even G2".into()),
        ..Default::default()
    };
    s.restore_ring_ownership(ownership.clone()).unwrap();
    action(
        &s,
        "tools.mock-add-note",
        json!({"title":"Saved note","body":"Saved body"}),
    );
    let input = "How is the weather today?";
    action(
        &s,
        "tools.mock-translate",
        json!({"input": input, "target":" JA "}),
    );
    let translated = s.local_tools_snapshot().unwrap().last_translation.unwrap();
    assert_eq!(translated.input, input);
    assert_eq!(translated.target, "ja");
    assert_eq!(
        translated.output,
        even_sdk::mock::mock_translate(input.into(), "ja".into())
    );
    let invalid = s
        .perform_action(
            "action.tools.mock-translate".into(),
            r#"{"input":"hello","target":"   "}"#.into(),
        )
        .unwrap_err();
    assert!(invalid.to_string().contains("target language"));
    action(
        &s,
        "tools.set-weather",
        json!({"city":"Seoul","condition":"Clear","tempC":20,"icon":1}),
    );
    action(
        &s,
        "tools.add-calendar-event",
        json!({"title":"Standup","time":"09:00","location":"Room 1"}),
    );

    action(&s, "settings.g2-refresh-config", json!({}));
    let refresh = packet(&s, SETTING);
    let magic = Reader::new(&refresh).int(2).unwrap();
    inbound(
        &s,
        generation,
        SETTING,
        &envelope(2, magic, 4, &[8, 1, 16, 70]),
        0,
    );
    action(&s, "settings.g2-restore-factory", json!({}));
    let reset = packet(&s, 0x80);
    let magic = Reader::new(&reset).int(2).unwrap();
    inbound(&s, generation, 0x80, &envelope(13, magic, 12, &[]), 0);
    assert_eq!(s.snapshot().ring_ownership, ownership);
    assert_eq!(s.local_tools_snapshot().unwrap().notes.len(), 1);
    assert_eq!(s.device_settings().brightness, Some(70));

    let payload = s.export_local_tools().unwrap();
    let next = CompanionSession::new();
    next.restore_local_tools(payload.clone()).unwrap();
    next.restore_ring_ownership(s.snapshot().ring_ownership)
        .unwrap();
    let restored = next.local_tools_snapshot().unwrap();
    assert_eq!(restored.notes[0].title, "Saved note");
    assert_eq!(restored.last_translation, Some(translated));
    assert_eq!(restored.weather.temp_c, 20);
    assert_eq!(restored.events[0].title, "Standup");
    assert_eq!(next.snapshot().ring_ownership, ownership);
    assert!(
        next.restore_local_tools(r#"{"version":1,"notes":null,"quicklist":[]}"#.into())
            .is_err()
    );
    assert_eq!(next.export_local_tools().unwrap(), payload);
}

#[test]
fn console_text_uses_create_update_and_close_packets_and_recreates_after_disconnect() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    action(
        &s,
        "console.g2-even-hub-show",
        json!({"title":"Title","body":"Hello\nWorld"}),
    );
    expect_display(&s, generation, "Title", "Hello\nWorld");
    assert!(s.snapshot().hub_page_open);

    action(
        &s,
        "console.g2-even-hub-update",
        json!({"body":"Updated body"}),
    );
    let payload = packet(&s, 0xe0);
    let magic = Reader::new(&payload).int(2).unwrap();
    assert_eq!(
        payload,
        envelope(5, magic, 9, b"\x08\x02\x12\x04body\x2a\x0cUpdated body")
    );
    inbound(&s, generation, 0xe0, &envelope(6, magic, 10, &[8, 8]), 0);
    assert!(s.snapshot().hub_page_open);

    s.report_disconnected(RIGHT, generation, None).unwrap();
    assert!(!s.snapshot().hub_page_open);
    let generation = finish_g2_handshake(&s, "glasses", &[8, 1]);
    action(
        &s,
        "console.g2-even-hub-update",
        json!({"body":"After reconnect"}),
    );
    expect_display(&s, generation, "Odd Realities", "After reconnect");
    action(&s, "console.g2-even-hub-close", json!({}));
    let payload = packet(&s, 0xe0);
    let magic = Reader::new(&payload).int(2).unwrap();
    assert_eq!(payload, envelope(9, magic, 11, &[8, 0]));
    inbound(&s, generation, 0xe0, &envelope(10, magic, 12, &[8, 10]), 0);
    assert!(!s.snapshot().hub_page_open);

    action(
        &s,
        "console.g2-even-hub-show",
        json!({"title":"Bad","body":"Body"}),
    );
    let payload = text_page(&s);
    let magic = Reader::new(&payload).int(2).unwrap();
    inbound(&s, generation, 0xe0, &envelope(1, magic, 4, &[8, 1]), 0);
    let status = s.snapshot();
    assert!(!status.hub_page_open);
    assert!(
        status
            .hub_error
            .unwrap()
            .contains("field 4 with code Some(1)")
    );
}

#[test]
fn image_startup_outer_rejection_settles_only_the_matching_request() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    action(&s, "glassapps.g2-even-hub-show-sample-image", json!({}));
    let payload = packet(&s, 0xe0);
    let magic = Reader::new(&payload).int(2).unwrap();
    inbound(&s, generation, 0xe0, &envelope(1, magic + 1, 4, &[]), 9);
    assert!(s.snapshot().hub_image_active);
    assert!(s.snapshot().hub_error.is_none());
    inbound(&s, generation, 0xe0, &envelope(1, magic, 4, &[]), 9);
    let status = s.snapshot();
    assert!(!status.hub_page_open);
    assert!(!status.hub_image_active);
    assert_eq!(status.hub_fragments_sent, 0);
    assert!(status.hub_error.unwrap().contains("result code 9"));
    assert_eq!(status.links[0].phase, LinkPhase::Ready);
    assert!(s.drain_effects().is_empty());
}

fn enqueue(s: &CompanionSession, name: &str, payload: Value) -> Result<(), even_sdk::SdkError> {
    s.enqueue_action(
        format!("action.settings.g2-set-{name}"),
        payload.to_string(),
    )
}

#[test]
fn settings_fifo_uses_latest_confirmed_companion_fields_and_rejects_bad_values() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    enqueue(&s, "brightness", json!({"level":81,"auto":true})).unwrap();
    assert!(enqueue(&s, "wear-detection", json!({"enabled":"invalid"})).is_err());
    enqueue(&s, "silent-mode", json!({"enabled":true})).unwrap();
    enqueue(&s, "wear-detection", json!({"enabled":false})).unwrap();
    assert!(enqueue(&s, "auto-brightness", json!({"enabled":false})).is_err());
    let mut previous = None;
    for (index, expected) in [
        &b"\x0a\x04\x08\x01\x10\x51"[..],
        b"\x32\x02\x08\x01",
        b"\x2a\x02\x08\x00",
        b"\x0a\x04\x08\x00\x10\x51",
    ]
    .into_iter()
    .enumerate()
    {
        if index == 1 {
            enqueue(&s, "auto-brightness", json!({"enabled":false})).unwrap();
        }
        assert!(s.device_settings().pending);
        let body = packet(&s, SETTING);
        let req = Reader::new(&body);
        let magic = req.int(2).unwrap();
        assert_eq!(req.bytes(3), Some(expected));
        if let Some(old) = previous {
            assert_ne!(old, magic);
            ack(&s, generation, old, 0, 0);
            assert!(s.device_settings().pending);
            assert!(s.drain_effects().is_empty());
        }
        ack(&s, generation, magic, 0, 0);
        previous = Some(magic);
    }
    let view = s.device_settings();
    assert!(!view.pending);
    assert_eq!(view.busy_rejections, 0);
    assert_eq!(view.brightness, Some(81));
    assert_eq!(view.auto_brightness, Some(false));
    assert_eq!(view.silent_mode, Some(true));
    assert_eq!(view.wear_detection, Some(false));
    assert!(view.last_ack.unwrap().ok);
}

#[test]
fn an_interrupted_queue_never_writes_to_a_replacement_lens() {
    for stop in ["disconnect", "timeout", "reject"] {
        let (s, generation) = ready_g2("glasses", &[8, 1]);
        enqueue(&s, "brightness", json!({"level":81})).unwrap();
        let magic = Reader::new(&packet(&s, SETTING)).int(2).unwrap();
        for _ in 0..2 {
            enqueue(&s, "silent-mode", json!({"enabled":true})).unwrap();
        }
        assert!(enqueue(&s, "silent-mode", json!({"enabled":true})).is_err());
        match stop {
            "disconnect" => s.disconnect(RIGHT).unwrap(),
            "timeout" => {
                s.tick(200).unwrap();
                s.tick(10_200).unwrap();
            }
            _ => ack(&s, generation, magic, 1, 0),
        }
        assert!(!s.device_settings().pending);
        assert!(!s.device_settings().last_ack.unwrap().ok);
        assert!(write_effects(&s).is_empty());
        if stop != "disconnect" {
            let new_magic = setting(
                &s,
                "silent-mode",
                json!({"enabled":false}),
                b"\x32\x02\x08\x00",
            );
            ack(&s, generation, new_magic, 0, 0);
            assert!(!s.device_settings().pending);
            assert!(write_effects(&s).is_empty());
        }
    }
}

fn poll_once<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> std::task::Poll<F::Output> {
    future.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

#[test]
fn each_queued_setting_receives_only_its_own_ack() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let submit = |name: &str, value: Value| {
        s.submit_setting(format!("action.settings.g2-set-{name}"), value.to_string())
            .unwrap()
    };
    let level = submit("brightness", json!({"level":81}));
    let silent = submit("silent-mode", json!({"enabled":true}));
    let wear = submit("wear-detection", json!({"enabled":false}));
    let mut first = std::pin::pin!(level.await_result());
    let mut second = std::pin::pin!(silent.await_result());
    let mut third = std::pin::pin!(wear.await_result());
    assert!(poll_once(first.as_mut()).is_pending());
    let magic = Reader::new(&packet(&s, SETTING)).int(2).unwrap();
    ack(&s, generation, magic, 0, 0);
    let std::task::Poll::Ready(Ok(confirmed)) = poll_once(first.as_mut()) else {
        panic!("missing confirmation")
    };
    assert_eq!(confirmed.label, "G2_BRIGHTNESS_TX");
    assert!(confirmed.ok);
    assert!(poll_once(second.as_mut()).is_pending());
    let next = Reader::new(&packet(&s, SETTING)).int(2).unwrap();
    ack(&s, generation, magic, 0, 0);
    assert!(poll_once(second.as_mut()).is_pending());
    ack(&s, generation, next, 3, 0);
    let std::task::Poll::Ready(Ok(rejected)) = poll_once(second.as_mut()) else {
        panic!("missing rejection")
    };
    assert_eq!(rejected.receive_flag, Some(3));
    assert!(!rejected.ok);
    let std::task::Poll::Ready(Ok(cancelled)) = poll_once(third.as_mut()) else {
        panic!("missing queue cancellation")
    };
    assert!(cancelled.error.unwrap().contains("cancelled"));
    assert!(s.drain_effects().is_empty());
    assert!(matches!(
        poll_once(std::pin::pin!(level.await_result())),
        std::task::Poll::Ready(Err(_))
    ));
}

#[test]
fn cancelling_a_waiter_releases_capacity_and_never_sends_its_queued_write() {
    let (s, generation) = ready_g2("glasses", &[8, 1]);
    let submit = |name: &str| {
        s.submit_setting(
            format!("action.settings.g2-set-{name}"),
            r#"{"enabled":true}"#.into(),
        )
    };
    assert!(
        s.submit_setting("action.console.clear-logs".into(), "{}".into())
            .is_err()
    );
    let first = submit("silent-mode").unwrap();
    let second = submit("wear-detection").unwrap();
    let third = submit("silent-mode").unwrap();
    assert!(submit("wear-detection").is_err());
    second.cancel();
    assert!(
        matches!(poll_once(std::pin::pin!(second.await_result())),std::task::Poll::Ready(Ok(ack)) if !ack.ok)
    );
    let fourth = submit("silent-mode").unwrap();
    for ticket in [first, third, fourth] {
        let body = packet(&s, SETTING);
        let req = Reader::new(&body);
        assert_eq!(req.bytes(3), Some(&b"\x32\x02\x08\x01"[..]));
        ack(&s, generation, req.int(2).unwrap(), 0, 0);
        assert!(
            matches!(poll_once(std::pin::pin!(ticket.await_result())),std::task::Poll::Ready(Ok(ack)) if ack.ok)
        );
    }
    assert!(s.drain_effects().is_empty());
}

#[test]
fn settling_a_setting_waiter_does_not_depend_on_polling_before_shutdown() {
    for stop in ["disconnect", "timeout", "shutdown", "drop"] {
        let (s, _) = ready_g2("glasses", &[8, 1]);
        let ticket = || {
            s.submit_setting(
                "action.settings.g2-set-silent-mode".into(),
                r#"{"enabled":true}"#.into(),
            )
            .unwrap()
        };
        let tickets = [ticket(), ticket()];
        match stop {
            "disconnect" => s.disconnect(RIGHT).unwrap(),
            "timeout" => {
                s.tick(0).unwrap();
                s.tick(10_000).unwrap();
            }
            "shutdown" => s.shutdown(),
            _ => drop(s),
        }
        for ticket in tickets {
            assert!(
                matches!(poll_once(std::pin::pin!(ticket.await_result())),std::task::Poll::Ready(Ok(ack)) if !ack.ok && ack.error.is_some()),
                "{stop}"
            );
        }
    }
}
