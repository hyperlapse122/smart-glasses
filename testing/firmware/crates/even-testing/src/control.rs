use super::{TestError, dispatch, invalid};
use even_emulator_bridge::{Bridge, gatt::PeerId, generate_token};
use even_emulator_core::session::EmulatorSession;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use tiny_http::{Header, Method, Request, Response, Server};

pub(super) struct Controller {
    server: Arc<Server>,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Controller {
    pub fn start(
        session: Arc<EmulatorSession>,
        bridge: Arc<Bridge>,
        startup: &mut Value,
    ) -> Result<Self, TestError> {
        let server = Arc::new(Server::http("127.0.0.1:0").map_err(invalid)?);
        let token = generate_token();
        startup["controlUrl"] = json!(format!("http://{}", server.server_addr()));
        startup["controlToken"] = json!(token);
        let auth = format!("Bearer {token}");
        let listener = server.clone();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let worker = thread::Builder::new()
            .name("even-test-control".into())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let Ok(mut req) = listener.recv() else { break };
                    let (code, body) = match read_command(&mut req, &auth) {
                        Err(code) => (code, json!({"error":"invalid test control request"})),
                        Ok((method, args)) => {
                            let result = match method.as_str() {
                                "drop_peer" => drop_peer(&bridge, &args),
                                _ => dispatch(&session, Some(&bridge), &method, &args),
                            };
                            match result {
                                Ok(value) => (200, value),
                                Err(e) => (400, json!({"error":e.to_string()})),
                            }
                        }
                    };
                    let response = Response::from_string(body.to_string())
                        .with_status_code(code)
                        .with_header(
                            Header::from_bytes("Content-Type", "application/json").unwrap(),
                        );
                    let _ = req.respond(response);
                }
            })
            .map_err(invalid)?;
        Ok(Self {
            server,
            stopped,
            worker: Some(worker),
        })
    }
}

fn drop_peer(bridge: &Bridge, params: &Value) -> Result<Value, TestError> {
    let peer = params["peer"]
        .as_str()
        .filter(|_| params.as_object().is_some_and(|object| object.len() == 1))
        .and_then(PeerId::parse)
        .ok_or_else(|| invalid("pass exactly one peer: g2_r, g2_l, or r1"))?;
    bridge.drop_peer_for_test(peer).map_err(invalid)?;
    Ok(json!({"peer": peer.as_str(), "dropped": 1}))
}

fn read_command(req: &mut Request, auth: &str) -> Result<(String, Value), u16> {
    if req.method() != &Method::Post || req.url() != "/command" {
        return Err(404);
    }
    if !req
        .headers()
        .iter()
        .any(|h| h.field.equiv("Authorization") && h.value.as_str() == auth)
    {
        return Err(401);
    }
    if !matches!(req.body_length(), Some(1..=1048576)) {
        return Err(413);
    }
    let body: Value = serde_json::from_reader(req.as_reader()).map_err(|_| 400u16)?;
    let method = body["method"].as_str().ok_or(400u16)?;
    let args = body.get("params").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(400);
    }
    Ok((method.to_owned(), args))
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.server.unblock();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
