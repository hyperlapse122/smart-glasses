use even_sdk::firmware::cache::{CacheError, FirmwareCache, OfficialRelease};
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct TestCache(PathBuf);

impl TestCache {
    fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "even-sdk-firmware-owners-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestCache {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rejects_corrupt_official_cache_before_provisioning() {
    let root = TestCache::new();
    let cache = FirmwareCache::new(&root.0);
    let g2 = OfficialRelease::G2.spec();
    let r1 = OfficialRelease::R1.spec();
    assert!(matches!(cache.read(&g2, None), Err(CacheError::Miss)));
    assert!(matches!(cache.read(&r1, None), Err(CacheError::Miss)));

    for spec in [g2, r1] {
        let version = root.0.join(spec.device()).join(spec.version);
        fs::create_dir_all(&version).unwrap();
        for artifact in spec.artifacts {
            // Match the installed release's length so the rejection must come
            // from its digest pin, rather than a missing or truncated file.
            File::create(version.join(artifact.name))
                .unwrap()
                .set_len(artifact.pin.size as u64)
                .unwrap();
        }
    }

    assert!(matches!(
        cache.read(&g2, None),
        Err(CacheError::Hash(name)) if name == "bundle.bin"
    ));
    assert!(matches!(
        cache.read(&r1, None),
        Err(CacheError::Hash(name)) if name == "application.bin"
    ));
}
#[test]
fn rejects_corrupt_official_cache_before_preparing_transfers() {
    let root = TestCache::new();
    let cache = FirmwareCache::new(&root.0);
    let g2 = OfficialRelease::G2.spec();
    let r1 = OfficialRelease::R1.spec();
    assert!(matches!(
        cache.prepare_g2_transfer(None),
        Err(CacheError::Miss)
    ));
    assert!(matches!(
        cache.prepare_r1_transfer(None),
        Err(CacheError::Miss)
    ));

    for spec in [g2, r1] {
        let version = root.0.join(spec.device()).join(spec.version);
        fs::create_dir_all(&version).unwrap();
        for artifact in spec.artifacts {
            // Match the installed release's length so the rejection must come
            // from its digest pin, rather than a missing or truncated file.
            File::create(version.join(artifact.name))
                .unwrap()
                .set_len(artifact.pin.size as u64)
                .unwrap();
        }
    }

    assert!(matches!(
        cache.prepare_g2_transfer(None),
        Err(CacheError::Hash(name)) if name == "bundle.bin"
    ));
    assert!(matches!(
        cache.prepare_r1_transfer(None),
        Err(CacheError::Hash(name)) if name == "application.bin"
    ));
}
