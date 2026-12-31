mod g2_app_source_support;

use even_protocol::{g2::services as wire, proto::fields::Reader};
use even_sdk::{
    AppOperationPhase, AudioReportErrorCode, EffectKind, LinkPhase, hub::local::*, mock,
};
use g2_app_source_support::{RIGHT, Session, body, commands, package};
use serde_json::json;
use std::sync::Arc;

#[test]
fn quicklist_update_response_surfaces_a_transport_write_failure() {
    let session = Session::ready();
    session.send(
        "quicklist-sync",
        json!({"items":[{"uid":1,"title":"First","completed":false}]}),
    );
    let sync = session.writes(12);
    let magic = Reader::new(&sync[0]).int(2).unwrap();
    session.inbound(12, wire::quicklist_comm_resp(magic, 2, 0, 166), 10);
    assert_eq!(session.app.snapshot().pending_app_service, None);

    session.inbound(12, package(3, 9, 5, &[8, 1, 16, 1]), 11);
    let effects: Vec<_> = session
        .app
        .drain_effects()
        .into_iter()
        .filter(|effect| effect.kind == EffectKind::Write)
        .collect();
    assert_eq!(effects.len(), 2);
    assert!(session.app.snapshot().error.is_none());
    session
        .app
        .report_effect_result(
            effects[1].effect_id,
            session.generation,
            Some("GATT write failed".into()),
        )
        .unwrap();
    let snapshot = session.app.snapshot();
    assert_eq!(snapshot.error.as_deref(), Some("GATT write failed"));
    assert_eq!(snapshot.links[0].phase, LinkPhase::Failed);
    assert_eq!(snapshot.pending_app_service, None);
    assert!(session.writes(12).is_empty());
}

#[test]
fn only_the_expected_reply_can_confirm_each_app_control() {
    for (name, sid, action, params, wrong, good) in [
        (
            "Note close",
            18,
            "note-close",
            json!({}),
            (166, 12, &[8, 1, 16, 0][..]),
            (166, 12, &[8, 4, 16, 0][..]),
        ),
        (
            "Teleprompt pause",
            6,
            "teleprompt-control",
            json!({"command":2}),
            (161, 7, &[8, 3, 16, 0]),
            (166, 12, &[]),
        ),
        (
            "Transcribe pause",
            10,
            "transcribe-control",
            json!({"cmd":2}),
            (161, 5, &[8, 3, 16, 0]),
            (161, 5, &[8, 2, 16, 0]),
        ),
        (
            "Conversate pause",
            11,
            "conversate-control",
            json!({"cmd":3}),
            (161, 9, &[8, 4, 16, 0]),
            (162, 10, &[]),
        ),
        (
            "AudioReport stop",
            19,
            "audio-report-stop",
            json!({}),
            (161, 4, &[8, 0]),
            (162, 5, &[]),
        ),
    ] {
        for accepted in [false, true] {
            let session = Session::ready();
            session.send(action, params.clone());
            let requests = session.writes(sid);
            assert_eq!(requests.len(), 1, "{name}");
            let magic = Reader::new(&requests[0]).int(2).unwrap();
            let (command, field, payload) = if accepted { good } else { wrong };
            session.inbound(sid, package(command, magic, field, payload), 10);
            let snapshot = session.app.snapshot();
            if accepted {
                assert_eq!(snapshot.pending_app_service, None, "{name}");
                assert!(snapshot.error.is_none(), "{name}: {:?}", snapshot.error);
            } else {
                assert_eq!(snapshot.pending_app_service, Some(sid), "{name}");
                for now in [11, 10011, 20011] {
                    session.app.tick(now).unwrap();
                }
                let snapshot = session.app.snapshot();
                assert_eq!(snapshot.pending_app_service, None, "{name}");
                assert!(snapshot.error.unwrap().contains("Timed out"), "{name}");
            }
        }
    }
}

