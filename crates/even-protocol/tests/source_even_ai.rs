//! Pinned TypeScript EvenAiProto inputs and exact wire bytes from its test suite.
use even_protocol::{g2::services as wire, util::bytes_to_hex};
use serde_json::json;

#[test]
fn preserves_optional_uint32_voice_wakeup_settings_and_existing_session_ids() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_config_with_wake_mask(
            1, 1, 2, 0, 1, 30, 42, None
        )),
        "080a10016a0a0801100220002801301e702a"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_config_with_wake_mask(
            1,
            1,
            2,
            0,
            1,
            30,
            42,
            Some(0)
        )),
        "080a10016a0c0801100220002801301e3800702a"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_config_with_wake_mask(
            1,
            1,
            2,
            0,
            1,
            30,
            42,
            Some(1)
        )),
        "080a10016a0c0801100220002801301e3801702a"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_config_with_wake_mask(
            1,
            1,
            2,
            0,
            1,
            30,
            42,
            Some(4294967295)
        )),
        "080a10016a100801100220002801301e38ffffffff0f702a"
    );
}

#[test]
fn history_page_request_round_trip() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_request(
            7,
            3,
            12,
            2,
            1700000000i64,
            15
        )),
        "080c10078201100801120c080c10021880e2cfaa06200f7003"
    );
}

#[test]
fn history_page_item_and_end_round_trip_with_topic_and_record() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_item(
            1,
            1,
            4,
            1,
            0,
            &json!({"createdAtUtcS":1500,"ask":{"text":"How's the weather?","turnId":5,"id":1},"reply":{"text":"It's sunny","fTextEnd":1,"turnId":5,"id":2},"skill":{"skillId":1,"skillInstanceId":77,"text":"Brightness"}}),
            Some(
                &json!({"topicId":1,"anchorId":99,"title":"Conversation topic","startAtUtcS":1000,"endAtUtcS":2000,"recordCount":2,"timeText":"12-15 10:00"})
            )
        )),
        "080c10018201990108021a9401080410011800222d080110631a12436f6e766572736174696f6e20746f70696320e80728d00f30023a0b31322d31352031303a30302a5d08dc0b12220800100018002212486f7727732074686520776561746865723f28003000380540011a1a080010001800220a497427732073756e6e7928003001400548022218080010011800220a4272696768746e65737328003000384d7001"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_end(
            1, 1, 4, 1, 0, 1, true, false
        )),
        "080c100182010e0803220a080410011800200128017001"
    );
}

#[test]
fn skill_info_all_ui_models_round_trip() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill(
            42,
            2,
            &json!({"streamEnable":1,"skillId":10,"skillParam":2,"text":"Calendar","errorCode":0,"fTextEnd":1,"skillInstanceId":555,"actionUi":{"primaryText":"Check calendar","secondaryText":"Today","actions":[{"actionId":1,"text":"Open"},{"actionId":2,"text":"Cancel"}],"focusedActionId":1,"selectionMode":0,"selectedActionIds":[1],"minSelectionCount":1,"maxSelectionCount":1},"itemListUi":{"resultText":"2 events today","textList":{"items":["Meeting","Lunch"],"secondaryTexts":["10:00","12:30"]},"todoList":[{"title":"Drink water","dueTimeText":"Today","completed":false}],"calendarList":[{"title":"Design review","timeText":"10:00-11:00","locationText":"Room A"}]},"valueUi":{"brightnessPercent":70,"distance":0,"heightLevel":2,"resultText":"Brightness 70%"},"featureUi":{"feature":2,"primaryText":"Translate","secondaryText":"Real-time"},"turnId":9,"id":10})
        )),
        "0806102a42fa010801100a1802220843616c656e6461722800300138ab0442370a0e436865636b2063616c656e6461721205546f6461791a08080112044f70656e1a0a0802120643616e63656c200128003001380140014a720a0e32206576656e747320746f646179121e0a074d656574696e670a054c756e6368120531303a3030120531323a33301a180a160a0b4472696e6b2077617465721205546f646179180022260a240a0d44657369676e20726576696577120b31303a30302d31313a30301a06526f6f6d20415216084610001802220e4272696768746e657373203730255a18080212095472616e736c6174651a095265616c2d74696d656809700a7002"
    );
}

