//! Even AI service (0x07). The platform owns persisted conversations, microphone
//! permissions and inference. This module owns packet shape and paging rules.
mod microphone;
mod requests;
mod voice;

pub use microphone::{EvenAiMicrophone, pcm_waveform};
use requests::{PendingPage, Request};
use voice::Voice;

use crate::{CompanionSession, Result, SdkError};
use even_protocol::g2::services as wire;
use serde_json::{Value, json};

fn invalid(detail: impl Into<String>) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.into(),
    }
}

fn rename(obj: &mut Value, old: &str, new: &str) {
    if let Some(map) = obj.as_object_mut()
        && let Some(v) = map.remove(old)
    {
        map.insert(new.into(), v);
    }
}

/// Decode the reassembled payload of a service 7 notification.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_even_ai_packet(payload: Vec<u8>) -> Result<String> {
    let mut data = wire::try_parse_evenai(&payload).map_err(|e| invalid(e.to_string()))?;
    for (old, new) in [
        ("command_id", "commandId"),
        ("session_id", "sessionId"),
        ("comm_error", "commError"),
        ("agent_menu", "agentMenu"),
        ("agent_menu_req", "agentMenuRequest"),
        ("agent_switch_req", "agentSwitchRequest"),
        ("agent_switch_rsp", "agentSwitchResponse"),
        ("agent_switch_info", "agentSwitchInfo"),
    ] {
        rename(&mut data, old, new);
    }
    if let Some(ctrl) = data.get_mut("ctrl") {
        for (old, new) in [
            ("error_code", "errorCode"),
            ("trigger_source", "triggerSource"),
            ("display_layer", "displayLayer"),
        ] {
            rename(ctrl, old, new);
        }
    }
    if let Some(event) = data.get_mut("event") {
        for (old, new) in [
            ("skillActionInfo", "skillAction"),
            ("skillActionCancelInfo", "skillActionCancel"),
            ("skillActionConfirmTimeoutInfo", "skillActionConfirmTimeout"),
            ("suggestionConfirmInfo", "suggestionConfirm"),
        ] {
            rename(event, old, new);
        }
        if let Some(press) = event
            .as_object_mut()
            .and_then(|m| m.remove("longPressInfo"))
        {
            event["longPressDurationType"] = press["durationType"].clone();
        }
    }
    if let Some(items) = data
        .pointer_mut("/home/suggestions")
        .and_then(Value::as_array_mut)
    {
        for item in items {
            *item = json!([item["suggestionId"], item["text"]]);
        }
    }
    if let Some(analyse) = data.get("analyse") {
        data["analyseError"] = json!(analyse["errorCode"].as_i64().unwrap_or(0));
    }
    for path in ["", "/history/pageItem/record"] {
        let Some(record) = data.pointer_mut(path) else {
            continue;
        };
        for key in [
            "config",
            "heartbeat",
            "prompt",
            "reply",
            "ask",
            "event",
            "history",
            "skill",
            "vad",
        ] {
            let Some(part) = record.get_mut(key).and_then(Value::as_object_mut) else {
                continue;
            };
            part.entry("errorCode").or_insert(json!(0));
            if matches!(key, "ask" | "reply" | "skill" | "prompt") {
                part.entry("id").or_insert(json!(0));
                part.entry("turnId").or_insert(json!(0));
            }
            if key == "ask" {
                part.entry("replaceFrom").or_insert(json!(0));
            }
        }
        for key in ["calendarList", "todoList"] {
            if let Some(list) = record.pointer_mut(&format!("/skill/itemListUi/{key}")) {
                *list = list["items"].take();
            }
        }
    }
    Ok(data.to_string())
}

use crate::{DeviceRole, LinkPhase, State, required_bool, required_u64};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Conversation {
    active: Option<i64>,
    config_due: Option<i64>,
    heartbeat_due: i64,
    heartbeat: u8,
    reply: VecDeque<(i64, Vec<u8>)>,
    history: VecDeque<(i64, Vec<u8>)>,
    configured: Option<u64>,
    voice_enabled: Option<bool>,
    microphone: EvenAiMicrophone,
    voice: Voice,
    last_clock: Option<i64>,
    trigger: Option<i64>,
    error: Option<String>,
    last_question: Option<String>,
    last_answer: Option<String>,
    local_turn: Option<i64>,
    pending_turn: Option<LocalTurn>,
    peer_turn: Option<i64>,
    suppressed_peer_turn: Option<i64>,
    last_device: serde_json::Map<String, Value>,
    agent_request: Option<Request>,
    current_agent: Option<i64>,
    agents: Value,
    history_request: Option<PendingPage>,
    local_history: Value,
    remote_history: Value,
    skills: Vec<Value>,
    skill_sequence: u32,
    skill_event: Option<String>,
    last_suggestion: Option<i64>,
    status: Option<String>,
    #[cfg(test)]
    pub(crate) all_magics_held: bool,
}

struct LocalTurn {
    question: String,
    answer: String,
    turn: i64,
    created_at: i64,
    ask_id: i64,
    reply_id: i64,
}

impl std::fmt::Debug for Conversation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Conversation")
            .field("active", &self.active)
            .field("voice", &self.voice)
            .finish_non_exhaustive()
    }
}

impl Conversation {
    pub(super) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn reserves_magic(&self, magic: u8) -> bool {
        #[cfg(test)]
        if self.all_magics_held {
            return true;
        }
        let value = i64::from(magic);
        self.voice.reserves_magic(magic)
            || self
                .agent_request
                .as_ref()
                .is_some_and(|request| request.magic == value)
            || self
                .history_request
                .as_ref()
                .is_some_and(|page| page.request.magic == value)
    }

    fn local_reply_pending(&self) -> bool {
        self.pending_turn.is_some()
    }

    fn complete_local_turn(&mut self, turn: LocalTurn) {
        if !self.local_history["records"].is_array() {
            self.local_history = json!({"records":[]});
        }
        let records = self.local_history["records"].as_array_mut().unwrap();
        records.push(json!({
            "id": turn.reply_id, "stableId": turn.reply_id, "turnId": turn.turn,
            "askId": turn.ask_id, "replyId": turn.reply_id, "createdAt": turn.created_at,
            "createdAtUtcS": turn.created_at, "question": turn.question, "answer": turn.answer,
            "ask": turn.question, "reply": turn.answer
        }));
        if records.len() > 100 {
            records.drain(..records.len() - 100);
        }
        self.last_answer = Some(turn.answer);
        self.status = Some("Idle (response complete)".into());
    }

