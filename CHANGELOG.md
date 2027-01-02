# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.2](https://github.com/hyperlapse122/smart-glasses/compare/v0.2.1...v0.2.2) - 2027-01-02

### Added

- select drivers and generate bindings through the app facade ([#57](https://github.com/hyperlapse122/smart-glasses/pull/57))

### Fixed

- *(build)* keep test crates on the workspace release ([#87](https://github.com/hyperlapse122/smart-glasses/pull/87))
- *(session)* invalidate cached allowlist bytes after other uploads ([#85](https://github.com/hyperlapse122/smart-glasses/pull/85))
- *(session)* keep allowlist edits made during automatic uploads ([#84](https://github.com/hyperlapse122/smart-glasses/pull/84))
- *(audio)* include every complete sample in waveform peaks ([#70](https://github.com/hyperlapse122/smart-glasses/pull/70))
- *(notifications)* compare captured fields without delimiter collisions ([#69](https://github.com/hyperlapse122/smart-glasses/pull/69))
- *(session)* ignore notifications outside the open transport lifetime ([#67](https://github.com/hyperlapse122/smart-glasses/pull/67))
- *(migration)* verify local destinations and repair source attribution ([#62](https://github.com/hyperlapse122/smart-glasses/pull/62))
- *(protocol)* expire G2 fragments across the full timestamp range ([#78](https://github.com/hyperlapse122/smart-glasses/pull/78))

### Other

- update Cargo.toml dependencies
- *(session)* encapsulate reconnect timing in Recovery ([#114](https://github.com/hyperlapse122/smart-glasses/pull/114))
- *(cargo)* share dependency versions across root members ([#110](https://github.com/hyperlapse122/smart-glasses/pull/110))
- *(session)* move decoded G2 payloads into the event queue ([#92](https://github.com/hyperlapse122/smart-glasses/pull/92))
- *(session)* skip decoding services without diagnostic labels ([#91](https://github.com/hyperlapse122/smart-glasses/pull/91))
- *(packages)* ship the referenced licenses and correct codec attribution ([#89](https://github.com/hyperlapse122/smart-glasses/pull/89))
- *(crates)* show the driver and binding features in Rustdoc ([#88](https://github.com/hyperlapse122/smart-glasses/pull/88))
- *(session)* validate app lists once and encode only on upload ([#86](https://github.com/hyperlapse122/smart-glasses/pull/86))
- *(session)* avoid shifting retained audio and queued notifications ([#76](https://github.com/hyperlapse122/smart-glasses/pull/76))
- *(audio)* share one microphone stream implementation with UniFFI ([#75](https://github.com/hyperlapse122/smart-glasses/pull/75))
- *(audio)* skip packet metadata on PCM-only decodes ([#74](https://github.com/hyperlapse122/smart-glasses/pull/74))
- *(r1)* carry the verified CRC across firmware writes ([#68](https://github.com/hyperlapse122/smart-glasses/pull/68))
- verify six self-contained Rust archives before release ([#59](https://github.com/hyperlapse122/smart-glasses/pull/59))
- make UniFFI optional for Rust sessions and connections ([#55](https://github.com/hyperlapse122/smart-glasses/pull/55))
- generate Apple and Android bindings from local Rust libraries ([#50](https://github.com/hyperlapse122/smart-glasses/pull/50))
- run release cache checks against the session implementation ([#48](https://github.com/hyperlapse122/smart-glasses/pull/48))
- place device libraries in crates and test clients under testing ([#47](https://github.com/hyperlapse122/smart-glasses/pull/47))
- *(protocol)* serialize borrowed notification fields into one buffer ([#100](https://github.com/hyperlapse122/smart-glasses/pull/100))
- *(protocol)* bound app list encoding to the first sixty rows ([#97](https://github.com/hyperlapse122/smart-glasses/pull/97))
- *(protocol)* defer G2 frame copies until a fragment is retained ([#77](https://github.com/hyperlapse122/smart-glasses/pull/77))
- replace the retired protocol dependency with local Rust sources ([#46](https://github.com/hyperlapse122/smart-glasses/pull/46))

## [0.2.1](https://github.com/hyperlapse122/smart-glasses/compare/v0.2.0...v0.2.1) - 2027-01-01

### Added

- select drivers and generate bindings through the app facade ([#57](https://github.com/hyperlapse122/smart-glasses/pull/57))

### Fixed

- *(build)* keep test crates on the workspace release ([#87](https://github.com/hyperlapse122/smart-glasses/pull/87))
- *(session)* invalidate cached allowlist bytes after other uploads ([#85](https://github.com/hyperlapse122/smart-glasses/pull/85))
- *(session)* keep allowlist edits made during automatic uploads ([#84](https://github.com/hyperlapse122/smart-glasses/pull/84))
- *(audio)* include every complete sample in waveform peaks ([#70](https://github.com/hyperlapse122/smart-glasses/pull/70))
- *(notifications)* compare captured fields without delimiter collisions ([#69](https://github.com/hyperlapse122/smart-glasses/pull/69))
- *(session)* ignore notifications outside the open transport lifetime ([#67](https://github.com/hyperlapse122/smart-glasses/pull/67))
- *(migration)* verify local destinations and repair source attribution ([#62](https://github.com/hyperlapse122/smart-glasses/pull/62))
- *(protocol)* expire G2 fragments across the full timestamp range ([#78](https://github.com/hyperlapse122/smart-glasses/pull/78))

### Other

- *(session)* encapsulate reconnect timing in Recovery ([#114](https://github.com/hyperlapse122/smart-glasses/pull/114))
- *(cargo)* share dependency versions across root members ([#110](https://github.com/hyperlapse122/smart-glasses/pull/110))
- *(session)* move decoded G2 payloads into the event queue ([#92](https://github.com/hyperlapse122/smart-glasses/pull/92))
- *(session)* skip decoding services without diagnostic labels ([#91](https://github.com/hyperlapse122/smart-glasses/pull/91))
- *(packages)* ship the referenced licenses and correct codec attribution ([#89](https://github.com/hyperlapse122/smart-glasses/pull/89))
- *(crates)* show the driver and binding features in Rustdoc ([#88](https://github.com/hyperlapse122/smart-glasses/pull/88))
- *(session)* validate app lists once and encode only on upload ([#86](https://github.com/hyperlapse122/smart-glasses/pull/86))
- *(session)* avoid shifting retained audio and queued notifications ([#76](https://github.com/hyperlapse122/smart-glasses/pull/76))
- *(audio)* share one microphone stream implementation with UniFFI ([#75](https://github.com/hyperlapse122/smart-glasses/pull/75))
- *(audio)* skip packet metadata on PCM-only decodes ([#74](https://github.com/hyperlapse122/smart-glasses/pull/74))
- *(r1)* carry the verified CRC across firmware writes ([#68](https://github.com/hyperlapse122/smart-glasses/pull/68))
- verify six self-contained Rust archives before release ([#59](https://github.com/hyperlapse122/smart-glasses/pull/59))
- make UniFFI optional for Rust sessions and connections ([#55](https://github.com/hyperlapse122/smart-glasses/pull/55))
- generate Apple and Android bindings from local Rust libraries ([#50](https://github.com/hyperlapse122/smart-glasses/pull/50))
- run release cache checks against the session implementation ([#48](https://github.com/hyperlapse122/smart-glasses/pull/48))
- place device libraries in crates and test clients under testing ([#47](https://github.com/hyperlapse122/smart-glasses/pull/47))
- *(protocol)* serialize borrowed notification fields into one buffer ([#100](https://github.com/hyperlapse122/smart-glasses/pull/100))
- *(protocol)* bound app list encoding to the first sixty rows ([#97](https://github.com/hyperlapse122/smart-glasses/pull/97))
- *(protocol)* defer G2 frame copies until a fragment is retained ([#77](https://github.com/hyperlapse122/smart-glasses/pull/77))
- replace the retired protocol dependency with local Rust sources ([#46](https://github.com/hyperlapse122/smart-glasses/pull/46))

## [0.2.0](https://github.com/hyperlapse122/smart-glasses/releases/tag/v0.2.0) - 2027-01-01

### Added

- select drivers and generate bindings through the app facade ([#57](https://github.com/hyperlapse122/smart-glasses/pull/57))

### Fixed

- *(build)* keep test crates on the workspace release ([#87](https://github.com/hyperlapse122/smart-glasses/pull/87))
- *(session)* invalidate cached allowlist bytes after other uploads ([#85](https://github.com/hyperlapse122/smart-glasses/pull/85))
- *(session)* keep allowlist edits made during automatic uploads ([#84](https://github.com/hyperlapse122/smart-glasses/pull/84))
- *(audio)* include every complete sample in waveform peaks ([#70](https://github.com/hyperlapse122/smart-glasses/pull/70))
- *(notifications)* compare captured fields without delimiter collisions ([#69](https://github.com/hyperlapse122/smart-glasses/pull/69))
- *(session)* ignore notifications outside the open transport lifetime ([#67](https://github.com/hyperlapse122/smart-glasses/pull/67))
- *(migration)* verify local destinations and repair source attribution ([#62](https://github.com/hyperlapse122/smart-glasses/pull/62))
- *(protocol)* expire G2 fragments across the full timestamp range ([#78](https://github.com/hyperlapse122/smart-glasses/pull/78))

### Other

- *(crates)* show the driver and binding features in Rustdoc ([#88](https://github.com/hyperlapse122/smart-glasses/pull/88))
- verify six self-contained Rust archives before release ([#59](https://github.com/hyperlapse122/smart-glasses/pull/59))
- place device libraries in crates and test clients under testing ([#47](https://github.com/hyperlapse122/smart-glasses/pull/47))
- *(cargo)* share dependency versions across root members ([#110](https://github.com/hyperlapse122/smart-glasses/pull/110))
- *(session)* encapsulate reconnect timing in Recovery ([#114](https://github.com/hyperlapse122/smart-glasses/pull/114))
- *(session)* move decoded G2 payloads into the event queue ([#92](https://github.com/hyperlapse122/smart-glasses/pull/92))
- *(session)* skip decoding services without diagnostic labels ([#91](https://github.com/hyperlapse122/smart-glasses/pull/91))
- *(packages)* ship the referenced licenses and correct codec attribution ([#89](https://github.com/hyperlapse122/smart-glasses/pull/89))
- *(session)* validate app lists once and encode only on upload ([#86](https://github.com/hyperlapse122/smart-glasses/pull/86))
- *(session)* avoid shifting retained audio and queued notifications ([#76](https://github.com/hyperlapse122/smart-glasses/pull/76))
- *(audio)* share one microphone stream implementation with UniFFI ([#75](https://github.com/hyperlapse122/smart-glasses/pull/75))
- *(audio)* skip packet metadata on PCM-only decodes ([#74](https://github.com/hyperlapse122/smart-glasses/pull/74))
- *(r1)* carry the verified CRC across firmware writes ([#68](https://github.com/hyperlapse122/smart-glasses/pull/68))
- make UniFFI optional for Rust sessions and connections ([#55](https://github.com/hyperlapse122/smart-glasses/pull/55))
- generate Apple and Android bindings from local Rust libraries ([#50](https://github.com/hyperlapse122/smart-glasses/pull/50))
- run release cache checks against the session implementation ([#48](https://github.com/hyperlapse122/smart-glasses/pull/48))
- *(protocol)* serialize borrowed notification fields into one buffer ([#100](https://github.com/hyperlapse122/smart-glasses/pull/100))
- *(protocol)* bound app list encoding to the first sixty rows ([#97](https://github.com/hyperlapse122/smart-glasses/pull/97))
- *(protocol)* defer G2 frame copies until a fragment is retained ([#77](https://github.com/hyperlapse122/smart-glasses/pull/77))
- replace the retired protocol dependency with local Rust sources ([#46](https://github.com/hyperlapse122/smart-glasses/pull/46))
