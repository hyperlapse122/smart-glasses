//! Console actions whose transport contract differs from the health owner.
use crate::{DeviceRole, Result, State, ring::RingFlow};

impl State {
    pub(crate) fn send_console_hrv(&mut self) -> Result<()> {
        self.send_r1_action(2, 4, 4, Vec::new(), 2)?;
        self.links[2].pending = None;
        self.ring_flow = Some(RingFlow::HealthWrite {
            generation: self.links[State::index(DeviceRole::R1)].snapshot.generation,
            effect_id: self.next_effect_id,
            history: false,
            started: None,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{CompanionSession, DeviceRole, LinkPhase, R1ActionPhase, r1};

    fn ready() -> CompanionSession {
        let session = CompanionSession::new();
        {
            let mut state = session.inner.lock().unwrap();
            state.links[2].snapshot.phase = LinkPhase::Ready;
            state.links[2].snapshot.generation = 5;
            state.serial = 3;
        }
        session
    }

    #[test]
    fn console_hrv_sends_set_method_without_a_version_probe_or_ack_wait() {
        let session = ready();
        session
            .perform_action("action.console.ring-start-hrv".into(), "{}".into())
            .unwrap();
        let effects = session.drain_effects();
        assert_eq!(effects.len(), 1);
        let frame = r1::decode_frame_struct(&effects[0].data, None, true, true).unwrap();
        assert_eq!(
            (
                frame.module,
                frame.cmd,
                frame.sub,
                frame.serial,
                frame.status
            ),
            (2, 4, 4, 4, 2)
        );
        assert!(frame.payload.is_empty());
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Pending);
        session
            .report_effect_result(effects[0].effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
        assert!(session.drain_effects().is_empty());
    }

    #[test]
    fn console_time_requires_a_valid_clock_without_sending() {
        let session = ready();
        assert!(session.set_clock(-1, 0).is_err());
        assert!(
            session
                .perform_action("action.console.ring-time-sync".into(), "{}".into())
                .is_err()
        );
        assert!(session.drain_effects().is_empty());
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Ready);
        session.set_clock(1_781_900_000, 540).unwrap();
        session
            .perform_action("action.console.ring-time-sync".into(), "{}".into())
            .unwrap();
        let effect = session.drain_effects().pop().unwrap();
        let frame = r1::decode_frame_struct(&effect.data, None, true, true).unwrap();
        assert_eq!(
            (frame.module, frame.cmd, frame.sub, frame.status),
            (1, 0, 5, 2)
        );
        assert_eq!(&frame.payload[..2], &9i16.to_le_bytes());
        assert_eq!(&frame.payload[2..6], &1_781_900_000u32.to_le_bytes());
    }

    #[test]
    fn console_hrv_failed_or_cancelled_write_cannot_publish_success() {
        let session = ready();
        session
            .perform_action("action.console.ring-start-hrv".into(), "{}".into())
            .unwrap();
        let effect = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(effect.effect_id, 5, Some("write failed".into()))
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Failed);
        let session = ready();
        session
            .perform_action("action.console.ring-start-hrv".into(), "{}".into())
            .unwrap();
        let effect = session.drain_effects().pop().unwrap();
        session.disconnect(DeviceRole::R1).unwrap();
        session
            .report_effect_result(effect.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
    }

    #[test]
    fn only_unsubmitted_cancellable_raw_effects_can_be_dropped() {
        let session = ready();
        let characteristic = crate::R1_WRITE.to_owned();
        session
            .send_raw(DeviceRole::R1, characteristic.clone(), vec![1], false)
            .unwrap();
        let legacy = session.drain_effects().pop().unwrap();
        assert!(!session.cancel_unsubmitted_raw_effect(legacy.effect_id, 5));
        assert!(!session.mark_raw_effect_submitted(legacy.effect_id, 5));
        session
            .report_effect_result(legacy.effect_id, 5, None)
            .unwrap();

        let queued = session
            .send_cancellable_raw(DeviceRole::R1, characteristic.clone(), vec![9], false)
            .unwrap();
        assert!(session.cancel_unsubmitted_raw_effect(queued, 5));
        assert!(session.drain_effects().is_empty());

        let id = session
            .send_cancellable_raw(DeviceRole::R1, characteristic.clone(), vec![2], false)
            .unwrap();
        let effect = session.drain_effects().pop().unwrap();
        assert_eq!(effect.effect_id, id);
        assert!(!session.cancel_unsubmitted_raw_effect(id, 4));
        assert!(session.cancel_unsubmitted_raw_effect(id, 5));
        assert!(!session.cancel_unsubmitted_raw_effect(id, 5));
        session
            .report_effect_result(id, 5, Some("late callback".into()))
            .unwrap();
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Ready);

        let id = session
            .send_cancellable_raw(DeviceRole::R1, characteristic, vec![3], false)
            .unwrap();
        assert!(!session.mark_raw_effect_submitted(id, 4));
        assert!(session.mark_raw_effect_submitted(id, 5));
        assert!(!session.mark_raw_effect_submitted(id, 5));
        assert!(!session.cancel_unsubmitted_raw_effect(id, 5));
        session.report_effect_result(id, 5, None).unwrap();
        assert_eq!(session.snapshot().links[2].phase, LinkPhase::Ready);
    }

    #[test]
    fn raw_claim_and_cancel_have_one_atomic_winner() {
        let session = std::sync::Arc::new(ready());
        let id = session
            .send_cancellable_raw(DeviceRole::R1, crate::R1_WRITE.into(), vec![1], false)
            .unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let a = session.clone();
        let gate_a = barrier.clone();
        let claim = std::thread::spawn(move || {
            gate_a.wait();
            a.mark_raw_effect_submitted(id, 5)
        });
        let b = session.clone();
        let gate_b = barrier.clone();
        let cancel = std::thread::spawn(move || {
            gate_b.wait();
            b.cancel_unsubmitted_raw_effect(id, 5)
        });
        barrier.wait();
        let claimed = claim.join().unwrap();
        let cancelled = cancel.join().unwrap();
        assert_ne!(claimed, cancelled);
        let effects = session.drain_effects();
        assert_eq!(effects.len(), usize::from(claimed));
    }

    fn hardware_binding() -> CompanionSession {
        let session = ready();
        {
            let mut state = session.inner.lock().unwrap();
            state.bond_supported = true;
            for link in &mut state.links {
                link.snapshot.phase = LinkPhase::Ready;
                link.snapshot.generation = 5;
            }
            state.links[2].snapshot.bond_state = crate::BondState::Bonded;
        }
        session
            .perform_action(
                "action.console.ring-bind-to-glasses".into(),
                r#"{"rightMac":"02:45:76:00:02:01","leftMac":"02:45:76:00:02:02"}"#.into(),
            )
            .unwrap();
        session
    }

    #[test]
    fn hardware_binding_reports_submitted_until_matching_firmware_evidence() {
        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, None)
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        let a = r1::decode_frame_struct(&first.data, None, true, true).unwrap();
        let b = r1::decode_frame_struct(&second.data, None, true, true).unwrap();
        assert_eq!(a.payload, b.payload);
        assert_eq!(b.serial, (a.serial + 1) & 0xff);
        session
            .report_effect_result(second.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);
        let stale = r1::encode_v2(1, 0, 10, &[], b.serial.wrapping_add(1), 3, "firmware").unwrap();
        session
            .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), stale, 92)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        let ack = r1::encode_ack(&a, &[0], 0, "firmware", None).unwrap();
        session
            .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 93)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
        assert!(session.snapshot().ring_ownership.linked_to_glasses);
    }

    #[test]
    fn hardware_binding_retries_first_failure_and_preserves_link_cancellation() {
        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, Some("first failed".into()))
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(second.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);

        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, Some("first failed".into()))
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(second.effect_id, 5, Some("second failed".into()))
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Failed);
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);

        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, None)
            .unwrap();
        session.disconnect(DeviceRole::R1).unwrap();
        session.drain_effects();
        session.tick(1).unwrap();
        session.tick(1_000).unwrap();
        assert!(session.drain_effects().is_empty());
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Cancelled);
    }

    #[test]
    fn hardware_binding_ignores_late_ack_after_lens_replacement_and_times_out_safely() {
        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, None)
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(second.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        session.inner.lock().unwrap().links[0].snapshot.generation += 1;
        let request = r1::decode_frame_struct(&first.data, None, true, true).unwrap();
        let ack = r1::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
        session
            .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 92)
            .unwrap();
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);

        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(first.effect_id, 5, None)
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        session.tick(10_001).unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        session
            .report_effect_result(second.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Submitted);
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);
    }

    #[test]
    fn early_hardware_ack_waits_for_second_write_and_survives_callback_race() {
        let session = hardware_binding();
        let first = session.drain_effects().pop().unwrap();
        let request = r1::decode_frame_struct(&first.data, None, true, true).unwrap();
        let ack = r1::encode_ack(&request, &[0], 0, "firmware", None).unwrap();
        session
            .receive_notification(DeviceRole::R1, 5, crate::R1_NOTIFY.into(), ack, 1)
            .unwrap();
        assert!(!session.snapshot().ring_ownership.linked_to_glasses);
        session
            .report_effect_result(first.effect_id, 5, Some("callback failure".into()))
            .unwrap();
        session.tick(1).unwrap();
        session.tick(91).unwrap();
        let second = session.drain_effects().pop().unwrap();
        session
            .report_effect_result(second.effect_id, 5, None)
            .unwrap();
        assert_eq!(session.snapshot().r1_action.phase, R1ActionPhase::Succeeded);
        assert!(session.snapshot().ring_ownership.linked_to_glasses);
    }
}
