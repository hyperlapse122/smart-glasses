use even_protocol::g2::services;
use serde_json::json;
#[test]
fn ring_info_and_unpair_fields_match_original() {
    let mac = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
    let ring = services::devcfg_ring_info(9, true, &mac, "EVEN R1_445566", 0, 0);
    let result = services::parse_devcfg(&ring);
    assert_eq!(result["command_id"], 6);
    assert_eq!(result["ring_info"]["connect_ring"], true);
    assert_eq!(result["ring_info"]["ring_mac"], json!(mac));
    assert_eq!(result["ring_info"]["ring_name"], "EVEN R1_445566");
    let unpair = services::devcfg_unpair(10, 0, &mac, 0);
    assert_eq!(
        even_protocol::util::bytes_to_hex(&unpair),
        "0809100a420a08001206112233445566"
    );
}
#[test]
fn dominant_hand_universe_and_ring_shortcut_roundtrip() {
    let mac = vec![0x66, 0x55, 0x44, 0x33, 0x22, 0x11];
    let info = services::G2SettingInfo {
        dominant_hand: Some(json!(1)),
        ring_mac: Some(mac.clone()),
        universe: Some(
            json!({"unitFormat":1,"distanceUnit":2,"timeFormat":0,"dateFormat":1,"temperatureUnit":2}),
        ),
        shortcut_ring: Some(json!({"application":7,"displayOffEnable":true})),
        ..Default::default()
    };
    let data = services::g2setting_set_info_with(3, &info);
    let parsed = services::parse_g2setting(&data);
    let info = &parsed["info"];
    assert_eq!(info["appSendDominantHand"]["dominantHand"], 1);
    assert_eq!(info["appSendDominantHand"]["ringMac"], json!(mac));
    let u = &info["appSendUniverseSetting"];
    for (name, value) in [
        ("unitFormat", 1),
        ("distanceUnit", 2),
        ("timeFormat", 0),
        ("dateFormat", 1),
        ("temperatureUnit", 2),
    ] {
        assert_eq!(u[name], value, "{name}");
    }
    let ring = &info["appSendShortcutSetting"]["ring"];
    assert_eq!(ring["application"], 7);
    assert_eq!(ring["displayOffEnable"], true);
}
#[test]
fn setting_send_info_and_app_response_parse_together() {
    use even_protocol::proto::encode_fields;
    let info = encode_fields(&[(1, "varint", json!(2)), (2, "varint", json!(0))]).unwrap();
    let response = encode_fields(&[(1, "varint", json!(77)), (2, "varint", json!(1))]).unwrap();
    let payload = encode_fields(&[
        (1, "varint", json!(4)),
        (2, "varint", json!(6)),
        (5, "bytes", json!(info)),
        (7, "bytes", json!(response)),
    ])
    .unwrap();
    let parsed = services::parse_g2setting(&payload);
    assert_eq!(parsed["command_id"], 4);
    assert_eq!(parsed["magic"], 6);
    assert_eq!(parsed["send_info"]["recalibrationStatus"], 2);
    assert_eq!(parsed["send_info"]["silentModeSwitch"], 0);
    assert_eq!(parsed["app_respond"]["package_id"], 77);
    assert_eq!(parsed["app_respond"]["receive_flag"], 1);
    assert!(parsed.get("device_respond").is_none());
}
#[test]
fn devcfg_time_sync_and_heartbeat_report_roundtrip() {
    let encoded = services::devcfg_time_sync(3, 1_760_000_000, -20, 0);
    let parsed = services::parse_devcfg(&encoded);
    assert_eq!(parsed["command_id"], 128);
    assert_eq!(parsed["time_sync"]["timestamp"], 1_760_000_000);
    assert_eq!(parsed["time_sync"]["timezone"], -20);
    let encoded = services::devcfg_heartbeat_report(4, 123456, 88, 81);
    let parsed = services::parse_devcfg(&encoded);
    assert_eq!(parsed["command_id"], 132);
    assert_eq!(parsed["heartbeat_report"]["right_soc"], 88);
    assert_eq!(parsed["heartbeat_report"]["left_soc"], 81);
}
#[test]
fn setting_builder_keeps_glasses_and_ring_shortcuts_as_distinct_entries() {
    let info = services::G2SettingInfo {
        app_page: Some(json!(3)),
        advanced: Some(json!(2)),
        gestures: Some(json!([{"screenOn":1,"operationType":2,"appType":3}])),
        control_device: Some(json!(1)),
        shortcut_glasses: Some(
            json!({"target":1,"application":8,"widgetId":42,"evenhubName":"위젯"}),
        ),
        shortcut_ring: Some(
            json!({"application":9,"displayOffEnable":false,"widgetId":43,"evenhubName":"링"}),
        ),
        ..Default::default()
    };
    let bytes = services::g2setting_info_for_app(0, &info);
    assert_eq!(
        even_protocol::util::bytes_to_hex(&bytes),
        "3a0208034202080252080a06080110021803620208016a100a0e08011008182a2206ec9c84eca0af6a0d120b08091000182b2203eba781"
    );
}
#[test]
fn devcfg_role_heartbeat_and_top_level_result() {
    use even_protocol::proto::encode_fields;
    let pipe = services::parse_devcfg(&services::devcfg_role_change(2, 1, 0));
    assert_eq!(pipe["command_id"], 5);
    assert_eq!(pipe["role_change"]["as_cmd_role"], 1);
    assert_eq!(pipe["role_change"]["result"], 0);
    let cfg = services::parse_devcfg(&services::devcfg_heartbeat_cfg_set(3, false, 30, 2));
    assert_eq!(cfg["heartbeat_cfg"]["enable"], false);
    assert_eq!(cfg["heartbeat_cfg"]["interval_s"], 30);
    assert_eq!(cfg["heartbeat_cfg"]["result"], 2);
    let raw = services::devcfg_heartbeat_cfg_set(3, false, 0, 0);
    assert!(raw.windows(4).any(|w| w == [8, 0, 16, 0]));
    let cfg = services::parse_devcfg(&raw);
    assert_eq!(cfg["heartbeat_cfg"]["enable"], false);
    assert_eq!(cfg["heartbeat_cfg"]["interval_s"], 0);
    let top = encode_fields(&[
        (1, "varint", json!(4)),
        (2, "varint", json!(4)),
        (3, "varint", json!(9)),
    ])
    .unwrap();
    let top = services::parse_devcfg(&top);
    assert!(top.get("auth_mgr").is_none());
    assert_eq!(top["result"], 9);
    let auth = services::parse_devcfg(&services::devcfg_auth(7, true, 4, 0));
    assert!(auth.get("auth_mgr").is_some());
    assert!(auth.get("result").is_none());
}
