#![doc = include_str!("../README.md")]

use even_sdk::{EffectKind, SdkError, TransportEffect, TransportEnvironment};
use g2_simulator::peers::{MTU, OFFSET_MINUTES, Peer, UNIX_SECONDS};
use std::{collections::VecDeque, fmt};

pub use even_protocol::gatt::PeerId;
pub use even_sdk::{CompanionSession, DeviceRole, LinkPhase};
pub use g2_simulator::{Board, peers::PeerError};

const REPLY_DELAY_MS: i64 = 1;
const PUMP_LIMIT: usize = 1024;
const MAX_ADVANCE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug)]
pub enum RigError {
    Session(SdkError),
    Peer {
        peer: PeerId,
        generation: u64,
        error: PeerError,
    },
    UnsupportedEffect(EffectKind),
    PeerMismatch {
        role: DeviceRole,
        device_id: String,
    },
    NotReady(DeviceRole),
    ClockOverflow,
    AdvanceTooLong,
    PumpLimit,
}

impl From<SdkError> for RigError {
    fn from(error: SdkError) -> Self {
        Self::Session(error)
    }
}

impl fmt::Display for RigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(error) => error.fmt(f),
            Self::Peer {
                peer,
                generation,
                error,
            } => {
                write!(f, "{} generation {generation}: {error}", peer.as_str())
            }
            Self::UnsupportedEffect(kind) => write!(f, "unsupported transport effect {kind:?}"),
            Self::PeerMismatch { role, device_id } => {
                write!(f, "{device_id} does not identify {role:?}")
            }
            Self::NotReady(role) => write!(f, "{role:?} did not reach the ready state"),
            Self::AdvanceTooLong => f.write_str("advance at most one virtual day per call"),
            Self::ClockOverflow => f.write_str("virtual clock overflow"),
            Self::PumpLimit => f.write_str("session effect pump exceeded its step limit"),
        }
    }
}

impl std::error::Error for RigError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Transfer {
    /// Virtual milliseconds since this rig was created.
    pub at_ms: i64,
    pub direction: Direction,
    pub role: DeviceRole,
    pub generation: u64,
    pub characteristic: String,
    pub data: Vec<u8>,
}

/// Owns one session and its three peers. Drive actions through the session,
/// then pump the resulting transport work with this rig.
pub struct Rig {
    session: CompanionSession,
    peers: [Peer; 3],
    now_ms: i64,
    notifications: VecDeque<Transfer>,
    traffic: Vec<Transfer>,
}

impl Default for Rig {
    fn default() -> Self {
        Self::new()
    }
}

impl Rig {
    pub fn new() -> Self {
        let session = CompanionSession::new();
        session
            .set_clock(UNIX_SECONDS.into(), OFFSET_MINUTES)
            .expect("fixture clock is valid");
        session
            .report_environment(TransportEnvironment {
                executes_firmware: Some(false),
                ..TransportEnvironment::default()
            })
            .expect("fixture session is open");
        Self {
            session,
            peers: PeerId::ALL.map(Peer::new),
            now_ms: 0,
            notifications: VecDeque::new(),
            traffic: Vec::new(),
        }
    }

    pub fn session(&self) -> &CompanionSession {
        &self.session
    }

    /// Read the virtual clock without running timers or delivering replies.
    pub fn now_ms(&self) -> i64 {
        self.now_ms
    }

    /// Scan for and connect the three fixture peers from an idle session.
    pub fn connect_all(&mut self) -> Result<(), RigError> {
        self.session.start_scan()?;
        self.dispatch()?;
        self.session.stop_scan()?;
        for device in self.session.snapshot().devices {
            self.session.connect(device.role, device.device_id)?;
        }
        self.settle()?;
        let links = self.session.snapshot().links;
        for role in PeerId::ALL.map(role) {
            if !links
                .iter()
                .any(|link| link.role == role && link.phase == LinkPhase::Ready)
            {
                return Err(RigError::NotReady(role));
            }
        }
        Ok(())
    }

    /// Complete transport effects at the current time. Protocol notifications
    /// remain queued until the clock advances.
    pub fn dispatch(&mut self) -> Result<(), RigError> {
        let mut remaining = PUMP_LIMIT;
        self.dispatch_effects(&mut remaining)
    }

    /// Run effects and deliver their notifications until the transport is idle.
    /// Use `advance` to drive timers after the notification queue is empty.
    pub fn settle(&mut self) -> Result<(), RigError> {
        let mut remaining = PUMP_LIMIT;
        self.dispatch_effects(&mut remaining)?;
        while let Some(notification) = self.notifications.front() {
            self.step(self.next_instant(notification.at_ms), &mut remaining)?;
        }
        Ok(())
    }

    /// Advance up to one virtual day, processing notifications and SDK deadlines in order.
    pub fn advance(&mut self, ms: u64) -> Result<(), RigError> {
        let ms = i64::try_from(ms).map_err(|_| RigError::ClockOverflow)?;
        let until = self.now_ms.checked_add(ms).ok_or(RigError::ClockOverflow)?;
        if ms > MAX_ADVANCE_MS {
            return Err(RigError::AdvanceTooLong);
        }
        let mut remaining = PUMP_LIMIT;
        self.dispatch_effects(&mut remaining)?;
        loop {
            let next = self.next_instant(until);
            if next > self.now_ms {
                remaining = PUMP_LIMIT;
            }
            self.step(next, &mut remaining)?;
            if self.now_ms == until {
                return Ok(());
            }
        }
    }

    /// Take the accepted writes and delivered notifications since the last call.
    pub fn take_traffic(&mut self) -> Vec<Transfer> {
        std::mem::take(&mut self.traffic)
    }

