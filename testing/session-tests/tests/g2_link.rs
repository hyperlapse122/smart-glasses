mod g2_app_source_support;

use even_protocol::{
    g2::{frame, services as wire},
    proto::fields::Reader,
    util::bytes_to_hex,
};
use even_sdk::{
    EffectKind, LinkPhase, SdkError, should_redact_gatt_payload, summarize_gatt_traffic,
};
use g2_app_source_support::{RIGHT, Session, body, commands, package};
use serde_json::json;

#[test]
fn mtu_23_rejects_unrepresentable_quicklist_without_sending_any_fragment() {
    let session = Session::ready();
    let items: Vec<_> = (1..=80)
        .map(|uid| json!({"uid":uid,"title":"X".repeat(110),"completed":false}))
        .collect();
    let params = json!({"items":items});
    session.app.set_mtu(RIGHT, session.generation, 23).unwrap();

    let error = session.act("quicklist-sync", params.clone()).unwrap_err();
    assert!(
        matches!(error, SdkError::InvalidInput { detail } if detail.contains("more than 255 frames"))
    );
    assert!(session.app.drain_effects().is_empty());
    assert_eq!(session.app.snapshot().pending_app_service, None);
    assert!(session.app.quicklist_items().is_empty());

    session.app.set_mtu(RIGHT, session.generation, 247).unwrap();
    session.send("quicklist-sync", params);
    let accepted = session.writes(12);
    assert_eq!(commands(&accepted), [2]);
    assert_eq!(body(&accepted[0], 4).messages(3).len(), 80);
}

#[test]
fn translate_rejects_an_occupied_request_slot_without_sending() {
    let session = Session::ready();
    session.send("note-close", json!({}));
    let note = session.writes(18);
    assert_eq!(commands(&note), [4]);
    let magic = Reader::new(&note[0]).int(2).unwrap();

    let error = session
        .act("translate-control", json!({"command":1}))
        .unwrap_err();
    assert!(
        matches!(error, SdkError::InvalidState { detail } if detail.contains("another request"))
    );
    assert!(session.app.drain_effects().is_empty());
    assert_eq!(session.app.snapshot().pending_app_service, Some(18));
    assert!(!session.app.snapshot().translation.active);

    session.inbound(18, package(166, magic, 12, &[8, 4, 16, 0]), 10);
    assert_eq!(session.app.snapshot().pending_app_service, None);
    session.send("translate-control", json!({"command":1}));
    let translate = session.writes(5);
    assert_eq!(commands(&translate), [1]);
    assert_eq!(session.app.snapshot().pending_app_service, Some(5));
}

#[test]
fn failed_translate_write_releases_its_pending_request() {
    let session = Session::ready();
    session.send("translate-control", json!({"command":1}));
    let writes = session.app.drain_effects();
    assert_eq!(writes.len(), 1);
    let write = &writes[0];
    assert_eq!(write.kind, EffectKind::Write);
    assert_eq!(frame::parse_frame(&write.data).unwrap().sid, 5);
    assert_eq!(session.app.snapshot().pending_app_service, Some(5));

    session
        .app
        .report_effect_result(
            write.effect_id,
            write.generation,
            Some("write exploded".into()),
        )
        .unwrap();
    let snapshot = session.app.snapshot();
    assert_eq!(snapshot.pending_app_service, None);
    assert_eq!(snapshot.links[0].phase, LinkPhase::Failed);
    assert_eq!(snapshot.error.as_deref(), Some("write exploded"));
    assert!(!snapshot.translation.active);
    session.app.tick(10).unwrap();
    assert!(
        session
            .app
            .drain_effects()
            .iter()
            .all(|effect| effect.kind != EffectKind::Write)
    );
}

#[test]
fn dashboard_request_reserves_its_magic_across_wraparound_until_the_reply() {
    let session = Session::ready();
    session.send("request-dashboard-ext-info", json!({}));
    let request = session.writes(31);
    assert_eq!(commands(&request), [0]);
    let reserved = Reader::new(&request[0]).int(2).unwrap();

    let draw = || {
        session.send("request-sync-info", json!({}));
        let request = session.writes(13);
        assert_eq!(commands(&request), [0]);
        let magic = Reader::new(&request[0]).int(2).unwrap();
        assert!((1..=255).contains(&magic));
        magic
    };
    for _ in 0..255 {
        assert_ne!(draw(), reserved);
    }
    session.inbound(
        31,
        wire::dashboard_ext_response_info(reserved, true, "1", "hash"),
        10,
    );
    assert_eq!(session.app.snapshot().dashboard.phase, "infoReceived");
    assert!((0..255).any(|_| draw() == reserved));
}

const SECRET: &str = "Zq7SecretPayloadText";

