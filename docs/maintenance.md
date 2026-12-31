# Maintenance

Run `testing/run.sh` for the workspace and both native clients. Run
`python3 scripts/check.py` for the API snapshot and 20 timed runs.
The app, root workspace and firmware harness each have a lockfile.
After a dependency change, check all three with `cargo metadata --locked
--format-version=1` from their respective directories.

Before a release, check the archives and their consumers from the repository root.

```sh
cargo fetch --locked
cargo package --locked -p 'smart-glasses*'
python3 scripts/check-packages.py
```

Cargo verifies the six archives using a temporary local registry. The script
checks references in the packaged notices and builds a separate Rust library
offline with each combination of `even` and `uniffi`. It calls the binding
export macro when enabled and checks the resulting dependency trees.

Keep the three session test vectors identical to the audio fixtures so
the unpacked crates can run their tests independently. Verify the full
history with `scripts/check-public.py --history` on a complete clone.
See [firmware verification](firmware.md) for the serialized reference job.

## Rust releases

The release workflow and release-plz configuration follow
hyperlapse122/recorders at f71e626 (MIT, copyright 2026 Joosung Park).
All six packages inherit one workspace version. The facade owns the
changelog, GitHub release and v-prefixed tag. The test workspaces and
native clients are private build inputs.

Keep the five internal dependency requirements in the root
`[workspace.dependencies]` table. Root tests inherit them. Separate test
workspaces use paths to local crates so a minor version change needs no
second edit there. Refresh all three lockfiles after a version change.

On a push to main in the upstream repository, release-plz first checks
for a merged release PR. With release_always disabled, ordinary changes
feed the next release proposal. Review the version, changelog, dependency
requirements and all three lockfiles before merging a release PR.
Merging it can publish crates and create a tag.

Before enabling releases, configure the release environment, crates.io
trusted publishing for the release workflow and the GitHub App secrets
CLIENT_ID and APP_PRIVATE_KEY. The App needs write access to contents and
pull requests for proposals. The publish job uses GitHub OIDC. Never put
credentials in this repository.

## Source inventory

Run `python3 scripts/check-import.py` with Python 3.11 or later. The check
uses the Git index and local files. It verifies the original list of paths
at `09bc6bb`, the primary destinations, and the native, firmware, and
documentation maps. Each map can describe a different use of the same
source file. Each retained file needs a destination in the primary inventory.

The check also rejects submodules and symbolic links that point outside the
checkout, break, or depend on untracked files. It scans text inputs for
references to the retired repositories, including build configuration and
native test tools. Keep historical links in notices and the reference archive.

Update the destination when you move a file. Keep the source column stable.
The inventory records provenance. Tests cover the local implementation,
so changes to an imported module no longer need a new source digest.

## Compare protocol changes

Build the worker in release mode and save the executable before editing
the codecs. Both builds must use the same toolchain and optimization flags.

```sh
cargo build --release --locked -p smart-glasses-even-protocol --example bench-sdk
cp target/release/examples/bench-sdk target/bench-sdk-baseline
# Make the protocol change, then rebuild.
cargo build --release --locked -p smart-glasses-even-protocol --example bench-sdk
python3 scripts/bench-sdk.py --baseline target/bench-sdk-baseline \
    --current target/release/examples/bench-sdk >target/codec-results.json
```

The runner alternates execution order for five rounds. Each round has
500 warmups and 1,000 timed operations per workload. It checks the workload
names, sample counts, and bytes processed. The Rust worker checks the
decoded values. The JSON file contains raw durations in nanoseconds.
These measurements cover local codecs. They exclude BLE and device latency.
