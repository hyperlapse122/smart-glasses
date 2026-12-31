# Feature map

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/emulator/features.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The emulator runs the original firmware on Renode. A phone reaches it through the same wire boundary it uses on hardware, and accepts raw wire traffic. A separately supplied schema is needed for the full generic G2 message catalog. The embedded schema supports a limited independently documented subset. What answers is what the firmware implements.

Each device reports hardware boundary coverage in `capabilities` and `executor`. See [`docs/emulator/executor.md`](executor.md), `docs/emulator/renode-g2.md`, and `docs/emulator/renode-r1.md` for verified firmware execution and remaining boundaries.

## Firmware support

| Operation | Behaviour |
|---|---|
| R1 binding in Example | Firmware pairAuth establishes the modeled bond for Example. Binding uses both synthetic lens addresses and requires a firmware acknowledgement. OS bonding stays skipped. |
| G2 audio | Dual firmware exposes left ATT notifications on `6450/6402`. The transport test checks payload integrity, not decoded sound quality. |
| G2 update | The original bootloader test transfers six components to each lens, installs the main application in place from 2.4.1.4 to 2.5.0.14 and verifies reset and cold boot. Enable the dual OTA bridge for per-lens OTA and automatic reset. |
| Charging case | Insertion sends a UART2 poll and the G2 firmware replies. Removal clears the modeled docked state. |
| R1 update | Firmware enters DFU, then a modeled bootloader handles transfer. With explicit storage, a successfully booted image persists across sessions. |

Clients use the [GATT bridge](gatt-bridge.md). Writes must fit ATT MTU minus three bytes. Notifications arrive whole by default. Enable `--strict-notification-mtu` to drop oversized notifications. The bridge does not verify physical radio behavior.

### G2 case lifecycle

`case_insert` accepts integer `soc` (0 to 100), boolean `charging`, and integer `lid_status` (0 or 1). Use `case_remove` with an empty object. Snapshots expose numeric `g2.case.in_case`. It is 1 after insertion and 0 after removal or reset. Repeated commands leave the state as it is and emit no additional `case` transition event. Insertion payloads are validated even on a repeat.

Run the case lifecycle scenario from the repository root. It uses the configured G2 firmware bundle.

```sh
bin/even-emu run --scenario-name g2_case_lifecycle
```

The run ends with `g2.case.in_case` set to 0 and one `inserted` and one `removed` event on the `case` channel. The `charging` field describes the case status. The power scenario models both contacts, depletion and right-lens charging.

## Coverage

The original firmware image runs unmodified. Verified boundaries include G2 Nema rasterization and panel capture, CY8C4046 touch, EM9305 HCI/GATT phone AA round trips with legacy SMP encryption, GX8002 codec with I2S0/PDM0 mic capture, IMU/ALS I2C hooks, and R1 GATT notifications, SMP security completion, FE59 buttonless entry with modeled Secure DFU transport, PPG/accel/PMIC/touch/temp/NFC devices, and vital injection through modeled sensor paths. See the [execution boundaries](executor.md) and [verification record](verification.md).
