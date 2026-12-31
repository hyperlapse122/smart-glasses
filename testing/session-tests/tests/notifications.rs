use even_protocol::{
    crc::crc32c_default,
    g2::{frame, services as wire},
    proto::fields::{Reader, Scalar, Writer},
};
use even_sdk::{CompanionSession, DeviceRole, EffectKind, LinkPhase, TransportEffect};
use serde_json::{Value, json};

const RIGHT: DeviceRole = DeviceRole::G2Right;
const NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";
const PATH: &str = "user/notify_whitelist.json";
const TIME: i64 = 1_765_000_123_000;
const PUSH: &str = "action.glassapps.g2-push-notification-settings";
const DISABLE: &str = "action.glassapps.g2-set-whitelist-disabled";
const PREFS: &str = "action.tools.update-notification-prefs";
const SAMPLE: &str = "action.tools.send-sample-notification";

fn packet(cmd: i64, magic: i64, field: u32, body: &[u8]) -> Vec<u8> {
    let mut writer = Writer::default();
    writer
        .put(1, Scalar::Int(cmd), true)
        .unwrap()
        .put(2, Scalar::Int(magic), true)
        .unwrap()
        .put(field, Scalar::Bytes(body), true)
        .unwrap();
    writer.finish()
}

fn message(effects: &[TransportEffect], sid: u8) -> Vec<Vec<u8>> {
    let mut decoder = frame::G2Reassembler::default();
    effects
        .iter()
        .filter(|effect| effect.kind == EffectKind::Write)
        .filter_map(|effect| decoder.feed(&effect.data, None))
        .filter(|packet| packet.sid == sid)
        .map(|packet| {
            assert!(packet.crc_ok);
            packet.payload
        })
        .collect()
}

struct Lens {
    app: CompanionSession,
    generation: u64,
    now: i64,
}

impl Lens {
    fn ready() -> Self {
        let app = CompanionSession::new();
        app.set_clock(1_765_000_123, 0).unwrap();
        app.connect(RIGHT, "test-g2".into()).unwrap();
        let generation = app.drain_effects()[0].generation;
        app.report_connected(RIGHT, generation, 247).unwrap();
        app.report_subscribed(RIGHT, generation, None).unwrap();
        app.report_subscribed(RIGHT, generation, None).unwrap();
        let mut lens = Self {
            app,
            generation,
            now: 0,
        };
        for (sid, cmd, field, body) in [
            (0x80, 4, 3, &[][..]),
            (0x80, 5, 4, &[][..]),
            (0x80, 128, 128, &[][..]),
            (9, 2, 4, &[8, 1][..]),
        ] {
            let request = lens.written(sid);
            assert_eq!(Reader::new(&request).int(1), Some(cmd));
            lens.receive(sid, &packet(cmd, magic(&request), field, body));
        }
        assert_eq!(lens.app.snapshot().links[0].phase, LinkPhase::Ready);
        lens.app.drain_effects();
        lens
    }

    fn receive(&mut self, sid: u8, payload: &[u8]) {
        self.receive_result(sid, payload, 0);
    }

    fn receive_result(&mut self, sid: u8, payload: &[u8], code: u8) {
        self.now += 1;
        let flags = frame::encode_flags(true, code, false, 0);
        for bytes in frame::encode_frame(payload, sid, flags, 247, self.now as u8, 2, 1) {
            self.app
                .receive_notification(RIGHT, self.generation, NOTIFY.into(), bytes, self.now)
                .unwrap();
        }
    }

    fn tick(&mut self, delta: i64) {
        self.now += delta;
        self.app.tick(self.now).unwrap();
    }

    fn report(&self, effects: Vec<TransportEffect>) {
        for effect in effects {
            self.app
                .report_effect_result(effect.effect_id, self.generation, None)
                .unwrap();
        }
    }

    fn written(&self, sid: u8) -> Vec<u8> {
        let effects = self.app.drain_effects();
        let packets = message(&effects, sid);
        assert_eq!(
            packets.len(),
            1,
            "expected a packet for SID {sid:#x}, got {packets:?}"
        );
        self.report(effects);
        packets.into_iter().next().unwrap()
    }

    fn upload_to_check(&mut self, kind: u8, path: &str, chunks: usize) -> (Vec<u8>, Vec<u8>) {
        let start = self.written(0xc4);
        assert_eq!(&start[..5], &[0, kind, 0, 0, 0]);
        assert_eq!(&start[13..13 + path.len()], path.as_bytes());
        self.receive(0xc4, &[0, 0]);
        assert_eq!(self.written(0xc4), [1]);
        let mut data = Vec::new();
        for _ in 0..chunks {
            data.extend(self.written(0xc5));
            self.receive(0xc5, &[1, 0]);
            self.tick(10);
        }
        assert_eq!(start.len(), 93);
        assert_eq!(&start[5..9], &(data.len() as u32).to_le_bytes());
        assert_eq!(&start[9..13], &crc32c_default(&data).to_le_bytes());
        assert!(start[13 + path.len()..].iter().all(|&n| n == 0));
        (start, data)
    }

    fn upload(&mut self, kind: u8, path: &str, chunks: usize) -> Vec<u8> {
        let (_, data) = self.upload_to_check(kind, path, chunks);
        assert_eq!(self.written(0xc4), [2]);
        self.receive(0xc4, &[2, 0]);
        data
    }

    fn whitelist_commands(&mut self, input: Value) {
        action(&self.app, PUSH, input);
        let control = self.written(4);
        assert_eq!(
            control,
            packet(1, magic(&control), 3, &[8, 1, 16, 1, 24, 8, 40, 0])
        );
        self.receive(4, &wire::notification_comm_response(magic(&control), 1, 0));
        let disable = self.written(4);
        assert_eq!(disable, packet(3, magic(&disable), 6, &[8, 0]));
        self.receive(4, &wire::notification_comm_response(magic(&disable), 3, 0));
    }
}

fn magic(request: &[u8]) -> i64 {
    Reader::new(request).int(2).unwrap()
}

fn action(app: &CompanionSession, id: &str, data: Value) {
    app.perform_action(id.into(), data.to_string()).unwrap();
}

fn snapshot(app: &CompanionSession) -> Value {
    serde_json::from_str(&app.notification_snapshot_json()).unwrap()
}

fn host(app: &CompanionSession, operation: &str, input: Value) -> Value {
    serde_json::from_str(
        &app.notification_host_event(operation.into(), input.to_string())
            .unwrap(),
    )
    .unwrap()
}

