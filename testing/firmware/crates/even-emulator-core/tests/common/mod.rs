// Adapted from even-emulator-core at 09bc6bb. Require local firmware instead of downloading it.
#![allow(dead_code)]

use even_emulator_core::backend::renode::g2::G2ExecutorAdapter;
use even_emulator_core::backend::renode::r1::R1ExecutorAdapter;
use even_emulator_core::config::EmulatorConfig;
use even_emulator_core::errors::Result as EmuResult;
use even_emulator_core::g2::frame;
use even_emulator_core::session::EmulatorSession;
use even_emulator_core::util::hex_to_bytes;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

pub const G2_VERSION: &str = "2.5.0.14";
pub const R1_VERSION: &str = "2.5.0.0005";

fn env_path(name: &str) -> Option<PathBuf> {
    let value = std::env::var(name).ok()?;
    if value.is_empty() {
        return None;
    }
    if let Some(rest) = value.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return Some(PathBuf::from(home).join(rest));
    }
    Some(PathBuf::from(value))
}

pub fn cache_root() -> PathBuf {
    if let Some(path) = env_path("EVEN_FIRMWARE_CACHE") {
        return path;
    }
    if let Some(path) = env_path("EVEN_FIRMWARE_DIR") {
        return path;
    }
    let home = env_path("HOME").unwrap_or_else(|| PathBuf::from("."));
    home.join(".cache").join("odd-realities").join("firmware")
}

pub fn read_fixture(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| panic!("Cannot read {}: {error}", path.display()))
}

pub fn g2_bundle() -> PathBuf {
    cache_root().join("g2").join(G2_VERSION).join("bundle.bin")
}

pub fn r1_version() -> &'static str {
    match std::env::var("EVEN_TEST_R1_VERSION").as_deref() {
        Ok("2.5.1.0007") => "2.5.1.0007",
        Ok(R1_VERSION) | Err(_) => R1_VERSION,
        _ => panic!("unsupported EVEN_TEST_R1_VERSION"),
    }
}

pub fn r1_app() -> PathBuf {
    cache_root()
        .join("r1")
        .join(r1_version())
        .join("application.bin")
}

pub fn r1_dat() -> PathBuf {
    cache_root()
        .join("r1")
        .join(r1_version())
        .join("application.dat")
}

pub fn r1_dat_if_present() -> Option<PathBuf> {
    let path = r1_dat();
    path.is_file().then_some(path)
}

pub fn renode_required() -> bool {
    std::env::var_os("EVEN_REQUIRE_RENODE").is_some()
}

pub fn skip_or_fail(message: impl AsRef<str>) {
    let message = message.as_ref();
    if renode_required() {
        panic!("{message} (EVEN_REQUIRE_RENODE is set)");
    }
    eprintln!("skipping {message}");
}

fn fixture_path(path: PathBuf, device: &str, context: &str) -> Option<PathBuf> {
    assert!(
        path.is_file(),
        "{context}: missing {device} firmware at {}",
        path.display()
    );
    Some(path)
}

pub fn g2_bundle_fixture(context: &str) -> Option<PathBuf> {
    fixture_path(g2_bundle(), "g2", context)
}

pub fn r1_app_fixture(context: &str) -> Option<PathBuf> {
    fixture_path(r1_app(), "r1", context)
}

pub fn r1_dat_fixture(context: &str) -> Option<PathBuf> {
    fixture_path(r1_dat(), "r1", context)
}

pub trait WaitSession {
    fn advance_ms(&mut self, ms: i64) -> EmuResult<()>;
}

impl WaitSession for EmulatorSession {
    fn advance_ms(&mut self, ms: i64) -> EmuResult<()> {
        self.advance(ms).map(|_| ())
    }
}

impl WaitSession for G2ExecutorAdapter {
    fn advance_ms(&mut self, ms: i64) -> EmuResult<()> {
        self.advance(ms)
    }
}

impl WaitSession for R1ExecutorAdapter {
    fn advance_ms(&mut self, ms: i64) -> EmuResult<()> {
        self.advance(ms)
    }
}

