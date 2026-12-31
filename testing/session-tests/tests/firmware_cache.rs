use even_protocol::{g2::ota, r1::dfu};
use even_sdk::firmware::cache::{
    Artifact, BytePin, CacheError, FirmwareCache, FirmwareOwnerState, FirmwareTarget, Format,
    OfficialRelease, OwnerError, SourceUrl, Spec, extract_zip_members, verify_g2_bundle,
    verify_r1_package,
};
use even_sdk::{BondState, DeviceRole};
use serde_json::Value;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const ABC: BytePin<'_> = BytePin {
    size: 3,
    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
};
const BUNDLE: Artifact<'_> = Artifact {
    name: "bundle.bin",
    member: "bundle.bin",
    pin: ABC,
};

struct TempRoot(PathBuf);

impl TempRoot {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "even-firmware-cache-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("temporary cache directory: {error}"),
            }
        }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn direct() -> Spec<'static> {
    Spec {
        version: "1.0",
        source_url: SourceUrl::parse("https://firmware.invalid/bundle.bin").unwrap(),
        source: ABC,
        artifacts: &[BUNDLE],
        format: Format::G2Bundle,
    }
}

fn byte_pin<'a>(bytes: &[u8], digest: &'a str) -> BytePin<'a> {
    BytePin {
        size: bytes.len(),
        sha256: digest,
    }
}

#[test]
fn release_metadata_matches_repository_manifests() {
    let manifests = [
        (
            OfficialRelease::G2,
            include_str!("../../board-cache/tests/data/g2-2.5.1.12.metadata.json"),
        ),
        (
            OfficialRelease::R1,
            include_str!("../../board-cache/tests/data/r1-2.5.1.0007.metadata.json"),
        ),
        (
            OfficialRelease::PreviousR1,
            include_str!("../../board-cache/tests/data/r1-2.5.0.0005.metadata.json"),
        ),
    ];
    for (release, metadata) in manifests {
        let metadata: Value = serde_json::from_str(metadata).unwrap();
        let spec = release.spec();
        spec.validate().unwrap();
        assert_eq!(metadata["version"], spec.version);
        assert_eq!(metadata["sourceUrl"], spec.source_url.as_str());
        assert_eq!(metadata["sourceSha256"], spec.source.sha256);
        assert_eq!(metadata["sourceSize"], spec.source.size);
        match release {
            OfficialRelease::G2 => {
                let [bundle] = spec.artifacts else {
                    panic!("one G2 artifact expected")
                };
                assert_eq!(bundle.name, "bundle.bin");
                assert_eq!(bundle.pin, spec.source);
            }
            OfficialRelease::R1 | OfficialRelease::PreviousR1 => {
                assert_eq!(spec.artifacts.len(), 2);
                for (artifact, prefix) in spec.artifacts.iter().zip(["bin", "dat"]) {
                    let app = &metadata["application"];
                    assert_eq!(app[format!("{prefix}File")], artifact.name);
                    assert_eq!(artifact.name, artifact.member);
                    assert_eq!(app[format!("{prefix}Sha256")], artifact.pin.sha256);
                    assert_eq!(app[format!("{prefix}Size")], artifact.pin.size);
                }
            }
        }
    }
}

#[test]
fn spec_rejects_unsafe_paths_bad_sizes_digests_and_duplicate_artifacts() {
    for version in ["../v1", ".", "..", "g2/v1", "g2\\v1", "C:boot", ""] {
        assert!(matches!(
            Spec {
                version,
                ..direct()
            }
            .validate(),
            Err(CacheError::InvalidSpec(_))
        ));
    }
    for input in [
        BytePin { size: 0, ..ABC },
        BytePin {
            sha256: "xyz",
            ..ABC
        },
        BytePin {
            size: isize::MAX as usize,
            ..ABC
        },
    ] {
        let artifacts = [Artifact {
            pin: input,
            ..BUNDLE
        }];
        let spec = Spec {
            source: input,
            artifacts: &artifacts,
            ..direct()
        };
        assert!(matches!(spec.validate(), Err(CacheError::InvalidSpec(_))));
    }
    for name in [
        "../application.bin",
        "/application.bin",
        "application\\bin",
        "C:application.bin",
    ] {
        let artifacts = [Artifact { name, ..BUNDLE }];
        let spec = Spec {
            artifacts: &artifacts,
            format: Format::R1Zip,
            ..direct()
        };
        assert!(matches!(spec.validate(), Err(CacheError::InvalidSpec(_))));
    }
    let duplicate = [BUNDLE, BUNDLE];
    let spec = Spec {
        artifacts: &duplicate,
        format: Format::R1Zip,
        ..direct()
    };
    assert!(matches!(spec.validate(), Err(CacheError::InvalidSpec(_))));
}

#[test]
fn https_metadata_redacts_credentials_query_and_fragment() {
    for raw in [
        "http://firmware.invalid/fw?token=secret",
        "file:///fw",
        "",
        "not a url",
        "https://",
        "https://fw.invalid:ABC/fw",
        "https://fake.invalid\\@real.invalid/fw",
    ] {
        let error = SourceUrl::parse(raw).unwrap_err();
        assert!(matches!(error, CacheError::InvalidUrl));
        assert!(!error.to_string().contains("secret"));
    }
    let raw = "https://user:hunter2@firmware.invalid/path?token=secret#private";
    let url = SourceUrl::parse(raw).unwrap();
    assert_eq!(url.as_str(), raw);
    for displayed in [url.to_string(), format!("{url:?}")] {
        assert_eq!(displayed, "https://firmware.invalid/path");
    }
}

