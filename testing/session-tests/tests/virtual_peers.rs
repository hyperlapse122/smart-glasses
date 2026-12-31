use even_testkit::{DeviceRole as Role, LinkPhase, Rig};

#[test]
fn retrying_the_command_lens_preserves_the_other_two_connections() {
    let mut rig = Rig::new();
    rig.connect_all().unwrap();
    let original = rig.session().session_report();
    rig.session().disconnect(Role::G2Right).unwrap();
    rig.settle().unwrap();
    rig.session().retry(Role::G2Right).unwrap();
    rig.settle().unwrap();

    let report = rig.session().session_report();
    assert_eq!(report.operations, original.operations);
    for link in original.links {
        let current = report.links.iter().find(|l| l.role == link.role).unwrap();
        assert!(current.ready);
        if link.role == Role::G2Right {
            assert!(current.generation.unwrap() > link.generation.unwrap());
        } else {
            assert_eq!(current, &link);
        }
    }
}

#[test]
fn a_cancelled_connection_cannot_revive_when_the_host_reports_success_late() {
    let mut rig = Rig::new();
    rig.connect_all().unwrap();
    let left = || {
        rig.session()
            .snapshot()
            .links
            .into_iter()
            .find(|l| l.role == Role::G2Left)
            .unwrap()
    };
    rig.session().disconnect(Role::G2Left).unwrap();
    rig.session().retry(Role::G2Left).unwrap();
    let generation = left().generation;
    rig.session().disconnect(Role::G2Left).unwrap();
    let cancelled = left().generation;
    assert!(cancelled > generation);
    rig.settle().unwrap();

    rig.session()
        .report_connected(Role::G2Left, generation, 247)
        .unwrap();
    rig.settle().unwrap();
    for link in rig.session().snapshot().links {
        if link.role == Role::G2Left {
            assert_eq!((link.phase, link.generation), (LinkPhase::Idle, cancelled));
            assert!(!link.authenticated && !link.time_synced);
        } else {
            assert_eq!(link.phase, LinkPhase::Ready);
        }
    }
    rig.session().retry(Role::G2Left).unwrap();
    rig.settle().unwrap();
    assert!(rig.session().session_report().links.iter().all(|l| l.ready));
}
