//! Requests that wait for the ring. The ring answers one request at a time, so
//! a second one runs after the first instead of being refused.
use crate::gomore_setup::GoMoreKeySource;
use crate::{DeviceRole, LinkPhase, Result, SdkError, State};
use serde_json::Value;
use std::collections::VecDeque;

/// Counts the running request and the waiting ones.
const LIMIT: usize = 3;
const NOT_READY: &str = "Ring R1 is not paired and ready";

pub(crate) enum Request {
    Action {
        id: String,
        value: Value,
    },
    Key {
        key: String,
        source: GoMoreKeySource,
        ticket: u64,
    },
}

struct Waiting {
    /// The action progress that this request reports to. A key has its own.
    progress: Option<u64>,
    request: Request,
}

#[derive(Default)]
pub(crate) struct Requests {
    waiting: VecDeque<Waiting>,
}

impl std::fmt::Debug for Requests {
    // A request can carry a key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Requests")
            .field("waiting", &self.waiting.len())
            .finish()
    }
}

impl Requests {
    pub(crate) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }
}

/// The name in a refusal, for each action that may wait.
fn title(id: &str) -> Option<&'static str> {
    Some(match id {
        "action.console.ring-time-sync" => "R1 time sync",
        "action.console.ring-read-config" => "R1 read settings",
        "action.console.ring-start-hrv" => "R1 start HRV",
        "action.console.ring-read-firmware-version" => "R1 firmware version",
        "action.console.ring-bind-to-glasses" | "action.tools.ring-bind-to-glasses" => {
            "Bind ring to G2"
        }
        "action.glassapps.ring-request-go-more-status" => "R1 key status",
        "action.glassapps.ring-set-go-more-pkey"
        | "action.glassapps.ring-activate-go-more-local"
        | "action.glassapps.ring-send-offline-algo-key" => "R1 health key",
        "action.glassapps.r1-health-request-daily" => "R1 daily health",
        "action.glassapps.r1-health-request-history" => "R1 health history",
        "action.glassapps.r1-health-heart-rate-test" => "R1 heart rate test",
        "action.glassapps.r1-health-heart-rate-stop" => "R1 heart rate stop",
        "action.glassapps.r1-health-hrv-test" => "R1 HRV test",
        "action.glassapps.r1-health-spo2-test" => "R1 SpO2 test",
        "action.glassapps.r1-health-vivo-test" => "R1 vivo test",
        "action.glassapps.r1-health-force-awake-sleep" => "R1 sleep wake",
        "action.glassapps.r1-health-sport-start" => "R1 sport start",
        "action.glassapps.r1-health-sport-stop" => "R1 sport stop",
        _ => return None,
    })
}

impl State {
    /// The link is up, and only a request of its own keeps it busy.
    pub(crate) fn ring_usable(&self) -> bool {
        let link = &self.links[2].snapshot;
        link.phase == LinkPhase::Ready || link.phase == LinkPhase::SyncingTime && link.time_synced
    }

    fn ring_running(&self) -> bool {
        self.links[2].snapshot.phase == LinkPhase::SyncingTime
            || self.links[2].pending.is_some()
            || self.ring_flow.is_some()
            || self.gomore_setup_running()
    }

    /// A request of the application has to wait, or runs behind one that does.
    pub(crate) fn ring_requests_wait(&self) -> bool {
        self.ring_usable() && (self.ring_running() || !self.ring_requests.is_empty())
    }

    /// Runs an action now, or after the ring requests before it.
    pub(crate) fn run_or_wait(&mut self, id: String, value: Value) -> Result<()> {
        let Some(title) = title(&id) else {
            return self.run_action(&id, &value);
        };
        if !self.ring_requests_wait() {
            return self.run_action(&id, &value);
        }
        self.check_ring_input(&id, &value)?;
        self.wait_for_ring(title, Request::Action { id, value })
    }

    /// What cannot succeed later is refused before it waits.
    fn check_ring_input(&self, id: &str, value: &Value) -> Result<()> {
        if id.ends_with("-pkey") || id.ends_with("-go-more-local") || id.ends_with("-algo-key") {
            super::action_key(value)?;
        } else if id.contains("r1-health-request-") {
            super::firmware_version(value)?;
        } else if id == "action.console.ring-time-sync" {
            self.check_ring_clock()?;
        }
        Ok(())
    }

