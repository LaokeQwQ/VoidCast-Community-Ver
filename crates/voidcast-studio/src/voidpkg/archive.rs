//! Strict two-file ZIP32 profile. Check physical records and unique names
//! independently of the ZIP library's indexing policy before opening
//! the archive or allocating a decompressor. Nothing is extracted to disk.
use super::{Error, MANIFEST, MAX_PACKAGE_BYTES, PAYLOAD};
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

type Reader<'a> = ZipArchive<Cursor<&'a [u8]>>;

fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    let (item, tail) = (*bytes).split_at_checked(n).ok_or(Error::Archive)?;
    *bytes = tail;
    Ok(item)
}

// Offsets below are within fixed-size records already checked by take().
fn u16le(header: &[u8], i: usize) -> usize {
    usize::from(u16::from_le_bytes([header[i], header[i + 1]]))
}
fn u32le(header: &[u8], i: usize) -> usize {
    u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]) as usize
}

// Go archive/zip emits an extended mtime for FileHeader.Modified. No alternate
// Unicode names, links, ZIP64 sizes, encryption headers or other extensions.
fn extra(bytes: &[u8]) -> Result<(), Error> {
    match bytes {
        [] | [0x55, 0x54, 5, 0, 1, _, _, _, _] => Ok(()),
        _ => Err(Error::Archive),
    }
}

fn record(dir: &mut &[u8], data: &[u8]) -> Result<(&'static str, usize, usize), Error> {
    let central = take(dir, 46)?;
    if &central[..4] != b"PK\x01\x02" || central[32..36] != [0; 4] {
        return Err(Error::Archive); // no comments or multiple disks
    }
    let name = take(dir, u16le(central, 28))?;
    let entry = match name {
        b"manifest.json" => MANIFEST,
        b"payload.json" => PAYLOAD,
        _ => return Err(Error::Archive),
    };
    extra(take(dir, u16le(central, 30))?)?;
    let flags = u16le(central, 8);
    let method = u16le(central, 10);
    // Only stored or DEFLATE. The only optional flags are UTF-8, data
    // descriptor and the two compression-level bits for DEFLATE.
    let packed = u32le(central, 20);
    let size = u32le(central, 24);
    if !matches!(method, 0 | 8)
        || flags & !0x080e != 0
        || method == 0 && (flags & 6 != 0 || packed != size)
    {
        return Err(Error::Archive);
    }
    let attrs = u32le(central, 38);
    let mode = attrs >> 16;
    if attrs & 0x418 != 0 || !matches!(mode & 0o170000, 0 | 0o100000) || mode & 0o7111 != 0 {
        return Err(Error::Archive); // DOS directory/volume/reparse, Unix special or executable
    }
    let start = u32le(central, 42);
    let mut rest = data.get(start..).ok_or(Error::Archive)?;
    let local = take(&mut rest, 30)?;
    if &local[..4] != b"PK\x03\x04"
        || local[4..14] != central[6..16]
        || take(&mut rest, u16le(local, 26))? != name
    {
        return Err(Error::Archive);
    }
    extra(take(&mut rest, u16le(local, 28))?)?;
    take(&mut rest, packed)?;
    let values = &central[16..28]; // CRC-32, packed and uncompressed lengths
    if flags & 8 != 0 {
        // Streaming writers, notably Go archive/zip, append 32-bit data
        // descriptors. Neither declared lengths nor the checksum may diverge.
        if local[14..26] != [0; 12] && &local[14..26] != values {
            return Err(Error::Archive);
        }
        if !rest.starts_with(values) {
            rest = rest.strip_prefix(b"PK\x07\x08").ok_or(Error::Archive)?;
        }
        if take(&mut rest, 12)? != values {
            return Err(Error::Archive);
        }
    } else if &local[14..26] != values {
        return Err(Error::Archive);
    }
    Ok((entry, start, data.len() - rest.len()))
}

pub(super) fn open(bytes: &[u8]) -> Result<Reader<'_>, Error> {
    if bytes.len() > MAX_PACKAGE_BYTES {
        return Err(Error::Limit);
    }
    let (body, end) = bytes.split_at(bytes.len().checked_sub(22).ok_or(Error::Archive)?);
    if &end[..12] != b"PK\x05\x06\0\0\0\0\x02\0\x02\0" || end[20..] != [0; 2] {
        return Err(Error::Archive);
    }
    let (data, mut dir) = body
        .split_at_checked(u32le(end, 16))
        .ok_or(Error::Archive)?;
    if dir.len() != u32le(end, 12) {
        return Err(Error::Archive);
    }
    let mut a = record(&mut dir, data)?;
    let mut b = record(&mut dir, data)?;
    if a.1 > b.1 {
        std::mem::swap(&mut a, &mut b);
    }
    if !dir.is_empty() || a.0 == b.0 || a.1 != 0 || a.2 != b.1 || b.2 != data.len() {
        return Err(Error::Archive); // no gaps, overlaps, hidden records or preambles
    }
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Error::Archive)?;
    if zip.len() != 2 || zip.offset() != 0 || zip.central_directory_start() != data.len() as u64 {
        return Err(Error::Archive);
    }
    Ok(zip)
}

pub(super) fn read(zip: &mut Reader<'_>, name: &str, limit: usize) -> Result<Vec<u8>, Error> {
    let file = zip.by_name(name).map_err(|_| Error::Archive)?;
    if file.name_raw() != name.as_bytes() || !file.is_file() || file.encrypted() {
        return Err(Error::Archive);
    }
    let declared = file.size();
    if declared > limit as u64 {
        return Err(Error::Limit);
    }
    let mut output = Vec::with_capacity(declared as usize);
    // Read one beyond the declaration to force EOF/CRC validation and catch a
    // DEFLATE stream that expands past its advertised size.
    file.take(declared + 1)
        .read_to_end(&mut output)
        .map_err(|_| Error::Archive)?;
    if output.len() as u64 != declared {
        return Err(Error::Archive);
    }
    Ok(output)
}

pub(super) fn write(manifest: &[u8], payload: &[u8]) -> Result<Vec<u8>, Error> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    for (name, bytes) in [(MANIFEST, manifest), (PAYLOAD, payload)] {
        writer
            .start_file(name, options)
            .map_err(|_| Error::Archive)?;
        writer.write_all(bytes).map_err(|_| Error::Archive)?;
    }
    Ok(writer.finish().map_err(|_| Error::Archive)?.into_inner())
}
