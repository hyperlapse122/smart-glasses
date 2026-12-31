//! Ordered Nordic control and data writes for a connected R1 bootloader.
//! One instance owns one connection. Requests and replies can arrive in either
//! order, but a subsequent write cannot begin until both have completed.
use super::{ObjectTransfer, R1DfuErrorCode, Stage, Write, dfu};
use crate::{Result, SdkError};
use even_protocol::g2::ota::sha256_hex;
use std::sync::Mutex;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuPhase {
    Configure,
    Select,
    Transfer,
    Complete,
    Failed,
    Cancelled,
}

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuProgress {
    pub phase: R1DfuPhase,
    pub application: bool,
    pub offset: u32,
    pub total: u32,
    pub attempt: u8,
    pub ready_at_ms: u64,
    /// Absolute deadline on the monotonic clock supplied by the caller.
    pub deadline_ms: Option<u64>,
    pub error: Option<String>,
    pub error_code: Option<R1DfuErrorCode>,
}

/// Events emitted by the firmware transfer coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuEventKind {
    ObjectRetry,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuEvent {
    pub kind: R1DfuEventKind,
    /// Stable original SDK event label.
    pub label: String,
    pub summary: String,
    pub cause: R1DfuErrorCode,
    pub attempt: u8,
    pub at_ms: u64,
}

/// Informational resume diagnostics, separate from failure/retry events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuNoticeKind {
    InitResume,
    Resume,
    Rewind,
    Complete,
    Failed,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuNotice {
    pub kind: R1DfuNoticeKind,
    pub label: String,
    pub summary: String,
    pub at_ms: u64,
}

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct R1DfuWrite {
    pub ticket: u64,
    pub characteristic: String,
    pub data: Vec<u8>,
    pub with_response: bool,
}

struct Upload {
    init: Vec<u8>,
    firmware: Vec<u8>,
    application: bool,
    phase: R1DfuPhase,
    object: Option<ObjectTransfer>,
    max_size: usize,
    deadline: Option<u64>,
    ready_at: u64,
    ticket: u64,
    in_flight: bool,
    pending: Option<Vec<u8>>,
    error: Option<String>,
    error_code: Option<R1DfuErrorCode>,
    events: Vec<R1DfuEvent>,
    notices: Vec<R1DfuNotice>,
    pending_resume: Option<(R1DfuNoticeKind, String)>,
    last_now: u64,
}

