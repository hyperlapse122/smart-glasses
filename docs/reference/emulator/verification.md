# Emulator verification

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/emulator/verification.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

The full script checks the Rust workspace, UniFFI host
fixtures, CLI, firmware inspections, six scenarios and GPUI captures. It requires
Renode, the documented firmware cache and a graphical session. For current
results consult [the run record](../migration/verification.md).

The following observations describe the **source snapshot** and its firmware versions.

## Scenario tests

`bin/even-emu test --all` runs the six bundled scenarios against the firmware and exits 0
only when every check holds (about 10 minutes, mostly `r1_health_roundtrip`). The clicks in
`g2_boot_touch` and `g2_evenhub_page` are checked by the firmware's own touch log line, and
the 30 minutes in `r1_health_roundtrip` by the ring's own heart-rate log line.

The attended mode has been driven only by the gpui-kit driver and by
`cargo test -p even-emulator-gpui --test attended`, not by a person.

## Protocol vectors verified

- CRC16 CCITT-FALSE and MODBUS, CRC32 IEEE, and CRC-32C vectors, including `crc32c(&[b'A';64]) == 0x405C3FFE`.
- G2 AA frame payload `08 0c 10 4f 72 00` gives CRC `0xCC79` and wire bytes `79 CC`. Fragmentation of 231 B yields `[2, 229]`. Schema-driven protobuf preserves explicit zeros and unknown fields.
- G2 DevCfg auth protobuf `080410651a0408011004`. This test used an external schema; the bundled schema is a limited subset.
- R1 v2 frame encoding, init packet parsing and the DFU target state machine (`r1_frame` and `r1_dfu` tests).

## Executor evidence from the external firmware cache

Firmware binaries remain Even Realities property and are not committed or redistributed here. They are downloaded on demand from pinned official URLs after hash verification into `$HOME/.cache/odd-realities/firmware` (`EVEN_FIRMWARE_CACHE` or `EVEN_FIRMWARE_DIR` overrides). The emulator package stores, fetches, and bundles no firmware at runtime. Required Renode verification ensures the cache before tests; optional fixture tests skip with an explicit absent-cache message.

### G2 (Renode, 2.5.0.14 bundle)

Tests: `renode_g2`, `renode_g2_display`, `renode_g2_io`, `renode_g2_audio`, and the G2 part of `renode`.

- No firmware fault. EM9305 HCI init reaches `EM9305 reset status = 0`, `am_devices_em9305_init status:0x0, need_force_dfu:0`, and `BLE FW Ver: 4.4.2.0`. HCI Reset returns `04 0e 04 01 03 0c 00`; Read Local Version returns `04 0e 0c 01 01 10 00 09 00 00 09 59 00 00 00`.
- Shell `singleStart 1` starts the UI. Nema lists reach 305 and kicks 796. The display-buffer lock timeout is gone.
- Nema rasterization writes `fb_a4.bin` (82,944 bytes, 4,167 non-zero bytes, 23 unique byte values, SHA-256 `2e6245f6fbb1da8552b2f7d9d1efe85a5fdd028f08a728bcf3ebf7cb582e295d`), `drawbuf_l8.bin` (165,888 bytes), and `fb_panel.bin` (153,600 bytes). `frame_4bpp` equals the captured framebuffer; `frame_png` is a valid 576x288 PNG encoding the same pixels.
- MSPI0 CQ/DMA and hongshi a6n-g panel responses complete the display-buffer transfer. NVIC routes MSPI0 as IRQ20.
- CY8C4046 touch at IOM5/0x0C returns threshold ACK and `tp version:1.0.0.0`. Injected gestures toggle GPIO27 IRQ56, produce `REPORT enqueue` and `REPORT read` entries, and reach firmware `I/touch.ges ... slider:(0x04)SLIDER_EVENT_SINGLE`.
- `send_wire` phone AA frames round-trip over EM9305 IOM6 HCI and GATT 5450. DevCfg auth returns firmware notification `aa12a40801018000080410651a00d00d`. Non-AA payloads return explicit errors.
- GX8002 UART3 BUXX responder answers `DMICOpen` and `I2SOutputCtrl`. Firmware logs `DMICOpen success`, `I2SOutputCtrl success: ON`, and `codec mic state: 0x0001`.
- Injected 3,200-byte mono PCM16LE writes through I2S0 DMA into firmware buffers. The firmware decodes the sample bytes at `0x2035b788`, advances its packet counter at `0x20078d6c`, and logs `codec audio check pass`. PDM0 injection advances PDM completions and bytes_written.
- Codec UART3 capture and RX injection, IMU and ALS I2C register hooks, and shell `input`/`sinput` paths are verified.

