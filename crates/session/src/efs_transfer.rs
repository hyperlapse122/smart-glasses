//! EFS upload coordinator used by CompanionSession for notification and file transfers.
use even_protocol::g2::efs;
use serde_json::{Value, json};

const CHUNK_SIZE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Start,
    DataHeader,
    Data,
    Check,
    Complete,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub service: u8,
    pub payload: Vec<u8>,
}
/// The host writes each output in order, reports write completion, then forwards
/// the corresponding firmware responses. Call `timeout` if a response is lost.
#[derive(Debug)]
pub struct EfsUpload {
    data: Vec<u8>,
    start: Vec<u8>,
    path: String,
    file_type: u32,
    last_response: Option<u8>,
    failed_stage: Option<Stage>,
    status_error: Option<String>,
    stage: Stage,
    offset: usize,
    in_flight: bool,
    written: bool,
    attempts: u8,
    delay: Option<i64>,
    resume: Option<i64>,
    error: Option<String>,
}
impl EfsUpload {
    pub fn new(file_type: u32, data: Vec<u8>, path: &str) -> Result<Self, String> {
        let start = efs::start_payload(file_type, &data, path).map_err(|e| e.to_string())?;
        Ok(Self {
            data,
            start,
            path: efs::path_for(path).into(),
            file_type,
            last_response: None,
            failed_stage: None,
            status_error: None,
            stage: Stage::Start,
            offset: 0,
            in_flight: false,
            written: false,
            attempts: 0,
            delay: None,
            resume: None,
            error: None,
        })
    }
    pub fn stage(&self) -> Stage {
        self.stage
    }
    pub fn progress(&self) -> (usize, usize) {
        (self.offset, self.data.len())
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn cancel(&mut self) {
        if !matches!(self.stage, Stage::Complete | Stage::Failed) {
            self.stage = Stage::Cancelled;
            self.in_flight = false;
        }
    }
    fn fail(&mut self, error: impl Into<String>) {
        self.failed_stage = Some(self.stage);
        self.status_error = Some(match self.stage {
            Stage::Start => "File START failed".into(),
            Stage::DataHeader => "File data header failed".into(),
            Stage::Data => "C5 data transfer failed".into(),
            Stage::Check => "File result check failed".into(),
            _ => "File transfer failed".into(),
        });
        self.stage = Stage::Failed;
        self.in_flight = false;
        self.error = Some(error.into());
    }
    fn retry_or_fail(&mut self, reason: impl Into<String>) {
        if matches!(self.stage, Stage::Start | Stage::Check) && self.attempts < 3 {
            self.in_flight = false;
            self.written = false;
            self.delay = Some(60);
        } else {
            self.fail(reason)
        }
    }
    pub(super) fn in_flight(&self) -> bool {
        self.in_flight
    }
    pub(super) fn next_write_at(&mut self, now: i64) -> Option<Write> {
        if let Some(delay) = self.delay.take() {
            self.resume = Some(now.saturating_add(delay))
        }
        if self.resume.is_some_and(|time| now < time) {
            return None;
        }
        self.resume = None;
        self.next_write()
    }
    /// When a delayed write may go out. Absent once it can go out at once.
    pub(super) fn resume_at(&self) -> Option<i64> {
        self.delay.is_none().then_some(self.resume).flatten()
    }
    pub fn next_write(&mut self) -> Option<Write> {
        if self.in_flight {
            return None;
        }
        let (service, payload) = match self.stage {
            Stage::Start => (0xc4, self.start.clone()),
            Stage::DataHeader => (0xc4, vec![1]),
            Stage::Data => (
                0xc5,
                self.data
                    [self.offset..(self.offset.saturating_add(CHUNK_SIZE)).min(self.data.len())]
                    .to_vec(),
            ),
            Stage::Check => (0xc4, vec![2]),
            _ => return None,
        };
        self.attempts = self.attempts.saturating_add(1);
        self.in_flight = true;
        self.written = false;
        Some(Write { service, payload })
    }
    pub fn write_completed(&mut self, error: Option<&str>) {
        if !self.in_flight {
            return;
        }
        if let Some(error) = error {
            self.retry_or_fail(error);
            return;
        }
        self.written = true;
        // Firmware never acknowledges the DATA header.
        if self.stage == Stage::DataHeader {
            self.in_flight = false;
            self.attempts = 0;
            self.stage = if self.data.is_empty() {
                Stage::Check
            } else {
                Stage::Data
            };
        }
    }
    /// `service` is C4 for command responses and C5 for raw data responses.
    /// A late C5 failure is still fatal while RESULT_CHECK is in flight.
    pub fn response(&mut self, service: u8, payload: &[u8]) -> bool {
        if payload.len() < 2
            || matches!(
                self.stage,
                Stage::Complete | Stage::Failed | Stage::Cancelled
            )
        {
            return false;
        }
        if service == 0xc5 && payload[1] != 0 && matches!(self.stage, Stage::Data | Stage::Check) {
            // The raw transfer owns C5 failures until RESULT_CHECK settles.
            self.last_response = Some(payload[1]);
            self.stage = Stage::Data;
            self.fail(format!("EFS data rejected ({})", payload[1]));
            self.status_error = efs::Response::parse(payload, false)
                .map(|rsp| format!("File data response {}", rsp.label()));
            return true;
        }
        if !self.in_flight || !self.written {
            return false;
        }
        match self.stage {
            Stage::Start if service == 0xc4 && payload[0] == 0 => {
                self.last_response = Some(payload[1]);
                if payload[1] != 0 {
                    self.retry_or_fail(format!("EFS start rejected ({})", payload[1]));
                } else {
                    self.in_flight = false;
                    self.attempts = 0;
                    self.stage = Stage::DataHeader;
                }
                true
            }
            Stage::Data if service == 0xc5 => {
                self.last_response = Some(payload[1]);
                self.in_flight = false;
                self.delay = Some(10);
                self.attempts = 0;
                self.offset = (self.offset.saturating_add(CHUNK_SIZE)).min(self.data.len());
                if self.offset == self.data.len() {
                    self.stage = Stage::Check;
                }
                true
            }
            Stage::Check if service == 0xc4 && payload[0] == 2 => {
                self.last_response = Some(payload[1]);
                if payload[1] != 0 {
                    self.retry_or_fail(format!("EFS result rejected ({})", payload[1]));
                } else {
                    self.in_flight = false;
                    self.stage = Stage::Complete;
                }
                true
            }
            _ => false,
        }
    }
    pub(crate) fn buffered_responses(&mut self, buffered: Vec<(u8, Vec<u8>)>) {
        // These replies were all received before the write completed. A C5
        // failure still belongs to the active transfer, even behind the C4 ACK.
        if self.stage == Stage::Check
            && let Some((sid, payload)) = buffered.iter().find(|(sid, payload)| {
                *sid == 0xc5 && payload.get(1).is_some_and(|&status| status != 0)
            })
        {
            self.response(*sid, payload);
            return;
        }
        for (sid, payload) in buffered {
            self.response(sid, &payload);
        }
    }

    pub(super) fn status_json(&self) -> Value {
        let chunks = self.data.len().div_ceil(CHUNK_SIZE);
        let completed = self.offset.div_ceil(CHUNK_SIZE);
        let status = match (self.stage, self.failed_stage) {
            (Stage::Start, _) => "Sending START".into(),
            (Stage::DataHeader, _) => "Sending data header".into(),
            (Stage::Data, _) => format!("Data transfer {completed}/{chunks}"),
            (Stage::Check, _) => "Checking transfer result".into(),
            (Stage::Complete, _) => format!("Transfer complete ({})", self.path),
            (Stage::Failed, Some(Stage::Start)) => "START failed".into(),
            (Stage::Failed, Some(Stage::DataHeader)) => "Data header failed".into(),
            (Stage::Failed, Some(Stage::Check)) => "RESULT_CHECK failed".into(),
            (Stage::Failed, _) => "Data transfer failed".into(),
            (Stage::Cancelled, _) => "Cancelled".into(),
        };
        let progress = if self.stage == Stage::Complete {
            100
        } else {
            completed
                .saturating_mul(90)
                .checked_div(chunks)
                .unwrap_or(0)
        };
        json!({
            "status":status,"lastFileType":self.file_type,"lastFileName":self.path,
            "lastSize":self.data.len(),"lastRsp":self.last_response,"uploadProgress":progress,
            "lastError":self.status_error,
        })
    }

    pub fn timeout(&mut self) {
        if self.in_flight {
            self.retry_or_fail("EFS response timed out");
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_waits_for_every_chunk_and_result() {
        let mut t = EfsUpload::new(1, vec![1; 9000], "user/file").unwrap();
        let start = t.next_write().unwrap();
        assert_eq!((start.service, start.payload.len()), (0xc4, 93));
        assert!(!t.response(0xc4, &[0, 0]));
        t.write_completed(None);
        assert!(t.response(0xc4, &[0, 0]));
        let header = t.next_write().unwrap();
        assert_eq!((header.service, header.payload), (0xc4, vec![1]));
        t.write_completed(None);
        for expected in [4096, 4096, 808] {
            let chunk = t.next_write().unwrap();
            assert_eq!((chunk.service, chunk.payload.len()), (0xc5, expected));
            t.write_completed(None);
            assert!(!t.response(0xc4, &[0, 0]));
            assert!(t.response(0xc5, &[1, 0]));
        }
        assert_eq!(t.progress(), (9000, 9000));
        let end = t.next_write().unwrap();
        assert_eq!(end.payload, [2]);
        t.write_completed(None);
        assert!(t.response(0xc4, &[2, 0]));
        assert_eq!(t.stage(), Stage::Complete);
    }
    #[test]
    fn late_chunk_failure_during_result_and_cancel_abort() {
        let mut t = EfsUpload::new(1, vec![1], "x").unwrap();
        t.next_write();
        t.write_completed(None);
        t.response(0xc4, &[0, 0]);
        t.next_write();
        t.write_completed(None);
        t.next_write();
        t.write_completed(None);
        t.response(0xc5, &[1, 0]);
        t.next_write();
        t.write_completed(None);
        assert!(t.response(0xc5, &[1, 7]));
        assert_eq!(t.stage(), Stage::Failed);
        assert!(!t.response(0xc4, &[2, 0]));
        let mut t = EfsUpload::new(1, vec![], "x").unwrap();
        t.next_write();
        t.cancel();
        t.write_completed(None);
        assert!(t.next_write().is_none());
        assert_eq!(t.stage(), Stage::Cancelled);
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    fn through_header(t: &mut EfsUpload) {
        let start = t.next_write_at(0).unwrap();
        assert_eq!(start.payload[0], 0);
        t.write_completed(None);
        assert!(t.response(0xc4, &[0, 0]));
        assert_eq!(t.next_write_at(1).unwrap().payload, [1]);
        t.write_completed(None);
    }
    #[test]
    fn command_retry_budget_backoff_and_explicit_path() {
        let mut t = EfsUpload::new(1, vec![], "custom/file").unwrap();
        let first = t.next_write_at(0).unwrap();
        assert_eq!(&first.payload[13..24], b"custom/file");
        t.write_completed(Some("transport rejected"));
        assert!(t.next_write_at(1).is_none());
        assert!(t.next_write_at(60).is_none());
        assert_eq!(t.next_write_at(61).unwrap(), first);
        t.write_completed(None);
        assert!(t.response(0xc4, &[0, 7]));
        assert!(t.next_write_at(70).is_none());
        assert_eq!(t.next_write_at(130).unwrap(), first);
        t.write_completed(None);
        assert!(t.response(0xc4, &[0, 0]));
        assert_eq!(t.next_write_at(131).unwrap().payload, [1]);
        t.write_completed(None);
        assert_eq!(t.next_write_at(132).unwrap().payload, [2]);
        t.write_completed(None);
        assert!(t.response(0xc4, &[2, 2]));
        assert!(t.next_write_at(132).is_none());
        assert_eq!(t.next_write_at(192).unwrap().payload, [2]);
        t.write_completed(None);
        assert!(t.response(0xc4, &[2, 0]));
        assert!(!t.response(0xc5, &[1, 2]));
        assert_eq!(t.stage(), Stage::Complete);
    }
    #[test]
    fn exhausted_start_and_check_and_unanswered_data_are_terminal() {
        for start in [true, false] {
            let mut t = EfsUpload::new(1, vec![], "").unwrap();
            if !start {
                through_header(&mut t)
            }
            for _ in 0..3 {
                let packet = t.next_write().unwrap();
                assert_eq!(packet.payload[0], if start { 0 } else { 2 });
                t.write_completed(None);
                t.timeout();
            }
            assert!(t.next_write().is_none());
            assert_eq!(t.stage(), Stage::Failed);
        }
        for silent in [false, true] {
            let mut t = EfsUpload::new(1, vec![8; 9000], "").unwrap();
            through_header(&mut t);
            assert_eq!(t.next_write_at(10).unwrap().payload.len(), 4096);
            t.write_completed(None);
            t.response(0xc5, &[1, 0]);
            assert_eq!(t.progress(), (4096, 9000));
            assert!(t.next_write_at(13).is_none());
            assert!(t.next_write_at(22).is_none());
            assert_eq!(t.next_write_at(23).unwrap().payload.len(), 4096);
            t.write_completed(None);
            if silent {
                t.timeout()
            } else {
                assert!(t.response(0xc5, &[1, 7]));
            }
            assert_eq!(t.stage(), Stage::Failed);
            assert!(t.next_write().is_none());
        }
    }
}
