//! Notification preferences, capture policy and G2 delivery.
mod capture;
mod settings;
use super::{Result, SdkError};
use even_protocol::g2::services::{DEFAULT_WHITELIST_APPS, whitelist_json};
use serde_json::{Value, json};
use std::collections::HashSet;

fn invalid(detail: &str) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.into(),
    }
}

const APP_LIMIT: usize = 60;

fn default_apps() -> Value {
    DEFAULT_WHITELIST_APPS
        .iter()
        .map(|&(id, name)| {
            if id == "com.oddrealities.example.sample" {
                json!({"id":"dev.h82.evenrealities.example", "name":"EvenRealities"})
            } else {
                json!({"id":id, "name":name})
            }
        })
        .collect()
}

fn normalize_apps(rows: &Value) -> Result<Value> {
    let rows = rows
        .as_array()
        .ok_or_else(|| invalid("apps must be an array"))?;
    let mut apps = Vec::with_capacity(rows.len().min(APP_LIMIT));
    let mut ids = HashSet::with_capacity(apps.capacity());
    for row in rows {
        let id = row["id"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            return Err(invalid("Enter an app ID"));
        }
        if !ids.insert(id) {
            continue;
        }
        if apps.len() >= APP_LIMIT {
            return Err(invalid("Whitelist limit of 60 reached"));
        }
        let name = row["name"].as_str().unwrap_or("").trim();
        apps.push(json!({"id":id, "name":if name.is_empty(){id}else{name}}));
    }
    Ok(Value::Array(apps))
}

struct Whitelist {
    apps: Option<Value>,
    calendar: bool,
    call: bool,
    message: bool,
    ios_mail: bool,
    enabled: bool,
}

enum AppUpload {
    Unchanged,
    Full,
    Add { apps: Value, bytes: Vec<u8> },
}

impl Whitelist {
    fn parse(input: &Value, apps: Option<&Value>) -> Result<Self> {
        if !input.is_object() {
            return Err(invalid("Expected notification preferences"));
        }
        let flag = |key: &str| match input.get(key) {
            None | Some(Value::Null) => Ok(true),
            Some(value) => value
                .as_bool()
                .ok_or_else(|| invalid("Notification preferences must be booleans")),
        };
        Ok(Self {
            apps: apps
                .or_else(|| input.get("apps"))
                .map(normalize_apps)
                .transpose()?,
            calendar: flag("calendar")?,
            call: flag("call")?,
            message: flag("message")?,
            ios_mail: flag("iosMail")?,
            enabled: flag("enabled")?,
        })
    }

    fn encode(&self, stored: &Value) -> Vec<u8> {
        whitelist_json(
            self.calendar,
            self.call,
            self.message,
            self.ios_mail,
            self.enabled,
            Some(self.apps.as_ref().unwrap_or(stored)),
        )
        .into_bytes()
    }

    fn for_notification(mut self, stored: &Value, id: &str, name: &str) -> AppUpload {
        let rows = self.apps.as_ref().unwrap_or(stored).as_array().unwrap();
        if rows.iter().any(|row| row["id"] == id) {
            return AppUpload::Unchanged;
        }
        if rows.len() >= APP_LIMIT {
            return AppUpload::Full;
        }
        self.apps
            .get_or_insert_with(|| stored.clone())
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"name":name.trim()}));
        AppUpload::Add {
            bytes: self.encode(stored),
            apps: self.apps.unwrap(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whitelist(input: &Value) -> Result<Vec<u8>> {
        Ok(Whitelist::parse(input, None)?.encode(&default_apps()))
    }

    #[test]
    fn whitelist_fields_match_the_document_and_preserve_explicit_false() {
        let bytes = whitelist(&json!({"enabled":false,"calendar":false,"apps":[
            {"id":" sample ","name":" "},{"id":"sample","name":"duplicate"},{"id":"a","name":"A\"b"}
        ]}))
        .unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"calendar_enable":false,"call_enable":true,"msg_enable":true,"ios_mail_enable":true,"app":{"enable":false,"list":[{"id":"sample","name":"sample"},{"id":"a","name":"A\"b"}]}}"#
        );
    }
    #[test]
    fn default_apps_are_distinct_from_a_user_cleared_list() {
        let read = |v: Value| {
            serde_json::from_slice::<Value>(&whitelist(&v).unwrap()).unwrap()["app"]["list"].clone()
        };
        let defaults = read(json!({}));
        assert_eq!(defaults.as_array().unwrap().len(), 6);
        assert_eq!(defaults[5]["id"], "dev.h82.evenrealities.example");
        assert_eq!(read(json!({"apps":[]})), json!([]));
        let mut apps: Vec<_> = (0..60).map(|i| json!({"id":i.to_string()})).collect();
        assert!(whitelist(&json!({"apps":apps})).is_ok());
        apps.push(json!({"id":"overflow"}));
        for bad in [
            json!({"apps":apps}),
            json!({"apps":[{"id":"   "}]}),
            json!({"message":1}),
            json!({"apps":false}),
        ] {
            assert!(whitelist(&bad).is_err());
        }
    }
}

