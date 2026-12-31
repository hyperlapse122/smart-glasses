use even_protocol::{
    crc::crc32_ieee_default,
    g2::{frame, image, services as wire},
    proto::fields::{Reader, Scalar, Writer},
};
use even_sdk::{CompanionSession, DeviceRole, EffectKind, LinkPhase, hub::local::*, mock};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::{Value, json};
use std::{io::Write, sync::Arc};

const EPOCH_2107_MS: i64 = 4_323_283_200_000;

fn empty_engine() -> LocalHubEngine {
    LocalHubEngine::new(None, None, Some(vec![]), Some(vec![])).unwrap()
}

fn note(id: i64, title: &str, body: &str) -> LocalHubNote {
    LocalHubNote {
        id,
        title: title.into(),
        body: body.into(),
    }
}

#[test]
fn notes_keep_stable_pages_blank_bodies_and_signed_wire_ids() {
    let engine = empty_engine();
    let lines: Vec<_> = (1..=17).map(|i| format!("line {i}")).collect();
    engine
        .add_note(Some("Paged".into()), lines.join("\r\n"), Some(42))
        .unwrap();
    let pages = engine.note_pages(42);
    assert_eq!(pages.len(), 3);
    for (i, page) in pages.iter().enumerate() {
        assert_eq!(page.key, format!("note:42:page:{i}"));
        assert_eq!(page.start_line, i as u32 * 8);
        assert_eq!(page.line_count, if i == 2 { 1 } else { 8 });
        assert_eq!(page.total_pages, 3);
        assert_eq!(page.total_lines, 17);
    }
    assert_eq!(pages[2].text, "line 17");
    assert_eq!(
        engine.note_page(42, 1).unwrap().text,
        lines[8..16].join("\n")
    );
    assert!(engine.note_page(42, 99).is_none());
    let blank = local_hub_note_pages(note(1, "Blank", ""), 8).unwrap();
    assert_eq!(
        (
            blank[0].key.as_str(),
            blank[0].line_count,
            blank[0].text.as_str()
        ),
        ("note:1:page:0", 1, "")
    );
    assert!(local_hub_note_pages(note(1, "Blank", ""), 0).is_err());

    let id = i64::MAX - 1;
    let bytes = [
        0, 0, 0, 0, 0, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe,
    ];
    engine
        .add_note(Some("Big".into()), "Hello".into(), Some(id))
        .unwrap();
    assert_eq!(local_hub_note_id_bytes(id), bytes);
    assert_eq!(parse_local_hub_note_id(bytes.to_vec()), Some(id));
    assert_eq!(
        parse_local_hub_note_id(local_hub_note_id_bytes(i64::MIN)),
        Some(i64::MIN)
    );
    assert_eq!(parse_local_hub_note_id(format!("n{id}").into_bytes()), None);
    let mut bad_prefix = bytes;
    bad_prefix[0] = 1;
    assert_eq!(parse_local_hub_note_id(bad_prefix.to_vec()), None);
    assert_eq!(
        engine.find_note_by_wire_id(bytes.to_vec()).unwrap().title,
        "Big"
    );
    assert_eq!(
        engine.note_entries()[1].note_id,
        "00000000000000007FFFFFFFFFFFFFFE"
    );
    assert_eq!(
        engine
            .add_note(None, "Next".into(), None)
            .unwrap()
            .unwrap()
            .id,
        i64::MAX
    );
    assert_eq!(
        engine
            .add_note(None, "Wrapped".into(), None)
            .unwrap()
            .unwrap()
            .id,
        1
    );
    assert!(engine.delete_note(42));
    assert!(!engine.delete_note(42));
}

