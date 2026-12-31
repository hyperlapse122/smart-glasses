//! Stateful G2 microphone notifications. One decoder per audio stream.
unsafe extern "C" {
    fn even_open(handle: *mut u32) -> i32;
    fn even_lc3_close(handle: u32) -> i32;
    fn even_lc3_reset(handle: u32) -> i32;
    fn even_decode(
        handle: u32,
        data: *const u8,
        len: usize,
        pcm: *mut u8,
        size: usize,
        statuses: *mut u8,
        count: usize,
    ) -> i32;
}

/// The 205-byte firmware notification carries the sequence in its trailer.
/// Older packets may have an explicit start/resync marker instead.
#[derive(Default, Debug)]
pub struct Sequence {
    pub last: Option<u8>,
    pub dropped: u64,
    pub resets: u64,
}
impl Sequence {
    pub fn observe(&mut self, raw: &[u8]) -> (Option<u8>, bool, u8) {
        let [marker, number, ..] = raw else {
            return (None, false, 0);
        };
        let resync = raw.len() != 205 && *marker == 0xcd;
        let seq = if raw.len() == 205 {
            Some(raw[204])
        } else if resync || *marker == 0xcc {
            Some(*number)
        } else {
            None
        };
        let mut dropped = 0;
        if let Some(n) = seq {
            let gap = self
                .last
                .filter(|_| !resync)
                .map_or(0, |old| n.wrapping_sub(old).wrapping_sub(1));
            if gap <= 127 {
                self.last = Some(n);
                dropped = gap;
            }
        }
        self.dropped = self.dropped.saturating_add(u64::from(dropped));
        self.resets = self.resets.saturating_add(u64::from(resync));
        (seq, resync, dropped)
    }
}

pub struct Decoder {
    handle: u32,
    sequence: Sequence,
}
pub struct Packet {
    pub pcm: Vec<u8>,
    pub status: [u8; 5],
    pub sequence: Option<u8>,
    pub resync: bool,
    pub dropped: u8,
}

fn check(code: i32) -> Result<(), i32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

impl Decoder {
    pub fn new() -> Result<Self, i32> {
        let mut handle = 0;
        // SAFETY: the codec fills one u32 and retains no pointer to it.
        check(unsafe { even_open(&mut handle) })?;
        Self::from_opened_handle(handle)
    }

    fn from_opened_handle(handle: u32) -> Result<Self, i32> {
        if handle == 0 {
            return Err(9);
        }
        Ok(Self {
            handle,
            sequence: Sequence::default(),
        })
    }

    pub fn decode(&mut self, data: &[u8]) -> Result<Packet, i32> {
        if !matches!(data.len(), 200 | 204 | 205) {
            return Err(4);
        }
        let mut pcm = vec![0; 1600];
        let mut status = [0; 5];
        // SAFETY: the codec checks input length and both output capacities. Buffers
        // are disjoint and owned by this call, with no outstanding codec operation.
        check(unsafe {
            even_decode(
                self.handle,
                data.as_ptr(),
                data.len(),
                pcm.as_mut_ptr(),
                pcm.len(),
                status.as_mut_ptr(),
                status.len(),
            )
        })?;
        if status.iter().any(|&v| v > 1) {
            return Err(6);
        }
        let (sequence, resync, dropped) = self.sequence.observe(data);
        Ok(Packet {
            pcm,
            status,
            sequence,
            resync,
            dropped,
        })
    }

