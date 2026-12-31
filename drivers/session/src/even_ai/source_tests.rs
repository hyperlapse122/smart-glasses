use super::tests::{action, ready};
use super::*;
use crate::{EffectKind, G2_NOTIFY, G2_RENDER_NOTIFY, g2};
use base64::{Engine, engine::general_purpose::STANDARD};

fn snapshot(s: &CompanionSession) -> Value {
    serde_json::from_str(&s.even_ai_snapshot()).unwrap()
}

fn audio_fixture(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../audio/fixtures")
        .join(name);
    let file = std::fs::File::open(path).unwrap();
    serde_json::from_reader(file).unwrap()
}

fn fixture() -> Vec<u8> {
    let fixture: Value = audio_fixture("valid-packet-204.json");
    STANDARD
        .decode(fixture["packetBase64"].as_str().unwrap())
        .unwrap()
}

fn notify(s: &CompanionSession, sid: u8, payload: Vec<u8>, now: i64) {
    for data in g2::encode_frame(&payload, sid, 0, 247, 8, 2, 1) {
        s.receive_notification(DeviceRole::G2Right, 3, G2_NOTIFY.into(), data, now)
            .unwrap();
    }
}

fn audio_writes(s: &CompanionSession) -> Vec<Value> {
    writes(s, 0xe0)
        .into_iter()
        .filter(|packet| packet["cmd"] == 15)
        .collect()
}

fn hub_ack(s: &CompanionSession, command: i64, field: u32, magic: i64, code: i64, now: i64) {
    notify(
        s,
        0xe0,
        wire::evenhub_ack(command, magic, field, code, None).unwrap(),
        now,
    );
}

fn mic(s: &CompanionSession, packet: Vec<u8>, now: i64) {
    s.receive_notification(DeviceRole::G2Left, 2, G2_RENDER_NOTIFY.into(), packet, now)
        .unwrap();
}

fn with_left(s: &CompanionSession) {
    let mut state = s.inner.lock().unwrap();
    state.links[1].snapshot.phase = LinkPhase::Ready;
    state.links[1].snapshot.generation = 2;
}

fn writes(s: &CompanionSession, service: u8) -> Vec<Value> {
    let mut reassembler = g2::G2Reassembler::default();
    s.drain_effects()
        .into_iter()
        .filter(|effect| effect.kind == EffectKind::Write)
        .filter_map(|effect| reassembler.feed(&effect.data, None))
        .filter(|message| message.sid == service)
        .map(|message| {
            assert!(message.crc_ok);
            if service == 0xe0 {
                wire::parse_evenhub(&message.payload)
            } else {
                serde_json::from_str(&decode_even_ai_packet(message.payload).unwrap()).unwrap()
            }
        })
        .collect()
}

#[test]
fn wake_configuration_is_per_generation_and_exit_is_idempotent() {
    let s = ready();
    s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
    let before = snapshot(&s);
    action(&s, "initialize", json!({})).unwrap();
    action(&s, "initialize", json!({})).unwrap();
    let first = writes(&s, 7);
    assert_eq!(first.len(), 3);
    for exit in &first[..2] {
        assert_eq!(exit["ctrl"]["status"], 3);
        assert_eq!(exit["sessionId"].as_i64().unwrap_or(0), 0);
    }
    assert_ne!(first[0]["magic"], first[1]["magic"]);
    assert_eq!(first[2]["config"]["voiceSwitch"], 0);
    assert_eq!(before["voiceEnabled"], Value::Null);
    assert_eq!(snapshot(&s)["voiceEnabled"], true);
    with_left(&s);
    notify(
        &s,
        7,
        wire::evenai_ctrl(8, 1, 3_045_033_448, Some(1), Some(1), 0),
        100,
    );
    s.tick(180).unwrap();
    s.tick(5180).unwrap();
    assert_eq!(s.inner.lock().unwrap().effects.len(), 2);
    let firmware = writes(&s, 7);
    assert_eq!(firmware.len(), 2);
    assert_eq!(firmware[1]["sessionId"], 3_045_033_448_u64);
    assert_eq!(firmware[1]["heartbeat"]["hbCnt"], 1);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    action(&s, "exit", json!({})).unwrap();
    action(&s, "exit", json!({})).unwrap();
    let exit = writes(&s, 7);
    assert_eq!(exit.len(), 1);
    assert_eq!(exit[0]["ctrl"]["status"], 3);
    assert_eq!(exit[0]["sessionId"], 3_045_033_448_u64);
    s.disconnect(DeviceRole::G2Right).unwrap();
    let mut state = s.inner.lock().unwrap();
    state.links[0].snapshot.phase = LinkPhase::Ready;
    state.links[0].snapshot.generation = 4;
    drop(state);
    action(&s, "initialize", json!({})).unwrap();
    assert_eq!(writes(&s, 7)[2]["config"]["voiceSwitch"], 0);
}

