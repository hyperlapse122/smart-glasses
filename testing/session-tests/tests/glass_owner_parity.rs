mod g2_app_source_support;

use base64::{Engine, engine::general_purpose::STANDARD};
use even_protocol::{
    g2::{frame, mobile_services, services as wire},
    proto::fields::Reader,
    util::bytes_to_hex,
};
use even_sdk::{
    DeviceRole, EffectKind, LinkPhase, SdkError, hub::decode_hub_event,
    hub::local::local_hub_note_id_bytes, should_redact_gatt_payload, summarize_gatt_traffic,
};
use g2_app_source_support::{RIGHT, Session, body, commands, package};
use serde_json::{Value, json};

const HUB: u8 = 0xe0;
const NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";

fn magic(packet: &[u8]) -> i64 {
    Reader::new(packet).int(2).unwrap()
}

#[test]
fn acknowledged_microphone_setup_can_precede_dictation_and_conversation() {
    let session = Session::ready();
    let left = DeviceRole::G2Left;
    session.app.connect(left, "left".into()).unwrap();
    let generation = session.app.drain_effects()[0].generation;
    session.app.report_connected(left, generation, 247).unwrap();
    session
        .app
        .report_subscribed(left, generation, None)
        .unwrap();
    session
        .app
        .report_subscribed(left, generation, None)
        .unwrap();
    assert_eq!(session.app.snapshot().links[1].phase, LinkPhase::Ready);
    session.app.drain_effects();

    let fixture: Value = serde_json::from_str(include_str!(
        "../../../drivers/audio/fixtures/valid-packet-204.json"
    ))
    .unwrap();
    let mic_packet = STANDARD
        .decode(fixture["packetBase64"].as_str().unwrap())
        .unwrap();
    for (now, action, service) in [(10, "transcribe-start", 10), (100, "conversate-start", 11)] {
        session
            .app
            .perform_action(
                "action.ai.g2-even-ai-start-capture".into(),
                json!({"durationMs":50}).to_string(),
            )
            .unwrap();
        let mut hub = session.writes(HUB);
        if service == 10 {
            assert_eq!(commands(&hub), [0]);
            session.inbound(HUB, package(1, magic(&hub[0]), 4, &[]), now);
            hub = session.writes(HUB);
        }
        assert_eq!(commands(&hub), [15]);
        session.inbound(HUB, package(16, magic(&hub[0]), 19, &[8, 1]), now + 1);
        session
            .app
            .receive_notification(
                left,
                generation,
                "00002760-08c2-11e1-9073-0e8ac72e6402".into(),
                mic_packet.clone(),
                now + 2,
            )
            .unwrap();
        assert!(session.app.take_even_ai_capture().is_none());
        session.app.tick(now + 51).unwrap();
        let pcm = session.app.take_even_ai_capture().unwrap();
        assert_eq!(pcm.len(), 1600);
        assert!(pcm.iter().any(|&byte| byte != 0));
        assert!(session.app.take_even_ai_capture().is_none());
        let disable = session.writes(HUB);
        assert_eq!(commands(&disable), [15]);
        session.inbound(HUB, package(16, magic(&disable[0]), 19, &[]), now + 52);

        session.send(action, json!({"text":"Speech","summary":"Summary"}));
        let packets = session.writes(service);
        if service == 10 {
            assert_eq!(commands(&packets), [1, 2, 255]);
            assert_eq!(body(&packets[1], 4).text(1).as_deref(), Some("Speech"));
        } else {
            assert_eq!(commands(&packets), [1]);
            session.inbound(13, wire::syncinfo_notify(55, 0, 11), now + 53);
            session.app.tick(now + 2153).unwrap();
            let turns = session.writes(11);
            assert_eq!(commands(&turns), [6]);
            assert_eq!(body(&turns[0], 8).text(1).as_deref(), Some("Speech"));
            assert_eq!(
                session.app.conversate_snapshot().summary.as_deref(),
                Some("Summary")
            );
        }
    }
}

