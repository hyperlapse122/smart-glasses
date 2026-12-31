//! Mobile G2 service behavior layered on the shared protobuf codecs.
use super::services;
use crate::errors::Result;
use crate::proto::fields::{Reader, Scalar, Writer};
use crate::proto::schema;
use crate::util::bytes_to_hex;
use serde_json::{Value, json};

/// Build a G2 envelope with explicit command and magic fields, followed by
/// bodies in the order supplied by the caller.
pub fn build_package(command_id: i32, magic: i32, fields: &[(u32, &[u8])]) -> Result<Vec<u8>> {
    let mut writer = Writer::default();
    writer.put(1, Scalar::Int(command_id.into()), true)?;
    writer.put(2, Scalar::Int(magic.into()), true)?;
    for &(tag, body) in fields {
        writer.put(tag, Scalar::Bytes(body), true)?;
    }
    Ok(writer.finish())
}

pub fn command_id(payload: &[u8]) -> i32 {
    Reader::new(payload).int(1).unwrap_or_default() as i32
}

pub fn magic(payload: &[u8]) -> i32 {
    Reader::new(payload).int(2).unwrap_or_default() as i32
}

pub fn service_catalog() -> impl Iterator<Item = (u8, &'static str)> {
    services::SERVICES.iter().filter_map(|spec| {
        let name = match spec.sid {
            0x01 => "Dashboard/app launch",
            0x04 => "Notifications",
            0x05 => "Translation (Translate)",
            0x06 => "Teleprompter (Teleprompt)",
            0x07 => "Even AI",
            0x09 => "Settings (G2Setting)",
            0x0b => "Conversation (Conversate)",
            0x0d => "Sync info (SyncInfo)",
            0x12 => "Notes",
            0x13 => "Audio report",
            0x1f => "Dashboard extension",
            0x20 => "Module settings",
            0x80 => "DevCfg (auth/heartbeat/time)",
            0x81 => "Glasses case",
            0x91 => "R1 ring data relay",
            0xc0 => "OTA command",
            0xc1 => "OTA raw data",
            0xc4 => "File service command",
            0xc5 => "File service data",
            0xc6 => "File service export",
            0xc2 | 0xc3 | 0xc7 => return None,
            _ => spec.name,
        };
        Some((spec.sid, name))
    })
}

pub const GENERIC_LAYOUT_SERVICES: &[u8] = &[0x06, 0x0a, 0x0b, 0xc0, 0xc1];

pub fn describe_layout(sid: u8, payload: &[u8]) -> String {
    let reader = Reader::new(payload);
    let (cmd, magic) = (
        reader.int(1).unwrap_or_default() as i32,
        reader.int(2).unwrap_or_default() as i32,
    );
    let fields: Vec<(u32, &str)> = match sid {
        0xc0 => vec![(3, "upgradeResp"), (4, "upgradeCmd")],
        0xc1 => vec![(3, "rawData"), (4, "upgradeData")],
        0x06 | 0x0a | 0x0b => services::get_service(sid)
            .and_then(|service| schema().message(service.message))
            .into_iter()
            .flat_map(|message| &message.fields)
            .filter(|field| field.tag >= 3 && (sid != 0x06 || field.tag <= 15))
            .map(|field| (field.tag, field.name.as_str()))
            .chain((sid == 0x0b).then_some((12, "tagTrackingData")))
            .collect(),
        _ => return format!("svc=0x{sid:x} {}B", payload.len()),
    };
    let mut fields = fields;
    fields.sort_unstable_by_key(|(tag, _)| *tag);
    fields.dedup_by_key(|(tag, _)| *tag);
    let present = fields
        .into_iter()
        .filter(|(tag, _)| reader.has(*tag))
        .map(|(tag, name)| format!("{name}(f{tag})"))
        .collect::<Vec<_>>()
        .join(",");
    format!("cmd={cmd} magic={magic} [{present}]")
}