#[test]
fn skill_action_events_round_trip() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill_action_confirm(1, 2, 777, &[1, 3], 0)),
        "08081001520b08062207088906100110037002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill_action_confirm_timeout(1, 2, 777)),
        "08081001520708072a030889067002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill_action_cancel(1, 2, 777)),
        "080810015207080832030889067002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_suggestion_confirm(1, 2, 9)),
        "08081001520608093a0208097002"
    );
}

#[test]
fn existing_event_and_ask_still_parse() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_event(5, 1, 5, 0, Some(2), None)),
        "08081005520608051a0208027001"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_ask(1, 1, "hello", 0, 0, 0, 0, 3, 4, 0)),
        "080310012a11080010001800220568656c6c6f380340047001"
    );
}

#[test]
fn encodes_explicit_zeros_and_repeated_fields() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_ask(1, 0, "", 0, 0, 0, 0, 0, 0, 0)),
        "080310012a0808001000180022007000"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill(
            1,
            2,
            &json!({"skillId":0,"actionUi":{"selectedActionIds":[0,2]}})
        )),
        "080610014220080010001800220028003000380042100a0012002000280030003002380040007002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_end(
            1, 1, 1, 1, 0, 0, false, false
        )),
        "080c100182010c0803220808011001180020007001"
    );
}

#[test]
fn round_trips_agent_home_prompt_config_and_provides_labels() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_home(
            1,
            2,
            "Hi",
            Some(&json!([[1, "One"], [2, "Two"]])),
            0
        )),
        "080b10017a160a0248691207080112034f6e6512070802120354776f7002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_agent_menu(
            3,
            4,
            5,
            6,
            &json!([{"agentId":1,"name":"Even AI"},{"agentId":2,"name":"Muse"}]),
            13
        )),
        "080d10038a011b080510061a0b080112074576656e2041491a08080212044d7573657004"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_agent_switch_request(3, 4, 1, 2, 7)),
        "080f10039a01060801100218077004"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_agent_switch_response(3, 4, 1, 2, 3, 8)),
        "08101003a2010808011002180320087004"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_agent_switch_info_mobile(
            3, 4, 9, "A", "B", 10
        )),
        "08111003aa010a08091201411a0142200a7004"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_prompt(1, 2, 3, 4, 5, "ask", 0)),
        "080710014a0b0803180420052a0361736b7002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_config_with_wake_mask(
            1, 1, 2, 0, 1, 30, 0, None
        )),
        "080a10016a0a0801100220002801301e7000"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_heartbeat(1, 2, 3, 0)),
        "080910015a0208037002"
    );
    assert_eq!(
        bytes_to_hex(&wire::evenai_ctrl(1, 1, 2, Some(3), Some(4), 0)),
        "080110011a0808011a04080310047002"
    );
}

#[test]
fn splits_text_at_utf8boundaries_without_breaking_code_points() {
    assert_eq!(wire::split_utf8("", 512), [""]);
    assert_eq!(wire::split_utf8("hello", 512), ["hello"]);
    assert_eq!(wire::split_utf8("ab😀cd", 4), ["ab", "😀", "cd"]);
    assert_eq!(wire::split_utf8("😀", 1), ["😀"]);
}