#[test]
fn local_clock_and_teleprompt_have_stable_inputs_and_page_keys() {
    let now = 1_767_366_245_000;
    let seoul = LocalHubEngine::new(Some("ko-KR".into()), None, None, None).unwrap();
    let ny = LocalHubEngine::new(Some("en-US".into()), None, None, None).unwrap();
    let snapshot = seoul.snapshot(now, 540).unwrap();
    assert_eq!(snapshot.locale, "ko-KR");
    assert_eq!(snapshot.timezone_offset_minutes, 540);
    assert_eq!(snapshot.now_ms, now);
    assert_eq!(snapshot.unix_seconds, now / 1000);
    assert!(
        snapshot.time_text.contains("00:04"),
        "{}",
        snapshot.time_text
    );
    assert!(ny.snapshot(now, -300).unwrap().time_text.contains("10:04"));
    assert_eq!(seoul.session_seed(), "offline-r1");

    let engine = empty_engine();
    assert_eq!(engine.scripts()[0].id, "demo");
    let script = engine.set_custom_script(
        "Launch script".into(),
        "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine".into(),
    );
    assert_eq!(script.id, "custom");
    let pages = engine.teleprompt_pages("custom".into());
    assert_eq!(
        pages.iter().map(|p| p.line_count).collect::<Vec<_>>(),
        [4, 4, 1]
    );
    assert_eq!(pages[2].text, "nine");
    assert_eq!(
        engine.teleprompt_page("unknown".into(), 2).unwrap().key,
        "teleprompt:custom:page:2"
    );
    assert!(engine.teleprompt_page("custom".into(), 3).is_none());
}

#[test]
fn quicklist_mutations_and_64_bit_wire_timestamps() {
    let engine = empty_engine();
    let first = engine.add_task("Buy milk".into(), false).unwrap().unwrap();
    let payload = engine.quicklist_sync_packet(7, 1, EPOCH_2107_MS);
    let packet = Reader::new(&payload);
    let item = packet.message(4).unwrap().message(3).unwrap();
    assert_eq!(packet.int(1), Some(2));
    assert_eq!(item.int(1), Some(first.id));
    assert_eq!(item.int(4), Some(EPOCH_2107_MS));
    assert_eq!(item.text(5).as_deref(), Some("Buy milk"));
    let second = engine.add_task("Task B".into(), true).unwrap().unwrap();
    assert_eq!((first.id, second.id), (1, 2));
    assert!(engine.set_task_done(first.id, None).unwrap().done);
    assert!(!engine.set_task_done(second.id, Some(false)).unwrap().done);
    let updated = LocalHubTask {
        id: first.id,
        text: "Renamed".into(),
        done: true,
    };
    engine.upsert_task(updated.clone()).unwrap();
    assert_eq!(engine.snapshot(0, 0).unwrap().quicklist[0], updated);
    let only = LocalHubTask {
        id: 99,
        text: "Only".into(),
        done: true,
    };
    engine.replace_tasks(vec![only.clone()]).unwrap();
    assert_eq!(engine.snapshot(0, 0).unwrap().quicklist, vec![only]);
}

