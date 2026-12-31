//! Nordic DFU object transfer coordinator. The UniFFI package coordinator lives in `transfer`.
use even_protocol::r1::dfu;
mod entry;
mod transfer;
pub use entry::{
    R1DfuEntry, R1DfuEntryEffect, R1DfuEntryEffectKind, R1DfuEntryEvent, R1DfuEntryEventKind,
    R1DfuEntryOutcome, R1DfuEntryPhase, R1DfuEntryProgress,
};
pub use transfer::{
    R1DfuEvent, R1DfuEventKind, R1DfuNotice, R1DfuNoticeKind, R1DfuPhase, R1DfuProgress,
    R1DfuWrite, R1FirmwareTransfer,
};

/// Stable failure category for the R1 firmware transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1DfuErrorCode {
    /// The source SDK calls this `r1_dfu_crc_mismatch`.
    CrcMismatch,
    /// `r1_dfu_offset_invalid`: receiver offset exceeds the image size.
    OffsetInvalid,
    /// `r1_dfu_max_size`: receiver object cannot contain the init packet.
    InvalidObjectSize,
    Timeout,
    Transport,
    Protocol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Create,
    Data,
    Receipt,
    Calculate,
    Execute,
    Complete,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub characteristic: &'static str,
    pub data: Vec<u8>,
    pub with_response: bool,
}
/// Transfers one DFU object from an already verified complete image. The caller
/// is responsible for package pinning, bootloader discovery, SELECT, SET_PRN,
/// retries' settle delay, and reconnect. CRCs cover the complete image prefix,
/// not just the current object. `start` must be an object boundary.
pub struct ObjectTransfer {
    image: Vec<u8>,
    object_type: u8,
    start: usize,
    end: usize,
    offset: usize,
    start_crc: u32,
    crc: u32,
    prn: usize,
    packet_count: usize,
    attempt: u8,
    stage: Stage,
    write_inflight: bool,
    written: bool,
    early_response: Option<Vec<u8>>,
    error: Option<String>,
    error_code: Option<R1DfuErrorCode>,
}
impl ObjectTransfer {
    pub fn new(
        image: Vec<u8>,
        object_type: u8,
        start: usize,
        end: usize,
        prn: usize,
    ) -> Result<Self, String> {
        Self::with_prefix_crc(image, object_type, start, end, prn, None)
    }