fn capture(sequence: u64, key: &str, message: &str) -> Value {
    json!({"type":"posted","sequence":sequence,"key":key,"packageName":"com.kakao.talk",
        "appName":"KakaoTalk","title":"Alex","message":message,"timeMs":TIME})
}

fn sample() -> Value {
    json!({"id":2,"appName":"Test App","title":"Hello","subtitle":"Subtitle",
        "message":"Line one\nLine two","timeMs":TIME})
}

#[test]
fn settings_send_control_whitelist_and_crc_then_resend_only_on_mismatch() {
    for status in [1, 2, 3] {
        let mut lens = Lens::ready();
        lens.whitelist_commands(json!({"apps":[{"id":"com.example.chat","name":"Chat"}]}));
        let data = lens.upload(0, PATH, 1);
        let expected = br#"{"calendar_enable":true,"call_enable":true,"msg_enable":true,"ios_mail_enable":true,"app":{"enable":true,"list":[{"id":"com.example.chat","name":"Chat"}]}}"#;
        assert_eq!(data, expected);
        let crc = i64::from(crc32c_default(expected));
        let check = lens.written(4);
        let mut check_body = Writer::default();
        check_body
            .put(1, Scalar::Int(i64::from(crc as i32)), true)
            .unwrap();
        assert_eq!(check, packet(4, magic(&check), 7, &check_body.finish()));
        lens.receive(
            4,
            &wire::notification_whitelist_check(magic(&check), crc, Some(status), 0),
        );
        if status != 2 {
            assert_eq!(lens.upload(0, PATH, 1), data);
        }
        assert!(lens.app.drain_effects().is_empty());
        let state = snapshot(&lens.app);
        assert_eq!(state["whitelistCrc"], crc);
        assert_eq!(state["whitelistStatus"], status);
        assert_eq!(state["feedback"], "Notification settings sent");
        assert_eq!(state["fileService"]["lastFileName"], PATH);
        assert_eq!(state["fileService"]["lastFileType"], 0);
        assert_eq!(state["fileService"]["lastSize"], expected.len());
        assert_eq!(state["fileService"]["lastRsp"], 0);
        assert_eq!(state["fileService"]["uploadProgress"], 100);
        assert!(state["fileService"]["lastError"].is_null());
    }
}

