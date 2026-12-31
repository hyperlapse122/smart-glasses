# Even G2 + R1 firmware emulator

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/emulator/README.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

Rust implementation of the Even G2 and R1 emulator. It executes unmodified Even G2/R1
firmware on Renode-emulated boards. One session core powers:

- the `even-emu` CLI, local HTTP/SSE API, and stdio JSON-lines agent protocol;
- Kotlin/JVM and macOS Swift tests via the UniFFI host library
- the native GPUI workbench and the raw GATT WebSocket bridge
- a separate localhost controller for Android and iOS tests

[Run native test fixtures](consumer.md).

The [firmware support table](features.md#firmware-support) lists what the firmware covers for binding, audio and updates. Renode runs one G2 board with a modeled UART peer by default. Set `EVEN_G2_DUAL_FIRMWARE=1` to run both lenses in separate processes linked over UART0. This exposes left-lens firmware microphone notifications at the wire boundary.

The emulator package itself stores, fetches, and bundles no firmware. Official Even
firmware binaries remain Even Realities property and are not committed or redistributed
here. Supply authorized firmware inputs to the emulator. The default cache
is `$HOME/.cache/odd-realities/firmware`; the test helper also honors
`EVEN_FIRMWARE_CACHE` and `EVEN_FIRMWARE_DIR`. Supply runtime paths through
`--firmware-dir`, `--g2-bundle`/`--g2-main`, `--r1-app`/`--r1-dat`, or the `EVEN_*`
environment variables. With none of them, every surface uses the newest cached firmware.
Missing firmware fails with an explicit `FirmwareUnavailable` error.
`--g2-boot` is accepted as experimental bootloader metadata for the recipe in
`assets/renode/g2/boot-bootloader.resc`; normal execution requires `--g2-bundle` or
`--g2-main`.

## Rust workspace

| Crate | Role |
|---|---|
| `even-emulator-core` | CRC/schema protobuf, G2 frame/hub/OTA/services, R1 frame/DFU, framebuffer render, session, config, firmware inspector, Renode backend |
| `even-emulator-cli` | `even-emu` CLI, std-only HTTP/SSE server, stdio protocol |
| `even-testing` | UniFFI host fixture and mobile control listener |
| `even-protocol` | Shared frame codecs, schemas and service encoders |
| `even-emulator-bridge` | Raw WebSocket GATT service |
| `even-emulator-gpui` | Headed GPUI 0.3 + gpui-kit 1.0 device workbench |

Use the pinned Rust toolchain. On NixOS hosts where
GPUI's Linux native dependencies are not in `pkg-config`, use
`scripts/emulator/with-linux-deps.sh`.

## Feature surface

G2: DevCfg (auth, role, ring connect/unpair, time sync, heartbeat, restart, factory
reset), G2Setting, Dashboard, DashboardExt, Menu, Notification/whitelist/EFS, Translate,
Teleprompt, EvenAI (wake/VAD/ask/analyse/reply/agents/history/skills), Navigation,
Transcribe, Conversate, Quicklist, SyncInfo, Health, Logger, Tracepoint, Note,
AudioReport, ModuleConfig, Terminal, GlassesCase, RingRelay, EvenHub (pages/text/list/
image/menu/audio/IMU/events), BLE OTA (EVENOTA 4096 B blocks), EFS file service,
microphone LC3 stream, Hey Even codec UART boundary, touch/IMU/ALS/battery/case/ring
inputs.

R1: v2 system (device status/info, wear, user, time, touch, pairAuth, advStart/
linkToGlasses, algoKey, settings, SN, power, pairDelete, deleteRingInfo, heartbeat),
health (HR/SpO2/HRV/temperature/activity/sleep/vivo/point/all-day/daily/test/forceAwake/
reportEnable), sportState, sensors and synthetic profiles, FAL/FDS storage, Nordic Secure
DFU.

The `features` command and `GET /api/features` report the capability set of the running
firmware. The built-in schema supplies 318
message definitions, including the Even AI wake event and EvenHub menu and image messages.
Use `GET /api/schema/messages` and `GET /api/schema/message?message=...` to inspect the
running schema. Session APIs return an error for missing definitions. Some legacy
`g2::services` builders can return empty bytes, so check the result before a write.

## Architecture and documentation

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — layers, protocols, devices, surfaces
- [Agent interface](agents.md) — agent methods, HTTP/stdio conventions
- [Feature map](features.md) — feature map per device
- [Native testing](consumer.md)
- [Firmware executor](executor.md) — Renode executor and board models
- [Verification](verification.md) — verified commands and evidence
