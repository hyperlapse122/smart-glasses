//! Platform-independent session state and transport effects for the Even G2 and R1.
//! Native clients execute the effects and return the corresponding results.
use even_protocol::{
    g2::frame::{self as g2, G2Reassembler},
    r1::frame as r1,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

mod action_progress;
pub mod connection;
mod console_transport;
pub mod dashboard;
mod deadline;
pub mod device_settings;
pub mod efs_transfer;
pub mod even_ai;
pub mod firmware;
mod g2_device_auth;
mod glass_apps;
pub mod gomore;
pub mod health_history;
pub mod hub;
mod lc3;
pub use lc3::{AudioError, Lc3Decoder, MicrophonePacket};
pub mod mock;
pub mod navigation;
mod notes;
mod notifications;
pub mod r1_dfu;
mod redaction;
mod ring;
mod session_diagnostics;
mod session_report;
pub mod storage;
pub use action_progress::{ActionPhase, ActionProgress};
pub use g2_device_auth::{G2DeviceAuthReply, decode_g2_device_auth, g2_device_auth_frames};
pub use redaction::{redact_firmware_text, redact_text, redact_url_for_display};
pub use session_diagnostics::{SessionDiagnostic, SessionLogEntry};
pub use session_report::{
    BluetoothStatus, DiscoveredGattService, LinkReport, OperationStatus, SessionOperations,
    SessionReport, TransportBackend, TransportEnvironment,
};
mod traffic;
pub use traffic::{
    log_payload_as_utf8, parse_console_hex, should_redact_gatt_payload, summarize_gatt_traffic,
};
mod glasses_status;
mod gomore_setup;
pub mod translate;
pub use glass_apps::{AppOperationPhase, AudioReportErrorCode};
pub use glasses_status::*;
pub use gomore_setup::{GoMoreKeySource, GoMoreSetupPhase, GoMoreSetupSnapshot};
pub use ring::{
    OfflinePairingPhase, OfflinePairingProgress, R1ActionErrorCode, R1ActionPhase, R1ActionStatus,
    R1ProvisioningStatus, RingOwnership,
};
#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

/// Resolve a full GATT UUID in this device's schema before touching the
/// transport. An invalid console input must not tear down a healthy link.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn validate_raw_characteristic(role: DeviceRole, characteristic: String) -> Result<String> {
    use even_protocol::gatt::{PeerId, resolve_peer_characteristic};
    let peer = match role {
        DeviceRole::G2Left => PeerId::G2L,
        DeviceRole::G2Right => PeerId::G2R,
        DeviceRole::R1 => PeerId::R1,
    };
    resolve_peer_characteristic(peer, &characteristic)
        .map(|resolved| resolved.characteristic.uuid.to_owned())
        .ok_or_else(|| SdkError::InvalidInput {
            detail: "unknown_characteristic".into(),
        })
}

/// A write request carries an ordered group of complete frames, each of
/// which must fit the MTU negotiated on the underlying GATT link.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn validate_g2_ota_block(data: Vec<u8>, mtu: u16) -> bool {
    even_protocol::g2::ota::ota_block_frame_size(&data)
        .is_some_and(|size| size + 3 <= usize::from(mtu))
}

