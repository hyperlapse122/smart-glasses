//! Correlate a fresh right-lens settings report with the targeted OTA image.
use super::cache::{G2VersionReadback, G2VersionVerification};
use crate::{DiscoveredDevice, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum G2InstallationStatus {
    Accepted,
    Unavailable,
    Mismatch,
    Confirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct G2Installation {
    pub status: G2InstallationStatus,
    pub expected_version: String,
    pub observed_version: Option<String>,
}

#[derive(Debug)]
pub(crate) struct InstallTracker {
    target: DiscoveredDevice,
    initial_right_generation: u64,
    accepted: bool,
    buffered: Option<SettingsReport>,
    pub(crate) result: G2Installation,
}

#[derive(Debug)]
struct SettingsReport {
    generation: u64,
    left: Option<String>,
    right: Option<String>,
}

impl InstallTracker {
    // Only a connection established after final acceptance can verify a reboot.
    pub(crate) fn accepted_at(&mut self, generation: u64) {
        if !self.accepted {
            self.initial_right_generation = generation;
            self.accepted = true;
        }
    }

    pub(crate) fn new(
        target: DiscoveredDevice,
        version: String,
        initial_right_generation: u64,
    ) -> Self {
        Self {
            target,
            initial_right_generation,
            accepted: false,
            buffered: None,
            result: G2Installation {
                status: G2InstallationStatus::Accepted,
                expected_version: version,
                observed_version: None,
            },
        }
    }
}

impl State {
    pub(crate) fn finish_installation(&mut self) {
        // A settings report from the original right-lens connection cannot
        // verify a reboot. Release that connection only when it still belongs
        // to this pair. A new connection made during reboot must survive.
        if let Some(tracker) = self.installation.as_ref()
            && self.links[0].snapshot.generation == tracker.initial_right_generation
            && let Some(right) = self.links[0].verified_device.as_ref()
        {
            let previous = G2VersionReadback {
                right,
                generation: tracker.initial_right_generation,
                left_version: None,
                right_version: None,
            };
            let links = [
                self.links[0].snapshot.clone(),
                self.links[1].snapshot.clone(),
            ];
            if previous
                .verify(&tracker.target, &tracker.result.expected_version, &links)
                .is_some()
            {
                self.release_role(crate::DeviceRole::G2Right);
            }
        }
        if let Some(report) = self
            .installation
            .as_mut()
            .and_then(|tracker| tracker.buffered.take())
            && self.links[0].snapshot.generation == report.generation
        {
            self.record_installation(report.left.as_deref(), report.right.as_deref());
        }
    }

    pub(crate) fn record_installation(
        &mut self,
        left_version: Option<&str>,
        right_version: Option<&str>,
    ) {
        use G2InstallationStatus::*;
        let Some(tracker) = &mut self.installation else {
            return;
        };
        let right = &self.links[0];
        let generation = right.snapshot.generation;
        if generation == tracker.initial_right_generation || tracker.result.status == Confirmed {
            return;
        }
        if let Some(ota) = &self.ota {
            if ota.transfer.stage() == super::Stage::Restarting {
                tracker.buffered = Some(SettingsReport {
                    generation,
                    left: left_version.map(str::to_owned),
                    right: right_version.map(str::to_owned),
                });
            }
            return;
        }
        let Some(device) = right.verified_device.as_ref() else {
            return;
        };
        let report = G2VersionReadback {
            right: device,
            generation,
            left_version,
            right_version,
        };
        let links = [right.snapshot.clone(), self.links[1].snapshot.clone()];
        let Some(verification) =
            report.verify(&tracker.target, &tracker.result.expected_version, &links)
        else {
            return;
        };
        let (status, version) = match verification {
            G2VersionVerification::Unavailable => (Unavailable, None),
            G2VersionVerification::Mismatch(v) => (Mismatch, Some(v.to_owned())),
            G2VersionVerification::Confirmed(v) => (Confirmed, Some(v.to_owned())),
        };
        tracker.result.status = status;
        tracker.result.observed_version = version;
    }
}
