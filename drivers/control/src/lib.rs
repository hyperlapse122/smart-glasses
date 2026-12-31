//! Control frames and bounded diagnostics for platform adapters.
use even_protocol::{g2::frame as g2, gatt::uuid::G2_RENDER_NOTIFY, r1::frame as r1};

mod g2_device_auth;
mod redaction;
mod traffic;
pub use g2_device_auth::*;
pub use redaction::*;
pub use traffic::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceRole {
    G2Left,
    G2Right,
    R1,
}

#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    #[error("{detail}")]
    InvalidInput { detail: String },
    #[error("{detail}")]
    Protocol { detail: String },
}
type Result<T> = std::result::Result<T, SdkError>;
fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}
fn put_int(out: &mut Vec<u8>, field: u64, n: u64) {
    varint(out, field << 3);
    varint(out, n);
}
fn put_bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    varint(out, (field << 3) | 2);
    varint(out, data.len() as u64);
    out.extend_from_slice(data);
}
fn package(command: u64, magic: u8, field: u64, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_int(&mut out, 1, command);
    put_int(&mut out, 2, magic as u64);
    put_bytes(&mut out, field, body);
    out
}
#[derive(Debug)]
enum Field<'a> {
    Varint(u64, u64),
    Bytes(u64, &'a [u8]),
}
fn read_varint(data: &[u8], i: &mut usize) -> Result<u64> {
    let mut n = 0u64;
    for shift in (0..70).step_by(7) {
        let b = *data.get(*i).ok_or_else(|| SdkError::Protocol {
            detail: "truncated protobuf varint".into(),
        })?;
        *i += 1;
        if shift == 63 && b > 1 {
            return Err(SdkError::Protocol {
                detail: "protobuf varint overflow".into(),
            });
        }
        n |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(n);
        }
    }
    Err(SdkError::Protocol {
        detail: "protobuf varint overflow".into(),
    })
}
fn parse_fields(data: &[u8]) -> Result<Vec<Field<'_>>> {
    let mut fields = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let key = read_varint(data, &mut i)?;
        let num = key >> 3;
        if num == 0 {
            return Err(SdkError::Protocol {
                detail: "invalid protobuf field".into(),
            });
        }
        match key & 7 {
            0 => fields.push(Field::Varint(num, read_varint(data, &mut i)?)),
            2 => {
                let size = read_varint(data, &mut i)?;
                let size = usize::try_from(size).map_err(|_| SdkError::Protocol {
                    detail: "protobuf length overflow".into(),
                })?;
                let end = i
                    .checked_add(size)
                    .filter(|&end| end <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf message".into(),
                    })?;
                fields.push(Field::Bytes(num, &data[i..end]));
                i = end;
            }
            1 => {
                i = i
                    .checked_add(8)
                    .filter(|&x| x <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf fixed64".into(),
                    })?;
            }
            5 => {
                i = i
                    .checked_add(4)
                    .filter(|&x| x <= data.len())
                    .ok_or_else(|| SdkError::Protocol {
                        detail: "truncated protobuf fixed32".into(),
                    })?;
            }
            _ => {
                return Err(SdkError::Protocol {
                    detail: "invalid protobuf wire type".into(),
                });
            }
        }
    }
    Ok(fields)
}
fn get_varint(fields: &[Field<'_>], field: u64) -> Option<u64> {
    fields.iter().find_map(|f| match f {
        Field::Varint(n, v) if *n == field => Some(*v),
        _ => None,
    })
}
fn get_bytes<'a>(fields: &[Field<'a>], field: u64) -> Option<&'a [u8]> {
    fields.iter().find_map(|f| match f {
        Field::Bytes(n, v) if *n == field => Some(*v),
        _ => None,
    })
}