const G2_OTA_WRITE: &str = "00002760-08c2-11e1-9073-0e8ac72e0001";
const G2_OTA_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e0002";
const G2_WRITE: &str = "00002760-08c2-11e1-9073-0e8ac72e5401";
const G2_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";
const G2_FILE_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e7402";
const G2_RENDER_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e6402";
const R1_WRITE: &str = "bae80012-4f05-4503-8e65-3af1f7329d1f";
const R1_NOTIFY: &str = "bae80013-4f05-4503-8e65-3af1f7329d1f";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DeviceRole {
    G2Right,
    G2Left,
    R1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EffectKind {
    StartScan,
    StopScan,
    Connect,
    Disconnect,
    Subscribe,
    Write,
    Bond,
    Unbond,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LinkPhase {
    Idle,
    Connecting,
    Subscribing,
    Bonding,
    Authenticating,
    Configuring,
    SyncingTime,
    Ready,
    Failed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BondState {
    Skipped,
    Pending,
    Bonded,
    Failed,
    Unbonded,
}
/// Transport failure categories. The accompanying error text keeps the adapter's
/// cause, bounded and with credentials removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum TransportErrorCode {
    WriteFailed,
    Timeout,
    Disconnected,
    SubscriptionFailed,
    /// The link could not agree on an ATT MTU, so its setup ended.
    MtuFailed,
    BondFailed,
    PermissionDenied,
    TransportFailed,
}

impl TransportErrorCode {
    fn classify(detail: &str, fallback: Self) -> Self {
        let lower = detail.to_ascii_lowercase();
        if lower.contains("mtu_failed") || lower.contains("mtu request") {
            Self::MtuFailed
        } else if lower.contains("timeout") || lower.contains("timed out") {
            Self::Timeout
        } else if lower.contains("permission_denied") || lower.contains("permission denied") {
            Self::PermissionDenied
        } else {
            fallback
        }
    }

    /// The link is gone after a write timeout, so say what to do next.
    fn loss_detail(self, detail: String) -> String {
        if self == Self::Timeout {
            format!(
                "{}. Reconnect the device before trying again.",
                detail.trim_end_matches('.')
            )
        } else {
            detail
        }
    }

    fn default_detail(self) -> &'static str {
        match self {
            Self::Timeout => "Transport operation timed out",
            Self::WriteFailed => "GATT write failed",
            Self::Disconnected => "Transport disconnected",
            Self::SubscriptionFailed => "subscription failed",
            Self::MtuFailed => "MTU request failed",
            Self::BondFailed => "Bond failed",
            Self::PermissionDenied => "Transport permission denied",
            Self::TransportFailed => "Transport operation failed",
        }
    }
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TransportEffect {
    pub effect_id: u64,
    pub kind: EffectKind,
    pub role: Option<DeviceRole>,
    pub device_id: String,
    pub characteristic: String,
    pub data: Vec<u8>,
    pub with_response: bool,
    /// True only for a negotiated bridge batch on the G2 OTA characteristic.
    pub ota_block: bool,
    /// A dedicated firmware connect, or a disconnect that must report
    /// release before the dedicated connection can start.
    pub firmware_profile: bool,
    pub generation: u64,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DiscoveredDevice {
    pub role: DeviceRole,
    pub device_id: String,
    pub name: String,
    pub rssi: i32,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LinkSnapshot {
    pub role: DeviceRole,
    pub device_id: String,
    pub generation: u64,
    pub phase: LinkPhase,
    pub authenticated: bool,
    pub time_synced: bool,
    pub mtu: u16,
    pub error: Option<String>,
    pub bond_state: BondState,
    pub bond_detail: Option<String>,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionSnapshot {
    /// Keep the session clock ticking while the bridge is temporarily unreachable.
    pub reconnect_pending: bool,
    pub ring_ownership: RingOwnership,
    pub offline_pairing: OfflinePairingProgress,
    pub r1_action: R1ActionStatus,
    /// The last action the app asked for, and whether the device answered it.
    pub action: ActionProgress,
    pub scanning: bool,
    pub closed: bool,
    pub devices: Vec<DiscoveredDevice>,
    pub links: Vec<LinkSnapshot>,
    pub audio_report_active: bool,
    pub audio_report_result: Option<u64>,
    pub audio_report_error_code: Option<AudioReportErrorCode>,
    pub transcribe_active: bool,
    pub transcribe_close: AppOperationPhase,
    pub pending_app_service: Option<u8>,
    pub teleprompt_page: Option<u32>,
    pub translation: translate::TranslationSnapshot,
    pub conversate_paused: bool,
    pub terminal_session: Option<u32>,
    pub navigation: navigation::NavigationSnapshot,
    pub dashboard: dashboard::DashboardSnapshot,
    pub hub_page_open: bool,
    pub hub_image_active: bool,
    pub hub_fragments_sent: u32,
    pub hub_fragments_total: u32,
    pub hub_bytes_sent: u64,
    pub hub_error: Option<String>,
    pub notification_id: Option<i64>,
    pub notification_status: String,
    pub g2_ota_phase: Option<String>,
    pub g2_installation: Option<firmware::G2Installation>,
    pub g2_ota_component: u32,
    pub g2_ota_component_count: u32,
    pub g2_ota_offset: u64,
    pub g2_ota_error: Option<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ProtocolEvent {
    pub role: DeviceRole,
    pub generation: u64,
    pub characteristic: String,
    pub service: Option<u8>,
    pub payload: Vec<u8>,
    pub received_at_ms: i64,
}
#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum SdkError {
    #[error("session is closed")]
    Closed,
    #[error("{detail}")]
    InvalidState { detail: String },
    #[error("{detail}")]
    InvalidInput { detail: String },
    #[error("{detail}")]
    Protocol { detail: String },
    #[error("unsupported action: {action}")]
    UnsupportedAction { action: String },
    #[error("g2_magic_exhausted: all request IDs are in use")]
    G2MagicExhausted { retryable: bool },
}
type Result<T> = std::result::Result<T, SdkError>;

#[derive(Debug, Clone)]
enum Pending {
    G2 {
        command: u64,
        magic: u8,
    },
    Setting {
        magic: u8,
    },
    SettingWrite {
        magic: u8,
        info: Vec<u8>,
    },
    DevCfgAction {
        command: u64,
        magic: u8,
    },
    App {
        service: u8,
        magic: u8,
        sent_command: u64,
        retry: Option<glass_apps::RetryPayload>,
    },
    Hub {
        magic: u8,
        response_field: u64,
        expected: Option<u64>,
    },
    R1 {
        sub: u8,
        serial: u16,
    },
    R1Daily {
        cmd: u8,
        serial: u16,
        include_temperature: bool,
    },
    R1Action {
        module: u8,
        cmd: u8,
        sub: u8,
        serial: u16,
    },
}
#[derive(Debug)]
struct Link {
    recovery: Option<Recovery>,
    transport_open: bool,
    snapshot: LinkSnapshot,
    reassembler: G2Reassembler,
    pending: Option<Pending>,
    pending_since_ms: Option<i64>,
    auth_attempts: u8,
    setup_settings_retried: bool,
    subscription_step: u8,
    verified_device: Option<DiscoveredDevice>,
    ota_supported: Option<bool>,
    ota_batch: bool,
    ignored_notifications: u64,
    discovered_gatt: Option<(u64, Vec<DiscoveredGattService>)>,
}
impl Link {
    fn new(role: DeviceRole) -> Self {
        Self {
            recovery: None,
            transport_open: false,
            snapshot: LinkSnapshot {
                role,
                device_id: String::new(),
                generation: 0,
                phase: LinkPhase::Idle,
                authenticated: false,
                time_synced: false,
                mtu: 23,
                error: None,
                bond_state: BondState::Skipped,
                bond_detail: None,
            },
            reassembler: G2Reassembler::default(),
            pending: None,
            pending_since_ms: None,
            auth_attempts: 0,
            setup_settings_retried: false,
            subscription_step: 0,
            verified_device: None,
            ota_supported: None,
            ota_batch: false,
            ignored_notifications: 0,
            discovered_gatt: None,
        }
    }

    fn prepare_connection(&mut self) {
        self.transport_open = false;
        self.snapshot.generation = self.snapshot.generation.wrapping_add(1);
        self.snapshot.phase = LinkPhase::Connecting;
        self.snapshot.authenticated = false;
        self.snapshot.time_synced = false;
        self.snapshot.error = None;
        self.pending = None;
        self.pending_since_ms = None;
        self.auth_attempts = 0;
        self.subscription_step = 0;
        self.reassembler.clear();
        self.ota_supported = None;
        self.ota_batch = false;
        self.discovered_gatt = None;
    }

    #[cfg(test)]
    fn ready_for_test(&mut self) {
        self.transport_open = true;
        self.mark_ready();
    }

    fn mark_ready(&mut self) {
        self.snapshot.phase = LinkPhase::Ready;
        self.recovery = None;
    }

    fn schedule_retry(&mut self, now: Option<i64>) {
        if let Some(recovery) = &mut self.recovery {
            if recovery.attempt >= RECONNECT_DELAYS.len() {
                self.recovery = None;
            } else if recovery.wait.is_none() {
                recovery.wait = Some(RetryWait {
                    since: now,
                    delay: RECONNECT_DELAYS[recovery.attempt],
                });
            }
        }
    }
}

/// The leading code of a loss that a new connection must not hide.
fn closed_by_peer(detail: &str) -> bool {
    matches!(
        detail
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next(),
        Some("connection_closed" | "disconnected")
    )
}

const G2_HEARTBEAT_MS: i64 = 12_000;
const BRIDGE_LEFT_HEARTBEAT_MS: i64 = 5_000;
const BRIDGE_LEFT_LENS: &str = "g2_l";
const EFS_REPLY_MS: i64 = 8_000;

// The first attempt runs immediately. Later delays start when an attempt fails.
const RECONNECT_DELAYS: [i64; 4] = [0, 1000, 3000, 8000];

#[derive(Debug)]
struct Recovery {
    attempt: usize,
    wait: Option<RetryWait>,
}

#[derive(Debug)]
struct RetryWait {
    since: Option<i64>,
    delay: i64,
}

impl RetryWait {
    fn due(&mut self, now: i64) -> bool {
        let started = self.since.get_or_insert(now);
        if now < *started {
            *started = now;
        }
        now.saturating_sub(*started) >= self.delay
    }
}
#[derive(Clone, Debug)]
struct OtaProgress {
    stage: firmware::Stage,
    progress: (usize, usize, usize),
    error: Option<String>,
}
impl OtaProgress {
    fn of(transfer: &firmware::G2OtaTransfer) -> Self {
        Self {
            stage: transfer.stage(),
            progress: transfer.progress(),
            error: transfer.error().map(String::from),
        }
    }
}

struct OtaSession {
    dedicated: Option<firmware::dedicated::DedicatedLink>,
    role: DeviceRole,
    transfer: firmware::G2OtaTransfer,
    subscribed: bool,
    writes: HashSet<u64>,
    write_deadline: Option<u64>,
    buffered: Vec<(even_protocol::g2::ota::OtaAck, u64)>,
    heartbeats: HashSet<u64>,
    last_heartbeat: Option<i64>,
}
impl OtaSession {
    fn new(role: DeviceRole, transfer: firmware::G2OtaTransfer) -> Self {
        Self {
            dedicated: None,
            role,
            transfer,
            subscribed: false,
            writes: HashSet::new(),
            write_deadline: None,
            buffered: vec![],
            last_heartbeat: None,
            heartbeats: HashSet::new(),
        }
    }

    fn acknowledge(&mut self, ack: &even_protocol::g2::ota::OtaAck, now: u64) {
        // The source installer matches only the opcode on a dedicated connection.
        // Shared links also require a sequence match to isolate unrelated traffic.
        self.transfer.match_ack(ack, now, self.dedicated.is_none());
    }
}
impl std::fmt::Debug for OtaSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OtaSession")
            .field("role", &self.role)
            .field("stage", &self.transfer.stage())
            .finish()
    }
}
#[derive(Debug)]
struct State {
    scanning: bool,
    closed: bool,
    devices: Vec<DiscoveredDevice>,
    links: Vec<Link>,
    effects: Vec<TransportEffect>,
    events: Vec<ProtocolEvent>,
    session_diagnostics: session_diagnostics::SessionDiagnostics,
    glasses_status: glasses_status::GlassesStatus,
    gomore_setup: gomore_setup::GoMoreSetup,
    next_effect_id: u64,
    pending_writes: HashMap<u64, (DeviceRole, u64)>,
    devcfg_writes: Vec<u64>,
    confirmed_writes: HashSet<u64>,
    raw_unsubmitted: HashSet<u64>,
    raw_writes: HashSet<u64>,
    transport_errors: [Option<TransportErrorCode>; 3],
    secrets: Vec<String>,
    environment: TransportEnvironment,
    operations: SessionOperations,
    ai: even_ai::Conversation,
    dashboard: dashboard::Dashboard,
    device_settings: device_settings::DeviceSettingsState,
    nav: navigation::Navigation,
    apps: glass_apps::Apps,
    hub: hub::Hub,
    delivery: notifications::Delivery,
    g2_heartbeat_ms: Option<i64>,
    bridge_left_heartbeat: Option<(u64, i64)>,
    efs: Option<efs_transfer::EfsUpload>,
    efs_writes: HashSet<u64>,
    efs_buffer: Vec<(u8, Vec<u8>)>,
    efs_since: Option<i64>,
    ota: Option<OtaSession>,
    ota_result: Option<OtaProgress>,
    installation: Option<firmware::InstallTracker>,
    now_clock: Option<i64>,
    follow_up: bool,
    wall_clock_anchor: Option<i64>,
    error: Option<String>,
    sync: u8,
    magic: u8,
    serial: u16,
    unix_sec: i64,
    offset_minutes: i32,
    sleep_offset_minutes: i32,
    clock_set: bool,
    bond_supported: bool,
    modeled_ring_binding_supported: Option<bool>,
    ring_flow: Option<ring::RingFlow>,
    ring_state: ring::RingState,
    ring_requests: ring::requests::Requests,
    action: action_progress::Tracker,
}
impl Default for State {
    fn default() -> Self {
        Self {
            scanning: false,
            closed: false,
            devices: Vec::new(),
            links: [DeviceRole::G2Right, DeviceRole::G2Left, DeviceRole::R1]
                .into_iter()
                .map(Link::new)
                .collect(),
            effects: Vec::new(),
            events: Vec::new(),
            session_diagnostics: Default::default(),
            glasses_status: Default::default(),
            gomore_setup: Default::default(),
            next_effect_id: 0,
            pending_writes: HashMap::new(),
            devcfg_writes: Vec::new(),
            confirmed_writes: HashSet::new(),
            raw_unsubmitted: HashSet::new(),
            raw_writes: HashSet::new(),
            transport_errors: [None; 3],
            secrets: Vec::new(),
            environment: Default::default(),
            operations: Default::default(),
            ai: Default::default(),
            dashboard: Default::default(),
            device_settings: Default::default(),
            nav: Default::default(),
            apps: Default::default(),
            hub: Default::default(),
            delivery: Default::default(),
            g2_heartbeat_ms: None,
            bridge_left_heartbeat: None,
            efs: None,
            efs_writes: HashSet::new(),
            efs_buffer: Vec::new(),
            efs_since: None,
            ota: None,
            ota_result: None,
            installation: None,
            now_clock: None,
            follow_up: false,
            wall_clock_anchor: None,
            error: None,
            sync: 0,
            magic: 0,
            serial: 0,
            unix_sec: 0,
            offset_minutes: 0,
            sleep_offset_minutes: 0,
            clock_set: false,
            bond_supported: false,
            modeled_ring_binding_supported: None,
            ring_flow: None,
            ring_state: Default::default(),
            ring_requests: Default::default(),
            action: Default::default(),
        }
    }
}
impl State {
    fn transport_failure(
        &self,
        detail: &str,
        fallback: TransportErrorCode,
    ) -> (TransportErrorCode, String) {
        let code = TransportErrorCode::classify(detail, fallback);
        let secrets: Vec<_> = self
            .secrets
            .iter()
            .chain(self.gomore_setup.keys())
            .cloned()
            .collect();
        let detail = redaction::transport_detail(detail, &secrets);
        if detail.is_empty() {
            (code, code.default_detail().into())
        } else {
            (code, detail)
        }
    }
    fn queue_raw(
        &mut self,
        role: DeviceRole,
        characteristic: String,
        data: Vec<u8>,
        with_response: bool,
    ) -> Result<u64> {
        self.ensure_open()?;
        if self.links[Self::index(role)].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "device is not ready".into(),
            });
        }
        let characteristic = validate_raw_characteristic(role, characteristic)?;
        if data.is_empty() {
            return Err(SdkError::InvalidInput {
                detail: "data must not be empty".into(),
            });
        }
        self.push_effect(EffectKind::Write, Some(role), &characteristic, data);
        self.effects
            .last_mut()
            .expect("effect just queued")
            .with_response = with_response;
        self.raw_writes.insert(self.next_effect_id);
        Ok(self.next_effect_id)
    }
    fn ensure_open(&self) -> Result<()> {
        if self.closed {
            Err(SdkError::Closed)
        } else {
            Ok(())
        }
    }
    fn index(role: DeviceRole) -> usize {
        match role {
            DeviceRole::G2Right => 0,
            DeviceRole::G2Left => 1,
            DeviceRole::R1 => 2,
        }
    }
    fn push_effect(
        &mut self,
        kind: EffectKind,
        role: Option<DeviceRole>,
        characteristic: &str,
        data: Vec<u8>,
    ) {
        let (device_id, generation) = role
            .map(|r| {
                let link = &self.links[Self::index(r)].snapshot;
                (link.device_id.clone(), link.generation)
            })
            .unwrap_or_default();
        self.next_effect_id = self.next_effect_id.wrapping_add(1).max(1);
        let effect_id = self.next_effect_id;
        if kind == EffectKind::Write
            && let Some(role) = role
        {
            self.pending_writes.insert(effect_id, (role, generation));
        }
        self.effects.push(TransportEffect {
            effect_id,
            kind,
            role,
            device_id,
            characteristic: characteristic.into(),
            data,
            with_response: false,
            ota_block: false,
            firmware_profile: kind == EffectKind::Connect
                && role.is_some_and(|r| self.owns_install(r)),
            generation,
        });
    }
    fn current(&self, role: DeviceRole, generation: u64) -> bool {
        let link = &self.links[Self::index(role)];
        !self.closed
            && link.snapshot.generation == generation
            && !link.recovery.as_ref().is_some_and(|r| r.wait.is_some())
    }
    fn clear_link_error(&mut self, role: DeviceRole) {
        self.transport_errors[Self::index(role)] = None;
        let old = self.links[Self::index(role)].snapshot.error.take();
        if old.is_some() && old == self.error {
            self.error = None;
        }
    }
    fn release_role(&mut self, role: DeviceRole) {
        // A dedicated installation has independent cancellation.
        if self.owns_install(role) {
            return;
        }
        let i = State::index(role);
        if self.links[i].snapshot.phase != LinkPhase::Idle {
            self.clear_link_error(role);
            self.reset_glass_services(role);
            if self.ota.as_ref().is_some_and(|o| o.role == role) {
                self.cancel_ota();
            }
            self.discard_role_work(role);
            self.operations.reset(role);
            self.push_effect(EffectKind::Disconnect, Some(role), "", vec![]);
            let l = &mut self.links[i];
            l.recovery = None;
            l.transport_open = false;
            l.snapshot.error = None;
            l.snapshot.generation = l.snapshot.generation.wrapping_add(1);
            l.snapshot.phase = LinkPhase::Idle;
            l.snapshot.authenticated = false;
            l.snapshot.time_synced = false;
            l.pending = None;
            l.reassembler.clear();
        }
    }

    fn discard_role_work(&mut self, role: DeviceRole) {
        self.pending_writes.retain(|_, (r, _)| *r != role);
        self.confirmed_writes
            .retain(|id| self.pending_writes.contains_key(id));
        if role == DeviceRole::G2Right {
            self.devcfg_writes.clear();
        }
        self.raw_unsubmitted
            .retain(|id| self.pending_writes.contains_key(id));
        self.raw_writes
            .retain(|id| self.pending_writes.contains_key(id));
        self.effects
            .retain(|effect| effect.role != Some(role) || effect.kind == EffectKind::Disconnect);
    }
    fn tick_recovery(&mut self, now: i64) {
        for i in 0..self.links.len() {
            let link = &mut self.links[i];
            let Some(recovery) = &mut link.recovery else {
                continue;
            };
            if recovery.wait.as_mut().is_some_and(|wait| wait.due(now)) {
                recovery.attempt += 1;
                recovery.wait = None;
                let role = link.snapshot.role;
                self.clear_link_error(role);
                self.links[i].prepare_connection();
                self.push_effect(EffectKind::Connect, Some(role), "", Vec::new());
            }
        }
    }
    fn observe_time(&mut self, now: i64) {
        if self.clock_set && self.wall_clock_anchor.is_none() {
            self.wall_clock_anchor = Some(now);
        }
        if self.now_clock.is_none()
            && let Some(ota) = self.ota.as_mut()
        {
            let epoch = now.max(0) as u64;
            ota.transfer.rebase_clock(epoch);
            if let Some(link) = &mut ota.dedicated
                && let firmware::dedicated::Setup::Settling(due) = &mut link.setup
            {
                *due = due.saturating_add(epoch);
            }
            if let Some(deadline) = &mut ota.write_deadline {
                *deadline = deadline.saturating_add(epoch);
            }
        }
        self.now_clock = Some(now);
    }
    fn clock(&self) -> u64 {
        self.now_clock.unwrap_or(0).max(0) as u64
    }
    fn discard_ota_heartbeats(&mut self) {
        if let Some(ota) = self.ota.as_mut() {
            self.effects
                .retain(|effect| !ota.heartbeats.contains(&effect.effect_id));
            for id in ota.heartbeats.drain() {
                self.pending_writes.remove(&id);
            }
        }
    }
    // A reboot can close the bearer before the OS reports the final write.
    // Only a matched END that actually enters Restarting explains that loss.
    fn check_reboot_ack(&mut self, role: DeviceRole) {
        let Some(ota) = self.ota.as_mut() else { return };
        if ota.role != role || ota.transfer.stage() != firmware::Stage::End {
            return;
        }
        for (ack, at) in std::mem::take(&mut ota.buffered) {
            ota.acknowledge(&ack, at);
            if ota.transfer.stage() == firmware::Stage::Restarting {
                ota.write_deadline = None;
                ota.writes.clear();
                if let Some(tracker) = &mut self.installation {
                    tracker.accepted_at(self.links[0].snapshot.generation);
                }
                break;
            }
            if ota.transfer.stage() != firmware::Stage::End {
                break;
            }
        }
    }
    fn ota_restarting(&self, role: DeviceRole) -> bool {
        self.ota
            .as_ref()
            .is_some_and(|o| o.role == role && o.transfer.stage() == firmware::Stage::Restarting)
    }
    fn cancel_ota(&mut self) {
        if let Some(ota) = self.ota.as_mut() {
            ota.transfer.cancel();
            self.end_ota(None);
        }
    }
    fn end_ota(&mut self, reason: Option<&str>) {
        self.discard_ota_heartbeats();
        if let Some(mut ota) = self.ota.take() {
            if let Some(detail) = reason {
                ota.transfer.abort(detail);
            }
            self.effects.retain(|e| {
                !(e.role == Some(ota.role)
                    && matches!(e.characteristic.as_str(), G2_OTA_WRITE | G2_OTA_NOTIFY))
            });
            self.pending_writes.retain(|id, _| !ota.writes.contains(id));
            if ota.dedicated.is_some() {
                self.release_role(ota.role);
            }
            if ota.transfer.stage() != firmware::Stage::Complete {
                self.installation = None;
            } else {
                self.finish_installation();
            }
            let end = OtaProgress::of(&ota.transfer);
            self.ota_result = Some(end.clone());
            self.report_g2_end(ota.role, &end, &ota.transfer.version);
        }
    }

    fn start_ota(&mut self, role: DeviceRole, transfer: firmware::G2OtaTransfer) -> Result<()> {
        self.check_g2_update_idle()?;
        if role == DeviceRole::G2Right && self.navigation_deadline().is_some() {
            return Err(SdkError::InvalidState {
                detail: "finish navigation before updating the right lens".into(),
            });
        }
        if role == DeviceRole::R1
            || self.links[Self::index(role)].snapshot.phase != LinkPhase::Ready
        {
            return Err(SdkError::InvalidState {
                detail: "target G2 lens is not ready".into(),
            });
        }
        let link = &self.links[Self::index(role)];
        let Some(target) = link.verified_device.clone() else {
            return Err(SdkError::InvalidInput {
                detail: "G2 OTA requires a matching advertised lens side".into(),
            });
        };
        if link.ota_supported == Some(false) {
            return Err(SdkError::InvalidState {
                detail: "G2 OTA service unavailable".into(),
            });
        }
        if link.snapshot.mtu < 243 {
            return Err(SdkError::InvalidState {
                detail: "G2 OTA requires an ATT MTU of at least 243".into(),
            });
        }
        self.ota_result = None;
        self.installation = Some(firmware::InstallTracker::new(
            target,
            transfer.version.clone(),
            self.links[0].snapshot.generation,
        ));
        self.ota = Some(OtaSession::new(role, transfer));
        self.push_effect(EffectKind::Subscribe, Some(role), G2_OTA_NOTIFY, Vec::new());
        Ok(())
    }
    fn ota_pump(&mut self, now: u64) -> Result<()> {
        self.advance_install(now);
        use firmware::Stage;
        let Some(ota) = self.ota.as_mut() else {
            return Ok(());
        };
        let stage = ota.transfer.stage();
        if matches!(stage, Stage::Restarting | Stage::Complete)
            && let Some(tracker) = &mut self.installation
        {
            tracker.accepted_at(self.links[0].snapshot.generation);
        }
        if stage == Stage::Restarting {
            self.discard_ota_heartbeats();
            return Ok(());
        }
        if stage == Stage::Failed {
            self.end_ota(None);
            return Ok(());
        }
        if matches!(stage, Stage::Complete | Stage::Cancelled) {
            self.end_ota(None);
            return Ok(());
        }
        if !ota.subscribed || !ota.writes.is_empty() {
            return Ok(());
        }
        let role = ota.role;
        let Some(batch) = ota.transfer.poll(now) else {
            return Ok(());
        };
        ota.write_deadline = Some(now.saturating_add(batch.timeout_ms));
        let link = &self.links[Self::index(role)];
        if batch
            .frames
            .iter()
            .any(|frame| frame.len() + 3 > usize::from(link.snapshot.mtu))
        {
            self.end_ota(Some("G2 OTA frame exceeds negotiated ATT MTU"));
            return Ok(());
        }
        let grouped = batch.opcode == even_protocol::g2::ota::OP_BLOCK && link.ota_batch;
        let writes = if grouped {
            vec![batch.frames.concat()]
        } else {
            batch.frames
        };
        for frame in writes {
            self.push_effect(EffectKind::Write, Some(role), G2_OTA_WRITE, frame);
            self.effects.last_mut().unwrap().ota_block = grouped;
            let id = self.next_effect_id;
            self.ota.as_mut().unwrap().writes.insert(id);
        }
        Ok(())
    }
    fn ota_write_finished(&mut self, id: u64, error: Option<&str>) -> Result<()> {
        let Some(ota) = self.ota.as_mut() else {
            return Ok(());
        };

        if !ota.writes.remove(&id) {
            return Ok(());
        }
        if let Some(error) = error {
            if ota.dedicated.is_some() {
                self.retry_install(error);
                return Ok(());
            }
            ota.transfer.abort(error);
            return self.ota_pump(self.clock());
        }
        if !ota.writes.is_empty() {
            return Ok(());
        }
        ota.write_deadline = None;
        let now = self.now_clock.unwrap_or(0).max(0) as u64;
        for (ack, arrived_at) in std::mem::take(&mut ota.buffered) {
            ota.acknowledge(&ack, arrived_at);
        }
        self.ota_pump(now)
    }
    fn discard_efs_writes(&mut self) {
        self.effects
            .retain(|e| !self.efs_writes.contains(&e.effect_id));
        for id in self.efs_writes.drain() {
            self.pending_writes.remove(&id);
        }
        self.efs_buffer.clear();
        self.efs_since = None;
    }
    fn clear_efs(&mut self) {
        self.discard_efs_writes();
        self.discard_notification_writes();
        if let Some(upload) = self.efs.as_mut() {
            upload.cancel();
            self.record_efs_status();
        }
        self.delivery.interrupted();
        self.efs = None;
        self.efs_writes.clear();
        self.efs_buffer.clear();
        self.efs_since = None;
    }
    fn reset_glass_services(&mut self, role: DeviceRole) {
        self.device_settings_disconnect(role);
        match role {
            DeviceRole::G2Left => self.ai_left_disconnected(),
            DeviceRole::G2Right => {
                self.clear_efs();
                self.ai = Default::default();
                self.dashboard.disconnect();
                self.nav = Default::default();
                self.apps.disconnect();
                self.hub.disconnect();
                self.g2_heartbeat_ms = None;
            }
            DeviceRole::R1 => self.cancel_r1_action(),
        }
    }

    fn fail(&mut self, role: DeviceRole, message: String) {
        if role == DeviceRole::R1 {
            self.fail_r1_action_with_code(
                "R1 transport failed".into(),
                R1ActionErrorCode::Transport,
            );
            self.ring_flow = None;
        }
        self.reset_glass_services(role);
        if self.ota.as_ref().is_some_and(|o| o.role == role) {
            self.end_ota(Some(&message));
        }
        self.discard_role_work(role);
        self.operations.fail_pending(role);
        let i = Self::index(role);
        // Tear down a partial subscription or a failed recovery. An initial
        // protocol timeout preserves the completed handshake stages for diagnosis.
        let release = self.links[i].snapshot.phase == LinkPhase::Subscribing
            || self.links[i].recovery.is_some();
        if release {
            self.push_effect(EffectKind::Disconnect, Some(role), "", vec![]);
        }
        let link = &mut self.links[i];
        link.snapshot.phase = LinkPhase::Failed;
        if release {
            link.transport_open = false;
            link.snapshot.authenticated = false;
            link.snapshot.time_synced = false;
        }
        link.snapshot.error = Some(message.clone());
        link.pending = None;
        link.pending_since_ms = None;
        link.schedule_retry(self.now_clock);
        self.error = Some(message);
    }
    fn efs_pump(&mut self) -> Result<()> {
        use efs_transfer::Stage;
        let stage = match self.efs.as_ref() {
            Some(upload) => upload.stage(),
            None => return Ok(()),
        };
        if matches!(stage, Stage::Failed | Stage::Complete | Stage::Cancelled) {
            self.record_efs_status();
        }
        if stage == Stage::Failed {
            let detail = self
                .efs
                .as_ref()
                .and_then(|t| t.error())
                .unwrap_or("EFS failed")
                .to_string();
            self.links[0].snapshot.error = Some(detail.clone());
            self.error = Some(detail);
            self.efs = None;
            self.efs_writes.clear();
            self.efs_buffer.clear();
            return self.notification_upload_result(false);
        }
        if matches!(stage, Stage::Complete | Stage::Cancelled) {
            self.efs = None;
            self.efs_writes.clear();
            self.efs_buffer.clear();
            return self.notification_upload_result(stage == Stage::Complete);
        }
        let now = self.now_clock.unwrap_or_default();
        let Some(write) = self.efs.as_mut().and_then(|t| t.next_write_at(now)) else {
            return Ok(());
        };
        let before = self.effects.len();
        self.write_g2(DeviceRole::G2Right, write.service, write.payload, false)?;
        self.efs_writes = self.effects[before..].iter().map(|e| e.effect_id).collect();
        self.efs_since = None;
        Ok(())
    }
    fn efs_response(&mut self, service: u8, payload: Vec<u8>) -> Result<()> {
        if self.efs.is_none() {
            return Ok(());
        }
        if !self.efs_writes.is_empty() {
            if self.efs_buffer.len() < 64 {
                self.efs_buffer.push((service, payload));
            }
            return Ok(());
        }
        if let Some(t) = self.efs.as_mut()
            && t.response(service, &payload)
        {
            self.efs_since = None;
        }
        self.efs_pump()
    }
    fn efs_write_finished(&mut self, id: u64, error: Option<&str>) -> Result<()> {
        if !self.efs_writes.remove(&id) {
            return Ok(());
        }
        if let Some(error) = error {
            self.discard_efs_writes();
            if let Some(t) = self.efs.as_mut() {
                t.write_completed(Some(error));
            }
            return self.efs_pump();
        }
        if !self.efs_writes.is_empty() {
            return Ok(());
        }
        if let Some(t) = self.efs.as_mut() {
            t.write_completed(None);
        }
        let buffered = std::mem::take(&mut self.efs_buffer);
        if let Some(upload) = self.efs.as_mut() {
            upload.buffered_responses(buffered);
        }
        self.efs_since = None;
        self.efs_pump()
    }
    fn next_magic(&mut self) -> Result<u8> {
        let next = next_available_magic(self.magic, |candidate| {
            self.links[..2].iter().any(|link| {
                matches!(link.pending,
                    Some(Pending::G2 { magic, .. } | Pending::Setting { magic }
                        | Pending::SettingWrite { magic, .. } | Pending::DevCfgAction { magic, .. }
                        | Pending::App { magic, .. } | Pending::Hub { magic, .. }) if magic == candidate)
            }) || self.notification_reserved_magic() == Some(candidate)
                || self.dashboard.reserved_magic() == Some(candidate)
                || self.ai.reserves_magic(candidate)
        })
        .inspect_err(|_| {
            self.log_session_status("g2_magic_exhausted", DeviceRole::G2Right, 0, 0);
        })?;
        self.magic = next;
        Ok(next)
    }
    fn write_g2(
        &mut self,
        role: DeviceRole,
        sid: u8,
        payload: Vec<u8>,
        sync_both: bool,
    ) -> Result<()> {
        if payload.is_empty() {
            return Err(SdkError::InvalidInput {
                detail: "empty G2 payload".into(),
            });
        }
        let i = Self::index(role);
        if role == DeviceRole::R1
            || !matches!(
                self.links[i].snapshot.phase,
                LinkPhase::Authenticating
                    | LinkPhase::Configuring
                    | LinkPhase::SyncingTime
                    | LinkPhase::Ready
            )
        {
            return Err(SdkError::InvalidState {
                detail: "G2 link is not connected".into(),
            });
        }
        self.sync = self.sync.wrapping_add(1);
        let frames = g2::try_encode_frame(
            &payload,
            sid,
            if sync_both { 0x20 } else { 0 },
            self.links[i].snapshot.mtu as usize,
            self.sync,
            1,
            2,
        )
        .map_err(|error| SdkError::InvalidInput {
            detail: error.to_string(),
        })?;
        self.log_g2_tx(role, sid, &payload, &frames);
        for frame in frames {
            self.push_effect(EffectKind::Write, Some(role), G2_WRITE, frame);
        }
        Ok(())
    }
    fn begin_g2_auth(&mut self) -> Result<()> {
        self.clear_link_error(DeviceRole::G2Right);
        let right = &mut self.links[0];
        right.snapshot.authenticated = false;
        right.snapshot.time_synced = false;
        right.snapshot.phase = LinkPhase::Authenticating;
        right.auth_attempts = 1;
        right.setup_settings_retried = false;
        self.devcfg(4, 3, &[8, 1, 16, 4])
    }

    fn devcfg(&mut self, command: u64, field: u64, body: &[u8]) -> Result<()> {
        let magic = self.next_magic()?;
        let payload = package(command, magic, field, body);
        self.links[0].pending = Some(Pending::G2 { command, magic });
        self.links[0].pending_since_ms = None;
        self.operations.set_g2(command, OperationStatus::Pending);
        self.devcfg_writes.clear();
        let first = self.effects.len();
        self.write_g2(DeviceRole::G2Right, 0x80, payload, true)?;
        self.devcfg_writes
            .extend(self.effects[first..].iter().map(|e| e.effect_id));
        Ok(())
    }
    fn confirm_setup_writes(&mut self) {
        // Keep receipt order for adapters that report by role. A successful
        // device reply already confirms delivery of every request fragment.
        for id in std::mem::take(&mut self.devcfg_writes) {
            if self.pending_writes.contains_key(&id) {
                self.confirmed_writes.insert(id);
            }
        }
    }
    fn setting_request(&mut self) -> Result<()> {
        let magic = self.next_magic()?;
        self.links[0].pending = Some(Pending::Setting { magic });
        self.links[0].pending_since_ms = None;
        self.devcfg_writes.clear();
        let first = self.effects.len();
        self.write_g2(
            DeviceRole::G2Right,
            0x09,
            package(2, magic, 4, &[8, 1]),
            true,
        )?;
        self.devcfg_writes
            .extend(self.effects[first..].iter().map(|effect| effect.effect_id));
        Ok(())
    }

    fn reject_g2(&mut self, role: DeviceRole, message: &g2::Message) {
        let i = Self::index(role);
        let detail = format!(
            "g2_result_code: G2 service 0x{:02x} returned result code {}",
            message.sid, message.result_code
        );
        if role == DeviceRole::G2Right
            && message.sid == 0x80
            && let Some(Pending::G2 { command, magic } | Pending::DevCfgAction { command, magic }) =
                self.links[i].pending
            && let Ok(fields) = parse_fields(&message.payload)
            && get_varint(&fields, 1) == Some(command)
            && get_varint(&fields, 2) == Some(magic.into())
        {
            if self.links[i].snapshot.phase != LinkPhase::Ready {
                self.fail(role, detail);
                return;
            }
            self.links[i].pending = None;
            self.links[i].pending_since_ms = None;
            let generation = self.links[i].snapshot.generation;
            self.ring_g2_finished(command, magic, generation, false);
        }
        self.links[i].snapshot.error = Some(detail.clone());
        self.error = Some(detail);
    }
    fn write_r1(
        &mut self,
        module: u8,
        cmd: u8,
        sub: u8,
        payload: Vec<u8>,
        status: u8,
        await_reply: bool,
    ) -> Result<()> {
        let i = Self::index(DeviceRole::R1);
        if !matches!(
            self.links[i].snapshot.phase,
            LinkPhase::Authenticating | LinkPhase::SyncingTime | LinkPhase::Ready
        ) {
            return Err(SdkError::InvalidState {
                detail: "R1 link is not connected".into(),
            });
        }
        self.serial = (self.serial + 1) & 0xff;
        let wire = r1::encode_v2(module, cmd, sub, &payload, self.serial, status, "firmware")
            .map_err(|e| SdkError::Protocol {
                detail: e.to_string(),
            })?;
        if await_reply {
            self.links[i].pending = Some(Pending::R1 {
                sub,
                serial: self.serial,
            });
            self.links[i].pending_since_ms = None;
            self.operations.set_r1(sub, OperationStatus::Pending);
        }
        self.log_r1_tx(module, cmd, sub, &wire);
        self.push_effect(EffectKind::Write, Some(DeviceRole::R1), R1_WRITE, wire);
        Ok(())
    }
    fn send_setting(&mut self, field: u64, body: Vec<u8>) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready || self.links[0].pending.is_some() {
            return Err(SdkError::InvalidState {
                detail: "G2 is not ready or another request is pending".into(),
            });
        }
        let mut info = Vec::new();
        put_bytes(&mut info, field, &body);
        let magic = self.next_magic()?;
        self.links[0].pending = Some(Pending::SettingWrite {
            magic,
            info: info.clone(),
        });
        self.links[0].pending_since_ms = None;
        self.write_g2(DeviceRole::G2Right, 9, package(1, magic, 3, &info), true)
    }
    fn send_r1_action(
        &mut self,
        module: u8,
        cmd: u8,
        sub: u8,
        payload: Vec<u8>,
        status: u8,
    ) -> Result<()> {
        if self.links[2].snapshot.phase != LinkPhase::Ready
            || self.links[2].pending.is_some()
            || self.ring_flow.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "R1 is not ready or another request is pending".into(),
            });
        }
        let attempt_id = self
            .ring_state
            .action
            .attempt_id
            .checked_add(1)
            .ok_or_else(|| SdkError::InvalidState {
                detail: "R1 action identifier exhausted".into(),
            })?;
        self.write_r1(module, cmd, sub, payload, status, false)?;
        self.links[2].pending = Some(Pending::R1Action {
            module,
            cmd,
            sub,
            serial: self.serial,
        });
        self.ring_state.action = R1ActionStatus {
            attempt_id,
            generation: self.links[2].snapshot.generation,
            module,
            cmd,
            sub,
            serial: self.serial,
            phase: R1ActionPhase::Pending,
            error: None,
            error_code: None,
            provisioning: None,
            firmware_version: None,
        };
        self.links[2].pending_since_ms = None;
        Ok(())
    }
    fn check_ring_clock(&self) -> Result<()> {
        if self.clock_set {
            return Ok(());
        }
        Err(SdkError::InvalidState {
            detail: "A valid clock must be supplied before R1 time synchronization".into(),
        })
    }
    fn sync_r1(&mut self) -> Result<()> {
        let Ok(unix_sec) = u32::try_from(self.unix_sec) else {
            let detail = "R1 time synchronization requires a 32-bit Unix timestamp".to_owned();
            self.fail(DeviceRole::R1, detail.clone());
            return Err(SdkError::InvalidInput { detail });
        };
        let clock = even_protocol::mobile::DeviceTime {
            unix_sec,
            timezone_hours: (self.offset_minutes / 60) as i16,
        };
        self.write_r1(1, 0, 5, clock.r1_payload().to_vec(), 2, true)
    }
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct CompanionSession {
    inner: Mutex<State>,
}
impl Default for CompanionSession {
    fn default() -> Self {
        Self::new()
    }
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Values removed from every adapter failure before the session keeps it,
    /// such as an emulator token. Replaces the previous list.
    pub fn set_redacted_secrets(&self, secrets: Vec<String>) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.secrets = secrets;
        Ok(())
    }
    /// Last sanitized transport failure for a role, if any.
    pub fn transport_error_code(&self, role: DeviceRole) -> Option<TransportErrorCode> {
        self.inner.lock().unwrap().transport_errors[State::index(role)]
    }
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(State::default()),
        }
    }
    /// Restore non-secret ownership loaded by the application from durable storage.
    /// Persist `snapshot().ring_ownership` when its revision changes.
    pub fn restore_ring_ownership(&self, ownership: RingOwnership) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.restore_ring_ownership(ownership)
    }
    pub fn set_clock(&self, unix_sec: i64, offset_minutes: i32) -> Result<()> {
        self.set_clock_with_sleep_offset(unix_sec, offset_minutes, offset_minutes)
    }
    /// The demo sleep interval starts eight hours before the sample. Resolve
    /// its local offset separately when a daylight-saving change intervenes.
    pub fn set_clock_with_sleep_offset(
        &self,
        unix_sec: i64,
        offset_minutes: i32,
        sleep_offset_minutes: i32,
    ) -> Result<()> {
        // G2 uses 64-bit timestamps. R1 checks its own narrower wire format.
        if !(0..=253_402_300_799).contains(&unix_sec)
            || !(-1440..=1440).contains(&offset_minutes)
            || !(-1440..=1440).contains(&sleep_offset_minutes)
        {
            return Err(SdkError::InvalidInput {
                detail: "clock or time-zone offset out of range".into(),
            });
        }
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.unix_sec = unix_sec;
        s.wall_clock_anchor = s.now_clock;
        s.offset_minutes = offset_minutes;
        s.sleep_offset_minutes = sleep_offset_minutes;
        s.clock_set = true;
        Ok(())
    }
    pub fn set_bond_supported(&self, supported: bool) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.links[2].snapshot.phase != LinkPhase::Idle
            && s.links[2].snapshot.phase != LinkPhase::Failed
        {
            return Err(SdkError::InvalidState {
                detail: "set bond capability before connecting R1".into(),
            });
        }
        s.bond_supported = supported;
        Ok(())
    }
    /// Set only from the selected transport's explicitly advertised capability.
    pub fn set_modeled_ring_binding_supported(&self, supported: bool) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if supported && s.ring_flow.is_some() {
            return Err(SdkError::InvalidState {
                detail: "cannot change modeled ring binding capability during a ring operation"
                    .into(),
            });
        }
        s.modeled_ring_binding_supported = Some(supported);
        if !supported {
            s.revoke_modeled_ring_binding();
        }
        Ok(())
    }
    pub fn request_unbond(&self) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.bond_supported || s.links[2].snapshot.device_id.is_empty() {
            return Err(SdkError::InvalidState {
                detail: "R1 bond control is unavailable".into(),
            });
        }
        s.links[2].snapshot.bond_state = BondState::Pending;
        s.links[2].snapshot.bond_detail = None;
        s.push_effect(EffectKind::Unbond, Some(DeviceRole::R1), "", Vec::new());
        Ok(())
    }
    pub fn report_unbonded(
        &self,
        role: DeviceRole,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            return Ok(());
        }
        let error = error.map(|detail| {
            let (code, safe) = s.transport_failure(&detail, TransportErrorCode::BondFailed);
            s.transport_errors[State::index(role)] = Some(code);
            safe
        });
        let link = &mut s.links[State::index(role)].snapshot;
        link.bond_state = if error.is_some() {
            BondState::Failed
        } else {
            BondState::Unbonded
        };
        link.bond_detail = error;
        s.ring_unbond_finished(role, generation)?;
        Ok(())
    }
    pub fn start_scan(&self) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.scanning {
            s.scanning = true;
            s.devices.clear();
            s.push_effect(EffectKind::StartScan, None, "", vec![]);
        }
        Ok(())
    }
    pub fn report_scan_failed(&self, detail: String) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.scanning = false;
        s.error = Some(
            s.transport_failure(&detail, TransportErrorCode::TransportFailed)
                .1,
        );
        Ok(())
    }
    pub fn stop_scan(&self) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.scanning {
            s.scanning = false;
            s.push_effect(EffectKind::StopScan, None, "", vec![]);
        }
        Ok(())
    }
    pub fn report_discovered(
        &self,
        role: DeviceRole,
        device_id: String,
        name: String,
        rssi: i32,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.scanning {
            let device = DiscoveredDevice {
                role,
                device_id: device_id.clone(),
                name,
                rssi,
            };
            if let Some(old) = s.devices.iter_mut().find(|d| d.device_id == device_id) {
                *old = device;
            } else {
                s.devices.push(device);
            }
        }
        Ok(())
    }
    /// Attach an advertised MAC to a current scan result when the transport exposes one.
    /// iOS CoreBluetooth identifiers do not imply a MAC and should not be supplied here.
    pub fn report_device_address(
        &self,
        role: DeviceRole,
        device_id: String,
        address: String,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.remember_device_address(role, &device_id, &address)
    }
    pub fn connect(&self, role: DeviceRole, device_id: String) -> Result<()> {
        if device_id.is_empty() {
            return Err(SdkError::InvalidInput {
                detail: "device id is empty".into(),
            });
        }
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.owns_install(role) {
            return Err(SdkError::InvalidState {
                detail: "G2 firmware installation is active".into(),
            });
        }
        let i = State::index(role);
        if !matches!(
            s.links[i].snapshot.phase,
            LinkPhase::Idle | LinkPhase::Failed
        ) {
            return Err(SdkError::InvalidState {
                detail: "role already connected or connecting".into(),
            });
        }
        s.clear_link_error(role);
        s.reset_glass_services(role);
        if !s.ota_restarting(role) && s.ota.as_ref().is_some_and(|o| o.role == role) {
            s.end_ota(Some("G2 link closed during update"));
        }
        s.discard_role_work(role);
        s.operations.reset(role);
        let verified_device = s
            .devices
            .iter()
            .find(|device| device.device_id == device_id)
            .filter(|device| {
                device.role == role && classify_device(device.name.clone()) == Some(role)
            })
            .cloned();
        let l = &mut s.links[i];
        l.recovery = None;
        l.snapshot.device_id = device_id;
        l.verified_device = verified_device;
        l.prepare_connection();
        s.push_effect(EffectKind::Connect, Some(role), "", vec![]);
        Ok(())
    }
    pub fn disconnect(&self, role: DeviceRole) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.release_role(role);
        Ok(())
    }
    pub fn set_mtu(&self, role: DeviceRole, generation: u64, mtu: u16) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.current(role, generation) {
            s.links[State::index(role)].snapshot.mtu = mtu.clamp(23, 517);
        }
        Ok(())
    }
    /// Retry a previously discovered role using its last device identifier.
    pub fn retry(&self, role: DeviceRole) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.owns_install(role) {
            return Err(SdkError::InvalidState {
                detail: "G2 firmware installation is active".into(),
            });
        }
        let i = State::index(role);
        if !matches!(
            s.links[i].snapshot.phase,
            LinkPhase::Idle | LinkPhase::Failed
        ) || s.links[i].snapshot.device_id.is_empty()
        {
            return Err(SdkError::InvalidState {
                detail: "role has no disconnected device to retry".into(),
            });
        }
        s.discard_role_work(role);
        s.operations.reset(role);
        s.clear_link_error(role);
        let link = &mut s.links[i];
        link.recovery = None;
        link.prepare_connection();
        s.push_effect(EffectKind::Connect, Some(role), "", Vec::new());
        Ok(())
    }
    /// Retry R1 pairing on the same still-open transport generation.
    pub fn retry_r1_pair(&self, generation: u64) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        let link = &s.links[2];
        if link.snapshot.generation != generation
            || !link.transport_open
            || !matches!(link.snapshot.phase, LinkPhase::Ready | LinkPhase::Failed)
            || link.pending.is_some()
            || s.ring_flow.is_some()
        {
            return Err(SdkError::InvalidState {
                detail: "R1 pairing retry requires the same open link with no pending operation"
                    .into(),
            });
        }
        s.clear_link_error(DeviceRole::R1);
        let link = &mut s.links[2];
        link.recovery = None;
        link.snapshot.authenticated = false;
        link.snapshot.time_synced = false;
        link.snapshot.error = None;
        link.auth_attempts = 0;
        if s.bond_supported {
            s.links[2].snapshot.phase = LinkPhase::Bonding;
            s.links[2].snapshot.bond_state = BondState::Pending;
            s.push_effect(EffectKind::Bond, Some(DeviceRole::R1), "", vec![]);
            Ok(())
        } else {
            s.links[2].snapshot.phase = LinkPhase::Authenticating;
            s.links[2].snapshot.bond_state = BondState::Skipped;
            s.write_r1(1, 0, 8, vec![1], 0, true)
        }
    }
    pub fn report_connected(&self, role: DeviceRole, generation: u64, mtu: u16) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            s.ignore_late_result(role, generation);
            return Ok(());
        }
        let l = &mut s.links[State::index(role)];
        if l.snapshot.phase != LinkPhase::Connecting {
            return Ok(());
        }
        l.transport_open = true;
        l.ota_supported = None;
        l.ota_batch = false;
        l.snapshot.mtu = mtu.clamp(23, 517);
        l.snapshot.phase = LinkPhase::Subscribing;
        if let Some(ota) = s.ota.as_mut()
            && ota.role == role
            && let Some(dedicated) = &mut ota.dedicated
        {
            if mtu < 243 {
                s.end_ota(Some("G2 OTA requires an ATT MTU of at least 243"));
            } else {
                dedicated.setup = firmware::dedicated::Setup::Data;
                s.push_effect(EffectKind::Subscribe, Some(role), G2_OTA_NOTIFY, Vec::new());
            }
            return Ok(());
        }
        s.push_effect(
            EffectKind::Subscribe,
            Some(role),
            if role == DeviceRole::R1 {
                R1_NOTIFY
            } else {
                G2_NOTIFY
            },
            vec![],
        );
        Ok(())
    }
    pub fn report_subscribed(
        &self,
        role: DeviceRole,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            s.ignore_late_result(role, generation);
            return Ok(());
        }
        let error = error.map(|detail| {
            let (code, safe) = s.transport_failure(&detail, TransportErrorCode::SubscriptionFailed);
            s.transport_errors[State::index(role)] = Some(code);
            safe
        });
        if s.owns_install(role) {
            s.install_subscribed(role, error);
            return Ok(());
        }
        if s.ota
            .as_ref()
            .is_some_and(|o| o.role == role && !o.subscribed)
        {
            if let Some(error) = error {
                if let Some(ota) = s.ota.as_mut() {
                    ota.transfer.abort(error);
                }
                let now = s.clock();
                s.ota_pump(now)?;
            } else {
                if let Some(ota) = s.ota.as_mut() {
                    ota.subscribed = true;
                }
                let now = s.clock();
                s.ota_pump(now)?;
            }
            return Ok(());
        }
        if s.links[State::index(role)].snapshot.phase != LinkPhase::Subscribing {
            return Ok(());
        }
        let index = State::index(role);
        let optional_file = role == DeviceRole::G2Right && s.links[index].subscription_step == 1;
        if let Some(error) = error
            && !optional_file
        {
            s.fail(role, error);
            return Ok(());
        }
        if role != DeviceRole::R1 && s.links[index].subscription_step == 0 {
            s.links[index].subscription_step = 1;
            s.push_effect(
                EffectKind::Subscribe,
                Some(role),
                if role == DeviceRole::G2Right {
                    G2_FILE_NOTIFY
                } else {
                    G2_RENDER_NOTIFY
                },
                Vec::new(),
            );
            return Ok(());
        }
        if role != DeviceRole::G2Left && !s.clock_set {
            return Err(SdkError::InvalidState {
                detail: "set_clock must be called before subscribing".into(),
            });
        }
        match role {
            DeviceRole::G2Left => {
                s.links[1].mark_ready();
            }
            DeviceRole::G2Right => {
                s.begin_g2_auth()?;
            }
            DeviceRole::R1 => {
                if s.bond_supported {
                    s.links[2].snapshot.phase = LinkPhase::Bonding;
                    s.links[2].snapshot.bond_state = BondState::Pending;
                    s.push_effect(EffectKind::Bond, Some(role), "", Vec::new());
                } else {
                    s.links[2].snapshot.bond_state = BondState::Skipped;
                    s.links[2].snapshot.phase = LinkPhase::Authenticating;
                    s.write_r1(1, 0, 8, vec![1], 0, true)?;
                }
            }
        }
        Ok(())
    }
    pub fn report_bonded(
        &self,
        role: DeviceRole,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if role != DeviceRole::R1
            || !s.current(role, generation)
            || s.links[2].snapshot.phase != LinkPhase::Bonding
        {
            return Ok(());
        }
        let error = error.map(|detail| {
            let (code, safe) = s.transport_failure(&detail, TransportErrorCode::BondFailed);
            s.transport_errors[2] = Some(code);
            safe
        });
        s.links[2].snapshot.bond_state = if error.is_some() {
            BondState::Failed
        } else {
            BondState::Bonded
        };
        s.links[2].snapshot.bond_detail = error;
        s.links[2].snapshot.phase = LinkPhase::Authenticating;
        s.write_r1(1, 0, 8, vec![1], 0, true)
    }
    /// Only retryable bridge socket losses start recovery. A peer that closed
    /// the link itself never does: `detail` starts with `connection_closed` or
    /// `disconnected` for it, and `retryable` is ignored. Tick the session while
    /// disconnected. Explicit disconnect, new selection or shutdown cancels retries.
    pub fn report_transport_lost(
        &self,
        role: DeviceRole,
        generation: u64,
        detail: String,
        retryable: bool,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            return Ok(());
        }
        let retryable = retryable && !closed_by_peer(&detail);
        let (code, detail) = s.transport_failure(&detail, TransportErrorCode::Disconnected);
        let detail = code.loss_detail(detail);
        s.transport_errors[State::index(role)] = Some(code);
        let i = State::index(role);
        s.links[i].transport_open = false;
        s.check_reboot_ack(role);
        let restarting = s.ota_restarting(role);
        let phase = s.links[i].snapshot.phase;
        if matches!(phase, LinkPhase::Idle | LinkPhase::Failed) {
            return Ok(());
        }
        if s.owns_install(role) && !restarting {
            s.retry_install(&detail);
            return Ok(());
        }
        let retry = !restarting && retryable && phase == LinkPhase::Ready;
        s.reset_glass_services(role);
        if !s.ota_restarting(role) && s.ota.as_ref().is_some_and(|o| o.role == role) {
            s.end_ota(Some("G2 link closed during update"));
        }
        s.discard_role_work(role);
        s.operations.reset(role);
        let now = s.now_clock;
        let link = &mut s.links[i];
        link.snapshot.authenticated = false;
        link.snapshot.time_synced = false;
        link.pending = None;
        link.pending_since_ms = None;
        link.reassembler.clear();
        if restarting {
            link.recovery = None;
            link.snapshot.phase = LinkPhase::Idle;
            link.snapshot.error = None;
        } else if retry {
            link.recovery = Some(Recovery {
                attempt: 1,
                wait: None,
            });
            link.prepare_connection();
            s.push_effect(EffectKind::Connect, Some(role), "", Vec::new());
        } else {
            if retryable {
                link.schedule_retry(now);
            } else {
                link.recovery = None;
            }
            link.snapshot.phase = LinkPhase::Failed;
            link.snapshot.error = Some(detail.clone());
            s.error = Some(detail);
        }
        Ok(())
    }
    pub fn report_disconnected(
        &self,
        role: DeviceRole,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            return Ok(());
        }
        let error = error.map(|detail| {
            let (code, safe) = s.transport_failure(&detail, TransportErrorCode::Disconnected);
            s.transport_errors[State::index(role)] = Some(code);
            if code == TransportErrorCode::MtuFailed {
                s.log_session_summary("MTU_FAILED", role, 0, 0, safe.clone());
            }
            code.loss_detail(safe)
        });
        let index = State::index(role);
        s.links[index].transport_open = false;
        s.check_reboot_ack(role);
        // A reboot after the final END closes the bearer itself. Retire it
        // here while the installation timer continues, so completion does
        // not issue a second disconnect against a stale connection ID.
        if s.owns_install(role) && !s.ota_restarting(role) {
            s.retry_install(error.as_deref().unwrap_or("G2 OTA link disconnected"));
            return Ok(());
        }
        if s.links[index].snapshot.phase == LinkPhase::Failed {
            return Ok(());
        }
        s.reset_glass_services(role);
        if !s.ota_restarting(role) && s.ota.as_ref().is_some_and(|o| o.role == role) {
            s.end_ota(Some("G2 link closed during update"));
        }
        s.discard_role_work(role);
        s.operations.reset(role);
        let error = if s.ota_restarting(role) { None } else { error };
        let now = s.now_clock;
        let link = &mut s.links[State::index(role)];
        link.snapshot.phase = if error.is_some() {
            link.schedule_retry(now);
            LinkPhase::Failed
        } else {
            link.recovery = None;
            LinkPhase::Idle
        };
        link.snapshot.authenticated = false;
        link.snapshot.time_synced = false;
        link.snapshot.error = error;
        link.pending = None;
        link.reassembler.clear();
        Ok(())
    }
    /// Complete one specific write effect. Duplicate and stale completions are ignored.
    pub fn report_effect_result(
        &self,
        effect_id: u64,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if let Some((role, expected_generation)) = s.pending_writes.get(&effect_id).copied()
            && expected_generation == generation
        {
            if s.confirmed_writes.remove(&effect_id) {
                s.pending_writes.remove(&effect_id);
                return Ok(());
            }
            let error = error.map(|detail| {
                let (code, safe) = s.transport_failure(&detail, TransportErrorCode::WriteFailed);
                if s.current(role, generation) {
                    s.transport_errors[State::index(role)] = Some(code);
                }
                safe
            });
            s.pending_writes.remove(&effect_id);
            s.raw_unsubmitted.remove(&effect_id);
            let is_raw = s.raw_writes.remove(&effect_id);
            if s.current(role, generation) {
                s.device_settings_write_finished(effect_id, error.as_deref());
                if is_raw {
                    return Ok(());
                }
                if s.notification_write_finished(effect_id, error.as_deref())? {
                    return Ok(());
                }
                if s.efs_writes.contains(&effect_id) {
                    return s.efs_write_finished(effect_id, error.as_deref());
                }
                if s.ota
                    .as_mut()
                    .is_some_and(|ota| ota.heartbeats.remove(&effect_id))
                {
                    return Ok(());
                }
                s.ota_write_finished(effect_id, error.as_deref())?;
                if s.ring_write_finished(effect_id, generation, error.as_deref()) {
                    return Ok(());
                }
            }
            if s.current(role, generation)
                && let Some(error) = error
            {
                s.fail(role, error);
            }
        }
        Ok(())
    }
    pub fn report_write_result(
        &self,
        role: DeviceRole,
        generation: u64,
        error: Option<String>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if let Some(effect_id) = s
            .pending_writes
            .iter()
            .filter(|(_, entry)| **entry == (role, generation))
            .map(|(id, _)| *id)
            .min()
        {
            drop(s);
            return self.report_effect_result(effect_id, generation, error);
        }
        if s.current(role, generation)
            && let Some(detail) = error
        {
            let (code, safe) = s.transport_failure(&detail, TransportErrorCode::WriteFailed);
            s.transport_errors[State::index(role)] = Some(code);
            s.fail(role, safe);
        }
        Ok(())
    }
    pub fn receive_notification(
        &self,
        role: DeviceRole,
        generation: u64,
        characteristic: String,
        data: Vec<u8>,
        now_ms: i64,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        let i = State::index(role);
        if !s.current(role, generation) || !s.links[i].transport_open {
            s.ignore_late_notification(role, generation, data.len() as u64);
            return Ok(());
        }
        s.observe_time(now_ms);
        if characteristic.eq_ignore_ascii_case(G2_OTA_NOTIFY) {
            if let Some(ack) = even_protocol::g2::ota::parse_ota_ack(&data) {
                if s.events.len() >= 512 {
                    s.events.remove(0);
                }
                s.events.push(ProtocolEvent {
                    role,
                    generation,
                    characteristic,
                    service: Some(ack.sid),
                    payload: data,
                    received_at_ms: now_ms,
                });
                if let Some(ota) = s.ota.as_mut()
                    && ota.role == role
                {
                    if ota.writes.is_empty() {
                        ota.acknowledge(&ack, now_ms.max(0) as u64);
                    } else {
                        ota.buffered.push((ack, now_ms.max(0) as u64));
                    }
                }
                s.ota_pump(now_ms.max(0) as u64)?;
            }
            return Ok(());
        }
        if role == DeviceRole::R1 {
            if !characteristic.eq_ignore_ascii_case(R1_NOTIFY) {
                return Ok(());
            }
            let decoded = r1::decode_frame_struct(&data, None, true, true).map_err(|e| {
                SdkError::Protocol {
                    detail: e.to_string(),
                }
            })?;
            if s.events.len() >= 512 {
                s.events.remove(0);
            }
            s.events.push(ProtocolEvent {
                role,
                generation,
                characteristic: characteristic.clone(),
                service: None,
                payload: data.clone(),
                received_at_ms: now_ms,
            });
            if s.hardware_bind_receive(&decoded, generation) {
                return Ok(());
            }
            let pending = s.links[i].pending.clone();
            if let Some(Pending::R1 { sub, serial }) = pending {
                if decoded.module != 1
                    || decoded.cmd != 0
                    || decoded.sub != sub
                    || decoded.serial != serial
                    || !decoded.ack()
                {
                    return Ok(());
                }
                if let Some(label) = match sub {
                    8 => Some("R1_PAIR_AUTH_RX"),
                    5 => Some("R1_TIME_SYNC_RX"),
                    _ => None,
                } {
                    s.log_session_status(label, role, data.len() as u64, 1);
                }
                if !decoded.ok() {
                    s.fail(
                        role,
                        format!("R1 rejected command status 0x{:02x}", decoded.status),
                    );
                    return Ok(());
                }
                s.links[i].pending = None;
                s.operations.set_r1(sub, OperationStatus::Ok);
                if sub == 8 {
                    s.links[i].snapshot.authenticated = true;
                    s.links[i].snapshot.phase = LinkPhase::SyncingTime;
                    s.sync_r1()?;
                } else if sub == 5 {
                    s.links[i].snapshot.time_synced = true;
                    s.links[i].mark_ready();
                }
            } else if let Some(Pending::R1Daily {
                cmd,
                serial,
                include_temperature,
            }) = pending
            {
                if decoded.module == 2
                    && decoded.cmd == cmd
                    && decoded.sub == 1
                    && decoded.serial == serial
                    && decoded.ack()
                {
                    s.links[i].pending = None;
                    if !decoded.ok() {
                        let detail = format!(
                            "R1 daily health rejected command status 0x{:02x}",
                            decoded.status
                        );
                        s.fail_r1_action_with_code(detail.clone(), R1ActionErrorCode::AckRejected);
                        s.links[i].snapshot.error = Some(detail.clone());
                        s.error = Some(detail);
                    } else {
                        let next = match cmd {
                            5 => Some(6),
                            6 if include_temperature => Some(3),
                            _ => None,
                        };
                        if let Some(next) = next {
                            s.write_r1(2, next, 1, vec![0; 4], 0, false)?;
                            s.links[i].pending = Some(Pending::R1Daily {
                                cmd: next,
                                serial: s.serial,
                                include_temperature,
                            });
                            s.ring_state.action.cmd = next;
                            s.ring_state.action.serial = s.serial;
                            s.links[i].pending_since_ms = None;
                        } else {
                            s.ring_state.action.phase = R1ActionPhase::Succeeded;
                            s.ring_state.action.error = None;
                            s.ring_state.action.error_code = None;
                        }
                    }
                }
            } else if let Some(Pending::R1Action {
                module,
                cmd,
                sub,
                serial,
            }) = pending
                && decoded.module == module
                && decoded.cmd == cmd
                && decoded.sub == sub
                && decoded.serial == serial
                && decoded.ack()
            {
                s.links[i].pending = None;
                if !decoded.ok() {
                    let detail = format!("R1 rejected command status 0x{:02x}", decoded.status);
                    if !s.advance_r1_history(Some(detail.clone()))? {
                        s.fail_r1_action_with_code(detail.clone(), R1ActionErrorCode::AckRejected);
                        s.links[i].snapshot.error = Some(detail);
                    }
                } else if s.advance_r1_history(None)? {
                    // The next history query, if any, is now pending.
                } else if module == 1 && cmd == 0 && sub == 2 {
                    let bytes = &decoded.payload[..decoded.payload.len().min(16)];
                    let end = bytes
                        .iter()
                        .position(|&value| value == 0)
                        .unwrap_or(bytes.len());
                    match std::str::from_utf8(&bytes[..end])
                        .ok()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                    {
                        Some(version) => {
                            s.ring_state.firmware = Some((generation, version.to_owned()));
                            s.ring_state.action.phase = R1ActionPhase::Succeeded;
                            s.ring_state.action.error = None;
                            s.ring_state.action.error_code = None;
                            s.ring_state.action.firmware_version = Some(version.to_owned());
                        }
                        None => s.fail_r1_action_with_code(
                            "R1 firmware version response is invalid".into(),
                            R1ActionErrorCode::Protocol,
                        ),
                    }
                } else if module == 1 && cmd == 0 && sub == 11 {
                    if let Some(info) = even_protocol::r1::phone::provisioning_status(&decoded) {
                        s.ring_state.action.phase = R1ActionPhase::Succeeded;
                        s.ring_state.action.error = None;
                        s.ring_state.action.error_code = None;
                        s.ring_state.action.provisioning = Some(R1ProvisioningStatus {
                            status: info.status,
                            prefix_byte: info.prefix_byte,
                            uuid: info.uuid,
                        });
                    } else {
                        s.fail_r1_action_with_code(
                            "R1 provisioning status response is missing its payload".into(),
                            R1ActionErrorCode::Protocol,
                        );
                    }
                } else {
                    s.ring_state.action.phase = R1ActionPhase::Succeeded;
                    s.ring_state.action.error = None;
                    s.ring_state.action.error_code = None;
                }
            }
            s.gomore_observe(&decoded);
            s.ring_receive(&decoded, generation)?;
        } else {
            if role == DeviceRole::G2Left && characteristic.eq_ignore_ascii_case(G2_RENDER_NOTIFY) {
                s.ai_microphone(&data, now_ms)?;
                if s.events.len() >= 512 {
                    s.events.remove(0);
                }
                s.events.push(ProtocolEvent {
                    role,
                    generation,
                    characteristic,
                    service: None,
                    payload: data,
                    received_at_ms: now_ms,
                });
                return Ok(());
            }
            if !characteristic.eq_ignore_ascii_case(G2_NOTIFY)
                && !(role == DeviceRole::G2Right
                    && characteristic.eq_ignore_ascii_case(G2_FILE_NOTIFY))
            {
                return Ok(());
            }
            let bad_frames = s.links[i].reassembler.dropped_bad_frames;
            let message = match s.links[i].reassembler.feed(&data, Some(now_ms)) {
                Some(m) => m,
                None => {
                    if s.links[i].reassembler.dropped_bad_frames != bad_frames {
                        let detail = "g2_frame_parse: malformed G2 frame".to_owned();
                        s.links[i].snapshot.error = Some(detail.clone());
                        s.error = Some(detail);
                        s.log_session_status("G2_FRAME_UNPARSEABLE", role, data.len() as u64, 1);
                    }
                    return Ok(());
                }
            };
            if message.crc_ok && message.result_code != 0 {
                s.log_session_summary(
                    "G2_RESULT_REJECTED",
                    role,
                    message.payload.len() as u64,
                    message.packet_count as u32,
                    format!(
                        "G2 service 0x{:02x} returned result code {}",
                        message.sid, message.result_code
                    ),
                );
            }
            let matched_notification = message.crc_ok
                && role == DeviceRole::G2Right
                && message.sid == 4
                && s.notification_reply(message.result_code, &message.payload, now_ms)?;
            // A delayed notification-service rejection belongs to its original
            // request and must not tear down unrelated work on the same lens.
            if message.crc_ok
                && role == DeviceRole::G2Right
                && message.sid == 4
                && message.result_code != 0
            {
                return Ok(());
            }
            if message.crc_ok
                && message.result_code != 0
                && role == DeviceRole::G2Right
                && matches!(message.sid, 7 | 0xe0)
                && s.ai_rejected(message.sid, &message.payload, message.result_code.into())?
            {
                if message.sid == 7 {
                    s.reject_g2(role, &message);
                }
                return Ok(());
            }
            if message.crc_ok
                && message.result_code != 0
                && role == DeviceRole::G2Right
                && s.device_settings_receive(
                    message.sid,
                    &message.payload,
                    message.result_code,
                    (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                        as u64,
                    message.packet_count as u32,
                )?
            {
                return Ok(());
            }
            if message.crc_ok
                && role == DeviceRole::G2Right
                && message.result_code != 0
                && s.app_frame_rejected(message.sid, &message.payload, message.result_code)?
            {
                return Ok(());
            }
            if !message.crc_ok {
                s.fail(role, "G2 rejected or corrupted a frame".into());
                return Ok(());
            }
            if message.result_code != 0 {
                s.reject_g2(role, &message);
                return Ok(());
            }
            if s.events.len() >= 512 {
                s.events.remove(0);
            }
            s.events.push(ProtocolEvent {
                role,
                generation,
                characteristic,
                service: Some(message.sid),
                payload: message.payload.clone(),
                received_at_ms: now_ms,
            });
            s.observe_glasses_status(role, message.sid, &message.payload, now_ms);
            if role == DeviceRole::G2Left && matches!(message.sid, 0x80 | 9) {
                let fields = parse_fields(&message.payload)?;
                let command = get_varint(&fields, 1);
                let label = match (message.sid, command) {
                    (0x80, Some(4)) if get_bytes(&fields, 3).is_some() => Some("G2_AUTH_RX"),
                    (0x80, Some(132)) if get_bytes(&fields, 132).is_some() => {
                        Some("G2_HEARTBEAT_REPORT_RX")
                    }
                    (9, Some(2)) if get_bytes(&fields, 4).is_some() => Some("G2_CFG_REPORT_RX"),
                    _ => None,
                };
                let auth_result = (label == Some("G2_AUTH_RX"))
                    .then(|| get_bytes(&fields, 3))
                    .flatten()
                    .and_then(|body| parse_fields(body).ok())
                    .map(|body| get_varint(&body, 3).unwrap_or(0));
                s.apply_left_settings_report(message.sid, &message.payload)?;
                if let Some(label) = label {
                    s.log_session_summary(
                        label,
                        role,
                        (message.payload.len()
                            + message.packet_count * g2::HEADER_SIZE
                            + g2::CRC_SIZE) as u64,
                        message.packet_count as u32,
                        auth_result.map_or_else(String::new, |result| format!("result={result}")),
                    );
                }
            }
            if role == DeviceRole::G2Right
                && message.sid == 9
                && let Some(Pending::Setting { magic }) = s.links[i].pending
            {
                let fields = parse_fields(&message.payload)?;
                if get_varint(&fields, 1) == Some(2)
                    && get_varint(&fields, 2) == Some(magic as u64)
                    && get_bytes(&fields, 4).is_some()
                {
                    s.log_session_status(
                        "G2_CFG_REPORT_RX",
                        role,
                        (message.payload.len()
                            + message.packet_count * g2::HEADER_SIZE
                            + g2::CRC_SIZE) as u64,
                        message.packet_count as u32,
                    );
                }
            }
            if role == DeviceRole::G2Right
                && s.device_settings_receive(
                    message.sid,
                    &message.payload,
                    0,
                    (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                        as u64,
                    message.packet_count as u32,
                )?
            {
                return Ok(());
            }
            if matched_notification {
                return Ok(());
            }
            if role == DeviceRole::G2Right
                && (matches!(message.sid, 5 | 6 | 13 | 19 | 48)
                    || matches!(message.sid, 11 | 12)
                        && s.links[i].snapshot.phase == LinkPhase::Ready)
            {
                s.app_notification(message.sid, &message.payload, now_ms)?;
            }
            if role == DeviceRole::G2Right && message.sid == 18 {
                s.note_inbound(&message.payload)?;
            }
            if role == DeviceRole::G2Right && message.sid == 31 {
                return s.dashboard_inbound(&message.payload, now_ms);
            }
            if role == DeviceRole::G2Right && message.sid == 8 {
                s.navigation_inbound(&message.payload, now_ms)?;
            }
            if role == DeviceRole::G2Right && message.sid == 0xe0 {
                s.ai_hub_receive(&message.payload, now_ms)?;
                return s.hub_notification(&message.payload, now_ms);
            }
            if role == DeviceRole::G2Right && message.sid == 7 {
                s.ai_receive(&message.payload, now_ms)?;
            }
            if role == DeviceRole::G2Right && matches!(message.sid, 0xc4 | 0xc5) {
                s.efs_response(message.sid, message.payload.clone())?;
            }
            let pending = s.links[i].pending.clone();
            if let Some(Pending::G2 { command, magic }) = pending {
                if message.sid != 0x80 {
                    return Ok(());
                }
                let fields = parse_fields(&message.payload)?;
                if get_varint(&fields, 1) != Some(command)
                    || get_varint(&fields, 2) != Some(magic as u64)
                {
                    return Ok(());
                }
                if let Some(label) = match command {
                    4 => Some("G2_AUTH_RX"),
                    5 => Some("G2_PIPE_ROLE_RX"),
                    128 => Some("G2_TIME_SYNC_RX"),
                    _ => None,
                } {
                    s.log_session_status(
                        label,
                        role,
                        (message.payload.len()
                            + message.packet_count * g2::HEADER_SIZE
                            + g2::CRC_SIZE) as u64,
                        message.packet_count as u32,
                    );
                }
                let field = match command {
                    4 => 3,
                    5 => 4,
                    128 => 128,
                    _ => return Ok(()),
                };
                let body = get_bytes(&fields, field).ok_or_else(|| SdkError::Protocol {
                    detail: "missing G2 response payload".into(),
                })?;
                let nested = parse_fields(body)?;
                let result_field = if command == 5 { 2 } else { 3 };
                if get_varint(&nested, result_field).unwrap_or(0) != 0 {
                    s.fail(role, format!("G2 command {command} rejected"));
                    return Ok(());
                }
                s.links[i].pending = None;
                s.confirm_setup_writes();
                s.operations.set_g2(command, OperationStatus::Ok);
                match command {
                    4 => {
                        s.links[i].snapshot.authenticated = true;
                        s.links[i].snapshot.phase = LinkPhase::Configuring;
                        s.devcfg(5, 4, &[8, 1])?;
                    }
                    5 => {
                        s.links[i].snapshot.phase = LinkPhase::SyncingTime;
                        let mut body = Vec::new();
                        put_int(&mut body, 1, s.unix_sec as u64);
                        put_int(&mut body, 2, (s.offset_minutes / 15) as i64 as u64);
                        s.devcfg(128, 128, &body)?;
                    }
                    128 => {
                        s.links[i].snapshot.time_synced = true;
                        if s.links[i].snapshot.phase == LinkPhase::SyncingTime {
                            s.links[i].snapshot.phase = LinkPhase::Configuring;
                            s.setting_request()?;
                        }
                    }
                    _ => {}
                }
            } else if let Some(Pending::App {
                service,
                magic,
                sent_command,
                ..
            }) = pending
            {
                if message.sid != service {
                    return Ok(());
                }
                let fields = parse_fields(&message.payload)?;
                if get_varint(&fields, 2) != Some(magic as u64) {
                    return Ok(());
                }
                let command = get_varint(&fields, 1);
                let response = match service {
                    10 | 11 | 18 | 19 => {
                        glass_apps::app_response(&fields, service, command, sent_command)?
                    }
                    4 => {
                        if command == Some(sent_command) {
                            get_bytes(&fields, 6)
                                .map(|b| parse_fields(b).map(|f| get_varint(&f, 2).unwrap_or(0)))
                                .transpose()?
                        } else if command == Some(161) {
                            if let Some(b) = get_bytes(&fields, 5) {
                                let f = parse_fields(b)?;
                                if get_varint(&f, 1) == Some(sent_command) {
                                    Some(get_varint(&f, 2).unwrap_or(0))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                    5 => {
                        if let Some(body) = get_bytes(&fields, 7) {
                            Some(get_varint(&parse_fields(body)?, 1).unwrap_or(0))
                        } else if let Some(body) = get_bytes(&fields, 5) {
                            let ack = parse_fields(body)?;
                            if get_varint(&ack, 1) != Some(sent_command) {
                                return Ok(());
                            }
                            Some(get_varint(&ack, 2).unwrap_or(0))
                        } else {
                            None
                        }
                    }
                    6 => {
                        if command == Some(166) {
                            get_bytes(&fields, 12)
                                .map(|body| {
                                    parse_fields(body).map(|f| get_varint(&f, 1).unwrap_or(0))
                                })
                                .transpose()?
                        } else {
                            None
                        }
                    }
                    12 => {
                        if let Some(body) = get_bytes(&fields, 9) {
                            let f = parse_fields(body)?;
                            if get_varint(&f, 1) == Some(sent_command) {
                                Some(get_varint(&f, 2).unwrap_or(0))
                            } else {
                                None
                            }
                        } else if command == Some(sent_command) && sent_command == 1 {
                            get_bytes(&fields, 3)
                                .map(|body| {
                                    parse_fields(body).map(|f| get_varint(&f, 6).unwrap_or(0))
                                })
                                .transpose()?
                        } else if command == Some(sent_command) {
                            get_bytes(&fields, 4)
                                .map(|body| {
                                    parse_fields(body).map(|f| get_varint(&f, 4).unwrap_or(0))
                                })
                                .transpose()?
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(code) = response {
                    s.links[i].pending = None;
                    if code == 0 {
                        s.app_confirmed(service, sent_command)?;
                        if service == 5 {
                            s.apps.translation.confirm(sent_command, now_ms);
                        }
                    }
                    if code != 0 {
                        let detail = format!("G2 service {service} rejected command ({code})");
                        if service == 19 {
                            s.apps.audio_error = Some(AudioReportErrorCode::Rejected);
                        }
                        if service == 10 && sent_command == 4 {
                            s.apps.transcribe_close = AppOperationPhase::Failed;
                        }
                        if service == 5 {
                            s.apps.translation.reject(detail.clone());
                        }
                        s.links[i].snapshot.error = Some(detail.clone());
                        s.error = Some(detail);
                    }
                }
            } else if let Some(Pending::DevCfgAction { command, magic }) = pending {
                if message.sid != 0x80 {
                    return Ok(());
                }
                let fields = parse_fields(&message.payload)?;
                if get_varint(&fields, 1) == Some(command)
                    && get_varint(&fields, 2) == Some(magic as u64)
                {
                    let mut success = true;
                    if command == 6 {
                        let Some(body) = get_bytes(&fields, 5) else {
                            return Ok(());
                        };
                        let fields = parse_fields(body)?;
                        if let Some(code) = get_varint(&fields, 5).filter(|code| *code != 0) {
                            success = false;
                            let detail = format!("G2 ring info rejected ({code})");
                            s.links[i].snapshot.error = Some(detail.clone());
                            s.error = Some(detail);
                        }
                    }
                    if command == 9 {
                        let Some(body) = get_bytes(&fields, 8) else {
                            return Ok(());
                        };
                        let code = get_varint(&parse_fields(body)?, 3).unwrap_or(0);
                        if code != 0 {
                            success = false;
                            let detail = format!("G2 unpair rejected ({code})");
                            s.links[i].snapshot.error = Some(detail.clone());
                            s.error = Some(detail);
                        }
                    }
                    s.links[i].pending = None;
                    s.ring_g2_finished(command, magic, generation, success);
                }
            }
        }
        Ok(())
    }
    /// The moment [`tick`](Self::tick) next has work, on the clock its caller
    /// counts. Absent while nothing waits for time. A report or a command can
    /// start work, so tick after each one and read this again.
    pub fn next_deadline_ms(&self) -> Option<i64> {
        let s = self.inner.lock().unwrap();
        if s.closed {
            return None;
        }
        if s.follow_up {
            return Some(s.now_clock.unwrap_or(0));
        }
        s.next_deadline()
    }
    /// Advance timeout handling using epoch milliseconds from the platform clock.
    /// Call it when [`next_deadline_ms`](Self::next_deadline_ms) is reached.
    pub fn tick(&self, now_ms: i64) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        // An expired timer can free work that an earlier step of this tick
        // already passed over, so one more tick follows it.
        s.follow_up = s.next_deadline().is_some_and(|deadline| deadline <= now_ms);
        s.observe_time(now_ms);
        s.gomore_setup_tick();
        s.tick_recovery(now_ms);
        s.offline_pairing_tick(now_ms)?;
        s.ring_tick(now_ms)?;
        s.ring_requests_tick();
        if s.links[0].snapshot.phase == LinkPhase::Ready && s.ota.is_none() {
            let previous = *s.g2_heartbeat_ms.get_or_insert(now_ms);
            if previous > now_ms {
                s.g2_heartbeat_ms = Some(now_ms);
            } else if now_ms.saturating_sub(previous) >= G2_HEARTBEAT_MS {
                let magic = s.next_magic()?;
                s.write_g2(DeviceRole::G2Right, 0x80, package(14, magic, 13, &[]), true)?;
                s.g2_heartbeat_ms = Some(now_ms);
            }
        } else {
            s.g2_heartbeat_ms = None;
        }
        // The bridge models each lens as an independent controller. ACKs for
        // right-lens syncBoth traffic don't refresh the left controller watchdog.
        // Physical G2 links retain their original right-only heartbeat policy.
        let left = &s.links[State::index(DeviceRole::G2Left)].snapshot;
        if left.phase == LinkPhase::Ready && left.device_id == BRIDGE_LEFT_LENS && s.ota.is_none() {
            let generation = left.generation;
            if s.bridge_left_heartbeat.is_none_or(|(seen, last)| {
                seen != generation
                    || now_ms < last
                    || now_ms.saturating_sub(last) >= BRIDGE_LEFT_HEARTBEAT_MS
            }) {
                let magic = s.next_magic()?;
                s.write_g2(
                    DeviceRole::G2Left,
                    0x80,
                    package(14, magic, 13, &[8, 0]),
                    false,
                )?;
                s.bridge_left_heartbeat = Some((generation, now_ms));
            }
        } else {
            s.bridge_left_heartbeat = None;
        }
        // The left microphone remains live even when the right AI link is idle.
        if s.links[0].snapshot.phase == LinkPhase::Ready {
            s.tick_ai(now_ms)?;
        }
        s.expire_notification(now_ms)?;
        s.tick_hub(now_ms)?;
        s.tick_apps(now_ms)?;
        s.navigation_tick(now_ms)?;
        s.tick_dashboard(now_ms)?;
        let heartbeat = if let Some(ota) = s.ota.as_mut() {
            let now = now_ms.max(0) as u64;
            // An ACK alone cannot confirm the platform has completed every
            // write. Do not retry a possibly partial batch over the same link.
            if ota.write_deadline.is_some_and(|deadline| now >= deadline) {
                ota.transfer
                    .abort("write_timeout: G2 OTA write completion timed out");
            } else if ota.writes.is_empty() {
                ota.transfer.tick(now);
            }
            if ota.subscribed
                && ota
                    .last_heartbeat
                    .is_none_or(|previous| now_ms.saturating_sub(previous) >= G2_HEARTBEAT_MS)
            {
                ota.last_heartbeat = Some(now_ms);
                ota.transfer.heartbeat().map(|frames| (ota.role, frames))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((role, frames)) = heartbeat {
            for frame in frames {
                s.push_effect(EffectKind::Write, Some(role), G2_WRITE, frame);
                let id = s.next_effect_id;
                s.ota.as_mut().unwrap().heartbeats.insert(id);
            }
        }
        s.ota_pump(now_ms.max(0) as u64)?;
        if s.efs.as_ref().is_some_and(|t| !t.in_flight()) {
            s.efs_pump()?;
        }
        if s.efs.as_ref().is_some_and(|t| t.in_flight()) {
            let started = *s.efs_since.get_or_insert(now_ms);
            if now_ms < started {
                s.efs_since = Some(now_ms);
            } else if now_ms.saturating_sub(started) >= EFS_REPLY_MS {
                s.discard_efs_writes();
                if let Some(t) = s.efs.as_mut() {
                    t.timeout();
                }
                s.efs_pump()?;
            }
        }
        for role in [DeviceRole::G2Right, DeviceRole::G2Left, DeviceRole::R1] {
            let index = State::index(role);
            if s.links[index].pending.is_none() {
                s.links[index].pending_since_ms = None;
                continue;
            }
            let timeout = s.links[index].pending_timeout_ms();
            let started = *s.links[index].pending_since_ms.get_or_insert(now_ms);
            if now_ms < started {
                s.links[index].pending_since_ms = Some(now_ms);
                continue;
            }
            if now_ms.saturating_sub(started) < timeout {
                continue;
            }
            if role == DeviceRole::R1
                && s.expire_hardware_bind("Timed out waiting for R1 binding transport")
            {
                continue;
            }
            let pending = s.links[index].pending.take();
            s.links[index].pending_since_ms = None;
            if s.device_settings_timeout(role, pending.as_ref()) {
                continue;
            }
            if let Some(Pending::App {
                service,
                sent_command,
                retry: Some(ref retry),
                ..
            }) = pending
            {
                let magic = s.next_magic()?;
                let packet = retry.with_magic(magic)?;
                s.write_g2(role, service, packet, true)?;
                s.links[index].pending = Some(Pending::App {
                    service,
                    magic,
                    sent_command,
                    retry: None,
                });
                s.links[index].pending_since_ms = Some(now_ms);
                continue;
            }
            if matches!(pending, Some(Pending::App { service: 5, .. })) {
                s.apps
                    .translation
                    .reject("Timed out waiting for device response".into());
            }
            if matches!(pending, Some(Pending::App { service: 19, .. })) {
                s.apps.audio_error = Some(AudioReportErrorCode::Timeout);
            }
            if matches!(
                pending,
                Some(Pending::App {
                    service: 10,
                    sent_command: 4,
                    ..
                })
            ) {
                s.apps.transcribe_close = AppOperationPhase::Failed;
            }
            if matches!(pending, Some(Pending::Hub { .. })) {
                s.hub.cancel("Timed out waiting for EvenHub response");
                s.delivery.hub_failed();
            }
            if matches!(pending, Some(Pending::R1Daily { .. })) {
                s.fail_r1_action_with_code(
                    "Timed out waiting for device response".into(),
                    R1ActionErrorCode::AckTimeout,
                );
            }
            if matches!(pending, Some(Pending::R1Action { .. })) {
                if s.advance_r1_history(Some("Timed out waiting for device response".into()))? {
                    continue;
                }
                s.fail_r1_action_with_code(
                    "Timed out waiting for device response".into(),
                    R1ActionErrorCode::AckTimeout,
                );
            }
            match pending {
                Some(Pending::G2 { command: 4, .. }) if s.links[index].auth_attempts < 3 => {
                    s.links[index].auth_attempts += 1;
                    s.devcfg(4, 3, &[8, 1, 16, 4])?;
                }
                Some(Pending::Setting { .. })
                    if role == DeviceRole::G2Right
                        && s.links[index].snapshot.phase == LinkPhase::Configuring
                        && s.links[index].snapshot.device_id == "g2_r"
                        && !s.links[index].setup_settings_retried =>
                {
                    s.links[index].setup_settings_retried = true;
                    s.setting_request()?;
                    s.links[index].pending_since_ms = Some(now_ms);
                }
                Some(Pending::SettingWrite { .. })
                | Some(Pending::R1Action { .. })
                | Some(Pending::R1Daily { .. })
                | Some(Pending::Hub { .. })
                | Some(Pending::DevCfgAction { .. })
                | Some(Pending::App { .. }) => {
                    let detail = "Timed out waiting for device response".to_string();
                    s.links[index].snapshot.error = Some(detail.clone());
                    s.error = Some(detail);
                }
                Some(_) => s.fail(role, "Timed out waiting for device response".into()),
                None => {}
            }
        }
        Ok(())
    }
    pub fn send_g2(
        &self,
        role: DeviceRole,
        service: u8,
        payload: Vec<u8>,
        sync_both: bool,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.write_g2(role, service, payload, sync_both)
    }
    pub fn send_g2_message(
        &self,
        role: DeviceRole,
        service: u8,
        message: String,
        fields_json: String,
        sync_both: bool,
    ) -> Result<()> {
        let payload = encode_g2_message(message, fields_json)?;
        self.send_g2(role, service, payload, sync_both)
    }
    /// Write raw bytes to a characteristic on an active connection.
    pub fn send_raw(
        &self,
        role: DeviceRole,
        characteristic: String,
        data: Vec<u8>,
        with_response: bool,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.queue_raw(role, characteristic, data, with_response)?;
        Ok(())
    }
    /// Queue a raw write that may be cancelled until the platform claims it for submission.
    pub fn send_cancellable_raw(
        &self,
        role: DeviceRole,
        characteristic: String,
        data: Vec<u8>,
        with_response: bool,
    ) -> Result<u64> {
        let mut s = self.inner.lock().unwrap();
        let effect_id = s.queue_raw(role, characteristic, data, with_response)?;
        s.raw_unsubmitted.insert(effect_id);
        Ok(effect_id)
    }
    /// Claim a raw effect immediately before submitting it to the platform transport.
    /// The platform queue must serialize this call with cancellation and submission.
    pub fn mark_raw_effect_submitted(&self, effect_id: u64, generation: u64) -> bool {
        let mut s = self.inner.lock().unwrap();
        if s.closed
            || !matches!(s.pending_writes.get(&effect_id), Some((_, expected)) if *expected == generation)
        {
            return false;
        }
        s.raw_unsubmitted.remove(&effect_id)
    }
    /// Drop only a raw effect that has not been claimed for transport submission.
    pub fn cancel_unsubmitted_raw_effect(&self, effect_id: u64, generation: u64) -> bool {
        let mut s = self.inner.lock().unwrap();
        if s.closed
            || !matches!(s.pending_writes.get(&effect_id), Some((_, expected)) if *expected == generation)
            || !s.raw_unsubmitted.remove(&effect_id)
        {
            return false;
        }
        s.pending_writes.remove(&effect_id);
        s.raw_writes.remove(&effect_id);
        s.effects.retain(|effect| effect.effect_id != effect_id);
        true
    }
    pub fn send_r1(
        &self,
        module: u8,
        command: u8,
        subcommand: u8,
        payload: Vec<u8>,
        status: u8,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.write_r1(module, command, subcommand, payload, status, false)
    }
    pub fn send_even_ai_event(&self, session_id: u32, event: u8) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "G2 is not ready".into(),
            });
        }
        let magic = s.next_magic()?;
        s.write_g2(
            DeviceRole::G2Right,
            7,
            encode_even_ai_event(magic, session_id, event),
            true,
        )
    }
    pub fn send_even_ai_ask(&self, session_id: u32, text: String) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "G2 is not ready".into(),
            });
        }
        let magic = s.next_magic()?;
        s.write_g2(
            DeviceRole::G2Right,
            7,
            encode_even_ai_ask(magic, session_id, text),
            true,
        )
    }
    pub fn perform_action(&self, action_id: String, payload_json: String) -> Result<()> {
        let id = action_id.clone();
        self.tracked(&id, || self.run_action(action_id, payload_json))
    }
    /// Advertise transport support immediately after connecting. Old callbacks
    /// must not alter the new generation's capabilities. Ordinary GATT writes
    /// remain the default until the bridge explicitly offers batch delivery.
    pub fn report_g2_ota_capability(
        &self,
        role: DeviceRole,
        generation: u64,
        supported: bool,
        batch: bool,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            return Ok(());
        }
        if role == DeviceRole::R1 || (batch && !supported) {
            return Err(SdkError::InvalidInput {
                detail: "invalid lens OTA capability".into(),
            });
        }
        if s.owns_install(role) {
            if !s
                .ota
                .as_ref()
                .and_then(|o| o.dedicated.as_ref())
                .is_some_and(|link| link.setup == firmware::dedicated::Setup::Data)
            {
                return Ok(());
            }
            if !supported {
                s.end_ota(Some("G2 OTA service unavailable"));
                return Ok(());
            }
        } else if s.ota.as_ref().is_some_and(|ota| ota.role == role) {
            return Err(SdkError::InvalidState {
                detail: "cannot change capability during G2 OTA".into(),
            });
        }
        let link = &mut s.links[State::index(role)];
        if matches!(
            link.snapshot.phase,
            LinkPhase::Subscribing | LinkPhase::Authenticating | LinkPhase::Ready
        ) {
            link.ota_supported = Some(supported);
            link.ota_batch = batch;
        }
        Ok(())
    }
    /// Complete a firmware-profile disconnect. A cancelled or superseded
    /// installation ignores the late callback and never opens a new link.
    pub fn report_g2_firmware_release(&self, effect_id: u64, error: Option<String>) -> Result<()> {
        let mut state = self.inner.lock().unwrap();
        state.ensure_open()?;
        let error = error.map(|detail| {
            state
                .transport_failure(&detail, TransportErrorCode::TransportFailed)
                .1
        });
        state.finish_install_release(effect_id, error);
        Ok(())
    }

    /// Verify the bundle, then release the selected session role and open a
    /// dedicated firmware connection. An empty ID selects the linked or scanned
    /// lens for this role. Cancel with action.firmware.cancel.
    pub fn start_g2_firmware_install(
        &self,
        role: DeviceRole,
        device_id: String,
        version: String,
        bundle: Vec<u8>,
    ) -> Result<()> {
        self.start_g2_update(role, &bundle, &version, |s, transfer| {
            s.start_install(role, &device_id, transfer)
        })
    }

    /// Resolve the ring for an R1 firmware update from a device ID or address.
    /// A blank address selects the known ring. Errors start with a stable code:
    /// `r1_image_unavailable`, `r1_dfu_bond_failed`, `device_not_found` or
    /// `wrong_device_role`.
    pub fn r1_firmware_target(&self, address: String) -> Result<String> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()
            .and_then(|()| s.r1_update_target(&address))
            .inspect_err(|error| s.refuse_r1_update(error))
    }

    /// Verify the complete version-pinned bundle before subscribing or writing to a lens.
    pub fn start_g2_firmware_update(
        &self,
        role: DeviceRole,
        version: String,
        bundle: Vec<u8>,
    ) -> Result<()> {
        self.start_g2_update(role, &bundle, &version, |s, transfer| {
            s.start_ota(role, transfer)
        })
    }
    pub fn snapshot(&self) -> SessionSnapshot {
        let mut s = self.inner.lock().unwrap();
        s.settle_action();
        let progress = s
            .ota
            .as_ref()
            .map(|o| OtaProgress::of(&o.transfer))
            .or_else(|| s.ota_result.clone());
        let (component, count, offset) = progress.as_ref().map(|p| p.progress).unwrap_or_default();
        let mut pairing = s.ring_state.progress.clone();
        pairing.g2_ready = s.links[0].snapshot.phase == LinkPhase::Ready;
        pairing.r1_ready = s.links[2].snapshot.phase == LinkPhase::Ready;
        pairing.r1_bonded = s.links[2].snapshot.bond_state == BondState::Bonded;
        SessionSnapshot {
            reconnect_pending: s.links.iter().any(|link| link.recovery.is_some()),
            ring_ownership: s.ring_state.ownership.clone(),
            offline_pairing: pairing,
            r1_action: s.ring_state.action.clone(),
            action: s.action.view.clone(),
            audio_report_active: s.apps.audio_active,
            audio_report_result: s.apps.audio_result,
            audio_report_error_code: s.apps.audio_error,
            transcribe_active: s.apps.transcribe_active,
            transcribe_close: s.apps.transcribe_close,
            pending_app_service: match &s.links[0].pending {
                Some(Pending::App { service, .. }) => Some(*service),
                _ => None,
            },
            teleprompt_page: s.apps.page(),
            translation: s.apps.translation.view.clone(),
            conversate_paused: s.apps.paused(),
            terminal_session: s.apps.session_id(),
            navigation: s.nav.view.clone(),
            dashboard: s.dashboard.view.clone(),
            hub_page_open: s.hub.page_open,
            hub_image_active: s.hub.active,
            hub_fragments_sent: s.hub.sent,
            hub_fragments_total: s.hub.total,
            hub_bytes_sent: s.hub.bytes,
            hub_error: s.hub.error.clone(),
            notification_id: s.delivery.id,
            notification_status: s.delivery.status(),
            g2_installation: s
                .installation
                .as_ref()
                .filter(|_| s.ota.is_none())
                .map(|sample| sample.result.clone()),
            g2_ota_phase: progress.as_ref().map(|p| format!("{:?}", p.stage)),
            g2_ota_component: component as u32,
            g2_ota_component_count: count as u32,
            g2_ota_offset: offset as u64,
            g2_ota_error: progress.and_then(|p| p.error),
            scanning: s.scanning,
            closed: s.closed,
            devices: s.devices.clone(),
            links: s.links.iter().map(|l| l.snapshot.clone()).collect(),
            error: s.error.clone(),
        }
    }
    pub fn drain_events(&self) -> Vec<ProtocolEvent> {
        std::mem::take(&mut self.inner.lock().unwrap().events)
    }
    pub fn drain_effects(&self) -> Vec<TransportEffect> {
        std::mem::take(&mut self.inner.lock().unwrap().effects)
    }
    pub fn shutdown(&self) {
        let mut s = self.inner.lock().unwrap();
        if s.closed {
            return;
        }
        s.cancel_r1_action();
        s.effects
            .retain(|effect| matches!(effect.kind, EffectKind::Disconnect | EffectKind::StopScan));
        if s.scanning {
            s.push_effect(EffectKind::StopScan, None, "", vec![]);
        }
        for role in [DeviceRole::G2Right, DeviceRole::G2Left, DeviceRole::R1] {
            s.device_settings_disconnect(role);
            if s.links[State::index(role)].snapshot.phase != LinkPhase::Idle {
                s.push_effect(EffectKind::Disconnect, Some(role), "", vec![]);
            }
            let l = &mut s.links[State::index(role)];
            l.snapshot.phase = LinkPhase::Idle;
            l.transport_open = false;
            l.snapshot.authenticated = false;
            l.snapshot.time_synced = false;
            l.recovery = None;
            l.pending = None;
        }
        s.clear_efs();
        s.cancel_ota();
        s.pending_writes.clear();
        s.devcfg_writes.clear();
        s.confirmed_writes.clear();
        s.raw_unsubmitted.clear();
        s.raw_writes.clear();
        s.dashboard.disconnect();
        s.nav = Default::default();
        s.apps = Default::default();
        s.hub = Default::default();
        s.g2_heartbeat_ms = None;
        s.ai = Default::default();
        s.scanning = false;
        s.closed = true;
    }
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1HealthSummary {
    pub metric: String,
    pub summary: String,
    pub values: std::collections::HashMap<String, u64>,
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1SystemInfo {
    pub hardware: Option<String>,
    pub software: Option<String>,
    pub serial: Option<String>,
    pub raw: String,
}

/// Accept a decoded V2 payload, or a complete legacy firmware/serial packet.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_r1_system_info(data: Vec<u8>, legacy: bool) -> Result<R1SystemInfo> {
    use even_protocol::r1::phone;
    let info = if legacy {
        let frame = r1::decode_legacy(&data).map_err(|e| SdkError::Protocol {
            detail: e.to_string(),
        })?;
        phone::legacy_system_info(&frame).ok_or_else(|| SdkError::Protocol {
            detail: "expected R1 firmware or serial packet".into(),
        })?
    } else {
        phone::system_info(&data)
    };
    Ok(R1SystemInfo {
        hardware: info.hardware,
        software: info.software,
        serial: info.serial,
        raw: info.raw,
    })
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_r1_activity_tail(data: Vec<u8>) -> Vec<u16> {
    even_protocol::r1::phone::activity_tail(&data)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_r1_health(frame: Vec<u8>, allow_heuristics: bool) -> Result<R1HealthSummary> {
    let result = even_protocol::r1::health::parse(&frame, allow_heuristics).map_err(|e| {
        SdkError::Protocol {
            detail: e.to_string(),
        }
    })?;
    Ok(R1HealthSummary {
        metric: result.metric,
        summary: result.summary,
        values: result.values,
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn efs_start_payload(file_type: u32, data: Vec<u8>, path: String) -> Result<Vec<u8>> {
    even_protocol::g2::efs::start_payload(file_type, &data, &path).map_err(|e| {
        SdkError::InvalidInput {
            detail: e.to_string(),
        }
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn efs_chunks(data: Vec<u8>, size: u32) -> Result<Vec<Vec<u8>>> {
    even_protocol::g2::efs::chunks(&data, size as usize).map_err(|e| SdkError::InvalidInput {
        detail: e.to_string(),
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_even_ai_event(magic: u8, session_id: u32, event: u8) -> Vec<u8> {
    let mut body = Vec::new();
    put_int(&mut body, 1, event as u64);
    let mut payload = package(8, magic, 10, &body);
    put_int(&mut payload, 14, session_id as u64);
    payload
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_even_ai_ask(magic: u8, session_id: u32, text: String) -> Vec<u8> {
    let mut body = Vec::new();
    put_int(&mut body, 1, 0);
    put_int(&mut body, 2, 0);
    put_int(&mut body, 3, 0);
    put_bytes(&mut body, 4, text.as_bytes());
    let mut payload = package(3, magic, 5, &body);
    put_int(&mut payload, 14, session_id as u64);
    payload
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct G2ImageTile {
    pub id: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub bmp: Vec<u8>,
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn g2_page_tiles(argb: Vec<u32>, width: u32, height: u32) -> Result<Vec<G2ImageTile>> {
    let tiles = even_protocol::g2::image::page_tiles(&argb, width, height).map_err(|e| {
        SdkError::InvalidInput {
            detail: e.to_string(),
        }
    })?;
    Ok(tiles
        .into_iter()
        .map(|tile| G2ImageTile {
            id: tile.id,
            x: tile.x,
            y: tile.y,
            width: tile.width,
            height: tile.height,
            bmp: tile.bmp,
        })
        .collect())
}
/// Decode a complete, reassembled G2 service packet into the shared protocol projection.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_g2_packet(service: u8, payload: Vec<u8>) -> Result<String> {
    parse_fields(&payload)?;
    Ok(even_protocol::g2::services::parse_package(service, &payload).to_string())
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_g2_message(message: String, fields_json: String) -> Result<Vec<u8>> {
    let fields = serde_json::from_str(&fields_json).map_err(|e| SdkError::InvalidInput {
        detail: e.to_string(),
    })?;
    let schema = even_protocol::proto::Schema::parse().map_err(|e| SdkError::Protocol {
        detail: e.to_string(),
    })?;
    even_protocol::proto::encode_message(&fields, Some(&message), &schema).map_err(|e| {
        SdkError::Protocol {
            detail: e.to_string(),
        }
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_g2_message(message: String, payload: Vec<u8>) -> Result<String> {
    let schema = even_protocol::proto::Schema::parse().map_err(|e| SdkError::Protocol {
        detail: e.to_string(),
    })?;
    let fields = even_protocol::proto::decode_message(&payload, Some(&message), &schema, true)
        .map_err(|e| SdkError::Protocol {
            detail: e.to_string(),
        })?;
    serde_json::to_string(&fields).map_err(|e| SdkError::Protocol {
        detail: e.to_string(),
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn r1_command_frame(
    module: u8,
    command: u8,
    subcommand: u8,
    payload: Vec<u8>,
    serial: u16,
    status: u8,
) -> Result<Vec<u8>> {
    r1::encode_v2(
        module, command, subcommand, &payload, serial, status, "firmware",
    )
    .map_err(|e| SdkError::Protocol {
        detail: e.to_string(),
    })
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn classify_device(name: String) -> Option<DeviceRole> {
    use even_protocol::device::{Family, Side, classify};
    match classify(&name) {
        (Family::R1, _) => Some(DeviceRole::R1),
        (Family::G2, Some(Side::Left)) => Some(DeviceRole::G2Left),
        (Family::G2, Some(Side::Right)) => Some(DeviceRole::G2Right),
        _ => None,
    }
}

fn package_empty(command: u64, magic: u8) -> Vec<u8> {
    let mut body = Vec::new();
    put_int(&mut body, 1, command);
    put_int(&mut body, 2, magic as u64);
    body
}
fn navigation_favorites(destination: &str) -> Vec<u8> {
    let mut body = Vec::new();
    put_int(&mut body, 1, 3);
    for name in [destination, "Home", "Office"] {
        put_bytes(&mut body, 2, name.as_bytes());
    }
    for icon in [1, 2, 3] {
        put_int(&mut body, 3, icon);
    }
    body
}
fn quicklist_item(value: &serde_json::Value, index: u64) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    // Apps can use any Int64 identifier. The firmware decodes an unsigned 32-bit
    // field and refuses the whole message when a negative number is sign-extended.
    let uid = value["uid"]
        .as_i64()
        .ok_or_else(|| SdkError::InvalidInput {
            detail: "uid must be a signed 64-bit integer".into(),
        })?;
    put_int(&mut body, 1, u64::from(uid as u32));
    put_int(&mut body, 2, index);
    put_int(&mut body, 3, required_bool(value, "completed")? as u64);
    if let Some(ts) = value
        .get("timestamp")
        .and_then(|v| v.as_u64())
        .filter(|x| *x != 0)
    {
        put_int(&mut body, 4, ts);
    }
    let title = required_text(value, "title")?;
    if !title.is_empty() {
        put_bytes(&mut body, 5, title.as_bytes());
    }
    put_int(&mut body, 6, 0);
    Ok(body)
}
fn build_app_action(
    action: &str,
    value: &serde_json::Value,
) -> Result<(u8, u64, u64, Vec<u8>, bool)> {
    let mut body = Vec::new();
    match action {
        "action.glassapps.g2-set-whitelist-disabled" => {
            put_int(&mut body, 1, required_bool(value, "disabled")? as u64);
            Ok((4, 3, 6, body, true))
        }
        "action.glassapps.g2-translate-control" => {
            let cmd = required_u64(value, "command", 4)?;
            if cmd == 0 {
                return Err(SdkError::InvalidInput {
                    detail: "command must be 1..4".into(),
                });
            }
            put_int(&mut body, 1, cmd);
            let pair = required_text(value, "languagePair")?;
            if !pair.is_empty() {
                put_bytes(&mut body, 2, pair.as_bytes());
            }
            put_int(&mut body, 3, required_bool(value, "useAudio")? as u64);
            Ok((5, 1, 3, body, true))
        }
        "action.glassapps.g2-translate-mode-switch" => {
            put_int(&mut body, 1, required_u64(value, "mode", u8::MAX as u64)?);
            Ok((5, 163, 6, body, true))
        }
        "action.glassapps.g2-translate-send-result" => {
            put_bytes(&mut body, 1, required_text(value, "source")?.as_bytes());
            put_bytes(&mut body, 2, required_text(value, "target")?.as_bytes());
            put_int(&mut body, 3, 0);
            put_int(&mut body, 4, required_bool(value, "endFlag")? as u64);
            Ok((5, 2, 4, body, false))
        }
        "action.glassapps.g2-teleprompt-control" => {
            let cmd = required_u64(value, "command", 4)?;
            if !(2..=4).contains(&cmd) {
                return Err(SdkError::InvalidInput {
                    detail:
                        "teleprompt start requires the full script workflow; command must be 2..4"
                            .into(),
                });
            }
            put_int(&mut body, 1, cmd);
            Ok((6, 1, 3, body, true))
        }
        "action.glassapps.g2-teleprompt-request-file-list" => {
            let files = value
                .get("files")
                .and_then(|v| v.as_array())
                .ok_or_else(|| SdkError::InvalidInput {
                    detail: "files must be an array".into(),
                })?;
            for file in files {
                let mut f = Vec::new();
                put_bytes(&mut f, 1, required_text(file, "fileId")?.as_bytes());
                put_bytes(&mut f, 2, required_text(file, "filename")?.as_bytes());
                put_bytes(&mut body, 1, &f);
            }
            let mut menu = Vec::new();
            put_int(&mut menu, 1, 1);
            put_bytes(&mut body, 2, &menu);
            Ok((6, 2, 4, body, false))
        }
        "action.glassapps.g2-quicklist-toggle" => {
            let index = required_u64(value, "index", i32::MAX as u64)?;
            Ok((12, 1, 3, quicklist_item(value, index)?, true))
        }
        "action.glassapps.g2-quicklist-sync" | "action.glassapps.g2-quicklist-add" => {
            let items = value
                .get("items")
                .and_then(|v| v.as_array())
                .ok_or_else(|| SdkError::InvalidInput {
                    detail: "items must be an array".into(),
                })?;
            let add = action.ends_with("-add");
            if add && items.len() != 1 {
                return Err(SdkError::InvalidInput {
                    detail: "add requires exactly one item".into(),
                });
            }
            put_int(&mut body, 1, if add { 2 } else { 1 });
            put_int(&mut body, 2, items.len() as u64);
            for (idx, item) in items.iter().enumerate() {
                put_bytes(&mut body, 3, &quicklist_item(item, idx as u64)?);
            }
            Ok((12, 2, 4, body, true))
        }
        _ => Err(SdkError::UnsupportedAction {
            action: action.into(),
        }),
    }
}
fn required_text<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| SdkError::InvalidInput {
            detail: format!("{key} is required and must be a string"),
        })
}
fn hub_text(
    y: u64,
    height: u64,
    padding: u64,
    id: u64,
    name: &str,
    capture: bool,
    content: &str,
) -> Vec<u8> {
    let mut body = Vec::new();
    for (field, n) in [
        (1, 0),
        (2, y),
        (3, 576),
        (4, height),
        (5, 0),
        (6, 0),
        (7, 0),
        (8, padding),
        (9, id),
    ] {
        put_int(&mut body, field, n);
    }
    put_bytes(&mut body, 10, name.as_bytes());
    put_int(&mut body, 11, capture as u64);
    put_bytes(&mut body, 12, content.as_bytes());
    body
}
fn hub_page(title: &str, text: &str) -> Vec<u8> {
    let mut body = Vec::new();
    put_int(&mut body, 1, 2);
    put_bytes(&mut body, 3, &hub_text(0, 44, 4, 1, "nav", false, title));
    put_bytes(&mut body, 3, &hub_text(44, 244, 8, 2, "body", true, text));
    put_int(&mut body, 5, 10000);
    body
}
fn required_u64(value: &serde_json::Value, key: &str, max: u64) -> Result<u64> {
    let n = value
        .get(key)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| SdkError::InvalidInput {
            detail: format!("{key} is required and must be an unsigned integer"),
        })?;
    if n > max {
        return Err(SdkError::InvalidInput {
            detail: format!("{key} exceeds {max}"),
        });
    }
    Ok(n)
}
fn required_bool(value: &serde_json::Value, key: &str) -> Result<bool> {
    value
        .get(key)
        .and_then(|v| v.as_bool())
        .ok_or_else(|| SdkError::InvalidInput {
            detail: format!("{key} is required and must be a boolean"),
        })
}
fn build_setting_action(action: &str, value: &serde_json::Value) -> Result<(u64, Vec<u8>)> {
    let mut body = Vec::new();
    let field = match action {
        "action.settings.g2-set-brightness" => {
            put_int(&mut body, 2, required_u64(value, "level", 100)?.max(2));
            1
        }
        "action.settings.g2-set-auto-brightness" => {
            put_int(&mut body, 1, required_bool(value, "enabled")? as u64);
            if let Some(level) = value.get("level") {
                put_int(
                    &mut body,
                    2,
                    level
                        .as_u64()
                        .filter(|x| (2..=100).contains(x))
                        .ok_or_else(|| SdkError::InvalidInput {
                            detail: "level must be between 2 and 100".into(),
                        })?,
                );
            }
            1
        }
        "action.settings.g2-set-silent-mode" => {
            put_int(&mut body, 1, required_bool(value, "enabled")? as u64);
            6
        }
        "action.settings.g2-set-wear-detection" => {
            put_int(&mut body, 1, required_bool(value, "enabled")? as u64);
            5
        }
        "action.settings.g2-set-x-coordinate" => {
            put_int(&mut body, 1, required_u64(value, "level", 10)?);
            3
        }
        "action.settings.g2-set-y-coordinate" => {
            put_int(&mut body, 1, required_u64(value, "level", 10)?);
            2
        }
        "action.settings.g2-set-app-page" => {
            put_int(&mut body, 1, required_u64(value, "page", 10)?);
            7
        }
        "action.settings.g2-set-head-up" => {
            if let Some(enabled) = value.get("enabled").and_then(|v| v.as_bool()) {
                put_int(&mut body, 1, enabled as u64);
            }
            if value.get("angle").is_some() {
                put_int(&mut body, 2, required_u64(value, "angle", 60)?);
            }
            4
        }
        "action.settings.g2-set-head-up-calibration" => {
            if let Some(enabled) = value.get("enabled").and_then(|v| v.as_bool()) {
                put_int(&mut body, 3, enabled as u64);
            }
            if value.get("calibration").is_some() {
                put_int(&mut body, 4, required_u64(value, "calibration", 255)?);
            }
            4
        }
        "action.settings.g2-set-universe" => {
            for (idx, key) in [
                "unitFormat",
                "distanceUnit",
                "timeFormat",
                "dateFormat",
                "temperatureUnit",
            ]
            .iter()
            .enumerate()
            {
                put_int(&mut body, idx as u64 + 1, required_u64(value, key, 255)?);
            }
            9
        }
        "action.settings.g2-set-dominant-hand" => {
            put_int(&mut body, 1, required_u64(value, "hand", 1)?);
            if let Some(mac) = value.get("ringMac").and_then(|v| v.as_str()) {
                let clean: String = mac.chars().filter(|c| *c != ':' && *c != '-').collect();
                if clean.len() != 12 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(SdkError::InvalidInput {
                        detail: "ringMac must be a Bluetooth MAC address".into(),
                    });
                }
                let mut bytes = (0..6)
                    .map(|i| u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16).unwrap())
                    .collect::<Vec<_>>();
                bytes.reverse();
                put_bytes(&mut body, 2, &bytes);
            }
            11
        }
        "action.settings.g2-set-shortcut-glasses" => {
            let mut inner = Vec::new();
            put_int(&mut inner, 1, 2);
            put_int(&mut inner, 2, required_u64(value, "application", 12)?);
            put_bytes(&mut body, 1, &inner);
            13
        }
        "action.settings.g2-set-shortcut-ring" => {
            let mut inner = Vec::new();
            put_int(&mut inner, 1, required_u64(value, "application", 12)?);
            if let Some(v) = value.get("displayOffEnable").and_then(|v| v.as_bool()) {
                put_int(&mut inner, 2, v as u64);
            }
            put_bytes(&mut body, 2, &inner);
            13
        }
        _ => {
            return Err(SdkError::UnsupportedAction {
                action: action.into(),
            });
        }
    };
    if body.is_empty() {
        return Err(SdkError::InvalidInput {
            detail: "at least one setting value is required".into(),
        });
    }
    Ok((field, body))
}
fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}
fn put_int(out: &mut Vec<u8>, field: u64, n: u64) {
    varint(out, field << 3);
    varint(out, n);
}
fn put_bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    varint(out, (field << 3) | 2);
    varint(out, data.len() as u64);
    out.extend_from_slice(data);
}
/// Zero is never assigned. Try each wire ID once, preserving the cursor on failure.
fn next_available_magic(mut cursor: u8, held: impl Fn(u8) -> bool) -> Result<u8> {
    for _ in 0..u8::MAX {
        cursor = cursor.wrapping_add(1).max(1);
        if !held(cursor) {
            return Ok(cursor);
        }
    }
    Err(SdkError::G2MagicExhausted { retryable: true })
}

fn package(command: u64, magic: u8, field: u64, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_int(&mut out, 1, command);
    put_int(&mut out, 2, magic as u64);
    put_bytes(&mut out, field, body);
    out
}
#[derive(Debug)]
enum Field<'a> {
    Varint(u64, u64),
    Bytes(u64, &'a [u8]),
}
fn read_varint(data: &[u8], i: &mut usize) -> Result<u64> {
    let mut n = 0u64;
    for shift in (0..70).step_by(7) {
        let b = *data.get(*i).ok_or_else(|| SdkError::Protocol {
            detail: "truncated protobuf varint".into(),
        })?;
        *i += 1;
        if shift == 63 && b > 1 {
            return Err(SdkError::Protocol {
                detail: "protobuf varint overflow".into(),
            });
        }
        n |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(SdkError::Protocol {
        detail: "protobuf varint overflow".into(),
    })
}
fn parse_fields(data: &[u8]) -> Result<Vec<Field<'_>>> {
    let mut fields = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let key = read_varint(data, &mut i)?;
        let num = key >> 3;
        if num == 0 {
            return Err(SdkError::Protocol {
                detail: "invalid protobuf field".into(),
            });
        }
        match key & 7 {
            0 => fields.push(Field::Varint(num, read_varint(data, &mut i)?)),
            2 => {
                let size = read_varint(data, &mut i)?;
                let size = usize::try_from(size).map_err(|_| SdkError::Protocol {
                    detail: "protobuf length overflow".into(),
                })?;
                let end = i
                    .checked_add(size)
                    .filter(|&end| end <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf message".into(),
                    })?;
                fields.push(Field::Bytes(num, &data[i..end]));
                i = end;
            }
            1 => {
                i = i
                    .checked_add(8)
                    .filter(|&x| x <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf fixed64".into(),
                    })?;
            }
            5 => {
                i = i
                    .checked_add(4)
                    .filter(|&x| x <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf fixed32".into(),
                    })?;
            }
            _ => {
                return Err(SdkError::Protocol {
                    detail: "invalid protobuf wire type".into(),
                });
            }
        }
    }
    Ok(fields)
}
fn get_varint(fields: &[Field<'_>], field: u64) -> Option<u64> {
    fields.iter().find_map(|f| match f {
        Field::Varint(n, v) if *n == field => Some(*v),
        _ => None,
    })
}
fn get_bytes<'a>(fields: &[Field<'a>], field: u64) -> Option<&'a [u8]> {
    fields.iter().find_map(|f| match f {
        Field::Bytes(n, v) if *n == field => Some(*v),
        _ => None,
    })
}

impl CompanionSession {
    /// Verifies the bundle without holding the session, so its links stay served.
    fn start_g2_update(
        &self,
        role: DeviceRole,
        bundle: &[u8],
        version: &str,
        start: impl FnOnce(&mut State, firmware::G2OtaTransfer) -> Result<()>,
    ) -> Result<()> {
        {
            let mut s = self.inner.lock().unwrap();
            if let Err(error) = s.check_g2_update_idle() {
                return Err(s.refuse_g2_update(role, error));
            }
        }
        let transfer = firmware::G2OtaTransfer::from_pinned_bundle(bundle, version);
        let mut s = self.inner.lock().unwrap();
        let transfer = transfer.map_err(|detail| s.fail_g2_bundle(role, detail))?;
        start(&mut s, transfer).map_err(|error| s.refuse_g2_update(role, error))
    }
    fn run_action(&self, action_id: String, payload_json: String) -> Result<()> {
        let value: serde_json::Value =
            serde_json::from_str(&payload_json).map_err(|e| SdkError::InvalidInput {
                detail: e.to_string(),
            })?;
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.run_or_wait(action_id, value)
    }
}
impl State {
    fn run_action(&mut self, action_id: &str, value: &serde_json::Value) -> Result<()> {
        let s = self;
        match action_id {
            "action.library.update-quicklist" => s.restore_quicklist_cache(value)?,
            id if device_settings::handles(id) => {
                s.device_action(id, value)?;
                if id == "action.console.clear-logs" {
                    s.session_diagnostics.clear();
                }
            }
            id if id.starts_with("action.glassapps.g2-note-")
                || id == "action.library.update-notes" =>
            {
                s.note_action(id, value)?
            }
            "action.tools.send-sample-notification"
            | "action.glassapps.g2-push-notification-settings"
            | "action.glassapps.g2-set-whitelist-disabled"
            | "action.tools.update-notification-prefs"
            | "action.tools.g2-add-whitelist-app"
            | "action.tools.g2-remove-whitelist-app"
            | "action.tools.g2-reset-whitelist-apps"
            | "action.tools.dismiss-notification"
            | "action.tools.clear-recent-notifications" => {
                s.notification_action(action_id, value)?
            }
            id if dashboard::handles(id) => s.dashboard_action(id, value)?,
            id if glass_apps::handles(id) => s.glass_action(id, value)?,
            id if ring::handles(id) => s.ring_action(id, value)?,
            "action.dashboard.g2-retry-auth" => {
                if !matches!(
                    s.links[0].snapshot.phase,
                    LinkPhase::Ready | LinkPhase::Failed
                ) || !s.links[0].transport_open
                    || s.links[0].recovery.is_some()
                    || s.links[0].pending.is_some()
                    || s.ota.is_some()
                    || s.efs.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "G2 auth retry requires an open link with no pending operation"
                            .into(),
                    });
                }
                if s.links[0].snapshot.phase == LinkPhase::Ready {
                    s.ai = Default::default();
                }
                s.begin_g2_auth()?;
            }
            "action.dashboard.g2-send-time-sync" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready
                    || s.links[0].pending.is_some()
                    || s.ota.is_some()
                    || s.efs.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                let mut body = Vec::new();
                put_int(&mut body, 1, s.unix_sec as u64);
                put_int(&mut body, 2, (s.offset_minutes / 15) as i64 as u64);
                s.clear_link_error(DeviceRole::G2Right);
                s.links[0].snapshot.time_synced = false;
                s.devcfg(128, 128, &body)?;
            }
            "action.console.ring-time-sync" => {
                s.check_ring_clock()?;
                if s.links[2].snapshot.phase != LinkPhase::Ready
                    || s.links[2].pending.is_some()
                    || s.ring_flow.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not ready or another request is pending".into(),
                    });
                }
                s.links[2].snapshot.phase = LinkPhase::SyncingTime;
                s.sync_r1()?;
            }
            "action.glassapps.g2-even-hub-cancel-image" => {
                if s.hub.active {
                    s.hub.cancel_image();
                    if matches!(s.links[0].pending, Some(Pending::Hub { .. })) {
                        s.links[0].pending = None;
                        s.links[0].pending_since_ms = None;
                    }
                }
            }
            "action.glassapps.g2-even-hub-show-menu"
            | "action.glassapps.g2-even-hub-show-bitmap"
            | "action.glassapps.g2-even-hub-show-sample-image"
            | "action.glassapps.g2-even-hub-rebuild-image" => {
                s.hub_action(&action_id["action.glassapps.g2-even-hub-".len()..], value)?;
            }
            "action.console.g2-even-hub-show" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready || s.links[0].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                s.show_text_page(
                    required_text(value, "title")?,
                    required_text(value, "body")?,
                )?;
            }
            "action.console.g2-even-hub-close" | "action.glassapps.g2-even-hub-set-imu" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready || s.links[0].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                let magic = s.next_magic()?;
                let (command, field, body, ack, expected) = match action_id {
                    "action.console.g2-even-hub-close" => {
                        let mut body = Vec::new();
                        put_int(&mut body, 1, 0);
                        (9, 11, body, 12, Some(10))
                    }
                    _ => {
                        let enabled = required_bool(value, "enabled")?;
                        let interval = required_u64(value, "intervalMs", u32::MAX as u64)?;
                        let mut body = Vec::new();
                        put_int(&mut body, 1, enabled as u64);
                        put_int(&mut body, 2, interval);
                        (19, 22, body, 23, Some(enabled as u64))
                    }
                };
                s.write_g2(
                    DeviceRole::G2Right,
                    0xe0,
                    package(command, magic, field, &body),
                    true,
                )?;
                if ack == 12 {
                    s.delivery.page_replaced();
                }
                s.links[0].pending = Some(Pending::Hub {
                    magic,
                    response_field: ack,
                    expected,
                });
                s.links[0].pending_since_ms = None;
            }
            "action.ai.g2-audio-start" => s.ai_action("audio-start", value)?,
            "action.ai.g2-audio-stop" => s.ai_action("audio-stop", value)?,
            id if id.starts_with("action.ai.g2-even-ai-") => {
                s.ai_action(&id["action.ai.g2-even-ai-".len()..], value)?;
            }
            "action.settings.g2-quick-restart" | "action.settings.g2-restore-factory" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready || s.links[0].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                let (command, field) = if action_id == "action.settings.g2-quick-restart" {
                    (15, 14)
                } else {
                    (13, 12)
                };
                let magic = s.next_magic()?;
                s.write_g2(
                    DeviceRole::G2Right,
                    0x80,
                    package(command, magic, field, &[]),
                    true,
                )?;
                s.links[0].pending = Some(Pending::DevCfgAction { command, magic });
                s.links[0].pending_since_ms = None;
            }
            "action.glassapps.g2-translate-control"
            | "action.glassapps.g2-translate-mode-switch"
            | "action.glassapps.g2-translate-set-language-pair"
            | "action.glassapps.g2-translate-send-result" => {
                s.translate_action(action_id, value)?
            }
            "action.glassapps.g2-quicklist-toggle"
            | "action.glassapps.g2-quicklist-sync"
            | "action.glassapps.g2-quicklist-add" => s.quicklist_action(action_id, value)?,
            "action.glassapps.g2-teleprompt-control" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready || s.links[0].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready or another request is pending".into(),
                    });
                }
                let magic = s.next_magic()?;
                let (service, command, field, body, await_response) =
                    build_app_action(action_id, value)?;
                let data = package(command, magic, field, &body);
                if await_response {
                    let sent_command = if service == 6 && command == 1 {
                        required_u64(value, "command", 4)?
                    } else {
                        command
                    };
                    s.app_request(service, magic, sent_command, data)?;
                } else {
                    s.write_g2(DeviceRole::G2Right, service, data, true)?;
                }
            }
            id if id.starts_with("action.glassapps.g2-navigation-") => {
                if s.ota
                    .as_ref()
                    .is_some_and(|ota| ota.role == DeviceRole::G2Right)
                {
                    return Err(SdkError::InvalidState {
                        detail: "right lens update in progress".into(),
                    });
                }
                s.navigation_action(id, value)?;
                if s.nav.view.active || s.nav.view.arrived {
                    s.stop_other_g2_streams(8);
                }
            }
            "action.console.g2-send-heartbeat-now" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready {
                    return Err(SdkError::InvalidState {
                        detail: "G2 is not ready".into(),
                    });
                }
                let magic = s.next_magic()?;
                s.write_g2(DeviceRole::G2Right, 0x80, package(14, magic, 13, &[]), true)?;
            }
            "action.glassapps.clear-ota-state" => {
                // Revoke the current transfer's tickets and generation while
                // holding the same lock used to start its successor.
                s.cancel_ota();
                s.ota_result = None;
                s.installation = None;
            }
            "action.firmware.cancel" => s.cancel_ota(),
            "action.firmware.g2-ota" | "action.glassapps.g2-firmware-update-latest" => {
                let role = match required_text(value, "role")? {
                    "left" => DeviceRole::G2Left,
                    "right" => DeviceRole::G2Right,
                    _ => {
                        return Err(SdkError::InvalidInput {
                            detail: "role must be left or right".into(),
                        });
                    }
                };
                let version = required_text(value, "version")?;
                let data: Vec<u8> =
                    serde_json::from_value(value["data"].clone()).map_err(|_| {
                        SdkError::InvalidInput {
                            detail: "data must be a byte array".into(),
                        }
                    })?;
                if let Err(error) = s.check_g2_update_idle() {
                    return Err(s.refuse_g2_update(role, error));
                }
                let transfer = firmware::G2OtaTransfer::from_pinned_bundle(&data, version)
                    .map_err(|detail| s.fail_g2_bundle(role, detail))?;
                s.start_ota(role, transfer)
                    .map_err(|error| s.refuse_g2_update(role, error))?;
            }
            "action.file.upload" => {
                if s.links[0].snapshot.phase != LinkPhase::Ready
                    || s.notification_settings_busy()
                    || s.efs.is_some()
                    || s.ota.is_some()
                {
                    return Err(SdkError::InvalidState {
                        detail: "G2 not ready or file upload already active".into(),
                    });
                }
                let file_type = required_u64(value, "fileType", u32::MAX as u64)? as u32;
                let path = required_text(value, "path")?;
                let data: Vec<u8> =
                    serde_json::from_value(value.get("data").cloned().ok_or_else(|| {
                        SdkError::InvalidInput {
                            detail: "data is required".into(),
                        }
                    })?)
                    .map_err(|_| SdkError::InvalidInput {
                        detail: "data must be a byte array".into(),
                    })?;
                s.efs = Some(
                    efs_transfer::EfsUpload::new(file_type, data, path)
                        .map_err(|detail| SdkError::InvalidInput { detail })?,
                );
                s.efs_pump()?;
            }
            "action.glassapps.r1-health-request-daily" => {
                let version = ring::firmware_version(value)?;
                let include_temperature = version != "2.5.0.0005" && version != "2.5.1.0007";
                if s.links[2].snapshot.phase != LinkPhase::Ready || s.links[2].pending.is_some() {
                    return Err(SdkError::InvalidState {
                        detail: "R1 is not ready or another request is pending".into(),
                    });
                }
                let attempt_id =
                    s.ring_state
                        .action
                        .attempt_id
                        .checked_add(1)
                        .ok_or_else(|| SdkError::InvalidState {
                            detail: "R1 action identifier exhausted".into(),
                        })?;
                s.write_r1(2, 5, 1, vec![0; 4], 0, false)?;
                s.links[2].pending = Some(Pending::R1Daily {
                    cmd: 5,
                    serial: s.serial,
                    include_temperature,
                });
                s.ring_state.action = R1ActionStatus {
                    attempt_id,
                    generation: s.links[2].snapshot.generation,
                    module: 2,
                    cmd: 5,
                    sub: 1,
                    serial: s.serial,
                    phase: R1ActionPhase::Pending,
                    error: None,
                    error_code: None,
                    provisioning: None,
                    firmware_version: None,
                };
                s.links[2].pending_since_ms = None;
            }
            "action.console.ring-start-hrv" => s.send_console_hrv()?,
            "action.glassapps.r1-health-heart-rate-test"
            | "action.glassapps.r1-health-heart-rate-stop"
            | "action.glassapps.r1-health-hrv-test"
            | "action.glassapps.r1-health-spo2-test"
            | "action.glassapps.r1-health-vivo-test"
            | "action.glassapps.r1-health-force-awake-sleep"
            | "action.console.ring-read-firmware-version"
            | "action.glassapps.ring-request-go-more-status" => {
                let (module, cmd, sub) = match action_id {
                    "action.glassapps.r1-health-heart-rate-test" => (2, 1, 4),
                    "action.glassapps.r1-health-heart-rate-stop" => (2, 1, 5),
                    "action.glassapps.r1-health-hrv-test" => (2, 4, 4),
                    "action.glassapps.r1-health-spo2-test" => (2, 2, 4),
                    "action.glassapps.r1-health-vivo-test" => (2, 8, 2),
                    "action.glassapps.r1-health-force-awake-sleep" => (2, 6, 2),
                    "action.console.ring-read-firmware-version" => (1, 0, 2),
                    _ => (1, 0, 11),
                };
                if module == 2 {
                    s.start_health_test(cmd, sub)?;
                    return Ok(());
                }
                if sub == 11 && s.gomore_can_recheck() {
                    return s.gomore_check_status();
                }
                let status = if value
                    .get("set_method")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    2
                } else {
                    0
                };
                s.send_r1_action(module, cmd, sub, Vec::new(), status)?;
            }
            _ => {
                return Err(SdkError::UnsupportedAction {
                    action: action_id.into(),
                });
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    mod lifecycle;
    mod session_hardening;
    use super::*;
    #[test]
    fn completed_pairing_snapshot_reports_current_ready_and_bond_state() {
        let session = CompanionSession::new();
        {
            let mut state = session.inner.lock().unwrap();
            state.ring_state.progress.phase = OfflinePairingPhase::Complete;
            state.ring_state.progress.status = "Complete".into();
            state.ring_state.progress.g2_ready = true;
            state.ring_state.progress.r1_ready = true;
            state.ring_state.progress.r1_bonded = true;
            state.links[0].snapshot.phase = LinkPhase::Authenticating;
            state.links[2].ready_for_test();
            state.links[2].snapshot.bond_state = BondState::Unbonded;
        }
        let progress = session.snapshot().offline_pairing;
        assert_eq!(progress.phase, OfflinePairingPhase::Complete);
        assert_eq!(progress.status, "Complete");
        assert!(!progress.g2_ready);
        assert!(progress.r1_ready);
        assert!(!progress.r1_bonded);
        {
            let mut state = session.inner.lock().unwrap();
            state.links[0].ready_for_test();
            state.links[2].snapshot.phase = LinkPhase::Failed;
            state.links[2].snapshot.bond_state = BondState::Bonded;
        }
        let progress = session.snapshot().offline_pairing;
        assert!(progress.g2_ready);
        assert!(!progress.r1_ready);
        assert!(progress.r1_bonded);
    }
    fn write(session: &CompanionSession) -> TransportEffect {
        let effects = session.drain_effects();
        assert_eq!(effects.len(), 1);
        let effect = effects.into_iter().next().unwrap();
        assert_eq!(effect.kind, EffectKind::Write);
        effect
    }
    #[test]
    fn direct_heartbeat_is_scoped_to_the_bridged_left_controller() {
        let session = CompanionSession::new();
        let left = State::index(DeviceRole::G2Left);
        {
            let mut s = session.inner.lock().unwrap();
            s.links[left].ready_for_test();
            s.links[left].snapshot.mtu = 247;
            s.links[left].snapshot.device_id = "physical-identifier".into();
        }
        session.tick(0).unwrap();
        session.tick(15000).unwrap();
        assert!(session.drain_effects().is_empty());
        session.inner.lock().unwrap().links[left].snapshot.device_id = "g2_l".into();
        session.tick(15001).unwrap();
        let first = write(&session);
        assert_eq!(first.role, Some(DeviceRole::G2Left));
        assert_eq!(first.data[6], 0x80);
        assert_eq!(first.data[7], 0);
        session.tick(20000).unwrap();
        assert!(session.drain_effects().is_empty());
        session.tick(20001).unwrap();
        assert_eq!(write(&session).role, Some(DeviceRole::G2Left));
        session.inner.lock().unwrap().links[left]
            .snapshot
            .generation += 1;
        session.tick(20002).unwrap();
        assert_eq!(write(&session).role, Some(DeviceRole::G2Left));
        session.inner.lock().unwrap().links[left].snapshot.phase = LinkPhase::Idle;
        session.tick(30002).unwrap();
        assert!(session.drain_effects().is_empty());
    }
    #[test]
    fn left_heartbeat_fragments_at_default_att_mtu_and_reassembles_once() {
        let session = CompanionSession::new();
        {
            let mut s = session.inner.lock().unwrap();
            let left = &mut s.links[State::index(DeviceRole::G2Left)];
            left.ready_for_test();
            left.snapshot.device_id = "g2_l".into();
            assert_eq!(left.snapshot.mtu, 23);
        }
        session.tick(0).unwrap();
        let frames = session.drain_effects();
        assert_eq!(frames.len(), 2);
        let mut stream = G2Reassembler::default();
        let messages: Vec<_> = frames
            .iter()
            .filter_map(|e| stream.feed(&e.data, Some(0)))
            .collect();
        assert_eq!(messages.len(), 1);
        let m = &messages[0];
        assert!(m.crc_ok && !m.sync_both());
        assert_eq!(m.service_id(), 0x80);
        assert_eq!(m.payload[0..2], [8, 14]);
        assert_eq!(m.payload[4..], [106, 2, 8, 0]);
        session.tick(4999).unwrap();
        assert!(session.drain_effects().is_empty());
    }
    fn connected(role: DeviceRole) -> (CompanionSession, u64) {
        let session = CompanionSession::new();
        session.set_clock(1_797_504_000, 540).unwrap();
        session.start_scan().unwrap();
        session
            .report_discovered(
                role,
                "peer".into(),
                match role {
                    DeviceRole::G2Left => "S20_123_L",
                    DeviceRole::G2Right => "S20_123_R",
                    DeviceRole::R1 => "B210_123",
                }
                .into(),
                0,
            )
            .unwrap();
        session.stop_scan().unwrap();
        session.drain_effects();
        session.connect(role, "peer".into()).unwrap();
        let connect = session.drain_effects().pop().unwrap();
        assert_eq!(connect.kind, EffectKind::Connect);
        session
            .report_connected(role, connect.generation, 247)
            .unwrap();
        let subscribe = session.drain_effects().pop().unwrap();
        assert_eq!(subscribe.kind, EffectKind::Subscribe);
        session
            .report_subscribed(role, connect.generation, None)
            .unwrap();
        if role != DeviceRole::R1 {
            let extra = session.drain_effects().pop().unwrap();
            assert_eq!(extra.kind, EffectKind::Subscribe);
            assert_eq!(
                extra.characteristic,
                if role == DeviceRole::G2Right {
                    G2_FILE_NOTIFY
                } else {
                    G2_RENDER_NOTIFY
                }
            );
            session
                .report_subscribed(role, connect.generation, None)
                .unwrap();
        }
        (session, connect.generation)
    }
    fn reply_g2(
        session: &CompanionSession,
        generation: u64,
        request: TransportEffect,
        body: &[u8],
        now: i64,
    ) {
        let f = g2::parse_frame(&request.data).unwrap();
        let fields = parse_fields(&f.payload).unwrap();
        let command = get_varint(&fields, 1).unwrap();
        let magic = get_varint(&fields, 2).unwrap();
        let field = match command {
            4 => 3,
            5 => 4,
            128 => 128,
            2 => 4,
            _ => panic!("unexpected command"),
        };
        let response = package(command, magic as u8, field, body);
        for frame in g2::encode_frame(&response, f.sid, 0, 247, f.sync_id, 2, 1) {
            session
                .receive_notification(
                    DeviceRole::G2Right,
                    generation,
                    G2_NOTIFY.into(),
                    frame,
                    now,
                )
                .unwrap();
        }
    }
    #[test]
    fn g2_handshake_sends_expected_payload_and_waits_for_each_response() {
        let (session, generation) = connected(DeviceRole::G2Right);
        let auth = write(&session);
        assert_eq!(
            &auth.data[8..18],
            &[0x08, 0x04, 0x10, 0x01, 0x1a, 0x04, 0x08, 0x01, 0x10, 0x04]
        );
        assert!(!session.snapshot().links[0].authenticated);
        reply_g2(&session, generation, auth, &[], 1);
        assert!(session.snapshot().links[0].authenticated);
        let role = write(&session);
        reply_g2(&session, generation, role, &[], 2);
        let time = write(&session);
        reply_g2(&session, generation, time, &[], 3);
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Configuring);
        let config = write(&session);
        reply_g2(&session, generation, config, &[8, 1], 4);
        let link = &session.snapshot().links[0];
        assert_eq!(link.phase, LinkPhase::Ready);
        assert!(link.time_synced);
        assert_eq!(session.drain_events().len(), 4);
    }
    #[test]
    fn retry_auth_reuses_the_connection_and_rejects_old_replies() {
        let (session, generation) = connected(DeviceRole::G2Right);
        let retry = || session.perform_action("action.dashboard.g2-retry-auth".into(), "{}".into());
        let original = write(&session);
        assert!(retry().is_err());
        reply_g2(&session, generation, original.clone(), &[], 1);
        for now in 2..=4 {
            reply_g2(
                &session,
                generation,
                write(&session),
                if now == 4 { &[8, 1] } else { &[] },
                now,
            );
        }
        retry().unwrap();
        let after = &session.snapshot().links[0];
        assert_eq!(after.phase, LinkPhase::Authenticating);
        assert!(!after.authenticated && !after.time_synced);
        let auth = write(&session);
        assert_eq!(auth.generation, generation);
        assert_ne!(auth.data, original.data);
        reply_g2(&session, generation, original, &[], 5);
        assert!(session.drain_effects().is_empty());
        reply_g2(&session, generation, auth, &[], 6);
        for now in 7..=9 {
            reply_g2(
                &session,
                generation,
                write(&session),
                if now == 9 { &[8, 1] } else { &[] },
                now,
            );
        }
        let after = &session.snapshot().links[0];
        assert_eq!(after.phase, LinkPhase::Ready);
        assert!(after.authenticated && after.time_synced);
        assert_eq!(after.generation, generation);
    }

    #[test]
    fn a_g2_timestamp_after_2106_is_never_truncated_for_the_ring() {
        let (session, generation) = connected(DeviceRole::R1);
        let pair = write(&session);
        let f = r1::decode_frame_struct(&pair.data, None, true, true).unwrap();
        session.set_clock(4_323_283_200, 540).unwrap();
        let ack = r1::encode_v2(1, 0, 8, &[], f.serial, 1, "firmware").unwrap();
        assert!(matches!(
            session.receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), ack, 2),
            Err(SdkError::InvalidInput { .. })
        ));
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Failed);
        assert!(
            !session
                .drain_effects()
                .iter()
                .any(|e| e.kind == EffectKind::Write)
        );
    }

    #[test]
    fn r1_pair_and_time_sync_match_ack_sequence() {
        let (session, generation) = connected(DeviceRole::R1);
        let pair = write(&session);
        let f = r1::decode_frame_struct(&pair.data, None, true, true).unwrap();
        assert_eq!(
            (f.module, f.cmd, f.sub, f.payload.as_slice()),
            (1, 0, 8, &[1][..])
        );
        let stale = r1::encode_v2(1, 0, 8, &[], f.serial.wrapping_add(1), 1, "firmware").unwrap();
        session
            .receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), stale, 1)
            .unwrap();
        assert!(session.drain_effects().is_empty());
        let ack = r1::encode_v2(1, 0, 8, &[], f.serial, 1, "firmware").unwrap();
        session
            .receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), ack, 2)
            .unwrap();
        let sync = write(&session);
        let f = r1::decode_frame_struct(&sync.data, None, true, true).unwrap();
        assert_eq!((f.module, f.cmd, f.sub), (1, 0, 5));
        assert_eq!(&f.payload[..2], &[9, 0]);
        let ack = r1::encode_v2(1, 0, 5, &[], f.serial, 3, "firmware").unwrap();
        session
            .receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), ack, 3)
            .unwrap();
        let link = &session.snapshot().links[2];
        assert_eq!(link.phase, LinkPhase::Ready);
        assert!(link.authenticated && link.time_synced);
    }
    #[test]
    fn r1_daily_health_serializes_commands_and_skips_known_unsupported_temperature() {
        for (version, commands) in [("2.5.1.0007", vec![5, 6]), ("3.0", vec![5, 6, 3])] {
            let (session, generation) = connected(DeviceRole::R1);
            for sub in [8, 5] {
                let request = write(&session);
                let f = r1::decode_frame_struct(&request.data, None, true, true).unwrap();
                assert_eq!(f.sub, sub);
                let ack = r1::encode_v2(
                    1,
                    0,
                    sub,
                    &[],
                    f.serial,
                    if sub == 8 { 1 } else { 3 },
                    "firmware",
                )
                .unwrap();
                session
                    .receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), ack, 1)
                    .unwrap();
            }
            session
                .perform_action(
                    "action.glassapps.r1-health-request-daily".into(),
                    format!(r#"{{"firmwareVersion":"{version}"}}"#),
                )
                .unwrap();
            for cmd in commands {
                let request = write(&session);
                let f = r1::decode_frame_struct(&request.data, None, true, true).unwrap();
                assert_eq!((f.module, f.cmd, f.sub), (2, cmd, 1));
                assert_eq!(f.payload, [0; 4]);
                let ack = r1::encode_v2(2, cmd, 1, &[], f.serial, 1, "firmware").unwrap();
                session
                    .receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), ack, 2)
                    .unwrap();
            }
            assert!(session.drain_effects().is_empty());
        }
    }
    #[test]
    fn stale_connection_cannot_change_replacement_and_bad_crc_fails() {
        let (session, generation) = connected(DeviceRole::G2Right);
        let auth = write(&session);
        session.disconnect(DeviceRole::G2Right).unwrap();
        session.drain_effects();
        session
            .connect(DeviceRole::G2Right, "replacement".into())
            .unwrap();
        let new_generation = session.drain_effects()[0].generation;
        session
            .report_disconnected(DeviceRole::G2Right, generation, Some("old".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Connecting);
        session
            .report_connected(DeviceRole::G2Right, new_generation, 247)
            .unwrap();
        session.drain_effects();
        session
            .report_subscribed(DeviceRole::G2Right, new_generation, None)
            .unwrap();
        session.drain_effects();
        session
            .report_subscribed(DeviceRole::G2Right, new_generation, None)
            .unwrap();
        session.drain_effects();
        let mut corrupted = auth.data;
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        session
            .receive_notification(
                DeviceRole::G2Right,
                new_generation,
                G2_NOTIFY.into(),
                corrupted,
                1,
            )
            .unwrap();
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Failed);
    }
    #[test]
    fn unsupported_actions_do_not_claim_success() {
        let session = CompanionSession::new();
        assert!(matches!(
            session.perform_action("action.tools.unknown-command".into(), "{}".into()),
            Err(SdkError::UnsupportedAction { .. })
        ));
        for action in [
            "action.glassapps.r1-health-sport-start",
            "action.glassapps.r1-health-sport-stop",
        ] {
            assert!(matches!(
                session.perform_action(action.into(), "{}".into()),
                Err(SdkError::UnsupportedAction { .. })
            ));
        }
        assert!(session.drain_effects().is_empty());
    }
    #[test]
    fn auth_timeout_retries_twice_then_reports_failure() {
        let (session, _) = connected(DeviceRole::G2Right);
        let first = write(&session);
        session.tick(1000).unwrap();
        session.tick(10999).unwrap();
        assert!(session.drain_effects().is_empty());
        session.tick(11000).unwrap();
        let second = write(&session);
        assert_ne!(first.data, second.data);
        session.tick(11001).unwrap();
        session.tick(21001).unwrap();
        write(&session);
        session.tick(21002).unwrap();
        session.tick(31002).unwrap();
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Failed);
        assert!(
            session.snapshot().links[0]
                .error
                .as_deref()
                .unwrap()
                .contains("Timed out")
        );
        assert!(session.drain_effects().is_empty());
    }
    #[test]
    fn setting_write_rejects_overlap_until_matching_ack() {
        let (session, generation) = connected(DeviceRole::G2Right);
        let auth = write(&session);
        reply_g2(&session, generation, auth, &[], 1);
        let role = write(&session);
        reply_g2(&session, generation, role, &[], 2);
        let time = write(&session);
        reply_g2(&session, generation, time, &[], 3);
        let config = write(&session);
        reply_g2(&session, generation, config, &[8, 1], 4);
        session
            .perform_action(
                "action.settings.g2-set-brightness".into(),
                r#"{"level":37}"#.into(),
            )
            .unwrap();
        let effect = write(&session);
        let f = g2::parse_frame(&effect.data).unwrap();
        let fields = parse_fields(&f.payload).unwrap();
        let magic = get_varint(&fields, 2).unwrap();
        let info = get_bytes(&fields, 3).unwrap();
        assert_eq!(info, &[0x0a, 0x02, 0x10, 0x25]);
        assert!(
            session
                .perform_action(
                    "action.settings.g2-set-app-page".into(),
                    r#"{"page":2}"#.into()
                )
                .is_err()
        );
        let mut response_body = Vec::new();
        put_int(&mut response_body, 1, magic);
        put_int(&mut response_body, 2, 0);
        let response = package(4, 77, 6, &response_body);
        for raw in g2::encode_frame(&response, 9, 0, 247, 8, 2, 1) {
            session
                .receive_notification(DeviceRole::G2Right, generation, G2_NOTIFY.into(), raw, 5)
                .unwrap();
        }
        session
            .perform_action(
                "action.settings.g2-set-app-page".into(),
                r#"{"page":2}"#.into(),
            )
            .unwrap();
        assert_eq!(write(&session).kind, EffectKind::Write);
    }
    #[test]
    fn app_actions_match_original_typescript_vectors() {
        let cases = [
            (
                "action.glassapps.g2-set-whitelist-disabled",
                r#"{"disabled":true}"#,
                "0803100132020801",
            ),
            (
                "action.glassapps.g2-translate-control",
                r#"{"command":1,"languagePair":"en-ja","useAudio":true}"#,
                "080110011a0b08011205656e2d6a611801",
            ),
            (
                "action.glassapps.g2-translate-mode-switch",
                r#"{"mode":2}"#,
                "08a301100132020802",
            ),
            (
                "action.glassapps.g2-teleprompt-control",
                r#"{"command":2}"#,
                "080110011a020802",
            ),
            (
                "action.glassapps.g2-teleprompt-request-file-list",
                r#"{"files":[{"fileId":"1","filename":"Speech"}]}"#,
                "0802100122110a0b0a0131120653706565636812020801",
            ),
            (
                "action.glassapps.g2-quicklist-add",
                r#"{"items":[{"uid":1,"completed":false,"timestamp":100,"title":"Milk"}]}"#,
                "080210012216080210011a1008011000180020642a044d696c6b3000",
            ),
        ];
        for (action, json, expected) in cases {
            let (service, cmd, field, body, _) =
                build_app_action(action, &serde_json::from_str(json).unwrap()).unwrap();
            assert!(matches!(service, 4..=6 | 12));
            assert_eq!(
                even_protocol::util::bytes_to_hex(&package(cmd, 1, field, &body)),
                expected,
                "{action}"
            );
        }
        assert_eq!(
            even_protocol::util::bytes_to_hex(&package_empty(5, 1)),
            "08051001"
        );
        assert_eq!(
            even_protocol::util::bytes_to_hex(&package(
                2,
                2,
                4,
                &navigation_favorites("Seoul Station")
            )),
            "0802100222250803120d53656f756c2053746174696f6e1204486f6d6512064f6666696365180118021803"
        );
    }
    #[test]
    fn app_action_matches_ack_and_reports_rejection() {
        let (session, generation) = connected(DeviceRole::G2Right);
        for (body, now) in [(&[][..], 1), (&[][..], 2), (&[][..], 3), (&[8, 1][..], 4)] {
            let request = write(&session);
            reply_g2(&session, generation, request, body, now);
        }
        session
            .perform_action(
                "action.glassapps.g2-translate-control".into(),
                r#"{"command":1,"languagePair":"en-ja","useAudio":true}"#.into(),
            )
            .unwrap();
        let request = write(&session);
        let frame = g2::parse_frame(&request.data).unwrap();
        assert_eq!(frame.sid, 5);
        let fields = parse_fields(&frame.payload).unwrap();
        let magic = get_varint(&fields, 2).unwrap() as u8;
        let response = package(1, magic, 7, &[8, 2]);
        for raw in g2::encode_frame(&response, 5, 0, 247, frame.sync_id, 2, 1) {
            session
                .receive_notification(DeviceRole::G2Right, generation, G2_NOTIFY.into(), raw, 5)
                .unwrap();
        }
        assert!(session.snapshot().error.unwrap().contains("rejected"));
        assert!(
            session
                .perform_action(
                    "action.glassapps.g2-translate-control".into(),
                    r#"{"command":2,"languagePair":"en-ja","useAudio":true}"#.into()
                )
                .is_ok()
        );
    }
    #[test]
    #[ignore = "requires a separately supplied pinned firmware bundle"]
    fn ota_session_verifies_bundle_and_correlates_early_begin_ack() {
        let cache = std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE");
        let bytes =
            std::fs::read(std::path::Path::new(&cache).join("g2/2.5.0.14/bundle.bin")).unwrap();
        let (session, generation) = connected(DeviceRole::G2Right);
        for (body, now) in [(&[][..], 1), (&[][..], 2), (&[][..], 3), (&[8, 1][..], 4)] {
            let request = write(&session);
            reply_g2(&session, generation, request, body, now);
        }
        let payload =
            serde_json::json!({"role":"right","version":"2.5.0.14","data":bytes}).to_string();
        session
            .perform_action("action.firmware.g2-ota".into(), payload)
            .unwrap();
        let sub = session.drain_effects().pop().unwrap();
        assert_eq!(sub.kind, EffectKind::Subscribe);
        assert_eq!(sub.characteristic, G2_OTA_NOTIFY);
        session
            .report_subscribed(DeviceRole::G2Right, generation, None)
            .unwrap();
        let begin = write(&session);
        assert_eq!(begin.characteristic, G2_OTA_WRITE);
        let sequence = begin.data[2];
        let ack = even_protocol::g2::ota::ota_ack_frame(sequence, 0xc0, 0, 0, 0);
        session
            .receive_notification(
                DeviceRole::G2Right,
                generation,
                G2_OTA_NOTIFY.into(),
                ack,
                5,
            )
            .unwrap();
        assert!(session.drain_effects().is_empty());
        session
            .report_effect_result(begin.effect_id, generation, None)
            .unwrap();
        let check = write(&session);
        assert_eq!(check.characteristic, G2_OTA_WRITE);
        assert_eq!(check.data[8], 1);
        session.disconnect(DeviceRole::G2Right).unwrap();
        session
            .report_effect_result(check.effect_id, generation, Some("late".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Idle);
    }
    #[test]
    fn efs_upload_waits_for_write_ids_and_buffers_early_firmware_ack() {
        let (session, generation) = connected(DeviceRole::G2Right);
        for (body, now) in [(&[][..], 1), (&[][..], 2), (&[][..], 3), (&[8, 1][..], 4)] {
            let request = write(&session);
            reply_g2(&session, generation, request, body, now);
        }
        session
            .perform_action(
                "action.file.upload".into(),
                r#"{"fileType":1,"path":"user/a","data":[1,2,3]}"#.into(),
            )
            .unwrap();
        let start = write(&session);
        assert_eq!(g2::parse_frame(&start.data).unwrap().sid, 0xc4);
        let send_ack = |sid, payload: &[u8]| {
            for frame in g2::encode_frame(payload, sid, 0, 247, 19, 2, 1) {
                session
                    .receive_notification(
                        DeviceRole::G2Right,
                        generation,
                        G2_FILE_NOTIFY.into(),
                        frame,
                        5,
                    )
                    .unwrap();
            }
        };
        send_ack(0xc4, &[0, 0]);
        assert!(session.drain_effects().is_empty());
        session
            .report_effect_result(start.effect_id, generation, None)
            .unwrap();
        let header = write(&session);
        assert_eq!(g2::parse_frame(&header.data).unwrap().payload, [1]);
        session
            .report_effect_result(header.effect_id, generation, None)
            .unwrap();
        let chunk = write(&session);
        let parsed = g2::parse_frame(&chunk.data).unwrap();
        assert_eq!((parsed.sid, parsed.payload), (0xc5, vec![1, 2, 3]));
        session
            .report_effect_result(chunk.effect_id, generation, None)
            .unwrap();
        send_ack(0xc5, &[1, 0]);
        assert!(session.drain_effects().is_empty());
        session.tick(15).unwrap();
        let check = write(&session);
        assert_eq!(g2::parse_frame(&check.data).unwrap().payload, [2]);
        session
            .report_effect_result(check.effect_id, generation, None)
            .unwrap();
        send_ack(0xc4, &[2, 0]);
        assert!(session.drain_effects().is_empty());
        assert!(session.snapshot().error.is_none());
        assert!(
            session
                .perform_action(
                    "action.file.upload".into(),
                    r#"{"fileType":1,"path":"user/b","data":[]}"#.into()
                )
                .is_ok()
        );
    }
    #[test]
    fn raw_characteristic_preflight_keeps_ready_link_and_rejects_abbreviations() {
        let role = DeviceRole::G2Right;
        let (session, generation) = connected(role);
        for (body, now) in [(&[][..], 1), (&[][..], 2), (&[][..], 3), (&[8, 1][..], 4)] {
            let request = write(&session);
            reply_g2(&session, generation, request, body, now);
        }
        for bad in [
            "",
            "5401",
            "5402",
            R1_WRITE,
            "00002760-08c2-11e1-9073-0e8ac72effff",
        ] {
            assert!(matches!(validate_raw_characteristic(role, bad.into()),
                Err(SdkError::InvalidInput { detail }) if detail == "unknown_characteristic"));
            assert!(matches!(session.send_raw(role, bad.into(), vec![1], false),
                Err(SdkError::InvalidInput { detail }) if detail == "unknown_characteristic"));
        }
        assert!(session.drain_effects().is_empty());
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Ready);
        assert!(validate_raw_characteristic(DeviceRole::R1, G2_NOTIFY.into()).is_err());
        assert_eq!(
            validate_raw_characteristic(DeviceRole::R1, R1_NOTIFY.to_uppercase()).unwrap(),
            R1_NOTIFY
        );
        assert_eq!(
            validate_raw_characteristic(DeviceRole::G2Left, G2_NOTIFY.to_uppercase()).unwrap(),
            G2_NOTIFY
        );
        session
            .send_raw(role, G2_WRITE.to_uppercase(), vec![1], false)
            .unwrap();
        assert_eq!(write(&session).characteristic, G2_WRITE);
    }
    #[test]
    fn write_completion_ids_are_unique_and_stale_reports_are_ignored() {
        let (session, generation) = connected(DeviceRole::G2Right);
        for (body, now) in [(&[][..], 1), (&[][..], 2), (&[][..], 3), (&[8, 1][..], 4)] {
            let request = write(&session);
            reply_g2(&session, generation, request, body, now);
        }
        session
            .send_raw(DeviceRole::G2Right, G2_WRITE.into(), vec![1], false)
            .unwrap();
        let first = write(&session);
        session
            .send_raw(DeviceRole::G2Right, G2_WRITE.into(), vec![2], false)
            .unwrap();
        let second = write(&session);
        assert_ne!(first.effect_id, second.effect_id);
        session
            .report_effect_result(second.effect_id, generation, None)
            .unwrap();
        session
            .report_effect_result(second.effect_id, generation, Some("duplicate".into()))
            .unwrap();
        assert_ne!(session.snapshot().links[0].phase, LinkPhase::Failed);
        session.disconnect(DeviceRole::G2Right).unwrap();
        session
            .report_effect_result(first.effect_id, generation, Some("late".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[0].phase, LinkPhase::Idle);
    }
    #[test]
    fn session_rejects_start_without_clock() {
        let session = CompanionSession::new();
        session.connect(DeviceRole::R1, "ring".into()).unwrap();
        let generation = session.drain_effects()[0].generation;
        session
            .report_connected(DeviceRole::R1, generation, 23)
            .unwrap();
        session.drain_effects();
        assert!(matches!(
            session.report_subscribed(DeviceRole::R1, generation, None),
            Err(SdkError::InvalidState { .. })
        ));
        assert!(session.drain_effects().is_empty());
    }
    #[test]
    fn evenhub_page_matches_original_typescript_packet() {
        let expected = "080010011a4508021a1d0800100018c004202c2800300038004004480152036e617658006201411a1f0800102c18c00420f401280030003800400848025204626f6479580162014228904e";
        assert_eq!(
            even_protocol::util::bytes_to_hex(&package(0, 1, 3, &hub_page("A", "B"))),
            expected
        );
    }
    #[test]
    fn even_ai_packets_preserve_original_fields_and_session() {
        assert_eq!(
            encode_even_ai_event(2, 1, 4),
            [0x08, 0x08, 0x10, 0x02, 0x52, 0x02, 0x08, 0x04, 0x70, 0x01]
        );
        assert_eq!(
            encode_even_ai_ask(2, 1, "Hi".into()),
            [
                0x08, 0x03, 0x10, 0x02, 0x2a, 0x0a, 0x08, 0x00, 0x10, 0x00, 0x18, 0x00, 0x22, 0x02,
                0x48, 0x69, 0x70, 0x01
            ]
        );
    }
    #[test]
    fn retry_reconnects_with_a_new_generation_and_ignores_old_disconnect() {
        let (session, old_generation) = connected(DeviceRole::R1);
        session.drain_effects();
        session
            .report_disconnected(
                DeviceRole::R1,
                old_generation,
                Some("connection lost".into()),
            )
            .unwrap();
        session.retry(DeviceRole::R1).unwrap();
        let effect = session.drain_effects().pop().unwrap();
        assert_eq!(effect.kind, EffectKind::Connect);
        assert_ne!(effect.generation, old_generation);
        session
            .report_disconnected(DeviceRole::R1, old_generation, Some("late".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Connecting);
    }
    #[test]
    fn r1_bond_precedes_pair_and_failure_does_not_hide_pair_result() {
        let session = CompanionSession::new();
        session.set_clock(1, 0).unwrap();
        session.set_bond_supported(true).unwrap();
        session.connect(DeviceRole::R1, "MAC".into()).unwrap();
        let generation = session.drain_effects()[0].generation;
        session
            .report_connected(DeviceRole::R1, generation, 23)
            .unwrap();
        session.drain_effects();
        session
            .report_subscribed(DeviceRole::R1, generation, None)
            .unwrap();
        assert_eq!(session.drain_effects()[0].kind, EffectKind::Bond);
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Bonding);
        session
            .report_bonded(DeviceRole::R1, generation, Some("user denied".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[2].bond_state, BondState::Failed);
        assert_eq!(
            session.snapshot().links[2].bond_detail.as_deref(),
            Some("user denied")
        );
        assert_eq!(write(&session).kind, EffectKind::Write);
    }
    #[test]
    fn unexpected_ready_transport_loss_reconnects_once_and_fences_old_callbacks() {
        let (session, old_generation) = connected(DeviceRole::G2Left);
        assert_eq!(session.snapshot().links[1].phase, LinkPhase::Ready);
        session
            .report_transport_lost(
                DeviceRole::G2Left,
                old_generation,
                "socket closed".into(),
                true,
            )
            .unwrap();
        let effect = session.drain_effects().pop().unwrap();
        assert_eq!(effect.kind, EffectKind::Connect);
        assert_ne!(effect.generation, old_generation);
        session
            .report_transport_lost(DeviceRole::G2Left, old_generation, "late".into(), true)
            .unwrap();
        assert!(session.drain_effects().is_empty());
        session
            .report_transport_lost(
                DeviceRole::G2Left,
                effect.generation,
                "unavailable".into(),
                true,
            )
            .unwrap();
        assert_eq!(session.snapshot().links[1].phase, LinkPhase::Failed);
        assert!(session.drain_effects().is_empty());
    }
    #[test]
    fn classify_names_consistently_with_original() {
        assert_eq!(
            classify_device("S20_123_L".into()),
            Some(DeviceRole::G2Left)
        );
        assert_eq!(
            classify_device("Even G2 demo R".into()),
            Some(DeviceRole::G2Right)
        );
        assert_eq!(classify_device("B210_123".into()), Some(DeviceRole::R1));
        assert_eq!(classify_device("DfuTarg".into()), Some(DeviceRole::R1));
        assert_eq!(classify_device("dfutarg_123".into()), Some(DeviceRole::R1));
        assert_eq!(classify_device("headphones".into()), None);
    }
}
