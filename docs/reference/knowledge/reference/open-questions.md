# Unconfirmed items and open questions

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/reference/open-questions.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 1. Hardware/physical device validation

| ID | Question | Current handling | Next evidence | Priority |
|---|---|---|---|---|
| HW-1 | Do simultaneous G2/R1 connection and Android SMP bonding actually work? | v2 SMP `createBond` + `pairAuth` implemented; not verified on a physical device | Physical device logs/bridge traffic | High |
| HW-2 | Are G2 `DevCfg AUTH/PIPE/TIME/CFG_REQ` and the 15-second heartbeat accepted on 2.5.0.14? | Local handshake implemented | Physical device G2 traffic | High |
| HW-3 | Does G2 OTA 2.5.0.14 actually complete (archive `hardwareValidated:false`)? | webflasher verification procedure (4096B blocks) implemented | Physical device OTA logs | High |
| HW-4 | Does R1 DFU 2.5.0.0005 actually complete? | FE59 + buttonless 8EC90003, original `.dat/.bin` sent unchanged | Physical device DFU logs | High |
| HW-5 | Does the firmware accept the R1 local 64-character pkey? | `getAlgoKeyStatus`→`setAlgoKey`, enabled only after ack success | Physical device `setAlgoKey` ack/logs | High |
| HW-6 | Do EvenHub images/text/IMU/menus actually render on the lens? | 4bpp BMP/4096B fragments/success codes implemented | Physical device capture/screen | High |
| HW-7 | Does the G2 microphone LC3 stream/decoding actually work? | L lens `6450/6402` + liblc3 JNI | Physical device PCM/capture | Medium |
| HW-8 | Do Android notification efs_transmit upload and allowlist check actually appear? | JSON/START 93B/CRC implemented | Physical device notification logs | Medium |
| HW-9 | Do real G2/R1 GATT sharing/raw writes over the ADB bridge work? | Only bridge protocol verified on emulator | Physical device `monitor`/`send` | Medium |
