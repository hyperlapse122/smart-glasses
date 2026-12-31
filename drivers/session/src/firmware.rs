//! A transport-independent G2 OTA transfer coordinator.
//!
//! The caller must subscribe to the OTA characteristic and serialize writes before
//! delivering acknowledgements. Only verified, pinned firmware bundles may enter
//! the production constructor. The UniFFI session drives this state via action.firmware.g2-ota.
use even_protocol::g2::ota::{self, Bundle, Component, OtaAck};

pub mod cache;
pub(crate) mod dedicated;
mod installation;
mod report;
pub mod request;
use crate::OtaProgress;
pub(crate) use installation::InstallTracker;
pub use installation::{G2Installation, G2InstallationStatus};
pub use report::R1FirmwareResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Begin,
    FileCheck,
    Block,
    End,
    RetryDelay,
    Restarting,
    Complete,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteBatch {
    pub sequence: u8,
    pub opcode: u8,
    pub frames: Vec<Vec<u8>>,
    pub timeout_ms: u64,
}

/// Drive with a monotonic millisecond clock. A batch must be fully written before
/// its ack is delivered. Errors and disconnects require `abort`; timeout after END
/// never retries because firmware may already be installing the image.
pub struct G2OtaTransfer {
    pub(crate) version: String,
    components: Vec<Component>,
    stage: Stage,
    component: usize,
    offset: usize,
    seq: u8,
    expected: Option<(u8, u8)>,
    due: Option<u64>,
    begin_attempt: u8,
    component_attempt: u8,
    block_attempt: u8,
    error: Option<String>,
}
impl G2OtaTransfer {
    /// Check both bundle and component pins before any firmware write is possible.
    /// An error starts with `invalid_g2_bundle` or `g2_pin_mismatch`.
    pub fn from_pinned_bundle(bytes: &[u8], version: &str) -> Result<Self, String> {
        let bundle =
            ota::parse_bundle_typed(bytes).map_err(|e| format!("invalid_g2_bundle: {e}"))?;
        ota::assert_pinned(&bundle, version).map_err(|e| format!("g2_pin_mismatch: {e}"))?;
        Ok(Self::from_verified_bundle(bundle))
    }
    fn from_verified_bundle(bundle: Bundle) -> Self {
        Self {
            version: bundle.version,
            components: bundle.components,
            stage: Stage::Begin,
            component: 0,
            offset: 0,
            seq: 0,
            expected: None,
            due: None,
            begin_attempt: 0,
            component_attempt: 1,
            block_attempt: 0,
            error: None,
        }
    }
    /// Build the periodic DevCfg heartbeat for the separate OTA control characteristic.
    /// The caller schedules it every 12 seconds while connected and stops it on termination.
    pub fn heartbeat(&mut self) -> Option<Vec<Vec<u8>>> {
        if matches!(
            self.stage,
            Stage::Restarting | Stage::Complete | Stage::Cancelled | Stage::Failed
        ) {
            return None;
        }
        self.seq = self.seq.wrapping_add(1);
        Some(ota::ota_heartbeat(self.seq))
    }
    /// Adjust an outstanding deadline when the transport first establishes its clock epoch.
    pub(crate) fn rebase_clock(&mut self, now: u64) {
        if let Some(due) = self.due {
            self.due = Some(now.saturating_add(due));
        }
    }
    pub(crate) fn due(&self) -> Option<u64> {
        self.due
    }
    pub fn stage(&self) -> Stage {
        self.stage
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn progress(&self) -> (usize, usize, usize) {
        (self.component, self.components.len(), self.offset)
    }
    pub fn cancel(&mut self) {
        if !matches!(self.stage, Stage::Complete | Stage::Failed) {
            self.stage = Stage::Cancelled;
            self.expected = None;
            self.due = None;
        }
    }
    pub fn abort(&mut self, reason: impl Into<String>) {
        if !matches!(self.stage, Stage::Complete | Stage::Cancelled) {
            self.fail(reason.into());
        }
    }
    fn fail(&mut self, reason: String) {
        self.stage = Stage::Failed;
        self.expected = None;
        self.due = None;
        self.error = Some(reason);
    }
    /// Emits the first packet, or a delayed block retry when due. Polling while
    /// waiting for an ack or before the retry delay has elapsed returns None.
    pub fn poll(&mut self, now_ms: u64) -> Option<WriteBatch> {
        if self.expected.is_some() {
            return None;
        }
        if self.stage == Stage::RetryDelay {
            if now_ms < self.due? {
                return None;
            }
            self.stage = Stage::Block;
            self.due = None;
        }
        if !matches!(
            self.stage,
            Stage::Begin | Stage::FileCheck | Stage::Block | Stage::End
        ) {
            return None;
        }
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        let (op, frames, timeout) = match self.stage {
            Stage::Begin => {
                self.begin_attempt += 1;
                (ota::OP_BEGIN, ota::ota_begin(seq), 8_000)
            }
            Stage::FileCheck => (
                ota::OP_FILE_CHECK,
                ota::ota_file_check(&self.components[self.component].header, seq)
                    .expect("verified component header"),
                8_000,
            ),
            Stage::Block => {
                let data = &self.components[self.component].payload;
                let end = (self.offset + ota::OTA_BLOCK_BYTES).min(data.len());
                (
                    ota::OP_BLOCK,
                    ota::ota_block(&data[self.offset..end], seq),
                    4_000,
                )
            }
            Stage::End => (ota::OP_END, ota::ota_end(seq), 300_000),
            _ => return None,
        };
        self.expected = Some((op, seq));
        self.due = Some(now_ms.saturating_add(timeout));
        Some(WriteBatch {
            sequence: seq,
            opcode: op,
            frames,
            timeout_ms: timeout,
        })
    }
    /// Ignore unrelated/stale ACKs; return true only if this transfer consumed one.
    pub fn acknowledge(&mut self, ack: &OtaAck, now_ms: u64) -> bool {
        self.match_ack(ack, now_ms, true)
    }

    pub(crate) fn match_ack(&mut self, ack: &OtaAck, now_ms: u64, require_sequence: bool) -> bool {
        // Original lenses can answer BLOCK on the data SID. Other command
        // replies still have to arrive on the control SID.
        let valid_service = ack.sid == ota::OTA_SID_CONTROL
            || (ack.opcode == ota::OP_BLOCK && ack.sid == ota::OTA_SID_BLOCK);
        if !valid_service
            || !self.expected.is_some_and(|(op, seq)| {
                op == ack.opcode && (!require_sequence || seq == ack.sequence)
            })
        {
            return false;
        }
        if self.due.is_some_and(|due| now_ms >= due) {
            self.tick(now_ms);
            return false;
        }
        self.expected = None;
        self.due = None;
        match self.stage {
            Stage::Begin if ack.status == 0 => {
                self.stage = Stage::FileCheck;
            }
            Stage::Begin => {
                if self.begin_attempt >= 3 {
                    self.fail(format!("BEGIN rejected ({})", ack.status));
                }
            }
            Stage::FileCheck if ack.status == 0 => {
                self.offset = 0;
                self.block_attempt = 0;
                self.stage = if self.components[self.component].payload.is_empty() {
                    Stage::End
                } else {
                    Stage::Block
                };
            }
            Stage::Block if ack.status == 0 => {
                self.offset = (self.offset + ota::OTA_BLOCK_BYTES)
                    .min(self.components[self.component].payload.len());
                self.block_attempt = 0;
                if self.offset == self.components[self.component].payload.len() {
                    self.stage = Stage::End;
                }
            }
            Stage::Block => {
                self.block_attempt += 1;
                if self.block_attempt < 3 {
                    self.stage = Stage::RetryDelay;
                    self.due = Some(now_ms.saturating_add(80));
                } else {
                    self.retry_component(format!(
                        "component_failed: BLOCK rejected ({}) {}",
                        ack.status,
                        ota::ota_status_label(ack.status)
                    ));
                }
            }
            Stage::End if ota::OTA_END_OK.contains(&ack.status) => {
                self.component += 1;
                self.offset = 0;
                self.component_attempt = 1;
                self.block_attempt = 0;
                if self.component < self.components.len() {
                    self.stage = Stage::FileCheck;
                } else if ack.status == 0 {
                    self.stage = Stage::Complete;
                } else {
                    self.stage = Stage::Restarting;
                    self.due = Some(now_ms.saturating_add(10_000));
                }
            }
            Stage::FileCheck | Stage::End => self.retry_component(format!(
                "OTA command {} rejected ({})",
                ack.opcode, ack.status
            )),
            _ => {}
        }
        true
    }
    fn retry_component(&mut self, reason: String) {
        if self.component_attempt >= 3 {
            self.fail(reason);
        } else {
            self.component_attempt += 1;
            self.block_attempt = 0;
            self.offset = 0;
            self.stage = Stage::FileCheck;
        }
    }
    /// Called by the platform timer. The in-flight END is never replayed.
    pub fn tick(&mut self, now_ms: u64) {
        if self.due.is_none_or(|due| now_ms < due) {
            return;
        }
        if self.stage == Stage::Restarting {
            self.due = None;
            self.stage = Stage::Complete;
            return;
        }
        if self.expected.is_none() {
            return;
        }
        self.expected = None;
        self.due = None;
        match self.stage {
            Stage::Begin if self.begin_attempt < 3 => {}
            Stage::FileCheck | Stage::Block => {
                self.retry_component("component_failed: OTA ACK timeout".into())
            }
            _ => self.fail("ack_timeout: OTA ACK timeout".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transfer() -> G2OtaTransfer {
        let component = Component {
            index: 0,
            entry_id: 0,
            type_id: 0,
            name: "test".into(),
            offset: 0,
            payload_size: 4097,
            crc32c: 0,
            header: vec![0; 128],
            payload: vec![0x42; 4097],
            main: None,
            bootloader_run_base: None,
            case_image_size: None,
        };
        G2OtaTransfer {
            version: String::new(),
            components: vec![component],
            stage: Stage::Begin,
            component: 0,
            offset: 0,
            seq: 0,
            expected: None,
            due: None,
            begin_attempt: 0,
            component_attempt: 1,
            block_attempt: 0,
            error: None,
        }
    }
    fn ack(t: &mut G2OtaTransfer, b: &WriteBatch, status: u8, now: u64) {
        let a = OtaAck {
            sequence: b.sequence,
            sid: ota::OTA_SID_CONTROL,
            flag: 0,
            opcode: b.opcode,
            status,
        };
        assert!(t.acknowledge(&a, now));
    }
    #[test]
    fn sequences_components_and_retries_nak_without_repeating_accepted_block() {
        let mut t = transfer();
        let begin = t.poll(0).unwrap();
        assert_eq!(begin.opcode, ota::OP_BEGIN);
        ack(&mut t, &begin, 0, 0);
        let check = t.poll(1).unwrap();
        let heartbeat = t.heartbeat().unwrap();
        assert_eq!(heartbeat[0][6], ota::OTA_SID_HEARTBEAT);
        assert_eq!(check.opcode, ota::OP_FILE_CHECK);
        ack(&mut t, &check, 0, 1);
        let first = t.poll(2).unwrap();
        assert_eq!(first.opcode, ota::OP_BLOCK);
        assert_eq!(first.frames.len(), 19);
        let stale = OtaAck {
            sequence: first.sequence.wrapping_sub(1),
            sid: ota::OTA_SID_CONTROL,
            flag: 0,
            opcode: ota::OP_BLOCK,
            status: 0,
        };
        assert!(!t.acknowledge(&stale, 2));
        let mut reply = OtaAck {
            sequence: first.sequence,
            sid: ota::OTA_SID_HEARTBEAT,
            ..stale
        };
        assert!(!t.acknowledge(&reply, 2));
        reply.sid = ota::OTA_SID_BLOCK;
        reply.status = 3;
        assert!(t.acknowledge(&reply, 2));
        assert_eq!(t.stage(), Stage::RetryDelay);
        assert!(t.poll(81).is_none());
        let retry = t.poll(82).unwrap();
        assert_ne!(retry.sequence, first.sequence);
        ack(&mut t, &retry, 0, 82);
        assert_eq!(t.progress().2, 4096);
        let second = t.poll(83).unwrap();
        assert_eq!(second.frames.len(), 2);
        ack(&mut t, &second, 0, 83);
        let end = t.poll(84).unwrap();
        assert_eq!(end.opcode, ota::OP_END);
        ack(&mut t, &end, 0, 84);
        assert_eq!(t.stage(), Stage::Complete);
        assert!(t.poll(85).is_none());
    }
    #[test]
    fn rejects_unpinned_bytes_and_never_replays_end_on_timeout() {
        assert!(G2OtaTransfer::from_pinned_bundle(&[0; 128], ota::VERSION).is_err());
        let mut t = transfer();
        for _ in 0..3 {
            let b = t.poll(0).unwrap();
            ack(&mut t, &b, 0, 0);
        }
        let b = t.poll(1).unwrap();
        ack(&mut t, &b, 0, 1);
        assert_eq!(t.stage(), Stage::End);
        let end = t.poll(2).unwrap();
        assert_eq!(end.timeout_ms, 300_000);
        t.tick(300_001);
        assert_eq!(t.stage(), Stage::End);
        t.tick(300_002);
        assert_eq!(t.stage(), Stage::Failed);
        assert!(t.poll(300_003).is_none());
    }
    #[test]
    fn retries_exhaustion_and_cancel_stop_writes() {
        let mut t = transfer();
        let b = t.poll(0).unwrap();
        ack(&mut t, &b, 0, 0);
        for attempt in 0..3 {
            let b = t.poll(attempt).unwrap();
            assert_eq!(b.opcode, ota::OP_FILE_CHECK);
            ack(&mut t, &b, 7, attempt);
        }
        assert_eq!(t.stage(), Stage::Failed);
        assert!(t.error().unwrap().contains("rejected"));
        assert!(t.poll(10).is_none());
        let mut t = transfer();
        let b = t.poll(0).unwrap();
        t.cancel();
        ack_ignored(&mut t, &b);
        assert_eq!(t.stage(), Stage::Cancelled);
        assert!(t.poll(99999).is_none());
    }
    fn ack_ignored(t: &mut G2OtaTransfer, b: &WriteBatch) {
        let a = OtaAck {
            sequence: b.sequence,
            sid: ota::OTA_SID_CONTROL,
            flag: 0,
            opcode: b.opcode,
            status: 0,
        };
        assert!(!t.acknowledge(&a, 1));
    }
}

#[cfg(test)]
mod pinned_fixture_test {
    use super::*;
    /// Run explicitly with EVEN_FIRMWARE_CACHE holding an authorized pinned image.
    #[test]
    #[ignore = "requires a separately supplied pinned firmware bundle"]
    fn accepts_pinned_previous_bundle_before_begin() {
        let cache = std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE");
        let path = std::path::Path::new(&cache).join("g2/2.5.0.14/bundle.bin");
        let bytes = std::fs::read(path).expect("read firmware bundle");
        let mut transfer =
            G2OtaTransfer::from_pinned_bundle(&bytes, ota::PREVIOUS_VERSION).unwrap();
        let batch = transfer.poll(0).unwrap();
        assert_eq!(batch.opcode, ota::OP_BEGIN);
        assert_eq!(transfer.progress().1, 6);
        assert!(G2OtaTransfer::from_pinned_bundle(&bytes, ota::VERSION).is_err());
        let mut parsed = ota::parse_bundle_typed(&bytes).unwrap();
        assert!(ota::assert_pinned(&parsed, ota::PREVIOUS_VERSION).is_ok());
        assert!(ota::assert_pinned_latest(&parsed).is_err());
        parsed.bytes[0] = 0;
        assert!(ota::assert_pinned(&parsed, ota::PREVIOUS_VERSION).is_err());
    }
}

#[cfg(all(
    any(test, feature = "renode-test-fixtures"),
    not(any(target_os = "ios", target_os = "android"))
))]
mod fixture;

#[cfg(test)]
mod transfer_tests;
