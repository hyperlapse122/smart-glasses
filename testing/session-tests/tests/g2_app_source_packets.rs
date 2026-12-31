mod g2_app_source_support;

use even_protocol::{
    g2::{image, services as wire},
    proto::fields::{Reader, Scalar, Writer},
};
use even_sdk::{dashboard::layout::*, hub::local::*};
use g2_app_source_support::{Session, body, commands};
use serde_json::json;

const EPOCH_2107: i64 = 4_323_283_200;
const BIG_NOTE_ID: i64 = i64::MAX - 1;
const BIG_NOTE_BYTES: [u8; 16] = [
    0, 0, 0, 0, 0, 0, 0, 0, 127, 255, 255, 255, 255, 255, 255, 254,
];

#[test]
fn note_list_metadata_and_pages_keep_the_signed_64_bit_id() {
    let session = Session::ready();
    let note = LocalHubNote {
        id: BIG_NOTE_ID,
        title: "Long id".into(),
        body: "One\nTwo\nThree".into(),
    };
    let engine =
        std::sync::Arc::new(LocalHubEngine::new(None, None, Some(vec![note]), None).unwrap());
    session.app.sync_local_hub_notes(engine.clone()).unwrap();
    session.inbound(0x12, wire::note_list_request(55, 0, None, 3, 162), 10);
    let packets = session.writes(0x12);
    assert_eq!(commands(&packets), [1, 1]);
    let first = body(&packets[0], 3);
    assert_eq!(first.int(1), Some(1));
    assert_eq!(first.int(2), Some(1));
    assert_eq!(first.int(3).unwrap_or_default(), 0);
    assert_eq!(first.int(4).unwrap_or_default(), 0);
    assert_eq!(first.int(10), Some(3));
    let items = first.messages(7);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].bytes(1), Some(BIG_NOTE_BYTES.as_slice()));
    assert_eq!(items[0].text(4).as_deref(), Some("Long id"));
    let end = body(&packets[1], 3);
    assert_eq!(end.int(4), Some(1));
    assert!(end.messages(7).is_empty());

    session.inbound(
        0x12,
        wire::note_detail_request(56, &BIG_NOTE_BYTES, 4, 163),
        11,
    );
    let meta = body(&session.writes(0x12)[0], 4);
    assert_eq!(meta.bytes(1), Some(BIG_NOTE_BYTES.as_slice()));
    assert_eq!(meta.text(2).as_deref(), Some("Long id"));
    assert_eq!(meta.int(5), Some(1));
    assert_eq!(meta.int(6), Some(3));
    assert_eq!(meta.int(7), None);
    assert_eq!(meta.int(8), Some(4));

    session.inbound(
        0x12,
        wire::note_page_request(57, &BIG_NOTE_BYTES, 0, 5, 164),
        12,
    );
    let page = body(&session.writes(0x12)[0], 5);
    assert_eq!(
        engine.note_page(BIG_NOTE_ID, 0).unwrap().key,
        format!("note:{BIG_NOTE_ID}:page:0")
    );
    assert_eq!(page.bytes(1), Some(BIG_NOTE_BYTES.as_slice()));
    assert_eq!(page.int(2).unwrap_or_default(), 0);
    assert_eq!(page.int(3), Some(3));
    assert_eq!(page.text(4).as_deref(), Some("One\nTwo\nThree"));
    assert_eq!(page.int(5).unwrap_or_default(), 0);
    assert_eq!(page.int(6), Some(5));
    assert_eq!(page.int(7), None);

    session.inbound(0x12, wire::note_page_request(58, b"nope", 0, 6, 164), 13);
    let missing = body(&session.writes(0x12)[0], 5);
    assert!(engine.find_note_by_wire_id(b"nope".to_vec()).is_none());
    assert_eq!(missing.int(7), Some(7));
}

