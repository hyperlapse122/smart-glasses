//! Mobile EvenHub messages retain absent fields, including the distinction
//! between an entire text replacement and an update at offset zero.
use super::services::*;
use crate::errors::{EmulatorError, Result};
use crate::proto::fields::{Reader, Scalar, Writer};
use serde_json::{Value, json};

pub fn replace_text(text: &str, magic: i64, id: i64, name: &str) -> Result<Vec<u8>> {
    let mut body = Writer::default();
    body.put(1, Scalar::Int(id), true)?
        .put(2, Scalar::Text(name), true)?
        .put(5, Scalar::Text(text), true)?;
    Ok(evenhub_package(5, magic, Some(9), Some(&body.finish())))
}
pub fn rebuild_image_page(title: &str, images: &Value, magic: i64) -> Result<Vec<u8>> {
    if !images
        .as_array()
        .is_some_and(|items| (1..=4).contains(&items.len()))
    {
        return Err(EmulatorError::Protocol(
            "1..4 image containers required".into(),
        ));
    }
    Ok(evenhub_rebuild_page(
        title,
        Some(images),
        None,
        None,
        None,
        magic,
    ))
}

/// Normalize the desktop parser's response metadata and retain field
/// presence for input events. The SDK validates frame integrity upstream.
pub fn event(payload: &[u8]) -> Value {
    let parsed = parse_evenhub(payload);
    let reader = Reader::new(payload);
    let mut out =
        json!({"cmd": parsed["cmd"],"magic": parsed["magic"],"isSuccess":parsed["is_success"]});
    for (name, key) in [
        ("response_field", "responseField"),
        ("response_error", "responseError"),
        ("imu_enabled", "imuEnabled"),
        ("audio_enabled", "audioEnabled"),
        ("menu_widget_id", "menuWidgetId"),
        ("menu_click_item_id", "menuClickItemId"),
        ("menu_sub_parent_id", "menuSubParentId"),
        ("menu_sub_item_id", "menuSubItemId"),
        ("menu_sub_index", "menuSubIndex"),
        ("menu_sub_status", "menuSubStatus"),
        ("menu_error_string", "menuResponseErrorString"),
    ] {
        if !parsed[name].is_null() {
            out[key] = parsed[name].clone();
        }
    }
    if let Some(input) = reader.message(13) {
        if let Some(sys) = input.message(3) {
            let imu = sys.message(3);
            let axis = |n| imu.as_ref().and_then(|r| r.float(n));
            out["sysEvent"] = json!({"eventType":sys.int(1).unwrap_or(0),"eventSource":sys.int(2),"widgetId":sys.int(5),"sessionId":sys.int(6),"exitReason":sys.int(4),"imuX":axis(1),"imuY":axis(2),"imuZ":axis(3)});
        }
        if let Some(list) = input.message(1) {
            out["listEvent"] = json!({"containerId":list.int(1).unwrap_or(0),"containerName":list.text(2).unwrap_or_default(),"selectedName":list.text(3),"selectedIndex":list.int(4),"eventType":list.int(5)});
        }
        if let Some(text) = input.message(2) {
            out["textEvent"] = json!({"containerId":text.int(1).unwrap_or(0),"containerName":text.text(2).unwrap_or_default(),"eventType":text.int(3)});
        }
    }
    out
}

pub fn describe_input(event: &Value) -> Option<String> {
    if let Some(sys) = event.get("sysEvent") {
        let code = sys["eventType"].as_i64()?;
        let label = [
            "Tap (click)",
            "Scroll up",
            "Scroll down",
            "Double tap",
            "Foreground enter",
            "Foreground exit",
            "Abnormal exit",
            "System shutdown",
            "IMU data",
        ]
        .get(code as usize)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("System event({code})"));
        let source = match sys["eventSource"].as_i64() {
            Some(1) => " (Glasses touch)".into(),
            Some(2) => " (Ring touch)".into(),
            Some(3) => " (Glasses button)".into(),
            Some(n) => format!(" (source={n})"),
            None => String::new(),
        };
        return Some(format!("Input: {label}{source}"));
    }
    if let Some(list) = event.get("listEvent") {
        return Some(format!(
            "Input: list '{}' selected={} idx={} event={}",
            list["containerName"].as_str()?,
            list["selectedName"].as_str().unwrap_or("-"),
            list["selectedIndex"].as_i64().unwrap_or(0),
            list["eventType"].as_i64().unwrap_or(0)
        ));
    }
    let text = event.get("textEvent")?;
    Some(format!(
        "Input: text '{}' event={}",
        text["containerName"].as_str()?,
        text["eventType"].as_i64().unwrap_or(0)
    ))
}
