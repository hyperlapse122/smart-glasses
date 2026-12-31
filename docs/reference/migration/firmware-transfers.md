# Firmware transfer boundaries

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/firmware-transfers.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The packages contain transfer code. A developer must supply authorized release files separately. Never commit an application, DAT, bundle or captured flash image. The firmware manifest and retrieval instructions specify the expected inputs.

## R1

Use the public `R1FirmwareTransfer` binding once the host has established a bootloader connection and subscribed to its control characteristic. Create a fresh instance on each connection. The implementation accepts a matched application and signed init packet for 2.5.0.0005 or 2.5.1.0007. It checks version-specific length and SHA-256 pins, the init metadata, hardware 52, application version 3 and the application digest. Signature presence is part of the packet check. This does not implement a separate verification of a manufacturer signing chain.

```kotlin
import dev.h82.evenrealities.bindings.R1FirmwareTransfer

val update = R1FirmwareTransfer("2.5.1.0007", initPacket, application)
val first = checkNotNull(update.nextWrite(nowMs))
check(first.withResponse)
// Pass first.characteristic and first.data to the bootloader transport.
// Call update.writeCompleted(first.ticket, null, nowMs) after success.
// Deliver control notifications with update.notification(bytes, nowMs).
```

```swift
import EvenRealities

let update = try R1FirmwareTransfer(
    version: "2.5.1.0007", initPacket: initPacket, application: application
)
if let first = try update.nextWrite(nowMs: nowMs) {
    precondition(first.withResponse)
    // Send first.data to first.characteristic on the bootloader connection.
    // Call try update.writeCompleted(ticket: first.ticket, error: nil, nowMs: nowMs).
    // Deliver replies with try update.notification(bytes: bytes, nowMs: nowMs).
}
```

These excerpts show the first operation, not a firmware installer. Use one monotonic millisecond clock. Call `nextWrite` after each callback and periodically while waiting so the ten-second deadline can expire. A nil result can indicate an outstanding write, a receipt, a settle delay, or a terminal state. Inspect `progress()` for the phase, image, offset, attempt, deadline for the next write and error. Serialize writes, use the indicated response mode, and ignore notifications from older connections. On failure supply the error to `writeCompleted`. On cancellation call `cancel()`, release the connection and close Kotlin bindings. Cancellation cannot undo a completed flash operation.

The Rust controller sets PRN, checks SELECT boundaries, resumes matching prefixes, rewinds a damaged data object, paces the first data write, checks CRC, and executes objects. The Kotlin updater and Swift updater handle the buttonless probe, subscription, reconnection and cancellation. See host checks and remaining limits.

Run the host integration with both releases present.

```sh
cargo test --release --locked -p even-testing --test r1_update -- --ignored --nocapture
```

The test boots 2.5.0.0005 in Renode. It enters the emulator's DFU mode directly. The original firmware distribution lacks the bootloader, so the same Nordic endpoint model as the reference processes control and data messages. Renode then boots the installed 2.5.1.0007 image. The test compares bytes, requires a pairing acknowledgement, closes the session, reopens persistent storage and requires a second acknowledgement. This does not exercise phone discovery, buttonless switching or a physical bootloader.

## G2

The public `startG2FirmwareInstall` operation verifies the bundle and chooses an already identified lens by role and optional device ID or advertised address. A blank ID prefers the linked device and falls back to a scan result. The core releases the active lens connections, waits for tagged disconnect completions, and opens a dedicated firmware connection. It subscribes to the data and control notifications, settles for 2.5 seconds, then starts at sequence 1. A new BEGIN attempt gets a fresh transport generation. One interrupted data transfer can restart before END, starting with the first component. An outstanding END is never replayed on timeout. Only explicit cancellation or shutdown stops an installation when a normal session role is released.

On this dedicated link the acknowledgment opcode selects the outstanding command, matching the source contract. The peer's sequence echo has not been verified on hardware. The existing shared-link `startG2FirmwareUpdate` API checks both opcode and sequence. Both modes use the same transfer engine. The installation tests cover stale completions, cancellation during release, failure to release a link, retry limits, wrong-side selection, a sequence offset of seven, and a restart between components. An accepted transfer alone does not verify the installed image. Use a new connection and inspect the version report.

