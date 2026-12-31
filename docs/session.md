# Driving a G2 session from a platform adapter

Use the common Glasses trait for display and input. For G2 settings, audio,
local pages and ring operations, add the host runtime to the Rust crate
that owns your BLE adapter. The dependency alias below is the name used
by the example.

```toml
[dependencies]
even_sdk = { package = "smart-glasses-even-session", path = "crates/session" }
```

Adjust the relative path from your manifest. The package is unpublished.
The Swift and Kotlin tutorials expose the common interaction. The additional
session types are available to Rust callers of the device-specific crate.

Use the [in-memory test kit](../testing/even-testkit/README.md) to exercise
the session before you wire up Bluetooth. The [reconnect tests](../testing/session-tests/tests/virtual_peers.rs)
show how to retry one device and simulate a late callback.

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

Run `cargo run -p smart-glasses-even-session --example scan` to check the example.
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
| Disconnect | For a firmware_profile release call report_g2_firmware_release with its effect ID. Otherwise report closure with report_disconnected. Use report_transport_lost for an unexpected loss. |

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

The host library does not provide the OS radio,
an account service or a general speech model. Offline sample services are
explicitly labeled. Avoid logging unfiltered transport payloads.

## Install a pinned release

The device-specific Rust session owns the update state machines. The
platform owns BLE, the file cache and the user's decision to install.
Read the selected release through `firmware::cache::FirmwareCache` and
check the target before opening an update transport. Use regular files
in the cache. Symlinks are rejected. Never put the bytes into logs.

### G2

Use `start_g2_firmware_install(role, device_id, version, bundle)` for a
dedicated connection. Select one lens per call. Finish or cancel other
app operations first. The dedicated path releases existing links before
connecting. For each disconnect with `firmware_profile`, finish the OS
operation and call `report_g2_firmware_release(effect_id, error)`. An
ordinary disconnection callback cannot complete that release. Set a
platform timeout and report failures even when no session timer is due.

For an existing ready connection, call `report_g2_ota_capability` with
the connection generation and the supported OTA and batch flags before
`start_g2_firmware_update`. Subscribe on the requested characteristic.
Serialize subscriptions and drain outstanding callbacks before restarting
on a shared link. Send an `ota_block` as an ordered batch and return one
receipt for the effect. Keep processing notifications and ticks. Report
write completions before the corresponding notifications when the
platform delivers them together. Keep navigation and other writes off
the update link.

Use `action.firmware.cancel` before the final acceptance. A host cancel
cannot undo a device reboot. Inspect `g2_ota_phase` and `g2_installation`
in the snapshot. After reboot, reconnect and obtain fresh settings from
the right lens. Only `Confirmed` establishes a matching version for the
target. An accepted transfer alone cannot do that.

### R1

The R1 update is a host operation. Resolve the peer with
`r1_firmware_target`. Use `R1DfuEntry` to request release of the normal
ring session, enter the bootloader and reconnect. Complete each effect
with its ticket and generation. Use `R1FirmwareTransfer::new` with the
matching version, signed init packet and application. Drive `next_write`,
`write_completed` and `notification` with monotonic milliseconds. Check
`progress` and forward the terminal result to `report_r1_firmware_result`.
Cancel the active owner on user cancellation. The ring runs independently
of the lens transfer.

## Native exports

When building the session directly for the reference tests, use
`cargo build -p smart-glasses-even-session --features uniffi`.
A default Rust build has no UniFFI exports. Applications should use the
[app facade](../testing/app/consumer/src/lib.rs) to link all selected drivers.
