//! The two fixed, tiny G2 uploads from the source transfer tests. They exercise
//! the original receiving firmware. They contain no executable release image.
//! No arbitrary bundle can be passed through this test entry point.
use super::{G2OtaTransfer, ota};
use crate::{CompanionSession, DeviceRole, Result, SdkError};

fn word(buf: &mut [u8], offset: usize, n: u32) {
    buf[offset..offset + 4].copy_from_slice(&n.to_le_bytes())
}

fn fixture(multiple_blocks: bool) -> Vec<u8> {
    let mut main = vec![0; 40];
    for (i, n) in [
        (0, 0x04000028),
        (16, 0xcb),
        (20, ota::APOLLO_APPLICATION_BASE),
        (32, 0x20000000),
        (36, ota::APOLLO_APPLICATION_BASE + 1),
    ] {
        word(&mut main, i, n)
    }
    let crc = ota::crc32(&main[8..]);
    word(&mut main, 4, crc);
    let mut boot = vec![0; 8];
    word(&mut boot, 0, 0x20000000);
    word(&mut boot, 4, ota::APOLLO_BOOTLOADER_BASE + 1);
    let mut case = vec![0; 40];
    case[..4].copy_from_slice(b"EVEN");
    case[8..12].copy_from_slice(&8u32.to_be_bytes());
    case[12..16].copy_from_slice(&0x01000020u32.to_be_bytes());
    word(&mut case, 32, 0x20000000);
    word(&mut case, 36, 1);
    let codec = if multiple_blocks {
        (0..9000).map(|i| (i * 13) as u8).collect()
    } else {
        (1..=8).collect()
    };
    let mut out = vec![0; 64 + 16 * 6];
    out[..8].copy_from_slice(ota::EVENOTA_MAGIC);
    word(&mut out, 8, 6);
    out[16..26].copy_from_slice(b"2026-12-01");
    out[32..40].copy_from_slice(b"16:27:49");
    out[48..61].copy_from_slice(b"s200_v0.0.0.1");
    out.extend(ota::EVENOTA_TRAILER);
    for (index, bytes) in [
        codec,
        vec![9, 10, 11, 12],
        vec![13, 14, 15],
        case,
        boot,
        main,
    ]
    .into_iter()
    .enumerate()
    {
        let name = ota::EXPECTED_COMPONENTS[index];
        let crc = ota::crc32c(&bytes);
        let mut header = [0; 128];
        word(&mut header, 8, bytes.len() as u32);
        word(&mut header, 12, crc);
        header[20..24].copy_from_slice(b"EVEN");
        header[24..32].fill(0xff);
        word(&mut header, 36, ota::EXPECTED_TYPES[index]);
        word(&mut header, 40, 3);
        word(&mut header, 44, u32::MAX);
        header[48..48 + name.len()].copy_from_slice(name.as_bytes());
        let toc = 64 + 16 * index;
        let offset = out.len() as u32;
        for (i, n) in [index as u32 + 1, offset, 128 + bytes.len() as u32, crc]
            .into_iter()
            .enumerate()
        {
            word(&mut out, toc + i * 4, n);
        }
        out.extend(header);
        out.extend(bytes);
    }
    out
}

impl CompanionSession {
    #[doc(hidden)]
    pub fn start_renode_fixture(&self, role: DeviceRole, multiple_blocks: bool) -> Result<()> {
        let mut s = self.inner.lock().unwrap();
        s.ensure_open()?;
        let name = match role {
            DeviceRole::G2Right => "g2_r",
            DeviceRole::G2Left => "g2_l",
            _ => {
                return Err(SdkError::InvalidInput {
                    detail: "not a lens".into(),
                });
            }
        };
        if s.links[crate::State::index(role)].snapshot.device_id != name {
            return Err(SdkError::InvalidInput {
                detail: "Renode peer required".into(),
            });
        }
        let bundle =
            ota::parse_bundle_typed(&fixture(multiple_blocks)).map_err(|e| SdkError::Protocol {
                detail: e.to_string(),
            })?;
        s.start_ota(role, G2OtaTransfer::from_verified_bundle(bundle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixtures_roundtrip_but_fail_release_pins() {
        for large in [true, false] {
            let bytes = fixture(large);
            let bundle = ota::parse_bundle_typed(&bytes).unwrap();
            assert_eq!(bundle.components.len(), 6);
            assert_eq!(
                bundle.components[0].payload.len(),
                if large { 9000 } else { 8 }
            );
            assert!(G2OtaTransfer::from_pinned_bundle(&bytes, ota::VERSION).is_err());
        }
    }
}
