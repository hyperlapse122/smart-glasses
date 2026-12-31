//! What the last action the app asked for came to, for the app to show.
//!
//! Every feature keeps its own protocol state. This is the one line that says
//! whether the device answered: it is read from that state, never set by the app.
use super::{CompanionSession, DeviceRole, LinkPhase, R1ActionPhase, Result, State};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ActionPhase {
    #[default]
    Idle,
    /// Waiting for the device to answer.
    Pending,
    /// Written to the device. The protocol has no answer for it, or none came yet.
    Sent,
    /// The device answered without an error.
    Confirmed,
    /// Changed only state that the SDK holds. Nothing went to a device.
    Local,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ActionProgress {
    /// Grows by one for each action, so two runs of one action stay apart.
    pub attempt: u64,
    pub action_id: String,
    pub phase: ActionPhase,
    pub error: Option<String>,
}

#[derive(Debug)]
struct Before {
    effect: u64,
    ring_attempt: u64,
    link_errors: [Option<String>; 2],
    session_error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Tracker {
    pub view: ActionProgress,
    ring: bool,
}

impl Tracker {
    /// The attempt that the action being run will report to.
    pub(crate) fn next_attempt(&self) -> u64 {
        self.view.attempt + 1
    }
    /// The action waited for the ring and has now started there.
    pub(crate) fn follow_ring(&mut self) {
        self.ring = true;
    }
    pub(crate) fn fail(&mut self, error: String) {
        self.view.phase = ActionPhase::Failed;
        self.view.error = Some(error);
    }
}

/// The app runs these without the user asking, so they must not replace an action's result.
fn background(id: &str) -> bool {
    id.starts_with("action.library.")
        || matches!(
            id,
            "action.ai.g2-even-ai-initialize" | "action.ai.g2-even-ai-set-auto-capture"
        )
}

impl CompanionSession {
    pub(crate) fn tracked(&self, id: &str, run: impl FnOnce() -> Result<()>) -> Result<()> {
        if background(id) {
            return run();
        }
        let before = self.inner.lock().unwrap().begin_action();
        let result = run();
        self.inner.lock().unwrap().record_action(
            id,
            before,
            result.as_ref().err().map(ToString::to_string),
        );
        result
    }
}

impl State {
    fn begin_action(&mut self) -> Before {
        self.settle_action();
        let session_error = self.error.clone();
        // An error from an earlier action on a live link would read as this one's.
        let link_errors = [DeviceRole::G2Right, DeviceRole::R1].map(|role| {
            let link = &mut self.links[Self::index(role)].snapshot;
            if link.phase != LinkPhase::Ready {
                return None;
            }
            let old = link.error.take();
            if old.is_some() && old == self.error {
                self.error = None;
            }
            old
        });
        Before {
            effect: self.next_effect_id,
            ring_attempt: self.ring_state.action.attempt_id,
            link_errors,
            session_error,
        }
    }

    fn record_action(&mut self, id: &str, before: Before, error: Option<String>) {
        if error.is_some() {
            // The rejected call changed nothing, so the earlier error still stands.
            for (role, old) in [DeviceRole::G2Right, DeviceRole::R1]
                .into_iter()
                .zip(before.link_errors)
            {
                let link = &mut self.links[Self::index(role)].snapshot;
                link.error = link.error.take().or(old);
            }
            self.error = self.error.take().or(before.session_error);
        }
        let tracker = &mut self.action;
        tracker.ring = self.ring_state.action.attempt_id != before.ring_attempt;
        tracker.view = ActionProgress {
            attempt: tracker.view.attempt + 1,
            action_id: id.into(),
            phase: ActionPhase::Failed,
            error,
        };
        if self.action.view.error.is_some() {
            return;
        }
        let wrote = self.next_effect_id != before.effect;
        self.action.view.phase = if self.action_waiting() || self.action.ring {
            ActionPhase::Pending
        } else if wrote {
            ActionPhase::Sent
        } else {
            ActionPhase::Local
        };
    }

    fn action_waiting(&self) -> bool {
        self.links[0].pending.is_some()
            || self.links[2].pending.is_some()
            || self.ring_flow.is_some()
            || !self.ring_requests.is_empty()
            || self.efs.is_some()
            || self.hub.busy()
            || self.dashboard.busy()
            || self.notification_settings_busy()
            || self.notification_waiting()
    }

    /// Moves a pending action to its result once nothing is waiting for a device.
    pub(crate) fn settle_action(&mut self) {
        if self.action.view.phase != ActionPhase::Pending || self.action_waiting() {
            return;
        }
        let ring = &self.ring_state.action;
        let error = if self.action.ring {
            match ring.phase {
                R1ActionPhase::Pending => return,
                R1ActionPhase::Submitted => {
                    self.action.view.phase = ActionPhase::Sent;
                    return;
                }
                R1ActionPhase::Failed | R1ActionPhase::Cancelled => Some(
                    ring.error
                        .clone()
                        .unwrap_or_else(|| "The ring did not carry it out".into()),
                ),
                R1ActionPhase::Idle | R1ActionPhase::Succeeded => None,
            }
        } else {
            let id = &self.action.view.action_id;
            let ring =
                id.starts_with("action.console.ring-") || id == "action.settings.ring-unpair";
            let link = &self.links[if ring { 2 } else { 0 }].snapshot;
            let restarts = matches!(
                id.as_str(),
                "action.settings.g2-quick-restart" | "action.settings.g2-restore-factory"
            );
            // Glasses that restart as asked close the link instead of answering.
            if restarts && link.phase != LinkPhase::Ready {
                self.action.view.phase = ActionPhase::Sent;
                return;
            }
            let own = if id.contains("-even-hub-") {
                self.hub.error.clone()
            } else if id.contains("dashboard-ext-") {
                self.dashboard.view.error.clone()
            } else {
                None
            };
            link.error.clone().or(own).or_else(|| {
                (link.phase != LinkPhase::Ready && !id.contains("unpair"))
                    .then(|| "The link closed before the device answered".into())
            })
        };
        self.action.view.phase = if error.is_some() {
            ActionPhase::Failed
        } else {
            ActionPhase::Confirmed
        };
        self.action.view.error = error;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{G2_NOTIFY, g2};
    use even_protocol::g2::services as wire;
    use serde_json::json;

    fn ready() -> CompanionSession {
        let app = CompanionSession::new();
        let mut s = app.inner.lock().unwrap();
        s.links[0].snapshot.phase = LinkPhase::Ready;
        s.links[0].snapshot.generation = 1;
        s.links[0].snapshot.mtu = 247;
        drop(s);
        app
    }

    fn open_translation(app: &CompanionSession) {
        app.perform_action(
            "action.glassapps.g2-translate-control".into(),
            json!({"command": 1}).to_string(),
        )
        .unwrap();
    }

    fn answer(app: &CompanionSession, magic: i64, code: i64) {
        for frame in g2::encode_frame(&wire::translate_response(magic, code), 5, 0, 247, 2, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), frame, 1)
                .unwrap();
        }
    }

    #[test]
    fn waits_for_the_device_then_reports_its_answer() {
        let app = ready();
        assert_eq!(app.snapshot().action, ActionProgress::default());
        open_translation(&app);
        let pending = app.snapshot().action;
        assert_eq!(pending.phase, ActionPhase::Pending);
        assert_eq!(pending.action_id, "action.glassapps.g2-translate-control");
        answer(&app, 1, 0);
        let done = app.snapshot().action;
        assert_eq!((done.phase, done.error), (ActionPhase::Confirmed, None));
        assert_eq!(done.attempt, pending.attempt);
    }

    #[test]
    fn a_restart_that_closes_the_link_was_carried_out() {
        let app = ready();
        app.perform_action("action.settings.g2-quick-restart".into(), "{}".into())
            .unwrap();
        app.report_disconnected(DeviceRole::G2Right, 1, Some("Device disconnected".into()))
            .unwrap();
        let action = app.snapshot().action;
        assert_eq!((action.phase, action.error), (ActionPhase::Sent, None));
    }

    #[test]
    fn the_same_rejection_twice_fails_both_times_and_a_later_success_is_clean() {
        let app = ready();
        for magic in [1, 2] {
            open_translation(&app);
            answer(&app, magic, 2);
            let action = app.snapshot().action;
            assert_eq!(action.phase, ActionPhase::Failed);
            assert!(action.error.unwrap().contains("(2)"));
        }
        open_translation(&app);
        answer(&app, 3, 0);
        let action = app.snapshot().action;
        assert_eq!((action.phase, action.error), (ActionPhase::Confirmed, None));
    }

    #[test]
    fn a_closed_link_is_not_an_answer() {
        let app = ready();
        open_translation(&app);
        app.report_disconnected(DeviceRole::G2Right, 1, None)
            .unwrap();
        assert_eq!(app.snapshot().action.phase, ActionPhase::Failed);
    }

    #[test]
    fn tells_local_edits_writes_and_refused_calls_apart() {
        let app = ready();
        app.perform_action(
            "action.glassapps.g2-dashboard-ext-set-pos".into(),
            json!({"pos": 1}).to_string(),
        )
        .unwrap();
        assert_eq!(app.snapshot().action.phase, ActionPhase::Local);
        app.perform_action("action.console.g2-send-heartbeat-now".into(), "{}".into())
            .unwrap();
        assert_eq!(app.snapshot().action.phase, ActionPhase::Sent);
        app.perform_action("action.unknown".into(), "{}".into())
            .unwrap_err();
        let refused = app.snapshot().action;
        assert_eq!(refused.phase, ActionPhase::Failed);
        assert!(refused.error.unwrap().contains("unsupported action"));
        for (id, payload) in [
            ("action.library.update-quicklist", json!({"items": []})),
            ("action.ai.g2-even-ai-initialize", json!({})),
            (
                "action.ai.g2-even-ai-set-auto-capture",
                json!({"enable": true}),
            ),
        ] {
            app.perform_action(id.into(), payload.to_string()).unwrap();
            assert_eq!(app.snapshot().action.attempt, refused.attempt, "{id}");
        }
    }
}