#[test]
fn translation_result_mode_menu_onboarding_and_quicklist_use_source_fields() {
    let session = Session::ready();
    session.send(
        "translate-send-result",
        json!({"source":"Hello","target":"안녕","endFlag":true}),
    );
    let packets = session.writes(5);
    assert_eq!(commands(&packets), [2]);
    let result = body(&packets[0], 4);
    assert_eq!(result.text(1).as_deref(), Some("Hello"));
    assert_eq!(result.text(2).as_deref(), Some("안녕"));
    assert_eq!(result.int(3).unwrap_or_default(), 0);
    assert_eq!(result.int(4), Some(1));

    let menu: Vec<_> = local_hub_menu_items()
        .into_iter()
        .map(|item| {
            json!({
                "itemName": item.item_name,
                "itemType": item.item_type,
                "iconNum": item.icon_num,
                "itemAppId": item.app_id,
            })
        })
        .collect();
    session.send("push-menu-info", json!({"items": menu}));
    let packets = session.writes(3);
    let items = body(&packets[0], 3).messages(2);
    assert!(!items.is_empty());
    assert!(!items[0].text(3).unwrap().is_empty());

    session.send("send-onboarding", json!({"processId":2,"subProcessId":4}));
    let packets = session.writes(0x10);
    assert_eq!(commands(&packets), [1]);
    let config = body(&packets[0], 3);
    assert_eq!(config.int(1), Some(2));
    assert_eq!(config.message(3).unwrap().int(1), Some(4));

    let engine = LocalHubEngine::new(
        None,
        None,
        None,
        Some(vec![
            LocalHubTask {
                id: 1,
                text: "First".into(),
                done: false,
            },
            LocalHubTask {
                id: 2,
                text: "Second".into(),
                done: false,
            },
        ]),
    )
    .unwrap();
    let list = body(&engine.quicklist_sync_packet(20, 1, EPOCH_2107 * 1000), 4);
    let items = list.messages(3);
    assert_eq!(items.len(), 2);
    assert!(items[1].int(1).unwrap() > items[0].int(1).unwrap());

    session.send("translate-mode-switch", json!({"mode":2}));
    let packets = session.writes(5);
    assert_eq!(commands(&packets), [163]);
    assert_eq!(body(&packets[0], 6).int(1), Some(2));
}

#[test]
fn teleprompt_catalog_and_start_use_four_line_pages() {
    let session = Session::ready();
    let engine = LocalHubEngine::new(None, None, None, None).unwrap();
    let script = engine.set_custom_script("Script".into(), "a\nb\nc\nd\ne".into());
    let page = engine.teleprompt_page(script.id.clone(), 0).unwrap();
    assert_eq!(page.key, "teleprompt:custom:page:0");
    assert_eq!(page.line_count, 4);

    session.send(
        "teleprompt-present",
        json!({"fileId":script.id,"title":script.title,"text":script.body}),
    );
    let packets = session.writes(6);
    assert_eq!(commands(&packets), [1, 3]);
    let settings = body(&packets[0], 3).message(2).unwrap();
    assert_eq!(settings.int(4), Some(2));
    assert_eq!(settings.int(5), Some(5));
    assert_eq!(settings.int(9), Some(4));
    let first = body(&packets[1], 5);
    assert_eq!(first.int(1).unwrap_or_default(), 0);
    assert_eq!(first.int(2), Some(4));
    assert_eq!(first.text(3).as_deref(), Some("a\nb\nc\nd"));

    session.send("teleprompt-request-file-list", json!({}));
    let packets = session.writes(6);
    assert!(
        body(&packets[0], 4)
            .messages(1)
            .iter()
            .any(|entry| entry.text(1).as_deref() == Some("custom"))
    );
}

