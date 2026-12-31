# Notification delivery migration

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/notifications.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The Rust `CompanionSession` owns notification policy, recent history, G2 settings, EFS transfers, and EvenHub overlays. G2 settings send notification control and whitelist control before uploading the whitelist. The CRC check uses the original signed protobuf encoding and retains the unsigned CRC in the snapshot. A missing file or failed CRC check triggers one resend. The SDK matches replies by the G2 generation, command, and magic.

Android and Apple can continue to send samples with an explicit ID and epoch timestamp. A sample on a ready physical link uses the notification JSON file. A new app uses a whitelist upload before the notification. A full whitelist or failed file transfer can fall back to an EvenHub overlay. In emulator mode, the SDK refreshes the title and body separately and waits for each transport write. It cancels the overlay deadline when the link closes.

## Native capture contract

The host owns notification listener settings, permission requests, the interruption filter, and durable storage. `notification_snapshot_json()` returns the current preferences, access status, history, queue counts, and EFS status. The host can restore history and ingest captures through `notification_host_event(operation, payload_json)`.

| Operation | JSON fields |
| --- | --- |
| `begin` | Optional `ownPackageId`, `ignoredPackages`, and `acknowledgedSequence`. On the first call, optionally supply `recentNotifications` in newest-first order and `lastNotificationId` from the previous snapshot. |
| `live` and `drained` | `owner` and `events`. Each event requires a native `sequence`, `key`, and `type` of `posted` or `removed`. Posted events include `packageName`, `appName`, `title`, `subtitle`, `message`, and `timeMs`. Removed events need only the three required fields. |
| `access` and `permission` | `owner`, optional `dndFilter`, and optional `status` with `supported`, `available`, `accessGranted`, `permissionGranted`, and `reason`. Send `nativeError: true` if the platform call failed. |
| `settings` | `owner`, `ok`, and optional `reason` from the native settings launch. |
| `dispose` | `owner`. A completion from this owner after disposal leaves capture disabled. |

Read `owner` from the result of `begin` and use it on subsequent calls. Submit `drained` after the first native drain, even if it returned an empty batch. The SDK holds live events until that first drain so it can merge both sources in sequence order. Acknowledge the returned `captureCursor` in the native queue so the next session starts after previously accepted captures. Apply `captureEnabled` to the OS listener when preferences or ownership change. The session processes captures on its normal ticks.

Save `recentNotifications` and `lastNotificationId` together. A recent record contains `id`, `timeMs`, `appName`, `title`, and `message`. The SDK stores the latest twelve records and retains restored IDs.

## Verification boundary

The Rust integration tests use a fake G2 peer to check outgoing frames and control transport completion. They check the EFS failure status, cancellation, and late C5 replies, and drive native capture inputs through the SDK's host contract. They also check DND filtering, history restoration, permission outcomes, and overlay replacement and failure.

The original test at line 1230 exhausts the TypeScript link's concurrent magic pool. Rust uses one notification command slot on the G2 right link. The Rust test checks that a competing notification command or EFS upload emits no write while that slot is occupied. The unit test checks that other G2 commands cannot draw the active notification magic as the counter wraps.

The fake-peer tests establish Rust behavior. Native permission screens, native feedback presentation, and firmware display output require platform verification.
