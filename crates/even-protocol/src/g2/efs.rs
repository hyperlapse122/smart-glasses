//! Helpers for the G2 EFS file transfer wire format.
use crate::crc::crc32c_default;
use crate::errors::{EmulatorError, Result};

/// Match the original phone codec's JVM whitespace set, including record
/// separators and excluding non-breaking spaces and the byte order mark.
pub fn is_blank(s: &str) -> bool {
    s.chars().all(|ch|matches!(ch as u32, 9..=13|28..=32|0x1680|0x2000..=0x2006|0x2008..=0x200a|0x2028|0x2029|0x205f|0x3000))
}
pub fn path_for(path: &str) -> &str {
    if is_blank(path) {
        super::ota::EFS_NOTIFICATION_PATH
    } else {
        path
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Response<'a> {
    pub cid: u8,
    pub status: u8,
    pub extra: &'a [u8],
}
impl<'a> Response<'a> {
    pub fn parse(data: &'a [u8], export: bool) -> Option<Self> {
        let [cid, status, rest @ ..] = data else {
            return None;
        };
        Some(Self {
            cid: *cid,
            status: *status,
            extra: if export { rest } else { &[] },
        })
    }
    pub fn label(&self) -> String {
        super::ota::EFS_RSP
            .iter()
            .find(|(code, _)| *code == self.status)
            .map_or_else(
                || format!("UNKNOWN({})", self.status),
                |(_, name)| name.to_string(),
            )
    }
    pub fn ok(&self) -> bool {
        self.status == 0
    }
}

pub fn start_payload(file_type: u32, data: &[u8], path: &str) -> Result<Vec<u8>> {
    let len =
        u32::try_from(data.len()).map_err(|_| EmulatorError::protocol("file exceeds 4 GiB"))?;
    let mut out = vec![0u8; 93];
    out[1..5].copy_from_slice(&file_type.to_le_bytes());
    out[5..9].copy_from_slice(&len.to_le_bytes());
    out[9..13].copy_from_slice(&crc32c_default(data).to_le_bytes());
    let path = path_for(path);
    for (dst, ch) in out[13..76].iter_mut().zip(path.chars()) {
        *dst = if ch.is_ascii() { ch as u8 } else { b'?' };
    }
    Ok(out)
}
pub fn chunks(data: &[u8], size: usize) -> Result<Vec<Vec<u8>>> {
    if size == 0 {
        return Err(EmulatorError::protocol("chunk size must be positive"));
    }
    Ok(data.chunks(size).map(<[u8]>::to_vec).collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_payload_contains_size_crc_and_ascii_path() {
        let actual = start_payload(1, b"123456789", "/g2/알림").unwrap();
        assert_eq!(actual.len(), 93);
        assert_eq!(
            crate::util::bytes_to_hex(&actual),
            "000100000009000000c8a852c02f67322f3f3f0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"
        );

        assert_eq!(
            &actual[..13],
            &[0, 1, 0, 0, 0, 9, 0, 0, 0, 0xc8, 0xa8, 0x52, 0xc0]
        );
        assert_eq!(&actual[13..20], b"/g2/??\0");
        assert_eq!(
            chunks(b"12345", 2).unwrap(),
            [b"12".to_vec(), b"34".to_vec(), b"5".to_vec()]
        );
        assert!(chunks(b"", 0).is_err());
    }
}
