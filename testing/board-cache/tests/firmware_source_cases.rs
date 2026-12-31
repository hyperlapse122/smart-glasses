use board_cache::DeviceRole;
use board_cache::firmware::cache::{CacheError, FirmwareCache, OfficialRelease};
use board_cache::firmware::request::{FirmwareRequest, FirmwareRequestError};
use std::fs::{self, File};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

struct TempCache(PathBuf);

impl TempCache {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "even-firmware-source-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create temporary firmware cache: {error}"),
            }
        }
    }
}

impl Drop for TempCache {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn request(root: &Path, role: DeviceRole, version: &str) -> FirmwareRequest {
    FirmwareRequest::new(root.to_str().unwrap().into(), role, version.into()).unwrap()
}

fn completed<F: Future>(future: F) -> F::Output {
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("cache check did not complete acquisition"),
    }
}

#[test]
fn cache_io_errors_survive_preparation_and_prevent_download_fallback() {
    let temp = TempCache::new();
    // Looking up children of a regular file fails even for privileged runners.
    let root = temp.0.join("cache-file");
    fs::write(&root, b"unrelated").unwrap();
    let cache = FirmwareCache::new(&root);
    for (role, release) in [
        (DeviceRole::G2Right, OfficialRelease::G2),
        (DeviceRole::R1, OfficialRelease::R1),
    ] {
        assert!(matches!(
            cache.read(&release.spec(), None),
            Err(CacheError::Io(_))
        ));
        let request = request(&root, role, release.spec().version);
        assert!(matches!(
            request.read_offline(),
            Err(FirmwareRequestError::Io)
        ));
        assert_eq!(request.prepare_offline().unwrap_err().code(), "cache_error");
        let acquisition = request.begin_acquisition();
        let loader = acquisition.take_loader().unwrap();
        assert!(
            loader.check_cache(),
            "cache I/O failure must stop acquisition"
        );
        assert!(matches!(
            completed(acquisition.await_result()),
            Err(FirmwareRequestError::Io)
        ));
    }
}

#[test]
fn ensure_failure_is_preserved_without_a_hidden_second_read() {
    use board_cache::firmware::request::FirmwareProvisionError;
    let temp = TempCache::new();
    let g2 = request(
        &temp.0,
        DeviceRole::G2Left,
        OfficialRelease::G2.spec().version,
    );
    let failure = g2
        .prepare_ensured(Err(FirmwareProvisionError::CacheError {
            detail: "download_failed: offline".into(),
        }))
        .unwrap_err();
    assert_eq!(failure.code(), "cache_error");
    assert!(
        matches!(failure, FirmwareProvisionError::CacheError { detail } if detail == "download_failed: offline")
    );
    assert_eq!(g2.prepare_offline().unwrap_err().code(), "cache_miss");
    g2.cancel();
    assert_eq!(g2.prepare_offline().unwrap_err().code(), "cancelled");
}

#[test]
#[ignore = "requires existing local files for the pinned current R1 release"]
fn r1_acquisition_rejects_cache_with_a_valid_image_but_no_init_packet() {
    let source =
        PathBuf::from(std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE"));
    let temp = TempCache::new();
    let spec = OfficialRelease::R1.spec();
    let relative = Path::new(spec.device()).join(spec.version);
    let destination = temp.0.join(&relative);
    fs::create_dir_all(&destination).unwrap();
    fs::copy(
        source.join(&relative).join("application.bin"),
        destination.join("application.bin"),
    )
    .unwrap();

    let request = request(&temp.0, DeviceRole::R1, spec.version);
    assert!(
        matches!(request.read_offline(), Err(FirmwareRequestError::OfflineInvalid { detail }) if detail.contains("required artifact is missing"))
    );
    let acquisition = request.begin_acquisition();
    let loader = acquisition.take_loader().unwrap();
    assert!(
        loader.check_cache(),
        "incomplete release must stop acquisition"
    );
    assert!(
        matches!(completed(acquisition.await_result()), Err(FirmwareRequestError::InvalidData { detail }) if detail.contains("required artifact is missing"))
    );

    fs::copy(
        source.join(relative).join("application.dat"),
        destination.join("application.dat"),
    )
    .unwrap();
    assert!(request.read_offline().is_ok());
}

#[test]
#[ignore = "requires both locally supplied official R1 source ZIPs"]
fn official_r1_archives_validate_by_release_and_reject_crossed_init_packets() {
    let archives =
        PathBuf::from(std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE"));
    let temp = TempCache::new();
    let cache = FirmwareCache::new(&temp.0);
    let releases = [
        (OfficialRelease::PreviousR1, "2.5.0.0005"),
        (OfficialRelease::R1, "2.5.1.0007"),
    ];
    let packages = releases.map(|(release, version)| {
        let spec = release.spec();
        assert_eq!(spec.version, version);
        let zip = File::open(archives.join("r1").join(version).join("source.zip")).unwrap();
        cache.import(&spec, zip, None).unwrap()
    });

    for (index, (release, _)) in releases.into_iter().enumerate() {
        let spec = release.spec();
        assert_eq!(cache.read(&spec, None).unwrap(), packages[index]);

        let legacy_root = TempCache::new();
        let version = legacy_root.0.join("r1").join(spec.version);
        fs::create_dir_all(&version).unwrap();
        fs::write(
            version.join("application.bin"),
            &packages[index]["application.bin"],
        )
        .unwrap();
        fs::write(
            version.join("application.dat"),
            &packages[1 - index]["application.dat"],
        )
        .unwrap();
        assert!(matches!(
            FirmwareCache::new(&legacy_root.0).read(&spec, None),
            Err(CacheError::Hash(name) | CacheError::Size { name, .. }) if name == "application.dat"
        ));
    }
}

#[test]
fn cancelling_each_download_request_signals_its_stalled_loader() {
    let temp = TempCache::new();
    let root = &temp.0;
    for (role, release) in [
        (DeviceRole::G2Left, OfficialRelease::G2),
        (DeviceRole::R1, OfficialRelease::R1),
    ] {
        let request = FirmwareRequest::new(
            root.display().to_string(),
            role,
            release.spec().version.into(),
        )
        .unwrap();
        let acquisition = request.begin_acquisition();
        let loader = acquisition.take_loader().unwrap();
        assert!(!loader.check_cache());

        let mut result = std::pin::pin!(acquisition.await_result());
        let mut stop = std::pin::pin!(loader.await_stop());
        let mut context = Context::from_waker(Waker::noop());
        assert!(result.as_mut().poll(&mut context).is_pending());
        assert!(stop.as_mut().poll(&mut context).is_pending());

        request.cancel();
        assert!(matches!(
            result.poll(&mut context),
            Poll::Ready(Err(FirmwareRequestError::Cancelled))
        ));
        assert_eq!(stop.poll(&mut context), Poll::Ready(true));
    }
}