#[test]
fn capture_uses_only_the_acknowledged_window_and_releases_only_owned_audio() {
    for manual in [false, true] {
        let s = ready();
        assert!(action(&s, "start-capture", json!({})).is_err());
        with_left(&s);
        mic(&s, fixture(), 0);
        action(&s, "audio-stop", json!({})).unwrap();
        writes(&s, 0xe0);
        let duration = 200;
        if manual {
            s.perform_action("action.ai.g2-audio-start".to_owned(), "{}".to_owned())
                .unwrap();
            action(&s, "audio-start", json!({})).unwrap();
        }
        action(&s, "start-capture", json!({"durationMs":duration})).unwrap();
        let page = &writes(&s, 0xe0)[0];
        assert_eq!(page["cmd"], 0);
        let page_magic = page["magic"].as_i64().unwrap();
        hub_ack(&s, 1, 4, page_magic + 1, 0, 1);
        assert!(writes(&s, 0xe0).is_empty());
        hub_ack(&s, 1, 4, page_magic, 0, 2);
        let enable = &writes(&s, 0xe0)[0];
        assert_eq!(enable["cmd"], 15);
        let enable_magic = enable["magic"].as_i64().unwrap();
        mic(&s, fixture(), 200);
        assert_eq!(snapshot(&s)["mic"]["armed"], false);
        hub_ack(&s, 16, 19, enable_magic, 1, 250);
        assert_eq!(snapshot(&s)["mic"]["armed"], true);

        mic(&s, fixture(), 449);
        assert!(s.take_even_ai_capture().is_none());
        s.tick(450).unwrap();
        let exact: Value = serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap();
        let pcm = exact["pcm"].as_array().unwrap();
        assert_eq!(pcm.len(), 4800);
        assert_eq!(
            json!(s.take_even_ai_capture().unwrap()),
            json!(&pcm[3200..])
        );
        assert!(s.take_even_ai_capture().is_none());
        assert_eq!(audio_writes(&s).len(), usize::from(!manual));
        assert_eq!(snapshot(&s)["mic"]["armed"], manual);
        if manual {
            action(&s, "start-capture", json!({"durationMs":25})).unwrap();
            s.tick(475).unwrap();
            assert_eq!(snapshot(&s)["error"], "no_fresh_audio");
            assert!(s.take_even_ai_capture().is_none());
            assert_eq!(snapshot(&s)["mic"]["armed"], true);
            assert!(audio_writes(&s).is_empty());
            s.perform_action("action.ai.g2-audio-stop".to_owned(), "{}".to_owned())
                .unwrap();
            action(&s, "audio-stop", json!({})).unwrap();
            assert_eq!(audio_writes(&s).len(), 1);
        }
    }
}

#[test]
fn microphone_stop_ignores_late_packets_and_enable_ack_and_expires_waiters() {
    let s = ready();
    with_left(&s);
    action(&s, "start-capture", json!({})).unwrap();
    let page = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 1, 4, page, 0, 10);
    let enable = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    action(&s, "cancel-capture", json!({})).unwrap();
    assert_eq!(writes(&s, 0xe0)[0]["cmd"], 15);
    mic(&s, fixture(), 20);
    hub_ack(&s, 16, 19, enable, 1, 30);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);
    assert_eq!(snapshot(&s)["error"], "capture_cancelled");
    let exact: Value = serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap();
    assert_eq!(exact["stats"]["packets"], 1);

    assert!(s.take_even_ai_capture().is_none());
    s.tick(3100).unwrap();
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
    action(&s, "audio-start", json!({})).unwrap();
    let active = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    assert_ne!(active, enable);
    s.disconnect(DeviceRole::G2Left).unwrap();
    hub_ack(&s, 16, 19, active, 1, 3110);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
}

#[test]
fn stale_hub_page_is_recreated_once_and_stats_are_throttled() {
    let s = ready();
    with_left(&s);
    s.inner.lock().unwrap().hub.page_open = true;
    action(&s, "audio-start", json!({})).unwrap();
    let enable = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, enable, 0, 10);
    let page = &writes(&s, 0xe0)[0];
    assert_eq!(page["cmd"], 0);
    hub_ack(&s, 1, 4, page["magic"].as_i64().unwrap(), 0, 20);
    let retry = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, retry, 1, 30);
    assert_eq!(snapshot(&s)["mic"]["armed"], true);
    mic(&s, fixture(), 100);
    mic(&s, fixture(), 125);
    mic(&s, fixture(), 150);
    assert_eq!(snapshot(&s)["mic"]["stats"]["packets"], 1);
    let exact: Value = serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap();
    assert_eq!(exact["stats"]["packets"], 3);
    s.tick(200).unwrap();
    assert_eq!(snapshot(&s)["mic"]["stats"]["packets"], 3);
}

#[test]
fn firmware_vad_captures_the_pcm_between_start_and_end() {
    let s = ready();
    with_left(&s);
    action(&s, "set-auto-capture", json!({"enable":true})).unwrap();
    notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 10);
    mic(&s, fixture(), 20);
    notify(&s, 7, wire::evenai_vad(10, 1, 7, 0), 30);
    mic(&s, fixture(), 40);
    notify(&s, 7, wire::evenai_vad(11, 2, 7, 0), 50);
    mic(&s, fixture(), 60);
    let exact: Value = serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap();
    assert_eq!(
        json!(s.take_even_ai_capture().unwrap()),
        json!(&exact["pcm"].as_array().unwrap()[1600..3200])
    );
    assert!(s.take_even_ai_capture().is_none());
}

