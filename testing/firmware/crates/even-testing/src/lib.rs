//! Host-only bindings to a live Renode session. The mobile test controller and
//! the public GATT bridge observe the same devices through separate listeners.
use base64::{Engine, engine::general_purpose::STANDARD};
use even_emulator_bridge::{Bridge, BridgeConfig};
use even_emulator_core::{config::EmulatorConfig, errors::EmulatorError, session::EmulatorSession};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
mod actions;
mod bridge_options;
mod control;
pub mod evidence;
mod guards;
pub use bridge_options::{BridgeClock, BridgeOptions};
uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TestError {
    #[error("invalid request: {reason}")]
    Invalid { reason: String },
    #[error("{kind}: {reason}")]
    Execution { kind: String, reason: String },
    #[error("the emulator is closed")]
    Closed,
}

impl From<EmulatorError> for TestError {
    fn from(err: EmulatorError) -> Self {
        Self::Execution {
            kind: err.kind().to_owned(),
            reason: err.to_string(),
        }
    }
}
fn invalid(reason: impl ToString) -> TestError {
    TestError::Invalid {
        reason: reason.to_string(),
    }
}
fn object(text: &str) -> Result<Value, TestError> {
    let value: Value = serde_json::from_str(text).map_err(invalid)?;
    if !value.is_object() {
        return Err(invalid("expected a JSON object"));
    }
    Ok(value)
}

struct RunningBridge {
    _controller: control::Controller,
    bridge: Arc<Bridge>,
    info: Value,
}

fn packaged_boards() -> std::io::Result<tempfile::TempDir> {
    let assets: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/boards.rs"));
    let dir = tempfile::tempdir()?;
    for (name, data) in assets {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, data)?;
    }
    Ok(dir)
}

struct State {
    _boards: Option<tempfile::TempDir>,
    session: Arc<EmulatorSession>,
    network: Option<RunningBridge>,
}

impl Drop for State {
    fn drop(&mut self) {
        drop(self.network.take());
        self.session.stop();
    }
}

#[derive(uniffi::Object)]
pub struct Emulator(Mutex<Option<State>>);

#[uniffi::export]
impl Emulator {
    #[uniffi::constructor]
    pub fn new(config_json: String) -> Result<Self, TestError> {
        let mut cfg = EmulatorConfig::from_json(&object(&config_json)?);
        let boards = if cfg.renode_assets.is_none() {
            let dir = packaged_boards().map_err(invalid)?;
            cfg.renode_assets = Some(dir.path().to_owned());
            Some(dir)
        } else {
            None
        };
        let session = Arc::new(EmulatorSession::new(cfg)?);
        session.start()?;
        Ok(Self(Mutex::new(Some(State {
            session,
            network: None,
            _boards: boards,
        }))))
    }

    pub fn command(&self, method: String, params_json: String) -> Result<String, TestError> {
        let params = object(&params_json)?;
        let guard = self.0.lock().map_err(|_| TestError::Closed)?;
        let state = guard.as_ref().ok_or(TestError::Closed)?;
        let bridge = state
            .network
            .as_ref()
            .map(|network| network.bridge.as_ref());
        Ok(dispatch(&state.session, bridge, &method, &params)?.to_string())
    }

    pub fn start_bridge(&self) -> Result<String, TestError> {
        self.start_bridge_with(BridgeConfig {
            port: Some(0),
            ..Default::default()
        })
    }

    /// Starts a bridge with explicit settings. A running bridge keeps its existing settings.
    pub fn start_bridge_with_options(&self, options: BridgeOptions) -> Result<String, TestError> {
        self.start_bridge_with(options.try_into()?)
    }

    /// Delivers notifications and runs queued writes. Call after advancing a host clock.
    pub fn bridge_service(&self) -> Result<(), TestError> {
        self.with_running_bridge(|_, bridge| {
            bridge.service();
            Ok(())
        })
    }

    /// Sets a bridge-clock deadline in milliseconds, or clears it with None.
    /// Returns the logical time most recently published to clients.
    pub fn drive_clock(&self, until_ms: Option<i64>) -> Result<i64, TestError> {
        self.with_running_bridge(|_, bridge| {
            if until_ms.is_some_and(|ms| ms < 0) {
                return Err(invalid("untilMs must be nonnegative or null"));
            }
            Ok(bridge.drive_clock(until_ms))
        })
    }

    /// Returns the newest non-write client commands as a JSON array, oldest first.
    pub fn bridge_commands(&self) -> Result<String, TestError> {
        self.with_running_bridge(|_, bridge| Ok(bridge_commands(bridge).to_string()))
    }

    /// Returns a credential-free JSON aggregate. Events follow the exclusive cursor in
    /// ascending sequence order. The limit defaults to 5,000 and clamps to 1..=20,000.
    /// Use the last returned event's sequence to continue a limited page. Status, snapshot,
    /// and commands are sampled separately while the bridge runs.
    pub fn bridge_evidence(
        &self,
        since: u64,
        max_events: Option<u32>,
    ) -> Result<String, TestError> {
        self.with_running_bridge(|session, bridge| {
            let info = bridge.startup();
            let status = session.status();
            let snapshot = session.snapshot();
            let last_event_seq = session.last_event_seq();
            let mut events = session.events_since(
                since,
                None,
                max_events.unwrap_or(5_000).clamp(1, 20_000) as usize,
            );
            events.retain(|event| {
                event["seq"]
                    .as_u64()
                    .is_some_and(|seq| seq <= last_event_seq)
            });
            Ok(json!({
                "url": info.url,
                "port": info.port,
                "emulator": info.emulator.to_json(),
                "status": status,
                "snapshot": snapshot,
                "lastEventSeq": last_event_seq,
                "events": events,
                "commands": bridge_commands(bridge),
            })
            .to_string())
        })
    }

