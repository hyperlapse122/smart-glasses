use super::{TestError, invalid};
use serde_json::Value;

pub(super) fn request(method: &str, params: &mut Value) -> Result<(), TestError> {
    let required = |key, valid: fn(&Value) -> bool, expected| {
        if params.get(key).is_some_and(valid) {
            Ok(())
        } else {
            Err(invalid(format!("{key} must be {expected}")))
        }
    };
    let optional = |key, valid: fn(&Value) -> bool, expected| {
        if params.get(key).is_none_or(valid) {
            Ok(())
        } else {
            Err(invalid(format!("{key} must be {expected}")))
        }
    };
    let string = |key| optional(key, Value::is_string, "a string");
    let uint = |key| optional(key, Value::is_u64, "a nonnegative integer");

    match method {
        "reset" | "events" | "inject" | "send_wire" | "frame" | "frame_canvas"
        | "screenshot_png" | "screenshot_4bpp" => string("device")?,
        _ => {}
    }

    match method {
        "events" => {
            uint("since")?;
            optional(
                "limit",
                |value| matches!(value.as_u64(), Some(0..=100_000)),
                "an integer from 0 to 100000",
            )?;
        }
        "frame" => uint("since")?,
        "verify_exchange" => {
            uint("since")?;
            optional("settings", Value::is_boolean, "a boolean")?;
        }
        "inject" => {
            required("kind", Value::is_string, "a string")?;
            optional("payload", Value::is_object, "an object")?;
        }
        "send_wire" => {
            string("channel")?;
            required("data", Value::is_string, "a string")?;
        }
        "g2_send" | "g2_message" | "g2_service" => {
            if method == "g2_message" {
                required("message", Value::is_string, "a string")?;
                optional("sid", identifier, "a string or nonnegative integer")?;
            } else {
                required("sid", identifier, "a string or nonnegative integer")?;
            }
            if method == "g2_send" {
                string("payload")?;
            } else {
                optional("fields", Value::is_object, "an object")?;
            }
            string("channel")?;
            optional(
                "flags",
                |value| matches!(value.as_u64(), Some(0..=0xffff_ffff)),
                "an integer from 0 to 4294967295",
            )?;
            optional(
                "mtu",
                |value| matches!(value.as_u64(), Some(1..=4096)),
                "an integer from 1 to 4096",
            )?;
            for key in ["syncId", "sync_id"] {
                optional(
                    key,
                    |value| matches!(value.as_u64(), Some(0..=255)),
                    "an integer from 0 to 255",
                )?;
            }
            if let Some(sync_id) = params.get("syncId").cloned() {
                if params
                    .get("sync_id")
                    .is_some_and(|native| *native != sync_id)
                {
                    return Err(invalid("syncId and sync_id conflict"));
                }
                params["sync_id"] = sync_id;
            }
        }
        "r1_send" => {
            required("module", identifier, "a string or nonnegative integer")?;
            optional("cmd", identifier, "a string or nonnegative integer")?;
            optional("sub", identifier, "a string or nonnegative integer")?;
            for key in ["payload", "channel"] {
                string(key)?;
            }
            string("variant")?;
            optional(
                "status",
                |value| matches!(value.as_u64(), Some(0..=255)),
                "an integer from 0 to 255",
            )?;
            optional(
                "serial",
                |value| matches!(value.as_u64(), Some(0..=65535)),
                "an integer from 0 to 65535",
            )?;
        }
        "scenario_run" => {
            optional("scenario", Value::is_object, "an object")?;
            let scenario = params.get("scenario").unwrap_or(params);
            if scenario.get("steps").is_none_or(Value::is_array)
                && scenario.get("file").is_none_or(Value::is_string)
            {
                return Ok(());
            }
            return Err(invalid(
                "scenario steps must be an array and file must be a string",
            ));
        }
        "schema_message" => required("message", Value::is_string, "a string")?,
        "file_get" | "file_put" | "file_delete" => {
            required("path", Value::is_string, "a string")?;
            if method == "file_put" {
                for key in ["hex", "base64", "data"] {
                    string(key)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn identifier(value: &Value) -> bool {
    value.is_string() || value.is_u64()
}

pub(super) fn response(method: &str, value: &Value) -> Result<(), TestError> {
    let valid = match method {
        "status" => status(value),
        "snapshot" => snapshot(value),
        "events" => every(value, event),
        "g2_send" | "g2_message" | "g2_service" => {
            wire(value)
                && value["sid"].is_number()
                && value["payload_hex"].is_string()
                && every(&value["frames_sent"], Value::is_string)
        }
        "inject" | "send_wire" | "r1_send" => wire(value),
        "schema_message" => value["name"].is_string() && every(&value["fields"], schema_field),
        "schema_messages" => every(value, Value::is_string),
        "files" => every(&value["files"], Value::is_string),
        "scenarios" => every(&value["scenarios"], scenario_summary),
        "capabilities" | "features" | "advance" | "reset" | "scenario_run"
        | "scenario_run_file" | "file_get" | "file_put" | "file_delete" | "frame"
        | "frame_canvas" => value.is_object(),
        "last_event_seq" => value.is_u64(),
        "screenshot_png" | "screenshot_4bpp" => value.is_string(),
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(TestError::Execution {
            kind: "InvalidResponse".into(),
            reason: format!("native {method} response has an unexpected shape"),
        })
    }
}

fn every(value: &Value, valid: impl FnMut(&Value) -> bool) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(valid))
}

fn optional(value: &Value, keys: &[&str], valid: fn(&Value) -> bool) -> bool {
    keys.iter().all(|key| value.get(key).is_none_or(valid))
}

fn status(value: &Value) -> bool {
    value.is_object()
        && optional(value, &["backend"], Value::is_string)
        && optional(
            value,
            &["running", "executes_firmware", "started"],
            Value::is_boolean,
        )
        && optional(value, &["time_ms", "last_event_seq"], Value::is_number)
}

fn snapshot(value: &Value) -> bool {
    value.is_object()
        && optional(value, &["backend"], Value::is_string)
        && optional(value, &["executes_firmware"], Value::is_boolean)
        && optional(value, &["time_ms"], Value::is_number)
        && optional(value, &["g2"], g2_snapshot)
        && optional(value, &["r1"], r1_snapshot)
}

fn g2_snapshot(value: &Value) -> bool {
    value.is_object()
        && optional(
            value,
            &["auth", "connected", "display_on"],
            Value::is_boolean,
        )
        && optional(value, &["boot_stage"], Value::is_string)
        && optional(value, &["frame_seq"], Value::is_number)
}

fn r1_snapshot(value: &Value) -> bool {
    let reading = |value: &Value| value.is_null() || value.is_number();
    value.is_object()
        && optional(value, &["connected"], Value::is_boolean)
        && optional(value, &["wear", "charging"], |v| {
            v.is_null() || v.is_boolean()
        })
        && optional(value, &["steps", "battery"], reading)
        && value
            .get("vitals")
            .is_none_or(|v| v.as_object().is_some_and(|v| v.values().all(reading)))
        && optional(value, &["dfu"], Value::is_object)
}

fn event(value: &Value) -> bool {
    value["seq"].is_number()
        && value["time_ms"].is_number()
        && value["device"].is_string()
        && value["channel"].is_string()
        && value["kind"].is_string()
        && value["data"].is_object()
}

fn wire(value: &Value) -> bool {
    value["device"].is_string()
        && every(&value["outgoing"], |frame| {
            frame["channel"].is_string() && frame["hex"].is_string() && frame["length"].is_number()
        })
}

fn schema_field(value: &Value) -> bool {
    value["name"].is_string()
        && value["tag"].is_number()
        && value["type"].is_string()
        && value["repeated"].is_boolean()
        && value
            .get("enum")
            .is_some_and(|v| v.is_null() || v.is_object())
}

fn scenario_summary(value: &Value) -> bool {
    value["file"].is_string()
        && value["name"].is_string()
        && value["description"].is_string()
        && value["steps"].is_number()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_malformed_native_results() {
        for (method, reply) in [
            ("status", json!({"running":null})),
            ("snapshot", json!({"g2":{"frame_seq":"1"}})),
            ("snapshot", json!({"r1":{"vitals":{"hr":false}}})),
            ("snapshot", json!({"r1":{"dfu":[]}})),
            (
                "events",
                json!([{"seq":1,"time_ms":0,"device":"g2","channel":"input","kind":"gesture","data":[]}]),
            ),
            (
                "send_wire",
                json!({"device":"r1","outgoing":[{"channel":"r1","hex":"","length":"0"}]}),
            ),
            (
                "g2_message",
                json!({"device":"g2","sid":128,"payload_hex":"","outgoing":[],"frames_sent":[5]}),
            ),
            (
                "schema_message",
                json!({"name":"Message","fields":[{"name":"member","tag":1,"type":"int","repeated":false}]}),
            ),
            ("schema_messages", json!(["Message", null])),
            ("files", json!({"files":[false]})),
            (
                "scenarios",
                json!({"scenarios":[{"file":"name.json","name":"name","steps":2}]}),
            ),
            ("scenario_run", json!([])),
            ("screenshot_png", json!({"data":""})),
        ] {
            assert!(
                matches!(
                    response(method, &reply),
                    Err(TestError::Execution { kind, reason })
                        if kind == "InvalidResponse" && reason.contains(method)
                ),
                "{method}: {reply}"
            );
        }
    }

    #[test]
    fn preserves_optional_and_extensible_response_fields() {
        for (method, reply) in [
            ("status", json!({"extra":{"field":true}})),
            (
                "snapshot",
                json!({"r1":{"wear":null,"battery":null,"charging":null,"steps":null,
                    "vitals":{"hr":null,"temp":36.5},"dfu":{}}}),
            ),
            (
                "send_wire",
                json!({"device":"r1","outgoing":[{"channel":"r1","hex":"ff","length":1,"decoded":[] }]}),
            ),
            (
                "schema_message",
                json!({"name":"Message","fields":[
                    {"name":"member","tag":1,"type":"int","repeated":false,"enum":null},
                    {"name":"kind","tag":2,"type":"Kind","repeated":false,"enum":{"1":"READY"}}
                ]}),
            ),
        ] {
            response(method, &reply).unwrap_or_else(|err| panic!("{method}: {err}"));
        }
    }
}