#[test]
fn device_packets_update_conversation_and_answer_home_requests() {
    let s = ready();
    with_left(&s);
    action(&s, "set-auto-capture", json!({"enable":true})).unwrap();
    notify(&s, 7, wire::evenai_ctrl(3, 1, 7, Some(2), Some(1), 0), 10);
    assert_eq!(snapshot(&s)["triggerSource"], 2);
    notify(&s, 7, wire::evenai_vad(4, 1, 7, 0), 11);
    assert_eq!(snapshot(&s)["mic"]["capturing"], true);
    notify(&s, 7, wire::evenai_vad(5, 3, 7, 0), 12);
    assert_eq!(snapshot(&s)["mic"]["capturing"], false);
    assert_eq!(snapshot(&s)["error"], "vad_timeout");

    notify(&s, 7, wire::evenai_prompt(1, 7, 7, 5, 6, "", 0), 13);
    assert_eq!(snapshot(&s)["device"]["prompt"]["promptType"], 7);
    assert_eq!(snapshot(&s)["error"], "evenai_prompt_type: 7");
    notify(
        &s,
        7,
        wire::evenai_reply(1, 7, "Hel", 0, 1, 0, 0, 5, 9007199254740993, 0),
        14,
    );
    assert_eq!(snapshot(&s)["lastAnswer"], "Hel");
    notify(
        &s,
        7,
        wire::evenai_reply(2, 7, "lo", 1, 1, 0, 1, 5, 9007199254740995, 0),
        15,
    );
    assert_eq!(snapshot(&s)["lastAnswer"], "Hello");
    assert_eq!(snapshot(&s)["turnId"], 5);
    notify(
        &s,
        7,
        wire::evenai_ask(4, 7, "Device ASR text", 0, 0, 0, 0, 0, 0, 0),
        16,
    );
    assert_eq!(snapshot(&s)["lastQuestion"], "Device ASR text");

    for setting in [1, 0] {
        notify(&s, 7, wire::evenai_config(1, setting, 1, 0, 1, 30, 7), 17);
        assert_eq!(snapshot(&s)["voiceEnabled"], setting == 0);
    }
    notify(&s, 7, wire::evenai_comm_response(10, 7, 5), 18);
    assert_eq!(snapshot(&s)["error"], "evenai_response_error: 5");
    notify(&s, 7, wire::evenai_event(11, 7, 10, 0, None, None), 19);
    let sent = writes(&s, 7);
    assert_eq!(sent[0]["home"]["greeting"], "How can I help?");
    assert_eq!(sent[0]["home"]["suggestions"].as_array().unwrap().len(), 3);

    notify(&s, 7, wire::evenai_ctrl(9, 3, 7, None, None, 0), 20);
    assert_eq!(snapshot(&s)["active"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);
}

#[test]
fn local_answer_ignores_peer_chunks_and_a_newer_ask_supersedes_queued_output() {
    let s = ready();
    action(&s, "simulate-hey-even", json!({"sessionId":7})).unwrap();
    writes(&s, 7);
    action(
        &s,
        "ask-mock",
        json!({"question":"first","answer":"stale","turnId":10}),
    )
    .unwrap();
    s.tick(1).unwrap();
    action(
        &s,
        "ask-mock",
        json!({"question":"second","answer":"fresh","turnId":11}),
    )
    .unwrap();
    notify(
        &s,
        7,
        wire::evenai_reply(8, 7, "peer", 0, 1, 0, 0, 20, 1, 0),
        10,
    );
    notify(
        &s,
        7,
        wire::evenai_reply(9, 7, "older peer", 0, 1, 0, 1, 19, 2, 0),
        11,
    );
    notify(&s, 7, wire::evenai_event(10, 7, 10, 0, None, None), 12);
    assert_eq!(snapshot(&s)["lastAnswer"], Value::Null);
    s.tick(80).unwrap();
    s.tick(351).unwrap();
    let output = writes(&s, 7);
    assert!(output.iter().all(|packet| packet.get("home").is_none()));
    let replies: Vec<_> = output
        .iter()
        .filter_map(|packet| packet.get("reply"))
        .collect();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["text"], "fresh");
    assert_eq!(replies[0]["turnId"], 11);
    for (turn, index) in [(10, 0), (11, 0), (19, 0), (20, 1), (20, 0)] {
        notify(
            &s,
            7,
            wire::evenai_reply(8, 7, "old", index, 1, 0, 1, turn, 1, 0),
            360,
        );
        assert_eq!(snapshot(&s)["lastAnswer"], "fresh");
    }
    notify(
        &s,
        7,
        wire::evenai_reply(8, 7, "new peer turn", 0, 1, 0, 1, 21, 1, 0),
        370,
    );
    assert_eq!(snapshot(&s)["lastAnswer"], "new peer turn");
}

#[test]
fn history_correlates_64_bit_records_and_answers_in_the_request_session() {
    let s = ready();
    let row = json!({"id":9007199254740993_i64,"askId":9007199254740993_i64,
        "replyId":9007199254740995_i64,"createdAt":200,"question":"One","answer":"Two"});
    let newer = json!({"id":9007199254741001_i64,"askId":9007199254741001_i64,
        "replyId":9007199254741003_i64,"createdAt":300,"question":"Three","answer":"Four"});
    action(&s, "set-local-history", json!({"records":[row, newer]})).unwrap();
    s.set_clock(600, 0).unwrap();
    action(
        &s,
        "request-history",
        json!({"sessionId":7,"requestId":40,"direction":2}),
    )
    .unwrap();
    let sent = writes(&s, 7);
    assert_eq!(sent[0]["history"]["pageRequest"]["requestId"], 40);
    assert_eq!(sent[0]["history"]["pageRequest"]["anchorId"], 600);
    assert_eq!(sent[0]["history"]["pageRequest"]["maxRecords"], 20);
    let record = json!({"createdAtUtcS":200,
        "ask":{"id":9007199254740993_i64,"text":"One"},
        "reply":{"id":9007199254740995_i64,"text":"Two"}});
    let topic = json!({"topicId":77,"anchorId":99,"title":"Conversation topic","recordCount":2});
    for (session, request, direction) in [(99, 40, 2), (7, 99, 2), (7, 40, 3), (7, 40, 2)] {
        notify(
            &s,
            7,
            wire::evenai_history_page_item(
                10,
                session,
                request,
                direction,
                0,
                &record,
                Some(&topic),
            ),
            40,
        );
        if (session, request, direction) != (7, 40, 2) {
            notify(
                &s,
                7,
                wire::evenai_history_page_end(11, session, request, direction, 0, 1, false, false),
                41,
            );
            assert_eq!(snapshot(&s)["historyPending"], true);
            assert_eq!(snapshot(&s)["history"], Value::Null);
        }
    }
    let second_record = json!({"createdAtUtcS":300,
        "ask":{"id":9007199254741001_i64,"text":"Three"},
        "reply":{"id":9007199254741003_i64,"text":"Four"}});
    notify(
        &s,
        7,
        wire::evenai_history_page_item(12, 7, 40, 2, 1, &second_record, None),
        41,
    );
    notify(
        &s,
        7,
        wire::evenai_history_page_end(11, 7, 40, 2, 0, 2, true, false),
        42,
    );
    assert_eq!(
        snapshot(&s)["history"]["items"][0]["record"]["reply"]["id"],
        9007199254740995_i64
    );
    assert_eq!(
        snapshot(&s)["history"]["items"][0]["topic"]["title"],
        "Conversation topic"
    );
    assert_eq!(snapshot(&s)["history"]["items"][0]["topic"]["topicId"], 77);
    assert_eq!(
        snapshot(&s)["history"]["items"][1]["record"]["reply"]["id"],
        9007199254741003_i64
    );
    assert_eq!(snapshot(&s)["historyPending"], false);

    notify(
        &s,
        7,
        wire::evenai_history_page_request(15, 77, 9, 2, 0, 1),
        100,
    );
    s.tick(101).unwrap();
    let served = writes(&s, 7);
    assert_eq!(served.len(), 2);
    assert_eq!(served[0]["sessionId"], 77);
    assert_eq!(served[1]["sessionId"], 77);
    assert_eq!(served[1]["history"]["pageEnd"]["requestId"], 9);
    assert_eq!(served[1]["history"]["pageEnd"]["hasNewer"], true);
    assert_eq!(
        served[0]["history"]["pageItem"]["record"]["ask"]["id"],
        9007199254740993_i64
    );

    action(&s, "simulate-hey-even", json!({"sessionId":22})).unwrap();
    writes(&s, 7);
    action(&s, "serve-local-history", json!({})).unwrap();
    s.tick(141).unwrap();
    s.tick(142).unwrap();
    let served_locally = writes(&s, 7);
    assert_eq!(served_locally.len(), 3);
    assert!(
        served_locally
            .iter()
            .all(|packet| packet["sessionId"] == 22)
    );
    assert_eq!(
        served_locally[0]["history"]["pageItem"]["topic"]["topicId"],
        1
    );
    assert_eq!(served_locally[2]["history"]["pageEnd"]["itemCount"], 2);

    action(&s, "request-history", json!({})).unwrap();
    s.tick(2142).unwrap();
    assert_eq!(snapshot(&s)["historyPending"], false);
    assert_eq!(snapshot(&s)["error"], "history_page_timeout");

    let mut record = Vec::new();
    crate::put_int(&mut record, 1, 9007199254740995);
    crate::put_int(&mut record, 2, 200);
    let mut history = Vec::new();
    crate::put_bytes(&mut history, 6, &record);
    notify(&s, 7, wire::evenai_package(12, 30, 16, &history, 22), 2143);
    assert_eq!(
        snapshot(&s)["history"]["items"].as_array().unwrap().len(),
        1
    );
    let mut range = Vec::new();
    crate::put_int(&mut range, 1, 9);
    crate::put_int(&mut range, 3, 299);
    crate::put_int(&mut range, 4, 301);
    let mut history = Vec::new();
    crate::put_bytes(&mut history, 8, &range);
    notify(&s, 7, wire::evenai_package(12, 31, 16, &history, 22), 2144);
    assert_eq!(snapshot(&s)["history"]["items"], json!([]));
    action(&s, "serve-local-history", json!({})).unwrap();
    let result = writes(&s, 7);
    let end = result.last().unwrap();
    assert_eq!(end["history"]["pageEnd"]["itemCount"], 0);
}

