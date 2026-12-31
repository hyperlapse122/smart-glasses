use base64::{Engine, engine::general_purpose::STANDARD};
use even_protocol::{
    g2::{frame, services as wire},
    proto::fields::{Reader, Scalar, Writer},
};
use even_sdk::{
    CompanionSession, DeviceRole, EffectKind, LinkPhase, SdkError, even_ai::decode_even_ai_packet,
};
use serde_json::{Value, json};

const RIGHT: DeviceRole = DeviceRole::G2Right;
const LEFT: DeviceRole = DeviceRole::G2Left;
const CONTROL_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";
const MIC_NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e6402";
const EPOCH: i64 = 1_797_563_045;
const PCM_PACKET_BYTES: usize = 1600;

struct Owner {
    session: CompanionSession,
    right: u64,
    left: Option<u64>,
}

impl Owner {
    fn ready(native_wake: bool) -> Self {
        let session = CompanionSession::new();
        session.set_clock(EPOCH, 0).unwrap();
        let right = Self::subscribe(&session, RIGHT, if native_wake { "g2_r" } else { "right" });
        let owner = Self {
            session,
            right,
            left: None,
        };
        for (index, (sid, command, field, body)) in [
            (0x80, 4, 3, &[][..]),
            (0x80, 5, 4, &[][..]),
            (0x80, 128, 128, &[][..]),
            (9, 2, 4, &[8, 1][..]),
        ]
        .into_iter()
        .enumerate()
        {
            let packets = owner.writes(sid);
            let [packet] = packets.as_slice() else {
                panic!("expected one setup request")
            };
            let packet = Reader::new(packet);
            assert_eq!(packet.int(1), Some(command));
            let mut response = Writer::default();
            response.put(1, Scalar::Int(command), true).unwrap();
            response
                .put(2, Scalar::Int(packet.int(2).unwrap()), true)
                .unwrap();
            response.put(field, Scalar::Bytes(body), true).unwrap();
            owner.inbound(sid, &response.finish(), index as i64 + 1);
        }
        assert_eq!(owner.session.snapshot().links[0].phase, LinkPhase::Ready);
        owner
    }

    fn subscribe(session: &CompanionSession, role: DeviceRole, peer: &str) -> u64 {
        session.connect(role, peer.into()).unwrap();
        let generation = session
            .drain_effects()
            .into_iter()
            .find(|effect| effect.kind == EffectKind::Connect)
            .unwrap()
            .generation;
        session.report_connected(role, generation, 247).unwrap();
        session.report_subscribed(role, generation, None).unwrap();
        session.report_subscribed(role, generation, None).unwrap();
        generation
    }

    fn connect_left(&mut self) {
        self.left = Some(Self::subscribe(&self.session, LEFT, "left"));
        assert_eq!(self.session.snapshot().links[1].phase, LinkPhase::Ready);
    }

    fn act(&self, name: &str, fields: Value) -> Result<(), SdkError> {
        self.session
            .perform_action(format!("action.ai.g2-even-ai-{name}"), fields.to_string())
    }

    fn snapshot(&self) -> Value {
        serde_json::from_str(&self.session.even_ai_snapshot()).unwrap()
    }

    fn mic_snapshot(&self) -> Value {
        serde_json::from_str(&self.session.even_ai_microphone_snapshot().unwrap()).unwrap()
    }

    fn inbound(&self, sid: u8, payload: &[u8], now: i64) {
        for frame in frame::encode_frame(payload, sid, 0, 247, now as u8, 2, 1) {
            self.session
                .receive_notification(RIGHT, self.right, CONTROL_NOTIFY.into(), frame, now)
                .unwrap();
        }
    }

    fn writes(&self, sid: u8) -> Vec<Vec<u8>> {
        let mut receiver = frame::G2Reassembler::default();
        self.session
            .drain_effects()
            .into_iter()
            .filter(|effect| effect.kind == EffectKind::Write && effect.role == Some(RIGHT))
            .filter_map(|effect| {
                let message = receiver.feed(&effect.data, None);
                self.session
                    .report_effect_result(effect.effect_id, effect.generation, None)
                    .unwrap();
                message
            })
            .filter(|message| message.sid == sid)
            .map(|message| {
                assert!(message.crc_ok);
                message.payload
            })
            .collect()
    }