#[test]
fn back_to_back_navigation_starts_have_only_one_tick_producer() {
    let session = Session::ready();
    for dest in ["First", "Second"] {
        session.send("navigation-start", json!({"destination":dest}));
        assert_eq!(commands(&session.writes(8)), [5, 2]);
    }
    let mut info_count = 0;
    for now in (2004..=20004).step_by(2000) {
        session.app.tick(now).unwrap();
        for packet in session.writes(8) {
            if Reader::new(&packet).int(1) == Some(7) {
                info_count += 1;
                assert_eq!(
                    body(&packet, 5).text(3).as_deref(),
                    Some("Second direction")
                );
            }
        }
    }
    assert_eq!(info_count, 6);
    let view = session.app.snapshot().navigation;
    assert!(view.arrived);
    assert_eq!(view.destination, "Second");
}

#[test]
fn conversate_streams_after_start_and_finishes_with_a_summary() {
    let session = Session::ready();
    session.send("conversate-start", json!({"demo":true}));
    assert!(session.app.conversate_snapshot().active);
    assert_eq!(commands(&session.writes(11)), [1]);
    session.inbound(13, wire::syncinfo_notify(55, 0, 11), 10);
    let mut turn_count = 0;
    for now in [2110, 2190, 2790, 2870, 3470, 3550, 4150] {
        session.app.tick(now).unwrap();
        turn_count += commands(&session.writes(11))
            .iter()
            .filter(|&&cmd| cmd == 6)
            .count();
    }
    let view = session.app.conversate_snapshot();
    assert!(!view.active);
    assert!(view.summary.is_some());
    assert_eq!(turn_count, 4);
    assert_eq!(view.turns.len(), 4);
    assert_eq!(view.tags, ["GENERAL", "KEY", "KEY"]);
}

#[test]
fn translate_rejection_is_terminal_and_does_not_retry() {
    let session = Session::ready();
    session.send("translate-control", json!({"command":1}));
    let writes = session.writes(5);
    assert_eq!(commands(&writes), [1]);
    let magic = Reader::new(&writes[0]).int(2).unwrap();
    session.inbound(5, wire::translate_response(magic, 2), 10);
    let snapshot = session.app.snapshot();
    assert_eq!(snapshot.pending_app_service, None);
    assert!(!snapshot.translation.active);
    assert_eq!(
        snapshot.translation.error.as_deref(),
        Some("G2 service 5 rejected command (2)")
    );
    assert_eq!(snapshot.error, snapshot.translation.error);
    for now in [11, 10011, 20011] {
        session.app.tick(now).unwrap();
        assert!(session.writes(5).is_empty());
    }
}

#[test]
fn translate_control_can_fail_with_local_data_still_available_offline() {
    let session = Session::ready();
    session.app.disconnect(RIGHT).unwrap();
    session.app.drain_effects();
    let error = session
        .act("translate-control", json!({"command":1}))
        .unwrap_err();
    assert!(error.to_string().contains("ready right lens"));
    assert!(!session.app.snapshot().translation.active);
    assert_eq!(session.app.snapshot().pending_app_service, None);
    assert!(session.writes(5).is_empty());

    let engine = LocalHubEngine::new(None, None, None, None).unwrap();
    let local = engine.snapshot(1_797_563_045_000, 540).unwrap();
    assert!(!local.time_text.is_empty());
    assert!(!local.notes.is_empty());
}

#[test]
fn offline_draft_saves_locally_without_a_glasses_write() {
    let session = Session::ready();
    session.app.disconnect(RIGHT).unwrap();
    session.app.drain_effects();
    let engine = Arc::new(LocalHubEngine::new(None, None, Some(vec![]), None).unwrap());
    let draft = engine
        .add_note(None, "Offline note".into(), None)
        .unwrap()
        .unwrap();
    session.send(
        "note-simulate-draft-save",
        json!({
            "noteId":draft.id, "notes":[{"id":draft.id,"title":draft.title,"body":draft.body}]
        }),
    );
    assert_eq!(engine.find_note(draft.id).unwrap().body, "Offline note");
    assert!(session.app.snapshot().error.is_none());
    assert_eq!(session.app.snapshot().pending_app_service, None);
    assert!(session.app.drain_effects().is_empty());
    assert_ne!(session.app.snapshot().links[0].phase, LinkPhase::Ready);
}

