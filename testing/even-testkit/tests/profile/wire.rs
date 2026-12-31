use super::{Frame, Role, check_pair};
use even_protocol::{g2::frame, mobile::DeviceTime, proto::fields::Reader, r1::frame as ring};

#[derive(Default)]
pub struct Traffic {
    settings: Vec<Frame>,
    setup: Vec<Frame>,
    ring: Vec<Frame>,
    pair_status: usize,
    left_auth: Vec<Frame>,
    pub(super) authorized: [bool; 2],
    heartbeats: Vec<(Role, Frame)>,
}

impl Traffic {
    pub fn record(&mut self, role: Role, reply: bool, bytes: &[u8]) {
        if role == Role::R1 {
            let packet = ring::decode_frame_struct(bytes, Some("firmware"), true, true).unwrap();
            if (packet.module, packet.cmd) == (1, 0) && matches!(packet.sub, 5 | 8) {
                if reply && packet.sub == 8 && packet.status == 2 {
                    assert_eq!(packet.payload, [0], "R1 pair status");
                    self.pair_status += 1;
                    return;
                }
                let status = match (reply, packet.sub) {
                    (true, _) => 3,
                    (false, 8) => 0,
                    _ => 2,
                };
                assert_eq!(packet.status, status, "R1 direction and status");
                self.ring.push(Frame {
                    command: packet.sub.into(),
                    reply,
                    magic: packet.serial.into(),
                    body: packet.payload,
                });
            }
            return;
        }
        let packet = frame::parse_frame(bytes).unwrap();
        if !matches!(packet.sid, 9 | 128) {
            return;
        }
        let fields = Reader::new(&packet.payload);
        let command = fields.int(1).unwrap();
        let tag = match (packet.sid, command) {
            (9, 1) | (128, 4) => 3,
            (9, 2) | (128, 5) => 4,
            (9, 3) if reply && packet.flags == frame::FLAG_NOTIFY => 5,
            (128, 128) => 128,
            (128, 14) => 13,
            (9, _) => panic!("unexpected settings command {command}"),
            _ => return,
        };
        let route = if reply {
            (frame::GLASSES_SOURCE, frame::GLASSES_DEST)
        } else {
            (frame::PHONE_SOURCE, frame::PHONE_DEST)
        };
        assert_eq!((packet.src, packet.dest), route, "G2 frame direction");
        assert_eq!(packet.total, 1);
        assert_eq!(
            frame::HEADER_SIZE + usize::from(packet.packet_len),
            bytes.len()
        );
        assert_eq!(packet.result_code, 0);
        assert_eq!(packet.crc, Some(frame::crc16(&packet.payload)));
        assert_eq!(fields.consumed, packet.payload.len());
        assert_eq!(fields.len(), 3, "one command, correlation ID and body");
        let magic = fields.int(2).unwrap();
        assert!((0..=255).contains(&magic));
        let body = fields.bytes(tag).unwrap();
        if packet.sid == 9 {
            assert_eq!(role, Role::G2Right, "settings must use the command lens");
        }
        if reply && packet.flags == frame::FLAG_NOTIFY {
            // Device-initiated updates never satisfy a pending request.
            match (packet.sid, command) {
                (128, 4) => {
                    assert_eq!(body, [8, 1], "G2 authorization status");
                    self.authorized[usize::from(role == Role::G2Right)] = true;
                }
                (9, 2) => {
                    let status = Reader::new(body);
                    assert_eq!(status.consumed, body.len());
                    assert!(status.int(2).is_some());
                }
                (9, 3) => assert!(
                    matches!(body, [16, 0 | 1]),
                    "invalid silent mode notification {body:?}"
                ),
                _ => panic!("unexpected notification for command {command}"),
            }
            return;
        }
        let flags = if !reply && role == Role::G2Right {
            frame::FLAG_SYNC_BOTH
        } else {
            0
        };
        assert_eq!(packet.flags, flags, "G2 request or reply flags");
        assert_ne!(magic, 0, "missing request correlation ID");
        let frame = Frame {
            command,
            reply,
            magic,
            body: body.to_vec(),
        };
        if packet.sid == 9 {
            self.settings.push(frame);
        } else if command == 14 {
            let want: &[u8] = if !reply && role == Role::G2Left {
                &[8, 0]
            } else {
                &[]
            };
            assert_eq!(body, want, "heartbeat body on {role:?}");
            self.heartbeats.push((role, frame));
        } else if role == Role::G2Left {
            assert!(reply && command == 4 && body.is_empty(), "left auth mirror");
            self.left_auth.push(frame);
        } else {
            self.setup.push(frame);
        }
    }