    fn upsert_skill(&mut self, info: &Value) {
        let instance = info["skillInstanceId"].as_u64().unwrap_or(0);
        let mut view = skill_view(info, instance);
        if let Some(index) = self
            .skills
            .iter()
            .position(|skill| skill["instanceId"] == instance)
        {
            let old = self.skills.remove(index);
            let fields = view.as_object_mut().unwrap();
            for (key, value) in fields {
                if value.is_null()
                    || value.as_str() == Some("")
                    || value.as_array().is_some_and(Vec::is_empty)
                    || (matches!(
                        key.as_str(),
                        "skillId"
                            | "focusedActionId"
                            | "selectionMode"
                            | "minSelectionCount"
                            | "maxSelectionCount"
                            | "id"
                            | "turnId"
                            | "fTextEnd"
                    ) && value.as_u64() == Some(0))
                {
                    *value = old[key].clone();
                }
            }
            if info["skillId"] == 0 {
                view["skillName"] = old["skillName"].clone();
            }
            view["active"] = old["active"].clone();
        }
        self.status = Some(format!(
            "Skill UI: {} (#{instance})",
            view["skillName"].as_str().unwrap_or_default()
        ));
        self.skills.push(view);
        if self.skills.len() > 20 {
            self.skills.remove(0);
        }
    }

