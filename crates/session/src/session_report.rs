//! A report of already observed session state. Reading it contacts no device.
//!
//! The report leaves out device identifiers, error text, packets and feature
//! payloads, so an application can show or copy it as is.
use crate::{CompanionSession, DeviceRole, LinkPhase, Result, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum TransportBackend {
    Hardware,
    Renode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BluetoothStatus {
    #[default]
    Unchecked,
    Checking,
    Ready,
    Blocked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum OperationStatus {
    #[default]
    Idle,
    Pending,
    Ok,
    Failed,
}
/// What only the platform adapter knows about its transport.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TransportEnvironment {
    pub backend: Option<TransportBackend>,
    pub executes_firmware: Option<bool>,
    pub bluetooth: BluetoothStatus,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DiscoveredGattService {
    pub uuid: String,
    pub characteristics: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LinkReport {
    pub role: DeviceRole,
    pub phase: LinkPhase,
    pub connected: bool,
    pub ready: bool,
    /// Absent while no transport link is open.
    pub generation: Option<u64>,
    /// Absent while no transport link is open.
    pub mtu: Option<u16>,
    /// Notifications dropped because they belonged to a replaced link.
    pub ignored_notifications: u64,
    /// Absent until the adapter reports discovery for the open link.
    pub discovered_gatt: Option<Vec<DiscoveredGattService>>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionOperations {
    pub g2_auth: OperationStatus,
    pub g2_pipe_role: OperationStatus,
    pub g2_time_sync: OperationStatus,
    pub r1_pair: OperationStatus,
    pub r1_time_sync: OperationStatus,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionReport {
    pub environment: TransportEnvironment,
    pub closed: bool,
    pub links: Vec<LinkReport>,
    pub g2_firmware_left: Option<String>,
    pub g2_firmware_right: Option<String>,
    pub operations: SessionOperations,
}

impl SessionOperations {
    fn g2(&mut self, command: u64) -> Option<&mut OperationStatus> {
        match command {
            4 => Some(&mut self.g2_auth),
            5 => Some(&mut self.g2_pipe_role),
            128 => Some(&mut self.g2_time_sync),
            _ => None,
        }
    }
    fn r1(&mut self, sub: u8) -> Option<&mut OperationStatus> {
        match sub {
            8 => Some(&mut self.r1_pair),
            5 => Some(&mut self.r1_time_sync),
            _ => None,
        }
    }
    pub(crate) fn set_g2(&mut self, command: u64, status: OperationStatus) {
        if let Some(operation) = self.g2(command) {
            *operation = status;
        }
    }
    pub(crate) fn set_r1(&mut self, sub: u8, status: OperationStatus) {
        if let Some(operation) = self.r1(sub) {
            *operation = status;
        }
    }
    fn role(&mut self, role: DeviceRole) -> Vec<&mut OperationStatus> {
        match role {
            DeviceRole::G2Right => vec![
                &mut self.g2_auth,
                &mut self.g2_pipe_role,
                &mut self.g2_time_sync,
            ],
            DeviceRole::G2Left => vec![],
            DeviceRole::R1 => vec![&mut self.r1_pair, &mut self.r1_time_sync],
        }
    }
    pub(crate) fn fail_pending(&mut self, role: DeviceRole) {
        for operation in self.role(role) {
            if *operation == OperationStatus::Pending {
                *operation = OperationStatus::Failed;
            }
        }
    }
    pub(crate) fn reset(&mut self, role: DeviceRole) {
        for operation in self.role(role) {
            *operation = OperationStatus::Idle;
        }
    }
}

pub(crate) fn is_uuid(value: &str) -> bool {
    let groups: Vec<_> = value.split('-').collect();
    let lengths: Vec<_> = groups.iter().map(|group| group.len()).collect();
    matches!(lengths.as_slice(), [4] | [8] | [8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Firmware text comes from the device. Anything but a version is left out.
fn version(value: Option<String>) -> Option<String> {
    value.filter(|value| {
        let parts: Vec<_> = value
            .strip_prefix('v')
            .unwrap_or(value)
            .split('.')
            .collect();
        (2..=4).contains(&parts.len())
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

impl State {
    fn link_report(&self, role: DeviceRole) -> LinkReport {
        let link = &self.links[Self::index(role)];
        let connected = link.transport_open;
        LinkReport {
            role,
            phase: link.snapshot.phase,
            connected,
            ready: link.snapshot.phase == LinkPhase::Ready,
            generation: connected.then_some(link.snapshot.generation),
            mtu: connected.then_some(link.snapshot.mtu),
            ignored_notifications: link.ignored_notifications,
            discovered_gatt: link
                .discovered_gatt
                .as_ref()
                .filter(|(generation, _)| connected && *generation == link.snapshot.generation)
                .map(|(_, services)| services.clone()),
        }
    }

    pub(crate) fn ignore_late_notification(
        &mut self,
        role: DeviceRole,
        generation: u64,
        byte_count: u64,
    ) {
        let link = &mut self.links[Self::index(role)];
        link.ignored_notifications = link.ignored_notifications.saturating_add(1);
        let active = if link.transport_open {
            link.snapshot.generation.to_string()
        } else {
            "none".into()
        };
        self.log_session_event(
            "LATE_NOTIFICATION_IGNORED",
            role,
            generation,
            byte_count,
            format!(
                "Ignored notification from generation {generation} (active generation {active})"
            ),
        );
    }

    pub(crate) fn ignore_late_result(&mut self, role: DeviceRole, generation: u64) {
        self.log_session_event(
            "LATE_RESULT_IGNORED",
            role,
            generation,
            0,
            format!("Ignored late setup result for generation {generation}"),
        );
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Record what the adapter knows about its transport for `session_report`.
    pub fn report_environment(&self, environment: TransportEnvironment) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        s.environment = environment;
        Ok(())
    }
    /// Record the services found on one link. Values that are not UUIDs are
    /// dropped, and a report for a replaced link is ignored.
    pub fn report_discovered_gatt(
        &self,
        role: DeviceRole,
        generation: u64,
        services: Vec<DiscoveredGattService>,
    ) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        if !s.current(role, generation) {
            s.ignore_late_result(role, generation);
            return Ok(());
        }
        let services = services
            .into_iter()
            .filter(|service| is_uuid(&service.uuid))
            .map(|mut service| {
                service.characteristics.retain(|uuid| is_uuid(uuid));
                service
            })
            .collect();
        s.links[State::index(role)].discovered_gatt = Some((generation, services));
        Ok(())
    }
    pub fn session_report(&self) -> SessionReport {
        let settings = self.device_settings();
        let s = self.inner.lock().unwrap();
        SessionReport {
            environment: s.environment.clone(),
            closed: s.closed,
            links: [DeviceRole::G2Right, DeviceRole::G2Left, DeviceRole::R1]
                .map(|role| s.link_report(role))
                .to_vec(),
            g2_firmware_left: version(settings.firmware_left),
            g2_firmware_right: version(settings.firmware_right),
            operations: s.operations.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_versions_and_uuids_enter_the_report() {
        for value in ["2.5.1.12", "v2.0", "2.5.0"] {
            assert_eq!(version(Some(value.into())).as_deref(), Some(value));
        }
        for value in ["private-version", "2", "2.5.1.1.1", "2..1", "", "vv2.1"] {
            assert_eq!(version(Some(value.into())), None);
        }
        for value in ["180f", "0000180F", "bae80012-4f05-4503-8e65-3af1f7329d1f"] {
            assert!(is_uuid(value));
        }
        for value in ["", "180", "private-service", "zzzz", "180f-180f"] {
            assert!(!is_uuid(value));
        }
    }
}