### R1 (Renode, 2.5.0.0005 application.bin and application.dat)

Tests: `renode_r1`, `renode_r1_board`, `renode_r1_sensors`, `renode_r1_dfu`, `renode_r1_touch`, and the R1 part of `renode`.

- No firmware fault. Firmware logs `APP B210 START`, `proto_register_ble_recv_callback`, `proto_port_init`, `ble version`, `VER25005`, and device name `EVEN R1_*`.
- After CCCD subscription, firmware emits pairAuth ack `00a28e2f0364016434120300080d00632b00` and deviceStatus response `00a81c09d164016434120300011300784654020100000000` through `sd_ble_gatts_hvx`. `sd_ble_gatts_value_get` reads stored values.
- pairDelete reboots the ring with SYSRESETREQ: the application boots again from the boot snapshot, flash, RAM, and GPREGRET keep their contents, RESETREAS reads SREQ, ring time runs on, and the phone pairs again. A completed DFU boots the application it received, which answers pairAuth. A reset with `0xB1` in GPREGRET enters DFU mode. A boot that resets 4 times fails with a clear error instead of recursing. A flash page erase reaches the flash file for the whole page. The SAADC writes a reading on `TASKS_SAMPLE` and nothing on `TASKS_STOP`.
- SMP completes: firmware logs `PM_EVT_CONN_SEC_PARAMS_REQ`, `phone connect:PM_EVT_CONN_SEC_SUCCEEDED`, and `pair auth: security succeeded, report success`. SVC calls `0x7F` and `0x86` are observed.
- FE59 buttonless write `0x01` returns indication `200101` on handle `0x0F10`. Firmware logs preparation, disconnect, `DFU enter caller=6 reason=1`, and `Shutdown complete.`. Snapshot reports `r1.dfu.mode=bootloader`.
- The shipped package has no bootloader image, so after the shutdown the core sleeps in the stand-in MBR at `0x8`. The modeled Secure DFU transport validates shipped `application.dat`, transfers the first 240 B of `application.bin` with PRN and CRC, and completes a full small signed init plus 45 B firmware transfer with version `2.5.0.0006` and progress `1.0`.
- PMIC logs `Chip ID is right 0xA0` and `YHM2710_init success`. GH3X2X PPG logs `success ppg init` with status and FIFO injection. QMA6100 model counters record firmware chip ID reads and init writes, and no `acc fault` log appears.
- IQS7211E logs `IQS7211E_Init_finished` and `service_touch_open: source=3`. The touch runtime test injects 28 gesture frames and verifies IRQ entries, report reads, and firmware `PRESS`, `SINGLE_CLICK`, `DOUBLE_CLICK`, `LONG_PRESS`, `LONG_RELEASE`, `TAP_LONG_PRESS`, `SLIDER_UP`, and `SLIDER_DOWN` logs.
- Vital injection through modeled sensor paths produces firmware logs and health notifications for HR `0x48`, SpO2 `0x60`, and HRV `0x40`, plus temperature `30500`, steps `4321`, `wear_status:1`, and `sleep candidate wear=1`. HR, SpO2, and HRV use the firmware result-reader hook; `gh3_push` and `gxt_temp` counters cover the GH3X2X FIFO and GXT310X model paths.
- Run directories are private per-session temp dirs. Explicit `storage_dir` uses an OS-held advisory lock for the active session; a second concurrent session fails explicitly, and a crashed session releases the lock automatically. A session without firmware fails explicitly.
- Monitor-bound R1 inject strings validate hex and reject quotes, backslashes, and control characters. R1 SMP queues `SEC_INFO_REQUEST` on `0x7F` and completes `AUTH_STATUS`/`CONN_SEC_UPDATE` only on `0x86`. Notifications queue `HVN_TX_COMPLETE`; indications queue `HVC`. MSPI1 PIO completion sets the `0x18C0` status bits and raises IRQ21.

See `docs/emulator/renode-g2.md` and `docs/emulator/renode-r1.md` for commands, register details, and remaining boundaries.
