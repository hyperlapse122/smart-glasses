//! Phone-owned G2 apps. Only the host's monotonic clock drives pacing and deadlines.
//! The two lens clocks both include firmware boot time and may reset independently.
use super::{
    CompanionSession, DeviceRole, LinkPhase, Pending, Result, SdkError, State, get_bytes,
    get_varint, package, parse_fields, put_bytes, put_int, required_text, required_u64,
};
use crate::hub::local::{
    LocalHubPage, LocalHubScript, LocalHubTask, paginate, sanitize_local_hub_text,
};
use even_protocol::{g2::services as wire, proto::fields::Reader};
use serde_json::{Value, json};
use std::collections::VecDeque;

const TP: u8 = 6;
const TRANSCRIBE: u8 = 10;
const CONVERSATE: u8 = 11;
const QUICKLIST: u8 = 12;
const QUICKLIST_LIMIT: usize = 200;
const SYNC_INFO: u8 = 13;
const SYNC_INFO_TIMEOUT_MS: i64 = 10_000;
const AUDIO: u8 = 19;
const AUDIO_REPORT_QUEUE_LIMIT: usize = 3;
const TERMINAL: u8 = 48;
const TERMINAL_SHOW_TIMEOUT_MS: i64 = 2000;
const TERMINAL_HEARTBEAT_MS: i64 = 5000;
const TERMINAL_LINE_LIMIT: usize = 30;
const TERMINAL_DEFAULT_PROMPT: &str = "What is on my schedule today?";

/// The payload may contain private text. Keep it only until a reply,
/// cancellation, or the first timeout and never print it in diagnostics.
#[derive(Clone)]
pub(super) struct RetryPayload(std::sync::Arc<[u8]>);
impl std::fmt::Debug for RetryPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
impl RetryPayload {
    pub(super) fn with_magic(&self, magic: u8) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for field in parse_fields(&self.0)? {
            match field {
                crate::Field::Varint(2, _) => put_int(&mut out, 2, magic.into()),
                crate::Field::Varint(k, n) => put_int(&mut out, k, n),
                crate::Field::Bytes(k, b) => put_bytes(&mut out, k, b),
            }
        }
        Ok(out)
    }
}

#[derive(Default)]
pub(super) struct Apps {
    pub(super) translation: crate::translate::Translation,
    pub(super) notes: crate::notes::Bookshelf,
    script: Option<Script>,
    files: Vec<LocalHubScript>,
    conversation: Option<Conversation>,
    conversate_view: ConversateSnapshot,
    quicklist: Vec<LocalHubTask>,
    quicklist_hydrated: bool,
    quicklist_foreground_sync: bool,
    sync_info_deadline: Option<i64>,
    terminal: Terminal,
    audio_queue: VecDeque<AudioReportRequest>,
    pub(super) audio_active: bool,
    pub(super) audio_result: Option<u64>,
    pub(super) audio_error: Option<AudioReportErrorCode>,
    pub(super) transcribe_active: bool,
    pub(super) transcribe_close: AppOperationPhase,
}

enum AudioReportRequest {
    Start(String),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AppOperationPhase {
    #[default]
    Idle,
    Pending,
    Confirmed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AudioReportErrorCode {
    Rejected,
    Timeout,
}

impl std::fmt::Debug for Apps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Apps { [redacted] }")
    }
}
#[derive(Debug)]
struct Script {
    file_id: String,
    pages: Vec<LocalHubPage>,
    current: usize,
    heartbeat: i64,
    playing: bool,
    scroll_mode: Option<u32>,
}

#[derive(Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TelepromptSnapshot {
    pub file_id: String,
    pub current_page: u32,
    pub total_pages: u32,
    pub playing: bool,
    pub scroll_mode: Option<u32>,
}
struct Conversation {
    transcript: VecDeque<ConversationStep>,
    next: i64,
    heartbeat: i64,
    awaiting_open: bool,
    supplied_summary: Option<String>,
}

enum ConversationStep {
    Transcript { packet: Vec<u8>, text: String },
    Tag { packet: Vec<u8>, text: String },
}

#[derive(Clone, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConversateSnapshot {
    pub active: bool,
    pub paused: bool,
    pub demo: bool,
    pub turns: Vec<String>,
    pub tags: Vec<String>,
    pub summary: Option<String>,
    pub summary_is_preview: bool,
}

impl ConversateSnapshot {
    fn finish(&mut self) {
        self.active = false;
        self.paused = false;
    }
    fn summarize(&mut self, supplied: Option<String>) {
        self.summary_is_preview = supplied.is_none();
        self.summary = Some(
            supplied.unwrap_or_else(|| crate::mock::mock_conversate_summary(self.turns.clone())),
        );
    }
}

fn append_recent(items: &mut Vec<String>, text: String, limit: usize) {
    if items.len() == limit {
        items.remove(0);
    }
    items.push(text);
}
#[derive(Default)]
struct Terminal {
    session_id: i64,
    session_seq: u32,
    content_id: i64,
    shown: Option<i64>,
    output: Option<TerminalOutput>,
    requests: VecDeque<TerminalRequest>,
    lines: Vec<(i64, String)>,
    heartbeat: Option<i64>,
}

struct TerminalOutput {
    deadline: i64,
    packets: Vec<Vec<u8>>,
    lines: Vec<(i64, String)>,
}

enum TerminalRequest {
    Ask {
        session: Option<i64>,
        prompt: String,
        answer: Vec<String>,
    },
    NewSession,
    Switch(i64),
    Interrupt(i64),
    Voice,
}

impl Terminal {
    fn stop(&mut self) {
        self.heartbeat = None;
        self.shown = None;
        self.output = None;
        self.requests.clear();
    }

    fn next_session(&mut self) -> i64 {
        self.session_seq = self.session_seq.checked_add(1).unwrap_or(1);
        i64::from(self.session_seq)
    }

    fn select_session(&mut self, session: Option<i64>) -> i64 {
        let session = session.unwrap_or_else(|| {
            if self.session_id == 0 {
                self.next_session()
            } else {
                self.session_id
            }
        });
        self.session_id = session;
        self.session_seq = self.session_seq.max(session as u32);
        session
    }

    fn reserve_content(&mut self, count: i64) -> i64 {
        let first = self.content_id.max(1);
        self.content_id = first + count;
        first
    }
}

fn invalid(msg: &str) -> SdkError {
    SdkError::InvalidInput { detail: msg.into() }
}

fn upsert_task(items: &mut Vec<LocalHubTask>, mut item: LocalHubTask) -> Result<()> {
    if let Some(old) = items.iter_mut().find(|old| old.id as u32 == item.id as u32) {
        item.id = old.id;
        *old = item;
    } else if items.len() < QUICKLIST_LIMIT {
        items.push(item);
    } else {
        return Err(invalid("Quicklist is full"));
    }
    Ok(())
}

fn read_task(packet: &Reader) -> Option<LocalHubTask> {
    let text = sanitize_local_hub_text(packet.text(5)?, 200);
    if text.trim().is_empty() || packet.int(6).unwrap_or(0) != 0 {
        return None;
    }
    Some(LocalHubTask {
        id: i64::from(packet.int(1).unwrap_or_default() as u32),
        text,
        done: packet.boolean(3).unwrap_or(false),
    })
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    pub fn quicklist_items(&self) -> Vec<LocalHubTask> {
        self.inner.lock().unwrap().apps.quicklist.clone()
    }
    pub fn conversate_snapshot(&self) -> ConversateSnapshot {
        self.inner.lock().unwrap().apps.conversate_view.clone()
    }

    pub fn teleprompt_snapshot(&self) -> Option<TelepromptSnapshot> {
        let state = self.inner.lock().unwrap();
        state.apps.script.as_ref().map(|script| TelepromptSnapshot {
            file_id: script.file_id.clone(),
            current_page: script.current as u32,
            total_pages: script.pages.len() as u32,
            playing: script.playing,
            scroll_mode: script.scroll_mode,
        })
    }
}

pub(super) fn handles(id: &str) -> bool {
    matches!(
        id.strip_prefix("action.glassapps.g2-"),
        Some(
            "transcribe-start"
                | "transcribe-stop"
                | "transcribe-control"
                | "conversate-start"
                | "conversate-control"
                | "teleprompt-present"
                | "teleprompt-request-file-list"
                | "terminal-open-demo"
                | "terminal-ask"
                | "terminal-close"
                | "audio-report-start"
                | "audio-report-stop"
                | "simulate-audio-report-end"
                | "push-health-snapshot"
                | "request-sync-info"
                | "push-menu-info"
                | "send-onboarding"
        )
    )
}

fn chunks(text: &str, width: usize) -> Result<Vec<String>> {
    if text.is_empty() || text.len() > 32_768 {
        return Err(invalid("Text must be 1 to 32768 UTF-8 bytes"));
    }
    Ok(text
        .chars()
        .collect::<Vec<_>>()
        .chunks(width)
        .map(|chunk| chunk.iter().collect())
        .collect())
}

impl Apps {
    pub(super) fn disconnect(&mut self) {
        let notes = std::mem::take(&mut self.notes);
        let quicklist = std::mem::take(&mut self.quicklist);
        let files = std::mem::take(&mut self.files);
        let hydrated = self.quicklist_hydrated;
        *self = Self::default();
        self.notes = notes;
        self.quicklist = quicklist;
        self.quicklist_hydrated = hydrated;
        self.files = files;
    }
    pub(super) fn page(&self) -> Option<u32> {
        self.script.as_ref().map(|s| s.current as u32)
    }
    pub(super) fn paused(&self) -> bool {
        self.conversate_view.paused
    }
    pub(super) fn session_id(&self) -> Option<u32> {
        self.terminal
            .heartbeat
            .map(|_| self.terminal.session_id as u32)
    }
}

impl State {
    pub(crate) fn restore_quicklist_cache(&mut self, value: &Value) -> Result<()> {
        let items = value["items"]
            .as_array()
            .ok_or_else(|| invalid("items must be an array"))?;
        if items.len() > QUICKLIST_LIMIT {
            return Err(invalid("Quicklist is full"));
        }
        crate::build_app_action("action.glassapps.g2-quicklist-sync", value)?;
        let mut next = Vec::new();
        for item in items {
            let task = LocalHubTask {
                id: item["uid"].as_i64().unwrap(),
                text: item["title"].as_str().unwrap().into(),
                done: item["completed"].as_bool().unwrap(),
            };
            upsert_task(&mut next, task)?;
        }
        if next.len() != items.len() {
            return Err(invalid("Duplicate Quicklist wire ID"));
        }
        self.apps.quicklist = next;
        self.apps.quicklist_hydrated = true;
        Ok(())
    }
    pub(super) fn stop_other_g2_streams(&mut self, service: u8) {
        if matches!(self.links[0].pending, Some(Pending::App { service: pending, .. })
            if matches!(pending, CONVERSATE | TP | 5) && pending != service)
        {
            self.links[0].pending = None;
            self.links[0].pending_since_ms = None;
        }
        if service != CONVERSATE {
            self.apps.conversation = None;
            self.apps.conversate_view.finish();
        }
        if service != TP {
            self.apps.script = None;
        }
        if service != 5 {
            self.apps.translation.end_session();
        }
        if service != TERMINAL {
            self.apps.terminal.stop();
        }
    }
    fn app_magic(&mut self) -> Result<i64> {
        self.next_magic().map(i64::from)
    }
    fn send_glass(&mut self, sid: u8, data: Vec<u8>) -> Result<()> {
        self.write_g2(DeviceRole::G2Right, sid, data, true)
    }
    pub(super) fn app_request(
        &mut self,
        sid: u8,
        magic: u8,
        command: u64,
        data: Vec<u8>,
    ) -> Result<()> {
        let retry = matches!(sid, 5 | 12 | 18).then(|| RetryPayload(data.as_slice().into()));
        self.send_glass(sid, data)?;
        self.clear_link_error(DeviceRole::G2Right);
        self.links[0].pending = Some(Pending::App {
            retry,
            service: sid,
            magic,
            sent_command: command,
        });
        self.links[0].pending_since_ms = None;
        Ok(())
    }

