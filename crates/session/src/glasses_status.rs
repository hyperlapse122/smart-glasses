//! What the glasses last reported about themselves, their case and their widgets.
//!
//! Reports outlive a disconnection, because the charging case is most useful
//! while the glasses are inside it. Each report carries the time it arrived. A
//! different right lens starts over.
use crate::{CompanionSession, DeviceRole, Pending, State, get_varint, parse_fields};
use even_protocol::g2::{mobile_services as mobile, services};
use serde_json::Value;

#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesCaseReport {
    pub battery: Option<i64>,
    pub charge_status: Option<i64>,
    pub lid_status: Option<i64>,
    pub in_case_status: Option<i64>,
    pub error_code: Option<i64>,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesHealthMetric {
    pub label: String,
    pub value: String,
    pub average: Option<String>,
    pub goal: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesSleepSegment {
    pub label: String,
    pub duration_sec: i64,
}

#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesHealthReport {
    pub single: Option<GlassesHealthMetric>,
    pub multiple: Vec<GlassesHealthMetric>,
    pub highlight: Option<String>,
    pub sleep_grade: Option<String>,
    pub sleep_segments: Vec<GlassesSleepSegment>,
    /// Values that the glasses relayed from a ring.
    pub ring_relay: Option<String>,
    pub at_ms: Option<i64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesQuicklistReport {
    pub status: Option<String>,
    pub last_event: Option<String>,
    pub result: Option<String>,
    pub speech: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct GlassesStatusSnapshot {
    pub dashboard_state: Option<String>,
    pub dashboard_at_ms: Option<i64>,
    pub menu_response: Option<i64>,
    pub background_app_id: Option<i64>,
    pub foreground_app_id: Option<i64>,
    pub onboarding: Option<String>,
    pub onboarding_error: Option<i64>,
    pub case_report: Option<GlassesCaseReport>,
    pub health: GlassesHealthReport,
    pub quicklist: GlassesQuicklistReport,
}

#[derive(Debug, Default)]
pub(crate) struct GlassesStatus {
    view: GlassesStatusSnapshot,
    device_id: String,
}

fn number(value: &Value) -> String {
    value.as_f64().map_or_else(
        || "-".into(),
        // The wire value is a 32-bit float, so widening it would print noise.
        |n| (n as f32).to_string(),
    )
}

fn shown(value: &Value) -> String {
    if value.is_null() {
        "-".into()
    } else {
        number(value)
    }
}

fn metric(data: &Value) -> GlassesHealthMetric {
    GlassesHealthMetric {
        label: mobile::health_data_type_label(data["dataType"].as_i64().unwrap_or(0)),
        value: shown(&data["value"]),
        average: data["avgValue"].as_f64().map(|_| number(&data["avgValue"])),
        goal: data["goal"].as_i64().filter(|goal| *goal != 0),
    }
}

fn highlight(data: &Value) -> String {
    format!(
        "{}: {}",
        mobile::health_data_type_label(data["dataType"].as_i64().unwrap_or(0)),
        data["text"].as_str().unwrap_or_default()
    )
}

fn named(data: &Value, fields: &[(&str, &str)]) -> Option<String> {
    let parts: Vec<_> = fields
        .iter()
        .filter(|(key, _)| !data[key].is_null())
        .map(|(key, label)| format!("{label} {}", number(&data[key])))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

impl GlassesStatusSnapshot {
    fn dashboard(&mut self, payload: &[u8], now: i64) {
        let packet = services::parse_dashboard(payload);
        let mut parts = Vec::new();
        if let Some(status) = packet.get("status") {
            parts.push(format!(
                "Notifications {} · power L={} R={}",
                shown(&status["unread_count"]),
                shown(&status["power_left"]),
                shown(&status["power_right"])
            ));
        }
        if let Some(page) = packet.get("page_state") {
            parts.push(format!(
                "Page type={} widget={}",
                shown(&page["currentPageType"]),
                shown(&page["activeWidgetType"])
            ));
        }
        if !parts.is_empty() {
            self.dashboard_state = Some(parts.join(" · "));
        }
        self.dashboard_at_ms = Some(now);
    }

    fn onboarding(&mut self, payload: &[u8]) {
        let packet = mobile::parse_onboarding(payload);
        if let Some(event) = packet["event"].as_i64() {
            self.onboarding = Some(format!(
                "Event {event} param={}",
                packet["event_param"].as_i64().unwrap_or(0)
            ));
        } else if let Some(process) = packet["process_id"].as_i64() {
            self.onboarding = Some(format!("Process {process}"));
        }
        self.onboarding_error = packet["error_code"].as_i64().filter(|code| *code != 0);
    }

    fn case(&mut self, payload: &[u8], now: i64) {
        if let Some(case) = mobile::parse_glasses_case(payload) {
            self.case_report = Some(GlassesCaseReport {
                battery: case["soc"].as_i64(),
                charge_status: case["chargeStatus"].as_i64(),
                lid_status: case["lidStatus"].as_i64(),
                in_case_status: case["inCaseStatus"].as_i64(),
                error_code: case["errorCode"].as_i64().filter(|code| *code != 0),
                at_ms: now,
            });
        }
    }

    fn health(&mut self, payload: &[u8], now: i64) {
        let packet = mobile::parse_health(payload);
        let health = &mut self.health;
        if let Some(single) = packet.get("single") {
            health.single = Some(metric(single));
        }
        if let Some(mult) = packet.get("mult") {
            health.multiple = mult["dataSet"]
                .as_array()
                .into_iter()
                .flatten()
                .map(metric)
                .collect();
        }
        if let Some(text) = packet.get("single_highlight") {
            health.highlight = Some(highlight(text));
        }
        let several: Vec<_> = packet["mult_highlight"]["highlights"]
            .as_array()
            .into_iter()
            .flatten()
            .map(highlight)
            .collect();
        if !several.is_empty() {
            health.highlight = Some(several.join(" / "));
        }
        if let Some(sleep) = packet.get("sleep") {
            health.sleep_grade = sleep["gradeText"].as_str().map(str::to_owned);
            health.sleep_segments = sleep["segments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|segment| GlassesSleepSegment {
                    label: mobile::sleep_state_label(segment["state"].as_i64().unwrap_or(0)).into(),
                    duration_sec: segment["durationSec"].as_i64().unwrap_or(0),
                })
                .collect();
        }
        health.at_ms = Some(now);
    }

    fn ring_relay(&mut self, payload: &[u8], now: i64) {
        let packet = services::parse_ring_relay(payload);
        let text = named(
            &packet["raw_data"],
            &[
                ("battery", "battery"),
                ("hr", "heart rate"),
                ("spo2", "SpO₂"),
                ("hrv", "HRV"),
                ("steps", "steps"),
            ],
        )
        .or_else(|| {
            named(
                &packet["event"],
                &[("eventId", "event"), ("eventParam", "parameter")],
            )
        });
        if let Some(text) = text {
            self.health.ring_relay = Some(text);
            self.health.at_ms = Some(now);
        }
    }

    fn quicklist(&mut self, payload: &[u8]) {
        let packet = mobile::parse_quicklist(payload);
        let list = &mut self.quicklist;
        let mut error = None;
        let mut code = |value: &Value| {
            if let Some(code) = value["errorCode"].as_i64().filter(|code| *code != 0) {
                error = Some(format!("Quicklist error {code}"));
            }
        };
        if let Some(items) = packet.get("mult_items") {
            code(items);
            let count = items["items"].as_array().map_or(0, Vec::len);
            list.status = Some(format!(
                "Received {count} item{}",
                if count == 1 { "" } else { "s" }
            ));
        }
        if let Some(item) = packet.get("item") {
            let title = item["title"].as_str().unwrap_or_default();
            list.status = Some(format!("Received item: {title}"));
        }
        if let Some(event) = packet.get("event") {
            code(event);
            list.last_event = Some(match event["event"].as_i64().unwrap_or(0) {
                1 => "Item toggled".into(),
                2 => "Update requested".into(),
                other => format!("Event {other}"),
            });
        }
        if let Some(speech) = packet.get("foreground_asr") {
            code(speech);
            list.speech = speech["text"].as_str().map(str::to_owned);
        }
        if let Some(result) = packet.get("foreground_result") {
            code(result);
            list.result = result["resultText"].as_str().map(str::to_owned);
        }
        if let Some(response) = packet.get("comm_resp") {
            code(response);
        }
        list.error = error;
    }
}

impl State {
    /// Keep reports the glasses send on their own. Replies to a request are
    /// tracked by the request itself.
    pub(crate) fn observe_glasses_status(
        &mut self,
        role: DeviceRole,
        sid: u8,
        payload: &[u8],
        now: i64,
    ) {
        if role == DeviceRole::R1 || role == DeviceRole::G2Left && sid != 0x81 {
            return;
        }
        let device_id = &self.links[0].snapshot.device_id;
        if !device_id.is_empty() && self.glasses_status.device_id != *device_id {
            if !self.glasses_status.device_id.is_empty() {
                self.glasses_status.view = Default::default();
            }
            self.glasses_status.device_id.clone_from(device_id);
        }
        let own_request = match self.links[0].pending {
            Some(Pending::App { service, magic, .. }) if service == sid => {
                parse_fields(payload).ok().and_then(|f| get_varint(&f, 2)) == Some(magic.into())
            }
            _ => false,
        };
        let view = &mut self.glasses_status.view;
        match sid {
            1 => view.dashboard(payload, now),
            3 => {
                if let Some(value) = services::parse_menu(payload)["resp_value"].as_i64() {
                    view.menu_response = Some(value);
                }
            }
            12 if !own_request => view.quicklist(payload),
            13 => {
                let packet = services::parse_syncinfo(payload);
                if packet["command_id"] == 1
                    && let Some(ids) = mobile::parse_syncinfo(payload)
                {
                    view.background_app_id = ids["background_app_id"].as_i64();
                    view.foreground_app_id = ids["foreground_app_id"].as_i64();
                }
            }
            14 => view.health(payload, now),
            16 => view.onboarding(payload),
            0x81 => view.case(payload, now),
            0x91 => view.ring_relay(payload, now),
            _ => {}
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    pub fn glasses_status(&self) -> GlassesStatusSnapshot {
        self.inner.lock().unwrap().glasses_status.view.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{G2_NOTIFY, LinkPhase, g2};
    use serde_json::json;

    fn session() -> CompanionSession {
        let app = CompanionSession::new();
        {
            let mut s = app.inner.lock().unwrap();
            for link in &mut s.links[..2] {
                link.snapshot.phase = LinkPhase::Ready;
                link.snapshot.generation = 1;
                link.snapshot.mtu = 247;
            }
        }
        app
    }
    fn inbound(app: &CompanionSession, role: DeviceRole, sid: u8, payload: Vec<u8>, now: i64) {
        for frame in g2::encode_frame(&payload, sid, 0, 247, 12, 2, 1) {
            app.receive_notification(role, 1, G2_NOTIFY.into(), frame, now)
                .unwrap();
        }
    }
    fn right(app: &CompanionSession, sid: u8, payload: Vec<u8>, now: i64) {
        inbound(app, DeviceRole::G2Right, sid, payload, now);
    }

    #[test]
    fn nothing_is_reported_before_the_glasses_send_it() {
        assert_eq!(session().glasses_status(), GlassesStatusSnapshot::default());
    }

    #[test]
    fn dashboard_menu_sync_and_onboarding_frames_are_kept() {
        let app = session();
        right(
            &app,
            1,
            services::dashboard_status_push(9, Some(3), Some(81.0), Some(79.0), false, 2),
            1000,
        );
        right(&app, 3, services::menu_response(9, 7, 1), 1001);
        right(&app, 13, services::syncinfo_notify(9, 5, 8), 1002);
        right(&app, 16, services::onboarding_event(9, 4, 2, 6, 3), 1003);
        let view = app.glasses_status();
        assert_eq!(
            view.dashboard_state.as_deref(),
            Some("Notifications 3 · power L=81 R=79")
        );
        assert_eq!(view.dashboard_at_ms, Some(1000));
        assert_eq!(view.menu_response, Some(7));
        assert_eq!(
            (view.background_app_id, view.foreground_app_id),
            (Some(5), Some(8))
        );
        assert_eq!(view.onboarding.as_deref(), Some("Event 4 param=2"));
        assert_eq!(view.onboarding_error, Some(6));
    }

    #[test]
    fn case_reports_come_from_either_lens_and_survive_a_disconnection() {
        for role in [DeviceRole::G2Right, DeviceRole::G2Left] {
            let app = session();
            inbound(
                &app,
                role,
                0x81,
                services::glasses_case_info(9, 64, 1, 0, 1, 0, 1),
                2000,
            );
            let expected = GlassesCaseReport {
                battery: Some(64),
                charge_status: Some(1),
                lid_status: Some(0),
                in_case_status: Some(1),
                error_code: None,
                at_ms: 2000,
            };
            assert_eq!(app.glasses_status().case_report, Some(expected.clone()));
            app.disconnect(role).unwrap();
            assert_eq!(app.glasses_status().case_report, Some(expected));
        }
    }

    #[test]
    fn another_right_lens_starts_over() {
        let app = session();
        app.inner.lock().unwrap().links[0].snapshot.device_id = "first".into();
        right(&app, 3, services::menu_response(9, 7, 1), 1);
        app.inner.lock().unwrap().links[0].snapshot.device_id = "other".into();
        right(&app, 13, services::syncinfo_notify(9, 5, 8), 2);
        let view = app.glasses_status();
        assert_eq!(view.menu_response, None);
        assert_eq!(view.foreground_app_id, Some(8));
    }

    #[test]
    fn health_metrics_sleep_and_ring_values_are_kept() {
        let app = session();
        right(
            &app,
            14,
            services::health_single(9, &json!({"dataType": 5, "value": 72.5})),
            10,
        );
        right(
            &app,
            14,
            services::health_mult(
                9,
                2,
                &json!([{"dataType": 2, "value": 4200, "goal": 8000, "avgValue": 3900}]),
                None,
                None,
                None,
            ),
            11,
        );
        right(
            &app,
            14,
            services::health_mult_highlight(
                9,
                &json!([{"dataType": 2, "text": "Good pace"}, {"dataType": 8, "text": "Rested"}]),
                0,
                0,
            ),
            12,
        );
        right(
            &app,
            14,
            services::health_sleep_detail(
                9,
                "Good",
                100,
                200,
                Some(&json!([{"state": 2, "durationSec": 5400}, {"state": 1, "durationSec": 300}])),
                0,
            ),
            13,
        );
        let health = app.glasses_status().health;
        let single = health.single.unwrap();
        assert_eq!(
            (single.label.as_str(), single.value.as_str()),
            ("Heart rate", "72.5")
        );
        assert_eq!((single.goal, single.average), (None, None));
        assert_eq!(
            health.multiple,
            [GlassesHealthMetric {
                label: "Steps".into(),
                value: "4200".into(),
                average: Some("3900".into()),
                goal: Some(8000),
            }]
        );
        assert_eq!(
            health.highlight.as_deref(),
            Some("Steps: Good pace / HRV: Rested")
        );
        assert_eq!(health.sleep_grade.as_deref(), Some("Good"));
        assert_eq!(
            health
                .sleep_segments
                .iter()
                .map(|s| (s.label.as_str(), s.duration_sec))
                .collect::<Vec<_>>(),
            [("Asleep", 5400), ("Awake", 300)]
        );
        assert_eq!(health.at_ms, Some(13));
        right(
            &app,
            0x91,
            services::ring_relay_raw_data(9, 2, &json!({"battery": 55, "hr": 61, "steps": 900})),
            14,
        );
        assert_eq!(
            app.glasses_status().health.ring_relay.as_deref(),
            Some("battery 55 · heart rate 61 · steps 900")
        );
        right(
            &app,
            0x91,
            services::ring_relay_event(9, &[1, 2, 3, 4, 5, 6], 3, 1, 0, 1),
            15,
        );
        assert_eq!(
            app.glasses_status().health.ring_relay.as_deref(),
            Some("event 3 · parameter 1")
        );
    }

    #[test]
    fn quicklist_frames_report_items_events_speech_and_results() {
        let app = session();
        let list = || app.glasses_status().quicklist;
        right(
            &app,
            12,
            services::quicklist_full_update(9, &json!([{"uid": 1, "title": "Milk"}]), 1),
            1,
        );
        assert_eq!(list().status.as_deref(), Some("Received 1 item"));
        right(
            &app,
            12,
            services::quicklist_item(9, &json!({"uid": 1, "title": "Bread"})),
            2,
        );
        assert_eq!(list().status.as_deref(), Some("Received item: Bread"));
        right(&app, 12, services::quicklist_event(9, 2, 0, None, 4), 3);
        assert_eq!(list().last_event.as_deref(), Some("Update requested"));
        right(
            &app,
            12,
            services::quicklist_foreground_asr(9, 0, "buy milk", true, 0, 6),
            4,
        );
        right(
            &app,
            12,
            services::quicklist_foreground_result(9, 1, 1, None, "Added 1 item", 3, 7),
            5,
        );
        assert_eq!(list().speech.as_deref(), Some("buy milk"));
        assert_eq!(list().result.as_deref(), Some("Added 1 item"));
        assert_eq!(list().error.as_deref(), Some("Quicklist error 3"));
        right(&app, 12, services::quicklist_event(9, 1, 1, None, 4), 6);
        assert_eq!(list().error, None);
    }
}