pub fn health_sleep_detail(
    magic: i32,
    grade_text: &str,
    start_at: i64,
    end_at: i64,
    segments: &[(i32, i32)],
    error_code: Option<i32>,
    utc_offset_minutes: Option<i32>,
) -> Result<Vec<u8>> {
    let fields = json!({
        "gradeText": (!grade_text.is_empty()).then_some(grade_text),
        "startAt": start_at as i32,
        "endAt": end_at as i32,
        "segments": segments.iter().map(|&(state, duration)| json!({"1": state, "2": duration})).collect::<Vec<_>>(),
        "errorCode": error_code,
        "utcOffsetMinutes": utc_offset_minutes.map(|offset| ((offset << 1) ^ (offset >> 31)) as u32),
    });
    let body = services::encode_any("HealthSleepDetail", fields)?;
    build_package(5, magic, &[(7, &body)])
}

pub fn parse_health(payload: &[u8]) -> Value {
    let mut packet = services::parse_health(payload);
    if let Some(sleep) = packet.get_mut("sleep").and_then(Value::as_object_mut) {
        let body = Reader::new(payload).message(7).unwrap_or_default();
        if let Some(encoded) = body.int(6) {
            let encoded = encoded as u32;
            sleep.insert(
                "utcOffsetMinutes".into(),
                json!(((encoded >> 1) as i32) ^ -((encoded & 1) as i32)),
            );
        }
        sleep.entry("gradeText").or_insert(json!(""));
        sleep.insert("startAt".into(), json!(body.int(2).unwrap_or_default()));
        sleep.insert("endAt".into(), json!(body.int(3).unwrap_or_default()));
        sleep.entry("segments").or_insert(json!([]));
    }
    packet
}

pub fn health_data_type_label(data_type: i64) -> String {
    match data_type {
        1 => "All",
        2 => "Steps",
        3 => "Calories",
        4 => "Sleep",
        5 => "Heart rate",
        6 => "Blood oxygen",
        7 => "Temperature",
        8 => "HRV",
        9 => "Productivity",
        _ => return format!("Type {data_type}"),
    }
    .into()
}

pub fn sleep_state_label(state: i64) -> &'static str {
    match state {
        1 => "Awake",
        2 => "Asleep",
        _ => "Unknown",
    }
}

pub fn describe_health(payload: &[u8]) -> String {
    let reader = Reader::new(payload);
    let cmd = reader.int(1).unwrap_or_default();
    match cmd {
        1 => reader.message(3).map_or_else(
            || "health single (empty)".into(),
            |single| {
                let label = health_data_type_label(single.int(1).unwrap_or_default());
                let value = format_health_value(f64::from(single.float(3).unwrap_or_default()));
                let goal = single.int(2).unwrap_or_default();
                let duration = single.int(5).unwrap_or_default();
                format!("health single {label} value={value} goal={goal} duration={duration}")
            },
        ),
        2 => reader.message(4).map_or_else(
            || "health mult (empty)".into(),
            |mult| {
                let label = health_data_type_label(mult.int(1).unwrap_or_default());
                let count = mult.messages(2).len();
                let display = |tag| {
                    mult.int(tag)
                        .map_or_else(|| "null".into(), |n| n.to_string())
                };
                format!(
                    "health mult {label} sets={count} updated={} history={}",
                    display(4),
                    display(5)
                )
            },
        ),
        5 => reader.message(7).map_or_else(
            || "health sleep (empty)".into(),
            |sleep| {
                let grade = sleep.text(1).unwrap_or_default();
                let segments = sleep.messages(4);
                let asleep: i64 = segments
                    .iter()
                    .filter(|seg| seg.int(1) == Some(2))
                    .map(|seg| i64::from(seg.int(2).unwrap_or_default() as i32))
                    .sum();
                format!(
                    "health sleep grade='{grade}' segments={} asleep={asleep}s",
                    segments.len()
                )
            },
        ),
        _ => format!(
            "health cmd={cmd} magic={}",
            reader.int(2).unwrap_or_default()
        ),
    }
}

