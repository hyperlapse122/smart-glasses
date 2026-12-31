use super::target::{valid_bridge_url, valid_token};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BridgeProbeResult {
    Accepted,
    Rejected { message: String },
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BridgeProbeEffect {
    /// The authorization value must be passed as a header and kept out of logs.
    Open {
        url: String,
        authorization: String,
    },
    Send {
        text: String,
    },
    /// Close the socket before publishing the result.
    Close {
        result: BridgeProbeResult,
    },
    Complete {
        result: BridgeProbeResult,
    },
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum BridgeProbeEvent {
    Opened,
    Message { text: String },
    HandshakeRejected { status: u16 },
    SocketFailed,
    TimedOut,
    Aborted,
}

#[derive(Default)]
enum ProbePhase {
    #[default]
    Idle,
    Opening,
    Scanning,
    Stopping(BridgeProbeResult),
    Finished,
}

const SCAN_START_ID: &str = "1";
const SCAN_STOP_ID: &str = "2";

/// Drives a single authorized probe. The platform owns the socket and timeout,
/// executes effects in event order, and reports the corresponding events.
#[derive(Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct EmulatorBridgeProbe {
    phase: Mutex<ProbePhase>,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl EmulatorBridgeProbe {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&self, url: String, token: String) -> Option<BridgeProbeEffect> {
        let mut phase = self.phase.lock().unwrap();
        if !matches!(*phase, ProbePhase::Idle) {
            return None;
        }
        if !valid_bridge_url(&url) || !valid_token(&token) {
            *phase = ProbePhase::Finished;
            return Some(BridgeProbeEffect::Complete {
                result: rejected("The bridge address or pairing code is invalid."),
            });
        }
        *phase = ProbePhase::Opening;
        Some(BridgeProbeEffect::Open {
            url,
            authorization: format!("Bearer {token}"),
        })
    }

    pub fn report(&self, event: BridgeProbeEvent) -> Option<BridgeProbeEffect> {
        let mut phase = self.phase.lock().unwrap();
        if matches!(*phase, ProbePhase::Idle | ProbePhase::Finished) {
            return None;
        }

        let result = match event {
            BridgeProbeEvent::Opened if matches!(*phase, ProbePhase::Opening) => {
                *phase = ProbePhase::Scanning;
                return Some(command("scan_start", SCAN_START_ID));
            }
            BridgeProbeEvent::Opened => return None,
            BridgeProbeEvent::Message { text } => {
                let frame: ProbeReply = serde_json::from_str(&text).ok()?;
                match &*phase {
                    ProbePhase::Scanning if frame.matches(SCAN_START_ID) => {
                        if frame.kind == "error" {
                            rejected("Could not reach the bridge.")
                        } else if frame.command.as_deref() == Some("scan_start") {
                            *phase = ProbePhase::Stopping(scan_result(frame.result));
                            return Some(command("scan_stop", SCAN_STOP_ID));
                        } else {
                            rejected("The bridge sent an unexpected reply.")
                        }
                    }
                    ProbePhase::Stopping(result) if frame.matches(SCAN_STOP_ID) => result.clone(),
                    _ => return None,
                }
            }
            BridgeProbeEvent::HandshakeRejected { status }
                if matches!(*phase, ProbePhase::Opening) =>
            {
                match status {
                    401 => rejected("The bridge rejected the pairing code."),
                    429 => rejected("Too many wrong pairing codes. Wait a minute, then try again."),
                    _ => rejected("Could not reach the bridge."),
                }
            }
            BridgeProbeEvent::HandshakeRejected { .. } => return None,
            BridgeProbeEvent::SocketFailed | BridgeProbeEvent::TimedOut => match &*phase {
                ProbePhase::Stopping(result) => result.clone(),
                _ => rejected("Could not reach the bridge."),
            },
            BridgeProbeEvent::Aborted => rejected("The bridge probe was cancelled."),
        };
        *phase = ProbePhase::Finished;
        Some(BridgeProbeEffect::Close { result })
    }
}

fn command(kind: &str, request_id: &str) -> BridgeProbeEffect {
    BridgeProbeEffect::Send {
        text: json!({ "type": kind, "requestId": request_id }).to_string(),
    }
}

#[derive(Deserialize)]
struct ProbeReply {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    command: Option<String>,
    result: Option<Value>,
}

impl ProbeReply {
    fn matches(&self, id: &str) -> bool {
        self.request_id.as_deref() == Some(id) && matches!(self.kind.as_str(), "response" | "error")
    }
}

fn scan_result(result: Option<Value>) -> BridgeProbeResult {
    let Some(scan) = result.as_ref() else {
        return rejected("The bridge sent an unexpected reply.");
    };
    let Some(advertisements) = scan.get("advertisements").and_then(Value::as_array) else {
        return rejected("The bridge sent an unexpected reply.");
    };
    if scan.get("scanning").and_then(Value::as_bool) != Some(true) {
        return rejected("The bridge sent an unexpected reply.");
    }
    let Some(advertisement) = advertisements.first() else {
        return rejected("The bridge advertised no devices.");
    };
    let metadata = &advertisement["emulator"];
    let Some((backend, firmware)) = metadata["backend"]
        .as_str()
        .zip(metadata["executesFirmware"].as_bool())
    else {
        return rejected("The bridge sent an unexpected reply.");
    };
    match (backend, firmware) {
        ("renode", true) => BridgeProbeResult::Accepted,
        ("renode" | "qemu", _) => rejected(&format!(
            "The bridge reported backend \"{backend}\" with executesFirmware={firmware}. Expected Renode running the original firmware."
        )),
        _ => rejected("The bridge must run the original firmware on Renode."),
    }
}

fn rejected(message: &str) -> BridgeProbeResult {
    BridgeProbeResult::Rejected {
        message: message.into(),
    }
}