#[test]
fn encodes_a_history_item_with_ask_reply_prompt_agent_switch_and_topic() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_item(
            9,
            4,
            21,
            3,
            5,
            &json!({"createdAtUtcS":1900000000i64,"ask":{"cmdCnt":2,"streamEnable":1,"textMode":0,"text":"Find\nnext","errorCode":4096,"replaceFrom":3,"turnId":123456789012i64,"id":98765432100i64},"reply":{"cmdCnt":3,"streamEnable":1,"textMode":0,"text":"Next train in 4 min","errorCode":2048,"fTextEnd":1,"turnId":123456789012i64,"id":98765432101i64},"prompt":{"promptType":6,"errorCode":17,"turnId":55,"id":66,"text":"Prompt • text"},"agentSwitchInfo":{"id":77,"primaryText":"Even AI","secondaryText":"Muse","anchorId":88}}),
            Some(
                &json!({"topicId":501,"anchorId":502,"title":"Planning • trip","startAtUtcS":1800000000i64,"endAtUtcS":1800003600i64,"recordCount":8,"timeText":"12-18 09:00"})
            )
        )),
        "080c10098201d00108021acb01081510031805223408f50310f6031a11506c616e6e696e6720e280a220747269702080a4a7da062890c0a7da0630083a0b31322d31382030393a30302a8c010880e6fe89071224080210011800220946696e640a6e65787428802030033894b4e4f4cb0340a4ca83f7ef021a2e08031001180022134e65787420747261696e20696e2034206d696e28801030014094b4e4f4cb0348a5ca83f7ef022a1908061011183720422a0f50726f6d707420e280a220746578743213084d12074576656e2041491a044d75736520587004"
    );
}

#[test]
fn ends_a_failed_history_page_that_has_newer_records_only() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_history_page_end(
            12, 6, 22, 3, 1, 7, false, true
        )),
        "080c100c82010e0803220a081610031801200730017006"
    );
}

#[test]
fn confirms_skill_actions_with_an_error_and_keeps_action_id_zero() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill_action_confirm(
            13,
            8,
            909,
            &[0, 7, 12],
            5
        )),
        "0808100d520f080610052209088d0710001007100c7008"
    );
}

#[test]
fn encodes_a_multi_select_skill_action_sheet() {
    assert_eq!(
        bytes_to_hex(&wire::evenai_skill(
            68,
            6,
            &json!({"streamEnable":1,"skillId":7,"skillParam":9,"text":"Choose items","errorCode":3,"fTextEnd":1,"skillInstanceId":808,"actionUi":{"primaryText":"Pick","secondaryText":"Multi select","actions":[{"actionId":4,"text":"Apply"},{"actionId":9,"text":"Reset"}],"focusedActionId":4,"selectionMode":1,"selectedActionIds":[0,4,9],"minSelectionCount":1,"maxSelectionCount":3},"valueUi":{"distance":120,"resultText":"Distance 120m"},"turnId":12345678901i64,"id":12345678902i64})
        )),
        "080610444274080110071809220c43686f6f7365206974656d732803300138a80642380a045069636b120c4d756c74692073656c6563741a09080412054170706c791a09080912055265736574200428013000300430093801400352111078220d44697374616e6365203132306d68b5b8f0fe2d70b6b8f0fe2d7006"
    );
}

#[test]
fn diagnostic_packet_keeps_raw_and_valid_prefix_while_live_sessions_reject_malformed_input() {
    let truncated = even_protocol::util::hex_to_bytes("080310052a042202686980").unwrap();
    let packet = wire::parse_evenai(&truncated);
    assert_eq!(packet["ask"]["text"], "hi");
    assert_eq!(packet["raw"], json!(truncated));
    let empty = wire::parse_evenai(&[]);
    assert_eq!(empty["command_id"], 0);
    assert_eq!(empty["raw"], json!([]));
    assert!(wire::try_parse_evenai(&truncated).is_err());
    assert!(wire::try_parse_evenai(&[]).is_err());
}

#[test]
fn history_topic_and_deletions_are_independent_fields() {
    let packet=wire::parse_evenai(&even_protocol::util::hex_to_bytes("080c100382013008002a18080510061a05546f7069632007280830093a0531303a30303204080b100c3804420a080d100e180f201028117009").unwrap());
    let history = &packet["history"];
    assert_eq!(history["errorCode"], 4);
    assert_eq!(history["topic"]["title"], "Topic");
    assert_eq!(history["deleteRecord"]["id"], 11);
    assert_eq!(history["deleteTopic"]["topicId"], 13);
    assert_eq!(history["deleteTopic"]["recordCount"], 17);
}
