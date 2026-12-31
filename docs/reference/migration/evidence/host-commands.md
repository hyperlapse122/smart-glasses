> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# Host command validation

The Kotlin and Swift in-process fixtures and HTTP controls reach the same Rust
dispatcher. The dispatcher checks request fields before invoking Renode and
checks successful replies before serializing them. A malformed request produces
`TestError::Invalid` in process. An unexpected reply produces
`TestError::Execution` with kind `InvalidResponse`. HTTP control returns the
existing status 400 and error object for either case.
[Dispatcher](../../../../testing/firmware/crates/even-testing/src/lib.rs),
[guards](../../../../testing/firmware/crates/even-testing/src/guards.rs),
[HTTP control](../../../../testing/firmware/crates/even-testing/src/control.rs)

The reply checks follow the runtime guards in `guards.ts` from source revision
`15e8ddfdfd4d1980e1d8b70ac7f482dd0fd9afce`. They cover status, snapshots,
event arrays, wire replies, G2 sends, schema replies, scenario summaries and file
lists. Status and snapshot fields remain optional. R1 wear, battery, charging,
steps and individual vital readings can be null. Replies retain extra fields
such as decoded frames and backend metadata.
[Source audit](emulator-audit.md)

## Command behavior

- Raw G2 send, message and service calls and named G2 sends accept `syncId` or
  `sync_id`. Either spelling takes an integer from 0 to 255. Both keys may be
  present when they have the same value.
- Named actions retain the pinned defaults, including auth magic 1, role and
  magic 1 and 2 for role changes, timezone 0 and magic 3 for G2 time sync,
  heartbeat magic 4, and R1 device-status serial `0x1234`. The text page uses
  magic 5, widget 10000, container 1 named `main`, position (12, 12), size
  (280, 80) and flags `0x20`. Calling `r1.wear` without a value sets wear to
  true. R1 time sync retains the existing host bounds for its 16-bit signed
  timezone and 32-bit unsigned timestamp.
  [Named actions](../../../../testing/firmware/crates/even-testing/src/actions.rs)
- Supply JSON numbers for numeric options such as R1 `status` and `serial`,
  the G2 MTU and the event cursor. G2 service IDs and R1 command selectors
  still accept strings or integer IDs. Omitted options keep their defaults.
- `files` still returns an object with a `files` array. `scenarios` still
  returns an object with a `scenarios` array. Call `file_list` or
  `scenario_list` for the array directly. `file_get` still returns hex,
  base64 and byte length alongside the path. Renode supports listing and
  reading artifacts. It reports a backend error for writes and deletions.
- `scenario_run_file` uses the pinned bundled lookup and resolves a single
  filename by its stem. It rejects directory components and names containing
  `..`. Screenshots still return base64 strings.

Existing Kotlin and Swift callers receive validation through their current
command methods once linked to the rebuilt host library. Their command return
types are still generic JSON or text. Language-specific result models and
named convenience methods would require changes to the Kotlin and Swift
wrappers.

## Verification

The guard unit tests exercise malformed nested results and nullable R1
readings. The live command contract uses the cached G2 2.5.0.14 and R1
2.5.0.0005 firmware with Renode. It checks wire bytes for both sync ID
spellings, including an equal pair, and tests request rejection, schema and
event replies, bundled scenario lookup, file reads and both array aliases.
It also sends successful and malformed requests over HTTP.
[Command contract](../../../../testing/firmware/crates/even-testing/tests/command_contract.rs)

The four library unit tests, the live command contract, the existing
`devcfg_lens_and_ring` firmware fixture and both `bridge_options` tests passed
with the offline Cargo cache. The `even-testing` library also passed
`cargo check --offline --locked`.