#[test]
fn online_note_draft_is_local_and_only_sends_a_refresh() {
    let session = Session::ready();
    let secret = "SECRET DRAFT BODY line 1\nline 2";
    let params = |text: &str| json!({"noteId":1,"notes":[{"id":1,"title":"Draft","body":text}]});
    assert!(
        session
            .act("note-simulate-draft-save", params("   "))
            .is_err()
    );
    assert!(session.app.drain_effects().is_empty());
    session.send("note-simulate-draft-save", params(secret));
    assert_eq!(session.app.snapshot().pending_app_service, None);
    let packets = session.writes(18);
    assert_eq!(commands(&packets), [166, 1]);
    assert_eq!(body(&packets[0], 12).int(1), Some(167));
    assert_eq!(body(&packets[1], 3).int(2), Some(2));
    session.inbound(
        18,
        wire::note_page_request(55, &local_hub_note_id_bytes(1), 0, 6, 164),
        10,
    );
    let replies = session.writes(18);
    assert_eq!(body(&replies[0], 5).text(4).as_deref(), Some(secret));
}

#[test]
fn quicklist_writes_need_an_ack_and_include_a_64_bit_timestamp() {
    let session = Session::ready();
    let clock_ms = 1_797_563_045_000_i64;
    let sample = mock::local_samples();
    let entries: Vec<_> = sample
        .quicklist
        .into_iter()
        .map(|task| {
            json!({
                "uid":task.id,"title":task.text,"completed":task.done,"timestamp":clock_ms
            })
        })
        .collect();
    session.send("quicklist-sync", json!({"items":entries}));
    let writes = session.writes(12);
    assert_eq!(session.app.snapshot().pending_app_service, Some(12));
    let sync = Reader::new(&writes[0]);
    assert!(!sync.message(4).unwrap().messages(3).is_empty());
    session.inbound(
        12,
        wire::quicklist_comm_resp(sync.int(2).unwrap(), 2, 0, 166),
        10,
    );
    assert_eq!(session.app.snapshot().pending_app_service, None);

    let secret = "SuperSecretQuicklistText";
    session.send(
        "quicklist-add",
        json!({"items":[{"uid":3,"title":secret,"completed":false,"timestamp":clock_ms}]}),
    );
    let writes = session.writes(12);
    assert_eq!(session.app.snapshot().pending_app_service, Some(12));
    let logs = session.app.session_diagnostics();
    let entry = logs
        .iter()
        .find(|entry| entry.label == "QUICK_ADD")
        .expect("quicklist redacted diagnostic");
    assert_eq!(entry.hex, "[redacted]");
    assert!(!format!("{logs:?}").contains(secret));
    assert!(entry.byte_count > 0 && entry.fragment_count > 0);
    let add = Reader::new(&writes[0]);
    let list = add.message(4).unwrap();
    assert_eq!(list.int(1), Some(2));
    let item = &list.messages(3)[0];
    assert_eq!(item.text(5).as_deref(), Some(secret));
    let timestamp = item.int(4).unwrap();
    assert_eq!(timestamp, clock_ms);
    assert!(timestamp > i64::from(u32::MAX));
    session.inbound(
        12,
        wire::quicklist_comm_resp(add.int(2).unwrap(), 2, 0, 166),
        11,
    );
    assert_eq!(session.app.snapshot().pending_app_service, None);
    assert!(
        session
            .app
            .quicklist_items()
            .iter()
            .any(|item| item.text == secret)
    );
}

#[test]
fn foreground_quicklist_sends_loaded_local_items_after_the_current_ack() {
    let session = Session::ready();
    session.send(
        "quicklist-sync",
        json!({"items":[{"uid":1,"title":"Saved","completed":false}]}),
    );
    let first = session.writes(12);
    let magic = Reader::new(&first[0]).int(2).unwrap();
    session.inbound(13, wire::syncinfo_notify(55, 14, 12), 10);
    session.app.tick(10).unwrap();
    assert!(session.writes(12).is_empty());
    session.inbound(12, wire::quicklist_comm_resp(magic, 2, 0, 166), 11);
    session.app.tick(11).unwrap();
    let followup = session.writes(12);
    assert_eq!(commands(&followup), [2]);
    let body = Reader::new(&followup[0]).message(4).unwrap();
    assert_eq!(body.int(1), Some(1));
    assert_eq!(body.messages(3)[0].text(5).as_deref(), Some("Saved"));
    assert_eq!(body.messages(3)[0].int(4), Some(1_797_563_045_010));
    assert_eq!(session.app.snapshot().pending_app_service, Some(12));
}

