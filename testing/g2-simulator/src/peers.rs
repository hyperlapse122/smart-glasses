//! Synthetic GATT peers for session tests. Each peer owns its link and device settings.

use even_protocol::{
    g2::{frame as g2, services},
    gatt::{
        ATT_HEADER_BYTES, PeerId, resolve_peer_characteristic,
        uuid::{
            G2_CONTROL_NOTIFY, G2_CONTROL_WRITE, G2_FILE_NOTIFY, G2_RENDER_NOTIFY, R1_MAIN_NOTIFY,
            R1_MAIN_WRITE,
        },
    },
    mobile::DeviceTime,
    proto::fields::{Reader, Scalar, Writer},
    r1::frame as r1,
};
use std::fmt;

pub const MTU: u16 = 247;
pub const UNIX_SECONDS: u32 = 1_781_900_000;
pub const OFFSET_MINUTES: i32 = 540;

const DEVICE_CONFIG: u8 = 0x80;
const SETTINGS: u8 = 9;
const G2_VERSION: &str = "2.5.0.14";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerError {
    StaleGeneration,
    UnexpectedOperation,
    WrongRoute,
    WrongDirection,
    InvalidLength,
    InvalidCrc,
    InvalidMessage,
    DuplicateRequest,
    Unsupported,
}

impl fmt::Display for PeerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::StaleGeneration => "stale generation",
            Self::UnexpectedOperation => "operation out of order",
            Self::WrongRoute => "wrong GATT characteristic or write mode",
            Self::WrongDirection => "unexpected frame direction or flags",
            Self::InvalidLength => "invalid frame length",
            Self::InvalidCrc => "invalid G2 checksum",
            Self::InvalidMessage => "malformed wire message",
            Self::DuplicateRequest => "duplicate request",
            Self::Unsupported => "unsupported command or value",
        })
    }
}

impl std::error::Error for PeerError {}

#[derive(Debug)]
pub struct Reply {
    pub peer: PeerId,
    pub characteristic: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Subscribe(usize),
    Authenticate,
    SetRole,
    SyncTime,
    ReadSettings,
    Ready,
}

struct Link {
    phase: Phase,
    last_request: Option<u16>,
}

impl Link {
    fn check_request(&self, id: u16) -> Result<(), PeerError> {
        if self.last_request == Some(id) {
            return Err(PeerError::DuplicateRequest);
        }
        Ok(())
    }
}

struct Settings {
    brightness: i64,
    silent: bool,
    wear: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            brightness: 50,
            silent: false,
            wear: false,
        }
    }
}

pub struct Peer {
    id: PeerId,
    generation: u64,
    link: Option<Link>,
    settings: Settings,
}

impl Peer {
    pub fn new(id: PeerId) -> Self {
        Self {
            id,
            generation: 0,
            link: None,
            settings: Settings::default(),
        }
    }

    pub fn active_generation(&self) -> Option<u64> {
        self.link.as_ref().map(|_| self.generation)
    }

    /// The control characteristic is the first subscription on each link.
    pub fn notification_generation(&self) -> Option<u64> {
        self.link
            .as_ref()
            .filter(|link| link.phase != Phase::Subscribe(0))
            .map(|_| self.generation)
    }

    pub fn connect(&mut self, generation: u64) -> Result<(), PeerError> {
        if generation <= self.generation {
            return Err(PeerError::StaleGeneration);
        }
        if self.link.is_some() {
            return Err(PeerError::UnexpectedOperation);
        }
        self.generation = generation;
        self.link = Some(Link {
            phase: Phase::Subscribe(0),
            last_request: None,
        });
        Ok(())
    }

    pub fn disconnect(&mut self, generation: u64) -> Result<(), PeerError> {
        let current = self.link.is_some() && generation == self.generation;
        let cancelled_before_connect = self.link.is_none() && generation > self.generation;
        if !current && !cancelled_before_connect {
            return Err(if generation > self.generation {
                PeerError::UnexpectedOperation
            } else {
                PeerError::StaleGeneration
            });
        }
        self.generation = generation;
        self.link = None;
        Ok(())
    }

