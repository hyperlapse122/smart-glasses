Odd Realities is an independent interoperability project. Even Realities,
G2 and R1 are names used for identification. No affiliation or endorsement
is implied. Original code is Apache-2.0. Original prose is CC BY 4.0. This package contains no firmware.

The LC3 codec implementation in `cpp/liblc3` is from Google
([liblc3](https://github.com/google/liblc3),
commit `f9c127fd35975a0494b9e187589501ee984dc4b6`).
It is distributed under the Apache License 2.0 in `cpp/liblc3/LICENSE`.

## Import provenance

The codec, native build, probes, generator, fixtures and Rust tests were
imported from `crates/even-lc3` at EvenRealities commit
`09bc6bb882c6cb784ed14bacde525220381fe07a`. The public decoder and
microphone stream come from `crates/even-sdk/src/lc3.rs` at the same
commit. This import combines the crates and removes the UniFFI annotations
and the SDK's cross-module test-only failure injection. See [NOTICE](NOTICE)
for the upstream attribution and [LICENSE-DOCS](LICENSE-DOCS) for the
documentation license.

The fixtures are synthetic. The C generator creates a deterministic integer
signal, then calls liblc3 directly to encode and decode it. An all-`0xff`
stream exercises packet loss concealment. The original generator field in the
JSON is retained as provenance. The native regeneration test compares the
checked-in values against fresh output from the C generator.
