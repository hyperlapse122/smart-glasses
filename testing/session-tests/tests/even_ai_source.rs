use base64::{Engine, engine::general_purpose::STANDARD};
use even_protocol::g2::ota::sha256_hex;
use even_sdk::even_ai::{EvenAiMicrophone, pcm_waveform};
use serde_json::{Value, json};

const DECODE: &str = include_str!("../../../crates/audio/fixtures/expected-decode.json");

fn fixture() -> Vec<u8> {
    let data: Value = serde_json::from_str(include_str!(
        "../../../crates/audio/fixtures/valid-packet-204.json"
    ))
    .unwrap();
    STANDARD
        .decode(data["packetBase64"].as_str().unwrap())
        .unwrap()
}

#[test]
fn pcm_only_and_full_decodes_advance_one_sequence_and_reset_together() {
    let decoder = even_sdk::Lc3Decoder::new().unwrap();
    let reference = g2_audio::Lc3Decoder::new().unwrap();
    let mut raw = fixture();
    raw.push(254);
    let first = decoder.decode(raw.clone()).unwrap();
    assert_eq!(first, reference.decode_packet(raw.clone()).unwrap().pcm);
    assert!(matches!(
        decoder.decode(vec![0; 203]),
        Err(even_sdk::AudioError::Codec { code: 4 })
    ));
    raw[204] = 1;
    let packet = decoder.decode_packet(raw.clone()).unwrap();
    assert_eq!(packet.sequence, Some(1));
    assert_eq!(packet.dropped, 2);
    assert_eq!(packet.raw, raw);
    assert_eq!(packet.stream, raw[..200]);
    assert_eq!(packet.metadata, raw[200..]);
    assert_eq!(packet.pcm, reference.decode(raw.clone()).unwrap());
    decoder.reset().unwrap();
    let fresh = decoder.decode_packet(raw).unwrap();
    assert_eq!(fresh.pcm, first);
    assert_eq!(fresh.dropped, 0);
}

#[test]
fn retains_newest_pcm_and_raw_packets_with_independent_codec_hash() {
    let packet = fixture();
    let expected: Value = serde_json::from_str(DECODE).unwrap();
    let mut mic = EvenAiMicrophone::new(1024, 2);
    let result = mic.process_packet(&packet, 1000).unwrap().unwrap();
    let decoded = result.decoded.unwrap();
    let first = mic.snapshot().unwrap();
    assert_eq!(first["stats"]["pcmSha256"], expected["pcmSha256"]);
    assert_eq!(first["stats"]["pcmBytes"], 1600);
    assert_eq!(first["stats"]["pcmFrames"], 5);
    assert_eq!(first["stats"]["pcmRingBytes"], 1024);
    assert_eq!(first["stats"]["metadataLength"], 4);
    assert_eq!(first["stats"]["metadataHex"], "00010203");
    assert_eq!(first["stats"]["waveform"].as_array().unwrap().len(), 32);
    assert_eq!(first["pcm"], json!(&decoded.pcm[576..]));
    assert_eq!(first["pcmSha256"], sha256_hex(&decoded.pcm[576..]));
    assert_eq!(first["rawPackets"][0]["data"], json!(packet));
    assert_eq!(first["rawPackets"][0]["metadata"], json!(&packet[200..]));
    assert_eq!(pcm_waveform(&decoded.pcm, 16).len(), 16);
    assert_eq!(pcm_waveform(&[0, 128, 0, 64], 2), vec![1.0, 0.5]);
    assert!(pcm_waveform(&[], 32).is_empty());

    mic.process_packet(&packet, 1020).unwrap();
    mic.process_packet(&packet, 1040).unwrap();
    let third = mic.snapshot().unwrap();
    assert_eq!(third["rawPackets"].as_array().unwrap().len(), 2);
    assert_eq!(third["rawPackets"][0]["receivedAtMs"], 1020);
    assert_eq!(third["rawPackets"][1]["receivedAtMs"], 1040);
    let stats = &third["stats"];
    assert_eq!(stats["pcmBytes"], 4800);
    assert_eq!(stats["pcmRingBytes"], 1024);
    assert_eq!(stats["pcmFrames"], 15);
    assert_eq!(stats["packets"], 3);
    assert_eq!(stats["bytes"], 612);
    assert_eq!(stats["lastAtMs"], 1040);
}