fn format_health_value(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into();
    }
    if value != 0.0 && !(1e-3..1e7).contains(&value.abs()) {
        let scientific = format!("{value:E}");
        let (mantissa, exponent) = scientific.split_once('E').unwrap();
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        format!("{mantissa}{fraction}E{exponent}")
    } else {
        let text = value.to_string();
        if text.contains('.') {
            text
        } else {
            format!("{text}.0")
        }
    }
}

pub fn translate_control(
    magic: i32,
    cmd: i32,
    language_pair: Option<&[u8]>,
    use_audio: Option<bool>,
    languages: &[(&str, &str)],
    src_key: Option<&str>,
    dst_key: Option<&str>,
) -> Result<Vec<u8>> {
    let mut body = Writer::default();
    body.put(1, Scalar::Int(cmd.into()), true)?;
    if let Some(pair) = language_pair {
        body.put(2, Scalar::Bytes(pair), false)?;
    }
    if let Some(use_audio) = use_audio {
        body.put(3, Scalar::Bool(use_audio), true)?;
    }
    for &(key, text) in languages {
        let mut item = Writer::default();
        item.put(1, Scalar::Text(key), false)?
            .put(2, Scalar::Text(text), false)?;
        body.put(5, Scalar::Bytes(&item.finish()), true)?;
    }
    for (tag, key) in [(6, src_key), (7, dst_key)] {
        if let Some(key) = key {
            body.put(tag, Scalar::Text(key), true)?;
        }
    }
    build_package(1, magic, &[(3, &body.finish())])
}

pub fn audio_report_start(magic: i64) -> Vec<u8> {
    services::audio_report_start(magic, "Even audio report")
}

pub fn parse_audio_report_comm_error(payload: &[u8]) -> Option<i64> {
    Reader::new(payload)
        .message(5)
        .map(|body| body.int(1).unwrap_or_default())
}

pub fn parse_note(payload: &[u8]) -> Value {
    let mut packet = services::parse_note(payload);
    let reader = Reader::new(payload);
    let text = packet["detail_page"]["pageText"]
        .as_str()
        .or_else(|| packet["list_item"]["items"][0]["title"].as_str())
        .or_else(|| packet["detail_meta"]["title"].as_str())
        .or_else(|| packet["draft_asr"]["text"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            reader.message(8).map(|request| {
                bytes_to_hex(request.bytes(1).unwrap_or_default()).to_ascii_uppercase()
            })
        })
        .or_else(|| {
            reader.message(7).map(|request| {
                let dir = request
                    .int(1)
                    .map_or_else(|| "null".into(), |n| n.to_string());
                format!("dir={dir}")
            })
        })
        .or_else(|| {
            reader
                .message(9)
                .map(|request| format!("page={}", request.int(2).unwrap_or_default()))
        });
    let error = [
        "comm_resp",
        "detail_meta",
        "detail_page",
        "list_item",
        "status_notify",
    ]
    .into_iter()
    .filter_map(|field| packet[field]["errorCode"].as_i64())
    .find(|code| *code != 0);
    packet["text"] = json!(text);
    packet["error_code"] = json!(error);
    packet["network_disconnected"] = json!(reader.message(16).and_then(|body| body.boolean(1)));
    if let Some(draft) = packet.get_mut("draft_asr").and_then(Value::as_object_mut) {
        draft.insert(
            "isFinal".into(),
            json!(
                reader
                    .message(13)
                    .and_then(|body| body.boolean(4))
                    .unwrap_or_default()
            ),
        );
    }
    packet
}

pub fn quicklist_add_item(magic: i64, item: &Value) -> Vec<u8> {
    let mut item = item.as_object().cloned().unwrap_or_default();
    item.insert("index".into(), json!(0));
    services::quicklist_item(magic, &Value::Object(item))
}