    pub fn subscribe(&mut self, generation: u64, characteristic: &str) -> Result<(), PeerError> {
        let notifications = match self.id {
            PeerId::G2R => &[G2_CONTROL_NOTIFY, G2_FILE_NOTIFY][..],
            PeerId::G2L => &[G2_CONTROL_NOTIFY, G2_RENDER_NOTIFY][..],
            PeerId::R1 => &[R1_MAIN_NOTIFY][..],
        };
        let ready = if self.id == PeerId::G2L {
            Phase::Ready
        } else {
            Phase::Authenticate
        };
        let link = self
            .link
            .as_mut()
            .filter(|_| generation == self.generation)
            .ok_or(PeerError::StaleGeneration)?;
        let Phase::Subscribe(step) = link.phase else {
            return Err(PeerError::UnexpectedOperation);
        };
        if !characteristic.eq_ignore_ascii_case(notifications[step]) {
            return Err(PeerError::WrongRoute);
        }
        link.phase = if step + 1 == notifications.len() {
            ready
        } else {
            Phase::Subscribe(step + 1)
        };
        Ok(())
    }

    pub fn write(
        &mut self,
        generation: u64,
        characteristic: &str,
        with_response: bool,
        bytes: &[u8],
    ) -> Result<Vec<Reply>, PeerError> {
        let id = self.id;
        let expected = if id == PeerId::R1 {
            R1_MAIN_WRITE
        } else {
            G2_CONTROL_WRITE
        };
        let link = self
            .link
            .as_mut()
            .filter(|_| generation == self.generation)
            .ok_or(PeerError::StaleGeneration)?;
        let route = resolve_peer_characteristic(id, characteristic).ok_or(PeerError::WrongRoute)?;
        if route.characteristic.uuid != expected
            || !route
                .characteristic
                .properties
                .supports_write(with_response)
        {
            return Err(PeerError::WrongRoute);
        }
        if bytes.is_empty() || bytes.len() > usize::from(MTU) - ATT_HEADER_BYTES as usize {
            return Err(PeerError::InvalidLength);
        }
        if matches!(link.phase, Phase::Subscribe(_)) {
            return Err(PeerError::UnexpectedOperation);
        }
        if id == PeerId::R1 {
            return ring_reply(link, bytes);
        }
        glasses_reply(id, link, &mut self.settings, bytes)
    }
}

fn ring_reply(link: &mut Link, bytes: &[u8]) -> Result<Vec<Reply>, PeerError> {
    let frame = r1::decode_frame_struct(bytes, Some("firmware"), true, true)
        .map_err(|_| PeerError::InvalidMessage)?;
    if frame.ack() {
        return Err(PeerError::WrongDirection);
    }
    if (frame.module, frame.cmd) != (1, 0) {
        return Err(PeerError::Unsupported);
    }
    link.check_request(frame.serial)?;
    let next = match (link.phase, frame.sub) {
        (Phase::Authenticate, 8) => {
            if frame.status != 0 || frame.payload != [1] {
                return Err(PeerError::InvalidMessage);
            }
            Phase::SyncTime
        }
        (Phase::SyncTime | Phase::Ready, 5) => {
            let clock = DeviceTime {
                unix_sec: UNIX_SECONDS,
                timezone_hours: (OFFSET_MINUTES / 60) as i16,
            };
            if frame.status != 2 || frame.payload != clock.r1_payload() {
                return Err(PeerError::InvalidMessage);
            }
            Phase::Ready
        }
        (Phase::Authenticate | Phase::SyncTime, 5 | 8) => {
            return Err(PeerError::UnexpectedOperation);
        }
        _ => return Err(PeerError::Unsupported),
    };
    let notification = |bytes| Reply {
        peer: PeerId::R1,
        characteristic: R1_MAIN_NOTIFY,
        bytes,
    };
    let body: &[u8] = if frame.sub == 8 { &[0] } else { &[] };
    let ack =
        r1::encode_ack(&frame, body, 0, "firmware", None).map_err(|_| PeerError::InvalidMessage)?;
    let mut replies = vec![notification(ack)];
    if frame.sub == 8 {
        // Pair status uses a device-owned serial, independent of the request.
        let status = r1::encode_notification(1, 0, 8, &[0], 0, 2, "firmware")
            .map_err(|_| PeerError::InvalidMessage)?;
        replies.push(notification(status));
    }
    link.phase = next;
    link.last_request = Some(frame.serial);
    Ok(replies)
}