    fn skill_event(&mut self, event: &Value, received: bool) {
        if event["errorCode"].as_i64().is_some_and(|code| code != 0) {
            return;
        }
        let origin = if received { " received" } else { "" };
        let (label, info) = match event["event"].as_u64() {
            Some(6) => ("SKILL_ACTION_CONFIRM", &event["skillActionInfo"]),
            Some(7) => (
                "SKILL_ACTION_CONFIRM_TIMEOUT",
                &event["skillActionConfirmTimeoutInfo"],
            ),
            Some(8) => ("SKILL_ACTION_CANCEL", &event["skillActionCancelInfo"]),
            Some(9) => {
                if let Some(id) = event["suggestionConfirmInfo"]["suggestionId"].as_i64() {
                    self.last_suggestion = Some(id);
                    self.skill_event = Some(format!("SUGGESTION_CONFIRM{origin} #{id}"));
                }
                return;
            }
            _ => return,
        };
        let Some(instance) = info["skillInstanceId"].as_u64() else {
            return;
        };
        let mut summary = format!("{label}{origin} #{instance}");
        if let Some(index) = self
            .skills
            .iter()
            .position(|skill| skill["instanceId"] == instance)
        {
            let mut skill = self.skills.remove(index);
            skill["active"] = json!(false);
            if label == "SKILL_ACTION_CONFIRM" {
                let ids = info["selectedActionIds"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let actions = skill["actions"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let names = ids
                    .iter()
                    .map(|id| {
                        actions
                            .iter()
                            .find(|action| action[0] == *id)
                            .and_then(|action| action[1].as_str())
                            .map_or_else(|| format!("#{id}"), str::to_owned)
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                summary = format!("{summary} [{names}]");
                skill["selectedActionIds"] = json!(ids);
            }
            self.skills.push(skill);
        }
        self.skill_event = Some(summary);
    }

    fn snapshot(&self) -> Value {
        json!({
            "active": self.is_active(), "sessionId": self.active, "voiceEnabled": self.voice_enabled,
            "heartbeatCount": self.heartbeat, "triggerSource": self.trigger, "error": self.error,
            "lastQuestion": self.last_question, "lastAnswer": self.last_answer,
            "turnId": self.peer_turn.or(self.local_turn), "device": self.last_device,
            "mic": self.microphone_state(), "currentAgentId": self.current_agent, "agents": self.agents,
            "historyPending": self.history_request.is_some(), "agentPending": self.agent_request.is_some(),
            "askPending": self.local_reply_pending(), "history": self.remote_history,
            "historyRecords": self.local_history["records"].as_array().into_iter().flatten().rev().collect::<Vec<_>>(),
            "lastReplyTurnId": self.peer_turn.or(self.local_turn), "status": self.status,
            "skills": self.skills, "selectedSkill": self.skills.last(), "skillEvent": self.skill_event,
            "lastSuggestionId": self.last_suggestion
        })
    }
}

fn skill_view(info: &Value, instance: u64) -> Value {
    const SKILLS: &[&str] = &[
        "None",
        "Brightness",
        "Translate",
        "Notifications",
        "Teleprompt",
        "Navigation",
        "Conversation",
        "Quicklist",
        "Auto brightness",
        "Note",
        "Calendar",
        "EvenHub",
        "Terminal",
        "Even AI",
    ];
    const FEATURES: &[&str] = &[
        "None",
        "Conversation",
        "Translate",
        "Navigation",
        "Teleprompt",
        "EvenHub",
        "Terminal",
        "Even AI",
    ];
    let name = |names: &[&str], id: u64, fallback: &str| {
        names
            .get(id as usize)
            .map_or_else(|| format!("{fallback} {id}"), |name| (*name).to_owned())
    };
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let items = &info["itemListUi"];
    let action = &info["actionUi"];
    let value = &info["valueUi"];
    let feature = &info["featureUi"];
    let kind = info["skillId"].as_u64().unwrap_or(0);
    let feature_id = feature["feature"].as_u64();
    let todo = items["todoList"].get("items").unwrap_or(&items["todoList"]);
    let calendar = items["calendarList"]
        .get("items")
        .unwrap_or(&items["calendarList"]);
    json!({
        "instanceId": instance, "skillId": kind, "skillName": name(SKILLS, kind, "Skill"),
        "text": text(&info["text"]), "primaryText": text(&action["primaryText"]),
        "secondaryText": text(&action["secondaryText"]),
        "actions": list(&action["actions"]).iter().map(|button| json!([button["actionId"], text(&button["text"])] )).collect::<Vec<_>>(),
        "focusedActionId": action["focusedActionId"].as_u64().unwrap_or(0),
        "selectionMode": action["selectionMode"].as_u64().unwrap_or(0),
        "selectedActionIds": list(&action["selectedActionIds"]),
        "minSelectionCount": action["minSelectionCount"].as_u64().unwrap_or(0),
        "maxSelectionCount": action["maxSelectionCount"].as_u64().unwrap_or(0),
        "resultText": text(&items["resultText"]), "textItems": list(&items["textList"]["items"]),
        "secondaryTexts": list(&items["textList"]["secondaryTexts"]),
        "todoItems": list(todo).iter().map(|item| json!([text(&item["title"]), item["completed"].as_bool().unwrap_or(false)])).collect::<Vec<_>>(),
        "calendarItems": list(calendar).iter().map(|item| format!("{} / {} / {}", text(&item["title"]), text(&item["timeText"]), text(&item["locationText"]))).collect::<Vec<_>>(),
        "featureId": feature_id, "featureName": feature_id.map(|id| name(FEATURES, id, "Feature")),
        "featurePrimary": text(&feature["primaryText"]), "featureSecondary": text(&feature["secondaryText"]),
        "brightnessPercent": value["brightnessPercent"], "distance": value["distance"], "heightLevel": value["heightLevel"],
        "valueResultText": text(&value["resultText"]), "fTextEnd": info["fTextEnd"].as_u64().unwrap_or(0),
        "active": true, "turnId": info["turnId"].as_u64().unwrap_or(0), "id": info["id"].as_u64().unwrap_or(0)
    })
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Return a copied JSON snapshot of the current Even AI session.
    pub fn even_ai_snapshot(&self) -> String {
        self.inner.lock().unwrap().ai.snapshot().to_string()
    }

    /// Return the exact microphone diagnostics and bounded PCM and packet windows.
    pub fn even_ai_microphone_snapshot(&self) -> Result<String> {
        Ok(self
            .inner
            .lock()
            .unwrap()
            .ai
            .microphone
            .snapshot()
            .map_err(audio_error)?
            .to_string())
    }

    /// Take the completed PCM16 utterance once, for a platform speech provider.
    pub fn take_even_ai_capture(&self) -> Option<Vec<u8>> {
        self.inner.lock().unwrap().ai.take_pcm()
    }
}

fn audio_error(error: crate::lc3::AudioError) -> SdkError {
    SdkError::InvalidState {
        detail: error.to_string(),
    }
}

fn num(payload: &Value, field: &str, default: i64) -> Result<i64> {
    match payload.get(field) {
        None => Ok(default),
        Some(v) => v
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or_else(|| invalid(format!("invalid {field}"))),
    }
}
fn flag(payload: &Value, field: &str) -> Result<bool> {
    if payload.get(field).is_none() {
        Ok(false)
    } else {
        required_bool(payload, field)
    }
}
fn text<'a>(payload: &'a Value, field: &str) -> Result<&'a str> {
    payload[field]
        .as_str()
        .ok_or_else(|| invalid(format!("missing {field}")))
}
fn wake_required() -> SdkError {
    SdkError::InvalidState {
        detail: "firmware_wake_required".into(),
    }
}

impl State {
    fn ai_begin(&mut self, session: i64, trigger: Option<i64>, now: i64) -> Result<()> {
        if self.ai.active == Some(session) {
            return Ok(());
        }
        if self.ai.active.take().is_some() {
            // The microphone already belongs to the new session.
            self.ai_end(now)?;
        }
        self.ai.active = Some(session);
        self.ai.trigger = trigger;
        self.ai.config_due = Some(now.saturating_add(80));
        self.ai.heartbeat = 0;
        self.ai.error = None;
        self.ai.last_device.clear();
        self.ai.local_turn = None;
        self.ai.peer_turn = None;
        self.ai.suppressed_peer_turn = None;
        self.ai.status = None;
        self.voice_on_wake(now);
        Ok(())
    }

    fn ai_end(&mut self, now: i64) -> Result<()> {
        let active = self.ai.active.take().is_some();
        self.ai.config_due = None;
        self.ai.reply.clear();
        self.ai.pending_turn = None;
        self.ai.status = None;
        self.ai.history.clear();
        self.ai.history_request = None;
        self.ai.agent_request = None;
        self.ai.voice.clear_capture();
        self.stop_audio(active, now)
    }

    pub(crate) fn ai_rejected(&mut self, sid: u8, payload: &[u8], result: u64) -> Result<bool> {
        if sid == 0xe0 {
            return self.reject_audio(payload, result);
        }
        if sid != 7 || self.links[0].snapshot.phase != LinkPhase::Ready {
            return Ok(false);
        }
        let now = self.ai_clock();
        self.ai.last_clock = Some(now);
        self.ai_expire_requests(now);
        if let Ok(packet) = wire::try_parse_evenai(payload) {
            self.ai_reject_request(&packet, format!("g2_result_code: {result}"));
        }
        Ok(true)
    }

    pub(crate) fn ai_receive(&mut self, payload: &[u8], now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Ok(());
        }
        let Ok(packet) = wire::try_parse_evenai(payload) else {
            return Ok(());
        };
        self.ai.last_clock = Some(self.ai_clock().max(now));
        self.ai_expire_requests(now);
        let session = packet["session_id"].as_i64().unwrap_or(0);
        if packet["command_id"] == 1 && packet["ctrl"]["error_code"] == 0 {
            match packet["ctrl"]["status"].as_u64() {
                Some(1) if session > 0 => {
                    self.ai_begin(session, packet["ctrl"]["trigger_source"].as_i64(), now)?
                }
                Some(3 | 4)
                    if self.ai.active.is_some()
                        && (session == 0 || self.ai.active == Some(session)) =>
                {
                    return self.ai_end(now);
                }
                Some(3 | 4) if self.ai.active.is_none() => self.voice_closed_by_glasses(now)?,
                _ => {}
            }
        }
        if let Some(error) = packet["comm_error"].as_i64().filter(|error| *error != 0) {
            let detail = format!("evenai_response_error: {error}");
            if self.ai_reject_request(&packet, detail.clone()) {
                return Ok(());
            }
            if self.ai.active == Some(session) && !self.ai.local_reply_pending() {
                self.ai.error = Some(detail);
            }
        }
        self.ai_agent_packet(&packet, session)?;
        if let Some(history) = packet.get("history") {
            self.ai_history_packet(history, session, now)?;
        }
        if self.ai.active.is_none() || self.ai.active == Some(session) {
            if let Some(skill) = packet.get("skill") {
                self.ai.upsert_skill(skill);
            }
            if let Some(event) = packet.get("event") {
                self.ai.skill_event(event, true);
            }
        }
        if self.ai.active != Some(session) {
            return Ok(());
        }
        if let Some(config) = packet.get("config")
            && config["errorCode"].as_i64().unwrap_or(0) == 0
        {
            self.ai.voice_enabled = Some(config["voiceSwitch"].as_i64().unwrap_or(0) == 0);
        }
        if packet["vad"]["errorCode"].as_i64().unwrap_or(0) == 0
            && let Some(status) = packet["vad"]["vadStatus"].as_u64()
        {
            self.voice_vad(status, now)?;
        }
        for key in ["vad", "prompt", "skill", "event", "config"] {
            if let Some(part) = packet.get(key) {
                self.ai.last_device.insert(key.into(), part.clone());
            }
        }
        if packet["event"]["event"] == 10 && !self.ai.local_reply_pending() {
            self.ai_action("home", &json!({"sessionId":session}))?;
        }
        if !self.ai.local_reply_pending() {
            if let Some(prompt_error) = packet["prompt"]["errorCode"]
                .as_i64()
                .filter(|code| *code != 0)
            {
                self.ai.error = Some(format!("evenai_prompt_error: {prompt_error}"));
            } else if let Some(prompt_type) = packet["prompt"]["promptType"].as_i64() {
                self.ai.error = Some(format!("evenai_prompt_type: {prompt_type}"));
            }
            if let Some(question) = packet["ask"]["text"].as_str()
                && self.ai.local_turn.is_none()
            {
                self.ai.last_question = Some(question.to_owned());
            }
        }
        if let Some(reply) = packet.get("reply") {
            let turn = reply["turnId"].as_i64().unwrap_or(0);
            let index = reply["cmdCnt"].as_i64().unwrap_or(0);
            if self.ai.local_reply_pending() {
                self.ai.suppressed_peer_turn = self.ai.suppressed_peer_turn.max(Some(turn));
            } else if turn == 0 || Some(turn) > self.ai.local_turn.max(self.ai.suppressed_peer_turn)
            {
                if reply["errorCode"].as_i64().unwrap_or(0) != 0 {
                    return Ok(());
                }
                if index != 0 && self.ai.peer_turn != Some(turn) {
                    return Ok(());
                }
                if index == 0 {
                    self.ai.last_answer = Some(String::new());
                }
                self.ai.peer_turn = Some(turn);
                if let Some(chunk) = reply["text"].as_str() {
                    self.ai
                        .last_answer
                        .get_or_insert_with(String::new)
                        .push_str(chunk);
                }
            }
        }
        Ok(())
    }

    fn ai_clock(&self) -> i64 {
        self.ai
            .last_clock
            .into_iter()
            .chain(self.now_clock)
            .max()
            .unwrap_or(0)
    }

    fn ai_magic(&mut self) -> Result<i64> {
        self.next_magic().map(i64::from)
    }
    fn ai_send(&mut self, payload: Vec<u8>) -> Result<()> {
        let ask = even_protocol::proto::fields::Reader::new(&payload).int(1) == Some(3);
        let start = self.effects.len();
        self.write_g2(DeviceRole::G2Right, 7, payload, true)?;
        if ask {
            let frames = &self.effects[start..];
            self.log_session_status(
                "AI_ASK",
                DeviceRole::G2Right,
                frames.iter().map(|effect| effect.data.len() as u64).sum(),
                frames.len() as u32,
            );
        }
        Ok(())
    }
    /// For a ready right lens.
    pub(super) fn ai_deadline(&self, now: i64) -> Option<i64> {
        let ai = &self.ai;
        let session = ai.active.map(|_| ai.config_due.unwrap_or(ai.heartbeat_due));
        let queues = [&ai.reply, &ai.history]
            .into_iter()
            .filter_map(|queue| queue.front().map(|(due, _)| *due));
        [session, self.ai_request_deadline(), ai.voice.deadline(now)]
            .into_iter()
            .flatten()
            .chain(queues)
            .min()
    }
    pub(super) fn tick_ai(&mut self, now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            self.ai = Default::default();
            return Ok(());
        }
        self.ai.last_clock = Some(self.ai_clock().max(now));
        self.ai_expire_requests(now);
        if let Some(id) = self.ai.active {
            if self.ai.config_due.is_some_and(|due| now >= due) {
                let config = wire::evenai_config(
                    self.ai_magic()?,
                    i64::from(self.ai.voice_enabled == Some(false)),
                    1,
                    0,
                    1,
                    30,
                    id,
                );
                self.ai_send(config)?;
                self.ai.config_due = None;
                self.ai.heartbeat_due = now.saturating_add(5000);
            } else if self.ai.config_due.is_none() && now >= self.ai.heartbeat_due {
                self.ai.heartbeat = self.ai.heartbeat.wrapping_add(1);
                let packet =
                    wire::evenai_heartbeat(self.ai_magic()?, id, self.ai.heartbeat.into(), 0);
                self.ai_send(packet)?;
                self.ai.heartbeat_due = now.saturating_add(5000);
            }
        }
        self.voice_tick(now)?;
        for history in [false, true] {
            let queue = if history {
                &mut self.ai.history
            } else {
                &mut self.ai.reply
            };
            if let Some((_, packet)) = queue.pop_front_if(|(due, _)| *due <= now)
                && let Err(e) = self.ai_send(packet)
            {
                if history {
                    self.ai.history.clear()
                } else {
                    self.ai.reply.clear();
                    self.ai.pending_turn = None;
                    self.ai.status = None;
                }
                return Err(e);
            }
            if !history
                && self.ai.reply.is_empty()
                && let Some(turn) = self.ai.pending_turn.take()
            {
                self.ai.complete_local_turn(turn);
            }
        }
        Ok(())
    }

