mod wire;

use even_protocol::{
    gatt::uuid::{G2_CONTROL_NOTIFY, G2_CONTROL_WRITE, R1_MAIN_NOTIFY, R1_MAIN_WRITE},
    proto::fields::Reader,
};
use even_sdk::{
    CompanionSession, DeviceRole as Role, LinkPhase, OperationStatus::Ok as Succeeded,
    SessionOperations,
};
use even_testkit::{Direction, Rig};
use std::task::{Context, Poll, Waker};
pub use wire::Traffic;

const PEERS: [Role; 3] = [Role::G2Left, Role::G2Right, Role::R1];

pub trait Backend {
    fn session(&self) -> &CompanionSession;
    fn settle(&mut self);
    fn advance(&mut self, ms: u64);
    fn traffic(&mut self) -> Traffic;
}

impl Backend for Rig {
    fn session(&self) -> &CompanionSession {
        self.session()
    }

    fn settle(&mut self) {
        self.settle().unwrap();
    }

    fn advance(&mut self, ms: u64) {
        self.advance(ms).unwrap();
    }

    fn traffic(&mut self) -> Traffic {
        let mut traffic = Traffic::default();
        for t in self.take_traffic() {
            let reply = t.direction == Direction::Incoming;
            let characteristic = match (t.role, reply) {
                (Role::R1, true) => R1_MAIN_NOTIFY,
                (Role::R1, false) => R1_MAIN_WRITE,
                (_, true) => G2_CONTROL_NOTIFY,
                (_, false) => G2_CONTROL_WRITE,
            };
            assert_eq!(t.characteristic, characteristic);
            traffic.record(t.role, reply, &t.data);
        }
        traffic
    }
}

pub fn mock() -> Trace {
    let mut rig = Rig::new();
    rig.session().start_scan().unwrap();
    rig.dispatch().unwrap();
    rig.session().stop_scan().unwrap();
    exercise(&mut rig)
}

#[derive(Debug)]
struct Frame {
    command: i64,
    reply: bool,
    magic: i64,
    body: Vec<u8>,
}

fn check_pair(write: &Frame, reply: &Frame, command: i64) {
    assert!(
        !write.reply && reply.reply,
        "expected request before notification"
    );
    assert_eq!((write.command, reply.command), (command, command));
    assert_eq!(
        reply.magic, write.magic,
        "correlation for command {command}"
    );
}

fn check_report(frames: Vec<Frame>, level: i64, silent: Option<i64>, wear: Option<i64>) {
    let [query, report] = frames.as_slice() else {
        panic!(
            "expected one settings query and one report, got {} frames",
            frames.len()
        );
    };
    check_pair(query, report, 2);
    assert_eq!(query.body, [8, 1]);
    let fields = Reader::new(&report.body);
    assert_eq!(fields.consumed, report.body.len());
    assert_eq!(fields.int(2), Some(level), "reported brightness");
    assert_eq!(fields.int(14), silent, "reported silent mode");
    assert_eq!(fields.int(10), wear, "reported wear detection");
    assert_eq!(fields.int(18), Some(1), "reported auto brightness");
    for lens in [5, 6] {
        assert_eq!(fields.text(lens).as_deref(), Some("2.5.0.14"));
    }
    for (tag, value) in [(1, 1), (3, 6), (4, 1), (7, 1), (8, 30), (12, 84)] {
        assert_eq!(fields.int(tag), Some(value), "settings report field {tag}");
    }
    // The running indicator is transient, including between adjacent queries.
    if fields.has(11) {
        assert_eq!(fields.int(11), Some(1));
    }
    assert_eq!(
        fields.len(),
        10 + usize::from(fields.has(11))
            + usize::from(wear.is_some())
            + usize::from(silent.is_some()),
        "unexpected or duplicate report field"
    );
}

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    phases: [LinkPhase; 3],
    generations: [u64; 3],
    operations: SessionOperations,
    brightness: Option<u64>,
    silent: Option<bool>,
    wear: Option<bool>,
}

fn observe(session: &CompanionSession) -> Observation {
    let snapshot = session.snapshot();
    assert!(snapshot.error.is_none());
    assert_eq!(snapshot.links.len(), PEERS.len());
    let links = PEERS.map(|role| snapshot.links.iter().find(|l| l.role == role).unwrap());
    for link in links {
        assert!(link.error.is_none());
        if link.phase == LinkPhase::Ready {
            assert_eq!(link.mtu, 247);
            if link.role != Role::G2Left {
                assert!(link.authenticated && link.time_synced);
            }
        }
    }
    let settings = session.device_settings();
    assert!(!settings.pending);
    Observation {
        phases: links.map(|l| l.phase),
        generations: links.map(|l| l.generation),
        operations: session.session_report().operations,
        brightness: settings.brightness,
        silent: settings.silent_mode,
        wear: settings.wear_detection,
    }
}