fn glasses_reply(
    peer: PeerId,
    link: &mut Link,
    settings: &mut Settings,
    bytes: &[u8],
) -> Result<Vec<Reply>, PeerError> {
    let frame = g2::parse_frame(bytes).map_err(|_| PeerError::InvalidMessage)?;
    if bytes.len() != g2::HEADER_SIZE + usize::from(frame.packet_len) || frame.payload.is_empty() {
        return Err(PeerError::InvalidLength);
    }
    if frame.total != 1 {
        return Err(PeerError::Unsupported);
    }
    let flags = if peer == PeerId::G2R {
        g2::FLAG_SYNC_BOTH
    } else {
        0
    };
    if (frame.src, frame.dest, frame.flags) != (g2::PHONE_SOURCE, g2::PHONE_DEST, flags) {
        return Err(PeerError::WrongDirection);
    }
    if frame.crc != Some(g2::crc16(&frame.payload)) {
        return Err(PeerError::InvalidCrc);
    }
    let request = Envelope::parse(frame.sid, &frame.payload)?;
    let id = u16::from_be_bytes([frame.sync_id, request.magic]);
    link.check_request(id)?;
    let magic = i64::from(request.magic);
    let ack = |field| services::build_devcfg(request.command, magic, Some(field), Some(&[]));
    let (next, payload) = match (peer, link.phase, frame.sid, request.command) {
        (PeerId::G2R, Phase::Authenticate, DEVICE_CONFIG, 4) => {
            check_ints(&request.body, &[(1, 1), (2, 4)])?;
            (Phase::SetRole, ack(3))
        }
        (PeerId::G2R, Phase::SetRole, DEVICE_CONFIG, 5) => {
            check_ints(&request.body, &[(1, 1)])?;
            (Phase::SyncTime, ack(4))
        }
        (PeerId::G2R, Phase::SyncTime, DEVICE_CONFIG, 128) => {
            let timestamp = i64::from(UNIX_SECONDS);
            let timezone = i64::from(OFFSET_MINUTES / 15);
            check_ints(&request.body, &[(1, timestamp), (2, timezone)])?;
            (Phase::ReadSettings, ack(128))
        }
        (PeerId::G2R, Phase::ReadSettings | Phase::Ready, SETTINGS, 2) => {
            check_ints(&request.body, &[(1, 1)])?;
            (
                Phase::Ready,
                setting_report(magic, settings, link.phase == Phase::ReadSettings),
            )
        }
        (PeerId::G2R, Phase::Ready, SETTINGS, 1) => (
            Phase::Ready,
            services::g2setting_set_info(magic, Some(&settings.apply(&request.body)?)),
        ),
        (_, Phase::Ready, DEVICE_CONFIG, 14) => {
            if peer == PeerId::G2L {
                check_ints(&request.body, &[(1, 0)])?;
            } else {
                check_ints(&request.body, &[])?;
            }
            (Phase::Ready, ack(13))
        }
        (PeerId::G2R, Phase::Ready, _, _) => return Err(PeerError::Unsupported),
        (PeerId::G2R, _, _, _) => return Err(PeerError::UnexpectedOperation),
        _ => return Err(PeerError::Unsupported),
    };
    let reply = |peer, flags, payload: &[u8]| {
        let bytes = g2::encode_single(
            payload,
            frame.sid,
            flags,
            MTU.into(),
            frame.sync_id,
            g2::GLASSES_SOURCE,
            g2::GLASSES_DEST,
        )
        .map_err(|_| PeerError::InvalidMessage)?;
        Ok::<_, PeerError>(Reply {
            peer,
            characteristic: G2_CONTROL_NOTIFY,
            bytes,
        })
    };
    let mut replies = Vec::new();
    if peer == PeerId::G2R && frame.sid == DEVICE_CONFIG && matches!(request.command, 4 | 14) {
        replies.push(reply(PeerId::G2L, 0, &payload)?);
    }
    replies.push(reply(peer, 0, &payload)?);
    if next == Phase::ReadSettings {
        let status = services::build_devcfg(4, i64::from(frame.sync_id), Some(3), Some(&[8, 1]));
        replies.push(reply(PeerId::G2R, g2::FLAG_NOTIFY, &status)?);
        replies.push(reply(PeerId::G2L, g2::FLAG_NOTIFY, &status)?);
    }
    link.phase = next;
    link.last_request = Some(id);
    Ok(replies)
}

struct Envelope {
    command: i64,
    magic: u8,
    body: Vec<u8>,
}

