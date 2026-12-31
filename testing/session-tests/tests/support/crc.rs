// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

//! Checksums used by R1 wire frames.

pub fn crc16_modbus(data: &[u8], init: u16) -> u16 {
    let mut crc = init;
    for &byte in data {
        crc ^= byte as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

pub fn crc32_ieee(data: &[u8], init: u32, xorout: u32) -> u32 {
    let mut crc = init;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB88320
            } else {
                crc >> 1
            };
        }
    }
    crc ^ xorout
}

/// Even custom CRC-32C: MSB-first poly 0x1EDC6F41, init 0, no final XOR.
pub fn crc32c(data: &[u8], init: u32) -> u32 {
    let mut crc = init;
    for &byte in data {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x1EDC_6F41
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn crc32_ieee_default(data: &[u8]) -> u32 {
    crc32_ieee(data, 0xFFFF_FFFF, 0xFFFF_FFFF)
}

pub fn crc32c_default(data: &[u8]) -> u32 {
    crc32c(data, 0)
}
