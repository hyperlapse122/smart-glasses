# Analysis methodology and tool notes

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/analysis/methodology.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 1. Evidence principles

1. **Constants must have a source.** Record at least one of a class/function address, asm call, firmware offset, public capture hex, public repository commit, or test vector.
2. **Do not put speculation in code.** If evidence is missing, mark it `Unconfirmed` and handle it with raw preservation or a default fallback.
4. **Do not hide unverified hardware behavior.** Passing test vectors or emulator runs is not evidence for Confirmed. Until physical-device verification, a claim stays at Implementation basis.
5. **Preserve original bytes.** If a new firmware field is unknown, do not discard it; keep it as raw hex or a TSV log. It may become evidence for interpretation later.

## 5. Key lessons from this work

- **G2 magicRandom stays in 1..255.** Hardware observations indicate that values of 256 or more are ignored on some paths.
- **proto2 explicit 0 matters.** If 0/false fields are omitted in `DevCfg`/`G2Setting`/`EvenHub`/`EvenAI`, the glasses may ignore the change or revert to defaults.
- **R1 v2 detection checks both CRCs.** A legacy 15B capture can coincidentally share the `0x64` marker, so a frame counts as v2 only when both the outer CRC32 and the model CRC16 match.
- **R1 `subWire` is not an ordinal.** Copy the `BleRing1SubCmd.subCmd(cmd)` table exactly. Module context matters, for example health module cmdWire 8=vivo and sport module cmdWire 8=sportRunData.
- **The R1 firmware load base is 0x27000.** If this value is wrong, every Ghidra/objdump address is off. Confirm it with the first vector table word (SP), the reset vector, and `ldr r0,[pc,#24]; bx r0` at file offset 0x488.
- **Do not give up when Ghidra finds zero string xrefs.** Scan Thumb ADR operands and cross-check with the literal pool or a minimal ELF plus llvm-objdump.
- **The EVENOTA CRC is not standard CRC-32C.** MSB-first poly `0x1EDC6F41`, init 0, no final xor. `"123456789"` → `0xC052A8C8`.
- **GoMore pkey is not authentication.** R1 2.5.0 firmware stores and checksums exactly 64B (0x40) only. Local pkey use can be attempted without the GoMore server, and RAW/local data must still work if it is rejected.
- **Serialize BLE writes.** G2 serializes per frame, R1 per packet, and the firmware GATT layer uses a separate Mutex. Close the connection on timeout so a late write callback does not mix with the next write.
- **A bridge that shares the app connection** is far more useful for debugging. A separate GATT session conflicts with the app connection.