    pub(crate) fn wait_for_ring(&mut self, title: &str, request: Request) -> Result<()> {
        if self.ring_requests.waiting.len() + usize::from(self.ring_running()) >= LIMIT {
            let detail = format!(
                "operation_busy: {title} rejected: operation queue is full ({LIMIT} pending)"
            );
            self.log_session_summary("OPERATION_BUSY", DeviceRole::R1, 0, 0, detail.clone());
            self.links[2].snapshot.error = Some(detail.clone());
            self.error = Some(detail.clone());
            return Err(SdkError::InvalidState { detail });
        }
        let progress =
            matches!(request, Request::Action { .. }).then(|| self.action.next_attempt());
        self.ring_requests
            .waiting
            .push_back(Waiting { progress, request });
        Ok(())
    }

    pub(crate) fn ring_requests_deadline(&self, now: i64) -> Option<i64> {
        (!self.ring_requests.is_empty() && self.ring_usable() && !self.ring_running())
            .then_some(now)
    }

    /// Starts the next request once the ring is free.
    pub(crate) fn ring_requests_tick(&mut self) {
        while self.ring_usable() && !self.ring_running() {
            let Some(Waiting { progress, request }) = self.ring_requests.waiting.pop_front() else {
                return;
            };
            let shown = progress == Some(self.action.view.attempt);
            // An error of the request before it would read as this one's.
            self.clear_link_error(DeviceRole::R1);
            let attempt = self.ring_state.action.attempt_id;
            let result = match request {
                Request::Action { id, value } => self.run_action(&id, &value),
                Request::Key {
                    key,
                    source,
                    ticket,
                } => self.gomore_send_waiting(key, source, ticket),
            };
            if let Err(error) = result {
                let detail = error.to_string();
                self.links[2].snapshot.error = Some(detail.clone());
                self.error = Some(detail.clone());
                if shown {
                    self.action.fail(detail);
                }
            } else if shown && self.ring_state.action.attempt_id != attempt {
                self.action.follow_ring();
            }
        }
    }