#[test]
fn offline_cache_distinguishes_miss_corruption_and_repair() {
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let spec = direct();
    assert!(matches!(cache.read(&spec, None), Err(CacheError::Miss)));
    assert!(matches!(
        cache.prepare_g2_transfer(None),
        Err(CacheError::Miss)
    ));
    assert!(matches!(
        cache.prepare_r1_transfer(None),
        Err(CacheError::Miss)
    ));

    assert_eq!(
        cache.import(&spec, &b"abc"[..], None).unwrap()["bundle.bin"],
        b"abc"
    );
    assert_eq!(cache.read(&spec, None).unwrap()["bundle.bin"], b"abc");
    let stored = root.0.join("sources/g2/release-1.0");
    fs::write(&stored, b"xyz").unwrap();
    assert!(matches!(cache.read(&spec, None), Err(CacheError::Hash(_))));
    fs::write(&stored, b"x").unwrap();
    assert!(matches!(
        cache.read(&spec, None),
        Err(CacheError::Size { expected: 3, .. })
    ));
    cache.import(&spec, &b"abc"[..], None).unwrap();
    assert_eq!(cache.read(&spec, None).unwrap()["bundle.bin"], b"abc");
    assert_eq!(fs::read_dir(stored.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn reads_legacy_artifacts_by_name_and_rejects_incomplete_versions() {
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let path = root.0.join("g2/1.0");
    fs::create_dir_all(&path).unwrap();
    assert!(matches!(
        cache.read(&direct(), None),
        Err(CacheError::InvalidCache(_))
    ));
    fs::create_dir(path.join("bundle.bin")).unwrap();
    assert!(matches!(
        cache.read(&direct(), None),
        Err(CacheError::InvalidCache(_))
    ));
    fs::remove_dir(path.join("bundle.bin")).unwrap();
    fs::write(path.join("bundle.bin"), b"abc").unwrap();
    assert_eq!(cache.read(&direct(), None).unwrap()["bundle.bin"], b"abc");
    let different_version = Spec {
        version: "1.1",
        ..direct()
    };
    assert!(matches!(
        cache.read(&different_version, None),
        Err(CacheError::Miss)
    ));
}

#[test]
fn failed_and_cancelled_imports_preserve_cached_bytes() {
    struct CancelOnRead<'a>(&'a AtomicBool);
    impl Read for CancelOnRead<'_> {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::Release);
            output[0] = b'a';
            Ok(1)
        }
    }
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("Authorization: Bearer private-token"))
        }
    }
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let spec = direct();
    cache.import(&spec, &b"abc"[..], None).unwrap();
    for bytes in [b"ab".as_slice(), b"abcd"] {
        assert!(matches!(
            cache.import(&spec, bytes, None),
            Err(CacheError::Size { .. })
        ));
    }
    assert!(matches!(
        cache.import(&spec, &b"xyz"[..], None),
        Err(CacheError::Hash(_))
    ));
    let error = cache.import(&spec, Broken, None).unwrap_err();
    assert!(matches!(error, CacheError::SourceIo(io::ErrorKind::Other)));
    assert!(!format!("{error:?} {error}").contains("private-token"));
    let cancel = AtomicBool::new(false);
    assert!(matches!(
        cache.import(&spec, CancelOnRead(&cancel), Some(&cancel)),
        Err(CacheError::Cancelled)
    ));
    assert!(matches!(
        cache.read(&spec, Some(&cancel)),
        Err(CacheError::Cancelled)
    ));
    assert_eq!(cache.read(&spec, None).unwrap()["bundle.bin"], b"abc");
    assert_eq!(fs::read_dir(root.0.join("sources/g2")).unwrap().count(), 1);
    cancel.store(false, Ordering::Release);
    cache.import(&spec, &b"abc"[..], Some(&cancel)).unwrap();
}

#[test]
fn failed_publish_cleans_staging_and_keeps_legacy_cache_readable() {
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let legacy = root.0.join("g2/1.0");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("bundle.bin"), b"abc").unwrap();
    let blocked = root.0.join("sources/g2/release-1.0");
    fs::create_dir_all(&blocked).unwrap();
    assert!(matches!(
        cache.import(&direct(), &b"abc"[..], None),
        Err(CacheError::Io(_))
    ));
    assert_eq!(fs::read_dir(blocked.parent().unwrap()).unwrap().count(), 1);
    fs::remove_dir(blocked).unwrap();
    assert_eq!(cache.read(&direct(), None).unwrap()["bundle.bin"], b"abc");
}

#[test]
fn simultaneous_imports_publish_complete_snapshots() {
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let spec = direct();
    cache.import(&spec, &b"abc"[..], None).unwrap();
    let gate = Barrier::new(3);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                gate.wait();
                for _ in 0..20 {
                    cache.import(&spec, &b"abc"[..], None).unwrap();
                }
            });
        }
        gate.wait();
        for _ in 0..20 {
            assert_eq!(cache.read(&spec, None).unwrap()["bundle.bin"], b"abc");
        }
    });
    assert_eq!(fs::read_dir(root.0.join("sources/g2")).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn cache_rejects_symlinked_version_members_and_output_directories() {
    use std::os::unix::fs::symlink;
    let root = TempRoot::new();
    let outside = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let legacy = root.0.join("g2/1.0");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(outside.0.join("trusted-looking.bin"), b"abc").unwrap();
    symlink(
        outside.0.join("trusted-looking.bin"),
        legacy.join("bundle.bin"),
    )
    .unwrap();
    assert!(matches!(
        cache.read(&direct(), None),
        Err(CacheError::InvalidCache(_))
    ));
    symlink(&outside.0, root.0.join("sources")).unwrap();
    assert!(matches!(
        cache.import(&direct(), &b"abc"[..], None),
        Err(CacheError::InvalidCache(_))
    ));
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 1);
}