#[test]
fn offline_samples_and_input_helpers_preserve_original_data() {
    let engine = empty_engine();
    let snapshot = engine.snapshot(EPOCH_2107_MS, 540).unwrap();
    assert_eq!(snapshot.weather.city, "Seoul");
    assert_eq!(snapshot.events[0].title, "Design review");
    assert_eq!(snapshot.events.len(), 3);
    let translations = local_hub_translation_samples("en-ko".into());
    assert_eq!(translations[0].src, "Hello");
    assert_eq!(translations[0].dst, "[Mock KO] Hello");
    assert_eq!(translations[2].src, "Tell me today's schedule");
    assert_eq!(
        local_hub_transcription_chunks(false).concat(),
        "Hello. Starting the Even dictation demo. Try recording today's meeting notes.",
    );
    assert_eq!(
        local_hub_transcription_chunks(true).concat(),
        "Today's meeting starts at 10 AM with the design review.",
    );
    let conversation = local_hub_conversation_samples();
    assert_eq!(conversation.tags, ["GENERAL", "KEY", "KEY", "KEY"]);
    assert_eq!(conversation.lines.len(), 4);
    assert_eq!(
        mock::mock_conversate_summary(vec!["Hi".into(), "Hello".into()]),
        "Conversation summary: Hi / Hello"
    );
    assert_eq!(local_hub_health_metrics()[0].value, 4321);
    let sleep = local_hub_sleep(EPOCH_2107_MS);
    assert_eq!(sleep.end_at - sleep.start_at, 28_800);
    assert_eq!(
        sleep.segments.iter().map(|s| s.duration_sec).sum::<u32>(),
        28_800
    );
    assert_eq!(local_hub_menu_items().last().unwrap().app_id, 0xe0);
    assert!(local_hub_ai_answer(String::new(), EPOCH_2107_MS, 540).contains("3 events"));

    assert_eq!(
        local_hub_text_chunks("Hi 👋🏽 there".into(), 3).unwrap(),
        ["Hi ", "👋🏽 ", "the", "re"]
    );
    assert_eq!(local_hub_text_chunks(String::new(), 3).unwrap(), [""]);
    assert!(local_hub_text_chunks(String::new(), 0).is_err());
    for (input, min, max, expected) in [
        ("42", -100, 100, 42),
        (" 0x10 ", -100, 100, 7),
        ("abc", -100, 100, 7),
        ("99999999999999999999", -100, 100, 7),
        ("100", 0, 10, 10),
        ("-5", 0, 10, 0),
    ] {
        assert_eq!(parse_local_hub_integer(input.into(), 7, min, max), expected);
    }
}

#[test]
fn local_persistence_filters_fields_and_round_trips_only_domain_rows() {
    let engine = empty_engine();
    assert!(engine.restore(None).is_ok());
    assert!(engine.restore(Some("null".into())).is_ok());
    assert!(engine.add_note(None, "   ".into(), None).unwrap().is_none());
    engine
        .add_note(Some("T\u{1}".into()), "x".repeat(10_050), Some(i64::MAX))
        .unwrap();
    engine.add_task("q".repeat(500), false).unwrap();
    assert_eq!(
        sanitize_local_hub_text("a\0b\u{7}c\r\nd\te".into(), 100),
        "abc\nd\te"
    );
    assert_eq!(sanitize_local_hub_text("abc😀def".into(), 4), "abc😀");
    engine.set_custom_script("Private draft".into(), String::new());

    let payload = engine.persisted_json();
    let saved: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        saved,
        json!({
            "version": 1,
            "notes": [{"id":"9223372036854775807","title":"T","body":"x".repeat(10_000)}],
            "quicklist": [{"id":"1","text":"q".repeat(200),"done":false}]
        })
    );
    let reloaded = empty_engine();
    reloaded.restore(Some(payload.clone())).unwrap();
    assert_eq!(reloaded.persisted_json(), payload);
    assert_eq!(reloaded.snapshot(0, 0).unwrap().persistence_error, None);
    assert_eq!(reloaded.scripts()[0].id, format!("n{}", i64::MAX));

    let invalids = [
        (json!([]), "root_not_object"),
        (
            json!({"version":2,"notes":[],"quicklist":[]}),
            "unsupported_version",
        ),
        (
            json!({"version":1,"notes":[],"quicklist":[],"token":"secret"}),
            "disallowed_root_field",
        ),
        (
            json!({"version":1,"notes":"x","quicklist":[]}),
            "notes_not_array",
        ),
        (
            json!({"version":1,"notes":vec![json!({"id":"1","title":"a","body":"b"}); 201],"quicklist":[]}),
            "too_many_notes",
        ),
        (
            json!({"version":1,"notes":[{"id":9007199254740993_i64,"title":"t","body":"b"}],"quicklist":[]}),
            "invalid_note_id",
        ),
        (
            json!({"version":1,"notes":[{"id":"1","title":"t","body":"b","extra":true}],"quicklist":[]}),
            "invalid_note_field",
        ),
        (
            json!({"version":1,"notes":[{"id":"1","title":"t","body":"x".repeat(20_001)}],"quicklist":[]}),
            "note_text_too_long",
        ),
        (
            json!({"version":1,"notes":[],"quicklist":[{"id":"1","text":"t","done":"yes"}]}),
            "invalid_quicklist_entry",
        ),
    ];
    for (raw, reason) in invalids {
        assert!(
            reloaded
                .restore(Some(raw.to_string()))
                .unwrap_err()
                .to_string()
                .contains(reason)
        );
        assert_eq!(reloaded.persisted_json(), payload);
        assert_eq!(
            reloaded
                .snapshot(0, 0)
                .unwrap()
                .persistence_error
                .as_deref(),
            Some(reason)
        );
    }
    reloaded.set_persistence_error(Some("load_failed: disk unreadable".into()));
    assert_eq!(
        reloaded
            .snapshot(0, 0)
            .unwrap()
            .persistence_error
            .as_deref(),
        Some("load_failed: disk unreadable")
    );
    reloaded.set_persistence_error(None);
    assert_eq!(reloaded.snapshot(0, 0).unwrap().persistence_error, None);
}

