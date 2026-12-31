//! Generation-scoped R1 health setup. Secret persistence remains platform-owned.
use crate::ring::requests::Request;
use crate::{CompanionSession, LinkPhase, Pending, R1ActionPhase, Result, SdkError, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum GoMoreSetupPhase {
    #[default]
    Idle,
    ReadingSettings,
    CheckingStatus,
    WaitingForKey,
    ApplyingKey,
    ReadingFirmware,
    ReadingDaily,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum GoMoreKeySource {
    /// Saved earlier, or derived on this phone without an account.
    Local,
    Manual,
    /// The ring already had a key.
    Ring,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreSetupSnapshot {
    pub enabled: bool,
    pub generation: u64,
    pub phase: GoMoreSetupPhase,
    pub error: Option<String>,
    /// Attempt that received a matching successful key ACK, retained across follow-up reads.
    pub confirmed_key_attempt_id: Option<u64>,
    /// The ring's health settings, read on every connection.
    pub health_settings: Option<String>,
    /// The ring's system settings, read on every connection.
    pub system_settings: Option<String>,
    /// Why a settings read failed. Setup continues without it.
    pub settings_error: Option<String>,
    /// Key status that the ring reported: 0 set, 1 missing.
    pub key_status: Option<u32>,
    pub key_source: Option<GoMoreKeySource>,
    /// First and last four characters. The key itself is never exposed here.
    pub key_preview: Option<String>,
    pub key_active: bool,
}

#[derive(Default)]
pub(crate) struct GoMoreSetup {
    pub view: GoMoreSetupSnapshot,
    attempt: u64,
    /// Supply a missing ring key without asking the application for one.
    local_key: bool,
    acknowledged_key: Option<String>,
    sent_key: Option<String>,
    ring_uuid: Option<String>,
    tickets: u64,
    /// What confirms the key being sent, when it had to wait for the ring.
    key_ticket: Option<u64>,
}
impl std::fmt::Debug for GoMoreSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoMoreSetup")
            .field("view", &self.view)
            .field("attempt", &self.attempt)
            .field("local_key", &self.local_key)
            .finish_non_exhaustive()
    }
}
impl GoMoreSetup {
    /// Keys that must never appear in stored text.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &String> {
        self.acknowledged_key.iter().chain(&self.sent_key)
    }
}

fn validated_key(key: &str) -> Result<String> {
    let key = key.trim();
    if key.len() != 64 || !key.is_ascii() {
        return Err(SdkError::InvalidInput {
            detail: "GoMore key must be exactly 64 ASCII bytes".into(),
        });
    }
    Ok(key.into())
}

fn preview(key: &str) -> String {
    format!("{}…{}", &key[..4], &key[key.len() - 4..])
}

const KEY_TICKET: u64 = 1 << 63;
const HEALTH_SETTINGS: u8 = 14;
const SYSTEM_SETTINGS: u8 = 15;

impl State {
    /// Keep the settings and key status from any reply, including reads that
    /// the application asked for itself.
    pub(crate) fn gomore_observe(&mut self, frame: &even_protocol::r1::frame::R1Frame) {
        if frame.module != 1 || frame.cmd != 0 || !frame.ok() {
            return;
        }
        let describe = |system| {
            let hex: String = frame.payload.iter().map(|b| format!("{b:02x}")).collect();
            Some(even_protocol::r1::phone::describe_settings(&hex, system))
        };
        let setup = &mut self.gomore_setup;
        match frame.sub {
            HEALTH_SETTINGS if !frame.payload.is_empty() => {
                setup.view.health_settings = describe(false);
            }
            SYSTEM_SETTINGS if !frame.payload.is_empty() => {
                setup.view.system_settings = describe(true);
            }
            11 => {
                let Some(info) = even_protocol::r1::phone::provisioning_status(frame) else {
                    return;
                };
                setup.view.key_status = Some(info.status.into());
                if !info.uuid.trim().is_empty() {
                    setup.ring_uuid = Some(info.uuid.trim().into());
                }
                setup.view.key_active = info.status == 0;
                if info.status == 0 {
                    setup.view.key_source = Some(GoMoreKeySource::Ring);
                }
            }
            _ => {}
        }
    }

