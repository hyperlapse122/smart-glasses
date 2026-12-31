use even_sdk::{CompanionSession, EffectKind, SdkError};

fn main() -> Result<(), SdkError> {
    let session = CompanionSession::new();
    session.set_clock(1_700_000_000, 0)?;
    session.start_scan()?;
    let effects = session.drain_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].kind, EffectKind::StartScan);
    session.stop_scan()?;
    assert_eq!(session.drain_effects()[0].kind, EffectKind::StopScan);
    session.shutdown();
    Ok(())
}
