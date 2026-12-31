//! Observable dispatcher behavior at 09bc6bb before any peer connects.
//! This fixture contains only synthetic host results. No BLE replies are injected.
use even_sdk::CompanionSession;
use std::collections::BTreeSet;

#[test]
fn offline_dispatch_matches_the_reference_for_each_rust_action() {
    let mut seen = BTreeSet::new();
    for row in include_str!("data/offline-actions.tsv").lines() {
        let (id, expected) = row.split_once('\t').unwrap();
        assert!(seen.insert(id), "duplicate action {id}");
        let session = CompanionSession::new();
        session.set_clock(1_700_000_000, 0).unwrap();
        let result = session.perform_action(id.into(), "{}".into());
        let effects = session.drain_effects();
        assert_eq!(format!("{result:?}\t{}", effects.len()), expected, "{id}");
    }
    assert_eq!(seen.len(), 157);
}
