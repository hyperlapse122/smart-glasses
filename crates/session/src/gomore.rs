//! GoMore local RAW interchange. Data and filesystem ownership remain with the host.
use crate::{Result, SdkError};
use std::sync::Mutex;

pub const RAW_STORE_HEADER: &str = "# GoMore local RAW export (no API) — epochMs/module/cmd/sub/status/metric/time/summary/values/hex";
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreValue {
    pub key: String,
    pub value: i64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreFrame {
    pub epoch_ms: i64,
    pub module_wire: i32,
    pub cmd_wire: i32,
    pub sub_wire: i32,
    pub status: i32,
    pub metric: String,
    pub time: String,
    pub summary: String,
    pub values: Vec<GoMoreValue>,
    pub hex: String,
}
fn clean(input: &str, tab: &str) -> String {
    input.replace('\t', tab).replace(['\n', '\r'], " ")
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_format_frame(frame: GoMoreFrame) -> String {
    let values = frame
        .values
        .iter()
        .map(|v| format!("{}={}", v.key, v.value))
        .collect::<Vec<_>>()
        .join(",");
    [
        frame.epoch_ms.to_string(),
        frame.module_wire.to_string(),
        frame.cmd_wire.to_string(),
        frame.sub_wire.to_string(),
        frame.status.to_string(),
        clean(&frame.metric, "_"),
        clean(&frame.time, "_"),
        clean(&frame.summary, " "),
        clean(&values, " "),
        clean(&frame.hex, " "),
    ]
    .join("\t")
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_parse_frame(line: String) -> Option<GoMoreFrame> {
    if line.trim().is_empty() || line.starts_with('#') {
        return None;
    }
    let parts: Vec<_> = line.split('\t').collect();
    if parts.len() < 10 {
        return None;
    }
    let epoch_ms = parts[0].parse::<i64>().ok()?;
    let number = |n: usize| parts[n].parse::<i32>().unwrap_or(0);
    let values = parts[8]
        .split(',')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('=')?;
            if key.is_empty() {
                return None;
            }
            Some(GoMoreValue {
                key: key.into(),
                value: i64::from(value.parse::<i32>().ok()?),
            })
        })
        .collect();
    Some(GoMoreFrame {
        epoch_ms,
        module_wire: number(1),
        cmd_wire: number(2),
        sub_wire: number(3),
        status: number(4),
        metric: parts[5].into(),
        time: parts[6].into(),
        summary: parts[7].into(),
        values,
        hex: parts[9].into(),
    })
}
fn lines(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut result = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' || bytes[index] == b'\n' {
            result.push(&s[start..index]);
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
            }
            start = index + 1;
        }
        index += 1;
    }
    if start < bytes.len() {
        result.push(&s[start..]);
    }
    result
}
#[derive(Default)]
struct RawState {
    raw: String,
    exported: Option<String>,
    count: Option<u32>,
}
/// Applications persist `raw_tsv()` after changes and restore it on construction.
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct GoMoreRawStore(Mutex<RawState>);
impl GoMoreRawStore {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, RawState>> {
        self.0.lock().map_err(|_| SdkError::InvalidState {
            detail: "GoMore RAW store unavailable".into(),
        })
    }
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
impl GoMoreRawStore {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(initial_tsv: String) -> Self {
        Self(Mutex::new(RawState {
            raw: initial_tsv,
            ..Default::default()
        }))
    }
    pub fn append(&self, frame: GoMoreFrame) -> Result<()> {
        let mut s = self.state()?;
        let count = s.count.unwrap_or_else(|| {
            lines(&s.raw)
                .iter()
                .filter(|line| go_more_parse_frame((**line).into()).is_some())
                .count() as u32
        });
        s.raw.push_str(&go_more_format_frame(frame));
        s.raw.push('\n');
        s.count = Some(count.saturating_add(1));
        if count + 1 > 2000 {
            let all = lines(&s.raw);
            if all.len() > 2000 {
                let kept = all[all.len() - 2000..].join("\n");
                s.raw = format!("{kept}\n");
                s.count = Some(
                    lines(&s.raw)
                        .iter()
                        .filter(|line| go_more_parse_frame((**line).into()).is_some())
                        .count() as u32,
                );
            }
        }
        Ok(())
    }
    pub fn load(&self, limit: u32) -> Result<Vec<GoMoreFrame>> {
        let mut s = self.state()?;
        let mut frames: Vec<_> = lines(&s.raw)
            .into_iter()
            .filter_map(|line| go_more_parse_frame(line.into()))
            .collect();
        s.count = Some(frames.len() as u32);
        let keep = frames.len().saturating_sub(limit as usize);
        frames.drain(..keep);
        Ok(frames)
    }
    pub fn count(&self) -> Result<u32> {
        let mut state = self.state()?;
        let count = state.count.unwrap_or_else(|| {
            lines(&state.raw)
                .iter()
                .filter(|line| go_more_parse_frame((**line).into()).is_some())
                .count() as u32
        });
        state.count = Some(count);
        Ok(count)
    }
    pub fn raw_tsv(&self) -> Result<String> {
        Ok(self.state()?.raw.clone())
    }
    pub fn export_tsv(&self) -> Result<Option<String>> {
        Ok(self.state()?.exported.clone())
    }
    pub fn export_text(&self) -> Result<Option<String>> {
        let mut s = self.state()?;
        let valid: Vec<_> = lines(&s.raw)
            .into_iter()
            .filter(|line| go_more_parse_frame((*line).into()).is_some())
            .collect();
        if valid.is_empty() {
            return Ok(None);
        }
        let export = format!("{RAW_STORE_HEADER}\n{}\n", valid.join("\n"));
        s.exported = Some(export.clone());
        Ok(Some(export))
    }
    pub fn clear(&self) -> Result<()> {
        let mut s = self.state()?;
        s.raw.clear();
        s.exported = None;
        s.count = Some(0);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn frame(epoch_ms: i64) -> GoMoreFrame {
        GoMoreFrame {
            epoch_ms,
            module_wire: 2,
            cmd_wire: 1,
            sub_wire: 2,
            status: 3,
            metric: "heartRate\nX".into(),
            time: "12:34:56.789".into(),
            summary: "heartRate/sub bpm=77\ttab\nline".into(),
            values: vec![GoMoreValue {
                key: "bpm".into(),
                value: 77,
            }],
            hex: "AA BB CC".into(),
        }
    }
    #[test]
    fn source_raw_store_roundtrip_and_clear() {
        let s = GoMoreRawStore::new("".into());
        assert!(s.load(200).unwrap().is_empty());
        s.append(frame(123456)).unwrap();
        assert_eq!(s.count().unwrap(), 1);
        let s = GoMoreRawStore::new(s.raw_tsv().unwrap());
        let f = s.load(200).unwrap().pop().unwrap();
        assert_eq!(f.metric, "heartRate X");
        assert_eq!(f.epoch_ms, 123456);
        assert_eq!(f.module_wire, 2);
        assert_eq!(f.status, 3);
        assert_eq!(f.values[0].value, 77);
        assert!(!f.summary.contains(['\t', '\n']));
        let out = s.export_text().unwrap().unwrap();
        assert!(out.contains(RAW_STORE_HEADER));
        assert!(out.contains("AA BB CC"));
        assert!(!s.raw_tsv().unwrap().is_empty());
        s.clear().unwrap();
        assert_eq!(s.count().unwrap(), 0);
        assert!(s.load(200).unwrap().is_empty());
        assert!(s.export_tsv().unwrap().is_none());
        assert!(s.export_text().unwrap().is_none());
    }
    #[test]
    fn full_int64_ts_survive_and_invalid_rows_are_rejected() {
        let s = GoMoreRawStore::new("".into());
        for n in [i64::MAX, i64::MIN, 9007199254740993, 9007199254740992] {
            s.append(frame(n)).unwrap();
        }
        let loaded = GoMoreRawStore::new(s.raw_tsv().unwrap()).load(200).unwrap();
        assert_eq!(
            loaded.iter().map(|f| f.epoch_ms).collect::<Vec<_>>(),
            vec![i64::MAX, i64::MIN, 9007199254740993, 9007199254740992]
        );
        for n in [
            "9223372036854775808",
            "-9223372036854775809",
            "not-a-number",
        ] {
            assert!(
                go_more_parse_frame(format!(
                    "{n}\t2\t1\t2\t0\theartRate\t12:00\tsum\tbpm=91\t5b"
                ))
                .is_none()
            );
        }
    }
    #[test]
    fn trim_keeps_last_2000_and_parsing_ignores_invalid_values() {
        let s = GoMoreRawStore::new("".into());
        for i in 0..2001 {
            s.append(frame(i)).unwrap();
        }
        assert_eq!(s.count().unwrap(), 2000);
        assert_eq!(s.load(1).unwrap()[0].epoch_ms, 2000);
        let f =
            go_more_parse_frame("1\t2\t1\t2\t0\tx\tt\ts\tbpm=91,x=bad,=3,y=2147483648\t5b".into())
                .unwrap();
        assert_eq!(
            f.values,
            vec![GoMoreValue {
                key: "bpm".into(),
                value: 91
            }]
        );
    }
}

// Observed-only health; no missing value is replaced by a synthetic measurement.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMorePoint {
    pub at: String,
    pub value: f64,
    pub unit: String,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreSport {
    pub started_at: String,
    pub sport_type: String,
    pub duration_sec: i64,
    pub distance_m: i64,
    pub calories: Option<i64>,
    pub avg_hr: Option<i64>,
    pub state: String,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreObservedHealth {
    pub source: String,
    pub sport_sessions: Vec<GoMoreSport>,
    pub hr_series: Vec<GoMorePoint>,
    pub hrv_series: Vec<GoMorePoint>,
    pub spo2_series: Vec<GoMorePoint>,
    pub skin_temp_series: Vec<GoMorePoint>,
    pub latest_hr: Option<i64>,
    pub latest_hrv: Option<i64>,
    pub latest_spo2: Option<i64>,
    pub latest_temp_raw: Option<i64>,
    pub latest_steps: Option<i64>,
    pub raw_frame_count: u32,
    pub raw_applied: u32,
    pub summary: String,
}
/// One night of the built-in demo. R1 frames never produce these totals.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreSleepNight {
    pub date: String,
    pub score: i64,
    pub total_min: i64,
    pub deep_min: i64,
    pub rem_min: i64,
    pub light_min: i64,
    pub wake_min: i64,
    pub hr_avg: i64,
    pub hrv_avg: i64,
    pub temp_avg: f64,
}
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GoMoreSyntheticDemo {
    pub health: GoMoreObservedHealth,
    pub sleep_nights: Vec<GoMoreSleepNight>,
}

/// One line for a sleep night, with the totals in minutes.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_sleep_line(night: GoMoreSleepNight) -> String {
    format!(
        "{} · score {} · total {}min (deep {}/rem {}/light {}/wake {}) · HR {} · HRV {} · skin temp {:.1}°C",
        night.date,
        night.score,
        night.total_min,
        night.deep_min,
        night.rem_min,
        night.light_min,
        night.wake_min,
        night.hr_avg,
        night.hrv_avg,
        night.temp_avg
    )
}

/// One line for a sport session. A value the ring did not send stays unknown.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_sport_line(sport: GoMoreSport) -> String {
    format!(
        "{} {} · {}s · {}m · {} · avg HR {}",
        sport.started_at,
        sport.sport_type,
        sport.duration_sec,
        sport.distance_m,
        sport
            .calories
            .map_or("calories unknown".into(), |kcal| format!("{kcal}kcal")),
        sport.avg_hr.map_or("unknown".into(), |bpm| bpm.to_string())
    )
}