pub fn quicklist_comm_response(magic: i64, acked_command: i64, error_code: i64) -> Vec<u8> {
    services::quicklist_comm_resp(magic, acked_command, error_code, 3)
}

pub fn parse_quicklist(payload: &[u8]) -> Value {
    let mut packet = services::parse_quicklist(payload);
    if let Some(result) = packet
        .get_mut("foreground_result")
        .and_then(Value::as_object_mut)
    {
        let preview_titles: Vec<_> = result
            .get("previewItems")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|item| item["title"].as_str().unwrap_or_default())
            .collect();
        result.insert("previewTitles".into(), json!(preview_titles));
    }
    packet
}

pub fn parse_quicklist_text(payload: &[u8]) -> Option<String> {
    let reader = Reader::new(payload);
    reader
        .message(3)
        .map(|item| item.text(5).unwrap_or_default())
        .or_else(|| {
            reader
                .message(4)?
                .messages(3)
                .into_iter()
                .next()
                .map(|item| item.text(5).unwrap_or_default())
        })
        .or_else(|| {
            reader
                .message(8)
                .map(|result| result.text(4).unwrap_or_default())
        })
        .or_else(|| reader.message(7).map(|asr| asr.text(2).unwrap_or_default()))
}

pub fn notification_control(
    magic: i32,
    enabled: bool,
    auto_display: bool,
    avoid_disturb: bool,
    display_time: i32,
) -> Result<Vec<u8>> {
    let body = services::encode_any(
        "NotificationControl",
        json!({
            "1": i32::from(enabled), "2": i32::from(auto_display), "3": display_time.max(0),
            "5": i32::from(avoid_disturb),
        }),
    )?;
    build_package(1, magic, &[(3, &body)])
}

pub fn notification_whitelist_check(magic: i32, crc: u32) -> Result<Vec<u8>> {
    let body = services::encode_any("NotificationWhitelistChk", json!({"1": crc}))?;
    build_package(4, magic, &[(7, &body)])
}

pub fn notification_whitelist_control(magic: i32, disable: bool) -> Result<Vec<u8>> {
    let body = services::encode_any(
        "NotificationWhitelistCtrl",
        json!({"1": i32::from(disable)}),
    )?;
    build_package(3, magic, &[(6, &body)])
}

pub fn parse_notification_control(payload: &[u8]) -> Option<Value> {
    let mut packet = services::parse_notification(payload);
    packet.as_object_mut()?.remove("ctrl")
}

pub fn parse_notification_packet(payload: &[u8]) -> Value {
    let mut packet = services::parse_notification(payload);
    let reader = Reader::new(payload);
    if let Some(check) = reader.message(7) {
        packet["whitelist_check"] = json!({
            "whitelist_crc": check.int(1),
            "check_status": check.int(2),
            "error_code": check.int(3),
        });
    }
    if let Some(control) = reader.message(6) {
        packet["whitelist_ctrl"] = json!({
            "whitelist_disable": control.int(1),
            "error_code": control.int(2),
        });
    }
    packet
}

pub fn parse_glasses_case(payload: &[u8]) -> Option<Value> {
    let mut packet = services::parse_glasses_case(payload);
    Reader::new(payload).message(3)?;
    packet.as_object_mut()?.remove("case_info")
}

pub fn parse_syncinfo(payload: &[u8]) -> Option<Value> {
    Reader::new(payload).message(3)?;
    let parsed = services::parse_syncinfo(payload);
    Some(json!({
        "background_app_id": parsed["background_app_id"],
        "foreground_app_id": parsed["foreground_app_id"],
    }))
}

