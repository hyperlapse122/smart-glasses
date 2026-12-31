use even_protocol::proto::{Schema, decode_message, encode_message};
use serde_json::json;

mod common;

fn independent_schema() -> Schema {
    Schema::bundled().unwrap()
}

#[test]
fn auth_vector_matches_sdk_codec() {
    let schema = independent_schema();
    let payload = json!({"commandId": 4, "magicRandom": 0x2a,
        "authMgr": {"secAuth": true, "phoneType": 4}});
    let encoded = encode_message(&payload, Some("DevCfgDataPackage"), &schema).unwrap();
    assert_eq!(
        encoded,
        [0x08, 0x04, 0x10, 0x2a, 0x1a, 0x04, 0x08, 0x01, 0x10, 0x04]
    );
    let decoded = decode_message(&encoded, Some("DevCfgDataPackage"), &schema, true).unwrap();
    assert_eq!(decoded["authMgr"]["secAuth"], true);
    assert_eq!(decoded["authMgr"]["phoneType"]["value"], 4);
}

#[test]
fn independent_fields_preserve_zero_and_repeated_values() {
    let schema = independent_schema();
    let payload = json!({"ItemCount": 0, "ItemName": ["a", "b"]});
    let encoded = encode_message(&payload, Some("List_ItemContainerProperty"), &schema).unwrap();
    let decoded =
        decode_message(&encoded, Some("List_ItemContainerProperty"), &schema, true).unwrap();
    assert_eq!(decoded, payload);
}

#[test]
fn named_messages_outside_the_subset_fail_explicitly() {
    let schema = independent_schema();
    assert!(encode_message(&json!({"1": 1}), Some("MissingMessage"), &schema).is_err());
    assert!(decode_message(&[8, 1], Some("MissingMessage"), &schema, true).is_err());
    assert_eq!(
        decode_message(&[8, 1], None, &schema, true).unwrap()["1"],
        1
    );
}

#[test]
fn evenai_wake_mask_preserves_absence_zero_and_high_bit() {
    common::require_bundled_schema();
    use even_protocol::g2::services::{evenai_config, evenai_config_with_wake_mask};
    let schema = independent_schema();
    let old = evenai_config(8, 0, 1, 0, 1, 30, 0);
    for mask in [None, Some(0), Some(0x8000_0000), Some(u32::MAX)] {
        let bytes = evenai_config_with_wake_mask(8, 0, 1, 0, 1, 30, 0, mask);
        assert_eq!(bytes == old, mask.is_none());
        let decoded = decode_message(&bytes, Some("EvenAIDataPackage"), &schema, true).unwrap();
        assert_eq!(
            decoded["config"]
                .get("disableVoiceWakeupDuringFeatures")
                .cloned(),
            mask.map(|n| json!(n))
        );
    }
}

#[test]
fn evenai_bodies_reach_the_independent_decoder() {
    common::require_bundled_schema();
    use even_protocol::g2::services::{evenai_ask, evenai_package, evenai_vad, parse_evenai};
    let ask = evenai_ask(1, 2, "hello", 1, 1, 0, 0, 1, 1, 0);
    assert_eq!(parse_evenai(&ask)["ask"]["text"], "hello");
    let vad = evenai_vad(1, 1, 2, 0);
    assert_eq!(parse_evenai(&vad)["vad"]["vadStatus"], 1);
    assert!(evenai_package(99, 1, 65535, &[], 2).is_empty());
}

#[test]
fn embedded_role_time_and_repeated_text_use_sdk_tags() {
    let schema = independent_schema();
    for (name, payload, bytes) in [
        (
            "DevCfgDataPackage",
            json!({"roleChange": {"asCmdRole": 1}}),
            vec![0x22, 2, 8, 1],
        ),
        (
            "DevCfgDataPackage",
            json!({"timeSync": {"timestamp": 128, "timezone": 0}}),
            vec![0x82, 8, 5, 8, 0x80, 1, 0x10, 0],
        ),
        (
            "evenhub_main_msg_ctx",
            json!({"CreateMessage": {"TextObject": [{"Content": "\u{d55c}"}, {"Content": "B"}]}}),
            vec![
                0x1a, 12, 0x1a, 5, 0x62, 3, 0xed, 0x95, 0x9c, 0x1a, 3, 0x62, 1, 66,
            ],
        ),
    ] {
        assert_eq!(
            encode_message(&payload, Some(name), &schema).unwrap(),
            bytes
        );
        assert_eq!(
            decode_message(&bytes, Some(name), &schema, true).unwrap(),
            payload
        );
    }
}

#[test]
fn nested_page_objects_are_preserved_and_empty_image_pages_fail() {
    common::require_bundled_schema();
    use even_protocol::g2::services::*;
    let children = json!([{"name":"entry","items":["Choice"]}]);
    let menu = evenhub_create_desktop_menu_page("title", &children, 10000, 0, 1);
    assert!(parse_evenhub(&menu)["containers"]["menu"].is_object());
    let image = evenhub_create_image_page("title", &children, 10000, 0, 1).unwrap();
    assert_eq!(
        parse_evenhub(&image)["containers"]["image"][0]["ContainerName"],
        "entry"
    );
    assert!(evenhub_create_image_page("title", &json!([]), 10000, 0, 1).is_err());
    let list = evenhub_create_list_page("title", &children, None, 1, 0, 10000);
    assert_eq!(
        parse_evenhub(&list)["containers"]["list"][0]["ContainerName"],
        "entry"
    );
    let page = evenhub_create_page("title", "body", 1, 0, 10000);
    assert_eq!(
        parse_evenhub(&page)["containers"]["text"][1]["Content"],
        "body"
    );
}

#[test]
fn setting_request_matches_mobile_session_and_reports_echo_magic() {
    common::require_bundled_schema();
    use even_protocol::g2::services::{g2setting_request, parse_g2setting};
    let wire = g2setting_request(0x109, 1);
    assert_eq!(wire, [8, 2, 16, 9, 34, 2, 8, 1]);
    let reply = parse_g2setting(&[8, 3, 16, 0x89, 1, 42, 2, 8, 1]);
    assert_eq!(reply["command_id"], 3);
    assert_eq!(reply["magic"], 137);
}

#[test]
fn signedness_is_only_inferred_from_the_message_definition() {
    let schema=Schema::from_json(r#"{"messages":{"Sample":[[1,"signed","int64",false],[2,"unsigned","uint64",false]]},"enums":{}}"#).unwrap();
    for num in [i64::MIN, -20, -1, 0, 1, i64::MAX] {
        let input = json!({"signed":num,"unsigned":num as u64});
        let bytes = encode_message(&input, Some("Sample"), &schema).unwrap();
        assert_eq!(
            decode_message(&bytes, Some("Sample"), &schema, false).unwrap(),
            input
        );
        assert_eq!(
            decode_message(&bytes, None, &schema, false).unwrap()["1"],
            num as u64
        );
    }
}
