//! Settings readback and console operations on the shared companion session.
mod local_tools;
mod ticket;

use std::sync::Arc;
use ticket::PendingSetting;
pub use ticket::SettingTicket;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SettingOption {
    pub code: u64,
    pub label: String,
}

/// Choices from the original native settings editor. Unknown firmware codes
/// remain valid readback values even when they are not listed here.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn setting_options(name: String) -> Vec<SettingOption> {
    let options: &[(u64, &str)] = match name.as_str() {
        "language" => &[
            (0, "English"),
            (1, "Deutsch"),
            (2, "Français"),
            (3, "Español"),
            (4, "Italiano"),
            (5, "日本語"),
            (6, "简体中文"),
            (7, "繁體中文"),
            (8, "한국어"),
        ],
        "dashboard" => &[
            (3, "3 seconds"),
            (5, "5 seconds"),
            (10, "10 seconds"),
            (15, "15 seconds"),
            (0xff55, "Never"),
        ],
        "unit" => &[(0, "Metric"), (1, "Imperial")],
        "distance" => &[(0, "Kilometers"), (1, "Miles")],
        "time" => &[(0, "24-hour"), (1, "12-hour")],
        "date" => &[(0, "YYYY/MM/DD"), (1, "MM/DD/YYYY"), (2, "DD/MM/YYYY")],
        "temperature" => &[(1, "Celsius (°C)"), (2, "Fahrenheit (°F)")],
        _ => &[],
    };
    options
        .iter()
        .map(|(code, label)| SettingOption {
            code: *code,
            label: (*label).into(),
        })
        .collect()
}

/// Parse the settings editor's strict 1–3 ASCII decimal digit input.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_language_code(text: String) -> Option<u64> {
    if !(1..=3).contains(&text.len()) || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|value| *value <= 255)
}

// The source role queue counts the running operation toward its limit.
const MAX_PENDING_SETTINGS: usize = 3;

#[derive(Debug)]
struct QueuedSetting {
    action: String,
    value: Value,
    ticket: Option<PendingSetting>,
}

impl QueuedSetting {
    fn pending(&self) -> bool {
        self.ticket.as_ref().is_none_or(PendingSetting::pending)
    }
}

pub use local_tools::{LocalToolsSnapshot, ToolsCalendarEvent, ToolsTranslation, ToolsWeather};

use crate::{
    CompanionSession, DeviceRole, EffectKind, Field, G2_WRITE, LinkPhase, Pending, R1_WRITE,
    Result, SdkError, State, build_setting_action, get_bytes, get_varint, package, parse_fields,
    put_int, required_text, required_u64,
};
use serde_json::Value;

const RIGHT: DeviceRole = DeviceRole::G2Right;
const SETTINGS: u8 = 9;
const MODULE_CONFIG: u8 = 0x20;