    pub(super) fn settings(self, connected: &[Role]) -> Vec<Frame> {
        if connected.contains(&Role::G2Right) {
            let [auth, authorized, pipe, selected, sync, synced] = self.setup.as_slice() else {
                panic!(
                    "expected three G2 setup exchanges, got {} frames",
                    self.setup.len()
                )
            };
            check_pair(auth, authorized, 4);
            check_pair(pipe, selected, 5);
            check_pair(sync, synced, 128);
            assert_eq!(auth.body, [8, 1, 16, 4]);
            assert_eq!(pipe.body, [8, 1]);
            let clock = Reader::new(&sync.body);
            assert_eq!(clock.int(1), Some(1_781_900_000));
            assert_eq!(clock.int(2), Some(36));
            assert_eq!(clock.len(), 2);
            assert_eq!(clock.consumed, sync.body.len());
            for ack in [authorized, selected, synced] {
                assert!(ack.body.is_empty(), "G2 command {} ACK", ack.command);
            }
            let [mirror] = self.left_auth.as_slice() else {
                panic!("expected one G2 left authorization acknowledgement")
            };
            check_pair(auth, mirror, 4);
        } else {
            assert!(
                self.setup.is_empty() && self.left_auth.is_empty(),
                "unsolicited G2 setup"
            );
        }
        assert_eq!(
            self.pair_status,
            usize::from(connected.contains(&Role::R1)),
            "R1 pair status count"
        );
        if connected.contains(&Role::R1) {
            let [pair, paired, sync, synced] = self.ring.as_slice() else {
                panic!(
                    "expected two R1 setup exchanges, got {} frames",
                    self.ring.len()
                )
            };
            check_pair(pair, paired, 8);
            assert_eq!(pair.body, [1]);
            assert_eq!(paired.body, [0], "R1 pairing ACK");
            check_clock(sync, synced);
        } else {
            assert!(self.ring.is_empty(), "unsolicited R1 setup");
        }
        self.settings
    }

    pub fn check_clock_only(&self) {
        assert!(self.setup.is_empty() && self.left_auth.is_empty() && self.settings.is_empty());
        assert_eq!(self.pair_status, 0);
        let [sync, synced] = self.ring.as_slice() else {
            panic!(
                "expected only an R1 clock exchange, got {} frames",
                self.ring.len()
            );
        };
        check_clock(sync, synced);
    }

    pub fn check_heartbeats(self, previously_authorized: [bool; 2]) {
        for (index, seen) in previously_authorized.into_iter().enumerate() {
            assert!(
                seen || self.authorized[index],
                "missing authorization status on lens {index}"
            );
        }
        let mut pending = std::collections::HashSet::new();
        let mut writes = [0usize; 2];
        for (role, frame) in &self.heartbeats {
            if frame.reply {
                assert!(
                    pending.remove(&(*role, frame.magic)),
                    "unexpected {role:?} heartbeat ACK"
                );
            } else {
                writes[usize::from(*role == Role::G2Right)] += 1;
                // The command lens sends to both lenses. A left-only write stays local.
                assert!(pending.insert((Role::G2Left, frame.magic)));
                if *role == Role::G2Right {
                    assert!(pending.insert((*role, frame.magic)));
                }
            }
        }
        assert!(
            writes.iter().all(|count| *count > 0),
            "missing heartbeat writes {writes:?}"
        );
        assert!(pending.is_empty(), "missing heartbeat ACKs {pending:?}");
        assert!(self.settings(&[]).is_empty());
    }
}

fn check_clock(sync: &Frame, synced: &Frame) {
    check_pair(sync, synced, 5);
    let clock = DeviceTime {
        unix_sec: 1_781_900_000,
        timezone_hours: 9,
    };
    assert_eq!(sync.body, clock.r1_payload());
    assert_eq!(synced.body.len(), 0, "R1 clock ACK length");
}
