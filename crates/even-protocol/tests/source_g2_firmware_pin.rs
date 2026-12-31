use even_protocol::g2::ota::*;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn read(root: &Path, version: &str) -> Result<Vec<u8>, String> {
    let path = root.join("g2").join(version).join("bundle.bin");
    fs::read(&path).map_err(|err|format!("Required external G2 firmware fixture is missing at {}. Set EVEN_FIRMWARE_CACHE or supply the official {version} bundle. {err}",path.display()))
}
#[test]
fn missing_bundle_reports_version_and_root() {
    let root = env::temp_dir().join(format!("even-unavailable-{}-fixture", std::process::id()));
    assert!(!root.exists());
    let error = read(&root, VERSION).unwrap_err();
    assert!(
        error.contains("EVEN_FIRMWARE_CACHE")
            && error.contains("g2/2.5.1.12/bundle.bin")
            && error.contains("Required external G2 firmware fixture is missing")
    );
}
fn root() -> PathBuf {
    env::var_os("EVEN_FIRMWARE_CACHE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap()).join(".cache/odd-realities/firmware")
        })
}
#[test]
#[ignore = "requires separately supplied G2 2.5.1.12"]
fn latest_release_and_modified_component() {
    let mut b = parse_bundle_typed(&read(&root(), VERSION).unwrap()).unwrap();
    assert_eq!(b.version, "2.5.1.12");
    assert_eq!(b.sha256, BUNDLE_SHA256);
    assert_eq!(b.components.len(), 6);
    for (idx, c) in b.components.iter().enumerate() {
        assert_eq!(c.type_id, EXPECTED_TYPES[idx]);
        assert_eq!(c.name, EXPECTED_COMPONENTS[idx]);
    }
    let main = &b.components[5];
    assert_eq!(main.payload.len(), MAIN_SIZE);
    assert_eq!(sha256_hex(&main.payload), MAIN_SHA256);
    let info = main.main.as_ref().unwrap();
    assert_eq!(
        (info.flags, info.run_base, info.crc32),
        (4, 0x00438000, 0x6a4747a2)
    );
    assert!(b.case_image_size.unwrap() > 0);
    assert_pinned_latest(&b).unwrap();
    b.components[0].payload[0] ^= 1;
    assert!(assert_pinned_latest(&b).is_err());
}
#[test]
#[ignore = "requires separately supplied G2 2.5.0.14"]
fn explicit_previous_pin_and_immutable_source() {
    let mut b = parse_bundle_typed(&read(&root(), PREVIOUS_VERSION).unwrap()).unwrap();
    assert_pinned(&b, "2.5.0.14").unwrap();
    assert!(assert_pinned_latest(&b).is_err());
    b.bytes[0] = 0;
    assert!(assert_pinned(&b, "2.5.0.14").is_err());
}
#[test]
#[ignore = "requires separately supplied G2 2.5.1.12"]
fn detects_corrupt_codec_payload() {
    let mut data = read(&root(), VERSION).unwrap();
    data[0x140] ^= 1;
    assert!(
        parse_bundle_typed(&data)
            .unwrap_err()
            .to_string()
            .contains("CRC-32C")
    );
}
