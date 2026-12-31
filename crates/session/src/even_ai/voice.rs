use super::{Conversation, invalid, num};
use crate::deadline::after;
use crate::{
    DeviceRole, LinkPhase, Result, SdkError, State, get_bytes, get_varint, hub_page, package,
    parse_fields,
};
use even_protocol::g2::services as wire;
use serde_json::{Value, json};
use std::collections::VecDeque;

const PCM_LIMIT: usize = 256 * 1024;
const ACK_TIMEOUT_MS: i64 = 3_000;
const VAD_TIMEOUT_MS: i64 = 8_000;
const SILENCE_BYTES: usize = 16_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Page { retry: bool },
    Enable { retry: bool },
    Disable,
}

impl Stage {
    fn response(self) -> (u64, u64, u64) {
        match self {
            Self::Page { .. } => (1, 4, 0),
            Self::Enable { .. } => (16, 19, 1),
            Self::Disable => (16, 19, 0),
        }
    }
}

#[derive(Debug)]
struct Waiter {
    stage: Stage,
    magic: u8,
    deadline: i64,
}

enum CaptureKind {
    Timed { duration: i64, owns_mic: bool },
    Vad,
}

/// Why finished PCM is waiting, so that a host submits only spoken questions by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Voice,
    Recent,
    Timed,
}

struct ReadyPcm {
    source: Source,
    pcm: VecDeque<u8>,
}

struct Capture {
    kind: CaptureKind,
    deadline: Option<i64>,
    pcm: VecDeque<u8>,
}

#[derive(Default)]
pub(super) struct Voice {
    pending: Option<Waiter>,
    capture: Option<Capture>,
    ready_pcm: Option<ReadyPcm>,
    recent: VecDeque<u8>,
    speech: VecDeque<u8>,
    silence: usize,
    audio_due: Option<i64>,
    pub(super) armed: bool,
    pub(super) streaming: bool,
    last_packet: i64,
    /// The glasses closed a session of an earlier app run. Packets still on their way prove nothing.
    closed: bool,
    pub(super) stopped: bool,
    pub(super) native_wake: bool,
    pub(super) auto_capture: bool,
    published_at: Option<i64>,
    unpublished: bool,
    published: Value,
}

/// The shortest time between two published microphone states.
const PUBLISH_MS: i64 = 100;

/// An open microphone sends a packet about every 40 ms. After this long without one it is closed.
const PACKET_GAP_MS: i64 = 1_000;

/// How often a microphone that waits for the right lens looks again.
const RETRY_MS: i64 = 100;

impl Voice {
    /// Packets of a session that an earlier app run left open stop when the glasses close it, so
    /// packets alone do not prove that the microphone is still open.
    fn sends_audio(&self, now: i64) -> bool {
        self.armed || self.streaming && now.saturating_sub(self.last_packet) < PACKET_GAP_MS
    }
    pub(super) fn deadline(&self, now: i64) -> Option<i64> {
        [
            self.unpublished
                .then(|| after(self.published_at, PUBLISH_MS, now)),
            self.pending.as_ref().map(|waiter| waiter.deadline),
            self.audio_due,
            self.capture.as_ref().and_then(|capture| capture.deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Voice")
            .field("pending", &self.pending)
            .field("armed", &self.armed)
            .field("streaming", &self.streaming)
            .finish_non_exhaustive()
    }
}

fn append_bounded(buffer: &mut VecDeque<u8>, pcm: &[u8]) {
    let pcm = &pcm[pcm.len().saturating_sub(PCM_LIMIT)..];
    buffer.drain(..(buffer.len() + pcm.len()).saturating_sub(PCM_LIMIT));
    buffer.extend(pcm);
}

fn has_energy(pcm: &[u8], minimum: usize) -> bool {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .filter(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]).unsigned_abs() >= 256)
        .take(minimum)
        .count()
        == minimum
}

impl Voice {
    pub(super) fn reserves_magic(&self, magic: u8) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.magic == magic)
    }

    pub(super) fn clear_capture(&mut self) {
        self.capture = None;
        self.ready_pcm = None;
    }
}
impl Conversation {
    pub(super) fn microphone_state(&self) -> Value {
        json!({
            "armed": self.voice.armed, "streaming": self.voice.streaming,
            "pending": self.voice.pending.is_some() || self.voice.audio_due.is_some(),
            "capturing": self.voice.capture.is_some(),
            "captureReady": self.voice.ready_pcm.is_some(),
            "captureSource": self.voice.ready_pcm.as_ref().map(|ready| match ready.source {
                Source::Voice => "voice",
                Source::Recent => "recent",
                Source::Timed => "timed",
            }),
            "stats": self.voice.published
        })
    }

