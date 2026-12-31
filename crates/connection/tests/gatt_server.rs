//! Server-message vectors from the pinned GATT contract, through the exported SDK boundary.

// Adapted from even-sdk at 09bc6bb. The imports target glasses-connection.
use even_protocol::gatt::{self, PeerId, R1Mode, ServiceSupport, uuid::*};
use glasses_connection::connection::is_valid_gatt_server_message;
use serde_json::{Value, json};

fn valid(message: &Value) -> bool {
    is_valid_gatt_server_message(message.to_string())
}

fn reply(command: &str, id: &str, result: Value) -> Value {
    json!({"type":"response","command":command,"requestId":id,"result":result})
}

fn replaced(mut message: Value, path: &str, value: Value) -> Value {
    *message.pointer_mut(path).expect("existing test field") = value;
    message
}

#[test]
fn original_server_message_contract() {
    let ad = json!({"peer":"g2_r","name":"Even G2_S21_R_0201","address":"02:45:76:00:02:01",
        "connectable":true,"serviceUuids":[G2_CONTROL_SERVICE],"emulator":{"backend":"renode","executesFirmware":true}});
    let id = "conn-g2_r-1";
    let services = gatt::peer_services(
        PeerId::G2R,
        R1Mode::Application,
        ServiceSupport {
            g2_ota: true,
            r1_dfu: true,
        },
    );
    let connection = json!({"connectionId":id,"peer":"g2_r","generation":1,"mtu":23,"name":ad["name"],
        "address":ad["address"],"services":gatt::describe_services(&services),"emulator":ad["emulator"]});
    let notify = json!({"type":"notification","connectionId":id,"peer":"g2_r","generation":1,
        "service":G2_CONTROL_SERVICE,"characteristic":G2_CONTROL_NOTIFY,"data":"AQID","length":3,"seq":4,"timeMs":10});
    let ad_event = json!({"type":"advertisement","advertisement":ad});
    let disconnected = json!({"type":"disconnected","connectionId":id,"peer":"g2_r","generation":1,"reason":"requested"});
    let error = json!({"type":"error","requestId":"e1","code":"UNKNOWN_COMMAND","message":"unknown command x"});
    let start = reply(
        "scan_start",
        "r1",
        json!({"scanning":true,"advertisements":[ad]}),
    );
    let connect = reply("connect", "r3", connection);
    let write = reply(
        "write",
        "r6",
        json!({"connectionId":id,"characteristic":G2_CONTROL_WRITE,"written":2,"withResponse":false}),
    );
    let mtu = reply(
        "request_mtu",
        "r7",
        json!({"connectionId":id,"mtu":247,"previousMtu":23}),
    );
    let accepted = [
        &start,
        &reply("scan_stop", "r2", json!({"scanning":false})),
        &connect,
        &reply(
            "disconnect",
            "r4",
            json!({"connectionId":id,"disconnected":true}),
        ),
        &reply(
            "subscribe",
            "r5",
            json!({"connectionId":id,"characteristic":G2_CONTROL_NOTIFY,"subscribed":true}),
        ),
        &write,
        &mtu,
        &notify,
        &ad_event,
        &disconnected,
        &error,
        &json!({"type":"error","requestId":null,"code":"INVALID_JSON","message":"bad json"}),
    ];
    for message in accepted {
        assert!(valid(message), "{message}");
    }
    let mut mismatched_lens = notify.clone();
    mismatched_lens["peer"] = json!("g2_l");
    mismatched_lens["service"] = json!(G2_RENDER_SERVICE);
    mismatched_lens["characteristic"] = json!(G2_RENDER_NOTIFY);
    let rejected = [
        Value::Null,
        json!({"type":"unknown"}),
        replaced(connect.clone(), "/requestId", json!("")),
        replaced(connect.clone(), "/result/generation", json!(2)),
        replaced(connect, "/result/mtu", json!(22)),
        replaced(write, "/result/written", json!(gatt::MAX_WRITE_BYTES + 1)),
        replaced(mtu, "/result/previousMtu", json!(22)),
        replaced(
            start.clone(),
            "/result/advertisements/0/address",
            json!("not-a-mac"),
        ),
        replaced(
            start,
            "/result/advertisements/0/serviceUuids",
            json!(["unknown"]),
        ),
        replaced(notify.clone(), "/length", json!(2)),
        replaced(notify.clone(), "/data", json!("***")),
        replaced(notify.clone(), "/characteristic", json!(R1_MAIN_NOTIFY)),
        replaced(notify.clone(), "/characteristic", json!(G2_CONTROL_WRITE)),
        mismatched_lens,
        replaced(notify, "/seq", json!(-1)),
        replaced(
            ad_event,
            "/advertisement/emulator/executesFirmware",
            json!("no"),
        ),
        replaced(disconnected, "/reason", json!("vanished")),
        replaced(error, "/code", json!("NOT_A_CODE")),
        json!({"type":"error","requestId":"e","code":"INTERNAL_ERROR","message":""}),
    ];
    for message in rejected {
        assert!(!valid(&message), "{message}");
    }
}

#[test]
fn read_clock_ota_and_request_boundaries() {
    for raw in [
        "[",
        "",
        "0",
        "[]",
        "{}",
        "true",
        r#"{"type":"error","code":"INVALID_JSON","message":"bad json"}"#,
    ] {
        assert!(!is_valid_gatt_server_message(raw.into()), "{raw}");
    }
    let read = reply(
        "read",
        "read.1",
        json!({"connectionId":"conn-r1-1","characteristic":DEVICE_NAME,"data":"AQI="}),
    );
    assert!(valid(&read));
    assert!(!valid(&replaced(
        read.clone(),
        "/result/data",
        json!("AQJ=")
    )));
    assert!(!valid(&replaced(
        read,
        "/result/characteristic",
        json!(R1_MAIN_NOTIFY)
    )));
    let wait = reply("wait_clock", "r8", json!({"timeMs":9007199254740991_u64}));
    assert!(valid(&wait));
    for v in [
        json!(-1),
        json!(0.5),
        json!(9007199254740992_u64),
        json!(true),
    ] {
        assert!(!valid(&replaced(wait.clone(), "/result/timeMs", v.clone())));
        assert!(!valid(&replaced(wait.clone(), "/requestId", v)));
    }
    let block = reply(
        "write",
        "x",
        json!({"connectionId":"conn-g2_l-1","characteristic":G2_OTA_WRITE,
        "written":4253,"withResponse":false}),
    );
    assert!(valid(&block));
    assert!(!valid(&replaced(
        block.clone(),
        "/result/written",
        json!(4254)
    )));
    assert!(!valid(&replaced(
        block,
        "/result/withResponse",
        json!(true)
    )));
}
