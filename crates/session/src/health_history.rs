//! Display and export the observed health stream without filling missing points.
//! The app owns durable storage and supplies its R1 link snapshot independently.
use crate::gomore::{GoMoreFrame, GoMoreObservedHealth, GoMorePoint};
use crate::{DeviceRole, LinkSnapshot, Result, SdkError};
use even_protocol::numeric::{double_to_int, format_fixed_decimal};

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HealthHistory {
    pub vitals: String,
    pub raw_stats: String,
    pub heart_rate: String,
    pub hrv: String,
    pub skin_temperature: String,
    pub oxygen: String,
    pub recent_frames: Vec<String>,
    pub source: String,
    pub pairing: String,
    pub time_sync: String,
}

fn number(value: Option<i64>) -> String {
    value
        .map(|n| double_to_int(n as f64).to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn decimal(value: f64, precision: usize) -> Result<String> {
    format_fixed_decimal(value, precision).map_err(|e| SdkError::InvalidInput {
        detail: e.to_string(),
    })
}

fn series(points: &[GoMorePoint], unit: &str, fixed: bool) -> Result<String> {
    if points.is_empty() {
        return Ok("No data".into());
    }
    let mut text = String::new();
    for point in points {
        if !text.is_empty() {
            text.push(' ');
        }
        if fixed {
            text.push_str(&decimal(point.value, 1)?);
        } else {
            text.push_str(&double_to_int(point.value).to_string());
        }
        if text.len() > 120 {
            // Only ASCII decimal numbers and spaces are added above.
            text.truncate(117);
            text.push('…');
            break;
        }
    }
    Ok(format!("{text} {unit}"))
}

/// Supply the result of go_more_observed_health, the retained count, and up to
/// the last 200 frames in capture order. Exclude non-health modules from logs.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn present_r1_health(
    health: GoMoreObservedHealth,
    raw_count: u32,
    frames: Vec<GoMoreFrame>,
    ring: Option<LinkSnapshot>,
) -> Result<HealthHistory> {
    if ring.as_ref().is_some_and(|v| v.role != DeviceRole::R1) {
        return Err(SdkError::InvalidInput {
            detail: "expected an R1 link".into(),
        });
    }
    let temp = health
        .latest_temp_raw
        .map(|n| decimal(n as f64 / 100.0, 2))
        .transpose()?
        .unwrap_or_else(|| "unknown".into());
    let vitals = format!(
        "HR {} bpm · HRV {} ms · SpO2 {}% · skin temp {temp}°C · steps {}",
        number(health.latest_hr),
        number(health.latest_hrv),
        number(health.latest_spo2),
        number(health.latest_steps)
    );
    let source = if health.raw_frame_count > 0 {
        format!(
            "{} · R1 RAW {} merged (no GoMore API)",
            health.source, health.raw_frame_count
        )
    } else {
        health.source.clone()
    };
    Ok(HealthHistory {
        vitals,
        raw_stats: format!(
            "RAW frames {raw_count} · applied {} of {}",
            health.raw_applied, health.raw_frame_count
        ),
        heart_rate: series(&health.hr_series, "bpm", false)?,
        hrv: series(&health.hrv_series, "ms", false)?,
        skin_temperature: series(&health.skin_temp_series, "°C", true)?,
        oxygen: series(&health.spo2_series, "%", true)?,
        recent_frames: frames
            .iter()
            .rev()
            .filter(|f| matches!(f.module_wire, 2 | 3))
            .take(5)
            .map(|f| {
                format!(
                    "{} {} [m{}/c{}/s{} st=0x{:x}] {} {}",
                    f.time,
                    f.metric,
                    f.module_wire,
                    f.cmd_wire,
                    f.sub_wire,
                    f.status,
                    f.summary,
                    f.hex
                )
            })
            .collect(),
        source,
        pairing: if ring.as_ref().is_some_and(|r| r.authenticated) {
            "R1 pair · paired"
        } else {
            "R1 pair · unconfirmed"
        }
        .into(),
        time_sync: if ring.as_ref().is_some_and(|r| r.time_synced) {
            "R1 time sync · synced"
        } else {
            "R1 time sync · unconfirmed"
        }
        .into(),
    })
}
