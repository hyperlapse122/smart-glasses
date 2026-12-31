use super::{HistoryPage, agent_menu, invalid, num};
use crate::{Result, State};
use even_protocol::g2::services as wire;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const TIMEOUT: i64 = 2_000;
const MAX_PAGE_ITEMS: usize = 1000;

#[derive(Debug)]
pub(super) struct Request {
    pub(super) magic: i64,
    pub(super) session: i64,
    pub(super) id: i64,
    pub(super) deadline: i64,
}

impl Request {
    fn matches_session(&self, session: i64) -> bool {
        self.session == session || self.session == 0 || session == 0
    }

    fn matches_agent_reply(&self, packet: &Value, session: i64) -> bool {
        self.matches_session(session)
            && if packet["command_id"] == 16 {
                packet["agent_switch_rsp"]["requestId"] == self.id
            } else {
                packet["magic"] == self.magic
                    && packet["comm_error"].as_i64().is_some_and(|code| code != 0)
            }
    }
}

#[derive(Debug)]
pub(super) struct PendingPage {
    pub(super) request: Request,
    pub(super) direction: i64,
    items: BTreeMap<u64, Value>,
}

impl PendingPage {
    pub(super) fn new(request: Request, direction: i64) -> Self {
        Self {
            request,
            direction,
            items: BTreeMap::new(),
        }
    }

    fn matches(&self, session: i64, part: &Value) -> bool {
        self.request.matches_session(session)
            && part["requestId"] == self.request.id
            && part["direction"] == self.direction
    }
}

impl State {
    pub(super) fn ai_request(&self, magic: i64, session: i64, id: i64) -> Request {
        Request {
            magic,
            session,
            id,
            deadline: self.ai_clock().saturating_add(TIMEOUT),
        }
    }

    pub(super) fn ai_request_deadline(&self) -> Option<i64> {
        let agent = self.ai.agent_request.as_ref();
        let page = self.ai.history_request.as_ref().map(|page| &page.request);
        agent
            .into_iter()
            .chain(page)
            .map(|request| request.deadline)
            .min()
    }

    pub(super) fn ai_expire_requests(&mut self, now: i64) {
        if self
            .ai
            .agent_request
            .as_ref()
            .is_some_and(|request| now >= request.deadline)
        {
            self.ai.agent_request = None;
            self.ai.error = Some("agent_switch_timeout".into());
        }
        if self
            .ai
            .history_request
            .as_ref()
            .is_some_and(|page| now >= page.request.deadline)
        {
            self.ai.history_request = None;
            self.ai.error = Some("history_page_timeout".into());
        }
    }

    pub(super) fn ai_reject_request(&mut self, packet: &Value, error: String) -> bool {
        let session = packet["session_id"].as_i64().unwrap_or(0);
        if self
            .ai
            .agent_request
            .as_ref()
            .is_some_and(|request| request.matches_agent_reply(packet, session))
        {
            self.ai.agent_request = None;
        } else if packet["command_id"] == 12
            && let Some(end) = packet.pointer("/history/pageEnd")
            && self
                .ai
                .history_request
                .as_ref()
                .is_some_and(|page| page.matches(session, end))
        {
            self.ai.history_request = None;
        } else {
            return false;
        }
        self.ai.error = Some(error);
        true
    }

    pub(super) fn ai_send_agent_menu(&mut self, magic: i64, params: &Value) -> Result<()> {
        let (packet, current, items) = agent_menu(magic, params)?;
        self.ai_send(packet)?;
        self.ai.current_agent = Some(current);
        self.ai.agents = items;
        Ok(())
    }

