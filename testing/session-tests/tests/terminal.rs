mod g2_app_source_support;

use std::collections::BTreeMap;

use g2_app_source_support::{Session, body, commands, package};
use serde_json::json;

const TERMINAL: u8 = 0x30;

fn open(session: &Session) -> Vec<u8> {
    session.send(
        "terminal-open-demo",
        json!({"agents": ["Even AI Demo", "G2 Assistant"]}),
    );
    let packets = session.writes(TERMINAL);
    assert_eq!(commands(&packets), [1]);
    packets.into_iter().next().unwrap()
}

fn ask(session: &Session, prompt: &str) {
    session.send(
        "terminal-ask",
        json!({"prompt": prompt, "answer": "A local demo answer."}),
    );
}

#[derive(Default)]
struct Screen {
    session: i64,
    lines: BTreeMap<i64, (i64, String)>,
}

impl Screen {
    fn show(&mut self, session: &Session, change: &[u8], now: i64) {
        self.session = body(change, 12).int(1).unwrap();
        self.lines.clear();
        let id = u8::try_from(self.session).unwrap();
        session.inbound(TERMINAL, package(167, 20, 28, &[8, 3, 16, id]), now);
    }

    fn apply(&mut self, packets: &[Vec<u8>]) {
        for (command, packet) in commands(packets).into_iter().zip(packets) {
            if command == 5 {
                let line = body(packet, 7);
                assert_eq!(line.int(1), Some(self.session));
                self.lines.insert(
                    line.int(2).unwrap(),
                    (line.int(3).unwrap(), line.text(4).unwrap()),
                );
            }
        }
    }

    fn contents(&self) -> Vec<(i64, String)> {
        self.lines.values().cloned().collect()
    }
}

#[test]
fn sends_question_and_answer_after_the_glasses_show_the_session() {
    let session = Session::ready();
    let mut screen = Screen::default();
    open(&session);
    ask(&session, "Hello");
    let turning = session.writes(TERMINAL);
    assert_eq!(commands(&turning), [8, 10]);
    session.inbound(TERMINAL, package(167, 19, 28, &[8, 3, 16, 2]), 8);
    assert!(session.writes(TERMINAL).is_empty());
    screen.show(&session, &turning[1], 9);
    screen.apply(&session.writes(TERMINAL));
    assert_eq!(screen.session, 1);
    assert_eq!(
        screen.contents(),
        [(1, "Hello".into()), (2, "A local demo answer.".into())]
    );
}

#[test]
fn turns_to_the_same_session_again_after_close() {
    let session = Session::ready();
    let mut screen = Screen::default();
    open(&session);
    ask(&session, "Hello");
    let turning = session.writes(TERMINAL);
    assert_eq!(commands(&turning), [8, 10]);
    screen.show(&session, &turning[1], 9);
    screen.apply(&session.writes(TERMINAL));

    ask(&session, "Still here");
    let same_session = session.writes(TERMINAL);
    assert_eq!(commands(&same_session), [8, 5, 4, 5, 4]);
    screen.apply(&same_session);
    let previous_id = *screen.lines.last_key_value().unwrap().0;

    session.send("terminal-close", json!({}));
    assert_eq!(commands(&session.writes(TERMINAL)), [2]);
    assert_eq!(session.app.snapshot().terminal_session, None);
    let reopened = open(&session);
    assert_eq!(body(&reopened, 3).message(2).unwrap().int(1), Some(1));
    ask(&session, "Again");
    let turning = session.writes(TERMINAL);
    assert_eq!(commands(&turning), [8, 10]);
    screen.show(&session, &turning[1], 14);
    assert_eq!(screen.session, 1);
    screen.apply(&session.writes(TERMINAL));
    assert_eq!(screen.contents()[0], (1, "Again".into()));
    assert!(*screen.lines.first_key_value().unwrap().0 > previous_id);
}

#[test]
fn accepts_a_new_session_with_an_omitted_any_agent_id() {
    let session = Session::ready();
    let mut screen = Screen::default();
    session.inbound(TERMINAL, package(166, 20, 26, &[]), 5);
    let turning = session.writes(TERMINAL);
    assert_eq!(commands(&turning), [11, 8, 10]);
    assert_eq!(body(&turning[0], 13).int(1), Some(1));
    screen.show(&session, &turning[2], 10);
    screen.apply(&session.writes(TERMINAL));
    let lines = screen.contents();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], (1, "What is on my schedule today?".into()));
    assert_eq!(lines[1].0, 2);
    assert!(lines[1].1.contains("Design review"));
}

#[test]
fn replays_lines_when_the_glasses_switch_back_to_a_session() {
    let session = Session::ready();
    let mut screen = Screen::default();
    open(&session);
    ask(&session, "Hello");
    let turning = session.writes(TERMINAL);
    screen.show(&session, &turning[1], 9);
    screen.apply(&session.writes(TERMINAL));
    let previous = screen.contents();

    session.inbound(TERMINAL, package(165, 20, 25, &[8, 1]), 10);
    let turning = session.writes(TERMINAL);
    assert_eq!(commands(&turning), [9, 10]);
    assert_eq!(body(&turning[0], 11).int(1), Some(1));
    assert_eq!(body(&turning[1], 12).int(1), Some(1));
    screen.show(&session, &turning[1], 15);
    let replay = session.writes(TERMINAL);
    assert_eq!(commands(&replay), [5, 5]);
    screen.apply(&replay);
    assert_eq!(screen.contents(), previous);
    assert_eq!(
        previous.iter().map(|line| line.0).collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn keeps_the_terminal_alive_until_the_glasses_exit() {
    let session = Session::ready();
    open(&session);
    session.app.tick(5003).unwrap();
    assert!(session.writes(TERMINAL).is_empty());
    for now in [5004, 10004, 15004, 20004] {
        session.app.tick(now).unwrap();
        let packets = session.writes(TERMINAL);
        assert_eq!(commands(&packets), [255]);
        body(&packets[0], 41);
    }

    ask(&session, "Cancel on exit");
    assert_eq!(commands(&session.writes(TERMINAL)), [8, 10]);
    session.inbound(TERMINAL, package(171, 20, 21, &[]), 20005);
    session.inbound(TERMINAL, package(167, 21, 28, &[8, 3, 16, 1]), 20010);
    for now in [25004, 30004, 35004, 40004] {
        session.app.tick(now).unwrap();
        assert!(session.writes(TERMINAL).is_empty());
    }
}

#[test]
fn sends_queued_questions_in_order_when_display_notifications_time_out() {
    let session = Session::ready();
    open(&session);
    ask(&session, "First");
    assert_eq!(commands(&session.writes(TERMINAL)), [8, 10]);

    ask(&session, "Second");
    session.app.tick(2003).unwrap();
    assert!(session.writes(TERMINAL).is_empty());

    session.app.tick(2004).unwrap();
    let packets = session.writes(TERMINAL);
    assert_eq!(commands(&packets), [5, 4, 5, 4, 8, 10]);
    assert_eq!(body(&packets[0], 7).text(4).as_deref(), Some("First"));

    session.app.tick(4004).unwrap();
    let packets = session.writes(TERMINAL);
    assert_eq!(commands(&packets), [5, 4, 5, 4]);
    assert_eq!(body(&packets[0], 7).text(4).as_deref(), Some("Second"));
}