fn word(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn short(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

struct ZipEntry<'a> {
    name: &'a str,
    bytes: &'a [u8],
    method: u16,
    flags: u16,
    mode: u16,
}

fn stored<'a>(name: &'a str, bytes: &'a [u8]) -> ZipEntry<'a> {
    ZipEntry {
        name,
        bytes,
        method: 0,
        flags: 0,
        mode: 0o100644,
    }
}

fn zip(entries: &[ZipEntry<'_>], comment: &[u8]) -> (Vec<u8>, usize, usize) {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for entry in entries {
        let compressed = if entry.method == 8 {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(entry.bytes).unwrap();
            encoder.finish().unwrap()
        } else {
            entry.bytes.to_vec()
        };
        let crc = ota::crc32(entry.bytes);
        let position = bytes.len();
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        short(&mut local, 4, 20);
        short(&mut local, 6, entry.flags);
        short(&mut local, 8, entry.method);
        word(&mut local, 14, crc);
        word(&mut local, 18, compressed.len() as u32);
        word(&mut local, 22, entry.bytes.len() as u32);
        short(&mut local, 26, entry.name.len() as u16);
        bytes.extend(local);
        bytes.extend(entry.name.as_bytes());
        bytes.extend(compressed);

        let mut central = [0; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        short(&mut central, 4, 0x0314);
        short(&mut central, 6, 20);
        short(&mut central, 8, entry.flags);
        short(&mut central, 10, entry.method);
        word(&mut central, 16, crc);
        word(
            &mut central,
            20,
            (bytes.len() - position - 30 - entry.name.len()) as u32,
        );
        word(&mut central, 24, entry.bytes.len() as u32);
        short(&mut central, 28, entry.name.len() as u16);
        word(&mut central, 38, (entry.mode as u32) << 16);
        word(&mut central, 42, position as u32);
        directory.extend(central);
        directory.extend(entry.name.as_bytes());
    }
    let start = bytes.len();
    let end = start + directory.len();
    let mut eocd = [0; 22];
    eocd[..4].copy_from_slice(b"PK\x05\x06");
    short(&mut eocd, 8, entries.len() as u16);
    short(&mut eocd, 10, entries.len() as u16);
    word(&mut eocd, 12, directory.len() as u32);
    word(&mut eocd, 16, start as u32);
    short(&mut eocd, 20, comment.len() as u16);
    bytes.extend(directory);
    bytes.extend(eocd);
    bytes.extend(comment);
    (bytes, start, end)
}

const APP: Artifact<'_> = Artifact {
    name: "application.bin",
    member: "application.bin",
    pin: ABC,
};

#[test]
fn zip_extracts_requested_members_only_with_comment_and_trailer() {
    let init = vec![0x41; 22_000];
    let digest = ota::sha256_hex(&init);
    let dat = Artifact {
        name: "application.dat",
        member: "init.dat",
        pin: byte_pin(&init, &digest),
    };
    let entries = [
        ZipEntry {
            mode: 0o040755,
            ..stored("docs/", b"")
        },
        stored("docs/release.txt", b"details"),
        ZipEntry {
            method: 8,
            ..stored(dat.member, &init)
        },
        stored(APP.member, b"abc"),
    ];
    let (mut bytes, _, _) = zip(&entries, b"a ZIP comment");
    bytes.extend_from_slice(b"trailing bytes");
    let files = extract_zip_members(&bytes, &[APP, dat]).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files["application.bin"], b"abc");
    assert_eq!(files["application.dat"], init);
}

#[test]
fn zip_validates_all_entries_even_with_a_forged_count() {
    for name in [
        "../../evil",
        "/evil",
        "C:/evil",
        "foo\\evil",
        "evil\0file",
        "x//y",
        "x/./y",
    ] {
        let entries = [stored(APP.member, b"abc"), stored(name, b"junk")];
        let (mut bytes, _, end) = zip(&entries, b"");
        short(&mut bytes, end + 8, 1);
        short(&mut bytes, end + 10, 1);
        assert!(matches!(
            extract_zip_members(&bytes, &[APP]),
            Err(CacheError::UnsafeZipMember)
        ));
    }
    for mode in [0o120777, 0o010666, 0o060666] {
        let entry = ZipEntry {
            mode,
            ..stored("junk", b"a")
        };
        let (bytes, _, _) = zip(&[stored(APP.member, b"abc"), entry], b"");
        assert!(matches!(
            extract_zip_members(&bytes, &[APP]),
            Err(CacheError::UnsafeZipMember)
        ));
    }
    for flags in [1, 0x40] {
        let entry = ZipEntry {
            flags,
            ..stored("junk", b"a")
        };
        let (bytes, _, _) = zip(&[stored(APP.member, b"abc"), entry], b"");
        assert!(matches!(
            extract_zip_members(&bytes, &[APP]),
            Err(CacheError::EncryptedZipMember)
        ));
    }
    let (mut duplicate, _, end) = zip(
        &[stored(APP.member, b"abc"), stored(APP.member, b"abc")],
        b"",
    );
    short(&mut duplicate, end + 8, 1);
    short(&mut duplicate, end + 10, 1);
    assert!(matches!(
        extract_zip_members(&duplicate, &[APP]),
        Err(CacheError::DuplicateZipMember(_))
    ));

    let (mut bytes, _, end) = zip(&[stored(APP.member, b"abc")], b"");
    short(&mut bytes, end + 8, 2);
    short(&mut bytes, end + 10, 2);
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::InvalidZip(
            "central directory entry count mismatch"
        ))
    ));
}