#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DeviceSettings {
    pub brightness: Option<u64>,
    pub auto_brightness: Option<bool>,
    pub x_coordinate: Option<u64>,
    pub y_coordinate: Option<u64>,
    pub head_up_switch: Option<bool>,
    pub head_up_angle: Option<u64>,
    pub head_up_calibration_switch: Option<bool>,
    pub head_up_calibration: Option<u64>,
    pub wear_detection: Option<bool>,
    pub silent_mode: Option<bool>,
    pub app_page: Option<u64>,
    pub left_calibration: Option<u64>,
    pub right_calibration: Option<u64>,
    pub unit_format: Option<u64>,
    pub distance_unit: Option<u64>,
    pub time_format: Option<u64>,
    pub date_format: Option<u64>,
    pub temperature_unit: Option<u64>,
    pub dominant_hand: Option<u64>,
    pub shortcut_glasses_app: Option<u64>,
    pub shortcut_ring_app: Option<u64>,
    pub shortcut_ring_display_off: Option<bool>,
    pub battery: Option<u64>,
    pub charging_status: Option<u64>,
    pub unread_messages: Option<u64>,
    pub firmware_left: Option<String>,
    pub firmware_right: Option<String>,
    pub language_index: Option<u64>,
    pub dashboard_auto_close: Option<u64>,
    pub sent_language_index: Option<u64>,
    pub sent_dashboard_auto_close: Option<u64>,
    /// Busy rejections for this link. A rejected request never replaces an in-flight write.
    pub busy_rejections: u32,
    pub pending: bool,
    pub last_ack: Option<SettingAcknowledgement>,
    pub last_refresh: Option<SettingsRefresh>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SettingAcknowledgement {
    pub label: String,
    pub ok: bool,
    pub receive_flag: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SettingsRefresh {
    pub console: bool,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConsoleRawStatus {
    pub last_tx_role: Option<DeviceRole>,
    pub last_tx_bytes: Option<u64>,
    pub pending: bool,
    pub error: Option<String>,
}

#[derive(Debug)]
enum Request {
    Setting(&'static str),
    Refresh { console: bool },
}

#[derive(Debug)]
struct ModuleWrite {
    field: u64,
    value: u64,
    effects: std::ops::RangeInclusive<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct DeviceSettingsState {
    view: DeviceSettings,
    local_tools: local_tools::LocalTools,
    request: Option<Request>,
    active: Option<PendingSetting>,
    queued: std::collections::VecDeque<QueuedSetting>,
    module_writes: Vec<ModuleWrite>,
    language_effect: u64,
    auto_close_effect: u64,
    raw: ConsoleRawStatus,
    raw_effect: Option<(u64, DeviceRole, u64)>,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Queue G2 settings writes and refreshes in submission order. A rejection,
    /// timeout or disconnect stops that batch. Check device_settings().pending
    /// and the final readback or error for firmware completion. Other actions
    /// retain perform_action's semantics and do not wait on this queue.
    pub fn enqueue_action(&self, action_id: String, payload_json: String) -> Result<()> {
        let label = setting_label(&action_id);
        if label.is_none()
            && !matches!(
                action_id.as_str(),
                "action.settings.g2-refresh-config" | "action.console.g2-refresh-config"
            )
        {
            return self.perform_action(action_id, payload_json);
        }
        let id = action_id.clone();
        self.tracked(&id, || self.queue_settings(action_id, payload_json, None))
    }

    /// Submit one G2 settings write with its own firmware acknowledgement.
    pub fn submit_setting(
        &self,
        action_id: String,
        payload_json: String,
    ) -> Result<Arc<SettingTicket>> {
        let label =
            setting_label(&action_id).ok_or_else(|| invalid("Expected a G2 setting write"))?;
        let ticket = SettingTicket::new(label);
        let id = action_id.clone();
        let owned = PendingSetting(ticket.clone());
        self.tracked(&id, || {
            self.queue_settings(action_id, payload_json, Some(owned))
        })?;
        Ok(ticket)
    }

    pub fn device_settings(&self) -> DeviceSettings {
        self.inner.lock().unwrap().device_settings.view.clone()
    }

    pub fn console_raw_status(&self) -> ConsoleRawStatus {
        self.inner.lock().unwrap().device_settings.raw.clone()
    }
}

impl CompanionSession {
    fn queue_settings(
        &self,
        action_id: String,
        payload_json: String,
        ticket: Option<PendingSetting>,
    ) -> Result<()> {
        if payload_json.len() > 4096 {
            return Err(invalid("Settings payload exceeds 4096 bytes"));
        }
        let value: Value =
            serde_json::from_str(&payload_json).map_err(|err| invalid(err.to_string()))?;
        let mut state = self.inner.lock().unwrap();
        state.ensure_open()?;
        if !state.device_settings.view.pending {
            state.device_action(&action_id, &value)?;
            state.device_settings.active = ticket;
            return Ok(());
        }
        state.device_settings.queued.retain(QueuedSetting::pending);
        if state.device_settings.queued.len() + 1 >= MAX_PENDING_SETTINGS {
            return Err(not_ready("G2 settings queue is full"));
        }
        if let Some(label) = setting_label(&action_id) {
            // Reject invalid inputs immediately. Rebuild at dispatch to include
            // the companion fields confirmed by preceding settings writes.
            state.setting_fields(&action_id, &value, label)?;
        }
        state.device_settings.queued.push_back(QueuedSetting {
            action: action_id,
            value,
            ticket,
        });
        Ok(())
    }
}

pub(crate) fn handles(action: &str) -> bool {
    local_tools::handles(action)
        || setting_label(action).is_some()
        || matches!(
            action,
            "action.settings.g2-refresh-config"
                | "action.console.g2-refresh-config"
                | "action.glassapps.g2-set-language-index"
                | "action.glassapps.g2-set-dashboard-auto-close"
                | "action.console.g2-send-raw"
                | "action.console.ring-send-raw"
                | "action.console.clear-logs"
                | "action.tools.send-text-to-glasses"
                | "action.console.g2-even-hub-update"
        )
}

fn setting_label(action: &str) -> Option<&'static str> {
    Some(match action.strip_prefix("action.settings.g2-set-")? {
        "brightness" => "G2_BRIGHTNESS_TX",
        "auto-brightness" => "G2_AUTO_BRIGHTNESS_TX",
        "x-coordinate" => "G2_X_COORD_TX",
        "y-coordinate" => "G2_Y_COORD_TX",
        "head-up" => "G2_HEADUP_TX",
        "head-up-calibration" => "G2_HEADUP_CAL_TX",
        "wear-detection" => "G2_WEAR_TX",
        "silent-mode" => "G2_SILENT_TX",
        "app-page" => "G2_APP_PAGE_TX",
        "universe" => "G2_UNIVERSE_TX",
        "dominant-hand" => "G2_DOMINANT_HAND_TX",
        "shortcut-glasses" => "G2_SHORTCUT_GLASSES_TX",
        "shortcut-ring" => "G2_SHORTCUT_RING_TX",
        _ => return None,
    })
}

fn invalid(detail: impl Into<String>) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.into(),
    }
}

fn not_ready(detail: &str) -> SdkError {
    SdkError::InvalidState {
        detail: detail.into(),
    }
}

fn nested<'a>(fields: &[Field<'a>], field: u64) -> Result<Vec<Field<'a>>> {
    get_bytes(fields, field).map_or_else(|| Ok(Vec::new()), parse_fields)
}

