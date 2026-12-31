# Running the firmware reference tests

Run one test session at a time. A session can start a separate Renode
process for each participating device. Do not launch another session
until all of those processes have stopped. Both test scripts use the
same lock within a checkout. The workflow serializes scheduled and
manual runs. Use one checkout on the runner for local runs.

Use one dedicated macOS runner with Renode, Xcode, Python 3.11 or later,
Rust, a JDK, Kotlin and the dependency caches listed by
`scripts/native-reference.sh --help`. Set `EVEN_SOURCE` to a read-only
checkout containing commit `09bc6bb882c6cb784ed14bacde525220381fe07a`.
The default is `../even-realities`. Preload Cargo dependencies for the
pinned native workspace. The tests do not download release files.

Set `EVEN_FIRMWARE_CACHE` to a private directory. The default is
`$HOME/.cache/odd-realities/firmware`. Supply these files under that root.

| Device | Release | Files |
| --- | --- | --- |
| g2 | 2.4.1.4, 2.5.0.14 and 2.5.1.12 | bundle.bin |
| r1 | 2.5.0.0005 and 2.5.1.0007 | application.bin, application.dat and source.zip |

For example, put the first lens bundle in `g2/2.5.0.14/bundle.bin`.
Use the original ZIPs. Repacking extracted files changes their hash.

Run `bash scripts/firmware.sh` for the shared contract. The optional
arguments select additional suites.

| Command argument | Evidence |
| --- | --- |
| displays, ring, boards | Board and peripheral behavior |
| host, fixtures | Host helper tests and local release validation |
| bridge, gatt | Transport server and peer routing |
| live | Local host session against the pinned board |
| updates | G2 installation, R1 DFU, recovery, boot and storage verification |
| tools | CLI, synthetic audio and offline health checks |

Run `bash scripts/native-reference.sh list` to build and inspect the
native suite. Run `bash scripts/native-reference.sh run` to execute it.
The native reference clients use the pinned original SDK. The separate
app binding check uses the new library. The two firmware scripts share
a lock in `target/ref/running`. Never run another checkout concurrently
on the same machine. All generated inputs and outputs stay under target.
Do not upload this directory as a CI artifact.

For updates, install uv and make littlefs-python 0.19.2 available to
the pinned storage verifier. The board runner enables capture in the
temporary test workspace. The default G2 upgrade goes from 2.4.1.4 to
2.5.0.14. Set `EVEN_TEST_G2_TARGET=2.5.1.12` to test the next upgrade.
The Apple live suite enables both installation tests. It uses the
reference client. The Rust host tests use the local session.

Run the tests that need private release files without starting Renode
by setting `EVEN_FIRMWARE_CACHE` to the absolute cache path and running
`cargo test --locked -p board-cache -p glasses-session -p session-tests -- --ignored --test-threads=1`.
