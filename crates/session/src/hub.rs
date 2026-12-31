//! Serialize page creation, rebuild, and image traffic on the right lens.
//! Fragments use their own session per tile. Advance only after matching ACKs.
pub mod local;

use crate::deadline::after;
use crate::{
    CompanionSession, DeviceRole, LinkPhase, Pending, Result, SdkError, State, get_bytes,
    get_varint, parse_fields, required_u64,
};
use even_protocol::g2::{image, services as wire};
use serde_json::{Value, json};
use std::collections::VecDeque;

/// Read an EvenHub service payload from ProtocolEvent (service 0xe0).
/// A missing optional field is kept distinct from a numeric value of zero.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HubEvent {
    pub command: i64,
    pub magic: i64,
    pub response_field: Option<i64>,
    pub response_error: Option<i64>,
    pub is_success: bool,
    pub input_description: Option<String>,
    pub fields_json: String,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_hub_event(payload: Vec<u8>) -> Result<HubEvent> {
    parse_fields(&payload)?;
    let data = even_protocol::g2::hub::event(&payload);
    Ok(HubEvent {
        command: data["cmd"].as_i64().unwrap_or(0),
        magic: data["magic"].as_i64().unwrap_or(0),
        response_field: data["responseField"].as_i64(),
        response_error: data["responseError"].as_i64(),
        is_success: data["isSuccess"].as_bool().unwrap_or(false),
        input_description: even_protocol::g2::hub::describe_input(&data),
        fields_json: data.to_string(),
    })
}

pub(crate) const HEARTBEAT_MS: i64 = 2500;
const IMAGE_ACK_MS: i64 = 1400;
const RETRY_DELAY_MS: i64 = 60;
/// How long to wait for the glasses to say that a closed page is gone.
const PAGE_EXIT_MS: i64 = 3000;
const IMAGE_CANCELLED: &str = "EVENHUB_IMAGE_CANCELLED";

/// Last image operation on this link, or the one cancelled on disconnect. No pixel data
/// or device identifiers are included in the diagnostic trace.
#[derive(Debug, Default, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HubImageReport {
    pub title: String,
    pub tiles: u32,
    pub status: String,
    pub last_ack_field: Option<u64>,
    pub last_ack_code: Option<u64>,
    pub events: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HubMotion {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HubMenu {
    pub title: String,
    pub items: Vec<String>,
}

/// What the glasses reported while a page is open.
#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HubLiveReport {
    pub motion_enabled: bool,
    /// Last reading. It stays after motion is turned off, with its time.
    pub motion: Option<HubMotion>,
    /// The menu that the glasses accepted and still show.
    pub menu: Option<HubMenu>,
    pub last_event: Option<String>,
}

fn response_label(field: i64) -> String {
    match field {
        4 => "page create",
        6 => "image fragment",
        8 => "page rebuild",
        10 => "text update",
        12 => "shutdown",
        15 => "heartbeat",
        19 => "audio control",
        20 => "menu startup notify",
        21 => "menu startup response",
        23 => "IMU",
        26 => "menu subitem switch response",
        _ => return format!("field {field}"),
    }
    .into()
}

