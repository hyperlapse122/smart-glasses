mod g2_app_source_support;

use even_protocol::{g2::services as wire, proto::fields::Reader};
use g2_app_source_support::{Session, body};
use serde_json::json;

#[test]
fn early_update_cannot_confirm_after_fragments() {
    let session = Session::ready();
    session.send("upload-dashboard-ext-layout", json!({"sessionId":41}));
    let packets = session.writes(31);
    let magic = Reader::new(&packets[0]).int(2).unwrap();
    session.inbound(31, wire::dashboard_ext_response_upgrade(magic, 0), 10);
    session.inbound(31, wire::dashboard_ext_notify_update(magic, 0), 11);
    session.inbound(31, wire::dashboard_ext_transmit_start(magic, 0), 12);
    let packets = session.writes(31);
    let magic = Reader::new(&packets[0]).int(2).unwrap();
    let fragment = body(&packets[0], 8);
    session.inbound(
        31,
        wire::dashboard_ext_file_response(
            magic,
            41,
            fragment.int(2).unwrap(),
            0,
            fragment.bytes(6).unwrap().len() as i64,
            0,
            0,
        ),
        13,
    );
    assert_eq!(session.app.snapshot().dashboard.phase, "waitingForUpdate");
    session.app.tick(10014).unwrap();
    let final_state = session.app.snapshot().dashboard;
    assert_eq!(final_state.phase, "failed");
    assert!(final_state.error.unwrap().contains("Timed out"));
    assert_ne!(final_state.file_exists, Some(true));
}