fn assert_redacted_frames(service: u8, outgoing: bool, frames: &[Vec<u8>]) {
    let secret_hex = bytes_to_hex(SECRET.as_bytes()).to_ascii_lowercase();
    let mut reassembler = frame::G2Reassembler::default();
    let mut saw_secret = false;
    for bytes in frames {
        let parsed = frame::parse_frame(bytes).unwrap();
        assert_eq!(parsed.sid, service);
        if let Some(message) = reassembler.feed(bytes, None) {
            assert!(message.crc_ok);
            saw_secret |= message
                .payload
                .windows(SECRET.len())
                .any(|bytes| bytes == SECRET.as_bytes());
        }
        let summary = summarize_gatt_traffic(RIGHT, outgoing, String::new(), bytes.clone());
        assert!(!summary.contains(SECRET), "{summary}");
        assert!(
            !summary.to_ascii_lowercase().contains(&secret_hex),
            "{summary}"
        );
        assert!(
            should_redact_gatt_payload(RIGHT, bytes.clone()),
            "unredacted service {service:#x} fragment {}",
            parsed.serial
        );
    }
    assert!(
        saw_secret,
        "fixture did not carry user text on service {service:#x}"
    );
}

#[test]
fn g2_app_traffic_redacts_user_text_and_all_fragments() {
    let notes = json!({"notes":[{"id":1,"title":SECRET,"body":format!("{SECRET} body")}]});
    for (service, action, params, event) in [
        (
            18,
            "action.glassapps.g2-note-simulate-list-request",
            notes.clone(),
            None,
        ),
        (
            6,
            "action.glassapps.g2-teleprompt-present",
            json!({"title":SECRET,"text":format!("{SECRET} line")}),
            None,
        ),
        (
            0x30,
            "action.glassapps.g2-terminal-ask",
            json!({"prompt":SECRET,"answer":format!("{SECRET} answer")}),
            Some(wire::terminal_display_state(21, 1, 5, 0, 167)),
        ),
        (
            0xe0,
            "action.glassapps.g2-even-hub-show-menu",
            json!({"title":SECRET,"items":[SECRET,"Other"]}),
            None,
        ),
        (
            0xe0,
            "action.console.g2-even-hub-show",
            json!({"title":SECRET,"body":format!("{SECRET} body")}),
            None,
        ),
        (
            11,
            "action.library.update-notes",
            notes,
            Some(wire::conversate_prep_note_list_request(31, 2)),
        ),
        (
            12,
            "action.glassapps.g2-quicklist-sync",
            json!({"items":[{"uid":1,"title":SECRET,"completed":false}]}),
            None,
        ),
    ] {
        let session = Session::ready();
        session.app.set_mtu(RIGHT, session.generation, 23).unwrap();
        if service == 0x30 {
            session.inbound(service, event.clone().unwrap(), 5);
        }
        session
            .app
            .perform_action(action.into(), params.to_string())
            .unwrap();
        if service == 11 {
            session.inbound(service, event.unwrap(), 5);
        }
        if service == 12 {
            let frames = session.writes(12);
            let magic = Reader::new(&frames[0]).int(2).unwrap();
            session.inbound(12, wire::quicklist_comm_resp(magic, 2, 0, 166), 6);
            session.inbound(12, package(3, 9, 5, &[8, 1, 16, 1]), 7);
        }
        let frames: Vec<_> = session
            .app
            .drain_effects()
            .into_iter()
            .filter(|effect| effect.kind == EffectKind::Write)
            .map(|effect| effect.data)
            .collect();
        assert!(
            frames
                .iter()
                .any(|bytes| frame::parse_frame(bytes).unwrap().total > 1)
        );
        assert_redacted_frames(service, true, &frames);
    }

    let event = wire::evenhub_list_event(1, "menu", SECRET, 0, 1, 3);
    let frames = frame::encode_frame(&event, 0xe0, 0, 247, 8, 2, 1);
    assert_eq!(frames.len(), 1);
    assert_redacted_frames(0xe0, false, &frames);
}

#[test]
fn confirmed_time_sync_survives_late_write_timeout() {
    use even_protocol::g2::frame::G2Reassembler;

    let session = Session::ready();
    session
        .app
        .perform_action("action.dashboard.g2-send-time-sync".into(), "{}".into())
        .unwrap();
    let writes = session.app.drain_effects();
    let mut reassembler = G2Reassembler::default();
    let mut magic = None;
    for effect in &writes {
        assert_eq!(effect.kind, EffectKind::Write);
        if let Some(packet) = reassembler.feed(&effect.data, None) {
            magic = Reader::new(&packet.payload).int(2);
        }
    }
    session.inbound(0x80, package(128, magic.unwrap(), 128, &[]), 5);
    let before = session.app.snapshot();
    assert_eq!(before.links[0].phase, LinkPhase::Ready);
    assert!(before.links[0].time_synced);
    session
        .app
        .report_effect_result(
            writes[0].effect_id,
            session.generation,
            Some("write timed out".into()),
        )
        .unwrap();
    let after = session.app.snapshot();
    assert_eq!(after.links[0].phase, LinkPhase::Ready);
    assert!(after.links[0].time_synced);
    assert!(after.links[0].error.is_none());
    assert!(session.app.drain_effects().is_empty());
}