    /// The ring link ended, so nothing that waited for it can run.
    pub(crate) fn drop_ring_requests(&mut self) {
        for waiting in std::mem::take(&mut self.ring_requests.waiting) {
            if matches!(waiting.request, Request::Key { .. }) {
                self.gomore_fail(NOT_READY.into());
            }
            if waiting.progress == Some(self.action.view.attempt) {
                self.action.fail(NOT_READY.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{ActionPhase, CompanionSession, DeviceRole, LinkPhase, R1_NOTIFY};
    use even_protocol::r1::frame::{R1Frame, decode_frame_struct, encode_v2};

    const HEART_RATE: &str = "action.glassapps.r1-health-heart-rate-test";
    const HRV: &str = "action.glassapps.r1-health-hrv-test";
    const OXYGEN: &str = "action.glassapps.r1-health-spo2-test";
    const STOP: &str = "action.glassapps.r1-health-heart-rate-stop";

    fn ready() -> CompanionSession {
        let session = CompanionSession::new();
        session.set_clock(1_765_000_000, 0).unwrap();
        {
            let mut s = session.inner.lock().unwrap();
            s.links[2].snapshot.phase = LinkPhase::Ready;
            s.links[2].snapshot.time_synced = true;
            s.links[2].snapshot.generation = 5;
            s.links[2].transport_open = true;
            s.ring_state.firmware = Some((5, "9.0.0.0001".into()));
        }
        session.tick(0).unwrap();
        session
    }
    fn act(s: &CompanionSession, id: &str) {
        s.perform_action(id.into(), "{}".into()).unwrap();
    }
    fn sent(s: &CompanionSession) -> R1Frame {
        let effects = s.drain_effects();
        assert_eq!(effects.len(), 1, "{effects:?}");
        decode_frame_struct(&effects[0].data, None, true, true).unwrap()
    }
    fn answer(s: &CompanionSession, frame: &R1Frame, status: u8) {
        let bytes = encode_v2(
            frame.module,
            frame.cmd,
            frame.sub,
            &[],
            frame.serial,
            status,
            "firmware",
        )
        .unwrap();
        s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), bytes, 1)
            .unwrap();
    }
    fn command(frame: &R1Frame) -> (u8, u8, u8) {
        (frame.module, frame.cmd, frame.sub)
    }

    #[test]
    fn requests_run_one_after_another_and_the_fourth_is_refused() {
        let s = ready();
        for id in [HEART_RATE, HRV, OXYGEN] {
            act(&s, id);
        }
        let first = sent(&s);
        assert_eq!(command(&first), (2, 1, 4));
        let refused = s.perform_action(STOP.into(), "{}".into()).unwrap_err();
        let text =
            "operation_busy: R1 heart rate stop rejected: operation queue is full (3 pending)";
        assert_eq!(refused.to_string(), text);
        assert_eq!(s.snapshot().action.error.as_deref(), Some(text));
        assert_eq!(s.snapshot().links[2].error.as_deref(), Some(text));
        let log = s.session_log();
        assert_eq!(log.last().unwrap().label, "OPERATION_BUSY");
        assert_eq!(log.last().unwrap().summary, text);

        for _ in 0..2 {
            s.tick(2).unwrap();
        }
        assert!(s.drain_effects().is_empty(), "the ring has not answered");
        assert!(s.next_deadline_ms().unwrap() > 2);
        answer(&s, &first, 3);
        assert!(s.next_deadline_ms().unwrap() <= 2);
        s.tick(2).unwrap();
        let second = sent(&s);
        assert_eq!(command(&second), (2, 4, 4));
        // A refusal by the ring does not stop the requests behind it.
        answer(&s, &second, 7);
        s.tick(3).unwrap();
        let third = sent(&s);
        assert_eq!(command(&third), (2, 2, 4));
        answer(&s, &third, 3);
        s.tick(4).unwrap();
        assert!(s.drain_effects().is_empty());
        act(&s, STOP);
        assert_eq!(command(&sent(&s)), (2, 1, 5));
    }

    #[test]
    fn the_shown_action_stays_pending_until_its_own_answer() {
        for (status, phase) in [(3, ActionPhase::Confirmed), (7, ActionPhase::Failed)] {
            let s = ready();
            act(&s, HEART_RATE);
            act(&s, HRV);
            let first = sent(&s);
            // The other answer must not decide this action.
            answer(&s, &first, 10 - status);
            assert_eq!(s.snapshot().action.phase, ActionPhase::Pending);
            s.tick(1).unwrap();
            let second = sent(&s);
            assert_eq!(s.snapshot().action.phase, ActionPhase::Pending);
            answer(&s, &second, status);
            let action = s.snapshot().action;
            assert_eq!((action.action_id.as_str(), action.phase), (HRV, phase));
        }
    }

    #[test]
    fn time_sync_and_configuration_reads_take_their_turn() {
        let s = ready();
        act(&s, "action.console.ring-time-sync");
        act(&s, "action.console.ring-read-config");
        act(&s, HEART_RATE);
        let sync = sent(&s);
        assert_eq!(command(&sync), (1, 0, 5));
        answer(&s, &sync, 3);
        s.tick(1).unwrap();
        let effect = s.drain_effects().pop().unwrap();
        s.report_effect_result(effect.effect_id, 5, None).unwrap();
        for now in [2, 92] {
            s.tick(now).unwrap();
        }
        let commands: Vec<_> = s
            .drain_effects()
            .iter()
            .map(|e| command(&decode_frame_struct(&e.data, None, true, true).unwrap()))
            .collect();
        assert_eq!(commands, [(1, 0, 15), (2, 1, 4)]);
    }

    #[test]
    fn a_lost_ring_fails_what_waited_and_nothing_runs_on_the_next_link() {
        let s = ready();
        act(&s, HEART_RATE);
        act(&s, HRV);
        s.drain_effects();
        s.report_disconnected(DeviceRole::R1, 5, None).unwrap();
        let action = s.snapshot().action;
        assert_eq!(action.phase, ActionPhase::Failed);
        assert_eq!(
            action.error.as_deref(),
            Some("Ring R1 is not paired and ready")
        );
        s.inner.lock().unwrap().links[2].snapshot.phase = LinkPhase::Ready;
        s.tick(5).unwrap();
        assert!(s.drain_effects().is_empty());
    }

    #[test]
    fn input_that_cannot_succeed_is_refused_before_it_waits() {
        let s = ready();
        act(&s, HEART_RATE);
        for id in [
            "action.glassapps.ring-set-go-more-pkey",
            "action.glassapps.r1-health-request-daily",
            "action.glassapps.r1-health-request-history",
        ] {
            assert!(s.perform_action(id.into(), "{}".into()).is_err(), "{id}");
        }
        act(&s, HRV);
        act(&s, OXYGEN);
    }
}
