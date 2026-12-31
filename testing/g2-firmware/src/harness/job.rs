//! What both modes do before a run: check that it can start, open its result folder and
//! watch the time limit and the signals.

use super::command::Device;
use super::evidence::Evidence;
use super::report::{Firmware, Mode, Report, SavedFiles, Stop, Verdict, repro};
use super::run::Run;
use super::say;
use super::scenario::{Scenario, ScenarioError, Source};
use super::signal::Signals;
use super::watchdog::Watchdog;
use crate::config::EmulatorConfig;
use std::path::PathBuf;
use std::time::Duration;

/// Where results go when `--out` does not say.
const OUTPUT_ROOT: &str = "target/even-test";

/// One scenario about to run.
pub struct Job {
    pub source: Source,
    pub scenario: Scenario,
    pub config: EmulatorConfig,
    pub timeout: Duration,
    pub folder: PathBuf,
}

/// A run that may begin. Its report exists and says it has not finished.
pub struct Started {
    pub evidence: Evidence,
    pub run: Run,
    pub watchdog: Watchdog,
}

impl Job {
    /// Reads and validates the scenario; nothing has started when this fails.
    pub fn load(
        source: Source,
        mut config: EmulatorConfig,
        timeout_s: Option<u64>,
        folder: Option<PathBuf>,
    ) -> Result<Self, ScenarioError> {
        let scenario = source.load()?;
        // Advancing an unrelated lens for a 30-minute ring trace can exhaust the
        // watchdog. Only narrow implicit cache selection for bundled ring jobs.
        if matches!(source, Source::Bundled(_))
            && scenario.uses(Device::R1)
            && !scenario.uses(Device::G2)
            && !config.names_firmware()
        {
            let files = config.resolve_firmware();
            config.r1_app = files.r1_app;
            config.r1_dat = files.r1_dat;
        }
        Ok(Self {
            timeout: timeout_s.map_or(scenario.timeout, Duration::from_secs),
            folder: folder.unwrap_or_else(|| PathBuf::from(OUTPUT_ROOT).join(source.id())),
            source,
            scenario,
            config,
        })
    }

    /// Opens the result folder and starts watching. `exit` ends the process with a verdict
    /// from the watchdog's thread, when the main thread may be stuck in a device call. The
    /// error is the verdict of a run that cannot start; its reason has been printed.
    pub fn start(
        &self,
        mode: Mode,
        bless: bool,
        exit: impl FnOnce(Verdict) + Send + 'static,
    ) -> Result<Started, Verdict> {
        let signals = Signals::watch();
        let (evidence, run) = self.open(mode, bless).map_err(|err| {
            say(format!("cannot write {}: {err}", self.folder.display()));
            Verdict::CouldNotRun
        })?;
        let could_not_run = |why: String| evidence.conclude(Some(Stop::CouldNotRun(why)));
        let signals =
            signals.map_err(|err| could_not_run(format!("cannot watch signals: {err}")))?;
        if let Some(why) = self.blocker() {
            return Err(could_not_run(why));
        }
        let watched = evidence.clone();
        let watchdog = Watchdog::start(self.timeout, signals, move |stop| {
            exit(watched.conclude(Some(stop)))
        });
        Ok(Started {
            evidence,
            run,
            watchdog,
        })
    }

    /// Why the run cannot start, if something it needs is missing.
    pub fn blocker(&self) -> Option<String> {
        if self.config.find_renode().is_none() {
            return Some("the renode executable was not found (--renode)".into());
        }
        let files = self.config.resolve_firmware();
        let has_g2 = files.g2_bundle.is_some() || files.g2_main.is_some();
        for (device, present, flag) in [
            (Device::G2, has_g2, "--g2-bundle"),
            (Device::R1, files.r1_app.is_some(), "--r1-app"),
        ] {
            if !present && self.scenario.uses(device) {
                let device = device.name();
                return Some(format!(
                    "the scenario uses {device}, but no {device} firmware was found ({flag})"
                ));
            }
        }
        None
    }

    /// Creates the result folder with a report that says the run has not finished.
    pub fn open(&self, mode: Mode, bless: bool) -> std::io::Result<(Evidence, Run)> {
        let firmware = Firmware::of(&self.config);
        let run = Run::new(&self.scenario, firmware.lens_version(), bless);
        let report = Report {
            source: self.source.clone(),
            name: self.scenario.name.clone(),
            mode,
            bless,
            steps: run.results(),
            stop: None,
            firmware,
            repro: repro(mode, &self.source, &self.config, self.timeout),
            elapsed: Duration::ZERO,
            saved: SavedFiles::default(),
        };
        let evidence = Evidence::create(&self.folder, report, self.scenario.screenshots())?;
        Ok((evidence, run))
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn only_implicit_bundled_ring_jobs_skip_cached_lenses() {
        let root = crate::util::create_private_temp_dir("even-job-test").unwrap();
        for name in [
            "g2/2.5.1.12/bundle.bin",
            "r1/2.5.1.0007/application.bin",
            "r1/2.5.1.0007/application.dat",
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"fixture").unwrap();
        }
        let config = EmulatorConfig {
            firmware_cache: Some(root.clone()),
            ..Default::default()
        };
        let load = |name: &str, cfg| {
            Job::load(Source::Bundled(name.into()), cfg, None, None)
                .unwrap()
                .config
                .resolve_firmware()
        };
        let ring = load("r1_health_roundtrip", config.clone());
        assert!(ring.g2_bundle.is_none() && ring.r1_app.is_some() && ring.r1_dat.is_some());
        let pair = load("full_pairing", config.clone());
        assert!(pair.g2_bundle.is_some() && pair.r1_app.is_some());
        let explicit = EmulatorConfig {
            firmware_dir: Some(root.clone()),
            ..config
        };
        assert!(load("r1_health_roundtrip", explicit).g2_bundle.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }
}