#[test]
fn foreground_quicklist_does_not_send_an_uninitialized_empty_list() {
    let session = Session::ready();
    session.inbound(13, wire::syncinfo_notify(55, 14, 12), 10);
    session.app.tick(10).unwrap();
    assert!(session.writes(12).is_empty());
}

#[test]
fn quicklist_cache_restores_offline_atomically_without_transport() {
    let app = even_sdk::CompanionSession::new();
    app.perform_action(
        "action.library.update-quicklist".into(),
        json!({"items":[{"uid":1,"title":"Saved","completed":false}]}).to_string(),
    )
    .unwrap();
    assert!(app.drain_effects().is_empty());
    assert_eq!(app.quicklist_items()[0].text, "Saved");
    assert!(app.perform_action("action.library.update-quicklist".into(), json!({"items":[{"uid":1,"title":"A","completed":false},{"uid":1,"title":"B","completed":false}]}).to_string()).is_err());
    assert_eq!(app.quicklist_items()[0].text, "Saved");
    assert!(app.drain_effects().is_empty());
}

#[test]
fn disconnect_keeps_restored_quicklist_but_clears_active_dictation() {
    let mut session = Session::ready();
    session
        .app
        .perform_action(
            "action.library.update-quicklist".into(),
            json!({"items":[{"uid":1,"title":"Saved","completed":false}]}).to_string(),
        )
        .unwrap();
    session.send("transcribe-start", json!({"text":"Speech"}));
    session.writes(10);
    assert!(session.app.snapshot().transcribe_active);
    session.app.disconnect(RIGHT).unwrap();
    assert_eq!(session.app.quicklist_items()[0].text, "Saved");
    assert!(!session.app.snapshot().transcribe_active);
    session.app.drain_effects();
    session.app.connect(RIGHT, "peer".into()).unwrap();
    session.generation = session.app.drain_effects()[0].generation;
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
    for (sid, command, field, payload) in [
        (0x80, 4, 3, &[][..]),
        (0x80, 5, 4, &[][..]),
        (0x80, 128, 128, &[][..]),
        (9, 2, 4, &[8, 1][..]),
    ] {
        let request = session.writes(sid);
        let magic = Reader::new(&request[0]).int(2).unwrap();
        session.inbound(sid, package(command, magic, field, payload), 20);
    }
    session.inbound(13, wire::syncinfo_notify(55, 14, 12), 21);
    session.app.tick(21).unwrap();
    let followup = session.writes(12);
    assert_eq!(
        body(&followup[0], 4).messages(3)[0].text(5).as_deref(),
        Some("Saved")
    );
}

#[test]
fn leaving_quicklist_before_the_pending_ack_cancels_the_followup() {
    let session = Session::ready();
    session.send(
        "quicklist-sync",
        json!({"items":[{"uid":1,"title":"Saved","completed":false}]}),
    );
    let request = session.writes(12);
    let magic = Reader::new(&request[0]).int(2).unwrap();
    session.inbound(13, wire::syncinfo_notify(55, 14, 12), 10);
    session.inbound(13, wire::syncinfo_notify(56, 14, 11), 11);
    session.inbound(12, wire::quicklist_comm_resp(magic, 2, 0, 166), 12);
    session.app.tick(12).unwrap();
    assert!(session.writes(12).is_empty());
}