pub fn parse_dashboard_ext(payload: &[u8]) -> Value {
    let mut packet = services::parse_dashboard_ext(payload);
    let reader = Reader::new(payload);
    if packet.get("send_file").is_some() {
        // Send field 6 carries bytes. Only the device response has a status.
        packet["send_file"]["status"] = json!(0);
    }
    if let Some(update) = reader.message(11) {
        let text = update.message(1);
        let image = update.message(2);
        let setup = update.message(3);
        let image_field = |tag| {
            image
                .as_ref()
                .and_then(|body| body.int(tag))
                .unwrap_or_default()
        };
        let setup_field = |tag| {
            setup
                .as_ref()
                .and_then(|body| body.int(tag))
                .unwrap_or_default()
        };
        packet["widget_ctx_update"] = json!({
            "textItems": text.map_or(0, |body| body.messages(1).len()),
            "imageWidgetPosition": image_field(1),
            "imageUserExtIndex": image_field(2),
            "imageMapSize": image_field(3),
            "imageCompressMode": image_field(4),
            "imageRawDataSize": image.as_ref().and_then(|body| body.bytes(5)).map_or(0, <[u8]>::len),
            "imageSessionId": image_field(6),
            "imageFragmentIndex": image_field(7),
            "imageFragmentPacketSize": image_field(8),
            "setupWidgetPosition": setup_field(1),
            "setupStatus": setup_field(2),
            "setupVersion": setup.as_ref().and_then(|body| body.text(3)),
            "setupHash": setup.as_ref().and_then(|body| body.text(4)),
        });
    }
    packet
}

pub fn parse_logger(payload: &[u8]) -> Value {
    let reader = Reader::new(payload);
    json!({
        "command_id": reader.int(1).unwrap_or_default(),
        "magic": reader.int(2).unwrap_or_default(),
        "ble_trans_en": reader.int(3),
        "level": reader.message(4).and_then(|body| body.int(1)),
        "log_text": reader.text(5),
        "request_names": reader.message(6).map(|body| body.strings(1)).unwrap_or_default(),
        "delete_name": reader.message(7).and_then(|body| body.text(1)),
    })
}

pub fn parse_tracepoint(payload: &[u8]) -> Value {
    let reader = Reader::new(payload);
    json!({
        "command_id": reader.int(1).unwrap_or_default(),
        "magic": reader.int(2).unwrap_or_default(),
        "request_names": reader.message(3).map(|body| body.strings(1)).unwrap_or_default(),
        "delete_name": reader.message(4).and_then(|body| body.text(1)),
        "result": reader.message(5).and_then(|body| body.int(1)),
    })
}

pub mod teleprompt {
    use super::{Value, services};

    pub fn start(magic: i64, setting: &Value) -> Vec<u8> {
        services::teleprompt_start(magic, Some(setting), 1)
    }

    pub fn close(magic: i64) -> Vec<u8> {
        services::teleprompt_close(magic, 1)
    }

    pub fn file_list(magic: i64, files: &Value, menu_mode: i64) -> Vec<u8> {
        services::teleprompt_file_list(magic, files, menu_mode, 2)
    }

    pub fn page_data(magic: i64, page_id: i64, line_count: i64, text: &str) -> Vec<u8> {
        services::teleprompt_page_data(magic, page_id, line_count, text, 3)
    }

    pub fn ai_sync(magic: i64, page_id: i64, line_id: i64, char_id: i64) -> Vec<u8> {
        services::teleprompt_ai_sync(magic, page_id, line_id, char_id, 4)
    }

    pub fn global_mode_update(magic: i64, mode: i64) -> Vec<u8> {
        services::teleprompt_global_mode_update(magic, mode, 5)
    }

    pub fn scroll_sync(magic: i64, page_id: i64, line_id: i64) -> Vec<u8> {
        services::teleprompt_scroll_sync(magic, page_id, line_id, 165)
    }

    pub fn mode_switch_response(magic: i64, error_code: i64) -> Vec<u8> {
        services::teleprompt_mode_switch_response(magic, error_code, 169)
    }

