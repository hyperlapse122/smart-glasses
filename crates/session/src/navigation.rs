//! The original six-step demo route. Its commands are write-only.
//! The glasses receive transport changes through basic info, not a request frame.
use crate::{
    DeviceRole, LinkPhase, Result, SdkError, State, get_bytes, get_varint, navigation_favorites,
    package, package_empty, parse_fields, put_bytes, put_int, required_text, required_u64,
};
use serde_json::Value;

#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NavigationSnapshot {
    pub active: bool,
    pub arrived: bool,
    pub destination: String,
    pub instruction: String,
    pub ticks: u8,
    pub method: u8,
    pub compass: Option<u32>,
    pub remaining_meters: u32,
}
impl Default for NavigationSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            arrived: false,
            destination: String::new(),
            instruction: String::new(),
            ticks: 0,
            method: 1,
            compass: None,
            remaining_meters: 0,
        }
    }
}
#[derive(Debug, Default)]
pub(super) struct Navigation {
    pub(super) view: NavigationSnapshot,
    next: i64,
    restart: Option<NavigationSnapshot>,
}

impl State {
    fn nav_command(&mut self, cmd: u64) -> Result<()> {
        let magic = self.next_magic()?;
        self.write_g2(DeviceRole::G2Right, 8, package_empty(cmd, magic), true)
    }
    fn nav_info(&mut self, method: u8) -> Result<()> {
        let tick = self.nav.view.ticks;
        let mut body = vec![];
        put_int(&mut body, 1, u64::from(tick % 3 + 1));
        put_bytes(&mut body, 2, b"20m");
        put_bytes(
            &mut body,
            3,
            format!("{} direction", self.nav.view.destination).as_bytes(),
        );
        put_bytes(&mut body, 4, b"2 min");
        put_bytes(
            &mut body,
            5,
            format!("{}m", self.nav.view.remaining_meters).as_bytes(),
        );
        put_bytes(&mut body, 6, b"12:30");
        put_bytes(&mut body, 7, b"1.2m/s");
        put_int(&mut body, 8, method.into());
        put_int(&mut body, 10, tick.into());
        let magic = self.next_magic()?;
        self.write_g2(DeviceRole::G2Right, 8, package(7, magic, 5, &body), true)
    }
    fn start_route(&mut self, view: NavigationSnapshot, now: i64) -> Result<()> {
        self.nav_command(5)?;
        let magic = self.next_magic()?;
        let favorites = navigation_favorites(&view.destination);
        self.write_g2(
            DeviceRole::G2Right,
            8,
            package(2, magic, 4, &favorites),
            true,
        )?;
        self.nav = Navigation {
            view,
            next: now.saturating_add(2000),
            restart: None,
        };
        Ok(())
    }
    pub(super) fn navigation_action(&mut self, id: &str, p: &Value) -> Result<()> {
        let key = id
            .strip_prefix("action.glassapps.g2-navigation-")
            .unwrap_or("");
        if key == "switch-transport" {
            let method = required_u64(p, "method", 255)? as u8;
            if self.nav.view.active {
                self.nav_info(method)?;
            }
            self.nav.view.method = method;
            if let Some(route) = self.nav.restart.as_mut() {
                route.method = method;
            }
            return Ok(());
        }
        if self.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "Navigation requires a ready right lens".into(),
            });
        }
        let now = self.now_clock.unwrap_or_default();
        match key {
            "start" => {
                let dest = required_text(p, "destination")?.trim();
                let dest = if dest.is_empty() {
                    "Seoul Station"
                } else {
                    dest
                };
                let method = if p.get("transportMode").is_some() {
                    required_u64(p, "transportMode", 255)? as u8
                } else {
                    self.nav.view.method
                };
                let view = NavigationSnapshot {
                    active: true,
                    method,
                    destination: dest.to_string(),
                    instruction: p["instruction"]
                        .as_str()
                        .unwrap_or("Go straight, then turn right")
                        .to_string(),
                    remaining_meters: 120,
                    ..Default::default()
                };
                if self.nav.view.arrived && now < self.nav.next {
                    self.nav.restart = Some(view);
                    return Ok(());
                }
                self.start_route(view, now)
            }
            "recalc" => self.nav_command(10),
            "stop" | "arrive" => {
                let arrive = key == "arrive";
                self.nav_command(if arrive { 11 } else { 12 })?;
                self.nav.restart = None;
                self.nav.view.active = false;
                self.nav.view.arrived = arrive;
                self.nav.next = now.saturating_add(5000);
                if arrive {
                    self.nav.view.remaining_meters = 0;
                }
                Ok(())
            }
            _ => Err(SdkError::UnsupportedAction { action: id.into() }),
        }
    }
    pub(super) fn navigation_deadline(&self) -> Option<i64> {
        (self.nav.restart.is_some() || self.nav.view.active).then_some(self.nav.next)
    }
    pub(super) fn navigation_tick(&mut self, now: i64) -> Result<()> {
        if self.links[0].snapshot.phase != LinkPhase::Ready || now < self.nav.next {
            return Ok(());
        }
        if let Some(start) = self.nav.restart.take() {
            return self.start_route(start, now);
        }
        if !self.nav.view.active {
            return Ok(());
        }
        let view = &mut self.nav.view;
        view.ticks += 1;
        view.remaining_meters = 120 - u32::from(view.ticks) * 20;
        self.nav.next = now.saturating_add(2000);
        let arrived = view.ticks == 6;
        let method = view.method;
        if arrived {
            view.arrived = true;
            view.active = false;
            self.nav.next = now.saturating_add(5000);
        }
        self.nav_info(method)?;
        self.nav_command(0)?;
        if arrived {
            self.nav_command(11)?;
        }
        Ok(())
    }
    pub(super) fn navigation_inbound(&mut self, payload: &[u8], now: i64) -> Result<()> {
        let fields = parse_fields(payload)?;
        let value = |tag| -> Result<Option<u64>> {
            let Some(data) = get_bytes(&fields, tag) else {
                return Ok(None);
            };
            Ok(get_varint(&parse_fields(data)?, 1))
        };
        match get_varint(&fields, 1) {
            Some(15) => self.nav.view.compass = value(10)?.and_then(|v| v.try_into().ok()),
            Some(13) => {
                self.nav.view.active = false;
                self.nav.view.arrived = false;
                if let Some(start) = self.nav.restart.take() {
                    self.start_route(start, now)?;
                }
            }
            Some(18) => {
                if let Some(method) = value(11)?.and_then(|m| u8::try_from(m).ok()) {
                    self.nav.view.method = method;
                    let magic = self.next_magic()?;
                    self.write_g2(
                        DeviceRole::G2Right,
                        8,
                        package(19, magic, 12, &[8, 1]),
                        true,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
