//! A firmware-profile connection is isolated from normal session ownership.
//! BEGIN always gets a new transport generation. Only a pre-END interruption
//! can rewind an installation, and it rewinds every component together.
use super::{G2OtaTransfer, InstallTracker, Stage, report::RELEASE_FAILED};
use crate::{
    BondState, DeviceRole, DiscoveredDevice, EffectKind, G2_NOTIFY, OtaSession, Result, SdkError,
    State, classify_device,
};

fn role_name(role: DeviceRole) -> &'static str {
    match role {
        DeviceRole::G2Left => "the G2 left lens",
        DeviceRole::G2Right => "the G2 right lens",
        DeviceRole::R1 => "the R1 ring",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setup {
    Releasing([Option<u64>; 2]),
    Connecting,
    Data,
    Control,
    Settling(u64),
    Active,
}

pub(crate) struct DedicatedLink {
    pub(crate) setup: Setup,
    attempt: u8,
    restarted: bool,
}

impl State {
    pub(crate) fn owns_install(&self, role: DeviceRole) -> bool {
        self.ota
            .as_ref()
            .is_some_and(|o| o.role == role && o.dedicated.is_some())
    }

    /// The scanned or connected device that a typed address or ID names. A
    /// blank address selects the known device of the role.
    fn firmware_target(&self, role: DeviceRole, address: &str) -> Result<DiscoveredDevice> {
        let requested = address.trim();
        let mut other_role = None;
        self.links
            .iter()
            .filter(|link| link.transport_open)
            .filter_map(|link| link.verified_device.as_ref())
            .chain(&self.devices)
            .find(|d| {
                let address = self
                    .ring_state
                    .addresses
                    .get(&(d.role, d.device_id.clone()));
                let named = d.device_id.eq_ignore_ascii_case(requested)
                    || address.is_some_and(|mac| mac.eq_ignore_ascii_case(requested));
                if !requested.is_empty() && !named {
                    return false;
                }
                if d.role != role {
                    if named {
                        other_role.get_or_insert(d.role);
                    }
                    return false;
                }
                classify_device(d.name.clone()) == Some(role)
            })
            .cloned()
            .ok_or_else(|| SdkError::InvalidInput {
                detail: if let Some(found) = other_role {
                    format!(
                        "wrong_device_role: {} is {}, not {}",
                        requested.to_ascii_uppercase(),
                        role_name(found),
                        role_name(role)
                    )
                } else if requested.is_empty() {
                    format!(
                        "device_not_found: No device available for {}",
                        role_name(role)
                    )
                } else {
                    format!(
                        "device_not_found: {} is not a scanned or connected device. Scan first.",
                        requested.to_ascii_uppercase()
                    )
                },
            })
    }

    /// The ring an R1 update may take over. A refusal leaves the normal link alone.
    pub(crate) fn r1_update_target(&self, address: &str) -> Result<String> {
        if self.environment.backend != Some(crate::session_report::TransportBackend::Renode) {
            return Err(SdkError::InvalidState {
                detail: "r1_image_unavailable: R1 firmware updates run only on the emulator until \
                         transfer and signer checks on a physical ring are established"
                    .into(),
            });
        }
        let ring = &self.links[2].snapshot;
        if ring.bond_state == BondState::Failed {
            return Err(SdkError::InvalidState {
                detail: format!(
                    "r1_dfu_bond_failed: R1 firmware updates need a confirmed system bond: {}",
                    ring.bond_detail.as_deref().unwrap_or("Pairing failed")
                ),
            });
        }
        Ok(self.firmware_target(DeviceRole::R1, address)?.device_id)
    }

    pub(crate) fn start_install(
        &mut self,
        role: DeviceRole,
        device_id: &str,
        transfer: G2OtaTransfer,
    ) -> Result<()> {
        self.check_g2_update_idle()?;
        if role == DeviceRole::R1 {
            return Err(SdkError::InvalidInput {
                detail: "select a G2 lens".into(),
            });
        }
        let target = self.firmware_target(role, device_id)?;
        let generation = self.links[0].snapshot.generation;
        let side = if role == DeviceRole::G2Left {
            "LEFT"
        } else {
            "RIGHT"
        };
        self.log_session_summary(
            "G2_OTA_RELEASE_SESSION",
            role,
            0,
            0,
            format!("G2 {side} update prep — disconnecting existing G2"),
        );
        // Both lenses share a firmware owner. Wait for every outstanding
        // release, even when the selected lens was only seen during a scan.
        let release = [DeviceRole::G2Right, DeviceRole::G2Left].map(|side| {
            let previous_effect = self.next_effect_id;
            self.release_role(side);
            if self.next_effect_id != previous_effect {
                self.log_firmware_release(side);
            }
            self.effects
                .last_mut()
                .filter(|e| {
                    e.kind == EffectKind::Disconnect
                        && e.role == Some(side)
                        && e.effect_id != previous_effect
                })
                .map(|e| {
                    e.firmware_profile = true;
                    e.effect_id
                })
        });
        let ready = release.iter().all(Option::is_none);
        let link = &mut self.links[Self::index(role)];
        link.snapshot.device_id.clone_from(&target.device_id);
        link.verified_device = Some(target.clone());
        self.installation = Some(InstallTracker::new(
            target,
            transfer.version.clone(),
            generation,
        ));
        self.ota_result = None;
        let mut ota = OtaSession::new(role, transfer);
        ota.dedicated = Some(DedicatedLink {
            setup: if ready {
                Setup::Connecting
            } else {
                Setup::Releasing(release)
            },
            attempt: 1,
            restarted: false,
        });
        self.ota = Some(ota);
        if ready {
            self.connect_install(role);
        }
        Ok(())
    }

    pub(crate) fn finish_install_release(&mut self, id: u64, error: Option<String>) {
        let Some(ota) = self.ota.as_mut() else { return };
        let Some(link) = ota.dedicated.as_mut() else {
            return;
        };
        let Setup::Releasing(pending) = &mut link.setup else {
            return;
        };
        let Some(ticket) = pending.iter_mut().find(|ticket| **ticket == Some(id)) else {
            return;
        };
        *ticket = None;
        if let Some(detail) = error {
            let detail =
                format!("{RELEASE_FAILED}Could not release the session g2_r+g2_l link: {detail}");
            self.end_ota(Some(&detail));
            return;
        }
        if pending.iter().any(Option::is_some) {
            return;
        }
        link.setup = Setup::Connecting;
        let role = ota.role;
        self.connect_install(role);
    }

    fn connect_install(&mut self, role: DeviceRole) {
        let link = &mut self.links[Self::index(role)];
        link.recovery = None;
        link.prepare_connection();
        self.push_effect(EffectKind::Connect, Some(role), "", vec![]);
    }

    pub(crate) fn retry_install(&mut self, reason: &str) {
        let Some(ota) = self.ota.as_mut() else { return };
        let Some(link) = ota.dedicated.as_mut() else {
            return;
        };
        let role = ota.role;
        match ota.transfer.stage {
            Stage::Begin if link.attempt < 3 => link.attempt += 1,
            Stage::Block | Stage::FileCheck | Stage::RetryDelay if !link.restarted => {
                link.attempt = 1;
                link.restarted = true;
            }
            Stage::Restarting => return,
            _ => {
                self.end_ota(Some(reason));
                return;
            }
        }
        link.setup = Setup::Connecting;
        ota.transfer.rewind();
        ota.subscribed = false;
        ota.last_heartbeat = None;
        ota.writes.clear();
        ota.write_deadline = None;
        ota.buffered.clear();
        self.discard_ota_heartbeats();
        self.discard_role_work(role);
        self.push_effect(EffectKind::Disconnect, Some(role), "", vec![]);
        self.connect_install(role);
    }

    pub(crate) fn install_subscribed(&mut self, role: DeviceRole, error: Option<String>) {
        let now = self.clock();
        let Some(ota) = self.ota.as_mut() else { return };
        let Some(link) = ota.dedicated.as_mut() else {
            return;
        };
        if !matches!(link.setup, Setup::Data | Setup::Control) {
            return;
        }
        if let Some(detail) = error {
            self.retry_install(&detail);
            return;
        }
        if link.setup == Setup::Data {
            link.setup = Setup::Control;
            self.push_effect(EffectKind::Subscribe, Some(role), G2_NOTIFY, vec![]);
        } else {
            link.setup = Setup::Settling(now.saturating_add(2_500));
        }
    }

    pub(crate) fn advance_install(&mut self, now: u64) {
        let Some(ota) = self.ota.as_mut() else { return };
        let Some(link) = ota.dedicated.as_mut() else {
            return;
        };
        if let Setup::Settling(due) = link.setup
            && now >= due
        {
            link.setup = Setup::Active;
            ota.subscribed = true;
            ota.last_heartbeat = Some(now.min(i64::MAX as u64) as i64);
        }
        if ota.transfer.stage == Stage::Begin
            && ota.transfer.begin_attempt != 0
            && ota.transfer.expected.is_none()
        {
            self.retry_install("BEGIN rejected or timed out");
        }
    }
}

impl G2OtaTransfer {
    fn rewind(&mut self) {
        self.stage = Stage::Begin;
        self.component = 0;
        self.offset = 0;
        self.seq = 0;
        self.expected = None;
        self.due = None;
        self.begin_attempt = 0;
        self.component_attempt = 1;
        self.block_attempt = 0;
        self.error = None;
    }
}
