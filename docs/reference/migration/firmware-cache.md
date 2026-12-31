# Verified firmware cache

> Historical source reference. Commands, paths, version claims, and results describe the archived checkout.
> Adapted from EvenRealities and Odd Realities contributors, [09bc6bb](https://github.com/hyperlapse122/even-realities/tree/09bc6bb882c6cb784ed14bacde525220381fe07a), source path `docs/migration/firmware-cache.md`. Original prose is [CC BY 4.0](../LICENSE-DOCS). This import updates links and may omit upstream material.

Rust hosts can import and verify local firmware through `even_sdk::firmware::cache`. Use `FirmwareCache::import` with an official release spec and a readable local file. `FirmwareCache::read` returns verified bytes keyed by artifact name and distinguishes a cache miss from an invalid entry or an I/O failure.

The official specs cover G2 2.5.1.12 and R1 2.5.0.0005 and 2.5.1.0007. Use `prepare_g2_transfer` or `prepare_r1_transfer` for the current release. These methods invoke the existing SDK transfer constructors and their official pins. The explicit-pin verification APIs support offline inspection. R1 verification checks the Nordic application digest and requires the signed packet format. Manufacturer signature-chain verification is outside this API.

Imports verify source size and SHA-256 before staging. R1 imports also validate ZIP paths, entry types, the central directory, required members, compression, CRC-32 and the member pins. ZIP members are decoded in memory. A same-directory rename publishes a single source snapshot under `sources/<device>/release-<version>`. Each read revalidates that snapshot. Concurrent imports use separate staging files, so a reader cannot see a partial archive or mixed members. A caller can cancel between source reads and before commit. The caller owns the lifetime and timeout of a blocking read.

A root pointing to an existing `odd-realities/firmware` directory also reads legacy `<device>/<version>/<artifact>` entries when an imported snapshot is absent. Use a cache directory controlled by the application. Imported snapshots and legacy artifact directories contain upstream firmware and belong outside the repository.

## Reopening a verified download

`FirmwareRequest.prepare_offline` distinguishes a missing release
(`cache_miss`), a failed read (`cache_error`) and cancellation. Callers that
need the original typed source and integrity errors can use `read_offline`.
The Kotlin and Swift bindings expose these as `prepareOffline` and `readOffline`.

Use `reopenVerifiedFiles` to consume a previous `verifiedFiles` export.
The request resolves members by name under its own pinned directory, checks
the release identity, rejects redirected URLs and reads each file against its
recorded size and digest. R1 members may arrive in either order. A missing,
corrupted or replaced member stops preparation. Reopening never repairs the
export or connects to a device. Only a new `verifiedFiles` request may
rematerialize the export. The source cases
and pinned release tests
exercise these outcomes with the local archives.

## Owner validation

`FirmwareOwnerState::validate_start` checks disposal, per-device-family busy state, the R1 hardware and bond guards, and target identity before the host releases a link. A typed address must match a known device of the selected role. A blank address uses the linked device for that role first. `G2VersionReadback::verify` checks the report against current ready links, the right lens generation, and the target or its paired lens. The host can call it with a sample received during reboot once the transfer finishes.

The SDK now exercises session release and fresh post-reboot readback for both targets in transfer tests. Feature reset races across G2 and R1 still need separate verification.

## Concurrent requests

Call `beginAcquisition()` once per caller. Requests share a download within the process when they name the same absolute cache location, device family and pinned version. Either G2 lens can join the same download. Each request gets an independent result.

1. Call `takeLoader()` on each acquisition. Exactly one caller receives a loader. Run that loader in a task whose lifetime is independent of the initiating screen.
2. Call `checkCache()` on a worker thread. A true result completes the acquisition from the cache or reports a validation error. A false result requests a download on a miss or an invalid snapshot. I/O failures propagate.
3. Monitor `awaitStop()` concurrently. Cancel native networking if it returns true. On success call `provide(data)` on a worker thread. Report non-success responses with `reportHttpStatus(status)`, and short or oversized bodies with `reportSizeMismatch(larger)`. For other transport failures call `fail(timedOut)`. Keep URLs, headers and response bodies out of errors.
4. Await `awaitResult()` on every acquisition. Cancel a departing caller with `cancel()`. The last caller leaving before publication cancels the transfer. After the atomic rename begins, Rust reports the outcome of that operation to remaining waiters. Timeout or cancellation never reverses a committed rename.

The ten coordination tests check single ownership, shared success, caller cancellation, last-observer cleanup, timeout and retry, isolation between roots and releases, and joining a publication in progress. The direct read/import examples below remain available for clients that already own a response. They do not coordinate independent network requests.

## Verification

```sh
cargo test --locked --offline -p even-sdk --test firmware_cache
```

The focused suite uses fabricated inputs. An opt-in test reads an existing authorized cache and checks both transfer constructors and mixed R1 rejection.

```sh
EVEN_FIRMWARE_CACHE=/path/to/local/cache cargo test --locked --offline -p even-sdk \
  --test firmware_cache locally_supplied_releases_pass_transfer_validation_and_reject_mixed_r1_members -- --ignored --exact
```

A second opt-in test imports both original R1 archives from `r1/<version>/source.zip`. The release archives were missing in the initial developer cache. A separate cache was populated from each pinned CDN URL after verifying size and SHA-256. Both imports and reads passed in the same test (1.03 s). The two original ZIPs remained outside the repository.

```sh
EVEN_FIRMWARE_CACHE=/path/to/local/cache cargo test --locked --offline -p even-sdk \
  --test firmware_cache locally_supplied_r1_archives_roundtrip_through_offline_cache -- --ignored --exact
```

## Kotlin and Swift callers

The public `FirmwareRequest` object takes an absolute app-private cache directory, a lens or ring role, and a pinned version. Both lenses share the same G2 release. A wrong family, unknown version or relative directory fails before file or network access. `sourceUrl()`, `sourceSize()` and `sourceSha256()` describe the complete vendor response. For R1 the source is a ZIP and the verified output is an application with a matching init packet.

The Android downloader and Apple downloader own the cancellable HTTPS request. They reject redirects and unexpected lengths. An explicit online request can replace a missing or corrupt snapshot after verification. For offline use, `readOffline()` revalidates the snapshot and distinguishes a miss from invalid data without contacting the vendor. Neither download nor cache access sends firmware to a device. The user separately confirms installation.

Run these blocking calls outside the UI thread. Keep the request alive until the native download and any Rust import have finished. On cancellation, cancel the native network operation and call `request.cancel()`. A cancelled handle cannot be reused.

```kotlin
val request = FirmwareRequest(cacheDirectory.absolutePath, DeviceRole.G2_LEFT, "2.5.1.12")
val files = request.use {
    it.readCache() ?: it.importSource(downloadExact(it.sourceUrl(), it.sourceSize()))
}
check(files.bundle.isNotEmpty())
```

```swift
let request = try FirmwareRequest(root: directory.path, role: .r1, version: "2.5.0.0005")
let files: FirmwareFiles
if let cached = try request.readCache() {
    files = cached
} else {
    let data = try await downloadExact(request.sourceUrl(), request.sourceSize())
    files = try request.importSource(data: data)
}
```

Here `downloadExact` stands for the platform HTTPS adapter linked above. Both examples ship real implementations. The SDK leaves the networking library to the caller.

Call `verifiedFiles()` on a worker thread if a consumer needs local URLs. The method revalidates the source before returning the directory URI and each member’s name, size, SHA-256 and file URI. The directory is `verified/<device>/<version>/<source-sha256>/` inside the private cache. A missing or corrupt member is recreated with a same-directory atomic rename. A symbolic link in its place produces an error. Keep the directory private and revalidate before use. No archive or firmware bytes should enter source control.

The SDK cache tests imported the original G2 bundle and both R1 ZIPs, checked each output against the separate authorized release files, rejected changed source bytes and re-opened the previous snapshot. The iOS simulator also downloaded the R1 2.5.0.0005 vendor ZIP, verified it and reused the cache after relaunch. Android JVM tests used controlled responses for failures and the pinned vendor releases for file URIs and online repair. On iOS the offline action also verified the R1 archive after an HTTPS download. These checks did not start an installation.

```sh
EVEN_FIRMWARE_CACHE=/path/to/local/cache \
  cargo test --offline --locked -p even-sdk --test firmware_cache -- --include-ignored
```

The archive tests read `r1/2.5.0.0005/source.zip` and `r1/2.5.1.0007/source.zip` under `EVEN_FIRMWARE_CACHE`. Do not package them.