    pub(super) fn ai_action(&mut self, action: &str, p: &Value) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "G2 is not ready".into(),
            });
        }
        if !p.is_object() {
            return Err(invalid("expected Even AI action parameters"));
        }
        let session = num(
            p,
            "sessionId",
            self.ai
                .active
                .unwrap_or(if action == "ask-mock" { 2 } else { 1 }),
        )?;
        if session > u32::MAX.into() {
            return Err(invalid("invalid sessionId"));
        }
        match action {
            "audio-start" | "audio-stop" | "reset-mic-pcm" | "start-capture" | "cancel-capture"
            | "set-auto-capture" | "capture-recent" => {
                return self.voice_action(action, p, self.ai_clock());
            }
            "cancel-ask" => {
                self.ai.reply.clear();
                self.ai.pending_turn = None;
                self.ai.status = None;
                return Ok(());
            }
            _ => {}
        }
        let magic = self.ai_magic()?;
        let instance = || required_u64(p, "instanceId", u32::MAX.into()).map(|v| v as i64);
        let packet = match action {
            "exit" => {
                let Some(id) = self.ai.active else {
                    return Ok(());
                };
                self.ai_send(wire::evenai_ctrl(magic, 3, id, None, None, 0))?;
                return self.ai_end(self.ai_clock());
            }
            "initialize" => {
                let generation = self.links[0].snapshot.generation;
                if self.ai.configured == Some(generation) {
                    return Ok(());
                }
                if self.ai.active.is_none()
                    && (flag(p, "renode")? || self.links[0].snapshot.device_id == "g2_r")
                {
                    // A session left by an earlier app run has a number this one never saw. The
                    // firmware ignores a wrong number, and takes zero for whichever is open.
                    // It also drops a number equal to the last one it got, which a restarted app can
                    // reach again by chance, so one of two consecutive numbers always arrives.
                    self.ai_send(wire::evenai_ctrl(magic, 3, 0, None, None, 0))?;
                    let magic = self.ai_magic()?;
                    self.ai_send(wire::evenai_ctrl(magic, 3, 0, None, None, 0))?;
                }
                let magic = self.ai_magic()?;
                self.ai_send(wire::evenai_config(magic, 0, 1, 0, 1, 30, session))?;
                self.ai.configured = Some(generation);
                self.ai.voice_enabled = Some(true);
                return Ok(());
            }
            "set-voice-wake" => {
                let enabled = required_bool(p, "enable")?;
                self.ai_send(wire::evenai_config(
                    magic,
                    i64::from(!enabled),
                    1,
                    0,
                    1,
                    30,
                    session,
                ))?;
                self.ai.configured = Some(self.links[0].snapshot.generation);
                self.ai.voice_enabled = Some(enabled);
                return Ok(());
            }
            "simulate-hey-even" => {
                if flag(p, "renode")? || self.links[0].snapshot.device_id == "g2_r" {
                    return Err(wake_required());
                }
                self.ai_send(wire::evenai_ctrl(magic, 1, session, Some(1), Some(1), 0))?;
                self.ai_begin(session, Some(1), self.ai_clock())?;
                return Ok(());
            }
            "send-event" => wire::evenai_event(
                magic,
                session,
                required_u64(p, "event", 255)? as i64,
                0,
                None,
                None,
            ),
            "home" => wire::evenai_home(
                magic,
                session,
                "How can I help?",
                Some(&json!([
                    [1, "What is on my schedule today?"],
                    [2, "How is the weather"],
                    [3, "Translate this"]
                ])),
                0,
            ),
            "send-agent-menu" => return self.ai_send_agent_menu(magic, p),
            "select-agent" => {
                let request = num(p, "requestId", magic)?;
                self.ai_send(wire::evenai_agent_switch_request(
                    magic,
                    session,
                    request,
                    num(p, "revision", 1)?,
                    required_u64(p, "agentId", u32::MAX.into())? as i64,
                ))?;
                self.ai.agent_request = Some(self.ai_request(magic, session, request));
                return Ok(());
            }
            "send-demo-skill" => {
                let id = if p.get("instanceId").is_some() {
                    instance()?
                } else {
                    i64::from(self.ai.skill_sequence.max(1000).saturating_add(1))
                };
                let skill = demo_skill(p, id)?;
                self.ai_send(wire::evenai_skill(magic, session, &skill))?;
                self.ai.skill_sequence = self.ai.skill_sequence.max(id as u32);
                self.ai.upsert_skill(&skill);
                self.ai.error = None;
                return Ok(());
            }
            "cancel-skill" => wire::evenai_skill_action_cancel(magic, session, instance()?),
            "skill-timeout" => {
                wire::evenai_skill_action_confirm_timeout(magic, session, instance()?)
            }
            "confirm-skill" => {
                let selected: Vec<u32> = serde_json::from_value(p["selectedActionIds"].clone())
                    .map_err(|_| invalid("invalid selectedActionIds"))?;
                let ids: Vec<_> = selected.into_iter().map(i64::from).collect();
                wire::evenai_skill_action_confirm(magic, session, instance()?, &ids, 0)
            }
            "suggestion-confirm" => wire::evenai_suggestion_confirm(
                magic,
                session,
                required_u64(p, "suggestionId", u32::MAX.into())? as i64,
            ),
            "request-history" | "serve-local-history" => {
                let req = num(p, "requestId", magic)?;
                let dir = num(p, "direction", 1)?;
                let default_anchor = match dir {
                    2 => self.unix_sec,
                    3 => self.unix_sec.saturating_sub(21600).max(0),
                    _ => 0,
                };
                let anchor = num(p, "anchorId", default_anchor)?;
                let limit = num(p, "maxRecords", 20)?;
                if action == "request-history" {
                    self.ai_send(wire::evenai_history_page_request(
                        magic, session, req, dir, anchor, limit,
                    ))?;
                    self.ai.history_request =
                        Some(PendingPage::new(self.ai_request(magic, session, req), dir));
                    return Ok(());
                }
                let rows = if p.get("records").is_some() {
                    p
                } else {
                    &self.ai.local_history
                };
                if p.get("records").is_some() && !p["records"].is_array() {
                    return Err(invalid("invalid records"));
                }
                let page = HistoryPage::select(rows, dir, anchor, limit, self.offset_minutes)?;
                return self.queue_history(page, session, req, dir, self.ai_clock());
            }
            "set-local-history" => {
                if !p["records"].is_array() {
                    return Err(invalid("missing records"));
                }
                HistoryPage::select(p, 1, 0, 1, self.offset_minutes)?;
                self.ai.local_history = json!({"records": p["records"]});
                return Ok(());
            }
            "ask-mock" => {
                let wake = self.ai.active != Some(session);
                if wake && (flag(p, "renode")? || self.links[0].snapshot.device_id == "g2_r") {
                    return Err(wake_required());
                }
                let q = text(p, "question")?.trim();
                let question = if q.is_empty() {
                    "Hello Even, what can you do?"
                } else {
                    q
                };
                let now = self.ai_clock();
                let wall_ms = self.unix_sec.saturating_mul(1000).saturating_add(
                    self.wall_clock_anchor
                        .map_or(0, |anchor| now.saturating_sub(anchor).max(0)),
                );
                let answer = if p.get("answer").is_some() {
                    text(p, "answer")?.to_owned()
                } else {
                    if !self.clock_set {
                        return Err(invalid("set_clock is required for local mock answers"));
                    }
                    crate::mock::mock_ai_answer(
                        question.to_owned(),
                        String::new(),
                        wall_ms,
                        self.offset_minutes,
                    )
                };
                let default_turn = if wake {
                    1
                } else {
                    self.ai.local_turn.unwrap_or(0).saturating_add(1)
                };
                let turn = num(p, "turnId", default_turn)?;
                let previous_id = self.ai.local_history["records"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|record| {
                        num(record, "replyId", record["id"].as_i64()?.saturating_mul(2)).ok()
                    })
                    .max()
                    .unwrap_or(0);
                let ask_id = previous_id
                    .checked_add(1)
                    .ok_or_else(|| invalid("local history ID exhausted"))?;
                let reply_id = ask_id
                    .checked_add(1)
                    .ok_or_else(|| invalid("local history ID exhausted"))?;
                let mut due = now;
                let mut queue = VecDeque::new();
                if wake && !flag(p, "active")? {
                    queue.push_back((
                        now,
                        wire::evenai_ctrl(magic, 1, session, Some(1), Some(1), 0),
                    ));
                    due = due.saturating_add(300);
                }
                queue.push_back((
                    due,
                    wire::evenai_ask(
                        self.ai_magic()?,
                        session,
                        question,
                        0,
                        0,
                        0,
                        0,
                        turn,
                        ask_id,
                        0,
                    ),
                ));
                queue.push_back((due, wire::evenai_analyse(self.ai_magic()?, session, 0)));
                due = due.saturating_add(350);
                let chunks = wire::split_utf8(&answer, 512);
                for (i, chunk) in chunks.iter().enumerate() {
                    queue.push_back((
                        due,
                        wire::evenai_reply(
                            self.ai_magic()?,
                            session,
                            chunk,
                            i as i64,
                            1,
                            0,
                            i64::from(i + 1 == chunks.len()),
                            turn,
                            reply_id,
                            0,
                        ),
                    ));
                    due = due.saturating_add(120);
                }
                if wake && !flag(p, "active")? {
                    self.ai_begin(session, Some(1), now)?;
                }
                self.ai.reply = queue;
                self.ai.local_turn = Some(turn);
                self.ai.peer_turn = None;
                self.ai.last_question = Some(question.to_owned());
                self.ai.last_answer = None;
                self.ai.pending_turn = Some(LocalTurn {
                    question: question.to_owned(),
                    answer,
                    turn,
                    created_at: wall_ms.div_euclid(1000),
                    ask_id,
                    reply_id,
                });
                self.ai.error = None;
                self.ai.status = Some("Preparing response".into());
                return self.tick_ai(now);
            }
            _ => return Err(invalid(format!("unknown Even AI action {action}"))),
        };
        let event = matches!(
            action,
            "confirm-skill" | "cancel-skill" | "skill-timeout" | "suggestion-confirm"
        )
        .then(|| wire::parse_evenai(&packet));
        self.ai_send(packet)?;
        if let Some(packet) = event {
            let brightness = action == "confirm-skill"
                && self.ai.skills.iter().any(|skill| {
                    skill["instanceId"] == packet["event"]["skillActionInfo"]["skillInstanceId"]
                        && matches!(skill["skillId"].as_u64(), Some(1 | 8))
                });
            self.ai.skill_event(&packet["event"], false);
            if brightness {
                self.log_session_status("EVENAI_SKILL_BRIGHTNESS", DeviceRole::G2Right, 0, 0);
            }
        }
        Ok(())
    }
}
struct HistoryPage {
    records: Vec<Value>,
    topic: Value,
    older: bool,
    newer: bool,
}