#[test]
fn zip_rejects_duplicate_missing_and_mismatched_local_headers() {
    let (bytes, _, _) = zip(
        &[stored(APP.member, b"abc"), stored(APP.member, b"abc")],
        b"",
    );
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::DuplicateZipMember(_))
    ));
    let (bytes, _, _) = zip(&[stored("other.bin", b"abc")], b"");
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::MissingZipMember(_))
    ));
    let (mut bytes, _, _) = zip(&[stored(APP.member, b"abc")], b"");
    bytes[30] ^= 1;
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::InvalidZip(
            "local header differs from central directory"
        ))
    ));
}

#[test]
fn zip_checks_method_crc_pin_and_deflate_output_limits() {
    let entry = ZipEntry {
        method: 12,
        ..stored(APP.member, b"abc")
    };
    let (bytes, _, _) = zip(&[entry], b"");
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::UnsupportedZip(_))
    ));
    let (mut bytes, central, _) = zip(&[stored(APP.member, b"abc")], b"");
    word(&mut bytes, central + 16, 0);
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::Crc(_))
    ));
    let (bytes, _, _) = zip(&[stored(APP.member, b"xyz")], b"");
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::Hash(_))
    ));
    let (bytes, _, _) = zip(&[stored(APP.member, b"abcd")], b"");
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::Size { .. })
    ));

    let entry = ZipEntry {
        method: 8,
        ..stored(APP.member, b"abcd")
    };
    let (mut bytes, central, _) = zip(&[entry], b"");
    word(&mut bytes, central + 24, 3);
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::Size { .. })
    ));
    bytes[30 + APP.member.len()..central].fill(0xff);
    assert!(matches!(
        extract_zip_members(&bytes, &[APP]),
        Err(CacheError::InvalidZip(_))
    ));
}

#[test]
fn r1_import_pins_both_archive_and_member_before_replacing_cache() {
    let root = TempRoot::new();
    let cache = FirmwareCache::new(&root.0);
    let (archive, _, _) = zip(&[stored(APP.member, b"abc")], b"");
    let digest = ota::sha256_hex(&archive);
    let spec = Spec {
        format: Format::R1Zip,
        source: byte_pin(&archive, &digest),
        artifacts: &[APP],
        ..direct()
    };
    cache.import(&spec, archive.as_slice(), None).unwrap();
    let (invalid_member, _, _) = zip(&[stored(APP.member, b"xyz")], b"");
    let digest = ota::sha256_hex(&invalid_member);
    assert!(
        matches!(cache.import(&spec, invalid_member.as_slice(), None), Err(CacheError::Hash(name)) if name == "source")
    );
    let replacement = Spec {
        source: byte_pin(&invalid_member, &digest),
        ..spec
    };
    assert!(
        matches!(cache.import(&replacement, invalid_member.as_slice(), None), Err(CacheError::Hash(name)) if name == "application.bin")
    );
    let (unsafe_archive, _, _) = zip(
        &[
            stored(APP.member, b"abc"),
            stored("../../escape", b"unsafe"),
        ],
        b"",
    );
    let digest = ota::sha256_hex(&unsafe_archive);
    let replacement = Spec {
        source: byte_pin(&unsafe_archive, &digest),
        ..spec
    };
    assert!(matches!(
        cache.import(&replacement, unsafe_archive.as_slice(), None),
        Err(CacheError::UnsafeZipMember)
    ));
    assert_eq!(cache.read(&spec, None).unwrap()["application.bin"], b"abc");
    assert_eq!(fs::read_dir(root.0.join("sources/r1")).unwrap().count(), 1);
}

fn inspection_bundle() -> (Vec<u8>, Vec<u8>) {
    let mut app = vec![0; 40];
    word(&mut app, 0, 0x04000028);
    word(&mut app, 16, 0xcb);
    word(&mut app, 20, ota::APOLLO_APPLICATION_BASE);
    word(&mut app, 32, 0x20000000);
    word(&mut app, 36, ota::APOLLO_APPLICATION_BASE + 1);
    let crc = ota::crc32(&app[8..]);
    word(&mut app, 4, crc);

    let mut boot = vec![0; 8];
    word(&mut boot, 0, 0x20000000);
    word(&mut boot, 4, ota::APOLLO_BOOTLOADER_BASE + 1);
    let mut case = vec![0; 40];
    case[..4].copy_from_slice(b"EVEN");
    case[8..12].copy_from_slice(&8u32.to_be_bytes());
    case[12..16].copy_from_slice(&0x01000020u32.to_be_bytes());
    word(&mut case, 32, 0x20000000);
    word(&mut case, 36, 1);
    let mut bundle = vec![0; 64 + 16 * 6];
    bundle[..8].copy_from_slice(b"EVENOTA\0");
    word(&mut bundle, 8, 6);
    bundle[48..61].copy_from_slice(b"s200_v0.0.0.1");
    bundle.extend(ota::EVENOTA_TRAILER);
    for (i, payload) in [vec![0], vec![1], vec![2], case, boot, app.clone()]
        .into_iter()
        .enumerate()
    {
        let offset = bundle.len();
        let crc = ota::crc32c(&payload);
        word(&mut bundle, 64 + 16 * i, i as u32 + 1);
        word(&mut bundle, 68 + 16 * i, offset as u32);
        word(&mut bundle, 72 + 16 * i, (128 + payload.len()) as u32);
        word(&mut bundle, 76 + 16 * i, crc);
        let mut header = [0; 128];
        word(&mut header, 8, payload.len() as u32);
        word(&mut header, 12, crc);
        word(&mut header, 36, ota::EXPECTED_TYPES[i]);
        let name = ota::EXPECTED_COMPONENTS[i].as_bytes();
        header[48..48 + name.len()].copy_from_slice(name);
        bundle.extend(header);
        bundle.extend(payload);
    }
    (bundle, app)
}