#[test]
fn dashboard_and_health_packets_preserve_64_bit_seconds_in_2107() {
    let session = Session::ready();
    let latest = EPOCH_2107;
    session.app.set_clock(latest, 540).unwrap();
    let engine = LocalHubEngine::new(None, None, None, None).unwrap();
    let snapshot = engine.snapshot(latest * 1000, 540).unwrap();
    session.send("push-dashboard-demo", json!({}));
    let packets = session.writes(1);
    assert_eq!(commands(&packets), [4, 4]);
    let weather = body(&packets[0], 4)
        .message(3)
        .unwrap()
        .message(1)
        .unwrap()
        .message(1)
        .unwrap();
    assert!((weather.float(1).unwrap() - snapshot.weather.temp_c as f32).abs() < 0.0001);
    let timestamp = weather.int(4).unwrap();
    assert_eq!(timestamp, latest);
    assert!(timestamp > i64::from(u32::MAX));
    let schedules = body(&packets[1], 4)
        .message(3)
        .unwrap()
        .message(2)
        .unwrap()
        .message(3)
        .unwrap()
        .messages(3);
    assert_eq!(schedules.len(), snapshot.events.len());
    assert!(schedules[0].int(5).unwrap() > latest);

    session.send("push-health-snapshot", json!({}));
    let packets = session.writes(14);
    assert_eq!(commands(&packets), [1, 2, 5]);
    let single = body(&packets[0], 3);
    assert_eq!(single.int(1), Some(2));
    assert_eq!(single.int(2), Some(8000));
    assert_eq!(single.float(3), Some(4321.0));
    assert_eq!(body(&packets[1], 4).messages(2).len(), 3);
    let sleep = body(&packets[2], 7);
    assert_eq!(sleep.int(2), Some(EPOCH_2107 - 28800));
    assert_eq!(sleep.int(3), Some(EPOCH_2107));
    let offset_zigzag = sleep.int(6).unwrap();
    assert_eq!((offset_zigzag >> 1) ^ -(offset_zigzag & 1), 540);
    assert_eq!(
        sleep
            .messages(4)
            .iter()
            .map(|segment| segment.int(2).unwrap())
            .sum::<i64>(),
        28800
    );
    assert!(!sleep.text(1).unwrap().is_empty());
}

