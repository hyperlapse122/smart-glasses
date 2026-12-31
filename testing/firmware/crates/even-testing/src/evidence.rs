//! Validate writes independently from the mobile session's ready flags.
use super::{TestError, invalid};
use even_emulator_core::{
    g2::frame::G2Reassembler,
    proto::{decode_message, schema},
    r1::frame::decode_frame_struct,
    util::hex_to_bytes,
};
use serde_json::{Value, json};
use std::collections::HashSet;

fn fields(bytes: &[u8]) -> Result<Value, TestError> {
    Ok(decode_message(bytes, None, schema(), false)?)
}
fn child(value: &Value, tag: &str) -> Result<Value, TestError> {
    let text = value[tag]
        .as_str()
        .ok_or_else(|| invalid(format!("missing protobuf field {tag}")))?;
    fields(&hex_to_bytes(text)?)
}
fn int(value: &Value, tag: &str) -> Result<u64, TestError> {
    value[tag]
        .as_u64()
        .ok_or_else(|| invalid(format!("missing integer {tag}")))
}

pub fn verify_report(
    status: &Value,
    snapshot: &Value,
    events: &[Value],
    expected_epoch: u64,
    settings: bool,
) -> Result<Value, TestError> {
    if status["backend"] != "renode" || status["executes_firmware"] != true {
        return Err(invalid("requires the Renode firmware backend"));
    }
    if snapshot["g2"]["auth"] != true {
        return Err(invalid(
            "G2 authentication is absent from the firmware snapshot",
        ));
    }
    let mut report = verify(events, expected_epoch, settings)?;
    report["backend"] = json!("renode");
    report["executesFirmware"] = json!(true);
    Ok(report)
}

