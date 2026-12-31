> Historical notes from EvenRealities and Odd Realities contributors at `09bc6bb`. See the [source and license](../../README.md). Paths and commands describe the original checkout. Links and setup instructions have been edited.

# R1 DFU engine vectors

`cargo test --offline --locked -p even-sdk r1_dfu:: --lib` passed 19 tests after the resume diagnostic additions. The tests in `crates/even-sdk/src/r1_dfu/transfer/source_vectors.rs` drive the shared transfer state machine with a test bootloader, not a real device. They cover the source 310-byte application fragmentation and PRN interval, seeded good and corrupt resumes, exact-boundary and fully-complete execution, and distinct invalid offset and init object size errors. Informational notices reproduce the source resume, rewind, failure and completion labels. A resumed mid-object CRC mismatch fails immediately, as the pinned source does; a fresh object CRC mismatch retains its bounded retries.

The native error representation uses typed `OffsetInvalid` and `InvalidObjectSize` enum cases for the source strings `r1_dfu_offset_invalid` and `r1_dfu_max_size`. Native callers must map enum cases rather than compare those old JavaScript strings. These unit tests do not replace real firmware or physical BLE validation.

The expanded suite subsequently passed 24 R1 DFU unit tests. Test bootloader cases separately corrupt the first PRN receipt and first final CRC, check exactly two DATA CREATEs and the committed image on successful retry, and reject an init CRC mismatch without EXECUTE. Repeated PRN mismatches now record all three failed attempts (including the final failed attempt) before reporting failure, matching the source diagnostic sequence.