    pub(super) fn app_frame_rejected(
        &mut self,
        service: u8,
        payload: &[u8],
        code: u8,
    ) -> Result<bool> {
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || !matches!(
                service,
                5 | TP | TRANSCRIBE | CONVERSATE | QUICKLIST | 18 | AUDIO
            )
        {
            return Ok(false);
        }
        if let Some(Pending::App {
            service: expected,
            magic,
            sent_command,
            ..
        }) = self.links[0].pending
            && service == expected
            && Reader::new(payload).int(2) == Some(magic.into())
        {
            self.links[0].pending = None;
            self.links[0].pending_since_ms = None;
            let detail = format!("G2 service {service} returned result code {code}");
            if service == 5 {
                self.apps.translation.reject(detail.clone());
            }
            if service == AUDIO {
                self.apps.audio_error = Some(AudioReportErrorCode::Rejected);
            }
            if service == TRANSCRIBE && sent_command == 4 {
                self.apps.transcribe_close = AppOperationPhase::Failed;
            }
            self.links[0].snapshot.error = Some(detail.clone());
            self.error = Some(detail);
        }
        Ok(true)
    }

    fn quicklist_response(&mut self, acked: i64) -> Result<()> {
        let reply = wire::quicklist_comm_resp(self.app_magic()?, acked, 0, 3);
        self.send_glass(QUICKLIST, reply)
    }