struct Change {
    name: &'static str,
    payload: String,
    label: &'static str,
    request: Vec<u8>,
    echo: Vec<u8>,
}

fn brightness(level: u8) -> Change {
    Change {
        name: "brightness",
        payload: format!(r#"{{"level":{level}}}"#),
        label: "G2_BRIGHTNESS_TX",
        request: vec![10, 4, 8, 1, 16, level],
        echo: vec![10, 2, 16, level],
    }
}

fn switches(silent: bool, wear: bool) -> [Change; 2] {
    [
        ("silent-mode", "G2_SILENT_TX", 50, silent),
        ("wear-detection", "G2_WEAR_TX", 42, wear),
    ]
    .map(|(name, label, tag, enabled)| Change {
        name,
        label,
        payload: format!(r#"{{"enabled":{enabled}}}"#),
        request: vec![tag, 2, 8, u8::from(enabled)],
        echo: if enabled {
            vec![tag, 2, 8, 1]
        } else {
            vec![tag, 0]
        },
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Exchange {
    write: Vec<u8>,
    echo: Vec<u8>,
}

fn change(backend: &mut impl Backend, changes: &[Change]) -> Vec<Exchange> {
    let tickets: Vec<_> = changes
        .iter()
        .map(|c| {
            backend
                .session()
                .submit_setting(
                    format!("action.settings.g2-set-{}", c.name),
                    c.payload.clone(),
                )
                .unwrap()
        })
        .collect();
    let mut replies: Vec<_> = tickets.iter().map(|t| Box::pin(t.await_result())).collect();
    let mut cx = Context::from_waker(Waker::noop());
    for reply in &mut replies {
        assert!(reply.as_mut().poll(&mut cx).is_pending());
    }
    backend.settle();
    let frames = backend.traffic().settings(&[]);
    assert_eq!(
        frames.len(),
        2 * changes.len(),
        "expected one write and one echo per setting"
    );
    let mut exchanges = Vec::new();
    let (pairs, _) = frames.as_chunks::<2>();
    for ((c, [write, echo]), mut reply) in changes.iter().zip(pairs).zip(replies) {
        check_pair(write, echo, 1);
        assert_eq!(write.body, c.request, "{} write", c.name);
        assert_eq!(echo.body, c.echo, "{} firmware echo", c.name);
        let Poll::Ready(Ok(ack)) = reply.as_mut().poll(&mut cx) else {
            panic!("missing acknowledgement for {}", c.name);
        };
        assert!(ack.ok && ack.error.is_none());
        assert_eq!(ack.label, c.label);
        exchanges.push(Exchange {
            write: write.body.clone(),
            echo: echo.body.clone(),
        });
    }
    exchanges
}

#[derive(Debug)]
pub struct Trace {
    states: Vec<Observation>,
    exchanges: Vec<Exchange>,
}

impl Trace {
    pub fn assert_matches(&self, expected: &Self) {
        assert_eq!(self.states.len(), expected.states.len());
        assert_eq!(self.exchanges.len(), expected.exchanges.len());
        for (i, (actual, want)) in self.states.iter().zip(&expected.states).enumerate() {
            assert_eq!(actual, want, "session observation {i}");
        }
        for (i, (actual, want)) in self.exchanges.iter().zip(&expected.exchanges).enumerate() {
            assert_eq!(actual, want, "settings exchange {i}");
        }
    }
}

pub fn exercise(backend: &mut impl Backend) -> Trace {
    use LinkPhase::{Idle, Ready};
    let devices = backend.session().snapshot().devices;
    assert_eq!(devices.len(), PEERS.len());
    for role in PEERS {
        let peer = devices.iter().find(|d| d.role == role).unwrap();
        backend
            .session()
            .connect(role, peer.device_id.clone())
            .unwrap();
    }
    backend.settle();
    let initial = observe(backend.session());
    assert_eq!(initial.phases, [Ready; 3]);
    assert_eq!(
        initial.operations,
        SessionOperations {
            g2_auth: Succeeded,
            g2_pipe_role: Succeeded,
            g2_time_sync: Succeeded,
            r1_pair: Succeeded,
            r1_time_sync: Succeeded,
        }
    );
    let s = backend.session().device_settings();
    assert_eq!(s.firmware_left.as_deref(), Some("2.5.0.14"));
    assert_eq!(s.firmware_right.as_deref(), Some("2.5.0.14"));
    assert_eq!((s.x_coordinate, s.y_coordinate), (Some(1), Some(6)));
    assert_eq!((s.head_up_switch, s.head_up_angle), (Some(true), Some(30)));
    assert_eq!((s.battery, s.auto_brightness), (Some(84), Some(true)));
    assert_eq!(
        (initial.brightness, initial.silent, initial.wear),
        (Some(50), None, None)
    );
    let setup = backend.traffic();
    let authorized = setup.authorized;
    check_report(setup.settings(&PEERS), 50, None, None);
    backend.advance(13_000);
    backend.traffic().check_heartbeats(authorized);
    assert_eq!(observe(backend.session()), initial);
    let mut trace = Trace {
        states: vec![initial],
        exchanges: Vec::new(),
    };
    for role in [Role::G2Left, Role::R1, Role::G2Right] {
        let previous = trace.states.last().unwrap().generations;
        let absent = PEERS.iter().position(|peer| *peer == role).unwrap();
        backend.session().disconnect(role).unwrap();
        backend.settle();
        let mut expected = [Ready; 3];
        expected[absent] = Idle;
        let disconnected = observe(backend.session());
        assert_eq!(disconnected.phases, expected);
        let during = disconnected.generations;
        for (index, old) in previous.iter().enumerate() {
            if index != absent {
                assert_eq!(during[index], *old);
            }
        }
        trace.states.push(disconnected);
        if role == Role::G2Right {
            backend
                .session()
                .perform_action("action.console.ring-time-sync".into(), "{}".into())
                .unwrap();
            backend.settle();
            backend.traffic().check_clock_only();
            assert_eq!(&observe(backend.session()), trace.states.last().unwrap());
        } else {
            let level = if role == Role::G2Left { 81 } else { 80 };
            let mut changes = vec![brightness(level)];
            if role == Role::R1 {
                changes.extend(switches(true, false));
            }
            trace.exchanges.extend(change(backend, &changes));
            let applied = observe(backend.session());
            assert_eq!(applied.phases, expected);
            assert_eq!(applied.generations, during);
            assert_eq!(applied.brightness, Some(level.into()));
            if role == Role::R1 {
                assert_eq!((applied.silent, applied.wear), (Some(true), Some(false)));
            }
            trace.states.push(applied);
        }
        backend.session().retry(role).unwrap();
        backend.settle();
        let reconnected = observe(backend.session());
        assert_eq!(reconnected.phases, [Ready; 3]);
        let frames = backend.traffic().settings(&[role]);
        if role == Role::G2Right {
            check_report(frames, 80, Some(1), None);
            assert_eq!(
                (reconnected.brightness, reconnected.silent, reconnected.wear),
                (Some(80), Some(true), Some(false))
            );
        } else {
            assert!(frames.is_empty());
        }
        for (index, old) in previous.into_iter().enumerate() {
            if index == absent {
                assert!(reconnected.generations[index] > old);
            } else {
                assert_eq!(reconnected.generations[index], old);
            }
        }
        backend
            .session()
            .report_disconnected(role, previous[absent], Some("late".into()))
            .unwrap();
        backend.settle();
        assert_eq!(observe(backend.session()), reconnected);
        assert!(backend.traffic().settings(&[]).is_empty());
        trace.states.push(reconnected);
    }
    trace
        .exchanges
        .extend(change(backend, &switches(false, true)));
    let switched = observe(backend.session());
    assert_eq!((switched.silent, switched.wear), (Some(false), Some(true)));
    trace.states.push(switched);
    for level in 2..=100 {
        trace
            .exchanges
            .extend(change(backend, &[brightness(level)]));
        let applied = observe(backend.session());
        assert_eq!(applied.brightness, Some(level.into()));
        assert_eq!(applied.phases, [Ready; 3]);
        backend
            .session()
            .perform_action("action.settings.g2-refresh-config".into(), "{}".into())
            .unwrap();
        assert!(backend.session().device_settings().pending);
        backend.settle();
        let readback = level & !1;
        check_report(
            backend.traffic().settings(&[]),
            readback.into(),
            None,
            Some(1),
        );
        let mut expected = applied;
        expected.brightness = Some(readback.into());
        let refreshed = observe(backend.session());
        assert_eq!(refreshed, expected, "brightness readback after {level}");
        trace.states.push(refreshed);
    }
    for role in PEERS {
        backend.session().disconnect(role).unwrap();
    }
    backend.settle();
    let end = observe(backend.session());
    assert_eq!(end.phases, [Idle; 3]);
    assert!(backend.traffic().settings(&[]).is_empty());
    trace.states.push(end);
    trace
}
