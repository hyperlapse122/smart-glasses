//! Raw DevCfg support for clients that exercise a GATT transport directly.
//! Regular clients should let CompanionSession manage the connection.
use crate::{Result, SdkError, g2, get_bytes, get_varint, package, parse_fields};

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct G2DeviceAuthReply {
    pub magic: u32,
    pub result: i32,
    pub sec_auth: bool,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn g2_device_auth_frames(magic: u32, mtu: u16, sequence: u8) -> Result<Vec<Vec<u8>>> {
    let magic = u8::try_from(magic).map_err(|_| SdkError::InvalidInput {
        detail: "DevCfg request magic must fit in one byte".into(),
    })?;
    if mtu < 23 {
        return Err(SdkError::InvalidInput {
            detail: "G2 requires an MTU of at least 23".into(),
        });
    }
    let payload = package(4, magic, 3, &[8, 1, 16, 4]);
    Ok(g2::encode_frame(
        &payload,
        0x80,
        g2::FLAG_SYNC_BOTH,
        mtu.into(),
        sequence,
        1,
        2,
    ))
}

fn invalid_reply() -> SdkError {
    SdkError::Protocol {
        detail: "Expected one complete DevCfg authentication reply".into(),
    }
}

/// Decode one complete ordered control notification, including any fragments.
/// The echo and the following firmware notification are independent messages.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_g2_device_auth(frames: Vec<Vec<u8>>) -> Result<G2DeviceAuthReply> {
    if frames.is_empty() || frames.len() > u8::MAX as usize {
        return Err(invalid_reply());
    }
    let mut assembler = g2::G2Reassembler::default();
    let mut message = None;
    for (index, bytes) in frames.iter().enumerate() {
        let frame = g2::parse_frame(bytes).map_err(|_| invalid_reply())?;
        if frame.sid != 0x80
            || frame.result_code != 0
            || usize::from(frame.total) != frames.len()
            || usize::from(frame.serial) != index + 1
            || frame.raw.len() != bytes.len()
        {
            return Err(invalid_reply());
        }
        message = assembler.feed(bytes, None);
    }
    let result = message
        .filter(|m| m.crc_ok && m.packet_count == frames.len())
        .ok_or_else(invalid_reply)?;
    let fields = parse_fields(&result.payload)?;
    if get_varint(&fields, 1) != Some(4) || get_varint(&fields, 3).is_some() {
        return Err(invalid_reply());
    }
    let body = parse_fields(get_bytes(&fields, 3).ok_or_else(invalid_reply)?)?;
    Ok(G2DeviceAuthReply {
        magic: u32::try_from(get_varint(&fields, 2).unwrap_or_default())
            .map_err(|_| invalid_reply())?,
        result: i32::try_from(get_varint(&body, 3).unwrap_or_default())
            .map_err(|_| invalid_reply())?,
        sec_auth: get_varint(&body, 1).unwrap_or_default() != 0,
    })
}
