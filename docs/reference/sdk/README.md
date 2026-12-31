# EvenRealities SDK status

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `crates/even-sdk/README.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

EvenRealities is an independent, unofficial SDK for Even Realities G2 glasses and the R1 ring. It is not affiliated with the manufacturer. This crate exposes a Rust session and supporting codecs through UniFFI. Native applications supply the BLE or WebSocket transport.

## Transport contract

Create `CompanionSession`, set the device clock and offset with `set_clock`, then call `start_scan`. Execute every effect returned by `drain_effects`. Report discoveries and transport results back to the session using the same role and generation carried by the effect. For write completion, use `report_effect_result` with the effect ID and generation; the older `report_write_result` remains available but cannot drive file uploads. Call `tick` periodically with Unix epoch milliseconds to run response timeouts. A successful `perform_action` means that an operation was queued. A subsequent event, snapshot or error is needed to establish the device outcome.

After G2 control notifications are subscribed, the session asks for the right lens file characteristic or the left lens microphone characteristic. Report each subscription separately. A missing right file characteristic is tolerated. When the right lens subscriptions complete, the session sends G2 authentication, role selection, clock sync and settings requests. When the R1 subscription completes, the session sends pair authentication and clock sync. Report received notifications through `receive_notification` and consume `drain_events` for decoded G2 payloads, raw R1 frames and raw G2 microphone packets.

Android hardware transports can call `set_bond_supported(true)` before connecting R1. The session emits `Bond` and waits for `report_bonded`. A failed OS bond is recorded and R1 pairing still proceeds, as in the source implementation. Call `request_unbond` and report the result with `report_unbonded` when an application explicitly needs OS unpairing. Emulator and iOS transports leave bonding disabled.

Use `disconnect` to end one link and `retry` to reconnect its last device. Use `shutdown`, execute its remaining disconnect and scan-stop effects, then release the generated UniFFI object. The session checks connection generations on incoming callbacks. For an unexpected socket loss, the transport can call `report_transport_lost` for each affected role. A retryable loss on a ready role queues a fresh connection with a new generation. A failure while connecting is reported and can be retried explicitly.

## Known gaps

- The original example's complete feature state, storage, event presentation and 154 actions are not yet available from this crate.
- Negotiated MTU failure handling, bounded operation queues and full cancellation semantics remain incomplete. Automatic socket recovery has not yet been verified against a live mobile transport.
- Mobile file, firmware and audio stream lifecycles need end-to-end integration. Raw transfer helpers do not establish that an update is safe. EFS path blank handling and several portable JSON edge cases still differ from the source; the source test mapping records only fully transferred declarations.
- R1 firmware-specific support and Android OS bond behavior require validation. iOS exposes no application-controlled OS bond API.
- The native transport must handle permission changes, device discovery, network lifecycle and platform-specific errors.
- Physical G2 and R1 BLE behavior has not been verified by these tests.

For R1 module history, `perform_action("action.glassapps.r1-health-request-history", {"firmwareVersion":"..."})` sends heart-rate, SpO2, HRV, activity, sleep, temperature and all-day activity requests in order. It skips temperature for R1 2.5.0.0005 and 2.5.1.0007, whose firmware does not acknowledge that request; on 2.5.0.0005 the all-day query completes after its transport write rather than an unavailable acknowledgement. Individual rejected or timed-out requests are accumulated while later requests continue; `SessionSnapshot.r1_action` reports the final result. Health test commands first obtain the connected R1's firmware version, use its documented method bits, and await the transport write for force-awake on these two firmware versions. This status contains only command identifiers and optional provisioning metadata, never the supplied pkey. The native host must keep secrets in its own protected storage and persist a user-provided pkey only when the active request's generation, attempt ID, command and serial match a `Succeeded` status. The attempt ID increases for each request in a session and prevents conflating status updates after the wire serial wraps; it does not make the 8-bit wire serial unique or distinguish an extremely late matching wire acknowledgement after wrap.

### Settings completion and cancellation

`enqueue_action` serializes G2 settings writes and refreshes. The running request and queued requests share a limit of three, as in the original role queue. The fourth request returns an error. A queued write takes its companion fields from confirmed device state when dispatched. A delayed response with a different request magic cannot advance this queue.

For individual results call `submit_setting` with a G2 setting write, then await `SettingTicket::await_result` once. Inspect `ok`, `receive_flag` and `error`. A firmware rejection or timeout fails the current write and cancels remaining work. A disconnect, shutdown or dropped session also resolves outstanding tickets. Cancellation before dispatch skips that write and frees capacity. Once bytes have left the process, cancellation can stop the wait but cannot retract the write. Its correlated response still updates session state. Non-settings actions bypass this queue, including ring operations. The lower-level `perform_action` retains immediate overlap rejection.

Settings tests cover per-ticket responses, cancellation, the capacity bound, stale acknowledgements, confirmation ordering and shutdown. [Verified firmware inputs](../migration/firmware-cache.md) and [transfer verification](../migration/firmware-transfers.md) describe separate preparation and installation steps.