    pub(super) fn take_pcm(&mut self) -> Option<Vec<u8>> {
        self.voice.ready_pcm.take().map(|ready| ready.pcm.into())
    }
}

impl State {
    pub(in crate::even_ai) fn voice_on_wake(&mut self, now: i64) {
        self.ai.voice.native_wake = self.links[0].snapshot.device_id == "g2_r";
        self.ai.voice.stopped = false;
        self.ai.voice.closed = false;
        // Firmware without an open page never answers a close, and this wake opens the microphone again.
        self.ai
            .voice
            .pending
            .take_if(|waiter| waiter.stage == Stage::Disable);
        self.ai.voice.recent.clear();
        self.ai.voice.speech.clear();
        self.ai.voice.silence = 0;
        if self.ai.voice.native_wake {
            self.ai.voice.audio_due = None;
            self.capture_open_microphone(now);
        } else {
            self.ai.voice.audio_due = Some(now.saturating_add(180));
        }
    }

    pub(in crate::even_ai) fn voice_tick(&mut self, now: i64) -> Result<()> {
        if self.ai.voice.unpublished
            && self
                .ai
                .voice
                .published_at
                .is_none_or(|at| now.saturating_sub(at) >= PUBLISH_MS)
        {
            self.publish_microphone(now)?;
        }
        if self
            .ai
            .voice
            .pending
            .as_ref()
            .is_some_and(|waiter| now >= waiter.deadline)
        {
            self.voice_unanswered();
        }
        if self.ai.voice.audio_due.is_some_and(|due| now >= due) {
            self.ai.voice.audio_due = None;
            if self.links[1].snapshot.phase == LinkPhase::Ready {
                self.start_audio(now)?;
            }
        }
        if self
            .ai
            .voice
            .capture
            .as_ref()
            .and_then(|capture| capture.deadline)
            .is_some_and(|deadline| now >= deadline)
        {
            let vad = self
                .ai
                .voice
                .capture
                .as_ref()
                .is_some_and(|capture| matches!(capture.kind, CaptureKind::Vad));
            self.finish_capture(if vad { Some("vad_timeout") } else { None }, now)?;
        }
        Ok(())
    }

    fn publish_microphone(&mut self, now: i64) -> Result<()> {
        self.ai.voice.published = self.ai.microphone.stats().map_err(super::audio_error)?;
        self.ai.voice.published_at = Some(now);
        self.ai.voice.unpublished = false;
        Ok(())
    }

    pub(in crate::even_ai) fn voice_action(
        &mut self,
        action: &str,
        p: &Value,
        now: i64,
    ) -> Result<()> {
        match action {
            "audio-start" => self.start_audio(now),
            "audio-stop" => self.stop_audio(true, now),
            "reset-mic-pcm" => {
                self.ai.voice.capture = None;
                self.ai.voice.ready_pcm = None;
                self.ai.voice.recent.clear();
                self.ai.voice.speech.clear();
                self.ai.voice.silence = 0;
                self.ai.microphone.reset().map_err(super::audio_error)?;
                self.publish_microphone(now)
            }
            "start-capture" => {
                self.require_left_mic()?;
                if self.ai.voice.capture.is_some() {
                    return Err(invalid("capture already in progress"));
                }
                let duration = num(p, "durationMs", 2_000)?;
                if !(1..=VAD_TIMEOUT_MS).contains(&duration) {
                    return Err(invalid("invalid durationMs"));
                }
                let ready = self.ai.voice.sends_audio(now);
                let owns_mic = !ready
                    && self
                        .ai
                        .voice
                        .pending
                        .as_ref()
                        .is_none_or(|pending| pending.stage == Stage::Disable)
                    && !self.ai.voice.native_wake;
                if owns_mic {
                    self.start_audio(now)?;
                }
                self.ai.voice.ready_pcm = None;
                self.ai.voice.capture = Some(Capture {
                    kind: CaptureKind::Timed { duration, owns_mic },
                    deadline: (ready || self.ai.voice.native_wake)
                        .then(|| now.saturating_add(duration)),
                    pcm: VecDeque::new(),
                });
                Ok(())
            }
            "cancel-capture" => self.finish_capture(Some("capture_cancelled"), now),
            "capture-recent" => {
                self.require_left_mic()?;
                if !self.ai.voice.native_wake || !self.ai.is_active() {
                    return Err(invalid("a firmware wake is required for recent capture"));
                }
                if self.ai.voice.ready_pcm.is_some() || self.ai.local_reply_pending() {
                    return Err(invalid("a voice response is already in progress"));
                }
                let recent = &mut self.ai.voice.recent;
                if !has_energy(recent.make_contiguous(), 160) {
                    let error = if recent.is_empty() {
                        "no_recent_audio"
                    } else {
                        "recent_audio_too_quiet"
                    };
                    self.ai.error = Some(error.into());
                    return Err(invalid(error));
                }
                self.ai.voice.capture = None;
                self.ai.voice.ready_pcm = Some(ReadyPcm {
                    source: Source::Recent,
                    pcm: std::mem::take(recent),
                });
                self.ai.voice.speech.clear();
                self.ai.voice.silence = 0;
                self.ai.error = None;
                Ok(())
            }
            "set-auto-capture" => {
                self.ai.voice.auto_capture = crate::required_bool(p, "enable")?;
                self.ai.voice.speech.clear();
                self.ai.voice.silence = 0;
                Ok(())
            }
            _ => unreachable!(),
        }
    }

