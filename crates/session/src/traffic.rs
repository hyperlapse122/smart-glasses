//! Public diagnostic summaries contain header fields and sizes only. They
//! never authorize state transitions or stand in for a firmware response.
use crate::{DeviceRole, G2_RENDER_NOTIFY, g2, r1};

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn summarize_gatt_traffic(
    role: DeviceRole,
    outgoing: bool,
    characteristic: String,
    data: Vec<u8>,
) -> String {
    let size = data.len();
    match role {
        DeviceRole::G2Right => lens(outgoing, &data),
        DeviceRole::G2Left if characteristic.eq_ignore_ascii_case(G2_RENDER_NOTIFY) => {
            match data.as_slice() {
                [marker @ (0xcc | 0xcd), seq, ..] => {
                    format!("mic marker={marker:#x} seq={seq} len={size}")
                }
                _ => format!("raw mic {size}B"),
            }
        }
        DeviceRole::G2Left if outgoing => format!("bridge raw {size}B"),
        DeviceRole::G2Left => format!("L lens notification {size}B"),
        DeviceRole::R1 => ring(outgoing, &data),
    }
}

fn lens(outgoing: bool, data: &[u8]) -> String {
    let Some(frame) = g2::parse_frame_opt(data) else {
        return if outgoing {
            format!("raw {}B", data.len())
        } else {
            format!("Frame parse failed ({}B)", data.len())
        };
    };
    let head = format!(
        "svc={:#04x} sync={} pkt={}/{}",
        frame.sid, frame.sync_id, frame.serial, frame.total
    );
    let size = frame.payload.len();
    if outgoing {
        format!("{head} len={size} syncBoth={}", frame.sync_both)
    } else {
        let crc = frame
            .crc
            .map(|value| format!(" crc={value:#x}"))
            .unwrap_or_default();
        format!("{head} flags={:#x} len={size}{crc}", u8::from(frame.notify))
    }
}

fn ring(outgoing: bool, data: &[u8]) -> String {
    if let Ok(frame) = r1::decode_observed(data) {
        let gap = if outgoing { " " } else { "" };
        let checks = if outgoing { "" } else { " crc32=ok crc16=ok" };
        return format!(
            "ring v2 serial={} module={} cmd={} sub={}{gap}({:#04x}) status={:#x}{checks} payload={}B",
            frame.serial,
            frame.module,
            frame.cmd,
            frame.sub,
            frame.sub,
            frame.status,
            frame.payload.len()
        );
    }
    if let Ok(frame) = r1::decode_legacy(data) {
        let command = format!("cmd={:#04x} sub={:#04x}", frame.cmd, frame.sub);
        let fields = if outgoing {
            format!("{command} flags={:#x}", frame.flags)
        } else {
            format!("flags={:#x} {command}", frame.flags)
        };
        return format!(
            "ring seq={} {fields} payload={}B",
            frame.seq,
            frame.payload.len()
        );
    }
    if outgoing {
        format!("ring {}B", data.len())
    } else {
        format!("Unknown ring packet {}B", data.len())
    }
}

/// Console input uses complete bytes and allows only four ASCII separators.
/// In particular, general-purpose hex importers accept extra punctuation.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_console_hex(input: String) -> Result<Vec<u8>, crate::SdkError> {
    let digits: String = input
        .chars()
        .filter(|c| !matches!(c, ' ' | '\n' | '\r' | '\t'))
        .collect();
    let invalid = |message: &str| crate::SdkError::InvalidInput {
        detail: message.into(),
    };
    if digits.is_empty() {
        return Err(invalid("Enter hexadecimal bytes."));
    }
    if !digits.encode_utf16().count().is_multiple_of(2) {
        return Err(invalid("Enter an even number of hexadecimal digits."));
    }
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid("Use only hexadecimal digits 0–9 and A–F."));
    }
    even_protocol::util::hex_to_bytes(&digits).map_err(|_| invalid("Invalid hexadecimal bytes."))
}

/// Display a previously authorized log payload on a single line. A redaction
/// marker remains opaque and incomplete trailing bytes are not interpreted.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn log_payload_as_utf8(hex: Option<String>) -> Option<String> {
    use std::fmt::Write;
    let text = hex?;
    if text == "[redacted]" {
        return Some(text);
    }
    let value = text.strip_suffix("...").unwrap_or(&text);
    let mut digits = value.to_owned();
    if !digits.len().is_multiple_of(2) && digits.is_ascii() {
        digits.pop();
    }
    let Some(bytes) = even_protocol::mobile::decode_hex(&digits) else {
        return Some("[invalid hex]".into());
    };
    let mut output = String::new();
    for scalar in even_protocol::mobile::decode_mobile_utf8(&bytes).chars() {
        match scalar {
            '\r' => output.push_str("\\r"),
            '\n' => output.push_str("\\n"),
            '\t' => output.push_str("\\t"),
            '\x00'..='\x1f' | '\x7f' => {
                write!(&mut output, "\\x{:02x}", u32::from(scalar)).unwrap()
            }
            _ => output.push(scalar),
        }
    }
    if value.len() != text.len() {
        output.push_str("...");
    }
    Some(output)
}

/// Guard diagnostic exports, never the actual transport. A fragment may not
/// contain the command field, so do not expose any part of split DevCfg or
/// text-bearing app traffic.
/// Unrecognized input cannot be classified safely.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn should_redact_gatt_payload(role: DeviceRole, data: Vec<u8>) -> bool {
    if role == DeviceRole::R1 {
        return match r1::decode_observed(&data) {
            Ok(frame) => frame.cmd == 0 && matches!(frame.sub, 7 | 8),
            Err(_) => r1::decode_legacy(&data)
                .map_or(true, |frame| frame.cmd == 0 && matches!(frame.sub, 7 | 8)),
        };
    }
    let Some(frame) = g2::parse_frame_opt(&data) else {
        return true;
    };
    // Teleprompt, Conversate, Quicklist, Note, Terminal, and EvenHub.
    if matches!(frame.sid, 0x06 | 0x0b | 0x0c | 0x12 | 0x30 | 0xe0) {
        return true;
    }
    if frame.sid != 0x80 {
        return false;
    }
    if frame.total != 1 {
        return true;
    }
    let Some(msg) = g2::G2Reassembler::default()
        .feed(&data, None)
        .filter(|m| m.crc_ok)
    else {
        return true;
    };
    let Ok(fields) = crate::parse_fields(&msg.payload) else {
        return true;
    };
    crate::get_varint(&fields, 1).is_none()
        || fields
            .iter()
            .any(|f| matches!(f, crate::Field::Varint(1, 4)))
}
