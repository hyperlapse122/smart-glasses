//! Client command vectors from pinned gatt-bridge-guards.test.ts:107.
use base64::{Engine, engine::general_purpose::STANDARD};
use even_emulator_bridge::{
    gatt::{self, PeerId, uuid},
    protocol::{self, Command, ErrorCode, RequestId},
};
use serde_json::{Value, json};
fn error(v: Value, code: ErrorCode) {
    assert_eq!(
        protocol::parse_client_message(&v).unwrap_err().code,
        code,
        "{v}"
    );
}
#[test]
fn client_commands_validate_ids_characteristics_modes_base64_and_mtu() {
    let id = "conn-g2_r-1";
    for v in [
        json!({"type":"scan_start","requestId":"scan-1"}),
        json!({"type":"scan_start","id":7}),
        json!({"type":"connect","requestId":"c","peer":"r1"}),
        json!({"type":"disconnect","requestId":"d","connectionId":id}),
        json!({"type":"subscribe","requestId":"s","connectionId":id,"characteristic":uuid::G2_CONTROL_NOTIFY.to_uppercase(),"enable":true}),
    ] {
        assert!(protocol::parse_client_message(&v).is_ok(), "{v}");
    }
    for invalid in [
        Value::Null,
        json!(""),
        json!(" has space"),
        json!("x".repeat(129)),
        json!(-1),
        json!(1.5),
    ] {
        error(
            json!({"type":"scan_start","requestId":invalid}),
            ErrorCode::InvalidRequestId,
        );
    }
    error(json!({"type":"scan_start"}), ErrorCode::InvalidRequestId);
    error(json!([]), ErrorCode::InvalidMessage);
    let unknown =
        protocol::parse_client_message(&json!({"type":"bogus","requestId":"u-1"})).unwrap_err();
    assert_eq!(unknown.code, ErrorCode::UnknownCommand);
    assert_eq!(unknown.request_id, Some(RequestId::Text("u-1".into())));
    error(
        json!({"type":"connect","requestId":"c","peer":"g2"}),
        ErrorCode::UnknownPeer,
    );
    error(
        json!({"type":"disconnect","requestId":"d","connectionId":"conn-g2_r-0"}),
        ErrorCode::InvalidConnectionId,
    );
    for bad in [
        "conn-g2_r-0",
        "conn-g2_r-01",
        "conn-g2-r-1",
        "conn-r1-1/../x",
        "conn-unknown-1",
    ] {
        assert!(gatt::parse_connection_id(bad).is_none());
    }
    assert_eq!(gatt::parse_connection_id(id), Some((PeerId::G2R, 1)));
    assert_eq!(gatt::try_connection_id(PeerId::R1, 0), None);
    assert_eq!(
        gatt::try_connection_id(PeerId::R1, 1),
        Some("conn-r1-1".into())
    );
    assert_eq!(
        gatt::try_connection_id(PeerId::R1, gatt::MAX_GENERATION + 1),
        None
    );
    error(
        json!({"type":"subscribe","requestId":"s","connectionId":id,"characteristic":"bad","enable":true}),
        ErrorCode::UnknownCharacteristic,
    );
    error(
        json!({"type":"subscribe","requestId":"s","connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"enable":true}),
        ErrorCode::CharacteristicNotNotifiable,
    );
    error(
        json!({"type":"subscribe","requestId":"s","connectionId":id,"characteristic":uuid::G2_CONTROL_NOTIFY,"enable":"yes"}),
        ErrorCode::InvalidMessage,
    );
    for (ch, with, code) in [
        (
            uuid::G2_CONTROL_WRITE,
            true,
            ErrorCode::WriteTypeNotSupported,
        ),
        (
            uuid::R1_DFU_CONTROL,
            false,
            ErrorCode::WriteTypeNotSupported,
        ),
        (
            uuid::G2_CONTROL_NOTIFY,
            false,
            ErrorCode::CharacteristicNotWritable,
        ),
    ] {
        error(
            json!({"type":"write","requestId":"w","connectionId":id,"characteristic":ch,"data":"AQ==","withResponse":with}),
            code,
        );
    }
    error(
        json!({"type":"write","requestId":"w","connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":"***","withResponse":false}),
        ErrorCode::InvalidBase64,
    );
    error(
        json!({"type":"write","requestId":"w","connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":STANDARD.encode(vec![0;gatt::MAX_WRITE_BYTES+1]),"withResponse":false}),
        ErrorCode::PayloadTooLarge,
    );
    let write=protocol::parse_client_message(&json!({"type":"write","requestId":"w","connectionId":id,"characteristic":uuid::G2_CONTROL_WRITE,"data":"AQID","withResponse":false})).unwrap();
    assert!(matches!(write.command,Command::Write{data,..} if data==[1,2,3]));
    for mtu in [23, 247, 517] {
        assert!(
            protocol::parse_client_message(
                &json!({"type":"request_mtu","requestId":"m","connectionId":id,"mtu":mtu})
            )
            .is_ok()
        );
    }
    for mtu in [json!(22), json!(518), json!(23.5), json!("247")] {
        error(
            json!({"type":"request_mtu","requestId":"m","connectionId":id,"mtu":mtu}),
            ErrorCode::InvalidMtu,
        );
    }
    assert_eq!(PeerId::parse("g2_r"), Some(PeerId::G2R));
    assert_eq!(PeerId::parse("g2"), None);
    assert_eq!(ErrorCode::QueueOverflow.as_str(), "QUEUE_OVERFLOW");
    assert!(protocol::is_gatt_error_code("QUEUE_OVERFLOW"));
    assert!(!protocol::is_gatt_error_code("NOT_A_CODE"));
    // Non-finite numbers are not JSON; the bridge rejects them before command parsing.
    for invalid in ["NaN", "Infinity"] {
        assert_eq!(
            protocol::parse_client_text(&format!(
                "{{\"type\":\"scan_start\",\"requestId\":{invalid}}}"
            ))
            .unwrap_err()
            .code,
            ErrorCode::InvalidJson
        );
    }
}
