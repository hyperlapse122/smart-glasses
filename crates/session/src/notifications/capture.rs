use super::*;
use crate::CompanionSession;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const DEFAULT_SELF: &str = "dev.h82.evenrealities.example";
const IGNORED: &[&str] = &[
    "android",
    "com.android.systemui",
    "com.google.android.as",
    "com.android.vending",
    "com.oddrealities.example",
];
const PENDING_LIMIT: usize = 64;
const RECENT_LIMIT: usize = 12;

pub(super) fn dnd_blocks(avoid_disturb: bool, filter: Option<i64>) -> bool {
    avoid_disturb && filter.is_some_and(|filter| filter != 1)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Prefs {
    pub(super) enabled: bool,
    pub(super) auto_display: bool,
    pub(super) avoid_disturb: bool,
    pub(super) duration_sec: i64,
    forward_incoming: bool,
    pub(super) emulator: bool,
}

impl Prefs {
    fn with_changes(&self, input: &Value) -> Result<Self> {
        if !input.is_object() {
            return Err(invalid("Expected notification preferences"));
        }
        let preference = |key: &str, default| match input.get(key) {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| invalid("Notification preferences must be booleans")),
            None => Ok(default),
        };
        Ok(Prefs {
            enabled: preference("enabled", self.enabled)?,
            auto_display: preference("autoDisplay", self.auto_display)?,
            avoid_disturb: preference("avoidDisturb", self.avoid_disturb)?,
            forward_incoming: preference("forwardIncoming", self.forward_incoming)?,
            emulator: preference("emulator", self.emulator)?,
            duration_sec: input
                .get("durationSec")
                .map_or(self.duration_sec, settings::duration),
        })
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_display: true,
            avoid_disturb: false,
            duration_sec: 8,
            forward_incoming: false,
            emulator: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capture {
    #[serde(rename = "type")]
    kind: CaptureKind,
    sequence: u64,
    key: String,
    #[serde(default)]
    package_name: String,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    subtitle: String,
    #[serde(default)]
    message: String,
    time_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaptureKind {
    Posted,
    Removed,
}

#[derive(Debug)]
struct CapturedText {
    key: String,
    title: String,
    message: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Recent {
    id: i64,
    time_ms: i64,
    app_name: String,
    title: String,
    message: String,
    #[serde(skip)]
    capture: Option<CapturedText>,
    #[serde(skip)]
    retry_allowed: bool,
}

#[derive(Debug)]
pub(super) struct Policy {
    pub(super) prefs: Prefs,
    pub(super) apps: Value,
    pub(super) pending_apps: Option<Value>,
    pub(super) dnd_filter: Option<i64>,
    access: Value,
    recent: VecDeque<Recent>,
    next_id: i64,
    owner: u64,
    listening: bool,
    cursor: u64,
    own_package: String,
    extra_ignored: HashSet<String>,
    buffered: Option<Vec<Capture>>,
    next_capture: Option<Capture>,
    queue: VecDeque<Capture>,
    processed: u64,
    dropped: u64,
    settings_dirty: Option<settings::PushMode>,
}

fn whitelist_apps(bytes: &[u8]) -> Value {
    serde_json::from_slice::<Value>(bytes).expect("valid whitelist JSON")["app"]["list"].clone()
}

fn default_apps() -> Value {
    whitelist_apps(&whitelist(&json!({})).expect("valid default whitelist"))
}

fn unavailable(reason: &str) -> Value {
    json!({"supported":false,"available":false,"accessGranted":false,"permissionGranted":false,"reason":reason})
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            prefs: Prefs::default(),
            apps: default_apps(),
            pending_apps: None,
            dnd_filter: None,
            access: unavailable("module_unavailable"),
            recent: VecDeque::new(),
            next_id: 0,
            owner: 0,
            listening: false,
            cursor: 0,
            own_package: DEFAULT_SELF.into(),
            extra_ignored: HashSet::new(),
            buffered: None,
            next_capture: None,
            queue: VecDeque::new(),
            processed: 0,
            dropped: 0,
            settings_dirty: None,
        }
    }
}

impl Policy {
    fn replace_apps(&mut self, apps: Value) {
        self.apps = apps;
        self.pending_apps = None;
    }

    fn app_lists(&mut self) -> impl Iterator<Item = &mut Vec<Value>> {
        std::iter::once(&mut self.apps)
            .chain(&mut self.pending_apps)
            .map(|apps| apps.as_array_mut().expect("normalized app list"))
    }

    fn add_app(&mut self, id: &str, name: &str) -> Result<bool> {
        let missing = |apps: &[Value]| !apps.iter().any(|app| app["id"] == id);
        if self
            .app_lists()
            .any(|apps| apps.len() >= 60 && missing(apps))
        {
            return Err(invalid("Whitelist limit of 60 reached"));
        }
        let mut changed = false;
        for apps in self.app_lists().filter(|apps| missing(apps)) {
            apps.push(json!({"id": id, "name": if name.is_empty() { id } else { name }}));
            changed = true;
        }
        Ok(changed)
    }

    fn remove_app(&mut self, id: &str) -> bool {
        let mut changed = false;
        for apps in self.app_lists() {
            let before = apps.len();
            apps.retain(|app| app["id"] != id);
            changed |= before != apps.len();
        }
        changed
    }

    pub(super) fn record(
        &mut self,
        id: i64,
        time_ms: i64,
        app_name: &str,
        title: &str,
        message: &str,
    ) {
        if id <= i64::from(u32::MAX) {
            self.next_id = self.next_id.max(id);
        }
        self.recent.retain(|record| record.id != id);
        self.recent.push_front(Recent {
            id,
            time_ms,
            app_name: app_name.into(),
            title: title.into(),
            message: message.into(),
            capture: None,
            retry_allowed: false,
        });
        self.recent.truncate(RECENT_LIMIT);
    }

    pub(super) fn clear_pending(&mut self) {
        self.next_capture = None;
        self.queue.clear();
    }

    pub(super) fn interrupt_g2_work(&mut self) {
        self.clear_pending();
        self.settings_dirty = None;
        self.pending_apps = None;
    }

    pub(super) fn allow_retry(&mut self, id: Option<i64>) {
        if let Some(record) = self.recent.iter_mut().find(|record| Some(record.id) == id) {
            record.retry_allowed = true;
        }
    }

    pub(super) fn dismiss(&mut self, id: Option<i64>) {
        self.recent
            .retain(|record| id.is_some_and(|id| record.id != id));
    }

    fn capture_enabled(&self) -> bool {
        self.listening && self.prefs.enabled && self.prefs.forward_incoming
    }

    fn listener_enabled(&self) -> bool {
        self.access["supported"] == true
            && self.access["available"] == true
            && self.access["accessGranted"] == true
    }

    fn ingest(&mut self, mut batch: Vec<Capture>) {
        batch.sort_by_key(|event| event.sequence);
        for event in batch {
            if event.sequence <= self.cursor {
                continue;
            }
            self.cursor = event.sequence;
            if self.next_capture.is_none() {
                self.next_capture = Some(event);
                continue;
            }
            if self.queue.len() == PENDING_LIMIT {
                self.queue.pop_front();
                self.dropped += 1;
            }
            self.queue.push_back(event);
        }
    }
}

impl State {
    pub(super) fn notification_policy_action(&mut self, action: &str, input: &Value) -> Result<()> {
        if !input.is_object() {
            return Err(invalid("Expected notification preferences"));
        }
        let policy = &mut self.delivery.policy;
        let push = if action == "action.tools.update-notification-prefs" {
            policy.prefs = policy.prefs.with_changes(input)?;
            self.delivery.feedback = Some("Notification settings saved".into());
            policy.settings_dirty.unwrap_or(settings::PushMode::Changed)
        } else {
            match action {
                "action.tools.g2-reset-whitelist-apps" => {
                    policy.replace_apps(default_apps());
                    self.delivery.feedback = Some("Whitelist reset to defaults".into());
                }
                "action.tools.g2-remove-whitelist-app" | "action.tools.g2-add-whitelist-app" => {
                    let id = input["appId"].as_str().unwrap_or("").trim();
                    if id.is_empty() {
                        return Err(invalid("Enter an app ID"));
                    }
                    if action == "action.tools.g2-remove-whitelist-app" {
                        if !policy.remove_app(id) {
                            return Ok(());
                        }
                        self.delivery.feedback = Some(format!("Whitelist app removed: {id}"));
                    } else {
                        let name = input["appName"].as_str().unwrap_or("").trim();
                        if !policy.add_app(id, name)? {
                            return Ok(());
                        }
                        self.delivery.feedback = Some(format!("Whitelist app added: {id}"));
                    }
                }
                _ => unreachable!(),
            }
            settings::PushMode::Full
        };
        policy.settings_dirty = (self.links[0].snapshot.phase == LinkPhase::Ready).then_some(push);
        Ok(())
    }

    pub(super) fn pump_notification_policy(&mut self) -> Result<()> {
        if !self.notification_g2_busy()
            && self.links[0].snapshot.phase == LinkPhase::Ready
            && let Some(mode) = self.delivery.policy.settings_dirty
        {
            let mut input = serde_json::to_value(&self.delivery.policy.prefs).unwrap();
            input["apps"] = self.delivery.policy.apps.clone();
            self.push_notification_settings(&input, mode)?;
            self.delivery.policy.settings_dirty = None;
        }
        self.pump_captures()
    }

    fn pump_captures(&mut self) -> Result<()> {
        while !self.notification_g2_busy() {
            let policy = &mut self.delivery.policy;
            let Some(event) = policy.next_capture.take() else {
                break;
            };
            policy.next_capture = policy.queue.pop_front();
            policy.processed += 1;
            self.process_capture(event)?;
        }
        Ok(())
    }

    fn process_capture(&mut self, event: Capture) -> Result<()> {
        let old = self.delivery.policy.recent.iter().find(|record| {
            record
                .capture
                .as_ref()
                .is_some_and(|text| text.key == event.key)
        });
        let old_id = old.map(|record| record.id);
        if matches!(event.kind, CaptureKind::Removed) {
            if let Some(id) = old_id {
                self.dismiss_notification(Some(id))?;
            }
            return Ok(());
        }
        let policy = &self.delivery.policy;
        if !policy.capture_enabled()
            || event.package_name.is_empty()
            || event.package_name == policy.own_package
            || IGNORED.contains(&event.package_name.as_str())
            || policy.extra_ignored.contains(&event.package_name)
            || (event.title.trim().is_empty() && event.message.trim().is_empty())
        {
            return Ok(());
        }
        if dnd_blocks(policy.prefs.avoid_disturb, policy.dnd_filter) {
            self.delivery.feedback = Some("Do not disturb blocked this notification".into());
            return Ok(());
        }
        let Some(time) = event
            .time_ms
            .filter(|time| time.unsigned_abs() <= 8_640_000_000_000_000)
        else {
            self.delivery.feedback = Some("timeMs must be a valid epoch timestamp".into());
            return Ok(());
        };
        if let Some(old) = old
            && old
                .capture
                .as_ref()
                .is_some_and(|text| text.title == event.title && text.message == event.message)
            && !old.retry_allowed
        {
            return Ok(());
        }
        let policy = &mut self.delivery.policy;
        let mut id = policy.next_id;
        loop {
            id = (id % i64::from(u32::MAX)) + 1;
            if !policy.recent.iter().any(|entry| entry.id == id) && self.delivery.id != Some(id) {
                break;
            }
        }
        policy.next_id = id;
        let name = if event.app_name.trim().is_empty() {
            &event.package_name
        } else {
            &event.app_name
        };
        let input = json!({"id":id,"timeMs":time,"appId":event.package_name,"appName":name,
            "title":event.title,"subtitle":event.subtitle,"message":event.message});
        self.notification_action("action.tools.send-sample-notification", &input)?;
        let policy = &mut self.delivery.policy;
        if let Some(record) = policy.recent.front_mut().filter(|record| record.id == id) {
            record.capture = Some(CapturedText {
                key: event.key,
                title: event.title,
                message: event.message,
            });
            if let Some(old_id) = old_id {
                policy.dismiss(Some(old_id));
            }
        }
        Ok(())
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Capture hosts own OS permissions and retain acknowledged native events across SDK sessions.
    /// Begin returns an owner token. Live and drained batches use that token and a native sequence.
    /// Persist the returned capture cursor in the native queue before replacing the host owner.
    pub fn notification_host_event(
        &self,
        operation: String,
        payload_json: String,
    ) -> Result<String> {
        let input: Value =
            serde_json::from_str(&payload_json).map_err(|e| invalid(&e.to_string()))?;
        let mut s = self.inner.lock().unwrap();
        if s.closed {
            return Ok(json!({"captureEnabled":false}).to_string());
        }
        let policy = &mut s.delivery.policy;
        if operation == "begin" {
            // Restoring persisted preferences must not start a service-4 write
            // or occupy the command queue before the user's first action.
            let prefs = input
                .get("preferences")
                .map(|v| policy.prefs.with_changes(v))
                .transpose()?;
            let apps = input
                .get("whitelistApps")
                .map(|apps| whitelist(&json!({ "apps": apps })))
                .transpose()?
                .map(|bytes| whitelist_apps(&bytes));
            let disabled = input
                .get("whitelistDisabled")
                .map(|value| {
                    value
                        .as_bool()
                        .ok_or_else(|| invalid("whitelistDisabled must be a boolean"))
                })
                .transpose()?;
            let restored = if policy.owner == 0 {
                input
                    .get("recentNotifications")
                    .cloned()
                    .map(serde_json::from_value::<Vec<Recent>>)
                    .transpose()
                    .map_err(|err| invalid(&err.to_string()))?
            } else {
                None
            };
            let ignored = input
                .get("ignoredPackages")
                .cloned()
                .unwrap_or_else(|| json!([]));
            policy.extra_ignored =
                serde_json::from_value(ignored).map_err(|err| invalid(&err.to_string()))?;
            if let Some(restored) = restored {
                let mut ids: HashSet<_> = policy.recent.iter().map(|record| record.id).collect();
                for record in restored {
                    if policy.recent.len() == RECENT_LIMIT {
                        break;
                    }
                    if record.id > 0
                        && record.time_ms.unsigned_abs() <= 8_640_000_000_000_000
                        && ids.insert(record.id)
                    {
                        if record.id <= i64::from(u32::MAX) {
                            policy.next_id = policy.next_id.max(record.id);
                        }
                        policy.recent.push_back(record);
                    }
                }
            }
            if policy.owner == 0
                && let Some(id) = input["lastNotificationId"].as_i64()
                && (1..=i64::from(u32::MAX)).contains(&id)
            {
                policy.next_id = id;
            }
            policy.own_package = input["ownPackageId"]
                .as_str()
                .unwrap_or(DEFAULT_SELF)
                .to_owned();
            if let Some(prefs) = prefs {
                policy.prefs = prefs;
            }
            if let Some(apps) = apps {
                policy.replace_apps(apps);
            }
            policy.owner = policy.owner.wrapping_add(1).max(1);
            policy.listening = true;
            policy.cursor = policy
                .cursor
                .max(input["acknowledgedSequence"].as_u64().unwrap_or(0));
            policy.buffered = Some(Vec::new());
            if let Some(disabled) = disabled {
                s.delivery.whitelist_disabled = disabled;
            }
        } else if policy.listening && input["owner"].as_u64() == Some(policy.owner) {
            match operation.as_str() {
                "dispose" => {
                    policy.listening = false;
                    policy.buffered = None;
                    policy.clear_pending();
                }
                "live" | "drained" => {
                    let mut batch: Vec<Capture> = serde_json::from_value(input["events"].clone())
                        .map_err(|err| invalid(&err.to_string()))?;
                    if operation == "drained" {
                        if let Some(live) = policy.buffered.take() {
                            batch.extend(live);
                        }
                        policy.ingest(batch);
                    } else if let Some(live) = policy.buffered.as_mut() {
                        live.append(&mut batch);
                    } else {
                        policy.ingest(batch);
                    }
                }
                "access" | "permission" => {
                    let status = &input["status"];
                    policy.access = if input["nativeError"] == true {
                        unavailable("native_error")
                    } else if status.is_object() {
                        json!({
                            "supported":status["supported"] == true,
                            "available":status["available"] == true,
                            "accessGranted":status["accessGranted"] == true,
                            "permissionGranted":status["permissionGranted"] == true,
                            "reason":status["reason"].as_str()
                        })
                    } else {
                        unavailable("module_unavailable")
                    };
                    policy.dnd_filter = input["dndFilter"].as_i64();
                    if operation == "permission" {
                        s.delivery.feedback = Some(
                            if policy.access["permissionGranted"] == true {
                                "Notification permission granted"
                            } else {
                                "Notification permission unavailable or denied"
                            }
                            .into(),
                        );
                    }
                }
                "settings" => {
                    s.delivery.feedback = Some(if input["ok"] == true {
                        "Opened notification access settings".into()
                    } else {
                        format!(
                            "Notification access settings unavailable: {}",
                            input["reason"].as_str().unwrap_or("module_unavailable")
                        )
                    });
                }
                _ => return Err(invalid("Unknown notification host event")),
            }
        }
        Ok(s.notification_state().to_string())
    }

    /// Read notification preferences, native access, recent records and file transfer status.
    pub fn notification_snapshot_json(&self) -> String {
        self.inner.lock().unwrap().notification_state().to_string()
    }
}

impl State {
    fn notification_state(&self) -> Value {
        let delivery = &self.delivery;
        let policy = &delivery.policy;
        json!({
            "owner":policy.owner,
            "captureEnabled":!self.closed && policy.capture_enabled(),
            "captureCursor":policy.cursor,
            "lastNotificationId":policy.next_id,
            "listenerEnabled":policy.listener_enabled(),
            "notificationAccess":policy.access,
            "dndFilter":policy.dnd_filter,
            "notificationPrefs":policy.prefs,
            "whitelistApps":policy.apps,
            "whitelistDisabled":delivery.whitelist_disabled,
            "whitelistCrc":delivery.whitelist_crc,
            "whitelistStatus":delivery.whitelist_check,
            "notificationQueue":{"pending":policy.queue.len(),"processed":policy.processed,"dropped":policy.dropped},
            "recentNotifications":policy.recent,
            "settingsError":delivery.settings_error,
            "feedback":delivery.feedback,
            "fileService":self.efs.as_ref().map(EfsUpload::status_json).or_else(|| delivery.efs_status.clone()),
        })
    }
}
