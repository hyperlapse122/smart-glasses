//! Blocking persistence for an app-owned sandbox directory.
//!
//! Handles opened on the same canonical directory share state within the
//! process. Calls on the same document run in queue order. Keep a handle alive
//! while collecting frames.

mod files;
mod health;

use crate::gomore::GoMoreFrame;
use files::Files;
use health::History;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, OnceLock, Weak},
};

#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum StorageError {
    #[error("Storage directory must be an absolute path")]
    InvalidDirectory,
    #[error("Storage is unavailable")]
    Unavailable,
    #[error("{action} {file} failed: {detail}")]
    Io {
        action: String,
        file: String,
        detail: String,
    },
    #[error("Parsing {file} failed at line {line}, column {column}")]
    InvalidJson {
        file: String,
        line: u64,
        column: u64,
    },
}

type Result<T> = std::result::Result<T, StorageError>;

/// The JSON documents owned by the local features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AppDocument {
    ToolsSettings,
    G2AppsData,
    HealthReady,
}

impl AppDocument {
    fn filename(self) -> &'static str {
        match self {
            Self::ToolsSettings => "tools_settings.json",
            Self::G2AppsData => "g2_apps_data.json",
            Self::HealthReady => "health_ready.json",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum HealthSource {
    Legacy,
    Hardware,
    Renode,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HealthExport {
    pub file: String,
    pub text: String,
}

#[derive(Default)]
struct DirectoryState {
    histories: Mutex<HashMap<HealthSource, History>>,
    tools_settings: DocumentQueue,
    g2_apps_data: DocumentQueue,
    health_ready: DocumentQueue,
}

impl DirectoryState {
    fn document_queue(&self, document: AppDocument) -> &DocumentQueue {
        match document {
            AppDocument::ToolsSettings => &self.tools_settings,
            AppDocument::G2AppsData => &self.g2_apps_data,
            AppDocument::HealthReady => &self.health_ready,
        }
    }
}

#[derive(Default)]
struct DocumentQueue {
    tickets: Mutex<DocumentTickets>,
    available: Condvar,
}

#[derive(Default)]
struct DocumentTickets {
    next: u64,
    serving: u64,
}

impl DocumentQueue {
    fn enter(&self) -> Result<DocumentTurn<'_>> {
        let mut tickets = self.tickets.lock().map_err(|_| StorageError::Unavailable)?;
        let ticket = tickets.next;
        tickets.next = ticket.wrapping_add(1);
        drop(
            self.available
                .wait_while(tickets, |tickets| tickets.serving != ticket)
                .map_err(|_| StorageError::Unavailable)?,
        );
        Ok(DocumentTurn(self))
    }
}

struct DocumentTurn<'a>(&'a DocumentQueue);

impl Drop for DocumentTurn<'_> {
    fn drop(&mut self) {
        let mut tickets = self
            .0
            .tickets
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        tickets.serving = tickets.serving.wrapping_add(1);
        self.0.available.notify_all();
    }
}

type OpenDirectories = Mutex<HashMap<PathBuf, Weak<DirectoryState>>>;

static OPEN_DIRECTORIES: OnceLock<OpenDirectories> = OnceLock::new();

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct AppStorage {
    files: Files,
    state: Arc<DirectoryState>,
}