    fn require_left_mic(&self) -> Result<()> {
        if self.links[1].snapshot.phase == LinkPhase::Ready {
            Ok(())
        } else {
            Err(SdkError::InvalidState {
                detail: "left G2 lens is required for audio".into(),
            })
        }
    }

    fn start_audio(&mut self, now: i64) -> Result<()> {
        self.require_left_mic()?;
        if self.ai.voice.sends_audio(now) || self.ai.voice.native_wake {
            self.capture_open_microphone(now);
            return Ok(());
        }
        if self
            .ai
            .voice
            .pending
            .as_ref()
            .is_some_and(|pending| pending.stage != Stage::Disable)
        {
            return Ok(());
        }
        if self.right_lens_busy() {
            // An app that is just opening takes the lens first, so the microphone waits its turn.
            self.ai.voice.audio_due = Some(now.saturating_add(RETRY_MS));
            self.ai.voice.stopped = false;
            self.ai.error = None;
            return Ok(());
        }
        let stage = if self.hub.page_open {
            Stage::Enable { retry: true }
        } else {
            Stage::Page { retry: true }
        };
        self.send_voice_stage(stage, now)?;
        self.ai.voice.stopped = false;
        self.ai.error = None;
        Ok(())
    }

    fn right_lens_busy(&self) -> bool {
        self.links[0].pending.is_some() || self.hub.active
    }

    fn send_voice_stage(&mut self, stage: Stage, now: i64) -> Result<()> {
        if stage != Stage::Disable && self.right_lens_busy() {
            return Err(SdkError::InvalidState {
                detail: "EvenHub is busy".into(),
            });
        }
        let magic = self.next_magic().inspect_err(|error| {
            self.ai.error = Some(error.to_string());
        })?;
        let payload = match stage {
            Stage::Page { .. } => package(0, magic, 3, &hub_page("Even AI", "")),
            Stage::Enable { .. } => wire::evenhub_audio_ctr(true, magic.into()),
            Stage::Disable => wire::evenhub_audio_ctr(false, magic.into()),
        };
        self.write_g2(DeviceRole::G2Right, 0xe0, payload, true)?;
        self.ai.voice.pending = Some(Waiter {
            stage,
            magic,
            deadline: now.saturating_add(ACK_TIMEOUT_MS),
        });
        Ok(())
    }

    /// Close the microphone. `always` also closes one that the phone did not open,
    /// because the firmware opens it on its own when it hears the wake word.
    pub(in crate::even_ai) fn stop_audio(&mut self, always: bool, now: i64) -> Result<()> {
        if self
            .ai
            .voice
            .pending
            .as_ref()
            .is_some_and(|waiter| waiter.stage == Stage::Disable)
        {
            return Ok(());
        }
        let should_disable =
            self.links[0].snapshot.phase == LinkPhase::Ready
                && (always
                    || !self.ai.voice.native_wake
                        && (self.ai.voice.armed
                            || self.ai.voice.streaming
                            || self.ai.voice.pending.as_ref().is_some_and(|waiter| {
                                matches!(waiter.stage, Stage::Enable { .. })
                            })));
        self.ai.voice.native_wake = false;
        self.ai.voice.audio_due = None;
        self.ai.voice.pending = None;
        self.ai.voice.armed = false;
        self.ai.voice.streaming = false;
        self.ai.voice.stopped = true;
        self.ai.voice.capture = None;
        self.ai.voice.recent.clear();
        self.ai.voice.speech.clear();
        self.ai.voice.silence = 0;
        self.ai
            .microphone
            .end_session()
            .map_err(super::audio_error)?;
        if should_disable {
            self.send_voice_stage(Stage::Disable, now)?;
        }
        Ok(())
    }

