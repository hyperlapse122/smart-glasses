//! Byte, time and text conventions used at the boundary with the phone.
use crate::errors::{EmulatorError, Result};
use std::fmt::Write;

pub fn input_slice(input: &[u8], start: isize, size: usize) -> Option<&[u8]> {
    let start = usize::try_from(start).ok()?;
    input.get(start..start.checked_add(size)?)
}

/// The CLI uses compact lowercase hex. Phone diagnostics historically use uppercase.
pub fn encode_hex(input: &[u8], separator: &str) -> String {
    let mut text = String::new();
    for (i, byte) in input.iter().enumerate() {
        if i != 0 {
            text.push_str(separator);
        }
        write!(text, "{byte:02X}").expect("writing to a String");
    }
    text
}
pub fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !matches!(c, ':' | ',')).collect();
    crate::util::hex_to_bytes(&compact).ok()
}

pub fn encode_utf16_units(input: &[u16]) -> Vec<u8> {
    char::decode_utf16(input.iter().copied())
        .map(|scalar| scalar.unwrap_or('?'))
        .collect::<String>()
        .into_bytes()
}

/// The mobile decoder replaces a surrogate encoded as UTF-8 as one malformed
/// subsequence. A standard lossy Rust decode produces three replacements.
pub fn decode_mobile_utf8(mut data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len());
    while let Err(e) = std::str::from_utf8(data) {
        let (prefix, tail) = data.split_at(e.valid_up_to());
        text.push_str(std::str::from_utf8(prefix).expect("validated prefix"));
        text.push(char::REPLACEMENT_CHARACTER);
        let bad = match tail {
            [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..] => 3,
            [0xed, 0xa0..=0xbf, ..] => 2,
            _ => e.error_len().unwrap_or(tail.len()),
        };
        data = &tail[bad..];
    }
    text.push_str(std::str::from_utf8(data).expect("valid tail"));
    text
}

pub const PCM_FRAME_BYTES: usize = 320;
pub const MIC_FRAMES: usize = 5;
pub const PCM_PACKET_BYTES: usize = MIC_FRAMES * PCM_FRAME_BYTES;
pub const LC3_FRAME_BYTES: usize = 40;

pub struct MicPacket<'a> {
    pub stream: &'a [u8],
    pub trailing: &'a [u8],
    pub raw: &'a [u8],
}
impl<'a> MicPacket<'a> {
    pub fn parse(raw: &'a [u8]) -> Option<Self> {
        let (stream, trailing) = raw.split_at_checked(LC3_FRAME_BYTES * MIC_FRAMES)?;
        Some(Self {
            stream,
            trailing,
            raw,
        })
    }
    pub fn official_length(&self) -> bool {
        matches!(self.raw.len(), 204 | 205)
    }
    pub fn frames(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.stream
            .as_chunks::<LC3_FRAME_BYTES>()
            .0
            .iter()
            .map(|value| value.as_slice())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct CivilDate {
    pub day: String,
    pub clock: String,
    pub month_day_time: String,
    pub weekday: String,
}
/// Format at an explicitly supplied offset, independent of the build machine.
pub fn civil_date(epoch_ms: i64, offset_minutes: i32) -> Result<CivilDate> {
    let local = epoch_ms.div_euclid(1000) + i64::from(offset_minutes) * 60;
    let at = time::OffsetDateTime::from_unix_timestamp(local)
        .map_err(|_| EmulatorError::protocol("date outside supported range"))?;
    let month = at.month() as usize;
    let name = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][month - 1];
    let weekday = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        [at.weekday().number_days_from_monday() as usize];
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    let md = format!("{month:02}-{:02}", at.day());
    Ok(CivilDate {
        day: format!("{:04}-{md}", at.year()),
        month_day_time: format!("{md} {clock}"),
        clock,
        weekday: format!("{name} {}, {weekday}", at.day()),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct DeviceTime {
    pub unix_sec: u32,
    pub timezone_hours: i16,
}
impl DeviceTime {
    pub fn r1_payload(&self) -> [u8; 12] {
        let mut body = [0; 12];
        body[..2].copy_from_slice(&self.timezone_hours.to_le_bytes());
        body[2..6].copy_from_slice(&self.unix_sec.to_le_bytes());
        body
    }
}
/// Query the offset at the same instant, including when crossing DST boundaries.
/// R1 uses whole hours, truncated toward zero. G2 uses quarter hours.
pub fn system_time(
    epoch_ms: Option<i64>,
    offset_at: impl FnOnce(i64) -> Option<i32>,
) -> Result<DeviceTime> {
    let instant =
        epoch_ms.ok_or_else(|| EmulatorError::protocol("DateProvider did not supply a date"))?;
    let unix_sec = u32::try_from(instant / 1000)
        .map_err(|_| EmulatorError::protocol("DateProvider timestamp outside device range"))?;
    let offset = offset_at(instant)
        .filter(|v| (-1440..=1440).contains(v))
        .ok_or_else(|| EmulatorError::protocol("TimeZoneProvider did not supply a valid offset"))?;
    Ok(DeviceTime {
        unix_sec,
        timezone_hours: (offset / 60) as i16,
    })
}
