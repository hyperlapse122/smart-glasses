//! R1 fields which originally lived in the phone-side protocol library.
use super::frame::{self, Cmd, LegacyFrame, Module, R1Frame, SubCmd};
use crate::{
    errors::{EmulatorError, Result},
    mobile::decode_mobile_utf8,
};

/// Commands built by the phone-side R1 health protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthCommand<'a> {
    HeartRateTestOpen { set_method: bool },
    HeartRateTestClose { set_method: bool },
    Spo2TestOpen { set_method: bool },
    TemperatureDaily(&'a [u8]),
    HrvTestOpen { set_method: bool },
    ActivityDaily(&'a [u8]),
    ActivityAllDay(&'a [u8]),
    SleepDaily(&'a [u8]),
    ForceAwakeSleep { set_method: bool },
    SportRunStart(&'a [u8]),
    SportRunStop(&'a [u8]),
    VivoTestOpen { set_method: bool },
}

impl HealthCommand<'_> {
    /// Encodes the app frame, with a GET method for payload-bearing commands.
    pub fn encode_app(self, serial: u16) -> Result<Vec<u8>> {
        let (module, cmd, sub, payload, set_method): (_, _, _, &[u8], _) = match self {
            Self::HeartRateTestOpen { set_method } => (
                Module::Health,
                Cmd::HeartRate,
                SubCmd::HeartRateTestOpen,
                &[],
                set_method,
            ),
            Self::HeartRateTestClose { set_method } => (
                Module::Health,
                Cmd::HeartRate,
                SubCmd::HeartRateTestClose,
                &[],
                set_method,
            ),
            Self::Spo2TestOpen { set_method } => (
                Module::Health,
                Cmd::Spo2,
                SubCmd::Spo2TestOpen,
                &[],
                set_method,
            ),
            Self::TemperatureDaily(payload) => (
                Module::Health,
                Cmd::Temperature,
                SubCmd::Daily,
                payload,
                false,
            ),
            Self::HrvTestOpen { set_method } => (
                Module::Health,
                Cmd::Hrv,
                SubCmd::HrvTestOpen,
                &[],
                set_method,
            ),
            Self::ActivityDaily(payload) => {
                (Module::Health, Cmd::Activity, SubCmd::Daily, payload, false)
            }
            Self::ActivityAllDay(payload) => (
                Module::Health,
                Cmd::Activity,
                SubCmd::AllDayActivity,
                payload,
                false,
            ),
            Self::SleepDaily(payload) => {
                (Module::Health, Cmd::Sleep, SubCmd::Daily, payload, false)
            }
            Self::ForceAwakeSleep { set_method } => (
                Module::Health,
                Cmd::Sleep,
                SubCmd::ForceAwake,
                &[],
                set_method,
            ),
            Self::SportRunStart(payload) => (
                Module::Sport,
                Cmd::SportRunCtrl,
                SubCmd::SportRunStart,
                payload,
                false,
            ),
            Self::SportRunStop(payload) => (
                Module::Sport,
                Cmd::SportRunCtrl,
                SubCmd::SportRunStop,
                payload,
                false,
            ),
            Self::VivoTestOpen { set_method } => (
                Module::Health,
                Cmd::Vivo,
                SubCmd::VivoTestOpen,
                &[],
                set_method,
            ),
        };
        let status = if set_method {
            frame::STATUS_SET
        } else {
            frame::STATUS_GET
        };
        frame::encode_command(
            module as i64,
            cmd as i64,
            sub as i64,
            payload,
            serial,
            status,
            "app",
        )
    }
}

pub const fn day_selector_payload(day_index: u32) -> [u8; 4] {
    day_index.to_le_bytes()
}

/// Convert complete application frames at the firmware transport boundary.
/// A legacy envelope uses the same marker bytes but no declared v2 length.
pub fn firmware_variant(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 17
        || data[0] != 0
        || data[5] != 0x64
        || data[7] != 0x64
        || usize::from(u16::from_le_bytes([data[13], data[14]])) != data.len() - 5
    {
        return Ok(data.to_vec());
    }
    frame::encode_frame(&data[5..], "firmware")
}

pub fn mac_bytes(address: &str) -> Option<[u8; 6]> {
    let compact = address.replace(['-', ':'], "");
    if compact.len() != 12 || !compact.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    crate::util::hex_to_bytes(&compact).ok()?.try_into().ok()
}
pub fn mac_reversed(address: &str) -> Option<[u8; 6]> {
    let mut mac = mac_bytes(address)?;
    mac.reverse();
    Some(mac)
}
pub fn link_to_glasses(right: &str, left: &str, serial: u16) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(12);
    for address in [right, left] {
        let bytes =
            mac_reversed(address).ok_or_else(|| EmulatorError::protocol("invalid lens address"))?;
        payload.extend(bytes);
    }
    frame::encode_v2(1, 0, 10, &payload, serial, 0, "app")
}
pub fn delete_info(serial: u16, kind: u8) -> Result<Vec<u8>> {
    if !matches!(kind, 1 | 2) {
        return Err(EmulatorError::protocol(
            "deleteRingInfo type must be 1 or 2",
        ));
    }
    frame::encode_v2(1, 0, 132, &[kind], serial, 2, "app")
}

pub fn health_settings(unix: u32, enabled: bool) -> [u8; 24] {
    let mut data = [0; 24];
    data[..4].copy_from_slice(&unix.to_le_bytes());
    data[4] = u8::from(enabled);
    data
}
pub fn system_settings(unix: u32, kind: u8, status: u8, address: [u8; 6]) -> [u8; 24] {
    let mut data = [0; 24];
    data[..4].copy_from_slice(&unix.to_le_bytes());
    data[4] = kind;
    data[5] = status;
    data[6..12].copy_from_slice(&address);
    data
}
pub fn describe_settings(hex: &str, system: bool) -> String {
    let Some(data) = crate::mobile::decode_hex(hex) else {
        return hex.into();
    };
    if data.len() < if system { 6 } else { 5 } {
        return format!("raw={}", hex.chars().take(26).collect::<String>());
    }
    let timestamp = u32::from_le_bytes(data[..4].try_into().unwrap());
    let values = if system {
        format!("sw_type={} sw_status={}", data[4], data[5])
    } else {
        format!("health_enable={}", data[4])
    };
    format!("settings_time={timestamp} {values} size={}B", data.len())
}

/// Opaque bytes supplied by the caller. The wire string prefix counts UTF-16 units.
pub enum ProvisionedValue<'a> {
    Text(&'a str),
    Raw(&'a [u8]),
}
impl ProvisionedValue<'_> {
    pub fn encode(&self, serial: u16) -> Result<Vec<u8>> {
        let (count, bytes) = match self {
            Self::Text(s) => (s.encode_utf16().count(), s.as_bytes()),
            Self::Raw(b) => (b.len(), *b),
        };
        let count = u8::try_from(count)
            .map_err(|_| EmulatorError::protocol("field exceeds single-byte length"))?;
        let mut body = vec![count];
        body.extend(bytes);
        frame::encode_v2(1, 0, 12, &body, serial, 2, "app")
    }
    pub fn matches_provisioning_size(&self) -> bool {
        match self {
            Self::Text(s) => s.len() == 64 && s.is_ascii(),
            Self::Raw(bytes) => bytes.len() == 64,
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct ProvisioningStatus {
    pub status: u8,
    pub prefix_byte: u8,
    pub uuid: String,
}
pub fn provisioning_status(frame: &R1Frame) -> Option<ProvisioningStatus> {
    if frame.cmd != 0 || frame.sub != 11 || frame.module != 1 {
        return None;
    }
    let data = &frame.payload;
    let status = *data.first()?;
    let uuid = decode_mobile_utf8(data.get(2..).unwrap_or_default())
        .trim_end_matches('\0')
        .to_owned();
    Some(ProvisioningStatus {
        status,
        uuid,
        prefix_byte: data.get(1).copied().unwrap_or(0),
    })
}
pub struct LegacyHealthPush<'a> {
    pub kind: &'static str,
    pub flag: u8,
    pub window_start: u32,
    pub sample: u32,
    pub tail: &'a [u8],
}
impl<'a> LegacyHealthPush<'a> {
    pub fn parse(frame: &'a LegacyFrame) -> Option<Self> {
        let p = &frame.payload;
        if frame.cmd != 1 || p.len() < 13 {
            return None;
        }
        let kind = match frame.sub {
            0x24 => "heartRate",
            0x20 => "activity",
            0x28 => "multi",
            _ => "other",
        };
        Some(Self {
            kind,
            flag: p[2],
            window_start: u32::from_le_bytes(p[5..9].try_into().ok()?),
            sample: u32::from_le_bytes(p[9..13].try_into().ok()?),
            tail: &p[13..],
        })
    }
    /// Original display heuristic, never a validated medical measurement.
    pub fn estimated_bpm(&self) -> Option<u8> {
        self.tail
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|group| group[1..].iter().copied())
            .filter(|v| (30..=220).contains(v))
            .max()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemInfo {
    pub hardware: Option<String>,
    pub software: Option<String>,
    pub serial: Option<String>,
    pub raw: String,
}

fn serial(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_uppercase() && !c.is_ascii_digit())
        .find(|part| part.len() >= 15)
        .map(str::to_owned)
}

/// NUL padding is irrelevant to text detection, but remains in the diagnostic hex.
pub fn system_info(payload: &[u8]) -> SystemInfo {
    let raw = crate::mobile::encode_hex(payload, "");
    let end = payload.iter().rposition(|v| *v != 0).map_or(0, |i| i + 1);
    let text = decode_mobile_utf8(&payload[..end]);
    let mut fields = text
        .split(|c: char| !matches!(c, ' '..='~'))
        .filter(|s| s.len() >= 4)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut version = || fields.next().filter(|s| s.len() <= 32).map(str::to_owned);
    SystemInfo {
        hardware: version(),
        software: version(),
        serial: serial(&text),
        raw,
    }
}

pub fn legacy_system_info(frame: &LegacyFrame) -> Option<SystemInfo> {
    let payload = &frame.payload;
    if frame.v2 {
        return None;
    }
    let mut info = SystemInfo {
        raw: crate::mobile::encode_hex(payload, ""),
        ..SystemInfo::default()
    };
    match (frame.cmd, frame.sub) {
        (2, 0x2c) if payload.len() >= 34 => {
            let field = |data: &[u8]| {
                decode_mobile_utf8(data)
                    .chars()
                    .filter(|c| *c >= ' ')
                    .collect()
            };
            info.hardware = Some(field(&payload[2..18]));
            info.software = Some(field(&payload[18..34]));
        }
        (0x11, 0x85) => info.serial = Some(serial(&decode_mobile_utf8(payload))?),
        _ => return None,
    }
    Some(info)
}

pub fn activity_tail(tail: &[u8]) -> Vec<u16> {
    tail.as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect()
}