The session accepts the `action.firmware.g2-ota` action. Its coordinator checks the pinned bundle, waits for matching sequence and opcode, and bounds retries. The lens data service uses separate control and block fragments. The retry test changes the first data byte of the first block fragment, leaves the control opcode intact and checks status 3 against an actual running lens.

```sh
cargo test --release --locked -p even-testing --test g2_update -- --ignored --nocapture
```

This test checks a damaged upload. Three additional WebSocket GATT cases ran against original G2 firmware in Renode in 387.46 s. Firmware acknowledgements record the service, opcode, sequence and status. These tests use the original small, non-installable transfer fixtures and do not certify an installed release.

| Target and fault | CRC errors | Components accepted | SDK result |
| --- | ---: | ---: | --- |
| Left, one damaged block | 1 | 6 | Complete after retry |
| Right, every attempt damaged | 9 | 0 | Failed with component_failed and CRC_ERR |
| Right, clean multi-block | 0 | 6 | Complete |

```sh
EVEN_REQUIRE_RENODE=1 cargo test --locked -p even-testing --test session fixture_ota -- --ignored --test-threads=1 --nocapture
```

The fixture entry point is enabled by a host test dependency. It is excluded on Android and iOS. The release validator rejects both fixtures. Full installation and cold boot are tested separately by the Renode bootloader suite.

## Verified installations on Renode

The bootloader run completed five tests in 6,935.32 seconds. It checked both lens targets, a cold boot from installed storage, complete auxiliary and main images, and the earlier release boot. It used the Rust emulator directly.

The separate WebSocket installation record covers the phone session, two Renode lenses, actual GATT notifications, per-component acceptance, ordered writes, stored hashes, a new boot banner and reconnection. The source and target SHA-256 pins are checked before transfer. A new banner must follow the recorded UART offset. If the source banner was already emitted before observation, the source pin still has to match. A conflicting source banner fails the test.

| Firmware change | Target | Ordered block writes per lens | Completed run |
| --- | --- | ---: | ---: |
| 2.4.1.4 → 2.5.0.14 | Left and right | 1,123 | 3,243.70 s combined |
| 2.5.0.14 → 2.5.1.12 | Left | 1,132 | 1,127.76 s |
| 2.5.0.14 → 2.5.1.12 | Right | 1,132 | 1,225.48 s |
| 2.5.0.14 → 2.5.1.12 | Right, after the session release change | 1,132 | 1,904.61 s |

The last line is a repeat. Two initial right-side attempts failed at the old pre-transfer UART assertion. The evidence counts only completed transfers. None of these runs exercised the native app's confirmation screen or physical radios.

```sh
for version in 2.5.0.14 2.5.1.12
do
  EVEN_REQUIRE_RENODE=1 EVEN_G2_CAPTURE_INSTALL=1 EVEN_TEST_G2_TARGET="$version" \
    cargo test --offline --locked -p even-testing --test session official_ota:: \
    -- --ignored --test-threads=1 --nocapture || exit 1
done
```

### Dedicated G2 firmware connections

The dedicated transfer report covers the public SDK's firmware profile over WebSocket to dual-lens Renode. Both lenses started at 2.5.0.14 and booted 2.5.1.12. Each received 1,132 ordered blocks for six components. The tests checked component acceptance, storage and MRAM digests, the post-reboot UART version and reconnection. The right test took 1,792.25 seconds and the left took 2,134.02 seconds.

Two earlier runs failed with `STALE_CONNECTION` after the last block. The bridge had already closed the old link during reboot. The session now recognizes that transition, so it avoids sending a second disconnect for the previous generation. The report records both failures separately. Clearing an active transfer cancels it and clears the reported state under the same session lock. A late callback from that transfer cannot complete a newer installation.

Run the dedicated path with authorized inputs in the [firmware cache](firmware-cache.md).

```sh
EVEN_REQUIRE_RENODE=1 EVEN_G2_CAPTURE_INSTALL=1 EVEN_G2_DEDICATED_LINK=1 \
EVEN_TEST_G2_TARGET=2.5.1.12 cargo test --offline --locked -p even-testing \
  --test session official_ota:: -- --ignored --test-threads=1 --nocapture
```

This evidence covers the Rust client. Mobile UI and physical BLE tests have separate outcomes.
