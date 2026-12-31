use super::target::{valid_bridge_url, valid_host_name};
use std::{collections::HashMap, net::Ipv6Addr, sync::Mutex};

pub const EMULATOR_SERVICE_TYPE: &str = "_even-emu._tcp";

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DiscoveredEmulator {
    pub id: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct EmulatorDiscoverySnapshot {
    pub emulators: Vec<DiscoveredEmulator>,
    pub error: Option<String>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ResolvedEmulatorService {
    pub id: String,
    pub host: String,
    pub port: i32,
    pub txt: HashMap<String, String>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum EmulatorDiscoveryEvent {
    Found { service: ResolvedEmulatorService },
    Lost { id: String },
    Ready,
    Error { message: String },
}

#[derive(Default)]
enum BrowsePhase {
    #[default]
    Idle,
    Browsing,
    Stopped,
}

#[derive(Default)]
struct BrowseState {
    phase: BrowsePhase,
    snapshot: EmulatorDiscoverySnapshot,
}

/// Create one run per native DNS-SD browse. Call start before attaching platform
/// listeners, and stop before detaching them so late callbacks are ignored.
#[derive(Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct EmulatorDiscoveryRun {
    state: Mutex<BrowseState>,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl EmulatorDiscoveryRun {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the DNS-SD service type when the platform should begin browsing.
    pub fn start(&self, available: bool) -> Option<String> {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.phase, BrowsePhase::Idle) {
            return None;
        }
        if available {
            state.phase = BrowsePhase::Browsing;
            Some(EMULATOR_SERVICE_TYPE.into())
        } else {
            state.phase = BrowsePhase::Stopped;
            state.snapshot.error = Some("Discovery is not available in this build".into());
            None
        }
    }

    /// Returns true once if the platform should stop an active browse.
    pub fn stop(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        matches!(
            std::mem::replace(&mut state.phase, BrowsePhase::Stopped),
            BrowsePhase::Browsing
        )
    }

    pub fn snapshot(&self) -> EmulatorDiscoverySnapshot {
        self.state.lock().unwrap().snapshot.clone()
    }

    pub fn report(&self, event: EmulatorDiscoveryEvent) {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.phase, BrowsePhase::Browsing) {
            return;
        }
        let snapshot = &mut state.snapshot;
        match event {
            EmulatorDiscoveryEvent::Found { service } => {
                if service.id.is_empty() || !(1..=65535).contains(&service.port) {
                    return;
                }
                let index = snapshot
                    .emulators
                    .iter()
                    .position(|entry| entry.id == service.id);
                match (index, discovered_url(&service)) {
                    (Some(index), Some(url)) => snapshot.emulators[index].url = url,
                    (Some(index), None) => {
                        snapshot.emulators.remove(index);
                    }
                    (None, Some(url)) => snapshot.emulators.push(DiscoveredEmulator {
                        id: service.id,
                        url,
                    }),
                    (None, None) => {}
                }
                snapshot.error = None;
            }
            EmulatorDiscoveryEvent::Lost { id } => {
                snapshot.emulators.retain(|entry| entry.id != id)
            }
            EmulatorDiscoveryEvent::Ready => snapshot.error = None,
            EmulatorDiscoveryEvent::Error { message } => snapshot.error = Some(message),
        }
    }
}

fn discovered_url(service: &ResolvedEmulatorService) -> Option<String> {
    for (key, expected) in [("v", "1"), ("backend", "renode"), ("fw", "1")] {
        if service.txt.get(key).map(String::as_str) != Some(expected) {
            return None;
        }
    }
    let host = service.host.strip_suffix('.').unwrap_or(&service.host);
    let host = match host.split_once('%') {
        Some((ip, zone)) if ip.parse::<Ipv6Addr>().is_ok() && valid_host_name(zone) => {
            format!("[{ip}%25{zone}]")
        }
        Some(_) => return None,
        None if host.parse::<Ipv6Addr>().is_ok() => format!("[{host}]"),
        None => host.into(),
    };
    let path = service.txt.get("path").map_or("/", String::as_str);
    if !path.starts_with('/') {
        return None;
    }
    let url = format!("ws://{host}:{}{path}", service.port);
    valid_bridge_url(&url).then_some(url)
}
