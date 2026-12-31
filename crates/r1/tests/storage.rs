// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

use r1_health::{
    gomore::{GoMoreFrame, GoMoreValue},
    storage::{AppDocument, AppStorage, HealthSource, StorageError},
};
use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

static NEXT_DIRECTORY: AtomicUsize = AtomicUsize::new(0);

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        loop {
            let index = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "r1-health-storage-test-{}-{index}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("creating sandbox failed: {error}"),
            }
        }
    }

    fn open(&self) -> AppStorage {
        AppStorage::new(self.0.to_str().unwrap().into()).unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const LEGACY: HealthSource = HealthSource::Legacy;
const RAW: &str = "go_more_raw.tsv";
const EXPORT: &str = "go_more_raw_export.tsv";
const READY: AppDocument = AppDocument::HealthReady;
const ORIGINAL_ROW: &str = "1700000000000\t2\t1\t2\t0\theartRate\tt\ts\tbpm=61\t01\n";

fn frame(epoch_ms: i64, bpm: i64) -> GoMoreFrame {
    GoMoreFrame {
        epoch_ms,
        module_wire: 2,
        cmd_wire: 1,
        sub_wire: 2,
        status: 0,
        metric: "heartRate".into(),
        time: "2026-12-18 03:04:05".into(),
        summary: format!("heartRate/point 8B bpm={bpm}"),
        values: vec![GoMoreValue {
            key: "bpm".into(),
            value: bpm,
        }],
        hex: "0102030405060708".into(),
    }
}

#[test]
fn missing_records_are_absent() {
    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    storage.initialize_health(LEGACY).unwrap();
    assert_eq!(storage.health_count(LEGACY).unwrap(), 0);
    assert_eq!(storage.export_health(LEGACY).unwrap(), None);
    assert_eq!(storage.read_document(READY).unwrap(), None);
    assert!(!sandbox.path(RAW).exists());
}

#[test]
fn document_replacement_leaves_only_the_committed_files() {
    let sandbox = Sandbox::new();
    {
        let storage = sandbox.open();
        storage
            .write_document(READY, r#"{"old":true}"#.into())
            .unwrap();
        storage
            .write_document(READY, r#"{"new":true}"#.into())
            .unwrap();
    }
    assert_eq!(
        sandbox.open().read_document(READY).unwrap().as_deref(),
        Some(r#"{"new":true}"#)
    );
    let names: Vec<_> = fs::read_dir(&sandbox.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["health_ready.json"]);
}

#[test]
fn interrupted_document_recovers_complete_legacy_stage() {
    let sandbox = Sandbox::new();
    let saved = r#"{"latest":{"heartRateBpm":72}}"#;
    let target = sandbox.path("health_ready.json");
    let ready = sandbox.path("health_ready.json.ready");
    fs::write(&ready, saved).unwrap();
    fs::write(sandbox.path("health_ready.json.tmp"), "{").unwrap();
    assert!(!target.exists());
    let [first, second] = [sandbox.open(), sandbox.open()];
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let concurrent = scope.spawn(|| {
            start.wait();
            second.read_document(READY)
        });
        start.wait();
        assert_eq!(first.read_document(READY).unwrap().as_deref(), Some(saved));
        assert_eq!(concurrent.join().unwrap().unwrap().as_deref(), Some(saved));
    });
    assert_eq!(fs::read_to_string(target).unwrap(), saved);
    assert!(!ready.exists());
}

#[test]
fn failed_document_writes_keep_the_committed_data_and_report_errors() {
    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    storage.write_document(READY, r#""old""#.into()).unwrap();
    for suffix in ["tmp", "ready"] {
        let obstruction = sandbox.path(&format!("health_ready.json.{suffix}"));
        fs::create_dir(&obstruction).unwrap();
        assert!(matches!(
            storage.write_document(READY, r#""new""#.into()),
            Err(StorageError::Io { action, file, .. })
                if action == "Writing" && file == "health_ready.json"
        ));
        assert_eq!(sandbox.read("health_ready.json"), r#""old""#);
        fs::remove_dir(obstruction).unwrap();
    }
    assert!(matches!(
        storage.write_document(READY, "{".into()),
        Err(StorageError::InvalidJson { .. })
    ));
    assert_eq!(
        storage.read_document(READY).unwrap().as_deref(),
        Some(r#""old""#)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn failed_stage_creation_and_atomic_replace_preserve_the_document() {
    fn set_flag(path: &std::path::Path, flag: &str) {
        assert!(
            std::process::Command::new("/usr/bin/chflags")
                .arg(flag)
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }

    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    let target = sandbox.path("health_ready.json");
    let old = r#""old""#;
    storage.write_document(READY, old.into()).unwrap();
    // An immutable directory disallows opening a new stage. An immutable
    // target allows staging, but the filesystem rejects the final rename.
    for path in [&sandbox.0, &target] {
        set_flag(path, "uchg");
        let failure = storage.write_document(READY, r#""new""#.into());
        set_flag(path, "nouchg");
        assert!(matches!(
            failure,
            Err(StorageError::Io { action, file, .. })
                if action == "Writing" && file == "health_ready.json"
        ));
        assert_eq!(storage.read_document(READY).unwrap().as_deref(), Some(old));
        assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 1);
    }
    let new = r#""new""#;
    storage.write_document(READY, new.into()).unwrap();
    assert_eq!(
        sandbox.open().read_document(READY).unwrap().as_deref(),
        Some(new)
    );
}

#[test]
fn document_reads_report_io_and_parse_errors_and_accept_repaired_content() {
    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    let corrupt = r#"{"version":1,"#;
    fs::write(sandbox.path("health_ready.json"), corrupt).unwrap();
    assert!(matches!(
        storage.read_document(READY),
        Err(StorageError::InvalidJson { file, line: 1, .. }) if file == "health_ready.json"
    ));
    assert_eq!(sandbox.read("health_ready.json"), corrupt);
    fs::write(sandbox.path("health_ready.json"), [0xff]).unwrap();
    assert!(matches!(
        storage.read_document(READY),
        Err(StorageError::Io { action, file, .. })
            if action == "Reading" && file == "health_ready.json"
    ));
    fs::remove_file(sandbox.path("health_ready.json")).unwrap();
    fs::create_dir(sandbox.path("health_ready.json")).unwrap();
    let unreadable = storage.read_document(READY).unwrap_err();
    assert!(
        matches!(&unreadable, StorageError::Io { file, detail, .. }
            if file == "health_ready.json" && !detail.is_empty()
                && unreadable.to_string().contains(detail.as_str())),
        "{unreadable}"
    );

    fs::remove_dir(sandbox.path("health_ready.json")).unwrap();
    storage.write_document(READY, "{}".into()).unwrap();
    assert_eq!(
        sandbox.open().read_document(READY).unwrap().as_deref(),
        Some("{}")
    );
}

#[test]
fn clear_removes_target_and_stages_without_promoting_them() {
    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    storage.write_document(READY, r#""a""#.into()).unwrap();
    fs::write(sandbox.path("health_ready.json.ready"), r#""b""#).unwrap();
    fs::write(sandbox.path("health_ready.json.tmp"), "{").unwrap();
    storage.clear_document(READY).unwrap();
    storage.clear_document(READY).unwrap();
    assert_eq!(fs::read_dir(&sandbox.0).unwrap().count(), 0);
}

#[test]
fn sandbox_paths_reject_relative_roots_and_do_not_follow_record_symlinks() {
    assert!(matches!(
        AppStorage::new("../storage".into()),
        Err(StorageError::InvalidDirectory)
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let sandbox = Sandbox::new();
        let outside = Sandbox::new();
        let outside_file = outside.path("sentinel.json");
        fs::write(&outside_file, r#"{"outside":true}"#).unwrap();
        let storage = sandbox.open();
        for name in ["health_ready.json", "health_ready.json.ready"] {
            symlink(&outside_file, sandbox.path(name)).unwrap();
            assert!(matches!(
                storage.read_document(READY),
                Err(StorageError::Io { .. })
            ));
            assert!(matches!(
                storage.write_document(READY, "{}".into()),
                Err(StorageError::Io { .. })
            ));
            storage.clear_document(READY).unwrap();
        }
        symlink(&outside_file, sandbox.path("health_ready.json.tmp")).unwrap();
        storage.write_document(READY, "{}".into()).unwrap();
        assert_eq!(
            fs::read_to_string(outside_file).unwrap(),
            r#"{"outside":true}"#
        );
    }
}

#[test]
fn health_sources_restore_export_and_clear_independently() {
    let sandbox = Sandbox::new();
    let [hardware, renode, unknown] = [
        HealthSource::Hardware,
        HealthSource::Renode,
        HealthSource::Unknown,
    ];
    {
        let storage = sandbox.open();
        storage.append_health(LEGACY, frame(1, 50)).unwrap();
        storage.append_health(renode, frame(2, 60)).unwrap();
        storage.append_health(unknown, frame(3, 65)).unwrap();
        storage.initialize_health(hardware).unwrap();
        assert!(storage.health_frames(hardware, 10).unwrap().is_empty());
        storage.append_health(hardware, frame(4, 70)).unwrap();
    }
    let storage = sandbox.open();
    for (source, epoch, bpm, label) in [
        (hardware, 4, 70, "hardware"),
        (renode, 2, 60, "renode"),
        (unknown, 3, 65, "unknown"),
    ] {
        storage.initialize_health(source).unwrap();
        assert_eq!(
            storage.health_frames(source, 10).unwrap(),
            [frame(epoch, bpm)]
        );
        let export = storage.export_health(source).unwrap().unwrap();
        assert_eq!(export.file, format!("go_more_raw_export.{label}.tsv"));
        assert!(
            export
                .text
                .starts_with(&format!("# Transport source: {label}\n"))
        );
        assert!(sandbox.read(&export.file).contains(&format!("bpm={bpm}")));
    }
    assert!(sandbox.read(RAW).contains("bpm=50"));
    storage.clear_health(hardware).unwrap();
    assert!(!sandbox.path("go_more_raw_export.hardware.tsv").exists());
    assert!(!sandbox.path("go_more_raw.hardware.tsv").exists());
    assert!(
        sandbox
            .read("go_more_raw_export.renode.tsv")
            .contains("bpm=60")
    );
    assert!(sandbox.read(RAW).contains("bpm=50"));
    assert_eq!(storage.health_frames(renode, 10).unwrap(), [frame(2, 60)]);
}

#[test]
fn health_history_round_trips_exports_and_clears_leaving_ready_json() {
    let sandbox = Sandbox::new();
    let heart = frame(1_700_000_000_000, 72);
    let temperature = GoMoreFrame {
        metric: "temperature".into(),
        hex: "700e".into(),
        values: vec![GoMoreValue {
            key: "temperature".into(),
            value: 3696,
        }],
        ..heart.clone()
    };
    {
        let storage = sandbox.open();
        storage.initialize_health(LEGACY).unwrap();
        storage.append_health(LEGACY, heart.clone()).unwrap();
        storage.append_health(LEGACY, temperature.clone()).unwrap();
        assert_eq!(storage.health_count(LEGACY).unwrap(), 2);
        assert!(sandbox.read(RAW).contains("temperature"));
        let export = storage.export_health(LEGACY).unwrap().unwrap();
        assert_eq!(export.file, EXPORT);
        assert!(export.text.starts_with("# GoMore local RAW export"));
        assert!(sandbox.read(EXPORT).contains("700e"));
        storage
            .write_document(READY, "{\"ok\":true}\n".into())
            .unwrap();
        assert_eq!(
            storage.read_document(READY).unwrap().as_deref(),
            Some("{\"ok\":true}\n")
        );
    }
    let storage = sandbox.open();
    storage.initialize_health(LEGACY).unwrap();
    assert_eq!(storage.health_count(LEGACY).unwrap(), 2);
    assert_eq!(
        storage.health_frames(LEGACY, 10).unwrap(),
        [heart, temperature]
    );
    storage.clear_health(LEGACY).unwrap();
    assert_eq!(storage.health_count(LEGACY).unwrap(), 0);
    assert!(storage.health_frames(LEGACY, 10).unwrap().is_empty());
    assert_eq!(storage.export_health(LEGACY).unwrap(), None);
    assert!(!sandbox.path(RAW).exists());
    assert!(!sandbox.path(EXPORT).exists());
    assert_eq!(
        storage.read_document(READY).unwrap().as_deref(),
        Some("{\"ok\":true}\n")
    );
}

#[test]
fn health_preserves_int64_epoch_and_int32_value_limits_in_the_tsv() {
    let sandbox = Sandbox::new();
    let mut large = frame(9_007_199_254_740_993, i64::from(i32::MAX));
    large.values.push(GoMoreValue {
        key: "temperature".into(),
        value: i64::from(i32::MIN),
    });
    sandbox.open().append_health(LEGACY, large.clone()).unwrap();
    assert!(sandbox.read(RAW).starts_with("9007199254740993\t"));
    let storage = sandbox.open();
    storage.initialize_health(LEGACY).unwrap();
    assert_eq!(storage.health_frames(LEGACY, 10).unwrap(), [large]);
}

#[test]
fn health_failed_read_surfaces_cause_and_preserves_unread_history() {
    let sandbox = Sandbox::new();
    let raw = sandbox.path(RAW);
    let mut unreadable = ORIGINAL_ROW.as_bytes().to_vec();
    unreadable.push(0xff);
    fs::write(&raw, &unreadable).unwrap();
    let storage = sandbox.open();
    let assert_read_error = |error| {
        assert!(matches!(
            error,
            StorageError::Io { action, file, detail }
                if action == "Reading" && file == RAW && detail.contains("UTF-8")
        ));
    };
    assert_read_error(storage.initialize_health(LEGACY).unwrap_err());
    let pending = frame(2, 99);
    assert_read_error(storage.append_health(LEGACY, pending.clone()).unwrap_err());
    assert_eq!(storage.health_count(LEGACY).unwrap(), 1);
    assert_eq!(
        storage.health_frames(LEGACY, 10).unwrap(),
        std::slice::from_ref(&pending)
    );
    assert_eq!(fs::read(&raw).unwrap(), unreadable);

    fs::write(raw, ORIGINAL_ROW).unwrap();
    storage.initialize_health(LEGACY).unwrap();
    drop(storage);
    let reloaded = sandbox.open();
    reloaded.initialize_health(LEGACY).unwrap();
    let frames = reloaded.health_frames(LEGACY, 10).unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].values[0].value, 61);
    assert_eq!(frames[1], pending);
}

#[test]
fn first_append_after_failed_initial_read_merges_the_recovered_history() {
    let sandbox = Sandbox::new();
    let raw = sandbox.path(RAW);
    {
        let seed = sandbox.open();
        for bpm in 60..110 {
            seed.append_health(LEGACY, frame(bpm, bpm)).unwrap();
        }
    }
    let parked = sandbox.path("parked.tsv");
    fs::rename(&raw, &parked).unwrap();
    fs::create_dir(&raw).unwrap();
    let storage = sandbox.open();
    assert!(matches!(
        storage.initialize_health(LEGACY),
        Err(StorageError::Io { .. })
    ));
    fs::remove_dir(&raw).unwrap();
    fs::rename(parked, raw).unwrap();
    let latest = frame(200, 200);
    storage.append_health(LEGACY, latest.clone()).unwrap();
    assert_eq!(storage.health_count(LEGACY).unwrap(), 51);
    drop(storage);
    let reloaded = sandbox.open();
    reloaded.initialize_health(LEGACY).unwrap();
    let frames = reloaded.health_frames(LEGACY, 100).unwrap();
    assert_eq!(frames.len(), 51);
    assert_eq!(frames.first(), Some(&frame(60, 60)));
    assert_eq!(frames.last(), Some(&latest));
}

#[test]
fn health_failed_write_can_retry_without_duplicating_a_frame() {
    let sandbox = Sandbox::new();
    let storage = sandbox.open();
    let first = frame(1, 61);
    let pending = frame(2, 99);
    storage.append_health(LEGACY, first.clone()).unwrap();
    let original = fs::read(sandbox.path(RAW)).unwrap();
    let obstruction = sandbox.path("go_more_raw.tsv.tmp");
    fs::create_dir(&obstruction).unwrap();
    assert!(matches!(
        storage.append_health(LEGACY, pending.clone()),
        Err(StorageError::Io { action, .. }) if action == "Writing"
    ));
    assert_eq!(fs::read(sandbox.path(RAW)).unwrap(), original);
    fs::remove_dir(obstruction).unwrap();
    storage.initialize_health(LEGACY).unwrap();
    drop(storage);
    let reloaded = sandbox.open();
    reloaded.initialize_health(LEGACY).unwrap();
    assert_eq!(
        reloaded.health_frames(LEGACY, 10).unwrap(),
        [first, pending]
    );
}

#[test]
fn health_retains_the_latest_2000_frames_on_restore_and_append() {
    use std::fmt::Write as _;

    let sandbox = Sandbox::new();
    let mut fixture = String::new();
    for epoch in 0..2005 {
        writeln!(fixture, "{epoch}\t2\t1\t2\t0\theartRate\tt\ts\tbpm=61\t01").unwrap();
    }
    fs::write(sandbox.path(RAW), fixture).unwrap();
    let storage = sandbox.open();
    storage.initialize_health(LEGACY).unwrap();
    let restored = storage.health_frames(LEGACY, 3000).unwrap();
    assert_eq!(restored.len(), 2000);
    assert_eq!(restored[0].epoch_ms, 5);
    assert_eq!(sandbox.read(RAW).lines().count(), 2000);
    storage.append_health(LEGACY, frame(2005, 61)).unwrap();
    assert_eq!(storage.health_count(LEGACY).unwrap(), 2000);
    let raw = sandbox.read(RAW);
    assert!(raw.starts_with("6\t"));
    assert_eq!(raw.lines().count(), 2000);
    assert!(raw.lines().last().unwrap().starts_with("2005\t"));
}

#[test]
fn concurrent_handles_merge_appends_and_clear_fences_initialization() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.path(RAW), ORIGINAL_ROW).unwrap();
    let owner = sandbox.open();
    let sibling = sandbox.open();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for epoch in 1..12 {
                sibling.append_health(LEGACY, frame(epoch, 90)).unwrap();
            }
        });
        start.wait();
        for epoch in 12..24 {
            owner.append_health(LEGACY, frame(epoch, 91)).unwrap();
        }
    });
    drop(sibling);
    drop(owner);
    let storage = sandbox.open();
    storage.initialize_health(LEGACY).unwrap();
    let mut epochs: Vec<_> = storage
        .health_frames(LEGACY, 30)
        .unwrap()
        .into_iter()
        .map(|frame| frame.epoch_ms)
        .collect();
    epochs.sort_unstable();
    assert_eq!(
        epochs,
        (1..24).chain([1_700_000_000_000]).collect::<Vec<_>>()
    );
    drop(storage);

    let owner = sandbox.open();
    let initializer = sandbox.open();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            initializer.initialize_health(LEGACY).unwrap();
        });
        start.wait();
        owner.clear_health(LEGACY).unwrap();
    });
    assert!(initializer.health_frames(LEGACY, 30).unwrap().is_empty());
    assert!(!sandbox.path(RAW).exists());
    owner.append_health(LEGACY, frame(30, 92)).unwrap();
    assert_eq!(
        initializer.health_frames(LEGACY, 30).unwrap(),
        [frame(30, 92)]
    );
}

