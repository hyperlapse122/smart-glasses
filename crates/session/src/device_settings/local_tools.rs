use super::{invalid, truncate_display_text};
use crate::{
    CompanionSession, Result, State,
    hub::local::{LocalHubEngine, LocalHubNote, LocalHubTask},
    mock::{self, MockCalendarEvent, MockQuickItem, MockWeather},
    required_text,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ToolsTranslation {
    pub input: String,
    pub output: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct ToolsWeather {
    pub city: String,
    pub condition: String,
    pub temp_c: i32,
    pub icon: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ToolsCalendarEvent {
    pub title: String,
    pub time: String,
    pub location: String,
}

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalToolsSnapshot {
    pub notes: Vec<LocalHubNote>,
    pub quicklist: Vec<LocalHubTask>,
    pub last_translation: Option<ToolsTranslation>,
    pub weather: ToolsWeather,
    pub events: Vec<ToolsCalendarEvent>,
}

#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ToolsData {
    last_translation: Option<ToolsTranslation>,
    weather: ToolsWeather,
    events: Vec<ToolsCalendarEvent>,
}

impl Default for ToolsData {
    fn default() -> Self {
        Self {
            last_translation: None,
            weather: sample_weather(),
            events: Vec::new(),
        }
    }
}

pub(super) struct LocalTools {
    lists: LocalHubEngine,
    data: ToolsData,
}

impl std::fmt::Debug for LocalTools {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("LocalTools").finish_non_exhaustive()
    }
}

impl Default for LocalTools {
    fn default() -> Self {
        Self {
            lists: LocalHubEngine::new(None, None, Some(Vec::new()), Some(Vec::new()))
                .expect("empty local lists fit storage"),
            data: ToolsData::default(),
        }
    }
}

fn sample_weather() -> ToolsWeather {
    let samples = mock::local_samples();
    ToolsWeather {
        city: samples.weather.city,
        condition: samples.weather.condition,
        temp_c: samples.weather.temp_c,
        icon: samples.weather_icon,
    }
}

impl LocalTools {
    fn snapshot(&self) -> Result<LocalToolsSnapshot> {
        let lists = self.lists.snapshot(0, 0)?;
        Ok(LocalToolsSnapshot {
            notes: lists.notes.into_iter().rev().collect(),
            quicklist: lists.quicklist,
            last_translation: self.data.last_translation.clone(),
            weather: self.data.weather.clone(),
            events: self.data.events.clone(),
        })
    }

    fn export(&self) -> Result<String> {
        let mut value: Value = serde_json::from_str(&self.lists.persisted_json())
            .map_err(|error| invalid(error.to_string()))?;
        value["lastTranslation"] = json!(self.data.last_translation);
        value["weather"] = json!(self.data.weather);
        value["events"] = json!(self.data.events);
        Ok(value.to_string())
    }

    fn restore(&mut self, payload: String) -> Result<()> {
        let mut value: Value =
            serde_json::from_str(&payload).map_err(|error| invalid(error.to_string()))?;
        if value["version"].as_u64() != Some(1) {
            return Err(invalid("Unsupported local tools storage version"));
        }
        let lists = json!({
            "version": 1,
            "notes": value["notes"].take(),
            "quicklist": value["quicklist"].take(),
        });
        let data = serde_json::from_value(value).map_err(|error| invalid(error.to_string()))?;
        self.lists.restore(Some(lists.to_string()))?;
        self.data = data;
        Ok(())
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    pub fn local_tools_snapshot(&self) -> Result<LocalToolsSnapshot> {
        self.inner
            .lock()
            .unwrap()
            .device_settings
            .local_tools
            .snapshot()
    }

    /// The host can persist this JSON with its other local app data.
    pub fn export_local_tools(&self) -> Result<String> {
        self.inner
            .lock()
            .unwrap()
            .device_settings
            .local_tools
            .export()
    }

    pub fn restore_local_tools(&self, payload: String) -> Result<()> {
        let mut state = self.inner.lock().unwrap();
        state.ensure_open()?;
        state.device_settings.local_tools.restore(payload)
    }
}

pub(super) fn handles(action: &str) -> bool {
    matches!(
        action,
        "action.tools.mock-translate"
            | "action.tools.mock-add-note"
            | "action.tools.mock-delete-note"
            | "action.tools.mock-show-note"
            | "action.tools.mock-add-quick-item"
            | "action.tools.mock-toggle-quick-item"
            | "action.tools.mock-show-quicklist"
            | "action.tools.mock-refresh-briefing"
            | "action.tools.mock-show-briefing"
            | "action.tools.set-weather"
            | "action.tools.add-calendar-event"
            | "action.tools.remove-calendar-event"
    )
}

fn id(value: &Value) -> Result<i64> {
    value["id"]
        .as_i64()
        .ok_or_else(|| invalid("id must be an integer"))
}

fn nonempty<'a>(value: &'a Value, key: &str, error: &str) -> Result<&'a str> {
    let text = required_text(value, key)?.trim();
    if text.is_empty() {
        return Err(invalid(error));
    }
    Ok(text)
}

