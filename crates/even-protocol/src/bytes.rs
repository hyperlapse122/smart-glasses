//! Fixed-width reads and writes at the phone protocol boundary.
//! Reads fail on a short field. A write retains any prefix that fits,
//! matching the typed-array behavior of the original mobile encoder.
use sha2::{Digest, Sha256};

fn field<const N: usize>(input: &[u8], offset: usize) -> Option<[u8; N]> {
    input.get(offset..)?.first_chunk().copied()
}

pub fn read_u16_le(input: &[u8], offset: usize) -> Option<u16> {
    field(input, offset).map(u16::from_le_bytes)
}
pub fn read_u32_le(input: &[u8], offset: usize) -> Option<u32> {
    field(input, offset).map(u32::from_le_bytes)
}
pub fn read_u32_be(input: &[u8], offset: usize) -> Option<u32> {
    field(input, offset).map(u32::from_be_bytes)
}
fn write_prefix(output: &mut [u8], offset: usize, bytes: &[u8]) -> usize {
    let Some(tail) = output.get_mut(offset..) else {
        return 0;
    };
    let len = tail.len().min(bytes.len());
    tail[..len].copy_from_slice(&bytes[..len]);
    len
}
pub fn write_u16_le(output: &mut [u8], offset: usize, value: u16) -> usize {
    write_prefix(output, offset, &value.to_le_bytes())
}
pub fn write_u32_le(output: &mut [u8], offset: usize, value: u32) -> usize {
    write_prefix(output, offset, &value.to_le_bytes())
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
pub fn sha256_hex(data: &[u8]) -> String {
    crate::util::bytes_to_hex(&sha256(data))
}