impl HubLiveReport {
    fn observe(&mut self, payload: &[u8], now: i64) {
        let event = even_protocol::g2::hub::event(payload);
        if let Some(field) = event["responseField"].as_i64() {
            if field == 23
                && let Some(enabled) = event["imuEnabled"].as_i64()
            {
                self.motion_enabled = enabled != 0;
            }
            let id = |key: &str| event[key].as_i64();
            self.last_event = Some(match field {
                24 if id("menuClickItemId").is_some() => format!(
                    "Menu item clicked itemId={}",
                    id("menuClickItemId").unwrap_or(0)
                ),
                25 if id("menuSubParentId").is_some() && id("menuSubItemId").is_some() => format!(
                    "Menu subitem switch request parent={} sub={}",
                    id("menuSubParentId").unwrap_or(0),
                    id("menuSubItemId").unwrap_or(0)
                ),
                _ => format!(
                    "EvenHub ACK {} code={}",
                    response_label(field),
                    id("responseError").map_or("-".into(), |code| code.to_string())
                ),
            });
            return;
        }
        let sys = &event["sysEvent"];
        if sys["eventType"] == 8
            && let (Some(x), Some(y), Some(z)) = (
                sys["imuX"].as_f64(),
                sys["imuY"].as_f64(),
                sys["imuZ"].as_f64(),
            )
        {
            self.motion = Some(HubMotion {
                x,
                y,
                z,
                at_ms: now,
            });
        }
        if matches!(sys["eventType"].as_i64(), Some(6 | 7)) {
            self.menu = None;
        }
        if let Some(text) = even_protocol::g2::hub::describe_input(&event) {
            self.last_event = Some(text);
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    pub fn hub_live_report(&self) -> HubLiveReport {
        self.inner.lock().unwrap().hub.live.clone()
    }
    pub fn hub_image_report(&self) -> HubImageReport {
        self.inner.lock().unwrap().hub.report.clone()
    }
}

#[derive(Debug)]
struct ImageRequest {
    packet: Vec<u8>,
    fragment: Option<(usize, usize)>,
    retry_at: Option<i64>,
    retried: bool,
}

#[derive(Debug, Default)]
pub(super) struct Hub {
    pub(super) page_open: bool,
    /// The glasses accepted a shutdown but still show the page until this time or its exit event.
    leaving_until: Option<i64>,
    /// The open page holds the text fields, so new text can go into it.
    text_page: bool,
    pub(super) active: bool,
    pub(super) sent: u32,
    pub(super) total: u32,
    pub(super) bytes: u64,
    pub(super) error: Option<String>,
    in_flight_bytes: u64,
    image: Option<Prepared>,
    request: Option<ImageRequest>,
    /// The body write that follows a text page's create request.
    text_refresh: Option<u8>,
    report: HubImageReport,
    rebuilding: bool,
    session: i64,
    image_session: i64,
    queue: VecDeque<Step>,
    due: i64,
    live: HubLiveReport,
    sent_menu: Option<HubMenu>,
    heartbeat: u8,
    pub(crate) heartbeat_due: i64,
}
#[derive(Debug)]
struct Prepared {
    title: String,
    tiles: Vec<image::ImageTile>,
}
#[derive(Debug)]
enum Step {
    Close,
    Text {
        title: String,
        body: String,
    },
    Menu {
        title: String,
        items: Value,
        session: i64,
    },
    Page {
        rebuild: bool,
        session: i64,
    },
    Fragment {
        tile: usize,
        session: i64,
        index: usize,
    },
}
fn invalid(detail: impl ToString) -> SdkError {
    SdkError::InvalidInput {
        detail: detail.to_string(),
    }
}
fn state(detail: &str) -> SdkError {
    SdkError::InvalidState {
        detail: detail.into(),
    }
}
impl Hub {
    pub(super) fn busy(&self) -> bool {
        self.active || !self.queue.is_empty()
    }
    /// When a closed page is off the glasses at the latest.
    pub(super) fn gone_at(&self) -> Option<i64> {
        self.leaving_until
    }
    pub(super) fn leaving(&self, now: i64) -> bool {
        self.leaving_until.is_some_and(|gone| now < gone)
    }
    fn next_session(&mut self) -> i64 {
        self.session = (self.session.max(1) % u32::MAX as i64) + 1;
        self.session
    }
    fn requests(&mut self, action: &str, p: &Value) -> Result<()> {
        let rebuild = action == "rebuild-image";
        if rebuild && (self.image.is_none() || !self.page_open) {
            self.report = HubImageReport {
                status: "No image page to rebuild".into(),
                events: vec!["EVENHUB_REBUILD_SKIPPED".into()],
                ..Default::default()
            };
            return Err(state(if self.image.is_none() {
                "no_image: no image to rebuild"
            } else {
                "no_page: image page is closed"
            }));
        }
        let title = p["title"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(14)
            .collect::<String>();
        let mut queue = VecDeque::new();
        if !rebuild && self.page_open {
            queue.push_back(Step::Close)
        }
        let session = if p.get("sessionId").is_some() {
            required_u64(p, "sessionId", u32::MAX.into())? as i64
        } else if rebuild {
            self.session
        } else {
            self.next_session()
        };
        self.session = session;
        if action == "show-menu" {
            let mut names = Vec::new();
            if let Some(items) = p.get("items") {
                for item in items
                    .as_array()
                    .ok_or_else(|| invalid("items must be an array"))?
                {
                    let name = item
                        .as_str()
                        .or_else(|| item["name"].as_str())
                        .unwrap_or_default();
                    if name.trim().is_empty() {
                        continue;
                    }
                    let id = if item.get("itemId").is_some() {
                        required_u64(item, "itemId", u32::MAX.into())?
                    } else {
                        names.len() as u64 + 1
                    };
                    names.push((name, id));
                    if names.len() == 10 {
                        break;
                    }
                }
            }
            if names.is_empty() {
                names = vec![
                    ("Translate", 1),
                    ("Notes", 2),
                    ("Quicklist", 3),
                    ("Even AI", 4),
                ];
            }
            let items:Vec<_>=names.into_iter().enumerate().map(|(i,(name,id))|json!({"name":name,"itemId":id,"position":i,
              "subItems":[{"name":"Open","itemId":100+i},{"name":"Settings","itemId":200+i}],"checked_index":0})).collect();
            queue.push_back(Step::Menu {
                title: if title.is_empty() {
                    "EvenRealities".into()
                } else {
                    title
                },
                items: json!(items),
                session,
            });
        } else {
            if !rebuild {
                let (argb, w, h, default) = if action == "show-sample-image" {
                    (
                        image::sample_pixels(576, 256).map_err(invalid)?,
                        576,
                        256,
                        "Test image",
                    )
                } else {
                    let w = required_u64(p, "width", u32::MAX.into())? as u32;
                    let h = required_u64(p, "height", u32::MAX.into())? as u32;
                    let raw = p["argb"]
                        .as_array()
                        .ok_or_else(|| invalid("argb pixels required"))?;
                    if u64::from(w) * u64::from(h) != raw.len() as u64 {
                        return Err(invalid("ARGB dimensions do not match pixel count"));
                    }
                    let pixels = raw
                        .iter()
                        .map(|e| {
                            e.as_i64()
                                .filter(|n| (i32::MIN as i64..=u32::MAX as i64).contains(n))
                                .map(|n| n as u32)
                                .ok_or_else(|| invalid("invalid ARGB pixel"))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    (pixels, w, h, "Image")
                };
                let tiles = image::page_tiles(&argb, w, h).map_err(invalid)?;
                self.image = Some(Prepared {
                    title: if title.is_empty() {
                        default.into()
                    } else {
                        title
                    },
                    tiles,
                });
            }
            queue.push_back(Step::Page { rebuild, session });
            let page = self.image.as_ref().unwrap();
            let tiles = &page.tiles;
            self.rebuilding = rebuild;
            self.report = HubImageReport {
                status: if rebuild {
                    "REBUILD starting..."
                } else {
                    "Creating page..."
                }
                .into(),
                title: page.title.clone(),
                tiles: tiles.len() as u32,
                ..Default::default()
            };
            for (tile, t) in tiles.iter().enumerate() {
                self.image_session = self.image_session.max(100) % u32::MAX as i64 + 1;
                for f in
                    image::fragments(&t.id, &t.bmp, image::SAFE_FRAGMENT_SIZE).map_err(invalid)?
                {
                    queue.push_back(Step::Fragment {
                        tile,
                        session: self.image_session,
                        index: f.index,
                    })
                }
            }
        }
        self.total = queue
            .iter()
            .filter(|step| matches!(step, Step::Fragment { .. }))
            .count() as u32;
        self.in_flight_bytes = 0;
        self.sent = 0;
        self.bytes = 0;
        self.active = self.total > 0;
        self.error = None;
        self.queue = queue;
        self.due = i64::MIN;
        Ok(())
    }
    fn encode(&self, step: Step, magic: i64) -> Result<(Vec<u8>, u64)> {
        match step {
            Step::Close => Ok((wire::evenhub_shutdown(magic, 0), 12)),
            Step::Text { .. } => Err(state("a text page takes several requests")),
            Step::Menu {
                title,
                items,
                session,
            } => Ok((
                wire::evenhub_create_menu_page(
                    &title,
                    &items,
                    wire::PAGE_WIDGET_ID,
                    session,
                    magic,
                ),
                4,
            )),
            Step::Page { rebuild, session } => {
                let page = self.image.as_ref().ok_or_else(|| state("no image"))?;
                let images:Vec<_>=page.tiles.iter().enumerate().map(|(i,t)|json!({"x":t.x,"y":t.y,"width":t.width,"height":t.height,"id":10+i,"name":format!("img{i}")})).collect();
                if rebuild {
                    Ok((
                        wire::evenhub_rebuild_page(
                            &page.title,
                            Some(&json!(images)),
                            None,
                            None,
                            None,
                            magic,
                        ),
                        8,
                    ))
                } else {
                    Ok((
                        wire::evenhub_create_image_page(
                            &page.title,
                            &json!(images),
                            wire::PAGE_WIDGET_ID,
                            session,
                            magic,
                        )
                        .map_err(invalid)?,
                        4,
                    ))
                }
            }
            Step::Fragment {
                tile,
                session,
                index,
            } => {
                let t = self
                    .image
                    .as_ref()
                    .and_then(|page| page.tiles.get(tile))
                    .ok_or_else(|| state("no image tile"))?;
                let data = t
                    .bmp
                    .chunks(image::SAFE_FRAGMENT_SIZE)
                    .nth(index)
                    .ok_or_else(|| state("no image fragment"))?;
                Ok((
                    wire::evenhub_image_raw_data(
                        magic,
                        10 + tile as i64,
                        &format!("img{tile}"),
                        session,
                        t.bmp.len() as i64,
                        0,
                        index as i64,
                        data.len() as i64,
                        data,
                    ),
                    6,
                ))
            }
        }
    }
    pub(super) fn cancel(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        if self.active {
            self.report.status =
                if let Some((tile, index)) = self.request.as_ref().and_then(|r| r.fragment) {
                    self.report
                        .events
                        .push("EVENHUB_IMAGE_FRAGMENT_FAILED".into());
                    format!("Image send failed (container={} frag={index})", 10 + tile)
                } else {
                    self.report.events.push("EVENHUB_IMAGE_PAGE_FAILED".into());
                    if self.rebuilding {
                        "REBUILD failed"
                    } else {
                        "Page creation failed"
                    }
                    .into()
                };
        }
        self.request = None;
        self.text_refresh = None;
        self.error = Some(reason);
        self.active = false;
        self.in_flight_bytes = 0;
        self.queue.clear()
    }
    pub(super) fn cancel_image(&mut self) {
        self.active = false;
        self.report.status = "Image transfer cancelled".into();
        self.report.events.push(IMAGE_CANCELLED.into());
        self.cancel("Image transfer cancelled");
    }

    pub(super) fn disconnect(&mut self) {
        if self.active {
            self.cancel_image();
        }
        let report = if self
            .report
            .events
            .last()
            .is_some_and(|event| event == IMAGE_CANCELLED)
        {
            std::mem::take(&mut self.report)
        } else {
            HubImageReport::default()
        };
        let live = HubLiveReport {
            motion_enabled: false,
            menu: None,
            ..std::mem::take(&mut self.live)
        };
        *self = Self {
            report,
            live,
            ..Self::default()
        };
    }
}

impl State {
    /// Firmware drops a create request, without a reply, while a page with the same widget is
    /// mounted, and a page can outlive the phone link. So the text is written again after it.
    pub(super) fn show_text_page(&mut self, title: &str, body: &str) -> Result<()> {
        if !self.hub.queue.is_empty() {
            return Err(state("another page request is pending"));
        }
        self.hub.error = None;
        if self.hub.page_open && !self.hub.text_page {
            self.hub.queue = VecDeque::from([
                Step::Close,
                Step::Text {
                    title: title.into(),
                    body: body.into(),
                },
            ]);
            self.hub.due = i64::MIN;
            self.delivery.page_replaced();
            return self.tick_hub(self.now_clock.unwrap_or(0));
        }
        self.write_text_page(title, body)
    }
    fn write_text_page(&mut self, title: &str, body: &str) -> Result<()> {
        self.hub.text_page = true;
        let create = self.next_magic()?;
        let page = crate::package(0, create, 3, &crate::hub_page(title, body));
        self.write_g2(DeviceRole::G2Right, 0xe0, page, true)?;
        for (id, name, text) in [(1, "nav", title), (2, "body", body)] {
            let magic = self.next_magic()?;
            let update = wire::evenhub_text_update(text, magic.into(), id, name, 0, None, None);
            self.write_g2(DeviceRole::G2Right, 0xe0, update, true)?;
            self.hub.text_refresh = Some(magic);
        }
        self.delivery.page_replaced();
        self.links[0].pending = Some(Pending::Hub {
            magic: create,
            response_field: 4,
            expected: Some(0),
        });
        self.links[0].pending_since_ms = None;
        Ok(())
    }
    pub(super) fn hub_action(&mut self, action: &str, p: &Value) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready
            || self.links[0].pending.is_some()
            || !self.hub.queue.is_empty()
        {
            return Err(state(
                "G2 right must be ready without another pending operation",
            ));
        }
        self.hub.requests(action, p)?;
        self.delivery.page_replaced();
        self.tick_hub(self.now_clock.unwrap_or(0))
    }
    /// For a ready right lens.
    pub(super) fn hub_deadline(&self, now: i64) -> Option<i64> {
        let hub = &self.hub;
        let heartbeat = hub.page_open.then_some(hub.heartbeat_due);
        let link = &self.links[0];
        let step = match (&hub.request, &link.pending) {
            (Some(request), Some(Pending::Hub { .. })) => Some(
                request
                    .retry_at
                    .unwrap_or_else(|| after(link.pending_since_ms, IMAGE_ACK_MS, now)),
            ),
            (_, None) if !hub.queue.is_empty() => Some(hub.due),
            _ => None,
        };
        heartbeat.into_iter().chain(step).min()
    }
    pub(super) fn tick_hub(&mut self, now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Ok(());
        }
        if self.hub.page_open && now >= self.hub.heartbeat_due {
            self.hub.heartbeat = self.hub.heartbeat.wrapping_add(1);
            let packet =
                wire::evenhub_heartbeat(self.hub.heartbeat.into(), self.next_magic()?.into());
            self.write_g2(DeviceRole::G2Right, 0xe0, packet, true)?;
            self.hub.heartbeat_due = now.saturating_add(HEARTBEAT_MS);
        }
        if let Some(request) = self.hub.request.as_mut()
            && matches!(self.links[0].pending, Some(Pending::Hub { .. }))
        {
            if let Some(due) = request.retry_at {
                if now >= due {
                    request.retry_at = None;
                    request.retried = true;
                    let packet = request.packet.clone();
                    self.write_g2(DeviceRole::G2Right, 0xe0, packet, true)?;
                    self.links[0].pending_since_ms = Some(now);
                }
            } else {
                let since = *self.links[0].pending_since_ms.get_or_insert(now);
                if now.saturating_sub(since) >= IMAGE_ACK_MS {
                    self.hub.report.events.push("EVENHUB_ACK_TIMEOUT".into());
                    if request.retried {
                        self.links[0].pending = None;
                        self.links[0].pending_since_ms = None;
                        self.hub.cancel("Timed out waiting for EvenHub response");
                        self.delivery.hub_failed();
                        self.error.clone_from(&self.hub.error);
                        self.links[0].snapshot.error.clone_from(&self.hub.error);
                    } else {
                        // The image session, fragment and magic are reserved
                        // for both attempts. A retry is the same request.
                        request.retry_at = Some(now.saturating_add(RETRY_DELAY_MS));
                    }
                }
            }
            return Ok(());
        }
        if self.links[0].pending.is_some() || now < self.hub.due {
            return Ok(());
        }
        let Some(step) = self.hub.queue.pop_front() else {
            return Ok(());
        };
        self.hub.leaving_until = None;
        self.hub.text_page = false;
        if let Step::Text { title, body } = step {
            return self.write_text_page(&title, &body);
        }
        let magic = self.next_magic()?;
        self.hub.sent_menu = match &step {
            Step::Menu { title, items, .. } => Some(HubMenu {
                title: title.clone(),
                items: items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item["name"].as_str().map(str::to_owned))
                    .collect(),
            }),
            _ => None,
        };
        let mut fragment = None;
        if let Step::Fragment { tile, index, .. } = &step {
            fragment = Some((*tile, *index));
            if *index == 0 {
                self.hub.report.events.push("EVENHUB_IMAGE_TILE".into());
            }
            self.hub.in_flight_bytes = self
                .hub
                .image
                .as_ref()
                .and_then(|page| page.tiles.get(*tile))
                .and_then(|t| t.bmp.chunks(image::SAFE_FRAGMENT_SIZE).nth(*index))
                .map_or(0, |f| f.len() as u64);
        }
        let (packet, response_field) = self.hub.encode(step, magic.into())?;
        if self.hub.active {
            self.hub.request = Some(ImageRequest {
                packet: packet.clone(),
                fragment,
                retry_at: None,
                retried: false,
            });
        }
        if let Err(e) = self.write_g2(DeviceRole::G2Right, 0xe0, packet, true) {
            self.hub.cancel(e.to_string());
            return Err(e);
        }
        self.links[0].pending = Some(Pending::Hub {
            magic,
            response_field,
            expected: Some(wire::evenhub_success_code(response_field as i64) as u64),
        });
        self.links[0].pending_since_ms = None;
        Ok(())
    }
    pub(super) fn hub_notification(&mut self, payload: &[u8], now: i64) -> Result<()> {
        let fields = parse_fields(payload)?;
        // The firmware leaves out a zero, which is the magic of everything it reports on its own.
        let magic = get_varint(&fields, 2).unwrap_or(0);
        let command = get_varint(&fields, 1);
        self.hub.live.observe(payload, now);
        match command {
            Some(17) if get_bytes(&fields, 20).is_some() => {
                return self.write_g2(
                    DeviceRole::G2Right,
                    0xe0,
                    wire::evenhub_menu_startup_response(magic as i64, 0, ""),
                    true,
                );
            }
            Some(22) if get_bytes(&fields, 25).is_some() => {
                let req = parse_fields(get_bytes(&fields, 25).unwrap())?;
                if let (Some(parent), Some(child)) = (get_varint(&req, 1), get_varint(&req, 2)) {
                    return self.write_g2(
                        DeviceRole::G2Right,
                        0xe0,
                        wire::evenhub_menu_subitem_switch_response(
                            parent as i64,
                            child as i64,
                            0,
                            magic as i64,
                        ),
                        true,
                    );
                }
                return Ok(());
            }
            Some(2) => {
                let event = wire::parse_evenhub(payload);
                if let Some(status) = match event["sys_event"]["event_type"].as_i64() {
                    Some(6) => Some("Glasses page abnormal exit"),
                    Some(7) => Some("Glasses page system exit"),
                    _ => None,
                } {
                    if self.hub.leaving_until.take().is_some_and(|gone| now < gone) {
                        self.hub.due = now;
                        self.expire_notification(now)?;
                        return self.tick_hub(now);
                    }
                    self.hub.page_open = false;
                    self.hub.cancel(status);
                    self.hub.report.status = status.into();
                    self.delivery.hub_failed();
                    if matches!(self.links[0].pending, Some(Pending::Hub { .. })) {
                        self.links[0].pending = None;
                        self.links[0].pending_since_ms = None;
                    }
                }
                return Ok(());
            }
            Some(13 | 21) => return Ok(()),
            _ => {}
        }
        let Some(Pending::Hub {
            magic: sent,
            response_field,
            expected,
        }) = self.links[0].pending
        else {
            return Ok(());
        };
        let refreshed = self.hub.text_refresh.map(u64::from) == Some(magic);
        if magic != u64::from(sent) && !refreshed {
            return Ok(());
        }
        if refreshed {
            let accepted = command == Some(6)
                && get_bytes(&fields, 10).and_then(|raw| get_varint(&parse_fields(raw).ok()?, 1))
                    == Some(8);
            // Without a mounted page the text fails first and the create request still gets its reply.
            if accepted {
                self.hub.text_refresh = None;
                self.links[0].pending = None;
                self.links[0].pending_since_ms = None;
                self.hub.page_open = true;
                self.hub.live.menu = None;
                self.hub.heartbeat_due = now.saturating_add(HEARTBEAT_MS);
                self.expire_notification(now)?;
                self.tick_hub(now)?;
            }
            return Ok(());
        }
        self.hub.text_refresh = None;
        let expected_cmd = match response_field {
            4 => 1,
            6 => 4,
            8 => 8,
            10 => 6,
            12 => 10,
            19 => 16,
            23 => 20,
            _ => return Ok(()),
        };
        let code = if let Some(raw) = get_bytes(&fields, response_field) {
            // The firmware encodes successful startup as field 4 with an
            // empty body. Protobuf omits its zero-valued status. The envelope,
            // command, and correlation ID are still mandatory.
            Some(
                get_varint(&parse_fields(raw)?, if response_field == 6 { 8 } else { 1 })
                    .unwrap_or(0),
            )
        } else {
            None
        };
        self.links[0].pending = None;
        self.links[0].pending_since_ms = None;
        if self.hub.request.is_some() {
            self.hub.report.last_ack_field = Some(response_field);
            self.hub.report.last_ack_code = code;
        }
        if command != Some(expected_cmd) || code.is_none() || expected.is_some() && code != expected
        {
            let detail = if command != Some(expected_cmd) || code.is_none() {
                format!(
                    "malformed_ack: Unexpected EvenHub ACK command {command:?}, expected {expected_cmd} field {response_field}"
                )
            } else {
                format!(
                    "evenhub_rejected: EvenHub rejected field {response_field} with code {code:?}"
                )
            };
            self.links[0].snapshot.error = Some(detail.clone());
            self.hub.cancel(detail.clone());
            self.delivery.hub_failed();
            self.error = Some(detail);
            return Ok(());
        }
        self.hub.request = None;
        match response_field {
            4 | 8 => {
                if self.hub.active {
                    self.hub.report.events.push(
                        if self.hub.rebuilding {
                            "EVENHUB_IMAGE_REBUILT_PAGE"
                        } else {
                            "EVENHUB_IMAGE_PAGE_CREATED"
                        }
                        .into(),
                    );
                }
                self.hub.page_open = true;
                self.hub.live.menu = self.hub.sent_menu.take();
                self.delivery.observed_page(now);
                self.hub.heartbeat_due = now.saturating_add(HEARTBEAT_MS);
            }
            6 => {
                self.hub.sent += 1;
                self.hub.bytes += std::mem::take(&mut self.hub.in_flight_bytes);
                self.hub.active = self.hub.sent < self.hub.total;
                let report = &mut self.hub.report;
                report.status = if self.hub.active {
                    format!(
                        "Sending image {}/{} fragments",
                        self.hub.sent, self.hub.total
                    )
                } else if self.hub.rebuilding {
                    report.events.push("EVENHUB_IMAGE_REBUILT".into());
                    "Rebuild complete".into()
                } else {
                    report.events.push("EVENHUB_IMAGE_DISPLAYED".into());
                    format!("Image displayed ({} tiles)", report.tiles)
                };
                self.hub.due = now.saturating_add(160);
            }
            12 => {
                self.hub.page_open = false;
                self.hub.live.menu = None;
                // Until the page is gone, the firmware drops a create request without a reply.
                let gone = now.saturating_add(PAGE_EXIT_MS);
                self.hub.leaving_until = Some(gone);
                self.hub.due = gone;
            }
            _ => {}
        }
        self.expire_notification(now)?;
        self.tick_hub(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EffectKind, G2_NOTIFY, g2};
    fn session() -> CompanionSession {
        let app = CompanionSession::new();
        let mut s = app.inner.lock().unwrap();
        s.links[0].snapshot.phase = LinkPhase::Ready;
        s.links[0].snapshot.generation = 1;
        s.links[0].snapshot.mtu = 247;
        drop(s);
        app
    }
    fn action(app: &CompanionSession, name: &str) {
        app.perform_action(format!("action.glassapps.g2-even-hub-{name}"), "{}".into())
            .unwrap();
    }
    fn inbound(app: &CompanionSession, payload: Vec<u8>, now: i64) {
        for frame in g2::encode_frame(&payload, 0xe0, 0, 247, 12, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), frame, now)
                .unwrap()
        }
    }
    fn payloads(app: &CompanionSession) -> Vec<Vec<u8>> {
        let mut receiver = g2::G2Reassembler::default();
        app.drain_effects()
            .into_iter()
            .filter(|e| e.kind == EffectKind::Write)
            .filter_map(|e| {
                let message = receiver.feed(&e.data, None)?;
                assert!(message.crc_ok);
                assert_eq!(message.sid, 0xe0);
                Some(message.payload)
            })
            .collect()
    }
    fn packets(app: &CompanionSession) -> Vec<Value> {
        payloads(app)
            .iter()
            .map(|p| wire::parse_evenhub(p))
            .collect()
    }
    fn ack(app: &CompanionSession, magic: i64, command: i64, field: u32, code: i64, now: i64) {
        inbound(
            app,
            wire::evenhub_ack(command, magic, field, code, None).unwrap(),
            now,
        )
    }
    #[test]
    fn unexpected_or_negative_ack_is_terminal_and_late_success_is_ignored() {
        for (field, code, reason) in [(10, 8, "malformed_ack"), (4, 1, "evenhub_rejected")] {
            let app = session();
            app.perform_action(
                "action.console.g2-even-hub-show".into(),
                json!({"title":"Title","body":"Body"}).to_string(),
            )
            .unwrap();
            let sent = packets(&app);
            assert_eq!(sent.len(), 3);
            let magic = sent[0]["magic"].as_i64().unwrap();
            ack(&app, magic, 1, field, code, 0);
            ack(&app, magic, 1, 4, 0, 1);
            app.tick(15000).unwrap();
            let snapshot = app.snapshot();
            assert!(snapshot.hub_error.unwrap().contains(reason));
            assert!(snapshot.error.unwrap().contains(reason));
            assert!(!snapshot.hub_page_open);
            assert!(packets(&app).is_empty());
        }
    }
    #[test]
    fn a_text_page_replaces_one_the_glasses_still_show() {
        for id in [
            "action.console.g2-even-hub-show",
            "action.tools.send-text-to-glasses",
        ] {
            let app = session();
            app.perform_action(
                id.into(),
                json!({"title":"New title","body":"New body"}).to_string(),
            )
            .unwrap();
            let sent = packets(&app);
            let text: Vec<_> = sent[1..]
                .iter()
                .map(|p| (p["cmd"].as_i64(), p["containers"]["text"].to_string()))
                .collect();
            assert_eq!(text.len(), 2);
            assert!(text.iter().all(|(command, _)| *command == Some(5)));
            // The mounted page swallows the create request; only the text writes are answered.
            for update in &sent[1..] {
                assert!(!app.snapshot().hub_page_open);
                ack(&app, update["magic"].as_i64().unwrap(), 6, 10, 8, 1);
            }
            assert!(app.snapshot().hub_page_open);
            app.tick(1).unwrap();
            app.tick(20_000).unwrap();
            assert_eq!(app.snapshot().error, None);
            // A settled page leaves the link free for the next request.
            app.drain_effects();
            action(&app, "show-menu");
        }
    }
    #[test]
    fn a_new_page_waits_until_the_closed_one_has_left_the_glasses() {
        // Recorded from G2 firmware 2.5.1.12, 240 ms after it accepted the shutdown.
        const LEFT: [u8; 15] = [
            0x08, 0x02, 0x6a, 0x0b, 0x1a, 0x09, 0x08, 0x07, 0x20, 0x01, 0x28, 0x90, 0x4e, 0x30,
            0x03,
        ];
        for leaves in [true, false] {
            let app = session();
            action(&app, "show-menu");
            let first = packets(&app)[0]["magic"].as_i64().unwrap();
            ack(&app, first, 1, 4, 0, 0);
            action(&app, "show-menu");
            let close = packets(&app);
            assert_eq!(close[0]["cmd"], 9);
            ack(&app, close[0]["magic"].as_i64().unwrap(), 10, 12, 10, 100);
            app.tick(200).unwrap();
            assert!(packets(&app).is_empty(), "the glasses would drop this page");
            if leaves {
                inbound(&app, LEFT.to_vec(), 340);
            } else {
                app.tick(100 + PAGE_EXIT_MS).unwrap();
            }
            let created = packets(&app);
            assert_eq!(created.len(), 1);
            assert_eq!(created[0]["cmd"], 0);
            ack(&app, created[0]["magic"].as_i64().unwrap(), 1, 4, 0, 5000);
            let snapshot = app.snapshot();
            assert_eq!(snapshot.action.phase, crate::ActionPhase::Confirmed);
            assert_eq!((snapshot.hub_error, snapshot.hub_page_open), (None, true));
        }
    }
    #[test]
    fn a_text_page_replaces_a_menu_by_closing_it_first() {
        let app = session();
        action(&app, "show-menu");
        let menu = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, menu, 1, 4, 0, 0);
        app.perform_action(
            "action.console.g2-even-hub-show".into(),
            json!({"title":"Title","body":"Body"}).to_string(),
        )
        .unwrap();
        let close = packets(&app);
        assert_eq!(close.len(), 1);
        assert_eq!(close[0]["cmd"], 9);
        ack(&app, close[0]["magic"].as_i64().unwrap(), 10, 12, 10, 100);
        assert_eq!(app.snapshot().action.phase, crate::ActionPhase::Pending);
        app.tick(100 + PAGE_EXIT_MS).unwrap();
        let page = packets(&app);
        assert_eq!(page.len(), 3);
        assert_eq!(page[0]["cmd"], 0);
        ack(&app, page[0]["magic"].as_i64().unwrap(), 1, 4, 0, 4000);
        assert_eq!(app.snapshot().action.phase, crate::ActionPhase::Confirmed);
    }
    #[test]
    fn text_that_arrives_before_its_page_leaves_the_create_request_waiting() {
        let app = session();
        app.perform_action(
            "action.console.g2-even-hub-show".into(),
            json!({"title":"Title","body":"Body"}).to_string(),
        )
        .unwrap();
        let sent = packets(&app);
        for update in &sent[1..] {
            ack(&app, update["magic"].as_i64().unwrap(), 6, 10, 9, 1);
        }
        assert!(!app.snapshot().hub_page_open);
        assert_eq!(app.snapshot().hub_error, None);
        ack(&app, sent[0]["magic"].as_i64().unwrap(), 1, 4, 0, 2);
        assert!(app.snapshot().hub_page_open);
        assert_eq!(app.snapshot().error, None);
    }
    #[test]
    fn a_new_text_page_does_not_report_that_an_earlier_one_was_closed() {
        let app = session();
        let show = || {
            app.perform_action(
                "action.console.g2-even-hub-show".into(),
                json!({"title":"Title","body":"Body"}).to_string(),
            )
            .unwrap();
            let sent = packets(&app);
            ack(&app, sent[0]["magic"].as_i64().unwrap(), 1, 4, 0, 1);
        };
        show();
        let exit = [8, 2, 0x6a, 7, 0x1a, 5, 8, 7, 0x28, 0x90, 0x4e];
        for frame in g2::encode_frame(&exit, 0xe0, 0, 247, 1, 2, 1) {
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), frame, 2)
                .unwrap();
        }
        assert_eq!(
            app.snapshot().hub_error.as_deref(),
            Some("Glasses page system exit")
        );
        show();
        let snapshot = app.snapshot();
        assert_eq!(snapshot.action.phase, crate::ActionPhase::Confirmed);
        assert_eq!((snapshot.hub_error, snapshot.hub_page_open), (None, true));
    }
    #[test]
    fn motion_menu_and_events_follow_the_glasses() {
        let app = session();
        assert_eq!(app.hub_live_report(), HubLiveReport::default());
        app.perform_action(
            "action.glassapps.g2-even-hub-show-menu".into(),
            json!({"title":"Tools","items":["Notes","Translate"]}).to_string(),
        )
        .unwrap();
        assert_eq!(app.hub_live_report().menu, None);
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, magic, 1, 4, 0, 10);
        let live = app.hub_live_report();
        assert_eq!(
            live.menu,
            Some(HubMenu {
                title: "Tools".into(),
                items: vec!["Notes".into(), "Translate".into()],
            })
        );
        assert_eq!(
            live.last_event.as_deref(),
            Some("EvenHub ACK page create code=0")
        );
        inbound(&app, wire::evenhub_menu_item_click(2, 9), 11);
        assert_eq!(
            app.hub_live_report().last_event.as_deref(),
            Some("Menu item clicked itemId=2")
        );
        app.perform_action(
            "action.glassapps.g2-even-hub-set-imu".into(),
            json!({"enabled":true,"intervalMs":200}).to_string(),
        )
        .unwrap();
        assert!(!app.hub_live_report().motion_enabled);
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, magic, 20, 23, 1, 12);
        assert!(app.hub_live_report().motion_enabled);
        inbound(
            &app,
            wire::evenhub_sys_event(8, None, Some((0.5, -0.25, 1.0)), None, None, None, 9, None),
            1234,
        );
        let live = app.hub_live_report();
        assert_eq!(
            live.motion,
            Some(HubMotion {
                x: 0.5,
                y: -0.25,
                z: 1.0,
                at_ms: 1234,
            })
        );
        assert_eq!(live.last_event.as_deref(), Some("Input: IMU data"));
        inbound(
            &app,
            wire::evenhub_sys_event(7, None, None, None, None, None, 9, None),
            1300,
        );
        assert_eq!(app.hub_live_report().menu, None);
        app.disconnect(DeviceRole::G2Right).unwrap();
        let live = app.hub_live_report();
        assert!(!live.motion_enabled);
        assert_eq!(live.motion.unwrap().at_ms, 1234);
    }
    #[test]
    fn startup_zero_code_can_be_omitted_and_heartbeat_precedes_page_deadline() {
        let app = session();
        action(&app, "show-menu");
        let page = packets(&app);
        assert!(page[0]["containers"]["menu"].is_object());
        let magic = page[0]["magic"].as_u64().unwrap();
        inbound(&app, vec![8, 1, 16, magic as u8, 34, 0], 10);
        assert!(app.snapshot().hub_page_open);
        app.tick(2509).unwrap();
        assert!(packets(&app).is_empty());
        app.tick(2510).unwrap();
        assert_eq!(packets(&app)[0]["cmd"], 12);
        inbound(
            &app,
            wire::evenhub_menu_subitem_switch_request(5, 102, 2, 17),
            3000,
        );
        let reply = packets(&app);
        assert_eq!(reply[0]["cmd"], 23);
        assert_eq!(reply[0]["menu_sub_item_id"], 102);
        inbound(
            &app,
            wire::evenhub_sys_event(7, None, None, None, None, None, 4, None),
            3500,
        );
        app.tick(6000).unwrap();
        assert!(!app.snapshot().hub_page_open);
        assert!(packets(&app).is_empty());
    }
    #[test]
    fn page_and_fragment_acks_gate_writes_and_cancel_keeps_only_confirmed_progress() {
        let app = session();
        action(&app, "show-sample-image");
        let create = packets(&app);
        assert_eq!(create.len(), 1);
        assert_eq!(
            create[0]["containers"]["image"].as_array().unwrap().len(),
            4
        );
        let magic = create[0]["magic"].as_i64().unwrap();
        ack(&app, magic + 1, 1, 4, 0, 1);
        assert!(packets(&app).is_empty());
        ack(&app, magic, 1, 4, 0, 2);
        let first = packets(&app);
        assert_eq!(first[0]["image_raw"]["packet_size"], 4096);
        assert_eq!(app.snapshot().hub_fragments_sent, 0);
        ack(&app, first[0]["magic"].as_i64().unwrap(), 4, 6, 4, 4);
        app.tick(163).unwrap();
        assert!(packets(&app).is_empty());
        app.tick(164).unwrap();
        let next = packets(&app);
        assert_eq!(next[0]["image_raw"]["fragment_index"], 1);
        action(&app, "cancel-image");
        ack(&app, next[0]["magic"].as_i64().unwrap(), 4, 6, 4, 200);
        app.tick(400).unwrap();
        let progress = app.snapshot();
        assert_eq!(
            (
                progress.hub_fragments_sent,
                progress.hub_fragments_total,
                progress.hub_bytes_sent
            ),
            (1, 20, 4096)
        );
        assert!(!progress.hub_image_active);
        assert!(packets(&app).is_empty());
        action(&app, "rebuild-image");
        let rebuild = packets(&app);
        assert_eq!(rebuild[0]["cmd"], 7);
        app.tick(3010).unwrap();
        assert_eq!(packets(&app)[0]["cmd"], 12);
        ack(&app, rebuild[0]["magic"].as_i64().unwrap(), 8, 8, 6, 3200);
        assert_eq!(packets(&app)[0]["image_raw"]["fragment_index"], 0);
        app.disconnect(DeviceRole::G2Right).unwrap();
        app.tick(5000).unwrap();
        assert!(!app.snapshot().hub_image_active);
        assert!(packets(&app).is_empty());
    }

    #[test]
    fn sample_image_uses_independent_page_and_tile_sessions_and_resends_every_byte_on_rebuild() {
        let app = session();
        let tiles = image::page_tiles(&image::sample_pixels(576, 256).unwrap(), 576, 256).unwrap();
        let positions = tiles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                json!({
                    "id": 10+i, "name": format!("img{i}"), "x":t.x, "y":t.y,
                    "width":t.width, "height":t.height
                })
            })
            .collect::<Vec<_>>();
        let mut now = 0;
        for (round, command) in ["show-sample-image", "rebuild-image"].iter().enumerate() {
            action(&app, command);
            let page = payloads(&app);
            assert_eq!(page.len(), 1);
            let request = wire::parse_evenhub(&page[0]);
            if round == 0 {
                assert_eq!(
                    page[0],
                    wire::evenhub_create_image_page(
                        "Test image",
                        &json!(positions),
                        wire::PAGE_WIDGET_ID,
                        2,
                        1
                    )
                    .unwrap()
                );
                ack(&app, 1, 1, 4, 0, now);
            } else {
                assert_eq!(request["cmd"], 7);
                ack(&app, request["magic"].as_i64().unwrap(), 8, 8, 6, now);
            }
            let mut bytes = 0;
            let mut fragments = 0;
            for (i, tile) in tiles.iter().enumerate() {
                for (index, part) in tile.bmp.chunks(4096).enumerate() {
                    let messages = payloads(&app)
                        .into_iter()
                        .filter(|p| wire::parse_evenhub(p)["cmd"] != 12)
                        .collect::<Vec<_>>();
                    assert_eq!(messages.len(), 1);
                    let magic = wire::parse_evenhub(&messages[0])["magic"].as_i64().unwrap();
                    if fragments == 0 && round == 0 {
                        assert_eq!(magic, 2);
                    }
                    assert_eq!(
                        messages[0],
                        wire::evenhub_image_raw_data(
                            magic,
                            10 + i as i64,
                            &format!("img{i}"),
                            101 + (4 * round + i) as i64,
                            tile.bmp.len() as i64,
                            0,
                            index as i64,
                            part.len() as i64,
                            part
                        )
                    );
                    ack(&app, magic, 4, 6, 4, now);
                    fragments += 1;
                    bytes += part.len() as u64;
                    now += 160;
                    app.tick(now).unwrap();
                }
            }
            let snapshot = app.snapshot();
            let report = app.hub_image_report();
            assert!(snapshot.hub_page_open && !snapshot.hub_image_active);
            assert_eq!(
                (snapshot.hub_fragments_sent, snapshot.hub_bytes_sent),
                (fragments, bytes)
            );
            assert_eq!(fragments, 20);
            assert_eq!((report.title.as_str(), report.tiles), ("Test image", 4));
            assert_eq!(
                (report.last_ack_field, report.last_ack_code),
                (Some(6), Some(4))
            );
            assert_eq!(
                report
                    .events
                    .iter()
                    .filter(|v| *v == "EVENHUB_IMAGE_TILE")
                    .count(),
                4
            );
            assert_eq!(
                report.events.last().unwrap(),
                ["EVENHUB_IMAGE_DISPLAYED", "EVENHUB_IMAGE_REBUILT"][round]
            );
            assert_eq!(
                report.status,
                ["Image displayed (4 tiles)", "Rebuild complete"][round]
            );
            assert!(snapshot.hub_error.is_none());
        }
    }

    #[test]
    fn image_timeout_retries_once_and_rejection_records_the_failed_container() {
        let app = session();
        assert!(
            app.perform_action(
                "action.glassapps.g2-even-hub-rebuild-image".into(),
                "{}".into()
            )
            .is_err()
        );
        let report = app.hub_image_report();
        assert_eq!(report.status, "No image page to rebuild");
        assert_eq!(report.events, ["EVENHUB_REBUILD_SKIPPED"]);
        assert!(packets(&app).is_empty());
        action(&app, "show-sample-image");
        let first = payloads(&app);
        assert_eq!(first.len(), 1);
        app.tick(0).unwrap();
        for now in [1399, 1400, 1459] {
            app.tick(now).unwrap();
            assert!(packets(&app).is_empty());
        }
        app.tick(1460).unwrap();
        assert_eq!(payloads(&app), first);
        app.tick(2860).unwrap();
        ack(&app, 1, 1, 4, 0, 2861);
        app.tick(10001).unwrap();
        assert!(packets(&app).is_empty());
        let report = app.hub_image_report();
        assert_eq!(report.status, "Page creation failed");
        assert_eq!(
            report.events,
            [
                "EVENHUB_ACK_TIMEOUT",
                "EVENHUB_ACK_TIMEOUT",
                "EVENHUB_IMAGE_PAGE_FAILED"
            ]
        );
        assert!(!app.snapshot().hub_page_open);
        let app = session();
        action(&app, "show-sample-image");
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, magic, 1, 4, 0, 1);
        let m = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, m, 4, 6, 5, 2);
        ack(&app, m, 4, 6, 4, 3);
        app.tick(1800).unwrap();
        assert!(packets(&app).is_empty());
        let report = app.hub_image_report();
        assert_eq!(report.status, "Image send failed (container=10 frag=0)");
        assert_eq!(
            report.events.last().unwrap(),
            "EVENHUB_IMAGE_FRAGMENT_FAILED"
        );
        assert_eq!(report.last_ack_code, Some(5));
        assert_eq!(app.snapshot().hub_bytes_sent, 0);
        assert!(!app.snapshot().hub_image_active);
    }

    #[test]
    fn rebuild_heartbeats_while_waiting_for_field_eight() {
        let app = session();
        action(&app, "show-sample-image");
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, magic, 1, 4, 0, 0);
        for index in 0..20 {
            let packet = packets(&app)
                .into_iter()
                .find(|p| p["image_raw"].is_object())
                .unwrap();
            ack(
                &app,
                packet["magic"].as_i64().unwrap(),
                4,
                6,
                4,
                index * 160,
            );
            app.tick((index + 1) * 160).unwrap();
        }
        assert_eq!(app.snapshot().hub_fragments_sent, 20);
        action(&app, "rebuild-image");
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        app.tick(5060).unwrap();
        assert_eq!(packets(&app)[0]["cmd"], 12);
        assert_eq!(app.snapshot().hub_fragments_sent, 0);
        ack(&app, magic, 8, 8, wire::evenhub_success_code(8), 5061);
        assert!(packets(&app)[0]["image_raw"].is_object());
        assert!(app.snapshot().hub_error.is_none());
    }

    #[test]
    fn dispose_stops_heartbeats_and_rejects_late_events_and_commands() {
        let app = session();
        action(&app, "show-menu");
        let magic = packets(&app)[0]["magic"].as_i64().unwrap();
        ack(&app, magic, 1, 4, 0, 0);
        app.shutdown();
        app.shutdown();
        assert!(app.tick(5000).is_err());
        assert!(
            app.perform_action("action.glassapps.g2-even-hub-show-menu".into(), "{}".into())
                .is_err()
        );
        assert!(
            app.receive_notification(DeviceRole::G2Right, 1, G2_NOTIFY.into(), vec![0xff], 6000)
                .is_err()
        );
        assert!(packets(&app).is_empty());
        assert!(!app.snapshot().hub_page_open);
    }
}