use super::{DeviceRole, LinkPhase, Pending, State, efs_transfer::EfsUpload, hub_page, package};
use even_protocol::g2::{ota::EFS_NOTIFICATION_PATH, services::notification_file_json};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Saved,
    Whitelist,
    Sending,
    /// The page before it is still leaving the glasses.
    OverlayWaiting,
    OverlayPending,
    OverlayRefreshing,
    Overlay,
    Sent,
    Dismissed,
    Failed,
}
#[derive(Default, Debug)]
pub(super) struct Delivery {
    pub(super) id: Option<i64>,
    phase: Phase,
    duration_ms: i64,
    expires: Option<i64>,
    text: Option<(String, String)>,
    file: Option<Vec<u8>>,
    close_requested: bool,
    refresh: bool,
    refresh_body: bool,
    create_ack: bool,
    writes: HashSet<u64>,
    command_reply: Option<std::result::Result<Option<u64>, String>>,
    push: Option<settings::Push>,
    settings_error: Option<String>,
    whitelist_disabled: bool,
    whitelist_crc: Option<u32>,
    whitelist_check: Option<u64>,
    uploaded_whitelist: Option<Vec<u8>>,
    feedback: Option<String>,
    policy: capture::Policy,
    efs_status: Option<Value>,
}
impl Delivery {
    pub(super) fn status(&self) -> String {
        match self.phase {
            Phase::Idle => "idle",
            Phase::Saved => "saved",
            Phase::Whitelist | Phase::Sending => "sending",
            Phase::OverlayWaiting | Phase::OverlayPending | Phase::OverlayRefreshing => {
                "overlayPending"
            }
            Phase::Overlay => "overlay",
            Phase::Sent => "sent",
            Phase::Dismissed => "dismissed",
            Phase::Failed => "failed",
        }
        .into()
    }
    pub(super) fn hub_failed(&mut self) {
        if matches!(
            self.phase,
            Phase::OverlayWaiting
                | Phase::OverlayPending
                | Phase::OverlayRefreshing
                | Phase::Overlay
        ) {
            self.finish(Phase::Failed);
            self.feedback = Some("Notification was not sent to G2".into());
        }
    }
    pub(super) fn interrupted(&mut self) {
        if self.push.take().is_some() {
            self.settings_error = Some("G2 notification settings interrupted".into());
        }
        self.writes.clear();
        self.command_reply = None;
        self.uploaded_whitelist = None;
        self.policy.interrupt_g2_work();
        if matches!(
            self.phase,
            Phase::Whitelist
                | Phase::Sending
                | Phase::OverlayWaiting
                | Phase::OverlayPending
                | Phase::OverlayRefreshing
                | Phase::Overlay
        ) {
            self.finish(Phase::Failed);
        }
    }
    fn finish(&mut self, phase: Phase) {
        if phase == Phase::Failed {
            self.policy.allow_retry(self.id);
        }
        self.phase = phase;
        self.expires = None;
        self.text = None;
        self.file = None;
        self.close_requested = false;
        self.refresh = false;
        self.refresh_body = false;
        self.create_ack = false;
    }
    pub(super) fn page_replaced(&mut self) {
        if matches!(self.phase, Phase::Overlay | Phase::OverlayWaiting) {
            self.finish(Phase::Dismissed)
        }
    }
    pub(super) fn observed_page(&mut self, now: i64) {
        if self.phase == Phase::OverlayPending {
            self.create_ack = true;
            self.phase = if self.refresh {
                Phase::OverlayRefreshing
            } else {
                self.feedback = Some("Notification sent".into());
                self.text = None;
                Phase::Overlay
            };
            self.expires = Some(now.saturating_add(self.duration_ms));
        }
    }
}

fn limited(text: &str, units: usize) -> String {
    let mut remaining = units;
    text.trim()
        .chars()
        .take_while(|ch| {
            let Some(rest) = remaining.checked_sub(ch.len_utf16()) else {
                return false;
            };
            remaining = rest;
            true
        })
        .collect()
}