#[test]
fn evenhub_image_and_menu_packets_follow_the_tile_and_fragment_layout() {
    let tiles = image::Grid::LENS
        .render(&image::sample_pixels(576, 288).unwrap(), 576, 288)
        .unwrap();
    let images: Vec<_> = tiles[..2]
        .iter()
        .enumerate()
        .map(|(index, tile)| {
            json!({
                "id":10+index, "name":format!("img{index}"),
                "width":tile.width,"height":tile.height,"x":tile.x,"y":tile.y,
            })
        })
        .collect();
    let images = json!(images);
    let create = wire::evenhub_create_image_page(
        "A title that is too long",
        &images,
        wire::PAGE_WIDGET_ID,
        77,
        201,
    )
    .unwrap();
    assert_eq!(Reader::new(&create).int(1).unwrap_or_default(), 0);
    let create = body(&create, 3);
    assert_eq!(create.int(5), Some(10000));
    assert_eq!(create.int(7), Some(77));
    assert_eq!(create.int(1), Some(3));
    let containers = create.messages(4);
    assert_eq!(containers.len(), 2);
    let dims: Vec<_> = containers
        .iter()
        .map(|item| {
            (
                item.int(5).unwrap(),
                item.text(6).unwrap(),
                item.int(3).unwrap(),
                item.int(4).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        dims,
        [(10, "img0".into(), 288, 144), (11, "img1".into(), 288, 144)]
    );

    let tile = &tiles[0];
    let fragments = image::fragments(&tile.id, &tile.bmp, image::SAFE_FRAGMENT_SIZE).unwrap();
    let first = &fragments[0];
    let fragment = wire::evenhub_image_raw_data(
        202,
        10,
        "img0",
        77,
        tile.bmp.len() as i64,
        0,
        first.index as i64,
        first.data.len() as i64,
        first.data,
    );
    assert_eq!(Reader::new(&fragment).int(1), Some(3));
    let raw = body(&fragment, 5);
    assert_eq!(raw.text(2).as_deref(), Some("img0"));
    assert_eq!(raw.int(3), Some(77));
    assert_eq!(raw.int(4), Some(tile.bmp.len() as i64));
    assert_eq!(raw.int(6).unwrap_or_default(), 0);
    assert_eq!(raw.int(7), Some(first.data.len() as i64));
    assert_eq!(raw.bytes(8), Some(first.data));
    assert!(raw.bytes(8).unwrap().len() <= 4096);

    let rebuild = wire::evenhub_rebuild_page("Rebuild", Some(&images), None, None, None, 203);
    assert_eq!(Reader::new(&rebuild).int(1), Some(7));
    assert_eq!(body(&rebuild, 7).messages(4).len(), 2);

    let menu = wire::evenhub_create_menu_page(
        "Menu",
        &json!([{"name":"One"},{"name":"Two"}]),
        wire::PAGE_WIDGET_ID,
        9,
        204,
    );
    assert_eq!(Reader::new(&menu).int(1).unwrap_or_default(), 0);
    let menu = body(&menu, 3);
    assert_eq!(menu.int(7), Some(9));
    let names: Vec<_> = menu
        .message(6)
        .unwrap()
        .messages(1)
        .iter()
        .map(|item| item.text(1).unwrap())
        .collect();
    assert_eq!(names, ["One", "Two"]);
}

#[test]
fn dashboard_ext_layout_round_trips_and_fragments_at_4094_bytes() {
    let layout = DashboardLayout {
        pos: Some(2),
        widget_seq: vec![0, 2, 3, 7],
        user_ext_cfg: vec![DashboardWidget {
            name: "Custom".into(),
            widget_position_index: 3,
            mini: true,
            layout_x: 4,
            layout_y: 6,
            layout_height: 40,
            layout_length: 200,
            ..Default::default()
        }],
        ..Default::default()
    };
    let file = encode_dashboard_layout(layout);
    assert!(!file.bytes.is_empty());
    let parsed = parse_dashboard_layout(file.bytes.clone()).unwrap();
    assert_eq!(parsed.version, "1.0.0");
    assert_eq!(parsed.pos, 2);
    assert_eq!(file.rejection, None);
    assert_eq!(body(&file.bytes, 8).int(6), Some(3));
    assert_eq!(parsed.widget_seq, [0, 2, 3, 7]);
    assert_eq!(parsed.user_ext_names, ["Custom"]);
    assert_eq!(parsed.hash, file.hash);
    assert_eq!(parsed.hash.len(), 31);
    let fragments = dashboard_fragments(file.bytes.clone(), None).unwrap();
    assert!(fragments.iter().all(|fragment| fragment.len() <= 4094));
    assert_eq!(fragments.concat(), file.bytes);
    if file.bytes.len() > 4094 {
        assert!(fragments.len() > 1);
    }
    let large = vec![1; 4095];
    let boundary = dashboard_fragments(large.clone(), None).unwrap();
    assert_eq!(boundary.iter().map(Vec::len).collect::<Vec<_>>(), [4094, 1]);
    assert_eq!(boundary.concat(), large);
}

#[test]
fn app_service_ids_and_int64_stay_stable() {
    for (name, id) in [
        ("Dashboard", 0x01),
        ("Menu", 0x03),
        ("Notification", 0x04),
        ("Translate", 0x05),
        ("Teleprompt", 0x06),
        ("EvenAI", 0x07),
        ("Navigation", 0x08),
        ("G2Setting", 0x09),
        ("Transcribe", 0x0a),
        ("Conversate", 0x0b),
        ("Quicklist", 0x0c),
        ("SyncInfo", 0x0d),
        ("Health", 0x0e),
        ("Onboarding", 0x10),
        ("Note", 0x12),
        ("AudioReport", 0x13),
        ("DashboardExt", 0x1f),
        ("ModuleConfig", 0x20),
        ("Terminal", 0x30),
        ("GlassesCase", 0x81),
        ("RingRelay", 0x91),
        ("EvenHub", 0xe0),
    ] {
        assert_eq!(wire::sid_by_name(name), Some(id), "{name}");
        assert_eq!(wire::sid_name(id), Some(name));
    }
    let mut writer = Writer::default();
    writer.put(1, Scalar::Int(9_000_000_000_000), true).unwrap();
    assert_eq!(
        Reader::new(&writer.finish()).int(1),
        Some(9_000_000_000_000)
    );
}

#[test]
fn navigation_route_and_terminal_session_keep_the_source_fields() {
    let route = Session::ready();
    route.send(
        "navigation-start",
        json!({"destination":"Office","transportMode":2}),
    );
    assert_eq!(commands(&route.writes(8)), [5, 2]);
    for now in (2004..=12004).step_by(2000) {
        route.app.tick(now).unwrap();
        let packets = route.writes(8);
        if now == 12004 {
            assert_eq!(commands(&packets), [7, 0, 11]);
            assert!(route.app.snapshot().navigation.arrived);
            let basic = body(&packets[0], 5);
            assert_eq!(basic.text(2).as_deref(), Some("20m"));
            assert_eq!(basic.text(5).as_deref(), Some("0m"));
            assert_eq!(basic.int(8), Some(2));
        } else {
            assert_eq!(commands(&packets), [7, 0]);
            assert!(!route.app.snapshot().navigation.arrived);
        }
    }

    let terminal = Session::ready();
    terminal.inbound(0x30, wire::terminal_display_state(21, 1, 5, 0, 167), 5);
    terminal.send(
        "terminal-ask",
        json!({"prompt":"Initial", "sessionId":5,"answer":"Initial"}),
    );
    terminal.writes(0x30);
    terminal.app.tick(2005).unwrap();
    terminal.writes(0x30);
    terminal.send(
        "terminal-open-demo",
        json!({"agents":["Even AI", "Translator"]}),
    );
    let packets = terminal.writes(0x30);
    assert_eq!(commands(&packets), [1]);
    let open = body(&packets[0], 3);
    let first = &open.messages(1)[0];
    assert_eq!(first.int(1), Some(1));
    assert_eq!(first.text(2).as_deref(), Some("Even AI"));
    let list = open.message(2).unwrap();
    assert_eq!(list.int(1), Some(5));
    let current = &list.messages(2)[0];
    assert_eq!(current.int(1), Some(5));
    assert_eq!(current.int(3), Some(1));

    // Content IDs are allocated by the SDK. Three prior prompts reserve IDs 1–6.
    terminal.inbound(0x30, wire::terminal_display_state(22, 1, 5, 0, 167), 2006);
    for _ in 0..3 {
        terminal.send(
            "terminal-ask",
            json!({"prompt":"Previous", "sessionId":5,"answer":"Earlier"}),
        );
        terminal.writes(0x30);
    }
    terminal.send(
        "terminal-ask",
        json!({"prompt":"Explain","sessionId":5,"answer":"A".repeat(50)}),
    );
    let packets = terminal.writes(0x30);
    assert_eq!(commands(&packets), [8, 5, 4, 5, 5, 4]);
    let list = body(&packets[0], 10);
    assert_eq!(list.int(1), Some(5));
    assert_eq!(list.messages(2).len(), 1);
    let first = &list.messages(2)[0];
    assert_eq!(first.int(1), Some(5));
    assert_eq!(first.text(2).as_deref(), Some("Explain"));
    assert_eq!(first.int(4), Some(2));
    for (index, id, kind, text) in [
        (1, 7, 1, "Explain".to_owned()),
        (3, 8, 2, "A".repeat(40)),
        (4, 8, 2, "A".repeat(50)),
    ] {
        let content = body(&packets[index], 7);
        assert_eq!(content.int(1), Some(5));
        assert_eq!(content.int(2), Some(id));
        assert_eq!(content.int(3), Some(kind));
        assert_eq!(content.text(4), Some(text));
    }
    for (index, state) in [(2, 4), (5, 1)] {
        let update = body(&packets[index], 6);
        assert_eq!(update.int(1), Some(5));
        assert_eq!(update.int(2), Some(state));
    }
}

#[test]
fn transcription_and_conversate_emit_bounded_text_and_prep_notes() {
    let session = Session::ready();
    let transcribe = local_hub_transcription_chunks(false);
    let text = transcribe.concat();
    session.send("transcribe-start", json!({"text":text}));
    let packets = session.writes(0x0a);
    assert_eq!(body(&packets[0], 3).int(1), Some(1));
    let results: Vec<_> = packets
        .iter()
        .filter_map(|p| Reader::new(p).message(4))
        .collect();
    assert_eq!(results.len(), transcribe.len());
    let last = results.last().unwrap();
    assert_eq!(last.int(3), Some(1));
    assert_eq!(last.text(1).as_deref(), Some(text.as_str()));
    assert_eq!(last.int(2), None);

    let unicode = "한국어🙂🌏".repeat(8);
    session.send("transcribe-start", json!({"text":unicode}));
    let unicode_results: Vec<_> = session
        .writes(0x0a)
        .iter()
        .filter_map(|p| Reader::new(p).message(4))
        .collect();
    let mut previous = String::new();
    for result in unicode_results {
        let part = result.text(1).unwrap();
        let new = part.strip_prefix(&previous).unwrap();
        assert!(new.chars().count() <= 14);
        previous = part;
    }
    assert_eq!(previous, unicode);

    session.send("conversate-start", json!({"demo":true}));
    let start = session.writes(0x0b);
    assert_eq!(commands(&start), [1]);
    let settings = body(&start[0], 3).message(2).unwrap();
    assert_eq!(settings.int(1), Some(1));
    assert!((0..=255).contains(&settings.int(5).unwrap()));
    session.inbound(0x0d, wire::syncinfo_notify(55, 0, 11), 10);
    let mut turns = Vec::new();
    let mut tags = Vec::new();
    for now in [2110, 2190, 2790, 2870, 3470, 3550, 4150] {
        session.app.tick(now).unwrap();
        for packet in session.writes(0x0b) {
            let reader = Reader::new(&packet);
            if let Some(turn) = reader.message(8) {
                turns.push(turn.text(1).unwrap());
            }
            if let Some(tag) = reader.message(7) {
                tags.push(tag.text(3).unwrap());
            }
        }
    }
    assert_eq!(turns, local_hub_conversation_samples().lines);
    assert!(!tags.is_empty());
    assert!(tags.iter().all(|tag| !tag.is_empty()));

    let note = LocalHubNote {
        id: BIG_NOTE_ID,
        title: "Long id".into(),
        body: "One\nTwo\nThree".into(),
    };
    let engine = LocalHubEngine::new(None, None, Some(vec![note]), None).unwrap();
    session
        .app
        .sync_local_hub_notes(std::sync::Arc::new(engine))
        .unwrap();
    session.inbound(0x0b, wire::conversate_prep_note_list_request(24, 2), 4160);
    let packets = session.writes(0x0b);
    assert_eq!(commands(&packets), [3]);
    let prep = body(&packets[0], 5);
    assert_eq!(prep.int(2), Some(-2));
    assert_eq!(prep.messages(1)[0].int(1), Some(-2));
    assert_eq!(prep.messages(1)[0].text(2).as_deref(), Some("Long id"));
    assert_eq!(prep.message(3).unwrap().text(4).as_deref(), Some("ko"));
}

#[test]
fn sleep_uses_offset_at_onset_across_midnight_and_dst() {
    let session = Session::ready();
    // 2026-03-08 11:00 UTC. New York changed from -05:00 to -04:00 at 07:00 UTC.
    let wake = 1_772_967_600;
    session
        .app
        .set_clock_with_sleep_offset(wake, -240, -300)
        .unwrap();
    session.send("push-health-snapshot", json!({}));
    let packets = session.writes(14);
    let sleep = body(&packets[2], 7);
    let zigzag = sleep.int(6).unwrap();
    assert_eq!((zigzag >> 1) ^ -(zigzag & 1), -300);
    assert_eq!(sleep.int(2), Some(wake - 28800));
    assert_eq!(sleep.int(3), Some(wake));
    assert!(
        session
            .app
            .set_clock_with_sleep_offset(wake, -240, 1441)
            .is_err()
    );
}