#[test]
fn replies_correlate_kind_and_magic_and_reject_outer_or_inner_errors() {
    let mut lens = Lens::ready();
    action(&lens.app, DISABLE, json!({"disabled":true}));
    let control = lens.written(4);
    let id = magic(&control);
    assert_eq!(control, packet(3, id, 6, &[8, 1]));
    for (operation, parameters) in [
        (DISABLE, json!({"disabled":false})),
        (
            "action.file.upload",
            json!({"fileType":170,"path":"custom/path.bin","data":[1,2]}),
        ),
    ] {
        assert!(
            lens.app
                .perform_action(operation.into(), parameters.to_string())
                .is_err()
        );
        assert!(lens.app.drain_effects().is_empty());
    }
    lens.receive(4, &wire::notification_whitelist_check(id, 42, Some(2), 0));
    lens.receive(4, &wire::notification_comm_response(id + 1, 3, 0));
    lens.receive(4, &wire::notification_comm_response(id, 1, 0));
    lens.receive_result(4, &wire::notification_comm_response(id + 1, 3, 0), 5);
    assert_eq!(lens.app.snapshot().links[0].phase, LinkPhase::Ready);
    assert_eq!(lens.app.snapshot().pending_app_service, Some(4));
    lens.tick(1_795);
    assert_eq!(lens.app.snapshot().pending_app_service, Some(4));
    lens.tick(1);
    assert!(
        snapshot(&lens.app)["settingsError"]
            .as_str()
            .unwrap()
            .contains("timeout")
    );
    assert_eq!(lens.app.snapshot().links[0].phase, LinkPhase::Ready);

    for outer in [0, 5] {
        action(&lens.app, DISABLE, json!({"disabled":true}));
        let control = lens.written(4);
        lens.receive_result(
            4,
            &wire::notification_comm_response(magic(&control), 3, 5),
            outer,
        );
        let error = snapshot(&lens.app)["settingsError"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(error.contains(if outer == 0 {
            "g2_notification_rejected"
        } else {
            "g2_result_code"
        }));
        assert_eq!(lens.app.snapshot().pending_app_service, None);
        assert_eq!(lens.app.snapshot().links[0].phase, LinkPhase::Ready);
    }

    action(&lens.app, DISABLE, json!({"disabled":false}));
    let effects = lens.app.drain_effects();
    let request = message(&effects, 4).pop().unwrap();
    lens.receive(4, &wire::notification_comm_response(magic(&request), 3, 0));
    assert_eq!(lens.app.snapshot().pending_app_service, Some(4));
    lens.report(effects);
    assert_eq!(lens.app.snapshot().pending_app_service, None);
    assert_eq!(snapshot(&lens.app)["whitelistDisabled"], false);
}

#[test]
fn sample_file_keeps_local_text_and_auto_adds_unknown_apps() {
    let mut lens = Lens::ready();
    action(&lens.app, SAMPLE, sample());
    let json = lens.upload(1, PATH, 1);
    assert_eq!(
        wire::parse_notification_json(json).unwrap(),
        json!({
            "msg_id":2,"action":0,"app_identifier":"dev.h82.evenrealities.example",
            "title":"Hello","subtitle":"Subtitle","message":"Line one|Line two",
            "time_s":TIME / 1000,"date":"20251206T054843","display_name":"Test App"
        })
    );
    assert_eq!(
        snapshot(&lens.app)["recentNotifications"][0]["message"],
        "Line one\nLine two"
    );
    assert_eq!(lens.app.snapshot().notification_status, "sent");
    assert_eq!(snapshot(&lens.app)["feedback"], "Notification sent");

    let mut input = sample();
    input["id"] = json!(3);
    input["appId"] = json!("com.example.new");
    action(&lens.app, SAMPLE, input.clone());
    let apps = wire::parse_whitelist_json(lens.upload(0, PATH, 1)).unwrap();
    assert_eq!(
        apps["app"]["list"][6],
        json!({"id":"com.example.new","name":"Test App"})
    );
    assert_eq!(
        wire::parse_notification_json(lens.upload(1, PATH, 1)).unwrap()["app_identifier"],
        "com.example.new"
    );
    assert_eq!(
        snapshot(&lens.app)["whitelistApps"][6]["id"],
        "com.example.new"
    );

    action(&lens.app, SAMPLE, input);
    lens.upload(1, PATH, 1);
}

#[test]
fn invalid_sample_and_dnd_leave_no_history_or_wire_writes() {
    let app = CompanionSession::new();
    let mut empty = sample();
    empty["title"] = json!("  ");
    empty["message"] = json!("  ");
    let mut invalid_clock = sample();
    invalid_clock["timeMs"] = json!(i64::MAX);
    for input in [empty, invalid_clock] {
        assert!(
            app.perform_action(SAMPLE.into(), input.to_string())
                .is_err()
        );
    }
    assert_eq!(snapshot(&app)["recentNotifications"], json!([]));
    let owner = host(&app, "begin", json!({}))["owner"].clone();
    action(&app, PREFS, json!({"avoidDisturb":true}));
    for filter in [2, 3, 4] {
        host(
            &app,
            "access",
            json!({"owner":owner,"status":{},"dndFilter":filter}),
        );
        action(&app, SAMPLE, sample());
        let state = snapshot(&app);
        assert_eq!(state["recentNotifications"], json!([]));
        assert_eq!(
            state["feedback"],
            "Do not disturb blocked this notification"
        );
    }
    for (id, filter, avoid) in [(3, None, true), (4, Some(2), false)] {
        host(
            &app,
            "access",
            json!({"owner":owner,"status":{},"dndFilter":filter}),
        );
        let mut input = sample();
        input["id"] = json!(id);
        input["avoidDisturb"] = json!(avoid);
        action(&app, SAMPLE, input);
    }
    host(
        &app,
        "access",
        json!({"owner":owner,"status":{},"dndFilter":1}),
    );
    action(&app, SAMPLE, sample());
    assert_eq!(snapshot(&app)["recentNotifications"][0]["title"], "Hello");
    assert_eq!(snapshot(&app)["feedback"], "Saved locally. G2 is not ready");
    assert!(app.drain_effects().is_empty());
}

#[test]
fn native_access_errors_preferences_and_capture_ownership_are_explicit() {
    let app = CompanionSession::new();
    let state = host(&app, "begin", json!({}));
    let owner = &state["owner"];
    assert_eq!(state["notificationAccess"]["reason"], "module_unavailable");
    assert_eq!(state["listenerEnabled"], false);
    let state = host(&app, "settings", json!({"owner":owner}));
    assert!(
        state["feedback"]
            .as_str()
            .unwrap()
            .contains("module_unavailable")
    );
    let state = host(&app, "permission", json!({"owner":owner}));
    assert_eq!(state["notificationAccess"]["permissionGranted"], false);

    let state = host(
        &app,
        "access",
        json!({"owner":owner,"dndFilter":1,"status":{
            "supported":true,"available":true,"accessGranted":true,"permissionGranted":true
        }}),
    );
    assert_eq!(state["listenerEnabled"], true);
    assert_eq!(state["dndFilter"], 1);
    let state = host(
        &app,
        "settings",
        json!({"owner":owner,"ok":false,"reason":"launch_failed"}),
    );
    assert!(
        state["feedback"]
            .as_str()
            .unwrap()
            .contains("launch_failed")
    );
    let state = host(&app, "settings", json!({"owner":owner,"ok":true}));
    assert_eq!(state["feedback"], "Opened notification access settings");
    let state = host(
        &app,
        "permission",
        json!({"owner":owner,"status":{
            "supported":true,"available":true,"accessGranted":false,"permissionGranted":false
        }}),
    );
    assert_eq!(state["notificationAccess"]["permissionGranted"], false);
    let state = host(&app, "access", json!({"owner":owner,"nativeError":true}));
    assert_eq!(state["notificationAccess"]["reason"], "native_error");
    assert!(state["dndFilter"].is_null());

    for (input, seconds, capture_enabled) in [
        (json!({"forwardIncoming":true,"durationSec":1}), 3, true),
        (json!({"durationSec":999}), 30, true),
        (
            json!({"durationSec":null,"forwardIncoming":false}),
            8,
            false,
        ),
        (json!({"enabled":false,"forwardIncoming":true}), 8, false),
        (json!({"enabled":true}), 8, true),
    ] {
        action(&app, PREFS, input);
        let state = snapshot(&app);
        assert_eq!(state["notificationPrefs"]["durationSec"], seconds);
        assert_eq!(state["captureEnabled"], capture_enabled);
        assert_eq!(state["feedback"], "Notification settings saved");
    }
    host(&app, "dispose", json!({"owner":owner}));
    let state = host(
        &app,
        "drained",
        json!({"owner":owner,"events":[capture(1,"late","Late")]}),
    );
    app.tick(10).unwrap();
    assert_eq!(state["captureEnabled"], false);
    assert_eq!(snapshot(&app)["recentNotifications"], json!([]));
    app.shutdown();
    assert_eq!(host(&app, "begin", json!({}))["captureEnabled"], false);
}

#[test]
fn drained_and_live_capture_merge_before_advancing_the_native_cursor() {
    let app = CompanionSession::new();
    let owner = host(&app, "begin", json!({"ownPackageId":"com.self"}))["owner"].clone();
    action(
        &app,
        PREFS,
        json!({"forwardIncoming":true,"autoDisplay":false}),
    );
    let state = host(
        &app,
        "live",
        json!({"owner":owner,"events":[capture(3,"edit","edited")]}),
    );
    assert_eq!(state["captureCursor"], 0);
    app.tick(1).unwrap();
    assert_eq!(snapshot(&app)["notificationQueue"]["processed"], 0);
    let state = host(
        &app,
        "drained",
        json!({"owner":owner,"events":[capture(2,"edit","original"),capture(1,"old","queued one")]}),
    );
    assert_eq!(state["captureCursor"], 3);
    app.tick(2).unwrap();
    let state = snapshot(&app);
    assert_eq!(state["notificationQueue"]["processed"], 3);
    assert_eq!(state["recentNotifications"].as_array().unwrap().len(), 2);
    assert_eq!(state["recentNotifications"][0]["message"], "edited");
    assert_eq!(state["recentNotifications"][1]["message"], "queued one");
    let mut ignored = capture(6, "ignored", "Ignore");
    ignored["packageName"] = json!("android");
    let mut myself = capture(7, "self", "Self");
    myself["packageName"] = json!("com.self");
    let mut blank = capture(8, "blank", "  ");
    blank["title"] = json!("   ");
    host(
        &app,
        "live",
        json!({"owner":owner,"events":[
            capture(3,"edit","edited"),capture(4,"edit","edited"),capture(5,"new","New"),
            ignored,myself,blank,{"type":"removed","sequence":9,"key":"edit"}
        ]}),
    );
    app.tick(3).unwrap();
    let state = snapshot(&app);
    assert_eq!(state["notificationQueue"]["processed"], 9);
    assert_eq!(state["recentNotifications"].as_array().unwrap().len(), 2);
    assert_eq!(state["recentNotifications"][0]["message"], "New");

    let second = CompanionSession::new();
    let owner = host(
        &second,
        "begin",
        json!({"acknowledgedSequence":state["captureCursor"]}),
    )["owner"]
        .clone();
    action(
        &second,
        PREFS,
        json!({"forwardIncoming":true,"autoDisplay":false}),
    );
    host(
        &second,
        "drained",
        json!({"owner":owner,"events":[capture(5,"new","New")]}),
    );
    host(
        &second,
        "live",
        json!({"owner":owner,"events":[capture(10,"new","Next")]}),
    );
    second.tick(3).unwrap();
    let state = snapshot(&second);
    assert_eq!(state["notificationQueue"]["processed"], 1);
    assert_eq!(state["recentNotifications"][0]["message"], "Next");
}

#[test]
fn capture_compares_the_original_title_and_message_as_separate_fields() {
    let app = CompanionSession::new();
    let owner = host(&app, "begin", json!({}))["owner"].clone();
    action(
        &app,
        PREFS,
        json!({"forwardIncoming":true,"autoDisplay":false}),
    );
    let post = |sequence, title: &str, message| {
        let mut event = capture(sequence, "same-key", message);
        event["title"] = json!(title);
        let operation = if sequence == 1 { "drained" } else { "live" };
        host(&app, operation, json!({"owner":owner,"events":[event]}));
        app.tick(sequence as i64).unwrap();
        let state = snapshot(&app);
        assert_eq!(state["recentNotifications"].as_array().unwrap().len(), 1);
        state["recentNotifications"][0].clone()
    };
    let first = post(1, "A|B", "C");
    let edit = post(2, "A", "B|C");
    assert_eq!(edit["title"], "A");
    assert_eq!(edit["message"], "B|C");
    assert_ne!(first["id"], edit["id"]);
    assert_eq!(post(3, "A", "B|C"), edit);

    let long = "a".repeat(100);
    let first = post(4, &format!("{long}1"), "Body");
    let edit = post(5, &format!("{long}2"), "Body");
    assert_eq!(first["title"], edit["title"]);
    assert_ne!(first["id"], edit["id"]);
    assert_eq!(post(6, &format!("{long}2"), "Body"), edit);
}

#[test]
fn capture_burst_bounds_pending_and_retains_latest_twelve_records() {
    let app = CompanionSession::new();
    let owner = host(&app, "begin", json!({}))["owner"].clone();
    action(
        &app,
        PREFS,
        json!({"forwardIncoming":true,"autoDisplay":false}),
    );
    let events: Vec<_> = (0..66)
        .map(|i| capture(i + 1, &format!("key{i}"), &format!("M{i}")))
        .collect();
    host(&app, "drained", json!({"owner":owner,"events":events}));
    let pending = snapshot(&app);
    assert_eq!(
        pending["notificationQueue"],
        json!({"pending":64,"processed":0,"dropped":1})
    );
    app.tick(1).unwrap();
    let state = snapshot(&app);
    assert_eq!(
        state["notificationQueue"],
        json!({"pending":0,"processed":65,"dropped":1})
    );
    assert_eq!(state["recentNotifications"].as_array().unwrap().len(), 12);
    assert_eq!(state["recentNotifications"][0]["message"], "M65");
    assert_eq!(state["recentNotifications"][11]["message"], "M54");
}

#[test]
fn whitelist_mutations_deduplicate_enforce_limit_and_restore_defaults() {
    let app = CompanionSession::new();
    let add = "action.tools.g2-add-whitelist-app";
    let remove = "action.tools.g2-remove-whitelist-app";
    let reset = "action.tools.g2-reset-whitelist-apps";
    let defaults = snapshot(&app)["whitelistApps"].clone();
    assert_eq!(defaults.as_array().unwrap().len(), 6);
    assert!(
        app.perform_action(add.into(), json!({"appId":"  "}).to_string())
            .is_err()
    );
    action(
        &app,
        add,
        json!({"appId":" com.example.new ","appName":"Example"}),
    );
    action(
        &app,
        add,
        json!({"appId":"com.example.new","appName":"Duplicate"}),
    );
    assert_eq!(
        snapshot(&app)["whitelistApps"][6],
        json!({"id":"com.example.new","name":"Example"})
    );
    assert_eq!(snapshot(&app)["whitelistApps"].as_array().unwrap().len(), 7);
    action(&app, remove, json!({"appId":"com.example.new"}));
    assert_eq!(snapshot(&app)["whitelistApps"], defaults);
    for i in 0..54 {
        action(&app, add, json!({"appId":format!("com.custom.{i}")}));
    }
    assert!(
        app.perform_action(add.into(), json!({"appId":"com.overflow"}).to_string())
            .unwrap_err()
            .to_string()
            .contains("60")
    );
    assert_eq!(
        snapshot(&app)["whitelistApps"].as_array().unwrap().len(),
        60
    );
    action(&app, reset, json!({}));
    assert_eq!(snapshot(&app)["whitelistApps"], defaults);
}

fn show_emulator_overlay(lens: &mut Lens, input: Value) {
    action(&lens.app, SAMPLE, input);
    let create = lens.written(0xe0);
    assert_eq!(Reader::new(&create).int(1).unwrap_or(0), 0);
    lens.receive(
        0xe0,
        &wire::evenhub_ack(1, magic(&create), 4, 0, None).unwrap(),
    );
}

fn expect_text(lens: &Lens, id: i64, name: &str, text: &str) {
    let update = lens.written(0xe0);
    let fields = Reader::new(&update);
    assert_eq!(fields.int(1), Some(5));
    let body = fields.message(9).unwrap();
    assert_eq!(body.int(1), Some(id));
    assert_eq!(body.text(2).as_deref(), Some(name));
    assert_eq!(body.text(5).as_deref(), Some(text));
}

fn ack_close(lens: &mut Lens) {
    let close = lens.written(0xe0);
    assert_eq!(Reader::new(&close).int(1), Some(9));
    lens.receive(
        0xe0,
        &wire::evenhub_ack(10, magic(&close), 12, 10, None).unwrap(),
    );
    assert!(!lens.app.snapshot().hub_page_open);
    // The page leaves the glasses after they accept the request.
    lens.receive(0xe0, &[8, 2, 0x6a, 7, 0x1a, 5, 8, 7, 0x28, 0x90, 0x4e]);
}

#[test]
fn overlays_refresh_both_containers_and_stop_when_the_link_dies() {
    let mut lens = Lens::ready();
    let mut input = sample();
    input["emulator"] = json!(true);
    show_emulator_overlay(&mut lens, input.clone());
    expect_text(&lens, 1, "nav", "Notifications · Test App");
    expect_text(&lens, 2, "body", "Hello\nLine one\nLine two");
    assert_eq!(lens.app.snapshot().notification_status, "overlay");
    for (id, name) in [(3, "Calendar"), (4, "Sample 테스트")] {
        input["id"] = json!(id);
        input["appName"] = json!(name);
        input["title"] = json!(name);
        input["message"] = json!("테스트");
        action(&lens.app, SAMPLE, input.clone());
        expect_text(&lens, 1, "nav", &format!("Notifications · {name}"));
        expect_text(&lens, 2, "body", &format!("{name}\n테스트"));
        assert_eq!(snapshot(&lens.app)["feedback"], "Notification sent");
        assert!(snapshot(&lens.app)["fileService"].is_null());
    }
    lens.app.disconnect(RIGHT).unwrap();
    assert!(!lens.app.snapshot().hub_page_open);
    lens.app.drain_effects();
    lens.tick(30_000);
    assert!(lens.app.drain_effects().is_empty());
}

#[test]
fn losing_first_or_replacement_text_write_closes_the_page_and_allows_retry() {
    let mut lens = Lens::ready();
    let mut input = sample();
    input["emulator"] = json!(true);
    show_emulator_overlay(&mut lens, input.clone());
    let refresh = lens.app.drain_effects();
    assert_eq!(Reader::new(&message(&refresh, 0xe0)[0]).int(1), Some(5));
    lens.app
        .report_effect_result(
            refresh[0].effect_id,
            lens.generation,
            Some("write failed".into()),
        )
        .unwrap();
    ack_close(&mut lens);
    assert_eq!(lens.app.snapshot().notification_status, "failed");
    assert_eq!(lens.app.snapshot().links[0].phase, LinkPhase::Ready);

    show_emulator_overlay(&mut lens, input);
    expect_text(&lens, 1, "nav", "Notifications · Test App");
    expect_text(&lens, 2, "body", "Hello\nLine one\nLine two");
    action(
        &lens.app,
        PREFS,
        json!({"forwardIncoming":true,"emulator":true}),
    );
    lens.tick(1);
    let control = lens.written(4);
    lens.receive(4, &wire::notification_comm_response(magic(&control), 1, 0));
    let whitelist_control = lens.written(4);
    lens.receive(
        4,
        &wire::notification_comm_response(magic(&whitelist_control), 3, 0),
    );
    let data = lens.upload(0, PATH, 1);
    let check = lens.written(4);
    lens.receive(
        4,
        &wire::notification_whitelist_check(
            magic(&check),
            crc32c_default(&data).into(),
            Some(2),
            0,
        ),
    );
    let owner = host(&lens.app, "begin", json!({}))["owner"].clone();
    host(
        &lens.app,
        "drained",
        json!({"owner":owner,"events":[capture(1,"key","Retry me")]}),
    );
    lens.tick(1);
    let refresh = lens.app.drain_effects();
    assert_eq!(Reader::new(&message(&refresh, 0xe0)[0]).int(1), Some(5));
    lens.app
        .report_effect_result(
            refresh[0].effect_id,
            lens.generation,
            Some("replacement failed".into()),
        )
        .unwrap();
    ack_close(&mut lens);
    assert_eq!(lens.app.snapshot().notification_status, "failed");

    host(
        &lens.app,
        "live",
        json!({"owner":owner,"events":[capture(2,"key","Retry me")]}),
    );
    lens.tick(1);
    let create = lens.written(0xe0);
    lens.receive(
        0xe0,
        &wire::evenhub_ack(1, magic(&create), 4, 0, None).unwrap(),
    );
    expect_text(&lens, 1, "nav", "Notifications · KakaoTalk");
    expect_text(&lens, 2, "body", "Alex\nRetry me");
    assert_eq!(lens.app.snapshot().notification_status, "overlay");
}

#[test]
fn full_whitelist_falls_back_and_dismiss_during_create_closes_only_that_overlay() {
    let mut lens = Lens::ready();
    let mut input = sample();
    input["appId"] = json!("com.overflow");
    input["apps"] = json!(
        (0..60)
            .map(|i| json!({"id":format!("com.full.{i}")}))
            .collect::<Vec<_>>()
    );
    action(&lens.app, SAMPLE, input);
    action(
        &lens.app,
        "action.tools.dismiss-notification",
        json!({"id":99}),
    );
    assert_eq!(lens.app.snapshot().notification_status, "overlayPending");
    action(
        &lens.app,
        "action.tools.dismiss-notification",
        json!({"id":2}),
    );
    assert_eq!(lens.app.snapshot().notification_status, "overlayPending");
    let effects = lens.app.drain_effects();
    assert!(message(&effects, 0xc4).is_empty());
    let create = message(&effects, 0xe0).pop().unwrap();
    lens.receive(
        0xe0,
        &wire::evenhub_ack(1, magic(&create), 4, 0, None).unwrap(),
    );
    lens.report(effects);
    ack_close(&mut lens);
    assert_eq!(lens.app.snapshot().notification_status, "dismissed");
    assert_eq!(snapshot(&lens.app)["recentNotifications"], json!([]));
}

fn start_file(lens: &Lens, blob: &[u8]) {
    action(
        &lens.app,
        "action.file.upload",
        json!({"fileType":170,"path":"custom/path.bin","data":blob}),
    );
}

#[test]
fn efs_explicit_chunk_upload_retries_each_command_and_ignores_post_completion_c5() {
    let mut lens = Lens::ready();
    let data: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
    start_file(&lens, &data);
    let initial = lens.written(0xc4);
    lens.receive(0xc4, &[0, 1]);
    lens.tick(59);
    assert!(message(&lens.app.drain_effects(), 0xc4).is_empty());
    lens.tick(1);
    let (retry, bytes) = lens.upload_to_check(170, "custom/path.bin", 2);
    assert_eq!(initial, retry);
    assert_eq!(data, bytes);
    assert_eq!(lens.written(0xc4), [2]);
    lens.receive(0xc4, &[2, 6]);
    lens.tick(60);
    assert_eq!(lens.written(0xc4), [2]);
    lens.receive(0xc4, &[2, 0]);
    let state = snapshot(&lens.app)["fileService"].clone();
    assert_eq!(
        state,
        json!({"status":"Transfer complete (custom/path.bin)","lastFileType":170,
        "lastFileName":"custom/path.bin","lastSize":5000,"lastRsp":0,"uploadProgress":100,"lastError":null})
    );
    lens.receive(0xc5, &[1, 2]);
    assert_eq!(snapshot(&lens.app)["fileService"], state);
}

#[test]
fn efs_reports_exhaustion_silence_crc_and_disconnect_without_late_completion() {
    for (command, status, error) in [
        (0, "START failed", "File START failed"),
        (2, "RESULT_CHECK failed", "File result check failed"),
    ] {
        let mut lens = Lens::ready();
        start_file(&lens, b"failed");
        if command == 2 {
            lens.upload_to_check(170, "custom/path.bin", 1);
        }
        for attempt in 0..3 {
            if attempt != 0 {
                lens.tick(60);
            }
            assert_eq!(lens.written(0xc4)[0], command);
            lens.receive(0xc4, &[command, 7]);
        }
        assert_eq!(snapshot(&lens.app)["fileService"]["status"], status);
        assert_eq!(snapshot(&lens.app)["fileService"]["lastError"], error);
        assert!(message(&lens.app.drain_effects(), 0xc4).is_empty());
    }

    for failure in ["silence", "chunk", "late"] {
        let mut lens = Lens::ready();
        if failure == "late" {
            start_file(&lens, b"late");
            lens.upload_to_check(170, "custom/path.bin", 1);
            let effects = lens.app.drain_effects();
            assert_eq!(message(&effects, 0xc4), [vec![2]]);
            lens.receive(0xc4, &[2, 0]);
            lens.receive(0xc5, &[1, 2]);
            lens.report(effects);
        } else {
            start_file(&lens, &vec![41; 4100]);
            lens.written(0xc4);
            lens.receive(0xc4, &[0, 0]);
            assert_eq!(lens.written(0xc4), [1]);
            assert_eq!(lens.written(0xc5).len(), 4096);
            if failure == "chunk" {
                lens.receive(0xc5, &[1, 2]);
            } else {
                lens.tick(1);
                lens.tick(8_000);
            }
        }
        let state = snapshot(&lens.app);
        assert_eq!(state["fileService"]["status"], "Data transfer failed");
        assert_eq!(
            state["fileService"]["lastError"],
            if failure == "silence" {
                "C5 data transfer failed"
            } else {
                "File data response DATA_CRC_ERR"
            }
        );
        let effects = lens.app.drain_effects();
        assert!(message(&effects, 0xc4).is_empty());
        assert!(message(&effects, 0xc5).is_empty());
    }

    let mut lens = Lens::ready();
    start_file(&lens, b"cancel");
    let writes = lens.app.drain_effects();
    assert_eq!(message(&writes, 0xc4).len(), 1);
    lens.app.disconnect(RIGHT).unwrap();
    lens.report(writes);
    lens.receive(0xc4, &[0, 0]);
    lens.tick(10_000);
    assert!(message(&lens.app.drain_effects(), 0xc4).is_empty());
    assert_eq!(snapshot(&lens.app)["fileService"]["status"], "Cancelled");
}

#[test]
fn restored_history_reserves_saved_ids_across_capture_owner_recreation() {
    let app = CompanionSession::new();
    let state = host(
        &app,
        "begin",
        json!({
            "recentNotifications":[{"id":8,"timeMs":TIME,"title":"Saved","message":"Older","appName":"Chat"}],
            "lastNotificationId":42,"acknowledgedSequence":90
        }),
    );
    let owner = state["owner"].clone();
    assert_eq!(state["recentNotifications"][0]["id"], 8);
    assert_eq!(state["lastNotificationId"], 42);
    assert_eq!(state["captureCursor"], 90);
    action(
        &app,
        PREFS,
        json!({"forwardIncoming":true,"autoDisplay":false}),
    );
    host(
        &app,
        "drained",
        json!({"owner":owner,"events":[capture(90,"old","No replay"),capture(91,"next","Next")]}),
    );
    app.tick(1).unwrap();
    let state = snapshot(&app);
    assert_eq!(state["recentNotifications"][0]["id"], 43);
    assert_eq!(state["recentNotifications"][1]["id"], 8);
    assert_eq!(state["captureCursor"], 91);
}

#[test]
fn even_ai_keeps_the_sample_local() {
    let lens = Lens::ready();
    action(
        &lens.app,
        "action.ai.g2-even-ai-simulate-hey-even",
        json!({}),
    );
    lens.app.drain_effects();
    action(&lens.app, SAMPLE, sample());
    assert_eq!(
        snapshot(&lens.app)["feedback"],
        "Saved locally. Even AI is active"
    );
    assert_eq!(lens.app.snapshot().notification_status, "saved");
    assert!(lens.app.drain_effects().is_empty());
}

#[test]
fn connected_whitelist_edits_upload_and_preference_changes_reuse_the_file() {
    let mut lens = Lens::ready();
    action(
        &lens.app,
        "action.tools.g2-add-whitelist-app",
        json!({"appId":"com.example.new","appName":"New"}),
    );
    lens.tick(1);
    let control = lens.written(4);
    lens.receive(4, &wire::notification_comm_response(magic(&control), 1, 0));
    let whitelist_control = lens.written(4);
    lens.receive(
        4,
        &wire::notification_comm_response(magic(&whitelist_control), 3, 0),
    );
    let data = lens.upload(0, PATH, 1);
    let list = wire::parse_whitelist_json(&data).unwrap();
    assert_eq!(
        list["app"]["list"][6],
        json!({"id":"com.example.new","name":"New"})
    );
    let check = lens.written(4);
    lens.receive(
        4,
        &wire::notification_whitelist_check(
            magic(&check),
            crc32c_default(&data).into(),
            Some(2),
            0,
        ),
    );

    action(
        &lens.app,
        PREFS,
        json!({"durationSec":5,"avoidDisturb":true}),
    );
    lens.tick(1);
    let control = lens.written(4);
    assert_eq!(
        control,
        packet(1, magic(&control), 3, &[8, 1, 16, 1, 24, 5, 40, 1])
    );
    lens.receive(4, &wire::notification_comm_response(magic(&control), 1, 0));
    let whitelist_control = lens.written(4);
    lens.receive(
        4,
        &wire::notification_comm_response(magic(&whitelist_control), 3, 0),
    );
    assert!(lens.app.drain_effects().is_empty());
    assert_eq!(snapshot(&lens.app)["whitelistStatus"], 2);
}

#[test]
fn restored_preferences_do_not_claim_the_g2_command_slot() {
    let mut lens = Lens::ready();
    let prefs =
        json!({"forwardIncoming": true, "avoidDisturb": true, "emulator": true, "durationSec": 7});
    let state = host(&lens.app, "begin", json!({"preferences":prefs}));
    assert_eq!(state["notificationPrefs"]["durationSec"], 7);
    assert_eq!(state["notificationPrefs"]["forwardIncoming"], true);
    host(
        &lens.app,
        "drained",
        json!({"owner":state["owner"],"events":[]}),
    );
    lens.tick(1);
    for effect in lens.app.drain_effects() {
        assert_ne!(effect.data.get(6), Some(&4));
    }
    assert!(
        lens.app
            .notification_host_event(
                "begin".into(),
                r#"{"preferences":{"enabled":"false"}}"#.into()
            )
            .is_err()
    );
    assert_eq!(snapshot(&lens.app)["owner"], state["owner"]);
    action(
        &lens.app,
        "action.tools.send-sample-notification",
        json!({"title":"Hello","message":"Ready","appName":"Notes","id":17,"timeMs":30}),
    );
    assert_eq!(
        snapshot(&lens.app)["recentNotifications"][0]["title"],
        "Hello"
    );
}

#[test]
fn restored_apps_and_the_disabled_switch_apply_without_a_write() {
    let mut lens = Lens::ready();
    let apps =
        json!([{"id":"com.kakao.talk","name":"KakaoTalk"},{"id":"dev.notes","name":"Notes"}]);
    let state = host(
        &lens.app,
        "begin",
        json!({"whitelistApps":apps,"whitelistDisabled":true}),
    );
    assert_eq!(state["whitelistApps"], apps);
    assert_eq!(state["whitelistDisabled"], true);
    host(
        &lens.app,
        "drained",
        json!({"owner":state["owner"],"events":[]}),
    );
    lens.tick(1);
    assert!(message(&lens.app.drain_effects(), 4).is_empty());

    for invalid in [
        json!({"whitelistApps":[{"id":"","name":"Empty"}]}),
        json!({"whitelistApps":"com.kakao.talk"}),
        json!({"whitelistDisabled":1}),
    ] {
        let refused = lens
            .app
            .notification_host_event("begin".into(), invalid.to_string());
        assert!(refused.is_err(), "{invalid}");
        let kept = snapshot(&lens.app);
        assert_eq!(kept["whitelistApps"], apps);
        assert_eq!(kept["whitelistDisabled"], true);
        assert_eq!(kept["owner"], state["owner"]);
    }

    // Another owner that restores nothing keeps what the session holds.
    let next = host(&lens.app, "begin", json!({}));
    assert_eq!(next["whitelistApps"], apps);
    assert_eq!(next["whitelistDisabled"], true);

    // The next settings push sends the restored switch to the glasses.
    action(&lens.app, PREFS, json!({"durationSec":5}));
    lens.tick(1);
    let control = lens.written(4);
    lens.receive(4, &wire::notification_comm_response(magic(&control), 1, 0));
    let switch = lens.written(4);
    assert_eq!(switch, packet(3, magic(&switch), 6, &[8, 1]));
}

fn start_unknown_app_upload(lens: &Lens) {
    let mut input = sample();
    input["appId"] = json!("com.example.auto");
    action(&lens.app, SAMPLE, input);
}

fn acknowledge_settings_controls(lens: &mut Lens) {
    lens.tick(1);
    for command in [1, 3] {
        let request = lens.written(4);
        assert_eq!(Reader::new(&request).int(1), Some(command));
        lens.receive(
            4,
            &wire::notification_comm_response(magic(&request), command, 0),
        );
    }
}

#[test]
fn manual_edits_survive_the_acknowledgement_of_an_older_app_list() {
    let mut lens = Lens::ready();
    let removed = snapshot(&lens.app)["whitelistApps"][0]["id"].clone();
    start_unknown_app_upload(&lens);
    action(
        &lens.app,
        "action.tools.g2-add-whitelist-app",
        json!({"appId":"com.example.new"}),
    );
    action(
        &lens.app,
        "action.tools.g2-remove-whitelist-app",
        json!({"appId":removed}),
    );
    let first = wire::parse_whitelist_json(lens.upload(0, PATH, 1)).unwrap();
    assert_eq!(first["app"]["list"][0]["id"], removed);
    assert_eq!(first["app"]["list"][6]["id"], "com.example.auto");
    lens.upload(1, PATH, 1);

    let current = snapshot(&lens.app)["whitelistApps"].clone();
    assert_eq!(current[5]["id"], "com.example.auto");
    assert_eq!(current[6]["id"], "com.example.new");
    assert!(
        current
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != removed)
    );
    acknowledge_settings_controls(&mut lens);
    let updated = wire::parse_whitelist_json(lens.upload(0, PATH, 1)).unwrap();
    assert_eq!(updated["app"]["list"], current);
}

