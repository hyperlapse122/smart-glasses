use even_protocol::{
    crc::crc16_ccitt_false_default,
    g2::{frame as g2, mobile_services, services},
    r1::frame as r1,
};
use serde_json::{Value, json};
use std::{error::Error, hint::black_box, time::Instant};

const MIXED: &str = "안녕하세요 English 日本語 中文 👩🏽‍💻 🇰🇷 e\u{0301}\n";

fn measure(warmups: usize, samples: usize, mut operation: impl FnMut() -> usize) -> Value {
    for _ in 0..warmups {
        black_box(operation());
    }
    let mut durations_ns = Vec::with_capacity(samples);
    let mut bytes = 0;
    for _ in 0..samples {
        let start = Instant::now();
        bytes += black_box(operation());
        durations_ns.push(start.elapsed().as_nanos() as u64);
    }
    assert!(bytes > 0, "empty benchmark workload");
    json!({"durations_ns": durations_ns, "bytes": bytes})
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [warmups, samples] = args.as_slice() else {
        return Err("usage: bench-sdk <warmups> <samples>".into());
    };
    let warmups: usize = warmups.parse()?;
    let samples: usize = samples.parse()?;
    if samples == 0 {
        return Err("samples must be positive".into());
    }

    let message = MIXED.repeat(12);
    let captions = [
        "안녕하세요 Englis".to_owned(),
        MIXED.to_owned(),
        MIXED.repeat(2),
    ];
    // Precomputed with Python binascii.crc_hqx and an initial value of 0xffff.
    let expected_crc = 0x1dfc;
    // Fixed app-variant packet so the measured path only decodes.
    let ring = [
        0x00, 0x43, 0xbd, 0x93, 0xfc, 0x64, 0x01, 0x64, 0x05, 0x00, 0x00, 0x00, 0x06, 0x0d, 0x00,
        0x66, 0x4a, 0x01,
    ];

    let crc16 = measure(warmups, samples, || {
        let payload = black_box(message.as_bytes());
        assert_eq!(crc16_ccitt_false_default(payload), expected_crc);
        payload.len()
    });
    let notification = measure(warmups, samples, || {
        let payload = services::notification_file_json(
            1,
            "org.example",
            MIXED,
            black_box(&message),
            1,
            Some("19700101T000001"),
            "Example",
            MIXED,
            0,
            None,
        );
        let frames = g2::encode_frames(payload.as_bytes(), 4, g2::FLAG_SYNC_BOTH, 247, 2, 1, 2);
        assert!(frames.len() > 1);
        let mut reassembler = g2::G2Reassembler::default();
        let mut complete = frames
            .iter()
            .filter_map(|frame| reassembler.feed(frame, Some(0)));
        let received = complete.next().expect("reassembled notification");
        assert!(complete.next().is_none());
        assert!(received.crc_ok && received.sync_both());
        assert_eq!(received.packet_count, frames.len());
        assert_eq!(received.payload, payload.as_bytes());
        let parsed: Value = serde_json::from_slice(&received.payload).expect("notification JSON");
        assert_eq!(
            parsed["android_notification"]["message"].as_str(),
            Some(message.as_str())
        );
        payload.len()
    });
    let gesture_packet = measure(warmups, samples, || {
        let decoded = r1::decode_frame_struct(black_box(&ring), Some("app"), true, true)
            .expect("R1 gesture frame");
        assert!(decoded.crc16_ok);
        assert_eq!(decoded.serial, 5);
        assert_eq!(decoded.sub, 6);
        assert_eq!(decoded.payload, [1]);
        ring.len()
    });

    let transcribe = measure(warmups, samples, || {
        captions
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let end = index == captions.len() - 1;
                let payload =
                    mobile_services::transcribe_result(index as i32, black_box(text), end, 0, "")
                        .expect("Transcribe encode");
                let result = services::parse_transcribe(&payload);
                assert_eq!(result["result"]["text"].as_str(), Some(text.as_str()));
                assert_eq!(result["result"]["endFlag"].as_i64(), Some(i64::from(end)));
                payload.len()
            })
            .sum()
    });
    let conversate = measure(warmups, samples, || {
        captions
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let end = index == captions.len() - 1;
                let payload = mobile_services::conversate::transcribe_data(
                    index as i64,
                    black_box(text),
                    end,
                );
                let result = services::parse_conversate(&payload);
                assert_eq!(
                    result["transcribe_data"]["transcribeText"].as_str(),
                    Some(text.as_str())
                );
                assert_eq!(
                    result["transcribe_data"]["transcribeEndFlag"].as_i64(),
                    Some(i64::from(end))
                );
                payload.len()
            })
            .sum()
    });

    println!(
        "{}",
        json!({
            "crc16": crc16,
            "notification": notification,
            "gesture_packet": gesture_packet,
            "transcribe": transcribe,
            "conversate": conversate,
        })
    );
    Ok(())
}