#[test]
fn agent_menu_sync_updates_state_and_answers_device_requests() {
    let s = ready();
    action(&s, "send-agent-menu", json!({})).unwrap();
    let sent = writes(&s, 7);
    let names = ["Even AI", "Muse", "Grok Bot", "Hark Pro", "Custom agent"];
    assert_eq!(sent[0]["sessionId"], 0);
    assert_eq!(sent[0]["agentMenu"]["revision"], 1);
    assert_eq!(snapshot(&s)["currentAgentId"], 1);
    assert_eq!(
        snapshot(&s)["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| agent["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        names
    );
    let peer_menu = json!([{"agentId":2,"name":"Muse"},{"agentId":3,"name":"Grok Bot"}]);
    notify(
        &s,
        7,
        wire::evenai_agent_menu(5, 2, 2, 2, &peer_menu, 13),
        50,
    );
    assert_eq!(snapshot(&s)["currentAgentId"], 2);
    assert_eq!(snapshot(&s)["agents"], peer_menu);

    notify(&s, 7, wire::evenai_agent_menu_request(6, 2), 51);
    let response = writes(&s, 7);
    assert_eq!(response.len(), 1);
    assert_eq!(response[0]["commandId"], 13);
    assert_eq!(
        response[0]["agentMenu"]["items"],
        sent[0]["agentMenu"]["items"]
    );
    assert_eq!(snapshot(&s)["currentAgentId"], 1);
}

#[test]
fn left_reconnect_reopens_decoder_and_keeps_pcm_totals() {
    let s = ready();
    with_left(&s);
    let expected: Value = audio_fixture("expected-decode.json");
    let status =
        || -> Value { serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap() };
    let packet = fixture();
    let extended_fixture: Value = audio_fixture("valid-packet-205.json");
    let extended = STANDARD
        .decode(extended_fixture["packetBase64"].as_str().unwrap())
        .unwrap();
    mic(&s, packet[..203].to_vec(), 100);
    assert_eq!(status()["stats"]["pcmBytes"], 0);
    assert_eq!(status()["stats"]["pcmSha256"], Value::Null);
    mic(&s, packet.clone(), 200);
    assert_eq!(status()["stats"]["pcmSha256"], expected["pcmSha256"]);
    assert_eq!(status()["stats"]["pcmBytes"], 1600);
    assert_eq!(status()["stats"]["metadataHex"], "00010203");
    assert_eq!(status()["stats"]["pcmFrames"], 5);

    s.disconnect(DeviceRole::G2Left).unwrap();
    assert_eq!(status()["stats"]["decoder"], "idle");
    assert_eq!(status()["stats"]["pcmBytes"], 1600);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);
    mic(&s, packet.clone(), 250);
    assert_eq!(status()["stats"]["pcmBytes"], 1600);

    let generation = {
        let mut state = s.inner.lock().unwrap();
        state.links[1].snapshot.phase = LinkPhase::Ready;
        state.links[1].snapshot.generation
    };
    s.receive_notification(
        DeviceRole::G2Left,
        generation,
        G2_RENDER_NOTIFY.into(),
        extended.clone(),
        300,
    )
    .unwrap();
    assert_eq!(snapshot(&s)["mic"]["streaming"], true);
    assert_eq!(status()["stats"]["decoder"], "open");
    assert_eq!(status()["stats"]["pcmSha256"], expected["pcmSha256"]);
    let recovered = status();
    assert_eq!(recovered["stats"]["pcmBytes"], 3200);
    assert_eq!(recovered["stats"]["pcmFrames"], 10);
    assert_eq!(recovered["stats"]["metadataHex"], "0001020304");
    assert_eq!(recovered["rawPackets"][1]["data"], json!(packet));
    assert_eq!(recovered["rawPackets"][2]["data"], json!(extended));
    assert_eq!(
        recovered["rawPackets"][2]["metadata"],
        json!(extended[200..])
    );
    assert_eq!(recovered["pcm"].as_array().unwrap().len(), 3200);

    action(&s, "reset-mic-pcm", json!({})).unwrap();
    let reset = status();
    assert_eq!(reset["stats"]["decoder"], "idle");
    assert_eq!(reset["stats"]["pcmBytes"], 0);
    assert_eq!(reset["stats"]["pcmSha256"], Value::Null);
    assert_eq!(reset["pcm"], json!([]));
    assert_eq!(reset["rawPackets"], json!([]));
}