#[test]
fn translate_retries_with_a_fresh_magic_and_streams_only_after_its_ack() {
    let session = Session::ready();
    session.send(
        "translate-set-language-pair",
        json!({"languagePair":"en-ko"}),
    );
    let samples = vec![
        json!({"source":"Hello","target":"안녕"}),
        json!({"source":"Goodbye","target":"안녕히 가세요"}),
    ];
    session.send("translate-control", json!({"command":1,"samples":samples}));
    let first = session.writes(5);
    assert_eq!(commands(&first), [1]);
    assert_eq!(body(&first[0], 3).int(1), Some(1));
    let stale_magic = Reader::new(&first[0]).int(2).unwrap();
    assert!(!session.app.snapshot().translation.active);

    session.app.tick(10).unwrap();
    session.app.tick(10010).unwrap();
    let retry = session.writes(5);
    assert_eq!(commands(&retry), [1]);
    let open_logs: Vec<_> = session
        .app
        .session_diagnostics()
        .into_iter()
        .filter(|entry| entry.label == "TRANS_OPEN")
        .collect();
    assert_eq!(open_logs.len(), 2);
    assert!(
        open_logs
            .iter()
            .all(|entry| entry.hex == "[redacted]" && entry.byte_count > 0)
    );
    assert_eq!(body(&retry[0], 3).int(1), Some(1));
    let magic = Reader::new(&retry[0]).int(2).unwrap();
    assert_ne!(stale_magic, magic);
    session.inbound(5, wire::translate_response(stale_magic, 0), 10011);
    assert!(!session.app.snapshot().translation.active);
    assert_eq!(session.app.snapshot().pending_app_service, Some(5));
    assert!(session.writes(5).is_empty());

    session.inbound(5, wire::translate_response(magic, 0), 10012);
    let confirmed = session.app.snapshot();
    assert!(confirmed.translation.active);
    assert!(confirmed.translation.error.is_none());
    assert_eq!(confirmed.pending_app_service, None);
    for (now, end_flag) in [(10012, 0), (10912, 1)] {
        session.app.tick(now).unwrap();
        let results = session.writes(5);
        assert_eq!(commands(&results), [2]);
        assert_eq!(body(&results[0], 4).int(4).unwrap_or_default(), end_flag);
    }
}

#[test]
fn translate_times_out_after_its_last_unanswered_attempt() {
    let session = Session::ready();
    session.send("translate-control", json!({"command":1}));
    assert_eq!(commands(&session.writes(5)), [1]);
    session.app.tick(10).unwrap();
    session.app.tick(10010).unwrap();
    assert_eq!(commands(&session.writes(5)), [1]);
    assert!(session.app.snapshot().error.is_none());
    session.app.tick(20010).unwrap();
    let snapshot = session.app.snapshot();
    assert_eq!(snapshot.pending_app_service, None);
    assert!(!snapshot.translation.active);
    assert_eq!(
        snapshot.error.as_deref(),
        Some("Timed out waiting for device response")
    );
    assert_eq!(snapshot.translation.error, snapshot.error);
    assert!(session.writes(5).is_empty());
}

#[test]
fn glasses_open_translate_streams_configured_samples_then_heartbeats() {
    let session = Session::ready();
    session.send(
        "translate-set-language-pair",
        json!({"languagePair":"en-zh", "demo":true}),
    );
    assert!(session.writes(5).is_empty());
    let open = wire::translate_open(21, "en-zh", true);
    let mut glasses_open = vec![8, 0xa1, 1];
    glasses_open.extend_from_slice(&open[2..]);
    session.inbound(5, glasses_open, 10);
    let snapshot = session.app.snapshot();
    assert!(snapshot.translation.active);
    assert_eq!(snapshot.translation.language_pair, "en-zh");
    let mut results = Vec::new();
    for now in [10, 910, 1810, 4810, 7810] {
        session.app.tick(now).unwrap();
        results.extend(session.writes(5));
    }
    assert_eq!(commands(&results), [2, 2, 2, 255, 255]);
    assert_eq!(body(&results[2], 4).int(4), Some(1));
    assert!(
        results
            .iter()
            .all(|packet| Reader::new(packet).int(1) != Some(1))
    );
}

