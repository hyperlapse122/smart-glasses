use serde::{Deserialize, Serialize};
use std::net::Ipv6Addr;

pub const DEFAULT_BRIDGE_PORT: u16 = 47811;

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct BuildEmulatorOverride {
    pub url: Option<String>,
    pub token: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "lowercase")]
pub enum ConnectionEmulatorSource {
    Mdns,
    Manual,
    Build,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ConnectionTarget {
    Hardware,
    Emulator {
        url: String,
        token: String,
        label: String,
        source: ConnectionEmulatorSource,
    },
    Invalid {
        message: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ConnectionSelection {
    pub locked: bool,
    pub target: ConnectionTarget,
}

/// A present override always locks selection, even if its fields are invalid.
/// Pass no persisted value when storage is empty or unreadable.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn select_connection(
    build: Option<BuildEmulatorOverride>,
    persisted: Option<String>,
) -> ConnectionSelection {
    match build {
        Some(build) => {
            let target = match validate_config(build.url, build.token) {
                Ok((url, token)) => ConnectionTarget::Emulator {
                    url,
                    token,
                    label: "Build override".into(),
                    source: ConnectionEmulatorSource::Build,
                },
                Err(message) => ConnectionTarget::Invalid { message },
            };
            ConnectionSelection {
                locked: true,
                target,
            }
        }
        None => ConnectionSelection {
            locked: false,
            target: decode_user_target(persisted).unwrap_or(ConnectionTarget::Hardware),
        },
    }
}

#[derive(Serialize, Deserialize)]
struct SavedTarget {
    v: u32,
    target: ConnectionTarget,
}

const PERSISTED_VERSION: u32 = 1;

/// The encoded value contains the token and belongs in platform credential storage.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_user_target(target: ConnectionTarget) -> Option<String> {
    let target = validate_user_target(target)?;
    serde_json::to_string(&SavedTarget {
        v: PERSISTED_VERSION,
        target,
    })
    .ok()
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_user_target(text: Option<String>) -> Option<ConnectionTarget> {
    let saved: SavedTarget = serde_json::from_str(text.as_deref()?).ok()?;
    if saved.v != PERSISTED_VERSION {
        return None;
    }
    validate_user_target(saved.target)
}

fn validate_user_target(target: ConnectionTarget) -> Option<ConnectionTarget> {
    match target {
        ConnectionTarget::Hardware => Some(target),
        ConnectionTarget::Emulator {
            url,
            token,
            label,
            source: source @ (ConnectionEmulatorSource::Manual | ConnectionEmulatorSource::Mdns),
        } if !label.is_empty() => {
            let (url, token) = validate_config(Some(url), Some(token)).ok()?;
            Some(ConnectionTarget::Emulator {
                url,
                token,
                label,
                source,
            })
        }
        _ => None,
    }
}

fn validate_config(url: Option<String>, token: Option<String>) -> Result<(String, String), String> {
    let invalid = "Emulator configuration is invalid. Set EVEN_EMULATOR_WS_URL and EVEN_EMULATOR_TOKEN, or unset both for hardware BLE.";
    let mut problems = Vec::new();
    let url = url.as_deref().map(str::trim);
    match url {
        None => problems.push("EVEN_EMULATOR_WS_URL is missing"),
        Some("") => problems.push("EVEN_EMULATOR_WS_URL is empty"),
        Some(url) if !valid_bridge_url(url) => {
            problems.push("EVEN_EMULATOR_WS_URL must be a valid ws:// or wss:// URL")
        }
        Some(_) => {}
    }
    match token.as_deref() {
        None => problems.push("EVEN_EMULATOR_TOKEN is missing"),
        Some(token) if token.trim().is_empty() => problems.push("EVEN_EMULATOR_TOKEN is empty"),
        Some(token) if !valid_token(token) => {
            problems.push("EVEN_EMULATOR_TOKEN must not contain whitespace or control characters")
        }
        Some(_) => {}
    }
    match (url, token) {
        (Some(url), Some(token)) if problems.is_empty() => Ok((url.into(), token)),
        _ => Err(format!("{invalid} {}.", problems.join(". "))),
    }
}

pub(super) fn valid_token(token: &str) -> bool {
    !token.is_empty() && !token.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_pairing_code(input: String) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !(c.is_whitespace() || matches!(c, '-' | '\u{feff}')))
        .flat_map(char::to_uppercase)
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            _ => c,
        })
        .collect();
    (code.len() == 8
        && code
            .bytes()
            .all(|c| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&c)))
    .then_some(code)
}

/// Accepts a host with an optional port and an optional ws/wss scheme.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn parse_bridge_address(input: String) -> Option<String> {
    let input = input.trim();
    let (scheme, authority) = input.split_once("://").unwrap_or(("ws", input));
    if !matches!(scheme, "ws" | "wss") {
        return None;
    }
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = split_authority(authority)?;
    if !valid_url_host(host, false) {
        return None;
    }
    let port = match port {
        Some(port) => parse_port(port)?,
        None => DEFAULT_BRIDGE_PORT,
    };
    Some(format!("{scheme}://{host}:{port}/"))
}

pub(super) fn valid_bridge_url(url: &str) -> bool {
    let Some((scheme, endpoint)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("ws") && !scheme.eq_ignore_ascii_case("wss") {
        return false;
    }
    let authority_end = endpoint.find(['/', '?']).unwrap_or(endpoint.len());
    let Some((host, port)) = split_authority(&endpoint[..authority_end]) else {
        return false;
    };
    valid_url_host(host, true)
        && port.is_none_or(|port| parse_port(port).is_some())
        && valid_resource(&endpoint[authority_end..])
}

fn split_authority(authority: &str) -> Option<(&str, Option<&str>)> {
    if authority.starts_with('[') {
        let host_end = authority.find(']')? + 1;
        let (host, suffix) = authority.split_at(host_end);
        if suffix.is_empty() {
            return Some((host, None));
        }
        return Some((host, Some(suffix.strip_prefix(':')?)));
    }
    Some(match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    })
}

fn parse_port(port: &str) -> Option<u16> {
    if port.len() > 5 || !port.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    port.parse().ok().filter(|port| *port > 0)
}

fn valid_url_host(host: &str, allow_zone: bool) -> bool {
    if let Some(host) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        return match host.split_once("%25") {
            Some((ip, zone)) => {
                allow_zone && ip.parse::<Ipv6Addr>().is_ok() && valid_host_name(zone)
            }
            None => host.parse::<Ipv6Addr>().is_ok(),
        };
    }
    valid_host_name(host)
}

pub(super) fn valid_host_name(host: &str) -> bool {
    !host.is_empty()
        && host.bytes().any(|c| c.is_ascii_alphanumeric())
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn valid_resource(resource: &str) -> bool {
    let mut bytes = resource.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                if !bytes.next().is_some_and(|c| c.is_ascii_hexdigit())
                    || !bytes.next().is_some_and(|c| c.is_ascii_hexdigit())
                {
                    return false;
                }
            }
            b'!'..=b'~' if !matches!(byte, b'#' | b'"' | b'<' | b'>' | b'\\' | b'`') => {}
            _ => return false,
        }
    }
    true
}