    fn with_prefix_crc(
        image: Vec<u8>,
        object_type: u8,
        start: usize,
        end: usize,
        prn: usize,
        prefix: Option<u32>,
    ) -> Result<Self, String> {
        if start >= end || end > image.len() || end - start > u32::MAX as usize {
            return Err("invalid DFU object range".into());
        }
        if ![dfu::OBJECT_TYPE_COMMAND, dfu::OBJECT_TYPE_DATA].contains(&object_type) {
            return Err("invalid DFU object type".into());
        }
        let start_crc = prefix.unwrap_or_else(|| dfu::dfu_crc32(&image, Some(start)));
        Ok(Self {
            image,
            object_type,
            start,
            end,
            offset: start,
            start_crc,
            crc: start_crc,
            prn,
            packet_count: 0,
            attempt: 1,
            stage: Stage::Create,
            write_inflight: false,
            written: false,
            early_response: None,
            error: None,
            error_code: None,
        })
    }
    pub fn stage(&self) -> Stage {
        self.stage
    }
    pub fn offset(&self) -> usize {
        self.offset
    }
    pub fn attempt(&self) -> u8 {
        self.attempt
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn cancel(&mut self) {
        if !matches!(self.stage, Stage::Complete | Stage::Failed) {
            self.stage = Stage::Cancelled;
            self.write_inflight = false;
            self.early_response = None;
        }
    }
    fn fail(&mut self, reason: impl Into<String>) {
        self.stage = Stage::Failed;
        self.write_inflight = false;
        self.early_response = None;
        self.error = Some(reason.into());
    }
    fn retry_crc(&mut self) {
        if self.object_type == dfu::OBJECT_TYPE_COMMAND {
            self.error_code = Some(R1DfuErrorCode::CrcMismatch);
            self.fail("DFU init CRC mismatch");
        } else if self.attempt >= 3 {
            self.error_code = Some(R1DfuErrorCode::CrcMismatch);
            self.fail("DFU CRC mismatch after three object attempts");
        } else {
            self.attempt += 1;
            self.offset = self.start;
            self.crc = self.start_crc;
            self.packet_count = 0;
            self.stage = Stage::Create;
            self.write_inflight = false;
            self.early_response = None;
        }
    }
    pub fn next_write(&mut self) -> Option<Write> {
        if self.write_inflight {
            return None;
        }
        let (characteristic, data, with_response) = match self.stage {
            Stage::Create => (
                dfu::DFU_CONTROL_UUID,
                dfu::encode_create(self.object_type, (self.end - self.start) as u32),
                true,
            ),
            Stage::Data => (
                dfu::DFU_PACKET_UUID,
                self.image[self.offset..(self.offset + dfu::PACKET_SIZE).min(self.end)].to_vec(),
                false,
            ),
            Stage::Calculate => (dfu::DFU_CONTROL_UUID, dfu::encode_calc_crc(), true),
            Stage::Execute => (dfu::DFU_CONTROL_UUID, dfu::encode_execute(), true),
            _ => return None,
        };
        self.write_inflight = true;
        self.written = false;
        Some(Write {
            characteristic,
            data,
            with_response,
        })
    }
    pub fn write_completed(&mut self, error: Option<&str>) {
        if !self.write_inflight {
            return;
        }
        if let Some(error) = error {
            self.fail(error);
            return;
        }
        self.written = true;
        if self.stage == Stage::Data {
            let end = (self.offset + dfu::PACKET_SIZE).min(self.end);
            // Undo the final XOR before extending the checksum with this confirmed packet.
            self.crc =
                even_protocol::crc::crc32_ieee(&self.image[self.offset..end], !self.crc, u32::MAX);
            self.offset = end;
            self.packet_count += 1;
            self.write_inflight = false;
            if self.prn > 0 && self.packet_count.is_multiple_of(self.prn) {
                self.stage = Stage::Receipt;
            } else if self.offset == self.end {
                self.stage = Stage::Calculate;
            }
        }
        if let Some(response) = self.early_response.take() {
            self.response(&response);
        }
    }
    /// Match only the expected control opcode; the transport must fence responses
    /// by connection generation. A receipt may precede its packet write callback.
    pub fn response(&mut self, data: &[u8]) -> bool {
        let Some(response) = dfu::parse_response(data) else {
            return false;
        };
        if self.stage == Stage::Data
            && self.write_inflight
            && self.prn > 0
            && (self.packet_count + 1).is_multiple_of(self.prn)
            && response.op == dfu::OP_CALC_CRC
        {
            self.early_response = Some(data.to_vec());
            return true;
        }
        let expected = match self.stage {
            Stage::Create => dfu::OP_CREATE,
            Stage::Receipt | Stage::Calculate => dfu::OP_CALC_CRC,
            Stage::Execute => dfu::OP_EXECUTE,
            _ => return false,
        };
        if response.op != expected {
            return false;
        }
        if self.stage != Stage::Receipt && (!self.write_inflight || !self.written) {
            if self.write_inflight {
                self.early_response = Some(data.to_vec());
                return true;
            }
            return false;
        }
        if !response.ok() {
            self.fail(format!("DFU command rejected ({})", response.status));
            return true;
        }
        self.write_inflight = false;
        match self.stage {
            Stage::Create => self.stage = Stage::Data,
            Stage::Receipt | Stage::Calculate => {
                let Some((offset, crc)) = dfu::parse_calc_crc_response(&response) else {
                    self.retry_crc();
                    return true;
                };
                if offset as usize != self.offset || crc != self.crc {
                    self.retry_crc();
                } else if self.stage == Stage::Receipt {
                    self.stage = if self.offset < self.end {
                        Stage::Data
                    } else {
                        Stage::Calculate
                    };
                } else {
                    self.stage = Stage::Execute;
                }
            }
            Stage::Execute => self.stage = Stage::Complete,
            _ => {}
        }
        true
    }
    pub fn timeout(&mut self) {
        if self.write_inflight || self.stage == Stage::Receipt {
            self.fail("DFU response timed out");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn response(op: u8, payload: &[u8]) -> Vec<u8> {
        dfu::encode_response(op, dfu::STATUS_SUCCESS, payload)
    }
    fn receipt(image: &[u8], offset: usize, corrupt: bool) -> Vec<u8> {
        let mut payload = (offset as u32).to_le_bytes().to_vec();
        let crc = dfu::dfu_crc32(image, Some(offset)) ^ u32::from(corrupt);
        payload.extend_from_slice(&crc.to_le_bytes());
        response(dfu::OP_CALC_CRC, &payload)
    }
    #[test]
    fn writes_object_with_prn_crc_and_execute() {
        let image = vec![42; 300];
        let mut t = ObjectTransfer::new(image.clone(), 2, 0, 300, 12).unwrap();
        assert_eq!(t.next_write().unwrap().data, dfu::encode_create(2, 300));
        t.write_completed(None);
        assert!(t.response(&response(dfu::OP_CREATE, &[])));
        for i in 0..15 {
            let w = t.next_write().unwrap();
            assert_eq!(w.characteristic, dfu::DFU_PACKET_UUID);
            if i == 11 {
                assert!(t.response(&receipt(&image, 240, false)));
            }
            t.write_completed(None);
        }
        assert_eq!(t.stage(), Stage::Calculate);
        assert_eq!(t.next_write().unwrap().data, [3]);
        t.write_completed(None);
        assert!(t.response(&receipt(&image, 300, false)));
        assert_eq!(t.next_write().unwrap().data, [4]);
        t.write_completed(None);
        assert!(t.response(&response(dfu::OP_EXECUTE, &[])));
        assert_eq!(t.stage(), Stage::Complete);
    }
    #[test]
    fn receipt_on_last_packet_still_requires_explicit_crc_check() {
        let image = vec![7; 240];
        let mut t = ObjectTransfer::new(image.clone(), 2, 0, 240, 12).unwrap();
        t.next_write();
        t.write_completed(None);
        t.response(&response(dfu::OP_CREATE, &[]));
        for _ in 0..12 {
            t.next_write();
            t.write_completed(None);
        }
        assert_eq!(t.stage(), Stage::Receipt);
        t.response(&receipt(&image, 240, false));
        assert_eq!(t.stage(), Stage::Calculate);
        assert_eq!(t.next_write().unwrap().data, [3]);
    }
    #[test]
    fn standalone_object_includes_prior_bytes_in_early_receipts() {
        let image = (0..57).collect::<Vec<u8>>();
        let mut transfer = ObjectTransfer::new(image.clone(), 2, 40, 57, 1).unwrap();
        transfer.next_write().unwrap();
        transfer.write_completed(None);
        assert!(transfer.response(&response(dfu::OP_CREATE, &[])));
        assert_eq!(transfer.next_write().unwrap().data, image[40..]);
        assert!(transfer.response(&receipt(&image, 57, false)));
        transfer.write_completed(None);
        assert_eq!(transfer.stage(), Stage::Calculate);
    }
    #[test]
    fn bad_crc_restarts_object_and_stops_after_three_attempts() {
        let image = vec![1; 20];
        let mut t = ObjectTransfer::new(image.clone(), 2, 0, 20, 0).unwrap();
        for attempt in 1..=3 {
            assert_eq!(t.attempt(), attempt);
            t.next_write();
            t.write_completed(None);
            t.response(&response(dfu::OP_CREATE, &[]));
            t.next_write();
            t.write_completed(None);
            t.next_write();
            t.write_completed(None);
            t.response(&receipt(&image, 20, true));
        }
        assert_eq!(t.stage(), Stage::Failed);
        assert!(t.next_write().is_none());
    }
}