#[test]
fn explicit_g2_pins_verify_bundle_and_main_before_inspection() {
    let (bytes, main) = inspection_bundle();
    let bundle_hash = ota::sha256_hex(&bytes);
    let main_hash = ota::sha256_hex(&main);
    let source = byte_pin(&bytes, &bundle_hash);
    let component = byte_pin(&main, &main_hash);
    let bundle = verify_g2_bundle(&bytes, "0.0.0.1", source, component, true).unwrap();
    assert_eq!(bundle.components.len(), 6);
    assert_eq!(bundle.main_component().unwrap().payload, main);

    assert!(matches!(
        verify_g2_bundle(&bytes, "0.0.0.2", source, component, true),
        Err(CacheError::InvalidG2(_))
    ));
    let wrong_hash = BytePin {
        sha256: ABC.sha256,
        ..source
    };
    assert!(
        matches!(verify_g2_bundle(&bytes, "0.0.0.1", wrong_hash, component, true), Err(CacheError::Hash(name)) if name == "G2 bundle")
    );
    let wrong_component = BytePin {
        sha256: ABC.sha256,
        ..component
    };
    assert!(
        matches!(verify_g2_bundle(&bytes, "0.0.0.1", source, wrong_component, true), Err(CacheError::Hash(name)) if name == "G2 main component")
    );

    let mut tampered = bytes;
    *tampered.last_mut().unwrap() ^= 1;
    let digest = ota::sha256_hex(&tampered);
    let tampered_pin = byte_pin(&tampered, &digest);
    let truncated = &tampered[..128];
    let truncated_digest = ota::sha256_hex(truncated);
    assert!(matches!(
        verify_g2_bundle(
            truncated,
            "0.0.0.1",
            byte_pin(truncated, &truncated_digest),
            component,
            true
        ),
        Err(CacheError::InvalidG2(_))
    ));
    assert!(matches!(
        verify_g2_bundle(&tampered, "0.0.0.1", tampered_pin, component, true),
        Err(CacheError::InvalidG2(_))
    ));
    assert!(
        even_sdk::firmware::G2OtaTransfer::from_pinned_bundle(&tampered, ota::VERSION).is_err()
    );
}

#[test]
fn explicit_r1_pins_require_consistent_nordic_hash_and_metadata() {
    let hash = ABC
        .sha256
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .rev()
        .map(|byte| u8::from_str_radix(std::str::from_utf8(byte).unwrap(), 16).unwrap())
        .collect();
    let config = dfu::InitPacketConfig {
        firmware_size: 3,
        fw_hash: Some(hash),
        ..Default::default()
    };
    let verify = |dat: &[u8], image: &[u8], image_pin: BytePin<'_>| {
        let digest = ota::sha256_hex(dat);
        verify_r1_package(dat, image, byte_pin(dat, &digest), image_pin)
    };
    let dat = dfu::build_init_packet(&config);
    let packet = verify(&dat, b"abc", ABC).unwrap();
    assert_eq!(packet.firmware_size, 3);
    assert_eq!(packet.softdevice_firmware_ids, [256]);
    assert_eq!(packet.packet_type, Some(1));
    assert_eq!(packet.signature_type, Some(0));
    assert_eq!(packet.boot_validation_types, [1]);
    assert_eq!(packet.signature.len(), 64);

    let alternate = b"abd";
    let digest = ota::sha256_hex(alternate);
    assert!(
        matches!(verify(&dat, alternate, byte_pin(alternate, &digest)), Err(CacheError::InvalidR1(message)) if message.contains("firmware hash mismatch"))
    );
    assert!(
        matches!(verify(&dat, alternate, ABC), Err(CacheError::Hash(name)) if name == "application.bin")
    );

    for (modified, message) in [
        (
            dfu::InitPacketConfig {
                firmware_size: 4,
                ..config.clone()
            },
            "firmware size mismatch",
        ),
        (
            dfu::InitPacketConfig {
                signature: Some(vec![0; 8]),
                ..config.clone()
            },
            "signature length",
        ),
        (
            dfu::InitPacketConfig {
                hardware_version: 51,
                ..config.clone()
            },
            "hardwareVersion mismatch",
        ),
        (
            dfu::InitPacketConfig {
                application_version: 2,
                ..config.clone()
            },
            "applicationVersion mismatch",
        ),
        (
            dfu::InitPacketConfig {
                fw_hash: Some(vec![0; 31]),
                ..config.clone()
            },
            "expected Nordic SHA-256",
        ),
        (
            dfu::InitPacketConfig {
                hash_type: 2,
                ..config
            },
            "expected Nordic SHA-256",
        ),
    ] {
        let dat = dfu::build_init_packet(&modified);
        assert!(
            matches!(verify(&dat, b"abc", ABC), Err(CacheError::InvalidR1(reason)) if reason.contains(message))
        );
    }
    let digest = ota::sha256_hex(&dat);
    let external_pin = byte_pin(&dat, &digest);
    let mut changed = dat;
    *changed.last_mut().unwrap() ^= 0xff;
    assert!(
        matches!(verify_r1_package(&changed, b"abc", external_pin, ABC), Err(CacheError::Hash(name)) if name == "application.dat")
    );
    for malformed in [
        b"".as_slice(),
        b"\x0a\x05\x01",
        b"\xff\xff\xff",
        b"\x18\x01",
    ] {
        assert!(dfu::parse_init_packet(malformed).is_err());
    }
}