fn positive_id(p: &Value) -> Result<i64> {
    p["id"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("A positive notification ID is required"))
}
impl State {
    pub(crate) fn notification_settings_busy(&self) -> bool {
        self.delivery.push.is_some()
    }

    fn notification_g2_busy(&self) -> bool {
        self.efs.is_some()
            || self.ota.is_some()
            || self.hub.active
            || self.links[0].pending.is_some()
            || self.notification_settings_busy()
            || !self.delivery.writes.is_empty()
    }

    pub(crate) fn discard_notification_writes(&mut self) {
        let writes = std::mem::take(&mut self.delivery.writes);
        self.effects.retain(|e| !writes.contains(&e.effect_id));
        self.pending_writes.retain(|id, _| !writes.contains(id));
        self.delivery.command_reply = None;
    }

    pub(crate) fn notification_write_finished(
        &mut self,
        id: u64,
        error: Option<&str>,
    ) -> Result<bool> {
        if !self.delivery.writes.remove(&id) {
            return Ok(false);
        }
        if let Some(error) = error {
            self.discard_notification_writes();
            if self.delivery.push.is_some() {
                self.notification_command_finished(Err(error.into()))?;
            } else if matches!(
                self.delivery.phase,
                Phase::OverlayPending | Phase::OverlayRefreshing
            ) {
                let refresh_failed = self.delivery.phase == Phase::OverlayRefreshing;
                self.links[0].pending = None;
                self.links[0].pending_since_ms = None;
                self.hub.error = Some(error.into());
                self.delivery.feedback = Some(error.into());
                self.delivery.finish(Phase::Failed);
                if refresh_failed && self.hub.page_open && !self.ai.is_active() {
                    self.close_notification_overlay()?;
                }
            } else {
                self.links[0].pending = None;
                self.hub.error = Some(error.into());
            }
        } else if self.delivery.writes.is_empty() {
            if let Some(outcome) = self.delivery.command_reply.take() {
                self.notification_command_finished(outcome)?;
            } else if self.delivery.phase == Phase::OverlayRefreshing {
                if self.delivery.refresh_body {
                    self.delivery.phase = Phase::Overlay;
                    self.delivery.feedback = Some("Notification sent".into());
                    self.delivery.text = None;
                    let now = self.now_clock.unwrap_or_default();
                    self.delivery.expires = Some(now.saturating_add(self.delivery.duration_ms));
                    self.expire_notification(now)?;
                } else {
                    self.delivery.refresh_body = true;
                    self.refresh_notification_overlay()?;
                }
            }
        }
        Ok(true)
    }

    fn write_notification_hub(&mut self, packet: Vec<u8>) -> Result<()> {
        let before = self.effects.len();
        self.write_g2(DeviceRole::G2Right, 0xe0, packet, true)?;
        self.delivery
            .writes
            .extend(self.effects[before..].iter().map(|e| e.effect_id));
        Ok(())
    }

    fn refresh_notification_overlay(&mut self) -> Result<()> {
        let magic = self.next_magic()?;
        let (title, body) = self.delivery.text.as_ref().unwrap();
        let (id, name, content) = if self.delivery.refresh_body {
            (2, "body", body)
        } else {
            (1, "nav", title)
        };
        self.write_notification_hub(even_protocol::g2::services::evenhub_text_update(
            content,
            magic.into(),
            id,
            name,
            0,
            None,
            None,
        ))
    }

    pub(crate) fn notification_waiting(&self) -> bool {
        self.delivery.phase == Phase::OverlayWaiting
    }

    /// The glasses drop a new page while the closed one is still leaving.
    fn page_leaving(&self) -> bool {
        matches!(
            self.links[0].pending,
            Some(Pending::Hub {
                response_field: 12,
                ..
            })
        ) || self.hub.leaving(self.now_clock.unwrap_or_default())
    }

    fn overlay_after_close(&mut self) -> Result<()> {
        if self.page_leaving() || !self.delivery.writes.is_empty() {
            self.delivery.phase = Phase::OverlayWaiting;
            return Ok(());
        }
        // The glasses also drop a new page while another one is open.
        if self.hub.page_open && self.overlay_allowed() {
            self.delivery.phase = Phase::OverlayWaiting;
            return self.close_notification_overlay();
        }
        self.overlay()
    }

    fn overlay_allowed(&self) -> bool {
        self.links[0].snapshot.phase == LinkPhase::Ready
            && self.links[0].pending.is_none()
            && !self.hub.active
            && !self.ai.is_active()
            && self.ota.is_none()
    }

