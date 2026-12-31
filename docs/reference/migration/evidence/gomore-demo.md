> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# GoMore synthetic demo evidence

The pinned source fixed-time `READY_JSON` fixture is copied to `crates/even-testing/tests/fixtures/gomore-ready-source.json`. `cargo test --offline --locked -p even-testing --test gomore_demo_source` passed eight tests. The fixed seed/time comparison verifies every parsed JSON data field against the source, after accounting for the intentionally explicit synthetic source label and the additional `synthetic` and `summary` fields. The source's `gomore-local.test.ts:633` requires byte-for-byte equality and remains partial: pretty-printing, numeric spellings and the explicit synthetic label differ. The `638` acknowledgement-status vector passed and is tracked as ported. Neither path generates or derives a provisioning key.