#[test]
fn right_disconnect_and_shutdown_cancel_pending_agent_and_history_work() {
    let s = ready();
    action(&s, "simulate-hey-even", json!({"sessionId":7})).unwrap();
    action(&s, "select-agent", json!({"requestId":42,"agentId":2})).unwrap();
    action(&s, "request-history", json!({"requestId":43})).unwrap();
    s.disconnect(DeviceRole::G2Right).unwrap();
    let state = snapshot(&s);
    assert_eq!(state["active"], false);
    assert_eq!(state["agentPending"], false);
    assert_eq!(state["historyPending"], false);
    assert!(writes(&s, 7).is_empty());
    {
        let mut state = s.inner.lock().unwrap();
        state.links[0].snapshot.phase = LinkPhase::Ready;
    }
    notify(
        &s,
        7,
        wire::evenai_agent_switch_response(1, 7, 42, 0, 1, 2),
        20,
    );
    assert_eq!(snapshot(&s)["currentAgentId"], Value::Null);
    action(&s, "select-agent", json!({"requestId":44,"agentId":2})).unwrap();
    s.shutdown();
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);
    assert!(action(&s, "simulate-hey-even", json!({})).is_err());
    assert!(writes(&s, 7).is_empty());
}

#[test]
fn agent_switch_ignores_unmatched_responses_and_ends_on_error_or_timeout() {
    let s = ready();
    action(
        &s,
        "select-agent",
        json!({"sessionId":7,"requestId":3,"agentId":2}),
    )
    .unwrap();
    for (session, request) in [(7, 4), (8, 3), (7, 3)] {
        notify(
            &s,
            7,
            wire::evenai_agent_switch_response(2, session, request, 0, 1, 2),
            100,
        );
        assert_eq!(snapshot(&s)["agentPending"], (session, request) != (7, 3));
    }
    assert_eq!(snapshot(&s)["currentAgentId"], 2);
    writes(&s, 7);
    action(
        &s,
        "select-agent",
        json!({"sessionId":7,"requestId":4,"agentId":3}),
    )
    .unwrap();
    let magic = writes(&s, 7)[0]["magic"].as_i64().unwrap();
    notify(&s, 7, wire::evenai_comm_response(magic, 7, 7), 120);
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["error"], "evenai_response_error: 7");
    assert_eq!(snapshot(&s)["currentAgentId"], 2);
    action(&s, "select-agent", json!({"agentId":3})).unwrap();
    s.tick(2120).unwrap();
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["error"], "agent_switch_timeout");

    writes(&s, 7);
    notify(
        &s,
        7,
        wire::evenai_agent_switch_request(13, 7, 44, 1, 3),
        2130,
    );
    let packets = writes(&s, 7);
    assert_eq!(packets[0]["agentSwitchResponse"]["requestId"], 44);
    assert_eq!(packets[1]["agentSwitchInfo"]["primaryText"], "Grok Bot");
}

fn reject(s: &CompanionSession, sid: u8, payload: Vec<u8>, generation: u64, now: i64) {
    for data in g2::encode_frame_semantic(
        &payload,
        sid,
        0,
        247,
        15,
        2,
        1,
        Some(true),
        Some(9),
        None,
        None,
    ) {
        s.receive_notification(DeviceRole::G2Right, generation, G2_NOTIFY.into(), data, now)
            .unwrap();
    }
}

#[test]
fn failed_agent_switch_matches_request_id_and_session_even_when_magic_differs() {
    let s = ready();
    action(
        &s,
        "select-agent",
        json!({"sessionId":7,"requestId":42,"agentId":2}),
    )
    .unwrap();
    let sent = &writes(&s, 7)[0];
    let magic = sent["magic"].as_i64().unwrap();
    let reply_magic = if magic == 1 { 2 } else { 1 };
    let reply = wire::evenai_agent_switch_response(reply_magic, 7, 42, 0, 1, 2);
    for (payload, generation) in [
        (reply.clone(), 2),
        (wire::evenai_agent_switch_response(magic, 7, 41, 0, 1, 2), 3),
        (wire::evenai_agent_switch_response(magic, 8, 42, 0, 1, 2), 3),
        (wire::evenai_agent_switch_request(magic, 7, 42, 1, 2), 3),
        (wire::evenai_comm_response(magic, 8, 7), 3),
        (wire::evenai_comm_response(magic, 7, 0), 3),
        (wire::evenai_package(16, magic, 20, &[], 7), 3),
        (vec![0x08, 0x80], 3),
    ] {
        reject(&s, 7, payload, generation, 5);
        assert_eq!(snapshot(&s)["agentPending"], true);
        assert_eq!(snapshot(&s)["error"], Value::Null);
        // The current link reports the frame's rejection; the AI request stays pending.
        assert_eq!(
            s.snapshot().links[0].error.is_some(),
            generation == 3,
            "generation {generation}"
        );
    }

    reject(&s, 7, reply.clone(), 3, 5);
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["error"], "g2_result_code: 9");
    assert_eq!(snapshot(&s)["currentAgentId"], Value::Null);
    notify(&s, 7, reply, 6);
    assert_eq!(snapshot(&s)["currentAgentId"], Value::Null);

    action(&s, "select-agent", json!({"sessionId":7,"agentId":3})).unwrap();
    let magic = writes(&s, 7)[0]["magic"].as_i64().unwrap();
    reject(&s, 7, wire::evenai_comm_response(magic, 0, 7), 3, 7);
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["error"], "g2_result_code: 9");

    action(
        &s,
        "select-agent",
        json!({"sessionId":7,"requestId":43,"agentId":3}),
    )
    .unwrap();
    reject(
        &s,
        7,
        wire::evenai_agent_switch_response(reply_magic, 7, 43, 0, 1, 3),
        3,
        2007,
    );
    assert_eq!(snapshot(&s)["agentPending"], false);
    assert_eq!(snapshot(&s)["error"], "agent_switch_timeout");
}