fn assign<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

fn flag(fields: &[Field<'_>], field: u64) -> Option<bool> {
    get_varint(fields, field).map(|value| value != 0)
}

fn number<T: serde::Serialize>(fields: &mut Value, key: &str, fallback: Option<T>) {
    if fields[key].is_null()
        && let Some(value) = fallback
    {
        fields[key] = serde_json::json!(value);
    }
}

fn finite_level(value: &Value, key: &str, min: u64, max: u64) -> Result<u64> {
    value[key]
        .as_f64()
        .filter(|level| level.is_finite())
        .map(|level| level.trunc().clamp(min as f64, max as f64) as u64)
        .ok_or_else(|| invalid(format!("{key} must be a finite number")))
}

fn optional_bool(value: &Value, key: &str) -> Result<Option<bool>> {
    if value[key].is_null() {
        return Ok(None);
    }
    value[key]
        .as_bool()
        .map(Some)
        .ok_or_else(|| invalid(format!("{key} must be a boolean")))
}

impl State {
    /// Left reports may refresh shared readback, but can never settle a
    /// pending right-lens request or publish a right-side acknowledgement.
    pub(crate) fn apply_left_settings_report(&mut self, sid: u8, bytes: &[u8]) -> Result<()> {
        let fields = parse_fields(bytes)?;
        let command = get_varint(&fields, 1);
        let mut view = self.device_settings.view.clone();
        match (sid, command) {
            (0x80, Some(132)) => {
                if let Some(body) = get_bytes(&fields, 132) {
                    let heartbeat = parse_fields(body)?;
                    assign(&mut view.battery, get_varint(&heartbeat, 2));
                }
            }
            (SETTINGS, Some(2)) => {
                if let Some(body) = get_bytes(&fields, 4) {
                    view.apply_report(body)?;
                }
            }
            _ => return Ok(()),
        }
        self.device_settings.view = view;
        Ok(())
    }
    pub(crate) fn device_action(&mut self, action: &str, value: &Value) -> Result<()> {
        if local_tools::handles(action) {
            return self.local_tool_action(action, value);
        }
        if let Some(label) = setting_label(action) {
            return self.settings_write(action, value, label);
        }
        match action {
            "action.settings.g2-refresh-config" | "action.console.g2-refresh-config" => {
                self.require_settings_ready()?;
                self.setting_request()?;
                self.device_settings.begin(Request::Refresh {
                    console: action.starts_with("action.console."),
                });
            }
            "action.glassapps.g2-set-language-index" => {
                self.module_write(3, required_u64(value, "index", 255)?)?;
            }
            "action.glassapps.g2-set-dashboard-auto-close" => {
                let timeout = required_u64(value, "value", 0xff55)?;
                if timeout > 255 && timeout != 0xff55 {
                    return Err(invalid("value must be 0..255 or 65365"));
                }
                self.module_write(4, timeout)?;
            }
            "action.console.g2-send-raw" => self.console_raw(RIGHT, value)?,
            "action.console.ring-send-raw" => self.console_raw(DeviceRole::R1, value)?,
            "action.console.clear-logs" => self.events.clear(),
            "action.tools.send-text-to-glasses" => {
                let title = truncate_display_text(required_text(value, "title")?, 28);
                let body = truncate_display_text(required_text(value, "body")?, 420);
                self.display_text(Some(&title), &body)?;
            }
            "action.console.g2-even-hub-update" => {
                let body = required_text(value, "body")?;
                self.display_text((!self.hub.page_open).then_some("Odd Realities"), body)?;
            }
            _ => {
                return Err(SdkError::UnsupportedAction {
                    action: action.into(),
                });
            }
        }
        Ok(())
    }

    fn require_settings_ready(&self) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready || self.links[0].pending.is_some() {
            return Err(not_ready("G2 is not ready or another request is pending"));
        }
        Ok(())
    }

    fn settings_write(&mut self, action: &str, value: &Value, label: &'static str) -> Result<()> {
        if !value.is_object() {
            return Err(invalid("setting payload must be an object"));
        }
        if self.device_settings.view.pending {
            let detail = "operation_busy: G2 settings request is already pending".to_string();
            let count = &mut self.device_settings.view.busy_rejections;
            *count = count.saturating_add(1);
            self.device_settings.view.last_ack = Some(SettingAcknowledgement {
                label: label.into(),
                ok: false,
                receive_flag: None,
                error: Some(detail.clone()),
            });
            self.links[0].snapshot.error = Some(detail.clone());
            self.error = Some(detail.clone());
            return Err(not_ready(&detail));
        }
        let (field, body) = self.setting_fields(action, value, label)?;
        let previous_effect = self.next_effect_id;
        self.send_setting(field, body)?;
        let frames: Vec<_> = self
            .effects
            .iter()
            .filter(|effect| effect.effect_id > previous_effect)
            .collect();
        let byte_count = frames.iter().map(|effect| effect.data.len() as u64).sum();
        let fragment_count = frames.len() as u32;
        self.log_session_status(label, RIGHT, byte_count, fragment_count);
        self.clear_link_error(RIGHT);
        self.device_settings.begin(Request::Setting(label));
        Ok(())
    }

    fn setting_fields(&self, action: &str, value: &Value, label: &str) -> Result<(u64, Vec<u8>)> {
        if !value.is_object() {
            return Err(invalid("setting payload must be an object"));
        }
        let mut input = value.clone();
        let view = &self.device_settings.view;
        let mut auto = None;
        match label {
            "G2_BRIGHTNESS_TX" => {
                input["level"] = finite_level(value, "level", 2, 100)?.into();
                auto = optional_bool(value, "auto")?
                    .or(optional_bool(value, "enabled")?)
                    .or(view.auto_brightness);
            }
            "G2_AUTO_BRIGHTNESS_TX" => {
                if input["level"].is_null() {
                    input.as_object_mut().unwrap().remove("level");
                    number(
                        &mut input,
                        "level",
                        view.brightness.filter(|n| (2..=100).contains(n)),
                    );
                }
            }
            "G2_X_COORD_TX" | "G2_Y_COORD_TX" => {
                input["level"] = finite_level(value, "level", 0, 10)?.into()
            }
            "G2_APP_PAGE_TX" => input["page"] = finite_level(value, "page", 0, 10)?.into(),
            "G2_HEADUP_TX" | "G2_HEADUP_CAL_TX" => {
                let (key, enabled, previous) = if label == "G2_HEADUP_TX" {
                    ("angle", view.head_up_switch, view.head_up_angle)
                } else {
                    (
                        "calibration",
                        view.head_up_calibration_switch,
                        view.head_up_calibration,
                    )
                };
                optional_bool(value, "enabled")?;
                if input[key].is_null() {
                    input.as_object_mut().unwrap().remove(key);
                    number(&mut input, key, previous);
                } else if key == "angle" {
                    input[key] = finite_level(value, key, 0, 60)?.into();
                }
                number(&mut input, "enabled", enabled);
            }
            "G2_SHORTCUT_RING_TX" => {
                if optional_bool(value, "displayOffEnable")?.is_some()
                    && view.shortcut_ring_app.is_none()
                {
                    return Err(not_ready("Select a ring shortcut app first"));
                }
                number(
                    &mut input,
                    "displayOffEnable",
                    view.shortcut_ring_display_off,
                );
            }
            "G2_DOMINANT_HAND_TX" if input["ringMac"].is_null() => {
                let address = self
                    .ring_address(DeviceRole::R1)
                    .or(self.ring_state.ownership.paired_ring_address.as_deref())
                    .or(self.ring_address(RIGHT));
                if let Some(address) = address
                    .filter(|address| even_protocol::r1::phone::mac_reversed(address).is_some())
                {
                    input["ringMac"] = address.into();
                }
            }
            _ => {}
        }
        let (field, mut body) = build_setting_action(action, &input)?;
        if let Some(auto) = auto {
            // Preserve the field order used by InfoFromApp.
            body.splice(..0, [8, u8::from(auto)]);
        }
        Ok((field, body))
    }

    fn module_write(&mut self, field: u64, value: u64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(not_ready("G2 is not ready"));
        }
        let mut body = Vec::new();
        put_int(&mut body, 1, value);
        let magic = self.next_magic()?;
        let first = self.next_effect_id + 1;
        self.write_g2(RIGHT, MODULE_CONFIG, package(0, magic, field, &body), true)?;
        self.device_settings.module_writes.push(ModuleWrite {
            field,
            value,
            effects: first..=self.next_effect_id,
        });
        Ok(())
    }

    fn display_text(&mut self, title: Option<&str>, body: &str) -> Result<()> {
        self.require_settings_ready()?;
        let Some(title) = title else {
            let magic = self.next_magic()?;
            let mut update = Vec::new();
            put_int(&mut update, 1, 2);
            crate::put_bytes(&mut update, 2, b"body");
            crate::put_bytes(&mut update, 5, body.as_bytes());
            self.write_g2(RIGHT, 0xe0, package(5, magic, 9, &update), true)?;
            self.links[0].pending = Some(Pending::Hub {
                magic,
                response_field: 10,
                expected: Some(8),
            });
            self.links[0].pending_since_ms = None;
            return Ok(());
        };
        self.show_text_page(title, body)
    }

    fn console_raw(&mut self, role: DeviceRole, value: &Value) -> Result<()> {
        self.device_settings.raw_effect = None;
        self.device_settings.raw.pending = false;
        self.device_settings.raw.error = None;
        let result = self.console_raw_write(role, value);
        if let Err(error) = &result {
            self.device_settings.raw.error = Some(error.to_string());
        }
        result
    }

    fn console_raw_write(&mut self, role: DeviceRole, value: &Value) -> Result<()> {
        let bytes = parse_hex(required_text(value, "hex")?)?;
        if self.links[Self::index(role)].snapshot.phase != LinkPhase::Ready {
            return Err(not_ready(if role == RIGHT {
                "G2 is not ready"
            } else {
                "R1 is not ready"
            }));
        }
        let characteristic = if role == RIGHT { G2_WRITE } else { R1_WRITE };
        let size = bytes.len() as u64;
        self.push_effect(EffectKind::Write, Some(role), characteristic, bytes);
        self.raw_writes.insert(self.next_effect_id);
        self.device_settings.raw_effect = Some((self.next_effect_id, role, size));
        self.device_settings.raw.pending = true;
        Ok(())
    }

    // Called after the common link-generation and effect-ID checks.
    pub(crate) fn device_settings_write_finished(&mut self, id: u64, error: Option<&str>) {
        let settings = &mut self.device_settings;
        if let Some((effect, role, bytes)) = settings.raw_effect
            && effect == id
        {
            settings.raw_effect = None;
            settings.raw.pending = false;
            settings.raw.error = error.map(str::to_owned);
            settings.raw.last_tx_role = Some(role);
            settings.raw.last_tx_bytes = Some(bytes);
        }
        let Some(index) = settings
            .module_writes
            .iter()
            .position(|write| write.effects.contains(&id))
        else {
            return;
        };
        if error.is_some() {
            settings.module_writes.remove(index);
        } else if !settings.module_writes[index]
            .effects
            .clone()
            .any(|effect| self.pending_writes.contains_key(&effect))
        {
            let write = settings.module_writes.remove(index);
            let (sent, latest) = if write.field == 3 {
                (
                    &mut settings.view.sent_language_index,
                    &mut settings.language_effect,
                )
            } else {
                (
                    &mut settings.view.sent_dashboard_auto_close,
                    &mut settings.auto_close_effect,
                )
            };
            if *write.effects.start() > *latest {
                *latest = *write.effects.start();
                *sent = Some(write.value);
            }
        }
    }
}

