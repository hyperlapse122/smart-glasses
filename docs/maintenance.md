# Maintenance

Run `testing/run.sh` for the workspace and both native clients. Run
`python3 scripts/check.py` for the API snapshot and 20 timed runs.
The app, root workspace and firmware harness each have a lockfile.
After a dependency change, check all three with `cargo metadata --locked
--format-version=1` from their respective directories.

Before a release, run `cargo package --locked -p 'smart-glasses*'`.
Cargo verifies the six archives using a temporary local registry.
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

Update the destination when you move a file. Keep the source column stable.
The inventory records provenance. Tests cover the local implementation,
so changes to an imported module no longer need a new source digest.
