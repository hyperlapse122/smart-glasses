//! Synthetic packets for the JSON consumed by SDK clients. No device captures are required.

use even_protocol::g2::services as wire;
use even_sdk::{SdkError, even_ai::decode_even_ai_packet};
use serde_json::{Value, json};

const MAGIC: i64 = 41;
const SESSION: i64 = 180;

fn decode(command: i64, bytes: Vec<u8>) -> Value {
    let value: Value = serde_json::from_str(&decode_even_ai_packet(bytes).unwrap()).unwrap();
    assert_eq!(value["commandId"], command);
    assert_eq!(value["sessionId"], SESSION);
    assert_eq!(value["magic"], MAGIC);
    value
}

#[test]
fn control_and_state_expose_mobile_names() {
    let ctrl = wire::evenai_ctrl(MAGIC, 2, SESSION, Some(3), Some(1), 4);
    assert_eq!(
        decode(1, ctrl)["ctrl"],
        json!({
            "status": 2, "errorCode": 4, "triggerSource": 3, "displayLayer": 1
        })
    );
    let vad = wire::evenai_vad(MAGIC, 2, SESSION, 0);
    assert_eq!(decode(2, vad)["vad"], json!({"vadStatus":2,"errorCode":0}));
    assert_eq!(
        decode(4, wire::evenai_analyse(MAGIC, SESSION, 7))["analyseError"],
        7
    );
    let beat = wire::evenai_heartbeat(MAGIC, SESSION, 5, 0);
    assert_eq!(
        decode(9, beat)["heartbeat"],
        json!({"hbCnt":5, "errorCode":0})
    );
    let config = wire::evenai_config_with_wake_mask(MAGIC, 1, 2, 0, 1, 30, SESSION, Some(3));
    assert_eq!(
        decode(10, config)["config"]["disableVoiceWakeupDuringFeatures"],
        3
    );
    let response = wire::evenai_comm_response(MAGIC, SESSION, 11);
    assert_eq!(decode(161, response)["commError"], 11);
}

#[test]
fn conversation_defaults_and_lists_survive_json_projection() {
    let ask = wire::evenai_ask(MAGIC, SESSION, "Hello 🌍", 1, 1, 2, 3, 7, 11, 0);
    assert_eq!(
        decode(3, ask)["ask"],
        json!({
            "cmdCnt":1, "errorCode":0, "id":11, "replaceFrom":3, "streamEnable":1,
            "text":"Hello 🌍", "textMode":2, "turnId":7
        })
    );
    let reply = wire::evenai_reply(MAGIC, SESSION, "A", 1, 0, 1, 1, 0, 0, 0);
    assert_eq!(
        decode(5, reply)["reply"],
        json!({
            "cmdCnt":1, "errorCode":0, "fTextEnd":1, "id":0, "streamEnable":0,
            "text":"A", "textMode":1, "turnId":0
        })
    );
    let prompt = wire::evenai_prompt(MAGIC, SESSION, 2, 7, 11, "prompt", 0);
    assert_eq!(decode(7, prompt)["prompt"]["turnId"], 7);
    let skill = wire::evenai_skill(
        MAGIC,
        SESSION,
        &json!({
            "skillId":6, "text":"shopping", "itemListUi":{"todoList":[{"title":"bread"}]}
        }),
    );
    assert_eq!(
        decode(6, skill)["skill"]["itemListUi"]["todoList"][0]["title"],
        "bread"
    );
    let home = wire::evenai_home(
        MAGIC,
        SESSION,
        "welcome",
        Some(&json!([{"suggestionId":4,"text":"walk"}])),
        0,
    );
    assert_eq!(
        decode(11, home)["home"]["suggestions"],
        json!([[4, "walk"]])
    );
}