    pub fn stop_bridge(&self) {
        if let Ok(mut guard) = self.0.lock()
            && let Some(state) = guard.as_mut()
        {
            state.network = None;
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.0.lock() {
            guard.take();
        }
    }
}

impl Emulator {
    fn with_running_bridge<T>(
        &self,
        observe: impl FnOnce(&EmulatorSession, &Bridge) -> Result<T, TestError>,
    ) -> Result<T, TestError> {
        let guard = self.0.lock().map_err(|_| TestError::Closed)?;
        let state = guard.as_ref().ok_or(TestError::Closed)?;
        let network = state
            .network
            .as_ref()
            .ok_or_else(|| invalid("bridge closed"))?;
        observe(&state.session, &network.bridge)
    }

    pub fn start_bridge_with(&self, config: BridgeConfig) -> Result<String, TestError> {
        let mut guard = self.0.lock().map_err(|_| TestError::Closed)?;
        let state = guard.as_mut().ok_or(TestError::Closed)?;
        if let Some(net) = &state.network {
            return Ok(net.info.to_string());
        }
        let bridge = Arc::new(Bridge::start(state.session.clone(), config).map_err(|e| {
            TestError::Execution {
                kind: "Bridge".into(),
                reason: e.to_string(),
            }
        })?);
        let mut info = bridge.startup().to_json();
        let controller =
            control::Controller::start(state.session.clone(), bridge.clone(), &mut info)?;
        let result = info.to_string();
        state.network = Some(RunningBridge {
            _controller: controller,
            bridge,
            info,
        });
        Ok(result)
    }
}

fn bridge_commands(bridge: &Bridge) -> Value {
    Value::Array(bridge.commands().iter().map(|c| c.to_json()).collect())
}

fn dispatch(
    session: &EmulatorSession,
    bridge: Option<&Bridge>,
    method: &str,
    params: &Value,
) -> Result<Value, TestError> {
    let (method, mut params) = actions::expand(method, params)?;
    guards::request(method, &mut params)?;
    let (command, field) = match method {
        "file_list" => ("files", Some("files")),
        "scenario_list" => ("scenarios", Some("scenarios")),
        _ => (method, None),
    };
    let mut result = execute(session, bridge, command, &params)?;
    guards::response(command, &result)?;
    if let Some(field) = field {
        return Ok(result[field].take());
    }
    Ok(result)
}

fn execute(
    session: &EmulatorSession,
    bridge: Option<&Bridge>,
    method: &str,
    params: &Value,
) -> Result<Value, TestError> {
    let device = params["device"].as_str().unwrap_or("g2");
    match method {
        "screenshot_png" => {
            let scale = match params.get("scale") {
                None => 1,
                Some(n) => n
                    .as_u64()
                    .filter(|n| (1..=16).contains(n))
                    .ok_or_else(|| invalid("scale must be 1..=16"))?,
            };
            Ok(json!(
                STANDARD.encode(session.screenshot_png(device, scale as usize)?)
            ))
        }
        "screenshot_4bpp" => Ok(json!(STANDARD.encode(session.screenshot_4bpp(device)?))),
        "verify_exchange" => {
            let epoch = params["unixSec"]
                .as_u64()
                .ok_or_else(|| invalid("missing unixSec"))?;
            let since = params["since"].as_u64().unwrap_or(0);
            let events = session.events_since(since, None, 100_000);
            evidence::verify_report(
                &session.status(),
                &session.snapshot(),
                &events,
                epoch,
                params["settings"].as_bool().unwrap_or(false),
            )
        }
        "drive_clock" => {
            let deadline = match params.get("untilMs") {
                Some(Value::Null) => None,
                Some(n) => Some(
                    n.as_i64()
                        .filter(|v| *v >= 0)
                        .ok_or_else(|| invalid("untilMs must be nonnegative or null"))?,
                ),
                None => return Err(invalid("missing untilMs")),
            };
            Ok(
                json!({"timeMs":bridge.ok_or_else(||invalid("bridge closed"))?.drive_clock(deadline)}),
            )
        }
        "notification_faults" => {
            let bridge = bridge.ok_or_else(|| invalid("bridge closed"))?;
            bridge
                .configure_notification_faults(params)
                .map_err(invalid)?;
            Ok(bridge.notification_faults())
        }
        "notification_fault_log" => Ok(bridge
            .ok_or_else(|| invalid("bridge closed"))?
            .notification_faults()),
        "bridge_commands" => Ok(bridge_commands(
            bridge.ok_or_else(|| invalid("bridge closed"))?,
        )),
        "last_event_seq" => Ok(json!(session.last_event_seq())),
        "scenario_run_file" => {
            let name = params["name"]
                .as_str()
                .ok_or_else(|| invalid("missing bundled scenario name"))?;
            Ok(session.run_scenario_file(name)?)
        }
        "advance" if !matches!(params["ms"].as_i64(), Some(0..=86400000)) => {
            Err(invalid("ms must be 0..=86400000"))
        }
        _ => Ok(session.command(method, params)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_malformed_config_before_boot() {
        for config in ["", "[]", "null", "{"] {
            assert!(matches!(
                Emulator::new(config.into()),
                Err(TestError::Invalid { .. })
            ));
        }
    }
}
