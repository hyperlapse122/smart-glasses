# Local G2 apps and EvenHub images

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/local-hub.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The Rust SDK exposes `hub::local` through UniFFI. `LocalHubEngine` keeps notes, quicklist items and the current custom teleprompt script. It works before the glasses connect. Hosts pass the current Unix milliseconds and the time-zone offset at that instant. The engine formats the clock for en-US and ko-KR and uses the existing month-day clock format for other locales.

The host reads durable storage before calling `restore`. After a successful note or quicklist change, it writes `persisted_json`. The payload contains version 1, notes and quicklist rows. IDs are decimal strings so that JavaScript-era data can round-trip signed 64-bit values. The engine validates the legacy shape, normalizes text, and checks the same capacity on import and mutation. Load and save failures can be reported through `set_persistence_error`. Store operations and write ordering belong to the host.

`CompanionSession::sync_local_hub_notes` publishes the engine's note snapshot to the existing session note service. That service requires unique IDs and retains its UTF-16 limits for individual note fields. `quicklist_sync_packet` uses the existing quicklist wire encoder and preserves a 64-bit millisecond timestamp. The host still chooses when to publish or send local changes.

`prepare_local_hub_image` accepts ARGB, RGBA, PNG and EvenHub BMP inputs. Hosts can configure the 2 MiB gallery input limit. The SDK checks the limit before decoding and scales large images to fit 576 × 256. PNG decoding checks the dimensions, exact inflated length, checksums and transparency at the source bit depth. The preview uses the lens's four-bit grayscale levels. `CompanionSession::show_local_hub_image` sends the prepared image through the existing EvenHub queue. That queue waits for the create ACK before writing a fragment and waits for each fragment ACK before advancing.

## Verification and scope

`cargo test --locked -p even-sdk --test local_hub` exercises local data, legacy JSON, PNG and BMP inputs, and a full image transfer using simulated GATT replies. It checks transport fragment bytes against the BMP tiles returned by the preview API. The existing hub unit tests cover malformed ACKs, heartbeat timing, cancellation, rebuild and shutdown. Native gallery pickers, native persistence, generated bindings and physical lenses remain outside this verification. The retired React Native owner's presentation fields and app stream timing require separate parity checks.