#[test]
fn pasted_conversation_streams_bounded_turns_with_the_supplied_summary() {
    let session = Session::ready();
    let transcript = "한글과 English 🙂. ".repeat(30).trim().to_owned();
    session.send(
        "conversate-start",
        json!({"text":transcript,"summary":"On-device summary"}),
    );
    assert_eq!(commands(&session.writes(11)), [1]);
    assert!(session.app.conversate_snapshot().summary.is_none());
    session.inbound(13, wire::syncinfo_notify(55, 0, 11), 10);

    let mut turns = Vec::new();
    let mut final_flags = Vec::new();
    for now in (2110..=5110).step_by(600) {
        session.app.tick(now).unwrap();
        for packet in session.writes(11) {
            let reader = Reader::new(&packet);
            assert_ne!(reader.int(1), Some(5));
            if reader.int(1) == Some(6) {
                let turn = body(&packet, 8);
                let text = turn.text(1).unwrap();
                assert!(text.chars().count() <= 120);
                turns.push(text);
                final_flags.push(turn.int(2).unwrap_or_default());
            }
        }
    }
    assert!(turns.len() > 1);
    assert_eq!(turns.concat(), transcript);
    assert_eq!(final_flags.iter().sum::<i64>(), 1);
    assert_eq!(final_flags.last(), Some(&1));
    let view = session.app.conversate_snapshot();
    assert_eq!(view.turns, turns);
    assert_eq!(view.summary.as_deref(), Some("On-device summary"));
    assert!(!view.active && !view.demo && !view.summary_is_preview && view.tags.is_empty());
    session.app.tick(10_000).unwrap();
    assert!(session.writes(11).is_empty());
}

#[test]
fn translate_records_the_terminal_timeout_and_ignores_late_success() {
    let session = Session::ready();
    session.send("translate-control", json!({"command":1}));
    let first = session.writes(5);
    assert_eq!(commands(&first), [1]);
    session.app.tick(10).unwrap();
    session.app.tick(10_010).unwrap();
    let retry = session.writes(5);
    assert_eq!(commands(&retry), [1]);
    assert_ne!(magic(&first[0]), magic(&retry[0]));

    session.app.tick(20_010).unwrap();
    let failed = session.app.snapshot();
    assert_eq!(failed.pending_app_service, None);
    assert!(!failed.translation.active);
    assert_eq!(
        failed.error.as_deref(),
        Some("Timed out waiting for device response")
    );
    assert_eq!(failed.translation.error, failed.error);
    session.inbound(5, wire::translate_response(magic(&retry[0]), 0), 20_011);
    session.app.tick(30_011).unwrap();
    let after_late_ack = session.app.snapshot();
    assert!(!after_late_ack.translation.active);
    assert_eq!(after_late_ack.translation.error, failed.error);
    assert!(session.writes(5).is_empty());
}

fn reconnect(session: &mut Session) {
    session.app.connect(RIGHT, "peer".into()).unwrap();
    let effects = session.app.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::Connect);
    session.generation = effects[0].generation;
    session
        .app
        .report_connected(RIGHT, session.generation, 247)
        .unwrap();
    session
        .app
        .report_subscribed(RIGHT, session.generation, None)
        .unwrap();
    session
        .app
        .report_subscribed(RIGHT, session.generation, None)
        .unwrap();
    for (index, (sid, command, field, payload)) in [
        (0x80, 4, 3, &[][..]),
        (0x80, 5, 4, &[][..]),
        (0x80, 128, 128, &[][..]),
        (9, 2, 4, &[8, 1][..]),
    ]
    .into_iter()
    .enumerate()
    {
        let packets = session.writes(sid);
        assert_eq!(commands(&packets), [command]);
        session.inbound(
            sid,
            package(command, magic(&packets[0]), field, payload),
            6010 + index as i64,
        );
    }
    assert_eq!(session.app.snapshot().links[0].phase, LinkPhase::Ready);
}

