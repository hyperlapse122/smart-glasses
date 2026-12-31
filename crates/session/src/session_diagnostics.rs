//! Bounded session diagnostics. Sensitive frames are never retained here.
use crate::{CompanionSession, DeviceRole, State, traffic};
use std::collections::VecDeque;

const LIMIT: usize = 128;

#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionDiagnostic {
    pub label: String,
    pub role: DeviceRole,
    pub generation: u64,
    pub hex: String,
    pub byte_count: u64,
    pub fragment_count: u32,
}

/// A diagnostic with a short description. The description never quotes a
/// payload or text supplied by a device. That of a failure can quote the
/// transport's error, without the redacted secrets.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionLogEntry {
    pub label: String,
    pub role: DeviceRole,
    pub generation: u64,
    pub byte_count: u64,
    pub fragment_count: u32,
    pub summary: String,
}

#[derive(Debug, Default)]
pub(crate) struct SessionDiagnostics {
    entries: VecDeque<SessionLogEntry>,
}

impl SessionDiagnostics {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
    fn push(
        &mut self,
        label: &str,
        role: DeviceRole,
        generation: u64,
        byte_count: u64,
        fragment_count: u32,
        summary: String,
    ) {
        if self.entries.len() == LIMIT {
            self.entries.pop_front();
        }
        self.entries.push_back(SessionLogEntry {
            label: label.into(),
            role,
            generation,
            byte_count,
            fragment_count,
            summary,
        });
    }
}