const OWNER: FirmwareOwnerState = FirmwareOwnerState {
    disposed: false,
    g2_busy: false,
    r1_busy: false,
    r1_os_bond: BondState::Bonded,
    renode: true,
};
const LEFT: FirmwareTarget<'_> = FirmwareTarget {
    role: Some(DeviceRole::G2Left),
    device_id: "linked-left",
    address: Some("AB:01"),
};
const RIGHT: FirmwareTarget<'_> = FirmwareTarget {
    role: Some(DeviceRole::G2Right),
    device_id: "scanned-right",
    address: Some("AB:02"),
};

#[test]
fn owner_target_resolution_obeys_address_role_and_link_preference() {
    let linked = [LEFT];
    let scanned = [
        RIGHT,
        FirmwareTarget {
            device_id: "scanned-left",
            address: Some("AB:03"),
            ..LEFT
        },
    ];
    let resolve = |role, address| OWNER.validate_start(role, address, &linked, &scanned);
    assert_eq!(
        resolve(DeviceRole::G2Left, Some(" ab:03 "))
            .unwrap()
            .device_id,
        "scanned-left"
    );
    assert_eq!(
        resolve(DeviceRole::G2Left, None).unwrap().device_id,
        "linked-left"
    );
    assert_eq!(
        resolve(DeviceRole::G2Right, Some(" ")).unwrap().device_id,
        "scanned-right"
    );
    assert_eq!(
        resolve(DeviceRole::G2Right, Some("AB:01")).unwrap_err(),
        OwnerError::WrongDeviceRole
    );
    assert_eq!(
        resolve(DeviceRole::G2Left, Some("AB:04")).unwrap_err(),
        OwnerError::DeviceNotFound
    );
    assert_eq!(
        resolve(DeviceRole::R1, None).unwrap_err(),
        OwnerError::DeviceNotFound
    );
}

