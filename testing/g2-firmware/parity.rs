use super::profile::{self, Backend, Traffic};
use super::{
    CompanionSession, Emulator, LinkPhase, Phone, Role, firmware_storage, live_phone, run,
};
use even_emulator_core::util::hex_to_bytes;
use serde_json::{Value, json};

struct Firmware {
    host: Emulator,
    phone: Phone,
    cursor: u64,
    wire: Vec<Value>,
}

impl Backend for Firmware {
    fn session(&self) -> &CompanionSession {
        &self.phone.session
    }

    fn settle(&mut self) {
        for _ in 0..80 {
            self.phone.dispatch();
            let now = self.phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
                .as_i64()
                .unwrap();
            self.phone.session.tick(now).unwrap();
            self.phone.dispatch();
            let state = self.session().snapshot();
            assert!(state.error.is_none(), "firmware session error");
            if state
                .links
                .iter()
                .all(|l| matches!(l.phase, LinkPhase::Idle | LinkPhase::Ready))
                && !self.session().device_settings().pending
            {
                for link in state.links {
                    let actual = self
                        .phone
                        .connections
                        .get(&link.role)
                        .map(|(_, generation)| *generation);
                    assert_eq!(
                        actual,
                        (link.phase == LinkPhase::Ready).then_some(link.generation)
                    );
                }
                return;
            }
            self.phone
                .request(json!({"type":"wait_clock","untilMs":now + 250}));
        }
        panic!("firmware did not settle in 80 bridge steps");
    }

    fn advance(&mut self, ms: u64) {
        let mut now = self.phone.request(json!({"type":"wait_clock","untilMs":0}))["timeMs"]
            .as_u64()
            .unwrap();
        let until = now + ms;
        while now < until {
            now = self
                .phone
                .request(json!({"type":"wait_clock","untilMs":until.min(now+500)}))["timeMs"]
                .as_u64()
                .unwrap();
            self.phone.session.tick(now.try_into().unwrap()).unwrap();
            self.phone.dispatch();
        }
        self.settle();
    }

    fn traffic(&mut self) -> Traffic {
        let Value::Array(events) = run(
            &self.host,
            "events",
            json!({"since":self.cursor,"limit":20000}),
        ) else {
            panic!("missing firmware event log")
        };
        let mut traffic = Traffic::default();
        for event in events {
            self.cursor += 1;
            assert_eq!(event["seq"], self.cursor, "gap in firmware evidence");
            if matches!(event["kind"].as_str(), Some("wire_in" | "wire_out")) {
                record(&mut traffic, &event);
                self.wire.push(event);
            }
        }
        traffic
    }
}

fn record(traffic: &mut Traffic, event: &Value) {
    let reply = event["kind"] == "wire_out";
    let data = &event["data"];
    let (role, write, notify) = match data["peer"].as_str() {
        Some("g2_l") => (Role::G2Left, "5401", "5402"),
        Some("g2_r") => (Role::G2Right, "5401", "5402"),
        Some("r1") => (Role::R1, "BAE80012", "BAE80013"),
        _ => return,
    };
    if data["characteristic"] == if reply { notify } else { write } {
        let bytes = hex_to_bytes(data["hex"].as_str().unwrap()).unwrap();
        assert_eq!(data["length"], bytes.len());
        traffic.record(role, reply, &bytes);
    }
}

#[test]
fn three_peer_parity() {
    let expected = profile::mock();
    let storage = firmware_storage();
    let (host, mut phone) = live_phone(storage.path());
    phone.server_clock = true;
    phone.deadline = std::time::Instant::now() + std::time::Duration::from_secs(1800);
    let status = run(&host, "status", json!({}));
    assert_eq!(status["backend"], "renode");
    assert_eq!(status["executes_firmware"], true);
    let mut firmware = Firmware {
        host,
        phone,
        cursor: 0,
        wire: Vec::new(),
    };
    let observed = profile::exercise(&mut firmware);
    observed.assert_matches(&expected);
    assert!(firmware.phone.connections.is_empty());
    let snapshot = run(&firmware.host, "snapshot", json!({}));
    assert_eq!(snapshot["r1"]["firmware"]["version"], "2.5.0.0005");
    let evidence = even_testing::evidence::verify(&firmware.wire, 1781900000, true).unwrap();
    for key in ["g2AuthWrites", "g2PipeRoleWrites", "g2TimeSyncWrites"] {
        assert_eq!(evidence[key], 2, "{key}");
    }
    assert_eq!(evidence["r1PairAuthWrites"], 2);
    assert_eq!(evidence["r1TimeSyncWrites"], 3);
    firmware.phone.session.shutdown();
    firmware.phone.socket.close(None).unwrap();
    firmware.host.stop_bridge();
    firmware.host.shutdown();
}