fn parse_hex(text: &str) -> Result<Vec<u8>> {
    let clean: String = text
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '\t' | '\r' | '\n'))
        .collect();
    if clean.is_empty() {
        return Err(invalid("Enter hexadecimal bytes"));
    }
    if !clean.encode_utf16().count().is_multiple_of(2) {
        return Err(invalid("Enter an even number of hexadecimal digits"));
    }
    if !clean.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid("Only hexadecimal digits 0-9 and A-F are allowed"));
    }
    (0..clean.len())
        .step_by(2)
        .map(|offset| {
            u8::from_str_radix(&clean[offset..offset + 2], 16)
                .map_err(|_| invalid("Use hexadecimal digits only"))
        })
        .collect()
}

fn truncate_display_text(text: &str, limit: usize) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(limit).collect::<Vec<_>>())
}

impl DeviceSettings {
    fn apply_info(&mut self, bytes: &[u8], firmware: bool) -> Result<()> {
        let info = parse_fields(bytes)?;
        let brightness = nested(&info, 1)?;
        let head = nested(&info, 4)?;
        let universe = nested(&info, 9)?;
        let shortcuts = nested(&info, 13)?;
        let ring = nested(&shortcuts, 2)?;
        let read_switch = |field| -> Result<Option<bool>> {
            if firmware && get_bytes(&info, field) == Some(&[]) {
                Ok(Some(false))
            } else {
                Ok(flag(&nested(&info, field)?, 1))
            }
        };
        let universe_value = |field| {
            get_varint(&universe, field)
                .or_else(|| (firmware && get_bytes(&info, 9).is_some()).then_some(0))
        };
        assign(&mut self.brightness, get_varint(&brightness, 2));
        assign(&mut self.auto_brightness, flag(&brightness, 1));
        assign(&mut self.left_calibration, get_varint(&brightness, 3));
        assign(&mut self.right_calibration, get_varint(&brightness, 4));
        assign(&mut self.y_coordinate, get_varint(&nested(&info, 2)?, 1));
        assign(&mut self.x_coordinate, get_varint(&nested(&info, 3)?, 1));
        let head_switch = flag(&head, 1)
            .or_else(|| (firmware && get_bytes(&info, 4) == Some(&[])).then_some(false));
        assign(&mut self.head_up_switch, head_switch);
        assign(&mut self.head_up_angle, get_varint(&head, 2));
        assign(&mut self.head_up_calibration_switch, flag(&head, 3));
        assign(&mut self.head_up_calibration, get_varint(&head, 4));
        assign(&mut self.wear_detection, read_switch(5)?);
        assign(&mut self.silent_mode, read_switch(6)?);
        assign(&mut self.app_page, get_varint(&nested(&info, 7)?, 1));
        assign(&mut self.unit_format, universe_value(1));
        assign(&mut self.distance_unit, universe_value(2));
        assign(&mut self.time_format, universe_value(3));
        assign(&mut self.date_format, universe_value(4));
        assign(&mut self.temperature_unit, universe_value(5));
        assign(&mut self.dominant_hand, get_varint(&nested(&info, 11)?, 1));
        assign(
            &mut self.shortcut_glasses_app,
            get_varint(&nested(&shortcuts, 1)?, 2),
        );
        assign(&mut self.shortcut_ring_app, get_varint(&ring, 1));
        assign(&mut self.shortcut_ring_display_off, flag(&ring, 2));
        Ok(())
    }

