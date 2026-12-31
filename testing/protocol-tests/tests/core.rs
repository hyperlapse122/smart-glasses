use even_protocol::crc::{
    crc16_ccitt_false_default, crc16_modbus_default, crc32_ieee_default, crc32c_default,
};
use even_protocol::proto::{Schema, decode_message, encode_message};
use serde_json::json;

mod common;

#[test]
fn crc_vectors_match_firmware_checkpoints() {
    assert_eq!(crc16_ccitt_false_default(b"123456789"), 0x29B1);
    assert_eq!(crc16_modbus_default(b"123456789"), 0x4B37);
    assert_eq!(crc32_ieee_default(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32c_default(b"123456789"), 0xC052_A8C8);
    assert_eq!(crc32c_default(&[b'A'; 64]), 0x405C_3FFE);
    let range: Vec<u8> = (0..64u8).collect();
    assert_eq!(crc32c_default(&range), 0xCF41_BC26);
}

#[test]
fn explicit_zero_repeated_and_unknown_fields_roundtrip() {
    let schema = Schema::bundled().unwrap();
    let raw = encode_message(
        &json!({"ItemCount": 0, "ItemName": ["a", "b"]}),
        Some("List_ItemContainerProperty"),
        &schema,
    )
    .unwrap();
    let dec = decode_message(&raw, Some("List_ItemContainerProperty"), &schema, true).unwrap();
    assert_eq!(dec["ItemCount"], 0);
    assert_eq!(dec["ItemName"], json!(["a", "b"]));

    let unknown = decode_message(&[0x08, 0x01, 0x98, 0x06, 0x07], None, &schema, true).unwrap();
    assert_eq!(unknown["1"], 1);
    let with_msg = decode_message(
        &[0x08, 0x01, 0x98, 0x06, 0x07],
        Some("DevCfgDataPackage"),
        &schema,
        true,
    )
    .unwrap();
    assert_eq!(with_msg["commandId"]["value"], 1);
    assert_eq!(with_msg["_unknown"][0]["tag"], 99);
}

#[test]
fn malformed_protobuf_and_builder_bounds_return_errors() {
    common::require_bundled_schema();
    let schema = Schema::bundled().unwrap();
    let mut bad = vec![0x80u8; 32];
    assert!(decode_message(&bad, None, &schema, true).is_err());
    bad = vec![0x0a, 0xff, 0xff, 0xff, 0xff, 0x7f];
    assert!(decode_message(&bad, Some("DevCfgDataPackage"), &schema, true).is_err());

    let empty = serde_json::json!([]);
    assert!(even_protocol::g2::services::evenhub_create_image_page("T", &empty, 1, 0, 0).is_err());
    let five = serde_json::json!([{}, {}, {}, {}, {}]);
    assert!(even_protocol::g2::services::evenhub_create_image_page("T", &five, 1, 0, 0).is_err());
    assert!(even_protocol::g2::services::evenhub_ack(0, 0, 999, 0, None).is_err());
    assert_eq!(
        even_protocol::util::hex_to_bytes("0x0102").unwrap(),
        vec![1, 2]
    );
}
