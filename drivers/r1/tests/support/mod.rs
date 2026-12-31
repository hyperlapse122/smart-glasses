// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

#[path = "../../src/crc.rs"]
mod crc;

pub mod frame {
    use super::crc::crc16_modbus;

    pub fn encode_v2(
        module: u8,
        cmd: u8,
        sub: u8,
        payload: &[u8],
        serial: u16,
        status: u8,
        variant: &str,
    ) -> Result<Vec<u8>, &'static str> {
        let length = u16::try_from(12 + payload.len()).map_err(|_| "payload too large")?;
        let mut model = vec![0x64, module, 0x64];
        model.extend_from_slice(&serial.to_le_bytes());
        model.extend([status, cmd, sub]);
        model.extend_from_slice(&length.to_le_bytes());
        model.extend([0, 0]);
        model.extend_from_slice(payload);
        let crc16 = crc16_modbus(&model, 0xFFFF);
        model[10..12].copy_from_slice(&crc16.to_le_bytes());

        let mut wire = vec![0; 5];
        wire.extend_from_slice(&model);
        write_outer_checksum(&mut wire, variant)?;
        Ok(wire)
    }

    pub fn write_outer_checksum(wire: &mut [u8], variant: &str) -> Result<(), &'static str> {
        let model = &wire[5..];
        let checksum = match variant {
            "firmware" => super::crc::crc32c_default(model).to_le_bytes(),
            "app" => super::crc::crc32_ieee_default(model).to_be_bytes(),
            _ => return Err("unknown frame variant"),
        };
        wire[1..5].copy_from_slice(&checksum);
        Ok(())
    }
}
