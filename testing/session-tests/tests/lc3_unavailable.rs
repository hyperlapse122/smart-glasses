//! The codec is linked into the library, so the only way to lose it is to run
//! out of native decoder handles. This file has one test because the handle
//! table belongs to the process.
use even_sdk::even_ai::EvenAiMicrophone;
use g2_audio::codec as even_lc3;

#[test]
fn an_unavailable_decoder_reports_an_error_without_substitute_pcm() {
    let mut held = Vec::new();
    while let Ok(decoder) = even_lc3::Decoder::new() {
        held.push(decoder);
        assert!(held.len() <= 64, "the native handle table has no limit");
    }
    let packet = [0u8; 204];
    let mut microphone = EvenAiMicrophone::default();
    let result = microphone.process_packet(&packet, 1000).unwrap().unwrap();
    assert!(result.decoded.is_none());
    assert_eq!(result.error.as_deref(), Some("handle_limit"));
    let stats = microphone.stats().unwrap();
    assert_eq!(stats["decoder"], "error");
    assert_eq!(stats["pcmBytes"], 0);
    assert_eq!(stats["pcmSha256"], serde_json::Value::Null);
    assert_eq!(stats["waveform"], serde_json::json!([]));

    drop(held);
    let result = microphone.process_packet(&packet, 1010).unwrap().unwrap();
    assert_eq!(result.error, None);
    assert_eq!(result.decoded.unwrap().pcm.len(), 1600);
    assert_eq!(microphone.stats().unwrap()["decoder"], "open");
}