    fn apply_report(&mut self, bytes: &[u8]) -> Result<(Option<String>, Option<String>)> {
        let report = parse_fields(bytes)?;
        assign(&mut self.brightness, get_varint(&report, 2));
        assign(&mut self.y_coordinate, get_varint(&report, 3));
        assign(&mut self.x_coordinate, get_varint(&report, 4));
        let firmware = |field| {
            get_bytes(&report, field)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(str::to_owned)
        };
        let sample = (firmware(5), firmware(6));
        assign(&mut self.firmware_left, sample.0.clone());
        assign(&mut self.firmware_right, sample.1.clone());
        assign(&mut self.head_up_switch, flag(&report, 7));
        assign(&mut self.head_up_angle, get_varint(&report, 8));
        assign(&mut self.head_up_calibration_switch, flag(&report, 9));
        assign(&mut self.wear_detection, flag(&report, 10));
        assign(&mut self.battery, get_varint(&report, 12));
        assign(&mut self.charging_status, get_varint(&report, 13));
        assign(&mut self.silent_mode, flag(&report, 14));
        assign(&mut self.left_calibration, get_varint(&report, 15));
        assign(&mut self.right_calibration, get_varint(&report, 16));
        assign(&mut self.head_up_calibration, get_varint(&report, 17));
        assign(&mut self.auto_brightness, flag(&report, 18));
        assign(&mut self.unread_messages, get_varint(&report, 19));
        Ok(sample)
    }

