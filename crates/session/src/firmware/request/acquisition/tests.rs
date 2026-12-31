use super::*;
use crate::DeviceRole;
use crate::firmware::cache::{Artifact, BytePin, Format, SourceUrl};
use std::future::Future;
use std::sync::atomic::AtomicU64;
use std::task::{Context, Poll, Waker};

struct Store(PathBuf);

impl Store {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let id = ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("even-acquire-{}-{id}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn request(&self) -> Arc<FirmwareAcquisition> {
        const PIN: BytePin = BytePin {
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        let spec = Spec {
            version: "1.0",
            source_url: SourceUrl::parse("https://firmware.invalid/bundle.bin").unwrap(),
            source: PIN,
            artifacts: &[Artifact {
                name: "bundle.bin",
                member: "bundle.bin",
                pin: PIN,
            }],
            format: Format::G2Bundle,
        };
        FirmwareAcquisition::subscribe(&FirmwareCache::new(&self.0), spec)
    }
    fn check_files(&self) {
        let directory = self.0.join("sources/g2");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        assert_eq!(
            std::fs::read(directory.join("release-1.0")).unwrap(),
            b"abc"
        );
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn ready<F: Future>(future: F) -> F::Output {
    let Poll::Ready(value) = std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("unexpected pending result")
    };
    value
}

#[test]
fn duplicate_handles_get_one_loader_then_use_the_verified_cache() {
    let store = Store::new();
    let a = store.request();
    let b = store.request();
    let task = a.take_loader().unwrap();
    assert!(!task.check_cache());
    assert!(b.take_loader().is_none());
    assert!(task.check_cache());
    task.provide(b"abc".to_vec());
    assert!(!ready(task.await_stop()));
    for handle in [&a, &b] {
        let result = ready(handle.await_result()).unwrap();
        assert!(!result.from_cache);
        assert_eq!(result.files.bundle, b"abc");
    }
    let next = store.request();
    assert!(next.take_loader().unwrap().check_cache());
    assert!(ready(next.await_result()).unwrap().from_cache);
    store.check_files();
}

#[test]
fn leaving_first_keeps_the_shared_request_alive_for_other_subscribers() {
    let store = Store::new();
    let a = store.request();
    let task = a.take_loader().unwrap();
    assert!(!task.check_cache());
    let b = store.request();
    a.cancel();
    assert!(matches!(ready(a.await_result()), Err(Error::Cancelled)));
    assert!(b.take_loader().is_none());
    task.provide(b"abc".to_vec());
    assert!(!ready(task.await_stop()));
    assert!(!ready(b.await_result()).unwrap().from_cache);
    store.check_files();
}

#[test]
fn a_dropped_awaiter_cancels_the_only_transfer_and_a_late_callback_cannot_publish() {
    let store = Store::new();
    let first = store.request();
    let task = first.take_loader().unwrap();
    assert!(!task.check_cache());
    {
        let mut result = std::pin::pin!(first.await_result());
        assert!(
            result
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    assert!(ready(task.await_stop()));
    let retry = store.request();
    let next = retry.take_loader().unwrap();
    assert!(!next.check_cache());
    task.provide(b"abc".to_vec());
    assert_eq!(std::fs::read_dir(&store.0).unwrap().count(), 0);
    next.provide(b"abc".to_vec());
    assert!(!ready(retry.await_result()).unwrap().from_cache);
    store.check_files();
}

#[test]
fn late_cancellation_during_publication_cannot_change_the_commit_result() {
    let store = Store::new();
    let first = store.request();
    let task = first.take_loader().unwrap();
    assert!(!task.check_cache());
    task.publish(b"abc", || first.cancel());
    assert!(!ready(first.await_result()).unwrap().from_cache);
    store.check_files();
}

#[test]
fn a_new_subscriber_joins_the_commit_even_after_a_network_timeout() {
    let store = Store::new();
    let first = store.request();
    let task = first.take_loader().unwrap();
    assert!(!task.check_cache());
    let mut second = None;
    task.publish(b"abc", || {
        task.fail(true);
        let other = store.request();
        assert!(other.take_loader().is_none());
        second = Some(other);
    });
    assert!(!ready(first.await_result()).unwrap().from_cache);
    assert!(!ready(second.unwrap().await_result()).unwrap().from_cache);
    store.check_files();
}

#[test]
fn failed_transport_timeout_bad_hash_and_dropped_loader_allow_retry() {
    let store = Store::new();
    for attempt in 0..4 {
        let handle = store.request();
        let task = handle.take_loader().unwrap();
        assert!(!task.check_cache());
        match attempt {
            0 => task.fail(true),
            1 => task.fail(false),
            2 => task.provide(b"xyz".to_vec()),
            _ => drop(task),
        }
        let error = ready(handle.await_result()).unwrap_err();
        assert!(matches!(
            (attempt, error),
            (0, Error::Timeout) | (1 | 3, Error::DownloadFailed) | (2, Error::InvalidData { .. })
        ));
        assert_eq!(std::fs::read_dir(&store.0).unwrap().count(), 0);
    }
    let next = store.request();
    let task = next.take_loader().unwrap();
    assert!(!task.check_cache());
    task.provide(b"abc".to_vec());
    assert!(ready(next.await_result()).is_ok());
    store.check_files();
}

#[test]
fn both_lenses_share_but_different_versions_and_private_roots_do_not() {
    let store = Store::new();
    let other = Store::new();
    let open = |path: &Store, role, version: &str| {
        FirmwareRequest::new(path.0.to_str().unwrap().to_string(), role, version.into()).unwrap()
    };
    let right = open(&store, DeviceRole::G2Right, "2.5.1.12");
    let left = open(&store, DeviceRole::G2Left, "2.5.1.12");
    let a = right.begin_acquisition();
    let b = left.begin_acquisition();
    let task = a.take_loader().unwrap();
    assert!(!task.check_cache());
    assert!(b.take_loader().is_none());
    right.cancel();
    assert!(matches!(ready(a.await_result()), Err(Error::Cancelled)));
    assert!(right.begin_acquisition().take_loader().is_none());
    let isolated = open(&other, DeviceRole::G2Right, "2.5.1.12").begin_acquisition();
    assert!(isolated.take_loader().is_some());
    let current = open(&store, DeviceRole::R1, "2.5.1.0007").begin_acquisition();
    let previous = open(&store, DeviceRole::R1, "2.5.0.0005").begin_acquisition();
    let _loader = current.take_loader().unwrap();
    assert!(previous.take_loader().is_some());
    left.cancel();
    assert!(ready(task.await_stop()));
    assert!(matches!(ready(b.await_result()), Err(Error::Cancelled)));
}

#[test]
fn corrupt_download_requires_offline_error_and_verified_online_repair() {
    let store = Store::new();
    let path = store.0.join("sources/g2/release-1.0");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for damaged in [&b"abc!"[..], b"xy", b"xyz"] {
        std::fs::write(&path, damaged).unwrap();
        let pending = store.request();
        let loader = pending.take_loader().unwrap();
        assert!(!loader.check_cache());
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        loader.provide(b"abc".to_vec());
        assert!(!ready(pending.await_result()).unwrap().from_cache);
        store.check_files();
    }
    let request = FirmwareRequest::new(
        store.0.display().to_string(),
        DeviceRole::G2Right,
        "2.5.1.12".into(),
    )
    .unwrap();
    assert!(matches!(request.read_offline(), Err(Error::OfflineMiss)));
    std::fs::write(store.0.join("sources/g2/release-2.5.1.12"), b"truncated").unwrap();
    assert!(
        matches!(request.read_offline(),Err(Error::OfflineInvalid{detail}) if detail.contains("size mismatch"))
    );
    request.cancel();
    assert!(matches!(request.read_offline(), Err(Error::Cancelled)));
}

#[test]
fn http_errors_are_typed_shared_and_do_not_stage_a_file() {
    let store = Store::new();
    for (status, expected) in [
        (302, false),
        (404, false),
        (408, true),
        (429, true),
        (500, true),
        (503, true),
    ] {
        let a = store.request();
        let b = store.request();
        let task = b.take_loader().unwrap();
        assert!(!task.check_cache());
        task.report_http_status(status);
        for handle in [&a, &b] {
            let error = ready(handle.await_result()).unwrap_err();
            assert!(error.to_string().contains(&format!("HTTP {status}")));
            assert!(
                matches!(error,Error::HttpStatus{status:actual,retryable} if actual == status && retryable==expected)
            );
        }
        assert_eq!(std::fs::read_dir(&store.0).unwrap().count(), 0);
    }
}

#[test]
fn oversized_or_truncated_source_is_rejected_before_creating_files() {
    let store = Store::new();
    for (data, expected) in [(b"ab".to_vec(), false), (b"abcd".to_vec(), true)] {
        let pending = store.request();
        let task = pending.take_loader().unwrap();
        assert!(!task.check_cache());
        task.provide(data);
        let failure = ready(pending.await_result()).unwrap_err();
        assert!(failure.to_string().contains(if expected {
            "source is larger"
        } else {
            "source is shorter"
        }));
        assert!(matches!(failure,Error::SourceSizeMismatch{larger,..} if larger==expected));
        assert_eq!(std::fs::read_dir(&store.0).unwrap().count(), 0);
    }
}
