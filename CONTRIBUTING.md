# Contributing

Use a Conventional Commit title such as `fix(even): close both links on disconnect`.
Check the [driver contract](docs/design.md) and keep vendor types out of the
shared traits. Update the public snapshot only after reviewing the API change.

Run these checks from the repository root.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
scripts/check-public.py
testing/run.sh bindings
```

The default suite uses independent simulator instances. For a new simulated
behavior, run the same contract on the [firmware reference](docs/firmware.md).
Run one Renode session per host. Different hosts can run in parallel.
Include the commands and any missing verification in the PR.
See [maintenance](docs/maintenance.md) for archive checks and release
preparation.
