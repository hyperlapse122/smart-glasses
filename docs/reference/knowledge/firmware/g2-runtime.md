# G2 firmware runtime, boot, peripherals, and audio

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/firmware/g2-runtime.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 1. Components and ISA

| Component | Format/size | Load/entry | Notes |
|---|---|---|---|
| `s200_main_app.bin` | raw 3,808,084B (`0x3A1B54`), ELF `.text` offset `0x54` | `0x438000`–`0x7D9B54`; SP `0x2007FB00`, reset `0x608C0E` | ARM Thumb-2 CM55 hard-float; `main.elf` `p_offset=0x34` is a broken loader artifact |
| `s200_bootloader.bin` | raw 149,773B (`0x2490D`) | `0x410000`–`0x43490D`; SP `0x2007FB00`, reset `0x432CB2` | CM55 soft-float, IAR init + compressed RAM |
| `codec.bin` | FWPK 329,884B, v`0x0206`, 2 records | GX8002 non-ARM (C-SKY CK804EF, 50MHz, 208KB SRAM, gxNPU V200) | section 1 `0x30` boot/DFU, section 2 `0x958C` BINH FW1/FW2 |
| `touch.bin` | FWPK 34,720B, 1 record | PSoC CY8C4046FNI-class ARM Thumb-1 M0, base `0x0`, SP `0x20002000`, reset `0x4754` | separate touch MCU |
| `box.bin` | `EVEN` 32B wrapper + 55,752B raw | charging case MCU, base `0x08000000`, SP `0x20002C88`, reset `0x08000144` | STM32G0-class, separate MCU |
| `ble_em9305.bin` | 211,948B; header version `0x04040200`, total_length `0x33B70`, record_count 4, erase_pages `0x1D` | EM9305 BLE controller, record targets `0x00300000/0x00300400/0x00302000/0x00302400`, data starts at `0x7C` | separate core/HCI, public ARCv2 EM family |

- Main build strings: `master:v2.5.0.14-0-gcbe7cec193aa`, `Software Version:[2.5.0.14]`, `Dec  1 2026-16:26:39`; source tree `product\s200\app\config\main.c`. **[Confirmed]**
- Codec FWPK section 1 (0x30, 38,236B) is a 32B big-endian UART-boot header (`chip_id=0x8002`, stage1_size `0x2800`, stage1_baud 1.5M, stage2_size `0x6d3c`, stage2_checksum `0x24d441` = byte sum, `32+0x2800+0x6d3c=0x955c`). Section 2 contains two BINH images (`0x55AA55AA`, version `0x206`, stage1_size `0x3000`, load `0x20000000`): **[Confirmed/Proposal]**
  - FW1 at section2 offset 0 (flash offset 0, XIP `0x10200000`, `+0x0C=0xD0BC`): vector entry0 `0x10000100`, default `0x10000130`, XIP stage2 `0x10203004–0x1020C743`, SRAM text `0x10020000`; build `16:47:44`, `hey_even`/`hi_even` keyword tables (offset `0x1954C`/`0x195A4`, stride `0x58`; threshold 567/460, eventId 100/101), `[LVP_KWS]`, and the strings `wake up hey even`/`hi even`. **[Confirmed]**
  - FW2 at section2 offset `0x2FC6C` (file `0x391F8`, `+0x0C=0x1467C`): vector entry `0x10003100`/`0x10003240`, build `16:47:32`, with the strings `[LVP_MODE_DENOISE]`/GSC/IMCRA/DRC/`switch wakeup cmd` but no keyword tables or wake strings. Proposed interpretation: FW1 is KWS wake, FW2 is denoise/audio mode. **[Confirmed/Proposal]**

## 5. Peripherals, MMIO, and board devices

Apollo510B datasheet base (code uses `base + index<<12`): CLKGEN `0x40004000` (main 64 refs/boot 33; offsets 0x0C,0x20,0x30,0x44,0x48,0x4C,0x50,0x84,0x110,0x120, etc., requires ready/lock bit success); PWRCTRL `0x40021000` (retention/power mode); MCUCTRL `0x40020000` (44 offsets, cache/flash/reset); RESET/BOD `0x40000000` (RSTGEN->STAT); RTC `0x40004800` (3 offsets); TIMER `0x40008000` (Timer0/15, compare/reload/IRQ); STIMER `0x40008800` (Compare0 IRQ32, monotonic tick); WDT `0x40024000` (load/kick); GPIO `0x40010000` (groups 0–3, pad config 0x530+); GPADC `0x40038000` (battery/temp/water/box samples); UART0–3 `0x40039000+n*0x1000`; IOM0–5/7 `0x40050000+n*0x1000`; MSPI0/1 `0x40060000/0x40061000` (NOR/XIP, timing scan); Display/DSI `0x400A0000`+Graphics IRQ28; PDM0 `0x40201000`, I2S0 `0x40208000`, I2S1 `0x40209000`, AUDADC `0x40210000`; CRYPTO `0x400C0000`; MRAM ctrl `0x40014000`/NVM_INFO+OTP `0x42000000..0x42006000`; SCS/PPB `0xE000E000`/cache `0xE001E000`. **[Confirmed/Datasheet]**

External board devices (strings/source paths): BQ25180 charger, BQ27427 fuel gauge, NPMX PMIC, GX8002B codec, PDM mic, OPT3007 ALS, ICM-45608 IMU, CY8C4046FNI touch, buzzer, charging case UART, EM9305 BLE controller (SPI/IOM HCI), MX25U25643G NOR (MSPI/XIP/littlefs), uLED panel (MSPI; Hongshi A6NG/JBD4010, LVGL9.3+Ambiq GPU). Exact bus instances and pin maps are **[Unconfirmed]** because schematics and pin mux definitions are unavailable. **[Confirmed/Unconfirmed]**
