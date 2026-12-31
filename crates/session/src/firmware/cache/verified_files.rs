//! Materialize the approved members of an already verified snapshot for
//! callers that require file URLs. Normal SDK transfers use in-memory bytes.
use super::{
    CacheError, FirmwareCache, Result, Spec, StagedFile, check_cancel, create_cache_directory,
    metadata_exists, open_cache_file, read_pinned,
};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct VerifiedFirmwareFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub uri: String,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct VerifiedFirmwareDirectory {
    pub device: String,
    pub version: String,
    pub directory_uri: String,
    pub files: Vec<VerifiedFirmwareFile>,
}

// FirmwareRequest accepts only absolute paths. Android, iOS and macOS all
// use UTF-8 POSIX paths. Leave path separators and URI unreserved bytes alone.
fn file_uri(path: &Path) -> Result<String> {
    use std::fmt::Write;
    let path = path
        .to_str()
        .filter(|p| p.starts_with('/'))
        .ok_or(CacheError::InvalidCache("expected an absolute UTF-8 path"))?;
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        match byte {
            b'/' | b'-' | b'_' | b'.' | b'~' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                uri.push(char::from(byte))
            }
            _ => write!(&mut uri, "%{byte:02X}").unwrap(),
        }
    }
    Ok(uri)
}

impl FirmwareCache {
    /// Reopen a prior export without repairing, redownloading or following a
    /// caller-supplied URL. Check the release pins even for a known directory.
    pub(in crate::firmware) fn reopen_files(
        &self,
        spec: &Spec<'_>,
        export: &VerifiedFirmwareDirectory,
        cancel: &AtomicBool,
    ) -> Result<super::Artifacts> {
        check_cancel(Some(cancel))?;
        let device = spec.device();
        let version = spec.version;
        if export.device != device {
            return Err(CacheError::InvalidCache("wrong firmware device"));
        }
        if export.version != version {
            return Err(CacheError::Manifest(format!(
                "{device} cache holds {}, pinned {version}",
                export.version
            )));
        }
        for artifact in spec.artifacts {
            if !export.files.iter().any(|entry| entry.name == artifact.name) {
                return Err(CacheError::Manifest(format!(
                    "{device} {version} cache has no {}",
                    artifact.name
                )));
            }
        }
        if export.files.len() != spec.artifacts.len() {
            return Err(CacheError::InvalidCache("unexpected firmware members"));
        }
        let mut directory = self.root.clone();
        for part in ["verified", device, version, spec.source.sha256] {
            directory.push(part);
            if !metadata_exists(&directory, true)? {
                return Err(CacheError::InvalidCache("verified directory is gone"));
            }
        }
        if export.directory_uri != format!("{}/", file_uri(&directory)?) {
            return Err(CacheError::InvalidCache("wrong verified directory"));
        }
        let mut result = super::Artifacts::new();
        for artifact in spec.artifacts {
            let path = directory.join(artifact.name);
            let uri = file_uri(&path)?;
            if !export.files.iter().any(|entry| {
                entry.name == artifact.name
                    && entry.uri == uri
                    && entry.size == artifact.pin.size as u64
                    && entry.sha256 == artifact.pin.sha256
            }) {
                return Err(CacheError::InvalidCache("verified member metadata changed"));
            }
            let file =
                open_cache_file(&path)?.ok_or(CacheError::InvalidCache("verified file is gone"))?;
            let bytes = read_pinned(file, artifact.pin, artifact.name, Some(cancel))?;
            result.insert(artifact.name.into(), bytes);
        }
        check_cancel(Some(cancel))?;
        Ok(result)
    }

    pub(in crate::firmware) fn verified_files(
        &self,
        spec: &Spec<'_>,
        cancel: &AtomicBool,
    ) -> Result<VerifiedFirmwareDirectory> {
        let bytes = self.read(spec, Some(cancel))?;
        let mut directory = self.root.clone();
        for component in ["verified", spec.device(), spec.version, spec.source.sha256] {
            directory.push(component);
            create_cache_directory(&directory)?;
        }
        let mut files = Vec::with_capacity(spec.artifacts.len());
        for artifact in spec.artifacts {
            check_cancel(Some(cancel))?;
            let target = directory.join(artifact.name);
            let matches = match open_cache_file(&target)? {
                None => false,
                Some(file) => match read_pinned(file, artifact.pin, artifact.name, Some(cancel)) {
                    Ok(_) => true,
                    Err(CacheError::Size { .. } | CacheError::Hash(_)) => false,
                    Err(other) => return Err(other),
                },
            };
            if !matches {
                let (part, mut output) = StagedFile::create(&directory)?;
                let input = bytes
                    .get(artifact.name)
                    .ok_or(CacheError::InvalidCache("member missing"))?;
                output.write_all(input)?;
                output.sync_all()?;
                drop(output);
                check_cancel(Some(cancel))?;
                // Recheck the destination type. Concurrent writers are allowed
                // only for this exact release with the same member hashes.
                metadata_exists(&target, false)?;
                fs::rename(&part.0, &target)?;
            }
            files.push(VerifiedFirmwareFile {
                name: artifact.name.into(),
                size: artifact.pin.size as u64,
                sha256: artifact.pin.sha256.to_owned(),
                uri: file_uri(&target)?,
            });
        }
        check_cancel(Some(cancel))?;
        Ok(VerifiedFirmwareDirectory {
            device: spec.device().into(),
            version: spec.version.into(),
            directory_uri: format!("{}/", file_uri(&directory)?),
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware::cache::{Artifact, BytePin, Format, SourceUrl};

    #[test]
    fn percent_encodes_file_paths_without_changing_directory_boundaries() {
        assert_eq!(
            file_uri(Path::new("/private/가 1/100%?#.bin")).unwrap(),
            "file:///private/%EA%B0%80%201/100%25%3F%23.bin"
        );
        assert!(file_uri(Path::new("relative")).is_err());
    }

    #[test]
    fn reopen_checks_the_export_and_revalidates_members_without_repair() {
        let root = tempfile::tempdir().unwrap();
        let cache = FirmwareCache::new(root.path());
        let pin = BytePin {
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        let spec = Spec {
            version: "1.0",
            source_url: SourceUrl::parse("https://firmware.invalid/bundle.bin").unwrap(),
            source: pin,
            artifacts: &[Artifact {
                name: "bundle.bin",
                member: "bundle.bin",
                pin,
            }],
            format: Format::G2Bundle,
        };
        let cancel = AtomicBool::new(false);
        let imported = cache.import(&spec, &b"abc"[..], None).unwrap();
        let mut export = cache.verified_files(&spec, &cancel).unwrap();
        assert_eq!(
            cache.reopen_files(&spec, &export, &cancel).unwrap(),
            imported
        );

        let uri = std::mem::replace(&mut export.files[0].uri, "file:///unrelated".into());
        assert!(matches!(
            cache.reopen_files(&spec, &export, &cancel),
            Err(CacheError::InvalidCache("verified member metadata changed"))
        ));
        export.files[0].uri = uri;

        let member = root
            .path()
            .join("verified/g2/1.0")
            .join(pin.sha256)
            .join("bundle.bin");
        fs::write(&member, b"xyz").unwrap();
        assert!(matches!(
            cache.reopen_files(&spec, &export, &cancel),
            Err(CacheError::Hash(name)) if name == "bundle.bin"
        ));
        assert_eq!(fs::read(&member).unwrap(), b"xyz");
        assert_eq!(cache.verified_files(&spec, &cancel).unwrap(), export);
        assert_eq!(fs::read(&member).unwrap(), b"abc");
    }
}
