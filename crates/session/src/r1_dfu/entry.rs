//! R1 bootloader discovery and entry orchestration, independent of OS transport.
use super::dfu;
use crate::{Result, SdkError};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuEntryEffectKind {
    DisconnectSession,
    ConnectButtonless,
    SubscribeButtonless,
    EnterButtonless,
    AwaitDisconnect,
    DisconnectButtonless,
    ConnectBootloader,
    SubscribeBootloader,
    VerifyMtu,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuEntryOutcome {
    Succeeded,
    CharacteristicMissing,
    Failed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuEntryPhase {
    Running,
    Ready,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuEntryEventKind {
    Buttonless,
    BootloaderMode,
    NoDisconnect,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuEntryEvent {
    pub kind: R1DfuEntryEventKind,
    pub label: String,
    pub summary: String,
    pub at_ms: u64,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuEntryEffect {
    pub kind: R1DfuEntryEffectKind,
    pub ticket: u64,
    pub generation: u64,
    pub peer: String,
    pub characteristic: Option<String>,
    pub data: Vec<u8>,
    pub with_response: bool,
    pub ready_at_ms: u64,
    pub deadline_ms: u64,
    pub minimum_mtu: u16,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuEntryProgress {
    pub phase: R1DfuEntryPhase,
    pub peer: String,
    pub generation: u64,
    pub error: Option<String>,
    /// The step that failed; `DisconnectSession` means the session kept its link.
    pub failed_step: Option<R1DfuEntryEffectKind>,
    pub used_buttonless: bool,
}
struct State {
    phase: R1DfuEntryPhase,
    peer: String,
    generation: u64,
    ticket: u64,
    effect: Option<R1DfuEntryEffect>,
    error: Option<String>,
    failed_step: Option<R1DfuEntryEffectKind>,
    used_buttonless: bool,
    disconnect_timeout_ms: u64,
    buttonless_delay_ms: u64,
    probe_delay_ms: u64,
    events: Vec<R1DfuEntryEvent>,
}
impl State {
    fn emit(&mut self, kind: R1DfuEntryEventKind, label: &str, summary: &str, now: u64) {
        self.events.push(R1DfuEntryEvent {
            kind,
            label: label.into(),
            summary: summary.into(),
            at_ms: now,
        });
    }
    fn set(&mut self, kind: R1DfuEntryEffectKind, now: u64) {
        if matches!(
            kind,
            R1DfuEntryEffectKind::ConnectButtonless | R1DfuEntryEffectKind::ConnectBootloader
        ) {
            self.generation = self.generation.saturating_add(1)
        }
        self.ticket = self.ticket.saturating_add(1);
        let characteristic = match kind {
            R1DfuEntryEffectKind::ConnectButtonless
            | R1DfuEntryEffectKind::SubscribeButtonless
            | R1DfuEntryEffectKind::EnterButtonless => Some(dfu::DFU_BUTTONLESS_UUID.to_string()),
            R1DfuEntryEffectKind::ConnectBootloader | R1DfuEntryEffectKind::SubscribeBootloader => {
                Some(dfu::DFU_CONTROL_UUID.to_string())
            }
            _ => None,
        };
        let ready_at_ms = if kind == R1DfuEntryEffectKind::ConnectBootloader {
            now.saturating_add(if self.used_buttonless {
                self.buttonless_delay_ms
            } else {
                self.probe_delay_ms
            })
        } else {
            now
        };
        let timeout = if kind == R1DfuEntryEffectKind::AwaitDisconnect {
            self.disconnect_timeout_ms
        } else {
            30_000
        };
        self.effect = Some(R1DfuEntryEffect {
            kind,
            ticket: self.ticket,
            generation: self.generation,
            peer: self.peer.clone(),
            characteristic,
            data: if kind == R1DfuEntryEffectKind::EnterButtonless {
                vec![1]
            } else {
                vec![]
            },
            with_response: kind == R1DfuEntryEffectKind::EnterButtonless,
            ready_at_ms,
            deadline_ms: ready_at_ms.saturating_add(timeout),
            minimum_mtu: if kind == R1DfuEntryEffectKind::VerifyMtu {
                23
            } else {
                0
            },
        });
    }
    fn fail(&mut self, error: String) {
        self.phase = R1DfuEntryPhase::Failed;
        self.error = Some(error);
        self.failed_step = self.effect.take().map(|effect| effect.kind);
    }
    fn expire(&mut self, now: u64) {
        if self.phase == R1DfuEntryPhase::Running
            && self.effect.as_ref().is_some_and(|e| now >= e.deadline_ms)
        {
            if self
                .effect
                .as_ref()
                .is_some_and(|e| e.kind == R1DfuEntryEffectKind::AwaitDisconnect)
            {
                self.emit(
                    R1DfuEntryEventKind::NoDisconnect,
                    "R1_DFU_BUTTONLESS_NO_DISCONNECT",
                    "No disconnect after buttonless; reconnecting DFU anyway",
                    now,
                );
                self.set(R1DfuEntryEffectKind::DisconnectButtonless, now);
            } else {
                self.fail("R1 firmware entry timed out".into());
            }
        }
    }
}
/// The caller executes each effect once and reports its ticket and generation.
/// A connect effect probes the indicated characteristic; only an explicit missing
/// result on the buttonless probe permits fallback. A rediscovered peer ID may be
/// supplied on a successful connect. All times use one caller-owned monotonic clock.
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct R1DfuEntry(Mutex<State>);
impl R1DfuEntry {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        self.0.lock().map_err(|_| SdkError::InvalidState {
            detail: "R1 firmware entry unavailable".into(),
        })
    }
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
impl R1DfuEntry {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(peer: String, now_ms: u64) -> Result<Self> {
        Self::with_timing(peer, now_ms, 15_000, 1_200, 300)
    }
    /// Timings are configurable for deterministic bridge tests.
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn with_timing(
        peer: String,
        now_ms: u64,
        disconnect_timeout_ms: u64,
        buttonless_delay_ms: u64,
        probe_delay_ms: u64,
    ) -> Result<Self> {
        if peer.is_empty() {
            return Err(SdkError::InvalidInput {
                detail: "R1 peer identifier is empty".into(),
            });
        }
        let mut state = State {
            phase: R1DfuEntryPhase::Running,
            peer,
            generation: 0,
            ticket: 0,
            effect: None,
            error: None,
            failed_step: None,
            used_buttonless: false,
            disconnect_timeout_ms,
            buttonless_delay_ms,
            probe_delay_ms,
            events: Vec::new(),
        };
        state.set(R1DfuEntryEffectKind::DisconnectSession, now_ms);
        Ok(Self(Mutex::new(state)))
    }
    pub fn effect(&self, now_ms: u64) -> Result<Option<R1DfuEntryEffect>> {
        let mut s = self.state()?;
        s.expire(now_ms);
        Ok(s.effect.clone())
    }
    /// Returns false for expired, cancelled, or stale callbacks.
    pub fn complete(
        &self,
        ticket: u64,
        generation: u64,
        outcome: R1DfuEntryOutcome,
        resolved_peer: Option<String>,
        error: Option<String>,
        now_ms: u64,
    ) -> Result<bool> {
        let mut s = self.state()?;
        s.expire(now_ms);
        let Some(effect) = s.effect.clone() else {
            return Ok(false);
        };
        if effect.ticket != ticket || effect.generation != generation || now_ms < effect.ready_at_ms
        {
            return Ok(false);
        }
        if outcome == R1DfuEntryOutcome::CharacteristicMissing
            && effect.kind == R1DfuEntryEffectKind::ConnectButtonless
        {
            s.emit(
                R1DfuEntryEventKind::BootloaderMode,
                "R1_DFU_BOOTLOADER_MODE",
                "Buttonless DFU unavailable; assuming DFU bootloader mode",
                now_ms,
            );
            s.set(R1DfuEntryEffectKind::DisconnectButtonless, now_ms);
            return Ok(true);
        }
        if outcome != R1DfuEntryOutcome::Succeeded {
            s.fail(error.unwrap_or_else(|| "R1 firmware entry operation failed".into()));
            return Ok(true);
        }
        if let Some(peer) = resolved_peer.filter(|p| !p.is_empty())
            && matches!(
                effect.kind,
                R1DfuEntryEffectKind::ConnectButtonless | R1DfuEntryEffectKind::ConnectBootloader
            )
        {
            s.peer = peer
        }
        let next = match effect.kind {
            R1DfuEntryEffectKind::DisconnectSession => R1DfuEntryEffectKind::ConnectButtonless,
            R1DfuEntryEffectKind::ConnectButtonless => {
                s.used_buttonless = true;
                R1DfuEntryEffectKind::SubscribeButtonless
            }
            R1DfuEntryEffectKind::SubscribeButtonless => {
                s.emit(
                    R1DfuEntryEventKind::Buttonless,
                    "R1_DFU_BUTTONLESS",
                    "R1 application mode detected; sending ENTER_BOOTLOADER",
                    now_ms,
                );
                R1DfuEntryEffectKind::EnterButtonless
            }
            R1DfuEntryEffectKind::EnterButtonless => R1DfuEntryEffectKind::AwaitDisconnect,
            R1DfuEntryEffectKind::AwaitDisconnect => R1DfuEntryEffectKind::DisconnectButtonless,
            R1DfuEntryEffectKind::DisconnectButtonless => R1DfuEntryEffectKind::ConnectBootloader,
            R1DfuEntryEffectKind::ConnectBootloader => R1DfuEntryEffectKind::SubscribeBootloader,
            R1DfuEntryEffectKind::SubscribeBootloader => R1DfuEntryEffectKind::VerifyMtu,
            R1DfuEntryEffectKind::VerifyMtu => {
                s.phase = R1DfuEntryPhase::Ready;
                s.effect = None;
                return Ok(true);
            }
        };
        s.set(next, now_ms);
        Ok(true)
    }
    /// An early disconnection during the buttonless write proves that entry was
    /// accepted; its later write callback is fenced by the next effect ticket.
    pub fn disconnected(&self, generation: u64, now_ms: u64) -> Result<bool> {
        let mut s = self.state()?;
        s.expire(now_ms);
        let Some(e) = s.effect.as_ref() else {
            return Ok(false);
        };
        if e.generation != generation
            || !matches!(
                e.kind,
                R1DfuEntryEffectKind::EnterButtonless | R1DfuEntryEffectKind::AwaitDisconnect
            )
        {
            return Ok(false);
        }
        s.set(R1DfuEntryEffectKind::DisconnectButtonless, now_ms);
        Ok(true)
    }
    pub fn progress(&self) -> Result<R1DfuEntryProgress> {
        let s = self.state()?;
        Ok(R1DfuEntryProgress {
            phase: s.phase,
            peer: s.peer.clone(),
            generation: s.generation,
            error: s.error.clone(),
            failed_step: s.failed_step,
            used_buttonless: s.used_buttonless,
        })
    }
    /// Returns and clears the ordered entry events.
    pub fn drain_events(&self) -> Result<Vec<R1DfuEntryEvent>> {
        Ok(std::mem::take(&mut self.state()?.events))
    }
    pub fn cancel(&self) -> Result<()> {
        let mut s = self.state()?;
        if s.phase == R1DfuEntryPhase::Running {
            s.phase = R1DfuEntryPhase::Cancelled;
            s.effect = None
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn success(x: &R1DfuEntry, now: u64) -> R1DfuEntryEffect {
        let e = x.effect(now).unwrap().unwrap();
        assert!(
            x.complete(
                e.ticket,
                e.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                now
            )
            .unwrap()
        );
        e
    }
    #[test]
    fn missing_only_falls_back_from_probe_and_updates_peer() {
        let x = R1DfuEntry::with_timing("peer".into(), 0, 300, 0, 0).unwrap();
        success(&x, 1);
        let probe = x.effect(2).unwrap().unwrap();
        assert_eq!(probe.kind, R1DfuEntryEffectKind::ConnectButtonless);
        assert!(
            x.complete(
                probe.ticket,
                probe.generation,
                R1DfuEntryOutcome::CharacteristicMissing,
                None,
                None,
                2
            )
            .unwrap()
        );
        assert_eq!(
            success(&x, 3).kind,
            R1DfuEntryEffectKind::DisconnectButtonless
        );
        let boot = x.effect(4).unwrap().unwrap();
        assert_eq!(boot.kind, R1DfuEntryEffectKind::ConnectBootloader);
        assert!(
            x.complete(
                boot.ticket,
                boot.generation,
                R1DfuEntryOutcome::Succeeded,
                Some("rediscovered".into()),
                None,
                4
            )
            .unwrap()
        );
        assert_eq!(x.effect(5).unwrap().unwrap().peer, "rediscovered");
        success(&x, 5);
        success(&x, 6);
        assert_eq!(x.progress().unwrap().phase, R1DfuEntryPhase::Ready);
        assert!(!x.progress().unwrap().used_buttonless);
        let events = x.drain_events().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].label, "R1_DFU_BOOTLOADER_MODE");
        assert!(x.drain_events().unwrap().is_empty());
    }
    #[test]
    fn early_disconnect_fences_late_write_and_wrong_generation() {
        let x = R1DfuEntry::with_timing("peer".into(), 0, 300, 0, 0).unwrap();
        success(&x, 1);
        success(&x, 2);
        success(&x, 3);
        let write = x.effect(4).unwrap().unwrap();
        assert_eq!(write.kind, R1DfuEntryEffectKind::EnterButtonless);
        assert!(!x.disconnected(write.generation + 1, 5).unwrap());
        assert!(x.disconnected(write.generation, 5).unwrap());
        assert!(
            !x.complete(
                write.ticket,
                write.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                6
            )
            .unwrap()
        );
        assert_eq!(
            x.effect(7).unwrap().unwrap().kind,
            R1DfuEntryEffectKind::DisconnectButtonless
        );
    }
    #[test]
    fn other_failures_timeout_and_cancel_never_fallback() {
        let x = R1DfuEntry::with_timing("peer".into(), 0, 300, 0, 0).unwrap();
        success(&x, 1);
        success(&x, 2);
        let e = x.effect(3).unwrap().unwrap();
        assert_eq!(e.kind, R1DfuEntryEffectKind::SubscribeButtonless);
        assert!(
            x.complete(
                e.ticket,
                e.generation,
                R1DfuEntryOutcome::CharacteristicMissing,
                None,
                None,
                3
            )
            .unwrap()
        );
        assert_eq!(x.progress().unwrap().phase, R1DfuEntryPhase::Failed);
        let x = R1DfuEntry::with_timing("peer".into(), 0, 300, 0, 0).unwrap();
        assert!(x.effect(30_000).unwrap().is_none());
        assert_eq!(x.progress().unwrap().phase, R1DfuEntryPhase::Failed);
        let x = R1DfuEntry::with_timing("peer".into(), 0, 300, 0, 0).unwrap();
        let e = x.effect(1).unwrap().unwrap();
        x.cancel().unwrap();
        assert!(
            !x.complete(
                e.ticket,
                e.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                2
            )
            .unwrap()
        );
    }
    #[test]
    fn original_settle_delays_and_disconnect_timeout() {
        let x = R1DfuEntry::new("peer".into(), 0).unwrap();
        success(&x, 1);
        success(&x, 2);
        success(&x, 3);
        success(&x, 4);
        let wait = x.effect(5).unwrap().unwrap();
        assert_eq!(wait.kind, R1DfuEntryEffectKind::AwaitDisconnect);
        assert_eq!(wait.deadline_ms, 15_004);
        let cleanup = x.effect(15_004).unwrap().unwrap();
        let events = x.drain_events().unwrap();
        assert_eq!(
            events.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            vec!["R1_DFU_BUTTONLESS", "R1_DFU_BUTTONLESS_NO_DISCONNECT"]
        );
        assert_eq!(cleanup.kind, R1DfuEntryEffectKind::DisconnectButtonless);
        success(&x, 15_005);
        let connect = x.effect(15_006).unwrap().unwrap();
        assert_eq!(connect.ready_at_ms, 16_205);
        assert!(
            !x.complete(
                connect.ticket,
                connect.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                16_204
            )
            .unwrap()
        );
        assert!(
            x.complete(
                connect.ticket,
                connect.generation,
                R1DfuEntryOutcome::Succeeded,
                None,
                None,
                16_205
            )
            .unwrap()
        );
        let x = R1DfuEntry::new("peer".into(), 0).unwrap();
        success(&x, 1);
        let probe = x.effect(2).unwrap().unwrap();
        assert!(
            x.complete(
                probe.ticket,
                probe.generation,
                R1DfuEntryOutcome::CharacteristicMissing,
                None,
                None,
                2
            )
            .unwrap()
        );
        success(&x, 3);
        assert_eq!(x.effect(4).unwrap().unwrap().ready_at_ms, 303);
    }
}
