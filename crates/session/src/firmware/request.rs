//! App-facing, cancellable access to verified firmware. Native clients own
//! HTTPS, local permissions, background execution and user confirmation.
use super::cache::{Artifacts, CacheError, FirmwareCache, OfficialRelease, Spec};
use crate::DeviceRole;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
mod acquisition;
pub use acquisition::{AcquiredFirmware, FirmwareAcquisition, FirmwareLoader};

#[derive(Clone, Debug, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum FirmwareRequestError {
    #[error("Use an absolute app-private cache directory")]
    InvalidDirectory,
    #[error("No pinned source for this role and version")]
    UnknownRelease,
    #[error("Firmware request cancelled")]
    Cancelled,
    #[error("Firmware download timed out")]
    Timeout,
    #[error("Firmware download failed")]
    DownloadFailed,
    #[error("Firmware server returned HTTP {status}")]
    HttpStatus { status: u16, retryable: bool },
    #[error("Firmware source size mismatch: {detail}")]
    SourceSizeMismatch { larger: bool, detail: String },
    #[error("Firmware cache miss (offline; network disabled)")]
    OfflineMiss,
    #[error("Firmware cache invalid (offline; network disabled): {detail}")]
    OfflineInvalid { detail: String },
    #[error("Firmware cache I/O failed")]
    Io,
    #[error("Firmware did not match its release: {detail}")]
    InvalidData { detail: String },
}

impl From<CacheError> for FirmwareRequestError {
    fn from(error: CacheError) -> Self {
        match error {
            CacheError::Cancelled => Self::Cancelled,
            CacheError::Io(_) | CacheError::SourceIo(_) => Self::Io,
            other => Self::InvalidData {
                detail: other.to_string(),
            },
        }
    }
}

/// Stable failure codes for applications that present provisioning separately
/// from transport and installation. Preserve a failed acquisition's cause.
#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum FirmwareProvisionError {
    #[error("cache_error: {detail}")]
    CacheError { detail: String },
    #[error("cache_miss: {detail}")]
    CacheMiss { detail: String },
    #[error("cancelled")]
    Cancelled,
}

impl FirmwareProvisionError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::CacheError { .. } => "cache_error",
            Self::CacheMiss { .. } => "cache_miss",
            Self::Cancelled => "cancelled",
        }
    }
}

