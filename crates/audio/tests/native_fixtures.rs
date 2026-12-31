#![cfg(unix)]

use base64::{Engine, engine::general_purpose::STANDARD};
use g2_audio::{AudioError, Lc3Decoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const PACKET_204: &str = "valid-packet-204.json";
const PACKET_205: &str = "valid-packet-205.json";
const EXPECTED: &str = "expected-decode.json";

struct WorkDir(PathBuf);

impl WorkDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = env::temp_dir().join(format!(
                "even-lc3-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create {}: {e}", path.display()),
            }
        }
    }

    fn compile(&self, source: &str) -> PathBuf {
        let executable = self.0.join("probe");
        run(Command::new("cc")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["-std=c11", "-Icpp", "-Icpp/liblc3", source])
            .arg(Path::new(env!("OUT_DIR")).join("libeven_lc3.a"))
            .args(["-pthread", "-lm", "-o"])
            .arg(&executable));
        executable
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn per_frame_sha256(pcm: &[u8]) -> Vec<String> {
    pcm.as_chunks::<320>()
        .0
        .iter()
        .map(|frame| sha256(frame))
        .collect()
}

fn read_fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn sdk_decoder_reports_packet_fields_and_recovers_after_reset() {
    let expected = read_fixture(EXPECTED);
    let fixture = read_fixture(PACKET_205);
    let raw = STANDARD
        .decode(fixture["packetBase64"].as_str().unwrap())
        .unwrap();
    let decoder = Lc3Decoder::new().unwrap();
    assert!(matches!(
        decoder.decode_packet(raw[..203].to_vec()),
        Err(AudioError::Codec { code: 4 })
    ));
    let decoded = decoder.decode_packet(raw.clone()).unwrap();
    assert_eq!(decoded.raw, raw);
    assert_eq!(decoded.stream, raw[..200]);
    assert_eq!(decoded.metadata, raw[200..]);
    assert_eq!(decoded.sequence, Some(raw[204]));
    assert_eq!(decoded.frame_status, [0; 5]);
    assert_eq!((decoded.ok_frames, decoded.plc_frames), (5, 0));
    assert_eq!(sha256(&decoded.pcm), expected["pcmSha256"]);

    let plc = &expected["plc"];
    let lost = STANDARD
        .decode(plc["packetBase64"].as_str().unwrap())
        .unwrap();
    let concealed = decoder.decode_packet(lost).unwrap();
    assert_eq!(concealed.frame_status, [1; 5]);
    assert_eq!((concealed.ok_frames, concealed.plc_frames), (0, 5));

    decoder.reset().unwrap();
    assert_eq!(decoder.decode(raw).unwrap(), decoded.pcm);
}

fn packet_fixture(stream: &[u8], trailer: &[u8], config: &Value) -> Value {
    let packet = [stream, trailer].concat();
    json!({
        "name": format!("even-lc3-valid-{}", packet.len()),
        "config": config,
        "packetLength": packet.len(),
        "streamLength": stream.len(),
        "metadataLength": trailer.len(),
        "packetBase64": STANDARD.encode(&packet),
        "streamBase64": STANDARD.encode(stream),
        "metadataBase64": STANDARD.encode(trailer),
        "packetSha256": sha256(&packet),
        "streamSha256": sha256(stream),
        "metadataSha256": sha256(trailer),
    })
}

fn regenerate() -> [(&'static str, Value); 3] {
    let work = WorkDir::new();
    run(Command::new(work.compile("tools/lc3_fixture_gen.c")).arg(&work.0));
    let read = |name: &str, bytes| {
        let data = fs::read(work.0.join(name)).unwrap();
        assert_eq!(data.len(), bytes, "{name} length");
        data
    };
    let stream = read("stream.bin", 200);
    let read_pcm = |name| {
        let mut pcm = read(name, 1600);
        for sample in pcm.as_chunks_mut::<2>().0 {
            let bytes = i16::from_ne_bytes(*sample).to_le_bytes();
            *sample = bytes;
        }
        pcm
    };
    let pcm = read_pcm("decoded.pcm");
    let input = read_pcm("input.pcm");
    let plc = read_pcm("plc.pcm");
    let trailer = [0, 1, 2, 3];
    let config = json!({"dtUs": 10000, "srHz": 16000, "channels": 1, "frameBytes": 40});
    let plc_stream = [255; 200];
    let plc_packet = [plc_stream.as_slice(), &trailer].concat();
    let samples = |bytes: &[u8]| {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s))
            .collect::<Vec<_>>()
    };

    [
        (PACKET_204, packet_fixture(&stream, &trailer, &config)),
        (
            PACKET_205,
            packet_fixture(&stream, &[0, 1, 2, 3, 4], &config),
        ),
        (
            EXPECTED,
            json!({
                "generator": "packages/lc3/scripts/generate-fixture.mjs",
                "encoder": "google/liblc3 f9c127fd35975a0494b9e187589501ee984dc4b6 lc3_encode LC3_PCM_FORMAT_S16",
                "config": config,
                "packetLength": 204,
                "streamLength": 200,
                "metadataLength": 4,
                "frameCount": 5,
                "pcmBytes": 1600,
                "sampleCount": 800,
                "pcmSha256": sha256(&pcm),
                "perFrameSha256": per_frame_sha256(&pcm),
                "firstSamples": samples(&pcm[..16]),
                "lastSamples": samples(&pcm[1584..]),
                "encodeStatus": vec![0; 5],
                "decodeStatus": vec![0; 5],
                "inputPcmSha256": sha256(&input),
                "inputPcmBase64": STANDARD.encode(input),
                "plc": {
                    "streamBase64": STANDARD.encode(plc_stream),
                    "packetBase64": STANDARD.encode(&plc_packet),
                    "packetSha256": sha256(&plc_packet),
                    "decodeStatus": vec![1; 5],
                    "pcmBytes": plc.len(),
                    "pcmSha256": sha256(&plc),
                    "perFrameSha256": per_frame_sha256(&plc),
                },
                "note": "LC3 is lossy. This pins deterministic host decoder output for the generated packet, not near-lossless audio.",
            }),
        ),
    ]
}