#[test]
fn rejected_capacity_mutations_leave_the_complete_payload_loadable() {
    let notes = (1..=200).map(|id| note(id, "Title", "Body")).collect();
    let tasks: Vec<_> = (1..=200)
        .map(|id| LocalHubTask {
            id,
            text: format!("Task {id}"),
            done: false,
        })
        .collect();
    let engine = LocalHubEngine::new(None, None, Some(notes), Some(tasks.clone())).unwrap();
    let before = engine.persisted_json();
    assert!(engine.add_note(None, "overflow".into(), None).is_err());
    assert!(engine.add_task("overflow".into(), false).is_err());
    let mut oversized = tasks;
    oversized.push(LocalHubTask {
        id: 201,
        text: "overflow".into(),
        done: true,
    });
    assert!(engine.replace_tasks(oversized).is_err());
    assert_eq!(engine.persisted_json(), before);
    assert!(engine.set_task_done(200, None).unwrap().done);
    assert_eq!(engine.snapshot(0, 0).unwrap().quicklist.len(), 200);

    let engine = empty_engine();
    for _ in 0..26 {
        engine
            .add_note(None, "😀".repeat(10_000), None)
            .unwrap()
            .unwrap();
    }
    let before = engine.persisted_json();
    assert!(engine.add_note(None, "😀".repeat(10_000), None).is_err());
    assert_eq!(engine.persisted_json(), before);
    let reloaded = empty_engine();
    reloaded.restore(Some(before)).unwrap();
    assert_eq!(reloaded.snapshot(0, 0).unwrap().notes.len(), 26);
}

fn chunk(bytes: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = bytes.len();
    bytes.extend_from_slice(kind);
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(&crc32_ieee_default(&bytes[start..]).to_be_bytes());
}

fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::best());
    zlib.write_all(raw).unwrap();
    zlib.finish().unwrap()
}

fn png_file(
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
    extra: &[(&[u8; 4], &[u8])],
    compressed: &[u8],
) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[depth, color, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    for (kind, data) in extra {
        chunk(&mut png, kind, data);
    }
    let (first, second) = compressed.split_at(compressed.len() / 2);
    chunk(&mut png, b"IDAT", first);
    chunk(&mut png, b"IDAT", second);
    chunk(&mut png, b"IEND", &[]);
    png
}

