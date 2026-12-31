> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# Matrix runner and process cleanup

The source is the archived tree at `15e8ddfdfd4d1980e1d8b70ac7f482dd0fd9afce`. The Git blob hashes for all seven matrix test files with open declarations match `docs/migration/files.tsv`. The declaration lines match `docs/migration/tests.tsv`.

| Source under `apps/example-react-native/tests/matrix` | Lines | Python evidence under `tools/parity` |
| --- | --- | --- |
| `child-group.test.ts` | 40, 44, 49, 60, 72, 93, 101 | `test_process_group.py` |
| `filter-driver.test.ts` | 11, 16, 20 | `test_matrix_runner.py` |
| `locks.test.ts` | 89 | `test_process_group.py` |
| `matrix-parallel.test.ts` | 9, 15 | `test_matrix_runner.py` |

On Apple Silicon macOS, Python 3.14.11 passed all 87 tests in the directory with only system binaries on the child PATH. The earlier JavaScript subprocess was removed from the filter and its tests. An initial run through a version manager shim selected the system Python 3.9.6 instead, causing 16 errors because it lacks `os.waitid`. The runner checks for that capability before it starts any child.

```sh
python_path="$(python3 -c 'import sys; print(sys.executable)')"
PATH=/usr/bin:/bin PYTHONPATH=tools/parity "$python_path" -B -W error::ResourceWarning -m unittest discover -s tools/parity -v
```

The fixtures use local subprocesses with explicit readiness checks and deadlines. They verify literal arguments, runner and descendant cancellation, SIGTERM exit status and lock cleanup order, timeout escalation, stderr capture, and survival of an unrelated process. A separate Python interpreter receives patterns and action IDs as JSON over stdin. The filter preserves order, noncapturing groups, alternation, lookahead and the named group and reference spellings covered by the tests. The worker uses Python ASCII regular expressions. Other ECMAScript-specific extensions can behave differently. A 200 ms deadline stops the exponential input before the next request.

## Integration

- Configure the approved runner names and absolute executable paths in trusted entry-point code. Pass separate argv elements to `ProcessGroup.start`. Use one `ProcessGroup` context per active runner and pass a deadline in seconds to `wait`.
- Wrap the owning main-thread entry point in `runner_signals()` if it should unwind on SIGINT or SIGTERM. Nest process groups inside that scope. A caller that already owns signal handling can pass its cancellation event to `wait`.
- Use `plan_jobs(devices, only)` for one whole matrix run per supplied device. Call `filter_actions(pattern, entries)` where the host applies the regex.
- Regenerate the declaration ledger and the report projections with `python3 -B tools/migration.py --write-tests --write-summary`. The 13 declaration mappings are in `crates/even-sdk/test-mapping.tsv`.

## Limits

The Linux path uses procfs and uses pidfds when the kernel and Python expose them. It was not exercised in this run. On macOS, detached helpers are checked by PID and microsecond-resolution start time just before signalling. A PID can still exit and be reused between that check and the signal. Detached cleanup covers direct children observed while the runner was live. A helper that detached and was already reparented before observation is outside that coverage.

Later verification covered Android build routes, HTTP result correlation and the real firmware notification fault schedule. See the current matrix assessment. The mounted driver behavior from `node-driver.test.tsx:114` remains open.
