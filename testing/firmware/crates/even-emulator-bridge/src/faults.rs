//! Optional host-test faults. Only genuine, already-routed notifications are
//! eligible. Requests, write receipts and other bridge traffic never enter here.
use crate::{Bridge, BridgeError};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};

#[derive(Default)]
pub(crate) struct Schedule {
    delay_ms: u64,
    drop_every: Option<u64>,
    disconnect_at: Option<u64>,
    count: u64,
    records: VecDeque<Value>,
    omitted: u64,
}

pub(crate) enum Delivery {
    Immediate,
    Delay(Duration),
    Drop,
    Disconnect,
}

impl Schedule {
    fn parse(params: &Value) -> Result<Self, BridgeError> {
        let Some(fields) = params.as_object() else {
            return Err(BridgeError::InvalidConfig("expected fault options".into()));
        };
        let mut schedule = Schedule::default();
        for (key, value) in fields {
            let number = value.as_u64();
            match (key.as_str(), number) {
                ("delay-ms", Some(ms @ 0..=10_000)) => schedule.delay_ms = ms,
                ("drop-every", Some(n @ 1..=9_007_199_254_740_991)) => {
                    schedule.drop_every = Some(n)
                }
                ("disconnect-after", Some(n @ 1..=9_007_199_254_740_991)) => {
                    schedule.disconnect_at = Some(n)
                }
                _ => {
                    return Err(BridgeError::InvalidConfig(format!(
                        "invalid notification fault {key}"
                    )));
                }
            }
        }
        Ok(schedule)
    }

    pub(crate) fn deliver(&mut self, packet: &Value) -> Delivery {
        self.count += 1;
        let (kind, decision) = if self.disconnect_at == Some(self.count) {
            ("disconnect", Delivery::Disconnect)
        } else if self
            .drop_every
            .is_some_and(|n| self.count.is_multiple_of(n))
        {
            ("drop", Delivery::Drop)
        } else if self.delay_ms > 0 {
            (
                "delay",
                Delivery::Delay(Duration::from_millis(self.delay_ms)),
            )
        } else {
            return Delivery::Immediate;
        };
        let mut event = json!({"kind":kind,"notification":self.count,"packet":packet});
        if matches!(decision, Delivery::Delay(_)) {
            event["ms"] = json!(self.delay_ms);
        }
        if self.records.len() == 512 {
            self.records.pop_front();
            self.omitted += 1;
        }
        self.records.push_back(event);
        decision
    }
}

impl Bridge {
    /// Arm an isolated run before connecting clients. An empty object resets
    /// the bridge. The notification counter spans client reconnections.
    pub fn configure_notification_faults(&self, options: &Value) -> Result<(), BridgeError> {
        let schedule = Schedule::parse(options)?;
        let mut state = self.shared.state();
        if state.client_count() != 0 {
            return Err(BridgeError::InvalidConfig(
                "configure faults before connecting clients".into(),
            ));
        }
        state.faults = (!options.as_object().unwrap().is_empty()).then_some(schedule);
        Ok(())
    }

    pub fn notification_faults(&self) -> Value {
        let state = self.shared.state();
        match &state.faults {
            Some(f) => json!({"notifications":f.count,"omitted":f.omitted,"records":f.records}),
            None => json!({"notifications":0,"omitted":0,"records":[]}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_inputs_and_keep_bounded_records_across_disconnect() {
        for bad in [
            json!([]),
            json!({"drop-every":0}),
            json!({"delay-ms":1.5}),
            json!({"delay-ms":10001}),
            json!({"disconnect-after":-1}),
            json!({"unknown":1}),
        ] {
            assert!(Schedule::parse(&bad).is_err());
        }
        let mut rule =
            Schedule::parse(&json!({"delay-ms":30,"drop-every":2,"disconnect-after":3})).unwrap();
        let packet = json!({"type":"notification"});
        assert!(matches!(rule.deliver(&packet), Delivery::Delay(_)));
        assert!(matches!(rule.deliver(&packet), Delivery::Drop));
        assert!(matches!(rule.deliver(&packet), Delivery::Disconnect));
        for _ in 0..514 {
            assert!(!matches!(rule.deliver(&packet), Delivery::Disconnect));
        }
        assert_eq!((rule.records.len(), rule.omitted), (512, 5));
    }
}