#[test]
fn replacing_the_whole_app_list_supersedes_an_automatic_upload() {
    for restore in [false, true] {
        let mut lens = Lens::ready();
        let defaults = snapshot(&lens.app)["whitelistApps"].clone();
        start_unknown_app_upload(&lens);
        let expected = if restore {
            let restored = json!([{"id":"chat","name":"Chat"}]);
            host(&lens.app, "begin", json!({"whitelistApps":restored}));
            restored
        } else {
            action(&lens.app, "action.tools.g2-reset-whitelist-apps", json!({}));
            defaults
        };
        lens.upload(0, PATH, 1);
        lens.upload(1, PATH, 1);
        assert_eq!(snapshot(&lens.app)["whitelistApps"], expected);
    }
}

#[test]
fn a_failed_automatic_upload_keeps_the_manual_edit_only() {
    let mut lens = Lens::ready();
    start_unknown_app_upload(&lens);
    action(
        &lens.app,
        "action.tools.g2-add-whitelist-app",
        json!({"appId":"manual"}),
    );
    for attempt in 0..3 {
        if attempt > 0 {
            lens.tick(60);
        }
        assert_eq!(lens.written(0xc4)[0], 0);
        lens.receive(0xc4, &[0, 7]);
    }
    let state = snapshot(&lens.app);
    assert_eq!(state["fileService"]["lastError"], "File START failed");
    let apps = state["whitelistApps"].as_array().unwrap();
    assert_eq!(apps.len(), 7);
    assert_eq!(apps[6]["id"], "manual");
}