    pub fn heartbeat(
        magic: i64,
        app_page: i64,
        app_line: i64,
        os_page: i64,
        os_line: i64,
    ) -> Vec<u8> {
        services::teleprompt_heartbeat(magic, app_page, app_line, os_page, os_line, 255)
    }
}

pub mod conversate {
    use super::{Reader, Result, Scalar, Value, Writer, build_package, json, services};

    pub fn start(magic: i64, settings: &Value) -> Vec<u8> {
        services::conversate_start(magic, Some(settings), 1)
    }

    pub fn close(magic: i64) -> Vec<u8> {
        services::conversate_close(magic, 1)
    }

    pub fn pause(magic: i64) -> Vec<u8> {
        services::conversate_pause(magic, 1)
    }

    pub fn prep_note_list(magic: i32, list: &Value) -> Result<Vec<u8>> {
        let config = &list["menuConfig"];
        let mut fields = json!({
            "list": list["items"].as_array().into_iter().flatten().map(|item| {
                json!({"id": item["id"].as_i64().unwrap_or_default(), "title": item["title"].as_str().unwrap_or_default()})
            }).collect::<Vec<_>>(),
            "selectId": list["selectId"].as_i64().unwrap_or_default(),
        });
        if !config.is_null() {
            let lang_list = config["langKeys"].as_array().into_iter().flatten().map(|pair| {
                json!({"key": pair[0].as_str().unwrap_or_default(), "text": pair[1].as_str().unwrap_or_default()})
            }).collect::<Vec<_>>();
            let mut config_fields = json!({
                "transcribe": config["transcribe"].as_i64().unwrap_or_default(),
                "aiCue": config["aiCue"].as_i64().unwrap_or_default(),
                "langList": lang_list,
            });
            if let Some(key) = config["curLangKey"].as_str() {
                config_fields["curLangKey"] = json!(key);
            }
            fields["menuConfig"] = config_fields;
        }
        let body = services::encode_any("ConversatePrepNoteList", fields)?;
        build_package(3, magic, &[(5, &body)])
    }

    pub fn tag_data(
        magic: i32,
        tag_type: i32,
        text: &str,
        extended: &str,
        tag_id: i32,
    ) -> Result<Vec<u8>> {
        let mut body = Writer::default();
        body.put(1, Scalar::Int(tag_type.into()), true)?
            .put(2, Scalar::Text(text), true)?
            .put(3, Scalar::Text(extended), false)?
            .put(4, Scalar::Int(tag_id.into()), false)?;
        build_package(5, magic, &[(7, &body.finish())])
    }

    pub fn transcribe_data(magic: i64, text: &str, end: bool) -> Vec<u8> {
        services::conversate_transcribe_data(magic, text, i64::from(end), 6)
    }

    pub fn prep_note_packet(magic: i64, index: i64, text: &str) -> Vec<u8> {
        services::conversate_prep_note_packet(magic, index, text, 7)
    }

    pub fn interface_switch_response(
        magic: i64,
        error: i64,
        transcribe: i64,
        ai_cue: i64,
    ) -> Vec<u8> {
        services::conversate_interface_switch_response(magic, error, transcribe, ai_cue, 165)
    }

    pub fn lang_switch_response(magic: i64, error: i64) -> Vec<u8> {
        services::conversate_lang_switch_response(magic, error, 167)
    }

    pub fn heartbeat(magic: i64) -> Vec<u8> {
        services::conversate_heartbeat(magic, 255)
    }

    pub fn parse(payload: &[u8]) -> Value {
        let mut packet = services::parse_conversate(payload);
        if let Some(config) = packet
            .get_mut("prep_note_list")
            .and_then(|list| list.get_mut("menuConfig"))
            .and_then(Value::as_object_mut)
        {
            let langs: Vec<_> = config
                .get("langList")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|lang| json!([lang["key"], lang["text"]]))
                .collect();
            config.insert("langKeys".into(), json!(langs));
            config.insert(
                "curLangKey".into(),
                json!(
                    Reader::new(payload)
                        .message(5)
                        .and_then(|list| list.message(3))
                        .and_then(|config| config.text(4))
                ),
            );
        }
        packet
    }
}

