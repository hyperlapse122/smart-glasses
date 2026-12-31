use super::{
    BODY_LIMIT, LocalHubNote, LocalHubTask, ROW_LIMIT, TASK_LIMIT, TITLE_LIMIT, TOTAL_UTF16_LIMIT,
    clean_note, clean_task, invalid,
};
use crate::Result;
use serde_json::{Value, json};

type Rows = (Vec<LocalHubNote>, Vec<LocalHubTask>);

pub(super) fn parse(payload: Option<&str>) -> std::result::Result<Option<Rows>, &'static str> {
    let Some(payload) = payload else {
        return Ok(None);
    };
    let raw: Value = serde_json::from_str(payload).map_err(|_| "invalid_json")?;
    if raw.is_null() {
        return Ok(None);
    }
    let root = raw.as_object().ok_or("root_not_object")?;
    if root
        .keys()
        .any(|k| !matches!(k.as_str(), "version" | "notes" | "quicklist"))
    {
        return Err("disallowed_root_field");
    }
    if raw["version"].as_f64() != Some(1.0) {
        return Err("unsupported_version");
    }
    let notes = raw["notes"].as_array().ok_or("notes_not_array")?;
    let tasks = raw["quicklist"].as_array().ok_or("quicklist_not_array")?;
    if notes.len() > ROW_LIMIT {
        return Err("too_many_notes");
    }
    if tasks.len() > ROW_LIMIT {
        return Err("too_many_quicklist");
    }
    let notes: Vec<_> = notes
        .iter()
        .map(parse_note)
        .collect::<std::result::Result<_, _>>()?;
    let tasks: Vec<_> = tasks
        .iter()
        .map(parse_task)
        .collect::<std::result::Result<_, _>>()?;
    if text_units(&notes, &tasks) > TOTAL_UTF16_LIMIT {
        return Err("persisted_text_too_large");
    }
    Ok(Some((notes, tasks)))
}

fn parse_id(value: &Value) -> Option<i64> {
    if let Some(s) = value.as_str() {
        return s.trim().parse().ok();
    }
    const MAX_SAFE: f64 = ((1_i64 << 53) - 1) as f64;
    value
        .as_f64()
        .filter(|n| n.fract() == 0.0 && (-MAX_SAFE..=MAX_SAFE).contains(n))
        .map(|n| n as i64)
}

fn parse_note(row: &Value) -> std::result::Result<LocalHubNote, &'static str> {
    let object = row.as_object().ok_or("invalid_note_field")?;
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "id" | "title" | "body"))
    {
        return Err("invalid_note_field");
    }
    let id = parse_id(&row["id"]).ok_or("invalid_note_id")?;
    let title = row["title"].as_str().ok_or("invalid_note_text")?;
    let body = row["body"].as_str().ok_or("invalid_note_text")?;
    if title.encode_utf16().count() > 2 * TITLE_LIMIT
        || body.encode_utf16().count() > 2 * BODY_LIMIT
    {
        return Err("note_text_too_long");
    }
    Ok(clean_note(LocalHubNote {
        id,
        title: title.into(),
        body: body.into(),
    }))
}

fn parse_task(row: &Value) -> std::result::Result<LocalHubTask, &'static str> {
    let object = row.as_object().ok_or("invalid_quicklist_field")?;
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "id" | "text" | "done"))
    {
        return Err("invalid_quicklist_field");
    }
    let id = parse_id(&row["id"]).ok_or("invalid_quicklist_id")?;
    let text = row["text"].as_str().ok_or("invalid_quicklist_entry")?;
    let done = row["done"].as_bool().ok_or("invalid_quicklist_entry")?;
    if text.encode_utf16().count() > 2 * TASK_LIMIT {
        return Err("quicklist_text_too_long");
    }
    Ok(clean_task(LocalHubTask {
        id,
        text: text.into(),
        done,
    }))
}

pub(super) fn require_capacity(notes: &[LocalHubNote], tasks: &[LocalHubTask]) -> Result<()> {
    if notes.len() > ROW_LIMIT {
        return Err(invalid(format!("Local notes is full ({ROW_LIMIT} items)")));
    }
    if tasks.len() > ROW_LIMIT {
        return Err(invalid(format!(
            "Local quicklist is full ({ROW_LIMIT} items)"
        )));
    }
    if text_units(notes, tasks) > TOTAL_UTF16_LIMIT {
        return Err(invalid(format!(
            "Local notes and quicklist text would exceed {TOTAL_UTF16_LIMIT} characters"
        )));
    }
    Ok(())
}

fn text_units(notes: &[LocalHubNote], tasks: &[LocalHubTask]) -> usize {
    notes
        .iter()
        .map(|n| n.title.encode_utf16().count() + n.body.encode_utf16().count())
        .chain(tasks.iter().map(|t| t.text.encode_utf16().count()))
        .sum()
}

pub(super) fn note_rows(notes: &[LocalHubNote]) -> Vec<Value> {
    notes
        .iter()
        .map(|n| json!({"id": n.id.to_string(), "title": n.title, "body": n.body}))
        .collect()
}

pub(super) fn serialize(notes: &[LocalHubNote], tasks: &[LocalHubTask]) -> String {
    let quicklist: Vec<_> = tasks
        .iter()
        .map(|t| json!({"id": t.id.to_string(), "text": t.text, "done": t.done}))
        .collect();
    json!({"version": 1, "notes": note_rows(notes), "quicklist": quicklist}).to_string()
}
