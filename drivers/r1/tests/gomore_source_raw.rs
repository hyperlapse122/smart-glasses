// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

//! Original GoMore RAW persistence and int64 TSV vectors through the public SDK.
use r1_health::gomore::{GoMoreFrame, GoMoreRawStore, GoMoreValue, go_more_parse_frame};
fn frame(epoch_ms: i64) -> GoMoreFrame {
    GoMoreFrame {
        time: "12:34:56.789".into(),
        metric: "heartRate\nX".into(),
        summary: "heartRate/sub bpm=77\ttab\nline".into(),
        hex: "AA BB CC".into(),
        values: vec![GoMoreValue {
            key: "bpm".into(),
            value: 77,
        }],
        epoch_ms,
        module_wire: 2,
        cmd_wire: 1,
        sub_wire: 2,
        status: 3,
    }
}
#[test]
fn restored_count_is_available_before_load_and_ignores_invalid_rows() {
    let original = GoMoreRawStore::new(String::new());
    original.append(frame(1)).unwrap();
    original.append(frame(2)).unwrap();
    let restored = GoMoreRawStore::new(format!("bad row\n{}", original.raw_tsv().unwrap()));
    assert_eq!(restored.count().unwrap(), 2);
    assert_eq!(restored.load(1).unwrap().len(), 1);
    assert_eq!(restored.count().unwrap(), 2);
    restored.append(frame(3)).unwrap();
    assert_eq!(restored.count().unwrap(), 3);
    restored.clear().unwrap();
    assert_eq!(restored.count().unwrap(), 0);
}
#[test]
fn source_raw_store_survives_reopen_sanitizes_exports_and_clears() {
    let first = GoMoreRawStore::new("".into());
    assert!(first.load(200).unwrap().is_empty());
    first.append(frame(123456)).unwrap();
    assert_eq!(first.count().unwrap(), 1);
    let reopened = GoMoreRawStore::new(first.raw_tsv().unwrap());
    let parsed = reopened.load(200).unwrap();
    assert_eq!(parsed.len(), 1);
    let f = &parsed[0];
    assert_eq!(f.metric, "heartRate X");
    assert_eq!(f.epoch_ms, 123456);
    assert_eq!(f.module_wire, 2);
    assert_eq!(f.status, 3);
    assert_eq!(f.hex, "AA BB CC");
    assert_eq!(f.values[0].value, 77);
    assert!(!f.summary.contains(['\t', '\n']));
    let exported = reopened.export_text().unwrap().unwrap();
    assert!(exported.contains("# GoMore local RAW export"));
    assert!(exported.contains("AA BB CC"));
    assert!(!reopened.raw_tsv().unwrap().is_empty());
    reopened.clear().unwrap();
    assert_eq!(reopened.count().unwrap(), 0);
    assert!(reopened.load(200).unwrap().is_empty());
    assert!(reopened.export_tsv().unwrap().is_none());
    assert!(reopened.export_text().unwrap().is_none());
    assert!(
        GoMoreRawStore::new("".into())
            .export_text()
            .unwrap()
            .is_none()
    );
}
#[test]
fn source_full_int64_timestamps_are_preserved_without_json_number_rounding() {
    let s = GoMoreRawStore::new("".into());
    let values = [i64::MAX, i64::MIN, 9007199254740993, 9007199254740992];
    for n in values {
        s.append(frame(n)).unwrap();
    }
    let raw = s.raw_tsv().unwrap();
    assert!(raw.contains("9223372036854775807"));
    assert!(raw.contains("-9223372036854775808"));
    let reopened = GoMoreRawStore::new(raw);
    assert_eq!(
        reopened
            .load(200)
            .unwrap()
            .iter()
            .map(|f| f.epoch_ms)
            .collect::<Vec<_>>(),
        values
    );
    assert!(
        reopened
            .export_text()
            .unwrap()
            .unwrap()
            .contains("9007199254740993")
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
    assert_eq!(
        go_more_parse_frame(
            "9007199254740993\t2\t1\t2\t0\theartRate\t12:00\tsum\tbpm=91\t5b".into()
        )
        .unwrap()
        .epoch_ms,
        9007199254740993
    );
}

#[test]
fn observed_values_preserve_missing_measurements_and_order_by_sensor_time() {
    use r1_health::gomore::{go_more_observed_health, go_more_observed_ready_json};
    let mut sport = frame(1_800_000_000_000);
    sport.metric = "sportRunData".into();
    sport.values = vec![
        GoMoreValue {
            key: "duration".into(),
            value: 600,
        },
        GoMoreValue {
            key: "distance".into(),
            value: 1200,
        },
    ];
    sport.status = 0;
    let health = go_more_observed_health(1_800_000_000, vec![sport.clone()], 0, String::new());
    assert!(health.hr_series.is_empty());
    assert_eq!(health.latest_hr, None);
    assert_eq!(health.latest_steps, None);
    assert_eq!(health.sport_sessions.len(), 1);
    assert_eq!(health.sport_sessions[0].calories, None);
    assert_eq!(health.sport_sessions[0].avg_hr, None);
    let out: serde_json::Value =
        serde_json::from_str(&go_more_observed_ready_json(health, 1_800_000_000_000).unwrap())
            .unwrap();
    assert_eq!(out["source"], "R1 observed frames");
    assert!(out["latest"]["heartRateBpm"].is_null());
    assert!(out["sportSessions"][0]["calories"].is_null());
    assert!(out["sportSessions"][0]["avgHr"].is_null());
    assert!(out["sleepNights"].as_array().unwrap().is_empty());
    let mut hr = frame(1_799_999_999_000);
    hr.metric = "heartRate".into();
    hr.status = 0;
    hr.values = vec![GoMoreValue {
        key: "bpm".into(),
        value: 88,
    }];
    let observed = go_more_observed_health(
        1_800_000_000,
        vec![hr.clone(), sport.clone()],
        0,
        String::new(),
    );
    assert_eq!(observed.latest_hr, Some(88));
    assert_eq!(observed.sport_sessions[0].avg_hr, None);
    let mut older = hr.clone();
    older.epoch_ms = 1_800_000_010_000;
    older.values = vec![
        GoMoreValue {
            key: "bpm".into(),
            value: 55,
        },
        GoMoreValue {
            key: "pointTimestampSec".into(),
            value: 1_799_999_900,
        },
    ];
    let mut newer = hr;
    newer.epoch_ms = 1_800_000_000_000;
    newer.values = vec![
        GoMoreValue {
            key: "bpm".into(),
            value: 70,
        },
        GoMoreValue {
            key: "pointTimestampSec".into(),
            value: 1_799_999_950,
        },
    ];
    let history = go_more_observed_health(1_800_000_010, vec![older, newer], 0, String::new());
    assert_eq!(history.latest_hr, Some(70));
    assert_eq!(
        history
            .hr_series
            .iter()
            .map(|p| p.value)
            .collect::<Vec<_>>(),
        vec![55.0, 70.0]
    );
    assert_eq!(history.hr_series[0].at, "01-15 07:58");
    sport.values.push(GoMoreValue {
        key: "calories".into(),
        value: 0,
    });
    let observed = go_more_observed_health(1_800_000_000, vec![sport], 0, String::new());
    assert_eq!(observed.sport_sessions[0].calories, Some(0));
}
#[test]
fn ready_json_escapes_control_characters_and_rejects_non_finite_decimals() {
    use r1_health::gomore::{GoMorePoint, go_more_observed_health, go_more_observed_ready_json};
    let mut health = go_more_observed_health(1_800_000_000, vec![], 0, "source\t\u{1}".into());
    let json = go_more_observed_ready_json(health.clone(), 123).unwrap();
    assert!(json.contains("source\\t\\u0001"));
    assert!(!json.contains('\t'));
    assert!(!json.contains('\u{1}'));
    health.skin_temp_series.push(GoMorePoint {
        at: "rounding".into(),
        unit: "°C".into(),
        value: 1.005,
    });
    assert!(
        go_more_observed_ready_json(health.clone(), 123)
            .unwrap()
            .contains("\"value\": 1.01")
    );
    health.skin_temp_series.push(GoMorePoint {
        at: "now".into(),
        unit: "°C".into(),
        value: f64::NAN,
    });
    assert!(go_more_observed_ready_json(health, 123).is_err());
}

#[test]
fn observed_ready_json_formats_jvm_integer_and_decimal_boundaries() {
    use r1_health::gomore::{GoMorePoint, go_more_observed_health, go_more_observed_ready_json};
    let mut health = go_more_observed_health(1_800_000_000, vec![], 0, "source".into());
    for value in [36.15, -36.15, 2.675, -2.675] {
        health.skin_temp_series.push(GoMorePoint {
            at: "temp".into(),
            unit: "C".into(),
            value,
        });
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 12.9] {
        health.hr_series.push(GoMorePoint {
            at: "hr".into(),
            unit: "bpm".into(),
            value,
        });
    }
    let output = go_more_observed_ready_json(health, 123).unwrap();
    for value in [
        "36.15",
        "-36.15",
        "2.68",
        "-2.68",
        "0",
        "2147483647",
        "-2147483648",
        "12",
    ] {
        assert!(
            output.contains(&format!("\"value\": {value}")),
            "missing {value}"
        );
    }
    assert!(!output.contains("NaN"));
    assert!(!output.contains("Infinity"));
}
