//! Mobile Dashboard layout and the acknowledged DashboardExt transfer.
//! A push may arrive before its corresponding request has been acknowledged.
use super::{
    DeviceRole, LinkPhase, Result, SdkError, State, get_bytes, get_varint, package, parse_fields,
    put_bytes, put_int, required_bool, required_u64,
};
pub mod layout;
use even_protocol::g2::services as wire;
use layout::{DashboardLayout, DashboardWidget, encode_dashboard_layout};
use serde_json::Value;

const EXT: u8 = 31;
const FRAGMENT: usize = 4094;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DashboardSnapshot {
    pub pos: u8,
    pub widgets: Vec<u8>,
    pub phase: String,
    pub progress: u8,
    pub hash: String,
    pub file_size: u32,
    pub file_exists: Option<bool>,
    pub error: Option<String>,
}
impl Default for DashboardSnapshot {
    fn default() -> Self {
        Self {
            pos: 0,
            widgets: vec![0, 2, 3, 4, 6],
            phase: "idle".into(),
            progress: 0,
            hash: String::new(),
            file_size: 0,
            file_exists: None,
            error: None,
        }
    }
}
#[derive(Debug, Default)]
pub(super) struct Dashboard {
    pub(super) view: DashboardSnapshot,
    widget: DashboardWidget,
    transfer: Option<Transfer>,
}
impl Dashboard {
    pub(super) fn busy(&self) -> bool {
        self.transfer.is_some()
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Wait {
    Info,
    Upgrade,
    Start,
    Fragment,
    Update,
}
#[derive(Debug)]
struct Transfer {
    waiting: Wait,
    magic: u8,
    due: i64,
    session: i64,
    bytes: Vec<u8>,
    index: usize,
    attempts: u8,
    started: bool,
}
fn invalid(msg: &str) -> SdkError {
    SdkError::InvalidInput { detail: msg.into() }
}
fn wrap(field: u64, data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    put_bytes(&mut out, field, data);
    out
}

impl Dashboard {
    pub(super) fn reserved_magic(&self) -> Option<u8> {
        self.transfer
            .as_ref()
            .filter(|tx| matches!(tx.waiting, Wait::Info | Wait::Upgrade | Wait::Fragment))
            .map(|tx| tx.magic)
    }

    fn current_layout(&self) -> DashboardLayout {
        let user_ext_cfg = self
            .view
            .widgets
            .iter()
            .position(|&v| v == 7)
            .map(|index| DashboardWidget {
                widget_position_index: index as u32,
                ..self.widget.clone()
            })
            .into_iter()
            .collect();
        DashboardLayout {
            pos: Some(self.view.pos),
            widget_seq: self.view.widgets.clone(),
            user_ext_cfg,
            ..DashboardLayout::default()
        }
    }

    fn preview(&mut self, custom: Option<&Value>) -> Result<Vec<u8>> {
        let layout = match custom {
            Some(file) => serde_json::from_value(file.clone())
                .map_err(|e| invalid(&format!("Invalid Dashboard layout ({e})")))?,
            None => self.current_layout(),
        };
        let file = encode_dashboard_layout(layout);
        self.view.hash = file.hash;
        self.view.file_size = file.bytes.len() as u32;
        self.view.progress = 0;
        if let Some(reason) = file.rejection {
            self.fail(&reason);
            return Err(invalid(&reason));
        }
        self.view.phase = "preview".into();
        self.view.error = None;
        Ok(file.bytes)
    }
    fn edit(&mut self, action: &str, p: &Value) -> Result<()> {
        match action {
            "set-pos" => {
                self.view.pos = p["pos"]
                    .as_i64()
                    .ok_or_else(|| invalid("pos is required"))?
                    .clamp(0, 2) as u8
            }
            "toggle-widget" | "move-widget" => {
                let id = required_u64(p, "seq", 7)? as u8;
                if id == 5 {
                    return Err(invalid("Unsupported widget"));
                }
                let items = &mut self.view.widgets;
                let at = items.iter().position(|&v| v == id);
                if action == "toggle-widget" {
                    if let Some(i) = at {
                        items.remove(i);
                    } else {
                        items.push(id);
                    }
                } else if let Some(i) = at {
                    let dest = if required_bool(p, "forward")? {
                        i.saturating_sub(1)
                    } else {
                        (i + 1).min(items.len() - 1)
                    };
                    items.swap(i, dest);
                }
            }
            "set-user-ext" => {
                let name = p["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Custom widget")
                    .chars()
                    .take(120)
                    .collect();
                let int = |key: &str, default: i32| {
                    p[key]
                        .as_i64()
                        .and_then(|v| i32::try_from(v).ok())
                        .unwrap_or(default)
                };
                self.widget = DashboardWidget {
                    name,
                    mini: p["mini"].as_bool().unwrap_or(true),
                    layout_x: int("layoutX", 0),
                    layout_y: int("layoutY", 0),
                    layout_height: int("layoutHeight", 32).max(0) as u32,
                    layout_length: int("layoutLength", 144).max(0) as u32,
                    ..DashboardWidget::default()
                };
            }
            _ => return Err(invalid("Unknown Dashboard layout change")),
        }
        self.view.phase = "edited".into();
        self.view.progress = 0;
        self.view.error = None;
        self.view.hash.clear();
        self.view.file_size = 0;
        Ok(())
    }
    fn fail(&mut self, reason: &str) {
        self.view.phase = "failed".into();
        self.view.error = Some(reason.into());
        self.transfer = None;
    }
    pub(super) fn disconnect(&mut self) {
        if self.transfer.is_some() {
            self.fail("Connection closed during Dashboard operation");
        }
    }
}

pub(super) fn handles(id: &str) -> bool {
    id.starts_with("action.glassapps.g2-dashboard-ext-")
        || matches!(
            id.strip_prefix("action.glassapps.g2-"),
            Some(
                "push-dashboard-demo"
                    | "request-dashboard-ext-info"
                    | "preview-dashboard-ext-layout"
                    | "upload-dashboard-ext-layout"
            )
        )
}

impl State {
    fn dashboard_demo(&mut self) -> Result<()> {
        let mut weather = vec![13];
        weather.extend(22.0_f32.to_le_bytes());
        put_int(&mut weather, 2, 1);
        put_int(&mut weather, 3, 1);
        if self.unix_sec != 0 {
            put_int(&mut weather, 4, self.unix_sec as u64);
        }
        put_bytes(&mut weather, 5, b"Sunny");
        put_int(&mut weather, 6, 0);
        put_int(&mut weather, 8, 0);
        let mut schedule = vec![];
        let calendar = [
            ("Design review", "Meeting room A", "10:00-11:00"),
            ("Lunch walk", "Park", "12:30-13:00"),
            ("Development meeting", "Online", "15:00-16:00"),
        ];
        put_int(&mut schedule, 1, calendar.len() as u64);
        put_int(&mut schedule, 2, calendar.len() as u64);
        for (index, (title, location, time)) in calendar.iter().enumerate() {
            let id = (index + 1) as u64;
            let mut item = vec![];
            put_int(&mut item, 1, id);
            put_bytes(&mut item, 2, title.as_bytes());
            put_bytes(&mut item, 3, location.as_bytes());
            put_bytes(&mut item, 4, time.as_bytes());
            put_int(&mut item, 5, self.unix_sec as u64 + 3600 * id);
            put_bytes(&mut schedule, 3, &item);
        }
        for (id, content) in [
            (1, wrap(1, &wrap(1, &weather))),
            (2, wrap(2, &wrap(3, &schedule))),
        ] {
            let mut body = vec![];
            put_int(&mut body, 1, id);
            put_bytes(&mut body, 3, &content);
            let data = package(4, self.next_magic()?, 4, &body);
            self.write_g2(DeviceRole::G2Right, 1, data, true)?;
        }
        Ok(())
    }
    pub(super) fn dashboard_action(&mut self, id: &str, p: &Value) -> Result<()> {
        let key = id
            .strip_prefix("action.glassapps.g2-")
            .ok_or_else(|| invalid("Unknown Dashboard action"))?;
        if self.dashboard.transfer.is_some() {
            return Err(SdkError::InvalidState {
                detail: "Dashboard operation pending".into(),
            });
        }
        if let Some(edit) = key.strip_prefix("dashboard-ext-") {
            return self.dashboard.edit(edit, p);
        }
        if key == "preview-dashboard-ext-layout" {
            return self.dashboard.preview(p.get("layout")).map(drop);
        }
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || self.ota.is_some()
            || self.efs.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "Dashboard requires a ready right lens".into(),
            });
        }
        if key == "push-dashboard-demo" {
            return self.dashboard_demo();
        }
        let info = key == "request-dashboard-ext-info";
        let bytes = if info {
            vec![]
        } else {
            self.dashboard.preview(p.get("layout"))?
        };
        let now = self.now_clock.unwrap_or_default();
        let session = if p.get("sessionId").is_some() {
            required_u64(p, "sessionId", 127)? as i64
        } else {
            (now.div_euclid(16) & 127).max(1)
        };
        if session == 0 {
            return Err(invalid("Invalid transfer session"));
        }
        let tx = Transfer {
            bytes,
            waiting: if info { Wait::Info } else { Wait::Upgrade },
            magic: 0,
            due: 0,
            session,
            index: 0,
            attempts: 0,
            started: false,
        };
        self.dashboard.view.progress = 0;
        self.dashboard.view.error = None;
        self.dashboard_step(tx, now)
    }
    fn dashboard_step(&mut self, mut tx: Transfer, now: i64) -> Result<()> {
        tx.due = now.saturating_add(6000);
        self.dashboard.view.phase = match tx.waiting {
            Wait::Info => "info",
            Wait::Upgrade => "upgrade",
            Wait::Start => "waitingForStart",
            Wait::Fragment => "sending",
            Wait::Update => "waitingForUpdate",
        }
        .into();
        if matches!(tx.waiting, Wait::Info | Wait::Upgrade | Wait::Fragment) {
            tx.magic = self.next_magic()?;
            tx.attempts += 1;
            let magic = tx.magic.into();
            let data = match tx.waiting {
                Wait::Info => wire::dashboard_ext_request_info(magic, 1),
                Wait::Upgrade => wire::dashboard_ext_request_upgrade(magic, 0),
                _ => {
                    let start = tx.index * FRAGMENT;
                    let part = &tx.bytes[start..tx.bytes.len().min(start + FRAGMENT)];
                    wire::dashboard_ext_send_file(
                        magic,
                        tx.session,
                        tx.bytes.len() as i64,
                        tx.index as i64,
                        part,
                        0,
                        Some(FRAGMENT as i64),
                    )
                }
            };
            if let Err(err) = self.write_g2(DeviceRole::G2Right, EXT, data, true) {
                self.dashboard.fail("Cannot send Dashboard packet");
                return Err(err);
            }
        }
        self.dashboard.transfer = Some(tx);
        Ok(())
    }
    pub(super) fn dashboard_deadline(&self) -> Option<i64> {
        self.dashboard.transfer.as_ref().map(|tx| tx.due)
    }
    pub(super) fn tick_dashboard(&mut self, now: i64) -> Result<()> {
        if let Some(tx) = self.dashboard.transfer.as_ref()
            && now >= tx.due
        {
            if tx.waiting == Wait::Fragment && tx.attempts < 3 {
                let tx = self.dashboard.transfer.take().unwrap();
                return self.dashboard_step(tx, now);
            }
            self.dashboard
                .fail("Timed out waiting for Dashboard response");
        }
        Ok(())
    }
    pub(super) fn dashboard_inbound(&mut self, data: &[u8], now: i64) -> Result<()> {
        let result = self.accept_dashboard(data, now);
        if result.is_err() {
            self.dashboard
                .fail("malformed_ack: invalid Dashboard packet");
        }
        result
    }
    fn accept_dashboard(&mut self, data: &[u8], now: i64) -> Result<()> {
        let fields = parse_fields(data)?;
        let Some(cmd) = get_varint(&fields, 1) else {
            return Ok(());
        };
        let Some(mut tx) = self.dashboard.transfer.take() else {
            return Ok(());
        };
        let push = matches!(cmd, 4 | 7);
        // The firmware broadcasts update status. An earlier operation can
        // still complete while this upload is negotiating or sending data.
        if (cmd == 7 && tx.waiting != Wait::Update)
            || (push && tx.waiting == Wait::Info)
            || (!push && get_varint(&fields, 2) != Some(tx.magic.into()))
        {
            self.dashboard.transfer = Some(tx);
            return Ok(());
        }
        let Some(raw) = cmd
            .checked_add(3)
            .and_then(|field| get_bytes(&fields, field))
        else {
            self.dashboard.fail("malformed_ack: missing Dashboard body");
            return Ok(());
        };
        let body = parse_fields(raw)?;
        // The firmware leaves out fields whose value is zero.
        let field = |n| get_varint(&body, n).unwrap_or(0);
        let text =
            |n| String::from_utf8_lossy(get_bytes(&body, n).unwrap_or_default()).into_owned();
        match (tx.waiting, cmd) {
            (Wait::Info, 1) => {
                self.dashboard.view.file_exists = Some(field(1) != 0);
                self.dashboard.view.hash = text(3);
                self.dashboard.view.phase = "infoReceived".into();
                return Ok(());
            }
            (Wait::Upgrade, 3) => match field(1) {
                0 => {
                    tx.waiting = Wait::Start;
                    tx.attempts = 0;
                }
                _ if tx.attempts < 3 => return self.dashboard_step(tx, now),
                _ => {
                    self.dashboard.fail("Dashboard upgrade rejected");
                    return Ok(());
                }
            },
            (_, 4) => {
                tx.started = true;
                if tx.waiting != Wait::Start {
                    self.dashboard.transfer = Some(tx);
                    return Ok(());
                }
            }
            (Wait::Fragment, 6) => {
                if field(1) != tx.session as u64
                    || field(2) != tx.bytes.len() as u64
                    || field(4) != tx.index as u64
                {
                    self.dashboard
                        .fail("malformed_ack: Dashboard session, size or fragment index mismatch");
                    return Ok(());
                }
                match field(6) {
                    0 => {}
                    _ if tx.attempts < 3 => return self.dashboard_step(tx, now),
                    _ => {
                        self.dashboard.fail("Dashboard fragment rejected");
                        return Ok(());
                    }
                }
                tx.index += 1;
                tx.attempts = 0;
                let total = tx.bytes.len().div_ceil(FRAGMENT);
                self.dashboard.view.progress = (100 * tx.index / total) as u8;
                if tx.index == total {
                    tx.waiting = Wait::Update;
                }
            }
            (Wait::Update, 7) => {
                match field(1) {
                    0 => {
                        self.dashboard.view.phase = "confirmed".into();
                        self.dashboard.view.file_exists = Some(true);
                    }
                    _ => self
                        .dashboard
                        .fail("The glasses rejected the Dashboard layout"),
                }
                return Ok(());
            }
            _ => {
                self.dashboard.transfer = Some(tx);
                return Ok(());
            }
        }
        if tx.waiting == Wait::Start && tx.started {
            tx.waiting = Wait::Fragment;
        }
        self.dashboard_step(tx, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompanionSession, EffectKind, g2};
    use serde_json::json;

    fn ready() -> CompanionSession {
        let app = CompanionSession::new();
        let mut state = app.inner.lock().unwrap();
        state.links[0].snapshot.phase = LinkPhase::Ready;
        state.links[0].snapshot.generation = 2;
        state.links[0].snapshot.mtu = 247;
        drop(state);
        app
    }
    fn take(app: &CompanionSession) -> Vec<u8> {
        let mut stream = g2::G2Reassembler::default();
        let frames: Vec<_> = app
            .drain_effects()
            .into_iter()
            .filter(|e| e.kind == EffectKind::Write)
            .filter_map(|e| stream.feed(&e.data, None))
            .collect();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].crc_ok && frames[0].sid == EXT);
        frames[0].payload.clone()
    }
    fn inbound(app: &CompanionSession, packet: Vec<u8>) {
        for frame in g2::encode_frame(&packet, EXT, 0, 247, 5, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 2, crate::G2_NOTIFY.into(), frame, 50)
                .unwrap();
        }
    }
    fn start(app: &CompanionSession) {
        app.perform_action(
            "action.glassapps.g2-upload-dashboard-ext-layout".into(),
            json!({"sessionId":41}).to_string(),
        )
        .unwrap();
        assert_eq!(get_varint(&parse_fields(&take(app)).unwrap(), 1), Some(2));
    }
    #[test]
    fn limits_precede_transfer_and_edits_are_local() {
        let mut d = Dashboard::default();
        d.edit("toggle-widget", &json!({"seq":7})).unwrap();
        assert!(d.preview(None).is_err());
        d.edit("toggle-widget", &json!({"seq":0})).unwrap();
        d.edit("move-widget", &json!({"seq":7,"forward":true}))
            .unwrap();
        assert_eq!(d.view.widgets, [2, 3, 4, 7, 6]);
        d.edit("set-pos", &json!({"pos":1})).unwrap();
        assert!(d.preview(None).is_err());
        d.edit("set-pos", &json!({"pos":2})).unwrap();
        d.edit("set-user-ext", &json!({"name":"안".repeat(11)}))
            .unwrap();
        assert!(d.preview(None).is_err());
        d.edit("set-user-ext", &json!({"name":"안".repeat(10)}))
            .unwrap();
        assert!(d.preview(None).is_ok());
    }
    #[test]
    fn matching_info_retry_and_success_callback_are_all_required() {
        let app = ready();
        app.perform_action(
            "action.glassapps.g2-request-dashboard-ext-info".into(),
            "{}".into(),
        )
        .unwrap();
        take(&app);
        inbound(
            &app,
            wire::dashboard_ext_response_info(1, true, "1.0.0", &"a".repeat(64)),
        );
        let info = app.snapshot().dashboard;
        assert_eq!(info.file_exists, Some(true));
        assert_eq!(info.hash, "a".repeat(64));
        start(&app);
        inbound(&app, wire::dashboard_ext_transmit_start(22, 0));
        assert!(app.drain_effects().is_empty());
        inbound(&app, wire::dashboard_ext_response_upgrade(2, 0));
        let first = take(&app);
        let size = app.snapshot().dashboard.file_size as i64;
        assert_eq!(get_varint(&parse_fields(&first).unwrap(), 2), Some(3));
        inbound(
            &app,
            wire::dashboard_ext_file_response(3, 41, size, 0, size, 0, 1),
        );
        let retry = take(&app);
        assert_eq!(
            get_bytes(&parse_fields(&first).unwrap(), 8),
            get_bytes(&parse_fields(&retry).unwrap(), 8)
        );
        inbound(
            &app,
            wire::dashboard_ext_file_response(3, 41, size, 0, size, 0, 0),
        );
        assert_eq!(app.snapshot().dashboard.progress, 0);
        inbound(
            &app,
            wire::dashboard_ext_file_response(4, 41, size, 0, size, 0, 0),
        );
        assert_eq!(app.snapshot().dashboard.phase, "waitingForUpdate");
        inbound(&app, wire::dashboard_ext_notify_update(5, 0));
        let final_state = app.snapshot().dashboard;
        assert_eq!(final_state.phase, "confirmed");
        assert_eq!(final_state.progress, 100);
    }
    #[test]
    fn replies_without_zero_fields_carry_the_upload_to_the_end() {
        let app = ready();
        start(&app);
        inbound(&app, package(3, 1, 6, &[]));
        inbound(&app, package(4, 1, 7, &[8, 1]));
        assert_eq!(get_varint(&parse_fields(&take(&app)).unwrap(), 1), Some(5));
        let mut body = vec![];
        put_int(&mut body, 1, 41);
        put_int(&mut body, 2, app.snapshot().dashboard.file_size.into());
        inbound(&app, package(6, 2, 9, &body));
        inbound(&app, package(7, 3, 10, &[]));
        let state = app.snapshot();
        assert_eq!(state.dashboard.phase, "confirmed");
        assert_eq!(state.action.phase, crate::ActionPhase::Confirmed);
    }
    #[test]
    fn a_rejected_upload_fails_the_action() {
        let app = ready();
        start(&app);
        for magic in 1..=3 {
            inbound(&app, wire::dashboard_ext_response_upgrade(magic, 1));
        }
        let state = app.snapshot();
        assert_eq!(state.action.phase, crate::ActionPhase::Failed);
        assert_eq!(
            state.action.error.as_deref(),
            Some("Dashboard upgrade rejected")
        );
    }
    #[test]
    fn mismatched_index_is_terminal_even_with_early_update() {
        let app = ready();
        start(&app);
        inbound(&app, wire::dashboard_ext_response_upgrade(1, 0));
        inbound(&app, wire::dashboard_ext_transmit_start(2, 0));
        take(&app);
        let size = app.snapshot().dashboard.file_size as i64;
        inbound(&app, wire::dashboard_ext_notify_update(9, 0));
        inbound(
            &app,
            wire::dashboard_ext_file_response(2, 41, size, 1, size, 0, 0),
        );
        assert!(
            app.snapshot()
                .dashboard
                .error
                .unwrap()
                .contains("fragment index mismatch")
        );
        assert!(app.drain_effects().is_empty());
    }
}
