//! A network task belongs to a cache entry, not the first screen that asks
//! for it. No file operations or wakeups run under a registry or state lock.
use super::{FirmwareFiles, FirmwareRequest, FirmwareRequestError as Error};
use crate::firmware::cache::{CacheError, FirmwareCache, Spec};
use futures_channel::oneshot::{self, Receiver, Sender};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AcquiredFirmware {
    pub files: FirmwareFiles,
    pub from_cache: bool,
}

type Outcome = Result<Arc<AcquiredFirmware>, Error>;
type Registry = HashMap<PathBuf, Weak<Download>>;
static ACTIVE: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    New,
    Claimed,
    Reading,
    Fetching,
    Verifying,
    Committing,
    Finished,
}

#[derive(Default)]
struct State {
    phase: Phase,
    next_id: u64,
    waiters: HashMap<u64, Sender<Outcome>>,
    stop: Option<Sender<bool>>,
}

struct Download {
    cache: FirmwareCache,
    spec: Spec<'static>,
    state: Mutex<State>,
    cancelled: AtomicBool,
}

impl Download {
    fn transition(&self, from: Phase, to: Phase) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.phase != from {
            return false;
        }
        state.phase = to;
        true
    }

    fn finish(&self, result: Outcome) {
        let (stop, waiters) = {
            let mut state = self.state.lock().unwrap();
            state.phase = Phase::Finished;
            (state.stop.take(), std::mem::take(&mut state.waiters))
        };
        if let Some(signal) = stop {
            let _ = signal.send(false);
        }
        for sender in waiters.into_values() {
            let _ = sender.send(result.clone());
        }
    }

    fn leave(&self, id: u64) {
        let (waiter, stop) = {
            let mut state = self.state.lock().unwrap();
            // Once rename has started all observers get its real outcome.
            if matches!(state.phase, Phase::Committing | Phase::Finished) {
                return;
            }
            let Some(waiter) = state.waiters.remove(&id) else {
                return;
            };
            let stop = if state.waiters.is_empty() {
                self.cancelled.store(true, Ordering::Release);
                state.phase = Phase::Finished;
                state.stop.take()
            } else {
                None
            };
            (waiter, stop)
        };
        let _ = waiter.send(Err(Error::Cancelled));
        if let Some(signal) = stop {
            let _ = signal.send(true);
        }
    }
}

/// An independent subscriber. Dropping one subscriber never discards a
/// result still needed by another one.
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct FirmwareAcquisition {
    job: Arc<Download>,
    id: u64,
    result: Mutex<Option<Receiver<Outcome>>>,
}

impl FirmwareAcquisition {
    pub(super) fn join(request: &FirmwareRequest) -> Arc<Self> {
        Self::subscribe(&request.cache, request.spec())
    }

    fn subscribe(cache: &FirmwareCache, spec: Spec<'static>) -> Arc<Self> {
        let path = cache.snapshot_path(&spec);
        let mut active = ACTIVE.lock().unwrap();
        active.retain(|_, job| job.strong_count() > 0);
        if let Some(job) = active.get(&path).and_then(Weak::upgrade)
            && let Some(waiter) = Self::attach(&job)
        {
            return waiter;
        }
        let job = Arc::new(Download {
            cache: cache.clone(),
            spec,
            state: Mutex::default(),
            cancelled: AtomicBool::new(false),
        });
        active.insert(path, Arc::downgrade(&job));
        Self::attach(&job).expect("new download is open")
    }

    fn attach(job: &Arc<Download>) -> Option<Arc<Self>> {
        let mut state = job.state.lock().unwrap();
        if state.phase == Phase::Finished {
            return None;
        }
        let (send, receive) = oneshot::channel();
        let id = state.next_id;
        state.next_id += 1;
        state.waiters.insert(id, send);
        Some(Arc::new(Self {
            job: job.clone(),
            id,
            result: Mutex::new(Some(receive)),
        }))
    }
}

impl Drop for FirmwareAcquisition {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl FirmwareAcquisition {
    /// Exactly one caller receives a loader. Run it independently of that
    /// caller's cancellation scope and monitor await_stop for native I/O.
    pub fn take_loader(&self) -> Option<Arc<FirmwareLoader>> {
        let mut state = self.job.state.lock().unwrap();
        if state.phase != Phase::New || !state.waiters.contains_key(&self.id) {
            return None;
        }
        let (send, receive) = oneshot::channel();
        state.stop = Some(send);
        state.phase = Phase::Claimed;
        Some(Arc::new(FirmwareLoader {
            job: self.job.clone(),
            stop: Mutex::new(Some(receive)),
        }))
    }

