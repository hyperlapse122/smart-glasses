# Protocol documentation

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/protocols/README.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

The [communication overview](communication.md) records observed G2 and R1 framing and transport behavior. For hardware-specific limitations, see [open questions](../reference/open-questions.md).

## Confidence labels

| Label | Meaning | Example |
|---|---|---|
| Confirmed | Official app schema/asm matches public captures/test vectors, or the item is confirmed by firmware bytes | G2 AA CRC-16, EvenHub 27 fields, EVENOTA custom CRC-32C, firmware handler/storage addresses ([firmware/](../firmware/README.md)); R1 v2 outer CRC is an app/firmware mismatch (ISSUES) |
| Implementation basis | Supported by official app/firmware/reference implementation evidence but not validated on physical devices | G2 AUTH/PIPE/TIME flow, R1 v2 command sequence, GoMore 64-character pkey |
| Mock/substitute | External servers or unrecovered areas replaced locally by the example app | Translation, weather, calendar, AI/ASR responses, GoMore local data |
| Unconfirmed | Insufficient or conflicting evidence; do not speculate | ESDK OTP SN/consumer requirement, R1 sensor/FIFO model, original ROM/SoftDevice/bootloader, some commandId values |

The full list is in [evidence-and-confidence.md](../analysis/evidence-and-confidence.md), and unconfirmed items are in [open-questions.md](../reference/open-questions.md).
