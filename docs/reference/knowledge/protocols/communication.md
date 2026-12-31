# Even G2/R1 communication protocol details

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/protocols/communication.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 1. System overview and layers

### 1.1 Devices and roles

| Device | BLE name pattern | Transport | Primary role |
|---|---|---|---|
| Even G2 (right R lens) | `Even G2_<model>_R_<serial>` (models S20/S21/S22/S28/S29/P10/P11) | AA frames + protobuf (service `5450`) | primary channel for commands/settings/EvenHub/Even AI/events |
| Even G2 (left L lens) | `Even G2_<model>_L_<serial>` | auxiliary connection on service `5450` + render notification `6450/6402` | receives raw LC3 microphone stream, renders on the left lens |
| Even R1 (ring) | `EVEN R1_<last 3 MAC bytes>`, `B210…`, `B290…`, `DfuTarg` | custom binary frames (service `BAE80001`) | heart rate/activity/HRV/serial/firmware, G2 binding |

The main scenario is a **simultaneous G2 (R+L) + R1 connection**. The G2 R lens is the command channel, and the L lens receives the microphone stream over an auxiliary connection. R1 uses a separate BLE connection, and ring data/events can be relayed through G2 service `0x91`. Even G1 support is excluded; the focus is G2/R1.

### 1.3 Transport layer summary

| Item | G2 | R1 |
|---|---|---|
| Service UUID | `00002760-08c2-11e1-9073-0e8ac72e5450` | `bae80001-4f05-4503-8e65-3af1f7329d1f` |
| Write | `…5401` (write without response) | `bae80012-…` |
| Notify | `…5402` (CCCD `0x0100`) | `bae80013-…` |
| Additional notify | L lens `…6450/…6402` (raw) | none |
| Requested MTU | 247 (degrades to default 23 on failure) | 247 |
| Framing | 8B AA header + payload + CRC16 LE at the end | v2: 5B outer (`00`+CRC32) + 12B model header + payload (CRC16 LE). The official app uses IEEE CRC-32 BE; 2.5.0.0005 firmware `pb.tran` uses custom CRC-32C LE (§4.2 note). Legacy 15B header is a decoder fallback |
| Request-response matching | service/sync/CRC + protobuf magic/packageId | v2: serialId/status/module/cmd/sub + payload (legacy: seq/flags/cmd/sub) |
| Pairing | App-level handshake | Android SMP bonding and protocol pairing |

---

## 2. Common rules

- **Endianness**: G2 AA header fields are 1 byte, CRC is little-endian. G2/Even AI/EvenHub use protobuf varint (least significant byte first). In R1 frames, only flags is big-endian; timestamps are little-endian.
- **proto2 presence and explicit zero**: Some commands explicitly encode an optional field even when its value is zero or false.
- **magicRandom**: the G2 G2Setting/EvenHub/EvenAI magic cycles through the 1-byte range 1..255 (since the glasses ignore values of 256 or above in some cases, it stays in 1..255). DevCfg is also 1..255.
- **Synchronization**: each link has one write queue, so frames from features, the raw console and the debug bridge never interleave inside a write.
- **BLE write pipeline**: the transport follows CCCD activation (main notify + raw notify, two in total when required) → MTU negotiation → ready. A CCCD failure or timeout is treated as a connection failure; an MTU negotiation failure or rejection proceeds with the default ATT MTU of 23. Writes complete on the GATT callback, and an 800ms timeout fails the write and closes the connection so late callbacks do not mix with the next write.

---

## 3. G2 transport

### 3.1 BLE GATT and scanning

- Service `00002760-08c2-11e1-9073-0e8ac72e5450`, write `…5401`, notify `…5402`.
- Legacy firmware channels `…1001/0001/0002` and `…7450/7401/7402` exist. The official 2.x app writes everything to `5401`. Firmware 2.5.0.14 accepts file writes on `5401` and on `7401`, but answers them only on `7402`.
- Render service for the L lens microphone stream: `00002760-08c2-11e1-9073-0e8ac72e6450`, notify `…6402`.
- G2 L/R are classified by name in scan results. Even if the user selects L, the app connects to R when the R lens of the same pair is in the scan list. If R is absent, a standalone L connection is refused (L is not a command channel, so it fails silently).
- When the L lens is present in scan results during a G2 connection, the app automatically opens the L auxiliary connection and enables both the `5402` CCCD on `5450` and the `6402` CCCD. The L lens does not send commands.

### 3.2 AA frame

```
offset  size  field
0       1     0xAA magic
1       1     (destinationId << 4) | sourceId
               phone→glasses: 0x21 (dest=2, src=1)
               glasses→phone: 0x12 (dest=1, src=2)
2       1     syncId (0..255, increments per message, wraps)
3       1     packetLen = this packet's payload length (+ 2 for CRC on the last packet)
4       1     packetTotalNum
5       1     packetSerialNum (1-based)
6       1     serviceId (SID)
7       1     flags: bit0 notify | bits1..4 resultCode | bit5 syncBoth |
                     bits6..7 version
8..     N     payload (a fragment when split)
[last]  2     CRC-16/CCITT-FALSE (full payload) little-endian (last packet only)
```