impl Upload {
    fn new(init: Vec<u8>, firmware: Vec<u8>) -> Self {
        Self {
            init,
            firmware,
            application: false,
            phase: R1DfuPhase::Configure,
            object: None,
            max_size: 0,
            deadline: None,
            ready_at: 0,
            ticket: 0,
            in_flight: false,
            pending: None,
            error: None,
            error_code: None,
            events: Vec::new(),
            notices: Vec::new(),
            pending_resume: None,
            last_now: 0,
        }
    }
    fn kind(&self) -> u8 {
        if self.application {
            dfu::OBJECT_TYPE_DATA
        } else {
            dfu::OBJECT_TYPE_COMMAND
        }
    }
    fn prn(&self) -> u16 {
        if self.application {
            dfu::PRN_INTERVAL
        } else {
            0
        }
    }
    fn stop(&mut self, reason: impl Into<String>) {
        self.stop_with_code(R1DfuErrorCode::Protocol, reason);
    }
    fn stop_with_code(&mut self, code: R1DfuErrorCode, reason: impl Into<String>) {
        self.error_code = Some(code);
        self.error = Some(reason.into());
        self.finish(R1DfuPhase::Failed);
    }
    fn finish(&mut self, phase: R1DfuPhase) {
        let notice = match phase {
            R1DfuPhase::Complete => Some((
                R1DfuNoticeKind::Complete,
                "R1_DFU_COMPLETE",
                "R1 DFU complete".to_string(),
            )),
            R1DfuPhase::Failed => Some((
                R1DfuNoticeKind::Failed,
                "R1_DFU_FAILED",
                self.error.clone().unwrap_or_default(),
            )),
            _ => None,
        };
        if let Some((kind, label, summary)) = notice {
            self.notices.push(R1DfuNotice {
                kind,
                label: label.into(),
                summary,
                at_ms: self.last_now,
            });
        }
        self.phase = phase;
        self.in_flight = false;
        self.deadline = None;
        self.pending = None;
        if phase != R1DfuPhase::Transfer {
            self.pending_resume = None;
        }
    }
    fn expired(&mut self, now: u64) -> bool {
        if self.deadline.is_some_and(|d| now >= d) {
            self.stop_with_code(R1DfuErrorCode::Timeout, "R1 firmware response timed out");
        }
        matches!(
            self.phase,
            R1DfuPhase::Complete | R1DfuPhase::Failed | R1DfuPhase::Cancelled
        )
    }
    fn take_write(&mut self, now: u64) -> Option<R1DfuWrite> {
        self.last_now = now;
        if self.expired(now) || self.in_flight || self.deadline.is_some() || now < self.ready_at {
            return None;
        }
        let write = match self.phase {
            R1DfuPhase::Configure | R1DfuPhase::Select => Write {
                characteristic: dfu::DFU_CONTROL_UUID,
                with_response: true,
                data: if self.phase == R1DfuPhase::Configure {
                    dfu::encode_set_prn(self.prn())
                } else {
                    dfu::encode_select(self.kind())
                },
            },
            R1DfuPhase::Transfer => self.object.as_mut()?.next_write()?,
            _ => return None,
        };
        self.in_flight = true;
        self.ticket += 1;
        Some(R1DfuWrite {
            ticket: self.ticket,
            characteristic: write.characteristic.into(),
            data: write.data,
            with_response: write.with_response,
        })
    }
    fn completed(&mut self, ticket: u64, error: Option<String>, now: u64) -> bool {
        self.last_now = now;
        if self.expired(now) || !self.in_flight || self.ticket != ticket {
            return false;
        }
        self.in_flight = false;
        if let Some(reason) = error {
            self.stop_with_code(R1DfuErrorCode::Transport, reason);
            return true;
        }
        // The transport owns the write timeout. A firmware reboot can make the
        // write itself take longer than an ACK timeout; start that clock only
        // after the transport confirms the write, while still accepting early ACKs.
        self.deadline = Some(now.saturating_add(10_000));
        if let Some(t) = self.object.as_mut() {
            let before = (t.stage, t.attempt);
            t.write_completed(None);
            self.advance(before, now);
        } else if let Some(early) = self.pending.take() {
            self.response(early, now);
        }
        true
    }
    fn response(&mut self, bytes: Vec<u8>, now: u64) -> bool {
        self.last_now = now;
        if self.expired(now) || (self.deadline.is_none() && !self.in_flight) {
            return false;
        }
        if let Some(t) = self.object.as_mut() {
            let before = (t.stage, t.attempt);
            let matched = t.response(&bytes);
            if matched && !self.in_flight {
                self.advance(before, now);
            }
            return matched;
        }
        let Some(reply) = dfu::parse_response(&bytes) else {
            return false;
        };
        let expected = if self.phase == R1DfuPhase::Configure {
            dfu::OP_SET_PRN
        } else {
            dfu::OP_SELECT
        };
        if reply.op != expected || self.pending.is_some() {
            return false;
        }
        if self.in_flight {
            self.pending = Some(bytes);
            return true;
        }
        self.deadline = None;
        if !reply.ok() {
            self.stop(format!("R1 control status {}", reply.status));
        } else if self.phase == R1DfuPhase::Configure {
            self.phase = R1DfuPhase::Select;
        } else if let Some(selected) = dfu::parse_select_response(&reply) {
            self.select(selected, now);
        } else {
            self.stop("Malformed R1 SELECT response");
        }
        true
    }
    fn select(&mut self, selected: dfu::SelectResult, now: u64) {
        self.last_now = now;
        let image = std::mem::take(if self.application {
            &mut self.firmware
        } else {
            &mut self.init
        });
        let total = image.len();
        let size = match selected.max_size as usize {
            0 if self.application => 4096,
            n if !self.application && n < total => {
                self.stop_with_code(
                    R1DfuErrorCode::InvalidObjectSize,
                    "R1 init exceeds maximum object size",
                );
                return;
            }
            n => n,
        };
        let offset = selected.offset as usize;
        if offset > total {
            self.stop_with_code(
                R1DfuErrorCode::OffsetInvalid,
                "R1 reported an offset outside the image",
            );
            return;
        }
        let valid = offset > 0 && dfu::dfu_crc32(&image, Some(offset)) == selected.crc;
        let boundary = if offset == 0 {
            0
        } else {
            ((offset - 1) / size) * size
        };
        let end = boundary.saturating_add(size).min(total);
        if self.application && offset > 0 && !valid {
            self.notices.push(R1DfuNotice {
                kind: R1DfuNoticeKind::Rewind,
                label: "R1_DFU_REWIND".into(),
                summary: format!(
                    "R1 DFU CRC mismatch at {offset}B -> rewinding to object start {boundary}B"
                ),
                at_ms: now,
            });
        } else if valid {
            let (kind, summary) = if !self.application {
                (
                    R1DfuNoticeKind::InitResume,
                    if offset == total {
                        format!("init object already complete at {offset}B")
                    } else {
                        format!("init object resumed at {offset}B")
                    },
                )
            } else if offset == total {
                (
                    R1DfuNoticeKind::Resume,
                    "R1 DFU already complete; EXECUTE resent".into(),
                )
            } else if offset.is_multiple_of(size) {
                (
                    R1DfuNoticeKind::Resume,
                    format!("boundary offset={offset}B; previous EXECUTE resent"),
                )
            } else {
                (R1DfuNoticeKind::Resume, format!("R1 DFU resumed at {end}B"))
            };
            self.pending_resume = Some((kind, summary));
        }
        self.max_size = size;
        let mut t =
            match ObjectTransfer::new(image, self.kind(), boundary, end, self.prn() as usize) {
                Ok(t) => t,
                Err(e) => {
                    self.stop(e);
                    return;
                }
            };
        if valid {
            t.offset = offset;
            t.crc = selected.crc;
            t.stage = if offset == end {
                Stage::Execute
            } else {
                Stage::Data
            };
        }
        self.object = Some(t);
        self.phase = R1DfuPhase::Transfer;
    }
    fn advance(&mut self, previous: (Stage, u8), now: u64) {
        let Some(t) = self.object.as_mut() else {
            return;
        };
        if t.write_inflight || t.stage == Stage::Receipt {
            return;
        }
        self.deadline = None;
        if t.attempt != previous.1 && self.pending_resume.is_some() {
            self.stop_with_code(
                R1DfuErrorCode::CrcMismatch,
                "R1 resumed object CRC mismatch",
            );
            return;
        }
        if t.attempt != previous.1 {
            self.events.push(R1DfuEvent {
                kind: R1DfuEventKind::ObjectRetry,
                label: "R1_DFU_OBJECT_RETRY".into(),
                summary: "CRC mismatch; retrying data object".into(),
                cause: R1DfuErrorCode::CrcMismatch,
                attempt: previous.1,
                at_ms: now,
            });
            self.ready_at = now.saturating_add(150);
        }
        if t.stage == Stage::Complete
            && let Some((kind, summary)) = self.pending_resume.take()
        {
            let label = match kind {
                R1DfuNoticeKind::InitResume => "R1_DFU_INIT_RESUME",
                R1DfuNoticeKind::Resume => "R1_DFU_RESUME",
                R1DfuNoticeKind::Rewind => "R1_DFU_REWIND",
                R1DfuNoticeKind::Complete => "R1_DFU_COMPLETE",
                R1DfuNoticeKind::Failed => "R1_DFU_FAILED",
            };
            self.notices.push(R1DfuNotice {
                kind,
                label: label.into(),
                summary,
                at_ms: now,
            });
        }
        if previous.0 == Stage::Create && t.stage == Stage::Data && self.application && t.start == 0
        {
            self.ready_at = now.saturating_add(400);
        }
        match t.stage {
            Stage::Failed => {
                let error = t.error.clone().unwrap_or_default();
                let code = t.error_code.unwrap_or(R1DfuErrorCode::Protocol);
                if self.application && code == R1DfuErrorCode::CrcMismatch {
                    self.events.push(R1DfuEvent {
                        kind: R1DfuEventKind::ObjectRetry,
                        label: "R1_DFU_OBJECT_RETRY".into(),
                        summary: "CRC mismatch; final data object attempt failed".into(),
                        cause: code,
                        attempt: previous.1,
                        at_ms: now,
                    });
                }
                self.stop_with_code(code, error);
            }
            Stage::Complete if !self.application => {
                self.object = None;
                self.application = true;
                self.phase = R1DfuPhase::Configure;
            }
            Stage::Complete if t.end == t.image.len() => self.finish(R1DfuPhase::Complete),
            Stage::Complete => {
                let start = t.end;
                let end = start.saturating_add(self.max_size).min(t.image.len());
                let image = std::mem::take(&mut t.image);
                let prefix = t.crc;
                match ObjectTransfer::with_prefix_crc(
                    image,
                    self.kind(),
                    start,
                    end,
                    self.prn() as usize,
                    Some(prefix),
                ) {
                    Ok(next) => self.object = Some(next),
                    Err(e) => self.stop(e),
                }
            }
            _ => {}
        }
    }
    fn progress(&self) -> R1DfuProgress {
        let item = self.object.as_ref();
        let image = if self.application {
            &self.firmware
        } else {
            &self.init
        };
        R1DfuProgress {
            phase: self.phase,
            application: self.application,
            offset: item.map_or(0, |t| t.offset as u32),
            total: item.map_or(image.len(), |t| t.image.len()) as u32,
            attempt: item.map_or(1, |t| t.attempt),
            ready_at_ms: self.ready_at,
            deadline_ms: self.deadline,
            error: self.error.clone(),
            error_code: self.error_code,
        }
    }
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct R1FirmwareTransfer(Mutex<Upload>);

impl R1FirmwareTransfer {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, Upload>> {
        self.0.lock().map_err(|_| SdkError::InvalidState {
            detail: "R1 firmware state unavailable".into(),
        })
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl R1FirmwareTransfer {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(version: String, init_packet: Vec<u8>, application: Vec<u8>) -> Result<Self> {
        let invalid = || SdkError::InvalidInput {
            detail: "Expected a matching pinned R1 application and signed init packet".into(),
        };
        let (length, digest) = match version.as_str() {
            "2.5.0.0005" => (
                619_252,
                "266029c48a43382f7ccbe3a6ee07683aed2164f3a198ceaa966d96fb0c26a0d1",
            ),
            "2.5.1.0007" => (
                624_852,
                "9dc8c79fdfb6ecd3d1dbad937b72a35f9b13cf60ae527440efe269a264e7eeae",
            ),
            _ => return Err(invalid()),
        };
        if application.len() != length
            || init_packet.len() != 141
            || dfu::application_version(&application) != Some(version.as_str())
            || sha256_hex(&init_packet) != digest
            || !dfu::validate_init_packet_bytes(
                &init_packet,
                Some(&application),
                true,
                Some(3),
                Some(52),
            )
            .is_empty()
        {
            return Err(invalid());
        }
        Ok(Self(Mutex::new(Upload::new(init_packet, application))))
    }
    pub fn next_write(&self, now_ms: u64) -> Result<Option<R1DfuWrite>> {
        Ok(self.state()?.take_write(now_ms))
    }
    pub fn write_completed(&self, ticket: u64, error: Option<String>, now_ms: u64) -> Result<bool> {
        Ok(self.state()?.completed(ticket, error, now_ms))
    }
    pub fn notification(&self, bytes: Vec<u8>, now_ms: u64) -> Result<bool> {
        Ok(self.state()?.response(bytes, now_ms))
    }
    pub fn progress(&self) -> Result<R1DfuProgress> {
        Ok(self.state()?.progress())
    }
    /// Drain retry events in occurrence order.
    pub fn drain_events(&self) -> Result<Vec<R1DfuEvent>> {
        Ok(std::mem::take(&mut self.state()?.events))
    }
    /// Drain informational resume/rewind diagnostics in occurrence order.
    pub fn drain_notices(&self) -> Result<Vec<R1DfuNotice>> {
        Ok(std::mem::take(&mut self.state()?.notices))
    }
    pub fn cancel(&self) -> Result<()> {
        let mut state = self.state()?;
        if !matches!(state.phase, R1DfuPhase::Failed | R1DfuPhase::Complete) {
            state.finish(R1DfuPhase::Cancelled);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn upload() -> Upload {
        Upload::new(vec![8; 141], vec![5; 512])
    }
    fn selected(max_size: u32, offset: u32, crc: u32) -> dfu::SelectResult {
        dfu::SelectResult {
            max_size,
            offset,
            crc,
        }
    }
    #[test]
    fn init_rejects_invalid_limits_and_offsets() {
        for spec in [selected(0, 0, 0), selected(4, 0, 0), selected(256, 142, 0)] {
            let mut u = upload();
            u.select(spec, 0);
            assert_eq!(u.phase, R1DfuPhase::Failed);
            assert!(u.take_write(0).is_none());
            assert!(u.error.is_some());
        }
    }
    #[test]
    fn matching_init_resumes_before_executing_and_bad_init_crc_never_executes() {
        let mut u = upload();
        u.select(selected(256, 120, dfu::dfu_crc32(&u.init, Some(120))), 0);
        for size in [20, 1] {
            let w = u.take_write(0).unwrap();
            assert_eq!(w.data, vec![8; size]);
            assert!(u.completed(w.ticket, None, 0));
        }
        let calc = u.take_write(0).unwrap();
        assert_eq!(calc.data, dfu::encode_calc_crc());
        assert!(u.completed(calc.ticket, None, 0));
        assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &[0; 8]), 0));
        assert_eq!(u.phase, R1DfuPhase::Failed);
        assert!(u.take_write(1).is_none());
    }
    #[test]
    fn data_resume_matches_boundaries_mid_object_and_rewind() {
        for (offset, valid, first, start) in [
            (256, true, dfu::encode_execute(), 256),
            (512, true, dfu::encode_execute(), 512),
            (310, true, vec![5; 20], 310),
            (310, false, dfu::encode_create(2, 256), 256),
            (256, false, dfu::encode_create(2, 256), 0),
        ] {
            let mut u = upload();
            u.application = true;
            let crc = dfu::dfu_crc32(&u.firmware, Some(offset));
            u.select(
                selected(256, offset as u32, if valid { crc } else { crc ^ 1 }),
                0,
            );
            assert_eq!(u.progress().offset, start);
            let w = u.take_write(1).unwrap();
            assert_eq!(w.data, first);
            if first == dfu::encode_execute() {
                u.completed(w.ticket, None, 1);
                u.response(dfu::encode_response(dfu::OP_EXECUTE, 1, &[]), 2);
                if offset == 512 {
                    assert_eq!(u.phase, R1DfuPhase::Complete);
                } else {
                    assert_eq!(u.take_write(3).unwrap().data, dfu::encode_create(2, 256));
                }
            }
        }
    }
    #[test]
    fn resumed_and_retried_objects_check_the_complete_prefix() {
        let image: Vec<u8> = (0..539).map(|i| (i * 37) as u8).collect();
        let mut upload = Upload::new(vec![8; 141], image.clone());
        upload.application = true;
        let resume = 251;
        upload.select(
            selected(256, resume, dfu::dfu_crc32(&image, Some(resume as usize))),
            0,
        );

        let mut offset = resume as usize;
        let mut retried = false;
        let mut executed = Vec::new();
        for now in (1000..100_000).step_by(1000) {
            let write = upload.take_write(now).unwrap();
            assert!(upload.completed(write.ticket, None, now));
            let op = if write.characteristic == dfu::DFU_PACKET_UUID {
                assert_eq!(write.data, image[offset..offset + write.data.len()]);
                offset += write.data.len();
                if offset != 496 {
                    continue;
                }
                dfu::OP_CALC_CRC
            } else {
                write.data[0]
            };
            let mut payload = Vec::new();
            match op {
                dfu::OP_CREATE => assert_eq!(offset, upload.progress().offset as usize),
                dfu::OP_CALC_CRC => {
                    let bad = offset == 496 && !retried;
                    let crc = dfu::dfu_crc32(&image, Some(offset)) ^ u32::from(bad);
                    payload.extend_from_slice(&(offset as u32).to_le_bytes());
                    payload.extend_from_slice(&crc.to_le_bytes());
                    if bad {
                        retried = true;
                        offset = 256;
                    }
                }
                dfu::OP_EXECUTE => executed.push(offset),
                _ => panic!("unexpected control packet {op}"),
            }
            assert!(upload.response(dfu::encode_response(op, 1, &payload), now));
            if upload.phase == R1DfuPhase::Complete {
                break;
            }
        }
        assert!(retried);
        assert_eq!(executed, [256, 512, 539]);
        assert_eq!(upload.phase, R1DfuPhase::Complete);
    }
    #[test]
    fn fallback_and_receipt_failure_keep_settle_delays() {
        let mut u = Upload::new(vec![8; 141], vec![5; 5000]);
        u.application = true;
        u.select(selected(0, 0, 0), 0);
        let w = u.take_write(0).unwrap();
        assert_eq!(w.data, dfu::encode_create(2, 4096));
        u.completed(w.ticket, None, 0);
        u.response(dfu::encode_response(dfu::OP_CREATE, 1, &[]), 10);
        assert!(u.take_write(409).is_none());
        for _ in 0..12 {
            let w = u.take_write(410).unwrap();
            u.completed(w.ticket, None, 410);
        }
        assert!(u.take_write(411).is_none());
        assert!(u.response(dfu::encode_response(dfu::OP_CALC_CRC, 1, &[0; 8]), 420));
        assert_eq!(u.progress().attempt, 2);
        assert_eq!(u.events.len(), 1);
        assert_eq!(u.events[0].kind, R1DfuEventKind::ObjectRetry);
        assert_eq!(u.events[0].label, "R1_DFU_OBJECT_RETRY");
        assert_eq!(u.events[0].cause, R1DfuErrorCode::CrcMismatch);
        assert!(u.events[0].summary.contains("CRC mismatch"));
        assert!(u.take_write(569).is_none());
        assert_eq!(u.take_write(570).unwrap().data, dfu::encode_create(2, 4096));
    }
    #[test]
    fn timeout_and_cancellation_fence_late_calls() {
        let t = R1FirmwareTransfer(Mutex::new(upload()));
        let w = t.next_write(10).unwrap().unwrap();
        assert!(!t.write_completed(w.ticket + 1, None, 11).unwrap());
        assert!(t.next_write(20_000).unwrap().is_none());
        assert_eq!(t.progress().unwrap().deadline_ms, None);
        assert!(t.write_completed(w.ticket, None, 20_001).unwrap());
        assert_eq!(t.progress().unwrap().deadline_ms, Some(30_001));
        assert!(t.next_write(30_000).unwrap().is_none());
        assert!(t.next_write(30_001).unwrap().is_none());
        assert_eq!(t.progress().unwrap().phase, R1DfuPhase::Failed);
        assert_eq!(
            t.progress().unwrap().error_code,
            Some(R1DfuErrorCode::Timeout)
        );
        let t = R1FirmwareTransfer(Mutex::new(upload()));
        let w = t.next_write(10).unwrap().unwrap();
        let ack = dfu::encode_response(dfu::OP_SET_PRN, 1, &[]);
        assert!(t.notification(ack.clone(), 11).unwrap());
        t.cancel().unwrap();
        assert!(!t.write_completed(w.ticket, None, 12).unwrap());
        assert!(!t.notification(ack, 13).unwrap());
        assert!(t.next_write(20_000).unwrap().is_none());
        assert_eq!(t.progress().unwrap().phase, R1DfuPhase::Cancelled);
    }
    #[test]
    fn early_ack_after_slow_write_is_not_mistaken_for_response_timeout() {
        let t = R1FirmwareTransfer(Mutex::new(upload()));
        let w = t.next_write(10).unwrap().unwrap();
        let ack = dfu::encode_response(dfu::OP_SET_PRN, 1, &[]);
        assert!(t.notification(ack, 30_010).unwrap());
        assert!(t.write_completed(w.ticket, None, 30_011).unwrap());
        assert_eq!(t.progress().unwrap().phase, R1DfuPhase::Select);
        assert!(t.next_write(30_012).unwrap().is_some());
    }
    #[test]
    fn failure_categories_report_transport_and_protocol_errors() {
        let t = R1FirmwareTransfer(Mutex::new(upload()));
        let w = t.next_write(1).unwrap().unwrap();
        assert!(
            t.write_completed(w.ticket, Some("connection lost".into()), 2)
                .unwrap()
        );
        assert_eq!(
            t.progress().unwrap().error_code,
            Some(R1DfuErrorCode::Transport)
        );
        let mut u = upload();
        u.select(selected(4, 0, 0), 0);
        assert_eq!(
            u.progress().error_code,
            Some(R1DfuErrorCode::InvalidObjectSize)
        );
    }
}

#[cfg(test)]
#[path = "transfer/source_vectors.rs"]
mod source_vectors;