    fn overlay(&mut self) -> Result<()> {
        if !self.overlay_allowed() {
            self.delivery.finish(Phase::Failed);
            return Ok(());
        }
        let Some((title, body)) = self.delivery.text.as_ref() else {
            self.delivery.finish(Phase::Failed);
            return Ok(());
        };
        let page = hub_page(title, body);
        let magic = self.next_magic()?;
        let packet = package(0, magic, 3, &page);
        if let Err(e) = self.write_notification_hub(packet) {
            self.delivery.finish(Phase::Failed);
            return Err(e);
        }
        self.hub.error = None;
        self.links[0].pending = Some(Pending::Hub {
            magic,
            response_field: 4,
            expected: Some(0),
        });
        self.links[0].pending_since_ms = None;
        self.delivery.phase = Phase::OverlayPending;
        Ok(())
    }

    pub(super) fn notification_deadline(&self, now: i64) -> Option<i64> {
        let overlay = (self.delivery.phase == Phase::Overlay
            && self.links[0].pending.is_none()
            && self.delivery.writes.is_empty())
        .then_some({
            if self.delivery.close_requested {
                Some(now)
            } else {
                self.delivery.expires
            }
        })
        .flatten();
        let waiting = (self.notification_waiting()
            && self.links[0].pending.is_none()
            && self.delivery.writes.is_empty())
        .then(|| self.hub.gone_at().unwrap_or(now));
        overlay
            .into_iter()
            .chain(waiting)
            .chain(self.notification_command_deadline(now))
            .min()
    }
    pub(super) fn expire_notification(&mut self, now: i64) -> Result<()> {
        self.notification_command_timeout(now)?;
        if std::mem::take(&mut self.delivery.create_ack) {
            self.discard_notification_writes();
        }
        if self.delivery.phase == Phase::OverlayRefreshing && self.delivery.writes.is_empty() {
            if self.delivery.close_requested {
                self.delivery.phase = Phase::Overlay;
            } else {
                return self.refresh_notification_overlay();
            }
        }
        if self.notification_waiting() {
            return self.overlay_after_close();
        }
        if self.delivery.phase != Phase::Overlay {
            return self.pump_notification_policy();
        }
        if !self.delivery.close_requested && self.delivery.expires.is_none_or(|t| t > now) {
            return self.pump_notification_policy();
        }
        if self.links[0].pending.is_some() || !self.delivery.writes.is_empty() {
            return Ok(());
        }
        if self.hub.page_open
            && !self.ai.is_active()
            && self.links[0].snapshot.phase == LinkPhase::Ready
        {
            self.close_notification_overlay()?;
        }
        self.delivery.finish(Phase::Dismissed);
        Ok(())
    }

    fn close_notification_overlay(&mut self) -> Result<()> {
        let magic = self.next_magic()?;
        let bytes = even_protocol::g2::services::evenhub_shutdown(magic.into(), 0);
        self.write_notification_hub(bytes)?;
        self.links[0].pending = Some(Pending::Hub {
            magic,
            response_field: 12,
            expected: Some(10),
        });
        self.links[0].pending_since_ms = None;
        Ok(())
    }

    pub(super) fn dismiss_notification(&mut self, id: Option<i64>) -> Result<()> {
        self.delivery.policy.dismiss(id);
        if id.is_some() && self.delivery.id != id {
            return Ok(());
        }
        match self.delivery.phase {
            Phase::Overlay | Phase::OverlayPending | Phase::OverlayRefreshing => {
                self.delivery.close_requested = true;
                self.expire_notification(self.now_clock.unwrap_or_default())?;
            }
            _ => self.delivery.finish(Phase::Dismissed),
        }
        Ok(())
    }
    pub(crate) fn record_efs_status(&mut self) {
        self.delivery.efs_status = self.efs.as_ref().map(EfsUpload::status_json);
    }

    fn upload_notification_file(&mut self, file_type: u32, bytes: Vec<u8>) -> Result<()> {
        self.start_efs_upload(file_type, bytes, EFS_NOTIFICATION_PATH)
    }

    pub(super) fn start_efs_upload(
        &mut self,
        file_type: u32,
        bytes: Vec<u8>,
        path: &str,
    ) -> Result<()> {
        let upload = EfsUpload::new(file_type, bytes, path)
            .map_err(|detail| SdkError::InvalidInput { detail })?;
        if self.delivery.push.is_none()
            && file_type == 0
            && even_protocol::g2::efs::path_for(path) == EFS_NOTIFICATION_PATH
        {
            self.delivery.uploaded_whitelist = None;
            self.delivery.whitelist_crc = None;
            self.delivery.whitelist_check = None;
        }
        self.efs = Some(upload);
        self.efs_pump()
    }

