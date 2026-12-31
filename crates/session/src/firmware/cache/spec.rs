use super::{CacheError, Result};
use even_protocol::{g2::ota, r1::dfu};
use std::collections::BTreeSet;
use std::fmt;
use std::net::Ipv6Addr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    G2Bundle,
    R1Zip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BytePin<'a> {
    pub size: usize,
    pub sha256: &'a str,
}

impl BytePin<'_> {
    pub(super) fn validate(self) -> Result<()> {
        if self.size == 0 || self.size >= isize::MAX as usize {
            return Err(CacheError::InvalidSpec(
                "size must be positive and addressable",
            ));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(CacheError::InvalidSpec("expected a SHA-256 hex digest"));
        }
        Ok(())
    }

    pub(super) fn verify(self, bytes: &[u8], name: &str) -> Result<()> {
        self.validate()?;
        if bytes.len() != self.size {
            return Err(CacheError::Size {
                name: name.into(),
                expected: self.size,
            });
        }
        if !ota::sha256_hex(bytes).eq_ignore_ascii_case(self.sha256) {
            return Err(CacheError::Hash(name.into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Artifact<'a> {
    pub name: &'a str,
    pub member: &'a str,
    pub pin: BytePin<'a>,
}

/// HTTPS source metadata. Debug and Display omit user information, query and
/// fragment. The cache uses only the source pin and never opens the URL.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SourceUrl<'a>(&'a str);

impl<'a> SourceUrl<'a> {
    pub fn parse(raw: &'a str) -> Result<Self> {
        let (_, host, _) = url_parts(raw).ok_or(CacheError::InvalidUrl)?;
        if !valid_host(host)
            || raw
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(CacheError::InvalidUrl);
        }
        Ok(Self(raw))
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

impl fmt::Display for SourceUrl<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (scheme, host, suffix) = url_parts(self.0).ok_or(fmt::Error)?;
        let path = suffix.split(['?', '#']).next().unwrap_or_default();
        write!(output, "{scheme}://{host}{path}")
    }
}

impl fmt::Debug for SourceUrl<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, output)
    }
}

fn url_parts(raw: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, suffix) = rest.split_at(authority_end);
    let host = authority.rsplit('@').next()?;
    Some((scheme, host, suffix))
}

fn valid_host(authority: &str) -> bool {
    if let Some(ip) = authority.strip_prefix('[') {
        let Some((address, port)) = ip.split_once(']') else {
            return false;
        };
        return address.parse::<Ipv6Addr>().is_ok()
            && (port.is_empty() || port.strip_prefix(':').is_some_and(valid_port));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    port.is_none_or(valid_port)
        && !host.trim_end_matches('.').is_empty()
        && host
            .strip_suffix('.')
            .unwrap_or(host)
            .split('.')
            .all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            })
}

fn valid_port(port: &str) -> bool {
    port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    pub format: Format,
    pub version: &'a str,
    pub source_url: SourceUrl<'a>,
    pub source: BytePin<'a>,
    pub artifacts: &'a [Artifact<'a>],
}

impl Spec<'_> {
    pub fn device(&self) -> &'static str {
        match self.format {
            Format::G2Bundle => "g2",
            Format::R1Zip => "r1",
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !plain_name(self.version) {
            return Err(CacheError::InvalidSpec(
                "version must be a safe path segment",
            ));
        }
        self.source.validate()?;
        validate_artifacts(self.artifacts)?;
        if self.format == Format::G2Bundle {
            let [artifact] = self.artifacts else {
                return Err(CacheError::InvalidSpec("a G2 bundle requires one artifact"));
            };
            if artifact.name != artifact.member
                || artifact.pin.size != self.source.size
                || !artifact.pin.sha256.eq_ignore_ascii_case(self.source.sha256)
            {
                return Err(CacheError::InvalidSpec("G2 artifact must match the source"));
            }
        }
        Ok(())
    }
}

fn plain_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|suffix| matches!(suffix.as_bytes(), [b'0'..=b'9']))
        })
}

pub(super) fn validate_artifacts(artifacts: &[Artifact<'_>]) -> Result<()> {
    if artifacts.is_empty() {
        return Err(CacheError::InvalidSpec("expected at least one artifact"));
    }
    let mut names = BTreeSet::new();
    let mut members = BTreeSet::new();
    for artifact in artifacts {
        if !plain_name(artifact.name) || !plain_name(artifact.member) {
            return Err(CacheError::InvalidSpec(
                "artifact names and ZIP members must be plain file names",
            ));
        }
        artifact.pin.validate()?;
        if !names.insert(artifact.name.to_ascii_lowercase()) || !members.insert(artifact.member) {
            return Err(CacheError::InvalidSpec(
                "artifact names and ZIP members must be unique",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficialRelease {
    G2,
    R1,
    PreviousR1,
}

const fn pin(size: usize, sha256: &'static str) -> BytePin<'static> {
    BytePin { size, sha256 }
}

const fn artifact(name: &'static str, pin: BytePin<'static>) -> Artifact<'static> {
    Artifact {
        name,
        member: name,
        pin,
    }
}

const G2_PIN: BytePin<'static> = pin(4_627_169, ota::BUNDLE_SHA256);

impl OfficialRelease {
    pub fn spec(self) -> Spec<'static> {
        match self {
            Self::G2 => Spec {
                format: Format::G2Bundle,
                version: ota::VERSION,
                source_url: SourceUrl(
                    "https://cdn.evenreal.co/firmware/c92706d7d1031818933b65b56f67637c.bin",
                ),
                source: G2_PIN,
                artifacts: const { &[artifact("bundle.bin", G2_PIN)] },
            },
            Self::R1 => Spec {
                format: Format::R1Zip,
                version: dfu::CURRENT_FIRMWARE.version,
                source_url: SourceUrl(
                    "https://cdn.evenreal.co/firmware/2101b3849ddc3569e1bc5e23b0d18b77.zip",
                ),
                source: pin(625_483, dfu::CURRENT_FIRMWARE.archive_sha256),
                artifacts: const {
                    &[
                        artifact(
                            "application.bin",
                            pin(
                                dfu::CURRENT_FIRMWARE.application_size,
                                "d3363ee5573ccd69204643229b06c0b6ecf7a0fd55f5dc8f4b2b5e0fc029d43c",
                            ),
                        ),
                        artifact(
                            "application.dat",
                            pin(
                                141,
                                "9dc8c79fdfb6ecd3d1dbad937b72a35f9b13cf60ae527440efe269a264e7eeae",
                            ),
                        ),
                    ]
                },
            },
            Self::PreviousR1 => Spec {
                format: Format::R1Zip,
                version: dfu::PREVIOUS_FIRMWARE.version,
                source_url: SourceUrl(
                    "https://cdn.evenreal.co/firmware/7da23f235eed6782dc4ecb3fc0fbce11.zip",
                ),
                source: pin(619_883, dfu::PREVIOUS_FIRMWARE.archive_sha256),
                artifacts: const {
                    &[
                        artifact(
                            "application.bin",
                            pin(
                                dfu::PREVIOUS_FIRMWARE.application_size,
                                "2cb544e05413dec300f1b6e490af722c7e68c9b308ba085dc6353b1344a7bc1c",
                            ),
                        ),
                        artifact(
                            "application.dat",
                            pin(
                                141,
                                "266029c48a43382f7ccbe3a6ee07683aed2164f3a198ceaa966d96fb0c26a0d1",
                            ),
                        ),
                    ]
                },
            },
        }
    }
}