    fn apply_module_report(&mut self, bytes: &[u8]) -> Result<()> {
        let report = parse_fields(bytes)?;
        let language = nested(&report, 3)?;
        let auto_close = nested(&report, 4)?;
        assign(&mut self.language_index, get_varint(&language, 1));
        assign(&mut self.dashboard_auto_close, get_varint(&auto_close, 1));
        Ok(())
    }
}

fn matches_echo(sent: &[u8], received: &[u8], firmware: bool) -> Result<bool> {
    if sent == received {
        return Ok(true);
    }
    if !firmware {
        return Ok(false);
    }
    let mut expected = DeviceSettings::default();
    expected.apply_info(sent, false)?;
    let mut actual = DeviceSettings::default();
    actual.apply_info(received, true)?;
    if expected.head_up_switch == Some(false)
        && actual.head_up_angle.is_some()
        && actual.head_up_switch.is_none()
    {
        actual.head_up_switch = Some(false);
    }
    if actual.auto_brightness.is_none() && expected.brightness.is_some() {
        expected.auto_brightness = None;
    }
    let sent = parse_fields(sent)?;
    let received = parse_fields(received)?;
    let sent_hand = nested(&sent, 11)?;
    let received_hand = nested(&received, 11)?;
    Ok(actual == expected && get_bytes(&sent_hand, 2) == get_bytes(&received_hand, 2))
}