#[test]
fn png_round_trips_raw_inputs_and_evenhub_bmp() {
    let argb = vec![0xffff0000, 0xff00ff00, 0xff0000ff, 0x80ffffff];
    let from_argb = normalize_local_hub_image(LocalHubImageInput::Argb {
        width: 2,
        height: 2,
        pixels: argb.clone(),
    })
    .unwrap();
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    assert_eq!(from_argb.rgba, rgba);
    let mut transparent = rgba.clone();
    transparent[15] = 0;
    let encoded_rgba = encode_local_hub_png_rgba(2, 2, transparent.clone()).unwrap();
    assert_eq!(
        decode_local_hub_png(encoded_rgba).unwrap().rgba,
        transparent
    );
    let encoded = encode_local_hub_png_argb(2, 2, argb).unwrap();
    let from_png = normalize_local_hub_image(LocalHubImageInput::Png { bytes: encoded }).unwrap();
    assert_eq!(from_png.rgba, rgba);
    let from_rgba = normalize_local_hub_image(LocalHubImageInput::Rgba {
        width: 2,
        height: 2,
        bytes: rgba,
    })
    .unwrap();
    assert_eq!(from_rgba, from_png);
    assert_eq!(
        local_hub_png_data_uri(vec![0, 1, 2, 3, 4]),
        "data:image/png;base64,AAECAwQ="
    );

    let bmp = image::build_bmp(3, 2, |x, y| (x + y * 3) as u8).unwrap();
    let expected: Vec<u8> = (0..6).flat_map(|i| [i * 17, i * 17, i * 17, 255]).collect();
    let from_bmp = normalize_local_hub_image(LocalHubImageInput::Bmp {
        width: 3,
        height: 2,
        bytes: bmp.clone(),
    })
    .unwrap();
    assert_eq!(from_bmp.rgba, expected);
    let tile = || even_sdk::G2ImageTile {
        id: "tile".into(),
        x: 0,
        y: 0,
        width: 3,
        height: 2,
        bmp: bmp.clone(),
    };
    assert_eq!(
        normalize_local_hub_image(LocalHubImageInput::Tile { tile: tile() }).unwrap(),
        from_bmp
    );
    let decoded = decode_local_hub_png(encode_local_hub_tile_png(tile()).unwrap()).unwrap();
    assert_eq!(
        (decoded.width, decoded.height, decoded.color_type),
        (3, 2, 6)
    );
    assert_eq!(decoded.rgba, expected);
}

#[test]
fn png_expands_transparency_at_original_sample_depth() {
    type PngCase<'a> = (
        u32,
        u8,
        u8,
        &'a [(&'a [u8; 4], &'a [u8])],
        &'a [u8],
        &'a [u8],
    );
    let cases: &[PngCase<'_>] = &[
        (
            3,
            8,
            2,
            &[(b"tRNS", &[0, 10, 0, 20, 0, 30])],
            &[0, 10, 20, 30, 10, 20, 31, 1, 2, 3],
            &[10, 20, 30, 0, 10, 20, 31, 255, 1, 2, 3, 255],
        ),
        (
            2,
            16,
            2,
            &[(b"tRNS", &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc])],
            &[
                0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbd,
            ],
            &[0x12, 0x56, 0x9a, 0, 0x12, 0x56, 0x9a, 255],
        ),
        (
            3,
            8,
            0,
            &[(b"tRNS", &[0, 7])],
            &[0, 7, 8, 7],
            &[7, 7, 7, 0, 8, 8, 8, 255, 7, 7, 7, 0],
        ),
        (
            2,
            16,
            0,
            &[(b"tRNS", &[0x40, 0x01])],
            &[0, 0x40, 0x01, 0x40, 0x02],
            &[0x40, 0x40, 0x40, 0, 0x40, 0x40, 0x40, 255],
        ),
        (
            2,
            4,
            0,
            &[(b"tRNS", &[0, 5])],
            &[0, 0x5f],
            &[0x55, 0x55, 0x55, 0, 255, 255, 255, 255],
        ),
        (
            3,
            8,
            3,
            &[
                (b"PLTE", &[255, 0, 0, 0, 255, 0, 0, 0, 255]),
                (b"tRNS", &[0, 128]),
            ],
            &[0, 0, 1, 2],
            &[255, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255],
        ),
    ];
    for &(width, depth, color, extra, raw, expected) in cases {
        let decoded =
            decode_local_hub_png(png_file(width, 1, depth, color, extra, &zlib(raw))).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.color_type),
            (width, 1, color)
        );
        assert_eq!(decoded.rgba, expected, "depth {depth} color {color}");
    }
    let raw: Vec<_> = (0..8)
        .flat_map(|y| {
            [0].into_iter()
                .chain((0..32).flat_map(move |x| [x * 8, y * 32, 128, 255]))
        })
        .collect();
    let decoded = decode_local_hub_png(png_file(32, 8, 8, 6, &[], &zlib(&raw))).unwrap();
    assert_eq!(
        decoded.rgba,
        raw.as_chunks::<129>()
            .0
            .iter()
            .flat_map(|row| row[1..].iter().copied())
            .collect::<Vec<_>>()
    );
}

