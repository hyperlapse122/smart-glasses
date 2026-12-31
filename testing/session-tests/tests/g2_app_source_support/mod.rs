use even_protocol::{
    g2::frame,
    proto::fields::{Reader, Scalar, Writer},
};
use even_sdk::{CompanionSession, DeviceRole, EffectKind, LinkPhase, SdkError};
use serde_json::Value;

pub const RIGHT: DeviceRole = DeviceRole::G2Right;
const NOTIFY: &str = "00002760-08c2-11e1-9073-0e8ac72e5402";

pub struct Session {
    pub app: CompanionSession,
    pub generation: u64,
}

impl Session {
    pub fn ready() -> Self {
        let app = CompanionSession::new();
        app.set_clock(1_797_563_045, 540).unwrap();
        app.connect(RIGHT, "peer".into()).unwrap();
        let generation = app.drain_effects()[0].generation;
        app.report_connected(RIGHT, generation, 247).unwrap();
        app.report_subscribed(RIGHT, generation, None).unwrap();
        app.report_subscribed(RIGHT, generation, None).unwrap();
        let session = Self { app, generation };
        for (index, (sid, command, field, payload)) in [
            (0x80, 4, 3, &[][..]),
            (0x80, 5, 4, &[][..]),
            (0x80, 128, 128, &[][..]),
            (0x09, 2, 4, &[8, 1][..]),
        ]
        .into_iter()
        .enumerate()
        {
            let packets = session.writes(sid);
            assert_eq!(commands(&packets), [command]);
            let magic = Reader::new(&packets[0]).int(2).unwrap();
            session.inbound(
                sid,
                package(command, magic, field, payload),
                index as i64 + 1,
            );
        }
        assert_eq!(session.app.snapshot().links[0].phase, LinkPhase::Ready);
        session
    }

    pub fn act(&self, action: &str, params: Value) -> Result<(), SdkError> {
        self.app
            .perform_action(format!("action.glassapps.g2-{action}"), params.to_string())
    }

    pub fn send(&self, action: &str, params: Value) {
        self.act(action, params).unwrap();
    }

    pub fn inbound(&self, sid: u8, payload: Vec<u8>, now: i64) {
        for packet in frame::encode_frame(&payload, sid, 0, 247, now as u8, 2, 1) {
            self.app
                .receive_notification(RIGHT, self.generation, NOTIFY.into(), packet, now)
                .unwrap();
        }
    }

    pub fn writes(&self, sid: u8) -> Vec<Vec<u8>> {
        let mut reassembler = frame::G2Reassembler::default();
        self.app
            .drain_effects()
            .into_iter()
            .filter(|effect| effect.kind == EffectKind::Write)
            .filter_map(|effect| {
                let message = reassembler.feed(&effect.data, None);
                self.app
                    .report_effect_result(effect.effect_id, self.generation, None)
                    .unwrap();
                message
            })
            .filter(|message| message.sid == sid)
            .map(|message| {
                assert!(message.crc_ok);
                message.payload
            })
            .collect()
    }
}

pub fn commands(packets: &[Vec<u8>]) -> Vec<i64> {
    packets
        .iter()
        .map(|packet| Reader::new(packet).int(1).unwrap_or_default())
        .collect()
}

pub fn body(packet: &[u8], field: u32) -> Reader {
    Reader::new(packet)
        .message(field)
        .unwrap_or_else(|| panic!("missing message field {field} in {packet:02x?}"))
}

pub fn package(command: i64, magic: i64, field: u32, payload: &[u8]) -> Vec<u8> {
    let mut writer = Writer::default();
    writer
        .put(1, Scalar::Int(command), true)
        .unwrap()
        .put(2, Scalar::Int(magic), true)
        .unwrap()
        .put(field, Scalar::Bytes(payload), true)
        .unwrap();
    writer.finish()
}
