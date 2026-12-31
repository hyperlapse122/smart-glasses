use even_protocol::g2::{mobile_services as mobile, services};
use even_protocol::proto::fields::{Reader, Scalar, Writer};
use even_protocol::util::bytes_to_hex;
use serde_json::json;

fn wire(fields: &[(u32, Scalar<'_>)]) -> Vec<u8> {
    let mut writer = Writer::default();
    for (tag, value) in fields {
        writer.put(*tag, value.clone(), true).unwrap();
    }
    writer.finish()
}

fn numbers(fields: &[(u32, i64)]) -> Vec<u8> {
    let fields = fields
        .iter()
        .map(|&(tag, value)| (tag, Scalar::Int(value)))
        .collect::<Vec<_>>();
    wire(&fields)
}

#[test]
fn preserves_optional_zigzag_sleep_utc_offsets() {
    let legacy = mobile::health_sleep_detail(1, "", 0, 0, &[], None, None).unwrap();
    let body = Reader::new(&legacy).message(7).unwrap();
    assert!(!body.has(6));
    assert!(
        mobile::parse_health(&legacy)["sleep"]
            .get("utcOffsetMinutes")
            .is_none()
    );

    for (offset, encoded) in [(-330, 659), (0, 0), (540, 1080)] {
        let payload = mobile::health_sleep_detail(1, "", 0, 0, &[], None, Some(offset)).unwrap();
        assert_eq!(
            Reader::new(&payload).message(7).unwrap().int(6),
            Some(encoded)
        );
        assert_eq!(
            mobile::parse_health(&payload)["sleep"]["utcOffsetMinutes"],
            offset
        );
    }
}

#[test]
fn packages_generic_fields_and_catalogs_services() {
    let payload = mobile::build_package(7, 9, &[(4, &[8, 1]), (3, &[8, 2])]).unwrap();
    let reader = Reader::new(&payload);
    assert_eq!(mobile::command_id(&payload), 7);
    assert_eq!(mobile::magic(&payload), 9);
    assert_eq!(reader.message(3).unwrap().int(1), Some(2));
    assert_eq!(reader.message(4).unwrap().int(1), Some(1));
    assert_eq!(bytes_to_hex(&payload), "08071009220208011a020802");
    let explicit_zero = mobile::build_package(0, 0, &[]).unwrap();
    assert_eq!(Reader::new(&explicit_zero).int(1), Some(0));
    let catalog: Vec<_> = mobile::service_catalog().collect();
    assert_eq!(catalog.len(), 30);
    assert!(catalog.contains(&(0xe0, "EvenHub")));
}

#[test]
fn round_trips_translate_control_result_notify_and_switches() {
    let full = mobile::translate_control(
        1,
        1,
        Some(b"ko-en"),
        Some(true),
        &[("ko", "Korean"), ("en", "")],
        Some("ko"),
        Some(""),
    )
    .unwrap();
    let packet = services::parse_translate(&full);
    assert_eq!(packet["command_id"], 1);
    let control = &packet["ctrl"];
    assert_eq!(control["cmd"], 1);
    assert_eq!(
        Reader::new(&full).message(3).unwrap().bytes(2),
        Some(b"ko-en".as_slice())
    );
    assert_eq!(control["use_audio"], 1);
    assert_eq!(
        control["lang_list"],
        json!([{"key":"ko","text":"Korean"},{"key":"en","text":""}])
    );
    assert_eq!(control["src_key"], "ko");
    assert_eq!(control["dst_key"], "");

    let open =
        mobile::translate_control(1, 1, Some(b"en-ko"), Some(false), &[], None, None).unwrap();
    assert_eq!(services::parse_translate(&open)["ctrl"]["use_audio"], 0);
    for (cmd, wire) in [
        (2, "080110011a020802"),
        (3, "080110011a020803"),
        (4, "080110011a020804"),
    ] {
        let packet = mobile::translate_control(1, cmd, None, None, &[], None, None).unwrap();
        assert_eq!(bytes_to_hex(&packet), wire);
        assert_eq!(services::parse_translate(&packet)["ctrl"]["cmd"], cmd);
    }

    let result = wire(&[
        (1, Scalar::Text("source")),
        (2, Scalar::Text("target")),
        (3, Scalar::Int(0)),
        (4, Scalar::Int(1)),
        (5, Scalar::Text("speaker")),
    ]);
    let packet = wire(&[(4, Scalar::Bytes(&result))]);
    let result = &services::parse_translate(&packet)["result"];
    assert_eq!(result["src_text"], "source");
    assert_eq!(result["dst_text"], "target");
    assert_eq!(result["end_flag"], 1);
    assert_eq!(result["speaker"], "speaker");

    let notify = wire(&[(5, Scalar::Bytes(&numbers(&[(1, 161), (2, 0)])))]);
    assert_eq!(
        services::parse_translate(&notify)["notify"],
        json!({"cmd":161, "errorCode":0})
    );
    assert_eq!(
        services::parse_translate(&services::translate_lang_switch_request(1, "ja"))["lang_switch_key"],
        "ja"
    );
    assert_eq!(
        services::parse_translate(&services::translate_lang_switch_response(1, 0))["lang_switch_error"],
        0
    );
    assert_eq!(
        services::parse_translate(&services::translate_response(1, 4))["resp_error"],
        4
    );
    assert_eq!(
        services::parse_translate(&services::translate_heartbeat(1))["command_id"],
        255
    );
}

#[test]
fn round_trips_audio_report_control_and_parse_fallbacks() {
    let start = services::parse_audio_report(&mobile::audio_report_start(1));
    assert_eq!(start["ctrl"]["cmd"], 1);
    assert_eq!(start["ctrl"]["promptText"], "Even audio report");
    let stop = services::parse_audio_report(&services::audio_report_stop(1));
    assert_eq!(stop["ctrl"]["cmd"], 2);
    assert!(stop["ctrl"]["promptText"].is_null());
    let notify = wire(&[
        (1, Scalar::Int(161)),
        (4, Scalar::Bytes(&[8, 1])),
        (5, Scalar::Bytes(&[8, 0])),
    ]);
    assert_eq!(
        services::parse_audio_report(&notify)["status_notify"]["result"],
        1
    );
    assert_eq!(mobile::parse_audio_report_comm_error(&notify), Some(0));
    assert_eq!(mobile::parse_audio_report_comm_error(&[]), None);
}

#[test]
fn round_trips_note_requests_control_draft_and_status() {
    let invalid = mobile::parse_note(&services::note_detail_invalid(1, &[0xab, 0xcd]));
    assert_eq!(invalid["ctrl"]["cmd"], 5);
    assert_eq!(invalid["ctrl"]["noteId"], json!([0xab, 0xcd]));
    assert_eq!(
        mobile::parse_note(&services::note_close(1, None))["ctrl"]["cmd"],
        2
    );
    assert_eq!(
        mobile::parse_note(&services::note_refresh(1, None))["ctrl"]["cmd"],
        4
    );

    let page = mobile::parse_note(&services::note_detail_page(
        1,
        &[1],
        2,
        3,
        "page text",
        4,
        5,
        6,
        3,
    ));
    assert_eq!(page["detail_page"]["pageId"], 2);
    assert_eq!(page["detail_page"]["pageText"], "page text");
    assert_eq!(page["detail_page"]["startLine"], 4);
    assert_eq!(page["detail_page"]["requestId"], 5);
    assert_eq!(page["detail_page"]["errorCode"], 6);
    assert_eq!(page["text"], "page text");
    assert_eq!(page["error_code"], 6);

    let detail = wire(&[(1, Scalar::Bytes(&[0x0a, 0xff])), (2, Scalar::Int(7))]);
    let detail = mobile::parse_note(&mobile::build_package(163, 2, &[(8, &detail)]).unwrap());
    assert_eq!(detail["detail_req"]["requestId"], 7);
    assert_eq!(detail["text"], "0AFF");
    let list = numbers(&[(1, 2), (3, 44)]);
    let list = mobile::parse_note(&mobile::build_package(162, 2, &[(7, &list)]).unwrap());
    assert_eq!(list["text"], "dir=2");
    assert!(list["error_code"].is_null());
    let status = numbers(&[(1, 1), (2, 0), (3, 2)]);
    let status = mobile::parse_note(&mobile::build_package(161, 2, &[(11, &status)]).unwrap());
    assert_eq!(status["status_notify"]["status"], 0);
    assert_eq!(status["error_code"], 2);

    let draft = mobile::parse_note(&services::note_draft_asr_result(1, 0, "draft", 2, false, 5));
    assert_eq!(draft["draft_asr"]["text"], "draft");
    assert_eq!(draft["draft_asr"]["isFinal"], false);
    let response = mobile::parse_note(&services::note_comm_resp(1, 161, 0, 166));
    assert_eq!(
        response["comm_resp"],
        json!({"ackedCommand": 161, "errorCode": 0})
    );

    let done = wire(&[
        (1, Scalar::Bytes(&[9])),
        (2, Scalar::Int(1)),
        (3, Scalar::Int(2)),
    ]);
    let done = mobile::parse_note(&mobile::build_package(165, 2, &[(10, &done)]).unwrap());
    assert_eq!(done["load_done"]["startPageId"], 1);
    assert_eq!(done["load_done"]["endPageId"], 2);
    let network = wire(&[(1, Scalar::Int(166)), (16, Scalar::Bytes(&[8, 1]))]);
    assert_eq!(mobile::parse_note(&network)["network_disconnected"], true);
}

#[test]
fn round_trips_quicklist_items_events_and_foreground_parser() {
    let item = services::quicklist_item(
        1,
        &json!({
            "uid":1,"index":2,"isCompleted":true,"timestamp":0x0001_0203_0405_i64,
            "title":"Task","errorCode":0,"tsType":2
        }),
    );
    let item = mobile::parse_quicklist(&item);
    assert_eq!(item["item"]["timestamp"], 0x0001_0203_0405_i64);
    assert_eq!(item["item"]["tsType"], 2);

    let add = mobile::quicklist_add_item(
        1,
        &json!({
            "uid":2,"index":5,"isCompleted":false,"timestamp":0,"title":"Added","errorCode":null,"tsType":0
        }),
    );
    assert_eq!(mobile::parse_quicklist_text(&add).as_deref(), Some("Added"));
    let body = Reader::new(&add).message(3).unwrap();
    assert_eq!(body.int(2), Some(0));
    assert!(!body.has(6));
    assert!(!body.has(7));

    let response = mobile::parse_quicklist(&mobile::quicklist_comm_response(1, 3, 0));
    assert_eq!(response["command_id"], 3);
    assert_eq!(response["comm_resp"]["ackedCommand"], 3);
    assert_eq!(response["comm_resp"]["errorCode"], 0);
    let event = wire(&[
        (1, Scalar::Int(3)),
        (5, Scalar::Bytes(&numbers(&[(1, 1), (2, 9)]))),
    ]);
    let event = mobile::parse_quicklist(&event);
    assert_eq!(event["event"]["event"], 1);
    assert!(event["event"]["errorCode"].is_null());

    let preview = wire(&[(1, Scalar::Text("Title"))]);
    let result = wire(&[
        (1, Scalar::Int(2)),
        (2, Scalar::Int(1)),
        (3, Scalar::Bytes(&preview)),
        (4, Scalar::Text("Done")),
    ]);
    let asr = wire(&[(1, Scalar::Int(1)), (2, Scalar::Text("asr"))]);
    let foreground = wire(&[
        (1, Scalar::Int(6)),
        (8, Scalar::Bytes(&result)),
        (7, Scalar::Bytes(&asr)),
    ]);
    let packet = mobile::parse_quicklist(&foreground);
    let result = &packet["foreground_result"];
    assert_eq!(result["createdCount"], 2);
    assert_eq!(result["outcome"], 1);
    assert_eq!(result["previewTitles"], json!(["Title"]));
    assert_eq!(result["resultText"], "Done");
    assert!(result["errorCode"].is_null());
    assert_eq!(packet["foreground_asr"]["text"], "asr");
    assert_eq!(
        mobile::parse_quicklist_text(&foreground).as_deref(),
        Some("Done")
    );
    let asr = wire(&[(2, Scalar::Text("asr text"))]);
    let foreground = wire(&[(1, Scalar::Int(6)), (7, Scalar::Bytes(&asr))]);
    assert_eq!(
        mobile::parse_quicklist_text(&foreground).as_deref(),
        Some("asr text")
    );
}

#[test]
fn round_trips_health_mult_highlights_sleep_and_descriptions() {
    let mult = services::health_mult(
        1,
        5,
        &json!([{"dataType":5,"value":68}]),
        Some(0),
        Some(100),
        Some(2),
    );
    let mult = mobile::parse_health(&mult);
    assert_eq!(mult["mult"]["dataSet"][0]["value"].as_f64(), Some(68.0));
    assert_eq!(mult["mult"]["errorCode"], 0);
    let highlight = wire(&[
        (1, Scalar::Int(2)),
        (2, Scalar::Text("highlight")),
        (3, Scalar::Int(0)),
    ]);
    let highlights = wire(&[
        (1, Scalar::Bytes(&highlight)),
        (2, Scalar::Int(0)),
        (3, Scalar::Int(0)),
    ]);
    let packet = wire(&[(1, Scalar::Int(4)), (6, Scalar::Bytes(&highlights))]);
    let parsed = mobile::parse_health(&packet);
    assert_eq!(
        parsed["mult_highlight"]["highlights"][0]["text"],
        "highlight"
    );
    assert_eq!(parsed["mult_highlight"]["errorCode"], 0);

    let sleep = mobile::health_sleep_detail(
        1,
        "Good",
        3_000_000_000,
        4_000_000_000,
        &[(1, 10), (2, 90)],
        Some(0),
        None,
    )
    .unwrap();
    let parsed = mobile::parse_health(&sleep);
    assert_eq!(parsed["sleep"]["startAt"], -1_294_967_296);
    assert_eq!(parsed["sleep"]["gradeText"], "Good");
    let single = services::health_single(1, &json!({"dataType":2,"value":10}));
    assert_eq!(
        mobile::describe_health(&single),
        "health single Steps value=10.0 goal=0 duration=0"
    );
    let sleep = mobile::health_sleep_detail(1, "Good", 0, 0, &[(2, 120)], None, None).unwrap();
    assert!(mobile::describe_health(&sleep).contains("asleep=120s"));
    assert_eq!(mobile::health_data_type_label(6), "Blood oxygen");
    assert_eq!(mobile::health_data_type_label(99), "Type 99");
    assert_eq!(mobile::sleep_state_label(1), "Awake");
    assert_eq!(mobile::sleep_state_label(99), "Unknown");
}

#[test]
fn round_trips_sync_info_module_config_notification_ring_and_case() {
    let notify = mobile::build_package(1, 1, &[(3, &[8, 2, 16, 3])]).unwrap();
    assert_eq!(
        mobile::parse_syncinfo(&notify),
        Some(json!({"background_app_id":2,"foreground_app_id":3}))
    );
    let request = services::syncinfo_request(4);
    assert_eq!(Reader::new(&request).int(1), Some(0));
    assert!(!Reader::new(&request).has(3));
    assert_eq!(mobile::parse_syncinfo(&request), None);

    let config = wire(&[(3, Scalar::Bytes(&[8, 2])), (4, Scalar::Bytes(&[8, 0]))]);
    let config = services::parse_module_config(&config);
    assert_eq!(config["language_index"], 2);
    assert_eq!(config["auto_close_value"], 0);

    let control = numbers(&[(1, 1), (2, 0), (3, 5), (4, 0), (5, 1)]);
    let control =
        mobile::parse_notification_control(&wire(&[(3, Scalar::Bytes(&control))])).unwrap();
    assert_eq!(control["notifEnable"], 1);
    assert_eq!(control["avoidDisturbEnable"], 1);
    assert_eq!(control["errorCode"], 0);
    let check = numbers(&[(1, 0x1234_5678), (2, 2), (3, 0)]);
    let packet = wire(&[
        (1, Scalar::Int(1)),
        (3, Scalar::Bytes(&[8, 1, 16, 0])),
        (5, Scalar::Bytes(&[8, 2, 16, 0])),
        (6, Scalar::Bytes(&[8, 1, 16, 0])),
        (7, Scalar::Bytes(&check)),
    ]);
    let packet = mobile::parse_notification_packet(&packet);
    assert_eq!(packet["whitelist_ctrl"]["whitelist_disable"], 1);
    assert_eq!(packet["whitelist_ctrl"]["error_code"], 0);
    assert_eq!(packet["whitelist_check"]["whitelist_crc"], 0x1234_5678);
    assert_eq!(packet["whitelist_check"]["check_status"], 2);
    let control = mobile::notification_control(1, true, false, true, -3).unwrap();
    assert_eq!(
        mobile::parse_notification_control(&control).unwrap()["dispTime"],
        0
    );
    assert!(!Reader::new(&control).message(3).unwrap().has(4));
    let check = mobile::notification_whitelist_check(1, 7).unwrap();
    assert_eq!(mobile::parse_notification_control(&check), None);
    let check = mobile::parse_notification_packet(&check);
    assert_eq!(check["whitelist_check"]["whitelist_crc"], 7);
    assert!(check["whitelist_check"]["check_status"].is_null());
    assert_eq!(
        mobile::command_id(&mobile::notification_whitelist_control(1, true).unwrap()),
        3
    );
    assert_eq!(
        mobile::command_id(&services::notification_comm_response(1, 2, 3)),
        161
    );

    let event = wire(&[
        (1, Scalar::Bytes(&[1, 2])),
        (2, Scalar::Int(3)),
        (3, Scalar::Int(4)),
        (4, Scalar::Int(5)),
    ]);
    let raw = numbers(
        &(1..=17)
            .map(|tag| (tag, i64::from(tag) + 9))
            .collect::<Vec<_>>(),
    );
    let packet = wire(&[
        (1, Scalar::Int(2)),
        (3, Scalar::Bytes(&event)),
        (4, Scalar::Bytes(&raw)),
    ]);
    let ring = services::parse_ring_relay(&packet);
    assert_eq!(ring["event"]["ringMac"], json!([1, 2]));
    assert_eq!(ring["event"]["errorCode"], 5);
    assert_eq!(
        ring["raw_data"],
        json!({
            "battery":10,"chargeStates":11,"hr":12,"hrTimestamp":13,"spo2":14,"spo2Timestamp":15,
            "hrv":16,"hrvTimestamp":17,"temp":18,"steps":24,"actKcal":20,"allKcal":22,
            "tempTimestamp":19,"stepsTimestamp":25,"actKcalTimestamp":21,"allKcalTimestamp":23,"errorCode":26
        })
    );

    let body = numbers(&[(1, 80), (2, 1), (3, 0), (4, 0), (5, 0)]);
    let case = mobile::parse_glasses_case(&wire(&[(3, Scalar::Bytes(&body))]));
    assert_eq!(
        case,
        Some(json!({"soc":80,"chargeStatus":1,"lidStatus":0,"inCaseStatus":0,"errorCode":0}))
    );
    assert_eq!(mobile::parse_glasses_case(&[]), None);
}

#[test]
fn describes_generic_layouts_and_preserves_unknown_service_text() {
    assert!(mobile::GENERIC_LAYOUT_SERVICES.contains(&0x06));
    let payload = mobile::build_package(0, 5, &[(3, &[8, 1]), (18, &[])]).unwrap();
    assert_eq!(
        mobile::describe_layout(0x0b, &payload),
        "cmd=0 magic=5 [ctrl(f3),endSessionReq(f18)]"
    );
    assert_eq!(mobile::describe_layout(0xee, &[1, 2, 3]), "svc=0xee 3B");
}

#[test]
fn switches_diagnostics_to_exponent_form_at_1e7_and_below_1e_minus_3() {
    let large = services::health_single(1, &json!({"value":1e7}));
    let small = services::health_single(1, &json!({"value":0.0009765625}));
    assert!(mobile::describe_health(&large).contains("value=1.0E7"));
    assert!(mobile::describe_health(&small).contains("value=9.765625E-4"));
    assert!(!services::health_single(1, &json!({"value":0})).is_empty());
}

#[test]
fn note_directions_match_official_schema() {
    let note_id: Vec<u8> = (0..16).collect();
    let items = json!([{"noteId":note_id,"displayTime":"10:00","isPinned":true,"title":"Title","summary":"Summary"}]);
    let list = services::note_list_item(5, 1, 1, 0, 0, &items, 0, None, 7, 1);
    let reader = Reader::new(&list);
    assert_eq!(reader.int(1), Some(1));
    assert_eq!(reader.int(2), Some(5));
    let list = reader.message(3).unwrap();
    let item = list.message(7).unwrap();
    assert_eq!(item.bytes(1), Some(note_id.as_slice()));
    assert_eq!(item.text(4).as_deref(), Some("Title"));
    assert_eq!(list.int(10), Some(7));

    let request = mobile::build_package(162, 9, &[(7, &[8, 2, 24, 44])]).unwrap();
    let parsed = mobile::parse_note(&request);
    assert_eq!(parsed["command_id"], 162);
    assert_eq!(parsed["list_req"]["direction"], 2);
    assert_eq!(parsed["list_req"]["requestId"], 44);

    let meta = services::note_detail_meta(1, &[1], "Title", "10:00", false, 3, 12, 0, 5, 2);
    let reader = Reader::new(&meta);
    assert_eq!(reader.int(1), Some(2));
    assert!(reader.has(4));
}

#[test]
fn quicklist_and_health_round_trip() {
    let quicklist = services::quicklist_full_update(
        3,
        &json!([{
            "uid":1,"index":0,"isCompleted":false,"timestamp":0,"title":"Water","errorCode":0,"tsType":0
        }]),
        2,
    );
    let parsed = mobile::parse_quicklist(&quicklist);
    assert_eq!(parsed["command_id"], 2);
    let items = parsed["mult_items"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["title"], "Water");

    let single = services::health_single(
        4,
        &json!({
            "dataType":2,"goal":8000,"value":4321.5,"avgValue":5000.0,"duration":0,
            "errorCode":0,"trend":0,"minValue":100.0,"maxValue":9000.0
        }),
    );
    let parsed = mobile::parse_health(&single);
    assert_eq!(parsed["command_id"], 1);
    assert_eq!(parsed["single"]["value"].as_f64(), Some(4321.5));
    assert_eq!(parsed["single"]["goal"], 8000);
}

#[test]
fn teleprompt_terminal_and_dashboard_shapes() {
    let teleprompt = mobile::teleprompt::start(7, &json!({"totalPages":3,"totalLines":12}));
    let body = Reader::new(&teleprompt).message(3).unwrap();
    assert_eq!(body.int(1), Some(1));
    assert_eq!(body.message(2).unwrap().int(4), Some(3));

    let terminal = mobile::terminal_open(
        9,
        &json!([{"agentId":1,"displayName":"Even AI"}]),
        &json!({"currentSessionId":0,"sessions":[]}),
    );
    let packet = services::parse_terminal(&terminal);
    assert_eq!(packet["command_id"], 1);
    assert_eq!(packet["raw"]["open"]["agents"][0]["displayName"], "Even AI");

    let dashboard =
        mobile::dashboard::weather(2, &json!({"temperature":22.0,"statusString":"Clear"}));
    let reader = Reader::new(&dashboard);
    assert_eq!(reader.int(1), Some(4));
    assert!(reader.message(4).unwrap().message(3).is_some());

    let menu = mobile::menu_send_info(
        4,
        &json!([{"itemType":0,"iconNum":1,"itemName":"Translate","itemAppId":5}]),
    );
    let body = Reader::new(&menu).message(3).unwrap();
    assert_eq!(
        body.message(2).unwrap().text(3).as_deref(),
        Some("Translate")
    );
}

#[test]
fn puts_firmware_dispatch_command_beside_each_payload() {
    let start = mobile::teleprompt::start(7, &json!({}));
    let reader = Reader::new(&start);
    assert_eq!(reader.int(1), Some(1));
    assert!(reader.message(3).is_some());

    let translate = services::parse_translate(&services::translate_mode_switch(4, 2));
    assert_eq!(translate["command_id"], 163);
    assert_eq!(translate["mode"], 2);

    let start = mobile::transcribe_start(8, 3).unwrap();
    let reader = Reader::new(&start);
    assert_eq!(reader.int(1), Some(1));
    assert_eq!(reader.message(3).unwrap().int(2), Some(3));

    let heartbeat = mobile::conversate::heartbeat(9);
    let reader = Reader::new(&heartbeat);
    assert_eq!(reader.int(1), Some(255));
    assert!(reader.has(11));

    let favorites = mobile::navigation_favorite_list(1, &[("Home", 1), ("Work", 2)], 0).unwrap();
    let reader = Reader::new(&favorites);
    assert_eq!(reader.int(1), Some(2));
    let body = reader.message(4).unwrap();
    assert_eq!(body.int(1), Some(2));
    assert_eq!(body.strings(2), ["Home", "Work"]);
    assert_eq!(body.ints(3), [1, 2]);

    let menu = mobile::menu_send_info(2, &json!([]));
    let reader = Reader::new(&menu);
    assert_eq!(reader.int(1), Some(0));
    assert!(reader.has(3));

    let onboarding = mobile::onboarding_config(5, 1, Some(9));
    let reader = Reader::new(&onboarding);
    assert_eq!(reader.int(1), Some(1));
    assert_eq!(
        reader.message(3).unwrap().message(3).unwrap().int(1),
        Some(9)
    );
}

#[test]
fn round_trips_transcribe_conversate_navigation_and_onboarding() {
    let result = services::parse_transcribe(
        &mobile::transcribe_result(2, "hello", true, 0, "speaker").unwrap(),
    );
    assert_eq!(result["command_id"], 2);
    assert_eq!(result["result"]["text"], "hello");
    assert_eq!(result["result"]["endFlag"], 1);
    assert_eq!(result["result"]["speaker"], "speaker");
    let notify = wire(&[(5, Scalar::Bytes(&[8, 3, 16, 4]))]);
    assert_eq!(
        services::parse_transcribe(&notify)["notify"],
        json!({"cmd":3,"errorCode":4})
    );

    let start = mobile::conversate::start(1, &json!({}));
    let settings = Reader::new(&start).message(3).unwrap().message(2).unwrap();
    assert_eq!(settings.int(1), Some(1));
    assert_eq!(settings.int(2), Some(1));
    assert_eq!(settings.int(4), Some(1));

    let notes = mobile::conversate::prep_note_list(
        1,
        &json!({
            "items":[{"id":1,"title":"Note"}],"selectId":2,
            "menuConfig":{"transcribe":1,"aiCue":1,"curLangKey":"en","langKeys":[["en","English"]]}
        }),
    )
    .unwrap();
    let prep = mobile::conversate::parse(&notes);
    let prep = &prep["prep_note_list"];
    assert_eq!(prep["list"][0]["title"], "Note");
    assert_eq!(prep["menuConfig"]["curLangKey"], "en");
    assert_eq!(prep["menuConfig"]["langKeys"], json!([["en", "English"]]));

    let navigation = mobile::navigation_basic_info(
        1,
        &json!({
            "directionSignIndex":2,"distance":"10m","roadName":"Road","spendTime":"5m",
            "remainDistance":"100m","etaTime":"12:00","speed":"20","method":1
        }),
        0,
    )
    .unwrap();
    let reader = Reader::new(&navigation);
    assert_eq!(reader.int(1), Some(7));
    assert_eq!(reader.int(2), Some(1));
    let body = reader.message(5).unwrap();
    assert_eq!(body.int(1), Some(2));
    assert_eq!(body.text(2).as_deref(), Some("10m"));
    assert_eq!(body.int(8), Some(1));
    assert_eq!(body.int(10), Some(0));

    let onboarding = mobile::parse_onboarding(&mobile::onboarding_config(2, 2, Some(9)));
    assert_eq!(onboarding["process_id"], 2);
    assert_eq!(onboarding["sub_process_id"], 9);
    let event = wire(&[(5, Scalar::Bytes(&[8, 1, 16, 7, 24, 1]))]);
    let parsed = mobile::parse_onboarding(&event);
    assert_eq!(parsed["event"], 1);
    assert_eq!(parsed["error_code"], 1);
}

#[test]
fn round_trips_dashboard_news_menu_terminal_logger_and_dashboard_ext() {
    let news = mobile::dashboard::news_widget(
        1,
        &json!([{
            "newsId":1,"title":"Headline","reportTime":100,"source":"Src","content":"Body"
        }]),
    )
    .unwrap();
    assert_eq!(services::parse_dashboard(&news)["command_id"], 4);
    let receive = Reader::new(&news).message(4).unwrap();
    assert_eq!(receive.int(1), Some(3));
    let news = receive
        .message(3)
        .unwrap()
        .message(2)
        .unwrap()
        .message(1)
        .unwrap();
    assert_eq!(
        news.message(3).unwrap().text(2).as_deref(),
        Some("Headline")
    );
    let schedule = mobile::dashboard::schedules(
        1,
        &json!([{
            "scheduleId":1,"title":"Meet","location":"Here","time":"10:00","endTimestamp":5
        }]),
    )
    .unwrap();
    assert_eq!(services::parse_dashboard(&schedule)["command_id"], 4);
    let receive = Reader::new(&schedule).message(4).unwrap();
    assert_eq!(receive.int(1), Some(2));
    let schedules = receive
        .message(3)
        .unwrap()
        .message(2)
        .unwrap()
        .message(3)
        .unwrap();
    assert_eq!(
        schedules.message(3).unwrap().text(2).as_deref(),
        Some("Meet")
    );
    let request = mobile::dashboard::app_request(1, false).unwrap();
    assert_eq!(services::parse_dashboard(&request)["command_id"], 4);
    assert_eq!(
        Reader::new(&request).message(4).unwrap().bytes(4),
        Some([].as_slice())
    );
    let menu = mobile::menu_send_info(
        1,
        &json!([{"itemType":1,"iconNum":2,"itemName":"N","itemAppId":3}]),
    );
    assert_eq!(services::parse_menu(&menu)["items"][0]["itemName"], "N");

    let session = json!({"currentSessionId":2,"sessions":[{"sessionId":2,"title":"Chat","agentId":1,"state":1}]});
    let terminal = mobile::terminal_open(1, &json!([{"agentId":1,"displayName":"AI"}]), &session);
    assert_eq!(
        services::parse_terminal(&terminal)["raw"]["open"]["sessionList"]["sessions"][0]["title"],
        "Chat"
    );
    let switch = services::terminal_operation_result(1, 9, 0);
    let new = services::terminal_operation_result(1, 11, 1);
    assert_eq!(mobile::parse_terminal(&switch)["operation_result"], 0);
    assert_eq!(mobile::parse_terminal(&new)["operation_result"], 1);
    let update = services::terminal_session_list_update(
        1,
        &json!({
            "currentSessionId":3,"sessions":[{"sessionId":3,"title":"New","agentId":2,"state":2}]
        }),
        8,
    );
    assert_eq!(
        services::parse_terminal(&update)["raw"]["sessionListUpdate"]["currentSessionId"],
        3
    );
    let query = mobile::terminal_query(1, 4, "Q?", &[(1, "A"), (2, "B")], 3);
    assert_eq!(
        mobile::parse_terminal(&query)["query_options"],
        json!([[1, "A"], [2, "B"]])
    );

    let names = wire(&[(1, Scalar::Text("a.log")), (1, Scalar::Text("b.log"))]);
    let logger = wire(&[
        (1, Scalar::Int(0)),
        (2, Scalar::Int(1)),
        (3, Scalar::Int(1)),
        (5, Scalar::Text("log")),
        (6, Scalar::Bytes(&names)),
    ]);
    let logger = mobile::parse_logger(&logger);
    assert_eq!(logger["ble_trans_en"], 1);
    assert_eq!(logger["request_names"], json!(["a.log", "b.log"]));
    assert!(mobile::parse_tracepoint(&[8, 0])["result"].is_null());

    let info = wire(&[
        (1, Scalar::Int(1)),
        (2, Scalar::Text("1.0")),
        (3, Scalar::Text("hash")),
    ]);
    let send = numbers(&[(1, 7), (6, 1)]);
    let res = numbers(&[(1, 7), (6, 0)]);
    let text = wire(&[(1, Scalar::Bytes(&[8, 1]))]);
    let image = wire(&[(1, Scalar::Int(2)), (5, Scalar::Bytes(&[1, 2]))]);
    let update = wire(&[(1, Scalar::Bytes(&text)), (2, Scalar::Bytes(&image))]);
    let ctx = numbers(&[(1, 3), (2, 0)]);
    let packet = mobile::build_package(
        4,
        2,
        &[(4, &info), (8, &send), (9, &res), (11, &update), (12, &ctx)],
    )
    .unwrap();
    let parsed = mobile::parse_dashboard_ext(&packet);
    assert_eq!(parsed["pb_info"]["pbFileVersion"], "1.0");
    assert_eq!(parsed["send_file"]["status"], 0);
    assert_eq!(parsed["res_file"]["status"], 0);
    assert_eq!(parsed["widget_ctx"]["subCmd"], 3);
    assert_eq!(parsed["widget_ctx_update"]["imageWidgetPosition"], 2);
    assert_eq!(parsed["widget_ctx_update"]["imageRawDataSize"], 2);
    assert_eq!(parsed["widget_ctx_update"]["textItems"], 1);
}

#[test]
fn teleprompt_and_conversate_command_ids_match_firmware() {
    use mobile::{conversate, teleprompt};

    let teleprompt = [
        teleprompt::close(1),
        teleprompt::file_list(1, &json!([]), 1),
        teleprompt::page_data(1, 0, 0, ""),
        teleprompt::ai_sync(1, 0, 0, 0),
        teleprompt::global_mode_update(1, 1),
        teleprompt::scroll_sync(1, 0, 0),
        teleprompt::mode_switch_response(1, 0),
        teleprompt::heartbeat(1, 0, 0, 0, 0),
    ];
    assert_eq!(
        teleprompt.each_ref().map(|bytes| mobile::command_id(bytes)),
        [1, 2, 3, 4, 5, 165, 169, 255]
    );
    let conversate = [
        conversate::pause(1),
        conversate::prep_note_list(1, &json!({})).unwrap(),
        conversate::tag_data(1, 0, "", "", 0).unwrap(),
        conversate::transcribe_data(1, "a", false),
        conversate::prep_note_packet(1, 0, "a"),
        conversate::interface_switch_response(1, 0, 1, 1),
        conversate::lang_switch_response(1, 0),
        conversate::heartbeat(1),
    ];
    assert_eq!(
        conversate.each_ref().map(|bytes| mobile::command_id(bytes)),
        [1, 3, 5, 6, 7, 165, 167, 255]
    );
}

#[test]
fn keeps_conversate_magic_separate_from_control_opcodes() {
    assert_eq!(
        bytes_to_hex(&mobile::conversate::close(1)),
        "080110011a020802"
    );
    assert_eq!(
        bytes_to_hex(&mobile::conversate::start(7, &json!({}))),
        "080110071a0e0801120a08011001180020012800"
    );
}

#[test]
fn sends_a_compressed_dashboard_layout_fragment() {
    let payload = services::dashboard_ext_send_file(
        13,
        0x1234,
        5000,
        1,
        &[0x00, 0x01, 0x7f, 0x80, 0xff, 0x55, 0xaa],
        1,
        Some(4094),
    );
    assert_eq!(
        bytes_to_hex(&payload),
        "0805100d421608b4241088271801200128fe1f320700017f80ff55aa"
    );
}

#[test]
fn encodes_a_widget_context_response() {
    let payload = mobile::dashboard_ext_widget_ctx_response(19, 2, 2, 5, 77, 3);
    assert_eq!(
        bytes_to_hex(&payload),
        "08091013620c0802100018022005284d3003"
    );
}

#[test]
fn reads_back_every_widget_context_response_field() {
    let payload = mobile::dashboard_ext_widget_ctx_response(19, 2, 2, 5, 77, 3);
    let packet = mobile::parse_dashboard_ext(&payload);
    assert_eq!(packet["command_id"], 9);
    assert_eq!(packet["magic"], 19);
    assert_eq!(
        packet["widget_ctx"],
        json!({
            "subCmd":2,"status":0,"widgetPositionIndex":2,"userExtIndex":5,
            "mapSessionId":77,"mapFragmentIndex":3
        })
    );
}