#[test]
fn png_and_bmp_reject_bad_bounds_crc_and_truncated_streams() {
    let bomb = zlib(&vec![0; 4 * 1024 * 1024]);
    assert!(bomb.len() < 8192);
    let error = decode_local_hub_png(png_file(1, 1, 8, 6, &[], &bomb)).unwrap_err();
    assert!(error.to_string().contains("inflates beyond the 5 bytes"));
    let full = zlib(&vec![0; 260]);
    let truncated =
        decode_local_hub_png(png_file(16, 4, 8, 6, &[], &full[..full.len() / 2])).unwrap_err();
    assert!(truncated.to_string().contains("unexpected EOF"));
    let short = decode_local_hub_png(png_file(16, 5, 8, 6, &[], &full)).unwrap_err();
    assert!(short.to_string().contains("truncated PNG pixel data"));
    let palette = png_file(1, 1, 2, 3, &[(b"PLTE", &[255, 0, 0])], &zlib(&[0, 0x40]));
    assert!(
        decode_local_hub_png(palette)
            .unwrap_err()
            .to_string()
            .contains("palette index 1")
    );
    let mut corrupt = full;
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(decode_local_hub_png(png_file(16, 4, 8, 6, &[], &corrupt)).is_err());
    let mut bad_crc = png_file(1, 1, 8, 6, &[], &zlib(&[0, 0, 0, 0, 0]));
    *bad_crc.last_mut().unwrap() ^= 1;
    assert!(
        decode_local_hub_png(bad_crc)
            .unwrap_err()
            .to_string()
            .contains("CRC mismatch")
    );
    assert!(decode_local_hub_png(vec![1, 2, 3]).is_err());
    assert!(encode_local_hub_png_rgba(2, 2, vec![0; 4]).is_err());
    assert!(
        normalize_local_hub_image(LocalHubImageInput::Argb {
            width: 0,
            height: 2,
            pixels: vec![]
        })
        .is_err()
    );
    assert!(
        normalize_local_hub_image(LocalHubImageInput::Bmp {
            width: 288,
            height: 144,
            bytes: vec![0; 40]
        })
        .is_err()
    );
}