impl HistoryPage {
    fn select(p: &Value, direction: i64, anchor: i64, max: i64, offset: i32) -> Result<Self> {
        let items = p["records"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut sorted = Vec::with_capacity(items.len());
        for entry in items {
            let id = num(entry, "id", 0)?;
            let at = num(entry, "createdAt", 0)?;
            let turn = num(entry, "turnId", id)?;
            let ask_id = num(
                entry,
                "askId",
                id.saturating_mul(2).saturating_sub(1).max(0),
            )?;
            let reply_id = num(entry, "replyId", id.saturating_mul(2))?;
            let record = json!({"createdAtUtcS":at,
                "ask":{"text":text(entry,"question")?,"turnId":turn,"id":ask_id},
                "reply":{"text":text(entry,"answer")?,"turnId":turn,"id":reply_id,"streamEnable":1,"fTextEnd":1}});
            sorted.push((at, ask_id, record));
        }
        sorted.sort_by_key(|(at, id, _)| (*at, *id));
        let oldest = sorted.first().map(|r| r.0).unwrap_or(0);
        let newest = sorted.last().map(|r| r.0).unwrap_or(0);
        let limit = if max == 0 {
            20
        } else {
            usize::try_from(max).unwrap_or(usize::MAX)
        };
        let candidates = match (direction, anchor) {
            (2, x) if x > 0 => &sorted[..sorted.partition_point(|r| r.0 < x)],
            (3, x) if x > 0 => &sorted[sorted.partition_point(|r| r.0 <= x)..],
            _ => &sorted[..],
        };
        let page = if (direction == 2 && anchor == 0) || (direction == 3 && anchor > 0) {
            &candidates[..limit.min(candidates.len())]
        } else {
            &candidates[candidates.len().saturating_sub(limit)..]
        };
        let start = page.first().map(|r| r.0).unwrap_or(0);
        let end = page.last().map(|r| r.0).unwrap_or(0);
        let topic = json!({"topicId":1,"anchorId":end,"title":"Even AI conversation history","startAtUtcS":start,
            "endAtUtcS":end,"recordCount":page.len(),"timeText":crate::mock::history_timestamp(end,offset)});
        Ok(Self {
            records: page.iter().map(|r| r.2.clone()).collect(),
            topic,
            older: !page.is_empty() && start > oldest,
            newer: !page.is_empty() && end < newest,
        })
    }
}

const AGENT_NAMES: [&str; 5] = ["Even AI", "Muse", "Grok Bot", "Hark Pro", "Custom agent"];

fn agent_menu(magic: i64, params: &Value) -> Result<(Vec<u8>, i64, Value)> {
    let revision = num(params, "revision", 1)?;
    let current = num(params, "currentAgentId", 1)?;
    let items = Value::Array(
        AGENT_NAMES
            .into_iter()
            .enumerate()
            .map(|(index, name)| json!({"agentId": index + 1, "name": name}))
            .collect(),
    );
    let packet = wire::evenai_agent_menu(magic, 0, revision, current, &items, 13);
    Ok((packet, current, items))
}

/// Preview only the locally generated content of a demo before the glasses reply.
/// Magic zero is reserved for the preview and never allocated by the session.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn even_ai_demo_packet(action_id: String, payload_json: String) -> Result<String> {
    let p: Value = serde_json::from_str(&payload_json).map_err(|e| invalid(e.to_string()))?;
    if !p.is_object() {
        return Err(invalid("expected demo parameters"));
    }
    let packet = match action_id.as_str() {
        "action.ai.g2-even-ai-send-agent-menu" => agent_menu(0, &p)?.0,
        "action.ai.g2-even-ai-send-demo-skill" => {
            let instance = required_u64(&p, "instanceId", u32::MAX.into())?;
            wire::evenai_skill(
                0,
                num(&p, "sessionId", 1)?,
                &demo_skill(&p, instance as i64)?,
            )
        }
        _ => return Err(SdkError::UnsupportedAction { action: action_id }),
    };
    decode_even_ai_packet(packet)
}