#[test]
fn waveform_includes_the_last_complete_sample_in_partial_buckets() {
    let pcm = [0, 0, 0, 64, 0, 128, 255];
    assert_eq!(pcm_waveform(&pcm, 2), [0.0, 1.0]);
    assert_eq!(pcm_waveform(&pcm, usize::MAX), [0.0, 0.5, 1.0]);
    assert_eq!(pcm_waveform(&pcm, 1), [1.0]);
    assert!(pcm_waveform(&pcm, 0).is_empty());
    assert!(pcm_waveform(&[255], 1).is_empty());

    for count in 1..32 {
        for buckets in 1..=count {
            for index in 0..count {
                let mut pcm = vec![0; 2 * count];
                pcm[2 * index + 1] = 128;
                let waveform = pcm_waveform(&pcm, buckets);
                assert_eq!(waveform.len(), buckets);
                assert_eq!(waveform.iter().sum::<f64>(), 1.0);
                let bucket = ((index + 1) * buckets - 1) / count;
                assert_eq!(waveform[bucket], 1.0);
            }
        }
    }
}

#[test]
fn malformed_packets_update_sequence_without_reusing_last_packet_pcm() {
    let mut mic = EvenAiMicrophone::default();
    for (index, (marker, sequence, dropped, resets)) in [
        (0xcc, 10, 0, 0),
        (0xcc, 12, 1, 0),
        (0xcd, 40, 1, 1),
        (0xcc, 42, 2, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let result = mic
            .process_packet(&[marker, sequence], 1000 + index as i64 * 10)
            .unwrap()
            .unwrap();
        assert!(result.decoded.is_none());
        let stats = mic.stats().unwrap();
        assert_eq!(stats["lastSeq"], sequence);
        assert_eq!(stats["dropped"], dropped);
        assert_eq!(stats["resets"], resets);
        assert_eq!(stats["packets"], index + 1);
        assert_eq!(stats["pcmError"], "invalid_length");
        assert_eq!(stats["pcmBytes"], 0);
        assert_eq!(stats["pcmSha256"], Value::Null);
        assert_eq!(stats["waveform"], json!([]));
    }
    let packet = fixture();
    mic.process_packet(&packet, 1040).unwrap();
    let expected: Value = serde_json::from_str(DECODE).unwrap();
    let good = mic.stats().unwrap();
    assert_eq!(good["pcmBytes"], 1600);
    assert_eq!(good["pcmSha256"], expected["pcmSha256"]);
    assert_eq!(good["decoder"], "open");
    assert_eq!(good["pcmError"], Value::Null);

    assert!(mic.process_packet(&[1], 1049).unwrap().is_none());
    mic.process_packet(&[1, 2, 3], 1050).unwrap();
    let mut long = packet;
    long.extend([0, 0]);
    mic.process_packet(&long, 1060).unwrap();
    let bad = mic.stats().unwrap();
    assert_eq!(bad["packets"], 7);
    assert_eq!(bad["metadataLength"], 6);
    assert_eq!(bad["pcmBytes"], 1600);
    assert_eq!(bad["pcmRingBytes"], 1600);
    assert_eq!(bad["pcmError"], "invalid_length");
    assert_eq!(bad["pcmLastHex"], "");
    assert_eq!(bad["pcmSha256"], Value::Null);
    assert_eq!(bad["waveform"], json!([]));
}

#[test]
fn session_end_preserves_history_reset_clears_pcm_and_close_is_terminal() {
    let packet = fixture();
    let mut mic = EvenAiMicrophone::default();
    mic.process_packet(&packet, 1000).unwrap();
    mic.reset().unwrap();
    let reset = mic.snapshot().unwrap();
    assert_eq!(reset["stats"]["packets"], 1);
    assert_eq!(reset["stats"]["pcmBytes"], 0);
    assert_eq!(reset["stats"]["pcmRingBytes"], 0);
    assert_eq!(reset["stats"]["pcmSha256"], Value::Null);
    assert_eq!(reset["stats"]["pcmError"], Value::Null);
    assert_eq!(reset["stats"]["decoder"], "idle");
    assert_eq!(reset["pcm"], json!([]));
    assert_eq!(reset["rawPackets"], json!([]));

    mic.process_packet(&packet, 1010).unwrap();
    mic.end_session().unwrap();
    assert_eq!(mic.stats().unwrap()["decoder"], "idle");
    assert_eq!(mic.stats().unwrap()["pcmBytes"], 1600);
    mic.process_packet(&packet, 1020).unwrap();
    assert_eq!(mic.stats().unwrap()["pcmBytes"], 3200);
    mic.close().unwrap();
    let closed = mic.snapshot().unwrap();
    assert_eq!(closed["stats"]["decoder"], "closed");
    assert_eq!(closed["stats"]["packets"], 0);
    assert_eq!(closed["stats"]["pcmBytes"], 0);
    assert_eq!(closed["rawPackets"], json!([]));
    assert!(mic.process_packet(&packet, 1030).unwrap().is_none());
}