pub fn transcribe_start(magic: i32, note_index: i32) -> Result<Vec<u8>> {
    let body = services::encode_any("TranscribeControl", json!({"1": 1, "2": note_index}))?;
    build_package(1, magic, &[(3, &body)])
}

pub fn transcribe_result(
    magic: i32,
    text: &str,
    end: bool,
    error: i32,
    speaker: &str,
) -> Result<Vec<u8>> {
    let mut body = Writer::default();
    body.put(1, Scalar::Text(text), true)?
        .put(2, Scalar::Int(error.into()), false)?
        .put(3, Scalar::Bool(end), true)?
        .put(4, Scalar::Text(speaker), false)?;
    build_package(2, magic, &[(4, &body.finish())])
}

pub fn navigation_favorite_list(
    magic: i32,
    locations: &[(&str, i32)],
    error: i32,
) -> Result<Vec<u8>> {
    let mut body = Writer::default();
    body.put(1, Scalar::Int(locations.len() as i64), true)?;
    for &(name, _) in locations {
        body.put(2, Scalar::Text(name), true)?;
    }
    for &(_, icon) in locations {
        body.put(3, Scalar::Int(icon.into()), true)?;
    }
    body.put(4, Scalar::Int(error.into()), false)?;
    build_package(2, magic, &[(4, &body.finish())])
}

pub fn navigation_basic_info(magic: i32, info: &Value, index: i32) -> Result<Vec<u8>> {
    let mut body = Writer::default();
    body.put(
        1,
        Scalar::Int(info["directionSignIndex"].as_i64().unwrap_or_default()),
        true,
    )?;
    for (tag, key) in [
        (2, "distance"),
        (3, "roadName"),
        (4, "spendTime"),
        (5, "remainDistance"),
        (6, "etaTime"),
        (7, "speed"),
    ] {
        body.put(
            tag,
            Scalar::Text(info[key].as_str().unwrap_or_default()),
            false,
        )?;
    }
    body.put(
        8,
        Scalar::Int(info["method"].as_i64().unwrap_or_default()),
        true,
    )?
    .put(10, Scalar::Int(index.into()), true)?;
    build_package(7, magic, &[(5, &body.finish())])
}

pub fn onboarding_config(magic: i64, process_id: i64, sub_process_id: Option<i64>) -> Vec<u8> {
    services::onboarding_config(magic, process_id, sub_process_id, 1)
}

pub fn parse_onboarding(payload: &[u8]) -> Value {
    let reader = Reader::new(payload);
    let config = reader.message(3);
    let event = reader.message(5);
    json!({
        "command_id": reader.int(1).unwrap_or_default(),
        "magic": reader.int(2).unwrap_or_default(),
        "process_id": config.as_ref().and_then(|body| body.int(1)),
        "sub_process_id": config.as_ref().and_then(|body| body.message(3)).and_then(|body| body.int(1)),
        "error_code": config.as_ref().and_then(|body| body.int(2))
            .or_else(|| event.as_ref().and_then(|body| body.int(3))),
        "event": event.as_ref().and_then(|body| body.int(1)),
        "event_param": event.as_ref().and_then(|body| body.int(2)),
    })
}

pub fn menu_send_info(magic: i64, items: &Value) -> Vec<u8> {
    services::menu_send_info(magic, items, 0)
}

pub mod dashboard {
    use super::{Result, Scalar, Value, Writer, build_package, json, services};

    pub fn weather(magic: i64, weather: &Value) -> Vec<u8> {
        services::dashboard_weather(magic, Some(weather), 4, 1)
    }