- CRC: init `0xFFFF`, poly `0x1021`, xorout `0x0000`, computed over the fully reassembled payload. Only after the last packet, as 2B LE.
- Verification vectors: ASCII `123456789` → `0x29B1`.
- Fragmentation (MTU=247): `maxPayload = MTU - 15 = 232`, `threshold = MTU - 17 = 230`.
  - remaining amount ≤ threshold → final fragment (includes CRC)
  - otherwise `min(remaining - threshold, maxPayload)` (at least 2B) becomes the next fragment
  - example: 231B → `[2, 229]` two packets
- With MTU 23, maxPayload=8 and threshold=6 shrink automatically.
- `syncBoth=true` commands set flags bit5 to `1` (`0x20`); heartbeat and some asynchronous transmissions use `0x00`.
- Reassembly: `G2Reassembler` collects fragments under the `(syncId, serviceId)` key, verifies total/CRC, and builds `G2Message(crcOk)`. Messages with a CRC mismatch are discarded, and only a log entry remains.

## 4. R1 transport

### 4.1 BLE GATT and scanning

- Names `EVEN R1_<last 3 MAC bytes>`, `B210…`, `B290…`, `DfuTarg`.
- Service `bae80001-4f05-4503-8e65-3af1f7329d1f`, write `bae80012-4f05-4503-8e65-3af1f7329d1f`, notify `bae80013-4f05-4503-8e65-3af1f7329d1f`. (The `…0010/0011` pair is unused/reserved in observations.)
- MTU request 247, standard CCCD activation.

### 4.2 Frame format (2.5.0 v2 + legacy fallback)

The 2.5.0 app uses `BleRing1Model` (12B header) + `BleRing1Transfer` (5B outer). The previous 15-byte format remains a decoder fallback.

```
BleRing1Transfer (outer)
  [0]      0x00
  [1..4]   CRC32 IEEE (zlib) of model, big-endian
  [5..]    BleRing1Model

BleRing1Model (12B header + payload)
  [0]      version = 0x64
  [1]      moduleWire = moduleOrdinal + 1   (system=1, health=2, sport=3)
  [2]      moduleVersion = 0x64
  [3..4]   serialId u16 LE
  [5]      status byte:
             bit0 statusZero   (notify=0, ack=1)
             bit1 getStatus    (get=0, set=1)
             bits2..3 statusAck (ok=0)
  [6]      cmdWire
  [7]      subWire
  [8..9]   length u16 LE = 12 + payloadLen
  [10..11] CRC16 LE (poly 0xA001 / init 0xFFFF, CRC-16/MODBUS family, [10..11]=0 during calculation)
  [12..]   payload
```

- App implementation verification vectors: `CRC16("123456789") = 0x4B37`, `CRC32("123456789") = 0xCBF43926`.
- `RingProtocol.decode()` accepts v2 only when both the outer CRC32 and the model CRC16 pass.
- `moduleWire = moduleOrdinal + 1` (system 0→1, health 1→2, sport 2→3). `cmdWire` maps ordinal 0..8 → same, 9 (vivo)→8, 10 (sportState)→9. In the health module, cmdWire 8 is vivo; in the sport module, cmdWire 8 is sportRunData, distinguished by module.

Legacy 15-byte frame format for decoder compatibility.

```
offset size field
0      1    0x00 frame marker
1..4   4    4-byte anti-replay hash (random per packet; the ring ignores retransmission of a recently accepted hash)
5      1    0x64 marker
6      1    seqGroup (default 0x01, some group responses 0x02)
7      1    0x64 marker
8      1    seq (u8, increments per write)
9..10  2    flags (u16 BIG-endian): 0 REQUEST / 1 SET / 2 PUSH / 3 RESPONSE
11     1    0x00 spacer
12     1    cmd byte
13     1    sub byte (firmware lookup table value)
14     1    0x00 spacer
15..   N    payload (variable, no trailing CRC)
```

- The legacy hash was 4B from `SecureRandom`, and repeating the same hash could cause the ring to disconnect within about 15 seconds. Current v2 requests use serialId/CRC.

## 9. Timeout, retry, and error handling summary

| Situation | Policy |
|---|---|
| GATT connection | 12-second timeout; on failure, show status error and close |
| Service/characteristic/CCCD | if no CCCD, proceed to next step; write start failure/timeout (2.5s)/failed status is a connection failure |
| MTU | request failure/rejection/1.5s no response → ready with default ATT MTU 23 |
| BLE write | on 800ms timeout, complete deferred with false + close connection via `fail()` (prevents late callback mixing) |
| G2 AUTH | up to 3 attempts, waits 1.8s for response. Connection kept and retry possible even without response |
| G2 heartbeat | 15-second DevCfg, `syncBoth=false` |
| G2 EvenHub heartbeat | 5-second interval while a page is open |
| G2 Setting response | magic→tag tracking, log + re-request default settings on reject flag |
| G2 write failure | stop that transmission, reflect in status/log |
| R1 write | serialized per link + BLE write await, failure log |
| Android notification | bounded queue of 64, oldest dropped first; new msg_id on content change; close G2 overlay on delete |

---
