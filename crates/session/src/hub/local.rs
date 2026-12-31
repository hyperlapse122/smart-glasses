//! Offline data and image preparation shared by the mobile hosts.

mod png;
mod storage;

pub use png::*;

use super::invalid;
use crate::{CompanionSession, Result, mock};
use even_protocol::mobile::civil_date;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Mutex;

const NOTE_PAGE_LINES: usize = 8;
const SCRIPT_PAGE_LINES: usize = 4;
const TITLE_LIMIT: usize = 120;
const BODY_LIMIT: usize = 10_000;
const TASK_LIMIT: usize = 200;
const ROW_LIMIT: usize = 200;
const TOTAL_UTF16_LIMIT: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubNote {
    pub id: i64,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubTask {
    pub id: i64,
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubNoteEntry {
    pub note_id: String,
    pub title: String,
    pub summary: String,
    pub display_time: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubScript {
    pub id: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubPage {
    pub key: String,
    pub page_id: u32,
    pub start_line: u32,
    pub line_count: u32,
    pub total_pages: u32,
    pub total_lines: u32,
    pub text: String,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubSnapshot {
    pub now_ms: i64,
    pub unix_seconds: i64,
    pub timezone_offset_minutes: i32,
    pub locale: String,
    pub time_text: String,
    pub notes: Vec<LocalHubNote>,
    pub quicklist: Vec<LocalHubTask>,
    pub weather: LocalHubWeather,
    pub events: Vec<LocalHubCalendarEvent>,
    pub persistence_error: Option<String>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubWeather {
    pub city: String,
    pub condition: String,
    pub temp_c: i32,
    pub icon: u32,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubCalendarEvent {
    pub title: String,
    pub time: String,
    pub location: String,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubTranslation {
    pub src: String,
    pub dst: String,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubConversation {
    pub lines: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubHealthMetric {
    pub data_type: u32,
    pub goal: u32,
    pub value: u32,
    pub avg_value: u32,
    pub min_value: u32,
    pub max_value: u32,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubSleepSegment {
    pub state: u32,
    pub duration_sec: u32,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubSleep {
    pub grade_text: String,
    pub start_at: i64,
    pub end_at: i64,
    pub segments: Vec<LocalHubSleepSegment>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubMenuItem {
    pub item_type: u32,
    pub icon_num: u32,
    pub item_name: String,
    pub app_id: u8,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct LocalHubEngine {
    data: Mutex<LocalData>,
    locale: String,
    seed: String,
}

#[derive(Default)]
struct LocalData {
    notes: Vec<LocalHubNote>,
    quicklist: Vec<LocalHubTask>,
    custom: Option<LocalHubScript>,
    persistence_error: Option<String>,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl LocalHubEngine {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(
        locale: Option<String>,
        seed: Option<String>,
        initial_notes: Option<Vec<LocalHubNote>>,
        initial_quicklist: Option<Vec<LocalHubTask>>,
    ) -> Result<Self> {
        let notes = initial_notes.unwrap_or_else(|| vec![LocalHubNote {
            id: 1,
            title: "Welcome".into(),
            body: "This is a sample note from Odd Realities. You can send it to the glasses screen.".into(),
        }]).into_iter().map(clean_note).collect::<Vec<_>>();
        let quicklist = initial_quicklist
            .unwrap_or_else(|| {
                vec![
                    LocalHubTask {
                        id: 1,
                        text: "Drink water".into(),
                        done: false,
                    },
                    LocalHubTask {
                        id: 2,
                        text: "Bring an umbrella".into(),
                        done: true,
                    },
                ]
            })
            .into_iter()
            .map(clean_task)
            .collect::<Vec<_>>();
        storage::require_capacity(&notes, &quicklist)?;
        Ok(Self {
            data: Mutex::new(LocalData {
                notes,
                quicklist,
                ..LocalData::default()
            }),
            locale: locale.unwrap_or_else(|| "en-US".into()),
            seed: seed.unwrap_or_else(|| "offline-r1".into()),
        })
    }

    /// Import the versioned JSON supplied by the host. An invalid payload leaves the
    /// current notes and quicklist available. Pass None when storage is empty.
    pub fn restore(&self, payload: Option<String>) -> Result<()> {
        let mut data = self.data.lock().unwrap();
        match storage::parse(payload.as_deref()) {
            Ok(Some((notes, tasks))) => {
                data.notes = notes;
                data.quicklist = tasks;
                data.persistence_error = None;
                Ok(())
            }
            Ok(None) => {
                data.persistence_error = None;
                Ok(())
            }
            Err(reason) => {
                data.persistence_error = Some(reason.into());
                Err(invalid(reason))
            }
        }
    }

    /// The host writes this payload to durable storage after a successful mutation.
    pub fn persisted_json(&self) -> String {
        let data = self.data.lock().unwrap();
        storage::serialize(&data.notes, &data.quicklist)
    }

    /// Report a host read or write failure without discarding the current rows.
    /// Pass None after a successful host write.
    pub fn set_persistence_error(&self, error: Option<String>) {
        self.data.lock().unwrap().persistence_error = error;
    }

    pub fn session_seed(&self) -> String {
        self.seed.clone()
    }

    pub fn snapshot(&self, now_ms: i64, offset_minutes: i32) -> Result<LocalHubSnapshot> {
        let date = civil_date(now_ms, offset_minutes).map_err(invalid)?;
        let clock = &date.clock;
        let time_text = match (
            self.locale.as_str(),
            date.day.rsplitn(3, '-').collect::<Vec<_>>().as_slice(),
        ) {
            ("en-US", [day, month, year]) => format!("{month}/{day}/{year}, {clock}"),
            ("ko" | "ko-KR", [day, month, year]) => format!("{year}. {month}. {day}. {clock}"),
            _ => date.month_day_time,
        };
        let data = self.data.lock().unwrap();
        Ok(LocalHubSnapshot {
            now_ms,
            unix_seconds: now_ms / 1000,
            timezone_offset_minutes: offset_minutes,
            locale: self.locale.clone(),
            time_text,
            notes: data.notes.clone(),
            quicklist: data.quicklist.clone(),
            weather: LocalHubWeather {
                city: "Seoul".into(),
                temp_c: 22,
                condition: "Sunny".into(),
                icon: 1,
            },
            events: [
                ("Design review", "10:00-11:00", "Meeting room A"),
                ("Lunch walk", "12:30-13:00", "Park"),
                ("Development meeting", "15:00-16:00", "Online"),
            ]
            .into_iter()
            .map(|(title, time, location)| LocalHubCalendarEvent {
                title: title.into(),
                time: time.into(),
                location: location.into(),
            })
            .collect(),
            persistence_error: data.persistence_error.clone(),
        })
    }

    pub fn add_note(
        &self,
        title: Option<String>,
        body: String,
        id: Option<i64>,
    ) -> Result<Option<LocalHubNote>> {
        let body = sanitize_local_hub_text(body, BODY_LIMIT as u32)
            .trim()
            .to_owned();
        if body.is_empty() {
            return Ok(None);
        }
        let mut data = self.data.lock().unwrap();
        let id = id.unwrap_or_else(|| next_id(data.notes.iter().map(|note| note.id)));
        let title = title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Memo {id}"));
        let note = clean_note(LocalHubNote { id, title, body });
        let mut notes = data.notes.clone();
        notes.retain(|existing| existing.id != id);
        notes.push(note.clone());
        storage::require_capacity(&notes, &data.quicklist)?;
        data.notes = notes;
        Ok(Some(note))
    }

    pub fn delete_note(&self, id: i64) -> bool {
        let mut data = self.data.lock().unwrap();
        let before = data.notes.len();
        data.notes.retain(|note| note.id != id);
        before != data.notes.len()
    }

    pub fn find_note(&self, id: i64) -> Option<LocalHubNote> {
        self.data
            .lock()
            .unwrap()
            .notes
            .iter()
            .find(|note| note.id == id)
            .cloned()
    }

    pub fn note_entries(&self) -> Vec<LocalHubNoteEntry> {
        self.data
            .lock()
            .unwrap()
            .notes
            .iter()
            .map(|note| LocalHubNoteEntry {
                note_id: local_hub_note_id_bytes(note.id)
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect(),
                title: note.title.clone(),
                display_time: String::new(),
                pinned: false,
                summary: note.body.replace('\n', " ").chars().take(80).collect(),
            })
            .collect()
    }

    pub fn find_note_by_wire_id(&self, wire_id: Vec<u8>) -> Option<LocalHubNote> {
        self.find_note(parse_local_hub_note_id(wire_id)?)
    }

    pub fn note_pages(&self, id: i64) -> Vec<LocalHubPage> {
        self.find_note(id)
            .map(|note| paginate(&format!("note:{id}"), &note.body, NOTE_PAGE_LINES))
            .unwrap_or_default()
    }

    pub fn note_page(&self, id: i64, page: u32) -> Option<LocalHubPage> {
        self.note_pages(id).into_iter().nth(page as usize)
    }

    pub fn set_custom_script(&self, title: String, body: String) -> LocalHubScript {
        let fallback = |text: String, default: &str, limit| {
            let text = text.trim();
            sanitize_local_hub_text(
                if text.is_empty() {
                    default.into()
                } else {
                    text.into()
                },
                limit,
            )
        };
        let script = LocalHubScript {
            id: "custom".into(),
            title: fallback(title, "Custom script", TITLE_LIMIT as u32),
            body: fallback(body, "No teleprompt content to display.", BODY_LIMIT as u32),
        };
        self.data.lock().unwrap().custom = Some(script.clone());
        script
    }

    pub fn scripts(&self) -> Vec<LocalHubScript> {
        let data = self.data.lock().unwrap();
        let mut scripts: Vec<_> = data
            .custom
            .iter()
            .cloned()
            .chain(data.notes.iter().map(|note| LocalHubScript {
                id: format!("n{}", note.id),
                title: note.title.clone(),
                body: note.body.clone(),
            }))
            .collect();
        if scripts.is_empty() {
            scripts.push(LocalHubScript {
                id: "demo".into(),
                title: "Demo teleprompt".into(),
                body: "Hello. This is the Odd Realities teleprompt demo.\nThis text appears on the glasses screen.\nPlease read it slowly.".into(),
            });
        }
        scripts
    }

    pub fn teleprompt_pages(&self, file_id: String) -> Vec<LocalHubPage> {
        let scripts = self.scripts();
        let script = scripts
            .iter()
            .find(|script| script.id == file_id)
            .unwrap_or(&scripts[0]);
        paginate(
            &format!("teleprompt:{}", script.id),
            &script.body,
            SCRIPT_PAGE_LINES,
        )
    }

    pub fn teleprompt_page(&self, file_id: String, page: u32) -> Option<LocalHubPage> {
        self.teleprompt_pages(file_id)
            .into_iter()
            .nth(page as usize)
    }

    pub fn quicklist_sync_packet(&self, magic: u8, data_type: u8, now_ms: i64) -> Vec<u8> {
        let data = self.data.lock().unwrap();
        let items: Vec<_> = data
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
        even_protocol::g2::services::quicklist_mult_items(
            magic.into(),
            data_type.into(),
            &json!(items),
            None,
            2,
        )
    }

    pub fn add_task(&self, text: String, done: bool) -> Result<Option<LocalHubTask>> {
        let text = sanitize_local_hub_text(text, TASK_LIMIT as u32)
            .trim()
            .to_owned();
        if text.is_empty() {
            return Ok(None);
        }
        let mut data = self.data.lock().unwrap();
        let task = LocalHubTask {
            id: next_id(data.quicklist.iter().map(|task| task.id)),
            text,
            done,
        };
        let mut tasks = data.quicklist.clone();
        tasks.push(task.clone());
        storage::require_capacity(&data.notes, &tasks)?;
        data.quicklist = tasks;
        Ok(Some(task))
    }

    pub fn set_task_done(&self, id: i64, done: Option<bool>) -> Option<LocalHubTask> {
        let mut data = self.data.lock().unwrap();
        let mut updated = None;
        for task in data.quicklist.iter_mut().filter(|task| task.id == id) {
            task.done = done.unwrap_or(!task.done);
            updated = Some(task.clone());
        }
        updated
    }

    pub fn upsert_task(&self, task: LocalHubTask) -> Result<LocalHubTask> {
        let task = clean_task(task);
        let mut data = self.data.lock().unwrap();
        let mut tasks = data.quicklist.clone();
        let mut replaced = false;
        for existing in tasks.iter_mut().filter(|existing| existing.id == task.id) {
            *existing = task.clone();
            replaced = true;
        }
        if !replaced {
            tasks.push(task.clone());
        }
        storage::require_capacity(&data.notes, &tasks)?;
        data.quicklist = tasks;
        Ok(task)
    }

    pub fn replace_tasks(&self, tasks: Vec<LocalHubTask>) -> Result<()> {
        let tasks: Vec<_> = tasks.into_iter().map(clean_task).collect();
        let mut data = self.data.lock().unwrap();
        storage::require_capacity(&data.notes, &tasks)?;
        data.quicklist = tasks;
        Ok(())
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Publish the local note snapshot to the existing glasses note service.
    pub fn sync_local_hub_notes(&self, engine: std::sync::Arc<LocalHubEngine>) -> Result<()> {
        let notes = {
            let data = engine.data.lock().unwrap();
            storage::note_rows(&data.notes)
        };
        self.perform_action(
            "action.library.update-notes".into(),
            json!({"notes": notes}).to_string(),
        )
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_note_id_bytes(id: i64) -> Vec<u8> {
    let mut bytes = vec![0; 8];
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_local_hub_note_id(bytes: Vec<u8>) -> Option<i64> {
    let [0, 0, 0, 0, 0, 0, 0, 0, rest @ ..] = bytes.as_slice() else {
        return None;
    };
    Some(i64::from_be_bytes(rest.try_into().ok()?))
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_note_pages(note: LocalHubNote, lines_per_page: u32) -> Result<Vec<LocalHubPage>> {
    if lines_per_page == 0 {
        return Err(invalid("lines per page must be positive"));
    }
    Ok(paginate(
        &format!("note:{}", note.id),
        &note.body,
        lines_per_page as usize,
    ))
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn sanitize_local_hub_text(text: String, max_chars: u32) -> String {
    normalize_lines(&text)
        .chars()
        .filter(
            |c| !matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'),
        )
        .take(max_chars as usize)
        .collect()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_text_chunks(text: String, size: u32) -> Result<Vec<String>> {
    if size == 0 {
        return Err(invalid("chunk size must be positive"));
    }
    if text.is_empty() {
        return Ok(vec![text]);
    }
    let chars: Vec<_> = text.chars().collect();
    Ok(chars
        .chunks(size as usize)
        .map(|chunk| chunk.iter().collect())
        .collect())
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_local_hub_integer(text: String, fallback: i64, min: i64, max: i64) -> i64 {
    const JS_SAFE: i64 = (1 << 53) - 1;
    text.trim()
        .parse::<i64>()
        .ok()
        .filter(|n| (-JS_SAFE..=JS_SAFE).contains(n))
        .map_or(fallback, |n| n.max(min).min(max))
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_translate(text: String, target_lang: String) -> LocalHubTranslation {
    let dst = mock::mock_translate(text.clone(), target_lang);
    LocalHubTranslation { src: text, dst }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_translation_samples(pair: String) -> Vec<LocalHubTranslation> {
    let lang = pair
        .split(['-', '_', '>'])
        .nth(1)
        .map(str::trim)
        .filter(|lang| !lang.is_empty())
        .unwrap_or("en");
    [
        "Hello",
        "How is the weather today",
        "Tell me today's schedule",
    ]
    .into_iter()
    .map(|text| local_hub_translate(text.into(), lang.into()))
    .collect()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_transcription_chunks(draft: bool) -> Vec<String> {
    let (utterance, size) = if draft {
        (
            "Today's meeting starts at 10 AM with the design review.",
            12,
        )
    } else {
        (
            "Hello. Starting the Even dictation demo. Try recording today's meeting notes.",
            14,
        )
    };
    local_hub_text_chunks(mock::mock_transcribe_text(utterance.into()), size).unwrap()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_conversation_samples() -> LocalHubConversation {
    LocalHubConversation {
        lines: [
            "Let's start today's meeting.",
            "The first agenda item is protocol cleanup.",
            "You can use the glasses and ring without Even.",
            "We will finish testing by next week.",
        ]
        .map(str::to_owned)
        .to_vec(),
        tags: ["GENERAL", "KEY", "KEY", "KEY"].map(str::to_owned).to_vec(),
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_health_metrics() -> Vec<LocalHubHealthMetric> {
    [
        (2, 8000, 4321, 5200, 1200, 9000),
        (3, 500, 320, 280, 0, 600),
        (5, 0, 68, 64, 52, 112),
    ]
    .into_iter()
    .map(
        |(data_type, goal, value, avg_value, min_value, max_value)| LocalHubHealthMetric {
            data_type,
            goal,
            value,
            avg_value,
            min_value,
            max_value,
        },
    )
    .collect()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_sleep(now_ms: i64) -> LocalHubSleep {
    let end_at = now_ms / 1000;
    LocalHubSleep {
        grade_text: "Good".into(),
        start_at: end_at - 28_800,
        end_at,
        segments: vec![
            LocalHubSleepSegment {
                state: 1,
                duration_sec: 900,
            },
            LocalHubSleepSegment {
                state: 2,
                duration_sec: 27_900,
            },
        ],
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_menu_items() -> Vec<LocalHubMenuItem> {
    [
        ("Even AI", 0x07),
        ("Translate", 0x05),
        ("Teleprompt", 0x06),
        ("Conversate", 0x0b),
        ("Quicklist", 0x0c),
        ("Notes", 0x12),
        ("Health", 0x0e),
        ("Terminal", 0x30),
        ("EvenHub", 0xe0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, app_id))| LocalHubMenuItem {
        item_type: 0,
        icon_num: i as u32 + 1,
        item_name: name.into(),
        app_id,
    })
    .collect()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_ai_answer(question: String, now_ms: i64, offset_minutes: i32) -> String {
    let question = if question.trim().is_empty() {
        "What is on my schedule today?".into()
    } else {
        question
    };
    mock::mock_ai_answer(question, String::new(), now_ms, offset_minutes)
}

fn clean_note(note: LocalHubNote) -> LocalHubNote {
    LocalHubNote {
        id: note.id,
        title: sanitize_local_hub_text(note.title, TITLE_LIMIT as u32),
        body: sanitize_local_hub_text(note.body, BODY_LIMIT as u32),
    }
}

fn clean_task(task: LocalHubTask) -> LocalHubTask {
    LocalHubTask {
        text: sanitize_local_hub_text(task.text, TASK_LIMIT as u32),
        ..task
    }
}

fn normalize_lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub(crate) fn paginate(key: &str, body: &str, lines_per_page: usize) -> Vec<LocalHubPage> {
    let body = normalize_lines(body);
    let lines: Vec<_> = body.split('\n').collect();
    let total_pages = lines.len().div_ceil(lines_per_page) as u32;
    lines
        .chunks(lines_per_page)
        .enumerate()
        .map(|(p, lines_on_page)| LocalHubPage {
            key: format!("{key}:page:{p}"),
            page_id: p as u32,
            start_line: (p * lines_per_page) as u32,
            line_count: lines_on_page.len() as u32,
            total_pages,
            total_lines: lines.len() as u32,
            text: lines_on_page.join("\n"),
        })
        .collect()
}

fn next_id(ids: impl Iterator<Item = i64> + Clone) -> i64 {
    if let Some(id) = ids.clone().max().unwrap_or(0).max(0).checked_add(1) {
        return id;
    }
    let occupied: HashSet<_> = ids.collect();
    (1..).find(|id| !occupied.contains(id)).unwrap()
}