#[test]
fn image_scale_preview_and_tiles_keep_geometry_and_quantization() {
    let large = LocalHubImageInput::Argb {
        width: 1152,
        height: 576,
        pixels: vec![0; 1152 * 576],
    };
    let scaled = scale_local_hub_image(large, 576, 288).unwrap();
    assert_eq!((scaled.width, scaled.height), (576, 288));
    let small = LocalHubImageInput::Argb {
        width: 100,
        height: 50,
        pixels: vec![0; 100 * 50],
    };
    let scaled = scale_local_hub_image(small, 576, 288).unwrap();
    assert_eq!((scaled.width, scaled.height), (100, 50));

    let original = image::sample_pixels(576, 288).unwrap();
    let tiles = even_sdk::g2_page_tiles(original.clone(), 576, 288).unwrap();
    assert_eq!(tiles.len(), 4);
    for tile in tiles {
        let fragments = image::fragments(&tile.id, &tile.bmp, 4096).unwrap();
        assert!(fragments.iter().all(|fragment| fragment.data.len() <= 4096));
        assert_eq!(
            fragments
                .iter()
                .flat_map(|f| f.data.iter().copied())
                .collect::<Vec<_>>(),
            tile.bmp
        );
    }
    let full_preview = local_hub_grayscale_preview(LocalHubImageInput::Argb {
        width: 576,
        height: 288,
        pixels: original,
    })
    .unwrap();
    let full_preview = decode_local_hub_png(full_preview).unwrap();
    assert_eq!((full_preview.width, full_preview.height), (576, 288));

    let image = prepare_local_hub_sample_image().unwrap();
    assert_eq!((image.width, image.height), (576, 256));
    assert_eq!(
        image.tiles.iter().map(|t| (t.x, t.y)).collect::<Vec<_>>(),
        [(0, 32), (288, 32), (0, 160), (288, 160)]
    );
    let decoded = decode_local_hub_png(image.preview_png.clone()).unwrap();
    assert_eq!(
        (decoded.width, decoded.height, decoded.color_type),
        (576, 256, 0)
    );
    assert_eq!(
        image.preview_data_uri,
        local_hub_png_data_uri(image.preview_png)
    );
    for tile in image.tiles {
        let bmp = normalize_local_hub_image(LocalHubImageInput::Tile { tile }).unwrap();
        assert_eq!((bmp.width, bmp.height), (288, 128));
    }
    let oversized = LocalHubImageInput::Png {
        bytes: vec![0; 2 * 1024 * 1024 + 1],
    };
    assert!(
        prepare_local_hub_image(oversized, String::new())
            .err()
            .unwrap()
            .to_string()
            .contains("exceeds limit")
    );
}

const RIGHT: DeviceRole = DeviceRole::G2Right;
const NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";

fn inbound(app: &CompanionSession, generation: u64, service: u8, payload: &[u8], now: i64) {
    for packet in frame::encode_frame(payload, service, 0, 247, now as u8, 2, 1) {
        app.receive_notification(RIGHT, generation, NOTIFY.into(), packet, now)
            .unwrap();
    }
}

fn writes(app: &CompanionSession, service: u8) -> Vec<Vec<u8>> {
    let mut reassembler = frame::G2Reassembler::default();
    app.drain_effects()
        .into_iter()
        .filter(|e| e.kind == EffectKind::Write)
        .filter_map(|e| reassembler.feed(&e.data, None))
        .filter(|msg| msg.sid == service)
        .map(|msg| {
            assert!(msg.crc_ok);
            msg.payload
        })
        .collect()
}

fn ready_session() -> (CompanionSession, u64) {
    let app = CompanionSession::new();
    app.set_clock(1_797_504_000, 540).unwrap();
    app.connect(RIGHT, "peer".into()).unwrap();
    let generation = app.drain_effects()[0].generation;
    app.report_connected(RIGHT, generation, 247).unwrap();
    app.report_subscribed(RIGHT, generation, None).unwrap();
    app.report_subscribed(RIGHT, generation, None).unwrap();
    for (i, (sid, cmd, field, body)) in [
        (0x80, 4, 3, &[][..]),
        (0x80, 5, 4, &[][..]),
        (0x80, 128, 128, &[][..]),
        (0x09, 2, 4, &[8, 1][..]),
    ]
    .into_iter()
    .enumerate()
    {
        let packets = writes(&app, sid);
        assert_eq!(packets.len(), 1, "handshake service {sid}");
        let request = Reader::new(&packets[0]);
        assert_eq!(request.int(1), Some(cmd));
        let mut writer = Writer::default();
        writer
            .put(1, Scalar::Int(cmd), true)
            .unwrap()
            .put(2, Scalar::Int(request.int(2).unwrap()), true)
            .unwrap()
            .put(field, Scalar::Bytes(body), true)
            .unwrap();
        inbound(&app, generation, sid, &writer.finish(), i as i64 + 1);
    }
    assert_eq!(app.snapshot().links[0].phase, LinkPhase::Ready);
    (app, generation)
}