impl DeviceSettingsState {
    fn begin(&mut self, request: Request) {
        self.view.pending = true;
        self.request = Some(request);
    }

    fn finish(&mut self, flag: Option<u64>, error: Option<String>) -> bool {
        let Some(request) = self.request.take() else {
            return false;
        };
        self.view.pending = false;
        match request {
            Request::Setting(label) => {
                let ack = SettingAcknowledgement {
                    label: label.into(),
                    ok: error.is_none(),
                    receive_flag: flag,
                    error,
                };
                if let Some(ticket) = self.active.take() {
                    ticket.complete(ack.clone());
                }
                self.view.last_ack = Some(ack);
            }
            Request::Refresh { console } => {
                self.view.last_refresh = Some(SettingsRefresh {
                    console,
                    ok: error.is_none(),
                    error,
                });
            }
        }
        true
    }
}

impl State {
    /// Returns true for services consumed by the settings controller.
    pub(crate) fn device_settings_receive(
        &mut self,
        sid: u8,
        bytes: &[u8],
        result: u8,
        wire_bytes: u64,
        fragments: u32,
    ) -> Result<bool> {
        if sid == 0xe0
            && result != 0
            && let Some(Pending::Hub { magic, .. }) = self.links[0].pending
        {
            let fields = parse_fields(bytes)?;
            if get_varint(&fields, 2) == Some(magic.into()) {
                let detail = format!("EvenHub rejected response (result code {result})");
                self.hub.cancel(&detail);
                self.delivery.hub_failed();
                self.finish_device_settings(Some(detail));
            }
            return Ok(true);
        }
        if sid == MODULE_CONFIG {
            if result == 0 && self.links[0].snapshot.phase == LinkPhase::Ready {
                self.device_settings.view.apply_module_report(bytes)?;
            }
            return Ok(true);
        }
        if sid != SETTINGS {
            return Ok(false);
        }
        if !matches!(
            self.links[0].snapshot.phase,
            LinkPhase::Configuring | LinkPhase::Ready
        ) {
            return Ok(true);
        }
        let fields = parse_fields(bytes)?;
        let command = get_varint(&fields, 1);
        let outer_magic = get_varint(&fields, 2);
        let firmware = self.links[0].snapshot.device_id == "g2_r";

        match self.links[0].pending.clone() {
            Some(Pending::Setting { magic })
                if command == Some(2) && outer_magic == Some(magic.into()) =>
            {
                if result != 0 {
                    let detail = format!("G2 settings result code {result}");
                    if self.device_settings.finish(None, Some(detail.clone())) {
                        self.finish_device_settings(Some(detail));
                    } else {
                        self.fail(RIGHT, detail);
                    }
                } else if let Some(report) = get_bytes(&fields, 4) {
                    // Read installation versions from this report alone. A missing
                    // field must never reuse a previous connection's cached value.
                    let (left, right) = self.device_settings.view.apply_report(report)?;
                    self.device_settings.finish(None, None);
                    self.finish_device_settings(None);
                    self.links[0].mark_ready();
                    self.confirm_setup_writes();
                    self.record_installation(left.as_deref(), right.as_deref());
                }
                return Ok(true);
            }
            Some(Pending::SettingWrite { magic, info }) => {
                let ack_field = match command {
                    Some(4) => Some(6),
                    Some(5) => Some(7),
                    _ => None,
                };
                let flag = if let Some(field) = ack_field {
                    let ack = nested(&fields, field)?;
                    (get_varint(&ack, 1) == Some(magic.into()))
                        .then(|| get_varint(&ack, 2).unwrap_or(0))
                } else {
                    None
                };
                let matching_info = command == Some(1)
                    && outer_magic == Some(magic.into())
                    && get_bytes(&fields, 6).is_none()
                    && get_bytes(&fields, 7).is_none();
                let echo = if matching_info && let Some(received) = get_bytes(&fields, 3) {
                    matches_echo(&info, received, firmware)?
                } else {
                    false
                };
                if flag.is_some() || echo || result != 0 && matching_info {
                    if echo {
                        self.log_session_status("G2_SETTING_INFO_RX", RIGHT, wire_bytes, fragments);
                    }
                    let error = if result != 0 {
                        Some(format!("G2 settings result code {result}"))
                    } else {
                        flag.filter(|flag| *flag != 0).map(|flag| {
                            format!("G2 settings rejected command (receiveFlag {flag})")
                        })
                    };
                    if error.is_none() {
                        self.device_settings.view.apply_info(&info, false)?;
                    }
                    self.device_settings.finish(
                        if result == 0 { flag.or(Some(0)) } else { None },
                        error.clone(),
                    );
                    self.finish_device_settings(error);
                    return Ok(true);
                }
                if matching_info {
                    return Ok(true);
                }
            }
            _ => {}
        }
        if command == Some(1)
            && result == 0
            && let Some(info) = get_bytes(&fields, 3)
        {
            // Validate the entire update before changing the readback.
            let mut view = self.device_settings.view.clone();
            view.apply_info(info, firmware)?;
            self.device_settings.view = view;
        }
        Ok(true)
    }