#[test]
fn native_encoder_reproduces_checked_in_fixture_values() {
    for (name, generated) in regenerate() {
        let pinned = read_fixture(name);
        let pinned_fields = pinned.as_object().unwrap();
        assert_eq!(
            generated.as_object().unwrap().len(),
            pinned_fields.len(),
            "{name} field count"
        );
        for (field, value) in pinned_fields {
            assert!(
                generated.get(field) == Some(value),
                "{name}: {field} differs"
            );
        }
    }
}

#[test]
#[ignore = "writes fixtures to a new directory specified by EVEN_LC3_FIXTURE_OUT"]
fn regenerate_fixture_json() {
    let directory = env::var_os("EVEN_LC3_FIXTURE_OUT")
        .expect("set EVEN_LC3_FIXTURE_OUT to a new output directory");
    let fixtures = regenerate();
    fs::create_dir(&directory).unwrap();
    for (name, contents) in fixtures {
        let path = Path::new(&directory).join(name);
        fs::write(
            path,
            serde_json::to_string_pretty(&contents).unwrap() + "\n",
        )
        .unwrap();
    }
}

fn verify_host_pcm(case: &Value, expected: &Value, name: &str) {
    assert_eq!(case["ok"], true, "{name}: {case}");
    let pcm = case["pcmHex"].as_str().unwrap().as_bytes();
    let pcm: Vec<_> = pcm
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    assert_eq!(pcm.len(), 1600, "{name}: PCM length");
    assert_eq!(sha256(&pcm), expected["pcmSha256"], "{name}: PCM digest");
    assert_eq!(
        json!(per_frame_sha256(&pcm)),
        expected["perFrameSha256"],
        "{name}: per-frame PCM digest"
    );
}

#[test]
fn host_probe_matches_pinned_pcm_and_native_contract() {
    let work = WorkDir::new();
    let mut expected = read_fixture(EXPECTED);
    if env::var("PLANT_FAILURE").as_deref() == Ok("1") {
        expected["pcmSha256"] = json!("f".repeat(64));
    }
    let fixtures = [
        read_fixture(PACKET_204),
        read_fixture(PACKET_205),
        expected["plc"].clone(),
    ];
    let packets = fixtures.map(|f| {
        STANDARD
            .decode(f["packetBase64"].as_str().unwrap())
            .unwrap()
    });
    let output =
        run(Command::new(work.compile("probes/host_probe.c"))
            .args(packets.each_ref().map(|p| hex(p))));
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let probe: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(probe["platform"], "host");

    for (index, name) in ["valid204", "valid205", "plc"].into_iter().enumerate() {
        let actual = &probe[name];
        let plc = name == "plc";
        let golden = if plc { &expected["plc"] } else { &expected };
        verify_host_pcm(actual, golden, name);
        let raw = packets[index].len();
        let status = if plc { "plc" } else { "ok" };
        for (field, value) in [
            ("pcmBytes", json!(1600)),
            ("frames", json!(5)),
            ("okFrames", json!(if plc { 0 } else { 5 })),
            ("plcFrames", json!(if plc { 5 } else { 0 })),
            ("errorFrames", json!(0)),
            ("frameStatus", json!(vec![status; 5])),
            ("rawBytes", json!(raw)),
            ("streamBytes", json!(200)),
            ("metadataBytes", json!(raw - 200)),
            ("boundariesExact", json!(true)),
        ] {
            assert_eq!(actual[field], value, "{name}: {field}");
        }
    }

    let checks = &probe["checks"];
    for key in [
        "resetSameHandle",
        "resetSamePcm",
        "resetSameMetrics",
        "decodeAfterInvalidLengthSamePcm",
        "validAfterPlcOk",
        "resetAfterPlcSamePcm",
        "reopenNewHandle",
        "concurrentSameHandleSamePcm",
        "concurrentDistinctHandlesSamePcm",
    ] {
        assert_eq!(checks[key], true, "{key}");
    }
    for key in [
        "closedDecode",
        "closedReset",
        "closedClose",
        "oldHandleAfterReopen",
    ] {
        assert_eq!(checks[key], "closed_handle", "{key}");
    }
    for key in ["malformedHandleZero", "malformedHandleLarge"] {
        assert_eq!(checks[key], "invalid_handle", "{key}");
    }
    for key in ["dt", "sr", "channels", "frameBytes"] {
        assert_eq!(checks["invalidConfig"][key], "invalid_config", "{key}");
    }
    for key in ["zero", "199", "203", "206", "1000"] {
        assert_eq!(checks["invalidLength"][key], "invalid_length", "{key}");
    }
    assert_eq!(
        checks["handleLimit"],
        json!({"opened": 16, "error": "handle_limit"})
    );
}