impl AppStorage {
    fn with_history<T>(
        &self,
        source: HealthSource,
        action: impl FnOnce(&mut History) -> Result<T>,
    ) -> Result<T> {
        let mut histories = self
            .state
            .histories
            .lock()
            .map_err(|_| StorageError::Unavailable)?;
        action(histories.entry(source).or_default())
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl AppStorage {
    /// Opens a directory dedicated to this app. Calls may block on filesystem I/O.
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new(directory: String) -> Result<Self> {
        let files = Files::open(PathBuf::from(directory))?;
        let mut open = OPEN_DIRECTORIES
            .get_or_init(Mutex::default)
            .lock()
            .map_err(|_| StorageError::Unavailable)?;
        open.retain(|_, state| state.strong_count() != 0);
        let state = open
            .get(files.directory())
            .and_then(Weak::upgrade)
            .unwrap_or_default();
        open.insert(files.directory().to_owned(), Arc::downgrade(&state));
        Ok(Self { files, state })
    }

    /// Returns the original JSON text, or absence if the document does not exist.
    pub fn read_document(&self, document: AppDocument) -> Result<Option<String>> {
        let _turn = self.state.document_queue(document).enter()?;
        let name = document.filename();
        let text = self.files.read(name)?;
        if let Some(text) = &text {
            validate_json(name, text)?;
        }
        Ok(text)
    }

    /// Atomically replaces the document after validating its JSON syntax.
    pub fn write_document(&self, document: AppDocument, text: String) -> Result<()> {
        let _turn = self.state.document_queue(document).enter()?;
        let name = document.filename();
        validate_json(name, &text)?;
        self.files.write(name, &text)
    }

    pub fn clear_document(&self, document: AppDocument) -> Result<()> {
        let _turn = self.state.document_queue(document).enter()?;
        self.files.clear(document.filename())
    }

    /// Loads persisted frames and retries any pending write.
    pub fn initialize_health(&self, source: HealthSource) -> Result<()> {
        self.with_history(source, |history| history.initialize(&self.files, source))
    }

    /// Retains the frame in memory even when the read or write fails. After
    /// an error call initialize to retry persistence without adding the frame twice.
    pub fn append_health(&self, source: HealthSource, frame: GoMoreFrame) -> Result<()> {
        self.with_history(source, |history| history.append(&self.files, source, frame))
    }

    /// Returns an in-memory snapshot, including retained frames after a read error.
    /// Call initialize first to restore persisted history.
    pub fn health_frames(&self, source: HealthSource, limit: u32) -> Result<Vec<GoMoreFrame>> {
        self.with_history(source, |history| history.frames(limit))
    }

    /// Counts the frames currently retained in memory.
    pub fn health_count(&self, source: HealthSource) -> Result<u32> {
        self.with_history(source, |history| history.count())
    }

    pub fn export_health(&self, source: HealthSource) -> Result<Option<HealthExport>> {
        self.with_history(source, |history| history.export(&self.files, source))
    }

    /// Removes the source's RAW history and export. Any concurrent load or write
    /// runs completely before or after the clear.
    pub fn clear_health(&self, source: HealthSource) -> Result<()> {
        self.with_history(source, |history| history.clear(&self.files, source))
    }
}

fn validate_json(file: &str, text: &str) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|_| ())
        .map_err(|error| StorageError::InvalidJson {
            file: file.into(),
            line: error.line() as u64,
            column: error.column() as u64,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs, thread,
        time::{Duration, Instant, SystemTime},
    };

    #[test]
    fn concurrent_document_calls_run_in_queue_order() {
        const DOCUMENT: AppDocument = AppDocument::ToolsSettings;
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("even-document-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let open = || AppStorage::new(path.to_str().unwrap().into()).unwrap();
        let storage = open();
        storage.write_document(DOCUMENT, r#""old""#.into()).unwrap();
        // Hold the first turn so all callers are queued before any can access the file.
        let queue = storage.state.document_queue(DOCUMENT);
        thread::scope(|scope| {
            let turn = queue.enter().unwrap();
            let next = queue.tickets.lock().unwrap().next;
            let wait_for_caller = |ticket| {
                let deadline = Instant::now() + Duration::from_secs(5);
                while queue.tickets.lock().unwrap().next != ticket {
                    assert!(Instant::now() < deadline, "document caller did not queue");
                    thread::yield_now();
                }
            };
            let first = scope.spawn(|| open().write_document(DOCUMENT, r#""A""#.into()));
            wait_for_caller(next + 1);
            let invalid = scope.spawn(|| open().write_document(DOCUMENT, "{".into()));
            wait_for_caller(next + 2);
            let second = scope.spawn(|| open().write_document(DOCUMENT, r#""B""#.into()));
            wait_for_caller(next + 3);
            let before_clear = scope.spawn(|| open().read_document(DOCUMENT));
            wait_for_caller(next + 4);
            let clear = scope.spawn(|| open().clear_document(DOCUMENT));
            wait_for_caller(next + 5);
            let after_clear = scope.spawn(|| open().read_document(DOCUMENT));
            wait_for_caller(next + 6);
            drop(turn);

            first.join().unwrap().unwrap();
            assert!(matches!(
                invalid.join().unwrap(),
                Err(StorageError::InvalidJson { .. })
            ));
            second.join().unwrap().unwrap();
            assert_eq!(
                before_clear.join().unwrap().unwrap().as_deref(),
                Some(r#""B""#)
            );
            clear.join().unwrap().unwrap();
            assert_eq!(after_clear.join().unwrap().unwrap(), None);
        });
        storage.write_document(DOCUMENT, r#""C""#.into()).unwrap();
        assert_eq!(
            fs::read_to_string(path.join(DOCUMENT.filename())).unwrap(),
            r#""C""#
        );
        assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
        fs::remove_dir_all(path).unwrap();
    }
}
