use crate::lc3::{AudioError, G2MicrophoneStream, MicrophoneStreamResult};
use even_protocol::{bytes::sha256_hex, mobile::encode_hex};
use serde_json::{Value, json};
use std::{collections::VecDeque, fmt};

/// Retains a bounded window of native LC3 output and the source packets.
pub struct EvenAiMicrophone {
    decoder: G2MicrophoneStream,
    capacity: usize,
    raw_capacity: usize,
    pcm: VecDeque<u8>,
    raw: VecDeque<Value>,
    packets: u64,
    bytes: u64,
    pcm_bytes: u64,
    frames: u64,
    last: Value,
    packet_pcm: Value,
    error: Option<String>,
}

impl Default for EvenAiMicrophone {
    fn default() -> Self {
        Self::new(256 * 1024, 64)
    }
}

impl fmt::Debug for EvenAiMicrophone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EvenAiMicrophone")
            .field("packets", &self.packets)
            .field("bytes", &self.bytes)
            .field("pcm_bytes", &self.pcm_bytes)
            .finish_non_exhaustive()
    }
}

impl EvenAiMicrophone {
    pub fn new(pcm_capacity: usize, raw_capacity: usize) -> Self {
        Self {
            decoder: G2MicrophoneStream::new(),
            capacity: pcm_capacity & !1,
            raw_capacity,
            pcm: VecDeque::new(),
            raw: VecDeque::new(),
            packets: 0,
            bytes: 0,
            pcm_bytes: 0,
            frames: 0,
            last: Value::Null,
            packet_pcm: Value::Null,
            error: None,
        }
    }

    pub fn process_packet(
        &mut self,
        raw: &[u8],
        now: i64,
    ) -> Result<Option<MicrophoneStreamResult>, AudioError> {
        let Some(result) = self.decoder.process_packet(raw.to_vec())? else {
            return Ok(None);
        };
        self.packets += 1;
        self.bytes += raw.len() as u64;
        let metadata_hex = encode_hex(&result.metadata, "");
        self.last = json!({
            "lastAtMs": now, "lastMarker": result.marker, "lastPacketLength": raw.len(),
            "lastRawHex": encode_hex(&raw[..raw.len().min(24)], ""),
            "metadataLength": result.metadata.len(), "metadataHex": metadata_hex
        });
        self.error = result.error.clone();
        self.packet_pcm = Value::Null;
        if let Some(decoded) = &result.decoded {
            let pcm = &decoded.pcm;
            self.pcm_bytes += pcm.len() as u64;
            self.frames += u64::from(decoded.ok_frames) + u64::from(decoded.plc_frames);
            let keep = pcm.len().min(self.capacity);
            self.pcm
                .drain(..(self.pcm.len() + keep).saturating_sub(self.capacity));
            self.pcm.extend(&pcm[pcm.len() - keep..]);
            self.packet_pcm = json!({
                "hex": encode_hex(&pcm[..pcm.len().min(32)], ""),
                "sha256": sha256_hex(pcm),
                "waveform": pcm_waveform(pcm, 32)
            });
        }
        if self.raw_capacity > 0 {
            if self.raw.len() == self.raw_capacity {
                self.raw.pop_front();
            }
            self.raw.push_back(json!({
                "marker": result.marker, "seq": result.sequence, "length": raw.len(),
                "metadataLength": result.metadata.len(), "metadataHex": metadata_hex,
                "metadata": result.metadata, "data": raw, "receivedAtMs": now,
                "frameStatus": result.decoded.as_ref().map(|packet| &packet.frame_status)
            }));
        }
        Ok(Some(result))
    }

    #[cfg(test)]
    pub(crate) fn fail_next_decode(&self, code: i32) {
        self.decoder.fail_next_decode(code);
    }

    pub fn stats(&self) -> Result<Value, AudioError> {
        let state = self.decoder.state()?;
        Ok(json!({
            "packets": self.packets, "bytes": self.bytes,
            "lastSeq": state.last_sequence, "dropped": state.dropped, "resets": state.resets,
            "decoder": state.decoder, "pcmBytes": self.pcm_bytes, "pcmFrames": self.frames,
            "pcmRingBytes": self.pcm.len(), "pcmError": self.error,
            "pcmLastHex": self.packet_pcm["hex"].as_str().unwrap_or(""),
            "pcmSha256": self.packet_pcm["sha256"],
            "waveform": self.packet_pcm["waveform"].as_array().map(Vec::as_slice).unwrap_or_default(),
            "lastAtMs": self.last["lastAtMs"], "lastMarker": self.last["lastMarker"],
            "lastPacketLength": self.last["lastPacketLength"],
            "lastRawHex": self.last["lastRawHex"].as_str().unwrap_or(""),
            "metadataLength": self.last["metadataLength"],
            "metadataHex": self.last["metadataHex"].as_str().unwrap_or("")
        }))
    }

    pub fn snapshot(&self) -> Result<Value, AudioError> {
        let pcm: Vec<_> = self.pcm.iter().copied().collect();
        let hash = (!pcm.is_empty()).then(|| sha256_hex(&pcm));
        Ok(json!({
            "pcm": pcm, "pcmSha256": hash, "rawPackets": self.raw, "stats": self.stats()?
        }))
    }

    pub fn reset(&mut self) -> Result<(), AudioError> {
        self.decoder.reset()?;
        self.pcm.clear();
        self.raw.clear();
        self.pcm_bytes = 0;
        self.frames = 0;
        self.packet_pcm = Value::Null;
        self.error = None;
        Ok(())
    }

    pub fn end_session(&mut self) -> Result<(), AudioError> {
        self.decoder.end_session()
    }

    pub fn close(&mut self) -> Result<(), AudioError> {
        self.decoder.stop()?;
        self.reset()?;
        self.packets = 0;
        self.bytes = 0;
        self.last = Value::Null;
        Ok(())
    }
}

pub fn pcm_waveform(pcm: &[u8], buckets: usize) -> Vec<f64> {
    let (mut samples, _) = pcm.as_chunks::<2>();
    let buckets = buckets.min(samples.len());
    if buckets == 0 {
        return Vec::new();
    }
    let width = samples.len() / buckets;
    let remainder = samples.len() % buckets;
    let mut carry = 0;
    let mut peaks = Vec::with_capacity(buckets);
    for _ in 0..buckets {
        // Distribute partial buckets without multiplying large sample indices.
        carry += remainder;
        let extra = carry >= buckets;
        if extra {
            carry -= buckets;
        }
        let (bucket, rest) = samples.split_at(width + usize::from(extra));
        samples = rest;
        let peak = bucket
            .iter()
            .map(|&bytes| i16::from_le_bytes(bytes).unsigned_abs())
            .max()
            .unwrap_or(0);
        peaks.push((f64::from(peak) * 1000.0 / 32768.0).round() / 1000.0);
    }
    peaks
}