fn demo_skill(p: &Value, instance: i64) -> Result<Value> {
    let kind = required_u64(p, "skillId", u32::MAX.into())?;
    let mut info = json!({"skillId":kind,"skillInstanceId":instance,"fTextEnd":1,"turnId":num(p,"turnId",0)?,"id":instance%1000});
    let sheet = |primary: &str, secondary: &str, labels: &[&str]| {
        let buttons: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(i, name)| json!({"actionId":i+1,"text":name}))
            .collect();
        let count = usize::from(!buttons.is_empty());
        json!({"primaryText":primary,"secondaryText":secondary,"actions":buttons,"focusedActionId":1,
            "minSelectionCount":count,"maxSelectionCount":count})
    };
    let feature = |id: u8, title: &str, description: &str| json!({"feature":id,"primaryText":title,"secondaryText":description});
    match kind {
        1 | 8 => {
            let brightness = num(p, "brightness", 60)?;
            info["text"] = json!("Adjust brightness?");
            info["actionUi"] = sheet(
                "Brightness",
                &format!("Current {brightness}%"),
                &["Brighter", "Darker", "Auto"],
            );
            info["valueUi"] = json!({"brightnessPercent":brightness,"distance":0,"heightLevel":1,"resultText":format!("Brightness {brightness}%")});
            info["featureUi"] = feature(0, "Brightness", "Glasses brightness control");
        }
        2 => {
            info["text"] = json!("Select a translation language pair");
            info["featureUi"] = feature(2, "Translate", "Live translation");
            info["itemListUi"] = json!({"resultText":"Translation language","textList":{"items":["Korean → English","Korean → Japanese","Korean → Chinese","English → Korean"],"secondaryTexts":["Current pair: en-ja"]}});
            info["actionUi"] = sheet("Start translation", "Select a language, then confirm", &[]);
        }
        7 => {
            info["text"] = json!("Quicklist items");
            info["featureUi"] = feature(0, "Quicklist", "To-do list");
            info["itemListUi"] = json!({"resultText":"Today's tasks","todoList":[{"title":"Drink water","completed":false},{"title":"Bring an umbrella","completed":true}]});
        }
        9 => {
            info["text"] = json!("Recent notes");
            info["featureUi"] = feature(0, "Notes", "Notes list");
            info["itemListUi"] = json!({"resultText":"Notes: 1","textList":{"items":["Welcome"],"secondaryTexts":["This is a sample note fr"]}});
            info["actionUi"] = sheet("Open note", "Shows the selected note", &[]);
        }
        10 => {
            info["text"] = json!("Today's schedule");
            info["featureUi"] = feature(0, "schedule", "Calendar");
            info["itemListUi"] = json!({"resultText":"Today's schedule","calendarList":[
                {"title":"Design review","timeText":"10:00-11:00","locationText":"Meeting room A"},
                {"title":"Lunch walk","timeText":"12:30-13:00","locationText":"Park"},
                {"title":"Development meeting","timeText":"15:00-16:00","locationText":"Online"}]});
            info["actionUi"] = sheet("View schedule", "Shows the schedule on the glasses", &[]);
        }
        _ => {
            let name = match kind {
                0 => "None".into(),
                3 => "Notifications".into(),
                4 => "Teleprompt".into(),
                5 => "Navigation".into(),
                6 => "Conversation".into(),
                11 => "EvenHub".into(),
                12 => "Terminal".into(),
                13 => "Even AI".into(),
                _ => format!("Skill {kind}"),
            };
            info["text"] = json!(format!("{name} — run this skill?"));
            info["actionUi"] = sheet(
                &format!("{name} Run"),
                "Confirm to run the selected action",
                &["Confirm", "Cancel"],
            );
            info["itemListUi"] = json!({"resultText":name,"textList":{"items":["Feature 1","Feature 2","Feature 3"],"secondaryTexts":[]}});
        }
    }
    Ok(info)
}