    /// The glasses closed a session of an earlier app run, and its microphone with it.
    /// A capture that relied on that microphone opens one of its own and starts over.
    pub(in crate::even_ai) fn voice_closed_by_glasses(&mut self, now: i64) -> Result<()> {
        let voice = &mut self.ai.voice;
        if voice.armed {
            return Ok(());
        }
        voice.streaming = false;
        voice.closed = true;
        let Some(capture) = voice.capture.as_mut() else {
            return Ok(());
        };
        let CaptureKind::Timed { owns_mic, .. } = &mut capture.kind else {
            return Ok(());
        };
        if *owns_mic {
            return Ok(());
        }
        *owns_mic = true;
        capture.deadline = None;
        capture.pcm.clear();
        self.start_audio(now)
    }

    /// A page that the glasses closed took its microphone along, so nothing answers the close that follows.
    fn voice_unanswered(&mut self) {
        let closing = |waiter: &mut Waiter| waiter.stage == Stage::Disable;
        if self.ai.voice.pending.take_if(closing).is_none() {
            self.voice_failed("evenhub_audio_timeout");
        }
    }

    fn voice_failed(&mut self, error: &str) {
        self.ai.voice.pending = None;
        self.ai.voice.capture = None;
        self.ai.voice.armed = false;
        self.ai.voice.streaming = false;
        self.ai.voice.stopped = true;
        self.ai.error = Some(error.to_owned());
    }

    pub(crate) fn ai_hub_receive(&mut self, payload: &[u8], now: i64) -> Result<()> {
        self.ai.last_clock = Some(self.ai_clock().max(now));
        let Some(waiter) = self.ai.voice.pending.as_ref() else {
            return Ok(());
        };
        let fields = parse_fields(payload)?;
        let (command, field, expected) = waiter.stage.response();
        if get_varint(&fields, 2) != Some(waiter.magic.into())
            || get_varint(&fields, 1) != Some(command)
        {
            return Ok(());
        }
        let Some(body) = get_bytes(&fields, field) else {
            return Ok(());
        };
        let code = get_varint(&parse_fields(body)?, 1).unwrap_or(0);
        if now >= waiter.deadline {
            self.voice_unanswered();
            return Ok(());
        }
        let stage = waiter.stage;
        self.ai.voice.pending = None;
        if code != expected {
            if matches!(stage, Stage::Enable { retry: true }) {
                self.hub.page_open = false;
                if let Err(error) = self.send_voice_stage(Stage::Page { retry: false }, now) {
                    self.voice_failed("evenhub_audio_rejected");
                    return Err(error);
                }
            } else {
                self.voice_failed("evenhub_audio_rejected");
            }
            return Ok(());
        }
        match stage {
            Stage::Page { retry } => {
                self.hub.page_open = true;
                self.hub.heartbeat_due = now.saturating_add(crate::hub::HEARTBEAT_MS);
                if let Err(error) = self.send_voice_stage(Stage::Enable { retry }, now) {
                    self.voice_failed("evenhub_audio_start_failed");
                    return Err(error);
                }
            }
            Stage::Enable { .. } => {
                self.ai.voice.armed = true;
                self.ai.voice.closed = false;
                self.start_timed_capture(now);
            }
            Stage::Disable => {}
        }
        Ok(())
    }

    /// Starts a waiting capture on a microphone that something else opened and that it must not close.
    fn capture_open_microphone(&mut self, now: i64) {
        if let Some(capture) = self.ai.voice.capture.as_mut()
            && capture.deadline.is_none()
            && let CaptureKind::Timed { owns_mic, .. } = &mut capture.kind
        {
            *owns_mic = false;
        }
        self.start_timed_capture(now);
    }

    fn start_timed_capture(&mut self, now: i64) {
        if let Some(capture) = self.ai.voice.capture.as_mut()
            && capture.deadline.is_none()
            && let CaptureKind::Timed { duration, .. } = capture.kind
        {
            capture.deadline = Some(now.saturating_add(duration));
        }
    }

    pub(in crate::even_ai) fn reject_audio(&mut self, payload: &[u8], code: u64) -> Result<bool> {
        let Some(waiter) = self.ai.voice.pending.as_ref() else {
            return Ok(false);
        };
        let Ok(fields) = parse_fields(payload) else {
            return Ok(false);
        };
        let (command, field, _) = waiter.stage.response();
        if get_varint(&fields, 2) != Some(waiter.magic.into())
            || get_varint(&fields, 1) != Some(command)
            || get_bytes(&fields, field).is_none()
        {
            return Ok(false);
        }
        self.voice_failed(&format!("g2_result_code: {code}"));
        Ok(true)
    }

