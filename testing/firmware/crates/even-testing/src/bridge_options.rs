use crate::{TestError, invalid};
use even_emulator_bridge::{Bind, BridgeConfig, Clock, validate_token};
use std::time::Duration;

#[derive(Clone, Copy, uniffi::Enum)]
pub enum BridgeClock {
    /// Automatically advance and service the emulator.
    Bridge,
    /// Leave advancing and servicing the emulator to the fixture caller.
    Host,
}

/// Options for a new bridge. Omitted settings use the host fixture defaults.
#[derive(Default, uniffi::Record)]
pub struct BridgeOptions {
    /// Zero or omitted selects an ephemeral port.
    #[uniffi(default = None)]
    pub port: Option<u16>,
    /// Omitted generates a per-run token.
    #[uniffi(default = None)]
    pub token: Option<String>,
    /// Allow connections from the local network and advertise via DNS-SD.
    #[uniffi(default = false)]
    pub lan: bool,
    #[uniffi(default = None)]
    pub clock: Option<BridgeClock>,
    /// The bridge clock's timer interval, in 1..=1,000 milliseconds.
    #[uniffi(default = None)]
    pub pump_interval_ms: Option<u32>,
    /// The bridge clock's advance per tick, in 1..=1,000 milliseconds.
    #[uniffi(default = None)]
    pub pump_step_ms: Option<u32>,
    #[uniffi(default = None)]
    pub max_write_queue: Option<u32>,
    #[uniffi(default = None)]
    pub event_page_size: Option<u32>,
    #[uniffi(default = false)]
    pub strict_notification_mtu: bool,
}

impl TryFrom<BridgeOptions> for BridgeConfig {
    type Error = TestError;

    fn try_from(options: BridgeOptions) -> Result<Self, TestError> {
        let mut config = Self {
            port: Some(options.port.unwrap_or(0)),
            token: options.token,
            strict_notification_mtu: options.strict_notification_mtu,
            ..Self::default()
        };
        if let Some(token) = &config.token {
            validate_token(token).map_err(invalid)?;
        }
        if options.lan {
            config.bind = Bind::Lan;
        }
        if let Some(queue) = options.max_write_queue {
            config.max_write_queue = bounded("maxWriteQueue", queue, 1024)? as usize;
        }
        if let Some(page) = options.event_page_size {
            config.event_page_size = bounded("eventPageSize", page, 2000)? as usize;
        }
        match (options.clock, config.clock) {
            (Some(BridgeClock::Host), _) => {
                if options.pump_interval_ms.is_some() || options.pump_step_ms.is_some() {
                    return Err(invalid("pump settings require the bridge clock"));
                }
                config.clock = Clock::Host;
            }
            (_, Clock::Bridge { interval, step_ms }) => {
                config.clock = Clock::Bridge {
                    interval: options
                        .pump_interval_ms
                        .map(|ms| bounded("pumpIntervalMs", ms, 1000))
                        .transpose()?
                        .map(|ms| Duration::from_millis(u64::from(ms)))
                        .unwrap_or(interval),
                    step_ms: options
                        .pump_step_ms
                        .map(|ms| bounded("pumpStepMs", ms, 1000))
                        .transpose()?
                        .unwrap_or(step_ms),
                };
            }
            (_, Clock::Host) => {}
        }
        Ok(config)
    }
}

fn bounded(name: &str, value: u32, max: u32) -> Result<u32, TestError> {
    if (1..=max).contains(&value) {
        Ok(value)
    } else {
        Err(invalid(format!("{name} must be in 1..={max}")))
    }
}
