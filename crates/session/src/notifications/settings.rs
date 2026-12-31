use super::*;
use crate::deadline::after;
use crate::{get_bytes, get_varint, parse_fields, put_int};
use even_protocol::crc::crc32c_default;

pub(super) const SERVICE: u8 = 4;
const REPLY_TIMEOUT_MS: i64 = 1_800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PushMode {
    Full,
    Changed,
    WhitelistControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Control,
    WhitelistControl,
    Upload,
    Check,
    Resend,
}

#[derive(Debug)]
pub(super) struct Push {
    step: Step,
    bytes: Option<Vec<u8>>,
    reply: Option<Reply>,
    first_error: Option<String>,
    control_only: bool,
}

#[derive(Debug)]
struct Reply {
    magic: u8,
    started_at: Option<i64>,
}

pub(super) fn duration(value: &Value) -> i64 {
    value.as_f64().map_or(8, |n| n.clamp(3.0, 30.0) as i64)
}

impl State {
    pub(super) fn push_notification_settings(
        &mut self,
        input: &Value,
        mode: PushMode,
    ) -> Result<()> {
        if self.notification_g2_busy() || self.links[0].snapshot.phase != LinkPhase::Ready {
            return Err(SdkError::InvalidState {
                detail: "G2 right must be ready without another pending operation".into(),
            });
        }
        let control_only = mode == PushMode::WhitelistControl;
        let mut config = input.clone();
        let bytes = if control_only {
            None
        } else {
            if config.is_object() && config.get("apps").is_none() {
                config["apps"] = self.delivery.policy.apps.clone();
            }
            let bytes = whitelist(&config)?;
            if mode == PushMode::Changed
                && self.delivery.uploaded_whitelist.as_ref() == Some(&bytes)
            {
                None
            } else {
                Some(bytes)
            }
        };
        for key in [
            "enabled",
            "autoDisplay",
            "avoidDisturb",
            "whitelistDisabled",
        ] {
            if input
                .get(key)
                .is_some_and(|v| !v.is_null() && !v.is_boolean())
            {
                return Err(invalid("Notification preferences must be booleans"));
            }
        }
        let requested_apps = if input.get("apps").is_some() {
            bytes.as_ref().map(|bytes| {
                even_protocol::g2::services::parse_whitelist_json(bytes)
                    .expect("validated whitelist")["app"]["list"]
                    .clone()
            })
        } else {
            None
        };
        self.delivery.settings_error = None;
        if bytes.is_some() {
            self.delivery.whitelist_check = None;
        }
        self.delivery.push = Some(Push {
            step: if control_only {
                Step::WhitelistControl
            } else {
                Step::Control
            },
            bytes,
            reply: None,
            first_error: None,
            control_only,
        });
        let step = self.delivery.push.as_ref().unwrap().step;
        if let Err(err) = self.notification_command(step, input) {
            self.delivery.push = None;
            return Err(err);
        }
        if let Some(apps) = requested_apps {
            self.delivery.policy.apps = apps;
        }
        Ok(())
    }

    fn notification_command(&mut self, step: Step, input: &Value) -> Result<()> {
        let magic = self.next_magic()?;
        let push = self.delivery.push.as_mut().unwrap();
        // Requests omit the response-only error fields and encode a signed
        // CRC32C as a protobuf int32, including its sign extension.
        let mut body = Vec::new();
        let (cmd, field) = match step {
            Step::Control => {
                let prefs = &self.delivery.policy.prefs;
                put_int(
                    &mut body,
                    1,
                    input["enabled"].as_bool().unwrap_or(prefs.enabled).into(),
                );
                put_int(
                    &mut body,
                    2,
                    input["autoDisplay"]
                        .as_bool()
                        .unwrap_or(prefs.auto_display)
                        .into(),
                );
                put_int(
                    &mut body,
                    3,
                    input
                        .get("durationSec")
                        .map_or(prefs.duration_sec, duration) as u64,
                );
                put_int(
                    &mut body,
                    5,
                    input["avoidDisturb"]
                        .as_bool()
                        .unwrap_or(prefs.avoid_disturb)
                        .into(),
                );
                (1, 3)
            }
            Step::WhitelistControl => {
                put_int(&mut body, 1, self.delivery.whitelist_disabled.into());
                (3, 6)
            }
            Step::Check => {
                let crc = crc32c_default(push.bytes.as_ref().unwrap());
                self.delivery.whitelist_crc = Some(crc);
                put_int(&mut body, 1, i64::from(crc as i32) as u64);
                (4, 7)
            }
            _ => unreachable!("A file transfer does not send notification commands"),
        };
        let packet = package(cmd, magic, field, &body);
        push.step = step;
        push.reply = Some(Reply {
            magic,
            started_at: self.now_clock,
        });
        let before = self.effects.len();
        self.write_g2(DeviceRole::G2Right, SERVICE, packet, false)?;
        self.delivery
            .writes
            .extend(self.effects[before..].iter().map(|e| e.effect_id));
        self.links[0].pending = Some(Pending::App {
            service: SERVICE,
            magic,
            sent_command: cmd,
            retry: None,
        });
        self.links[0].pending_since_ms = None;
        Ok(())
    }