#[test]
fn owner_preflight_guards_hardware_bond_busy_and_disposed_sessions() {
    let ring = [FirmwareTarget {
        role: Some(DeviceRole::R1),
        device_id: "r1",
        address: Some("AB:00"),
    }];
    for (owner, role, expected) in [
        (
            FirmwareOwnerState {
                disposed: true,
                ..OWNER
            },
            DeviceRole::G2Left,
            OwnerError::Disposed,
        ),
        (
            FirmwareOwnerState {
                disposed: true,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::Disposed,
        ),
        (
            FirmwareOwnerState {
                renode: false,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::R1ImageUnavailable,
        ),
        (
            FirmwareOwnerState {
                r1_os_bond: BondState::Failed,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::BondFailed,
        ),
        (
            FirmwareOwnerState {
                r1_busy: true,
                ..OWNER
            },
            DeviceRole::R1,
            OwnerError::R1Busy,
        ),
        (
            FirmwareOwnerState {
                g2_busy: true,
                ..OWNER
            },
            DeviceRole::G2Right,
            OwnerError::G2Busy,
        ),
    ] {
        assert_eq!(
            owner
                .validate_start(role, None, &ring, &[RIGHT])
                .unwrap_err(),
            expected
        );
    }
    let ring_occupied = FirmwareOwnerState {
        r1_busy: true,
        ..OWNER
    };
    assert!(
        ring_occupied
            .validate_start(DeviceRole::G2Right, None, &ring, &[RIGHT])
            .is_ok()
    );
    let lenses_occupied = FirmwareOwnerState {
        g2_busy: true,
        ..OWNER
    };
    assert!(
        lenses_occupied
            .validate_start(DeviceRole::R1, None, &ring, &[RIGHT])
            .is_ok()
    );
}

#[test]
#[ignore = "requires an existing local cache with pinned release files"]
fn locally_supplied_releases_pass_transfer_validation_and_reject_mixed_r1_members() {
    let root = std::env::var_os("EVEN_FIRMWARE_CACHE").expect("set EVEN_FIRMWARE_CACHE");
    let cache = FirmwareCache::new(root);
    assert!(cache.prepare_g2_transfer(None).is_ok());
    assert!(cache.prepare_r1_transfer(None).is_ok());

    let current = OfficialRelease::R1.spec();
    let previous = OfficialRelease::PreviousR1.spec();
    let packages = [
        cache.read(&current, None).unwrap(),
        cache.read(&previous, None).unwrap(),
    ];
    for (i, spec) in [current, previous].into_iter().enumerate() {
        let dat = &packages[i]["application.dat"];
        let bin = &packages[i]["application.bin"];
        assert!(
            even_sdk::r1_dfu::R1FirmwareTransfer::new(
                spec.version.into(),
                dat.clone(),
                bin.clone()
            )
            .is_ok()
        );
        assert!(
            even_sdk::r1_dfu::R1FirmwareTransfer::new(
                spec.version.into(),
                packages[1 - i]["application.dat"].clone(),
                bin.clone(),
            )
            .is_err()
        );
    }
}

fn firmware_cache() -> PathBuf {
    std::env::var_os("EVEN_FIRMWARE_CACHE")
        .map(PathBuf::from)
        .expect("set EVEN_FIRMWARE_CACHE")
}

#[test]
#[ignore = "requires both locally supplied official R1 archives"]
fn locally_supplied_r1_archives_roundtrip_through_offline_cache() {
    let source = firmware_cache();
    let temp = TempRoot::new();
    let cache = FirmwareCache::new(&temp.0);
    for release in [OfficialRelease::PreviousR1, OfficialRelease::R1] {
        let spec = release.spec();
        let file = fs::File::open(source.join("r1").join(spec.version).join("source.zip")).unwrap();
        let members = cache.import(&spec, file, None).unwrap();
        assert_eq!(members, cache.read(&spec, None).unwrap());
        assert!(
            even_sdk::r1_dfu::R1FirmwareTransfer::new(
                spec.version.into(),
                members["application.dat"].clone(),
                members["application.bin"].clone(),
            )
            .is_ok()
        );
    }
}

#[test]
fn ota_readback_requires_ready_lens_identity_pair_and_generation() {
    use even_sdk::firmware::cache::{G2VersionReadback, G2VersionVerification};
    use even_sdk::{DiscoveredDevice, LinkPhase, LinkSnapshot};
    let left = DiscoveredDevice {
        role: DeviceRole::G2Left,
        device_id: "left".into(),
        name: "Even G2_S21_L_1111".into(),
        rssi: -30,
    };
    let right = DiscoveredDevice {
        role: DeviceRole::G2Right,
        device_id: "right".into(),
        name: "even g2_s21_r_1111".into(),
        rssi: -30,
    };
    let link = |peer: &DiscoveredDevice, generation| LinkSnapshot {
        role: peer.role,
        device_id: peer.device_id.clone(),
        generation,
        phase: LinkPhase::Ready,
        authenticated: true,
        time_synced: false,
        mtu: 247,
        error: None,
        bond_state: BondState::Skipped,
        bond_detail: None,
    };
    let target_version = "2.5.1.12";
    let sample = G2VersionReadback {
        right: &right,
        generation: 7,
        left_version: Some(" 2.5.1.12 "),
        right_version: Some("2.4.1.4"),
    };
    let previous_link = [link(&left, 4), link(&right, 6)];
    assert_eq!(sample.verify(&left, target_version, &previous_link), None);
    assert_eq!(sample.verify(&right, target_version, &previous_link), None);
    let fresh = [link(&left, 4), link(&right, 7)];
    assert_eq!(
        sample.verify(&left, target_version, &fresh),
        Some(G2VersionVerification::Confirmed(target_version)),
    );
    assert_eq!(
        sample.verify(&right, target_version, &fresh),
        Some(G2VersionVerification::Mismatch("2.4.1.4")),
    );
    let unavailable = G2VersionReadback {
        right_version: None,
        ..sample
    };
    assert_eq!(
        unavailable.verify(&right, target_version, &fresh),
        Some(G2VersionVerification::Unavailable),
    );
    assert_eq!(
        sample.verify(&left, target_version, &[link(&right, 7)]),
        None
    );

    let unrelated = DiscoveredDevice {
        name: "Even G2_S21_R_9999".into(),
        device_id: "other-right".into(),
        ..right.clone()
    };
    let sample = G2VersionReadback {
        right: &unrelated,
        ..sample
    };
    let links = [link(&left, 4), link(&unrelated, 7)];
    assert_eq!(sample.verify(&left, target_version, &links), None);
    assert_eq!(sample.verify(&right, target_version, &links), None);
}

#[test]
fn sdk_request_rejects_wrong_role_unknown_source_and_corrupt_entries() {
    use even_sdk::firmware::request::{FirmwareRequest, FirmwareRequestError::*};
    let temp = TempRoot::new();
    let root = || temp.0.display().to_string();
    for (role, version) in [
        (DeviceRole::G2Left, "2.5.0.0005"),
        (DeviceRole::R1, "2.5.1.12"),
        (DeviceRole::G2Right, "unlisted"),
    ] {
        assert!(matches!(
            FirmwareRequest::new(root(), role, version.into()),
            Err(UnknownRelease)
        ));
    }
    assert!(matches!(
        FirmwareRequest::new("relative".into(), DeviceRole::R1, "2.5.0.0005".into()),
        Err(InvalidDirectory)
    ));
    let request = FirmwareRequest::new(root(), DeviceRole::G2Right, "2.5.1.12".into()).unwrap();
    assert!(
        request
            .source_url()
            .starts_with("https://cdn.evenreal.co/firmware/")
    );
    assert_eq!(request.source_size(), 4_627_169);
    assert_eq!(
        request.source_sha256(),
        even_protocol::g2::ota::BUNDLE_SHA256
    );
    assert!(request.read_cache().unwrap().is_none());
    assert!(matches!(request.read_offline(), Err(OfflineMiss)));
    assert!(matches!(
        request.import_source(vec![0; 8]),
        Err(InvalidData { .. })
    ));
    assert!(request.read_cache().unwrap().is_none());
    let dir = temp.0.join("g2/2.5.1.12");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("bundle.bin"), [0u8; 8]).unwrap();
    assert!(matches!(request.read_cache(), Err(InvalidData { .. })));
    assert!(matches!(request.read_offline(), Err(OfflineInvalid { .. })));
    request.cancel();
    assert!(matches!(request.read_offline(), Err(Cancelled)));
    assert!(matches!(request.import_source(vec![0; 8]), Err(Cancelled)));
    assert!(matches!(request.read_cache(), Err(Cancelled)));
}

#[test]
#[ignore = "requires the pinned G2 2.5.1.12 bundle and the two original R1 ZIPs"]
fn sdk_requests_revalidate_cached_g2_and_r1_without_a_transport() {
    use even_sdk::firmware::request::FirmwareRequest;
    fn completed<F: std::future::Future>(future: F) -> F::Output {
        use std::task::{Context, Poll, Waker};
        let Poll::Ready(value) =
            std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("the loader already completed this request");
        };
        value
    }
    let cache = firmware_cache();
    let temp = TempRoot::new();
    for (role, version) in [
        (DeviceRole::G2Left, "2.5.1.12"),
        (DeviceRole::R1, "2.5.0.0005"),
        (DeviceRole::R1, "2.5.1.0007"),
    ] {
        let request =
            || FirmwareRequest::new(temp.0.display().to_string(), role, version.into()).unwrap();
        let handle = request();
        assert!(handle.read_cache().unwrap().is_none());
        let path = if role == DeviceRole::R1 {
            cache.join("r1").join(version).join("source.zip")
        } else {
            cache.join("g2").join(version).join("bundle.bin")
        };
        let mut bytes = fs::read(path).unwrap();
        assert_eq!(bytes.len() as u64, handle.source_size());
        let a = handle.begin_acquisition();
        let b = request().begin_acquisition();
        let loader = a.take_loader().unwrap();
        assert!(b.take_loader().is_none());
        assert!(!loader.check_cache());
        a.cancel();
        loader.provide(bytes.clone());
        assert!(!completed(loader.await_stop()));
        let shared = completed(b.await_result()).unwrap();
        assert!(!shared.from_cache);
        let cached = request().begin_acquisition();
        assert!(cached.take_loader().unwrap().check_cache());
        let hit = completed(cached.await_result()).unwrap();
        assert!(hit.from_cache);
        assert_eq!(hit.files, shared.files);
        let verified = handle.import_source(bytes.clone()).unwrap();
        assert_eq!(verified, shared.files);
        assert_eq!(verified.version, version);
        let directory = handle.verified_files().unwrap();
        let mut reordered = handle.verified_files().unwrap();
        reordered.files.reverse();
        assert_eq!(handle.prepare_ensured(Ok(reordered)).unwrap(), verified);
        let mut drifted = handle.verified_files().unwrap();
        drifted.version = "9.9.9.9".into();
        let failure = handle.reopen_verified_files(drifted).unwrap_err();
        assert_eq!(failure.code(), "cache_error");
        assert!(failure.to_string().contains(&format!(
            "{} cache holds 9.9.9.9, pinned {version}",
            directory.device
        )));
        if role == DeviceRole::R1 {
            let mut partial = handle.verified_files().unwrap();
            partial.files.retain(|f| f.name != "application.dat");
            let err = handle.reopen_verified_files(partial).unwrap_err();
            assert!(
                err.to_string()
                    .contains(&format!("r1 {version} cache has no application.dat"))
            );
        }
        let mut redirected = handle.verified_files().unwrap();
        redirected.files[0].uri = "file:///unrelated".into();
        assert_eq!(
            handle.reopen_verified_files(redirected).unwrap_err().code(),
            "cache_error"
        );
        assert_eq!(directory.version, version);
        assert!(directory.directory_uri.starts_with("file:///"));
        assert!(directory.directory_uri.ends_with('/'));
        let expected_names = if role == DeviceRole::R1 {
            vec!["application.bin", "application.dat"]
        } else {
            vec!["bundle.bin"]
        };
        assert_eq!(
            directory
                .files
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            expected_names
        );
        let device = if role == DeviceRole::R1 { "r1" } else { "g2" };
        assert_eq!(directory.device, device);
        let on_disk = temp
            .0
            .join("verified")
            .join(device)
            .join(version)
            .join(handle.source_sha256());
        assert_eq!(
            fs::read_dir(&on_disk).unwrap().count(),
            expected_names.len()
        );
        for member in &directory.files {
            assert_eq!(
                member.uri,
                format!("{}{}", directory.directory_uri, member.name)
            );
            let actual = fs::read(on_disk.join(&member.name)).unwrap();
            assert_eq!(member.size, actual.len() as u64);
            assert_eq!(member.sha256, ota::sha256_hex(&actual));
            assert_eq!(
                actual,
                fs::read(cache.join(device).join(version).join(&member.name)).unwrap()
            );
        }
        let first = on_disk.join(expected_names[0]);
        let stale = handle.verified_files().unwrap();
        fs::remove_file(&first).unwrap();
        assert_eq!(
            handle.reopen_verified_files(stale).unwrap_err().code(),
            "cache_error"
        );
        assert!(!first.exists());
        let stale = handle.verified_files().unwrap();
        fs::write(&first, b"truncated").unwrap();
        assert!(handle.reopen_verified_files(stale).is_err());
        assert_eq!(fs::read(&first).unwrap(), b"truncated");
        assert_eq!(handle.verified_files().unwrap(), directory);
        assert_eq!(
            ota::sha256_hex(&fs::read(&first).unwrap()),
            directory.files[0].sha256
        );
        #[cfg(unix)]
        {
            let untouched = temp.0.join("outside.bin");
            fs::write(&untouched, b"unrelated").unwrap();
            fs::remove_file(&first).unwrap();
            std::os::unix::fs::symlink(&untouched, &first).unwrap();
            assert!(handle.verified_files().is_err());
            assert_eq!(fs::read(&untouched).unwrap(), b"unrelated");
            fs::remove_file(&first).unwrap();
            assert_eq!(handle.verified_files().unwrap(), directory);
            assert_eq!(
                ota::sha256_hex(&fs::read(&first).unwrap()),
                directory.files[0].sha256
            );
        }
        assert_eq!(request().read_offline().unwrap(), verified);
        if role == DeviceRole::R1 {
            assert!(verified.bundle.is_empty());
            assert_eq!(
                verified.application,
                fs::read(cache.join("r1").join(version).join("application.bin")).unwrap()
            );
            assert_eq!(
                verified.init_packet,
                fs::read(cache.join("r1").join(version).join("application.dat")).unwrap()
            );
        } else {
            assert!(verified.application.is_empty() && verified.init_packet.is_empty());
            assert_eq!(verified.bundle, bytes);
        }
        bytes[0] ^= 1;
        assert!(handle.import_source(bytes).is_err());
        handle.cancel();
        assert!(handle.read_cache().is_err());
        assert_eq!(request().read_cache().unwrap().as_ref(), Some(&verified));
    }
}
