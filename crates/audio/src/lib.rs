//! LC3 decoding and microphone stream state for G2 audio notifications.

pub mod codec;

use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("LC3 decoder error {code}")]
    Codec { code: i32 },
    #[error("decoder unavailable")]
    Unavailable,
}

pub struct MicrophonePacket {
    pub pcm: Vec<u8>,
    pub raw: Vec<u8>,
    pub stream: Vec<u8>,
    pub ok_frames: u8,
    pub plc_frames: u8,
    pub metadata: Vec<u8>,
    pub frame_status: Vec<u8>,
    pub sequence: Option<u8>,
    pub dropped: u8,
    pub resync: bool,
}

pub struct Lc3Decoder(Mutex<codec::Decoder>);

impl Lc3Decoder {
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self(Mutex::new(
            codec::Decoder::new().map_err(|code| AudioError::Codec { code })?,
        )))
    }
    pub fn reset(&self) -> Result<(), AudioError> {
        self.0
            .lock()
            .map_err(|_| AudioError::Unavailable)?
            .reset()
            .map_err(|code| AudioError::Codec { code })
    }
    pub fn decode(&self, frame: Vec<u8>) -> Result<Vec<u8>, AudioError> {
        Ok(self.decode_frame(&frame)?.pcm)
    }
    pub fn decode_packet(&self, frame: Vec<u8>) -> Result<MicrophonePacket, AudioError> {
        Ok(decoded_packet(self.decode_frame(&frame)?, frame))
    }
    fn decode_frame(&self, frame: &[u8]) -> Result<codec::Packet, AudioError> {
        self.0
            .lock()
            .map_err(|_| AudioError::Unavailable)?
            .decode(frame)
            .map_err(|code| AudioError::Codec { code })
    }
}

#[derive(Debug)]
pub struct MicrophoneStreamState {
    pub decoder: String,
    pub last_sequence: Option<u8>,
    pub dropped: u64,
    pub resets: u64,
}

pub struct MicrophoneStreamResult {
    pub marker: u8,
    pub sequence: Option<u8>,
    pub resync: bool,
    pub dropped_delta: u8,
    pub metadata: Vec<u8>,
    pub decoded: Option<MicrophonePacket>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Stream {
    codec: Option<codec::Decoder>,
    sequence: codec::Sequence,
    closed: bool,
    failed: bool,
}

/// A lazily opened decoder. Close, reset and packet processing share one lock.
#[derive(Default)]
pub struct G2MicrophoneStream(Mutex<Stream>);
impl G2MicrophoneStream {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Stream>, AudioError> {
        self.0.lock().map_err(|_| AudioError::Unavailable)
    }
}
impl G2MicrophoneStream {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn state(&self) -> Result<MicrophoneStreamState, AudioError> {
        let s = self.lock()?;
        Ok(MicrophoneStreamState {
            decoder: if s.closed {
                "closed"
            } else if s.failed {
                "error"
            } else if s.codec.is_some() {
                "open"
            } else {
                "idle"
            }
            .into(),
            last_sequence: s.sequence.last,
            dropped: s.sequence.dropped,
            resets: s.sequence.resets,
        })
    }
    pub fn reset(&self) -> Result<(), AudioError> {
        let mut s = self.lock()?;
        s.codec = None;
        s.failed = false;
        Ok(())
    }
    pub fn end_session(&self) -> Result<(), AudioError> {
        let mut s = self.lock()?;
        s.codec = None;
        s.failed = false;
        s.sequence.last = None;
        Ok(())
    }
    pub fn stop(&self) -> Result<(), AudioError> {
        *self.lock()? = Stream {
            closed: true,
            ..Stream::default()
        };
        Ok(())
    }
    pub fn process_packet(
        &self,
        raw: Vec<u8>,
    ) -> Result<Option<MicrophoneStreamResult>, AudioError> {
        self.process_with(raw, codec::Decoder::decode)
    }