#[test]
fn failed_history_page_uses_page_end_correlation() {
    let s = ready();
    action(
        &s,
        "request-history",
        json!({"sessionId":7,"requestId":42,"direction":2}),
    )
    .unwrap();
    let sent = &writes(&s, 7)[0];
    let magic = sent["magic"].as_i64().unwrap();
    let reply_magic = if magic == 1 { 2 } else { 1 };
    for payload in [
        wire::evenai_history_page_end(magic, 7, 41, 2, 0, 0, false, false),
        wire::evenai_history_page_end(magic, 8, 42, 2, 0, 0, false, false),
        wire::evenai_history_page_end(magic, 7, 42, 3, 0, 0, false, false),
        wire::evenai_history_page_request(magic, 7, 42, 2, 0, 20),
    ] {
        reject(&s, 7, payload, 3, 5);
        assert_eq!(snapshot(&s)["historyPending"], true);
    }
    reject(
        &s,
        7,
        wire::evenai_history_page_end(reply_magic, 0, 42, 2, 0, 0, false, false),
        3,
        5,
    );
    assert_eq!(snapshot(&s)["historyPending"], false);
    assert_eq!(snapshot(&s)["error"], "g2_result_code: 9");
    assert_eq!(snapshot(&s)["history"], Value::Null);
}

#[test]
fn a_failed_outer_result_settles_only_the_matching_request() {
    let s = ready();
    with_left(&s);
    action(&s, "audio-start", json!({})).unwrap();
    let magic = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    reject(
        &s,
        0xe0,
        wire::evenhub_ack(1, magic, 4, 0, None).unwrap(),
        3,
        5,
    );
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
    assert_eq!(snapshot(&s)["error"], "g2_result_code: 9");
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    hub_ack(&s, 1, 4, magic, 0, 6);
    assert!(!s.snapshot().hub_page_open);
    assert!(writes(&s, 0xe0).is_empty());
}

#[test]
fn even_ai_magic_stays_reserved_until_its_request_settles() {
    let s = ready();
    with_left(&s);
    action(&s, "audio-start", json!({})).unwrap();
    let magic = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    for _ in 0..255 {
        action(&s, "send-event", json!({"event":1})).unwrap();
    }
    assert!(writes(&s, 7).iter().all(|packet| packet["magic"] != magic));
    hub_ack(&s, 1, 4, magic, 0, 10);
    let enable = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, enable, 1, 11);
    for _ in 0..255 {
        action(&s, "send-event", json!({"event":1})).unwrap();
    }
    assert!(writes(&s, 7).iter().any(|packet| packet["magic"] == magic));
}

#[test]
fn native_capture_ignores_pre_wake_pcm_and_silence_then_outputs_one_utterance() {
    let s = ready();
    s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
    with_left(&s);
    action(&s, "set-auto-capture", json!({"enable":true})).unwrap();
    let expected: Value = audio_fixture("expected-decode.json");
    let quiet = STANDARD
        .decode(expected["plc"]["packetBase64"].as_str().unwrap())
        .unwrap();
    mic(&s, fixture(), 1);
    notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 10);
    assert!(action(&s, "capture-recent", json!({})).is_err());
    assert_eq!(snapshot(&s)["error"], "no_recent_audio");
    action(&s, "reset-mic-pcm", json!({})).unwrap();
    for n in 0..12 {
        mic(&s, quiet.clone(), 20 + n * 10);
    }
    assert!(s.take_even_ai_capture().is_none());
    assert!(action(&s, "capture-recent", json!({})).is_err());
    assert_eq!(snapshot(&s)["error"], "recent_audio_too_quiet");

    mic(&s, fixture(), 150);
    let mut completed = Vec::new();
    for n in 0..40 {
        mic(&s, quiet.clone(), 160 + n * 10);
        if let Some(pcm) = s.take_even_ai_capture() {
            completed.push(pcm);
        }
    }
    assert_eq!(completed.len(), 1);
    assert!(completed[0].len() >= 17_600);
    assert!(s.take_even_ai_capture().is_none());
}

#[test]
fn simulated_wake_keeps_session_audio_and_heartbeat_until_exit() {
    let s = ready();
    with_left(&s);
    action(&s, "simulate-hey-even", json!({"sessionId":2})).unwrap();
    assert_eq!(snapshot(&s)["sessionId"], 2);
    assert_eq!(snapshot(&s)["triggerSource"], 1);
    let wake = writes(&s, 7);
    assert_eq!(wake[0]["ctrl"]["status"], 1);
    s.tick(80).unwrap();
    assert_eq!(writes(&s, 7)[0]["config"]["voiceSwitch"], 0);
    s.tick(180).unwrap();
    let page = &writes(&s, 0xe0)[0];
    let page_magic = page["magic"].as_i64().unwrap();
    hub_ack(&s, 1, 4, page_magic, 0, 190);
    let enable = &audio_writes(&s)[0];
    hub_ack(&s, 16, 19, enable["magic"].as_i64().unwrap(), 1, 200);
    assert!(s.snapshot().hub_page_open);
    assert_eq!(snapshot(&s)["mic"]["armed"], true);
    s.tick(5080).unwrap();
    let heartbeat = writes(&s, 7);
    assert_eq!(heartbeat[0]["heartbeat"]["hbCnt"], 1);
    assert_eq!(heartbeat[0]["sessionId"], 2);
    action(&s, "exit", json!({})).unwrap();
    assert_eq!(snapshot(&s)["active"], false);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);
    assert_eq!(s.inner.lock().unwrap().effects.len(), 2);
    assert_eq!(audio_writes(&s).len(), 1);
}

