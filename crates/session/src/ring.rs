//! R1 and G2/R1 operations shared by mobile transports.
use crate::deadline::after;
use crate::{DeviceRole, LinkPhase, Pending, Result, SdkError, State};
use even_protocol::g2::services;
use serde_json::Value;

pub(crate) mod requests;

/// Non-secret device ownership persisted by the platform application.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RingOwnership {
    pub revision: u64,
    pub paired_ring_address: Option<String>,
    pub paired_ring_name: Option<String>,
    pub linked_to_glasses: bool,
    pub last_g2_address: Option<String>,
    pub last_g2_name: Option<String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum OfflinePairingPhase {
    #[default]
    Idle,
    Scanning,
    Connecting,
    Binding,
    Complete,
    Partial,
    Cancelled,
    Failed,
}
#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct OfflinePairingProgress {
    pub phase: OfflinePairingPhase,
    pub status: String,
    pub g2_ready: bool,
    pub r1_ready: bool,
    pub r1_bonded: bool,
}

/// Public state of the last R1 action. This record never contains its payload.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1ActionPhase {
    #[default]
    Idle,
    Pending,
    /// The transport accepted the binding write; firmware has not confirmed it.
    Submitted,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1ActionErrorCode {
    AckTimeout,
    AckRejected,
    Transport,
    Cancelled,
    Unsupported,
    Protocol,
    Other,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1ProvisioningStatus {
    pub status: u8,
    pub prefix_byte: u8,
    pub uuid: String,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1ActionStatus {
    /// Monotonic per-session request identifier; zero means no request yet.
    pub attempt_id: u64,
    pub generation: u64,
    pub module: u8,
    pub cmd: u8,
    pub sub: u8,
    pub serial: u16,
    pub phase: R1ActionPhase,
    pub error: Option<String>,
    pub error_code: Option<R1ActionErrorCode>,
    /// Metadata from a successful getAlgoKeyStatus response; never the key.
    pub provisioning: Option<R1ProvisioningStatus>,
    /// Version returned by a matching R1 device-info ACK, when available.
    pub firmware_version: Option<String>,
}
const RING_REPLY_MS: i64 = 10_000;
/// The pause the original app leaves between two configuration writes.
const RING_WRITE_GAP_MS: i64 = 90;

#[derive(Debug, Default)]
pub(crate) struct RingState {
    pub ownership: RingOwnership,
    pub progress: OfflinePairingProgress,
    pub action: R1ActionStatus,
    hardware_confirmation: Option<HardwareConfirmation>,
    pub firmware: Option<(u64, String)>,
    history: Option<R1History>,
    pub deadline: Option<i64>,
    pub attempted: [bool; 3],
    pub bind_attempted: bool,
    pub modeled: bool,
    pub right_mac: Option<String>,
    pub left_mac: Option<String>,
    pub addresses: std::collections::HashMap<(DeviceRole, String), String>,
}

#[derive(Clone)]
pub(crate) struct BindingBytes(Vec<u8>);
impl std::fmt::Debug for BindingBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
#[derive(Debug)]
struct HardwareConfirmation {
    generation: u64,
    right_generation: u64,
    left_generation: u64,
    first_serial: u16,
    second_serial: Option<u16>,
    started: Option<i64>,
}

#[derive(Debug, Default)]
struct R1History {
    remaining: std::collections::VecDeque<(u8, u8)>,
    failures: Vec<String>,
    stock_all_day_no_ack: bool,
}

#[derive(Debug)]
pub(crate) enum RingFlow {
    RetryBindG2 {
        generation: u64,
        magic: u8,
        arguments: Value,
    },
    UnpairRingBond {
        generation: u64,
        started: Option<i64>,
    },
    UnpairRingG2 {
        generation: u64,
        magic: u8,
    },
    UnpairGlassesG2 {
        generation: u64,
        magic: u8,
    },
    UnpairGlassesBond {
        generation: u64,
        started: Option<i64>,
    },
    AwaitBindAck {
        generation: u64,
        serial: u16,
        right_generation: u64,
        left_generation: u64,
    },
    HardwareBind {
        generation: u64,
        right_generation: u64,
        left_generation: u64,
        bytes: BindingBytes,
        first_serial: u16,
        second_serial: Option<u16>,
        first_effect: u64,
        second_effect: Option<u64>,
        first_done: bool,
        first_ok: bool,
        second_done: bool,
        second_ok: bool,
        confirmed: bool,
        delay_started: Option<i64>,
    },
    SportVersion {
        generation: u64,
        serial: u16,
        start: bool,
    },
    HealthVersion {
        generation: u64,
        serial: u16,
        cmd: u8,
        sub: u8,
    },
    HealthWrite {
        generation: u64,
        effect_id: u64,
        history: bool,
        started: Option<i64>,
    },
    AfterWrite {
        effect_id: u64,
        generation: u64,
        next: Next,
        started: Option<i64>,
    },
}
#[derive(Debug)]
pub(crate) enum Next {
    Config2,
}
pub(crate) fn handles(id: &str) -> bool {
    matches!(
        id,
        "action.console.ring-read-config"
            | "action.console.ring-bind-to-glasses"
            | "action.tools.ring-bind-to-glasses"
            | "action.settings.g2-send-ring-info"
            | "action.tools.g2-send-ring-info"
            | "action.glassapps.ring-set-go-more-pkey"
            | "action.glassapps.ring-activate-go-more-local"
            | "action.glassapps.ring-send-offline-algo-key"
            | "action.glassapps.r1-health-sport-start"
            | "action.glassapps.r1-health-sport-stop"
            | "action.glassapps.r1-health-request-history"
            | "action.devices.start-offline-pairing"
            | "action.devices.cancel-offline-pairing"
            | "action.settings.ring-unpair"
            | "action.tools.g2-unpair-ring"
            | "action.settings.g2-unpair-glasses"
            | "action.tools.g2-unpair-glasses"
            | "action.glassapps.g2-retry-ring-bind"
    )
}
pub(crate) fn firmware_version(value: &Value) -> Result<&str> {
    value
        .get("firmwareVersion")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| SdkError::InvalidInput {
            detail: "firmwareVersion must identify the connected R1 firmware".into(),
        })
}
fn action_key(value: &Value) -> Result<&str> {
    let key = value
        .get("pkey")
        .and_then(Value::as_str)
        .ok_or_else(|| SdkError::InvalidInput {
            detail: "pkey is required".into(),
        })?
        .trim();
    if key.len() != 64 || !key.is_ascii() {
        return Err(SdkError::InvalidInput {
            detail: "GoMore pkey must be exactly 64 ASCII bytes".into(),
        });
    }
    Ok(key)
}
fn mac(raw: &str) -> Option<Vec<u8>> {
    even_protocol::r1::phone::mac_reversed(raw).map(|address| address.to_vec())
}
impl State {
    pub(crate) fn revoke_modeled_ring_binding(&mut self) {
        let serial = match self.ring_flow {
            Some(RingFlow::AwaitBindAck { serial, .. }) => Some(serial),
            _ => None,
        };
        if let Some(serial) = serial {
            let queued: Vec<u64> = self
                .effects
                .iter()
                .filter(|effect| {
                    effect.role == Some(DeviceRole::R1)
                        && effect.kind == crate::EffectKind::Write
                        && even_protocol::r1::frame::decode_frame_struct(
                            &effect.data,
                            None,
                            true,
                            true,
                        )
                        .is_ok_and(|frame| {
                            frame.module == 1
                                && frame.cmd == 0
                                && frame.sub == 10
                                && frame.serial == serial
                        })
                })
                .map(|effect| effect.effect_id)
                .collect();
            self.effects
                .retain(|effect| !queued.contains(&effect.effect_id));
            for id in queued {
                self.pending_writes.remove(&id);
            }
            self.ring_flow = None;
            self.links[2].pending = None;
            self.links[2].pending_since_ms = None;
            self.fail_r1_action_with_code(
                "Modeled ring binding capability was withdrawn".into(),
                R1ActionErrorCode::Unsupported,
            );
            if self.ring_state.progress.phase == OfflinePairingPhase::Binding {
                self.ring_state.progress.phase = OfflinePairingPhase::Partial;
                self.ring_state.progress.status =
                    "Modeled ring binding capability was withdrawn".into();
                self.ring_state.deadline = None;
            }
        }
    }
    pub(crate) fn expire_hardware_bind(&mut self, reason: &str) -> bool {
        if !matches!(self.ring_flow, Some(RingFlow::HardwareBind { .. })) {
            return false;
        }
        let Some(RingFlow::HardwareBind {
            generation,
            right_generation,
            left_generation,
            first_serial,
            second_serial,
            first_effect,
            second_effect,
            first_ok,
            second_ok,
            confirmed,
            ..
        }) = self.ring_flow.take()
        else {
            unreachable!()
        };
        self.pending_writes.remove(&first_effect);
        if let Some(effect) = second_effect {
            self.pending_writes.remove(&effect);
        }
        self.effects.retain(|effect| {
            effect.effect_id != first_effect && Some(effect.effect_id) != second_effect
        });
        self.links[2].pending = None;
        self.links[2].pending_since_ms = None;
        let current = self.links[2].snapshot.generation == generation
            && self.links[2].snapshot.phase == LinkPhase::Ready
            && self.binding_lenses_current(right_generation, left_generation);
        if current && confirmed {
            self.finish_ring_binding();
            self.ring_state.action.phase = R1ActionPhase::Succeeded;
            self.ring_state.action.error = None;
            self.ring_state.action.error_code = None;
        } else if current && (first_ok || second_ok) {
            self.ring_state.action.phase = R1ActionPhase::Submitted;
            self.ring_state.action.error = None;
            self.ring_state.action.error_code = None;
            self.ring_state.hardware_confirmation = Some(HardwareConfirmation {
                generation,
                right_generation,
                left_generation,
                first_serial,
                second_serial,
                started: None,
            });
        } else {
            self.ring_state.action.phase = R1ActionPhase::Failed;
            self.ring_state.action.error = Some(reason.into());
            self.ring_state.action.error_code = Some(R1ActionErrorCode::Transport);
        }
        true
    }
    fn binding_lenses_current(&self, right: u64, left: u64) -> bool {
        self.links[0].snapshot.generation == right
            && self.links[1].snapshot.generation == left
            && self.links[0].snapshot.phase == LinkPhase::Ready
            && self.links[1].snapshot.phase == LinkPhase::Ready
    }

    pub(crate) fn hardware_bind_receive(
        &mut self,
        frame: &even_protocol::r1::frame::R1Frame,
        generation: u64,
    ) -> bool {
        if frame.module != 1 || frame.cmd != 0 || frame.sub != 10 || !frame.ack() {
            return false;
        }
        if let Some(RingFlow::HardwareBind {
            generation: expected,
            right_generation,
            left_generation,
            first_serial,
            second_serial,
            ..
        }) = self.ring_flow.as_ref()
            && *expected == generation
            && (frame.serial == *first_serial || Some(frame.serial) == *second_serial)
        {
            let current = self.binding_lenses_current(*right_generation, *left_generation);
            if frame.ok()
                && current
                && let Some(RingFlow::HardwareBind { confirmed, .. }) = self.ring_flow.as_mut()
            {
                *confirmed = true;
            }
            return true;
        }
        if let Some(confirm) = &self.ring_state.hardware_confirmation
            && confirm.generation == generation
            && (frame.serial == confirm.first_serial || Some(frame.serial) == confirm.second_serial)
        {
            let current =
                self.binding_lenses_current(confirm.right_generation, confirm.left_generation);
            if frame.ok() && current {
                self.ring_state.hardware_confirmation = None;
                self.finish_ring_binding();
                if self.ring_state.action.generation == generation
                    && self.ring_state.action.phase == R1ActionPhase::Submitted
                {
                    self.ring_state.action.phase = R1ActionPhase::Succeeded;
                    self.ring_state.action.error = None;
                    self.ring_state.action.error_code = None;
                }
            }
            return true;
        }
        false
    }
    pub(crate) fn start_health_test(&mut self, cmd: u8, sub: u8) -> Result<()> {
        let generation = self.links[2].snapshot.generation;
        if let Some((g, version)) = &self.ring_state.firmware
            && *g == generation
        {
            return self.send_versioned_health_test(cmd, sub, version.clone());
        }
        self.send_r1_action(1, 0, 2, vec![], 0)?;
        self.ring_flow = Some(RingFlow::HealthVersion {
            generation,
            serial: self.serial,
            cmd,
            sub,
        });
        Ok(())
    }

    fn send_versioned_health_test(&mut self, cmd: u8, sub: u8, version: String) -> Result<()> {
        let known_no_ack = matches!(version.as_str(), "2.5.0.0005" | "2.5.1.0007");
        self.send_r1_action(2, cmd, sub, vec![], if known_no_ack { 2 } else { 0 })?;
        if known_no_ack && (cmd, sub) == (6, 2) {
            self.links[2].pending = None;
            self.ring_flow = Some(RingFlow::HealthWrite {
                generation: self.links[2].snapshot.generation,
                effect_id: self.next_effect_id,
                history: false,
                started: None,
            });
        }
        Ok(())
    }
    pub(crate) fn cancel_r1_action(&mut self) {
        self.drop_ring_requests();
        self.ring_state.history = None;
        self.ring_state.firmware = None;
        if matches!(
            self.ring_flow,
            Some(
                RingFlow::HealthVersion { .. }
                    | RingFlow::HealthWrite { .. }
                    | RingFlow::HardwareBind { .. }
            )
        ) {
            self.ring_flow = None;
        }
        self.ring_state.hardware_confirmation = None;
        if matches!(
            self.ring_state.action.phase,
            R1ActionPhase::Pending | R1ActionPhase::Submitted
        ) {
            self.ring_state.action.phase = R1ActionPhase::Cancelled;
            self.ring_state.action.error = Some("R1 disconnected".into());
            self.ring_state.action.error_code = Some(R1ActionErrorCode::Cancelled);
        }
    }
    pub(crate) fn fail_r1_action(&mut self, detail: String) {
        self.fail_r1_action_with_code(detail, R1ActionErrorCode::Other);
    }
    pub(crate) fn fail_r1_action_with_code(&mut self, detail: String, code: R1ActionErrorCode) {
        self.ring_state.history = None;
        if self.ring_state.action.phase == R1ActionPhase::Pending {
            self.ring_state.action.phase = R1ActionPhase::Failed;
            self.ring_state.action.error = Some(detail);
            self.ring_state.action.error_code = Some(code);
        }
    }
    /// Advance a module-history request after its correlated reply or timeout.
    /// A failure does not prevent the remaining original queries from running.
    pub(crate) fn advance_r1_history(&mut self, failure: Option<String>) -> Result<bool> {
        let Some(mut history) = self.ring_state.history.take() else {
            return Ok(false);
        };
        if let Some(failure) = failure {
            history.failures.push(failure);
        }
        if let Some((cmd, sub)) = history.remaining.pop_front() {
            let no_ack = history.stock_all_day_no_ack && (cmd, sub) == (5, 2);
            self.ring_state.history = Some(history);
            if let Err(error) = self.send_r1_action(2, cmd, sub, vec![0; 4], 0) {
                self.fail_r1_action(error.to_string());
                return Err(error);
            }
            if no_ack {
                self.links[2].pending = None;
                self.ring_flow = Some(RingFlow::HealthWrite {
                    generation: self.links[2].snapshot.generation,
                    effect_id: self.next_effect_id,
                    history: true,
                    started: None,
                });
            }
        } else if history.failures.is_empty() {
            self.ring_state.action.phase = R1ActionPhase::Succeeded;
            self.ring_state.action.error = None;
            self.ring_state.action.error_code = None;
        } else {
            let detail = format!(
                "R1 module history incomplete: {}",
                history.failures.join("; ")
            );
            self.ring_state.action.phase = R1ActionPhase::Failed;
            self.ring_state.action.error = Some(detail.clone());
            self.ring_state.action.error_code = Some(R1ActionErrorCode::Other);
            self.links[2].snapshot.error = Some(detail.clone());
            self.error = Some(detail);
        }
        Ok(true)
    }
    pub(crate) fn ring_address(&self, role: DeviceRole) -> Option<&str> {
        if role == DeviceRole::R1
            && matches!(
                self.links[2].snapshot.phase,
                LinkPhase::Idle | LinkPhase::Failed
            )
            && let Some(address) = self.ring_state.ownership.paired_ring_address.as_deref()
        {
            return Some(address);
        }
        let id = &self.links[Self::index(role)].snapshot.device_id;
        self.ring_state
            .addresses
            .get(&(role, id.clone()))
            .map(String::as_str)
            .or_else(|| mac(id).map(|_| id.as_str()))
    }
    pub(crate) fn remember_device_address(
        &mut self,
        role: DeviceRole,
        device_id: &str,
        address: &str,
    ) -> Result<()> {
        if mac(address).is_none() {
            return Err(SdkError::InvalidInput {
                detail: "Device address must be a six-byte MAC address".into(),
            });
        }
        // A transport can still deliver a result after the scan stopped, as with discoveries.
        if !self.scanning {
            return Ok(());
        }
        if !self
            .devices
            .iter()
            .any(|device| device.role == role && device.device_id == device_id)
        {
            return Err(SdkError::InvalidState {
                detail: "Device address must belong to a current scan result".into(),
            });
        }
        self.ring_state
            .addresses
            .insert((role, device_id.into()), address.into());
        Ok(())
    }
    fn unpair_g2_request(&mut self, ring: bool) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready || self.links[0].pending.is_some() {
            if ring {
                self.finish_unpair_ring();
                return Ok(());
            }
            return Err(SdkError::InvalidState {
                detail: "G2 is not ready or another request is pending".into(),
            });
        }
        let address = self
            .ring_address(DeviceRole::R1)
            .or(self.ring_state.ownership.paired_ring_address.as_deref())
            .unwrap_or("");
        let bytes = if ring {
            mac(address).unwrap_or_default()
        } else {
            Vec::new()
        };
        let magic = self.next_magic()?;
        let payload = services::devcfg_unpair(magic as i64, if ring { 0 } else { 1 }, &bytes, 0);
        self.write_g2(DeviceRole::G2Right, 0x80, payload, true)?;
        self.links[0].pending = Some(Pending::DevCfgAction { command: 9, magic });
        self.links[0].pending_since_ms = None;
        let generation = self.links[0].snapshot.generation;
        self.ring_flow = Some(if ring {
            RingFlow::UnpairRingG2 { generation, magic }
        } else {
            RingFlow::UnpairGlassesG2 { generation, magic }
        });
        Ok(())
    }
    fn clear_ring_ownership(&mut self) {
        let owner = &mut self.ring_state.ownership;
        owner.paired_ring_address = None;
        owner.paired_ring_name = None;
        owner.linked_to_glasses = false;
        owner.revision = owner.revision.saturating_add(1);
        self.ring_state.deadline = None;
        self.ring_state.progress.phase = OfflinePairingPhase::Cancelled;
        self.ring_state.progress.status = "Canceled".into();
        self.ring_state.progress.r1_bonded = false;
        self.offline_stop_scan();
    }
    fn finish_unpair_ring(&mut self) {
        self.ring_flow = None;
        self.release_role(DeviceRole::R1);
    }
    fn log_unbond(&mut self, label: &str, role: DeviceRole) {
        let link = &self.links[Self::index(role)].snapshot;
        let summary = match (link.bond_state, &link.bond_detail) {
            (crate::BondState::Unbonded, _) => "OS SMP bond removal requested".into(),
            (_, Some(detail)) => format!("OS bond removal failed: {detail}"),
            _ => "OS bond removal unavailable".into(),
        };
        self.log_session_summary(label, role, 0, 0, summary);
    }
    pub(crate) fn ring_unbond_finished(&mut self, role: DeviceRole, generation: u64) -> Result<()> {
        match self.ring_flow.as_ref() {
            Some(RingFlow::UnpairRingBond {
                generation: expected,
                ..
            }) if role == DeviceRole::R1 && generation == *expected => {
                self.ring_flow = None;
                self.log_unbond("R1_UNPAIR_BOND", role);
                self.unpair_g2_request(true)?;
                self.clear_ring_ownership();
            }
            Some(RingFlow::UnpairGlassesBond {
                generation: expected,
                ..
            }) if role == DeviceRole::G2Right && generation == *expected => {
                self.ring_flow = None;
                self.log_unbond("G2_UNPAIR_BOND", role);
            }
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn ring_g2_finished(
        &mut self,
        command: u64,
        magic: u8,
        generation: u64,
        success: bool,
    ) {
        match self.ring_flow.as_ref() {
            Some(RingFlow::RetryBindG2 {
                generation: expected,
                magic: expected_magic,
                arguments,
            }) if command == 6 && generation == *expected && magic == *expected_magic => {
                let arguments = arguments.clone();
                self.ring_flow = None;
                if let Err(error) =
                    self.ring_action("action.console.ring-bind-to-glasses", &arguments)
                {
                    self.error = Some(error.to_string());
                }
            }
            Some(RingFlow::UnpairRingG2 {
                generation: expected,
                magic: expected_magic,
            }) if command == 9 && generation == *expected && magic == *expected_magic => {
                self.finish_unpair_ring()
            }
            Some(RingFlow::UnpairGlassesG2 {
                generation: expected,
                magic: expected_magic,
            }) if command == 9 && generation == *expected && magic == *expected_magic => {
                self.ring_flow = None;
                if success {
                    self.ring_state.ownership.last_g2_address = None;
                    self.ring_state.ownership.last_g2_name = None;
                    self.ring_state.ownership.revision =
                        self.ring_state.ownership.revision.saturating_add(1);
                    self.ring_state.deadline = None;
                    self.ring_state.progress = OfflinePairingProgress::default();
                    self.offline_stop_scan();
                    self.log_session_summary(
                        "G2_UNPAIR_SENT",
                        DeviceRole::G2Right,
                        0,
                        0,
                        "G2 unpair command sent (cleared local storage/OS bonding)".into(),
                    );
                    if self.bond_supported && !self.links[0].snapshot.device_id.is_empty() {
                        self.links[0].snapshot.bond_state = crate::BondState::Pending;
                        self.push_effect(
                            crate::EffectKind::Unbond,
                            Some(DeviceRole::G2Right),
                            "",
                            Vec::new(),
                        );
                        self.ring_flow = Some(RingFlow::UnpairGlassesBond {
                            generation,
                            started: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    fn offline_stop_scan(&mut self) {
        if self.scanning {
            self.scanning = false;
            self.push_effect(crate::EffectKind::StopScan, None, "", Vec::new());
        }
    }
    fn offline_connect(&mut self, role: DeviceRole, device_id: String) {
        let index = Self::index(role);
        let generation = self.links[index].snapshot.generation.wrapping_add(1);
        self.pending_writes
            .retain(|_, (existing, _)| *existing != role);
        self.links[index] = crate::Link::new(role);
        self.links[index].snapshot.generation = generation;
        self.links[index].snapshot.device_id = device_id;
        self.links[index].snapshot.phase = LinkPhase::Connecting;
        self.push_effect(crate::EffectKind::Connect, Some(role), "", Vec::new());
    }
    pub(crate) fn offline_pairing_deadline(&self, now: i64) -> Option<i64> {
        matches!(
            self.ring_state.progress.phase,
            OfflinePairingPhase::Scanning
                | OfflinePairingPhase::Connecting
                | OfflinePairingPhase::Binding
        )
        .then(|| self.ring_state.deadline.unwrap_or(now))
    }
    pub(crate) fn offline_pairing_tick(&mut self, now: i64) -> Result<()> {
        if !matches!(
            self.ring_state.progress.phase,
            OfflinePairingPhase::Scanning
                | OfflinePairingPhase::Connecting
                | OfflinePairingPhase::Binding
        ) {
            return Ok(());
        }
        if self.ring_state.progress.phase == OfflinePairingPhase::Scanning && !self.scanning {
            self.ring_state.deadline = None;
            self.ring_state.progress.phase = OfflinePairingPhase::Failed;
            self.ring_state.progress.status =
                "Offline pairing requires an active device scan".into();
            return Ok(());
        }
        let deadline = *self
            .ring_state
            .deadline
            .get_or_insert(now.saturating_add(45_000));
        let g2_ready = self.links[0].snapshot.phase == LinkPhase::Ready;
        let left_ready = self.links[1].snapshot.phase == LinkPhase::Ready;
        let r1_ready = self.links[2].snapshot.phase == LinkPhase::Ready;
        self.ring_state.progress.g2_ready = g2_ready;
        self.ring_state.progress.r1_ready = r1_ready;
        self.ring_state.progress.r1_bonded =
            self.links[2].snapshot.bond_state == crate::BondState::Bonded;
        if r1_ready {
            let id = &self.links[2].snapshot.device_id;
            let address = self.ring_address(DeviceRole::R1).map(str::to_owned);
            let owner = &mut self.ring_state.ownership;
            if address.is_some()
                && address.as_deref().and_then(mac)
                    != owner.paired_ring_address.as_deref().and_then(mac)
            {
                owner.paired_ring_address = address;
                owner.paired_ring_name = self
                    .devices
                    .iter()
                    .find(|d| d.role == DeviceRole::R1 && d.device_id == *id)
                    .map(|d| d.name.clone());
                owner.linked_to_glasses = false;
                owner.revision = owner.revision.saturating_add(1);
            }
        }
        if g2_ready && left_ready && r1_ready && self.ring_state.ownership.linked_to_glasses {
            let current_g2 = self.ring_address(DeviceRole::G2Right).and_then(mac);
            let owner = &mut self.ring_state.ownership;
            if current_g2
                .zip(owner.last_g2_address.as_deref().and_then(mac))
                .is_some_and(|(current, saved)| current != saved)
            {
                owner.linked_to_glasses = false;
                owner.revision = owner.revision.saturating_add(1);
            } else {
                self.offline_stop_scan();
                self.ring_state.deadline = None;
                self.ring_state.progress.phase = OfflinePairingPhase::Complete;
                self.ring_state.progress.status =
                    "Complete: G2 + R1 offline pairing/binding".into();
                return Ok(());
            }
        }
        if now >= deadline {
            self.offline_stop_scan();
            self.ring_state.deadline = None;
            self.ring_state.progress.phase = OfflinePairingPhase::Partial;
            self.ring_state.progress.status = if g2_ready && r1_ready {
                if left_ready {
                    "G2 and R1 connected; binding was not confirmed"
                } else {
                    "Partial: G2 right and R1 connected (G2 left not ready)"
                }
            } else if g2_ready {
                "Partial: only G2 connected (R1 not found)"
            } else if r1_ready {
                "Partial: only R1 connected (G2 not found)"
            } else {
                "Timed out: no devices found"
            }
            .into();
            return Ok(());
        }
        for role in [DeviceRole::G2Right, DeviceRole::G2Left, DeviceRole::R1] {
            let index = Self::index(role);
            if self.links[index].snapshot.phase == LinkPhase::Ready {
                self.ring_state.attempted[index] = true;
                continue;
            }
            if self.ring_state.attempted[index]
                || !matches!(
                    self.links[index].snapshot.phase,
                    LinkPhase::Idle | LinkPhase::Failed
                )
            {
                continue;
            }
            let device = self
                .devices
                .iter()
                .find(|d| {
                    d.role == role
                        && !(role == DeviceRole::R1 && d.name.to_uppercase().contains("DFUTARG"))
                })
                .map(|d| d.device_id.clone());
            if let Some(id) = device {
                self.ring_state.attempted[index] = true;
                self.offline_connect(role, id);
                self.ring_state.progress.phase = OfflinePairingPhase::Connecting;
                self.ring_state.progress.status = "Connecting and authenticating G2/R1".into();
            }
        }
        if self.ring_state.attempted.iter().all(|v| *v) {
            self.offline_stop_scan();
            if self
                .links
                .iter()
                .any(|link| link.snapshot.phase == LinkPhase::Failed)
                && self
                    .links
                    .iter()
                    .all(|link| matches!(link.snapshot.phase, LinkPhase::Ready | LinkPhase::Failed))
            {
                self.ring_state.deadline = None;
                self.ring_state.progress.phase = OfflinePairingPhase::Partial;
                self.ring_state.progress.status =
                    "One or more devices could not be connected or authenticated".into();
                return Ok(());
            }
        }
        if g2_ready && r1_ready && left_ready {
            if !self.ring_state.bind_attempted {
                // A ring that has just become ready may still be answering another request.
                if self.ring_flow.is_some() || self.links[2].pending.is_some() {
                    self.ring_state.progress.phase = OfflinePairingPhase::Connecting;
                    self.ring_state.progress.status =
                        "Waiting for R1 to finish another request".into();
                    return Ok(());
                }
                self.ring_state.bind_attempted = true;
                let args = serde_json::json!({"modeled": self.ring_state.modeled, "rightMac": self.ring_state.right_mac, "leftMac": self.ring_state.left_mac});
                match self.ring_action("action.console.ring-bind-to-glasses", &args) {
                    Ok(()) => {
                        self.offline_stop_scan();
                        self.ring_state.progress.phase = OfflinePairingPhase::Binding;
                        self.ring_state.progress.status =
                            "Waiting for R1 binding confirmation".into();
                    }
                    Err(error) => {
                        self.offline_stop_scan();
                        self.ring_state.deadline = None;
                        self.ring_state.progress.phase = OfflinePairingPhase::Partial;
                        self.ring_state.progress.status =
                            format!("G2 and R1 connected; binding unavailable: {error}");
                    }
                }
            } else if self.ring_flow.is_none() {
                self.ring_state.deadline = None;
                self.ring_state.progress.phase = OfflinePairingPhase::Partial;
                self.ring_state.progress.status =
                    "G2 and R1 connected; binding was not confirmed".into();
            }
        }
        Ok(())
    }
    fn finish_ring_binding(&mut self) {
        let ring_address = self.ring_address(DeviceRole::R1).map(str::to_owned);
        let g2_address = self.ring_address(DeviceRole::G2Right).map(str::to_owned);
        let ring = &self.links[2].snapshot.device_id;
        if ring_address.is_some() {
            self.ring_state.ownership.paired_ring_address = ring_address;
        }
        if let Some(device) = self
            .devices
            .iter()
            .find(|device| device.role == DeviceRole::R1 && device.device_id == *ring)
        {
            self.ring_state.ownership.paired_ring_name = Some(device.name.clone());
        }
        if g2_address.is_some() {
            self.ring_state.ownership.last_g2_address = g2_address;
        }
        let g2 = &self.links[0].snapshot.device_id;
        if let Some(device) = self
            .devices
            .iter()
            .find(|device| device.role == DeviceRole::G2Right && device.device_id == *g2)
        {
            self.ring_state.ownership.last_g2_name = Some(device.name.clone());
        }
        self.ring_state.ownership.linked_to_glasses = true;
        self.ring_state.ownership.revision = self.ring_state.ownership.revision.saturating_add(1);
    }
    pub(crate) fn restore_ring_ownership(&mut self, ownership: RingOwnership) -> Result<()> {
        if self.ring_flow.is_some()
            || matches!(
                self.ring_state.progress.phase,
                OfflinePairingPhase::Scanning
                    | OfflinePairingPhase::Connecting
                    | OfflinePairingPhase::Binding
            )
        {
            return Err(SdkError::InvalidState {
                detail: "Cannot restore ownership during a ring operation".into(),
            });
        }
        if [
            &ownership.paired_ring_address,
            &ownership.paired_ring_name,
            &ownership.last_g2_address,
            &ownership.last_g2_name,
        ]
        .into_iter()
        .flatten()
        .any(|value| value.len() > 512)
        {
            return Err(SdkError::InvalidInput {
                detail: "Ownership field exceeds 512 bytes".into(),
            });
        }
        self.ring_state.ownership = ownership;
        Ok(())
    }
    pub(crate) fn ring_action(&mut self, id: &str, value: &Value) -> Result<()> {
        match id {
            "action.glassapps.r1-health-request-history" => {
                let version = firmware_version(value)?;
                if self.links[2].snapshot.phase != LinkPhase::Ready
                    || self.links[2].pending.is_some()
                    || self.ring_flow.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not ready or another request is pending".into(),
                    });
                }
                let mut commands: std::collections::VecDeque<_> =
                    [(1, 1), (2, 1), (4, 1), (5, 1), (6, 1)].into();
                if version != "2.5.0.0005" && version != "2.5.1.0007" {
                    commands.push_back((3, 1));
                }
                commands.push_back((5, 2));
                let (cmd, sub) = commands.pop_front().expect("history always has queries");
                self.ring_state.history = Some(R1History {
                    remaining: commands,
                    failures: Vec::new(),
                    stock_all_day_no_ack: version == "2.5.0.0005",
                });
                if let Err(error) = self.send_r1_action(2, cmd, sub, vec![0; 4], 0) {
                    self.ring_state.history = None;
                    return Err(error);
                }
                Ok(())
            }
            "action.glassapps.g2-retry-ring-bind" => {
                if self.links[2].snapshot.phase != LinkPhase::Ready {
                    self.log_session_event(
                        "R1_BIND_SKIPPED",
                        DeviceRole::R1,
                        self.links[2].snapshot.generation,
                        0,
                        "R1 is not connected".into(),
                    );
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not connected".into(),
                    });
                }
                if self.ring_flow.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "Another ring operation is pending".into(),
                    });
                }
                self.ring_action("action.settings.g2-send-ring-info", value)?;
                let Some(Pending::DevCfgAction { command: 6, magic }) = self.links[0].pending
                else {
                    return Err(SdkError::InvalidState {
                        detail: "RING_INFO request was not scheduled".into(),
                    });
                };
                self.ring_flow = Some(RingFlow::RetryBindG2 {
                    generation: self.links[0].snapshot.generation,
                    magic,
                    arguments: serde_json::json!({
                        "modeled": value.get("modeled").and_then(Value::as_bool).unwrap_or(false),
                        "rightMac": value.get("rightMac").and_then(Value::as_str),
                        "leftMac": value.get("leftMac").and_then(Value::as_str),
                    }),
                });
                Ok(())
            }
            "action.settings.ring-unpair" | "action.tools.g2-unpair-ring" => {
                if self.ring_flow.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "Another ring operation is pending".into(),
                    });
                }
                self.log_session_summary(
                    "R1_UNPAIR",
                    DeviceRole::R1,
                    0,
                    0,
                    "R1 unpair: clearing local connection/binding/OS bonding + G2 UNPAIR(dev=RING) — offline unpair".into(),
                );
                if self.bond_supported && !self.links[2].snapshot.device_id.is_empty() {
                    self.links[2].snapshot.bond_state = crate::BondState::Pending;
                    self.push_effect(
                        crate::EffectKind::Unbond,
                        Some(DeviceRole::R1),
                        "",
                        Vec::new(),
                    );
                    self.ring_flow = Some(RingFlow::UnpairRingBond {
                        generation: self.links[2].snapshot.generation,
                        started: None,
                    });
                } else {
                    self.unpair_g2_request(true)?;
                    self.clear_ring_ownership();
                }
                Ok(())
            }
            "action.settings.g2-unpair-glasses" | "action.tools.g2-unpair-glasses" => {
                if self.ring_flow.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "Another ring operation is pending".into(),
                    });
                }
                self.unpair_g2_request(false)
            }
            "action.devices.start-offline-pairing" => {
                if value
                    .get("modeled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    && self.modeled_ring_binding_supported == Some(false)
                {
                    return Err(SdkError::InvalidState {
                        detail: "Selected transport does not support modeled ring binding".into(),
                    });
                }
                if self.ring_flow.is_some()
                    || matches!(
                        self.ring_state.progress.phase,
                        OfflinePairingPhase::Scanning
                            | OfflinePairingPhase::Connecting
                            | OfflinePairingPhase::Binding
                    )
                {
                    return Err(SdkError::InvalidState {
                        detail:
                            "Offline pairing is already active or another ring operation is pending"
                                .into(),
                    });
                }
                self.ring_state.deadline = self.now_clock.map(|n| n.saturating_add(45_000));
                self.ring_state.attempted = [false; 3];
                self.ring_state.bind_attempted = false;
                self.ring_state.modeled = value
                    .get("modeled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.ring_state.right_mac = value
                    .get("rightMac")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.ring_state.left_mac = value
                    .get("leftMac")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.ring_state.progress = OfflinePairingProgress {
                    phase: OfflinePairingPhase::Scanning,
                    status: "Scanning for G2/R1".into(),
                    ..Default::default()
                };
                if !self.scanning {
                    self.scanning = true;
                    self.devices.clear();
                    self.push_effect(crate::EffectKind::StartScan, None, "", Vec::new());
                }
                Ok(())
            }
            "action.devices.cancel-offline-pairing" => {
                self.ring_state.deadline = None;
                self.ring_state.progress.phase = OfflinePairingPhase::Cancelled;
                self.ring_state.progress.status = "Canceled".into();
                self.offline_stop_scan();
                Ok(())
            }
            "action.glassapps.r1-health-sport-start" | "action.glassapps.r1-health-sport-stop" => {
                if self.links[2].snapshot.phase != LinkPhase::Ready {
                    return Err(SdkError::UnsupportedAction { action: id.into() });
                }
                if self.links[2].pending.is_some() || self.ring_flow.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not ready or another request is pending".into(),
                    });
                }
                if let Some((generation, version)) = &self.ring_state.firmware
                    && *generation == self.links[2].snapshot.generation
                {
                    let version = version.clone();
                    return self.sport_for_version(id.ends_with("start"), &version);
                }
                self.send_r1_action(1, 0, 2, vec![], 0)?;
                self.ring_flow = Some(RingFlow::SportVersion {
                    generation: self.links[2].snapshot.generation,
                    serial: self.serial,
                    start: id.ends_with("start"),
                });
                Ok(())
            }
            "action.console.ring-read-config" => {
                if self.ring_flow.is_some()
                    || self.links[2].pending.is_some()
                    || self.links[2].snapshot.phase != LinkPhase::Ready
                {
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not ready or another request is pending".into(),
                    });
                }
                self.write_r1(1, 0, 14, vec![], 0, false)?;
                self.ring_flow = Some(RingFlow::AfterWrite {
                    effect_id: self.next_effect_id,
                    generation: self.links[2].snapshot.generation,
                    next: Next::Config2,
                    started: None,
                });
                Ok(())
            }
            "action.glassapps.ring-set-go-more-pkey"
            | "action.glassapps.ring-activate-go-more-local"
            | "action.glassapps.ring-send-offline-algo-key" => {
                let key = action_key(value)?;
                let mut bytes = vec![64];
                bytes.extend_from_slice(key.as_bytes());
                self.send_r1_action(1, 0, 12, bytes, 2)
            }
            "action.settings.g2-send-ring-info" | "action.tools.g2-send-ring-info" => {
                if self.links[0].snapshot.phase != LinkPhase::Ready
                    || self.links[0].pending.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                let r1 = &self.links[2].snapshot;
                let address = value
                    .get("address")
                    .and_then(Value::as_str)
                    .or_else(|| self.ring_address(DeviceRole::R1))
                    .or(self.ring_state.ownership.paired_ring_address.as_deref())
                    .unwrap_or("");
                let reversed = mac(address).unwrap_or_default();
                let connected = !matches!(r1.phase, LinkPhase::Idle | LinkPhase::Failed);
                let name = value
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        (!connected)
                            .then_some(self.ring_state.ownership.paired_ring_name.as_deref())
                            .flatten()
                    })
                    .or_else(|| {
                        self.devices
                            .iter()
                            .find(|d| d.role == DeviceRole::R1 && d.device_id == r1.device_id)
                            .map(|d| d.name.as_str())
                    })
                    .or(self.ring_state.ownership.paired_ring_name.as_deref())
                    .unwrap_or("")
                    .to_owned();
                let magic = self.next_magic()?;
                let mut info = Vec::new();
                crate::put_int(&mut info, 1, u64::from(connected));
                if !reversed.is_empty() {
                    crate::put_bytes(&mut info, 2, &reversed);
                }
                if !name.is_empty() {
                    crate::put_bytes(&mut info, 3, name.as_bytes());
                }
                let payload = crate::package(6, magic, 5, &info);
                self.write_g2(DeviceRole::G2Right, 0x80, payload, true)?;
                self.links[0].pending = Some(Pending::DevCfgAction { command: 6, magic });
                self.links[0].pending_since_ms = None;
                Ok(())
            }
            "action.console.ring-bind-to-glasses" | "action.tools.ring-bind-to-glasses" => {
                if self.ring_flow.is_some()
                    || self.links[2].pending.is_some()
                    || self
                        .links
                        .iter()
                        .any(|l| l.snapshot.phase != LinkPhase::Ready)
                {
                    return Err(SdkError::InvalidState {
                        detail: "Both G2 lenses and R1 must be ready with no pending ring request"
                            .into(),
                    });
                }
                let modeled = value
                    .get("modeled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if modeled && self.modeled_ring_binding_supported != Some(true) {
                    return Err(SdkError::InvalidState {
                        detail: "Selected transport does not support modeled ring binding".into(),
                    });
                }
                if !modeled
                    && !self.bond_supported
                    && self.links[..2]
                        .iter()
                        .any(|link| crate::session_report::is_uuid(&link.snapshot.device_id))
                {
                    return Err(SdkError::InvalidState {
                        detail: "Ring binding is unavailable: this platform identifies devices by Bluetooth UUID, not by MAC address".into(),
                    });
                }
                if !modeled
                    && (!self.bond_supported
                        || self.links[2].snapshot.bond_state != crate::BondState::Bonded)
                {
                    return Err(SdkError::InvalidState{detail:"Hardware ring binding requires a confirmed OS bond and both lens MAC addresses".into()});
                }
                let right = value
                    .get("rightMac")
                    .and_then(Value::as_str)
                    .or_else(|| self.ring_address(DeviceRole::G2Right))
                    .unwrap_or("");
                let left = value
                    .get("leftMac")
                    .and_then(Value::as_str)
                    .or_else(|| self.ring_address(DeviceRole::G2Left))
                    .unwrap_or("");
                let mut bytes = mac(right).ok_or_else(|| SdkError::InvalidInput {
                    detail: "Valid right lens MAC is required".into(),
                })?;
                bytes.extend(mac(left).ok_or_else(|| SdkError::InvalidInput {
                    detail: "Valid left lens MAC is required".into(),
                })?);
                self.send_r1_action(1, 0, 10, bytes.clone(), 0)?;
                self.ring_state.hardware_confirmation = None;
                self.ring_flow = if modeled {
                    Some(RingFlow::AwaitBindAck {
                        generation: self.links[2].snapshot.generation,
                        serial: self.serial,
                        right_generation: self.links[0].snapshot.generation,
                        left_generation: self.links[1].snapshot.generation,
                    })
                } else {
                    Some(RingFlow::HardwareBind {
                        generation: self.links[2].snapshot.generation,
                        right_generation: self.links[0].snapshot.generation,
                        left_generation: self.links[1].snapshot.generation,
                        bytes: BindingBytes(bytes),
                        first_serial: self.serial,
                        second_serial: None,
                        first_effect: self.next_effect_id,
                        second_effect: None,
                        first_done: false,
                        first_ok: false,
                        second_done: false,
                        second_ok: false,
                        confirmed: false,
                        delay_started: None,
                    })
                };
                Ok(())
            }
            _ => Err(SdkError::UnsupportedAction { action: id.into() }),
        }
    }
    /// Follow only the response for this version query; unrelated packets cannot advance it.
    pub(crate) fn ring_receive(
        &mut self,
        frame: &even_protocol::r1::frame::R1Frame,
        generation: u64,
    ) -> Result<()> {
        if let Some(RingFlow::HealthVersion {
            generation: expected,
            serial,
            cmd,
            sub,
        }) = self.ring_flow.as_ref()
            && *expected == generation
            && frame.module == 1
            && frame.cmd == 0
            && frame.sub == 2
            && frame.serial == *serial
            && frame.ack()
        {
            let (cmd, sub) = (*cmd, *sub);
            self.ring_flow = None;
            if frame.ok()
                && let Some(version) = self.ring_state.action.firmware_version.clone()
            {
                self.ring_state.firmware = Some((generation, version.clone()));
                let attempt_id = self.ring_state.action.attempt_id;
                self.ring_state.action.phase = R1ActionPhase::Pending;
                if let Err(error) = self.send_versioned_health_test(cmd, sub, version) {
                    self.fail_r1_action(error.to_string());
                    return Err(error);
                }
                self.ring_state.action.attempt_id = attempt_id;
            }
            return Ok(());
        }
        if let Some(RingFlow::AwaitBindAck {
            generation: expected,
            serial,
            right_generation,
            left_generation,
        }) = self.ring_flow.as_ref()
        {
            if *expected == generation
                && frame.module == 1
                && frame.cmd == 0
                && frame.sub == 10
                && frame.serial == *serial
                && frame.ack()
            {
                let lenses_current = self.links[0].snapshot.generation == *right_generation
                    && self.links[1].snapshot.generation == *left_generation
                    && self.links[0].snapshot.phase == LinkPhase::Ready
                    && self.links[1].snapshot.phase == LinkPhase::Ready;
                self.ring_flow = None;
                if frame.ok() && lenses_current {
                    self.finish_ring_binding();
                } else if !lenses_current {
                    let detail = "G2 lenses changed during R1 binding".to_string();
                    self.ring_state.action.phase = R1ActionPhase::Failed;
                    self.ring_state.action.error = Some(detail.clone());
                    self.ring_state.action.error_code = Some(R1ActionErrorCode::Cancelled);
                    self.error = Some(detail);
                }
            }
            return Ok(());
        }
        let Some(RingFlow::SportVersion {
            generation: expected,
            serial,
            start,
        }) = self.ring_flow.as_ref()
        else {
            return Ok(());
        };
        if *expected != generation
            || frame.module != 1
            || frame.cmd != 0
            || frame.sub != 2
            || frame.serial != *serial
            || !frame.ack()
        {
            return Ok(());
        }
        let start = *start;
        self.ring_flow = None;
        if !frame.ok() {
            return Ok(());
        }
        let Some(version) = self.ring_state.action.firmware_version.clone() else {
            return Ok(());
        };
        self.ring_state.firmware = Some((generation, version.clone()));
        let attempt_id = self.ring_state.action.attempt_id;
        self.ring_state.action.phase = R1ActionPhase::Pending;
        if let Err(error) = self.sport_for_version(start, &version) {
            self.fail_r1_action(error.to_string());
            return Err(error);
        }
        self.ring_state.action.attempt_id = attempt_id;
        Ok(())
    }
    fn sport_for_version(&mut self, start: bool, version: &str) -> Result<()> {
        if matches!(version, "2.5.0.0005" | "2.5.1.0007") {
            let detail = format!(
                "R1 sport command is unsupported by the Example for firmware {version}; no acknowledgement was observed in firmware emulation"
            );
            let attempt_id = self
                .ring_state
                .action
                .attempt_id
                .checked_add(1)
                .ok_or_else(|| SdkError::InvalidState {
                    detail: "R1 action identifier exhausted".into(),
                })?;
            self.ring_state.action = R1ActionStatus {
                attempt_id,
                generation: self.links[2].snapshot.generation,
                module: 3,
                cmd: 7,
                sub: if start { 0 } else { 1 },
                phase: R1ActionPhase::Failed,
                error: Some(detail.clone()),
                error_code: Some(R1ActionErrorCode::Unsupported),
                ..Default::default()
            };
            self.links[2].snapshot.error = Some(detail.clone());
            self.error = Some(detail);
            return Ok(());
        }
        self.send_r1_action(3, 7, if start { 0 } else { 1 }, vec![], 0)
    }
    pub(crate) fn ring_write_finished(
        &mut self,
        id: u64,
        generation: u64,
        error: Option<&str>,
    ) -> bool {
        let hardware = matches!(self.ring_flow.as_ref(), Some(RingFlow::HardwareBind { generation: expected, first_effect, second_effect, .. }) if *expected == generation && (id == *first_effect || Some(id) == *second_effect));
        if hardware {
            let Some(RingFlow::HardwareBind {
                generation,
                right_generation,
                left_generation,
                bytes,
                first_serial,
                second_serial,
                first_effect,
                second_effect,
                mut first_done,
                mut first_ok,
                mut second_done,
                mut second_ok,
                confirmed,
                delay_started,
            }) = self.ring_flow.take()
            else {
                unreachable!()
            };
            if id == first_effect {
                first_done = true;
                first_ok = error.is_none();
            } else {
                second_done = true;
                second_ok = error.is_none();
            }
            if second_done {
                self.links[2].pending = None;
                self.links[2].pending_since_ms = None;
                if confirmed && self.binding_lenses_current(right_generation, left_generation) {
                    self.finish_ring_binding();
                    self.ring_state.action.phase = R1ActionPhase::Succeeded;
                    self.ring_state.action.error = None;
                    self.ring_state.action.error_code = None;
                } else if (first_ok || second_ok)
                    && self.binding_lenses_current(right_generation, left_generation)
                {
                    self.ring_state.action.phase = R1ActionPhase::Submitted;
                    self.ring_state.action.error = None;
                    self.ring_state.action.error_code = None;
                    self.ring_state.hardware_confirmation = Some(HardwareConfirmation {
                        generation,
                        right_generation,
                        left_generation,
                        first_serial,
                        second_serial,
                        started: None,
                    });
                } else {
                    self.ring_state.action.phase = R1ActionPhase::Failed;
                    self.ring_state.action.error = Some(
                        if first_ok || second_ok {
                            "G2 lenses changed during R1 binding"
                        } else {
                            "Both R1 binding writes failed"
                        }
                        .into(),
                    );
                    self.ring_state.action.error_code = Some(R1ActionErrorCode::Transport);
                }
            } else {
                self.ring_flow = Some(RingFlow::HardwareBind {
                    generation,
                    right_generation,
                    left_generation,
                    bytes,
                    first_serial,
                    second_serial,
                    first_effect,
                    second_effect,
                    first_done,
                    first_ok,
                    second_done,
                    second_ok,
                    confirmed,
                    delay_started,
                });
            }
            return true;
        }
        if let Some(RingFlow::HealthWrite {
            generation: expected,
            effect_id,
            history,
            ..
        }) = self.ring_flow.as_ref()
            && *expected == generation
            && *effect_id == id
        {
            let history = *history;
            self.ring_flow = None;
            if history {
                if let Err(err) = self.advance_r1_history(error.map(str::to_owned)) {
                    self.fail_r1_action(err.to_string());
                }
            } else if let Some(error) = error {
                self.fail_r1_action_with_code(error.to_owned(), R1ActionErrorCode::Transport);
            } else {
                self.ring_state.action.phase = R1ActionPhase::Succeeded;
                self.ring_state.action.error = None;
                self.ring_state.action.error_code = None;
            }
            return true;
        }
        if let Some(RingFlow::AfterWrite {
            effect_id,
            generation: g,
            started,
            ..
        }) = self.ring_flow.as_mut()
            && *effect_id == id
            && *g == generation
        {
            if error.is_some() {
                self.ring_flow = None
            } else {
                *effect_id = 0;
                *started = None
            }
        }
        false
    }
    pub(crate) fn ring_deadline(&self, now: i64) -> Option<i64> {
        let confirmation = self
            .ring_state
            .hardware_confirmation
            .as_ref()
            .map(|confirm| after(confirm.started, RING_REPLY_MS, now));
        let flow = self.ring_flow.as_ref().and_then(|flow| match flow {
            RingFlow::HardwareBind {
                first_done: true,
                second_effect: None,
                delay_started,
                ..
            } => Some(after(*delay_started, RING_WRITE_GAP_MS, now)),
            RingFlow::HealthWrite { started, .. }
            | RingFlow::UnpairRingBond { started, .. }
            | RingFlow::UnpairGlassesBond { started, .. } => {
                Some(after(*started, RING_REPLY_MS, now))
            }
            RingFlow::AfterWrite {
                effect_id: 0,
                started,
                ..
            } => Some(after(*started, RING_WRITE_GAP_MS, now)),
            _ => None,
        });
        confirmation.into_iter().chain(flow).min()
    }
    pub(crate) fn ring_tick(&mut self, now: i64) -> Result<()> {
        if let Some(confirm) = self.ring_state.hardware_confirmation.as_mut() {
            let started = confirm.started.get_or_insert(now);
            if now < *started {
                *started = now;
            }
            let started = *started;
            if now.saturating_sub(started) >= RING_REPLY_MS
                || self.links[2].snapshot.generation != confirm.generation
            {
                self.ring_state.hardware_confirmation = None;
            }
        }
        if let Some(RingFlow::HardwareBind {
            generation,
            right_generation,
            left_generation,
            first_done,
            second_effect,
            ..
        }) = self.ring_flow.as_ref()
        {
            if *generation != self.links[2].snapshot.generation
                || self.links[2].snapshot.phase != LinkPhase::Ready
                || !self.binding_lenses_current(*right_generation, *left_generation)
                || self.links[2].pending.is_none()
            {
                self.expire_hardware_bind("R1 binding cancelled because a link changed");
                return Ok(());
            }
            if *first_done && second_effect.is_none() {
                let Some(RingFlow::HardwareBind { delay_started, .. }) = self.ring_flow.as_mut()
                else {
                    unreachable!()
                };
                let started = delay_started.get_or_insert(now);
                if now < *started {
                    *started = now;
                }
                let started = *started;
                if now.saturating_sub(started) >= RING_WRITE_GAP_MS {
                    let Some(RingFlow::HardwareBind { bytes, .. }) = self.ring_flow.as_ref() else {
                        unreachable!()
                    };
                    let payload = bytes.0.clone();
                    self.write_r1(1, 0, 10, payload, 0, false)?;
                    let effect = self.next_effect_id;
                    let serial = self.serial;
                    if let Some(RingFlow::HardwareBind {
                        second_effect,
                        second_serial,
                        ..
                    }) = self.ring_flow.as_mut()
                    {
                        *second_effect = Some(effect);
                        *second_serial = Some(serial);
                    }
                }
            }
            return Ok(());
        }
        if let Some(RingFlow::HealthWrite {
            generation,
            effect_id,
            history,
            started,
        }) = self.ring_flow.as_mut()
        {
            if *generation != self.links[2].snapshot.generation
                || self.links[2].snapshot.phase != LinkPhase::Ready
            {
                self.cancel_r1_action();
            } else if now.saturating_sub(*started.get_or_insert(now)) >= RING_REPLY_MS {
                let (effect_id, history) = (*effect_id, *history);
                self.pending_writes.remove(&effect_id);
                self.effects.retain(|effect| effect.effect_id != effect_id);
                self.ring_flow = None;
                let error = "Timed out waiting for R1 transport write".to_string();
                if history {
                    self.advance_r1_history(Some(error))?;
                } else {
                    self.fail_r1_action_with_code(error, R1ActionErrorCode::Transport);
                }
            }
            return Ok(());
        }
        if let Some(RingFlow::RetryBindG2 {
            generation,
            arguments,
            ..
        }) = self.ring_flow.as_ref()
        {
            if *generation != self.links[0].snapshot.generation {
                self.ring_flow = None;
            } else if self.links[0].pending.is_none() {
                let arguments = arguments.clone();
                self.ring_flow = None;
                if let Err(error) =
                    self.ring_action("action.console.ring-bind-to-glasses", &arguments)
                {
                    self.error = Some(error.to_string());
                }
            }
            return Ok(());
        }
        let is_ring_unbond = matches!(self.ring_flow, Some(RingFlow::UnpairRingBond { .. }));
        if let Some(
            RingFlow::UnpairRingBond {
                generation,
                started,
            }
            | RingFlow::UnpairGlassesBond {
                generation,
                started,
            },
        ) = self.ring_flow.as_mut()
        {
            let role = if is_ring_unbond {
                DeviceRole::R1
            } else {
                DeviceRole::G2Right
            };
            let expected = *generation;
            let first = *started.get_or_insert(now);
            if now < first {
                *started = Some(now);
            } else if now.saturating_sub(first) >= RING_REPLY_MS {
                self.ring_unbond_finished(role, expected)?;
            }
            return Ok(());
        }
        if let Some(RingFlow::UnpairRingG2 { generation, .. }) = self.ring_flow.as_ref() {
            if *generation != self.links[0].snapshot.generation || self.links[0].pending.is_none() {
                self.finish_unpair_ring();
            }
            return Ok(());
        }
        if let Some(RingFlow::UnpairGlassesG2 { generation, .. }) = self.ring_flow.as_ref() {
            if *generation != self.links[0].snapshot.generation || self.links[0].pending.is_none() {
                self.ring_flow = None;
            }
            return Ok(());
        }
        if let Some(RingFlow::AwaitBindAck { generation, .. }) = &self.ring_flow {
            if *generation != self.links[2].snapshot.generation
                || self.links[2].snapshot.phase != LinkPhase::Ready
                || self.links[2].pending.is_none()
            {
                self.ring_flow = None;
            }
            return Ok(());
        }
        if let Some(
            RingFlow::SportVersion { generation, .. } | RingFlow::HealthVersion { generation, .. },
        ) = &self.ring_flow
        {
            if *generation != self.links[2].snapshot.generation
                || self.links[2].snapshot.phase != LinkPhase::Ready
                || self.links[2].pending.is_none()
            {
                self.ring_flow = None;
            }
            return Ok(());
        }
        let Some(RingFlow::AfterWrite {
            effect_id,
            generation,
            started,
            ..
        }) = self.ring_flow.as_mut()
        else {
            return Ok(());
        };
        if *generation != self.links[2].snapshot.generation
            || self.links[2].snapshot.phase != LinkPhase::Ready
        {
            self.ring_flow = None;
            return Ok(());
        }
        if *effect_id != 0 {
            return Ok(());
        }
        let start = *started.get_or_insert(now);
        if now < start {
            *started = Some(now);
            return Ok(());
        }
        if now.saturating_sub(start) < RING_WRITE_GAP_MS {
            return Ok(());
        }
        let Some(RingFlow::AfterWrite { next, .. }) = self.ring_flow.take() else {
            return Ok(());
        };
        match next {
            Next::Config2 => self.write_r1(1, 0, 15, vec![], 0, false),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_is_strict_and_little_endian() {
        assert_eq!(mac("02:45:76:00:01:01"), Some(vec![1, 1, 0, 0x76, 0x45, 2]));
        assert_eq!(mac("024576000101"), Some(vec![1, 1, 0, 0x76, 0x45, 2]));
        assert!(mac("UUID-123").is_none());
        assert!(mac("01:02:03:04:05:123").is_none());
    }
    #[test]
    fn modeled_binding_requires_explicit_transport_capability_before_connecting() {
        let s = crate::CompanionSession::new();
        let args = r#"{"modeled":true}"#;
        s.set_modeled_ring_binding_supported(false).unwrap();
        assert!(
            s.perform_action("action.devices.start-offline-pairing".into(), args.into())
                .is_err()
        );
        assert!(s.drain_effects().is_empty());
        s.set_modeled_ring_binding_supported(true).unwrap();
        s.perform_action("action.devices.start-offline-pairing".into(), args.into())
            .unwrap();
        assert_eq!(s.drain_effects()[0].kind, crate::EffectKind::StartScan);
        s.connect(DeviceRole::G2Right, "peer".into()).unwrap();
        s.set_modeled_ring_binding_supported(false).unwrap();
    }
    #[test]
    fn unsupported_modeled_binding_and_unbonded_hardware_send_no_frames() {
        let s = ready();
        s.inner.lock().unwrap().modeled_ring_binding_supported = Some(false);
        let addresses =
            r#"{"modeled":true,"rightMac":"02:45:76:00:02:01","leftMac":"02:45:76:00:02:02"}"#;
        assert!(
            s.perform_action(
                "action.console.ring-bind-to-glasses".into(),
                addresses.into()
            )
            .is_err()
        );
        assert!(s.drain_effects().is_empty());
        let hardware = r#"{"rightMac":"02:45:76:00:02:01","leftMac":"02:45:76:00:02:02"}"#;
        assert!(
            s.perform_action(
                "action.console.ring-bind-to-glasses".into(),
                hardware.into()
            )
            .is_err()
        );
        assert!(s.drain_effects().is_empty());
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
    }
    #[test]
    fn unknown_modeled_capability_can_scan_but_never_sends_binding() {
        let s = ready();
        s.inner.lock().unwrap().modeled_ring_binding_supported = None;
        s.perform_action(
            "action.devices.start-offline-pairing".into(),
            r#"{"modeled":true}"#.into(),
        )
        .unwrap();
        s.drain_effects();
        s.tick(100).unwrap();
        assert!(
            s.drain_effects()
                .iter()
                .all(|effect| effect.kind != crate::EffectKind::Write)
        );
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Partial
        );
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
    }
    #[test]
    fn withdrawing_capability_cancels_queued_and_in_flight_modeled_binding() {
        for drain_first in [false, true] {
            let s = ready();
            let args =
                r#"{"modeled":true,"rightMac":"02:45:76:00:02:01","leftMac":"02:45:76:00:02:02"}"#;
            s.perform_action("action.console.ring-bind-to-glasses".into(), args.into())
                .unwrap();
            let before = s.inner.lock().unwrap().effects.last().unwrap().clone();
            let request = ring_frame(&before);
            if drain_first {
                s.drain_effects();
            }
            s.set_modeled_ring_binding_supported(false).unwrap();
            assert!(s.drain_effects().is_empty());
            let ack =
                even_protocol::r1::frame::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
            s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 1)
                .unwrap();
            assert!(!s.snapshot().ring_ownership.linked_to_glasses);
            assert_eq!(s.snapshot().r1_action.phase, crate::R1ActionPhase::Failed);
        }
    }
    #[test]
    fn retrying_the_bind_without_a_ring_is_logged_and_sends_nothing() {
        let s = ready();
        s.inner.lock().unwrap().links[2].snapshot.phase = LinkPhase::Idle;
        let error = s
            .perform_action("action.glassapps.g2-retry-ring-bind".into(), "{}".into())
            .unwrap_err();
        assert!(error.to_string().contains("R1 is not connected"));
        let entry = s.session_log().pop().unwrap();
        assert_eq!(
            (entry.role, entry.summary.as_str()),
            (DeviceRole::R1, "R1 is not connected")
        );
        assert_eq!(s.snapshot().r1_action.phase, crate::R1ActionPhase::Idle);
        assert!(s.drain_effects().is_empty());
    }
    #[test]
    fn hardware_binding_without_bond_control_explains_uuid_identifiers() {
        for (id, explained) in [
            ("eab9d134-63a4-4b5c-a750-859f75d5d543", true),
            ("02:45:76:00:02:01", false),
        ] {
            let s = ready();
            for link in &mut s.inner.lock().unwrap().links {
                link.snapshot.device_id = id.into();
            }
            let error = s
                .perform_action("action.console.ring-bind-to-glasses".into(), "{}".into())
                .unwrap_err()
                .to_string();
            assert_eq!(error.contains("UUID"), explained, "{error}");
            assert_eq!(error.contains("OS bond"), !explained, "{error}");
            assert!(s.drain_effects().is_empty());
        }
    }
    #[test]
    fn hardware_binding_rejects_uuid_identifiers_even_when_bonded() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.bond_supported = true;
            state.links[2].snapshot.bond_state = crate::BondState::Bonded;
        }
        let args =
            r#"{"rightMac":"eab9d134-63a4-4b5c-a750-859f75d5d543","leftMac":"02:45:76:00:02:02"}"#;
        assert!(
            s.perform_action("action.console.ring-bind-to-glasses".into(), args.into())
                .is_err()
        );
        assert!(s.drain_effects().is_empty());
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
    }
    fn ready() -> crate::CompanionSession {
        let session = crate::CompanionSession::new();
        session.set_modeled_ring_binding_supported(true).unwrap();
        {
            let mut s = session.inner.lock().unwrap();
            for l in &mut s.links {
                l.snapshot.phase = LinkPhase::Ready;
                l.snapshot.generation = 5;
                l.snapshot.mtu = 247;
            }
        }
        session
    }
    fn ring_frame(effect: &crate::TransportEffect) -> even_protocol::r1::frame::R1Frame {
        even_protocol::r1::frame::decode_frame_struct(&effect.data, None, true, true).unwrap()
    }
    #[test]
    fn config_read_waits_for_write_completion_and_settle() {
        let s = ready();
        s.perform_action("action.console.ring-read-config".into(), "{}".into())
            .unwrap();
        let first = s.drain_effects().pop().unwrap();
        assert_eq!(ring_frame(&first).sub, 14);
        s.report_effect_result(first.effect_id, 4, None).unwrap();
        s.tick(1000).unwrap();
        assert!(s.drain_effects().is_empty());
        s.report_effect_result(first.effect_id, 5, None).unwrap();
        s.tick(1010).unwrap();
        s.tick(1099).unwrap();
        assert!(s.drain_effects().is_empty());
        s.tick(1100).unwrap();
        let second = s.drain_effects().pop().unwrap();
        assert_eq!(ring_frame(&second).sub, 15);
        s.report_effect_result(first.effect_id, 5, None).unwrap();
        s.tick(1500).unwrap();
        assert!(s.drain_effects().is_empty());
    }
    #[test]
    fn modeled_binding_and_manual_key_match_the_original_wire() {
        let s = ready();
        let payload = serde_json::json!({"modeled":true,"rightMac":"02:45:76:00:01:01","leftMac":"02:45:76:00:01:02"});
        s.perform_action(
            "action.console.ring-bind-to-glasses".into(),
            payload.to_string(),
        )
        .unwrap();
        let binding = ring_frame(&s.drain_effects().pop().unwrap());
        assert_eq!(
            (binding.module, binding.cmd, binding.sub, binding.status),
            (1, 0, 10, 0)
        );
        assert_eq!(
            binding.payload,
            vec![1, 1, 0, 0x76, 0x45, 2, 2, 1, 0, 0x76, 0x45, 2]
        );
        let s = ready();
        assert!(
            s.perform_action(
                "action.glassapps.ring-set-go-more-pkey".into(),
                "{\"pkey\":\"bad\"}".into()
            )
            .is_err()
        );
        let key = "a".repeat(64);
        s.perform_action(
            "action.glassapps.ring-set-go-more-pkey".into(),
            serde_json::json!({"pkey":key}).to_string(),
        )
        .unwrap();
        let frame = ring_frame(&s.drain_effects().pop().unwrap());
        assert_eq!(
            (frame.module, frame.cmd, frame.sub, frame.status),
            (1, 0, 12, 2)
        );
        assert_eq!(frame.payload[0], 64);
        assert_eq!(&frame.payload[1..], key.as_bytes());
    }
    #[test]
    fn hardware_binding_requires_capability_and_two_valid_lens_addresses() {
        let s = ready();
        let payload =
            serde_json::json!({"rightMac":"02:45:76:00:01:01","leftMac":"02:45:76:00:01:02"});
        assert!(
            s.perform_action(
                "action.console.ring-bind-to-glasses".into(),
                payload.to_string()
            )
            .is_err()
        );
        s.inner.lock().unwrap().bond_supported = true;
        let error = s
            .perform_action(
                "action.console.ring-bind-to-glasses".into(),
                payload.to_string(),
            )
            .unwrap_err();
        assert!(error.to_string().contains("OS bond"));
        assert!(s.drain_effects().is_empty());
        s.inner.lock().unwrap().links[2].snapshot.bond_state = crate::BondState::Bonded;
        let missing_left = serde_json::json!({"rightMac":"02:45:76:00:01:01"});
        let error = s
            .perform_action(
                "action.console.ring-bind-to-glasses".into(),
                missing_left.to_string(),
            )
            .unwrap_err();
        assert!(error.to_string().contains("left lens MAC"));
        assert!(s.drain_effects().is_empty());
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        s.perform_action(
            "action.console.ring-bind-to-glasses".into(),
            payload.to_string(),
        )
        .unwrap();
        let first = s.drain_effects().pop().unwrap();
        assert_eq!(
            ring_frame(&first).payload,
            [1, 1, 0, 0x76, 0x45, 2, 2, 1, 0, 0x76, 0x45, 2]
        );
        s.report_effect_result(first.effect_id, 5, None).unwrap();
        s.tick(10).unwrap();
        s.tick(99).unwrap();
        assert!(s.drain_effects().is_empty());
        s.tick(100).unwrap();
        let second = s.drain_effects().pop().unwrap();
        assert_eq!(ring_frame(&second).payload, ring_frame(&first).payload);
        assert_ne!(ring_frame(&second).serial, ring_frame(&first).serial);
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        let bindings: Vec<_> = s
            .session_diagnostics()
            .into_iter()
            .filter(|entry| entry.label == "R1_LINK_GLASSES")
            .collect();
        assert!(!bindings.is_empty());
        assert!(bindings.iter().all(|entry| entry.hex == "[redacted]"));
        assert!(!format!("{bindings:?}{:?}", s.session_log()).contains("02:45"));
        let request = ring_frame(&first);
        let ack =
            even_protocol::r1::frame::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
        s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 101)
            .unwrap();
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        s.report_effect_result(second.effect_id, 5, None).unwrap();
        assert!(s.snapshot().ring_ownership.linked_to_glasses);
    }
    #[test]
    fn ring_info_carries_connected_state_reversed_mac_and_name() {
        let s = ready();
        s.perform_action(
            "action.tools.g2-send-ring-info".into(),
            serde_json::json!({"address":"02:45:76:00:01:01","name":"EVEN R1_000101"}).to_string(),
        )
        .unwrap();
        let effect = s.drain_effects().pop().unwrap();
        let frame = crate::g2::parse_frame(&effect.data).unwrap();
        let fields = crate::parse_fields(&frame.payload).unwrap();
        assert_eq!(crate::get_varint(&fields, 1), Some(6));
        let body = crate::get_bytes(&fields, 5).unwrap();
        let ring = crate::parse_fields(body).unwrap();
        assert_eq!(crate::get_varint(&ring, 1), Some(1));
        assert_eq!(
            crate::get_bytes(&ring, 2),
            Some([1, 1, 0, 0x76, 0x45, 2].as_slice())
        );
        assert_eq!(
            crate::get_bytes(&ring, 3),
            Some(b"EVEN R1_000101".as_slice())
        );
        assert!(
            s.perform_action("action.settings.g2-send-ring-info".into(), "{}".into())
                .is_err()
        );
    }
    #[test]
    fn sport_queries_firmware_and_rejects_known_no_ack_versions() {
        for version in ["2.5.0.0005", "2.5.1.0007", "9.0.0.0001"] {
            let s = ready();
            s.perform_action("action.glassapps.r1-health-sport-start".into(), "{}".into())
                .unwrap();
            let query = s.drain_effects().pop().unwrap();
            let request = ring_frame(&query);
            assert_eq!((request.module, request.cmd, request.sub), (1, 0, 2));
            let mut body = version.as_bytes().to_vec();
            body.resize(16, 0);
            let reply =
                even_protocol::r1::frame::encode_ack(&request, &body, 0, "firmware", None).unwrap();
            s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), reply, 100)
                .unwrap();
            let output = s.drain_effects();
            if version.starts_with('2') {
                assert!(output.is_empty());
                assert!(s.snapshot().error.unwrap().contains("unsupported"));
            } else {
                let frame = ring_frame(output.last().unwrap());
                assert_eq!((frame.module, frame.cmd, frame.sub), (3, 7, 0));
            }
        }
    }
    #[test]
    fn ring_info_rejection_is_visible_and_matches_the_request() {
        let s = ready();
        s.perform_action("action.tools.g2-send-ring-info".into(), "{}".into())
            .unwrap();
        let request = s.drain_effects().pop().unwrap();
        let frame = crate::g2::parse_frame(&request.data).unwrap();
        let fields = crate::parse_fields(&frame.payload).unwrap();
        let magic = crate::get_varint(&fields, 2).unwrap() as i64;
        let response = services::devcfg_ring_info(magic, true, &[], "", 0, 2);
        for bytes in crate::g2::encode_frame(&response, 0x80, 0, 247, frame.sync_id, 2, 1) {
            s.receive_notification(DeviceRole::G2Right, 5, crate::G2_NOTIFY.into(), bytes, 20)
                .unwrap();
        }
        assert!(s.snapshot().error.unwrap().contains("rejected (2)"));
        assert!(
            s.perform_action("action.tools.g2-send-ring-info".into(), "{}".into())
                .is_ok()
        );
    }
    #[test]
    fn ownership_is_restored_and_modeled_binding_requires_matching_ack() {
        let s = ready();
        let saved = RingOwnership {
            revision: 3,
            paired_ring_address: Some("02:00:00:00:00:77".into()),
            paired_ring_name: Some("EVEN R1_0077".into()),
            ..Default::default()
        };
        s.restore_ring_ownership(saved.clone()).unwrap();
        assert_eq!(s.snapshot().ring_ownership, saved);
        let args = serde_json::json!({"modeled":true,"rightMac":"02:45:76:00:01:01","leftMac":"02:45:76:00:01:02"});
        s.perform_action(
            "action.console.ring-bind-to-glasses".into(),
            args.to_string(),
        )
        .unwrap();
        let request = ring_frame(&s.drain_effects().pop().unwrap());
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        let stale = even_protocol::r1::frame::encode_ack(
            &request,
            &[0],
            0,
            "firmware",
            Some(request.serial.wrapping_add(1)),
        )
        .unwrap();
        s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), stale, 1)
            .unwrap();
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        let ack =
            even_protocol::r1::frame::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
        s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 2)
            .unwrap();
        assert!(s.snapshot().ring_ownership.linked_to_glasses);
        assert_eq!(s.snapshot().ring_ownership.revision, 4);
    }
    #[test]
    fn offline_pairing_connects_three_roles_and_waits_for_binding_ack() {
        let s = crate::CompanionSession::new();
        s.set_modeled_ring_binding_supported(true).unwrap();
        s.restore_ring_ownership(RingOwnership {
            paired_ring_address: Some("02:45:76:00:01:09".into()),
            paired_ring_name: Some("Previous R1".into()),
            linked_to_glasses: true,
            ..Default::default()
        })
        .unwrap();
        s.set_bond_supported(true).unwrap();
        s.perform_action(
            "action.devices.start-offline-pairing".into(),
            serde_json::json!({"modeled":true}).to_string(),
        )
        .unwrap();
        assert_eq!(s.drain_effects()[0].kind, crate::EffectKind::StartScan);
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Scanning
        );
        for (role, id, name, address) in [
            (
                DeviceRole::G2Right,
                "g2_r",
                "S20_demo_R",
                "02:45:76:00:01:01",
            ),
            (
                DeviceRole::G2Left,
                "g2_l",
                "S20_demo_L",
                "02:45:76:00:01:02",
            ),
            (
                DeviceRole::R1,
                "invalid-dfu",
                "DfuTarg",
                "02:45:76:00:01:04",
            ),
            (DeviceRole::R1, "r1", "EVEN R1_000103", "02:45:76:00:01:03"),
        ] {
            s.report_discovered(role, id.into(), name.into(), -40)
                .unwrap();
            s.report_device_address(role, id.into(), address.into())
                .unwrap();
        }
        s.tick(100).unwrap();
        let effects = s.drain_effects();
        let connect: Vec<_> = effects
            .iter()
            .filter(|e| e.kind == crate::EffectKind::Connect)
            .collect();
        assert_eq!(connect.len(), 3);
        assert!(connect.iter().all(|e| e.device_id != "invalid-dfu"));
        assert!(
            effects
                .iter()
                .any(|e| e.kind == crate::EffectKind::StopScan)
        );
        {
            let mut state = s.inner.lock().unwrap();
            for link in &mut state.links {
                link.snapshot.phase = LinkPhase::Ready;
                link.snapshot.mtu = 247;
            }
            state.links[2].snapshot.bond_state = crate::BondState::Bonded;
        }
        s.tick(200).unwrap();
        let bind = s
            .drain_effects()
            .into_iter()
            .find(|e| e.role == Some(DeviceRole::R1) && e.kind == crate::EffectKind::Write)
            .unwrap();
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Binding
        );
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        assert!(s.snapshot().offline_pairing.r1_bonded);
        let frame = ring_frame(&bind);
        let ack = even_protocol::r1::frame::encode_ack(&frame, &[0], 0, "firmware", None).unwrap();
        s.receive_notification(
            DeviceRole::R1,
            bind.generation,
            crate::R1_NOTIFY.into(),
            ack,
            201,
        )
        .unwrap();
        s.tick(45_100).unwrap();
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Complete
        );
        assert_eq!(
            s.snapshot().offline_pairing.status,
            "Complete: G2 + R1 offline pairing/binding"
        );
        assert!(s.snapshot().ring_ownership.linked_to_glasses);
        assert_eq!(
            s.snapshot().ring_ownership.paired_ring_name.as_deref(),
            Some("EVEN R1_000103")
        );
        assert_eq!(
            s.snapshot().ring_ownership.last_g2_name.as_deref(),
            Some("S20_demo_R")
        );
    }
    #[test]
    fn offline_pairing_cancel_and_timeout_stop_scan() {
        let s = crate::CompanionSession::new();
        s.perform_action("action.devices.start-offline-pairing".into(), "{}".into())
            .unwrap();
        s.drain_effects();
        s.perform_action("action.devices.cancel-offline-pairing".into(), "{}".into())
            .unwrap();
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Cancelled
        );
        assert_eq!(s.snapshot().offline_pairing.status, "Canceled");
        assert_eq!(s.drain_effects()[0].kind, crate::EffectKind::StopScan);
        s.perform_action("action.devices.start-offline-pairing".into(), "{}".into())
            .unwrap();
        s.drain_effects();
        s.tick(1000).unwrap();
        s.tick(46000).unwrap();
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Partial
        );
        assert_eq!(
            s.snapshot().offline_pairing.status,
            "Timed out: no devices found"
        );
        assert!(!s.snapshot().scanning);
        assert_eq!(s.drain_effects()[0].kind, crate::EffectKind::StopScan);
    }
    #[test]
    fn cancellation_after_scan_handoff_prevents_binding_and_timeout() {
        let s = crate::CompanionSession::new();
        s.perform_action("action.devices.start-offline-pairing".into(), "{}".into())
            .unwrap();
        s.drain_effects();
        for (role, id) in [
            (DeviceRole::G2Right, "g2_r"),
            (DeviceRole::G2Left, "g2_l"),
            (DeviceRole::R1, "r1"),
        ] {
            s.report_discovered(role, id.into(), id.into(), -40)
                .unwrap();
        }
        s.tick(100).unwrap();
        let effects = s.drain_effects();
        assert!(
            effects
                .iter()
                .any(|effect| effect.kind == crate::EffectKind::StopScan)
        );
        for id in ["g2_r", "g2_l", "r1"] {
            assert!(effects.iter().any(|effect| {
                effect.kind == crate::EffectKind::Connect && effect.device_id == id
            }));
        }
        s.perform_action("action.devices.cancel-offline-pairing".into(), "{}".into())
            .unwrap();
        {
            let mut state = s.inner.lock().unwrap();
            for link in &mut state.links {
                link.snapshot.phase = LinkPhase::Ready;
                link.snapshot.mtu = 247;
            }
        }
        s.tick(45_100).unwrap();
        assert!(s.drain_effects().iter().all(|effect| {
            effect.kind != crate::EffectKind::Connect && effect.role != Some(DeviceRole::R1)
        }));
        let snapshot = s.snapshot();
        assert!(!snapshot.scanning);
        assert_eq!(
            snapshot.offline_pairing.phase,
            OfflinePairingPhase::Cancelled
        );
        assert_eq!(snapshot.offline_pairing.status, "Canceled");
        assert!(!snapshot.ring_ownership.linked_to_glasses);
    }
    #[test]
    fn offline_pairing_surfaces_a_host_scan_failure_without_waiting_for_timeout() {
        let s = crate::CompanionSession::new();
        s.perform_action("action.devices.start-offline-pairing".into(), "{}".into())
            .unwrap();
        assert_eq!(s.drain_effects()[0].kind, crate::EffectKind::StartScan);
        s.report_scan_failed("Host scan unavailable".into())
            .unwrap();
        s.tick(100).unwrap();
        let snapshot = s.snapshot();
        assert_eq!(snapshot.offline_pairing.phase, OfflinePairingPhase::Failed);
        assert_eq!(snapshot.error.as_deref(), Some("Host scan unavailable"));
        assert!(s.drain_effects().is_empty());
    }
    #[test]
    fn offline_pairing_rebinds_the_same_ring_when_the_glasses_change() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.links[0].snapshot.device_id = "02:45:76:00:02:01".into();
            state.links[1].snapshot.device_id = "02:45:76:00:02:02".into();
            state.links[2].snapshot.device_id = "02:45:76:00:01:01".into();
        }
        s.restore_ring_ownership(RingOwnership {
            paired_ring_address: Some("024576000101".into()),
            last_g2_address: Some("02:45:76:00:02:03".into()),
            linked_to_glasses: true,
            ..Default::default()
        })
        .unwrap();
        s.perform_action(
            "action.devices.start-offline-pairing".into(),
            r#"{"modeled":true}"#.into(),
        )
        .unwrap();
        s.drain_effects();
        s.tick(100).unwrap();
        let snapshot = s.snapshot();
        assert_eq!(snapshot.offline_pairing.phase, OfflinePairingPhase::Binding);
        assert!(!snapshot.ring_ownership.linked_to_glasses);
        assert_eq!(
            snapshot.ring_ownership.paired_ring_address.as_deref(),
            Some("024576000101")
        );
        assert!(s.drain_effects().iter().any(|effect| {
            effect.kind == crate::EffectKind::Write && effect.role == Some(DeviceRole::R1)
        }));
    }
    #[test]
    fn a_device_address_that_arrives_after_the_scan_is_ignored() {
        let s = crate::CompanionSession::new();
        s.report_device_address(DeviceRole::R1, "r1".into(), "02:45:76:00:01:03".into())
            .unwrap();
        let state = s.inner.lock().unwrap();
        assert!(state.ring_state.addresses.is_empty());
    }
    #[test]
    fn offline_pairing_binds_once_the_ring_has_answered_an_earlier_request() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.links[0].snapshot.device_id = "02:45:76:00:02:01".into();
            state.links[1].snapshot.device_id = "02:45:76:00:02:02".into();
            state.links[2].snapshot.device_id = "02:45:76:00:01:01".into();
        }
        s.perform_action(
            "action.devices.start-offline-pairing".into(),
            r#"{"modeled":true}"#.into(),
        )
        .unwrap();
        s.drain_effects();
        s.perform_action("action.console.ring-read-config".into(), "{}".into())
            .unwrap();
        s.tick(100).unwrap();
        let phase = || s.snapshot().offline_pairing.phase;
        assert_eq!(phase(), OfflinePairingPhase::Connecting);
        // The configuration read is two requests, each with its own write and time limit.
        for now in (200..40_000).step_by(100) {
            for effect in s.drain_effects() {
                if effect.kind == crate::EffectKind::Write {
                    s.report_effect_result(effect.effect_id, effect.generation, None)
                        .unwrap();
                }
            }
            s.tick(now).unwrap();
            if phase() != OfflinePairingPhase::Connecting {
                break;
            }
        }
        assert_eq!(phase(), OfflinePairingPhase::Binding);
    }
    #[test]
    fn modeled_binding_without_discovered_lens_addresses_is_rejected_without_writing() {
        let s = ready();
        let error = s
            .perform_action(
                "action.console.ring-bind-to-glasses".into(),
                r#"{"modeled":true}"#.into(),
            )
            .unwrap_err();
        assert!(matches!(error, SdkError::InvalidInput { .. }));
        assert!(error.to_string().contains("right lens MAC"));
        assert!(s.drain_effects().is_empty());
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
    }
    #[test]
    fn modeled_binding_records_only_a_successful_firmware_ack() {
        for (error, expected) in [(0, R1ActionPhase::Succeeded), (1, R1ActionPhase::Failed)] {
            let s = ready();
            s.perform_action(
                "action.console.ring-bind-to-glasses".into(),
                r#"{"modeled":true,"rightMac":"02:45:76:00:02:01","leftMac":"02:45:76:00:02:02"}"#
                    .into(),
            )
            .unwrap();
            let effects = s.drain_effects();
            assert_eq!(effects.len(), 1);
            let request = ring_frame(&effects[0]);
            assert_eq!(
                request.payload,
                [1, 2, 0, 0x76, 0x45, 2, 2, 2, 0, 0x76, 0x45, 2]
            );
            assert!(!s.snapshot().ring_ownership.linked_to_glasses);
            let ack = even_protocol::r1::frame::encode_ack(&request, &[], error, "firmware", None)
                .unwrap();
            s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 1)
                .unwrap();
            let snapshot = s.snapshot();
            assert_eq!(snapshot.r1_action.phase, expected);
            assert_eq!(snapshot.ring_ownership.linked_to_glasses, error == 0);
            assert!(!snapshot.offline_pairing.r1_bonded);
        }
    }
    #[test]
    fn local_unpair_cancels_a_pending_heart_rate_request_before_a_late_reply() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.links[0].snapshot.phase = LinkPhase::Idle;
            state.ring_state.firmware = Some((5, "3.0".into()));
        }
        s.perform_action(
            "action.glassapps.r1-health-heart-rate-test".into(),
            "{}".into(),
        )
        .unwrap();
        let write = s.drain_effects().pop().unwrap();
        let request = ring_frame(&write);
        assert_eq!((request.module, request.cmd, request.sub), (2, 1, 4));
        assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Pending);
        s.perform_action("action.tools.g2-unpair-ring".into(), "{}".into())
            .unwrap();
        let disconnect = s.drain_effects().pop().unwrap();
        assert_eq!(disconnect.kind, crate::EffectKind::Disconnect);
        assert_eq!(disconnect.role, Some(DeviceRole::R1));
        let ack = even_protocol::r1::frame::encode_ack(&request, &[], 0, "firmware", None).unwrap();
        s.receive_notification(
            DeviceRole::R1,
            write.generation,
            crate::R1_NOTIFY.into(),
            ack,
            1,
        )
        .unwrap();
        let action = s.snapshot().r1_action;
        assert_eq!(action.phase, R1ActionPhase::Cancelled);
        assert_eq!(action.error.as_deref(), Some("R1 disconnected"));
    }
    #[test]
    fn explicit_ring_time_sync_uses_the_supplied_epoch_and_whole_hours() {
        let s = ready();
        s.set_clock(1_794_971_045, 540).unwrap();
        s.perform_action("action.console.ring-time-sync".into(), "{}".into())
            .unwrap();
        let writes = s.drain_effects();
        assert_eq!(writes.len(), 1);
        let request = ring_frame(&writes[0]);
        assert_eq!(
            (request.module, request.cmd, request.sub, request.serial),
            (1, 0, 5, 1)
        );
        assert_eq!(&request.payload[..2], &[9, 0]);
        assert_eq!(&request.payload[2..6], &1_794_971_045_u32.to_le_bytes());
        assert_eq!(s.snapshot().links[2].phase, LinkPhase::SyncingTime);
        let ack = even_protocol::r1::frame::encode_ack(&request, &[], 0, "firmware", None).unwrap();
        s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 1)
            .unwrap();
        assert_eq!(s.snapshot().links[2].phase, LinkPhase::Ready);
        assert!(s.snapshot().links[2].time_synced);
    }
    #[test]
    fn failed_pair_reports_the_ring_status_and_blocks_explicit_time_sync() {
        let s = ready();
        s.inner.lock().unwrap().links[2].transport_open = true;
        s.retry_r1_pair(5).unwrap();
        let request = ring_frame(&s.drain_effects().pop().unwrap());
        assert_eq!((request.module, request.cmd, request.sub), (1, 0, 8));
        let rejection =
            even_protocol::r1::frame::encode_ack(&request, &[], 1, "firmware", None).unwrap();
        s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), rejection, 1)
            .unwrap();
        let snapshot = s.snapshot();
        assert_eq!(snapshot.links[2].phase, LinkPhase::Failed);
        assert_eq!(
            snapshot.links[2].error.as_deref(),
            Some("R1 rejected command status 0x07")
        );
        assert!(
            s.perform_action("action.console.ring-time-sync".into(), "{}".into())
                .is_err()
        );
        assert!(s.drain_effects().is_empty());
    }
    #[test]
    fn out_of_range_ring_clock_does_not_write_or_block_a_glasses_heartbeat() {
        let s = ready();
        s.set_clock(u32::MAX as i64 + 1, 540).unwrap();
        assert!(matches!(
            s.perform_action("action.console.ring-time-sync".into(), "{}".into()),
            Err(crate::SdkError::InvalidInput { .. })
        ));
        assert!(s.drain_effects().is_empty());
        s.perform_action("action.console.g2-send-heartbeat-now".into(), "{}".into())
            .unwrap();
        let writes = s.drain_effects();
        assert_eq!(writes.len(), 1);
        let frame = crate::g2::parse_frame(&writes[0].data).unwrap();
        let fields = crate::parse_fields(&frame.payload).unwrap();
        assert_eq!(crate::get_varint(&fields, 1), Some(14));
        assert_eq!(crate::get_bytes(&fields, 13), Some([].as_slice()));
    }
    fn reply_unpair(
        s: &crate::CompanionSession,
        write: &crate::TransportEffect,
        dev: i64,
        result: i64,
    ) {
        let f = crate::g2::parse_frame(&write.data).unwrap();
        let fields = crate::parse_fields(&f.payload).unwrap();
        let magic = crate::get_varint(&fields, 2).unwrap();
        let payload = services::devcfg_unpair(magic as i64, dev, &[], result);
        for bytes in crate::g2::encode_frame(&payload, 0x80, 0, 247, f.sync_id, 2, 1) {
            s.receive_notification(DeviceRole::G2Right, 5, crate::G2_NOTIFY.into(), bytes, 20)
                .unwrap();
        }
    }
    #[test]
    fn ring_unpair_waits_for_unbond_and_g2_reply_before_disconnect() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.bond_supported = true;
            state.links[2].snapshot.device_id = "02:45:76:00:01:01".into();
        }
        s.restore_ring_ownership(RingOwnership {
            revision: 2,
            paired_ring_address: Some("02:45:76:00:01:09".into()),
            paired_ring_name: Some("R1".into()),
            linked_to_glasses: true,
            ..Default::default()
        })
        .unwrap();
        s.perform_action("action.devices.start-offline-pairing".into(), "{}".into())
            .unwrap();
        s.drain_effects();
        s.perform_action("action.settings.ring-unpair".into(), "{}".into())
            .unwrap();
        let unbond = s.drain_effects().pop().unwrap();
        assert_eq!(unbond.kind, crate::EffectKind::Unbond);
        assert_eq!(unbond.device_id, "02:45:76:00:01:01");
        s.report_unbonded(DeviceRole::R1, 4, None).unwrap();
        assert!(s.drain_effects().is_empty());
        s.report_unbonded(DeviceRole::R1, 5, None).unwrap();
        let effects = s.drain_effects();
        assert!(
            effects
                .iter()
                .any(|effect| effect.kind == crate::EffectKind::StopScan)
        );
        let write = effects
            .iter()
            .find(|effect| effect.kind == crate::EffectKind::Write)
            .unwrap();
        assert_eq!(write.role, Some(DeviceRole::G2Right));
        let f = crate::g2::parse_frame(&write.data).unwrap();
        let fields = crate::parse_fields(&f.payload).unwrap();
        assert_eq!(crate::get_varint(&fields, 1), Some(9));
        let body = crate::parse_fields(crate::get_bytes(&fields, 8).unwrap()).unwrap();
        assert_eq!(crate::get_varint(&body, 1).unwrap_or(0), 0);
        assert_eq!(
            crate::get_bytes(&body, 2),
            Some([1, 1, 0, 0x76, 0x45, 2].as_slice())
        );
        assert!(!s.snapshot().ring_ownership.linked_to_glasses);
        assert_eq!(s.snapshot().ring_ownership.revision, 3);
        assert!(s.snapshot().ring_ownership.paired_ring_address.is_none());
        assert!(s.snapshot().ring_ownership.paired_ring_name.is_none());
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Cancelled
        );
        assert_eq!(s.snapshot().offline_pairing.status, "Canceled");
        assert!(!s.snapshot().offline_pairing.r1_bonded);
        assert_eq!(s.snapshot().links[2].phase, LinkPhase::Ready);
        reply_unpair(&s, write, 0, 0);
        let disconnect = s.drain_effects().pop().unwrap();
        assert_eq!(disconnect.kind, crate::EffectKind::Disconnect);
        assert_eq!(s.snapshot().links[2].phase, LinkPhase::Idle);
        assert_eq!(labels(&s, "R1_UNPAIR"), ["R1_UNPAIR", "R1_UNPAIR_BOND"]);

        // Without glasses or a bond there is nothing to send, only the entry.
        let alone = crate::CompanionSession::new();
        alone
            .perform_action("action.tools.g2-unpair-ring".into(), "{}".into())
            .unwrap();
        assert!(alone.drain_effects().is_empty());
        assert_eq!(labels(&alone, "R1_UNPAIR"), ["R1_UNPAIR"]);
    }
    fn labels(s: &crate::CompanionSession, prefix: &str) -> Vec<String> {
        let log = s.session_log().into_iter().map(|entry| entry.label);
        log.filter(|label| label.starts_with(prefix)).collect()
    }
    #[test]
    fn glasses_unpair_clears_only_glasses_ownership_after_success() {
        let s = ready();
        {
            let mut state = s.inner.lock().unwrap();
            state.bond_supported = true;
            state.links[0].snapshot.device_id = "02:45:76:00:01:01".into();
        }
        s.restore_ring_ownership(RingOwnership {
            revision: 1,
            paired_ring_address: Some("02:00:00:00:00:77".into()),
            paired_ring_name: Some("EVEN R1_0077".into()),
            linked_to_glasses: true,
            last_g2_address: Some("02:45:76:00:01:01".into()),
            last_g2_name: Some("Old G2".into()),
        })
        .unwrap();
        s.perform_action("action.settings.g2-unpair-glasses".into(), "{}".into())
            .unwrap();
        let write = s.drain_effects().pop().unwrap();
        let f = crate::g2::parse_frame(&write.data).unwrap();
        let fields = crate::parse_fields(&f.payload).unwrap();
        assert_eq!(crate::get_varint(&fields, 1), Some(9));
        let body = crate::parse_fields(crate::get_bytes(&fields, 8).unwrap()).unwrap();
        assert_eq!(crate::get_varint(&body, 1), Some(1));
        assert!(crate::get_bytes(&body, 2).is_none());
        assert!(s.snapshot().ring_ownership.last_g2_address.is_some());
        reply_unpair(&s, &write, 1, 0);
        let owner = s.snapshot().ring_ownership;
        assert!(owner.last_g2_address.is_none());
        assert!(owner.last_g2_name.is_none());
        assert_eq!(
            owner.paired_ring_address.as_deref(),
            Some("02:00:00:00:00:77")
        );
        assert_eq!(owner.paired_ring_name.as_deref(), Some("EVEN R1_0077"));
        assert!(owner.linked_to_glasses);
        assert_eq!(owner.revision, 2);
        assert_eq!(
            s.snapshot().offline_pairing.phase,
            OfflinePairingPhase::Idle
        );
        let effect = s.drain_effects().pop().unwrap();
        assert_eq!(effect.kind, crate::EffectKind::Unbond);
        assert_eq!(effect.role, Some(DeviceRole::G2Right));
        assert_eq!(effect.device_id, "02:45:76:00:01:01");
        s.report_unbonded(DeviceRole::G2Right, 5, None).unwrap();
        assert_eq!(
            labels(&s, "G2_UNPAIR"),
            ["G2_UNPAIR_SENT", "G2_UNPAIR_BOND"]
        );
    }
    #[test]
    fn binding_ack_is_not_accepted_after_either_lens_generation_changes() {
        for index in [0, 1] {
            let s = ready();
            let args = serde_json::json!({"modeled":true,"rightMac":"02:45:76:00:01:01","leftMac":"02:45:76:00:01:02"});
            s.perform_action(
                "action.console.ring-bind-to-glasses".into(),
                args.to_string(),
            )
            .unwrap();
            let request = ring_frame(&s.drain_effects().pop().unwrap());
            s.inner.lock().unwrap().links[index].snapshot.generation += 1;
            let ack =
                even_protocol::r1::frame::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
            s.receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 2)
                .unwrap();
            assert!(!s.snapshot().ring_ownership.linked_to_glasses);
            assert_eq!(s.snapshot().r1_action.phase, R1ActionPhase::Failed);
            assert!(
                s.snapshot()
                    .error
                    .unwrap()
                    .contains("changed during R1 binding")
            );
        }
    }
    #[test]
    fn retry_binding_waits_for_ring_info_and_attempts_binding_after_a_rejection() {
        for code in [0, 2] {
            let s = ready();
            let args = serde_json::json!({"modeled":true,"rightMac":"02:45:76:00:01:01","leftMac":"02:45:76:00:01:02"});
            s.perform_action(
                "action.glassapps.g2-retry-ring-bind".into(),
                args.to_string(),
            )
            .unwrap();
            let request = s.drain_effects().pop().unwrap();
            assert_eq!(request.role, Some(DeviceRole::G2Right));
            let frame = crate::g2::parse_frame(&request.data).unwrap();
            let fields = crate::parse_fields(&frame.payload).unwrap();
            let magic = crate::get_varint(&fields, 2).unwrap();
            let response = services::devcfg_ring_info(magic as i64, true, &[], "", 0, code);
            for b in crate::g2::encode_frame(&response, 0x80, 0, 247, frame.sync_id, 2, 1) {
                s.receive_notification(DeviceRole::G2Right, 5, crate::G2_NOTIFY.into(), b, 1)
                    .unwrap();
            }
            let bind = s.drain_effects().pop().unwrap();
            assert_eq!(bind.role, Some(DeviceRole::R1));
            assert_eq!(ring_frame(&bind).sub, 10);
            if code != 0 {
                assert!(s.snapshot().error.unwrap().contains("ring info rejected"));
            }
        }
    }
}

#[cfg(test)]
#[path = "ring/health_vectors.rs"]
mod health_vectors;
