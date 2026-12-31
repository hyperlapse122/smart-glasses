# Field notes: external hardware observations and pitfalls

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `knowledge/docs/reference/field-notes.md`. Original prose is [CC BY 4.0](../../LICENSE-DOCS). This import updates links and may omit upstream material.

## 1. G2 AA/envelope

- **Fragment `seq` is a group key.** All fragments of one logical message use the same `seq`. Incrementing it per fragment causes the firmware to discard the message as broken. (`g2-kit` observation; same concept as the official app asm's `syncId` rule)
- **`magic` is effectively uint8.** Some paths (especially sid=0xE0 Cmd=0 CreateStartUpPage) compare only the low byte. It cycles through 1..255. Values of 256 or more may not receive an ack.
- **CRC-16/CCITT-FALSE** (init 0xFFFF, poly 0x1021, no reflect, no xorout). Other variants are silently dropped. Can be verified with Cmd=12 heartbeat ack.
- **Write serialization**: If a heartbeat interleaves between multi-fragment messages, the firmware reassembly buffer is corrupted. G2 transmission must always lock per message.

## 2. EvenHub session/container

- **Session prelude**: The order sid=0x01 AppLaunch type=2 + sid=0xE0 CreateStartUpPage is reported to be required. Without it, Cmd=7/3 writes may be silently dropped.
- **A second CreateStartUpPage with the same name is not acked.** Only the first CREATE is acked. Later updates use Cmd=7 REBUILD/UPDATE.
- **Container names are at most 14 characters (hard limit), case-sensitive.** Names of 15 characters or more are silently rejected. The official schema/example leaves headroom at ≤16 bytes, but external observations emphasize 14 characters.
- **Changing container shape requires a new name.** When changing shape from list to text, do not UPDATE the same name; alternate names such as `list-a`/`list-b`.
- **Event capture defaults**: TextContainer `IsEventCapture` defaults to false, List/Image default to true. Text taps arrive as system CLICK_EVENT and cannot distinguish which text container was tapped (only unambiguous when there is one text container).
- **Text content cap**: about 1000 bytes. Beyond that, it is truncated or shows a blank screen. Split pages on the host. There is no font size API (roughly a 50×10 grid).

## 3. EvenHub images

- **The first image stream may be dropped.** Even if fragment acks arrive for the first stream, the lens may remain blank, so it has been reported that you can send a solid/zero warmup frame first and treat the second as the actual first frame.
- **Cmd=3 fragments have a 4KB soft cap.** Payloads over 4096B are silently dropped. External implementations recommend ≤3800B, but the official schema/example uses 4096B fragments. If it fails on a physical device, reduce the fragment size and verify.
- **stuck-session trap**: After an aborted stream, recreating with an adjacent MapSessionId inherits the previous failure state. Avoid by incrementing the session counter by 2.
- **ack-miss tolerance**: A Cmd=3 ack may not arrive even though it was actually applied. Tolerate up to about 3 consecutive misses.
- **Service location**: The microphone/render auxiliary channel is `6450`, not `7450`.

## 4. Heartbeat/lifetime

- **A heartbeat is meaningless before the first CREATE.** There is no plugin task. Maintain a 5-second heartbeat period after the first CREATE.
- **If the heartbeat stops for about 10 seconds or more, the plugin task is cleaned up.** The microphone stream stops as well. Even if the BLE subscription is alive, no frames arrive.
