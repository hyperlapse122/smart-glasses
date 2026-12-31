# EvenRealities

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `README.md`. Original prose is [CC BY 4.0](LICENSE-DOCS). This import updates links and may omit upstream material.

An **unofficial** Rust SDK, firmware emulator and native examples for Even Realities G2 glasses and the R1 ring. This interoperability research project is not affiliated with Even Realities. No license to third-party materials is granted. See [third-party notices](THIRD_PARTY_NOTICES.md).

The [verification record](migration/verification.md) describes the source project’s test results. Physical compatibility is unverified. See [hardware validation](https://github.com/hyperlapse122/even-realities/issues/1).

## Application identifiers

Both examples use `dev.h82.evenrealities.example`. The Kotlin namespace and Maven group are `dev.h82.evenrealities`. The Android consumer uses `dev.h82.evenrealities.consumer`. The iOS test harness uses `dev.h82.evenrealities.testharness`. The GPUI application uses `dev.h82.evenrealities.emulator`. A bundle ID change creates a separate app sandbox. Existing local data from earlier IDs is not migrated.

## Project map

| Area | Source |
| --- | --- |
| Protocol, frames, updates and service codecs | `even-protocol` |
| Session, commands and UniFFI API | [even-sdk](sdk/README.md) |
| Audio decoder and vectors | `even-lc3` |
| Test-only host and control protocol | [even-testing](../../testing/firmware/crates/even-testing) |
| Binding generator | `even-bindgen` |
| Workspace and board model references | [Workspace manifest](../../Cargo.toml) and [board model notes](notices/renode/README.md) |
| Host engine, CLI, GATT bridge and GPUI | [emulator](emulator/ARCHITECTURE.md) |
| Application libraries, examples and consumers | [Android](bindings/android/README.md) and [Apple](bindings/apple/README.md) |
| Research records and confidence levels | [knowledge](knowledge/README.md) |
| Design decisions and references | [architecture](migration/architecture.md) |
| Reproducibility, updates and audit | [maintenance](maintenance.md) |

Code is Apache-2.0. Original narrative documentation is CC BY 4.0. See [NOTICE](NOTICE), [third-party terms](THIRD_PARTY_NOTICES.md), [LICENSE](LICENSE) and [LICENSE-DOCS](LICENSE-DOCS).

See the [documentation import map](import-map.tsv) for the disposition of each source path.