fn receive_stale(session: &Session, generation: u64, sid: u8, payload: &[u8], now: i64) {
    for frame in frame::encode_frame(payload, sid, 0, 247, now as u8, 2, 1) {
        session
            .app
            .receive_notification(RIGHT, generation, NOTIFY.into(), frame, now)
            .unwrap();
    }
}

#[test]
fn image_disconnect_cancels_the_transfer_and_reconnect_accepts_new_work() {
    let mut session = Session::ready();
    session.send(
        "even-hub-show-bitmap",
        json!({
            "width":12,"height":8,"argb":vec![0xffff_ffffu32; 96],"title":"Cancel"
        }),
    );
    let create = session.writes(HUB);
    assert_eq!(commands(&create), [0]);
    session.inbound(HUB, package(1, magic(&create[0]), 4, &[]), 10);
    let fragment = session.writes(HUB);
    assert_eq!(commands(&fragment), [3]);
    let open = session.app.snapshot();
    assert!(open.hub_page_open && open.hub_image_active);
    assert_eq!(open.hub_fragments_sent, 0);

    let old_generation = session.generation;
    session.app.disconnect(RIGHT).unwrap();
    let cancelled = session.app.snapshot();
    assert!(!cancelled.hub_page_open && !cancelled.hub_image_active);
    let report = session.app.hub_image_report();
    assert_eq!(report.status, "Image transfer cancelled");
    assert!(
        report
            .events
            .iter()
            .any(|event| event == "EVENHUB_IMAGE_CANCELLED")
    );
    assert!(report.events.iter().all(|event| !event.ends_with("FAILED")));
    assert!(
        session
            .app
            .drain_effects()
            .iter()
            .all(|effect| effect.kind == EffectKind::Disconnect)
    );
    session.app.drain_events();
    let health = wire::health_single(1, &json!({"dataType":2,"goal":8000,"value":1}));
    receive_stale(&session, old_generation, 14, &health, 20);
    assert!(session.app.drain_events().is_empty());
    session.app.tick(6000).unwrap();
    assert!(session.app.drain_effects().is_empty());

    reconnect(&mut session);
    assert_ne!(session.generation, old_generation);
    session.app.drain_events();
    let late_ack = package(4, magic(&fragment[0]), 6, &[64, 4]);
    receive_stale(&session, old_generation, HUB, &late_ack, 6014);
    receive_stale(&session, old_generation, 14, &health, 6015);
    assert!(session.app.drain_events().is_empty());
    assert_eq!(
        session.app.hub_image_report().status,
        "Image transfer cancelled"
    );
    assert!(!session.app.snapshot().hub_page_open);

    session.send(
        "quicklist-sync",
        json!({"items":[{"uid":1,"title":"Saved","completed":false}]}),
    );
    let quicklist = session.writes(12);
    assert_eq!(commands(&quicklist), [2]);
    assert_eq!(session.app.snapshot().pending_app_service, Some(12));
    session.inbound(12, package(166, magic(&quicklist[0]), 9, &[8, 2]), 6016);
    let resumed = session.app.snapshot();
    assert_eq!(resumed.pending_app_service, None);
    assert!(resumed.error.is_none());
    assert_eq!(session.app.quicklist_items()[0].text, "Saved");
}