    fn ai_writes(&self) -> Vec<Value> {
        self.writes(7)
            .into_iter()
            .map(|packet| serde_json::from_str(&decode_even_ai_packet(packet).unwrap()).unwrap())
            .collect()
    }

    fn wake(&self, now: i64) {
        self.inbound(7, &wire::evenai_ctrl(3, 1, 7, Some(2), Some(1), 0), now);
        assert_eq!(self.snapshot()["active"], true);
    }

    fn vad(&self, status: i64, now: i64) {
        self.inbound(7, &wire::evenai_vad(4, status, 7, 0), now);
    }

    fn mic(&self, packet: &[u8], now: i64) {
        self.session
            .receive_notification(
                LEFT,
                self.left.unwrap(),
                MIC_NOTIFY.into(),
                packet.to_vec(),
                now,
            )
            .unwrap();
    }

    fn ack_hub(&self, command: i64, field: u32, code: i64, now: i64) {
        let packets: Vec<_> = self
            .writes(0xe0)
            .into_iter()
            .filter(|packet| Reader::new(packet).int(1) == Some(command - 1))
            .collect();
        let [request] = packets.as_slice() else {
            panic!("expected one EvenHub request for acknowledgment {command} at {now}")
        };
        let magic = Reader::new(request).int(2).unwrap();
        self.inbound(
            0xe0,
            &wire::evenhub_ack(command, magic, field, code, None).unwrap(),
            now,
        );
    }
}

fn fixture(metadata_bytes: usize) -> Vec<u8> {
    fixture_bytes(
        if metadata_bytes == 4 {
            include_str!("../../../crates/audio/fixtures/valid-packet-204.json")
        } else {
            include_str!("../../../crates/audio/fixtures/valid-packet-205.json")
        },
        "/packetBase64",
    )
}

fn fixture_bytes(data: &str, key: &str) -> Vec<u8> {
    let data: Value = serde_json::from_str(data).unwrap();
    STANDARD
        .decode(data.pointer(key).unwrap().as_str().unwrap())
        .unwrap()
}

fn pcm(snapshot: &Value) -> Vec<u8> {
    serde_json::from_value(snapshot["pcm"].clone()).unwrap()
}