/// Verifies a complete pair/clock exchange. With settings enabled the phone must
/// also set brightness 80, enable silent mode and turn wear detection off.
pub fn verify(events: &[Value], expected_epoch: u64, settings: bool) -> Result<Value, TestError> {
    let mut inbound = G2Reassembler::default();
    let mut outbound = G2Reassembler::default();
    let mut writes = HashSet::new();
    let mut replies = HashSet::new();
    let mut ring = HashSet::new();
    let mut ack = HashSet::new();
    let mut changes = HashSet::new();
    let mut echoes = HashSet::new();
    let mut authorized = false;
    let mut lens_writes = [0u32; 3];
    let mut ring_writes = [0u32; 2];
    let mut setting_writes = [0u32; 3];
    let mut lens_clock = None;
    let mut ring_clock = None;
    for event in events {
        let sending = match event["kind"].as_str() {
            Some("wire_in") => true,
            Some("wire_out") => false,
            _ => continue,
        };
        let data = &event["data"];
        let peer = data["peer"].as_str().unwrap_or_default();
        let characteristic = data["characteristic"].as_str().unwrap_or_default();
        if !matches!(
            (peer, characteristic, sending),
            ("g2_r", "5401", true)
                | ("g2_r", "5402", false)
                | ("r1", "BAE80012", true)
                | ("r1", "BAE80013", false)
        ) {
            continue;
        }
        let raw = hex_to_bytes(
            data["hex"]
                .as_str()
                .ok_or_else(|| invalid("missing wire frame"))?,
        )?;
        if data["length"] != raw.len() {
            return Err(invalid("inconsistent wire length"));
        }
        if peer == "r1" {
            let frame = decode_frame_struct(&raw, None, true, true)?;
            if frame.module != 1 || frame.cmd != 0 || !matches!(frame.sub, 5 | 8) {
                continue;
            }
            let id = (frame.sub, frame.serial);
            if sending {
                match (frame.sub, frame.payload.as_slice()) {
                    (8, [1, ..]) => {}
                    (5, [a, b, c, d, e, f, ..]) => {
                        ring_clock = Some((
                            u32::from_le_bytes([*c, *d, *e, *f]) as u64,
                            i16::from_le_bytes([*a, *b]) as i64,
                        ))
                    }
                    _ => return Err(invalid("invalid R1 authentication or clock request")),
                }
                ring_writes[usize::from(frame.sub == 5)] += 1;
                ring.insert(id);
            } else if ring.contains(&id) && frame.ack() && frame.ok() {
                ack.insert(frame.sub);
            }
            continue;
        }
        let assembler = if sending { &mut inbound } else { &mut outbound };
        let message = assembler.feed(&raw, event["time_ms"].as_i64());
        if assembler.dropped_bad_frames + assembler.dropped_bad_crc > 0 {
            return Err(invalid("invalid G2 frame"));
        }
        let Some(m) = message else { continue };
        if !m.crc_ok || m.result_code != 0 {
            return Err(invalid("G2 frame rejected"));
        }
        if !matches!(m.sid, 9 | 128) {
            continue;
        }
        let top = fields(&m.payload)?;
        let Some(command) = top["1"].as_u64() else {
            continue;
        };
        let magic = int(&top, "2")?;
        if m.sid == 9 {
            if command != 1 || !settings {
                continue;
            }
            let body = child(&top, "3")?;
            for (key, field, want) in [("1", "2", 80), ("5", "1", 0), ("6", "1", 1)] {
                if body.get(key).is_none() {
                    continue;
                }
                let actual = child(&body, key)?[field].as_u64().unwrap_or(0);
                let id = (magic, key);
                if actual == want {
                    if sending {
                        setting_writes[match key {
                            "1" => 0,
                            "6" => 1,
                            _ => 2,
                        }] += 1;
                        changes.insert(id);
                    } else if changes.contains(&id) {
                        echoes.insert(key);
                    }
                }
            }
        } else if matches!(command, 4 | 5 | 128) {
            let id = (command, magic);
            if sending {
                match command {
                    4 => {
                        let auth = child(&top, "3")?;
                        if int(&auth, "1")? != 1 || int(&auth, "2")? != 4 {
                            return Err(invalid("invalid G2 authentication request"));
                        }
                    }
                    5 => {
                        if int(&child(&top, "4")?, "1")? != 1 {
                            return Err(invalid("wrong command lens"));
                        }
                    }
                    _ => {
                        let body = child(&top, "128")?;
                        lens_clock =
                            Some((int(&body, "1")?, body["2"].as_u64().unwrap_or(0) as i64));
                    }
                }
                lens_writes[match command {
                    4 => 0,
                    5 => 1,
                    _ => 2,
                }] += 1;
                writes.insert(id);
            } else {
                if command == 4 && child(&top, "3")?["1"] == 1 {
                    authorized = true;
                }
                if writes.contains(&id) {
                    replies.insert(command);
                }
            }
        }
    }
    if !authorized || replies.len() != 3 || ack.len() != 2 {
        return Err(invalid(format!(
            "incomplete exchange: auth={authorized}, G2={replies:?}, R1={ack:?}"
        )));
    }
    let (lens, quarters) = lens_clock.ok_or_else(|| invalid("missing G2 time"))?;
    let (ring, hours) = ring_clock.ok_or_else(|| invalid("missing R1 time"))?;
    if lens.abs_diff(expected_epoch) > 60
        || ring.abs_diff(expected_epoch) > 60
        || quarters / 4 != hours
    {
        return Err(invalid("clock mismatch"));
    }
    if settings && echoes.len() != 3 {
        return Err(invalid(format!("missing applied setting: {echoes:?}")));
    }
    Ok(json!({
        "g2Replies":replies.len(),"r1Replies":ack.len(),"settingEchoes":echoes.len(),
        "g2SettingReplies":echoes.len(),
        "g2AuthWrites":lens_writes[0],"g2PipeRoleWrites":lens_writes[1],"g2TimeSyncWrites":lens_writes[2],
        "g2BrightnessWrites":setting_writes[0],"g2SilentModeWrites":setting_writes[1],"g2WearDetectionWrites":setting_writes[2],
        "r1PairAuthWrites":ring_writes[0],"r1TimeSyncWrites":ring_writes[1],
        "g2TimeSync":{"timestamp":lens,"timezone":quarters},
        "r1TimeSync":{"timezoneHours":hours,"unixSec":ring}
    }))
}
