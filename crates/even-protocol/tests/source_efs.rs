//! The mobile wire contract intentionally differs from the older desktop tool
//! in the maximum path length and the meaning of trailing upload response bytes.
use even_protocol::g2::{efs, ota, services as wire};
use serde_json::{Value, json};
fn special() -> String {
    wire::notification_file_json(
        9876543210123,
        "com.example.chat",
        "Quote \" and \\ slash",
        "First\nSecond\rThird • café",
        1765000123,
        None,
        "Chat App",
        "Line\tTab",
        3,
        None,
    )
}
#[test]
fn exact_notification_json_and_truncated_path() {
    let text = special();
    assert_eq!(
        text,
        r#"{"android_notification":{"msg_id":9876543210123,"action":3,"app_identifier":"com.example.chat","title":"Quote \" and \\ slash","subtitle":"Line\tTab","message":"First\nSecond\rThird • café","time_s":1765000123,"date":"20251206T054843","display_name":"Chat App"}}"#
    );
    let path = "user/notifications/0123456789abcdef0123456789abcdef0123456789abcdef.json";
    let start = efs::start_payload(1, text.as_bytes(), path).unwrap();
    assert_eq!(
        even_protocol::util::bytes_to_hex(&start).to_lowercase(),
        concat!(
            "000100000009010000d8967fa8757365722f6e6f74696669636174696f6e732f303132333435363738396162",
            "6364656630313233343536373839616263646566303132333435363738396162000000000000000000000000",
            "0000000000"
        )
    );
    assert_eq!(&start[13..76], &path.as_bytes()[..63]);
    assert_eq!(&start[76..], &[0; 17]);
    let empty = efs::start_payload(0, &[], &"a".repeat(70)).unwrap();
    assert_eq!(empty.len(), 93);
    assert_eq!(&empty[..13], &[0; 13]);
    assert_eq!(&empty[13..76], &[b'a'; 63]);
    assert_eq!(&empty[76..], &[0; 17]);
    assert_eq!(efs::path_for("custom/file"), "custom/file");
}
#[test]
fn android_file_shapes() {
    let apps = json!([{"id":"com.a","name":"A \"App\""}]);
    let text = wire::whitelist_json(true, true, true, true, true, Some(&apps));
    assert!(text.contains(r#""calendar_enable":true"#));
    assert!(text.contains(r#""app":{"enable":true,"list":[{"id":"com.a","name":"A \"App\""}]"#));
    assert_ne!(ota::efs_crc(text.as_bytes()), 0);
    assert_eq!(wire::date_text(1765000000000, true), "20251206T054640");
    let packet = wire::notification_file_json(
        123,
        "com.a",
        "Title",
        "Line1|Line2",
        1765000000,
        None,
        "A App",
        "",
        0,
        None,
    );
    assert!(packet.starts_with(
        r#"{"android_notification":{"msg_id":123,"action":0,"app_identifier":"com.a""#
    ));
    assert!(packet.contains(r#""message":"Line1|Line2""#) && packet.ends_with("}}"));
}
#[test]
fn defaults_escapes_and_app_storage() {
    let defaults = wire::whitelist_json(true, true, true, true, true, None);
    let obj = wire::parse_whitelist_json(defaults).unwrap();
    for key in [
        "calendar_enable",
        "call_enable",
        "msg_enable",
        "ios_mail_enable",
    ] {
        assert_eq!(obj[key], true)
    }
    let apps = obj["app"]["list"].as_array().unwrap();
    assert_eq!(apps.len(), 6);
    assert!(apps.iter().any(|app| app["name"] == "Odd Realities"));
    let notification = wire::notification_file_json(
        7,
        "com.a",
        "T",
        "M",
        1,
        Some("19700101T000001"),
        "D",
        "S",
        3,
        None,
    );
    assert!(notification.contains(r#""action":3,"app_identifier":"com.a""#));
    assert_eq!(wire::date_text(0, true), "19700101T000000");
    assert_eq!(
        wire::json_quote("a\"b\\c\nd\re\tf\u{8}g\u{c}f\u{1}"),
        r#""a\"b\\c\nd\re\tf\bg\ff\u0001""#
    );
    assert!(wire::parse_whitelist_apps(None).is_none());
    assert!(wire::parse_whitelist_apps(Some("   \n\t")).is_none());
    let rows =
        wire::parse_whitelist_apps(Some("com.a\tA\n\nbadline\r \tBlank\r\ncom.b\t")).unwrap();
    assert_eq!(
        rows,
        [
            json!({"id":"com.a","name":"A"}),
            json!({"id":"com.b","name":""})
        ]
    );
    let many = Value::Array(
        (0..65)
            .map(|i| json!({"id":format!("id{i}"),"name":format!("Name {i}")}))
            .collect(),
    );
    assert_eq!(wire::encode_whitelist_apps(&many).lines().count(), 60);
    assert_eq!(wire::encode_whitelist_apps(&json!([])), "");
}
#[test]
fn mobile_blank_set_and_non_ascii_paths() {
    for cp in (9..=13)
        .chain(28..=32)
        .chain([0x1680])
        .chain(0x2000..=0x2006)
        .chain(0x2008..=0x200a)
        .chain([0x2028, 0x2029, 0x205f, 0x3000])
    {
        let s = char::from_u32(cp).unwrap().to_string();
        assert!(efs::is_blank(&s));
        assert_eq!(efs::path_for(&s), ota::EFS_NOTIFICATION_PATH);
        assert!(wire::parse_whitelist_apps(Some(&s)).is_none());
    }
    for cp in [0xa0, 0x180e, 0x2007, 0x202f, 0xfeff] {
        let s = char::from_u32(cp).unwrap().to_string();
        assert!(!efs::is_blank(&s));
        assert_eq!(efs::path_for(&s), s);
        assert_eq!(wire::parse_whitelist_apps(Some(&s)), Some(vec![]));
    }
    assert!(efs::is_blank(""));
    assert!(!efs::is_blank(" x "));
    assert_eq!(&efs::start_payload(0, &[], "a😀b").unwrap()[13..16], b"a?b");
    assert_eq!(
        wire::parse_whitelist_apps(Some("\u{feff}\tname")).unwrap(),
        [json!({"id":"\u{feff}","name":"name"})]
    );
}
#[test]
fn crc_chunks_and_directional_responses() {
    assert_eq!(ota::efs_crc(b"123456789"), 0xc052a8c8);
    assert!(efs::chunks(&[], 4096).unwrap().is_empty());
    assert_eq!(efs::chunks(&[1, 2, 3], 2).unwrap(), [vec![1, 2], vec![3]]);
    assert!(efs::chunks(&[1], 0).is_err());
    assert_eq!(
        ota::build_export_start_payload(1, &[0xaa, 0xbb]),
        [1, 0xaa, 0xbb]
    );
    let send = efs::Response::parse(&[2, 0, 0xaa], false).unwrap();
    assert!(send.ok() && send.extra.is_empty());
    assert_eq!(send.label(), "SUCCESS");
    let export = efs::Response::parse(&[2, 8], true).unwrap();
    assert!(!export.ok() && export.extra.is_empty());
    assert_eq!(export.label(), "CANCEL");
    assert_eq!(
        efs::Response::parse(&[1, 99, 0xaa], true).unwrap().label(),
        "UNKNOWN(99)"
    );
    assert_eq!(
        efs::Response::parse(&[1, 0, 0xaa, 0xbb], true)
            .unwrap()
            .extra,
        [0xaa, 0xbb]
    );
    assert!(efs::Response::parse(&[0], true).is_none());
}

#[test]
fn app_list_keeps_the_first_sixty_entries_in_wire_order() {
    let mut entries = (0..60)
        .map(|i| json!({"id":i.to_string(), "name":format!("App {i}")}))
        .collect::<Vec<_>>();
    let encode = |entries: &[Value]| {
        wire::whitelist_json(true, false, true, false, true, Some(&json!(entries)))
    };
    let expected = encode(&entries);
    assert_eq!(
        wire::parse_whitelist_json(&expected).unwrap()["app"]["list"],
        json!(entries)
    );
    entries.push(json!({"id":"ignored", "name":"must not appear"}));
    assert_eq!(encode(&entries), expected);
}

#[test]
fn app_list_preserves_legacy_tuple_bytes_and_object_values() {
    let apps = json!([
        {"id": 7, "name": [65, 66]},
        [[65, 66], "한글\n\""],
        [true],
        {"name": null},
        null
    ]);
    let text = wire::whitelist_json(true, false, false, true, true, Some(&apps));
    assert_eq!(
        text,
        r#"{"calendar_enable":true,"call_enable":false,"msg_enable":false,"ios_mail_enable":true,"app":{"enable":true,"list":[{"id":"7","name":"[65,66]"},{"id":"AB","name":"한글\n\""},{"id":"true","name":""},{"id":"","name":""},{"id":"","name":""}]}}"#
    );
    assert_eq!(
        wire::encode_whitelist_apps(&apps),
        "7\t[65,66]\nAB\t한글\n\"\ntrue\t\n\t"
    );
    assert_eq!(
        wire::parse_whitelist_apps(Some("id\tname\textra")).unwrap(),
        [json!({"id":"id", "name":"name"})]
    );
    let invalid = wire::whitelist_json(true, false, false, true, true, Some(&Value::Null));
    assert_eq!(
        wire::parse_whitelist_json(invalid).unwrap()["app"]["list"],
        json!([])
    );
}

#[test]
fn notification_fields_preserve_controls_and_full_width_integers() {
    let controls = (0..=31).map(char::from).collect::<String>();
    let payload = wire::notification_file_json(
        i64::MIN,
        &controls,
        "中文",
        &controls,
        i64::MAX,
        Some(""),
        "Emoji 🌍",
        "",
        -1,
        None,
    );
    assert!(!payload.chars().any(char::is_control));
    assert!(payload.contains(&wire::json_quote(&controls)));
    let file = wire::parse_notification_json(payload).unwrap();
    assert_eq!(
        file,
        json!({
            "msg_id":i64::MIN, "app_identifier":controls, "title":"中文", "message":controls,
            "time_s":i64::MAX, "date":"", "display_name":"Emoji 🌍", "subtitle":"", "action":-1
        })
    );
}

#[test]
fn notification_parser_distinguishes_absent_and_null_envelopes() {
    for value in [
        Value::Null,
        json!([1, 2]),
        json!({"message":"hi"}),
        json!(true),
    ] {
        let wrapped = json!({"android_notification":value, "ignored":true});
        assert_eq!(
            wire::parse_notification_json(wrapped.to_string()).unwrap(),
            value
        );
        assert_eq!(
            wire::parse_notification_json(value.to_string()).unwrap(),
            value
        );
    }
    assert!(wire::parse_notification_json(b"{").is_err());
}
