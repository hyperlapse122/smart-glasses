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

The workbench and device update flows stay out of scope. Keep firmware
provisioning for the reference runner separate from updating a device.