    pub(crate) fn ai_left_disconnected(&mut self) {
        self.ai.voice = Voice {
            stopped: self.ai.voice.stopped,
            auto_capture: self.ai.voice.auto_capture,
            native_wake: self.ai.voice.native_wake,
            ..Voice::default()
        };
        let _ = self.ai.microphone.end_session();
        let _ = self.publish_microphone(self.ai_clock());
    }

    pub(crate) fn ai_microphone(&mut self, raw: &[u8], now: i64) -> Result<()> {
        self.ai.last_clock = Some(self.ai_clock().max(now));
        self.voice_tick(now)?;
        let Some(packet) = self
            .ai
            .microphone
            .process_packet(raw, now)
            .map_err(super::audio_error)?
        else {
            return Ok(());
        };
        self.ai.voice.unpublished = true;
        if !self.ai.voice.stopped {
            self.ai.voice.streaming = !self.ai.voice.closed;
            self.ai.voice.last_packet = now;
            if let Some(decoded) = packet.decoded {
                self.capture_pcm(&decoded.pcm);
            }
        }
        if self
            .ai
            .voice
            .published_at
            .is_none_or(|at| now.saturating_sub(at) >= PUBLISH_MS)
        {
            self.publish_microphone(now)?;
        }
        Ok(())
    }

    fn capture_pcm(&mut self, pcm: &[u8]) {
        let native = self.ai.voice.native_wake && self.ai.is_active();
        if native {
            append_bounded(&mut self.ai.voice.recent, pcm);
        }
        if let Some(capture) = self.ai.voice.capture.as_mut() {
            if capture.deadline.is_some() {
                append_bounded(&mut capture.pcm, pcm);
            }
            return;
        }
        if !native {
            return;
        }
        if !self.ai.voice.auto_capture
            || self.ai.voice.ready_pcm.is_some()
            || self.ai.local_reply_pending()
        {
            return;
        }
        if has_energy(pcm, 8) {
            self.ai.voice.silence = 0;
        } else if self.ai.voice.speech.is_empty() {
            return;
        } else {
            self.ai.voice.silence += pcm.len();
        }
        append_bounded(&mut self.ai.voice.speech, pcm);
        if self.ai.voice.silence >= SILENCE_BYTES {
            self.ai.voice.ready_pcm = Some(ReadyPcm {
                source: Source::Voice,
                pcm: std::mem::take(&mut self.ai.voice.speech),
            });
            self.ai.voice.recent.clear();
            self.ai.voice.silence = 0;
        }
    }

    pub(in crate::even_ai) fn voice_vad(&mut self, status: u64, now: i64) -> Result<()> {
        let explicit = self
            .ai
            .voice
            .capture
            .as_ref()
            .is_some_and(|capture| matches!(capture.kind, CaptureKind::Timed { .. }));
        if explicit
            || self.ai.voice.stopped
            || !self.ai.voice.auto_capture
            || self.ai.voice.ready_pcm.is_some()
            || self.ai.local_reply_pending()
        {
            return Ok(());
        }
        match status {
            1 => {
                self.ai.voice.speech.clear();
                self.ai.voice.silence = 0;
                self.ai.voice.capture = Some(Capture {
                    kind: CaptureKind::Vad,
                    deadline: Some(now.saturating_add(VAD_TIMEOUT_MS)),
                    pcm: VecDeque::new(),
                });
            }
            2 => {
                if self.ai.voice.capture.is_some() && self.ai.voice.native_wake {
                    self.ai.voice.recent.clear();
                }
                self.finish_capture(None, now)?;
                self.ai.voice.speech.clear();
                self.ai.voice.silence = 0;
            }
            3 => self.finish_capture(Some("vad_timeout"), now)?,
            _ => {}
        }
        Ok(())
    }

    fn finish_capture(&mut self, error: Option<&str>, now: i64) -> Result<()> {
        let Some(capture) = self.ai.voice.capture.take() else {
            return Ok(());
        };
        let owns_mic = matches!(capture.kind, CaptureKind::Timed { owns_mic: true, .. });
        if let Some(error) = error.or(capture.pcm.is_empty().then_some("no_fresh_audio")) {
            self.ai.error = Some(error.to_owned());
        } else {
            self.ai.voice.ready_pcm = Some(ReadyPcm {
                source: match capture.kind {
                    CaptureKind::Vad => Source::Voice,
                    CaptureKind::Timed { .. } => Source::Timed,
                },
                pcm: capture.pcm,
            });
        }
        if owns_mic {
            self.stop_audio(false, now)?;
        }
        Ok(())
    }
}