impl From<FirmwareRequestError> for FirmwareProvisionError {
    fn from(error: FirmwareRequestError) -> Self {
        match error {
            FirmwareRequestError::Cancelled => Self::Cancelled,
            FirmwareRequestError::OfflineMiss => Self::CacheMiss {
                detail: error.to_string(),
            },
            FirmwareRequestError::InvalidData { detail } => Self::CacheError { detail },
            _ => Self::CacheError {
                detail: error.to_string(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FirmwareFiles {
    pub version: String,
    /// The G2 bundle. Empty for a ring.
    pub bundle: Vec<u8>,
    /// The verified R1 application and init packet. Both empty for glasses.
    pub application: Vec<u8>,
    pub init_packet: Vec<u8>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct FirmwareRequest {
    cache: FirmwareCache,
    release: OfficialRelease,
    cancelled: AtomicBool,
    acquisitions: Mutex<Vec<Weak<FirmwareAcquisition>>>,
}

impl FirmwareFiles {
    fn from_artifacts(
        spec: &Spec<'_>,
        mut artifacts: Artifacts,
    ) -> Result<FirmwareFiles, FirmwareRequestError> {
        let mut get = |name: &'static str| {
            artifacts
                .remove(name)
                .ok_or(CacheError::InvalidCache("incomplete release"))
        };
        let (bundle, application, init_packet) = match spec.format {
            super::cache::Format::G2Bundle => (get("bundle.bin")?, vec![], vec![]),
            super::cache::Format::R1Zip => {
                (vec![], get("application.bin")?, get("application.dat")?)
            }
        };
        Ok(FirmwareFiles {
            version: spec.version.into(),
            bundle,
            application,
            init_packet,
        })
    }
}

impl FirmwareRequest {
    /// Accept an asynchronous cache provider's result directly so its failure
    /// cannot accidentally trigger fallback to a previous local download.
    pub fn prepare_ensured(
        &self,
        ensured: Result<super::cache::VerifiedFirmwareDirectory, FirmwareProvisionError>,
    ) -> Result<FirmwareFiles, FirmwareProvisionError> {
        self.reopen_verified_files(ensured?)
    }

    fn files(&self, artifacts: Artifacts) -> Result<FirmwareFiles, FirmwareRequestError> {
        FirmwareFiles::from_artifacts(&self.spec(), artifacts)
    }

    fn spec(&self) -> Spec<'static> {
        self.release.spec()
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl FirmwareRequest {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(
        root: String,
        role: DeviceRole,
        version: String,
    ) -> Result<Self, FirmwareRequestError> {
        use OfficialRelease::*;
        if !Path::new(&root).is_absolute() || root.contains('\0') {
            return Err(FirmwareRequestError::InvalidDirectory);
        }
        let release = match role {
            DeviceRole::G2Left | DeviceRole::G2Right if version == G2.spec().version => G2,
            DeviceRole::R1 if version == R1.spec().version => R1,
            DeviceRole::R1 if version == PreviousR1.spec().version => PreviousR1,
            _ => return Err(FirmwareRequestError::UnknownRelease),
        };
        Ok(Self {
            cache: FirmwareCache::new(root),
            release,
            cancelled: AtomicBool::new(false),
            acquisitions: Mutex::default(),
        })
    }

    pub fn source_url(&self) -> String {
        self.spec().source_url.as_str().into()
    }
    pub fn source_size(&self) -> u64 {
        self.spec().source.size as u64
    }
    pub fn source_sha256(&self) -> String {
        self.spec().source.sha256.into()
    }

    /// A cache miss returns None. Corrupt entries must be surfaced to the user.
    pub fn read_cache(&self) -> Result<Option<FirmwareFiles>, FirmwareRequestError> {
        match self.cache.read(&self.spec(), Some(&self.cancelled)) {
            Ok(files) => self.files(files).map(Some),
            Err(CacheError::Miss) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Explicit offline preparation distinguishes a missing version from
    /// corrupt data. It cannot claim a loader or start a native download.
    pub fn read_offline(&self) -> Result<FirmwareFiles, FirmwareRequestError> {
        match self.read_cache() {
            Ok(Some(files)) => Ok(files),
            Ok(None) => Err(FirmwareRequestError::OfflineMiss),
            Err(FirmwareRequestError::InvalidData { detail }) => {
                Err(FirmwareRequestError::OfflineInvalid { detail })
            }
            Err(error) => Err(error),
        }
    }

    /// Produce stable app-private file URLs for a file-based native consumer.
    /// Only the requested release members are exposed. This never downloads.
    pub fn verified_files(
        &self,
    ) -> Result<super::cache::VerifiedFirmwareDirectory, FirmwareRequestError> {
        self.cache
            .verified_files(&self.spec(), &self.cancelled)
            .map_err(Into::into)
    }

    /// Strict offline provisioning with stable errors for both device families.
    pub fn prepare_offline(&self) -> Result<FirmwareFiles, FirmwareProvisionError> {
        self.read_offline().map_err(Into::into)
    }

    /// Resolve an earlier verified_files result by member name and pinned
    /// identity. Missing or replaced files fail without modifying the cache.
    pub fn reopen_verified_files(
        &self,
        directory: super::cache::VerifiedFirmwareDirectory,
    ) -> Result<FirmwareFiles, FirmwareProvisionError> {
        let artifacts = self
            .cache
            .reopen_files(&self.spec(), &directory, &self.cancelled)
            .map_err(FirmwareRequestError::from)?;
        Ok(self.files(artifacts)?)
    }

    /// Verify the complete response before atomically publishing it. No update
    /// is initiated by reading or populating the cache.
    pub fn import_source(&self, data: Vec<u8>) -> Result<FirmwareFiles, FirmwareRequestError> {
        self.files(
            self.cache
                .import(&self.spec(), data.as_slice(), Some(&self.cancelled))?,
        )
    }

    /// Join an in-process acquisition of this exact cache entry. The first
    /// participant to take the loader drives I/O on behalf of every caller.
    pub fn begin_acquisition(&self) -> Arc<FirmwareAcquisition> {
        let mut active = self.acquisitions.lock().unwrap();
        active.retain(|weak| weak.strong_count() > 0);
        let acquisition = FirmwareAcquisition::join(self);
        if self.cancelled.load(Ordering::Acquire) {
            drop(active);
            acquisition.cancel();
        } else {
            active.push(Arc::downgrade(&acquisition));
        }
        acquisition
    }

    /// Cancel only this handle's waiters. Other handles sharing the download
    /// continue to own it, including when this handle started the network I/O.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let active = std::mem::take(&mut *self.acquisitions.lock().unwrap());
        for handle in active.into_iter().filter_map(|entry| entry.upgrade()) {
            handle.cancel();
        }
    }
}
