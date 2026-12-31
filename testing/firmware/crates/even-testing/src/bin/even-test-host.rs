use clap::Parser;
use even_emulator_bridge::{BridgeConfig, Clock};
use even_testing::Emulator;
use serde_json::{Value, json};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    error::Error,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Parser)]
#[command(about = "Run a private Renode test session. The startup line contains credentials.")]
struct Options {
    #[arg(default_value = r#"{"g2DualFirmware":true}"#)]
    config: String,
    #[arg(long, default_value_t = 0)]
    port: u16,
    #[arg(long)]
    seed: Option<u64>,
    #[arg(long,default_value_t=10,value_parser=clap::value_parser!(u32).range(1..=1000))]
    pump_ms: u32,
    /// Save private firmware data at startup and shutdown. Omit bridge credentials.
    #[arg(long)]
    evidence_file: Option<PathBuf>,
    /// Stop when standard input closes, so the host does not outlive a killed test run.
    #[arg(long)]
    stop_with_stdin: bool,
}

fn save(session: &Emulator, startup: &Value, path: &Path) -> Result<(), Box<dyn Error>> {
    let read = |method: &str, params: &str| -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_str(
            &session.command(method.into(), params.into())?,
        )?)
    };
    let record = json!({
        "status":read("status","{}")?,
        "snapshot":read("snapshot","{}")?,
        "events":read("events",r#"{"limit":100000}"#)?,
        "commands":read("bridge_commands","{}")?,
    })
    .to_string();
    for field in ["token", "controlToken"] {
        if record.contains(startup[field].as_str().ok_or("missing credential")?) {
            return Err("refusing to write a bridge credential".into());
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    tmp.write_all(record.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = Options::parse();
    let mut signals = Signals::new([SIGTERM, SIGINT])?;
    if options.stop_with_stdin {
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = signal_hook::low_level::raise(SIGTERM);
        });
    }
    let mut config: Value = serde_json::from_str(&options.config)?;
    if let Some(seed) = options.seed {
        config
            .as_object_mut()
            .ok_or("config must be an object")?
            .insert("seed".into(), json!(seed));
    }
    let session = Emulator::new(config.to_string())?;
    let startup: Value = serde_json::from_str(&session.start_bridge_with(BridgeConfig {
        port: Some(options.port),
        clock: Clock::Bridge {
            interval: Duration::from_millis(options.pump_ms.into()),
            step_ms: options.pump_ms,
        },
        ..Default::default()
    })?)?;
    if let Some(ref file) = options.evidence_file {
        save(&session, &startup, file)?;
    }
    println!("{startup}");
    std::io::stdout().flush()?;
    signals.forever().next();
    if let Some(ref file) = options.evidence_file {
        save(&session, &startup, file)?;
    }
    session.shutdown();
    Ok(())
}
