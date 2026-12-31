use super::{Artifact, Artifacts, CacheError, Result, spec};
use even_protocol::g2::ota::crc32;
use flate2::{Decompress, FlushDecompress, Status};
use std::collections::BTreeMap;
use std::str;

const END: &[u8] = b"PK\x05\x06";
const CENTRAL: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";

struct Entry<'a> {
    name: &'a str,
    method: u16,
    crc: u32,
    size: usize,
    compressed_size: usize,
    local_offset: usize,
}

fn slice(bytes: &[u8], offset: usize, size: usize) -> Result<&[u8]> {
    offset
        .checked_add(size)
        .and_then(|end| bytes.get(offset..end))
        .ok_or(CacheError::InvalidZip("truncated record"))
}

// All offsets passed to these readers are in a fixed-size header.
fn u16_at(header: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([header[offset], header[offset + 1]])
}

fn u32_at(header: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        header[offset],
        header[offset + 1],
        header[offset + 2],
        header[offset + 3],
    ])
}

fn directory(bytes: &[u8]) -> Result<(usize, &[u8], usize)> {
    const HEADER_SIZE: usize = 22;
    let last = bytes
        .len()
        .checked_sub(HEADER_SIZE)
        .ok_or(CacheError::InvalidZip("missing end of central directory"))?;
    let first = last.saturating_sub(u16::MAX as usize);
    for offset in (first..=last).rev() {
        let header = &bytes[offset..offset + HEADER_SIZE];
        if !header.starts_with(END) || u16_at(header, 20) as usize > last - offset {
            continue;
        }
        let count = u16_at(header, 10);
        let size = u32_at(header, 12);
        let start = u32_at(header, 16);
        if u16_at(header, 4) != 0 || u16_at(header, 6) != 0 || u16_at(header, 8) != count {
            return Err(CacheError::UnsupportedZip("multi-disk archive"));
        }
        if count == u16::MAX || size == u32::MAX || start == u32::MAX {
            return Err(CacheError::UnsupportedZip("ZIP64 archive"));
        }
        let start = start as usize;
        return Ok((
            start,
            slice(&bytes[..offset], start, size as usize)?,
            count as usize,
        ));
    }
    Err(CacheError::InvalidZip("missing end of central directory"))
}

fn reject_encrypted(flags: u16) -> Result<()> {
    if flags & 0x41 != 0 {
        return Err(CacheError::EncryptedZipMember);
    }
    Ok(())
}

fn central_entry(bytes: &[u8]) -> Result<(Entry<'_>, bool, &[u8])> {
    let header = slice(bytes, 0, 46)?;
    if !header.starts_with(CENTRAL) {
        return Err(CacheError::InvalidZip("bad central directory signature"));
    }
    let name_len = u16_at(header, 28) as usize;
    let name =
        str::from_utf8(slice(bytes, 46, name_len)?).map_err(|_| CacheError::UnsafeZipMember)?;
    // Inspect every central entry before inflating any member, including
    // directories and entries the caller did not request.
    let path = name.strip_suffix('/').unwrap_or(name);
    let kind = (u32_at(header, 38) >> 16) & 0o170000;
    if path.contains(['\\', '\0', ':'])
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !matches!(kind, 0 | 0o100000 | 0o040000)
    {
        return Err(CacheError::UnsafeZipMember);
    }
    reject_encrypted(u16_at(header, 8))?;
    if u16_at(header, 34) != 0 {
        return Err(CacheError::UnsupportedZip("multi-disk archive"));
    }
    let compressed_size = u32_at(header, 20);
    let size = u32_at(header, 24);
    let local_offset = u32_at(header, 42);
    if [compressed_size, size, local_offset].contains(&u32::MAX) {
        return Err(CacheError::UnsupportedZip("ZIP64 archive"));
    }
    let entry = Entry {
        name,
        method: u16_at(header, 10),
        crc: u32_at(header, 16),
        compressed_size: compressed_size as usize,
        size: size as usize,
        local_offset: local_offset as usize,
    };
    let end = 46 + name_len + u16_at(header, 30) as usize + u16_at(header, 32) as usize;
    let remaining = bytes
        .get(end..)
        .ok_or(CacheError::InvalidZip("truncated central entry"))?;
    Ok((entry, name.ends_with('/') || kind == 0o040000, remaining))
}

