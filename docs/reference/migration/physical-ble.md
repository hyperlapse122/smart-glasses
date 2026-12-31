# [Physical BLE validation](https://github.com/hyperlapse122/even-realities/issues/1)

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/physical-ble.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

## Scope

Validate the unofficial EvenRealities SDK over physical BLE using the Android and iOS native example apps. Keep emulator results separate. A scan, GATT link or firmware hash alone cannot establish device compatibility.

## Equipment and versions

Use an Android phone and an iPhone with OS and app build numbers recorded, both lenses of an owned G2 pair and an R1. Record the installed firmware per device before each run. Prioritize G2 2.5.1.12 and R1 2.5.1.0007. Repeat on G2 2.5.0.14 and R1 2.5.0.0005 when available. Do not change firmware for this check.

## Acceptance

- [ ] Android and iOS each handle Bluetooth off, denied permission and a later grant without restarting the app. Verify discovery, cancellation and a second scan. Stop the scan before connecting.
- [ ] Connect each G2 lens, wait for its authenticated state and confirm notifications. Check an agreed clock sync and a reversible brightness change on the lens. Restore the previous value.
- [ ] Verify Android OS bonding and the separate R1 protocol handshake. On iOS verify CoreBluetooth behavior and the original unsupported states for explicit OS bonding and hardware ring-to-glasses binding. Never treat an iOS peripheral UUID as a MAC address.
- [ ] Check a read-only R1 status or wear event, simultaneous operation of all three links, independent loss of one lens, retry, cancellation, background/foreground, clean disconnect and a new session. Late callbacks must not change a new connection.
- [ ] With explicit consent check microphone start, LC3 decode and stop. Do not attach recordings or health data. Do not run a reset, unpair, OTA or DFU operation as part of this test.

## Evidence

For each combination attach app revision, phone and firmware versions, steps, expected and actual state transitions, device-side observations, and sanitized logs. Remove device IDs, addresses, credentials, raw authentication traffic and personal data. Record failures and unsupported cases separately. Update the compatibility inventory with links to redacted evidence.

The migration starts from archived snapshot 15e8ddfdfd4d1980e1d8b70ac7f482dd0fd9afce. Its evidence covers firmware execution on Renode and simulated transports. Physical radio behavior, OS bonding, permissions and firmware interoperability remain unverified.
