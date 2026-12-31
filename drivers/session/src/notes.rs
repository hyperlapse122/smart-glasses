//! The application owns durable storage. The session keeps a bounded snapshot
//! to answer lens requests without accessing the phone's UI or database.
use crate::{
    DeviceRole, LinkPhase, Result, SdkError, State, get_bytes, get_varint, package, parse_fields,
    put_bytes, put_int, required_text,
};
use even_protocol::g2::services as wire;
use serde_json::{Value, json};
use std::collections::HashSet;

const NOTE: u8 = 0x12;
const PAGE: usize = 8;

#[derive(Default)]
pub(super) struct Bookshelf(Vec<Note>);
struct Note {
    id: [u8; 16],
    title: String,
    lines: Vec<String>,
}

fn bad(detail: &str) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.into(),
    }
}

fn wire_id(v: &Value) -> Result<[u8; 16]> {
    let data = if let Some(n) = v.as_i64() {
        n.to_be_bytes()
    } else {
        let text = v
            .as_str()
            .ok_or_else(|| bad("Expected signed 64-bit note ID"))?;
        if let Ok(n) = text.parse::<i64>() {
            n.to_be_bytes()
        } else {
            // Native stores also use UUIDs. Keep their low 64 bits and reject
            // collisions in the local snapshot before sending any messages.
            let id = text.replace('-', "");
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad("Expected a 64-bit note ID or UUID"));
            }
            u64::from_str_radix(&id[16..], 16)
                .map_err(|_| bad("Invalid UUID"))?
                .to_be_bytes()
        }
    };
    let mut bytes = [0; 16];
    bytes[8..].copy_from_slice(&data);
    Ok(bytes)
}

impl Bookshelf {
    fn from_json(value: &Value) -> Result<Self> {
        let input = value
            .as_array()
            .filter(|v| v.len() <= 200)
            .ok_or_else(|| bad("Expected up to 200 notes"))?;
        let mut ids = HashSet::new();
        let mut notes = Vec::new();
        let mut units = 0;
        for item in input {
            let id = wire_id(&item["id"])?;
            if !ids.insert(id) {
                return Err(bad("Duplicate note ID"));
            }
            let title = required_text(item, "title")?;
            let body = required_text(item, "body")?;
            let (t, b) = (title.encode_utf16().count(), body.encode_utf16().count());
            units += t + b;
            if t > 120 || b > 10000 || units > 512 * 1024 {
                return Err(bad("Notes exceed the local storage limit"));
            }
            let body = body.replace("\r\n", "\n").replace('\r', "\n");
            notes.push(Note {
                id,
                title: title.to_owned(),
                lines: body.split('\n').map(str::to_owned).collect(),
            });
        }
        Ok(Self(notes))
    }
    fn items(&self) -> Value {
        Value::Array(
            self.0
                .iter()
                .map(|note| {
                    let summary = String::from_utf16_lossy(
                        &note
                            .lines
                            .join(" ")
                            .encode_utf16()
                            .take(80)
                            .collect::<Vec<_>>(),
                    );
                    json!({"noteId":note.id,"title":note.title,"summary":summary})
                })
                .collect(),
        )
    }
    fn get(&self, id: &[u8]) -> Option<&Note> {
        self.0.iter().find(|note| note.id == id)
    }

    pub(super) fn conversate_prep_notes(&self) -> (Value, i64) {
        let uid = |note: &Note| {
            let [.., a, b, c, d] = note.id;
            i64::from(i32::from_be_bytes([a, b, c, d]))
        };
        let selected = self.0.first().map_or(0, uid);
        let items = self
            .0
            .iter()
            .map(|note| json!({"id": uid(note), "title": note.title}))
            .collect();
        (Value::Array(items), selected)
    }
    fn require_draft(&self, id: &[u8]) -> Result<()> {
        let note = self
            .get(id)
            .ok_or_else(|| bad("Draft was not saved to the phone"))?;
        if note.lines.iter().all(|line| line.trim().is_empty()) {
            return Err(bad("Draft is empty"));
        }
        Ok(())
    }
}