    pub(crate) fn notification_reserved_magic(&self) -> Option<u8> {
        self.delivery
            .push
            .as_ref()?
            .reply
            .as_ref()
            .map(|reply| reply.magic)
    }

    pub(crate) fn notification_reply(
        &mut self,
        result_code: u8,
        payload: &[u8],
        _now: i64,
    ) -> Result<bool> {
        let Some(Pending::App {
            service: SERVICE,
            magic,
            sent_command,
            ..
        }) = self.links[0].pending
        else {
            return Ok(false);
        };
        let Ok(fields) = parse_fields(payload) else {
            return Ok(false);
        };
        if get_varint(&fields, 2) != Some(magic.into()) {
            return Ok(false);
        }
        if result_code != 0 {
            self.notification_command_finished(Err(format!("g2_result_code: {result_code}")))?;
            return Ok(true);
        }
        let cmd = get_varint(&fields, 1);
        let (field, error_field) = match cmd {
            Some(161) => (5, 2),
            Some(1) if sent_command == 1 => (3, 4),
            Some(3) if sent_command == 3 => (6, 2),
            Some(4) if sent_command == 4 => (7, 3),
            _ => return Ok(false),
        };
        let Some(body) = get_bytes(&fields, field).and_then(|v| parse_fields(v).ok()) else {
            return Ok(false);
        };
        if cmd == Some(161) && get_varint(&body, 1) != Some(sent_command) {
            return Ok(false);
        }
        let error = get_varint(&body, error_field).unwrap_or(0);
        let outcome = if error == 0 {
            Ok(if cmd == Some(4) {
                get_varint(&body, 2)
            } else {
                None
            })
        } else {
            Err(format!("g2_notification_rejected: {error}"))
        };
        if self.delivery.writes.is_empty() {
            self.notification_command_finished(outcome)?;
        } else {
            self.delivery.command_reply.get_or_insert(outcome);
        }
        Ok(true)
    }

    pub(super) fn notification_command_deadline(&self, now: i64) -> Option<i64> {
        let reply = self.delivery.push.as_ref()?.reply.as_ref()?;
        Some(after(reply.started_at, REPLY_TIMEOUT_MS, now))
    }
    pub(super) fn notification_command_timeout(&mut self, now: i64) -> Result<()> {
        let Some(reply) = self
            .delivery
            .push
            .as_mut()
            .and_then(|push| push.reply.as_mut())
        else {
            return Ok(());
        };
        let started = reply.started_at.get_or_insert(now);
        if now < *started {
            *started = now;
        } else if now.saturating_sub(*started) >= REPLY_TIMEOUT_MS {
            self.notification_command_finished(Err("timeout: G2 notification reply".into()))?;
        }
        Ok(())
    }

    pub(super) fn notification_command_finished(
        &mut self,
        outcome: std::result::Result<Option<u64>, String>,
    ) -> Result<()> {
        self.links[0].pending = None;
        self.links[0].pending_since_ms = None;
        self.discard_notification_writes();
        let push = self.delivery.push.as_mut().unwrap();
        push.reply = None;
        let status = match outcome {
            Ok(status) => status,
            Err(detail) => {
                push.first_error.get_or_insert(detail);
                None
            }
        };
        match push.step {
            Step::Control => self.notification_command(Step::WhitelistControl, &Value::Null),
            Step::WhitelistControl if push.bytes.is_some() => {
                self.notification_settings_upload(Step::Upload)
            }
            Step::Check => {
                self.delivery.whitelist_check = status;
                if matches!(status, Some(1 | 3)) {
                    self.notification_settings_upload(Step::Resend)
                } else {
                    self.finish_notification_settings(true);
                    Ok(())
                }
            }
            _ => {
                self.finish_notification_settings(true);
                Ok(())
            }
        }
    }

    fn notification_settings_upload(&mut self, step: Step) -> Result<()> {
        let push = self.delivery.push.as_mut().unwrap();
        push.step = step;
        let bytes = push.bytes.as_ref().unwrap().clone();
        self.upload_notification_file(0, bytes)
    }

    pub(super) fn notification_settings_uploaded(&mut self, success: bool) -> Result<()> {
        let push = self.delivery.push.as_ref().unwrap();
        self.delivery.uploaded_whitelist = if success { push.bytes.clone() } else { None };
        if success && push.step == Step::Upload {
            return self.notification_command(Step::Check, &Value::Null);
        }
        self.finish_notification_settings(success);
        Ok(())
    }

    fn finish_notification_settings(&mut self, success: bool) {
        let push = self.delivery.push.take().unwrap();
        self.delivery.settings_error = push.first_error.or_else(|| {
            (!success).then(|| {
                self.delivery
                    .efs_status
                    .as_ref()
                    .and_then(|state| state["lastError"].as_str())
                    .unwrap_or("Whitelist file transfer failed")
                    .to_owned()
            })
        });
        self.delivery.feedback = Some(if let Some(detail) = &self.delivery.settings_error {
            detail.clone()
        } else if push.control_only {
            "Whitelist control sent".into()
        } else {
            "Notification settings sent".into()
        });
    }
}