#[test]
fn audio_report_correlates_start_and_stop_and_handles_end_and_rejection() {
    let session = Session::ready();
    let request = |action: &str, params| {
        session.send(action, params);
        let packets = session.writes(19);
        assert_eq!(commands(&packets), [1]);
        assert_eq!(session.app.snapshot().pending_app_service, Some(19));
        Reader::new(&packets[0]).int(2).unwrap()
    };
    let secret = "Record my private health note";
    let start = request("audio-report-start", json!({"prompt":secret}));
    let logs = session.app.session_diagnostics();
    let log = logs
        .iter()
        .find(|entry| entry.label == "AUDIO_START")
        .unwrap();
    assert_eq!(log.hex, "[redacted]");
    assert!(!format!("{logs:?}").contains(secret));
    assert!(!session.app.snapshot().audio_report_active);
    session.inbound(19, wire::audio_report_comm_resp(start, 0, 162), 10);
    assert!(session.app.snapshot().audio_report_active);
    assert_eq!(session.app.snapshot().pending_app_service, None);

    session.inbound(19, wire::audio_report_status_notify(1, 1, 161), 11);
    let ended = session.app.snapshot();
    assert!(!ended.audio_report_active);
    assert_eq!(ended.audio_report_result, Some(1));
    assert!(ended.error.is_none());

    let rejected = request("audio-report-start", json!({"prompt":"rejected"}));
    session.inbound(19, wire::audio_report_comm_resp(rejected, 5, 162), 12);
    let view = session.app.snapshot();
    assert_eq!(view.pending_app_service, None);
    assert!(!view.audio_report_active);
    assert_eq!(
        view.audio_report_error_code,
        Some(AudioReportErrorCode::Rejected)
    );
    assert_eq!(
        view.error.as_deref(),
        Some("G2 service 19 rejected command (5)")
    );
    let start = request("audio-report-start", json!({"prompt":"ok"}));
    assert_eq!(session.app.snapshot().audio_report_error_code, None);
    assert!(session.app.snapshot().error.is_none());
    session.inbound(19, wire::audio_report_comm_resp(start, 0, 162), 13);
    assert!(session.app.snapshot().audio_report_active);
    let stop = request("audio-report-stop", json!({}));
    assert!(session.app.snapshot().audio_report_active);
    session.inbound(19, wire::audio_report_comm_resp(stop, 0, 162), 14);
    assert!(!session.app.snapshot().audio_report_active);
    assert_eq!(session.app.snapshot().pending_app_service, None);
}

#[test]
fn dictation_stays_active_until_a_matching_close_ack() {
    let session = Session::ready();
    session.send("transcribe-start", json!({"text":"Speech"}));
    session.writes(10);
    assert!(session.app.snapshot().transcribe_active);
    session.send("transcribe-stop", json!({}));
    session.writes(10);
    assert_eq!(
        session.app.snapshot().transcribe_close,
        AppOperationPhase::Pending
    );
    session.app.tick(10).unwrap();
    session.app.tick(10_010).unwrap();
    let failed = session.app.snapshot();
    assert!(failed.transcribe_active);
    assert_eq!(failed.transcribe_close, AppOperationPhase::Failed);
    session.send("transcribe-stop", json!({}));
    let packet = session.writes(10).pop().unwrap();
    let magic = Reader::new(&packet).int(2).unwrap();
    session.inbound(10, wire::transcribe_notify(magic, 3, 0, 161), 10_011);
    assert!(session.app.snapshot().transcribe_active);
    session.inbound(10, wire::transcribe_notify(magic, 4, 0, 161), 10_012);
    let confirmed = session.app.snapshot();
    assert!(!confirmed.transcribe_active);
    assert_eq!(confirmed.transcribe_close, AppOperationPhase::Confirmed);
}

#[test]
fn audio_report_timeout_is_typed_and_does_not_claim_success() {
    let session = Session::ready();
    session.send("audio-report-start", json!({"prompt":"private"}));
    session.writes(19);
    session.app.tick(10).unwrap();
    session.app.tick(10_010).unwrap();
    let view = session.app.snapshot();
    assert!(!view.audio_report_active);
    assert_eq!(
        view.audio_report_error_code,
        Some(AudioReportErrorCode::Timeout)
    );
    assert_eq!(view.pending_app_service, None);
}