    fn process_with(
        &self,
        raw: Vec<u8>,
        decode: impl FnOnce(&mut codec::Decoder, &[u8]) -> Result<codec::Packet, i32>,
    ) -> Result<Option<MicrophoneStreamResult>, AudioError> {
        let mut s = self.lock()?;
        if s.closed || raw.len() < 2 {
            return Ok(None);
        }
        let (sequence, resync, dropped_delta) = s.sequence.observe(&raw);
        let mut result = MicrophoneStreamResult {
            marker: raw[0],
            sequence,
            resync,
            dropped_delta,
            metadata: raw.get(200..).unwrap_or_default().to_vec(),
            decoded: None,
            error: None,
        };
        if !matches!(raw.len(), 200 | 204 | 205) {
            result.error = Some("invalid_length".into());
            return Ok(Some(result));
        }
        if s.codec.is_none() {
            match codec::Decoder::new() {
                Ok(codec) => s.codec = Some(codec),
                Err(code) => {
                    s.failed = true;
                    result.error = Some(error_code(code).into());
                    return Ok(Some(result));
                }
            }
        }
        match decode(s.codec.as_mut().unwrap(), &raw) {
            Ok(packet) => {
                s.failed = false;
                let mut decoded = decoded_packet(packet, raw);
                decoded.dropped = dropped_delta;
                result.decoded = Some(decoded);
            }
            Err(code) => {
                if matches!(code, 1 | 2) {
                    s.codec = None;
                    s.failed = true
                }
                result.error = Some(error_code(code).into())
            }
        }
        Ok(Some(result))
    }
}
fn error_code(code: i32) -> &'static str {
    match code {
        1 => "invalid_handle",
        2 => "closed_handle",
        3 => "invalid_config",
        4 => "invalid_length",
        5 => "invalid_argument",
        6 => "decode_failed",
        7 => "handle_limit",
        8 => "out_of_memory",
        _ => "native_error",
    }
}
fn decoded_packet(p: codec::Packet, raw: Vec<u8>) -> MicrophonePacket {
    MicrophonePacket {
        pcm: p.pcm,
        metadata: raw[200..].to_vec(),
        ok_frames: p.status.iter().filter(|&&s| s == 0).count() as u8,
        plc_frames: p.status.iter().filter(|&&s| s == 1).count() as u8,
        frame_status: p.status.to_vec(),
        sequence: p.sequence,
        dropped: p.dropped,
        resync: p.resync,
        stream: raw[..200].to_vec(),
        raw,
    }
}
#[cfg(test)]
mod stream_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn native_failure_keeps_the_decoder_open_and_the_next_frame_intact() {
        use base64::Engine;
        use sha2::{Digest, Sha256};

        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/valid-packet-204.json")).unwrap();
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/expected-decode.json")).unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(fixture["packetBase64"].as_str().unwrap())
            .unwrap();
        let mic = G2MicrophoneStream::new();
        let failed = mic
            .process_with(raw.clone(), |_, _| Err(6))
            .unwrap()
            .unwrap();
        assert_eq!(failed.error.as_deref(), Some("decode_failed"));
        assert!(failed.decoded.is_none());
        assert_eq!(mic.state().unwrap().decoder, "open");

        let packet = mic.process_packet(raw).unwrap().unwrap().decoded.unwrap();
        assert_eq!(packet.pcm.len(), 1600);
        assert_eq!(
            Sha256::digest(packet.pcm)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            expected["pcmSha256"]
        );
    }

    #[test]
    fn stream_lifecycle_serializes_shared_codec() {
        let mic = Arc::new(G2MicrophoneStream::new());
        assert_eq!(mic.state().unwrap().decoder, "idle");
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let mic = Arc::clone(&mic);
                scope.spawn(move || {
                    let p = mic
                        .process_packet(vec![0; 204])
                        .unwrap()
                        .unwrap()
                        .decoded
                        .unwrap();
                    assert_eq!(p.pcm.len(), 1600);
                    assert_eq!(p.ok_frames + p.plc_frames, 5);
                    assert_eq!(
                        (p.stream.len(), p.raw.len(), p.metadata.len()),
                        (200, 204, 4)
                    );
                });
            }
        });
        assert_eq!(mic.state().unwrap().decoder, "open");
        mic.stop().unwrap();
        mic.stop().unwrap();
        assert!(mic.process_packet(vec![0; 200]).unwrap().is_none());
        assert_eq!(mic.state().unwrap().decoder, "closed");
    }
    #[test]
    fn report_invalid_packets_resync_stale_and_wrap() {
        let mic = G2MicrophoneStream::new();
        let packet = |data| mic.process_packet(data).unwrap().unwrap();
        assert!(mic.process_packet(vec![0]).unwrap().is_none());
        let result = packet(vec![0xcc, 10]);
        assert_eq!(result.sequence, Some(10));
        packet(vec![0xcc, 9]);
        assert_eq!(packet(vec![0xcc, 11]).dropped_delta, 0);
        mic.end_session().unwrap();
        packet(vec![0xcc, 254]);
        let wrap = packet(vec![0xcc, 1]);
        assert_eq!(wrap.dropped_delta, 2);
        assert_eq!(wrap.error.as_deref(), Some("invalid_length"));
        assert!(packet(vec![0xcd, 10]).resync);
        let stats = mic.state().unwrap();
        assert_eq!(
            (stats.dropped, stats.last_sequence, stats.resets),
            (2, Some(10), 1)
        );
        mic.end_session().unwrap();
        assert_eq!(packet(vec![0xcc, 22]).dropped_delta, 0);
        mic.stop().unwrap();
        assert_eq!(mic.state().unwrap().dropped, 0);
    }
    #[test]
    fn left_firmware_trailer_overrides_legacy_marker() {
        let mic = G2MicrophoneStream::new();
        for (n, loss) in [(3, 0), (5, 1)] {
            let mut raw = vec![0; 205];
            raw[0] = 0xcd;
            raw[204] = n;
            let r = mic.process_packet(raw.clone()).unwrap().unwrap();
            assert!(!r.resync);
            assert_eq!(r.sequence, Some(n));
            assert_eq!(r.dropped_delta, loss);
            let p = r.decoded.unwrap();
            assert_eq!(p.raw, raw);
            assert_eq!(p.metadata, raw[200..]);
            assert_eq!(p.stream, raw[..200]);
            assert_eq!(p.pcm.len(), 1600);
        }
    }
}
