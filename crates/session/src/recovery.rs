use crate::{Link, deadline::after};

#[derive(Debug)]
pub(super) struct Recovery {
    remaining: &'static [i64],
    wait: Option<RetryWait>,
}

#[derive(Debug)]
struct RetryWait {
    since: Option<i64>,
    delay: i64,
}

impl Recovery {
    pub(super) fn first_attempt() -> Self {
        Self {
            remaining: &[1000, 3000, 8000],
            wait: None,
        }
    }

    pub(super) fn waiting(&self) -> bool {
        self.wait.is_some()
    }

    pub(super) fn deadline(&self, now: i64) -> Option<i64> {
        self.wait
            .as_ref()
            .map(|wait| after(wait.since, wait.delay, now))
    }

    pub(super) fn take_due(&mut self, now: i64) -> bool {
        let Some(wait) = &mut self.wait else {
            return false;
        };
        let started = wait.since.get_or_insert(now);
        *started = (*started).min(now);
        if now.saturating_sub(*started) < wait.delay {
            return false;
        }
        self.wait = None;
        true
    }
}

impl Link {
    pub(super) fn schedule_retry(&mut self, now: Option<i64>) {
        let Some(recovery) = &mut self.recovery else {
            return;
        };
        if recovery.waiting() {
            return;
        }
        let Some((&delay, rest)) = recovery.remaining.split_first() else {
            self.recovery = None;
            return;
        };
        recovery.remaining = rest;
        recovery.wait = Some(RetryWait { since: now, delay });
    }
}