#[test]
fn hub_menu_startup_imu_and_system_exit_follow_device_messages() {
    let session = Session::ready();
    session.send(
        "even-hub-show-menu",
        json!({"title":"Menu","items":["One","Two"]}),
    );
    let menu = session.writes(HUB);
    assert_eq!(commands(&menu), [0]);
    assert!(!session.app.snapshot().hub_page_open);
    session.inbound(HUB, package(1, magic(&menu[0]), 4, &[]), 10);
    assert!(session.app.snapshot().hub_page_open);
    session.app.drain_events();

    session.send("even-hub-set-imu", json!({"enabled":true,"intervalMs":250}));
    let imu = session.writes(HUB);
    assert_eq!(commands(&imu), [19]);
    assert_eq!(body(&imu[0], 22).int(1), Some(1));
    assert_eq!(body(&imu[0], 22).int(2), Some(250));
    session.inbound(HUB, package(20, magic(&imu[0]), 23, &[8, 1]), 11);
    let events = session.app.drain_events();
    assert_eq!(events.len(), 1);
    let ack = decode_hub_event(events[0].payload.clone()).unwrap();
    assert_eq!(ack.response_field, Some(23));
    assert_eq!(
        serde_json::from_str::<Value>(&ack.fields_json).unwrap()["imuEnabled"],
        1
    );
    assert!(session.app.snapshot().hub_error.is_none());

    session.inbound(HUB, package(17, 7, 20, &[8, 144, 78]), 12);
    let response = session.writes(HUB);
    assert_eq!(commands(&response), [18]);
    assert_eq!(magic(&response[0]), 7);
    assert_eq!(body(&response[0], 21).int(1).unwrap_or_default(), 0);
    session.app.drain_events();

    session.inbound(
        HUB,
        wire::evenhub_sys_event(
            8,
            None,
            Some((0.125, -0.5, 0.25)),
            None,
            None,
            None,
            0,
            None,
        ),
        13,
    );
    let events = session.app.drain_events();
    assert_eq!(events.len(), 1);
    let event = decode_hub_event(events[0].payload.clone()).unwrap();
    let fields: Value = serde_json::from_str(&event.fields_json).unwrap();
    for (key, expected) in [("imuX", 0.125), ("imuY", -0.5), ("imuZ", 0.25)] {
        assert_eq!(fields["sysEvent"][key], expected);
    }
    session.inbound(
        HUB,
        wire::evenhub_sys_event(7, None, None, None, None, None, 0, None),
        14,
    );
    assert!(!session.app.snapshot().hub_page_open);
    assert_eq!(
        session.app.hub_image_report().status,
        "Glasses page system exit"
    );
    session.app.tick(2510).unwrap();
    assert!(session.writes(HUB).is_empty());
}

