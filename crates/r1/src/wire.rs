// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

//! Strict frame validation and documented R1 health summaries.

use crate::crc::{crc16_modbus, crc32_ieee_default, crc32c_default};
use crate::{Result, SdkError};
use std::collections::HashMap;

const FRAME_MARKER: u8 = 0;
const VERSION: u8 = 0x64;
const HEADER_SIZE: usize = 12;
const OUTER_SIZE: usize = 5;

pub(crate) struct R1Frame<'a> {
    pub module: u8,
    pub cmd: u8,
    pub sub: u8,
    pub payload: &'a [u8],
    pub status: u8,
}

impl R1Frame<'_> {
    pub fn ack(&self) -> bool {
        self.status & 1 != 0
    }
}

fn protocol(detail: impl Into<String>) -> SdkError {
    SdkError::Protocol {
        detail: detail.into(),
    }
}

/// Validate an observed R1 v2 frame, including frames from unknown modules.
pub(crate) fn decode_observed(data: &[u8]) -> Result<R1Frame<'_>> {
    if data.len() < OUTER_SIZE + HEADER_SIZE {
        return Err(protocol("frame too short"));
    }
    if data[0] != FRAME_MARKER {
        return Err(protocol("missing 0x00 frame marker"));
    }
    let outer = &data[1..OUTER_SIZE];
    let model = &data[OUTER_SIZE..];
    if outer != crc32c_default(model).to_le_bytes()
        && outer != crc32_ieee_default(model).to_be_bytes()
    {
        return Err(protocol("outer CRC mismatch"));
    }
    if model[0] != VERSION {
        return Err(protocol(format!(
            "unsupported R1 model version 0x{:02x}",
            model[0]
        )));
    }
    if model[2] < VERSION {
        return Err(protocol(format!(
            "unsupported R1 module version 0x{:02x}",
            model[2]
        )));
    }
    let declared = u16::from_le_bytes([model[8], model[9]]);
    if usize::from(declared) != model.len() {
        return Err(protocol(format!(
            "model length mismatch: declared {declared}, actual {}",
            model.len()
        )));
    }
    let stored_crc16 = u16::from_le_bytes([model[10], model[11]]);
    let mut checked = model.to_vec();
    checked[10..12].fill(0);
    let calc = crc16_modbus(&checked, 0xFFFF);
    if calc != stored_crc16 {
        return Err(protocol(format!(
            "model CRC16 mismatch: stored 0x{stored_crc16:04x}, calc 0x{calc:04x}"
        )));
    }
    Ok(R1Frame {
        module: model[1],
        cmd: model[6],
        sub: model[7],
        payload: &model[HEADER_SIZE..],
        status: model[5],
    })
}

const SUB_NAMES: &[(u8, &str)] = &[
    (0, "deviceStatus"),
    (1, "deviceInfo"),
    (2, "wearStatus"),
    (3, "userInfo"),
    (4, "systemTime"),
    (5, "touchStatus"),
    (6, "touchSwitch"),
    (7, "pairAuth"),
    (8, "otaStart"),
    (9, "advStart"),
    (10, "getAlgoKeyStatus"),
    (11, "setAlgoKey"),
    (12, "healthSettingsStatus"),
    (13, "systemSettingsStatus"),
    (14, "deviceSn"),
    (15, "nvRecover"),
    (16, "powerControl"),
    (17, "pairDelete"),
    (18, "packetAck"),
    (19, "heartbeatPack"),
    (20, "ringGlassesHeartbeatPack"),
    (21, "ringGlassesShakeHands"),
    (22, "removeRingNotify"),
    (23, "deleteRingInfo"),
    (24, "daily"),
    (25, "point"),
    (26, "allDayActivity"),
    (27, "measure"),
    (28, "forceAwake"),
    (29, "sleepReportReady"),
    (30, "reportEnable"),
    (31, "sportRunStart"),
    (32, "sportRunStop"),
    (33, "sportRunData"),
    (34, "sportState"),
    (35, "vivoState"),
    (36, "hrvTestOpen"),
    (37, "heartRateTestOpen"),
    (38, "heartRateTestClose"),
    (39, "spo2TestOpen"),
    (40, "vivoTestOpen"),
    (41, "heartbeatV2"),
    (42, "reportTime"),
];