impl Envelope {
    fn parse(service: u8, payload: &[u8]) -> Result<Self, PeerError> {
        let fields = read_fields(payload)?;
        let command = fields.int(1).ok_or(PeerError::InvalidMessage)?;
        let magic = fields
            .int(2)
            .and_then(|id| u8::try_from(id).ok())
            .filter(|&id| id != 0)
            .ok_or(PeerError::InvalidMessage)?;
        let field = match (service, command) {
            (DEVICE_CONFIG, 4) | (SETTINGS, 1) => 3,
            (DEVICE_CONFIG, 5) | (SETTINGS, 2) => 4,
            (DEVICE_CONFIG, 14) => 13,
            (DEVICE_CONFIG, 128) => 128,
            _ => return Err(PeerError::Unsupported),
        };
        if fields.len() != 3 {
            return Err(PeerError::InvalidMessage);
        }
        let body = fields
            .bytes(field)
            .ok_or(PeerError::InvalidMessage)?
            .to_vec();
        Ok(Self {
            command,
            magic,
            body,
        })
    }
}

fn read_fields(bytes: &[u8]) -> Result<Reader, PeerError> {
    let fields = Reader::new(bytes);
    if fields.consumed == bytes.len() {
        Ok(fields)
    } else {
        Err(PeerError::InvalidMessage)
    }
}

fn check_ints(bytes: &[u8], expected: &[(u32, i64)]) -> Result<(), PeerError> {
    let fields = read_fields(bytes)?;
    if fields.len() == expected.len() && expected.iter().all(|&(tag, n)| fields.int(tag) == Some(n))
    {
        Ok(())
    } else {
        Err(PeerError::InvalidMessage)
    }
}

fn put(writer: &mut Writer, tag: u32, value: Scalar<'_>) {
    writer
        .put(tag, value, true)
        .expect("fixture field tag is valid");
}

fn setting_report(magic: i64, settings: &Settings, setup: bool) -> Vec<u8> {
    let mut body = Writer::default();
    put(&mut body, 1, Scalar::Int(1));
    put(&mut body, 2, Scalar::Int(settings.brightness));
    put(&mut body, 3, Scalar::Int(6));
    put(&mut body, 4, Scalar::Int(1));
    put(&mut body, 5, Scalar::Text(G2_VERSION));
    put(&mut body, 6, Scalar::Text(G2_VERSION));
    put(&mut body, 7, Scalar::Bool(true));
    put(&mut body, 8, Scalar::Int(30));
    if settings.wear {
        put(&mut body, 10, Scalar::Bool(true));
    }
    if setup && !settings.silent {
        put(&mut body, 11, Scalar::Int(1));
    }
    put(&mut body, 12, Scalar::Int(84));
    if settings.silent {
        put(&mut body, 14, Scalar::Bool(true));
    }
    put(&mut body, 18, Scalar::Bool(true));
    let mut envelope = Writer::default();
    put(&mut envelope, 1, Scalar::Int(2));
    put(&mut envelope, 2, Scalar::Int(magic));
    put(&mut envelope, 4, Scalar::Bytes(&body.finish()));
    envelope.finish()
}

impl Settings {
    fn apply(&mut self, bytes: &[u8]) -> Result<Vec<u8>, PeerError> {
        let info = read_fields(bytes)?;
        if info.len() != 1 {
            return Err(PeerError::InvalidMessage);
        }
        let tag = [1, 5, 6]
            .into_iter()
            .find(|&tag| info.bytes(tag).is_some())
            .ok_or(PeerError::Unsupported)?;
        let fields = read_fields(info.bytes(tag).unwrap())?;
        let mut body = Writer::default();
        if tag == 1 {
            let level = fields.int(2).ok_or(PeerError::InvalidMessage)?;
            match (fields.len(), fields.int(1)) {
                (2, Some(1)) if (2..=100).contains(&level) => {}
                _ => return Err(PeerError::Unsupported),
            }
            // The immediate echo keeps the request. A later read returns an even level.
            self.brightness = level / 2 * 2;
            put(&mut body, 2, Scalar::Int(level));
        } else {
            let enabled = match (fields.len(), fields.int(1)) {
                (1, Some(0)) => false,
                (1, Some(1)) => true,
                _ => return Err(PeerError::InvalidMessage),
            };
            if tag == 5 {
                self.wear = enabled;
            } else {
                self.silent = enabled;
            }
            // The response uses protobuf defaults for disabled switches.
            if enabled {
                put(&mut body, 1, Scalar::Bool(enabled));
            }
        }
        let mut info = Writer::default();
        put(&mut info, tag, Scalar::Bytes(&body.finish()));
        Ok(info.finish())
    }
}
