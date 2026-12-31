# Contributing

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `CONTRIBUTING.md`. Original prose is [CC BY 4.0](LICENSE-DOCS). This import updates links and may omit upstream material.

Start with [the project map](README.md#project-map) and [maintenance checks](maintenance.md). Keep code, platform packages and their tests in the same change. Update the current evidence separately from any historical record.

Use a synthetic vector for each new frame codec. Exercise firmware interactions on Renode and distinguish a transport write, a protocol reply, and a device state change. A skipped test or an emulator-only result cannot establish physical compatibility. Record the SDK revision, firmware version, OS, emulator model, exact commands and outstanding failures. For device changes, review [the hardware checklist](migration/physical-ble.md).

Never commit firmware, app dumps, pairing codes, credentials, recordings, health exports or logs containing private data. Keep derived research inputs outside this tree. Follow [the security reporting policy](SECURITY.md), the [code of conduct](CODE_OF_CONDUCT.md) and the terms listed in [NOTICE](NOTICE).