    pub fn cancel(&self) {
        self.job.leave(self.id);
    }

    pub async fn await_result(&self) -> Result<AcquiredFirmware, Error> {
        let receiver = self.result.lock().unwrap().take().ok_or(Error::Cancelled)?;
        struct OnDrop<'a>(&'a FirmwareAcquisition);
        impl Drop for OnDrop<'_> {
            fn drop(&mut self) {
                self.0.cancel();
            }
        }
        let _subscription = OnDrop(self);
        let result = receiver.await.map_err(|_| Error::Cancelled)??;
        Ok(Arc::unwrap_or_clone(result))
    }
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct FirmwareLoader {
    job: Arc<Download>,
    stop: Mutex<Option<Receiver<bool>>>,
}

impl FirmwareLoader {
    fn reject(&self, error: Error) {
        if self.job.transition(Phase::Fetching, Phase::Finished)
            || self.job.transition(Phase::Claimed, Phase::Finished)
            || self.job.transition(Phase::Reading, Phase::Finished)
        {
            self.job.finish(Err(error));
        }
    }

    fn publish(&self, data: &[u8], on_commit: impl FnOnce()) {
        let expected = self.job.spec.source.size;
        if data.len() != expected {
            self.report_size_mismatch(data.len() > expected);
            return;
        }
        if !self.job.transition(Phase::Fetching, Phase::Verifying) {
            return;
        }
        let job = &self.job;
        let files = job
            .cache
            .import_before_publish(&job.spec, data, Some(&job.cancelled), || {
                if !job.transition(Phase::Verifying, Phase::Committing) {
                    return Err(CacheError::Cancelled);
                }
                on_commit();
                Ok(())
            });
        self.complete(files, false);
    }

    fn complete(&self, files: Result<super::Artifacts, CacheError>, from_cache: bool) {
        let result = files
            .map_err(Error::from)
            .and_then(|artifacts| FirmwareFiles::from_artifacts(&self.job.spec, artifacts))
            .map(|files| Arc::new(AcquiredFirmware { files, from_cache }));
        self.job.finish(result);
    }
}

impl Drop for FirmwareLoader {
    fn drop(&mut self) {
        self.job.finish(Err(Error::DownloadFailed));
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl FirmwareLoader {
    /// Call on an I/O thread. Only false requires an HTTPS request.
    pub fn check_cache(&self) -> bool {
        let job = &self.job;
        if !job.transition(Phase::Claimed, Phase::Reading) {
            return true;
        }
        match job.cache.read(&job.spec, Some(&job.cancelled)) {
            // Repair only a missing or corrupt release, never a filesystem
            // boundary violation, permission failure or cancellation.
            Err(CacheError::Miss | CacheError::Hash(_) | CacheError::Size { .. }) => {
                !job.transition(Phase::Reading, Phase::Fetching)
            }
            result => {
                self.complete(result, true);
                true
            }
        }
    }

    /// Verify and commit the response on an I/O thread.
    pub fn provide(&self, data: Vec<u8>) {
        self.publish(&data, || {});
    }

    /// Do not pass URLs, response bodies or OS diagnostics across the boundary.
    pub fn fail(&self, timed_out: bool) {
        self.reject(if timed_out {
            Error::Timeout
        } else {
            Error::DownloadFailed
        });
    }

    pub fn report_http_status(&self, status: u16) {
        let error = match status {
            100..=599 if status != 200 => Error::HttpStatus {
                status,
                retryable: matches!(status, 408 | 429 | 500..=599),
            },
            _ => Error::DownloadFailed,
        };
        self.reject(error);
    }

    pub fn report_size_mismatch(&self, larger: bool) {
        let detail = if larger {
            "source is larger than expected"
        } else {
            "source is shorter than expected"
        };
        self.reject(Error::SourceSizeMismatch {
            larger,
            detail: detail.into(),
        });
    }

    /// True requests cancellation of the native transfer. False means the
    /// transfer already terminated, including on an unsuccessful response.
    pub async fn await_stop(&self) -> bool {
        let receiver = self.stop.lock().unwrap().take();
        match receiver {
            Some(stop) => stop.await.unwrap_or(true),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests;
