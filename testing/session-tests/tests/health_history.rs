use even_protocol::r1::frame;
use even_sdk::{
    BondState, DeviceRole, LinkPhase, LinkSnapshot,
    gomore::{
        GoMoreFrame, GoMoreRawStore, go_more_frame_from_wire, go_more_observed_health,
        go_more_observed_ready_json,
    },
    health_history::present_r1_health,
};

const SOURCE: &str = "Synthetic R1 frames";
const NOW: i64 = 1_797_562_645_000;

fn measured(cmd: u8, sub: u8, payload: &[u8]) -> GoMoreFrame {
    let data = frame::encode_v2(2, cmd, sub, payload, 0, 0, "firmware").unwrap();
    go_more_frame_from_wire(data, NOW, 540).unwrap()
}
fn point(cmd: u8, value: i16) -> GoMoreFrame {
    let mut payload = vec![0; if cmd == 1 || cmd == 2 { 8 } else { 10 }];
    payload[..2].copy_from_slice(&540i16.to_le_bytes());
    payload[2..6].copy_from_slice(&1_700_000_000i32.to_le_bytes());
    payload[6] = 1;
    if payload.len() == 8 {
        payload[7] = value as u8;
    } else {
        payload[7..9].copy_from_slice(&value.to_le_bytes());
    }
    measured(cmd, 2, &payload)
}
fn assert_fields(row: &GoMoreFrame, expected: &[(&str, i64)]) {
    for (name, value) in expected {
        assert_eq!(
            row.values.iter().find(|v| v.key == *name).map(|v| v.value),
            Some(*value),
            "{name}"
        );
    }
}
#[test]
fn no_measurements_do_not_become_fake_health_values() {
    let data = go_more_observed_health(NOW / 1000, vec![], 540, SOURCE.into());
    let view = present_r1_health(data.clone(), 0, vec![], None).unwrap();
    assert!(view.vitals.contains("HR unknown"));
    assert!(view.source.contains(SOURCE));
    assert_eq!(view.heart_rate, "No data");
    assert!(!view.pairing.contains("paired"));
    let json = go_more_observed_ready_json(data, NOW).unwrap();
    assert!(!json.contains("hex"));
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["source"], SOURCE);
    assert_eq!(parsed["generatedAtMs"], NOW);
    for field in ["heartRateBpm", "skinTempC", "steps"] {
        assert_eq!(parsed["latest"].get(field), Some(&serde_json::Value::Null));
    }
    for field in ["sleepNights", "sportSessions"] {
        assert_eq!(parsed[field], serde_json::json!([]));
    }
}
#[test]
fn deterministic_observed_health_and_link_labels() {
    let frames = vec![point(3, 3696), point(1, 72)];
    let data = go_more_observed_health(NOW / 1000, frames.clone(), 540, SOURCE.into());
    let ring = LinkSnapshot {
        role: DeviceRole::R1,
        device_id: "r1".into(),
        generation: 1,
        phase: LinkPhase::Ready,
        authenticated: true,
        time_synced: true,
        mtu: 247,
        error: None,
        bond_state: BondState::Skipped,
        bond_detail: None,
    };
    let view = present_r1_health(data, 2, frames, Some(ring)).unwrap();
    assert!(view.vitals.contains("HR 72 bpm"));
    assert!(view.vitals.contains("skin temp 36.96°C"));
    assert!(view.raw_stats.contains("applied 2 of 2"));
    assert!(view.heart_rate.contains("72 bpm"));
    assert!(view.skin_temperature.contains("37.0 °C"));
    assert!(view.source.contains("R1 RAW 2 merged"));
    assert!(
        view.recent_frames
            .iter()
            .any(|line| line.contains("temperature"))
    );
    assert!(view.pairing.contains("paired"));
    assert!(view.time_sync.contains("synced"));
}
#[test]
fn health_owner_roundtrips_point_daily_sleep_and_empty_ack() {
    let store = GoMoreRawStore::new(String::new());
    store.append(point(1, 72)).unwrap();
    let rows = store.load(200).unwrap();
    assert_eq!(rows.len(), 1);
    assert_fields(&rows[0], &[("bpm", 72)]);
    assert!(rows[0].hex.contains("1C02"));
    assert!(store.raw_tsv().unwrap().contains("bpm=72"));
    assert_eq!(
        go_more_observed_health(NOW / 1000, rows, 540, SOURCE.into()).latest_hr,
        Some(72)
    );
    store
        .append(measured(
            5,
            1,
            &[1, 28, 2, 0, 0, 0, 16, 3, 123, 0, 45, 0, 80, 0],
        ))
        .unwrap();
    assert_fields(
        &store.load(200).unwrap()[1],
        &[
            ("steps", 123),
            ("actKcal", 45),
            ("allKcal", 80),
            ("itemCount", 1),
        ],
    );
    let mut sleep = [0u8; 43];
    sleep[..3].copy_from_slice(&[1, 90, 77]);
    sleep[8..10].copy_from_slice(&[0x70, 0x0e]);
    sleep[12..16].copy_from_slice(&1_700_000_000u32.to_le_bytes());
    sleep[16..20].copy_from_slice(&1_700_025_000u32.to_le_bytes());
    sleep[20..22].copy_from_slice(&420u16.to_le_bytes());
    sleep[30] = 1;
    sleep[32] = 3;
    sleep[33] = 80;
    store.append(measured(6, 1, &sleep)).unwrap();
    assert_fields(
        &store.load(200).unwrap()[2],
        &[
            ("score", 77),
            ("efficiency", 90),
            ("totalTime", 420),
            ("stageDeepHalfMin", 80),
        ],
    );
    let ack = frame::encode_v2(2, 1, 4, &[], 7, 3, "firmware").unwrap();
    store
        .append(go_more_frame_from_wire(ack, NOW, 540).unwrap())
        .unwrap();
    let restored = GoMoreRawStore::new(store.raw_tsv().unwrap());
    assert_eq!(restored.count().unwrap(), 4);
    let frames = restored.load(200).unwrap();
    assert!(frames[3].summary.starts_with("ACK "));
    assert!(frames[3].values.is_empty());
    assert!(
        restored
            .export_text()
            .unwrap()
            .unwrap()
            .contains("steps=123")
    );
    assert!(restored.export_tsv().unwrap().is_some());
    restored.clear().unwrap();
    assert_eq!(restored.count().unwrap(), 0);
    assert!(restored.load(200).unwrap().is_empty());
    assert!(restored.raw_tsv().unwrap().is_empty());
    assert!(restored.export_tsv().unwrap().is_none());
}
