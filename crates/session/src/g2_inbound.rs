use crate::{
    AppOperationPhase, AudioReportErrorCode, DeviceRole, LinkPhase, OperationStatus, Pending,
    Result, SdkError, State, g2, get_bytes, get_varint, glass_apps, parse_fields, put_int,
};

impl State {
    pub(super) fn apply_g2_message(
        &mut self,
        role: DeviceRole,
        generation: u64,
        message: &g2::Message,
        matched_notification: bool,
        now_ms: i64,
    ) -> Result<()> {
        let i = Self::index(role);
        self.observe_glasses_status(role, message.sid, &message.payload, now_ms);
        if role == DeviceRole::G2Left && matches!(message.sid, 0x80 | 9) {
            let fields = parse_fields(&message.payload)?;
            let command = get_varint(&fields, 1);
            let label = match (message.sid, command) {
                (0x80, Some(4)) if get_bytes(&fields, 3).is_some() => Some("G2_AUTH_RX"),
                (0x80, Some(132)) if get_bytes(&fields, 132).is_some() => {
                    Some("G2_HEARTBEAT_REPORT_RX")
                }
                (9, Some(2)) if get_bytes(&fields, 4).is_some() => Some("G2_CFG_REPORT_RX"),
                _ => None,
            };
            let auth_result = (label == Some("G2_AUTH_RX"))
                .then(|| get_bytes(&fields, 3))
                .flatten()
                .and_then(|body| parse_fields(body).ok())
                .map(|body| get_varint(&body, 3).unwrap_or(0));
            self.apply_left_settings_report(message.sid, &message.payload)?;
            if let Some(label) = label {
                self.log_session_summary(
                    label,
                    role,
                    (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                        as u64,
                    message.packet_count as u32,
                    auth_result.map_or_else(String::new, |result| format!("result={result}")),
                );
            }
        }
        if role == DeviceRole::G2Right
            && message.sid == 9
            && let Some(Pending::Setting { magic }) = self.links[i].pending
        {
            let fields = parse_fields(&message.payload)?;
            if get_varint(&fields, 1) == Some(2)
                && get_varint(&fields, 2) == Some(magic as u64)
                && get_bytes(&fields, 4).is_some()
            {
                self.log_session_status(
                    "G2_CFG_REPORT_RX",
                    role,
                    (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                        as u64,
                    message.packet_count as u32,
                );
            }
        }
        if role == DeviceRole::G2Right
            && self.device_settings_receive(
                message.sid,
                &message.payload,
                0,
                (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                    as u64,
                message.packet_count as u32,
            )?
        {
            return Ok(());
        }
        if matched_notification {
            return Ok(());
        }
        if role == DeviceRole::G2Right
            && (matches!(message.sid, 5 | 6 | 13 | 19 | 48)
                || matches!(message.sid, 11 | 12)
                    && self.links[i].snapshot.phase == LinkPhase::Ready)
        {
            self.app_notification(message.sid, &message.payload, now_ms)?;
        }
        if role == DeviceRole::G2Right && message.sid == 18 {
            self.note_inbound(&message.payload)?;
        }
        if role == DeviceRole::G2Right && message.sid == 31 {
            return self.dashboard_inbound(&message.payload, now_ms);
        }
        if role == DeviceRole::G2Right && message.sid == 8 {
            self.navigation_inbound(&message.payload, now_ms)?;
        }
        if role == DeviceRole::G2Right && message.sid == 0xe0 {
            self.ai_hub_receive(&message.payload, now_ms)?;
            return self.hub_notification(&message.payload, now_ms);
        }
        if role == DeviceRole::G2Right && message.sid == 7 {
            self.ai_receive(&message.payload, now_ms)?;
        }
        if role == DeviceRole::G2Right && matches!(message.sid, 0xc4 | 0xc5) {
            self.efs_response(message.sid, message.payload.clone())?;
        }

        self.apply_pending_g2(role, generation, message, now_ms)
    }

    fn apply_pending_g2(
        &mut self,
        role: DeviceRole,
        generation: u64,
        message: &g2::Message,
        now_ms: i64,
    ) -> Result<()> {
        let i = Self::index(role);
        let pending = self.links[i].pending.clone();
        if let Some(Pending::G2 { command, magic }) = pending {
            if message.sid != 0x80 {
                return Ok(());
            }
            let fields = parse_fields(&message.payload)?;
            if get_varint(&fields, 1) != Some(command)
                || get_varint(&fields, 2) != Some(magic as u64)
            {
                return Ok(());
            }
            if let Some(label) = match command {
                4 => Some("G2_AUTH_RX"),
                5 => Some("G2_PIPE_ROLE_RX"),
                128 => Some("G2_TIME_SYNC_RX"),
                _ => None,
            } {
                self.log_session_status(
                    label,
                    role,
                    (message.payload.len() + message.packet_count * g2::HEADER_SIZE + g2::CRC_SIZE)
                        as u64,
                    message.packet_count as u32,
                );
            }
            let field = match command {
                4 => 3,
                5 => 4,
                128 => 128,
                _ => return Ok(()),
            };
            let body = get_bytes(&fields, field).ok_or_else(|| SdkError::Protocol {
                detail: "missing G2 response payload".into(),
            })?;
            let nested = parse_fields(body)?;
            let result_field = if command == 5 { 2 } else { 3 };
            if get_varint(&nested, result_field).unwrap_or(0) != 0 {
                self.fail(role, format!("G2 command {command} rejected"));
                return Ok(());
            }
            self.links[i].pending = None;
            self.confirm_setup_writes();
            self.operations.set_g2(command, OperationStatus::Ok);
            match command {
                4 => {
                    self.links[i].snapshot.authenticated = true;
                    self.links[i].snapshot.phase = LinkPhase::Configuring;
                    self.devcfg(5, 4, &[8, 1])?;
                }
                5 => {
                    self.links[i].snapshot.phase = LinkPhase::SyncingTime;
                    let mut body = Vec::new();
                    put_int(&mut body, 1, self.unix_sec as u64);
                    put_int(&mut body, 2, (self.offset_minutes / 15) as i64 as u64);
                    self.devcfg(128, 128, &body)?;
                }
                128 => {
                    self.links[i].snapshot.time_synced = true;
                    if self.links[i].snapshot.phase == LinkPhase::SyncingTime {
                        self.links[i].snapshot.phase = LinkPhase::Configuring;
                        self.setting_request()?;
                    }
                }
                _ => {}
            }
        } else if let Some(Pending::App {
            service,
            magic,
            sent_command,
            ..
        }) = pending
        {
            if message.sid != service {
                return Ok(());
            }
            let fields = parse_fields(&message.payload)?;
            if get_varint(&fields, 2) != Some(magic as u64) {
                return Ok(());
            }
            let command = get_varint(&fields, 1);
            let response = match service {
                10 | 11 | 18 | 19 => {
                    glass_apps::app_response(&fields, service, command, sent_command)?
                }
                4 => {
                    if command == Some(sent_command) {
                        get_bytes(&fields, 6)
                            .map(|b| parse_fields(b).map(|f| get_varint(&f, 2).unwrap_or(0)))
                            .transpose()?
                    } else if command == Some(161) {
                        if let Some(b) = get_bytes(&fields, 5) {
                            let f = parse_fields(b)?;
                            if get_varint(&f, 1) == Some(sent_command) {
                                Some(get_varint(&f, 2).unwrap_or(0))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                5 => {
                    if let Some(body) = get_bytes(&fields, 7) {
                        Some(get_varint(&parse_fields(body)?, 1).unwrap_or(0))
                    } else if let Some(body) = get_bytes(&fields, 5) {
                        let ack = parse_fields(body)?;
                        if get_varint(&ack, 1) != Some(sent_command) {
                            return Ok(());
                        }
                        Some(get_varint(&ack, 2).unwrap_or(0))
                    } else {
                        None
                    }
                }
                6 => {
                    if command == Some(166) {
                        get_bytes(&fields, 12)
                            .map(|body| parse_fields(body).map(|f| get_varint(&f, 1).unwrap_or(0)))
                            .transpose()?
                    } else {
                        None
                    }
                }
                12 => {
                    if let Some(body) = get_bytes(&fields, 9) {
                        let f = parse_fields(body)?;
                        if get_varint(&f, 1) == Some(sent_command) {
                            Some(get_varint(&f, 2).unwrap_or(0))
                        } else {
                            None
                        }
                    } else if command == Some(sent_command) && sent_command == 1 {
                        get_bytes(&fields, 3)
                            .map(|body| parse_fields(body).map(|f| get_varint(&f, 6).unwrap_or(0)))
                            .transpose()?
                    } else if command == Some(sent_command) {
                        get_bytes(&fields, 4)
                            .map(|body| parse_fields(body).map(|f| get_varint(&f, 4).unwrap_or(0)))
                            .transpose()?
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(code) = response {
                self.links[i].pending = None;
                if code == 0 {
                    self.app_confirmed(service, sent_command)?;
                    if service == 5 {
                        self.apps.translation.confirm(sent_command, now_ms);
                    }
                }
                if code != 0 {
                    let detail = format!("G2 service {service} rejected command ({code})");
                    if service == 19 {
                        self.apps.audio_error = Some(AudioReportErrorCode::Rejected);
                    }
                    if service == 10 && sent_command == 4 {
                        self.apps.transcribe_close = AppOperationPhase::Failed;
                    }
                    if service == 5 {
                        self.apps.translation.reject(detail.clone());
                    }
                    self.links[i].snapshot.error = Some(detail.clone());
                    self.error = Some(detail);
                }
            }
        } else if let Some(Pending::DevCfgAction { command, magic }) = pending {
            if message.sid != 0x80 {
                return Ok(());
            }
            let fields = parse_fields(&message.payload)?;
            if get_varint(&fields, 1) == Some(command)
                && get_varint(&fields, 2) == Some(magic as u64)
            {
                let mut success = true;
                if command == 6 {
                    let Some(body) = get_bytes(&fields, 5) else {
                        return Ok(());
                    };
                    let fields = parse_fields(body)?;
                    if let Some(code) = get_varint(&fields, 5).filter(|code| *code != 0) {
                        success = false;
                        let detail = format!("G2 ring info rejected ({code})");
                        self.links[i].snapshot.error = Some(detail.clone());
                        self.error = Some(detail);
                    }
                }
                if command == 9 {
                    let Some(body) = get_bytes(&fields, 8) else {
                        return Ok(());
                    };
                    let code = get_varint(&parse_fields(body)?, 3).unwrap_or(0);
                    if code != 0 {
                        success = false;
                        let detail = format!("G2 unpair rejected ({code})");
                        self.links[i].snapshot.error = Some(detail.clone());
                        self.error = Some(detail);
                    }
                }
                self.links[i].pending = None;
                self.ring_g2_finished(command, magic, generation, success);
            }
        }
        Ok(())
    }
}
