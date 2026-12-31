//! The next moment a tick has work. Each owner answers for its own timers, next
//! to the code that expires them.
use crate::{Link, LinkPhase, Pending, State, firmware::dedicated::Setup};

/// When a wait that began at `started` ends. One that has not begun starts
/// with the next tick, so it is due at once.
pub(crate) fn after(started: Option<i64>, delay: i64, now: i64) -> i64 {
    started.map_or(now, |started| started.saturating_add(delay))
}

impl Link {
    pub(crate) fn pending_timeout_ms(&self) -> i64 {
        match self.pending {
            Some(Pending::App { service: 19, .. }) => 6_000,
            _ => 10_000,
        }
    }

    fn deadline(&self, now: i64) -> Option<i64> {
        let retry = self
            .recovery
            .as_ref()
            .and_then(|recovery| recovery.wait.as_ref())
            .map(|wait| after(wait.since, wait.delay, now));
        let reply = self
            .pending
            .as_ref()
            .map(|_| after(self.pending_since_ms, self.pending_timeout_ms(), now));
        retry.into_iter().chain(reply).min()
    }
}

impl State {
    pub(crate) fn next_deadline(&self) -> Option<i64> {
        let now = self.now_clock.unwrap_or(0);
        let right_ready = self.links[0].snapshot.phase == LinkPhase::Ready;
        let mut deadlines = vec![
            self.offline_pairing_deadline(now),
            self.ring_deadline(now),
            self.gomore_setup_deadline(now),
            self.ring_requests_deadline(now),
            self.heartbeat_deadline(now),
            self.notification_deadline(now),
            self.dashboard_deadline(),
            self.ota_deadline(now),
            self.efs_deadline(now),
        ];
        deadlines.extend(self.links.iter().map(|link| link.deadline(now)));
        if right_ready {
            deadlines.extend([
                self.ai_deadline(now),
                self.hub_deadline(now),
                self.navigation_deadline(),
            ]);
            if self.ota.is_none() {
                deadlines.push(self.apps_deadline(now));
            }
        }
        deadlines.into_iter().flatten().min()
    }

    fn heartbeat_deadline(&self, now: i64) -> Option<i64> {
        if self.ota.is_some() {
            return None;
        }
        let ready = |index: usize| self.links[index].snapshot.phase == LinkPhase::Ready;
        let right = ready(0).then(|| after(self.g2_heartbeat_ms, crate::G2_HEARTBEAT_MS, now));
        let left = &self.links[1].snapshot;
        let left = (ready(1) && left.device_id == crate::BRIDGE_LEFT_LENS).then(|| {
            let last = self
                .bridge_left_heartbeat
                .and_then(|(generation, last)| (generation == left.generation).then_some(last));
            after(last, crate::BRIDGE_LEFT_HEARTBEAT_MS, now)
        });
        right.into_iter().chain(left).min()
    }

    fn ota_deadline(&self, now: i64) -> Option<i64> {
        let ota = self.ota.as_ref()?;
        let millis = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        let settle = ota.dedicated.as_ref().and_then(|link| match link.setup {
            Setup::Settling(due) => Some(due),
            _ => None,
        });
        let transfer = ota
            .write_deadline
            .or_else(|| ota.writes.is_empty().then(|| ota.transfer.due()).flatten());
        let heartbeat = ota
            .subscribed
            .then(|| after(ota.last_heartbeat, crate::G2_HEARTBEAT_MS, now));
        settle
            .into_iter()
            .chain(transfer)
            .map(millis)
            .chain(heartbeat)
            .min()
    }

    fn efs_deadline(&self, now: i64) -> Option<i64> {
        let upload = self.efs.as_ref()?;
        Some(if upload.in_flight() {
            after(self.efs_since, crate::EFS_REPLY_MS, now)
        } else {
            upload.resume_at().unwrap_or(now)
        })
    }
}