    fn finish_device_settings(&mut self, error: Option<String>) {
        self.links[0].pending = None;
        self.links[0].pending_since_ms = None;
        let error = if error.is_none() {
            self.clear_link_error(RIGHT);
            self.device_settings.queued.retain(QueuedSetting::pending);
            self.device_settings.queued.pop_front().and_then(
                |QueuedSetting {
                     action,
                     value,
                     ticket,
                 }| {
                    self.device_settings.active = ticket;
                    if let Err(error) = self.device_action(&action, &value) {
                        let detail = error.to_string();
                        if let Some(label) = setting_label(&action) {
                            self.device_settings.begin(Request::Setting(label));
                        } else {
                            self.device_settings.begin(Request::Refresh {
                                console: action.starts_with("action.console."),
                            });
                        }
                        self.device_settings.finish(None, Some(detail.clone()));
                        Some(detail)
                    } else {
                        None
                    }
                },
            )
        } else {
            error
        };
        if let Some(error) = error {
            self.device_settings.queued.clear();
            self.links[0].snapshot.error = Some(error.clone());
            self.error = Some(error);
        }
    }

    /// Handles user settings timeouts after the common pending timer expires.
    pub(crate) fn device_settings_timeout(
        &mut self,
        role: DeviceRole,
        pending: Option<&Pending>,
    ) -> bool {
        if role != RIGHT
            || !matches!(
                pending,
                Some(Pending::Setting { .. } | Pending::SettingWrite { .. })
            )
        {
            return false;
        }
        let error = "Timed out waiting for G2 settings response".to_string();
        if !self.device_settings.finish(None, Some(error.clone())) {
            return false;
        }
        self.finish_device_settings(Some(error));
        true
    }

    pub(crate) fn device_settings_disconnect(&mut self, role: DeviceRole) {
        let settings = &mut self.device_settings;
        if role == RIGHT {
            settings.finish(None, Some("G2 link closed during settings request".into()));
            settings.queued.clear();
            settings.module_writes.clear();
            // Keep the last observed values available while disconnected.
            // Pending operations are settled above and must not survive the link.
            settings.view.pending = false;
        }
        if settings
            .raw_effect
            .is_some_and(|(_, target, _)| target == role)
        {
            settings.raw_effect = None;
            settings.raw.pending = false;
            settings.raw.error = Some("Device link closed during raw write".into());
        }
    }
}
