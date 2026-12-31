//! The phone owns translation pacing. A pair change invalidates the old
//! stream before a new OPEN is sent, including when the new OPEN fails.
use super::{
    DeviceRole, LinkPhase, Pending, Result, SdkError, State, build_app_action, package,
    required_text,
};
use even_protocol::{g2::services as wire, proto::fields::Reader};
use serde_json::{Value, json};
use std::collections::VecDeque;

const SID: u8 = 5;
const OPEN: u64 = 1;
const CLOSE: u64 = 2;
const PAUSE: u64 = 3;
const RESUME: u64 = 4;
const HEARTBEAT_MS: i64 = 3000;

#[derive(Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TranslationSnapshot {
    pub active: bool,
    pub paused: bool,
    pub language_pair: String,
    pub use_audio: bool,
    pub streaming: bool,
    pub last_source: Option<String>,
    pub last_target: Option<String>,
    pub error: Option<String>,
}
impl std::fmt::Debug for TranslationSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranslationSnapshot")
            .field("active", &self.active)
            .field("paused", &self.paused)
            .field("streaming", &self.streaming)
            .finish_non_exhaustive()
    }
}
impl Default for TranslationSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            paused: false,
            language_pair: "en-ja".into(),
            use_audio: true,
            streaming: false,
            last_source: None,
            last_target: None,
            error: None,
        }
    }
}
type Samples = VecDeque<(String, String)>;

#[derive(Default)]
pub(crate) struct Translation {
    pub view: TranslationSnapshot,
    samples: Samples,
    next_open_samples: Option<(String, Samples)>,
    due: i64,
}
impl Translation {
    pub fn end_session(&mut self) {
        self.cancel();
        self.view.active = false;
        self.view.paused = false;
    }
    pub fn cancel(&mut self) {
        self.samples.clear();
        self.view.streaming = false;
    }
    pub fn reject(&mut self, reason: String) {
        self.cancel();
        self.view.error = Some(reason);
    }
    pub fn confirm(&mut self, cmd: u64, now: i64) {
        self.view.error = None;
        match cmd {
            OPEN => {
                self.view.active = true;
                self.view.paused = false;
                self.view.streaming = true;
                // The glasses refuse a heartbeat until their page is up, shortly after they confirm.
                self.due = if self.samples.is_empty() {
                    now.saturating_add(HEARTBEAT_MS)
                } else {
                    now
                };
            }
            CLOSE => {
                self.end_session();
            }
            PAUSE => self.view.paused = true,
            RESUME => {
                self.view.active = true;
                self.view.paused = false;
                self.due = now;
            }
            _ => {}
        }
    }
    fn take_configured_samples(&mut self, pair: &str) -> Samples {
        self.next_open_samples
            .take()
            .filter(|(configured_pair, _)| configured_pair == pair)
            .map(|(_, samples)| samples)
            .unwrap_or_default()
    }
    fn next(&mut self, now: i64, magic: u8) -> Vec<u8> {
        if !self.view.paused
            && let Some((src, dst)) = self.samples.pop_front()
        {
            self.due = now.saturating_add(900);
            let data = wire::translate_result(
                magic.into(),
                &src,
                &dst,
                0,
                self.samples.is_empty() as i64,
                "",
            );
            self.view.last_source = Some(src);
            self.view.last_target = Some(dst);
            return data;
        }
        self.due = now.saturating_add(if self.view.paused { 500 } else { HEARTBEAT_MS });
        wire::translate_heartbeat(magic.into())
    }
}
fn invalid(detail: &str) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.into(),
    }
}
fn samples(p: &Value, pair: &str) -> Result<Option<Samples>> {
    if let Some(items) = p.get("samples") {
        let items = items
            .as_array()
            .ok_or_else(|| invalid("samples must be an array"))?;
        let result = items
            .iter()
            .map(|v| {
                Ok((
                    required_text(v, "source")?.to_owned(),
                    required_text(v, "target")?.to_owned(),
                ))
            })
            .collect::<Result<Samples>>()?;
        return Ok(Some(result));
    }
    if p["demo"].as_bool() == Some(true) {
        return Ok(Some(
            crate::hub::local::local_hub_translation_samples(pair.into())
                .into_iter()
                .map(|v| (v.src, v.dst))
                .collect(),
        ));
    }
    Ok(None)
}
impl State {
    pub(super) fn translate_action(&mut self, id: &str, p: &Value) -> Result<()> {
        self.translate_with_allocator(id, p, Self::next_magic)
    }