#[test]
fn mixed_history_filters_non_health_modules_before_retention_and_export() {
    let sandbox = Sandbox::new();
    let path = sandbox.path(RAW);
    let non_health = ORIGINAL_ROW
        .replace("\t2\t1\t", "\t1\t1\t")
        .replace("heartRate", "system");
    let sport = ORIGINAL_ROW
        .replace("\t2\t1\t", "\t3\t1\t")
        .replace("heartRate", "sport");
    let mixed = format!("{ORIGINAL_ROW}{sport}{}", non_health.repeat(2001));
    fs::write(&path, &mixed).unwrap();
    let store = sandbox.open();
    store.initialize_health(LEGACY).unwrap();
    assert_eq!(store.health_count(LEGACY).unwrap(), 2);
    let mut other = frame(10, 99);
    other.module_wire = 1;
    store.append_health(LEGACY, other).unwrap();
    let export = store.export_health(LEGACY).unwrap().unwrap().text;
    assert!(export.contains("sport") && export.contains("heartRate"));
    assert!(!export.contains("system") && !export.contains("bpm=99"));
    assert_eq!(sandbox.read(RAW), mixed);
}

#[test]
fn damaged_history_cannot_be_overwritten_by_an_append_or_export() {
    for bad in ["bad raw data", "3\t?\t1\t2\t0\theartRate\tt\ts\tbpm=80\t02"] {
        let sandbox = Sandbox::new();
        let original = format!("{ORIGINAL_ROW}{bad}\n");
        fs::write(sandbox.path(RAW), &original).unwrap();
        let store = sandbox.open();
        let error = store.initialize_health(LEGACY).unwrap_err().to_string();
        assert!(error.contains("line 2") && !error.contains(bad));
        let later = frame(1234, 80);
        assert!(store.append_health(LEGACY, later.clone()).is_err());
        assert_eq!(
            store.health_frames(LEGACY, 10).unwrap(),
            std::slice::from_ref(&later)
        );
        assert!(store.export_health(LEGACY).is_err());
        assert_eq!(sandbox.read(RAW), original);
        assert!(!sandbox.path(EXPORT).exists());
        fs::write(sandbox.path(RAW), ORIGINAL_ROW).unwrap();
        store.initialize_health(LEGACY).unwrap();
        assert_eq!(store.health_count(LEGACY).unwrap(), 2);
        assert_eq!(store.health_frames(LEGACY, 1).unwrap(), [later]);
    }
}