    pub fn news_widget(magic: i32, items: &Value) -> Result<Vec<u8>> {
        widget(
            magic,
            items,
            3,
            1,
            "News",
            "newsId",
            ["source", "content"],
            "reportTime",
        )
    }

    pub fn schedules(magic: i32, items: &Value) -> Result<Vec<u8>> {
        widget(
            magic,
            items,
            2,
            3,
            "Schedule",
            "scheduleId",
            ["location", "time"],
            "endTimestamp",
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn widget(
        magic: i32,
        items: &Value,
        package_id: i32,
        widget_tag: u32,
        item_message: &str,
        id_key: &str,
        optional_text_keys: [&str; 2],
        time_key: &str,
    ) -> Result<Vec<u8>> {
        let items = items.as_array().map_or(&[][..], Vec::as_slice);
        let mut list = Writer::default();
        let count = Scalar::Int(items.len() as i64);
        list.put(1, count.clone(), true)?.put(2, count, true)?;
        for item in items {
            let optional_text = |key: &str| item[key].as_str().filter(|text| !text.is_empty());
            let mut fields = json!({
                id_key: item[id_key].as_i64().unwrap_or_default(),
                "title": item["title"].as_str().unwrap_or_default(),
                time_key: item[time_key].as_i64().filter(|&value| value != 0),
            });
            for key in optional_text_keys {
                fields[key] = json!(optional_text(key));
            }
            let encoded = services::encode_any(item_message, fields)?;
            list.put(3, Scalar::Bytes(&encoded), true)?;
        }
        let mut widget = Writer::default();
        widget.put(widget_tag, Scalar::Bytes(&list.finish()), true)?;
        let content = services::encode_any("DashboardContent", json!({"2": widget.finish()}))?;
        let body = services::encode_any(
            "DashboardReceiveFromApp",
            json!({"1":package_id, "3":content}),
        )?;
        build_package(4, magic, &[(4, &body)])
    }

    pub fn app_request(magic: i32, request_news_info: bool) -> Result<Vec<u8>> {
        let mut request = Writer::default();
        request.put(1, Scalar::Bool(request_news_info), false)?;
        let body = services::encode_any(
            "DashboardReceiveFromApp",
            json!({"1": 0, "4":request.finish()}),
        )?;
        build_package(4, magic, &[(4, &body)])
    }
}

pub fn terminal_open(magic: i64, agents: &Value, sessions: &Value) -> Vec<u8> {
    services::terminal_open(magic, agents, Some(sessions), 1)
}

pub fn terminal_query(
    magic: i64,
    query_id: i64,
    question: &str,
    options: &[(i64, &str)],
    session_id: i64,
) -> Vec<u8> {
    let options: Vec<_> = options
        .iter()
        .map(|&(id, text)| json!({"id": id, "text": text}))
        .collect();
    services::terminal_query(magic, query_id, question, &json!(options), session_id, 6)
}

pub fn parse_terminal(payload: &[u8]) -> Value {
    let mut packet = services::parse_terminal(payload);
    let reader = Reader::new(payload);
    packet["operation_result"] = json!(
        reader
            .message(11)
            .or_else(|| reader.message(13))
            .and_then(|body| body.int(1))
    );
    packet["query_options"] = json!(reader.message(8).map(|query| {
        query
            .messages(3)
            .iter()
            .map(|option| {
                json!([
                    option.int(1).unwrap_or_default(),
                    option.text(2).unwrap_or_default()
                ])
            })
            .collect::<Vec<_>>()
    }));
    packet
}

pub fn dashboard_ext_widget_ctx_response(
    magic: i64,
    sub_cmd: i64,
    widget_position: i64,
    user_ext_index: i64,
    map_session: i64,
    map_fragment: i64,
) -> Vec<u8> {
    services::dashboard_ext_widget_ctx_response(
        magic,
        sub_cmd,
        0,
        widget_position,
        user_ext_index,
        map_session,
        map_fragment,
    )
}