#[test]
fn sync_info_foreground_refreshes_local_quicklist_and_telemetry_decodes() {
    let session = Session::ready();
    session
        .app
        .perform_action(
            "action.library.update-quicklist".into(),
            json!({"items":[{"uid":10,"title":"Local item","completed":true}]}).to_string(),
        )
        .unwrap();
    session.app.drain_events();
    session.send("request-sync-info", json!({}));
    let request = session.writes(13);
    assert_eq!(commands(&request), [0]);
    let reply_magic = magic(&request[0]) + 1;
    session.inbound(13, package(0, reply_magic, 3, &[8, 14, 16, 12]), 10);
    assert!(
        !session
            .app
            .session_diagnostics()
            .iter()
            .any(|entry| entry.label == "SYNC_INFO_RX")
    );
    session.app.tick(10).unwrap();
    assert!(session.writes(12).is_empty());
    session.app.drain_events();

    session.inbound(13, package(1, reply_magic, 3, &[8, 14, 16, 12]), 11);
    assert!(
        session
            .app
            .session_diagnostics()
            .iter()
            .any(|entry| entry.label == "SYNC_INFO_RX")
    );
    let sync = wire::parse_syncinfo(&session.app.drain_events()[0].payload);
    assert_eq!(sync["background_app_id"], 14);
    assert_eq!(sync["foreground_app_id"], 12);
    session.app.tick(11).unwrap();
    let quicklist = session.writes(12);
    assert_eq!(commands(&quicklist), [2]);
    let update = body(&quicklist[0], 4);
    assert_eq!(update.int(1), Some(1));
    let items = update.messages(3);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].int(1), Some(10));
    assert_eq!(items[0].text(5).as_deref(), Some("Local item"));
    assert_eq!(items[0].int(3), Some(1));

    let year_2107 = 4_323_283_200;
    session.inbound(
        14,
        wire::health_single(1, &json!({"dataType":2,"goal":8000,"value":5432})),
        12,
    );
    session.inbound(
        14,
        wire::health_sleep_detail(
            2,
            "Good",
            year_2107,
            year_2107 + 28_800,
            Some(&json!([{"state":1,"durationSec":600},{"state":2,"durationSec":28200}])),
            0,
        ),
        13,
    );
    session.inbound(0x81, package(0, 0, 3, &[8, 70, 16, 1, 24, 1, 32, 1]), 14);
    session.inbound(0x91, package(1, 9, 3, b"\x0a\x05AA:BB\x10\x03\x18\x09"), 15);
    let events = session.app.drain_events();
    let services: Vec<_> = events.iter().map(|event| event.service.unwrap()).collect();
    assert_eq!(services, [14, 14, 0x81, 0x91]);
    let single = &mobile_services::parse_health(&events[0].payload)["single"];
    assert_eq!(single["dataType"], 2);
    assert_eq!(mobile_services::health_data_type_label(2), "Steps");
    assert_eq!(single["goal"], 8000);
    assert_eq!(single["value"], 5432.0);
    let sleep = &mobile_services::parse_health(&events[1].payload)["sleep"];
    assert_eq!(sleep["gradeText"], "Good");
    assert_eq!(sleep["startAt"], year_2107);
    assert_eq!(sleep["endAt"], year_2107 + 28_800);
    assert_eq!(
        sleep["segments"],
        json!([{"state":1,"durationSec":600},{"state":2,"durationSec":28200}])
    );
    let case = &wire::parse_glasses_case(&events[2].payload)["case_info"];
    assert_eq!(
        *case,
        json!({"soc":70,"chargeStatus":1,"lidStatus":1,"inCaseStatus":1})
    );
    let ring = &wire::parse_ring_relay(&events[3].payload)["event"];
    assert_eq!(ring["eventId"], 3);
    assert_eq!(ring["eventParam"], 9);
}

#[test]
fn unclaimed_setting_replies_do_not_create_app_diagnostics() {
    let session = Session::ready();
    session.app.drain_events();
    let before = session.app.session_diagnostics().len();
    session.inbound(0x80, vec![0x08, 0x80, 0x01, 0x10, 0x03], 10);
    session.inbound(9, vec![0x08, 0x04, 0x10, 0x04], 11);
    let events = session.app.drain_events();
    assert_eq!(
        events.iter().map(|event| event.service).collect::<Vec<_>>(),
        [Some(0x80), Some(9)]
    );
    assert_eq!(session.app.session_diagnostics().len(), before);
    assert!(session.app.drain_effects().is_empty());
}

