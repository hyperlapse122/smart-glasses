//! R1 health summary parser. Heuristic measurements are opt-in.
use super::frame::{self, DecodedFrame};
use crate::errors::Result;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSummary {
    pub metric: String,
    pub summary: String,
    pub values: HashMap<String, u64>,
}

pub fn parse(data: &[u8], allow_heuristics: bool) -> Result<HealthSummary> {
    match frame::decode(data, None, true)? {
        DecodedFrame::Legacy(packet) => Ok(HealthSummary {
            metric: "legacy".into(),
            summary: format!(
                "legacy cmd={} sub={} {}B",
                packet.cmd,
                packet.sub,
                packet.payload.len()
            ),
            values: HashMap::new(),
        }),
        DecodedFrame::V2(packet) => {
            let cmd = match packet.cmd {
                n @ 0..=7 => n as i64,
                8 if packet.module == 2 => 9,
                8 if packet.module == 3 => 8,
                9 if packet.module == 3 => 10,
                _ => -1,
            };
            let metric = match cmd {
                1 => "heartRate".into(),
                2 => "spo2".into(),
                3 => "temperature".into(),
                4 => "hrv".into(),
                5 => "activity".into(),
                6 => "sleep".into(),
                7 => "sportCtrl".into(),
                8 => "sportRunData".into(),
                9 => "vivo".into(),
                10 => "sportState".into(),
                _ => format!("health{cmd}"),
            };
            let sub = if cmd >= 0 {
                frame::sub_name(cmd, packet.sub as i64)
            } else {
                format!("sub{}", packet.sub)
            };
            let mut summary = format!("{metric}/{sub} {}B", packet.payload.len());
            let mut values = HashMap::new();
            if !allow_heuristics && packet.ack() {
                return Ok(HealthSummary {
                    metric,
                    summary,
                    values,
                });
            }
            let payload = &packet.payload;
            let mut add = |key: &str, value: u64| {
                values.insert(key.to_string(), value);
                summary.push_str(&format!(" {key}={value}"));
            };
            if cmd == 10 && payload.len() >= 6 {
                add("stateCode", payload[5] as u64);
            }
            if cmd == 8 && payload.len() >= 12 {
                add(
                    "duration",
                    u32::from_le_bytes(payload[3..7].try_into().unwrap()) as u64,
                );
                add(
                    "distance",
                    u16::from_le_bytes(payload[7..9].try_into().unwrap()) as u64,
                );
                if payload.len() >= 13 {
                    add(
                        "calories",
                        u32::from_le_bytes(payload[9..13].try_into().unwrap()) as u64,
                    );
                } else if allow_heuristics {
                    add("calories", 0);
                }
            }
            if cmd == 9 && payload.len() == 7 {
                add("resultType", payload[6] as u64);
            }
            if allow_heuristics
                && cmd == 1
                && payload.len() >= 6
                && let Some(&bpm) = payload.iter().find(|&&b| (30..=220).contains(&b))
            {
                add("bpm", bpm as u64);
            }
            if allow_heuristics
                && cmd == 2
                && let Some(&spo2) = payload.iter().find(|&&b| (70..=100).contains(&b))
            {
                add("spo2", spo2 as u64);
            }
            if allow_heuristics && cmd == 4 && payload.len() >= 2 {
                add(
                    "hrv",
                    u16::from_le_bytes(payload[..2].try_into().unwrap()) as u64,
                );
            }
            if allow_heuristics && cmd == 3 && payload.len() >= 2 {
                add(
                    "temperature",
                    u16::from_le_bytes(payload[..2].try_into().unwrap()) as u64,
                );
            }
            Ok(HealthSummary {
                metric,
                summary,
                values,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse_test(
        module: u8,
        cmd: u8,
        sub: u8,
        status: u8,
        body: &[u8],
        heuristics: bool,
    ) -> HealthSummary {
        parse(
            &frame::encode_v2(module, cmd, sub, body, 1, status, "firmware").unwrap(),
            heuristics,
        )
        .unwrap()
    }
    #[test]
    fn source_typescript_health_summaries() {
        let hr = parse_test(2, 1, 1, 0, &[0, 0, 90, 0, 0, 0], false);
        assert_eq!(hr.summary, "heartRate/daily 6B");
        assert!(hr.values.is_empty());
        let sport = parse_test(3, 8, 1, 0, &[0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9], false);
        assert_eq!(
            sport.summary,
            "sportRunData/sub#1 12B duration=67305985 distance=1541"
        );
        let vivo = parse_test(2, 8, 2, 0, &[1, 2, 3, 4, 5, 6, 7], false);
        assert_eq!(vivo.summary, "vivo/vivoTestOpen 7B resultType=7");
        let ack = parse_test(2, 1, 1, 1, &[70, 90, 100, 0, 0, 0], false);
        assert_eq!(ack.summary, "heartRate/daily 6B");
        assert!(ack.values.is_empty());
        let guessed = parse_test(2, 1, 1, 0, &[0, 0, 90, 0, 0, 0], true);
        assert_eq!(guessed.values.get("bpm"), Some(&90));
    }
}