fn extract(bytes: &[u8], entry: Entry<'_>, request: &Artifact<'_>) -> Result<Vec<u8>> {
    let local = bytes
        .get(entry.local_offset..)
        .ok_or(CacheError::InvalidZip("local header outside entry data"))?;
    let header = slice(local, 0, 30)?;
    if !header.starts_with(LOCAL) {
        return Err(CacheError::InvalidZip("bad local header signature"));
    }
    reject_encrypted(u16_at(header, 6))?;
    let name_len = u16_at(header, 26) as usize;
    if u16_at(header, 8) != entry.method || slice(local, 30, name_len)? != entry.name.as_bytes() {
        return Err(CacheError::InvalidZip(
            "local header differs from central directory",
        ));
    }
    let start = 30 + name_len + u16_at(header, 28) as usize;
    let compressed = slice(local, start, entry.compressed_size)?;
    let expected = request.pin.size;
    let size_error = || CacheError::Size {
        name: request.name.into(),
        expected,
    };
    if entry.size != expected {
        return Err(size_error());
    }
    let output = match entry.method {
        0 if compressed.len() == entry.size => compressed.to_vec(),
        0 => return Err(CacheError::InvalidZip("stored member size mismatch")),
        8 => inflate(compressed, expected, size_error)?,
        _ => return Err(CacheError::UnsupportedZip("compression method")),
    };
    if output.len() != expected {
        return Err(size_error());
    }
    if crc32(&output) != entry.crc {
        return Err(CacheError::Crc(request.name.into()));
    }
    request.pin.verify(&output, request.name)?;
    Ok(output)
}

fn inflate(input: &[u8], expected: usize, size_error: impl Fn() -> CacheError) -> Result<Vec<u8>> {
    let mut decoder = Decompress::new(false);
    let mut output = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let start = decoder.total_in() as usize;
        let limit = chunk.len().min(expected - output.len() + 1);
        let status = decoder
            .decompress(&input[start..], &mut chunk[..limit], FlushDecompress::None)
            .map_err(|_| CacheError::InvalidZip("invalid DEFLATE stream"))?;
        let total = decoder.total_out() as usize;
        if total > expected {
            return Err(size_error());
        }
        let count = total - output.len();
        output.extend_from_slice(&chunk[..count]);
        if status == Status::StreamEnd && decoder.total_in() as usize == input.len() {
            return Ok(output);
        }
        if status == Status::StreamEnd || (count == 0 && decoder.total_in() as usize == start) {
            return Err(CacheError::InvalidZip("invalid DEFLATE stream length"));
        }
    }
}

/// Extract only pinned ZIP members into memory. Every central directory path
/// is validated before decoding, regardless of whether it was requested.
pub fn extract_zip_members(bytes: &[u8], requests: &[Artifact<'_>]) -> Result<Artifacts> {
    spec::validate_artifacts(requests)?;
    let (directory_start, mut central, declared_count) = directory(bytes)?;
    let mut entries = BTreeMap::new();
    let mut count = 0;
    while !central.is_empty() {
        let (entry, is_directory, remaining) = central_entry(central)?;
        count += 1;
        central = remaining;
        if !is_directory && requests.iter().any(|request| request.member == entry.name) {
            let name = entry.name;
            if entries.insert(name, entry).is_some() {
                return Err(CacheError::DuplicateZipMember(name.into()));
            }
        }
    }
    if count != declared_count {
        return Err(CacheError::InvalidZip(
            "central directory entry count mismatch",
        ));
    }
    let mut artifacts = BTreeMap::new();
    for request in requests {
        let entry = entries
            .remove(request.member)
            .ok_or_else(|| CacheError::MissingZipMember(request.member.into()))?;
        let output = extract(&bytes[..directory_start], entry, request)?;
        artifacts.insert(request.name.into(), output);
    }
    Ok(artifacts)
}