    pub fn reset(&mut self) -> Result<(), i32> {
        // SAFETY: only this decoder owns the handle.
        check(unsafe { even_lc3_reset(self.handle) })?;
        self.sequence = Sequence::default();
        Ok(())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: no other instance can close this handle.
        unsafe {
            even_lc3_close(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use sha2::{Digest, Sha256};
    fn packet(s: &str) -> Vec<u8> {
        let v: serde_json::Value = serde_json::from_str(s).unwrap();
        base64::engine::general_purpose::STANDARD
            .decode(v["packetBase64"].as_str().unwrap())
            .unwrap()
    }

    #[test]
    fn original_pcm() {
        let mut decoder = Decoder::new().unwrap();
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/expected-decode.json")).unwrap();
        let bytes = packet(include_str!("../fixtures/valid-packet-204.json"));
        for len in [204, 200] {
            let decoded = decoder.decode(&bytes[..len]).unwrap();
            assert_eq!(
                Sha256::digest(&decoded.pcm)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
                expected["pcmSha256"]
            );
            assert_eq!(decoded.status, [0; 5]);
            decoder.reset().unwrap();
        }
        assert!(matches!(decoder.decode(&bytes[..203]), Err(4)));
    }

    #[test]
    fn sequence_wrap_gap_and_reordering() {
        let mut decoder = Decoder::new().unwrap();
        let mut data = packet(include_str!("../fixtures/valid-packet-205.json"));
        for (seq, gap) in [(254, 0), (1, 2), (0, 0), (2, 0)] {
            data[204] = seq;
            assert_eq!(decoder.decode(&data).unwrap().dropped, gap);
        }
    }
}

#[cfg(test)]
mod boundary_tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    #[repr(C)]
    struct Config {
        i: i32,
        s: i32,
        c: i32,
        b: i32,
    }
    unsafe extern "C" {
        fn even_validate_packet(result: *const NativeResult, data: *const u8, length: usize)
        -> i32;
        fn even_lc3_open(config: *const Config, out: *mut u32) -> i32;
    }
    #[repr(C)]
    struct NativeResult {
        frames: u8,
        ok: u8,
        plc: u8,
        errors: u8,
        status: [u8; 5],
        raw_bytes: u16,
        stream_bytes: u16,
        metadata_bytes: u16,
        pcm_bytes: u16,
        pcm: [u8; 1600],
        raw: [u8; 205],
        stream: [u8; 200],
        metadata: [u8; 5],
    }
    #[test]
    fn inconsistent_native_success_is_rejected_before_copy() {
        assert!(matches!(Decoder::from_opened_handle(0), Err(9)));
        let mut res = NativeResult {
            frames: 5,
            ok: 5,
            plc: 0,
            errors: 0,
            status: [0; 5],
            raw_bytes: 204,
            stream_bytes: 200,
            metadata_bytes: 4,
            pcm_bytes: 1600,
            pcm: [0; 1600],
            raw: [0; 205],
            stream: [0; 200],
            metadata: [0; 5],
        };
        let packet = [0u8; 204];
        // SAFETY: both inputs match the native result and packet layouts and stay valid for this call.
        let validate =
            |r: &NativeResult| unsafe { even_validate_packet(r, packet.as_ptr(), packet.len()) };
        assert_eq!(validate(&res), 0);
        res.pcm_bytes = 320;
        assert_eq!(validate(&res), 9);
        res.pcm_bytes = 1600;
        res.raw[203] = 1;
        assert_eq!(validate(&res), 9);
        res.raw[203] = 0;
        res.ok = 4;
        assert_eq!(validate(&res), 9);
        res.status[4] = 2;
        assert_eq!(validate(&res), 6);
        res.status[4] = 1;
        res.plc = 1;
        assert_eq!(validate(&res), 0);
        res.errors = 1;
        assert_eq!(validate(&res), 9);
        res.errors = 0;
        res.metadata_bytes = u16::MAX;
        assert_eq!(validate(&res), 9);
        assert_eq!(check(9), Err(9));
    }
    #[test]
    fn fixed_configuration_and_released_handles() {
        let mut handle = 0;
        for [i, s, c, b] in [
            [7500, 16000, 1, 40],
            [10000, 8000, 1, 40],
            [10000, 16000, 2, 40],
            [10000, 16000, 1, 39],
            [10000, 16000, 1, 80],
        ] {
            // SAFETY: the C decoder only reads four i32 fields and writes the supplied handle.
            assert_eq!(
                unsafe { even_lc3_open(&Config { i, s, c, b }, &mut handle) },
                3
            );
            assert_eq!(handle, 0);
        }
        // SAFETY: the C functions validate integer handles before accessing the slot.
        unsafe {
            assert_eq!(even_lc3_reset(0), 1);
            assert_eq!(even_lc3_close(0), 1);
            assert_eq!(even_open(&mut handle), 0);
            assert_ne!(handle, 0);
            assert_eq!(even_lc3_close(handle), 0);
            assert_eq!(even_lc3_reset(handle), 2);
            assert_eq!(even_lc3_close(handle), 2);
            let mut pcm = [0; 1600];
            let mut status = [0; 5];
            let data = [0u8; 204];
            assert_eq!(
                even_decode(
                    handle,
                    data.as_ptr(),
                    data.len(),
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    status.as_mut_ptr(),
                    status.len()
                ),
                2
            );
            assert_eq!(
                even_decode(
                    handle,
                    data.as_ptr(),
                    data.len(),
                    pcm.as_mut_ptr(),
                    320,
                    status.as_mut_ptr(),
                    status.len()
                ),
                4
            );
        }
    }
    #[test]
    fn original_plc_and_frame_digests() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/expected-decode.json")).unwrap();
        let plc = &golden["plc"];
        for field in ["streamBase64", "packetBase64"] {
            let bytes = STANDARD.decode(plc[field].as_str().unwrap()).unwrap();
            let mut decoder = Decoder::new().unwrap();
            for n in [0, 199, 203, 206, 1000] {
                assert!(matches!(decoder.decode(&vec![0; n]), Err(4)))
            }
            let p = decoder.decode(&bytes).unwrap();
            assert_eq!(p.status, [1; 5]);
            assert_eq!(p.pcm.len(), 1600);
            assert_eq!(
                Sha256::digest(&p.pcm)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
                plc["pcmSha256"]
            );
            for (i, frame) in p.pcm.as_chunks::<320>().0.iter().enumerate() {
                assert_eq!(
                    Sha256::digest(frame)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>(),
                    plc["perFrameSha256"][i]
                )
            }
        }
    }
    #[test]
    fn strict_fixture_base64() {
        for len in 0..=10 {
            let data: Vec<u8> = (0..len).map(|i| (37 * i + len) as u8).collect();
            assert_eq!(STANDARD.decode(STANDARD.encode(&data)).unwrap(), data);
        }
        assert_eq!(STANDARD.encode([0, 1, 2, 3]), "AAECAw==");
        assert_eq!(STANDARD.decode("AAECAw==").unwrap(), [0, 1, 2, 3]);
        for s in ["A", "AA=A", "====", "A===", "!!!!", "AAECAw="] {
            assert!(STANDARD.decode(s).is_err())
        }
    }
}
