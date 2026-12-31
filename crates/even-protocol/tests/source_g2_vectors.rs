use even_protocol::g2::services;
use even_protocol::proto::{Schema, decode_message, encode_fields};
use serde_json::json;
fn schema() -> Schema {
    Schema::from_json(include_str!("../src/wire-independent.json")).unwrap()
}
#[test]
fn signed_and_unsigned_varints_match_original() {
    for (value, expected) in [
        (json!(-931281389i64), "938cf7c3fcffffffff01"),
        (json!(i64::MAX), "ffffffffffffffff7f"),
        (json!(1u64 << 63), "80808080808080808001"),
        (json!(-1), "ffffffffffffffffff01"),
    ] {
        let encoded = encode_fields(&[(1, "varint", value)]).unwrap();
        assert_eq!(even_protocol::util::bytes_to_hex(&encoded[1..]), expected);
    }
}
#[test]
fn devcfg_auth_package_roundtrip() {
    let bytes = services::devcfg_auth(7, true, 4, 0);
    let value = decode_message(&bytes, Some("DevCfgDataPackage"), &schema(), true).unwrap();
    assert_eq!(value["commandId"]["value"], 4);
    assert_eq!(value["magicRandom"], 7);
    assert_eq!(value["authMgr"]["secAuth"], true);
    assert_eq!(value["authMgr"]["phoneType"]["value"], 4);
}
#[test]
fn setting_brightness_matches_original_wire() {
    let bytes = services::g2setting_brightness(9, 73, 0, None, None);
    assert_eq!(
        even_protocol::util::bytes_to_hex(&bytes),
        "080110091a060a0408001049"
    );
    let parsed = services::parse_g2setting(&bytes);
    assert_eq!(parsed["command_id"], 1);
    assert_eq!(parsed["magic"], 9);
    assert_eq!(parsed["info"]["deviceReceiveBrightness"]["autoAdjust"], 0);
    assert_eq!(
        parsed["info"]["deviceReceiveBrightness"]["brightnessLevel"],
        73
    );
}
#[test]
fn evenai_config_preserves_optional_wakeup_mask_and_session() {
    let legacy = services::evenai_config(1, 1, 2, 0, 1, 30, 42);
    let decoded = decode_message(&legacy, Some("EvenAIDataPackage"), &schema(), true).unwrap();
    assert!(
        decoded["config"]
            .get("disableVoiceWakeupDuringFeatures")
            .is_none()
    );
    assert_eq!(decoded["sessionId"], 42);
    for value in [0, 1, u32::MAX] {
        let payload = services::evenai_config_with_wake_mask(1, 1, 2, 0, 1, 30, 42, Some(value));
        let parsed = decode_message(&payload, Some("EvenAIDataPackage"), &schema(), true).unwrap();
        assert_eq!(parsed["config"]["disableVoiceWakeupDuringFeatures"], value);
        assert_eq!(parsed["sessionId"], 42);
    }
}
#[test]
fn signed_int64_reader_preserves_negative_value() {
    let encoded = encode_fields(&[(2, "varint", json!(-20))]).unwrap();
    assert_eq!(encoded.len(), 11);
    assert_eq!(encoded[0], 0x10);
    let signed =
        Schema::from_json(r#"{"messages":{"Signed":[[2,"value","int64",false]]},"enums":{}}"#)
            .unwrap();
    let decoded = decode_message(&encoded, Some("Signed"), &signed, true).unwrap();
    assert_eq!(decoded["value"], json!(-20));
}

#[test]
fn original_setting_info_nested_fields() {
    let info = services::G2SettingInfo {
        brightness: Some(json!({"autoAdjust":0,"brightnessLevel":73})),
        x_coordinate: Some(json!(4)),
        y_coordinate: Some(json!(2)),
        head_up: Some(json!({"switch":1,"angle":30,"calibration_switch":0,"calibration":1})),
        silent_mode: Some(json!(1)),
        wear_detection: Some(json!(0)),
        dominant_hand: Some(json!(1)),
        shortcut_glasses: Some(json!({"application":1})),
        ..Default::default()
    };
    let parsed = services::parse_g2setting(&services::g2setting_set_info_with(5, &info));
    let fields = &parsed["info"];
    let brightness = &fields["deviceReceiveBrightness"];
    assert_eq!(brightness["brightnessLevel"], 73);
    assert_eq!(brightness["autoAdjust"], 0);
    let head = &fields["deviceReceiveHeadUpSetting"];
    for (name, expected) in [
        ("headUpSwitch", 1),
        ("headUpAngle", 30),
        ("headUpCalibrationSwitch", 0),
        ("headUpCalibration", 1),
    ] {
        assert_eq!(head[name], expected, "{name}");
    }
    assert_eq!(fields["deviceReceiveSilentModeSetting"]["silentMode"], 1);
    assert_eq!(fields["wearDetectionSetting"]["wearDetection"], 0);
    assert_eq!(fields["deviceReceiveXCoordinate"]["xCoordinateLevel"], 4);
    assert_eq!(fields["deviceReceiveYCoordinate"]["yCoordinateLevel"], 2);
}
#[test]
fn original_setting_request_and_report() {
    let req = services::parse_g2setting(&services::g2setting_request(11, 1));
    assert_eq!(req["command_id"], 2);
    assert_eq!(req["magic"], 11);
    let fields = json!({"1":1,"2":35,"3":2,"4":4,"5":"2.2.2.20","6":"2.2.2.21","7":1,"8":30,"10":1,"12":90,"13":1,"14":0,"18":1,"19":3});
    let result = services::parse_g2setting(&services::g2setting_report(12, &fields));
    assert_eq!(result["magic"], 12);
    let report = &result["report"];
    assert_eq!(report["leftSoftwareVersion"], "2.2.2.20");
    assert_eq!(report["rightSoftwareVersion"], "2.2.2.21");
    for (name, expected) in [
        ("battery", 90),
        ("chargingStatus", 1),
        ("autoBrightnessLevel", 35),
        ("autoBrightnessSwitchRestored", 1),
        ("headUpSwitchRestored", 1),
        ("headUpAngleRestored", 30),
        ("wearDetectionSwitchRestored", 1),
        ("silentModeSwitchRestored", 0),
        ("unreadMessageCount", 3),
    ] {
        assert_eq!(report[name], expected, "{name}");
    }
}
#[test]
fn original_device_respond() {
    let reply = services::parse_g2setting(&services::g2setting_respond(1, 42, 0));
    assert_eq!(
        reply["device_respond"],
        json!({"package_id":42,"receive_flag":0})
    );
    assert!(reply["report"].is_null());
}