#[test]
fn an_edit_that_would_exceed_the_pending_limit_leaves_both_lists_intact() {
    let mut lens = Lens::ready();
    let before = snapshot(&lens.app)["whitelistApps"].clone();
    let mut input = sample();
    input["appId"] = json!("auto");
    input["apps"] = (0..59).map(|id| json!({"id":id.to_string()})).collect();
    action(&lens.app, SAMPLE, input);
    let error = lens
        .app
        .perform_action(
            "action.tools.g2-add-whitelist-app".into(),
            json!({"appId":"overflow"}).to_string(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("60"));
    assert_eq!(snapshot(&lens.app)["whitelistApps"], before);
    lens.upload(0, PATH, 1);
    let after = snapshot(&lens.app)["whitelistApps"].clone();
    assert_eq!(after.as_array().unwrap().len(), 60);
    assert_eq!(after[59]["id"], "auto");
}

fn push_default_list(lens: &mut Lens) -> Vec<u8> {
    lens.whitelist_commands(json!({}));
    let data = lens.upload(0, PATH, 1);
    let check = lens.written(4);
    lens.receive(
        4,
        &wire::notification_whitelist_check(
            magic(&check),
            crc32c_default(&data).into(),
            Some(2),
            0,
        ),
    );
    assert_eq!(snapshot(&lens.app)["whitelistStatus"], 2);
    data
}

#[test]
fn an_automatic_upload_invalidates_the_previous_settings_file() {
    let mut lens = Lens::ready();
    let original = push_default_list(&mut lens);
    let defaults = snapshot(&lens.app)["whitelistApps"].clone();
    let mut input = sample();
    input["appId"] = json!("com.example.auto");
    input["apps"] = json!([]);
    action(&lens.app, SAMPLE, input);
    assert_ne!(lens.upload(0, PATH, 1), original);
    lens.upload(1, PATH, 1);
    assert!(snapshot(&lens.app)["whitelistCrc"].is_null());
    assert!(snapshot(&lens.app)["whitelistStatus"].is_null());
    host(&lens.app, "begin", json!({"whitelistApps": defaults}));
    action(&lens.app, PREFS, json!({"durationSec":5}));
    acknowledge_settings_controls(&mut lens);
    assert_eq!(lens.upload(0, PATH, 1), original);
}

#[test]
fn only_a_direct_write_to_the_allowlist_invalidates_its_cached_bytes() {
    for (kind, path) in [(0, "user/other.json"), (1, PATH), (0, PATH)] {
        let mut lens = Lens::ready();
        let original = push_default_list(&mut lens);
        action(
            &lens.app,
            "action.file.upload",
            json!({"fileType":kind,"path":path,"data":[123,125]}),
        );
        assert_eq!(lens.upload(kind, path, 1), b"{}");
        action(&lens.app, PREFS, json!({"durationSec":5}));
        acknowledge_settings_controls(&mut lens);
        if kind == 0 && path == PATH {
            assert_eq!(lens.upload(0, PATH, 1), original);
        } else {
            assert!(lens.app.drain_effects().is_empty());
            assert_eq!(snapshot(&lens.app)["whitelistStatus"], 2);
        }
    }
}

#[test]
fn known_apps_still_validate_preferences_before_recording_anything() {
    let lens = Lens::ready();
    for preferences in [
        json!(false),
        json!({"calendar": 1}),
        json!({"call": "true"}),
        json!({"apps":[{"id":" "}]} ),
    ] {
        let mut input = sample();
        input["preferences"] = preferences;
        assert!(
            lens.app
                .perform_action(SAMPLE.into(), input.to_string())
                .is_err()
        );
    }
    assert_eq!(snapshot(&lens.app)["recentNotifications"], json!([]));
    assert!(lens.app.drain_effects().is_empty());
}

#[test]
fn an_explicit_list_overrides_nested_apps_without_changing_the_wire_format() {
    let mut lens = Lens::ready();
    let mut input = sample();
    input["appId"] = json!("new");
    input["preferences"] = json!({"apps":[{"id":"new"}], "call":false, "iosMail":false});
    input["apps"] = json!([{"id":"  기존  ","name":"  "},{"id":"기존","name":"duplicate"}]);
    action(&lens.app, SAMPLE, input);
    let file = lens.upload(0, PATH, 1);
    assert_eq!(
        std::str::from_utf8(&file).unwrap(),
        r#"{"calendar_enable":true,"call_enable":false,"msg_enable":true,"ios_mail_enable":false,"app":{"enable":true,"list":[{"id":"기존","name":"기존"},{"id":"new","name":"Test App"}]}}"#
    );
    assert_eq!(
        snapshot(&lens.app)["whitelistApps"],
        wire::parse_whitelist_json(file).unwrap()["app"]["list"]
    );
}

#[test]
fn an_app_name_cut_at_whitespace_stays_normalized_on_the_wire_and_in_settings() {
    let mut lens = Lens::ready();
    let name = "A".repeat(39);
    let mut input = sample();
    input["appId"] = json!("trimmed");
    input["appName"] = json!(format!("{name} extra"));
    action(&lens.app, SAMPLE, input);
    let apps = wire::parse_whitelist_json(lens.upload(0, PATH, 1)).unwrap();
    assert_eq!(apps["app"]["list"][6]["name"], name);
    assert_eq!(snapshot(&lens.app)["whitelistApps"], apps["app"]["list"]);
}
