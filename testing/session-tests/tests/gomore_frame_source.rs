// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

//! Source R1 health-frame parsing vectors through the public Rust SDK.
mod support;

use even_sdk::gomore::{GoMoreFrame, go_more_frame_from_wire};
const EPOCH: i64 = 1_797_563_045_000;
fn parse(cmd: u8, sub: u8, data: &[u8], status: u8) -> GoMoreFrame {
    let frame = support::frame::encode_v2(2, cmd, sub, data, 1, status, "firmware").unwrap();
    go_more_frame_from_wire(frame, EPOCH, 540).unwrap()
}
fn value(f: &GoMoreFrame, key: &str) -> Option<i64> {
    f.values.iter().find(|v| v.key == key).map(|v| v.value)
}
fn i16_at(v: &mut [u8], index: usize, n: i16) {
    v[index..index + 2].copy_from_slice(&n.to_le_bytes());
}
fn i32_at(v: &mut [u8], index: usize, n: i32) {
    v[index..index + 4].copy_from_slice(&n.to_le_bytes());
}
#[test]
fn activity_daily_totals_and_signed_fields() {
    let mut p = vec![0; 21];
    p[0] = 2;
    i16_at(&mut p, 1, 540);
    i32_at(&mut p, 3, 1_700_000_000);
    i16_at(&mut p, 8, 100);
    i16_at(&mut p, 10, 40);
    i16_at(&mut p, 12, 80);
    p[14] = 1;
    i16_at(&mut p, 15, 50);
    i16_at(&mut p, 17, 20);
    i16_at(&mut p, 19, 30);
    let f = parse(5, 1, &p, 0);
    for (k, v) in [
        ("itemCount", 2),
        ("timezone", 540),
        ("baseSec", 1_700_000_000),
        ("steps", 150),
        ("actKcal", 60),
        ("allKcal", 110),
    ] {
        assert_eq!(value(&f, k), Some(v))
    }
    assert!(f.summary.contains("items=2 steps=150"));
    assert_eq!(f.time, "2026-12-18 12:04:05");
    assert_eq!((f.module_wire, f.cmd_wire, f.sub_wire), (2, 5, 1));
}
#[test]
fn narrow_and_wide_daily_common_layouts() {
    let mut p = vec![0; 20];
    p[0] = 2;
    i16_at(&mut p, 1, 540);
    i32_at(&mut p, 3, 1_700_000_000);
    i32_at(&mut p, 7, 1_700_000_120);
    p[11] = 72;
    p[12..16].copy_from_slice(&[0, 60, 80, 50]);
    p[16..20].copy_from_slice(&[1, 70, 90, 40]);
    let f = parse(1, 1, &p, 0);
    for (k, v) in [
        ("itemCount", 2),
        ("latestValue", 1_700_000_120),
        ("latestExtra", 72),
        ("dailyMin", 40),
        ("dailyMax", 90),
    ] {
        assert_eq!(value(&f, k), Some(v))
    }
    assert!(f.summary.contains("items=2"));
    let mut p = vec![0; 20];
    p[0] = 1;
    i16_at(&mut p, 1, -300);
    i32_at(&mut p, 3, 1_700_000_000);
    i32_at(&mut p, 7, 1_700_000_200);
    i16_at(&mut p, 11, 48);
    i16_at(&mut p, 14, 40);
    i16_at(&mut p, 16, 55);
    i16_at(&mut p, 18, -30);
    let f = parse(4, 1, &p, 0);
    for (k, v) in [
        ("itemCount", 1),
        ("timezone", -300),
        ("latestValue", 1_700_000_200),
        ("latestExtra", 48),
        ("dailyMin", -30),
        ("dailyMax", 55),
    ] {
        assert_eq!(value(&f, k), Some(v))
    }
    assert_eq!(value(&f, "hrv"), None);
    assert!(!f.summary.contains("hrv="));
}
#[test]
fn all_day_activity_and_common_daily_min_max() {
    let mut p = vec![0; 12];
    i16_at(&mut p, 0, 540);
    i32_at(&mut p, 2, 1_700_000_000);
    i32_at(&mut p, 6, 12345);
    i16_at(&mut p, 10, 300);
    let f = parse(5, 2, &p, 0);
    for (k, v) in [
        ("allDayTimezone", 540),
        ("allDayTimestampSec", 1_700_000_000),
        ("allDaySteps", 12345),
        ("allDayCalories", 300),
    ] {
        assert_eq!(value(&f, k), Some(v))
    }
    assert!(f.summary.contains("steps=12345 kcal=300"));
    let mut p = vec![0; 20];
    p[0] = 2;
    i32_at(&mut p, 3, 1_700_000_000);
    i32_at(&mut p, 7, 1);
    p[12..16].copy_from_slice(&[0, 1, 10, 0]);
    p[16..20].copy_from_slice(&[1, 2, 20, 0]);
    let f = parse(1, 1, &p, 0);
    assert_eq!(value(&f, "dailyMin"), Some(0));
    assert_eq!(value(&f, "dailyMax"), Some(20));
    assert_eq!(value(&f, "itemCount"), Some(2));
}
#[test]
fn signed_points_include_temperatures_hrv_and_spo2() {
    let mut p = vec![0; 10];
    i16_at(&mut p, 0, -300);
    i32_at(&mut p, 2, 1_700_000_000);
    p[6] = 1;
    i16_at(&mut p, 7, -100);
    let f = parse(3, 2, &p, 0);
    for (k, v) in [
        ("pointTimezone", -300),
        ("pointTimestampSec", 1_700_000_000),
        ("pointState", 1),
        ("pointValue", -100),
        ("temperature", -100),
    ] {
        assert_eq!(value(&f, k), Some(v))
    }
    assert!(f.summary.contains("point=-100"));
    assert_eq!(f.hex, "D4FE00F15365019CFF00");
    i16_at(&mut p, 0, 540);
    i16_at(&mut p, 7, 45);
    let f = parse(4, 2, &p, 0);
    assert_eq!(value(&f, "pointValue"), Some(45));
    assert_eq!(value(&f, "hrv"), Some(45));
    let f = parse(2, 2, &[0x1c, 2, 0, 0, 0, 0, 0, 98], 0);
    assert_eq!(value(&f, "pointValue"), Some(98));
    assert_eq!(value(&f, "spo2"), Some(98));
}
#[test]
fn truncated_payloads_and_ack_are_never_fabricated() {
    let cases: [(u8, u8, Vec<u8>, &str); 6] = [
        (5, 1, vec![5, 1, 2], "steps"),
        (5, 1, vec![5, 0, 0, 0, 0, 0, 0, 1, 2], "itemCount"),
        (1, 1, vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], "itemCount"),
        (6, 1, vec![0; 10], "score"),
        (5, 2, vec![0; 8], "allDaySteps"),
        (1, 2, vec![0; 7], "pointValue"),
    ];
    for (cmd, sub, payload, absent) in cases {
        let f = parse(cmd, sub, &payload, 0);
        assert_eq!(value(&f, absent), None);
        assert_eq!(f.epoch_ms, EPOCH);
    }
    let f = parse(1, 2, &[1, 2, 3], 1);
    assert!(f.summary.starts_with("ACK "));
    assert!(f.values.is_empty());
    assert_eq!(f.hex, "010203");
}
#[test]
fn sleep_stages_and_nested_period_series() {
    let mut p = vec![0u8; 61];
    p[1] = 91;
    p[2] = 80;
    p[3] = 1;
    i16_at(&mut p, 8, 3696);
    i16_at(&mut p, 10, 540);
    i32_at(&mut p, 12, 1_700_000_000);
    i32_at(&mut p, 16, 1_700_025_000);
    i16_at(&mut p, 20, 450);
    i16_at(&mut p, 22, 10);
    i16_at(&mut p, 24, 120);
    i16_at(&mut p, 26, 200);
    i16_at(&mut p, 28, 120);
    i16_at(&mut p, 30, 1);
    p[32] = 3;
    i16_at(&mut p, 33, 120);
    i32_at(&mut p, 35, 42);
    i16_at(&mut p, 39, 1);
    i32_at(&mut p, 41, 101);
    p[45] = 70;
    i16_at(&mut p, 46, 1);
    i32_at(&mut p, 48, 102);
    i16_at(&mut p, 52, 42);
    i16_at(&mut p, 54, 1);
    i32_at(&mut p, 56, 103);
    p[60] = 97;
    let f = parse(6, 1, &p, 0);
    for (k, v) in [
        ("score", 80),
        ("efficiency", 91),
        ("sleepBodyTempRaw", 3696),
        ("sleepTimezone", 540),
        ("startTs", 1_700_000_000),
        ("endTs", 1_700_025_000),
        ("totalTime", 450),
        ("wakeTime", 10),
        ("remTime", 120),
        ("lightTime", 200),
        ("deepTime", 120),
        ("stageCount", 1),
        ("stageDeepHalfMin", 120),
        ("sleepField97", 42),
        ("sleepHrCount", 1),
        ("sleepHrLatestTs", 101),
        ("sleepHrLatestValue", 70),
        ("sleepHrvCount", 1),
        ("sleepHrvLatestTs", 102),
        ("sleepHrvLatestValue", 42),
        ("sleepSpo2Count", 1),
        ("sleepSpo2LatestTs", 103),
        ("sleepSpo2LatestValue", 97),
    ] {
        assert_eq!(value(&f, k), Some(v), "{k}")
    }
    assert!(f.summary.contains("score=80 total=450 stages=1"));
}
#[test]
fn unsigned_sleep_and_signed_point_timestamps() {
    let mut sleep = vec![0; 32];
    sleep[12..16].copy_from_slice(&0x80000001u32.to_le_bytes());
    sleep[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    let f = parse(6, 1, &sleep, 0);
    assert_eq!(value(&f, "startTs"), Some(0x80000001));
    assert_eq!(value(&f, "endTs"), Some(0xffffffff));
    let mut point = vec![0; 8];
    i32_at(&mut point, 2, -1);
    assert_eq!(
        value(&parse(1, 2, &point, 0), "pointTimestampSec"),
        Some(-1)
    );
}
#[test]
fn adversarial_sleep_and_daily_are_bounded_and_keep_hex() {
    let sleep = parse(6, 1, &[0xff; 32], 0);
    assert_eq!(sleep.hex, "FF".repeat(32));
    assert_eq!(value(&sleep, "stageCount"), Some(65535));
    let hr = parse(1, 1, &[0xff; 64], 0);
    assert_eq!(hr.hex.len(), 128);
}
#[test]
fn unknown_module_remains_an_observable_raw_frame() {
    let packet = support::frame::encode_v2(9, 9, 9, &[0xaa, 0xbb], 1, 0, "firmware").unwrap();
    let f = go_more_frame_from_wire(packet, EPOCH, 540).unwrap();
    assert_eq!(f.hex, "AABB");
    assert_eq!((f.module_wire, f.cmd_wire, f.sub_wire), (9, 9, 9));
    assert!(!f.summary.is_empty());
}

#[test]
fn wire_checksums_validate_both_variants() {
    for variant in ["firmware", "app"] {
        let wire = support::frame::encode_v2(2, 1, 2, &[0; 8], 1, 0, variant).unwrap();
        assert!(go_more_frame_from_wire(wire.clone(), EPOCH, 0).is_ok());

        let mut damaged_outer = wire.clone();
        damaged_outer[1] ^= 1;
        let error = go_more_frame_from_wire(damaged_outer, EPOCH, 0).unwrap_err();
        assert!(
            matches!(error, even_sdk::SdkError::Protocol { detail } if detail == "protocol error: outer CRC mismatch")
        );

        let mut damaged_model = wire;
        damaged_model[15] ^= 1;
        support::frame::write_outer_checksum(&mut damaged_model, variant).unwrap();
        let error = go_more_frame_from_wire(damaged_model, EPOCH, 0).unwrap_err();
        assert!(
            matches!(error, even_sdk::SdkError::Protocol { detail } if detail.starts_with("protocol error: model CRC16 mismatch"))
        );
    }
}

#[test]
fn strict_sport_and_vivo_summaries_keep_documented_fields() {
    let data = [0, 0, 0, 0x10, 0x0e, 0, 0, 0x80, 0x0b, 0x40, 0x1f, 0, 0];
    let wire = support::frame::encode_v2(3, 8, 0, &data, 1, 0, "firmware").unwrap();
    let run = go_more_frame_from_wire(wire, EPOCH, 0).unwrap();
    assert_eq!(run.metric, "sportRunData");
    assert_eq!(value(&run, "duration"), Some(3600));
    assert_eq!(value(&run, "distance"), Some(2944));
    assert_eq!(value(&run, "calories"), Some(8000));

    let wire = support::frame::encode_v2(3, 8, 0, &data[..12], 1, 0, "firmware").unwrap();
    let run = go_more_frame_from_wire(wire, EPOCH, 0).unwrap();
    assert_eq!(value(&run, "calories"), None);

    let state = [0, 0, 0, 0, 0, 3];
    let wire = support::frame::encode_v2(3, 9, 0, &state, 1, 0, "firmware").unwrap();
    let state = go_more_frame_from_wire(wire, EPOCH, 0).unwrap();
    assert_eq!(state.metric, "sportState");
    assert_eq!(value(&state, "stateCode"), Some(3));

    let vivo = parse(8, 2, &[0, 1, 2, 3, 4, 5, 2], 0);
    assert_eq!(vivo.summary, "vivo/vivoTestOpen 7B resultType=2");
    assert_eq!(value(&vivo, "resultType"), Some(2));
}
#[test]
fn frame_time_uses_explicit_time_zone_and_floor_seconds() {
    let wire = support::frame::encode_v2(2, 1, 2, &[0; 8], 1, 0, "firmware").unwrap();
    assert_eq!(
        go_more_frame_from_wire(wire.clone(), EPOCH, 540)
            .unwrap()
            .time,
        "2026-12-18 12:04:05"
    );
    assert_eq!(
        go_more_frame_from_wire(wire.clone(), EPOCH, 0)
            .unwrap()
            .time,
        "2026-12-18 03:04:05"
    );
    assert_eq!(
        go_more_frame_from_wire(wire.clone(), 1_767_225_600_000, -300)
            .unwrap()
            .time,
        "2025-12-31 19:00:00"
    );
    assert_eq!(
        go_more_frame_from_wire(wire, 1_780_317_000_500, 60)
            .unwrap()
            .time,
        "2026-06-01 13:30:00"
    );
}
