//! Explicit synthetic GoMore demo based on pinned original vectors.
use even_sdk::gomore::{
    GoMoreFrame, GoMoreValue, go_more_observed_health, go_more_observed_ready_json,
    go_more_ready_json, go_more_synthetic_demo, go_more_synthetic_demo_json,
};
use serde_json::{Value, json};
fn demo(now: i64, frames: Vec<GoMoreFrame>, offset: i32) -> Value {
    serde_json::from_str(&go_more_synthetic_demo_json(
        now,
        "offline-r1".into(),
        frames,
        offset,
        now * 1000,
    ))
    .unwrap()
}
fn f(epoch: i64, metric: &str, values: &[(&str, i64)], status: i32) -> GoMoreFrame {
    GoMoreFrame {
        epoch_ms: epoch,
        module_wire: 2,
        cmd_wire: 1,
        sub_wire: 2,
        status,
        metric: metric.into(),
        time: String::new(),
        summary: String::new(),
        hex: String::new(),
        values: values
            .iter()
            .map(|(k, v)| GoMoreValue {
                key: (*k).into(),
                value: *v,
            })
            .collect(),
    }
}
#[test]
fn source_offline_demo_is_explicit_deterministic_and_usable() {
    let h = demo(1_800_000_000, vec![], 0);
    assert_eq!(h, demo(1_800_000_000, vec![], 0));
    assert_eq!(h["synthetic"], true);
    assert_eq!(h["sleepNights"].as_array().unwrap().len(), 7);
    assert_eq!(h["sportSessions"].as_array().unwrap().len(), 2);
    for k in [
        "heartRateSeries",
        "hrvSeries",
        "spo2Series",
        "skinTempSeries",
    ] {
        assert_eq!(h[k].as_array().unwrap().len(), 12);
    }
    for (k, low, high) in [
        ("heartRateBpm", 30, 220),
        ("spo2Percent", 94, 100),
        ("hrvMs", 20, 120),
    ] {
        let v = h["latest"][k].as_i64().unwrap();
        assert!((low..=high).contains(&v));
    }
    assert!((35.0..=38.0).contains(&h["latest"]["skinTempC"].as_f64().unwrap()));
    assert!(h["latest"]["steps"].as_i64().unwrap() > 0);
    assert!(
        h["sleepNights"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| (70..=96).contains(&n["score"].as_i64().unwrap())
                && n["totalMin"].as_i64().unwrap() > 300)
    );
    assert!(h["summary"].as_str().unwrap().contains("Synthetic demo"));
    assert!(h["summary"].as_str().unwrap().contains("no GoMore API"));
}
#[test]
fn source_raw_merges_measurements_but_not_ack() {
    let t = 1_800_000_000_000;
    let frames = vec![
        f(t - 60000, "heartRate", &[("bpm", 61)], 0),
        f(t, "heartRate", &[("bpm", 88)], 0),
        f(t + 1, "spo2", &[("spo2", 99)], 0),
        f(t + 2, "hrv", &[("hrv", 52)], 0),
        f(t + 3, "temperature", &[("temperature", 3720)], 0),
        f(t + 4, "heartRate", &[("bpm", 200)], 1),
        f(
            t + 5,
            "sportRunData",
            &[("duration", 600), ("distance", 1200), ("calories", 50)],
            0,
        ),
    ];
    let h = demo(1_800_000_000, frames, 0);
    assert_eq!(h["rawFrameCount"], 7);
    assert_eq!(h["rawApplied"], 6);
    assert_eq!(
        h["latest"],
        json!({"heartRateBpm":88,"hrvMs":52,"spo2Percent":99,"skinTempC":37.2,"steps":h["latest"]["steps"]})
    );
    assert_eq!(
        h["heartRateSeries"].as_array().unwrap().last().unwrap()["value"].as_f64(),
        Some(88.0)
    );
    assert_eq!(
        h["skinTempSeries"].as_array().unwrap().last().unwrap()["value"],
        37.2
    );
    let points = h["heartRateSeries"].as_array().unwrap();
    assert!(
        points
            .windows(2)
            .all(|p| p[0]["at"].as_str() <= p[1]["at"].as_str())
    );
    assert!(
        h["sportSessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["type"] == "Sport (RAW)" && s["distanceM"] == 1200)
    );
    assert!(
        h["summary"]
            .as_str()
            .unwrap()
            .contains("RAW 6 of 7 applied")
    );
}
#[test]
fn source_offsets_control_demo_dates_and_sport_times() {
    let now = 1734552000;
    let utc = demo(now, vec![], 0);
    let seoul = demo(now, vec![], 540);
    assert_eq!(utc["sleepNights"][6]["date"], "2024-12-18");
    assert_eq!(seoul["sleepNights"][6]["date"], "2024-12-19");
    assert_eq!(utc["sportSessions"][0]["startedAt"], "12-18 18:00");
    assert_eq!(seoul["sportSessions"][0]["startedAt"], "12-19 03:00");
    let ny = demo(1734487200, vec![], -300);
    assert_eq!(ny["sleepNights"][6]["date"], "2024-12-17");
    assert_eq!(ny["sportSessions"][0]["startedAt"], "12-17 19:00");
}

#[test]
fn source_series_order_is_by_epoch_across_year_boundary() {
    let now = 1_735_689_600 + 600;
    let frames = vec![
        f(1_735_689_000_000, "heartRate", &[("bpm", 55)], 0),
        f((now - 300) * 1000, "heartRate", &[("bpm", 77)], 0),
    ];
    let h = demo(now, frames, 0);
    assert_eq!(h["latest"]["heartRateBpm"], 77);
    let points = h["heartRateSeries"].as_array().unwrap();
    let old = points.iter().position(|p| p["value"] == 55).unwrap();
    let new = points.iter().position(|p| p["value"] == 77).unwrap();
    assert!(new > old);
    assert!(
        points
            .windows(2)
            .all(|p| !p[1]["at"].as_str().unwrap().contains("12-31")
                || !p[0]["at"].as_str().unwrap().contains("01-01"))
    );
}

#[test]
fn source_wire_temperature_scale_merges_into_demo() {
    let wire = even_emulator_core::r1::frame::encode_v2(2, 3, 1, &[0x70, 0x0e], 21, 0, "firmware")
        .unwrap();
    // This original vector explicitly tests the heuristic parser, not the
    // strict observed-wire helper used for measurements.
    let parsed = even_emulator_core::r1::health::parse(&wire, true).unwrap();
    assert_eq!(parsed.values["temperature"], 3696);
    let frame = f(
        1_800_000_000_000,
        &parsed.metric,
        &[("temperature", parsed.values["temperature"] as i64)],
        0,
    );
    let health = demo(1_800_000_000, vec![frame], 0);
    assert_eq!(health["latest"]["skinTempC"], 36.96);
    assert_eq!(
        health["skinTempSeries"].as_array().unwrap().last().unwrap()["value"],
        36.96
    );
}

#[test]
fn legacy_bigint_epochs_keep_raw_values_without_unsafe_date_conversion() {
    let now = 1_800_000_000;
    let frames = vec![
        f(i64::MAX, "heartRate", &[("bpm", 77)], 0),
        f(
            9_007_199_254_740_993,
            "temperature",
            &[("temperature", 3696)],
            0,
        ),
    ];
    let h = demo(now, frames, 0);
    assert_eq!(h["rawFrameCount"], 2);
    assert_eq!(h["rawApplied"], 2);
    assert_eq!(h["latest"]["heartRateBpm"], 77);
    assert_eq!(h["latest"]["skinTempC"], 36.96);
    assert!(
        h["heartRateSeries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["value"] == 77)
    );
    assert_eq!(
        h["skinTempSeries"].as_array().unwrap().last().unwrap()["value"],
        36.96
    );
}

#[test]
fn source_fixed_seed_ready_json_has_same_data_and_explicit_demo_label() {
    let frames = vec![
        f(1_764_999_900_000, "heartRate", &[("bpm", 91)], 0),
        f(
            1_764_999_960_000,
            "temperature",
            &[("temperature", 3682)],
            0,
        ),
        f(1_764_999_961_000, "heartRate", &[("bpm", 200)], 1),
        f(
            1_764_999_990_000,
            "sportRunData",
            &[("duration", 480), ("distance", 2100), ("calories", 140)],
            0,
        ),
    ];
    let raw = go_more_synthetic_demo_json(
        1_765_000_000,
        "ring-7f3a".into(),
        frames,
        0,
        1_765_000_123_456,
    );
    let mut actual: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(actual["synthetic"], true);
    assert!(
        actual["source"]
            .as_str()
            .unwrap()
            .contains("Synthetic demo")
    );
    actual.as_object_mut().unwrap().remove("synthetic");
    actual.as_object_mut().unwrap().remove("summary");
    actual["source"] = json!("Built-in local data (no GoMore API)");
    let expected: Value =
        serde_json::from_str(include_str!("fixtures/gomore-ready-source.json")).unwrap();
    assert_eq!(actual, expected);
}

fn ready_json_frames() -> Vec<GoMoreFrame> {
    vec![
        f(1_764_999_900_000, "heartRate", &[("bpm", 91)], 0),
        f(
            1_764_999_960_000,
            "temperature",
            &[("temperature", 3682)],
            0,
        ),
        f(1_764_999_961_000, "heartRate", &[("bpm", 200)], 1),
        f(
            1_764_999_990_000,
            "sportRunData",
            &[("duration", 480), ("distance", 2100), ("calories", 140)],
            0,
        ),
    ]
}

#[test]
fn source_ready_json_matches_the_original_text_exactly() {
    let demo = go_more_synthetic_demo(1_765_000_000, "ring-7f3a".into(), ready_json_frames(), 0);
    let mut health = demo.health;
    assert!(health.source.starts_with("Synthetic demo · "));
    // The native SDK labels the demo. The original label is the remainder.
    health.source = health.source.replacen("Synthetic demo · ", "", 1);
    assert_eq!(
        go_more_ready_json(health, demo.sleep_nights, 1_765_000_123_456).unwrap(),
        include_str!("fixtures/gomore-ready-source.txt")
    );
}

#[test]
fn source_ready_json_repeats_the_demo_values() {
    let demo = go_more_synthetic_demo(1_800_000_000, "offline-r1".into(), vec![], 0);
    let health = demo.health.clone();
    let json = go_more_ready_json(demo.health, demo.sleep_nights, 123_456_789).unwrap();
    for expected in [
        "Built-in local data (no GoMore API)\"".to_owned(),
        "\"generatedAtMs\": 123456789".into(),
        format!("\"heartRateBpm\": {}", health.latest_hr.unwrap()),
        format!("\"hrvMs\": {}", health.latest_hrv.unwrap()),
        format!("\"spo2Percent\": {}", health.latest_spo2.unwrap()),
        format!("\"steps\": {}", health.latest_steps.unwrap()),
        "\"sleepNights\": [".into(),
        "\"sportSessions\": [".into(),
        "\"heartRateSeries\": [".into(),
        "\"skinTempSeries\": [".into(),
    ] {
        assert!(json.contains(&expected), "missing {expected}");
    }
    assert!(!json.contains("hex"));
}

#[test]
fn source_ready_json_escapes_and_rounds_sleep_nights() {
    let demo = go_more_synthetic_demo(1_800_000_000, "offline-r1".into(), vec![], 0);
    let mut night = demo.sleep_nights[0].clone();
    night.date = "d\t\u{8}\u{1}".into();
    let json = go_more_ready_json(demo.health.clone(), vec![night.clone()], 1).unwrap();
    assert!(json.contains("d\\t\\b\\u0001"));
    assert!(!json.contains(['\t', '\u{8}', '\u{1}']));

    let nights = [36.15, -36.15, 2.675, -2.675].map(|temp_avg| {
        let mut night = night.clone();
        night.temp_avg = temp_avg;
        night
    });
    let json = go_more_ready_json(demo.health.clone(), nights.to_vec(), 123).unwrap();
    let rounded: Vec<_> = json
        .lines()
        .filter_map(|line| line.split_once("\"tempAvgC\": ")?.1.split('}').next())
        .collect();
    assert_eq!(rounded, ["36.2", "-36.2", "2.7", "-2.7"]);

    for temp_avg in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        night.temp_avg = temp_avg;
        let error = go_more_ready_json(demo.health.clone(), vec![night.clone()], 123).unwrap_err();
        assert!(error.to_string().contains("non-finite"), "{error}");
    }
}

#[test]
fn synthetic_ready_json_exposes_all_source_metrics_without_raw_hex() {
    let raw =
        go_more_synthetic_demo_json(1_800_000_000, "offline-r1".into(), vec![], 0, 123_456_789);
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["generatedAtMs"], 123_456_789);
    assert_eq!(value["synthetic"], true);
    assert!(
        value["source"]
            .as_str()
            .unwrap()
            .contains("Built-in local data (no GoMore API)")
    );
    for metric in ["heartRateBpm", "hrvMs", "spo2Percent", "steps"] {
        assert!(value["latest"][metric].is_number(), "missing {metric}");
    }
    for series in [
        "sleepNights",
        "sportSessions",
        "heartRateSeries",
        "skinTempSeries",
    ] {
        assert!(value[series].is_array(), "missing {series}");
    }
    assert!(!raw.contains("hex"));
}
#[test]
fn source_ack_with_measurement_changes_demo_output() {
    let frames = vec![
        f(1_764_999_900_000, "heartRate", &[("bpm", 91)], 0),
        f(
            1_764_999_960_000,
            "temperature",
            &[("temperature", 3682)],
            0,
        ),
        f(1_764_999_961_000, "heartRate", &[("bpm", 200)], 0),
        f(
            1_764_999_990_000,
            "sportRunData",
            &[("duration", 480), ("distance", 2100), ("calories", 140)],
            0,
        ),
    ];
    let raw = go_more_synthetic_demo_json(
        1_765_000_000,
        "ring-7f3a".into(),
        frames,
        0,
        1_765_000_123_456,
    );
    let h: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(h["rawApplied"], 4);
    assert_eq!(h["latest"]["heartRateBpm"], 200);
}

#[test]
fn source_ready_json_leaves_unmeasured_values_unknown() {
    let source = "R1 frames from Renode emulator";
    let generated_at = 1_797_563_045_000;
    let health = go_more_observed_health(generated_at / 1000, vec![], 330, source.into());
    assert_eq!((health.raw_frame_count, health.raw_applied), (0, 0));
    let text = go_more_observed_ready_json(health, generated_at).unwrap();
    assert!(!text.contains("hex"));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["source"], source);
    assert_eq!(json["generatedAtMs"], generated_at);
    for name in ["heartRateBpm", "hrvMs", "spo2Percent", "skinTempC", "steps"] {
        assert_eq!(json["latest"][name], serde_json::Value::Null, "{name}");
    }
    assert_eq!(json["sleepNights"], serde_json::json!([]));
    assert_eq!(json["sportSessions"], serde_json::json!([]));
}