#[test]
fn audio_report_queue_rejects_a_fourth_request_and_drops_waiters_on_disconnect() {
    let mut session = Session::ready();
    let start = |prompt| session.act("audio-report-start", json!({"prompt":prompt}));
    for prompt in ["one", "two", "three"] {
        start(prompt).unwrap();
    }
    assert!(
        matches!(start("four"), Err(SdkError::InvalidState { detail }) if detail.contains("operation queue is full"))
    );
    let packets = session.writes(19);
    assert_eq!(commands(&packets), [1]);
    assert_eq!(body(&packets[0], 3).text(2).as_deref(), Some("one"));
    session.app.tick(10).unwrap();
    assert!(session.writes(19).is_empty());

    session.inbound(19, package(162, magic(&packets[0]), 5, &[]), 11);
    session.app.tick(11).unwrap();
    let second = session.writes(19);
    assert_eq!(commands(&second), [1]);
    assert_eq!(body(&second[0], 3).text(2).as_deref(), Some("two"));
    assert_ne!(magic(&second[0]), magic(&packets[0]));

    session.app.disconnect(RIGHT).unwrap();
    assert_eq!(session.app.snapshot().pending_app_service, None);
    assert!(
        session
            .app
            .drain_effects()
            .iter()
            .all(|effect| effect.kind == EffectKind::Disconnect)
    );
    receive_stale(
        &session,
        session.generation,
        19,
        &package(162, magic(&second[0]), 5, &[]),
        12,
    );
    session.app.tick(6000).unwrap();
    assert!(session.app.drain_effects().is_empty());
    assert!(!session.app.snapshot().audio_report_active);
    reconnect(&mut session);
    session.app.tick(6014).unwrap();
    assert!(session.writes(19).is_empty());
    session.send("audio-report-start", json!({"prompt":"new link"}));
    let next = session.writes(19);
    assert_eq!(commands(&next), [1]);
    assert_eq!(body(&next[0], 3).text(2).as_deref(), Some("new link"));
}

#[test]
fn note_draft_is_saved_and_refresh_frames_and_diagnostics_are_redacted() {
    let session = Session::ready();
    let secret = "SECRET DRAFT BODY line 1\nline 2";
    let title = "Secret Draft Title";
    let params = |text| json!({"noteId":1,"notes":[{"id":1,"title":title,"body":text}]});
    assert!(
        session
            .act("note-simulate-draft-save", params("   "))
            .is_err()
    );
    assert!(session.app.drain_effects().is_empty());
    session.send("note-simulate-draft-save", params(secret));
    let mut reassembler = frame::G2Reassembler::default();
    let mut packets = Vec::new();
    for effect in session.app.drain_effects() {
        assert_eq!(effect.kind, EffectKind::Write);
        assert!(should_redact_gatt_payload(RIGHT, effect.data.clone()));
        let summary =
            summarize_gatt_traffic(RIGHT, true, effect.characteristic, effect.data.clone());
        for private in [secret, title] {
            assert!(!summary.contains(private));
            assert!(
                !summary
                    .to_ascii_lowercase()
                    .contains(&bytes_to_hex(private.as_bytes()).to_ascii_lowercase())
            );
        }
        if let Some(message) = reassembler.feed(&effect.data, None) {
            assert_eq!(message.sid, 18);
            assert!(message.crc_ok);
            packets.push(message.payload);
        }
        session
            .app
            .report_effect_result(effect.effect_id, effect.generation, None)
            .unwrap();
    }
    assert_eq!(commands(&packets), [166, 1]);
    assert_eq!(body(&packets[0], 12).int(1), Some(167));
    assert_eq!(body(&packets[1], 3).int(2), Some(2));
    assert_eq!(session.app.snapshot().pending_app_service, None);

    let logs = session.app.session_diagnostics();
    let notes: Vec<_> = logs
        .iter()
        .filter(|entry| entry.label.starts_with("NOTE"))
        .collect();
    assert_eq!(
        notes
            .iter()
            .map(|entry| entry.label.as_str())
            .collect::<Vec<_>>(),
        ["NOTE_DRAFT_ACK", "NOTE_MODIFY"]
    );
    assert!(notes.iter().all(|entry| entry.hex == "[redacted]"
        && entry.byte_count > 0
        && entry.fragment_count > 0));
    for private in [secret, title] {
        let logs = format!("{logs:?}");
        assert!(!logs.contains(private));
        assert!(
            !logs
                .to_ascii_lowercase()
                .contains(&bytes_to_hex(private.as_bytes()).to_ascii_lowercase())
        );
    }

    session.inbound(
        18,
        wire::note_page_request(55, &local_hub_note_id_bytes(1), 0, 6, 164),
        10,
    );
    let reply = session.writes(18);
    assert_eq!(body(&reply[0], 5).text(4).as_deref(), Some(secret));
}
