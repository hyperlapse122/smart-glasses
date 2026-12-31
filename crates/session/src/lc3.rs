#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
pub enum AudioError {
    #[error("LC3 decoder error {code}")]
    Codec { code: i32 },
    #[error("decoder unavailable")]
    Unavailable,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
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

impl From<g2_audio::AudioError> for AudioError {
    fn from(error: g2_audio::AudioError) -> Self {
        match error {
            g2_audio::AudioError::Codec { code } => Self::Codec { code },
            g2_audio::AudioError::Unavailable => Self::Unavailable,
        }
    }
}

impl From<g2_audio::MicrophonePacket> for MicrophonePacket {
    fn from(packet: g2_audio::MicrophonePacket) -> Self {
        Self {
            pcm: packet.pcm,
            raw: packet.raw,
            stream: packet.stream,
            ok_frames: packet.ok_frames,
            plc_frames: packet.plc_frames,
            metadata: packet.metadata,
            frame_status: packet.frame_status,
            sequence: packet.sequence,
            dropped: packet.dropped,
            resync: packet.resync,
        }
    }
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct Lc3Decoder(g2_audio::Lc3Decoder);

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl Lc3Decoder {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self(g2_audio::Lc3Decoder::new()?))
    }
    pub fn reset(&self) -> Result<(), AudioError> {
        self.0.reset().map_err(Into::into)
    }
    pub fn decode(&self, frame: Vec<u8>) -> Result<Vec<u8>, AudioError> {
        self.0.decode(frame).map_err(Into::into)
    }
    pub fn decode_packet(&self, frame: Vec<u8>) -> Result<MicrophonePacket, AudioError> {
        Ok(self.0.decode_packet(frame)?.into())
    }
}

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MicrophoneStreamState {
    pub decoder: String,
    pub last_sequence: Option<u8>,
    pub dropped: u64,
    pub resets: u64,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MicrophoneStreamResult {
    pub marker: u8,
    pub sequence: Option<u8>,
    pub resync: bool,
    pub dropped_delta: u8,
    pub metadata: Vec<u8>,
    pub decoded: Option<MicrophonePacket>,
    pub error: Option<String>,
}

/// A single lazily opened decoder. The owned input is copied by UniFFI before
/// the call, and close, reset and packet processing share one lock.
#[derive(Default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct G2MicrophoneStream(g2_audio::G2MicrophoneStream);

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl G2MicrophoneStream {
    #[cfg_attr(feature = "uniffi", uniffi::constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> Result<MicrophoneStreamState, AudioError> {
        let state = self.0.state()?;
        Ok(MicrophoneStreamState {
            decoder: state.decoder,
            last_sequence: state.last_sequence,
            dropped: state.dropped,
            resets: state.resets,
        })
    }

    pub fn reset(&self) -> Result<(), AudioError> {
        self.0.reset().map_err(Into::into)
    }

    pub fn end_session(&self) -> Result<(), AudioError> {
        self.0.end_session().map_err(Into::into)
    }

    pub fn stop(&self) -> Result<(), AudioError> {
        self.0.stop().map_err(Into::into)
    }

    pub fn process_packet(
        &self,
        raw: Vec<u8>,
    ) -> Result<Option<MicrophoneStreamResult>, AudioError> {
        Ok(self
            .0
            .process_packet(raw)?
            .map(|result| MicrophoneStreamResult {
                marker: result.marker,
                sequence: result.sequence,
                resync: result.resync,
                dropped_delta: result.dropped_delta,
                metadata: result.metadata,
                decoded: result.decoded.map(Into::into),
                error: result.error,
            }))
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn native_records_preserve_timing_metadata_and_stream_lifetime() {
        let mic = G2MicrophoneStream::new();
        let mut packet = vec![0xcd; 205];
        packet[204] = 254;
        let first = mic.process_packet(packet.clone()).unwrap().unwrap();
        assert_eq!(first.marker, 0xcd);
        assert_eq!(first.sequence, Some(254));
        assert!(!first.resync);
        assert_eq!(first.metadata, packet[200..]);
        assert_eq!(first.decoded.unwrap().raw, packet);

        let bad = mic.process_packet(vec![0xcc, 1]).unwrap().unwrap();
        assert_eq!(bad.dropped_delta, 2);
        assert_eq!(bad.error.as_deref(), Some("invalid_length"));
        assert!(bad.decoded.is_none());
        packet[204] = 4;
        let gap = mic.process_packet(packet).unwrap().unwrap();
        assert_eq!(gap.dropped_delta, 2);
        assert_eq!(gap.decoded.unwrap().dropped, 2);
        mic.reset().unwrap();
        let state = mic.state().unwrap();
        assert_eq!(state.decoder, "idle");
        assert_eq!((state.last_sequence, state.dropped), (Some(4), 4));
        mic.end_session().unwrap();
        assert_eq!(mic.state().unwrap().last_sequence, None);
        mic.stop().unwrap();
        assert!(mic.process_packet(vec![0; 200]).unwrap().is_none());
        assert_eq!(mic.state().unwrap().decoder, "closed");
    }
}
