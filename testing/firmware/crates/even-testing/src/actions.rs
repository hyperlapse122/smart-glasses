//! Human-readable shortcuts for the firmware fixtures, shared by both transports.
use super::{TestError, invalid};
use serde_json::{Value, json};

pub(super) fn expand<'a>(method: &'a str, p: &Value) -> Result<(&'a str, Value), TestError> {
    let argument = |key, default, valid: fn(&Value) -> bool, expected| {
        p.get(key)
            .cloned()
            .or(default)
            .filter(valid)
            .ok_or_else(|| invalid(format!("{key} must be {expected}")))
    };
    let integer = |key, default| argument(key, default, Value::is_i64, "an integer");
    let string = |key, default| argument(key, default, Value::is_string, "a string");
    let g2 = |cmd: u32, magic: u8, mut fields: Value| -> Result<_, TestError> {
        fields["commandId"] = json!(cmd);
        fields["magicRandom"] = integer("magic", Some(json!(magic)))?;
        Ok((
            "g2_message",
            json!({"sid":128,"message":"DevCfgDataPackage","fields":fields}),
        ))
    };
    let ring = |sub: &str, status: u8, payload: &str| {
        (
            "r1_send",
            json!({"module":"system","cmd":0,"sub":sub,"payload":payload,"status":status}),
        )
    };
    let inject = |device: &str, kind: &str, payload: Value| {
        (
            "inject",
            json!({"device":device,"kind":kind,"payload":payload}),
        )
    };
    let (command, mut args) = match method {
        "g2.auth" => g2(4, 1, json!({"authMgr":{"secAuth":true,"phoneType":4}}))?,
        "g2.setRole" => g2(
            5,
            2,
            json!({"roleChange":{"asCmdRole":integer("role",Some(json!(1)))?}}),
        )?,
        "g2.timeSync" => g2(
            128,
            3,
            json!({"timeSync":{"timestamp":integer("timestamp", None)?,"timezone":integer("timezone",Some(json!(0)))?}}),
        )?,
        "g2.heartbeat" => g2(14, 4, json!({}))?,
        "g2.createTextPage" => (
            "g2_message",
            json!({
                "sid":224,"flags":32,"message":"evenhub_main_msg_ctx",
                "fields":{"Cmd":0,"MagicRandom":integer("magic",Some(json!(5)))?,"CreateMessage":{
                    "ContainerTotalNum":1,"widgetId":integer("widgetId",Some(json!(10000)))?,
                    "TextObject":[{"ContainerID":integer("containerId",Some(json!(1)))?,
                        "ContainerName":string("containerName",Some(json!("main")))?,
                        "IsEventCapture":1,"Content":string("text", None)?,
                        "XPosition":integer("x",Some(json!(12)))?,"YPosition":integer("y",Some(json!(12)))?,
                        "Width":integer("width",Some(json!(280)))?,"Height":integer("height",Some(json!(80)))?}]
                }}
            }),
        ),
        "g2.gesture" => inject("g2", "gesture", json!({"action":string("action", None)?})),
        "g2.click" => inject("g2", "gesture", json!({"action":"click"})),
        "g2.headUp" => inject("g2", "head_up", json!({})),
        "g2.headDown" => inject("g2", "head_down", json!({})),
        "r1.pairAuth" => ring("pairAuth", 2, "01"),
        "r1.deviceStatus" => {
            let (cmd, mut a) = ring("deviceStatus", 0, "");
            a["serial"] = json!(0x1234);
            (cmd, a)
        }
        "r1.healthSettingsStatus" => ring("healthSettingsStatus", 0, ""),
        "r1.systemSettingsStatus" => ring("systemSettingsStatus", 0, ""),
        "r1.timeSync" => {
            let zone = integer("timezone", Some(json!(0)))?
                .as_i64()
                .and_then(|v| i16::try_from(v).ok())
                .ok_or_else(|| invalid("invalid timezone"))?;
            let time = integer("timestamp", None)?
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| invalid("invalid timestamp"))?;
            let mut bytes = [0u8; 12];
            bytes[..2].copy_from_slice(&zone.to_le_bytes());
            bytes[2..6].copy_from_slice(&time.to_le_bytes());
            ring("systemTime", 2, &hex(&bytes))
        }
        "r1.linkToGlasses" => ring(
            "linkToGlasses",
            2,
            p["payloadHex"]
                .as_str()
                .ok_or_else(|| invalid("payloadHex must be a string"))?,
        ),
        "r1.getAlgoKeyStatus" => ring("getAlgoKeyStatus", 0, ""),
        "r1.setAlgoKey" => {
            let key = p["key"]
                .as_str()
                .ok_or_else(|| invalid("expected key"))?
                .as_bytes();
            let size = u8::try_from(key.len()).map_err(|_| invalid("key exceeds 255 bytes"))?;
            ring("setAlgoKey", 2, &format!("{size:02x}{}", hex(key)))
        }
        "r1.deleteRingInfo" => ring("deleteRingInfo", 2, "02"),
        "r1.wear" => inject(
            "r1",
            "wear",
            json!({"worn":argument("worn", Some(json!(true)), Value::is_boolean, "a boolean")?}),
        ),
        "r1.sleepStart" => inject("r1", "sleep_start", json!({})),
        "r1.sleepEnd" => inject("r1", "sleep_end", json!({})),
        "r1.setHeartRate" | "r1.setSpO2" | "r1.setHrv" | "r1.setTemperature" | "r1.setSteps" => {
            let kind = match method {
                "r1.setHeartRate" => "set_hr",
                "r1.setSpO2" => "set_spo2",
                "r1.setHrv" => "set_hrv",
                "r1.setTemperature" => "set_temp",
                _ => "set_steps",
            };
            let value = if method == "r1.setTemperature" {
                argument("value", None, Value::is_number, "a number")?
            } else {
                integer("value", None)?
            };
            inject("r1", kind, json!({"value":value}))
        }
        _ => return Ok((method, p.clone())),
    };
    for key in [
        "flags", "mtu", "sync_id", "syncId", "channel", "variant", "serial",
    ] {
        if let Some(v) = p.get(key) {
            args[key] = v.clone();
        }
    }
    Ok((command, args))
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(text, "{b:02x}").unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamps_are_little_endian_and_bounded() {
        let (_, p) = expand(
            "r1.timeSync",
            &json!({"timezone":-60,"timestamp":0x01020304}),
        )
        .unwrap();
        assert_eq!(p["payload"], "c4ff04030201000000000000");
        assert!(expand("r1.timeSync", &json!({"timestamp":-1})).is_err());
        assert!(expand("r1.setSteps", &json!({})).is_err());
    }
}