impl State {
    pub(crate) fn log_g2_tx(
        &mut self,
        role: DeviceRole,
        sid: u8,
        payload: &[u8],
        frames: &[Vec<u8>],
    ) {
        if !matches!(sid, 0x80 | 9 | 12 | 5 | 19 | 18) {
            return;
        }
        let Ok(fields) = crate::parse_fields(payload) else {
            return;
        };
        let command = crate::get_varint(&fields, 1);
        let nested_int = |field, tag| {
            let body = crate::parse_fields(crate::get_bytes(&fields, field)?).ok()?;
            crate::get_varint(&body, tag)
        };
        let label = match (sid, command) {
            (0x80, Some(4)) => Some("G2_AUTH_TX"),
            (0x80, Some(5)) => Some("G2_PIPE_ROLE_TX"),
            (0x80, Some(128)) => Some("G2_TIME_SYNC_TX"),
            (9, Some(2)) => Some("G2_CFG_REQUEST_TX"),
            (12, Some(2)) if nested_int(4, 1) == Some(2) => Some("QUICK_ADD"),
            (12, Some(2)) => Some("QUICK_SYNC"),
            (5, Some(1)) => match nested_int(3, 1) {
                Some(1) => Some("TRANS_OPEN"),
                Some(2) => Some("TRANS_CLOSE"),
                Some(3) => Some("TRANS_PAUSE"),
                Some(4) => Some("TRANS_RESUME"),
                _ => None,
            },
            (19, Some(1)) => match nested_int(3, 1) {
                Some(1) => Some("AUDIO_START"),
                Some(2) => Some("AUDIO_STOP"),
                _ => None,
            },
            (18, Some(166)) if nested_int(12, 1) == Some(167) => Some("NOTE_DRAFT_ACK"),
            (18, Some(1)) if nested_int(3, 2) == Some(2) => Some("NOTE_MODIFY"),
            _ => None,
        };
        if let Some(label) = label {
            if label == "G2_AUTH_TX" {
                debug_assert!(
                    frames
                        .iter()
                        .all(|frame| traffic::should_redact_gatt_payload(role, frame.clone()))
                );
            }
            self.log_session_status(
                label,
                role,
                frames.iter().map(|frame| frame.len() as u64).sum(),
                frames.len() as u32,
            );
        }
    }
    pub(crate) fn log_r1_tx(&mut self, module: u8, cmd: u8, sub: u8, frame: &[u8]) {
        let label = match (module, cmd, sub) {
            (1, 0, 8) => Some("R1_PAIR_AUTH_TX"),
            (1, 0, 5) => Some("R1_TIME_SYNC_TX"),
            (1, 0, 10) => Some("R1_LINK_GLASSES"),
            (1, 0, 12) => Some("R1_GOMORE_SET"),
            _ => None,
        };
        if let Some(label) = label {
            if sub == 8 {
                debug_assert!(traffic::should_redact_gatt_payload(
                    DeviceRole::R1,
                    frame.to_vec()
                ));
            }
            self.log_session_status(label, DeviceRole::R1, frame.len() as u64, 1);
        }
    }
    pub(crate) fn log_session_status(
        &mut self,
        label: &str,
        role: DeviceRole,
        byte_count: u64,
        fragment_count: u32,
    ) {
        self.log_session_summary(label, role, byte_count, fragment_count, String::new());
    }
    pub(crate) fn log_session_summary(
        &mut self,
        label: &str,
        role: DeviceRole,
        byte_count: u64,
        fragment_count: u32,
        summary: String,
    ) {
        let generation = self.links[Self::index(role)].snapshot.generation;
        self.session_diagnostics
            .push(label, role, generation, byte_count, fragment_count, summary);
    }
    /// Log an event of a link generation that may already be replaced.
    pub(crate) fn log_session_event(
        &mut self,
        label: &str,
        role: DeviceRole,
        generation: u64,
        byte_count: u64,
        summary: String,
    ) {
        self.session_diagnostics
            .push(label, role, generation, byte_count, 1, summary);
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Diagnostic summaries retain neither frames nor credentials.
    pub fn session_diagnostics(&self) -> Vec<SessionDiagnostic> {
        self.inner
            .lock()
            .unwrap()
            .session_diagnostics
            .entries
            .iter()
            .map(|entry| SessionDiagnostic {
                label: entry.label.clone(),
                role: entry.role,
                generation: entry.generation,
                hex: "[redacted]".into(),
                byte_count: entry.byte_count,
                fragment_count: entry.fragment_count,
            })
            .collect()
    }
    /// The same entries, oldest first, with a description where one exists.
    pub fn session_log(&self) -> Vec<SessionLogEntry> {
        self.inner
            .lock()
            .unwrap()
            .session_diagnostics
            .entries
            .iter()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BondState, LinkPhase};

    #[test]
    fn outbound_labels_depend_on_the_service_and_its_control_fields() {
        let session = CompanionSession::new();
        let role = DeviceRole::G2Right;
        for (sid, cmd, field, tag, value, label) in [
            (0x80, 4, 3, 1, 1, "G2_AUTH_TX"),
            (0x80, 5, 4, 1, 1, "G2_PIPE_ROLE_TX"),
            (0x80, 128, 128, 1, 1, "G2_TIME_SYNC_TX"),
            (9, 2, 4, 1, 1, "G2_CFG_REQUEST_TX"),
            (12, 2, 4, 1, 2, "QUICK_ADD"),
            (12, 2, 4, 1, 1, "QUICK_SYNC"),
            (5, 1, 3, 1, 1, "TRANS_OPEN"),
            (5, 1, 3, 1, 2, "TRANS_CLOSE"),
            (5, 1, 3, 1, 3, "TRANS_PAUSE"),
            (5, 1, 3, 1, 4, "TRANS_RESUME"),
            (19, 1, 3, 1, 1, "AUDIO_START"),
            (19, 1, 3, 1, 2, "AUDIO_STOP"),
            (18, 166, 12, 1, 167, "NOTE_DRAFT_ACK"),
            (18, 1, 3, 2, 2, "NOTE_MODIFY"),
        ] {
            let mut body = Vec::new();
            crate::put_int(&mut body, tag, value);
            let payload = crate::package(cmd, 1, field, &body);
            let mut state = session.inner.lock().unwrap();
            state.session_diagnostics.clear();
            state.log_g2_tx(role, 8, &payload, &[]);
            state.log_g2_tx(role, sid, &payload, &[]);
            let entries = &state.session_diagnostics.entries;
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].label, label);
        }
    }

    #[test]
    fn auth_logs_redact_all_fragments_without_retaining_payload() {
        use base64::Engine;
        let session = CompanionSession::new();
        let secret = b"diagnostic-sensitive-fixture".repeat(12);
        {
            let mut state = session.inner.lock().unwrap();
            state.links[0].transport_open = true;
            state.links[0].snapshot.phase = LinkPhase::Authenticating;
            state.links[0].snapshot.generation = 7;
            state.links[0].snapshot.mtu = 23;
            state.links[2].transport_open = true;
            state.links[2].snapshot.phase = LinkPhase::Authenticating;
            state.links[2].snapshot.generation = 9;
            state.links[2].snapshot.bond_state = BondState::Skipped;
            let mut payload = crate::package(4, 101, 3, &[8, 1, 16, 4]);
            crate::put_bytes(&mut payload, 60, &secret);
            state
                .write_g2(DeviceRole::G2Right, 0x80, payload, true)
                .unwrap();
            state.write_r1(1, 0, 8, secret.clone(), 0, false).unwrap();
        }
        let entries = session.session_diagnostics();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (&entries[0].label, &entries[0].hex),
            (&"G2_AUTH_TX".into(), &"[redacted]".into())
        );
        assert_eq!(
            (entries[0].role, entries[0].generation),
            (DeviceRole::G2Right, 7)
        );
        assert!(entries[0].fragment_count > 1);
        assert!(entries[0].byte_count > secret.len() as u64);
        assert_eq!(
            (&entries[1].label, &entries[1].hex),
            (&"R1_PAIR_AUTH_TX".into(), &"[redacted]".into())
        );
        assert_eq!(
            (
                entries[1].role,
                entries[1].generation,
                entries[1].fragment_count
            ),
            (DeviceRole::R1, 9, 1)
        );
        let debug = format!("{entries:?}");
        assert!(!debug.contains("diagnostic-sensitive-fixture"));
        assert!(!debug.contains(&even_protocol::util::bytes_to_hex(&secret)));
        assert!(!debug.contains(&base64::engine::general_purpose::STANDARD.encode(&secret)));
    }

    #[test]
    fn log_is_bounded_and_preserves_newest_redacted_entries() {
        let session = CompanionSession::new();
        {
            let mut state = session.inner.lock().unwrap();
            state.links[2].ready_for_test();
            for generation in 1..=130 {
                state.links[2].snapshot.generation = generation;
                state.write_r1(1, 0, 8, vec![1, 2, 3], 0, false).unwrap();
                state.effects.clear();
            }
        }
        let entries = session.session_diagnostics();
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(entries.first().unwrap().generation, 3);
        assert_eq!(entries.last().unwrap().generation, 130);
        assert!(entries.iter().all(|entry| entry.hex == "[redacted]"));
        session
            .perform_action("action.console.clear-logs".into(), "{}".into())
            .unwrap();
        assert!(session.session_diagnostics().is_empty());
    }

    #[test]
    fn handshake_logs_only_correlated_status_labels_and_no_payload() {
        let session = CompanionSession::new();
        session.set_clock(1_797_504_000, 540).unwrap();
        {
            let mut state = session.inner.lock().unwrap();
            state.links[0].transport_open = true;
            state.links[0].snapshot.phase = LinkPhase::Authenticating;
            state.links[0].snapshot.generation = 3;
            state.links[0].snapshot.mtu = 247;
            state.devcfg(4, 3, &[8, 1, 16, 4]).unwrap();
        }
        for body in [&[][..], &[], &[], &[8, 1]] {
            let effect = session.drain_effects().pop().unwrap();
            let frame = crate::g2::parse_frame(&effect.data).unwrap();
            let fields = crate::parse_fields(&frame.payload).unwrap();
            let command = crate::get_varint(&fields, 1).unwrap();
            let magic = crate::get_varint(&fields, 2).unwrap() as u8;
            let field = match command {
                4 => 3,
                5 => 4,
                128 => 128,
                2 => 4,
                _ => panic!("unexpected command"),
            };
            let before = session.session_diagnostics().len();
            let stale = crate::package(command, magic.wrapping_add(1), field, body);
            for stale in crate::g2::encode_frame(&stale, frame.sid, 0, 247, frame.sync_id, 2, 1) {
                session
                    .receive_notification(DeviceRole::G2Right, 3, crate::G2_NOTIFY.into(), stale, 1)
                    .unwrap();
            }
            assert_eq!(session.session_diagnostics().len(), before);
            let response = crate::package(command, magic, field, body);
            for response in
                crate::g2::encode_frame(&response, frame.sid, 0, 247, frame.sync_id, 2, 1)
            {
                session
                    .receive_notification(
                        DeviceRole::G2Right,
                        3,
                        crate::G2_NOTIFY.into(),
                        response,
                        1,
                    )
                    .unwrap();
            }
        }
        {
            let mut state = session.inner.lock().unwrap();
            state.links[2].transport_open = true;
            state.links[2].snapshot.phase = LinkPhase::Authenticating;
            state.links[2].snapshot.generation = 5;
            state.write_r1(1, 0, 8, vec![1], 0, true).unwrap();
        }
        for _ in 0..2 {
            let effect = session.drain_effects().pop().unwrap();
            let request = crate::r1::decode_frame_struct(&effect.data, None, true, true).unwrap();
            let before = session.session_diagnostics().len();
            let stale = crate::r1::encode_v2(
                1,
                0,
                request.sub,
                &[0],
                request.serial.wrapping_add(1),
                3,
                "firmware",
            )
            .unwrap();
            session
                .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), stale, 2)
                .unwrap();
            assert_eq!(session.session_diagnostics().len(), before);
            let reply = crate::r1::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
            session
                .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), reply, 2)
                .unwrap();
        }
        let entries = session.session_diagnostics();
        let labels: Vec<_> = entries.iter().map(|entry| entry.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "G2_AUTH_TX",
                "G2_AUTH_RX",
                "G2_PIPE_ROLE_TX",
                "G2_PIPE_ROLE_RX",
                "G2_TIME_SYNC_TX",
                "G2_TIME_SYNC_RX",
                "G2_CFG_REQUEST_TX",
                "G2_CFG_REPORT_RX",
                "R1_PAIR_AUTH_TX",
                "R1_PAIR_AUTH_RX",
                "R1_TIME_SYNC_TX",
                "R1_TIME_SYNC_RX"
            ]
        );
        assert!(entries.iter().all(|entry| entry.hex == "[redacted]"));
    }
}
