//! Stateless validation of the WebSocket peer's messages. The client must
//! still match requests, enforce firmware availability and reject stale links.
use super::{
    decode_base64, is_gatt_error_code, parse_request_id, safe_non_negative_integer as number,
};
use crate::g2::ota::{OTA_BLOCK_BYTES, OTA_FRAG_BYTES};
use crate::gatt::{self, MAX_MTU, MAX_WRITE_BYTES, MIN_MTU, PeerId, Service, uuid};
use serde_json::Value;

const OTA_BODY: usize = OTA_BLOCK_BYTES + 2;
const MAX_BATCH: usize = 11 + OTA_BODY + 8 * OTA_BODY.div_ceil(OTA_FRAG_BYTES);

fn mtu(v: &Value) -> bool {
    number(v).is_some_and(|m| (u64::from(MIN_MTU)..=u64::from(MAX_MTU)).contains(&m))
}

fn named_peer(v: &Value) -> Option<PeerId> {
    let mac = v["address"].as_str()?.as_bytes();
    let valid_mac = mac.len() == 17
        && mac.iter().enumerate().all(|(idx, byte)| {
            if idx % 3 == 2 {
                *byte == b':'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    if !valid_mac
        || v["name"].as_str()?.trim().is_empty()
        || v["emulator"]["backend"].as_str()?.trim().is_empty()
        || !v["emulator"]["executesFirmware"].is_boolean()
    {
        return None;
    }
    PeerId::parse(v["peer"].as_str()?)
}

fn service(peer: PeerId, v: &Value) -> Option<&'static Service> {
    let name = v.as_str()?.trim();
    gatt::schema(peer)
        .iter()
        .find(|s| name.eq_ignore_ascii_case(s.uuid))
}

fn advertisement(v: &Value) -> bool {
    let Some(peer) = named_peer(v) else {
        return false;
    };
    v["connectable"].is_boolean()
        && v["serviceUuids"]
            .as_array()
            .is_some_and(|ids| ids.iter().all(|id| service(peer, id).is_some()))
}

fn descriptor(peer: PeerId, v: &Value) -> bool {
    let Some(spec) = service(peer, &v["uuid"]) else {
        return false;
    };
    let Some(entries) = v["characteristics"].as_array() else {
        return false;
    };
    !entries.is_empty()
        && entries.iter().all(|entry| {
            let Some(name) = entry["uuid"].as_str() else {
                return false;
            };
            let Some(c) = spec
                .characteristics
                .iter()
                .find(|c| c.uuid.eq_ignore_ascii_case(name))
            else {
                return false;
            };
            let Some(properties) = entry["properties"].as_array() else {
                return false;
            };
            !properties.is_empty()
                && properties.iter().all(|p| match p.as_str() {
                    Some("read") => c.properties.read,
                    Some("notify") => c.properties.notify,
                    Some("write") => c.properties.write,
                    Some("writeWithoutResponse") => c.properties.write_without_response,
                    _ => false,
                })
        })
}

fn link(v: &Value) -> Option<PeerId> {
    let (peer, generation) = gatt::parse_connection_id(v["connectionId"].as_str()?)?;
    (peer.as_str() == v["peer"].as_str()? && u64::from(generation) == number(&v["generation"])?)
        .then_some(peer)
}

fn response(command: &str, v: &Value) -> bool {
    match command {
        "scan_start" => {
            return v["scanning"].is_boolean()
                && v["advertisements"]
                    .as_array()
                    .is_some_and(|list| list.iter().all(advertisement));
        }
        "scan_stop" => return v["scanning"].is_boolean(),
        "wait_clock" => return number(&v["timeMs"]).is_some(),
        "connect" => {
            return link(v).is_some_and(|peer| {
                named_peer(v) == Some(peer)
                    && mtu(&v["mtu"])
                    && v["services"].as_array().is_some_and(|list| {
                        !list.is_empty() && list.iter().all(|s| descriptor(peer, s))
                    })
            });
        }
        _ => {}
    }
    let Some((peer, _)) = v["connectionId"]
        .as_str()
        .and_then(gatt::parse_connection_id)
    else {
        return false;
    };
    match command {
        "disconnect" => return v["disconnected"].is_boolean(),
        "request_mtu" => return mtu(&v["mtu"]) && mtu(&v["previousMtu"]),
        _ => {}
    }
    let Some(route) = v["characteristic"]
        .as_str()
        .and_then(|id| gatt::resolve_peer_characteristic(peer, id))
    else {
        return false;
    };
    let c = route.characteristic;
    match command {
        "subscribe" => c.properties.notify && v["subscribed"].is_boolean(),
        "read" => c.properties.read && v["data"].as_str().and_then(decode_base64).is_some(),
        "write" => {
            let limit = if c.uuid == uuid::G2_OTA_WRITE {
                MAX_BATCH
            } else {
                MAX_WRITE_BYTES
            };
            number(&v["written"]).is_some_and(|len| len <= limit as u64)
                && v["withResponse"]
                    .as_bool()
                    .is_some_and(|mode| c.properties.supports_write(mode))
        }
        _ => false,
    }
}

fn notification(v: &Value) -> bool {
    let Some(peer) = link(v) else { return false };
    let Some(route) = v["characteristic"]
        .as_str()
        .and_then(|id| gatt::resolve_peer_characteristic(peer, id))
    else {
        return false;
    };
    let Some(size) = number(&v["length"]).filter(|n| *n <= MAX_WRITE_BYTES as u64) else {
        return false;
    };
    route.characteristic.properties.notify
        && v["service"]
            .as_str()
            .is_some_and(|id| route.service.eq_ignore_ascii_case(id.trim()))
        && number(&v["seq"]).is_some()
        && number(&v["timeMs"]).is_some()
        && v["data"].as_str().is_some_and(|data| {
            data.len() == (size as usize).div_ceil(3) * 4
                && decode_base64(data).is_some_and(|bytes| bytes.len() as u64 == size)
        })
}

pub fn valid_server_message(v: &Value) -> bool {
    match v["type"].as_str() {
        Some("response") => {
            parse_request_id(&v["requestId"]).is_some()
                && v["command"]
                    .as_str()
                    .is_some_and(|command| response(command, &v["result"]))
        }
        Some("advertisement") => advertisement(&v["advertisement"]),
        Some("notification") => notification(v),
        Some("disconnected") => {
            link(v).is_some()
                && matches!(
                    v["reason"].as_str(),
                    Some(
                        "requested"
                            | "replaced"
                            | "peer_disconnected"
                            | "socket_closed"
                            | "bridge_closed"
                            | "error"
                    )
                )
        }
        Some("error") => {
            v.get("requestId")
                .is_some_and(|r| r.is_null() || parse_request_id(r).is_some())
                && v["code"].as_str().is_some_and(is_gatt_error_code)
                && v["message"]
                    .as_str()
                    .is_some_and(|message| !message.is_empty())
        }
        _ => false,
    }
}