impl State {
    pub(super) fn note_action(&mut self, id: &str, p: &Value) -> Result<()> {
        let draft_id = id
            .ends_with("-simulate-draft-save")
            .then(|| wire_id(&p["noteId"]))
            .transpose()?;
        if let Some(snapshot) = p.get("notes") {
            let notes = Bookshelf::from_json(snapshot)?;
            if let Some(id) = draft_id {
                notes.require_draft(&id)?;
            }
            self.apps.notes = notes;
        } else if let Some(id) = draft_id {
            self.apps.notes.require_draft(&id)?;
        }
        if id == "action.library.update-notes" {
            return Ok(());
        }
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            if draft_id.is_some() {
                return Ok(());
            }
            return Err(SdkError::InvalidState {
                detail: "Notes require a connected right lens".into(),
            });
        }
        let request = |default: i64| -> Result<i64> {
            match p.get("requestId") {
                None => Ok(default),
                Some(v) => v
                    .as_i64()
                    .filter(|n| (0..=u32::MAX as i64).contains(n))
                    .ok_or_else(|| bad("Invalid note request ID")),
            }
        };
        match id.strip_prefix("action.glassapps.g2-note-") {
            Some("simulate-list-request") => {
                self.note_list(p["direction"].as_i64().unwrap_or(0), request(1)?, false)
            }
            Some("simulate-detail-request") => {
                self.note_detail(&wire_id(&p["noteId"])?, None, request(2)?)
            }
            Some("simulate-page-request") => {
                let page = p["pageId"]
                    .as_u64()
                    .filter(|n| *n <= u32::MAX.into())
                    .ok_or_else(|| bad("Invalid note page"))?;
                self.note_detail(&wire_id(&p["noteId"])?, Some(page), request(3)?)
            }
            Some("simulate-draft-save") => {
                let response = wire::note_comm_resp(self.next_magic()?.into(), 167, 0, 166);
                self.write_g2(DeviceRole::G2Right, NOTE, response, true)?;
                self.note_list(0, 0, true)
            }
            Some("close" | "refresh") => {
                if self.links[0].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "G2 request in progress".into(),
                    });
                }
                let magic = self.next_magic()?;
                let cmd = if id.ends_with("-close") { 2 } else { 4 };
                self.app_request(
                    NOTE,
                    magic,
                    4,
                    wire::note_control(magic.into(), cmd, None, 0, None, 4),
                )
            }
            _ => Err(SdkError::UnsupportedAction { action: id.into() }),
        }
    }
    fn note_list(&mut self, dir: i64, request: i64, modified: bool) -> Result<()> {
        if !(0..=2).contains(&dir) {
            return Err(bad("Invalid note batch direction"));
        }
        let first = wire::note_list_item(
            self.next_magic()?.into(),
            1,
            if modified { 2 } else { 1 },
            dir,
            0,
            &self.apps.notes.items(),
            0,
            None,
            request,
            1,
        );
        self.write_g2(DeviceRole::G2Right, NOTE, first, true)?;
        if !modified {
            let end = wire::note_list_item(
                self.next_magic()?.into(),
                1,
                1,
                dir,
                1,
                &json!([]),
                0,
                None,
                request,
                1,
            );
            self.write_g2(DeviceRole::G2Right, NOTE, end, true)?;
        }
        Ok(())
    }
    fn note_detail(&mut self, id: &[u8], page: Option<u64>, request: i64) -> Result<()> {
        let m = self.next_magic()?;
        let note = self.apps.notes.get(id);
        let packet = if let Some(page) = page {
            let start = usize::try_from(page)
                .unwrap_or(usize::MAX)
                .saturating_mul(PAGE);
            let lines = note
                .and_then(|note| note.lines.get(start..))
                .filter(|lines| !lines.is_empty())
                .map(|lines| &lines[..PAGE.min(lines.len())]);
            let (text, count, position, error) = match lines {
                Some(lines) => (lines.join("\n"), lines.len() as i64, start as i64, 0),
                None => (String::new(), 0, 0, 7),
            };
            wire::note_detail_page(
                m.into(),
                id,
                page as i64,
                count,
                &text,
                position,
                request,
                error,
                3,
            )
        } else {
            let mut body = Vec::new();
            put_bytes(&mut body, 1, id);
            put_bytes(
                &mut body,
                2,
                note.map_or(b"".as_slice(), |n| n.title.as_bytes()),
            );
            let lines = note.map_or(0, |n| n.lines.len());
            put_int(&mut body, 5, lines.div_ceil(PAGE) as u64);
            put_int(&mut body, 6, lines as u64);
            if note.is_none() {
                put_int(&mut body, 7, 7);
            }
            if request != 0 {
                put_int(&mut body, 8, request as u64);
            }
            package(2, m, 4, &body)
        };
        self.write_g2(DeviceRole::G2Right, NOTE, packet, true)
    }

    pub(super) fn note_inbound(&mut self, payload: &[u8]) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Ok(());
        }
        let fields = parse_fields(payload)?;
        let Some(cmd @ 162..=164) = get_varint(&fields, 1) else {
            return Ok(());
        };
        let Some(raw) = get_bytes(&fields, cmd - 155) else {
            return Ok(());
        };
        let body = parse_fields(raw)?;
        let get = |tag| {
            u32::try_from(get_varint(&body, tag).unwrap_or_default())
                .map_err(|_| bad("Invalid inbound note request field"))
        };
        let id = get_bytes(&body, 1).unwrap_or_default();
        match cmd {
            162 => self.note_list(get(1)?.into(), get(3)?.into(), false),
            163 => self.note_detail(id, None, get(2)?.into()),
            _ => self.note_detail(id, Some(get(2)?.into()), get(3)?.into()),
        }
    }
}
