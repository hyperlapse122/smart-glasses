# Evidence, hashes, and confidence

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/analysis/evidence-and-confidence.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 4. Items that can only be verified on a physical device

This environment has no BLE adapter, so none of the following is verified yet. When physical-device validation is performed, record the result date, device/firmware version, and capture/log in `knowledge/analysis/` or the corresponding document, then raise the confidence level.

- Simultaneous G2/R1 connection and Android SMP bonding (including the OS confirmation dialog)
- G2 DevCfg AUTH/PIPE_ROLE_CHANGE/TIME_SYNC/CFG_REQ responses and the 15-second heartbeat
- G2 Setting write ack and whether 0/false fields are actually applied
- EvenHub page creation/text/image tiles/REBUILD/IMU/menu/input events/heartbeat
- Even AI session (wake/ASK/REPLY/agents/HISTORY/SKILL) and the microphone LC3 stream
- Android notification → efs_transmit JSON file upload/allowlist check/display
- R1 v2 initialization, health/sport responses, GoMore `getAlgoKeyStatus`/`setAlgoKey` ack and local pkey acceptance
- G2 OTA 2.5.0.14 (hardware validation flag false), R1 DFU 2.5.0.0005
- G2 Hey Even false rejection rate/false acceptance rate by intonation and the `word` value of `codec wakeup`, manual invocation, and trimming behavior
- Actual G2/R1 connection sharing, raw write, and traffic through the ADB bridge

## 5. What the tests prove and do not prove

- The protocol unit tests verify **pure logic in encoders/decoders/parsers/validators/state machines** and fixed vectors. Examples: AA CRC/fragmentation, protobuf round trip/explicit 0, EvenHub/image, EvenAI, R1 v2 CRC/cmdWire/subWire, EVENOTA CRC/bundle, G2 OTA golden frame, R1 DFU packets, GoMore local/RAW/ready JSON, LC3 frame size, DashboardExt layout (including `widgetSeq` field 6).
- `verify_assets.py` checks the G1/G2 schema subset and hashes (362 messages/1,320 fields/135 enums/891 values) as well as firmware metadata provenance, that firmware binaries are not tracked in git, the G2 Hey Even extracted JSON keyword values (`hey_even` 567/100/1, `hi_even` 460/101/1), component hashes, the `parse_proto.py` tag-extraction regression (`widgetSeq=6`, repeated enum order 3/5/4, `aInt64`/`pPS` tags), the cloud API catalog 229 paths/counts by category and SHA-256, method hints 195 paths, OpenAPI 3.1 229 paths/200 operations/30 unknown, operationId uniqueness, response presence, and relative Markdown links in the docs. `extract_cloud_endpoints.py`, `extract_cloud_methods.py`, and `build_cloud_openapi.py` deterministically regenerate the three artifacts from `pp.txt`/`asm`.
- The emulator action matrix runs every app action on Android and iOS and checks each on raw bridge evidence from the original firmware. It has no radio and no OS bonding.
- Neither proves **whether hardware/firmware actually accepts those bytes**. Add vectors to the tests when physical-device captures become available.
