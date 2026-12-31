# Driving a G2 session from a platform adapter

Use the common Glasses trait for display and input. For G2 settings, audio,
local pages and ring operations, add the host runtime to the Rust crate
that owns your BLE adapter. The dependency alias below is the name used
by the example.

```toml
[dependencies]
even_sdk = { package = "glasses-session", path = "drivers/session" }
```

Adjust the relative path from your manifest. The package is unpublished.
The Swift and Kotlin tutorials expose the common interaction. The additional
session types are available to Rust callers of the device-specific crate.

## Start the event loop

The following example emits a scan request. The platform supplies the time
and actual devices. No connection or write completes until the adapter
reports its result.

```rust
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
```

Run `cargo run -p glasses-session --example scan` to check the example.
Replace the sample timestamp with Unix seconds and the local UTC offset
in minutes. Feed monotonic milliseconds to tick and receive_notification.
Schedule the next wakeup from next_deadline_ms. Drain effects after each
callback and timer tick. Dispatch platform calls outside the session.

| Effect | What the adapter reports |
| --- | --- |
| StartScan, StopScan | Report each advertisement with report_discovered and scan failure with report_scan_failed. |
| Connect | Use the device ID from discovery. Return the generation and negotiated MTU to report_connected. |
| Subscribe | Subscribe to the requested characteristic and call report_subscribed. Preserve the characteristic on every notification. |
| Bond, Unbond | Ask the OS for the operation and call report_bonded or report_unbonded. |
| Write | Send the bytes with the requested response mode. Call report_effect_result with the original effect ID and generation. |
| Disconnect | Report closure with report_disconnected. Use report_transport_lost for an unexpected loss. |

## Select peers and observe completion

Pass the discovered role and stable platform identifier to connect. Keep
separate connections for the two lenses. Connect the optional ring only
when its features are needed. Do not reuse a generation after a retry.
Wait for the required links to reach LinkPhase::Ready before sending an
action. A successful perform_action can mean the operation was queued.
Read snapshot and drain_events to observe later acknowledgement or failure.

See the [three-peer integration test](../testing/session-tests/tests/session_parity.rs)
for a complete transport exchange. The [action inventory](inventory-actions.md)
lists source identifiers. Use [the migration ledger](migration.tsv) to
distinguish local dispatch checks from firmware observations.

The host library does not provide the OS radio, device firmware updates,
an account service or a general speech model. Offline sample services are
explicitly labeled. Avoid logging unfiltered transport payloads.
