//! What a firmware update leaves in the session: its error and its log entries.
use super::{OtaProgress, Stage};
use crate::{CompanionSession, DeviceRole, LinkPhase, Result, SdkError, State};

/// A result of the ring update, which the platform drives with `R1DfuEntry`
/// and `R1FirmwareTransfer`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum R1FirmwareResult {
    /// The update did not start. `r1_firmware_target` records its own refusals.
    Rejected {
        code: String,
        message: String,
    },
    Failed {
        code: String,
        message: String,
    },
    Cancelled,
    Complete {
        version: String,
    },
}

fn role_id(role: DeviceRole) -> &'static str {
    match role {
        DeviceRole::G2Right => "g2_r",
        DeviceRole::G2Left => "g2_l",
        DeviceRole::R1 => "r1",
    }
}

/// `detail` when it already starts with a code, else `fallback: detail`.
fn coded(detail: &str, fallback: &str) -> String {
    let has_code = detail.split_once(": ").is_some_and(|(code, _)| {
        !code.is_empty()
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    });
    if has_code {
        detail.into()
    } else {
        format!("{fallback}: {detail}")
    }
}

impl State {
    fn report_firmware_failure(&mut self, role: DeviceRole, label: &str, detail: String) {
        let (_, detail) =
            self.transport_failure(&detail, crate::TransportErrorCode::TransportFailed);
        self.log_session_summary(label, role, 0, 0, detail.clone());
        self.links[Self::index(role)].snapshot.error = Some(detail.clone());
        self.error = Some(detail);
    }

    /// The session disconnects `role` so that an update can open its own link.
    pub(super) fn log_firmware_release(&mut self, role: DeviceRole) {
        self.log_session_summary(
            "DISCONNECTED",
            role,
            0,
            0,
            format!("Released for firmware update ({})", role_id(role)),
        );
    }

    /// A G2 update that did not start. A running one keeps its own state.
    pub(crate) fn refuse_g2_update(&mut self, role: DeviceRole, error: SdkError) -> SdkError {
        self.end_g2_start(role, "G2_OTA_REJECTED", error)
    }

    /// The bundle of a G2 update is not the pinned one.
    pub(crate) fn fail_g2_bundle(&mut self, role: DeviceRole, detail: String) -> SdkError {
        self.end_g2_start(role, "G2_OTA_FAILED", SdkError::InvalidInput { detail })
    }

    fn end_g2_start(&mut self, role: DeviceRole, label: &str, error: SdkError) -> SdkError {
        let detail = match &error {
            SdkError::Closed => "session_disposed: Session was disposed".into(),
            other => coded(&other.to_string(), "g2_ota_rejected"),
        };
        if self.ota.is_none() && !self.closed {
            self.ota_result = Some(OtaProgress::refused(detail.clone()));
            self.installation = None;
        }
        self.report_firmware_failure(role, label, detail);
        error
    }

    pub(crate) fn check_g2_update_idle(&self) -> Result<()> {
        self.ensure_open()?;
        let detail = if self.ota.is_some() {
            "g2_ota_busy: A G2 OTA transfer is already running"
        } else if self.efs.is_some() || self.hub.active {
            "another transfer is active"
        } else {
            return Ok(());
        };
        Err(SdkError::InvalidState {
            detail: detail.into(),
        })
    }

    pub(crate) fn report_g2_end(&mut self, role: DeviceRole, end: &OtaProgress, version: &str) {
        let log = |state: &mut Self, label, summary| {
            state.log_session_summary(label, role, 0, 0, summary);
        };
        match end.stage {
            Stage::Failed => {
                let detail = end.error.as_deref().unwrap_or("G2 OTA failed");
                let label = if detail.starts_with(RELEASE_FAILED) {
                    "G2_OTA_REJECTED"
                } else {
                    "G2_OTA_FAILED"
                };
                self.report_firmware_failure(role, label, coded(detail, "g2_ota_failed"));
            }
            Stage::Cancelled => log(self, "G2_OTA_CANCELLED", "G2 OTA cancelled by user".into()),
            Stage::Complete => log(
                self,
                "G2_OTA_COMPLETE",
                format!("{version} {} components transferred", end.progress.1),
            ),
            _ => {}
        }
    }
}

pub(super) const RELEASE_FAILED: &str = "session_release_failed: ";

impl OtaProgress {
    fn refused(error: String) -> Self {
        Self {
            stage: Stage::Failed,
            progress: (0, 0, 0),
            error: Some(error),
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Disconnect the ring so that a firmware update can open its own link.
    pub fn release_ring_for_firmware(&self) -> Result<()> {
        let role = DeviceRole::R1;
        {
            let mut s = self.inner.lock().unwrap();
            s.ensure_open()?;
            s.log_session_summary(
                "R1_DFU_RELEASE_SESSION",
                role,
                0,
                0,
                "R1 DFU prep — disconnecting existing R1".into(),
            );
            if s.links[State::index(role)].snapshot.phase == LinkPhase::Idle {
                return Ok(());
            }
        }
        self.disconnect(role)?;
        self.inner.lock().unwrap().log_firmware_release(role);
        Ok(())
    }

    /// Record how a ring update ended, or why it did not start. A failure also
    /// becomes the error of the ring link. Works on a closed session.
    pub fn report_r1_firmware_result(&self, result: R1FirmwareResult) {
        let role = DeviceRole::R1;
        let mut s = self.inner.lock().unwrap();
        let (label, summary) = match result {
            R1FirmwareResult::Rejected { code, message } => {
                return s.report_r1_firmware_failure("R1_DFU_REJECTED", &code, &message);
            }
            R1FirmwareResult::Failed { code, message } => {
                return s.report_r1_firmware_failure("R1_DFU_FAILED", &code, &message);
            }
            R1FirmwareResult::Cancelled => ("R1_DFU_CANCELLED", "R1 DFU cancelled by user".into()),
            R1FirmwareResult::Complete { version } => (
                "R1_DFU_COMPLETE",
                format!("R1 {version} transferred; ring restarts"),
            ),
        };
        s.log_session_summary(label, role, 0, 0, summary);
    }
}

impl State {
    fn report_r1_firmware_failure(&mut self, label: &str, code: &str, message: &str) {
        self.report_firmware_failure(DeviceRole::R1, label, format!("{code}: {message}"));
    }

    pub(crate) fn refuse_r1_update(&mut self, error: &SdkError) {
        let detail = match error {
            SdkError::Closed => "session_disposed: Session was disposed".into(),
            other => coded(&other.to_string(), "r1_dfu_failed"),
        };
        self.report_firmware_failure(DeviceRole::R1, "R1_DFU_REJECTED", detail);
    }
}
