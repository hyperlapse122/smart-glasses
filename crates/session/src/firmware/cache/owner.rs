use crate::{BondState, DeviceRole};

/// A connected or scanned device advertised to the firmware owner.
#[derive(Debug, Clone, Copy)]
pub struct FirmwareTarget<'a> {
    pub role: Option<DeviceRole>,
    pub device_id: &'a str,
    pub address: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OwnerError {
    #[error("session_disposed")]
    Disposed,
    #[error("g2_ota_busy")]
    G2Busy,
    #[error("r1_dfu_busy")]
    R1Busy,
    #[error("r1_image_unavailable")]
    R1ImageUnavailable,
    #[error("r1_dfu_bond_failed")]
    BondFailed,
    #[error("device_not_found")]
    DeviceNotFound,
    #[error("wrong_device_role")]
    WrongDeviceRole,
}

/// Snapshot supplied by the firmware owner before releasing a session link.
/// The owner keeps its busy state set through release and until transfer ends.
#[derive(Debug, Clone, Copy)]
pub struct FirmwareOwnerState {
    pub disposed: bool,
    pub g2_busy: bool,
    pub r1_busy: bool,
    pub r1_os_bond: BondState,
    pub renode: bool,
}

impl FirmwareOwnerState {
    /// Resolve the requested device against connected and scanned targets. A
    /// blank address defaults to the linked device or a scan match for the role.
    /// The R1 hardware guard applies before any device can be returned.
    pub fn validate_start<'a>(
        &self,
        role: DeviceRole,
        address: Option<&str>,
        linked: &[FirmwareTarget<'a>],
        scanned: &[FirmwareTarget<'a>],
    ) -> Result<FirmwareTarget<'a>, OwnerError> {
        if self.disposed {
            return Err(OwnerError::Disposed);
        }
        match role {
            DeviceRole::R1 if self.r1_busy => return Err(OwnerError::R1Busy),
            DeviceRole::R1 if !self.renode => return Err(OwnerError::R1ImageUnavailable),
            DeviceRole::R1 if self.r1_os_bond == BondState::Failed => {
                return Err(OwnerError::BondFailed);
            }
            DeviceRole::G2Left | DeviceRole::G2Right if self.g2_busy => {
                return Err(OwnerError::G2Busy);
            }
            _ => {}
        }

        let known = linked.iter().chain(scanned);
        let Some(wanted) = address.map(str::trim).filter(|address| !address.is_empty()) else {
            return known
                .copied()
                .find(|device| device.role == Some(role))
                .ok_or(OwnerError::DeviceNotFound);
        };
        let mut found_other_role = false;
        for device in known {
            if device
                .address
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(wanted))
            {
                if device.role == Some(role) {
                    return Ok(*device);
                }
                found_other_role = true;
            }
        }
        Err(if found_other_role {
            OwnerError::WrongDeviceRole
        } else {
            OwnerError::DeviceNotFound
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum G2VersionVerification<'a> {
    Unavailable,
    Mismatch(&'a str),
    Confirmed(&'a str),
}

/// The right lens reports both installed firmware versions in G2Setting.
#[derive(Debug, Clone, Copy)]
pub struct G2VersionReadback<'a> {
    pub right: &'a crate::DiscoveredDevice,
    pub generation: u64,
    pub left_version: Option<&'a str>,
    pub right_version: Option<&'a str>,
}

impl<'a> G2VersionReadback<'a> {
    /// Verify a sample after the device has accepted OTA. An owner can buffer a
    /// sample during the reboot wait and call this when the OTA transfer settles.
    /// A stale generation or a sample from an unrelated lens is ignored.
    pub fn verify(
        self,
        target: &crate::DiscoveredDevice,
        expected_version: &str,
        links: &[crate::LinkSnapshot],
    ) -> Option<G2VersionVerification<'a>> {
        use crate::LinkPhase;
        use even_protocol::device::{Side, counterpart_name, pair_key};

        let right_ready = self.right.role == DeviceRole::G2Right
            && links.iter().any(|link| {
                link.role == DeviceRole::G2Right
                    && link.phase == LinkPhase::Ready
                    && link.device_id == self.right.device_id
                    && link.generation == self.generation
            });
        if !right_ready {
            return None;
        }
        let version = match target.role {
            DeviceRole::G2Right if target.device_id == self.right.device_id => self.right_version,
            DeviceRole::G2Left => {
                let left = target.name.trim().to_uppercase();
                let right = self.right.name.trim().to_uppercase();
                let paired = !left.is_empty()
                    && !right.is_empty()
                    && (pair_key(&left) == pair_key(&right)
                        || counterpart_name(&left, Some(Side::Left)).as_deref() == Some(&right));
                let left_ready = links.iter().any(|link| {
                    link.role == DeviceRole::G2Left
                        && link.phase == LinkPhase::Ready
                        && link.device_id == target.device_id
                });
                if !paired || !left_ready {
                    return None;
                }
                self.left_version
            }
            _ => return None,
        };
        match version.map(str::trim).filter(|text| !text.is_empty()) {
            Some(version) if version == expected_version => {
                Some(G2VersionVerification::Confirmed(version))
            }
            Some(version) => Some(G2VersionVerification::Mismatch(version)),
            None => Some(G2VersionVerification::Unavailable),
        }
    }
}