#[test]
fn prepared_gallery_image_sends_only_after_page_ack_and_matches_wire_fragments() {
    let (app, generation) = ready_session();
    let oversized = app.show_local_hub_image_with_limit(
        LocalHubImageInput::Png {
            bytes: vec![0; 4096],
        },
        "Oversized".into(),
        1024,
    );
    assert!(
        oversized
            .err()
            .unwrap()
            .to_string()
            .contains("exceeds limit 1024B")
    );
    assert!(writes(&app, 0xe0).is_empty());

    let prepared = app
        .show_local_hub_image(
            LocalHubImageInput::Rgba {
                width: 12,
                height: 8,
                bytes: [200, 100, 50, 255].repeat(96),
            },
            "Tiny image".into(),
        )
        .unwrap();
    assert_eq!((prepared.width, prepared.height), (12, 8));
    assert_eq!(
        &decode_local_hub_png(prepared.preview_png).unwrap().rgba[..4],
        &[119, 119, 119, 255]
    );
    let first = writes(&app, 0xe0);
    assert_eq!(first.len(), 1);
    let create = wire::parse_evenhub(&first[0]);
    assert_eq!(create["cmd"], 0);
    assert!(!app.snapshot().hub_page_open);
    app.tick(9).unwrap();
    assert!(writes(&app, 0xe0).is_empty());

    let ack = wire::evenhub_ack(1, create["magic"].as_i64().unwrap(), 4, 0, None).unwrap();
    let mut now = 10;
    inbound(&app, generation, 0xe0, &ack, now);
    assert!(app.snapshot().hub_page_open);
    for (i, tile) in prepared.tiles.iter().enumerate() {
        for (index, expected) in tile.bmp.chunks(4096).enumerate() {
            let packets = writes(&app, 0xe0);
            let fragments: Vec<_> = packets
                .iter()
                .map(|p| Reader::new(p))
                .filter(|p| p.int(1) == Some(3))
                .collect();
            assert_eq!(fragments.len(), 1);
            let request = &fragments[0];
            let raw = request.message(5).unwrap();
            assert_eq!(raw.int(1), Some(10 + i as i64));
            assert_eq!(raw.int(6).unwrap_or(0), index as i64);
            assert_eq!(raw.bytes(8).unwrap(), expected);
            let ack = wire::evenhub_ack(4, request.int(2).unwrap(), 6, 4, None).unwrap();
            inbound(&app, generation, 0xe0, &ack, now);
            now += 160;
            app.tick(now).unwrap();
        }
    }
    assert_eq!(app.snapshot().hub_fragments_sent, 20);
    assert_eq!(
        app.snapshot().hub_bytes_sent,
        prepared
            .tiles
            .iter()
            .map(|t| t.bmp.len() as u64)
            .sum::<u64>()
    );
    assert!(!app.snapshot().hub_image_active);
}

#[test]
fn shared_notes_publish_to_the_connected_session_without_local_radio_dependency() {
    let engine = Arc::new(empty_engine());
    let id = 9_007_199_254_740_993_i64;
    engine
        .add_note(Some("Daily".into()), "Review".into(), Some(id))
        .unwrap();
    let (app, generation) = ready_session();
    app.sync_local_hub_notes(engine.clone()).unwrap();
    inbound(
        &app,
        generation,
        0x12,
        &wire::note_list_request(9, 2, None, 45, 162),
        10,
    );
    let packets = writes(&app, 0x12);
    let first = wire::parse_note(&packets[0]);
    assert_eq!(
        first["list_item"]["items"][0]["noteId"],
        json!(local_hub_note_id_bytes(id))
    );
    app.disconnect(RIGHT).unwrap();
    assert_eq!(engine.find_note(id).unwrap().body, "Review");
    assert!(
        app.show_local_hub_image(
            LocalHubImageInput::Argb {
                width: 1,
                height: 1,
                pixels: vec![0]
            },
            "image".into()
        )
        .is_err()
    );
    assert!(writes(&app, 0xe0).is_empty());
}
