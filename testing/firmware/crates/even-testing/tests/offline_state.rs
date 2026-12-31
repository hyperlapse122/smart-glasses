//! Public offline pairing reports terminal role failures without waiting for the full deadline.
use even_sdk::{CompanionSession, DeviceRole, EffectKind, OfflinePairingPhase};
#[test]
fn failed_roles_become_partial_after_all_attempts_settle() {
    let session = CompanionSession::new();
    session
        .perform_action("action.devices.start-offline-pairing".into(), "{}".into())
        .unwrap();
    session.drain_effects();
    for (role, id) in [
        (DeviceRole::G2Right, "g2_r"),
        (DeviceRole::G2Left, "g2_l"),
        (DeviceRole::R1, "r1"),
    ] {
        session
            .report_discovered(role, id.into(), id.into(), -40)
            .unwrap();
    }
    session.tick(100).unwrap();
    let effects = session.drain_effects();
    let connections: Vec<_> = effects
        .iter()
        .filter(|e| e.kind == EffectKind::Connect)
        .collect();
    assert_eq!(connections.len(), 3);
    for effect in connections {
        session
            .report_transport_lost(
                effect.role.unwrap(),
                effect.generation,
                "transport failed".into(),
                false,
            )
            .unwrap();
    }
    session.tick(101).unwrap();
    let state = session.snapshot();
    assert_eq!(state.offline_pairing.phase, OfflinePairingPhase::Partial);
    assert!(!state.scanning);
    assert!(state.offline_pairing.status.contains("could not"));
}
