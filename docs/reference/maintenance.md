# Maintaining the workspace

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/maintenance.md`. Original prose is [CC BY 4.0](LICENSE-DOCS). This import updates links and may omit upstream material.

## Interpreting migration evidence

files.tsv is sorted by original path. Each record has the Git blob ID, mode, disposition, destination and reason. The digest in tree.sha256 covers the canonical list of modes, object IDs and paths. A moved file is byte-identical. Rewritten files include historical documents with an explicit provenance header. Merged files share an implementation with another source. Partial rows have outstanding work or lack case-level proof. Exclusions cover retired runtimes and distribution tasks.

tests.tsv records test declarations and source locations. An `each` declaration can expand into multiple cases. Open and partial entries require further work. A ported entry describes the replacement test, independent of its latest run. expectations.json preserves setup steps, action order, prerequisite actions, protocol and UI assertions, expected unsupported outcomes and heartbeat exceptions. The old Android and iOS outcome tables describe the source revision only.

`python3 tools/migration.py` checks paths, object IDs and route mappings. Add `--require-complete` for the strict migration gate. It fails while any file is partial or any test remains open or partial. The regular CI inventory check alone is insufficient for release. Check the [latest run record](migration/verification.md) for device evidence.

## Changes to bindings

The manifests accept any UniFFI 0.33 release. The committed `Cargo.lock`, not the manifest, keeps the runtime and the generator on one version, so build both from the same workspace with `--locked`. An application does the same by building `uniffi-bindgen` from its own workspace. When you update UniFFI, update all three lockfiles to the same version. Regenerate all targets and rerun the independent native consumers. Check that the SDK's normal Cargo dependency tree contains no host engine, UI or test-only dependencies. Use a fresh local Maven version when sharing packages. Only local publication is supported here.