#[test]
fn ending_a_firmware_wake_closes_its_microphone_and_lets_the_phone_open_one() {
    for end in ["exit", "audio-stop"] {
        let s = ready();
        s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
        with_left(&s);
        notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 10);
        mic(&s, fixture(), 20);
        assert!(writes(&s, 0xe0).is_empty(), "the firmware opened it");
        action(&s, end, json!({})).unwrap();
        let disable = &audio_writes(&s)[0];
        assert_eq!(disable["cmd"], 15);
        hub_ack(&s, 16, 19, disable["magic"].as_i64().unwrap(), 0, 30);
        assert_eq!(snapshot(&s)["mic"]["streaming"], false);
        action(&s, "audio-start", json!({})).unwrap();
        assert_eq!(writes(&s, 0xe0)[0]["cmd"], 0, "{end}");
    }
}

#[test]
fn audio_left_by_an_earlier_app_run_does_not_count_as_an_open_microphone() {
    for closed_by_the_glasses in [true, false] {
        let s = ready();
        with_left(&s);
        mic(&s, fixture(), 100);
        assert_eq!(snapshot(&s)["mic"]["streaming"], true);
        let now = if closed_by_the_glasses {
            notify(&s, 7, wire::evenai_ctrl(8, 3, 7, None, None, 0), 150);
            200
        } else {
            1_100
        };
        s.tick(now).unwrap();
        action(&s, "start-capture", json!({"durationMs":200})).unwrap();
        assert_eq!(writes(&s, 0xe0)[0]["cmd"], 0, "the microphone's page opens");
    }
}

#[test]
fn a_capture_waits_for_the_app_that_is_opening_on_the_right_lens() {
    let s = ready();
    with_left(&s);
    let open = json!({"command":1,"languagePair":"en-ja","samples":[]});
    s.perform_action(
        "action.glassapps.g2-translate-control".to_owned(),
        open.to_string(),
    )
    .unwrap();
    assert!(s.inner.lock().unwrap().links[0].pending.is_some());
    action(&s, "start-capture", json!({"durationMs":200})).unwrap();
    assert!(writes(&s, 0xe0).is_empty());
    assert_eq!(snapshot(&s)["mic"]["pending"], true);
    assert_eq!(snapshot(&s)["mic"]["capturing"], true);
    s.inner.lock().unwrap().links[0].pending = None;
    s.tick(100).unwrap();
    assert_eq!(
        writes(&s, 0xe0)[0]["cmd"],
        0,
        "the microphone's page follows"
    );

    action(&s, "cancel-capture", json!({})).unwrap();
    s.tick(400).unwrap();
    assert!(writes(&s, 0xe0).is_empty());
}

#[test]
fn a_capture_that_waits_ends_once_the_microphone_opens_another_way() {
    for wake in [true, false] {
        let s = ready();
        s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
        with_left(&s);
        let open = json!({"command":1,"languagePair":"en-ja","samples":[]});
        s.perform_action(
            "action.glassapps.g2-translate-control".to_owned(),
            open.to_string(),
        )
        .unwrap();
        action(&s, "start-capture", json!({"durationMs":200})).unwrap();
        if wake {
            notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 50);
        }
        mic(&s, fixture(), 60);
        s.inner.lock().unwrap().links[0].pending = None;
        s.tick(100).unwrap();
        mic(&s, fixture(), 110);
        s.tick(400).unwrap();
        let mic = snapshot(&s)["mic"].clone();
        assert_eq!(mic["capturing"], false, "wake: {wake}");
        assert_eq!(mic["captureReady"], true, "wake: {wake}");
        assert_eq!(mic["streaming"], true, "wake: {wake}");
    }
}

#[test]
fn a_capture_on_leftover_audio_opens_its_own_microphone_when_the_glasses_close_it() {
    let s = ready();
    with_left(&s);
    mic(&s, fixture(), 100);
    action(&s, "start-capture", json!({"durationMs":200})).unwrap();
    assert!(writes(&s, 0xe0).is_empty());
    notify(&s, 7, wire::evenai_ctrl(8, 3, 7, None, None, 0), 150);
    assert_eq!(writes(&s, 0xe0)[0]["cmd"], 0);
    s.tick(400).unwrap();
    assert_eq!(snapshot(&s)["mic"]["capturing"], true);
    assert_eq!(snapshot(&s)["error"], Value::Null);
}

#[test]
fn a_late_packet_does_not_open_a_microphone_that_the_glasses_closed() {
    let s = ready();
    with_left(&s);
    mic(&s, fixture(), 100);
    notify(&s, 7, wire::evenai_ctrl(8, 3, 7, None, None, 0), 150);
    mic(&s, fixture(), 160);
    s.tick(200).unwrap();
    action(&s, "start-capture", json!({"durationMs":200})).unwrap();
    assert_eq!(writes(&s, 0xe0)[0]["cmd"], 0);
}

#[test]
fn a_wake_during_an_unanswered_close_gets_its_own_close() {
    let s = ready();
    s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
    with_left(&s);
    notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 10);
    action(&s, "exit", json!({})).unwrap();
    assert_eq!(audio_writes(&s).len(), 1);
    notify(
        &s,
        7,
        wire::evenai_ctrl(9, 1, 8, Some(1), Some(1), 0),
        2_000,
    );
    mic(&s, fixture(), 2_010);
    s.tick(4_000).unwrap();
    assert_eq!(snapshot(&s)["mic"]["streaming"], true);
    assert_eq!(snapshot(&s)["error"], Value::Null);
    writes(&s, 0xe0);
    action(&s, "exit", json!({})).unwrap();
    assert_eq!(
        audio_writes(&s).len(),
        1,
        "the second session is closed too"
    );
    s.tick(8_000).unwrap();
    action(&s, "audio-start", json!({})).unwrap();
    assert_eq!(writes(&s, 0xe0)[0]["cmd"], 0);
}