fn integer(value: &Value, key: &str) -> Option<i32> {
    value[key]
        .as_f64()
        .map(f64::trunc)
        .filter(|number| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(number))
        .map(|number| number as i32)
}

impl State {
    pub(super) fn local_tool_action(&mut self, action: &str, value: &Value) -> Result<()> {
        let LocalTools { lists, data } = &mut self.device_settings.local_tools;
        let (title, body) = match action {
            "action.tools.mock-translate" => {
                let input = required_text(value, "input")?.to_owned();
                let target = nonempty(value, "target", "Enter a target language")?.to_lowercase();
                let output = mock::mock_translate(input.clone(), target.clone());
                data.last_translation = Some(ToolsTranslation {
                    input,
                    output,
                    target,
                });
                return Ok(());
            }
            "action.tools.mock-add-note" => {
                let title = required_text(value, "title")?.trim();
                let title = if title.is_empty() { "Untitled" } else { title };
                let body = required_text(value, "body")?.to_owned();
                lists
                    .add_note(Some(title.to_owned()), body, None)?
                    .ok_or_else(|| invalid("Enter note content"))?;
                return Ok(());
            }
            "action.tools.mock-delete-note" => {
                lists.delete_note(id(value)?);
                return Ok(());
            }
            "action.tools.mock-show-note" => {
                let note = lists
                    .find_note(id(value)?)
                    .ok_or_else(|| invalid("Note not found"))?;
                (format!("Notes · {}", note.title), note.body)
            }
            "action.tools.mock-add-quick-item" => {
                lists
                    .add_task(required_text(value, "text")?.to_owned(), false)?
                    .ok_or_else(|| invalid("Enter a quick list item"))?;
                return Ok(());
            }
            "action.tools.mock-toggle-quick-item" => {
                lists.set_task_done(id(value)?, None);
                return Ok(());
            }
            "action.tools.mock-show-quicklist" => {
                let items = lists
                    .snapshot(0, 0)?
                    .quicklist
                    .into_iter()
                    .map(|task| MockQuickItem {
                        text: task.text,
                        done: task.done,
                    })
                    .collect();
                ("Quicklist".into(), mock::mock_quicklist_text(items))
            }
            "action.tools.mock-refresh-briefing" => {
                data.weather = sample_weather();
                data.events = mock::local_samples()
                    .calendar
                    .into_iter()
                    .map(|event| ToolsCalendarEvent {
                        title: event.title,
                        time: event.time,
                        location: event.location,
                    })
                    .collect();
                return Ok(());
            }
            "action.tools.mock-show-briefing" => {
                let weather = MockWeather {
                    city: data.weather.city.clone(),
                    condition: data.weather.condition.clone(),
                    temp_c: data.weather.temp_c,
                };
                let events = data
                    .events
                    .iter()
                    .map(|event| MockCalendarEvent {
                        title: event.title.clone(),
                        time: event.time.clone(),
                    })
                    .collect();
                (
                    "Today's briefing".into(),
                    mock::mock_briefing_text(weather, events),
                )
            }
            "action.tools.set-weather" => {
                let city =
                    nonempty(value, "city", "Weather city and condition are required")?.into();
                let condition = nonempty(
                    value,
                    "condition",
                    "Weather city and condition are required",
                )?
                .into();
                let temp_c = integer(value, "tempC")
                    .ok_or_else(|| invalid("Weather temperature must be a number"))?;
                let icon = integer(value, "icon").unwrap_or(0);
                data.weather = ToolsWeather {
                    city,
                    condition,
                    temp_c,
                    icon,
                };
                return Ok(());
            }
            "action.tools.add-calendar-event" => {
                let title = nonempty(value, "title", "Event title is required")?.into();
                let time = required_text(value, "time")?.trim().into();
                let location = required_text(value, "location")?.trim().into();
                data.events.push(ToolsCalendarEvent {
                    title,
                    time,
                    location,
                });
                return Ok(());
            }
            "action.tools.remove-calendar-event" => {
                let index = value["index"]
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .filter(|&index| index < data.events.len())
                    .ok_or_else(|| invalid("Calendar event index is out of range"))?;
                data.events.remove(index);
                return Ok(());
            }
            _ => {
                return Err(crate::SdkError::UnsupportedAction {
                    action: action.into(),
                });
            }
        };
        let title = truncate_display_text(&title, 28);
        let body = truncate_display_text(&body, 420);
        self.display_text(Some(&title), &body)
    }
}
