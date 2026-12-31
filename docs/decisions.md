# Migration decisions

## 001. Keep the original inventories as the baseline

The SDK, action and firmware test inventories describe revision
`09bc6bb882c6cb784ed14bacde525220381fe07a`. They describe the prototype's
scope. A former deferral does not settle a migration decision.

Each SDK declaration has a path and source line. Each action has an ID.
Each test has a source location or scenario path. Record the disposition
of each entry in [migration.tsv](migration.tsv). A port needs implementation
and test paths plus evidence. An exclusion needs an explicit reason.
Keep entries pending until there is evidence. Porting a test does not
automatically port the feature it exercises.

Run `python3 scripts/migration.py --pending` to list unresolved entries.
CI validates references and counts on each change. Use `--complete` for
the final gate. File existence alone cannot prove behavior. Run the referenced
tests and use the same contract on Renode for each new simulator behavior.

The prototype excluded the workbench and updates. Decision 023 restores updates. Keep firmware
provisioning for the reference runner separate from updating a device.

## 002. Keep bridge selection outside the device contract

The glasses-connection package owns discovery, target selection, saved
addresses, probe effects and server message validation. These operations
can run before a driver exists. They do not add methods to Glasses or Ble.
The package uses the pinned even-protocol validator and preserves the
upstream UniFFI declarations. No firmware executes during its tests.

## 003. Decode microphone packets independently of BLE

The g2-audio package owns the native LC3 decoder and per-stream sequence
tracking. A packet can be decoded without opening a radio or running a
firmware image. The fixture generator synthesizes its own signal. Native
tests compare decoded samples, packet boundaries and loss handling.
The imported source remains Apache-2.0. See crates/audio/NOTICE.md.

## 004. Replay a second touch only after the first is consumed

The original simulator returned Unsupported on the second click. The shared
test ran against the G2 firmware before changing the simulator and observed
two distinct click cycles on one page. Each cycle requires a fresh UART
event, a BLE notification and an empty poll after the tap. A third click or
a second click while one is pending remains unsupported. The tutorial still
schedules one click. No public type or driver method changed.

## 005. Run display regressions on the board

Run `bash scripts/firmware.sh displays` for dashboard connectivity, EvenHub
acknowledgements, image and text rendering, CJK glyphs and lens input.
The test sources in testing/firmware/crates/even-emulator-core/tests come from even-emulator-core
at 09bc6bb under the adjacent Apache license. The shared fixture helper
requires local cached firmware. It never calls a downloader or reports a
missing image as a pass. Only this separate board job serializes test cases.

## 006. Test the accessory separately

Run `bash scripts/firmware.sh ring` for R1 reset, flash, ADC, sensors and
touch. The board tests use the standalone ring image. A boot-mode assertion
checks register behavior. It does not install a firmware image. Keep this
suite in the same serialized workflow as the glasses. The original tests
come from even-emulator-core at 09bc6bb under the adjacent Apache license.

## 007. Store ring history independently

Use r1-health to parse observed frames and persist bounded history in an
app-owned directory. Supply pairing and clock state through R1LinkSnapshot.
No glasses connection or firmware process is required. The health store
handles HealthReady. The other app documents remain open in the ledger.
Synthetic examples carry an explicit demo label. No captured health records
or device keys are inputs to these tests.

## 008. Separate reference tests from driver parity

Keep portable session tests in the default workspace. They exercise the
pinned SDK with synthetic input and require no board. Track those tests
independently of driver features. A passing reference test does not count
as a new simulator response or a ported SDK declaration.

## 009. Validate control frames before presenting diagnostics

The glasses-control package accepts complete notifications. It validates
ordering and checksums before reporting a reply. The diagnostic formatter
suppresses sensitive payloads and bounds transport detail. The device role
is local to the adapter and does not appear in the common API.
The ledger also reconciles the 24 connection test names ported with the
bridge selection package.

## 010. Run board regressions separately from the shared contract

Run `bash scripts/firmware.sh boards` on a provisioned host. The manifest
selects integration targets from the pinned reference checkout. The two
targets that cache multiple sessions now stop each board when its guard
leaves scope. The runner continues after a failed target and returns a
failure if any target failed. Ignored benchmarks and capture jobs do not
count as passing. These tests validate the board harness. They cannot
establish simulator parity without a shared contract.

## 011. Keep installation separate from board provisioning (scope superseded by 023)