    pub(super) fn ai_agent_packet(&mut self, packet: &Value, session: i64) -> Result<()> {
        if packet["command_id"] == 14 || packet["agent_menu_req"] == true {
            let magic = self.ai_magic()?;
            self.ai_send_agent_menu(magic, &json!({}))?;
        }
        if packet["command_id"] != 14
            && let Some(menu) = packet.get("agent_menu")
        {
            self.ai.current_agent = menu["currentAgentId"].as_i64();
            self.ai.agents = menu["items"].clone();
        }
        if packet["command_id"] == 16
            && let Some(response) = packet.get("agent_switch_rsp")
            && self
                .ai
                .agent_request
                .as_ref()
                .is_some_and(|request| request.matches_agent_reply(packet, session))
        {
            self.ai.agent_request = None;
            let result = response["result"].as_i64().unwrap_or(0);
            if result == 0 {
                self.ai.current_agent = response["currentAgentId"].as_i64();
            } else {
                self.ai.error = Some(format!("agent_switch_rejected: {result}"));
            }
        }
        if let Some(request) = packet.get("agent_switch_req") {
            let agent = request["agentId"].as_i64().unwrap_or(0);
            let name = usize::try_from(agent)
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| super::AGENT_NAMES.get(i));
            let result = i64::from(name.is_none());
            let magic = self.ai_magic()?;
            self.ai_send(wire::evenai_agent_switch_response(
                magic,
                session,
                request["requestId"].as_i64().unwrap_or(0),
                result,
                1,
                if result == 0 {
                    agent
                } else {
                    self.ai.current_agent.unwrap_or(1)
                },
            ))?;
            if let Some(name) = name {
                self.ai.current_agent = Some(agent);
                let magic = self.ai_magic()?;
                self.ai_send(wire::evenai_agent_switch_info_mobile(
                    magic, session, agent, name, "", 0,
                ))?;
            }
        }
        Ok(())
    }

    pub(super) fn ai_history_packet(
        &mut self,
        history: &Value,
        session: i64,
        now: i64,
    ) -> Result<()> {
        if let Some(request) = history.get("pageRequest") {
            let direction = num(request, "direction", 1)?;
            let anchor = num(request, "anchorId", 0)?;
            let limit = num(request, "maxRecords", 20)?;
            let req = num(request, "requestId", 0)?;
            let page = HistoryPage::select(
                &self.ai.local_history,
                direction,
                anchor,
                limit,
                self.offset_minutes,
            )?;
            return self.queue_history(page, session, req, direction, now);
        }
        self.apply_history_deletions(history);
        let Some(page) = self.ai.history_request.as_mut() else {
            return Ok(());
        };
        if let Some(item) = history.get("pageItem")
            && page.matches(session, item)
            && let Some(index) = item["itemIndex"]
                .as_u64()
                .or_else(|| item.get("itemIndex").is_none().then_some(0))
            && index < MAX_PAGE_ITEMS as u64
        {
            page.items.insert(index, item.clone());
        }
        if let Some(end) = history.get("pageEnd")
            && page.matches(session, end)
        {
            let status = end["status"].as_u64().unwrap_or(0);
            let count = end["itemCount"].as_u64().unwrap_or(0);
            let items = std::mem::take(&mut page.items);
            self.ai.history_request = None;
            if status == 0 && count == items.len() as u64 && items.keys().copied().eq(0..count) {
                self.ai.remote_history =
                    json!({"end": end, "items": items.into_values().collect::<Vec<_>>()});
            } else {
                self.ai.error = Some("incomplete_history_page".into());
            }
        }
        Ok(())
    }

    fn apply_history_deletions(&mut self, history: &Value) {
        let record = &history["deleteRecord"];
        let delete_record = record["id"]
            .as_i64()
            .map(|id| (id, record["createdAtUtcS"].as_i64().unwrap_or(0)));
        let topic = &history["deleteTopic"];
        let delete_range = topic["endAtUtcS"]
            .as_i64()
            .map(|end| (topic["startAtUtcS"].as_i64().unwrap_or(0), end));
        if delete_record.is_none() && delete_range.is_none() {
            return;
        }
        let deleted = |at: Option<i64>, id: Option<i64>| {
            at.is_some_and(|at| {
                delete_record.is_some_and(|(record, time)| Some(record) == id && at == time)
                    || delete_range.is_some_and(|(start, end)| (start..=end).contains(&at))
            })
        };
        if let Some(records) = self.ai.local_history["records"].as_array_mut() {
            records.retain(|row| {
                let id = row["replyId"]
                    .as_i64()
                    .or_else(|| row["id"].as_i64().map(|id| id.saturating_mul(2)));
                !deleted(row["createdAt"].as_i64(), id)
            });
        }
        if let Some(items) = self.ai.remote_history["items"].as_array_mut() {
            items.retain(|item| {
                let row = &item["record"];
                !deleted(row["createdAtUtcS"].as_i64(), row["reply"]["id"].as_i64())
            });
        }
        self.ai.history.clear();
    }

    pub(super) fn queue_history(
        &mut self,
        page: HistoryPage,
        session: i64,
        req: i64,
        direction: i64,
        now: i64,
    ) -> Result<()> {
        if page.records.len() > MAX_PAGE_ITEMS {
            return Err(invalid("history page exceeds 1000 items"));
        }
        let mut queue = std::collections::VecDeque::new();
        for (index, record) in page.records.iter().enumerate() {
            queue.push_back((
                now.saturating_add(40 * index as i64),
                wire::evenai_history_page_item(
                    self.ai_magic()?,
                    session,
                    req,
                    direction,
                    index as i64,
                    record,
                    (index == 0).then_some(&page.topic),
                ),
            ));
        }
        let count = queue.len() as i64;
        queue.push_back((
            now.saturating_add(40 * count.saturating_sub(1).max(0)),
            wire::evenai_history_page_end(
                self.ai_magic()?,
                session,
                req,
                direction,
                0,
                count,
                page.older,
                page.newer,
            ),
        ));
        self.ai.history = queue;
        self.tick_ai(now)
    }
}