    pub(super) fn notification_upload_result(&mut self, success: bool) -> Result<()> {
        if self.delivery.push.is_some() {
            return self.notification_settings_uploaded(success);
        }
        match self.delivery.phase {
            Phase::Sending | Phase::Whitelist if !success => {
                self.delivery.policy.pending_apps = None;
                self.overlay()
            }
            Phase::Whitelist => {
                if let Some(apps) = self.delivery.policy.pending_apps.take() {
                    self.delivery.policy.apps = apps;
                }
                let bytes = self
                    .delivery
                    .file
                    .take()
                    .ok_or_else(|| invalid("Notification content is missing"))?;
                self.delivery.phase = Phase::Sending;
                self.upload_notification_file(1, bytes)
            }
            Phase::Sending => {
                self.delivery.finish(Phase::Sent);
                self.delivery.feedback = Some("Notification sent".into());
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn notification_action(&mut self, action: &str, p: &Value) -> Result<()> {
        match action {
            "action.glassapps.g2-push-notification-settings" => {
                let previous = self.delivery.whitelist_disabled;
                if let Some(disabled) = p["whitelistDisabled"].as_bool() {
                    self.delivery.whitelist_disabled = disabled;
                }
                let result = self.push_notification_settings(p, settings::PushMode::Full);
                if result.is_err() {
                    self.delivery.whitelist_disabled = previous;
                }
                return result;
            }
            "action.glassapps.g2-set-whitelist-disabled" => {
                let disabled = p["disabled"]
                    .as_bool()
                    .ok_or_else(|| invalid("disabled must be a boolean"))?;
                let previous = std::mem::replace(&mut self.delivery.whitelist_disabled, disabled);
                if self.links[0].snapshot.phase != LinkPhase::Ready {
                    return Ok(());
                }
                let result =
                    self.push_notification_settings(p, settings::PushMode::WhitelistControl);
                if result.is_err() {
                    self.delivery.whitelist_disabled = previous;
                }
                return result;
            }
            "action.tools.update-notification-prefs"
            | "action.tools.g2-add-whitelist-app"
            | "action.tools.g2-remove-whitelist-app"
            | "action.tools.g2-reset-whitelist-apps" => {
                return self.notification_policy_action(action, p);
            }
            "action.tools.clear-recent-notifications" => return self.dismiss_notification(None),
            "action.tools.dismiss-notification" => {
                return self.dismiss_notification(Some(positive_id(p)?));
            }
            _ => {}
        }
        let id = positive_id(p)?;
        let time = p["timeMs"]
            .as_i64()
            .filter(|t| t.unsigned_abs() <= 8_640_000_000_000_000)
            .ok_or_else(|| invalid("timeMs must be a valid epoch timestamp"))?;
        let text = |key: &str, limit| limited(p[key].as_str().unwrap_or_default(), limit);
        let (title, message, subtitle) = (
            text("title", 100),
            text("message", 600),
            text("subtitle", 100),
        );
        if title.is_empty() && message.is_empty() {
            return Err(invalid("Enter a notification title or message"));
        }
        let app_id = p["appId"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("dev.h82.evenrealities.example");
        let mut app = text("appName", 40);
        if app.is_empty() {
            app = "Message".into()
        }
        let prefs = self.delivery.policy.prefs.clone();
        if !p["enabled"].as_bool().unwrap_or(prefs.enabled) {
            self.delivery.feedback = Some("Notifications are off".into());
            return Ok(());
        }
        if capture::dnd_blocks(
            p["avoidDisturb"].as_bool().unwrap_or(prefs.avoid_disturb),
            self.delivery.policy.dnd_filter,
        ) {
            self.delivery.feedback = Some("Do not disturb blocked this notification".into());
            return Ok(());
        }
        let skipped = if !p["autoDisplay"].as_bool().unwrap_or(prefs.auto_display) {
            Some("Auto-display is off")
        } else if self.links[0].snapshot.phase != LinkPhase::Ready {
            Some("G2 is not ready")
        } else if self.ai.is_active() {
            Some("Even AI is active")
        } else {
            None
        };
        let emulator = p["emulator"].as_bool().unwrap_or(prefs.emulator);
        let after_close = emulator
            && self.page_leaving()
            && self.efs.is_none()
            && self.ota.is_none()
            && !self.hub.busy()
            && !self.notification_settings_busy();
        if matches!(
            self.delivery.phase,
            Phase::OverlayWaiting
                | Phase::OverlayPending
                | Phase::OverlayRefreshing
                | Phase::Sending
                | Phase::Whitelist
        ) || (skipped.is_none() && !after_close && self.notification_g2_busy())
        {
            return Err(SdkError::InvalidState {
                detail: "Another G2 operation is pending".into(),
            });
        }
        let upload = if skipped.is_none() && !emulator {
            let empty = json!({});
            Whitelist::parse(p.get("preferences").unwrap_or(&empty), p.get("apps"))?
                .for_notification(&self.delivery.policy.apps, app_id, &app)
        } else {
            AppUpload::Unchanged
        };
        self.delivery
            .policy
            .record(id, time, &app, &title, &message);
        // A local-only record does not own the currently open page.
        if let Some(reason) = skipped {
            self.delivery.feedback = Some(format!("Saved locally. {reason}"));
            if reason != "Auto-display is off" {
                self.delivery.policy.allow_retry(Some(id));
            }
            if self.delivery.phase != Phase::Overlay {
                self.delivery.finish(Phase::Saved);
                self.delivery.id = Some(id);
            }
            return Ok(());
        }
        let replaces_overlay = self.delivery.phase == Phase::Overlay && self.hub.page_open;
        self.delivery.finish(Phase::Saved);
        self.delivery.id = Some(id);
        self.delivery.feedback = None;
        let body = if title.is_empty() {
            message.clone()
        } else {
            format!("{title}\n{message}")
        };
        self.delivery.text = Some((
            format!("Notifications · {}", limited(&app, 18)),
            limited(&body, 420),
        ));
        self.delivery.duration_ms = p
            .get("durationSec")
            .map_or(prefs.duration_sec, settings::duration)
            * 1000;
        if emulator {
            self.delivery.refresh = true;
            if replaces_overlay {
                self.delivery.phase = Phase::OverlayRefreshing;
                return self.refresh_notification_overlay();
            }
            return self.overlay_after_close();
        }
        if matches!(upload, AppUpload::Full) {
            return self.overlay();
        }
        let data = notification_file_json(
            id,
            app_id,
            &title,
            &message.replace("\r\n", "|").replace('\n', "|"),
            time.div_euclid(1000),
            None,
            &app,
            &subtitle,
            0,
            Some(time),
        )
        .into_bytes();
        if let AppUpload::Add { apps, bytes } = upload {
            self.delivery.policy.pending_apps = Some(apps);
            self.delivery.file = Some(data);
            self.delivery.phase = Phase::Whitelist;
            self.upload_notification_file(0, bytes)
        } else {
            self.delivery.phase = Phase::Sending;
            self.upload_notification_file(1, data)
        }
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use crate::{CompanionSession, G2_FILE_NOTIFY, G2_NOTIFY, TransportEffect, g2};
    use even_protocol::g2::services as wire;
    fn ready() -> CompanionSession {
        let app = CompanionSession::new();
        let mut s = app.inner.lock().unwrap();
        s.links[0].ready_for_test();
        s.links[0].snapshot.generation = 1;
        s.links[0].snapshot.mtu = 247;
        drop(s);
        app
    }
    fn send(app: &CompanionSession, input: Value) -> Result<()> {
        app.perform_action(
            "action.tools.send-sample-notification".into(),
            input.to_string(),
        )
    }
    fn sample() -> Value {
        json!({"id":88,"appName":"  Chat  ","timeMs":1765000123000i64,"title":" Message ","message":"First\r\nSecond\nThird","durationSec":5,"emulator":true})
    }
    fn message(app: &CompanionSession, sid: u8) -> (Vec<TransportEffect>, Vec<u8>) {
        let effects = app.drain_effects();
        let mut decoder = g2::G2Reassembler::default();
        let mut packets = effects
            .iter()
            .filter_map(|e| decoder.feed(&e.data, None))
            .collect::<Vec<_>>();
        assert_eq!(packets.len(), 1);
        let packet = packets.pop().unwrap();
        assert!(packet.crc_ok);
        assert_eq!(packet.sid, sid);
        (effects, packet.payload)
    }
    fn inbound(app: &CompanionSession, sid: u8, data: &[u8], now: i64) {
        for frame in g2::encode_frame(data, sid, 0, 247, 12, 2, 1) {
            app.receive_notification(
                DeviceRole::G2Right,
                1,
                if sid == 0xe0 {
                    G2_NOTIFY
                } else {
                    G2_FILE_NOTIFY
                }
                .into(),
                frame,
                now,
            )
            .unwrap();
        }
    }
    fn ack_page(app: &CompanionSession, code: i64) {
        let (_, page) = message(app, 0xe0);
        let magic = wire::parse_evenhub(&page)["magic"].as_i64().unwrap();
        inbound(
            app,
            0xe0,
            &wire::evenhub_ack(1, magic, 4, code, None).unwrap(),
            10,
        );
    }
    #[test]
    fn local_record_does_not_imply_firmware_delivery() {
        let app = CompanionSession::new();
        send(&app, sample()).unwrap();
        assert_eq!(app.snapshot().notification_status, "saved");
        assert!(app.drain_effects().is_empty());
        let app = ready();
        let mut p = sample();
        p["autoDisplay"] = json!(false);
        send(&app, p).unwrap();
        assert!(app.drain_effects().is_empty());
        assert!(send(&app, json!({"id":1,"timeMs":2,"title":"  ","message":" "})).is_err());
        assert!(send(&app, json!({"id":1,"timeMs":i64::MAX,"title":"Test"})).is_err());
        assert_eq!(limited(" a🥕 ", 2), "a");
    }
    #[test]
    fn a_notification_replaces_the_page_of_another_feature() {
        let app = ready();
        app.inner.lock().unwrap().hub.page_open = true;
        send(&app, sample()).unwrap();
        let (writes, close) = message(&app, 0xe0);
        let close = wire::parse_evenhub(&close);
        assert_eq!(close["cmd"], 9);
        finish(&app, writes);
        let ack = wire::evenhub_ack(10, close["magic"].as_i64().unwrap(), 12, 10, None).unwrap();
        inbound(&app, 0xe0, &ack, 20);
        assert!(app.drain_effects().is_empty(), "the old page is leaving");
        inbound(
            &app,
            0xe0,
            &[8, 2, 0x6a, 7, 0x1a, 5, 8, 7, 0x28, 0x90, 0x4e],
            30,
        );
        ack_page(&app, 0);
        for _ in 0..2 {
            let (writes, _) = message(&app, 0xe0);
            finish(&app, writes);
        }
        assert_eq!(app.snapshot().notification_id, Some(88));
        assert_eq!(app.snapshot().action.phase, crate::ActionPhase::Confirmed);
    }
    #[test]
    fn a_notification_sent_while_the_last_one_closes_opens_after_it_has_left() {
        let app = ready();
        send(&app, sample()).unwrap();
        ack_page(&app, 0);
        for _ in 0..2 {
            let (writes, _) = message(&app, 0xe0);
            finish(&app, writes);
        }
        app.perform_action(
            "action.tools.dismiss-notification".into(),
            r#"{"id":88}"#.into(),
        )
        .unwrap();
        let (writes, close) = message(&app, 0xe0);
        let close = wire::parse_evenhub(&close);
        assert_eq!(close["cmd"], 9);

        let mut next = sample();
        next["id"] = json!(89);
        send(&app, next).unwrap();
        assert!(app.drain_effects().is_empty());
        assert_eq!(app.snapshot().action.phase, crate::ActionPhase::Pending);
        finish(&app, writes);
        let ack = wire::evenhub_ack(10, close["magic"].as_i64().unwrap(), 12, 10, None).unwrap();
        inbound(&app, 0xe0, &ack, 20);
        assert!(app.drain_effects().is_empty());

        inbound(
            &app,
            0xe0,
            &[8, 2, 0x6a, 7, 0x1a, 5, 8, 7, 0x28, 0x90, 0x4e],
            30,
        );
        assert_eq!(app.snapshot().notification_id, Some(89));
        ack_page(&app, 0);
        assert_eq!(app.snapshot().action.phase, crate::ActionPhase::Confirmed);
    }
    #[test]
    fn emulator_overlay_only_opens_after_ack_and_expires() {
        let app = ready();
        send(&app, sample()).unwrap();
        assert_eq!(app.snapshot().notification_status, "overlayPending");
        assert_eq!(app.snapshot().notification_id, Some(88));
        ack_page(&app, 0);
        for _ in 0..2 {
            let (writes, update) = message(&app, 0xe0);
            assert_eq!(wire::parse_evenhub(&update)["cmd"], 5);
            finish(&app, writes);
        }
        assert_eq!(app.snapshot().notification_status, "overlay");
        app.perform_action(
            "action.tools.dismiss-notification".into(),
            r#"{"id":89}"#.into(),
        )
        .unwrap();
        app.tick(2500).unwrap();
        assert!(app.drain_effects().is_empty());
        app.tick(5010).unwrap();
        let mut decoder = g2::G2Reassembler::default();
        let cmds: Vec<_> = app
            .drain_effects()
            .iter()
            .filter_map(|e| decoder.feed(&e.data, None))
            .map(|m| wire::parse_evenhub(&m.payload)["cmd"].clone())
            .collect();
        assert!(cmds.contains(&json!(9)), "{cmds:?}");
        assert_eq!(app.snapshot().notification_status, "dismissed");
    }
    #[test]
    fn dismiss_during_startup_closes_only_matching_page() {
        let app = ready();
        send(&app, sample()).unwrap();
        app.perform_action(
            "action.tools.clear-recent-notifications".into(),
            "{}".into(),
        )
        .unwrap();
        ack_page(&app, 0);
        let (_, close) = message(&app, 0xe0);
        assert_eq!(wire::parse_evenhub(&close)["cmd"], 9);
        assert_eq!(app.snapshot().notification_status, "dismissed");
    }
    fn finish(app: &CompanionSession, effects: Vec<TransportEffect>) {
        for e in effects {
            app.report_effect_result(e.effect_id, 1, None).unwrap()
        }
    }
    fn upload(app: &CompanionSession, file_type: u8) -> Vec<u8> {
        let (start, header) = message(app, 0xc4);
        assert_eq!(header[1], file_type);
        finish(app, start);
        inbound(app, 0xc4, &[0, 0], 10);
        let (header, body) = message(app, 0xc4);
        assert_eq!(body, [1]);
        finish(app, header);
        let (chunks, data) = message(app, 0xc5);
        finish(app, chunks);
        inbound(app, 0xc5, &[1, 0], 12);
        app.tick(22).unwrap();
        let (check, body) = message(app, 0xc4);
        assert_eq!(body, [2]);
        finish(app, check);
        assert_eq!(app.snapshot().notification_status, "sending");
        inbound(app, 0xc4, &[2, 0], 20);
        data
    }
    #[test]
    fn add_unknown_app_before_sending_and_require_both_file_confirmations() {
        let app = ready();
        let mut p = sample();
        p["emulator"] = json!(false);
        p["appId"] = json!("com.example.chat");
        send(&app, p).unwrap();
        let apps = wire::parse_whitelist_json(upload(&app, 0)).unwrap();
        assert_eq!(apps["app"]["list"][6]["id"], "com.example.chat");
        let notification = wire::parse_notification_json(upload(&app, 1)).unwrap();
        assert_eq!(notification["display_name"], "Chat");
        assert_eq!(notification["message"], "First|Second|Third");
        assert_eq!(notification["date"], "20251206T054843");
        assert_eq!(app.snapshot().notification_status, "sent");
    }
    #[test]
    fn notification_magic_is_reserved_through_counter_wrap() {
        let app = ready();
        app.perform_action(
            "action.glassapps.g2-set-whitelist-disabled".into(),
            r#"{"disabled":true}"#.into(),
        )
        .unwrap();
        let reserved = app
            .inner
            .lock()
            .unwrap()
            .notification_reserved_magic()
            .unwrap();
        let (effects, _) = message(&app, 4);
        {
            let mut state = app.inner.lock().unwrap();
            assert!((0..510).all(|_| state.next_magic().unwrap() != reserved));
        }
        finish(&app, effects);
        inbound(
            &app,
            4,
            &wire::notification_comm_response(reserved.into(), 3, 0),
            10,
        );
        let mut state = app.inner.lock().unwrap();
        assert_eq!(state.notification_reserved_magic(), None);
        assert!((0..255).any(|_| state.next_magic().unwrap() == reserved));
    }
    #[test]
    fn file_rejection_falls_back_to_overlay_and_rejected_page_is_a_failure() {
        let app = ready();
        let mut p = sample();
        p["emulator"] = json!(false);
        send(&app, p).unwrap();
        let (start, header) = message(&app, 0xc4);
        assert_eq!(header[1], 1);
        finish(&app, start);
        for attempt in 0..3 {
            if attempt > 0 {
                app.tick(4 + attempt * 60).unwrap();
                assert!(app.drain_effects().is_empty());
                app.tick(5 + attempt * 60).unwrap();
                let (retry, data) = message(&app, 0xc4);
                assert_eq!(data, header);
                finish(&app, retry);
            }
            inbound(&app, 0xc4, &[0, 7], 5 + attempt * 60);
        }
        assert_eq!(app.snapshot().notification_status, "overlayPending");
        ack_page(&app, 1);
        assert_eq!(app.snapshot().notification_status, "failed");
        assert!(!app.snapshot().hub_page_open);
    }
}