The prototype updater exclusion covered device installation, bootloader entry,
transfer retry logic and reporting installation outcomes. It does not
cover reading a version, provisioning a board for a test, general file
transfer, or validating the local cache. Track those independently.

## 012. Check recovery with one board

The original recovery test starts two sessions on two threads inside one
test. Serial libtest execution cannot prevent that. The first run was
stopped and does not count. The local replacement checks two resets and
UART capture clearing on one board. Cross-session isolation and the
parallel benchmark remain unverified.

## 013. Verify source imports before activating the session

The host session and its feature modules refer to one another. Stage
unchanged groups separately and check them byte for byte against the
revision Cargo already fetched. Keep using the reference session for
integration tests until all modules compile together. Only the local
test run can move a feature to ported. Remove a path from the verbatim
list when adapting it and cover the change with a regression test.

## 014. Activate the local host runtime

The device-specific session emits transport effects and consumes reports
from the platform. It owns protocol deadlines, per-peer generations and
acknowledgements. It does not implement platform Bluetooth. The common
Glasses and Ble traits are unchanged. The local session tests now depend
on glasses-session instead of the original SDK. The protocol dependency
stays pinned. Host behavior and simulator parity have separate evidence.
The Hello driver still exercises the small shared board contract.

## 015. Device confirmation takes precedence over late delivery errors

The seven independent reviewers inspected 1c0b17a..dd2c0aa. Astra compared
30,000 lifecycle steps and Opus compared 457,527 operations with the
reference. Luna checked peer ownership and Terra checked import evidence.
Sonnet and Fable verified additional upstream tests and identified gaps
in permanent audio and fixture coverage. None reproduced a migration
regression. Sol reproduced an inherited bug on both revisions.

A matching successful device configuration reply confirms delivery.
Keep its outstanding effect IDs in order for role-based callbacks, but
consume late receipts without failing that link. Before the fix,
`cargo test -p session-tests --test g2_link confirmed_time_sync` reported
Failed instead of Ready. The same case now passes. The panel comparison
predates this intentional change. It did not prove firmware parity.

## 016. Split the two-device event checks at the peer boundary

Two wire event tests opened independent G2 and R1 sessions in a tuple.
The initial run was interrupted. Drop the G2 guard after the lens
assertions and before opening R1. All four cases passed on rerun.
The host and fixture commands also execute the pinned harness and
protocol checks. Omit the two research schema tests before compiling
the reference sources. The independent schema remains available.
Rows labeled pinned reference suite describe executable reference tests,
not simulator implementations.

## 017. Compare disconnected dispatch separately from device outcomes

For each Rust action, create a fresh reference session at 09bc6bb, set
the clock to 1700000000 UTC, pass an empty JSON object and record the
result and effect count. Replay those inputs locally. The snapshot checks
routing and validation before connection. An expected rejection is not
evidence of successful connected operation. Six app-only entries have
no Rust action handler. Keep their platform responsibilities outside
the library.

## 018. Separate release files from the offline cache library

The cache validates caller-supplied bytes and handles cancellation.
No network client or device installer ships with it. The scheduled
runner requires original source.zip archives for both R1 versions in
addition to extracted application files. The local run checked each
archive size and SHA-256 against pinned metadata in temporary storage.
Only release metadata and synthetic fixtures belong in Git.

## 019. Run native host recovery against the local session

The live command rewrites only the temporary test workspace. Its
even-testing dev dependency resolves to the local glasses-session
package. Remove the three transfer-only cases and their phone hooks
from the temporary test source. Keep an explicit manifest and run
each target serially. The aggregate returns failure after any failed
target. Provision the original bundles separately on the runner.

## 020. Keep the native reference clients isolated

The temporary Apple and Kotlin clients test the original platform
transports against the pinned board. They require the original SDK's
generated types. These checks do not prove that a consumer of the new
common API exposes every vendor-specific operation. Build them only on
a provisioned Mac. Run the Swift client suite serially, including the
snapshot and MTU checks that require the full native client. The
Kotlin consumer loads a temporary JAR without publishing it.

## 021. Keep serial board evidence distinct from simultaneous sessions

The local session passed the two-lens contract and the recovery tests
against the pinned firmware. The tools suite also checked microphone
capture, trace advancement and general EFS transfer. Two upstream tests
require concurrent emulators. Exclude those cases explicitly. Sequential
reset checks cover recovery but cannot establish isolation between two
simultaneous processes. During migration two other upstream tests started
overlapping boards. We stopped those runs, serialized their board lifetimes
and reran the cases. The run lock alone cannot serialize boards opened
inside a single test.