#[test]
fn local_mock_uses_clock_streams_utf8_and_serves_completed_history() {
    let owner = Owner::ready(false);
    let question = "What time is it?";
    owner.act("ask-mock", json!({"question":question})).unwrap();
    let mut packets = owner.ai_writes();
    for now in [84, 304, 305, 654] {
        owner.session.tick(now).unwrap();
        packets.extend(owner.ai_writes());
    }
    let answer = "It is 03:04 now. (Local mock AI)";
    let snapshot = owner.snapshot();
    assert_eq!(snapshot["active"], true);
    assert_eq!(snapshot["lastQuestion"], question);
    assert_eq!(snapshot["lastAnswer"], answer);
    assert_eq!(snapshot["lastReplyTurnId"], 1);
    assert_eq!(snapshot["askPending"], false);
    assert_eq!(snapshot["status"], "Idle (response complete)");
    let ask = packets
        .iter()
        .find(|packet| packet["commandId"] == 3)
        .unwrap();
    assert_eq!(ask["sessionId"], 2);
    assert_eq!(ask["ask"]["text"], question);
    assert_eq!(ask["ask"]["turnId"], 1);
    assert!(packets.iter().any(|packet| packet["commandId"] == 4));
    let reply = packets
        .iter()
        .rfind(|packet| packet["commandId"] == 5)
        .unwrap();
    assert_eq!(reply["reply"]["turnId"], 1);
    assert_eq!(reply["reply"]["streamEnable"], 1);
    assert_eq!(reply["reply"]["fTextEnd"], 1);
    let latest = &snapshot["historyRecords"][0];
    assert_eq!(latest["ask"], question);
    assert_eq!(latest["reply"], answer);
    assert_eq!(latest["createdAtUtcS"], EPOCH);
    assert!(latest["replyId"].as_u64().unwrap() > latest["askId"].as_u64().unwrap());
    assert_eq!(latest["stableId"], latest["replyId"]);
    assert_eq!(ask["ask"]["id"], latest["askId"]);
    assert_eq!(reply["reply"]["id"], latest["replyId"]);
    owner.inbound(
        7,
        &wire::evenai_reply(9, 2, "Delayed demo", 0, 1, 0, 1, 1, 9, 0),
        655,
    );
    assert_eq!(owner.snapshot()["lastAnswer"], answer);
    assert_eq!(owner.snapshot()["error"], Value::Null);
    let logs = owner.session.session_diagnostics();
    assert!(
        logs.iter()
            .any(|entry| entry.label == "AI_ASK" && entry.hex == "[redacted]")
    );
    assert!(!format!("{logs:?}").contains(question));

    let long_question = format!("Please answer a long question {}", "안".repeat(560));
    let long_answer = format!(
        "This is a local mock AI response to \"{long_question}\". It answers inside the app without a cloud account."
    );
    owner
        .act("ask-mock", json!({"question":long_question}))
        .unwrap();
    let mut packets = owner.ai_writes();
    for now in (656..2000).step_by(20) {
        owner.session.tick(now).unwrap();
        packets.extend(owner.ai_writes());
        if owner.snapshot()["askPending"] == false {
            break;
        }
    }
    let replies: Vec<_> = packets
        .iter()
        .filter(|packet| packet["commandId"] == 5)
        .collect();
    assert!(replies.len() > 1);
    for (index, packet) in replies.iter().enumerate() {
        let reply = &packet["reply"];
        assert_eq!(reply["cmdCnt"], index);
        assert_eq!(reply["fTextEnd"], i64::from(index + 1 == replies.len()));
    }
    let joined: String = replies
        .iter()
        .map(|packet| packet["reply"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(joined, long_answer);
    let snapshot = owner.snapshot();
    assert_eq!(snapshot["lastQuestion"], long_question);
    assert_eq!(snapshot["lastAnswer"], long_answer);
    assert_eq!(snapshot["historyRecords"][0]["reply"], long_answer);

    owner
        .act("serve-local-history", json!({"requestId":8}))
        .unwrap();
    let mut packets = owner.ai_writes();
    for now in [2100, 2200, 2300, 2400] {
        owner.session.tick(now).unwrap();
        packets.extend(owner.ai_writes());
    }
    assert!(
        packets
            .iter()
            .any(|packet| packet["history"]["pageItem"]["record"]["reply"]["text"] == long_answer)
    );
}

#[test]
fn received_skill_merges_partial_updates_and_resolves_actions() {
    let owner = Owner::ready(false);
    owner.inbound(7, &wire::evenai_skill(42, 2, &json!({
        "streamEnable":1, "skillId":10, "skillParam":2, "text":"Calendar", "fTextEnd":1,
        "skillInstanceId":555, "turnId":9007199254740997_i64, "id":9007199254740999_i64,
        "actionUi":{"primaryText":"Check calendar","secondaryText":"Today","actions":[{"actionId":1,"text":"Open"},{"actionId":2,"text":"Cancel"}],"focusedActionId":1,"selectionMode":1,"selectedActionIds":[1],"minSelectionCount":1,"maxSelectionCount":2},
        "itemListUi":{"resultText":"2 events today","textList":{"items":["Meeting","Lunch"],"secondaryTexts":["10:00","12:30"]},"todoList":[{"title":"Drink water","dueTimeText":"Today","completed":false}],"calendarList":[{"title":"Design review","timeText":"10:00-11:00","locationText":"Room A"}]},
        "valueUi":{"brightnessPercent":70,"distance":0,"heightLevel":2,"resultText":"Brightness 70%"},
        "featureUi":{"feature":2,"primaryText":"Translate","secondaryText":"Real-time"}
    })), 10);
    let first = owner.snapshot();
    let skill = &first["selectedSkill"];
    assert_eq!(skill["instanceId"], 555);
    assert_eq!(skill["skillName"], "Calendar");
    assert_eq!(skill["turnId"], 9007199254740997_i64);
    assert_eq!(skill["id"], 9007199254740999_i64);
    assert_eq!(skill["actions"], json!([[1, "Open"], [2, "Cancel"]]));
    assert_eq!(skill["textItems"], json!(["Meeting", "Lunch"]));
    assert_eq!(skill["secondaryTexts"], json!(["10:00", "12:30"]));
    assert_eq!(skill["todoItems"], json!([["Drink water", false]]));
    assert_eq!(
        skill["calendarItems"],
        json!(["Design review / 10:00-11:00 / Room A"])
    );
    assert_eq!(skill["brightnessPercent"], 70);
    assert_eq!(skill["featureName"], "Translate");
    assert_eq!(first["status"], "Skill UI: Calendar (#555)");

    owner.inbound(
        7,
        &wire::evenai_skill(
            43,
            2,
            &json!({"skillId":0,"skillInstanceId":555,"text":"","actionUi":{"actions":[]}}),
        ),
        11,
    );
    assert_eq!(owner.snapshot()["skills"], json!([skill]));
    assert_eq!(owner.snapshot()["selectedSkill"], *skill);
    owner.inbound(
        7,
        &wire::evenai_skill_action_confirm(1, 2, 555, &[1, 2], 0),
        12,
    );
    let confirmed = owner.snapshot();
    assert_eq!(confirmed["selectedSkill"]["active"], false);
    assert_eq!(
        confirmed["selectedSkill"]["selectedActionIds"],
        json!([1, 2])
    );
    assert_eq!(
        confirmed["skillEvent"],
        "SKILL_ACTION_CONFIRM received #555 [Open,Cancel]"
    );
    owner.inbound(7, &wire::evenai_skill_action_confirm_timeout(2, 2, 555), 13);
    assert_eq!(
        owner.snapshot()["skillEvent"],
        "SKILL_ACTION_CONFIRM_TIMEOUT received #555"
    );
    owner.inbound(7, &wire::evenai_skill_action_cancel(3, 2, 555), 14);
    assert_eq!(
        owner.snapshot()["skillEvent"],
        "SKILL_ACTION_CANCEL received #555"
    );
    owner.inbound(7, &wire::evenai_suggestion_confirm(4, 2, 9), 15);
    assert_eq!(owner.snapshot()["lastSuggestionId"], 9);
    assert_eq!(
        owner.snapshot()["skillEvent"],
        "SUGGESTION_CONFIRM received #9"
    );
}

#[test]
fn demo_skill_actions_update_snapshot_and_send_corresponding_packets() {
    let owner = Owner::ready(false);
    owner
        .act("send-demo-skill", json!({"skillId":1,"brightness":72}))
        .unwrap();
    let skill = &owner.snapshot()["selectedSkill"];
    assert_eq!(skill["skillName"], "Brightness");
    assert_eq!(skill["brightnessPercent"], 72);
    assert_eq!(skill["instanceId"], 1001);
    let packets = owner.ai_writes();
    assert_eq!(packets.len(), 1);
    let skill = &packets[0]["skill"];
    assert_eq!(skill["skillId"], 1);
    let labels: Vec<_> = skill["actionUi"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| action["text"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Brighter", "Darker", "Auto"]);

    for (action, params, event, key, info, summary) in [
        (
            "confirm-skill",
            json!({"instanceId":1001,"selectedActionIds":[1]}),
            6,
            "skillAction",
            json!({"skillInstanceId":1001,"selectedActionIds":[1]}),
            "SKILL_ACTION_CONFIRM #1001 [Brighter]",
        ),
        (
            "cancel-skill",
            json!({"instanceId":1001}),
            8,
            "skillActionCancel",
            json!({"skillInstanceId":1001}),
            "SKILL_ACTION_CANCEL #1001",
        ),
        (
            "skill-timeout",
            json!({"instanceId":1001}),
            7,
            "skillActionConfirmTimeout",
            json!({"skillInstanceId":1001}),
            "SKILL_ACTION_CONFIRM_TIMEOUT #1001",
        ),
        (
            "suggestion-confirm",
            json!({"suggestionId":3}),
            9,
            "suggestionConfirm",
            json!({"suggestionId":3}),
            "SUGGESTION_CONFIRM #3",
        ),
    ] {
        owner.act(action, params).unwrap();
        let packets = owner.ai_writes();
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0]["commandId"], 8);
        assert_eq!(packets[0]["event"]["event"], event);
        assert_eq!(packets[0]["event"][key], info);
        assert_eq!(owner.snapshot()["skillEvent"], summary);
    }
    let state = owner.snapshot();
    assert_eq!(state["selectedSkill"]["active"], false);
    assert_eq!(state["selectedSkill"]["selectedActionIds"], json!([1]));
    assert_eq!(state["lastSuggestionId"], 3);
    assert!(
        owner
            .session
            .session_diagnostics()
            .iter()
            .any(|entry| entry.label == "EVENAI_SKILL_BRIGHTNESS")
    );

    owner.act("home", json!({})).unwrap();
    let packets = owner.ai_writes();
    assert_eq!(packets[0]["home"]["greeting"], "How can I help?");
    let ids: Vec<_> = packets[0]["home"]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|suggestion| suggestion[0].as_u64().unwrap())
        .collect();
    assert_eq!(ids, [1, 2, 3]);
    owner.act("send-event", json!({"event":1})).unwrap();
    assert_eq!(owner.ai_writes()[0]["event"]["event"], 1);
    owner.act("send-demo-skill", json!({"skillId":7})).unwrap();
    let state = owner.snapshot();
    assert_eq!(state["selectedSkill"]["skillName"], "Quicklist");
    assert!(
        !state["selectedSkill"]["todoItems"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn long_native_wake_retains_the_newest_audio_and_notifications_in_order() {
    let mut owner = Owner::ready(true);
    owner.connect_left();
    owner
        .act("set-auto-capture", json!({"enable":true}))
        .unwrap();
    owner.wake(20);
    owner.session.drain_events();
    let reference = g2_audio::Lc3Decoder::new().unwrap();
    let mut input = fixture(5);
    let mut pcm = Vec::new();
    for n in 0..600 {
        input[204] = n as u8;
        owner.mic(&input, n + 21);
        pcm.extend(reference.decode(input.clone()).unwrap());
    }

    owner.act("capture-recent", json!({})).unwrap();
    let capture = owner.session.take_even_ai_capture().unwrap();
    assert_eq!(capture, pcm[pcm.len() - 256 * 1024..]);
    assert!(owner.session.take_even_ai_capture().is_none());
    let events = owner.session.drain_events();
    assert_eq!(events.len(), 512);
    for (event, n) in events.iter().zip(88..600) {
        assert_eq!(event.role, LEFT);
        assert_eq!(event.received_at_ms, n + 21);
        assert_eq!(event.payload[204], n as u8);
    }
    assert!(owner.session.drain_events().is_empty());
}

#[test]
fn manual_native_capture_returns_only_current_wake_audio_even_with_late_vad_end() {
    for vad in [false, true] {
        let mut owner = Owner::ready(true);
        owner.connect_left();
        owner
            .act("set-auto-capture", json!({"enable":true}))
            .unwrap();
        let voiced = fixture(5);
        let quiet = fixture_bytes(
            include_str!("../../../crates/audio/fixtures/expected-decode.json"),
            "/plc/packetBase64",
        );
        owner.mic(&voiced, 10);
        owner.wake(20);
        assert!(owner.act("capture-recent", json!({})).is_err());
        assert_eq!(owner.snapshot()["error"], "no_recent_audio");

        owner.act("reset-mic-pcm", json!({})).unwrap();
        owner.mic(&quiet, 21);
        assert!(owner.act("capture-recent", json!({})).is_err());
        assert_eq!(owner.snapshot()["error"], "recent_audio_too_quiet");
        assert!(owner.session.take_even_ai_capture().is_none());

        owner.act("reset-mic-pcm", json!({})).unwrap();
        owner.mic(&voiced, 22);
        owner.inbound(7, &wire::evenai_ctrl(5, 1, 8, Some(2), Some(1), 0), 23);
        if vad {
            owner.inbound(7, &wire::evenai_vad(6, 1, 8, 0), 24);
        }
        for now in 25..29 {
            owner.mic(&voiced, now);
        }
        owner.act("capture-recent", json!({})).unwrap();
        assert_eq!(owner.snapshot()["mic"]["captureSource"], "recent");
        let capture = owner.session.take_even_ai_capture().unwrap();
        assert_eq!(capture, pcm(&owner.mic_snapshot())[PCM_PACKET_BYTES..]);
        if vad {
            owner.mic(&voiced, 29);
            owner.inbound(7, &wire::evenai_vad(7, 2, 8, 0), 30);
        }
        assert!(owner.session.take_even_ai_capture().is_none());
        owner
            .act(
                "ask-mock",
                json!({"question":"지금 몇 시야?","answer":"Local answer"}),
            )
            .unwrap();
        for now in [31, 400] {
            owner.session.tick(now).unwrap();
        }
        assert_eq!(owner.snapshot()["lastQuestion"], "지금 몇 시야?");
        assert_eq!(owner.snapshot()["lastAnswer"], "Local answer");
    }
}

#[test]
fn native_capture_detects_one_utterance_after_silence() {
    let mut owner = Owner::ready(true);
    owner.connect_left();
    owner
        .act("set-auto-capture", json!({"enable":true}))
        .unwrap();
    owner.wake(10);
    let voiced = fixture(5);
    let quiet = fixture_bytes(
        include_str!("../../../crates/audio/fixtures/expected-decode.json"),
        "/plc/packetBase64",
    );
    for now in 11..23 {
        owner.mic(&quiet, now);
        assert!(owner.session.take_even_ai_capture().is_none());
    }
    owner.mic(&voiced, 23);
    let mut captures = Vec::new();
    for now in 24..64 {
        owner.mic(&quiet, now);
        if owner.snapshot()["mic"]["captureReady"] == true {
            assert_eq!(owner.snapshot()["mic"]["captureSource"], "voice");
        }
        if let Some(capture) = owner.session.take_even_ai_capture() {
            captures.push(capture);
        }
    }
    let [utterance] = captures.as_slice() else {
        panic!("expected one utterance")
    };
    assert!(utterance.len() >= 11 * PCM_PACKET_BYTES);
    assert_eq!(
        utterance,
        &pcm(&owner.mic_snapshot())[12 * PCM_PACKET_BYTES..12 * PCM_PACKET_BYTES + utterance.len()]
    );
}

#[test]
fn vad_hands_off_only_the_pcm_between_boundaries_and_leaves_mic_armed() {
    let mut owner = Owner::ready(false);
    owner.connect_left();
    owner
        .act("set-auto-capture", json!({"enable":true}))
        .unwrap();
    owner.wake(10);
    owner.session.tick(190).unwrap();
    owner.ack_hub(1, 4, 0, 191);
    owner.ack_hub(16, 19, 1, 192);
    assert_eq!(owner.snapshot()["mic"]["armed"], true);

    let before = fixture(4);
    owner.mic(&before, 193);
    owner.mic(&before, 194);
    owner.vad(1, 195);
    owner.mic(&fixture(5), 196);
    owner.vad(2, 197);
    owner.mic(&before, 198);
    assert_eq!(owner.snapshot()["mic"]["captureSource"], "voice");
    let captured = owner.session.take_even_ai_capture().unwrap();
    assert_eq!(
        captured,
        pcm(&owner.mic_snapshot())[2 * PCM_PACKET_BYTES..3 * PCM_PACKET_BYTES]
    );
    assert!(owner.session.take_even_ai_capture().is_none());
    owner
        .act(
            "ask-mock",
            json!({"question":"Fresh question","answer":"Local answer"}),
        )
        .unwrap();
    for now in [199, 548] {
        owner.session.tick(now).unwrap();
    }
    assert_eq!(owner.snapshot()["lastQuestion"], "Fresh question");
    assert_eq!(owner.snapshot()["lastAnswer"], "Local answer");
    assert_eq!(owner.snapshot()["mic"]["armed"], true);
}

#[test]
fn missing_left_lens_disables_capture_before_any_hub_write() {
    let owner = Owner::ready(true);
    let error = owner.act("start-capture", json!({})).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("left G2 lens is required for audio")
    );
    assert_eq!(owner.snapshot()["mic"]["armed"], false);
    assert_eq!(owner.snapshot()["mic"]["capturing"], false);
    assert!(owner.writes(0xe0).is_empty());
}

#[test]
fn malformed_lc3_and_left_lens_reconnect_recover_without_synthetic_pcm() {
    let mut owner = Owner::ready(false);
    owner.connect_left();
    let expected: Value = serde_json::from_str(include_str!(
        "../../../crates/audio/fixtures/expected-decode.json"
    ))
    .unwrap();
    let packet = fixture(4);
    owner.mic(&packet[..203], 10);
    let failed = &owner.mic_snapshot()["stats"];
    assert_eq!(failed["pcmError"], "invalid_length");
    assert_eq!(failed["pcmBytes"], 0);
    assert_eq!(failed["pcmSha256"], Value::Null);
    assert_eq!(failed["waveform"], json!([]));
    assert_eq!(failed["decoder"], "idle");

    owner.mic(&packet, 110);
    let good = &owner.mic_snapshot()["stats"];
    assert_eq!(good["pcmBytes"], PCM_PACKET_BYTES);
    assert_eq!(good["pcmSha256"], expected["pcmSha256"]);
    assert_eq!(good["pcmError"], Value::Null);
    assert_eq!(good["decoder"], "open");

    let generation = owner.left.unwrap();
    owner.session.disconnect(LEFT).unwrap();
    assert_eq!(owner.snapshot()["mic"]["streaming"], false);
    assert_eq!(owner.snapshot()["mic"]["armed"], false);
    assert_eq!(owner.mic_snapshot()["stats"]["pcmBytes"], PCM_PACKET_BYTES);
    assert_eq!(owner.mic_snapshot()["stats"]["decoder"], "idle");
    owner.connect_left();
    owner
        .session
        .receive_notification(LEFT, generation, MIC_NOTIFY.into(), packet, 160)
        .unwrap();
    assert_eq!(owner.mic_snapshot()["stats"]["pcmBytes"], PCM_PACKET_BYTES);

    owner.mic(&fixture(5), 210);
    let next = &owner.mic_snapshot()["stats"];
    assert_eq!(owner.snapshot()["mic"]["streaming"], true);
    assert_eq!(next["decoder"], "open");
    assert_eq!(next["pcmBytes"], PCM_PACKET_BYTES * 2);
    assert_eq!(next["pcmSha256"], expected["pcmSha256"]);
}

#[test]
fn stopped_microphone_counts_buffered_notifications_without_resuming_streaming() {
    let mut owner = Owner::ready(false);
    owner.connect_left();
    owner.act("audio-start", json!({})).unwrap();
    owner.ack_hub(1, 4, 0, 10);
    owner.ack_hub(16, 19, 1, 11);
    assert_eq!(owner.snapshot()["mic"]["armed"], true);
    assert_eq!(owner.snapshot()["mic"]["streaming"], false);

    owner.session.tick(300).unwrap();
    owner.act("audio-stop", json!({})).unwrap();
    let packet = fixture(4);
    for received_at in 20..220 {
        owner.mic(&packet, received_at);
        assert_eq!(owner.snapshot()["mic"]["streaming"], false);
    }
    owner.ack_hub(16, 19, 0, 301);
    owner.session.tick(410).unwrap();
    let snapshot = owner.snapshot();
    assert_eq!(snapshot["mic"]["streaming"], false);
    assert_eq!(snapshot["mic"]["armed"], false);
    assert_eq!(snapshot["mic"]["stats"]["packets"], 200);
}