#[cfg(test)]
mod line_tests {
    use super::*;
    #[test]
    fn sleep_and_sport_lines_keep_unknown_values_unknown() {
        let demo = go_more_synthetic_demo(1_700_000_000, "seed".into(), vec![], 0);
        let night = demo.sleep_nights.last().unwrap().clone();
        let line = go_more_sleep_line(night.clone());
        assert!(line.starts_with(&format!(
            "{} · score {} · total {}min (deep {}/",
            night.date, night.score, night.total_min, night.deep_min
        )));
        assert!(line.ends_with(&format!("skin temp {:.1}°C", night.temp_avg)));
        let mut sport = demo.health.sport_sessions[0].clone();
        sport.started_at = "10:00".into();
        assert_eq!(
            go_more_sport_line(sport.clone()),
            "10:00 Running · 1820s · 5200m · 310kcal · avg HR 142"
        );
        (sport.calories, sport.avg_hr) = (None, None);
        assert_eq!(
            go_more_sport_line(sport),
            "10:00 Running · 1820s · 5200m · calories unknown · avg HR unknown"
        );
    }
}

const LOCAL_KEY_PREFIX: &str = "gomore-local-v1";
const OFFLINE_SEED: &str = "offline-r1";

/// Derive the stable 64-character key that activates local ring health
/// without a GoMore account.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_local_key(seed: String) -> String {
    let seed = match seed.trim() {
        "" => "local-ring",
        seed => seed,
    };
    even_protocol::bytes::sha256_hex(format!("{LOCAL_KEY_PREFIX}|{seed}").as_bytes())
}
/// Prefer the ring UUID, then its serial number, then a fixed offline seed.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_local_key_for_device(uuid: Option<String>, serial: Option<String>) -> String {
    let seed = [uuid, serial]
        .into_iter()
        .flatten()
        .find(|value| !value.trim().is_empty());
    go_more_local_key(seed.unwrap_or_else(|| OFFLINE_SEED.into()))
}
fn local_parts(epoch_ms: i64, offset_minutes: i32) -> (i64, i64, i64, i64, i64) {
    let seconds = (i128::from(epoch_ms) + i128::from(offset_minutes) * 60_000).div_euclid(1000);
    let days = seconds.div_euclid(86400);
    let day_seconds = seconds.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    (
        year as i64,
        month as i64,
        day as i64,
        (day_seconds / 3600) as i64,
        ((day_seconds % 3600) / 60) as i64,
    )
}
fn format_local_time(epoch_ms: i64, offset_minutes: i32) -> String {
    let (_, m, d, h, min) = local_parts(epoch_ms, offset_minutes);
    format!("{m:02}-{d:02} {h:02}:{min:02}")
}
fn frame_value(frame: &GoMoreFrame, key: &str) -> Option<i64> {
    frame.values.iter().find(|v| v.key == key).map(|v| v.value)
}
/// Uses only supplied observed frames; ACKs do not count as measurements.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_observed_health(
    now_sec: i64,
    frames: Vec<GoMoreFrame>,
    offset_minutes: i32,
    source: String,
) -> GoMoreObservedHealth {
    let source = if source.is_empty() {
        "R1 observed frames".to_string()
    } else {
        source
    };
    let fallback = now_sec.saturating_mul(1000);
    let mut ordered: Vec<_> = frames.iter().rev().take(200).collect();
    ordered.reverse();
    let timestamp = |frame: &GoMoreFrame| {
        if let Some(t) =
            frame_value(frame, "pointTimestampSec").filter(|t| *t > 0 && *t <= 8_640_000_000_000)
        {
            t.saturating_mul(1000)
        } else if frame.epoch_ms > 0 && frame.epoch_ms <= 9_007_199_254_740_991 {
            frame.epoch_ms
        } else {
            fallback
        }
    };
    ordered.sort_by_key(|f| timestamp(f));
    let (mut hr, mut hrv, mut spo2, mut temp) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut latest_hr, mut latest_hrv, mut latest_spo2, mut latest_temp, mut latest_steps) =
        (None, None, None, None, None);
    let mut sports = Vec::new();
    let mut applied = 0;
    for f in ordered {
        if f.status & 1 != 0 {
            continue;
        }
        let at = format_local_time(timestamp(f), offset_minutes);
        let mut used = false;
        if let Some(v) = frame_value(f, "bpm") {
            hr.push(GoMorePoint {
                at: at.clone(),
                value: v as f64,
                unit: "bpm".into(),
            });
            latest_hr = Some(v);
            used = true;
        }
        if let Some(v) = frame_value(f, "hrv") {
            hrv.push(GoMorePoint {
                at: at.clone(),
                value: v as f64,
                unit: "ms".into(),
            });
            latest_hrv = Some(v);
            used = true;
        }
        if let Some(v) = frame_value(f, "spo2") {
            spo2.push(GoMorePoint {
                at: at.clone(),
                value: v as f64,
                unit: "%".into(),
            });
            latest_spo2 = Some(v);
            used = true;
        }
        if let Some(v) = frame_value(f, "temperature") {
            temp.push(GoMorePoint {
                at: at.clone(),
                value: v as f64 * 0.01,
                unit: "°C".into(),
            });
            latest_temp = Some(v);
            used = true;
        }
        if let Some(v) = frame_value(f, "allDaySteps").or_else(|| frame_value(f, "steps")) {
            latest_steps = Some(v);
            used = true;
        }
        if f.metric == "sportRunData"
            && let (Some(duration), Some(distance)) =
                (frame_value(f, "duration"), frame_value(f, "distance"))
        {
            sports.push(GoMoreSport {
                started_at: at,
                sport_type: "Sport (RAW)".into(),
                duration_sec: duration,
                distance_m: distance,
                calories: frame_value(f, "calories"),
                avg_hr: frame_value(f, "avgHr"),
                state: "RAW".into(),
            });
            used = true;
        }
        if used {
            applied += 1
        }
    }
    fn trim<T>(v: &mut Vec<T>, n: usize) {
        let n = v.len().saturating_sub(n);
        v.drain(..n);
    }
    trim(&mut hr, 24);
    trim(&mut hrv, 24);
    trim(&mut spo2, 24);
    trim(&mut temp, 24);
    trim(&mut sports, 5);
    GoMoreObservedHealth {
        source: source.clone(),
        sport_sessions: sports,
        hr_series: hr,
        hrv_series: hrv,
        spo2_series: spo2,
        skin_temp_series: temp,
        latest_hr,
        latest_hrv,
        latest_spo2,
        latest_temp_raw: latest_temp,
        latest_steps,
        raw_frame_count: frames.len().min(u32::MAX as usize) as u32,
        raw_applied: applied,
        summary: format!("{source} · RAW {applied} of {} applied", frames.len()),
    }
}
fn json_string(value: &str) -> String {
    serde_json::to_string(value).expect("string JSON")
}
fn jvm_int(value: f64) -> i32 {
    value as i32
}
fn fixed2(value: f64) -> Result<String> {
    fixed(value, 2)
}
fn fixed(value: f64, digits: usize) -> Result<String> {
    even_protocol::numeric::format_fixed_decimal(value, digits).map_err(|error| {
        SdkError::InvalidInput {
            detail: error.to_string(),
        }
    })
}
/// Source-compatible ready JSON for measured data; raw bytes are never included.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_observed_ready_json(
    health: GoMoreObservedHealth,
    generated_at_ms: i64,
) -> Result<String> {
    go_more_ready_json(health, vec![], generated_at_ms)
}
/// Ready JSON with sleep nights. Raw bytes are never included.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_ready_json(
    health: GoMoreObservedHealth,
    sleep_nights: Vec<GoMoreSleepNight>,
    generated_at_ms: i64,
) -> Result<String> {
    let int = |n: i64| n.clamp(i32::MIN as i64, i32::MAX as i64);
    let opt = |v: Option<i64>| {
        v.map(|n| int(n).to_string())
            .unwrap_or_else(|| "null".into())
    };
    let skin = match health.latest_temp_raw {
        Some(t) => fixed2(t as f64 / 100.0)?,
        None => "null".into(),
    };
    let mut out = format!(
        "{{\n  \"source\": {},\n  \"generatedAtMs\": {generated_at_ms},\n  \"rawFrameCount\": {},\n  \"rawApplied\": {},\n  \"latest\": {{\n    \"heartRateBpm\": {},\n    \"hrvMs\": {},\n    \"spo2Percent\": {},\n    \"skinTempC\": {skin},\n    \"steps\": {}\n  }},\n  \"sleepNights\": [\n",
        json_string(&health.source),
        health.raw_frame_count,
        health.raw_applied,
        opt(health.latest_hr),
        opt(health.latest_hrv),
        opt(health.latest_spo2),
        opt(health.latest_steps)
    );
    for (i, night) in sleep_nights.iter().enumerate() {
        out.push_str(&format!(
            "    {{\"date\": {}, \"score\": {}, \"totalMin\": {}, \"deepMin\": {}, \"remMin\": {}, \"lightMin\": {}, \"wakeMin\": {}, \"hrAvg\": {}, \"hrvAvg\": {}, \"tempAvgC\": {}}}{}\n",
            json_string(&night.date),
            int(night.score),
            int(night.total_min),
            int(night.deep_min),
            int(night.rem_min),
            int(night.light_min),
            int(night.wake_min),
            int(night.hr_avg),
            int(night.hrv_avg),
            fixed(night.temp_avg, 1)?,
            if i + 1 < sleep_nights.len() { "," } else { "" },
        ));
    }
    out.push_str("  ],\n  \"sportSessions\": [\n");
    for (i, sport) in health.sport_sessions.iter().enumerate() {
        if i > 0 {
            out.push_str(",\n")
        };
        out.push_str(&format!("    {{\"startedAt\": {}, \"type\": {}, \"durationSec\": {}, \"distanceM\": {}, \"calories\": {}, \"avgHr\": {}, \"state\": {}}}",json_string(&sport.started_at),json_string(&sport.sport_type),int(sport.duration_sec),int(sport.distance_m),opt(sport.calories),opt(sport.avg_hr),json_string(&sport.state)));
    }
    if !health.sport_sessions.is_empty() {
        out.push('\n')
    }
    out.push_str("  ],\n");
    for (idx, (name, points, integer)) in [
        ("heartRateSeries", &health.hr_series, true),
        ("hrvSeries", &health.hrv_series, true),
        ("spo2Series", &health.spo2_series, false),
        ("skinTempSeries", &health.skin_temp_series, false),
    ]
    .into_iter()
    .enumerate()
    {
        out.push_str(&format!("  \"{name}\": ["));
        for (i, p) in points.iter().enumerate() {
            if i > 0 {
                out.push_str(", ")
            };
            let value = if integer {
                jvm_int(p.value).to_string()
            } else {
                fixed2(p.value)?
            };
            out.push_str(&format!(
                "{{\"at\": {}, \"value\": {value}}}",
                json_string(&p.at)
            ));
        }
        out.push(']');
        if idx < 3 {
            out.push(',')
        }
        out.push('\n');
    }
    out.push_str("}\n");
    Ok(out)
}
fn append_value(values: &mut Vec<GoMoreValue>, key: &str, value: i64) {
    if let Some(existing) = values.iter_mut().find(|v| v.key == key) {
        existing.value = value
    } else {
        values.push(GoMoreValue {
            key: key.into(),
            value,
        })
    }
}
fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}
fn read_i16(data: &[u8], offset: usize) -> i64 {
    i16::from_le_bytes([data[offset], data[offset + 1]]) as i64
}
fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}
fn read_i32(data: &[u8], offset: usize) -> i64 {
    i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as i64
}
type PeriodPoints = (usize, i64, Option<(i64, i64)>);
fn period_points(payload: &[u8], start: usize, wide: bool) -> Option<PeriodPoints> {
    if start.checked_add(2)? > payload.len() {
        return None;
    }
    let count = usize::from(read_u16(payload, start));
    let size = if wide { 6 } else { 5 };
    let end = start
        .checked_add(2)?
        .checked_add(count.checked_mul(size)?)?;
    if end > payload.len() {
        return None;
    }
    let latest = (count > 0).then(|| {
        let offset = start + 2 + (count - 1) * size;
        (
            read_u32(payload, offset) as i64,
            if wide {
                read_i16(payload, offset + 4)
            } else {
                payload[offset + 4] as i64
            },
        )
    });
    Some((end, count as i64, latest))
}
fn sleep_values(payload: &[u8]) -> Option<(Vec<GoMoreValue>, String)> {
    if payload.len() < 32 {
        return None;
    }
    let count = usize::from(read_u16(payload, 30));
    let mut values = Vec::new();
    for (key, value) in [
        ("sleepType", payload[0] as i64),
        ("efficiency", payload[1] as i64),
        ("score", payload[2] as i64),
        ("endReason", payload[3] as i64),
        ("sleepBodyTempRaw", read_u16(payload, 8) as i64),
        ("sleepTimezone", read_i16(payload, 10)),
        ("startTs", read_u32(payload, 12) as i64),
        ("endTs", read_u32(payload, 16) as i64),
        ("totalTime", read_u16(payload, 20) as i64),
        ("wakeTime", read_u16(payload, 22) as i64),
        ("remTime", read_u16(payload, 24) as i64),
        ("lightTime", read_u16(payload, 26) as i64),
        ("deepTime", read_u16(payload, 28) as i64),
        ("stageCount", count as i64),
    ] {
        append_value(&mut values, key, value);
    }
    let mut base = 32;
    if payload.len() >= 32 + count * 3 {
        base = 32 + count * 3;
        let mut stages = [0i64; 4];
        for i in 0..count {
            let index = 32 + i * 3;
            let kind = payload[index] as usize;
            if kind < 4 {
                stages[kind] += i64::from(read_u16(payload, index + 1));
            }
        }
        for (key, value) in [
            "stageAwakeHalfMin",
            "stageRemHalfMin",
            "stageLightHalfMin",
            "stageDeepHalfMin",
        ]
        .into_iter()
        .zip(stages)
        {
            append_value(&mut values, key, value);
        }
    }
    if payload.len() >= base + 4 {
        append_value(&mut values, "sleepField97", read_u32(payload, base) as i64);
    }
    if payload.len() > base + 4
        && let Some((end, count, last)) = period_points(payload, base + 4, false)
    {
        append_value(&mut values, "sleepHrCount", count);
        if let Some((time, value)) = last {
            append_value(&mut values, "sleepHrLatestTs", time);
            append_value(&mut values, "sleepHrLatestValue", value);
        }
        if let Some((end, count, last)) = period_points(payload, end, true) {
            append_value(&mut values, "sleepHrvCount", count);
            if let Some((time, value)) = last {
                append_value(&mut values, "sleepHrvLatestTs", time);
                append_value(&mut values, "sleepHrvLatestValue", value);
            }
            if let Some((_, count, last)) = period_points(payload, end, false) {
                append_value(&mut values, "sleepSpo2Count", count);
                if let Some((time, value)) = last {
                    append_value(&mut values, "sleepSpo2LatestTs", time);
                    append_value(&mut values, "sleepSpo2LatestValue", value);
                }
            }
        }
    }
    let suffix = format!(
        " score={} total={} stages={count}",
        payload[2],
        read_u16(payload, 20)
    );
    Some((values, suffix))
}
fn parse_daily_common(payload: &[u8], wide: bool, latest: bool) -> Option<Vec<GoMoreValue>> {
    if payload.len() < 7 {
        return None;
    }
    let count = payload[0] as usize;
    let mut position = 7;
    let mut result = vec![];
    append_value(&mut result, "itemCount", count as i64);
    append_value(&mut result, "timezone", read_i16(payload, 1));
    append_value(&mut result, "baseSec", read_i32(payload, 3));
    if latest {
        position = if wide { 13 } else { 12 };
        if payload.len() < position {
            return None;
        }
        append_value(&mut result, "latestValue", read_i32(payload, 7));
        append_value(
            &mut result,
            "latestExtra",
            if wide {
                read_u16(payload, 11) as i64
            } else {
                payload[11] as i64
            },
        );
    }
    let size = if wide { 7 } else { 4 };
    let end = position.checked_add(count.checked_mul(size)?)?;
    if end > payload.len() || matches!(payload.len() - end, 1..=3) {
        return None;
    }
    let mut low = None;
    let mut high = None;
    for i in 0..count {
        let at = position + i * size;
        let max = if wide {
            read_i16(payload, at + 3)
        } else {
            payload[at + 2] as i64
        };
        let min = if wide {
            read_i16(payload, at + 5)
        } else {
            payload[at + 3] as i64
        };
        low = Some(low.map_or(min, |v: i64| v.min(min)));
        high = Some(high.map_or(max, |v: i64| v.max(max)));
    }
    if let Some(v) = low {
        append_value(&mut result, "dailyMin", v)
    }
    if let Some(v) = high {
        append_value(&mut result, "dailyMax", v)
    }
    Some(result)
}
/// Parse an R1 health/sport wire packet with the source feature's documented layouts.
/// Non-health packets are returned as protocol summaries; ACKs never become observations.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_frame_from_wire(
    data: Vec<u8>,
    epoch_ms: i64,
    offset_minutes: i32,
) -> Result<GoMoreFrame> {
    use even_protocol::r1::{frame, health};
    let packet = frame::decode_observed(&data).map_err(|e| SdkError::Protocol {
        detail: e.to_string(),
    })?;
    let base = if matches!(packet.module, 0 | 1 | 2 | 3 | 0x7f) {
        health::parse(&data, false).map_err(|e| SdkError::Protocol {
            detail: e.to_string(),
        })?
    } else {
        health::HealthSummary {
            metric: "unknown".into(),
            summary: format!(
                "unknown module={} cmd={} sub={} {}B",
                packet.module,
                packet.cmd,
                packet.sub,
                packet.payload.len()
            ),
            values: Default::default(),
        }
    };
    let mut values = Vec::new();
    for key in [
        "duration",
        "distance",
        "calories",
        "stateCode",
        "resultType",
    ] {
        if let Some(v) = base.values.get(key) {
            append_value(&mut values, key, *v as i64)
        }
    }
    let mut suffix = String::new();
    let payload = &packet.payload;
    if !packet.ack() && packet.module == 2 {
        if packet.cmd == 5 && packet.sub == 1 && payload.len() >= 7 {
            let count = payload[0] as usize;
            if payload.len() >= 7 + count * 7 {
                let (mut steps, mut active, mut total) = (0i64, 0i64, 0i64);
                for i in 0..count {
                    let p = 7 + i * 7;
                    steps += read_i16(payload, p + 1);
                    active += read_i16(payload, p + 3);
                    total += read_i16(payload, p + 5);
                }
                for (k, v) in [
                    ("itemCount", count as i64),
                    ("timezone", read_i16(payload, 1)),
                    ("baseSec", read_i32(payload, 3)),
                    ("steps", steps),
                    ("actKcal", active),
                    ("allKcal", total),
                ] {
                    append_value(&mut values, k, v)
                }
                suffix = format!(" items={count} steps={steps}");
            }
        } else if packet.cmd == 6 && packet.sub == 1 {
            if let Some((fields, text)) = sleep_values(payload) {
                for value in fields {
                    append_value(&mut values, &value.key, value.value);
                }
                suffix = text;
            }
        } else if packet.cmd == 5 && packet.sub == 2 && payload.len() >= 12 {
            let steps = read_i32(payload, 6);
            let calories = read_i16(payload, 10);
            for (k, v) in [
                ("allDayTimezone", read_i16(payload, 0)),
                ("allDayTimestampSec", read_i32(payload, 2)),
                ("allDaySteps", steps),
                ("allDayCalories", calories),
            ] {
                append_value(&mut values, k, v)
            }
            suffix = format!(" steps={steps} kcal={calories}");
        } else if (1..=4).contains(&packet.cmd) && packet.sub == 2 && payload.len() >= 8 {
            let v = if payload.len() >= 10 {
                read_i16(payload, 7)
            } else {
                payload[7] as i64
            };
            for (k, n) in [
                ("pointTimezone", read_i16(payload, 0)),
                ("pointTimestampSec", read_i32(payload, 2)),
                ("pointState", payload[6] as i64),
                ("pointValue", v),
            ] {
                append_value(&mut values, k, n)
            }
            let key = match packet.cmd {
                1 => "bpm",
                2 => "spo2",
                3 => "temperature",
                _ => "hrv",
            };
            append_value(&mut values, key, v);
            suffix = format!(" point={v}");
        } else if (1..=4).contains(&packet.cmd) && packet.sub == 1 {
            let parsed = parse_daily_common(payload, packet.cmd == 4, true)
                .or_else(|| parse_daily_common(payload, packet.cmd == 4, false));
            if let Some(fields) = parsed {
                for v in fields {
                    append_value(&mut values, &v.key, v.value)
                }
                suffix = format!(" items={}", payload[0]);
            }
        }
    }
    let (y, m, d, h, min) = local_parts(epoch_ms, offset_minutes);
    let seconds = (i128::from(epoch_ms) + i128::from(offset_minutes) * 60_000)
        .div_euclid(1000)
        .rem_euclid(60);
    let summary = if packet.ack() {
        values.clear();
        format!("ACK {}", base.summary)
    } else {
        format!("{}{suffix}", base.summary)
    };
    Ok(GoMoreFrame {
        epoch_ms,
        module_wire: packet.module as i32,
        cmd_wire: packet.cmd as i32,
        sub_wire: packet.sub as i32,
        status: packet.status as i32,
        metric: base.metric,
        time: format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{seconds:02}"),
        summary,
        values,
        hex: packet.payload.iter().map(|v| format!("{v:02X}")).collect(),
    })
}
/// Built-in demo values with any supplied frames merged in. The source label
/// always marks the result as synthetic.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_synthetic_demo(
    now_sec: i64,
    seed: String,
    frames: Vec<GoMoreFrame>,
    offset_minutes: i32,
) -> GoMoreSyntheticDemo {
    let seed = if seed.trim().is_empty() {
        OFFLINE_SEED
    } else {
        &seed
    };
    let hash = seed
        .encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32));
    let stable = |salt: i32, range: i32| -> i64 {
        let h = hash.wrapping_mul(31).wrapping_add(salt.wrapping_mul(17));
        i64::from(((h ^ ((h as u32 >> 16) as i32)) & i32::MAX) % range)
    };
    let epoch = |sec: i64| sec.saturating_mul(1000);
    let sleep_nights: Vec<_> = (0..=6)
        .rev()
        .map(|days| {
            let (y, m, d, _, _) = local_parts(
                epoch(now_sec.saturating_sub(i64::from(days) * 86400)),
                offset_minutes,
            );
            let deep_min = 68 + stable(days * 7 + 1, 34);
            let rem_min = 82 + stable(days * 7 + 2, 36);
            let light_min = 225 + stable(days * 7 + 3, 56);
            let wake_min = 8 + stable(days * 7 + 4, 17);
            GoMoreSleepNight {
                date: format!("{y:04}-{m:02}-{d:02}"),
                score: (72 + stable(days * 7 + 5, 20)).min(96),
                total_min: deep_min + rem_min + light_min + wake_min,
                deep_min,
                rem_min,
                light_min,
                wake_min,
                hr_avg: 57 + stable(days * 7 + 6, 8),
                hrv_avg: 42 + stable(days * 7 + 7, 17),
                temp_avg: (361 + stable(days * 7 + 8, 7)) as f64 / 10.0,
            }
        })
        .collect();

    const UNITS: [&str; 4] = ["bpm", "ms", "%", "°C"];
    let point = |series: usize, at: &str, value: f64| GoMorePoint {
        at: at.into(),
        value,
        unit: UNITS[series].into(),
    };
    let mut series: [Vec<(i64, GoMorePoint)>; 4] = Default::default();
    for i in 0..12 {
        let t = epoch(now_sec.saturating_sub(i64::from(11 - i) * 1800));
        let at = format_local_time(t, offset_minutes);
        let wobble = (stable(i * 13 + 1, 9) - 4) as f64 / 2.0;
        let values = [
            62.0 + wobble * 6.0 + f64::from(i % 3),
            (48.0 + wobble * 4.0).max(28.0),
            (97.4 + wobble * 0.4).clamp(94.0, 99.8),
            36.3 + wobble * 0.2,
        ];
        for (index, value) in values.into_iter().enumerate() {
            series[index].push((t, point(index, &at, value)));
        }
    }
    let sport =
        |ago: i64, sport_type: &str, duration_sec, distance_m, calories, avg_hr| GoMoreSport {
            started_at: format_local_time(epoch(now_sec.saturating_sub(ago)), offset_minutes),
            sport_type: sport_type.into(),
            duration_sec,
            distance_m,
            calories: Some(calories),
            avg_hr: Some(avg_hr),
            state: "Local data".into(),
        };
    let mut sport_sessions = vec![
        sport(7200, "Running", 1820, 5200, 310, 142),
        sport(26 * 3600, "Walking", 2400, 3100, 160, 104),
    ];

    let mut ordered: Vec<_> = frames.iter().rev().take(200).collect();
    ordered.reverse();
    let fallback = epoch(now_sec);
    ordered.sort_by_key(|f| if f.epoch_ms > 0 { f.epoch_ms } else { fallback });
    let mut last: [Option<i64>; 4] = [None; 4];
    let mut raw_applied = 0u32;
    let mut raw_sport = Vec::new();
    for f in ordered {
        if f.status & 1 != 0 {
            continue;
        }
        let t = if f.epoch_ms > 0 && f.epoch_ms <= 9_007_199_254_740_991 {
            f.epoch_ms
        } else {
            fallback
        };
        let at = format_local_time(t, offset_minutes);
        let mut used = false;
        for (i, key) in ["bpm", "hrv", "spo2", "temperature"].iter().enumerate() {
            if let Some(v) = frame_value(f, key) {
                last[i] = Some(v);
                let value = if i == 3 { v as f64 / 100.0 } else { v as f64 };
                series[i].push((t, point(i, &at, value)));
                used = true;
            }
        }
        let duration = frame_value(f, "duration");
        let distance = frame_value(f, "distance");
        if f.metric == "sportRunData" && (duration.is_some() || distance.is_some()) {
            raw_sport.push(GoMoreSport {
                started_at: at,
                sport_type: "Sport (RAW)".into(),
                duration_sec: duration.unwrap_or(0),
                distance_m: distance.unwrap_or(0),
                calories: Some(frame_value(f, "calories").unwrap_or(0)),
                avg_hr: Some(last[0].unwrap_or(0)),
                state: "RAW".into(),
            });
            used = true;
        }
        if used {
            raw_applied += 1;
        }
    }
    let skip = raw_sport.len().saturating_sub(5);
    sport_sessions.extend(raw_sport.into_iter().skip(skip));
    let [hr_series, hrv_series, spo2_series, skin_temp_series] = series.map(|mut list| {
        list.sort_by_key(|(t, _)| *t);
        let n = list.len().saturating_sub(24);
        list.drain(..n);
        list.into_iter().map(|(_, point)| point).collect::<Vec<_>>()
    });
    let newest = |points: &[GoMorePoint]| points.last().map_or(0.0, |point| point.value);
    let mut summary = format!(
        "{SYNTHETIC_SOURCE} · Sleep {} nights · Sport {} sessions · Series {}/{}/{}/{}pt",
        sleep_nights.len(),
        sport_sessions.len(),
        hr_series.len(),
        hrv_series.len(),
        spo2_series.len(),
        skin_temp_series.len()
    );
    if !frames.is_empty() {
        summary.push_str(&format!(" · RAW {raw_applied} of {} applied", frames.len()));
    }
    GoMoreSyntheticDemo {
        health: GoMoreObservedHealth {
            source: SYNTHETIC_SOURCE.into(),
            latest_hr: Some(last[0].unwrap_or(newest(&hr_series) as i64)),
            latest_hrv: Some(last[1].unwrap_or(newest(&hrv_series) as i64)),
            latest_spo2: Some(last[2].unwrap_or(newest(&spo2_series) as i64)),
            latest_temp_raw: Some(
                last[3].unwrap_or((newest(&skin_temp_series) * 100.0).round() as i64),
            ),
            latest_steps: Some(6000 + stable(99, 3500)),
            sport_sessions,
            hr_series,
            hrv_series,
            spo2_series,
            skin_temp_series,
            raw_frame_count: frames.len().min(u32::MAX as usize) as u32,
            raw_applied,
            summary,
        },
        sleep_nights,
    }
}
const SYNTHETIC_SOURCE: &str = "Synthetic demo · Built-in local data (no GoMore API)";

/// The synthetic demo as ready JSON, marked with `synthetic` and a summary.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn go_more_synthetic_demo_json(
    now_sec: i64,
    seed: String,
    frames: Vec<GoMoreFrame>,
    offset_minutes: i32,
    generated_at_ms: i64,
) -> String {
    let demo = go_more_synthetic_demo(now_sec, seed, frames, offset_minutes);
    let summary = demo.health.summary.clone();
    let ready = go_more_ready_json(demo.health, demo.sleep_nights, generated_at_ms)
        .expect("finite synthetic data");
    let fields = ready.strip_prefix("{\n").expect("ready JSON object");
    format!(
        "{{\n  \"synthetic\": true,\n  \"summary\": {},\n{fields}",
        json_string(&summary)
    )
}