    fn gomore_local_key(&self) -> String {
        self.gomore_setup
            .acknowledged_key
            .clone()
            .unwrap_or_else(|| {
                crate::gomore::go_more_local_key_for_device(
                    self.gomore_setup.ring_uuid.clone(),
                    None,
                )
            })
    }

    fn gomore_read_settings(&mut self, sub: u8) {
        if let Err(error) =
            self.gomore_start_request(GoMoreSetupPhase::ReadingSettings, 1, 0, sub, vec![], 0)
        {
            self.gomore_fail(error.to_string());
        }
    }

    pub(crate) fn gomore_check_status(&mut self) -> Result<()> {
        self.gomore_start_request(GoMoreSetupPhase::CheckingStatus, 1, 0, 11, vec![], 0)
    }

    /// The application asked for the key status, so a missing key is supplied
    /// and a present key refreshes daily data, as on connection.
    pub(crate) fn gomore_can_recheck(&self) -> bool {
        let setup = &self.gomore_setup.view;
        setup.enabled
            && setup.generation == self.links[2].snapshot.generation
            && matches!(
                setup.phase,
                GoMoreSetupPhase::WaitingForKey
                    | GoMoreSetupPhase::Complete
                    | GoMoreSetupPhase::Failed
            )
    }

    fn gomore_start_request(
        &mut self,
        phase: GoMoreSetupPhase,
        module: u8,
        cmd: u8,
        sub: u8,
        data: Vec<u8>,
        status: u8,
    ) -> Result<()> {
        self.send_r1_action(module, cmd, sub, data, status)?;
        self.gomore_setup.attempt = self.ring_state.action.attempt_id;
        self.gomore_setup.view.phase = phase;
        self.gomore_setup.view.error = None;
        Ok(())
    }

    fn gomore_begin_daily(&mut self, version: &str) -> Result<()> {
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
        self.write_r1(2, 5, 1, vec![0; 4], 0, false)?;
        self.links[2].pending = Some(Pending::R1Daily {
            cmd: 5,
            serial: self.serial,
            include_temperature: version != "2.5.0.0005" && version != "2.5.1.0007",
        });
        self.links[2].pending_since_ms = None;
        self.ring_state.action = crate::R1ActionStatus {
            attempt_id,
            generation: self.links[2].snapshot.generation,
            module: 2,
            cmd: 5,
            sub: 1,
            serial: self.serial,
            phase: R1ActionPhase::Pending,
            ..Default::default()
        };
        self.gomore_setup.attempt = attempt_id;
        self.gomore_setup.view.phase = GoMoreSetupPhase::ReadingDaily;
        Ok(())
    }

    fn gomore_apply_key(&mut self, key: String, source: GoMoreKeySource) -> Result<()> {
        let mut data = vec![64];
        data.extend_from_slice(key.as_bytes());
        self.gomore_setup.view.confirmed_key_attempt_id = None;
        self.gomore_setup.key_ticket = None;
        self.gomore_start_request(GoMoreSetupPhase::ApplyingKey, 1, 0, 12, data, 2)?;
        let view = &mut self.gomore_setup.view;
        view.key_source = Some(source);
        view.key_preview = Some(preview(&key));
        view.key_active = false;
        self.gomore_setup.sent_key = Some(key);
        Ok(())
    }

    /// Prefer the key this ring setup last acknowledged over a derived one.
    fn gomore_missing_key(&mut self) {
        self.gomore_setup.view.phase = GoMoreSetupPhase::WaitingForKey;
        if !self.gomore_setup.local_key {
            return;
        }
        let key = self.gomore_local_key();
        if let Err(error) = self.gomore_apply_key(key, GoMoreKeySource::Local) {
            self.gomore_fail(error.to_string());
        }
    }

    /// Returns what `confirmed_key_attempt_id` shows once the ring accepts the key.
    fn gomore_submit(&mut self, key: String, source: GoMoreKeySource) -> Result<u64> {
        if !self.gomore_setup.view.enabled
            || !self.ring_usable()
            || self.gomore_setup.view.generation != self.links[2].snapshot.generation
        {
            return Err(SdkError::InvalidState {
                detail: "R1 health setup is not active for this connection".into(),
            });
        }
        if self.ring_requests_wait() {
            // Action attempts count up from one, so the top bit keeps these apart.
            let ticket = (self.gomore_setup.tickets + 1) | KEY_TICKET;
            self.wait_for_ring(
                "R1 health key",
                Request::Key {
                    key,
                    source,
                    ticket,
                },
            )?;
            self.gomore_setup.tickets += 1;
            let view = &mut self.gomore_setup.view;
            if view.phase == GoMoreSetupPhase::Failed {
                view.phase = GoMoreSetupPhase::WaitingForKey;
                view.error = None;
            }
            return Ok(ticket);
        }
        self.gomore_apply_key(key, source)?;
        Ok(self.gomore_setup.attempt)
    }