/// Advances virtual time in `step_ms` chunks until `ready` holds, failing on a virtual timeout.
#[track_caller]
pub fn wait_until<T: WaitSession>(
    session: &mut T,
    label: &str,
    timeout_ms: i64,
    step_ms: i64,
    mut ready: impl FnMut(&T) -> bool,
) {
    let mut waited = 0;
    loop {
        if ready(session) {
            return;
        }
        if waited >= timeout_ms {
            panic!("timed out after {waited}ms of virtual time waiting for {label}");
        }
        if let Err(err) = session.advance_ms(step_ms) {
            panic!("advance while waiting for {label}: {err}");
        }
        waited += step_ms;
    }
}

fn with_renode(config: EmulatorConfig, context: &str) -> Option<EmulatorConfig> {
    if config.find_renode().is_none() {
        skip_or_fail(format!("{context}: renode executable not found"));
        return None;
    }
    Some(config)
}

/// A config that runs the shipped G2 firmware with the boot delay patch, or `None` to skip.
pub fn g2_config(context: &str) -> Option<EmulatorConfig> {
    let config = EmulatorConfig {
        g2_bundle: Some(g2_bundle_fixture(context)?),
        g2_delay_patch: true,
        ..Default::default()
    };
    with_renode(config, context)
}

/// A config that runs the shipped R1 firmware, or `None` to skip.
pub fn r1_config(context: &str) -> Option<EmulatorConfig> {
    let config = EmulatorConfig {
        r1_app: Some(r1_app_fixture(context)?),
        r1_dat: r1_dat_if_present(),
        ..Default::default()
    };
    with_renode(config, context)
}

/// A config that runs both shipped firmwares, or `None` to skip.
pub fn both_config(context: &str) -> Option<EmulatorConfig> {
    let r1 = r1_config(context)?;
    Some(EmulatorConfig {
        r1_app: r1.r1_app,
        r1_dat: r1.r1_dat,
        ..g2_config(context)?
    })
}

pub fn started(config: EmulatorConfig) -> EmulatorSession {
    let session = EmulatorSession::new(config).expect("create Renode session");
    session.start().expect("start Renode backend");
    session
}

/// One booted session that the tests of a binary take in turn. Its Renode processes end with
/// the test process.
pub type Shared = OnceLock<Option<Mutex<EmulatorSession>>>;

pub fn shared(
    cell: &'static Shared,
    config: impl FnOnce() -> Option<EmulatorConfig>,
) -> Option<MutexGuard<'static, EmulatorSession>> {
    cell.get_or_init(|| config().map(|config| Mutex::new(started(config))))
        .as_ref()
        .map(|session| session.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Advances until the G2 sends a frame on `sid` after event `since` whose decoded payload
/// satisfies `matches`.
#[track_caller]
pub fn wait_for_g2_reply(
    session: &EmulatorSession,
    since: u64,
    label: &str,
    sid: u8,
    decode: fn(&[u8]) -> Value,
    matches: impl Fn(&Value) -> bool,
) -> Value {
    for _ in 0..60 {
        let reply = session
            .events_since(since, Some("g2"), 100_000)
            .iter()
            .filter(|event| event["kind"] == "wire_out")
            .filter_map(|event| hex_to_bytes(event["data"]["hex"].as_str()?).ok())
            .filter_map(|bytes| frame::parse_frame(&bytes).ok())
            .filter(|frame| frame.sid == sid)
            .map(|frame| decode(&frame.payload))
            .find(&matches);
        if let Some(reply) = reply {
            return reply;
        }
        session
            .advance(50)
            .expect("advance while waiting for a reply");
    }
    panic!("timed out waiting for {label}");
}

pub struct ScopedSession(EmulatorSession);

impl std::ops::Deref for ScopedSession {
    type Target = EmulatorSession;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for ScopedSession {
    fn drop(&mut self) {
        self.0.stop();
    }
}

pub fn isolated(
    _: &'static Shared,
    config: impl FnOnce() -> Option<EmulatorConfig>,
) -> Option<ScopedSession> {
    config().map(|cfg| ScopedSession(started(cfg)))
}