#[test]
fn event_details_preserve_the_selected_action_and_suggestion_ids() {
    for (payload, key, expected) in [
        (
            wire::evenai_event(MAGIC, SESSION, 1, 0, Some(2), None),
            "longPressDurationType",
            json!(2),
        ),
        (
            wire::evenai_skill_action_confirm(MAGIC, SESSION, 9, &[3, 4], 0),
            "skillAction",
            json!({"skillInstanceId":9,"selectedActionIds":[3,4]}),
        ),
        (
            wire::evenai_skill_action_cancel(MAGIC, SESSION, 9),
            "skillActionCancel",
            json!({"skillInstanceId":9}),
        ),
        (
            wire::evenai_skill_action_confirm_timeout(MAGIC, SESSION, 9),
            "skillActionConfirmTimeout",
            json!({"skillInstanceId":9}),
        ),
        (
            wire::evenai_suggestion_confirm(MAGIC, SESSION, 4),
            "suggestionConfirm",
            json!({"suggestionId":4}),
        ),
    ] {
        assert_eq!(decode(8, payload)["event"][key], expected, "{key}");
    }
}

#[test]
fn history_records_have_the_same_defaults_as_current_messages() {
    let request = wire::evenai_history_page_request(MAGIC, SESSION, 1, 2, 3, 4);
    assert_eq!(
        decode(12, request)["history"]["pageRequest"]["maxRecords"],
        4
    );
    let item = wire::evenai_history_page_item(
        MAGIC,
        SESSION,
        1,
        2,
        3,
        &json!({"ask":{"text":"问"}}),
        None,
    );
    assert_eq!(
        decode(12, item)["history"]["pageItem"]["record"]["ask"],
        json!({
            "cmdCnt":0, "errorCode":0, "id":0, "replaceFrom":0, "streamEnable":0,
            "text":"问", "textMode":0, "turnId":0
        })
    );
    let end = wire::evenai_history_page_end(MAGIC, SESSION, 1, 2, 3, 4, true, false);
    let page = decode(12, end);
    assert_eq!(page["history"]["pageEnd"]["hasOlder"], true);
    assert_eq!(page["history"]["pageEnd"]["hasNewer"], false);
}

#[test]
fn both_agent_switch_wire_orders_give_the_same_public_record() {
    let request = wire::evenai_agent_menu_request(MAGIC, SESSION);
    assert_eq!(decode(14, request)["agentMenuRequest"], true);
    let menu = wire::evenai_agent_menu(
        MAGIC,
        SESSION,
        1,
        3,
        &json!([{"agentId":3,"name":"Atlas"}]),
        13,
    );
    assert_eq!(decode(13, menu)["agentMenu"]["items"][0]["name"], "Atlas");
    let switch = wire::evenai_agent_switch_request(MAGIC, SESSION, 1, 2, 3);
    assert_eq!(decode(15, switch)["agentSwitchRequest"]["agentId"], 3);
    let response = wire::evenai_agent_switch_response(MAGIC, SESSION, 1, 2, 3, 4);
    assert_eq!(
        decode(16, response)["agentSwitchResponse"]["currentAgentId"],
        4
    );
    let canonical = wire::evenai_agent_switch_info(MAGIC, SESSION, 2, "One", "Two", 3);
    let mobile = wire::evenai_agent_switch_info_mobile(MAGIC, SESSION, 2, "One", "Two", 3);
    assert_ne!(canonical, mobile);
    for payload in [canonical, mobile] {
        assert_eq!(
            decode(17, payload)["agentSwitchInfo"],
            json!({
                "anchorId":3, "id":2, "primaryText":"One", "secondaryText":"Two"
            })
        );
    }
}

#[test]
fn missing_command_and_truncated_control_are_invalid_inputs() {
    for payload in [vec![], vec![0x10, 41], vec![0x08, 1, 0x1a, 2, 0x08]] {
        assert!(matches!(
            decode_even_ai_packet(payload),
            Err(SdkError::InvalidInput { .. })
        ));
    }
}