    pub(crate) fn gomore_send_waiting(
        &mut self,
        key: String,
        source: GoMoreKeySource,
        ticket: u64,
    ) -> Result<()> {
        self.gomore_apply_key(key, source)
            .inspect_err(|error| self.gomore_fail(error.to_string()))?;
        self.gomore_setup.key_ticket = Some(ticket);
        Ok(())
    }

    /// Setup is part way through its own requests, or is about to start them.
    pub(crate) fn gomore_setup_running(&self) -> bool {
        let link = &self.links[2].snapshot;
        self.gomore_setup.view.enabled
            && link.phase == LinkPhase::Ready
            && (self.gomore_setup.view.generation != link.generation
                || matches!(
                    self.gomore_setup.view.phase,
                    GoMoreSetupPhase::ReadingSettings
                        | GoMoreSetupPhase::CheckingStatus
                        | GoMoreSetupPhase::ApplyingKey
                        | GoMoreSetupPhase::ReadingFirmware
                        | GoMoreSetupPhase::ReadingDaily
                ))
    }

    /// The next step follows at once when the ring has answered the last one.
    pub(crate) fn gomore_setup_deadline(&self, now: i64) -> Option<i64> {
        (self.gomore_setup_running() && self.links[2].pending.is_none() && self.ring_flow.is_none())
            .then_some(now)
    }

    pub(crate) fn gomore_fail(&mut self, detail: String) {
        self.gomore_setup.view.phase = GoMoreSetupPhase::Failed;
        self.gomore_setup.view.error = Some(detail);
    }