    pub(super) fn translate_with_allocator(
        &mut self,
        id: &str,
        p: &Value,
        allocate: impl FnOnce(&mut Self) -> Result<u8>,
    ) -> Result<()> {
        let pair_change = id == "action.glassapps.g2-translate-set-language-pair";
        let mut params = p.clone();
        let current = &self.apps.translation.view;
        let mut pair = current.language_pair.clone();
        let mut audio = current.use_audio;
        if pair_change || id.ends_with("-control") {
            if let Some(value) = p.get("languagePair") {
                let name = value
                    .as_str()
                    .ok_or_else(|| invalid("languagePair must be text"))?
                    .trim();
                pair = if name.is_empty() {
                    "en-ja".into()
                } else {
                    name.into()
                };
            }
            if let Some(value) = p.get("useAudio") {
                audio = value
                    .as_bool()
                    .ok_or_else(|| invalid("useAudio must be boolean"))?
            }
            if pair_change
                && !current.active
                && !matches!(
                    self.links[0].pending,
                    Some(Pending::App { service: SID, .. })
                )
            {
                let configured = samples(p, &pair)?;
                let state = &mut self.apps.translation;
                if state.view.language_pair != pair
                    || p.get("demo").is_some()
                    || configured.is_some()
                {
                    state.next_open_samples = configured.map(|samples| (pair.clone(), samples));
                }
                let view = &mut state.view;
                view.language_pair = pair;
                view.use_audio = audio;
                view.error = None;
                return Ok(());
            }
            if !params.is_object() {
                return Err(invalid("translation options must be an object"));
            }
            params["languagePair"] = json!(pair);
            params["useAudio"] = json!(audio);
            if pair_change {
                params["command"] = json!(OPEN);
            }
        }
        let action = if pair_change {
            "action.glassapps.g2-translate-control"
        } else {
            id
        };
        let (_, cmd, tag, body, wait) = build_app_action(action, &params)?;
        let control = if cmd == 1 {
            params["command"].as_u64().unwrap()
        } else {
            cmd
        };
        let opens = cmd == 1 && control == OPEN;
        let new_samples = if opens {
            samples(&params, &pair)?
        } else {
            None
        };
        let replacing = pair_change
            && matches!(
                self.links[0].pending,
                Some(Pending::App { service: SID, .. })
            );
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || (self.links[0].pending.is_some() && !replacing)
            || self.ota.is_some()
            || self.efs.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "Translate requires a ready right lens without another request".into(),
            });
        }
        let magic = allocate(self).inspect_err(|error| {
            self.apps.translation.view.error = Some(error.to_string());
            self.error = Some(error.to_string());
        })?;
        let payload = package(cmd, magic, tag, &body);
        if wait {
            self.app_request(SID, magic, control, payload)?;
        } else {
            self.write_g2(DeviceRole::G2Right, SID, payload, true)?;
        }
        if opens {
            self.stop_other_g2_streams(SID);
        }
        let state = &mut self.apps.translation;
        state.view.error = None;
        if cmd == 1 {
            if matches!(control, OPEN | CLOSE) {
                state.cancel()
            }
            if opens {
                let configured = state.take_configured_samples(&pair);
                state.samples = new_samples.unwrap_or(configured);
                state.view.last_source = None;
                state.view.last_target = None;
            }
            state.view.language_pair = pair;
            state.view.use_audio = audio;
        } else if cmd == 2 {
            state.view.last_source = params["source"].as_str().map(str::to_owned);
            state.view.last_target = params["target"].as_str().map(str::to_owned);
        }
        Ok(())
    }
    pub(super) fn translation_deadline(&self) -> Option<i64> {
        let state = &self.apps.translation;
        (state.view.streaming
            && state.view.active
            && !matches!(
                self.links[0].pending,
                Some(Pending::App { service: SID, .. })
            ))
        .then_some(state.due)
    }
    pub(super) fn tick_translation(&mut self, now: i64) -> Result<()> {
        let state = &self.apps.translation;
        if !state.view.streaming
            || !state.view.active
            || now < state.due
            || matches!(
                self.links[0].pending,
                Some(Pending::App { service: SID, .. })
            )
        {
            return Ok(());
        }
        let magic = self.next_magic()?;
        let packet = self.apps.translation.next(now, magic);
        self.write_g2(DeviceRole::G2Right, SID, packet, true)
    }
    pub(super) fn receive_translation(&mut self, payload: &[u8], now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Ok(());
        }
        let msg = Reader::new(payload);
        if let Some(body) = msg.message(9)
            && body.has(1)
        {
            let data = wire::translate_lang_switch_response(self.next_magic()?.into(), 0);
            self.write_g2(DeviceRole::G2Right, SID, data, true)?;
        }
        let pending = match self.links[0].pending {
            Some(Pending::App {
                service: SID,
                sent_command,
                ..
            }) => Some(sent_command),
            _ => None,
        };
        if !matches!(pending, Some(OPEN | CLOSE))
            && let Some(result) = msg.message(4)
        {
            let state = &mut self.apps.translation;
            let code = result.int(3).unwrap_or(0);
            if code != 0 {
                state.reject(format!("Translate result error {code}"));
            } else {
                if let Some(source) = result.text(1).filter(|text| !text.is_empty()) {
                    state.view.last_source = Some(source);
                }
                if let Some(target) = result.text(2).filter(|text| !text.is_empty()) {
                    state.view.last_target = Some(target);
                }
                if result.int(4).unwrap_or(0) != 0 {
                    state.view.active = true;
                }
            }
        }
        if matches!(
            self.links[0].pending,
            Some(Pending::App { service: SID, .. })
        ) {
            return Ok(());
        }
        if msg.int(1) == Some(161)
            && let Some(control) = msg.message(3)
        {
            let command = control.int(1).unwrap_or_default() as u64;
            let code = control.int(4).unwrap_or(0);
            if command == OPEN && code == 0 {
                self.stop_other_g2_streams(SID);
            }
            let state = &mut self.apps.translation;
            if code != 0 {
                state.reject(format!("Translate control error {code}"));
                return Ok(());
            }
            if let Some(pair) = control.text(2).filter(|x| !x.is_empty()) {
                state.view.language_pair = pair
            }
            if let Some(audio) = control.boolean(3) {
                state.view.use_audio = audio
            }
            if command == OPEN {
                state.cancel();
                let pair = state.view.language_pair.clone();
                state.samples = state.take_configured_samples(&pair);
                state.view.last_source = None;
                state.view.last_target = None;
            }
            state.confirm(command, now);
        } else if msg.int(1) == Some(161)
            && let Some(notice) = msg.message(5)
        {
            // The glasses report a page they closed themselves, for example for another app.
            let state = &mut self.apps.translation;
            match (
                notice.int(1).unwrap_or(0) as u64,
                notice.int(2).unwrap_or(0),
            ) {
                (OPEN, 0) => state.view.active = true,
                (command, 0) => state.confirm(command, now),
                (_, code) => state.reject(format!("Translate notification error {code}")),
            }
        }
        Ok(())
    }
}