#[cfg(test)]
mod source_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompanionSession, G2_NOTIFY, g2};
    pub(super) fn ready() -> CompanionSession {
        let session = CompanionSession::new();
        let mut s = session.inner.lock().unwrap();
        s.links[0].snapshot.phase = LinkPhase::Ready;
        s.links[0].snapshot.mtu = 247;
        s.links[0].snapshot.generation = 3;
        drop(s);
        session
    }
    pub(super) fn action(s: &CompanionSession, name: &str, payload: Value) -> Result<()> {
        s.perform_action(format!("action.ai.g2-even-ai-{name}"), payload.to_string())
    }
    fn packets(s: &CompanionSession) -> Vec<Value> {
        let mut receiver = g2::G2Reassembler::default();
        s.drain_effects()
            .into_iter()
            .filter_map(|e| {
                if e.kind != crate::EffectKind::Write {
                    return None;
                }
                let message = receiver.feed(&e.data, None)?;
                assert!(message.crc_ok);
                if message.sid == 0x80 {
                    let fields = crate::parse_fields(&message.payload).unwrap();
                    assert_eq!(crate::get_varint(&fields, 1), Some(14));
                    assert_eq!(crate::get_bytes(&fields, 13), Some(&[][..]));
                    return None;
                }
                if message.sid == 0xe0 {
                    // The end of a session closes the microphone.
                    let fields = crate::parse_fields(&message.payload).unwrap();
                    assert_eq!(crate::get_varint(&fields, 1), Some(15));
                    return None;
                }
                assert_eq!(message.sid, 7);
                Some(
                    serde_json::from_str(&decode_even_ai_packet(message.payload).unwrap()).unwrap(),
                )
            })
            .collect()
    }
    fn control(s: &CompanionSession, status: i64, generation: u64, now: i64) {
        for data in g2::encode_frame(
            &wire::evenai_ctrl(10, status, 7, Some(1), Some(1), 0),
            7,
            0,
            247,
            10,
            2,
            1,
        ) {
            s.receive_notification(DeviceRole::G2Right, generation, G2_NOTIFY.into(), data, now)
                .unwrap();
        }
    }
    #[test]
    fn firmware_controls_wake_and_heartbeat_lifetime() {
        let s = ready();
        let ask =
            json!({"renode":true,"active":true,"question":"Hi","answer":"Reply","sessionId":7});
        for name in ["simulate-hey-even", "ask-mock"] {
            assert!(matches!(
                action(&s, name, ask.clone()),
                Err(SdkError::InvalidState { .. })
            ));
        }
        control(&s, 1, 2, 0);
        s.tick(200).unwrap();
        assert!(packets(&s).is_empty());
        control(&s, 1, 3, 400);
        s.tick(479).unwrap();
        assert!(packets(&s).is_empty());
        s.tick(480).unwrap();
        let config = packets(&s);
        assert_eq!(config[0]["sessionId"], 7);
        assert_eq!(config[0]["config"]["voiceSwitch"], 0);
        s.tick(5479).unwrap();
        assert!(packets(&s).is_empty());
        s.tick(5480).unwrap();
        assert_eq!(packets(&s)[0]["heartbeat"]["hbCnt"], 1);
        action(&s, "ask-mock", ask).unwrap();
        assert_eq!(packets(&s)[0]["ask"]["text"], "Hi");
        control(&s, 4, 3, 5490);
        s.tick(15000).unwrap();
        assert!(packets(&s).is_empty());
    }
    #[test]
    fn session_chunks_non_ascii_answers_and_cancels_pending_writes_on_disconnect() {
        let s = ready();
        control(&s, 1, 3, 100);
        s.tick(180).unwrap();
        packets(&s);
        let answer = "안".repeat(220);
        let ask = json!({"renode":true,"sessionId":7,"turnId":6,"question":"Hi","answer":answer});
        action(&s, "ask-mock", ask.clone()).unwrap();
        assert_eq!(packets(&s)[0]["ask"]["turnId"], 6);
        s.tick(181).unwrap();
        assert_eq!(packets(&s)[0]["analyseError"], 0);
        s.tick(530).unwrap();
        let first = packets(&s)[0]["reply"].clone();
        assert_eq!(first["fTextEnd"], 0);
        s.tick(650).unwrap();
        let last = packets(&s)[0]["reply"].clone();
        assert_eq!(last["fTextEnd"], 1);
        assert_eq!(
            format!(
                "{}{}",
                first["text"].as_str().unwrap(),
                last["text"].as_str().unwrap()
            ),
            answer
        );
        action(&s, "ask-mock", ask).unwrap();
        packets(&s);
        s.disconnect(DeviceRole::G2Right).unwrap();
        s.tick(9000).unwrap();
        assert!(packets(&s).is_empty());
    }
    #[test]
    fn history_pages_sort_by_time_then_id_and_respect_exclusive_anchors() {
        let rows = json!({"records":[{"id":2,"createdAt":60,"question":"2","answer":"a"},{"id":4,"createdAt":120,"question":"4","answer":"d"},{"id":1,"createdAt":60,"question":"1","answer":"b"},{"id":3,"createdAt":90,"question":"3","answer":"c"}]});
        for (dir, anchor, count, expected, previous, next) in [
            (1, 0, 2, "34", true, false),
            (2, 0, 2, "12", false, true),
            (2, 120, 2, "23", false, true),
            (3, 60, 1, "3", true, true),
            (3, 0, 1, "4", true, false),
            (3, 120, 1, "", false, false),
            (1, 0, 0, "1234", false, false),
        ] {
            let page = HistoryPage::select(&rows, dir, anchor, count, 540).unwrap();
            assert_eq!(
                page.records
                    .iter()
                    .map(|r| r["ask"]["text"].as_str().unwrap())
                    .collect::<String>(),
                expected
            );
            assert_eq!((page.older, page.newer), (previous, next));
        }
        let s = ready();
        action(&s, "serve-local-history", rows).unwrap();
        let first = packets(&s);
        let topic = &first[0]["history"]["pageItem"]["topic"];
        assert_eq!(topic["recordCount"], 4);
        assert_eq!(topic["timeText"], "01-01 00:02");
        for i in 1..4 {
            s.tick(40 * i).unwrap();
            let packets = packets(&s);
            let item = &packets[0]["history"]["pageItem"];
            assert_eq!(item["itemIndex"], i);
            assert!(item["topic"].is_null());
        }
        s.tick(121).unwrap();
        assert_eq!(packets(&s)[0]["history"]["pageEnd"]["itemCount"], 4);
    }
    #[test]
    fn action_ids_reach_their_real_payload_types() {
        let s = ready();
        for (id, params, path, expected) in [
            (
                "set-voice-wake",
                json!({"enable":false}),
                "/config/voiceSwitch",
                json!(1),
            ),
            (
                "simulate-hey-even",
                json!({"renode":false}),
                "/ctrl/status",
                json!(1),
            ),
            ("exit", json!({}), "/ctrl/status", json!(3)),
            ("home", json!({}), "/home/suggestions/0/0", json!(1)),
            (
                "send-agent-menu",
                json!({}),
                "/agentMenu/items/1/name",
                json!("Muse"),
            ),
            (
                "select-agent",
                json!({"agentId":3,"requestId":12}),
                "/agentSwitchRequest/requestId",
                json!(12),
            ),
            (
                "send-event",
                json!({"sessionId":8,"event":2}),
                "/event/event",
                json!(2),
            ),
            (
                "confirm-skill",
                json!({"instanceId":6,"selectedActionIds":[0,1]}),
                "/event/skillAction/selectedActionIds",
                json!([0, 1]),
            ),
            (
                "cancel-skill",
                json!({"instanceId":6}),
                "/event/skillActionCancel/skillInstanceId",
                json!(6),
            ),
            (
                "skill-timeout",
                json!({"instanceId":6}),
                "/event/skillActionConfirmTimeout/skillInstanceId",
                json!(6),
            ),
            (
                "suggestion-confirm",
                json!({"suggestionId":3}),
                "/event/suggestionConfirm/suggestionId",
                json!(3),
            ),
            (
                "request-history",
                json!({"requestId":8}),
                "/history/pageRequest/requestId",
                json!(8),
            ),
        ] {
            action(&s, id, params).unwrap();
            assert_eq!(packets(&s)[0].pointer(path), Some(&expected), "{id}");
        }
        for kind in 0..=13 {
            action(
                &s,
                "send-demo-skill",
                json!({"instanceId":90,"skillId":kind}),
            )
            .unwrap();
            assert_eq!(packets(&s)[0]["skill"]["skillId"], kind);
        }
        assert!(
            action(
                &s,
                "confirm-skill",
                json!({"instanceId":2,"selectedActionIds":[-1]})
            )
            .is_err()
        );
        assert!(packets(&s).is_empty());
    }
}