    fn receive_quicklist(&mut self, payload: &[u8]) -> Result<()> {
        let packet = Reader::new(payload);
        if matches!(
            self.links[0].pending,
            Some(Pending::App { service: QUICKLIST, magic, sent_command, .. })
                if packet.int(2) == Some(magic.into())
                    && packet.int(1) == Some(sent_command as i64)
        ) {
            return Ok(());
        }
        match packet.int(1) {
            Some(1) => {
                if let Some(item) = packet.message(3).as_ref().and_then(read_task) {
                    upsert_task(&mut self.apps.quicklist, item)?;
                }
            }
            Some(2) => {
                let Some(list) = packet.message(4) else {
                    return Ok(());
                };
                let rows = list.messages(3);
                let count = list.int(2).unwrap_or_default();
                if rows.len() > QUICKLIST_LIMIT {
                    return Err(invalid("Quicklist is full"));
                }
                if list.int(1) == Some(1)
                    && count == rows.len() as i64
                    && list.int(4).unwrap_or_default() == 0
                    && let Some(items) = rows.iter().map(read_task).collect::<Option<Vec<_>>>()
                {
                    let mut next = Vec::new();
                    for mut item in items {
                        if let Some(old) = self
                            .apps
                            .quicklist
                            .iter()
                            .find(|old| old.id as u32 == item.id as u32)
                        {
                            item.id = old.id;
                        }
                        upsert_task(&mut next, item)?;
                    }
                    if next.len() != rows.len() {
                        return Err(invalid("Duplicate Quicklist wire ID"));
                    }
                    self.apps.quicklist = next;
                }
            }
            Some(3) => {
                let Some(event) = packet.message(5) else {
                    return Ok(());
                };
                if event.int(3).unwrap_or_default() != 0 {
                    return Ok(());
                }
                match event.int(1) {
                    Some(2) => self.quicklist_response(2)?,
                    Some(1) => {
                        let uid = event.int(2).unwrap_or_default() as u32;
                        if let Some((index, task)) = self
                            .apps
                            .quicklist
                            .iter()
                            .enumerate()
                            .find(|(_, item)| item.id as u32 == uid)
                        {
                            let values = json!({
                                "uid": task.id, "index": index, "title": task.text,
                                "completed": !task.done,
                            });
                            let (_, cmd, field, body, _) = crate::build_app_action(
                                "action.glassapps.g2-quicklist-toggle",
                                &values,
                            )?;
                            let payload = package(cmd, self.next_magic()?, field, &body);
                            self.send_glass(QUICKLIST, payload)?;
                            self.apps.quicklist[index].done = !self.apps.quicklist[index].done;
                            self.quicklist_response(1)?;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn quicklist_action(&mut self, id: &str, p: &Value) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || self.links[0].pending.is_some()
            || self.ota.is_some()
            || self.efs.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "A ready right lens without a pending operation is required".into(),
            });
        }
        let (_, cmd, field, body, _) = crate::build_app_action(id, p)?;
        let task = |item: &Value| LocalHubTask {
            id: item["uid"].as_i64().unwrap(),
            text: item["title"].as_str().unwrap().into(),
            done: item["completed"].as_bool().unwrap(),
        };
        let next = if id.ends_with("-sync") {
            let items = p["items"].as_array().unwrap();
            if items.len() > QUICKLIST_LIMIT {
                return Err(invalid("Quicklist is full"));
            }
            let mut next = Vec::new();
            for item in items {
                upsert_task(&mut next, task(item))?;
            }
            if next.len() != items.len() {
                return Err(invalid("Duplicate Quicklist wire ID"));
            }
            next
        } else {
            let item = if cmd == 1 { p } else { &p["items"][0] };
            let mut items = self.apps.quicklist.clone();
            upsert_task(&mut items, task(item))?;
            items
        };
        let magic = self.next_magic()?;
        self.app_request(QUICKLIST, magic, cmd, package(cmd, magic, field, &body))?;
        self.apps.quicklist = next;
        self.apps.quicklist_hydrated = true;
        Ok(())
    }
    pub(super) fn glass_action(&mut self, id: &str, p: &Value) -> Result<()> {
        let key = id
            .strip_prefix("action.glassapps.g2-")
            .ok_or_else(|| invalid("Unknown G2 action"))?;
        if key == "simulate-audio-report-end" {
            self.apps.audio_result = Some(required_u64(p, "result", 2)?);
            self.apps.audio_active = false;
            return Ok(());
        }
        let audio_control = matches!(key, "audio-report-start" | "audio-report-stop");
        let audio_pending = matches!(
            self.links[0].pending,
            Some(Pending::App { service: AUDIO, .. })
        );
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || self.links[0].pending.is_some() && !(audio_control && audio_pending)
            || self.ota.is_some()
            || self.efs.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "A ready right lens without a pending operation is required".into(),
            });
        }
        let now = self.now_clock.unwrap_or_default();
        let settings = json!({"aiCue":1,"transcribe":1,"autoPopEn":1,"useAudio":1,"cueDuration":5});
        match key {
            "transcribe-start" => {
                let parts = chunks(required_text(p, "text")?, 14)?;
                // The original UI assigns result magic values before creating START.
                let mut seen = String::new();
                let mut packets = Vec::with_capacity(parts.len());
                for (index, part) in parts.iter().enumerate() {
                    seen.push_str(part);
                    let mut body = Vec::new();
                    put_bytes(&mut body, 1, seen.as_bytes());
                    put_int(&mut body, 3, u64::from(index + 1 == parts.len()));
                    put_bytes(&mut body, 4, b"Speaker");
                    packets.push(package(2, self.next_magic()?, 4, &body));
                }
                let magic = self.next_magic()?;
                self.send_glass(TRANSCRIBE, package(1, magic, 3, &[8, 1, 16, 0]))?;
                for packet in packets {
                    self.send_glass(TRANSCRIBE, packet)?;
                }
                let magic = self.app_magic()?;
                self.send_glass(TRANSCRIBE, wire::transcribe_heartbeat(magic, 0, 255))?;
                self.apps.transcribe_active = true;
                self.apps.transcribe_close = AppOperationPhase::Idle;
                Ok(())
            }
            "transcribe-stop" | "transcribe-control" => {
                let cmd = if key == "transcribe-stop" {
                    4
                } else {
                    required_u64(p, "cmd", 5)?
                };
                if cmd == 1 {
                    return self.glass_action("action.glassapps.g2-transcribe-start", p);
                }
                let cmd = match cmd {
                    2 | 3 => cmd,
                    4 | 5 => 4,
                    _ => return Err(invalid("Unknown transcribe control")),
                };
                let magic = self.next_magic()?;
                self.app_request(
                    TRANSCRIBE,
                    magic,
                    cmd,
                    package(1, magic, 3, &[8, cmd as u8, 16, 0]),
                )?;
                if cmd == 4 {
                    self.apps.transcribe_close = AppOperationPhase::Pending;
                }
                Ok(())
            }
            "conversate-start" => {
                let demo = p["demo"].as_bool() == Some(true) && p.get("text").is_none();
                let (parts, tags) = if demo {
                    let sample = crate::hub::local::local_hub_conversation_samples();
                    (sample.lines, sample.tags)
                } else {
                    (chunks(required_text(p, "text")?, 120)?, Vec::new())
                };
                let supplied_summary = p
                    .get("summary")
                    .map(|_| required_text(p, "summary"))
                    .transpose()?
                    .filter(|text| !text.trim().is_empty() && !demo)
                    .map(str::to_owned);
                if supplied_summary
                    .as_ref()
                    .is_some_and(|text| text.len() > 32_768)
                {
                    return Err(invalid("Summary exceeds 32768 UTF-8 bytes"));
                }
                let start = wire::conversate_start(self.app_magic()?, Some(&settings), 1);
                self.send_glass(CONVERSATE, start)?;
                self.stop_other_g2_streams(CONVERSATE);
                let mut transcript = VecDeque::new();
                let count = parts.len();
                for (index, text) in parts.into_iter().enumerate() {
                    let last = index + 1 == count;
                    let packet = wire::conversate_transcribe_data(
                        self.app_magic()?,
                        &text,
                        i64::from(last),
                        6,
                    );
                    if let Some(tag) = tags.get(index).filter(|_| !last) {
                        let mut body = Vec::new();
                        put_int(&mut body, 1, (index % 12) as u64);
                        put_bytes(&mut body, 2, tag.as_bytes());
                        put_bytes(&mut body, 3, text.as_bytes());
                        if index != 0 {
                            put_int(&mut body, 4, index as u64);
                        }
                        transcript.push_back(ConversationStep::Transcript { packet, text });
                        transcript.push_back(ConversationStep::Tag {
                            packet: package(5, self.next_magic()?, 7, &body),
                            text: tag.clone(),
                        });
                    } else {
                        transcript.push_back(ConversationStep::Transcript { packet, text });
                    }
                }
                self.apps.conversate_view = ConversateSnapshot {
                    active: true,
                    demo,
                    ..Default::default()
                };
                self.apps.conversation = Some(Conversation {
                    transcript,
                    next: now.saturating_add(5100),
                    heartbeat: now.saturating_add(3000),
                    awaiting_open: true,
                    supplied_summary,
                });
                Ok(())
            }
            "conversate-control" => {
                let cmd = match required_u64(p, "cmd", 255)? {
                    v @ 3..=5 => v,
                    _ => 2,
                };
                let magic = self.next_magic()?;
                let data = wire::conversate_control(
                    magic.into(),
                    cmd as i64,
                    (cmd == 5).then_some(&settings),
                    1,
                    None,
                    None,
                    None,
                );
                self.app_request(CONVERSATE, magic, cmd, data)?;
                if cmd == 2 {
                    self.apps.conversation = None;
                }
                Ok(())
            }
            "audio-report-start" | "audio-report-stop" => {
                if self.apps.audio_queue.len() + usize::from(audio_pending)
                    >= AUDIO_REPORT_QUEUE_LIMIT
                {
                    return Err(SdkError::InvalidState {
                        detail: "Audio report operation queue is full".into(),
                    });
                }
                let request = if key == "audio-report-start" {
                    AudioReportRequest::Start(
                        p["prompt"].as_str().unwrap_or("Even audio report").into(),
                    )
                } else {
                    AudioReportRequest::Stop
                };
                if audio_pending || !self.apps.audio_queue.is_empty() {
                    self.apps.audio_queue.push_back(request);
                } else {
                    self.send_audio_report(request)?;
                }
                Ok(())
            }
            "teleprompt-present" | "teleprompt-request-file-list" => {
                let present = key == "teleprompt-present";
                let mut files = Vec::<LocalHubScript>::new();
                if let Some(values) = p.get("files") {
                    for file in values
                        .as_array()
                        .ok_or_else(|| invalid("files must be an array"))?
                    {
                        let id = required_text(file, "fileId")?.to_owned();
                        if id.is_empty() || files.iter().any(|f| f.id == id) {
                            return Err(invalid("Script identifiers must be unique and nonempty"));
                        }
                        let title = required_text(file, "filename")?.to_owned();
                        let body = if file.get("text").is_some() {
                            required_text(file, "text")?.to_owned()
                        } else {
                            self.apps
                                .files
                                .iter()
                                .find(|f| f.id == id)
                                .map(|f| f.body.clone())
                                .unwrap_or_default()
                        };
                        files.push(LocalHubScript { id, title, body });
                    }
                }
                let selected = p["fileId"].as_str().unwrap_or("custom");
                if selected.is_empty() {
                    return Err(invalid("Missing selected file id"));
                }
                if present {
                    let text = required_text(p, "text")?.to_owned();
                    if let Some(file) = files.iter_mut().find(|v| v.id == selected) {
                        file.body = text;
                        if let Some(title) = p["title"].as_str() {
                            file.title = title.to_owned()
                        }
                    } else {
                        files.insert(
                            0,
                            LocalHubScript {
                                id: selected.into(),
                                title: p["title"].as_str().unwrap_or("Custom script").into(),
                                body: text,
                            },
                        );
                    }
                }
                if !files.is_empty() {
                    self.apps.files = files;
                }
                if !present {
                    self.send_script_catalog()?;
                }
                if present {
                    self.start_script(selected, now)?;
                }
                Ok(())
            }
            "terminal-open-demo" | "terminal-ask" | "terminal-close" => {
                self.terminal_action(key, p, now)
            }
            "push-menu-info" => {
                let items = p["items"]
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| invalid("Menu items required"))?;
                for item in items {
                    required_text(item, "itemName")?;
                }
                let magic = self.app_magic()?;
                self.send_glass(3, wire::menu_send_info(magic, &p["items"], 0))
            }
            "request-sync-info" => {
                let magic = self.app_magic()?;
                self.send_glass(SYNC_INFO, wire::syncinfo_request(magic))?;
                self.apps.sync_info_deadline = Some(now.saturating_add(SYNC_INFO_TIMEOUT_MS));
                Ok(())
            }
            "send-onboarding" => {
                let process = required_u64(p, "processId", 4)?;
                let sub = if p["subProcessId"].is_null() {
                    None
                } else {
                    Some(required_u64(p, "subProcessId", 255)? as i64)
                };
                let magic = self.app_magic()?;
                self.send_glass(16, wire::onboarding_config(magic, process as i64, sub, 1))
            }
            "push-health-snapshot" => self.send_health(p),
            _ => Err(SdkError::UnsupportedAction { action: id.into() }),
        }
    }

    fn send_audio_report(&mut self, request: AudioReportRequest) -> Result<()> {
        let (command, prompt) = match &request {
            AudioReportRequest::Start(prompt) => (1, prompt.as_str()),
            AudioReportRequest::Stop => (2, ""),
        };
        let magic = self.next_magic()?;
        self.app_request(
            AUDIO,
            magic,
            command,
            wire::audio_report_control(magic.into(), command as i64, prompt, 1),
        )?;
        self.apps.audio_result = None;
        self.apps.audio_error = None;
        Ok(())
    }

    fn send_health(&mut self, p: &Value) -> Result<()> {
        let mut metrics = json!([
            {"dataType":2,"goal":8000,"value":4321,"avgValue":5200,"minValue":1200,"maxValue":9000},
            {"dataType":3,"goal":500,"value":320,"avgValue":280,"minValue":0,"maxValue":600},
            {"dataType":5,"goal":0,"value":68,"avgValue":64,"minValue":52,"maxValue":112}
        ]);
        for (key, kind) in [
            ("steps", 2),
            ("calories", 3),
            ("heartRate", 5),
            ("spo2", 6),
            ("hrv", 8),
        ] {
            if p[key].is_null() {
                continue;
            }
            let value = p[key]
                .as_f64()
                .filter(|v| *v >= 0. && *v <= f32::MAX as f64)
                .ok_or_else(|| invalid(key))?;
            let list = metrics.as_array_mut().unwrap();
            if let Some(item) = list.iter_mut().find(|m| m["dataType"] == kind) {
                item["value"] = json!(value);
            } else {
                list.push(json!({"dataType":kind,"value":value}));
            }
        }
        let now = self.unix_sec;
        let single = wire::health_single(self.app_magic()?, &metrics[0]);
        let mult = wire::health_mult(self.app_magic()?, 1, &metrics, Some(0), Some(now), Some(2));
        let mut body = Vec::new();
        put_bytes(&mut body, 1, b"Good");
        put_int(&mut body, 2, now.saturating_sub(28800).max(0) as u64);
        put_int(&mut body, 3, now as u64);
        for (kind, sec) in [(1, 900), (2, 27900)] {
            let mut segment = vec![];
            put_int(&mut segment, 1, kind);
            put_int(&mut segment, 2, sec);
            put_bytes(&mut body, 4, &segment);
        }
        put_int(&mut body, 5, 0);
        let tz = self.sleep_offset_minutes;
        put_int(&mut body, 6, ((tz << 1) ^ (tz >> 31)) as u32 as u64);
        let sleep = package(5, self.next_magic()?, 7, &body);
        for data in [single, mult, sleep] {
            self.send_glass(14, data)?
        }
        Ok(())
    }

    fn send_script_catalog(&mut self) -> Result<()> {
        let files: Vec<_> = self
            .apps
            .files
            .iter()
            .map(|f| json!({"fileId":f.id,"filename":f.title}))
            .collect();
        let (_, cmd, tag, body, _) = crate::build_app_action(
            "action.glassapps.g2-teleprompt-request-file-list",
            &json!({"files":files}),
        )?;
        let payload = package(cmd, self.next_magic()?, tag, &body);
        self.send_glass(TP, payload)
    }

    fn start_script(&mut self, id: &str, now: i64) -> Result<()> {
        let Some(file) = self
            .apps
            .files
            .iter()
            .find(|item| item.id == id)
            .or_else(|| self.apps.files.first())
        else {
            return Ok(());
        };
        let file_id = file.id.clone();
        let pages = paginate(&format!("teleprompt:{file_id}"), &file.body, 4);
        let params = json!({"mode":1,"totalPages":pages.len(),"totalLines":pages[0].total_lines,"displayWidth":576,"scrollIntervalMs":3000,"countdownSeconds":3,"displayLines":4});
        let packet = wire::teleprompt_start(self.app_magic()?, Some(&params), 1);
        self.send_glass(TP, packet)?;
        self.stop_other_g2_streams(TP);
        self.apps.script = Some(Script {
            file_id,
            pages,
            current: 0,
            heartbeat: now.saturating_add(2500),
            playing: true,
            scroll_mode: None,
        });
        self.send_page(0)
    }

    fn send_page(&mut self, index: usize) -> Result<()> {
        let Some(script) = self.apps.script.as_mut() else {
            return Ok(());
        };
        let page = script.pages.get(index);
        if page.is_some() {
            script.current = index;
        }
        let count = page.map_or(0, |p| i64::from(p.line_count));
        let text = page.map(|p| p.text.clone()).unwrap_or_default();
        let page = wire::teleprompt_page_data(self.app_magic()?, index as i64, count, &text, 3);
        self.send_glass(TP, page)
    }

    fn terminal_action(&mut self, key: &str, p: &Value, now: i64) -> Result<()> {
        match key {
            "terminal-close" => {
                self.apps.terminal.stop();
                let magic = self.app_magic()?;
                self.send_glass(TERMINAL, wire::terminal_close(magic, 0, 2))
            }
            "terminal-open-demo" => {
                let names = p["agents"]
                    .as_array()
                    .ok_or_else(|| invalid("agents required"))?;
                let agents = names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let name = name
                            .as_str()
                            .ok_or_else(|| invalid("Agent name must be text"))?;
                        Ok(json!({"agentId":i+1,"displayName":name}))
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.stop_other_g2_streams(TERMINAL);
                self.open_terminal(agents, now)
            }
            _ => {
                let prompt = required_text(p, "prompt")?.trim();
                let prompt = if prompt.is_empty() {
                    TERMINAL_DEFAULT_PROMPT
                } else {
                    prompt
                };
                let answer = chunks(required_text(p, "answer")?, 40)?;
                let session = if p["sessionId"].is_null() {
                    None
                } else {
                    let id = required_u64(p, "sessionId", u32::MAX.into())? as i64;
                    if id == 0 {
                        return Err(invalid("sessionId must be positive"));
                    }
                    Some(id)
                };
                self.queue_terminal(
                    TerminalRequest::Ask {
                        session,
                        prompt: prompt.into(),
                        answer,
                    },
                    now,
                )
            }
        }
    }

    fn open_terminal(&mut self, agents: Vec<Value>, now: i64) -> Result<()> {
        let current = self.apps.terminal.session_id;
        let sessions = if current == 0 {
            json!([])
        } else {
            json!([{"sessionId":current,"title":"Demo session","agentId":1,"state":1}])
        };
        let packet = wire::terminal_open(
            self.app_magic()?,
            &json!(agents),
            Some(&json!({"currentSessionId":current,"sessions":sessions})),
            1,
        );
        self.send_glass(TERMINAL, packet)?;
        let terminal = &mut self.apps.terminal;
        if terminal.heartbeat.is_some() {
            // An OPEN on an active terminal starts a fresh content sequence.
            terminal.content_id = 0;
        }
        terminal.stop();
        terminal.heartbeat = Some(now.saturating_add(TERMINAL_HEARTBEAT_MS));
        Ok(())
    }

    fn queue_terminal(&mut self, request: TerminalRequest, now: i64) -> Result<()> {
        self.apps.terminal.requests.push_back(request);
        self.tick_terminal(now)
    }

    fn write_terminal_answer(
        &mut self,
        session: Option<i64>,
        prompt: &str,
        answer: Vec<String>,
        remember: bool,
        now: i64,
    ) -> Result<()> {
        let terminal = &mut self.apps.terminal;
        let id = terminal.select_session(session);
        let cid = terminal.reserve_content(2);
        terminal
            .heartbeat
            .get_or_insert(now.saturating_add(TERMINAL_HEARTBEAT_MS));
        let title: String = prompt.chars().take(30).collect();
        let list = json!({"currentSessionId":id,"sessions":[{"sessionId":id,"title":title,"agentId":1,"state":2}]});
        let packet = wire::terminal_session_list_update(self.app_magic()?, &list, 8);
        self.send_glass(TERMINAL, packet)?;
        let mut packets = vec![
            wire::terminal_content_upsert(self.app_magic()?, id, cid, 1, prompt, 5),
            wire::terminal_session_state(self.app_magic()?, id, 4, 4),
        ];
        let mut displayed = String::new();
        for part in answer {
            displayed.push_str(&part);
            packets.push(wire::terminal_content_upsert(
                self.app_magic()?,
                id,
                cid + 1,
                2,
                &displayed,
                5,
            ));
        }
        packets.push(wire::terminal_session_state(self.app_magic()?, id, 1, 4));
        let deadline = if self.apps.terminal.shown == Some(id) {
            now
        } else {
            self.turn_terminal(id, now)?
        };
        self.apps.terminal.output = Some(TerminalOutput {
            deadline,
            packets,
            lines: if remember {
                vec![(1, prompt.into()), (2, displayed)]
            } else {
                vec![]
            },
        });
        Ok(())
    }

    fn turn_terminal(&mut self, id: i64, now: i64) -> Result<i64> {
        let packet = wire::terminal_session_change(self.app_magic()?, id, 10);
        self.send_glass(TERMINAL, packet)?;
        self.apps.terminal.shown = None;
        Ok(now.saturating_add(TERMINAL_SHOW_TIMEOUT_MS))
    }

    fn terminal_demo_answer(&self, prompt: &str) -> Result<Vec<String>> {
        let answer = crate::mock::mock_ai_answer(
            prompt.into(),
            String::new(),
            self.unix_sec * 1000,
            self.offset_minutes,
        );
        chunks(&answer, 40)
    }

    fn tick_terminal(&mut self, now: i64) -> Result<()> {
        loop {
            if let Some(output) = &self.apps.terminal.output {
                if now < output.deadline {
                    break;
                }
                let output = self.apps.terminal.output.take().unwrap();
                for packet in output.packets {
                    self.send_glass(TERMINAL, packet)?;
                }
                let lines = &mut self.apps.terminal.lines;
                lines.extend(output.lines);
                lines.drain(..lines.len().saturating_sub(TERMINAL_LINE_LIMIT));
            }
            let Some(request) = self.apps.terminal.requests.pop_front() else {
                break;
            };
            match request {
                TerminalRequest::Ask {
                    session,
                    prompt,
                    answer,
                } => {
                    self.write_terminal_answer(session, &prompt, answer, true, now)?;
                }
                TerminalRequest::NewSession => {
                    let accepted = wire::terminal_operation_result(self.app_magic()?, 11, 1);
                    self.send_glass(TERMINAL, accepted)?;
                    let id = self.apps.terminal.next_session();
                    self.apps.terminal.lines.clear();
                    let answer = self.terminal_demo_answer(TERMINAL_DEFAULT_PROMPT)?;
                    self.write_terminal_answer(
                        Some(id),
                        TERMINAL_DEFAULT_PROMPT,
                        answer,
                        true,
                        now,
                    )?;
                }
                TerminalRequest::Switch(id) => self.switch_terminal(id, now)?,
                TerminalRequest::Interrupt(id) => {
                    let packet = wire::terminal_session_state(self.app_magic()?, id, 1, 4);
                    self.send_glass(TERMINAL, packet)?;
                }
                TerminalRequest::Voice => {
                    let prompt = "Voice input question";
                    let answer = self.terminal_demo_answer(prompt)?;
                    self.write_terminal_answer(None, prompt, answer, false, now)?;
                }
            }
        }
        if self
            .apps
            .terminal
            .heartbeat
            .is_some_and(|deadline| now >= deadline)
        {
            let packet = wire::terminal_heartbeat(self.app_magic()?, 255);
            self.send_glass(TERMINAL, packet)?;
            self.apps.terminal.heartbeat = Some(now.saturating_add(TERMINAL_HEARTBEAT_MS));
        }
        Ok(())
    }

    fn switch_terminal(&mut self, id: i64, now: i64) -> Result<()> {
        let accepted = wire::terminal_operation_result(self.app_magic()?, 9, 1);
        self.send_glass(TERMINAL, accepted)?;
        let deadline = self.turn_terminal(id, now)?;
        let terminal = &mut self.apps.terminal;
        terminal.select_session(Some(id));
        let lines = terminal.lines.clone();
        let first = terminal.reserve_content(lines.len() as i64);
        let packets = lines
            .iter()
            .enumerate()
            .map(|(index, (kind, text))| {
                Ok(wire::terminal_content_upsert(
                    self.app_magic()?,
                    id,
                    first + index as i64,
                    *kind,
                    text,
                    5,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        self.apps.terminal.output = Some(TerminalOutput {
            deadline,
            packets,
            lines: vec![],
        });
        Ok(())
    }

    fn receive_terminal(&mut self, cmd: Option<u64>, reader: &Reader, now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || self.ota.is_some()
            || self.efs.is_some()
        {
            return Ok(());
        }
        match cmd {
            Some(161) if reader.has(20) => self.open_terminal(
                vec![
                    json!({"agentId":1,"displayName":"Even AI Demo"}),
                    json!({"agentId":2,"displayName":"G2 Assistant"}),
                ],
                now,
            ),
            Some(162) if reader.message(22).and_then(|body| body.int(1)) == Some(2) => {
                self.queue_terminal(TerminalRequest::Voice, now)
            }
            Some(164) if let Some(body) = reader.message(24) => self.queue_terminal(
                TerminalRequest::Interrupt(body.int(1).unwrap_or_default()),
                now,
            ),
            Some(165)
                if let Some(body) = reader.message(25)
                    && let Ok(id) = u32::try_from(body.int(1).unwrap_or_default()) =>
            {
                self.queue_terminal(TerminalRequest::Switch(id.into()), now)
            }
            Some(166) if reader.has(26) => self.queue_terminal(TerminalRequest::NewSession, now),
            Some(167) if let Some(body) = reader.message(28) => {
                let terminal = &mut self.apps.terminal;
                if terminal.heartbeat.is_some() || terminal.output.is_some() {
                    terminal.shown = Some(body.int(2).unwrap_or_default());
                    if terminal.shown == Some(terminal.session_id)
                        && let Some(output) = terminal.output.as_mut()
                    {
                        output.deadline = now;
                        self.tick_terminal(now)?;
                    }
                }
                Ok(())
            }
            Some(171) if reader.has(21) => {
                self.apps.terminal.stop();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// For a ready right lens without a firmware transfer.
    pub(super) fn apps_deadline(&self, now: i64) -> Option<i64> {
        let apps = &self.apps;
        let queued = self.links[0].pending.is_none()
            && self.efs.is_none()
            && (!apps.audio_queue.is_empty()
                || apps.quicklist_foreground_sync && apps.quicklist_hydrated);
        let conversation = apps.conversation.as_ref().map(|session| {
            if apps.conversate_view.paused {
                session.heartbeat
            } else {
                session.heartbeat.min(session.next)
            }
        });
        let terminal = match &apps.terminal.output {
            Some(output) => Some(output.deadline),
            None => (!apps.terminal.requests.is_empty()).then_some(now),
        };
        [
            apps.sync_info_deadline,
            queued.then_some(now),
            self.translation_deadline(),
            apps.script.as_ref().map(|script| script.heartbeat),
            conversation,
            terminal,
            apps.terminal.heartbeat,
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub(super) fn tick_apps(&mut self, now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready || self.ota.is_some() {
            return Ok(());
        }
        if self
            .apps
            .sync_info_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.apps.sync_info_deadline = None;
        }
        if self.links[0].pending.is_none()
            && self.efs.is_none()
            && let Some(request) = self.apps.audio_queue.pop_front()
        {
            self.send_audio_report(request)?;
        }
        if self.apps.quicklist_foreground_sync
            && self.apps.quicklist_hydrated
            && self.links[0].pending.is_none()
            && self.efs.is_none()
        {
            let elapsed = self
                .wall_clock_anchor
                .map_or(0, |anchor| now.saturating_sub(anchor).max(0));
            let now_ms = self.unix_sec.saturating_mul(1000).saturating_add(elapsed);
            let items: Vec<_> = self
                .apps
                .quicklist
                .iter()
                .enumerate()
                .map(|(index, task)| {
                    json!({
                        "uid": task.id as u32, "index": index, "isCompleted": task.done,
                        "timestamp": now_ms, "title": task.text, "errorCode": 0, "tsType": 0,
                    })
                })
                .collect();
            let magic = self.app_magic()?;
            let data = wire::quicklist_mult_items(magic, 1, &json!(items), None, 2);
            self.app_request(QUICKLIST, magic as u8, 2, data)?;
            self.apps.quicklist_foreground_sync = false;
        }
        self.tick_translation(now)?;
        if let Some(script) = self.apps.script.as_mut()
            && now >= script.heartbeat
        {
            script.heartbeat = now.saturating_add(2500);
            let page = script.current as i64;
            let beat = wire::teleprompt_heartbeat(self.app_magic()?, page, 0, page, 0, 255);
            self.send_glass(TP, beat)?;
        }
        self.tick_conversate(now)?;
        self.tick_terminal(now)
    }
    fn tick_conversate(&mut self, now: i64) -> Result<()> {
        let Some(session) = self.apps.conversation.as_mut() else {
            return Ok(());
        };
        let beat = now >= session.heartbeat;
        if beat {
            session.heartbeat = now.saturating_add(3000);
        }
        let step = if !self.apps.conversate_view.paused && now >= session.next {
            session.awaiting_open = false;
            session.transcript.pop_front()
        } else {
            None
        };
        let delay = if matches!(
            session.transcript.front(),
            Some(ConversationStep::Tag { .. })
        ) {
            80
        } else {
            600
        };
        if step.is_some() {
            session.next = now.saturating_add(delay);
        }
        if beat {
            let packet = wire::conversate_heartbeat(self.app_magic()?, 255);
            self.send_glass(CONVERSATE, packet)?;
        }
        match step {
            Some(ConversationStep::Transcript { packet, text }) => {
                self.send_glass(CONVERSATE, packet)?;
                append_recent(&mut self.apps.conversate_view.turns, text, 30);
            }
            Some(ConversationStep::Tag { packet, text }) => {
                self.send_glass(CONVERSATE, packet)?;
                append_recent(&mut self.apps.conversate_view.tags, text, 20);
            }
            None => return Ok(()),
        }
        if self
            .apps
            .conversation
            .as_ref()
            .is_some_and(|s| s.transcript.is_empty())
        {
            let mut session = self.apps.conversation.take().unwrap();
            self.apps.conversate_view.finish();
            self.apps
                .conversate_view
                .summarize(session.supplied_summary.take());
        }
        Ok(())
    }

    fn receive_conversate(&mut self, payload: &[u8]) {
        let packet = Reader::new(payload);
        let status = packet.message(9);
        if status.is_some() && self.app_magic_matches(CONVERSATE, &packet) {
            return;
        }
        let control = status
            .as_ref()
            .and_then(|body| body.int(1))
            .or_else(|| packet.message(3).and_then(|body| body.int(1)));
        let rejected = status
            .as_ref()
            .and_then(|body| body.int(2))
            .unwrap_or_default()
            != 0;
        let view = &mut self.apps.conversate_view;
        if rejected || control == Some(2) || packet.has(18) {
            self.apps.conversation = None;
            view.finish();
            return;
        }
        match control {
            Some(1) if !view.active => {
                *view = ConversateSnapshot {
                    active: true,
                    ..Default::default()
                }
            }
            Some(3) if view.active => view.paused = true,
            Some(4) if view.active => view.paused = false,
            _ => {}
        }
        if view.active {
            if let Some(body) = packet.message(8) {
                if let Some(text) = body.text(1).filter(|s| !s.trim().is_empty()) {
                    append_recent(&mut view.turns, text, 30);
                }
                if body.int(2).unwrap_or_default() != 0 {
                    self.apps.conversation = None;
                    view.finish();
                    view.summarize(None);
                }
            }
            if let Some(tag) = packet.message(7).and_then(|body| body.text(2)) {
                append_recent(&mut view.tags, tag, 20);
            }
        }
    }
    pub(super) fn app_notification(&mut self, sid: u8, payload: &[u8], now: i64) -> Result<()> {
        let fields = parse_fields(payload)?;
        let cmd = get_varint(&fields, 1);
        match sid {
            5 => self.receive_translation(payload, now)?,
            CONVERSATE => {
                self.receive_conversate(payload);
                if cmd == Some(2) && get_bytes(&fields, 4).is_some() {
                    let (notes, selected) = self.apps.notes.conversate_prep_notes();
                    let menu = json!({"transcribe":1,"aiCue":1,"curLangKey":"ko","langList":[
                        {"key":"ko","text":"Korean"},{"key":"en","text":"English"}
                    ]});
                    let packet = wire::conversate_prep_note_list(
                        self.app_magic()?,
                        &notes,
                        selected,
                        Some(&menu),
                        3,
                    );
                    self.send_glass(CONVERSATE, packet)?;
                }
            }
            QUICKLIST => self.receive_quicklist(payload)?,
            TP => {
                let reader = Reader::new(payload);
                if let Some(status) = reader.message(7)
                    && status.int(2).unwrap_or_default() == 0
                    && !self.app_magic_matches(TP, &reader)
                {
                    self.teleprompt_control_applied(status.int(1).unwrap_or_default() as u64);
                }
                if let Some(scroll) = reader.message(11)
                    && let Some(script) = self.apps.script.as_mut()
                    && let Some(page) = scroll.int(1).and_then(|value| usize::try_from(value).ok())
                    && page < script.pages.len()
                {
                    script.current = page;
                }
                if let Some(id) = reader.message(9).and_then(|f| f.text(1)) {
                    self.start_script(&id, now)?;
                }
                if reader.has(8) {
                    self.send_script_catalog()?;
                }
                if let Some(page) = reader.message(10) {
                    self.send_page(page.int(1).unwrap_or_default().max(0) as usize)?;
                }
                if let Some(mode) = reader
                    .message(15)
                    .and_then(|v| v.int(1))
                    .and_then(|value| u32::try_from(value).ok())
                {
                    let reply = wire::teleprompt_mode_switch_response(self.app_magic()?, 0, 169);
                    self.send_glass(TP, reply)?;
                    if let Some(script) = self.apps.script.as_mut() {
                        script.scroll_mode = Some(mode);
                    }
                }
                if reader.has(17) {
                    self.apps.script = None;
                }
            }
            AUDIO if cmd == Some(161) => {
                if let Some(status) = get_bytes(&fields, 4) {
                    self.apps.audio_result = get_varint(&parse_fields(status)?, 1);
                    self.apps.audio_active = false;
                }
            }
            SYNC_INFO if cmd == Some(1) => {
                let Some(data) = get_bytes(&fields, 3) else {
                    return Ok(());
                };
                let data = parse_fields(data)?;
                let foreground = get_varint(&data, 2).unwrap_or_default();
                self.apps.quicklist_foreground_sync = foreground == u64::from(QUICKLIST);
                // Firmware supplies its own magic for OS_NOTIFY.
                if self
                    .apps
                    .sync_info_deadline
                    .take()
                    .is_some_and(|deadline| now < deadline)
                {
                    self.log_session_status("SYNC_INFO_RX", DeviceRole::G2Right, 0, 0);
                }
                if foreground == u64::from(CONVERSATE)
                    && let Some(c) = self.apps.conversation.as_mut()
                    && c.awaiting_open
                {
                    c.next = c.next.min(now.saturating_add(2100));
                    c.awaiting_open = false;
                }
            }
            TERMINAL => self.receive_terminal(cmd, &Reader::new(payload), now)?,
            _ => {}
        }
        Ok(())
    }
    pub(super) fn app_confirmed(&mut self, sid: u8, cmd: u64) -> Result<()> {
        if sid == TRANSCRIBE && cmd == 4 {
            self.apps.transcribe_active = false;
            self.apps.transcribe_close = AppOperationPhase::Confirmed;
        }
        if sid == AUDIO {
            self.apps.audio_active = cmd == 1 && self.apps.audio_result.is_none();
        }
        if sid == CONVERSATE {
            match cmd {
                2 => {
                    self.apps.conversation = None;
                    self.apps.conversate_view.finish();
                }
                3 if self.apps.conversate_view.active => self.apps.conversate_view.paused = true,
                4 => self.apps.conversate_view.paused = false,
                _ => {}
            }
        }
        if sid == TP {
            self.teleprompt_control_applied(cmd);
        }
        if sid == QUICKLIST && cmd == 1 {
            self.quicklist_response(3)?;
        }
        Ok(())
    }

    fn app_magic_matches(&self, service: u8, reader: &Reader) -> bool {
        matches!(self.links[0].pending, Some(Pending::App { service: expected, magic, .. })
            if service == expected && reader.int(2) == Some(magic.into()))
    }

    fn teleprompt_control_applied(&mut self, cmd: u64) {
        if cmd == 4 {
            self.apps.script = None;
        } else if let Some(script) = self.apps.script.as_mut() {
            match cmd {
                1 | 3 => script.playing = true,
                2 => script.playing = false,
                _ => {}
            }
        }
    }
}

pub(super) fn app_response(
    fields: &[super::Field<'_>],
    sid: u8,
    command: Option<u64>,
    sent: u64,
) -> Result<Option<u64>> {
    let (field, code) = match (sid, command) {
        (TRANSCRIBE, _) => (5, 2),
        (18, Some(166)) => (12, 2),
        (CONVERSATE, Some(162)) => (10, 1),
        (AUDIO, Some(162)) => (5, 1),
        _ => return Ok(None),
    };
    let Some(body) = get_bytes(fields, field) else {
        return Ok(None);
    };
    let nested = parse_fields(body)?;
    if matches!(sid, TRANSCRIBE | 18) && get_varint(&nested, 1) != Some(sent) {
        return Ok(None);
    }
    Ok(Some(get_varint(&nested, code).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompanionSession, EffectKind, G2_NOTIFY, g2};
    fn ready() -> CompanionSession {
        let app = CompanionSession::new();
        let mut s = app.inner.lock().unwrap();
        s.links[0].snapshot.phase = LinkPhase::Ready;
        s.links[0].snapshot.generation = 1;
        s.links[0].snapshot.mtu = 247;
        drop(s);
        app
    }
    fn send(app: &CompanionSession, id: &str, p: Value) {
        app.perform_action(format!("action.glassapps.g2-{id}"), p.to_string())
            .unwrap();
    }
    fn receive(app: &CompanionSession, sid: u8, data: Vec<u8>, now: i64) {
        for frame in g2::encode_frame(&data, sid, 0, 247, 2, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), frame, now)
                .unwrap();
        }
    }
    fn drain(app: &CompanionSession, sid: u8) -> Vec<Vec<u8>> {
        let mut receiver = g2::G2Reassembler::default();
        app.drain_effects()
            .into_iter()
            .filter(|v| v.kind == EffectKind::Write)
            .filter_map(|effect| {
                let msg = receiver.feed(&effect.data, None)?;
                assert!(msg.crc_ok);
                assert_eq!(msg.sid, sid);
                Some(msg.payload)
            })
            .collect()
    }

    fn commands(packets: &[Vec<u8>]) -> Vec<i64> {
        packets
            .iter()
            .map(|packet| Reader::new(packet).int(1).unwrap())
            .collect()
    }

    #[test]
    fn pasted_conversate_transcript_streams_unicode_and_finishes_with_host_summary() {
        let app = ready();
        let text = "한글과 English 🙂. ".repeat(30).trim().to_owned();
        send(
            &app,
            "conversate-start",
            json!({"text": text, "summary": "On-device summary"}),
        );
        assert_eq!(commands(&drain(&app, CONVERSATE)), [1]);
        assert!(app.conversate_snapshot().active);
        receive(&app, 13, vec![8, 1, 16, 55, 26, 2, 16, 11], 0);
        let mut parts = Vec::new();
        let mut end_flags = Vec::new();
        for tick in (2100..=4500).step_by(600) {
            app.tick(tick).unwrap();
            for packet in drain(&app, CONVERSATE) {
                let msg = Reader::new(&packet);
                assert!(!msg.has(7));
                if let Some(body) = msg.message(8) {
                    let chunk = body.text(1).unwrap();
                    assert!(chunk.chars().count() <= 120);
                    parts.push(chunk);
                    end_flags.push(body.int(2).unwrap());
                }
            }
        }
        assert!(parts.len() > 1);
        assert_eq!(parts.concat(), text);
        assert_eq!(end_flags.iter().sum::<i64>(), 1);
        assert_eq!(end_flags.last(), Some(&1));
        let snap = app.conversate_snapshot();
        assert_eq!(snap.turns, parts);
        assert_eq!(snap.summary.as_deref(), Some("On-device summary"));
        assert!(!snap.demo && !snap.active && !snap.summary_is_preview && snap.tags.is_empty());
    }

    #[test]
    fn conversate_demo_finishes_with_tags_and_stops_heartbeat() {
        let app = ready();
        send(&app, "conversate-start", json!({"demo": true}));
        assert_eq!(commands(&drain(&app, CONVERSATE)), [1]);
        receive(&app, 13, vec![8, 1, 16, 55, 26, 2, 16, 11], 0);
        let mut wire_tags = Vec::new();
        for now in [2100, 2180, 2780, 2860, 3460, 3540, 4140] {
            app.tick(now).unwrap();
            for packet in drain(&app, CONVERSATE) {
                if let Some(tag) = Reader::new(&packet).message(7) {
                    wire_tags.push(tag);
                }
            }
        }
        let view = app.conversate_snapshot();
        assert!(view.demo && !view.active && view.summary_is_preview);
        assert_eq!(view.turns.len(), 4);
        assert_eq!(view.tags, ["GENERAL", "KEY", "KEY"]);
        assert_eq!(wire_tags.len(), 3);
        for (index, tag) in wire_tags.iter().enumerate() {
            assert_eq!(tag.text(2).as_ref(), Some(&view.tags[index]));
            assert_eq!(tag.text(3).as_ref(), Some(&view.turns[index]));
        }
        assert_eq!(
            view.summary.as_deref(),
            Some(
                "Conversation summary: The first agenda item is protocol cleanup. / You can use the glasses and ring without Even. / We will finish testing by next week."
            )
        );
        app.tick(8000).unwrap();
        assert!(drain(&app, CONVERSATE).is_empty());
    }

    #[test]
    fn glasses_close_during_conversation_discards_remaining_steps() {
        let app = ready();
        send(&app, "conversate-start", json!({"demo": true}));
        drain(&app, CONVERSATE);
        receive(&app, 13, vec![8, 1, 16, 55, 26, 2, 16, 11], 0);
        app.tick(2100).unwrap();
        assert_eq!(commands(&drain(&app, CONVERSATE)), [6]);
        app.tick(2180).unwrap();
        let tag = drain(&app, CONVERSATE);
        assert_eq!(commands(&tag), [5]);
        receive(
            &app,
            CONVERSATE,
            vec![8, 161, 1, 16, 50, 74, 4, 8, 2, 16, 0],
            2180,
        );
        app.tick(5000).unwrap();
        assert!(drain(&app, CONVERSATE).is_empty());
        let view = app.conversate_snapshot();
        assert!(!view.active);
        assert_eq!(view.turns.len(), 1);
    }

    #[test]
    fn navigation_takes_over_a_paused_conversation() {
        let app = ready();
        send(&app, "conversate-start", json!({"demo": true}));
        drain(&app, CONVERSATE);
        receive(
            &app,
            CONVERSATE,
            vec![8, 161, 1, 16, 50, 74, 4, 8, 3, 16, 0],
            10,
        );
        assert!(app.conversate_snapshot().paused);
        app.tick(3000).unwrap();
        assert_eq!(commands(&drain(&app, CONVERSATE)), [255]);
        send(
            &app,
            "navigation-start",
            json!({"destination": "Seoul Station"}),
        );
        assert!(!app.conversate_snapshot().active);
        assert_eq!(commands(&drain(&app, 8)), [5, 2]);
        app.tick(7000).unwrap();
        assert!(!drain(&app, 8).is_empty());
    }

    #[test]
    fn navigation_restart_waits_for_device_exit_from_arrival() {
        let app = ready();
        app.tick(0).unwrap();
        send(&app, "navigation-arrive", json!({}));
        assert_eq!(commands(&drain(&app, 8)), [11]);
        send(
            &app,
            "navigation-start",
            json!({"destination": "Seoul Station"}),
        );
        app.tick(3000).unwrap();
        assert!(drain(&app, 8).is_empty());
        receive(&app, 8, vec![8, 13, 16, 1], 3001);
        assert_eq!(commands(&drain(&app, 8)), [5, 2]);
        assert_eq!(app.snapshot().navigation.destination, "Seoul Station");
    }

    #[test]
    fn a_translation_that_the_glasses_close_gets_no_more_heartbeats() {
        let app = ready();
        let open = vec![8, 161, 1, 16, 21, 26, 2, 8, 1];
        receive(&app, 5, open.clone(), 10);
        app.tick(3010).unwrap();
        assert_eq!(commands(&drain(&app, 5)), [255]);
        // Firmware 2.5.1.12 sent this frame when a notification page replaced the translation.
        receive(&app, 5, vec![8, 161, 1, 16, 102, 42, 2, 8, 2], 3500);
        let view = app.snapshot().translation;
        assert!(!view.active && !view.streaming && view.error.is_none());
        app.tick(9_000).unwrap();
        assert!(drain(&app, 5).is_empty());

        receive(&app, 5, open, 9_100);
        receive(
            &app,
            5,
            vec![8, 161, 1, 16, 103, 42, 4, 8, 2, 16, 3],
            60_200,
        );
        let view = app.snapshot().translation;
        assert!(view.active && !view.streaming);
        assert_eq!(
            view.error.as_deref(),
            Some("Translate notification error 3")
        );
    }

    #[test]
    fn translate_glasses_open_streams_explicit_samples_then_recurring_heartbeat() {
        let app = ready();
        let params = json!({"languagePair":"en-zh","samples":[
            {"source":"one","target":"一"}, {"source":"two","target":"二"},
            {"source":"three","target":"三"}
        ]});
        send(&app, "translate-set-language-pair", params);
        assert!(app.drain_effects().is_empty());
        // NOTIFY carrying an OPEN control, as captured by the source test.
        let glasses_open = vec![
            8, 161, 1, 16, 21, 26, 11, 8, 1, 18, 5, b'e', b'n', b'-', b'z', b'h', 24, 1,
        ];
        receive(&app, 5, glasses_open.clone(), 10);
        let view = app.snapshot().translation;
        assert!(view.active && view.streaming);
        assert_eq!(view.language_pair, "en-zh");
        for (step, target) in ["一", "二", "三"].iter().enumerate() {
            app.tick(10 + 900 * step as i64).unwrap();
            let packets = drain(&app, 5);
            assert_eq!(commands(&packets), [2]);
            let result = Reader::new(&packets[0]).message(4).unwrap();
            assert_eq!(result.text(2).as_deref(), Some(*target));
            assert_eq!(result.int(4), Some(i64::from(step == 2)));
        }
        for now in [2710, 5710] {
            app.tick(now).unwrap();
            assert_eq!(commands(&drain(&app, 5)), [255]);
        }
        // The samples are single-use and never reappear on an unconfigured OPEN.
        receive(&app, 5, glasses_open, 5800);
        app.tick(5800).unwrap();
        assert!(
            drain(&app, 5).is_empty(),
            "the glasses refuse a heartbeat while their page opens"
        );
        app.tick(8800).unwrap();
        assert_eq!(commands(&drain(&app, 5)), [255]);
        assert!(app.snapshot().translation.last_target.is_none());
    }

    #[test]
    fn translate_outer_rejection_is_correlated_and_never_retried() {
        let app = ready();
        app.tick(0).unwrap();
        send(&app, "translate-control", json!({"command":1}));
        drain(&app, 5);
        let flags = g2::encode_flags(false, 9, false, 0);
        for (magic, generation, still_pending) in [(2, 1, true), (1, 0, true), (1, 1, false)] {
            let payload = [8, 2, 16, magic, 58, 0];
            for frame in g2::encode_frame(&payload, 5, flags, 247, 2, 2, 1) {
                app.receive_notification(
                    DeviceRole::G2Right,
                    generation,
                    G2_NOTIFY.into(),
                    frame,
                    1,
                )
                .unwrap();
            }
            assert_eq!(
                app.snapshot().pending_app_service,
                still_pending.then_some(5)
            );
            assert_eq!(app.snapshot().links[0].phase, LinkPhase::Ready);
        }
        assert!(
            app.snapshot()
                .translation
                .error
                .unwrap()
                .contains("result code 9")
        );
        app.tick(11000).unwrap();
        assert!(app.drain_effects().is_empty());
    }

    #[test]
    fn translate_rejection_for_another_magic_leaves_the_timeout_in_charge() {
        let app = ready();
        app.tick(0).unwrap();
        send(&app, "translate-control", json!({"command":1}));
        drain(&app, 5);
        app.tick(1).unwrap();
        let flags = g2::encode_flags(false, 9, false, 0);
        for frame in g2::encode_frame(&[8, 2, 16, 255, 58, 0], 5, flags, 247, 2, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), frame, 2)
                .unwrap();
        }
        assert!(app.snapshot().error.is_none());
        app.tick(10001).unwrap();
        let retry = drain(&app, 5);
        assert_eq!(commands(&retry), [1]);
        assert_eq!(Reader::new(&retry[0]).int(2), Some(2));
        app.tick(20001).unwrap();
        assert_eq!(app.snapshot().pending_app_service, None);
        assert_eq!(
            app.snapshot().translation.error.as_deref(),
            Some("Timed out waiting for device response")
        );
    }

    #[test]
    fn translate_retry_ack_from_prior_generation_cannot_open_a_new_session() {
        let app = ready();
        app.tick(0).unwrap();
        send(
            &app,
            "translate-control",
            json!({"command":1,"samples":[{"source":"old","target":"old"}]}),
        );
        drain(&app, 5);
        app.tick(1).unwrap();
        app.tick(10001).unwrap();
        assert_eq!(commands(&drain(&app, 5)), [1]);
        app.disconnect(DeviceRole::G2Right).unwrap();
        app.drain_effects();
        {
            let mut state = app.inner.lock().unwrap();
            state.links[0].snapshot.phase = LinkPhase::Ready;
            // Exercise the old generation with the exact magic of the new request.
            state.magic = 1;
        }
        send(
            &app,
            "translate-control",
            json!({"command":1,"languagePair":"en-ko"}),
        );
        let request = drain(&app, 5);
        assert_eq!(Reader::new(&request[0]).int(2), Some(2));
        receive(&app, 5, vec![8, 2, 16, 2, 58, 0], 10003);
        assert_eq!(app.snapshot().pending_app_service, Some(5));
        assert!(!app.snapshot().translation.active);
        let generation = app.snapshot().links[0].generation;
        for frame in g2::encode_frame(&[8, 2, 16, 2, 58, 0], 5, 0, 247, 2, 2, 1) {
            app.receive_notification(
                DeviceRole::G2Right,
                generation,
                G2_NOTIFY.into(),
                frame,
                10004,
            )
            .unwrap();
        }
        app.tick(13004).unwrap();
        assert_eq!(commands(&drain(&app, 5)), [255]);
        assert_eq!(app.snapshot().translation.language_pair, "en-ko");
    }

    #[test]
    fn app_request_magic_stays_reserved_across_allocator_wrap() {
        let app = ready();
        send(&app, "translate-control", json!({"command":1}));
        let request = drain(&app, 5);
        let pending = Reader::new(&request[0]).int(2);
        for now in 1..=260 {
            receive(
                &app,
                5,
                wire::translate_lang_switch_request(200, "ja-en"),
                now,
            );
            let reply = drain(&app, 5);
            assert_eq!(commands(&reply), [165]);
            assert_ne!(Reader::new(&reply[0]).int(2), pending);
        }
        assert_eq!(app.snapshot().pending_app_service, Some(5));
        receive(&app, 5, vec![8, 2, 16, 1, 58, 0], 300);
        assert!(app.snapshot().translation.active);
        let reused = (301..=555).any(|now| {
            receive(
                &app,
                5,
                wire::translate_lang_switch_request(200, "ja-en"),
                now,
            );
            let reply = drain(&app, 5);
            Reader::new(&reply[0]).int(2) == pending
        });
        assert!(reused);
    }

    #[test]
    fn quicklist_count_only_echo_preserves_items_and_inbound_item_updates_by_uid() {
        let app = ready();
        send(
            &app,
            "quicklist-sync",
            json!({"items":[
                {"uid":4294967295_i64,"title":"Saved title","completed":false},
                {"uid":2,"title":"Omitted from echo","completed":true}
            ]}),
        );
        let effects = app.drain_effects();
        for effect in effects {
            app.report_effect_result(effect.effect_id, effect.generation, None)
                .unwrap();
        }
        assert_eq!(app.snapshot().pending_app_service, Some(QUICKLIST));
        receive(&app, QUICKLIST, vec![8, 2, 16, 1, 34, 4, 8, 1, 16, 2], 10);
        assert_eq!(app.snapshot().pending_app_service, None);
        assert_eq!(
            app.quicklist_items()
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["Saved title", "Omitted from echo"]
        );
        send(
            &app,
            "quicklist-toggle",
            json!({"uid":4294967295_i64,"index":0,"title":"Saved title","completed":true}),
        );
        drain(&app, QUICKLIST);
        receive(
            &app,
            QUICKLIST,
            even_protocol::util::hex_to_bytes("080110021a0d08ffffffffffffffffff011801").unwrap(),
            11,
        );
        assert_eq!(commands(&drain(&app, QUICKLIST)), [3]);
        assert_eq!(app.snapshot().pending_app_service, None);
        receive(&app, QUICKLIST, vec![8, 2, 16, 99, 34, 4, 8, 1, 16, 2], 12);
        assert_eq!(app.quicklist_items().len(), 2);
        assert_eq!(app.quicklist_items()[0].text, "Saved title");
        let item = |magic, id, done, title: &str| {
            let mut body = Vec::new();
            put_int(&mut body, 1, id);
            put_int(&mut body, 3, done);
            put_bytes(&mut body, 5, title.as_bytes());
            package(1, magic, 3, &body)
        };
        receive(&app, QUICKLIST, item(5, u64::MAX, 1, "Renamed"), 20);
        receive(&app, QUICKLIST, item(6, 7777, 0, "From glasses"), 30);
        let items = app.quicklist_items();
        assert_eq!(
            (items[0].id, items[0].text.as_str(), items[0].done),
            (4294967295, "Renamed", true)
        );
        assert_eq!(
            (items[2].id, items[2].text.as_str(), items[2].done),
            (7777, "From glasses", false)
        );
    }

    #[test]
    fn quicklist_toggle_completes_only_on_item_reply_and_sends_write_only_event_ack() {
        let app = ready();
        send(
            &app,
            "quicklist-toggle",
            json!({"uid":7,"index":0,"title":"Private checklist","completed":true}),
        );
        assert_eq!(commands(&drain(&app, QUICKLIST)), [1]);
        receive(&app, QUICKLIST, vec![8, 3, 16, 1, 74, 4, 8, 2, 16, 0], 10);
        assert_eq!(app.snapshot().pending_app_service, Some(QUICKLIST));
        assert!(app.drain_effects().is_empty());
        receive(&app, QUICKLIST, vec![8, 3, 16, 1, 74, 4, 8, 1, 16, 0], 20);
        assert_eq!(
            drain(&app, QUICKLIST),
            [vec![8, 3, 16, 2, 74, 4, 8, 3, 16, 0]]
        );
        assert_eq!(app.snapshot().pending_app_service, None);
        app.tick(11000).unwrap();
        assert!(app.drain_effects().is_empty());
        assert!(app.snapshot().error.is_none());
    }

    #[test]
    fn quicklist_toggle_times_out_if_comm_resp_names_mult_items() {
        let app = ready();
        send(
            &app,
            "quicklist-toggle",
            json!({"uid":7,"index":0,"title":"Item","completed":true}),
        );
        drain(&app, QUICKLIST);
        app.tick(0).unwrap();
        receive(&app, QUICKLIST, vec![8, 3, 16, 1, 74, 4, 8, 2, 16, 0], 10);
        app.tick(10000).unwrap();
        assert_eq!(commands(&drain(&app, QUICKLIST)), [1]);
        receive(
            &app,
            QUICKLIST,
            vec![8, 3, 16, 2, 74, 4, 8, 2, 16, 0],
            10010,
        );
        app.tick(20000).unwrap();
        assert_eq!(app.snapshot().pending_app_service, None);
        assert_eq!(
            app.snapshot().error.as_deref(),
            Some("Timed out waiting for device response")
        );
        assert!(
            app.drain_effects()
                .iter()
                .all(|effect| effect.data.get(6) != Some(&QUICKLIST))
        );
    }

    #[test]
    fn quicklist_add_above_the_bound_leaves_saved_rows_and_sends_no_write() {
        let app = ready();
        let items: Vec<_> = (1..=200)
            .map(|uid| json!({"uid":uid,"title":format!("Task {uid}"),"completed":false}))
            .collect();
        send(&app, "quicklist-sync", json!({"items":items}));
        drain(&app, QUICKLIST);
        receive(
            &app,
            QUICKLIST,
            vec![8, 2, 16, 1, 34, 5, 8, 1, 16, 200, 1],
            1,
        );
        let saved = app.quicklist_items();
        assert_eq!(saved.len(), 200);
        let add = json!({"items":[{"uid":201,"title":"Extra","completed":false}]});
        let error = app
            .perform_action("action.glassapps.g2-quicklist-add".into(), add.to_string())
            .unwrap_err();
        assert!(error.to_string().contains("Quicklist is full"));
        assert_eq!(app.quicklist_items(), saved);
        assert!(app.drain_effects().is_empty());
    }

    #[test]
    fn note_draft_validates_before_refresh_and_serves_second_page_with_large_request_id() {
        let app = ready();
        let id = "9007199254740993";
        let blank = json!({"noteId":id,"notes":[{"id":id,"title":"Blank","body":"  "}]});
        assert!(
            app.perform_action(
                "action.glassapps.g2-note-simulate-draft-save".into(),
                blank.to_string()
            )
            .is_err()
        );
        assert!(app.drain_effects().is_empty());
        let note = json!({"id":id,"title":"Private note","body":"1\r\n2\r3\n4\n5\n6\n7\n8\n9"});
        send(
            &app,
            "note-simulate-draft-save",
            json!({"noteId":id,"notes":[note]}),
        );
        let packets = drain(&app, 18);
        assert_eq!(commands(&packets), [166, 1]);
        assert_eq!(
            Reader::new(&packets[0]).message(12).unwrap().int(1),
            Some(167)
        );
        assert_eq!(Reader::new(&packets[1]).message(3).unwrap().int(2), Some(2));
        assert_eq!(app.snapshot().pending_app_service, None);
        let mut wire_id = vec![0; 16];
        wire_id[8..].copy_from_slice(&[0, 32, 0, 0, 0, 0, 0, 1]);
        receive(
            &app,
            18,
            wire::note_page_request(55, &wire_id, 1, 4_294_967_295, 164),
            10,
        );
        let packets = drain(&app, 18);
        let page = Reader::new(&packets[0]).message(5).unwrap();
        assert_eq!(page.bytes(1), Some(wire_id.as_slice()));
        assert_eq!(page.int(2), Some(1));
        assert_eq!(page.int(3), Some(1));
        assert_eq!(page.text(4).as_deref(), Some("9"));
        assert_eq!(page.int(5), Some(8));
        assert_eq!(page.int(6), Some(4_294_967_295));
        receive(
            &app,
            18,
            wire::note_page_request(56, &wire_id, 9, 1, 164),
            20,
        );
        let packets = drain(&app, 18);
        let missing = Reader::new(&packets[0]).message(5).unwrap();
        assert_eq!(missing.int(7), Some(7));
    }

    #[test]
    fn teleprompt_pause_remains_pending_until_comm_resp() {
        let app = ready();
        send(
            &app,
            "teleprompt-present",
            json!({"fileId":"script-a","text":"1\n2\n3\n4\n5"}),
        );
        drain(&app, TP);
        app.perform_action(
            "action.glassapps.g2-teleprompt-control".into(),
            json!({"command":2}).to_string(),
        )
        .unwrap();
        drain(&app, TP);
        receive(&app, TP, vec![8, 161, 1, 16, 3, 58, 4, 8, 3, 16, 0], 10);
        assert_eq!(app.snapshot().pending_app_service, Some(TP));
        assert!(app.teleprompt_snapshot().unwrap().playing);
        receive(&app, TP, vec![8, 166, 1, 16, 3, 98, 0], 20);
        assert_eq!(app.snapshot().pending_app_service, None);
        let snapshot = app.teleprompt_snapshot().unwrap();
        assert_eq!(snapshot.file_id, "script-a");
        assert_eq!(snapshot.total_pages, 2);
        assert!(!snapshot.playing);
        receive(&app, TP, vec![8, 161, 1, 16, 99, 58, 4, 8, 4, 16, 0], 30);
        assert!(app.teleprompt_snapshot().is_none());
        app.tick(5000).unwrap();
        assert!(app.drain_effects().is_empty());
    }
    #[test]
    fn single_quicklist_mutation_sends_the_low_32_bits_of_its_uid_and_is_correlated() {
        use even_protocol::util::hex_to_bytes;
        let golden = hex_to_bytes(
            "080110011a2208ffffffff0f100218012080c0d99ca8342a0deb8f99eab8b0ed999420e29c933000",
        )
        .unwrap();
        for (id, reply, failed) in [
            (-1_i64, "080310014a0408011000", false),
            (4294967295, "080310014a0408011003", true),
            (8589934591, "", false),
        ] {
            let app = ready();
            send(
                &app,
                "quicklist-toggle",
                json!({"uid":id,"index":2,"completed":true,"title":"동기화 ✓","timestamp":1797504000000_i64}),
            );
            assert_eq!(drain(&app, 12), std::slice::from_ref(&golden));
            for unrelated in ["080310024a0408011000", "080310014a0408021000"] {
                receive(&app, 12, hex_to_bytes(unrelated).unwrap(), 10);
                assert_eq!(app.snapshot().pending_app_service, Some(12));
            }
            receive(
                &app,
                12,
                if reply.is_empty() {
                    golden.clone()
                } else {
                    hex_to_bytes(reply).unwrap()
                },
                20,
            );
            assert_eq!(app.snapshot().pending_app_service, None);
            assert_eq!(app.snapshot().error.is_some(), failed);
        }
    }
    #[test]
    fn timeout_retries_only_with_fresh_magic_and_explicit_error_is_terminal() {
        let app = ready();
        app.tick(0).unwrap();
        send(
            &app,
            "translate-control",
            json!({"command":1,"samples":[{"source":"source","target":"target"}]}),
        );
        assert_eq!(drain(&app, 5), [wire::translate_open(1, "en-ja", true)]);
        app.tick(10).unwrap();
        app.tick(10010).unwrap();
        assert_eq!(drain(&app, 5), [wire::translate_open(2, "en-ja", true)]);
        receive(&app, 5, wire::translate_response(1, 0), 10011);
        assert_eq!(app.snapshot().pending_app_service, Some(5));
        assert!(!app.inner.lock().unwrap().apps.translation.view.active);
        receive(&app, 5, wire::translate_response(2, 0), 10015);
        assert_eq!(app.snapshot().pending_app_service, None);
        app.tick(10016).unwrap();
        assert_eq!(
            drain(&app, 5),
            [wire::translate_result(3, "source", "target", 0, 1, "")]
        );
        let app = ready();
        app.tick(0).unwrap();
        send(&app, "translate-control", json!({"command":1}));
        assert_eq!(drain(&app, 5).len(), 1);
        receive(&app, 5, wire::translate_response(1, 2), 1);
        app.tick(11000).unwrap();
        assert!(app.drain_effects().is_empty());
        assert!(
            app.inner
                .lock()
                .unwrap()
                .apps
                .translation
                .view
                .error
                .is_some()
        );
    }

    #[test]
    fn quicklist_ends_on_second_timeout_and_does_not_expose_text() {
        let app = ready();
        send(
            &app,
            "quicklist-add",
            json!({"items":[{"uid":12,"completed":true,"title":"private memo"}]}),
        );
        let request = drain(&app, 12);
        assert_eq!(request.len(), 1);
        let diagnostic = format!("{:?}", app.inner.lock().unwrap().links[0].pending);
        assert!(diagnostic.contains("[redacted]") && !diagnostic.contains("private memo"));
        app.tick(0).unwrap();
        app.tick(10000).unwrap();
        let retry = drain(&app, 12);
        assert_eq!(retry.len(), 1);
        assert_ne!(request, retry);
        assert_eq!(&request[0][4..], &retry[0][4..]);
        app.tick(20000).unwrap();
        assert_eq!(app.snapshot().pending_app_service, None);
        assert!(app.snapshot().error.is_some());
        assert!(
            app.drain_effects()
                .iter()
                .all(|e| e.data.get(6) != Some(&12))
        );
    }
    #[test]
    fn translation_change_waits_for_new_ack_and_discards_previous_stream() {
        let app = ready();
        let state = || app.inner.lock().unwrap().apps.translation.view.clone();
        let id = "translate-set-language-pair";
        send(&app, id, json!({"languagePair":"  en-ja   "}));
        assert_eq!(state().language_pair, "en-ja");
        assert!(app.drain_effects().is_empty());
        send(
            &app,
            "translate-control",
            json!({"command":1,"languagePair":"en-ja","useAudio":true,"samples":[{"source":"old","target":"古い"}]}),
        );
        assert_eq!(drain(&app, 5), [wire::translate_open(1, "en-ja", true)]);
        receive(&app, 5, wire::translate_notify(1, 3, 0), 10);
        assert!(!state().active);
        receive(&app, 5, wire::translate_response(1, 0), 11);
        assert!(state().active && state().streaming);
        send(
            &app,
            id,
            json!({"languagePair":"ko-en","useAudio":false,"samples":[{"source":"일","target":"one"},{"source":"이","target":"two"}]}),
        );
        assert_eq!(drain(&app, 5), [wire::translate_open(2, "ko-en", false)]);
        assert!(!state().streaming);
        receive(&app, 5, wire::translate_response(1, 0), 12);
        app.tick(500).unwrap();
        assert!(app.drain_effects().is_empty());
        receive(&app, 5, wire::translate_notify(2, 1, 0), 600);
        app.tick(600).unwrap();
        assert_eq!(
            drain(&app, 5),
            [wire::translate_result(3, "일", "one", 0, 0, "")]
        );
        assert_eq!(state().last_source.as_deref(), Some("일"));
        app.tick(1499).unwrap();
        assert!(app.drain_effects().is_empty());
        app.tick(1500).unwrap();
        assert_eq!(
            drain(&app, 5),
            [wire::translate_result(4, "이", "two", 0, 1, "")]
        );
        assert_eq!(state().last_target.as_deref(), Some("two"));
        send(&app, "translate-control", json!({"command":3}));
        drain(&app, 5);
        receive(&app, 5, wire::translate_notify(5, 3, 0), 1600);
        assert!(state().paused);
        app.tick(2400).unwrap();
        assert_eq!(drain(&app, 5), [wire::translate_heartbeat(6)]);
        send(&app, "translate-control", json!({"command":4}));
        drain(&app, 5);
        receive(&app, 5, wire::translate_notify(7, 4, 0), 2550);
        assert!(!state().paused);
        send(&app, "translate-control", json!({"command":2}));
        drain(&app, 5);
        assert!(!state().streaming);
        receive(&app, 5, wire::translate_notify(8, 2, 0), 3050);
        assert!(!state().active);
        app.tick(4000).unwrap();
        assert!(app.drain_effects().is_empty());
    }

    #[test]
    fn translation_rejection_language_switch_and_inbound_result() {
        let app = ready();
        send(&app, "translate-control", json!({"command":1,"demo":true}));
        drain(&app, 5);
        receive(&app, 5, wire::translate_response(1, 2), 30);
        assert!(!app.inner.lock().unwrap().apps.translation.view.streaming);
        receive(&app, 5, wire::translate_lang_switch_request(20, "ko"), 50);
        assert_eq!(drain(&app, 5), [wire::translate_lang_switch_response(2, 0)]);
        receive(
            &app,
            5,
            wire::translate_result(40, "Bonjour", "Hello", 0, 0, ""),
            55,
        );
        let view = app.snapshot().translation;
        assert_eq!(view.last_source.as_deref(), Some("Bonjour"));
        assert_eq!(view.last_target.as_deref(), Some("Hello"));
        receive(
            &app,
            5,
            wire::translate_result(21, "one", "하나", 0, 1, ""),
            60,
        );
        let view = app.inner.lock().unwrap().apps.translation.view.clone();
        assert!(view.active);
        assert_eq!(view.last_target.as_deref(), Some("하나"));
    }
    #[test]
    fn audio_report_response_matches_magic_and_status_ends_recording() {
        let app = ready();
        send(
            &app,
            "audio-report-start",
            json!({"prompt":"private speech"}),
        );
        drain(&app, AUDIO);
        assert!(!app.snapshot().audio_report_active);
        receive(&app, AUDIO, wire::audio_report_comm_resp(2, 0, 162), 10);
        assert_eq!(app.snapshot().pending_app_service, Some(AUDIO));
        receive(&app, AUDIO, wire::audio_report_comm_resp(1, 0, 162), 20);
        assert!(app.snapshot().audio_report_active);
        receive(&app, AUDIO, wire::audio_report_status_notify(8, 1, 161), 30);
        let s = app.snapshot();
        assert!(!s.audio_report_active);
        assert_eq!(s.audio_report_result, Some(1));
        assert!(!format!("{s:?}").contains("private speech"));
        send(&app, "audio-report-start", json!({}));
        receive(&app, AUDIO, wire::audio_report_comm_resp(2, 5, 162), 40);
        assert!(!app.snapshot().audio_report_active);
        assert!(app.snapshot().error.unwrap().contains("(5)"));
        send(&app, "audio-report-start", json!({}));
        receive(&app, AUDIO, wire::audio_report_comm_resp(3, 0, 162), 50);
        send(&app, "audio-report-stop", json!({}));
        receive(&app, AUDIO, wire::audio_report_comm_resp(4, 0, 162), 60);
        assert!(!app.snapshot().audio_report_active);
    }

    #[test]
    fn transcription_controls_wait_for_matching_command() {
        let app = ready();
        send(&app, "transcribe-stop", json!({}));
        receive(&app, TRANSCRIBE, wire::transcribe_notify(1, 3, 0, 161), 50);
        assert_eq!(app.snapshot().pending_app_service, Some(TRANSCRIBE));
        receive(&app, TRANSCRIBE, wire::transcribe_notify(1, 4, 0, 161), 60);
        assert_eq!(app.snapshot().pending_app_service, None);
    }

    #[test]
    fn teleprompt_catalog_selection_paging_and_mode_switch() {
        let app = ready();
        let files = json!([{"fileId":"custom","filename":"Intro","text":"script"},{"fileId":"note-a","filename":"Note","text":"1\r\n2\n3\n4\n5"}]);
        send(
            &app,
            "teleprompt-present",
            json!({"fileId":"custom","title":"Intro","text":"script","files":files}),
        );
        let packets = drain(&app, TP);
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[1], wire::teleprompt_page_data(2, 0, 1, "script", 3));
        send(&app, "teleprompt-request-file-list", json!({"files":files}));
        assert_eq!(
            drain(&app, TP),
            [wire::teleprompt_file_list(3, &files, 1, 2)]
        );
        receive(&app, TP, wire::teleprompt_file_list_request(33, 162), 20);
        assert_eq!(
            drain(&app, TP),
            [wire::teleprompt_file_list(4, &files, 1, 2)]
        );
        receive(
            &app,
            TP,
            wire::teleprompt_file_select(34, "note-a", 163),
            21,
        );
        assert_eq!(
            drain(&app, TP)[1],
            wire::teleprompt_page_data(6, 0, 4, "1\n2\n3\n4", 3)
        );
        receive(&app, TP, wire::teleprompt_page_data_request(35, 1, 164), 22);
        assert_eq!(
            drain(&app, TP),
            [wire::teleprompt_page_data(7, 1, 1, "5", 3)]
        );
        receive(
            &app,
            TP,
            wire::teleprompt_page_data_request(36, 50, 164),
            23,
        );
        assert_eq!(
            drain(&app, TP),
            [wire::teleprompt_page_data(8, 50, 0, "", 3)]
        );
        receive(&app, TP, wire::teleprompt_scroll_sync(37, 1, 3, 165), 24);
        assert_eq!(app.snapshot().teleprompt_page, Some(1));
        receive(
            &app,
            TP,
            wire::teleprompt_mode_switch_request(38, 1, 168),
            25,
        );
        assert_eq!(
            drain(&app, TP),
            [wire::teleprompt_mode_switch_response(9, 0, 169)]
        );
        receive(
            &app,
            TP,
            wire::teleprompt_file_select(39, "absent", 163),
            26,
        );
        assert_eq!(
            drain(&app, TP)[1],
            wire::teleprompt_page_data(11, 0, 1, "script", 3)
        );
    }
    #[test]
    fn teleprompt_responses_page_by_four_lines_and_stop_heartbeat_after_ack() {
        let app = ready();
        send(
            &app,
            "teleprompt-present",
            json!({"text":"one\ntwo\nthree\nfour\nfive"}),
        );
        assert_eq!(drain(&app, TP).len(), 2);
        receive(&app, TP, wire::teleprompt_page_data_request(9, 1, 164), 50);
        let data = drain(&app, TP);
        assert_eq!(data[0], wire::teleprompt_page_data(3, 1, 1, "five", 3));
        assert_eq!(app.snapshot().teleprompt_page, Some(1));
        app.tick(2500).unwrap();
        assert_eq!(
            drain(&app, TP)[0],
            wire::teleprompt_heartbeat(4, 1, 0, 1, 0, 255)
        );
        send(&app, "teleprompt-control", json!({"command":4}));
        drain(&app, TP);
        receive(&app, TP, wire::teleprompt_comm_resp(5, 0, 166), 2510);
        assert_eq!(app.snapshot().teleprompt_page, None);
        app.tick(6000).unwrap();
        assert!(drain(&app, TP).is_empty());
    }

    #[test]
    fn route_switch_and_inbound_compass_and_exit() {
        let app = ready();
        send(
            &app,
            "navigation-start",
            json!({"destination":"Office","instruction":"Turn right"}),
        );
        assert_eq!(drain(&app, 8).len(), 2);
        send(&app, "navigation-switch-transport", json!({"method":2}));
        let sent = drain(&app, 8);
        let info = parse_fields(&sent[0]).unwrap();
        assert_eq!(get_varint(&info, 1), Some(7));
        assert_eq!(
            get_varint(&parse_fields(get_bytes(&info, 5).unwrap()).unwrap(), 8),
            Some(2)
        );
        receive(&app, 8, wire::navigation_compass(1, 90, 15), 500);
        receive(&app, 8, wire::navigation_switch_transport(2, 1, 18), 700);
        assert_eq!(app.snapshot().navigation.compass, Some(90));
        assert_eq!(app.snapshot().navigation.method, 1);
        assert_eq!(
            drain(&app, 8)[0],
            wire::navigation_switch_transport_response(4, 1)
        );
        receive(&app, 8, crate::package_empty(13, 3), 800);
        app.tick(3000).unwrap();
        assert!(!app.snapshot().navigation.active);
        assert!(drain(&app, 8).is_empty());
    }
    #[test]
    fn route_stop_and_shutdown_cancel_all_pending_ticks() {
        let app = ready();
        send(&app, "navigation-start", json!({"destination":"Office"}));
        drain(&app, 8);
        app.tick(2000).unwrap();
        assert_eq!(drain(&app, 8).len(), 2);
        send(&app, "navigation-stop", json!({}));
        assert_eq!(drain(&app, 8).len(), 1);
        app.tick(5000).unwrap();
        assert!(drain(&app, 8).is_empty());
        app.shutdown();
        assert!(app.tick(9000).is_err());
        assert!(drain(&app, 8).is_empty());
    }
    #[test]
    fn inbound_note_list_preserves_large_ids_and_request_direction() {
        let app = ready();
        app.perform_action(
            "action.library.update-notes".into(),
            json!({"notes":[{"id":"9007199254740993","title":"Daily","body":"Review"}]})
                .to_string(),
        )
        .unwrap();
        assert!(app.drain_effects().is_empty());
        receive(&app, 18, wire::note_list_request(9, 2, None, 45, 162), 70);
        let packets = drain(&app, 18);
        assert_eq!(packets.len(), 2);
        let first = wire::parse_note(&packets[0]);
        assert_eq!(first["list_item"]["requestId"], 45);
        assert_eq!(first["list_item"]["direction"], 2);
        assert_eq!(
            first["list_item"]["items"][0]["noteId"],
            json!([0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 0, 0, 1])
        );
        assert_eq!(wire::parse_note(&packets[1])["list_item"]["batchStatus"], 1);
    }
}