## 022. Require a disposition for every baseline entry

These counts describe the first migration before decision 023.

| Inventory | Ported | Excluded | Pending |
| --- | ---: | ---: | ---: |
| SDK declarations | 434 | 81 | 0 |
| Actions | 168 | 11 | 0 |
| Test cases and scenarios | 562 | 241 | 0 |

Run `python3 scripts/migration.py --complete` to check all 1,497 keys.
The [ledger](migration.tsv) names the implementation, test and evidence
for each port. Each exclusion has its own reason. The totals count
inventory entries, not distinct test functions. Several declarations
share one integration test. The native reference runner executes tests
from the local Swift and Kotlin source trees. Action dispatch checks include rejected input
and do not establish successful device execution for every action.

Keep the ordinary test gate independent of firmware. Compile first,
then enforce a 60-second timeout on each of 20 workspace runs. Run
firmware suites serially on each host. Different hosts can run in parallel.
One session may use a process for each device. The shared contract covers
a single page and two successive taps. Additional host operations do not
imply a simulated response.

## 023. Restore device updates after the prototype

The prototype exclusion ended with the design review. Restore the pinned
G2 and R1 owners in the device-specific session. Keep the common API and
the simulator response set unchanged. Production entry points validate
release pins. Only board tests enable the synthetic transfer feature.

Seven reviewers compared the import with 09bc6bb. Regression tests now
cover loss during reboot, failed heartbeat receipts and a right connection
opened before final acceptance. The session tests also exercise the local
cache implementation directly. The adapter must serialize subscription
callbacks, bound release operations and avoid competing shared-link traffic.

## 024. Separate update tests from ordinary checks

The updated ledger covers 515 SDK declarations, 173 actions and 678
tests or scenarios. The 131 exclusions still include UI-only example
tests. In particular, the example's lens selection form and ring pairing
buttons are outside this library. The owner tests cover their underlying
release, cancellation and reset behavior.

Run 13 synthetic R1 cases and the G2 envelope checks in the ordinary
suite. The reference runner also exercises pinned binaries and both
native update flows. The ledger identifies runnable paths. A row marked
ported does not itself establish a successful firmware run.

## 025. Handle transfer callbacks in either delivery order

A final settings response confirms the setup writes even when the
platform posts a timeout later. If a lens closes the connection after
a matching final END acknowledgement, use the reboot deadline without
waiting for a write receipt on the closed link. Ordinary data blocks
still require write receipts. Tests exercise both disconnect callbacks.

Keep a navigation route and a shared right-lens update mutually exclusive.
The adapter must still serialize subscriptions on a connection. Its
callback identifies only the role and generation, so a late subscription
result from an earlier attempt on that connection is ambiguous.

## Standalone source baseline

The last remote EvenRealities snapshot is `09bc6bb882c6cb784ed14bacde525220381fe07a`.
The Mac checkout at `5ddb5b2` had no common history with that snapshot.
The comparison found 104 changed paths under crates and docs and no
additional paths there. We used the remote snapshot for reproducibility.
The source inventory records one primary destination per original file.
See `docs/native-source-map.tsv` and `testing/firmware/mapping.tsv` for details.

Cache tests now use the production session cache. The nested firmware
workspace shares the protocol, SDK and audio implementations with the
root workspace. It compiles independently and runs only on explicit
request. Native clients generate their ABI modules from these local crates.

## Native distribution boundary

Follow recorders and keep distribution limited to Rust crates. The app owns
its UniFFI bindings. CI generates both languages once from the app library,
compiles the tutorial clients and exercises both drivers. The optional
firmware runner stages separate test clients under target. It never publishes
a native package.

## Packaging and release checks

PR #55 isolates UniFFI. PR #56 runs the copied regression tests against
the session used by hosts. PR #57 splits the facade, core and Even driver
and uses the protocol crate’s existing 0.2.0 as the shared workspace
version. This is a manifest version, with no release implied.
PR #58 adds the public-history and dependency checks and compiles the
legacy Swift surface in its own module to protect app type names.
PR #59 verifies Rust archives. The release configuration follows the
recorders main-branch workflow and leaves firmware runs independent.
