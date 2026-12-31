# R1 firmware runtime, memory, and peripherals

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/firmware/r1-runtime.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 4. IRQ, MMIO, peripherals, and sensors

Active vectors (handlers): IRQ0 POWER_CLOCK `0x2DE84`; IRQ2 UARTE0 `0x2FCE8` (`0x40002000`); IRQ3 TWIM0/SPIM0 `0x2E404`; IRQ4 TWIM1/SPIM1 `0x2E414`; IRQ5 NFCT `0x2DBA4`; IRQ6 GPIOTE `0x2B528`; IRQ7 SAADC `0x2E190`; IRQ10 TIMER2 `0x2F458`; IRQ16 WDT `0x2FCF4` (`timeout 0x40010100`); IRQ17 RTC1 `0x2E104`; IRQ22 SWI2_EGU2 `0x2F1E0`; IRQ27 TIMER4 `0x2F46C`; IRQ28/33/34 PWM0/1/2 `0x2DF28/0x2DF38/0x2DF48`; IRQ29 PDM0 `0x2DD98`; IRQ35 SPIM2 `0x2E424`; IRQ36 RTC2 `0x2E16C`. **[Confirmed]**

Board resource name table `0xB9BE8–0xB9D18`: `vpmic_isns_adc`, `vbat_adc`, `vnfc_rect_adc`, `device_flash`, `i2c_0…i2c_5`, `acc_int_1`, `touch_rdy_in/out`, `pmic_irq`, `device_stacmd_irq`, `device_stacmd`, `nfc_gpo_irq`, `mcu_reset_irq`, `ppg_int`, `ppg_led_en`, `ship_mode_en`, `touch_ldo_en`, `ppg_reset_en`, `sys rtc`, `watchdog`; pin/device helpers `0x7D028/0x7D038/0x7D048/0x7D118`. **[Confirmed]**

| Device | Bus/pins | Confirmed facts |
|---|---|---|
| GH3X2X PPG | `i2c_4`, `ppg_int`, `ppg_led_en`, `ppg_reset_en` | `Gh3x2xDemoInit/StartSampling/StopSampling`, `pGGh3x2x_Virtual_Reg_v3.4`; board ID `PPG ID = 0xA5`; generates HR/SpO2/HRV/wear from FIFO/interrupts |
| BMA456 / LIS2DOC / QMA6100 | `i2c_1`, `acc_int_1` | BMA456W init/FIFO, LIS2DOC double-tap (ODR 400Hz, FS 2g), QMA6100 FIFO path; activity/sleep/steps/wear |
| IQS7211E touch | `i2c_0`, `touch_rdy_in/out` | `IQS7211E_Init`, touch open/close; board ID `TOUCH ID = 0x58` |
| GXT310X0/X2 temp | `i2c_2` (`0x90`/`0x94`) | board ID `TEMP1/TEMP2 ID = 0x50`; internal unit 0.001°C; sleep body_temp uses 0.01°C |
| ST25DVxxKC NFC + NFCT | `i2c_5`, `nfc_gpo_irq`, `NFCT 0x40005000` | `nfc_st25dvxxkc_init`, chip id, nfc_charge task; board ID `NFC ID = 0x50` |
| PMIC/charging/battery | ADC/GPIO/I2C | `vpmic_isns_adc`, `vbat_adc`, `vnfc_rect_adc`, `pmic_irq`, `ship_mode_en`; low-voltage threshold `3350mV`, board ID `PMIC ID = 0xA0`; exact PMIC part/register map **[Unconfirmed]** |
| Internal flash NVMC | nRF internal flash | FDS 3 pages `[BL_ADDR-0x27000, BL_ADDR-0x24000)` + NVMC/fstorage erase/write |
| External/data `device_flash` | requires confirmation from driver info structure/dump | FAL 7 partitions `kv/health.db/sleep.db/pKey/reserve/ep/log` (total 0x24000), health/sleep DB |
| Other | — | `device_stacmd`/IRQ factory test, `mcu_reset_irq`, `watchdog` |