    pub(crate) fn gomore_setup_tick(&mut self) {
        if !self.gomore_setup.view.enabled {
            return;
        }
        let link = &self.links[2].snapshot;
        if link.phase != LinkPhase::Ready {
            if (matches!(link.phase, LinkPhase::Idle | LinkPhase::Failed)
                || self.gomore_setup.view.generation != link.generation)
                && self.gomore_setup.view.phase != GoMoreSetupPhase::Idle
            {
                self.gomore_setup.view.phase = GoMoreSetupPhase::Idle;
                self.gomore_setup.view.generation = 0;
                self.gomore_setup.view.error = None;
                self.gomore_setup.view.confirmed_key_attempt_id = None;
            }
            return;
        }
        let generation = link.generation;
        if self.gomore_setup.view.generation != generation {
            if self.links[2].pending.is_some() || self.ring_flow.is_some() {
                return;
            }
            let view = &mut self.gomore_setup.view;
            view.generation = generation;
            view.health_settings = None;
            view.system_settings = None;
            view.settings_error = None;
            self.gomore_read_settings(HEALTH_SETTINGS);
            return;
        }
        let phase = self.gomore_setup.view.phase;
        if !matches!(
            phase,
            GoMoreSetupPhase::ReadingSettings
                | GoMoreSetupPhase::CheckingStatus
                | GoMoreSetupPhase::ApplyingKey
                | GoMoreSetupPhase::ReadingFirmware
                | GoMoreSetupPhase::ReadingDaily
        ) {
            return;
        }
        let action = &self.ring_state.action;
        if action.attempt_id != self.gomore_setup.attempt || action.generation != generation {
            self.gomore_fail("R1 health setup was superseded".into());
            return;
        }
        match action.phase {
            R1ActionPhase::Pending => return,
            R1ActionPhase::Succeeded => (),
            _ if phase == GoMoreSetupPhase::ReadingSettings => {
                // Settings are informative: neither setup nor the link fails with them.
                let error = action.error.clone();
                if self.links[2].snapshot.error == error {
                    self.links[2].snapshot.error = None;
                }
                if self.error == error {
                    self.error = None;
                }
                self.gomore_setup.view.settings_error = error;
            }
            _ => {
                self.gomore_fail(
                    action
                        .error
                        .clone()
                        .unwrap_or_else(|| "R1 health setup failed".into()),
                );
                return;
            }
        }
        let action = &self.ring_state.action;
        match phase {
            GoMoreSetupPhase::ReadingSettings if action.sub == HEALTH_SETTINGS => {
                self.gomore_read_settings(SYSTEM_SETTINGS);
            }
            GoMoreSetupPhase::ReadingSettings => {
                if let Err(error) = self.gomore_check_status() {
                    self.gomore_fail(error.to_string());
                }
            }
            GoMoreSetupPhase::CheckingStatus => {
                match action.provisioning.as_ref().map(|info| info.status) {
                    Some(0) => {
                        if let Err(error) = self.gomore_start_request(
                            GoMoreSetupPhase::ReadingFirmware,
                            1,
                            0,
                            2,
                            vec![],
                            0,
                        ) {
                            self.gomore_fail(error.to_string());
                        }
                    }
                    Some(1) => self.gomore_missing_key(),
                    _ => self.gomore_fail("R1 returned an unsupported provisioning status".into()),
                }
            }
            GoMoreSetupPhase::ApplyingKey => {
                self.gomore_setup.view.confirmed_key_attempt_id = Some(
                    self.gomore_setup
                        .key_ticket
                        .take()
                        .unwrap_or(self.gomore_setup.attempt),
                );
                self.gomore_setup.acknowledged_key = self.gomore_setup.sent_key.take();
                self.gomore_setup.view.key_active = true;
                if let Err(error) =
                    self.gomore_start_request(GoMoreSetupPhase::ReadingFirmware, 1, 0, 2, vec![], 0)
                {
                    self.gomore_fail(error.to_string());
                }
            }
            GoMoreSetupPhase::ReadingFirmware => {
                if let Some(version) = action.firmware_version.clone() {
                    if let Err(error) = self.gomore_begin_daily(&version) {
                        self.gomore_fail(error.to_string());
                    }
                } else {
                    self.gomore_fail("R1 firmware version was not reported".into());
                }
            }
            GoMoreSetupPhase::ReadingDaily => {
                self.gomore_setup.view.phase = GoMoreSetupPhase::Complete
            }
            _ => (),
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    pub fn set_gomore_auto_setup_enabled(&self, enabled: bool) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if s.gomore_setup.view.enabled == enabled {
            return Ok(());
        }
        s.gomore_setup.view = GoMoreSetupSnapshot {
            enabled,
            ..Default::default()
        };
        Ok(())
    }
    /// Activate ring health without asking for a key. When the ring reports
    /// that it has none, the session sends `stored_key`, or a key derived from
    /// the ring UUID when nothing is stored. Save `acknowledged_gomore_key`
    /// after `confirmed_key_attempt_id` changes and pass it back on restart.
    pub fn enable_gomore_local_key(&self, stored_key: Option<String>) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.gomore_setup.acknowledged_key = stored_key.as_deref().map(validated_key).transpose()?;
        s.gomore_setup.local_key = true;
        Ok(())
    }
    /// The key the ring last accepted. This is a secret: keep it in protected storage.
    pub fn acknowledged_gomore_key(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .gomore_setup
            .acknowledged_key
            .clone()
    }
    pub fn gomore_setup(&self) -> GoMoreSetupSnapshot {
        self.inner.lock().unwrap().gomore_setup.view.clone()
    }
    /// Send an existing caller-supplied key; the SDK does not persist it.
    pub fn submit_gomore_setup_key(&self, key: String) -> Result<u64> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.gomore_submit(validated_key(&key)?, GoMoreKeySource::Manual)
    }
    /// Send the saved or derived key without asking for one. Without a
    /// connected ring this only prepares it, returns `None`, and the key is
    /// sent when a ring that needs one connects.
    pub fn activate_gomore_local_key(&self) -> Result<Option<u64>> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.gomore_setup.local_key = true;
        let key = s.gomore_local_key();
        if !s.ring_usable() {
            let view = &mut s.gomore_setup.view;
            view.key_source = Some(GoMoreKeySource::Local);
            view.key_preview = Some(preview(&key));
            view.key_active = false;
            return Ok(None);
        }
        s.gomore_submit(key, GoMoreKeySource::Local).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceRole, R1_NOTIFY, r1};
    fn ready() -> CompanionSession {
        let session = CompanionSession::new();
        {
            let mut s = session.inner.lock().unwrap();
            s.links[2].snapshot.phase = LinkPhase::Ready;
            s.links[2].snapshot.generation = 5;
        }
        session.set_gomore_auto_setup_enabled(true).unwrap();
        session
    }
    /// The ring reports its settings before its key status.
    fn read_settings(s: &CompanionSession) {
        read_settings_at(s, 0);
    }
    fn read_settings_at(s: &CompanionSession, now: i64) {
        s.tick(now).unwrap();
        for (sub, reply) in [
            (14, &[0x10, 0x27, 0, 0, 1][..]),
            (15, &[0x20, 0x4e, 0, 0, 2, 3]),
        ] {
            let request = take(s, 1, 0, sub);
            assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::ReadingSettings);
            ack(s, &request, reply, 3);
            s.tick(now).unwrap();
        }
    }
    fn take(s: &CompanionSession, module: u8, cmd: u8, sub: u8) -> r1::R1Frame {
        let effect = s.drain_effects().pop().unwrap();
        let frame = r1::decode_frame_struct(&effect.data, None, true, true).unwrap();
        assert_eq!((frame.module, frame.cmd, frame.sub), (module, cmd, sub));
        frame
    }
    fn ack(s: &CompanionSession, frame: &r1::R1Frame, data: &[u8], status: u8) {
        let bytes = r1::encode_v2(
            frame.module,
            frame.cmd,
            frame.sub,
            data,
            frame.serial,
            status,
            "firmware",
        )
        .unwrap();
        let generation = s.inner.lock().unwrap().links[2].snapshot.generation;
        s.receive_notification(DeviceRole::R1, generation, R1_NOTIFY.into(), bytes, 1)
            .unwrap();
    }
    #[test]
    fn status_zero_reads_version_and_daily_once_per_generation() {
        let s = ready();
        read_settings(&s);
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\0\x42ring-id\0", 3);
        s.tick(1).unwrap();
        let version = take(&s, 1, 0, 2);
        ack(&s, &version, b"9.0.0.0001", 3);
        s.tick(2).unwrap();
        for cmd in [5, 6, 3] {
            let daily = take(&s, 2, cmd, 1);
            assert_eq!(daily.payload, vec![0; 4]);
            ack(&s, &daily, &[], 3);
        }
        s.tick(3).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Complete);
        s.set_gomore_auto_setup_enabled(true).unwrap();
        s.tick(4).unwrap();
        assert!(s.drain_effects().is_empty());
        {
            let mut state = s.inner.lock().unwrap();
            state.links[2].snapshot.phase = LinkPhase::SyncingTime;
        }
        s.tick(5).unwrap();
        {
            let mut state = s.inner.lock().unwrap();
            state.links[2].snapshot.phase = LinkPhase::Ready;
        }
        s.tick(6).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Complete);
        assert!(s.drain_effects().is_empty());
    }
    #[test]
    fn key_wait_requires_explicit_input_and_matching_ack_before_daily() {
        let s = ready();
        read_settings(&s);
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\x01\x42ring-id\0", 3);
        s.tick(1).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::WaitingForKey);
        s.tick(2).unwrap();
        assert!(s.drain_effects().is_empty());
        let supplied = "x".repeat(64);
        let attempt = s.submit_gomore_setup_key(supplied.clone()).unwrap();
        let key = take(&s, 1, 0, 12);
        assert!(!format!("{:?}", s.gomore_setup()).contains(&supplied));
        assert!(!format!("{:?}", s.snapshot()).contains(&supplied));
        assert!(!format!("{:?}", s.session_diagnostics()).contains(&supplied));
        let stale = r1::encode_v2(1, 0, 12, &[], key.serial + 1, 3, "firmware").unwrap();
        s.receive_notification(DeviceRole::R1, 5, R1_NOTIFY.into(), stale, 2)
            .unwrap();
        s.tick(3).unwrap();
        assert!(s.drain_effects().is_empty());
        ack(&s, &key, &[], 3);
        s.tick(4).unwrap();
        assert_eq!(s.gomore_setup().confirmed_key_attempt_id, Some(attempt));
        let version = take(&s, 1, 0, 2);
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::ReadingFirmware);
        ack(&s, &version, b"9.0.0.0001", 3);
        s.tick(5).unwrap();
        for cmd in [5, 6, 3] {
            let daily = take(&s, 2, cmd, 1);
            ack(&s, &daily, &[], 3);
        }
        s.tick(6).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Complete);
        assert_eq!(s.gomore_setup().confirmed_key_attempt_id, Some(attempt));
    }
    fn sent_key(s: &CompanionSession) -> (r1::R1Frame, String) {
        let frame = take(s, 1, 0, 12);
        assert_eq!((frame.payload[0], frame.status & 2), (64, 2));
        let key = String::from_utf8(frame.payload[1..].to_vec()).unwrap();
        (frame, key)
    }
    fn report_missing_key(s: &CompanionSession, uuid: &str) {
        read_settings(s);
        let status = take(s, 1, 0, 11);
        ack(s, &status, format!("\x01\x42{uuid}\0").as_bytes(), 3);
        s.tick(1).unwrap();
    }
    fn finish_daily(s: &CompanionSession) {
        s.tick(2).unwrap();
        let version = take(s, 1, 0, 2);
        ack(s, &version, b"9.0.0.0001", 3);
        s.tick(3).unwrap();
        for cmd in [5, 6, 3] {
            let daily = take(s, 2, cmd, 1);
            ack(s, &daily, &[], 3);
        }
        s.tick(4).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Complete);
    }
    #[test]
    fn local_key_is_derived_from_the_ring_uuid_and_daily_data_follows_its_ack() {
        let s = ready();
        s.enable_gomore_local_key(None).unwrap();
        assert_eq!(s.acknowledged_gomore_key(), None);
        report_missing_key(&s, "ring-uuid-001");
        let (request, key) = sent_key(&s);
        assert_eq!(
            key,
            crate::gomore::go_more_local_key("ring-uuid-001".into())
        );
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::ApplyingKey);
        assert_eq!(s.acknowledged_gomore_key(), None);
        ack(&s, &request, &[], 3);
        finish_daily(&s);
        assert_eq!(s.acknowledged_gomore_key().as_deref(), Some(key.as_str()));
        assert!(
            s.session_diagnostics()
                .iter()
                .any(|entry| entry.label == "R1_GOMORE_SET" && entry.hex == "[redacted]")
        );
        for text in [
            format!("{:?}", s.snapshot()),
            format!("{:?}", s.gomore_setup()),
            format!("{:?}", s.session_log()),
            format!("{:?}", s.session_report()),
            format!("{:?}", s.inner.lock().unwrap().gomore_setup),
        ] {
            assert!(!text.contains(&key));
        }
    }
    #[test]
    fn settings_and_the_key_preview_are_shown_without_the_key() {
        let s = ready();
        s.enable_gomore_local_key(None).unwrap();
        report_missing_key(&s, "ring-uuid-001");
        let (request, key) = sent_key(&s);
        let view = s.gomore_setup();
        assert_eq!(
            view.health_settings.as_deref(),
            Some("settings_time=10000 health_enable=1 size=5B")
        );
        assert_eq!(
            view.system_settings.as_deref(),
            Some("settings_time=20000 sw_type=2 sw_status=3 size=6B")
        );
        assert_eq!(view.key_status, Some(1));
        assert_eq!(view.key_source, Some(GoMoreKeySource::Local));
        let masked = format!("{}…{}", &key[..4], &key[60..]);
        assert_eq!(view.key_preview.as_deref(), Some(masked.as_str()));
        assert!(!view.key_active);
        ack(&s, &request, &[], 3);
        s.tick(2).unwrap();
        assert!(s.gomore_setup().key_active);
    }
    #[test]
    fn a_failed_settings_read_does_not_stop_the_key_check() {
        let s = ready();
        s.tick(0).unwrap();
        let first = take(&s, 1, 0, 14);
        ack(&s, &first, &[], 7);
        s.tick(1).unwrap();
        let second = take(&s, 1, 0, 15);
        ack(&s, &second, &[1, 0, 0, 0, 0, 0], 3);
        s.tick(2).unwrap();
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\0\x42ring-id\0", 3);
        let view = s.gomore_setup();
        assert_eq!(view.health_settings, None);
        assert!(view.system_settings.is_some());
        assert!(view.settings_error.unwrap().contains("0x07"));
        assert_eq!(view.key_source, Some(GoMoreKeySource::Ring));
        assert!(view.key_active);
        let snapshot = s.snapshot();
        assert_eq!((snapshot.error, &snapshot.links[2].error), (None, &None));
    }
    #[test]
    fn local_activation_reuses_the_saved_key_and_a_status_check_supplies_it() {
        let s = ready();
        let stored = "S".repeat(64);
        s.enable_gomore_local_key(Some(stored.clone())).unwrap();
        read_settings(&s);
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\0\x42ring-id\0", 3);
        s.tick(1).unwrap();
        finish_daily(&s);
        assert!(s.activate_gomore_local_key().unwrap().is_some());
        let (request, key) = sent_key(&s);
        assert_eq!(key, stored);
        ack(&s, &request, &[], 3);
        s.tick(1).unwrap();
        finish_daily(&s);

        s.perform_action(
            "action.glassapps.ring-request-go-more-status".into(),
            "{}".into(),
        )
        .unwrap();
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\x01\x42ring-id\0", 3);
        s.tick(5).unwrap();
        assert_eq!(sent_key(&s).1, stored);
    }
    #[test]
    fn a_key_sent_while_the_ring_is_busy_follows_the_running_setup() {
        let s = ready();
        read_settings(&s);
        let status = take(&s, 1, 0, 11);
        let supplied = "k".repeat(64);
        let attempt = s.submit_gomore_setup_key(supplied.clone()).unwrap();
        assert!(s.drain_effects().is_empty());
        assert!(!format!("{:?}", s.inner.lock().unwrap()).contains(&supplied));
        ack(&s, &status, b"\0\x42ring-id\0", 3);
        s.tick(1).unwrap();
        let version = take(&s, 1, 0, 2);
        ack(&s, &version, b"9.0.0.0001", 3);
        s.tick(2).unwrap();
        for cmd in [5, 6, 3] {
            let daily = take(&s, 2, cmd, 1);
            ack(&s, &daily, &[], 3);
        }
        s.tick(3).unwrap();
        let (request, key) = sent_key(&s);
        assert_eq!(key, supplied);
        assert_ne!(s.gomore_setup().confirmed_key_attempt_id, Some(attempt));
        ack(&s, &request, &[], 3);
        s.tick(6).unwrap();
        assert_eq!(s.gomore_setup().confirmed_key_attempt_id, Some(attempt));
        assert_eq!(s.acknowledged_gomore_key(), Some(supplied));
    }
    #[test]
    fn a_waiting_key_fails_with_the_ring_link() {
        let s = ready();
        read_settings(&s);
        s.submit_gomore_setup_key("k".repeat(64)).unwrap();
        s.disconnect(DeviceRole::R1).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Failed);
        assert!(s.drain_effects().iter().all(|e| e.data.len() < 64));
        s.tick(9).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Idle);
    }
    #[test]
    fn activation_before_connecting_prepares_a_masked_key() {
        let s = CompanionSession::new();
        s.set_gomore_auto_setup_enabled(true).unwrap();
        assert_eq!(s.activate_gomore_local_key().unwrap(), None);
        assert!(s.drain_effects().is_empty());
        let view = s.gomore_setup();
        assert_eq!(view.key_source, Some(GoMoreKeySource::Local));
        assert_eq!(view.key_preview.unwrap().chars().count(), 9);
        assert!(!view.key_active);
    }
    #[test]
    fn local_activation_without_a_ring_sends_and_reveals_nothing() {
        let s = CompanionSession::new();
        s.enable_gomore_local_key(None).unwrap();
        s.set_gomore_auto_setup_enabled(true).unwrap();
        s.tick(0).unwrap();
        assert!(s.drain_effects().is_empty());
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Idle);
        assert_eq!(s.gomore_setup().confirmed_key_attempt_id, None);
        assert_eq!(s.acknowledged_gomore_key(), None);
        let generated = crate::gomore::go_more_local_key_for_device(None, None);
        for text in [
            format!("{:?}", s.snapshot()),
            format!("{:?}", s.gomore_setup()),
            format!("{:?}", s.session_log()),
        ] {
            assert!(!text.contains(&generated));
        }
    }
    #[test]
    fn a_stored_key_is_reused_for_any_ring_and_must_be_valid() {
        let s = ready();
        assert!(s.enable_gomore_local_key(Some("short".into())).is_err());
        let stored = "M".repeat(64);
        s.enable_gomore_local_key(Some(stored.clone())).unwrap();
        report_missing_key(&s, "ring-uuid-002");
        assert_eq!(sent_key(&s).1, stored);
    }
    #[test]
    fn a_rejected_manual_key_is_not_kept_and_the_derived_key_is_used_next() {
        let s = ready();
        report_missing_key(&s, "ring-uuid-001");
        let manual = "R".repeat(64);
        s.submit_gomore_setup_key(manual.clone()).unwrap();
        let (request, key) = sent_key(&s);
        assert_eq!(key, manual);
        ack(&s, &request, &[], 7);
        s.tick(2).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Failed);
        assert_eq!(s.acknowledged_gomore_key(), None);

        s.enable_gomore_local_key(None).unwrap();
        s.set_gomore_auto_setup_enabled(false).unwrap();
        s.set_gomore_auto_setup_enabled(true).unwrap();
        report_missing_key(&s, "ring-uuid-001");
        assert_eq!(
            sent_key(&s).1,
            crate::gomore::go_more_local_key("ring-uuid-001".into())
        );
    }
    #[test]
    fn an_acknowledged_manual_key_replaces_the_derived_key_after_restart() {
        let s = ready();
        report_missing_key(&s, "ring-uuid-001");
        let manual = "M".repeat(64);
        s.submit_gomore_setup_key(manual.clone()).unwrap();
        let (request, _) = sent_key(&s);
        ack(&s, &request, &[], 3);
        s.tick(2).unwrap();
        let saved = s.acknowledged_gomore_key();
        assert_eq!(saved.as_deref(), Some(manual.as_str()));

        let restarted = ready();
        restarted.enable_gomore_local_key(saved).unwrap();
        report_missing_key(&restarted, "ring-uuid-001");
        assert_eq!(sent_key(&restarted).1, manual);
    }
    #[test]
    fn transport_errors_lose_the_key_being_applied() {
        let s = ready();
        s.enable_gomore_local_key(None).unwrap();
        report_missing_key(&s, "ring-uuid-001");
        let effect = s.drain_effects().pop().unwrap();
        let key = crate::gomore::go_more_local_key("ring-uuid-001".into());
        s.report_effect_result(effect.effect_id, 5, Some(format!("write of {key} failed")))
            .unwrap();
        let snapshot = s.snapshot();
        assert_eq!(
            snapshot.error.as_deref(),
            Some("write of [redacted] failed")
        );
        assert!(!format!("{snapshot:?}").contains(&key));
    }
    #[test]
    fn stock_firmware_skips_unacknowledged_temperature_request() {
        let s = ready();
        read_settings(&s);
        let status = take(&s, 1, 0, 11);
        ack(&s, &status, b"\0\x42ring-id\0", 3);
        s.tick(1).unwrap();
        let version = take(&s, 1, 0, 2);
        ack(&s, &version, b"2.5.1.0007", 3);
        s.tick(2).unwrap();
        for cmd in [5, 6] {
            let daily = take(&s, 2, cmd, 1);
            ack(&s, &daily, &[], 3);
        }
        s.tick(3).unwrap();
        assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Complete);
        assert!(s.drain_effects().is_empty());
    }

    #[test]
    fn rejected_or_disconnected_key_never_confirms_and_new_generation_rechecks() {
        for disconnect in [false, true] {
            let s = ready();
            read_settings(&s);
            let status = take(&s, 1, 0, 11);
            ack(&s, &status, b"\x01\x42ring-id\0", 3);
            s.tick(1).unwrap();
            assert!(s.submit_gomore_setup_key("short".into()).is_err());
            s.submit_gomore_setup_key("x".repeat(64)).unwrap();
            let key = take(&s, 1, 0, 12);
            if disconnect {
                s.disconnect(DeviceRole::R1).unwrap();
                s.drain_effects();
                s.tick(2).unwrap();
                assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Idle);
                {
                    let mut state = s.inner.lock().unwrap();
                    state.links[2].snapshot.phase = LinkPhase::Ready;
                    state.links[2].snapshot.generation = 6;
                }
                read_settings_at(&s, 3);
                take(&s, 1, 0, 11);
            } else {
                ack(&s, &key, &[], 7);
                s.tick(2).unwrap();
                assert_eq!(s.gomore_setup().phase, GoMoreSetupPhase::Failed);
                assert!(s.drain_effects().is_empty());
            }
            assert_eq!(s.gomore_setup().confirmed_key_attempt_id, None);
        }
    }
}