    fn next_instant(&self, until: i64) -> i64 {
        [
            self.notifications.front().map(|n| n.at_ms),
            self.session.next_deadline_ms(),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(until)
        .clamp(self.now_ms, until)
    }

    fn step(&mut self, now: i64, remaining: &mut usize) -> Result<(), RigError> {
        spend_step(remaining)?;
        self.now_ms = now;
        while self.notifications.front().is_some_and(|n| n.at_ms <= now) {
            let notification = self.notifications.pop_front().unwrap();
            self.deliver(notification)?;
        }
        self.session.tick(now)?;
        self.dispatch_effects(remaining)
    }

    fn discard_closed_link_replies(&mut self) {
        if self.notifications.is_empty() {
            return;
        }
        let links = self.session.session_report().links;
        self.notifications.retain(|reply| {
            links
                .iter()
                .any(|link| link.role == reply.role && link.generation == Some(reply.generation))
        });
    }

    fn dispatch_effects(&mut self, remaining: &mut usize) -> Result<(), RigError> {
        loop {
            self.discard_closed_link_replies();
            spend_step(remaining)?;
            let effects = self.session.drain_effects();
            if effects.is_empty() {
                return Ok(());
            }
            let mut failure = None;
            for effect in effects {
                let (kind, role, generation) = (effect.kind, effect.role, effect.generation);
                if let Err(error) = self.dispatch_effect(effect) {
                    match (kind, role) {
                        (EffectKind::Connect, Some(role)) => self.session.report_disconnected(
                            role,
                            generation,
                            Some(error.to_string()),
                        )?,
                        (EffectKind::Subscribe, Some(role)) => self.session.report_subscribed(
                            role,
                            generation,
                            Some(error.to_string()),
                        )?,
                        _ => {}
                    }
                    failure.get_or_insert(error);
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
        }
    }

    fn dispatch_effect(&mut self, effect: TransportEffect) -> Result<(), RigError> {
        match (effect.kind, effect.role) {
            (EffectKind::StartScan, None) => {
                for peer in PeerId::ALL {
                    let id = peer.as_str();
                    self.session.report_discovered(
                        role(peer),
                        id.into(),
                        peer.name().into(),
                        -55,
                    )?;
                    self.session.report_device_address(
                        role(peer),
                        id.into(),
                        peer.address().into(),
                    )?;
                }
                return Ok(());
            }
            (EffectKind::StopScan, None) => return Ok(()),
            _ => {}
        }
        let device_role = effect
            .role
            .ok_or(RigError::UnsupportedEffect(effect.kind))?;
        let Some(peer) = PeerId::parse(&effect.device_id).filter(|&peer| role(peer) == device_role)
        else {
            return Err(RigError::PeerMismatch {
                role: device_role,
                device_id: effect.device_id,
            });
        };
        if effect.firmware_profile || effect.ota_block {
            return Err(RigError::UnsupportedEffect(effect.kind));
        }
        let generation = effect.generation;
        let transport = &mut self.peers[peer.index()];
        let peer_error = |error| RigError::Peer {
            peer,
            generation,
            error,
        };
        if matches!(effect.kind, EffectKind::Connect | EffectKind::Disconnect)
            && let Some(old) = transport.active_generation()
            && old < generation
        {
            transport.disconnect(old).map_err(peer_error)?;
        }
        match effect.kind {
            EffectKind::Connect => {
                transport.connect(generation).map_err(peer_error)?;
                self.session
                    .report_connected(device_role, generation, MTU)?;
            }
            EffectKind::Subscribe => {
                transport
                    .subscribe(generation, &effect.characteristic)
                    .map_err(peer_error)?;
                self.session
                    .report_subscribed(device_role, generation, None)?;
            }
            EffectKind::Disconnect => {
                transport.disconnect(generation).map_err(peer_error)?;
            }
            EffectKind::Write => {
                let at_ms = self
                    .now_ms
                    .checked_add(REPLY_DELAY_MS)
                    .ok_or(RigError::ClockOverflow)?;
                let replies = transport.write(
                    generation,
                    &effect.characteristic,
                    effect.with_response,
                    &effect.data,
                );
                self.session.report_effect_result(
                    effect.effect_id,
                    generation,
                    replies.as_ref().err().map(ToString::to_string),
                )?;
                let replies = replies.map_err(peer_error)?;
                self.traffic.push(Transfer {
                    at_ms: self.now_ms,
                    direction: Direction::Outgoing,
                    role: device_role,
                    generation,
                    characteristic: effect.characteristic,
                    data: effect.data,
                });
                for reply in replies {
                    if let Some(generation) =
                        self.peers[reply.peer.index()].notification_generation()
                    {
                        self.notifications.push_back(Transfer {
                            at_ms,
                            direction: Direction::Incoming,
                            role: role(reply.peer),
                            generation,
                            characteristic: reply.characteristic.into(),
                            data: reply.bytes,
                        });
                    }
                }
            }
            _ => return Err(RigError::UnsupportedEffect(effect.kind)),
        }
        Ok(())
    }

    fn deliver(&mut self, transfer: Transfer) -> Result<(), RigError> {
        self.session.receive_notification(
            transfer.role,
            transfer.generation,
            transfer.characteristic.clone(),
            transfer.data.clone(),
            self.now_ms,
        )?;
        self.traffic.push(transfer);
        Ok(())
    }
}

fn role(peer: PeerId) -> DeviceRole {
    match peer {
        PeerId::G2R => DeviceRole::G2Right,
        PeerId::G2L => DeviceRole::G2Left,
        PeerId::R1 => DeviceRole::R1,
    }
}

fn spend_step(remaining: &mut usize) -> Result<(), RigError> {
    *remaining = remaining.checked_sub(1).ok_or(RigError::PumpLimit)?;
    Ok(())
}