#[test]
fn an_unanswered_close_keeps_the_reason_the_glasses_gave() {
    let s = ready();
    s.inner.lock().unwrap().links[0].snapshot.device_id = "g2_r".into();
    with_left(&s);
    notify(&s, 7, wire::evenai_ctrl(8, 1, 7, Some(1), Some(1), 0), 10);
    action(&s, "exit", json!({})).unwrap();
    assert_eq!(audio_writes(&s).len(), 1);
    s.inner.lock().unwrap().ai.error = Some("rejected".into());
    s.tick(8_000).unwrap();
    assert_eq!(snapshot(&s)["error"], "rejected");
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
    action(&s, "audio-start", json!({})).unwrap();
    assert_eq!(
        writes(&s, 0xe0)[0]["cmd"],
        0,
        "the microphone can open again"
    );
}

#[test]
fn unsolicited_hub_ack_and_a_timed_out_page_do_not_arm_microphone() {
    let s = ready();
    assert!(action(&s, "audio-start", json!({})).is_err());
    assert!(writes(&s, 0xe0).is_empty());
    with_left(&s);
    hub_ack(&s, 1, 4, 42, 0, 1);
    hub_ack(&s, 16, 19, 43, 1, 2);
    assert!(!s.snapshot().hub_page_open);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    action(&s, "audio-start", json!({})).unwrap();
    let expired = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    s.tick(3003).unwrap();
    assert_eq!(snapshot(&s)["error"], "evenhub_audio_timeout");
    hub_ack(&s, 1, 4, expired, 0, 3004);
    assert!(!s.snapshot().hub_page_open);
    assert!(writes(&s, 0xe0).is_empty());

    action(&s, "audio-start", json!({})).unwrap();
    let page = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    assert_ne!(page, expired);
    hub_ack(&s, 1, 4, page, 0, 3010);
    let enable = audio_writes(&s)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, enable, 1, 3020);
    assert!(s.snapshot().hub_page_open);
    assert_eq!(snapshot(&s)["mic"]["armed"], true);
    assert_eq!(snapshot(&s)["error"], Value::Null);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);

    action(&s, "audio-stop", json!({})).unwrap();
    let disable = audio_writes(&s)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, disable, 0, 3030);
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["streaming"], false);

    action(&s, "audio-start", json!({})).unwrap();
    let enable = audio_writes(&s)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, enable, 0, 3040);
    let recreated = writes(&s, 0xe0)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 1, 4, recreated, 0, 3050);
    let enable = audio_writes(&s)[0]["magic"].as_i64().unwrap();
    hub_ack(&s, 16, 19, enable, 0, 3060);
    assert_eq!(snapshot(&s)["error"], "evenhub_audio_rejected");
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
    assert!(writes(&s, 0xe0).is_empty());
}

#[test]
fn a_failed_native_decode_reports_no_pcm_and_the_next_packet_recovers() {
    let s = ready();
    with_left(&s);
    let expected: Value = audio_fixture("expected-decode.json");
    s.inner.lock().unwrap().ai.microphone.fail_next_decode(6);
    mic(&s, fixture(), 1);
    let failed = microphone_stats(&s);
    assert_eq!(failed["pcmError"], "decode_failed");
    assert_eq!(failed["pcmBytes"], 0);
    assert_eq!(failed["pcmSha256"], Value::Null);
    assert_eq!(failed["waveform"], json!([]));
    assert_eq!(failed["decoder"], "open");

    mic(&s, fixture(), 110);
    let good = microphone_stats(&s);
    assert_eq!(good["pcmError"], Value::Null);
    assert_eq!(good["pcmBytes"], 1600);
    assert_eq!(good["pcmSha256"], expected["pcmSha256"]);
    assert_eq!(good["decoder"], "open");
}

fn microphone_stats(s: &CompanionSession) -> Value {
    let snapshot: Value = serde_json::from_str(&s.even_ai_microphone_snapshot().unwrap()).unwrap();
    snapshot["stats"].clone()
}

#[test]
fn malformed_microphone_packets_are_counted_without_pcm() {
    let s = ready();
    with_left(&s);
    mic(&s, vec![1], 1);
    assert_eq!(microphone_stats(&s)["packets"], 0);
    mic(&s, vec![1, 2, 3], 100);
    let short = microphone_stats(&s);
    assert_eq!(short["pcmError"], "invalid_length");
    assert_eq!(short["pcmBytes"], 0);
    let mut long = fixture();
    long.resize(206, 0);
    mic(&s, long, 200);
    let long = microphone_stats(&s);
    assert_eq!(long["pcmError"], "invalid_length");
    assert_eq!(long["metadataLength"], 6);
    assert_eq!(long["pcmBytes"], 0);
}

#[test]
fn microphone_start_fails_without_a_write_while_every_magic_is_in_flight() {
    let s = ready();
    with_left(&s);
    s.inner.lock().unwrap().ai.all_magics_held = true;
    let error = action(&s, "audio-start", json!({})).unwrap_err();
    assert!(matches!(
        error,
        SdkError::G2MagicExhausted { retryable: true }
    ));
    assert!(writes(&s, 0xe0).is_empty());
    assert_eq!(snapshot(&s)["mic"]["armed"], false);
    assert_eq!(snapshot(&s)["mic"]["pending"], false);
    assert!(
        snapshot(&s)["error"]
            .as_str()
            .unwrap()
            .starts_with("g2_magic_exhausted")
    );
    assert!(
        s.session_log()
            .iter()
            .any(|entry| entry.label == "g2_magic_exhausted")
    );

    s.inner.lock().unwrap().ai.all_magics_held = false;
    action(&s, "audio-start", json!({})).unwrap();
    assert_eq!(writes(&s, 0xe0).len(), 1);
}
