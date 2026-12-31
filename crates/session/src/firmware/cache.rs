//! Offline firmware import, cache reads and preflight validation.
mod owner;
mod spec;
mod verified_files;
mod zip;

pub use owner::{
    FirmwareOwnerState, FirmwareTarget, G2VersionReadback, G2VersionVerification, OwnerError,
};
pub use spec::{Artifact, BytePin, Format, OfficialRelease, SourceUrl, Spec};
pub use verified_files::{VerifiedFirmwareDirectory, VerifiedFirmwareFile};
pub use zip::extract_zip_members;

use super::G2OtaTransfer;
use crate::r1_dfu::R1FirmwareTransfer;
use even_protocol::{g2::ota, r1::dfu};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub type Artifacts = BTreeMap<String, Vec<u8>>;
pub type Result<T> = std::result::Result<T, CacheError>;

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("invalid firmware specification: {0}")]
    InvalidSpec(&'static str),
    #[error("firmware source must be an HTTPS URL")]
    InvalidUrl,
    #[error("firmware cache miss")]
    Miss,
    #[error("invalid firmware cache entry: {0}")]
    InvalidCache(&'static str),
    #[error("{0}")]
    Manifest(String),
    #[error("firmware cache I/O: {0}")]
    Io(#[from] io::Error),
    #[error("firmware source I/O: {0}")]
    SourceIo(io::ErrorKind),
    #[error("firmware operation cancelled")]
    Cancelled,
    #[error("{name} size mismatch (expected {expected} bytes)")]
    Size { name: String, expected: usize },
    #[error("{0} SHA-256 mismatch")]
    Hash(String),
    #[error("invalid firmware ZIP: {0}")]
    InvalidZip(&'static str),
    #[error("unsafe ZIP member")]
    UnsafeZipMember,
    #[error("encrypted ZIP member")]
    EncryptedZipMember,
    #[error("unsupported ZIP format: {0}")]
    UnsupportedZip(&'static str),
    #[error("duplicate required ZIP member: {0}")]
    DuplicateZipMember(String),
    #[error("missing required ZIP member: {0}")]
    MissingZipMember(String),
    #[error("{0} ZIP CRC-32 mismatch")]
    Crc(String),
    #[error("invalid G2 bundle: {0}")]
    InvalidG2(String),
    #[error("invalid R1 init packet: {0}")]
    InvalidR1(String),
}

/// A separate store per application. The root is an app-controlled directory.
/// Pass the legacy `odd-realities/firmware` directory as the root to reuse its
/// per-device, per-version artifact directories.
#[derive(Debug, Clone)]
pub struct FirmwareCache {
    root: PathBuf,
}

impl FirmwareCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub(super) fn snapshot_path(&self, spec: &Spec<'_>) -> PathBuf {
        self.root
            .join("sources")
            .join(spec.device())
            .join(snapshot_name(spec))
    }

    /// Revalidate bytes on every read. A missing version is a cache miss, and
    /// missing or damaged files in an existing version are reported as errors.
    pub fn read(&self, spec: &Spec<'_>, cancel: Option<&AtomicBool>) -> Result<Artifacts> {
        check_cancel(cancel)?;
        spec.validate()?;
        let sources = self.root.join("sources");
        let device = sources.join(spec.device());
        let snapshot = if metadata_exists(&sources, true)? && metadata_exists(&device, true)? {
            open_cache_file(&device.join(snapshot_name(spec)))?
        } else {
            None
        };
        let artifacts = if let Some(file) = snapshot {
            let bytes = read_pinned(file, spec.source, "source", cancel)?;
            verify_source(spec, &bytes)?
        } else {
            self.read_legacy(spec, cancel)?
        };
        check_cancel(cancel)?;
        Ok(artifacts)
    }

    fn read_legacy(&self, spec: &Spec<'_>, cancel: Option<&AtomicBool>) -> Result<Artifacts> {
        let device = self.root.join(spec.device());
        let directory = device.join(spec.version);
        if !metadata_exists(&device, true)? || !metadata_exists(&directory, true)? {
            return Err(CacheError::Miss);
        }
        let mut artifacts = BTreeMap::new();
        for artifact in spec.artifacts {
            let file = open_cache_file(&directory.join(artifact.name))?
                .ok_or(CacheError::InvalidCache("required artifact is missing"))?;
            let bytes = read_pinned(file, artifact.pin, artifact.name, cancel)?;
            artifacts.insert(artifact.name.into(), bytes);
        }
        Ok(artifacts)
    }

    /// Import a caller-supplied local stream. A failed import leaves the previous
    /// snapshot readable. Same-version writers stage separately and publish in a
    /// single rename, so an R1 reader always gets both members from one archive.
    ///
    /// Cancellation is cooperative between reads and before commit. The caller
    /// owns any blocking source I/O and its timeout. After rename, import succeeds.
    pub fn import(
        &self,
        spec: &Spec<'_>,
        source: impl Read,
        cancel: Option<&AtomicBool>,
    ) -> Result<Artifacts> {
        self.import_before_publish(spec, source, cancel, || check_cancel(cancel))
    }

    pub(super) fn import_before_publish(
        &self,
        spec: &Spec<'_>,
        source: impl Read,
        cancel: Option<&AtomicBool>,
        begin_commit: impl FnOnce() -> Result<()>,
    ) -> Result<Artifacts> {
        check_cancel(cancel)?;
        spec.validate()?;
        let bytes =
            read_pinned(source, spec.source, "source", cancel).map_err(|error| match error {
                CacheError::Io(error) => CacheError::SourceIo(error.kind()),
                error => error,
            })?;
        let artifacts = verify_source(spec, &bytes)?;
        check_cancel(cancel)?;

        fs::create_dir_all(&self.root)?;
        let sources = self.root.join("sources");
        create_cache_directory(&sources)?;
        let device = sources.join(spec.device());
        create_cache_directory(&device)?;
        let (staged, mut file) = StagedFile::create(&device)?;
        let write_result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        write_result?;
        begin_commit()?;
        fs::rename(&staged.0, self.snapshot_path(spec))?;
        Ok(artifacts)
    }

    /// Open the latest G2 cache entry and use the SDK's official transfer gate.
    pub fn prepare_g2_transfer(&self, cancel: Option<&AtomicBool>) -> Result<G2OtaTransfer> {
        let spec = OfficialRelease::G2.spec();
        let mut files = self.read(&spec, cancel)?;
        let bundle = take_artifact(&mut files, "bundle.bin")?;
        let transfer = G2OtaTransfer::from_pinned_bundle(&bundle, spec.version)
            .map_err(CacheError::InvalidG2)?;
        check_cancel(cancel)?;
        Ok(transfer)
    }

    /// Open the latest R1 cache entry and use the SDK's official transfer gate.
    pub fn prepare_r1_transfer(&self, cancel: Option<&AtomicBool>) -> Result<R1FirmwareTransfer> {
        let spec = OfficialRelease::R1.spec();
        let mut files = self.read(&spec, cancel)?;
        let init = take_artifact(&mut files, "application.dat")?;
        let image = take_artifact(&mut files, "application.bin")?;
        let transfer = R1FirmwareTransfer::new(spec.version.into(), init, image)
            .map_err(|error| CacheError::InvalidR1(error.to_string()))?;
        check_cancel(cancel)?;
        Ok(transfer)
    }
}

fn take_artifact(artifacts: &mut Artifacts, name: &str) -> Result<Vec<u8>> {
    artifacts
        .remove(name)
        .ok_or(CacheError::InvalidCache("required artifact is missing"))
}

fn snapshot_name(spec: &Spec<'_>) -> String {
    format!("release-{}", spec.version)
}

fn verify_source(spec: &Spec<'_>, bytes: &[u8]) -> Result<Artifacts> {
    match spec.format {
        Format::G2Bundle => Ok(BTreeMap::from([(
            spec.artifacts[0].name.into(),
            bytes.to_vec(),
        )])),
        Format::R1Zip => extract_zip_members(bytes, spec.artifacts),
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(CacheError::Cancelled);
    }
    Ok(())
}

fn read_pinned(
    mut source: impl Read,
    pin: BytePin<'_>,
    name: &str,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        check_cancel(cancel)?;
        let max_read = chunk.len().min(pin.size.saturating_sub(bytes.len()) + 1);
        match source.read(&mut chunk[..max_read]) {
            Ok(0) => break,
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
        if bytes.len() > pin.size {
            break;
        }
    }
    pin.verify(&bytes, name)?;
    Ok(bytes)
}

fn metadata_exists(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if directory && metadata.is_dir() => Ok(true),
        Ok(metadata) if !directory && metadata.is_file() => Ok(true),
        Ok(_) => Err(CacheError::InvalidCache("unexpected filesystem entry type")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn create_cache_directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists && metadata_exists(path, true)? =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn open_cache_file(path: &Path) -> Result<Option<File>> {
    if metadata_exists(path, false)? {
        return Ok(Some(File::open(path)?));
    }
    Ok(None)
}

struct StagedFile(PathBuf);

impl StagedFile {
    fn create(directory: &Path) -> Result<(Self, File)> {
        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);
        loop {
            let sequence = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(".{}-{sequence}.part", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Verify an EVENOTA bundle against explicit pins for offline inspection.
/// Production transfers use the official release pins in the SDK.
pub fn verify_g2_bundle(
    bytes: &[u8],
    version: &str,
    bundle_pin: BytePin<'_>,
    main_pin: BytePin<'_>,
    require_six: bool,
) -> Result<ota::Bundle> {
    bundle_pin.verify(bytes, "G2 bundle")?;
    let bundle =
        ota::parse_bundle_typed(bytes).map_err(|error| CacheError::InvalidG2(error.to_string()))?;
    if bundle.version != version {
        return Err(CacheError::InvalidG2("version differs from pin".into()));
    }
    if require_six && bundle.components.len() != 6 {
        return Err(CacheError::InvalidG2("expected six components".into()));
    }
    let main = bundle
        .main_component()
        .ok_or_else(|| CacheError::InvalidG2("missing Apollo main component".into()))?;
    main_pin.verify(&main.payload, "G2 main component")?;
    Ok(bundle)
}

/// Verify R1 artifacts with explicit pins and Nordic init metadata for offline
/// inspection. Signature format checks do not validate a manufacturer signing chain.
pub fn verify_r1_package(
    init: &[u8],
    application: &[u8],
    init_pin: BytePin<'_>,
    application_pin: BytePin<'_>,
) -> Result<dfu::InitPacket> {
    init_pin.verify(init, "application.dat")?;
    application_pin.verify(application, "application.bin")?;
    let packet =
        dfu::parse_init_packet(init).map_err(|error| CacheError::InvalidR1(error.to_string()))?;
    let errors = dfu::validate_init_packet(&packet, Some(application), true, Some(3), Some(52));
    if !errors.is_empty() {
        return Err(CacheError::InvalidR1(errors.join(", ")));
    }
    Ok(packet)
}
