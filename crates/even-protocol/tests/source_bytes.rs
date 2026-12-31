use even_protocol::bytes::*;

#[test]
fn offsets_endianness_and_unsigned_limits() {
    let mut bytes = [0xc3; 8];
    assert_eq!(write_u16_le(&mut bytes, 1, 0x82ef), 2);
    assert_eq!(write_u32_le(&mut bytes, 3, 0xdeaf_b0ef), 4);
    assert_eq!(bytes, [0xc3, 0xef, 0x82, 0xef, 0xb0, 0xaf, 0xde, 0xc3]);
    assert_eq!(read_u16_le(&bytes, 1), Some(0x82ef));
    assert_eq!(read_u32_le(&bytes, 3), Some(0xdeaf_b0ef));
    assert_eq!(read_u32_be(&bytes, 3), Some(0xefb0_afde));
    assert_eq!(read_u16_le(&bytes, 7), None);
    assert_eq!(read_u32_be(&bytes, usize::MAX), None);
    assert_eq!(read_u32_le(&bytes, 5), None);
    assert_eq!(write_u32_le(&mut bytes, 6, 0x8765_4321), 2);
    assert_eq!(&bytes[6..], &[0x21, 0x43]);
    assert_eq!(write_u16_le(&mut bytes, usize::MAX, 0x1234), 0);
    assert_eq!(write_u16_le(&mut bytes, 7, 0x1234), 1);
    assert_eq!(&bytes[6..], &[0x21, 0x34]);
}

#[test]
fn sha256_package_checksum_uses_the_same_bytes_and_lowercase_hex() {
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(sha256_hex(b"abc"), expected);
    assert_eq!(even_protocol::util::bytes_to_hex(&sha256(b"abc")), expected);
    assert_eq!(even_protocol::g2::ota::sha256_hex(b"abc"), expected);
}