const SUB_WIRE_TABLE: &[(i64, &[(i64, u8)])] = &[
    (
        0,
        &[
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 4),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 8),
            (8, 9),
            (9, 10),
            (10, 11),
            (11, 12),
            (12, 14),
            (13, 15),
            (14, 16),
            (15, 17),
            (16, 18),
            (17, 19),
            (18, 126),
            (19, 127),
            (20, 128),
            (21, 129),
            (22, 130),
            (23, 132),
            (41, 133),
            (42, 134),
        ],
    ),
    (1, &[(24, 1), (25, 2), (27, 3), (37, 4), (38, 5)]),
    (2, &[(24, 1), (25, 2), (27, 3), (39, 4)]),
    (3, &[(24, 1), (25, 2), (27, 3)]),
    (4, &[(24, 1), (25, 2), (27, 3), (36, 4)]),
    (5, &[(24, 1), (26, 2)]),
    (6, &[(24, 1), (28, 2), (29, 3)]),
    (7, &[(31, 0), (32, 1)]),
    (8, &[(33, 0)]),
    (9, &[(35, 1), (40, 2)]),
    (10, &[(34, 0)]),
];

fn sub_table_for(cmd_ordinal: i64) -> &'static [(i64, u8)] {
    SUB_WIRE_TABLE
        .iter()
        .find(|(cmd, _)| *cmd == cmd_ordinal)
        .map(|(_, table)| *table)
        .unwrap_or(&[])
}

fn sub_ordinal(cmd_ordinal: i64, wire_sub: i64) -> Option<i64> {
    sub_table_for(cmd_ordinal)
        .iter()
        .find(|(_, wire)| *wire as i64 == wire_sub)
        .map(|(ordinal, _)| *ordinal)
}

fn sub_name(cmd_ordinal: i64, wire_sub: i64) -> String {
    if let Some(ordinal) = sub_ordinal(cmd_ordinal, wire_sub)
        && let Some((_, name)) = SUB_NAMES.iter().find(|(o, _)| *o as i64 == ordinal)
    {
        return (*name).to_string();
    }
    format!("sub#{wire_sub}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HealthSummary {
    pub metric: String,
    pub summary: String,
    pub values: HashMap<String, u64>,
}

pub(crate) fn summarize(packet: &R1Frame<'_>) -> HealthSummary {
    let cmd = match packet.cmd {
        n @ 0..=7 => n as i64,
        8 if packet.module == 2 => 9,
        8 if packet.module == 3 => 8,
        9 if packet.module == 3 => 10,
        _ => -1,
    };
    let metric = match cmd {
        1 => "heartRate".into(),
        2 => "spo2".into(),
        3 => "temperature".into(),
        4 => "hrv".into(),
        5 => "activity".into(),
        6 => "sleep".into(),
        7 => "sportCtrl".into(),
        8 => "sportRunData".into(),
        9 => "vivo".into(),
        10 => "sportState".into(),
        _ => format!("health{cmd}"),
    };
    let sub = if cmd >= 0 {
        sub_name(cmd, packet.sub as i64)
    } else {
        format!("sub{}", packet.sub)
    };
    let mut summary = format!("{metric}/{sub} {}B", packet.payload.len());
    let mut values = HashMap::new();
    if packet.ack() {
        return HealthSummary {
            metric,
            summary,
            values,
        };
    }
    let payload = packet.payload;
    let mut add = |key: &str, value: u64| {
        values.insert(key.to_string(), value);
        summary.push_str(&format!(" {key}={value}"));
    };
    if cmd == 10 && payload.len() >= 6 {
        add("stateCode", payload[5] as u64);
    }
    if cmd == 8 && payload.len() >= 12 {
        add(
            "duration",
            u32::from_le_bytes(payload[3..7].try_into().unwrap()) as u64,
        );
        add(
            "distance",
            u16::from_le_bytes(payload[7..9].try_into().unwrap()) as u64,
        );
        if payload.len() >= 13 {
            add(
                "calories",
                u32::from_le_bytes(payload[9..13].try_into().unwrap()) as u64,
            );
        }
    }
    if cmd == 9 && payload.len() == 7 {
        add("resultType", payload[6] as u64);
    }
    HealthSummary {
        metric,
        summary,
        values,
    }
}
