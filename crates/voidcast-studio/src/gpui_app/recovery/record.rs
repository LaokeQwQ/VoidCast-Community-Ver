//! One bounded, self-contained generation per file. Version the envelope
//! separately from .voidshow. CRC covers time, title and show bytes.
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 8] = b"VC-RCV\0\x01";
const HEADER: usize = 8 + 8 + 2;
const TRAILER: usize = 4;
const TITLE: usize = 160;
pub(super) const OVERHEAD: usize = HEADER + TITLE + TRAILER;

#[derive(Debug, PartialEq)]
pub(super) struct Record<'a> {
    pub stamp: u64,
    pub title: &'a str,
    pub data: &'a [u8],
    pub crc: u32,
}

pub(super) fn encode(title: &str, data: &[u8]) -> Vec<u8> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    encode_at(title, data, stamp)
}

// Selection hint only: a full record and show validation still precedes display.
pub(super) fn stamp_hint(prefix: &[u8; 16]) -> Option<u64> {
    if !prefix.starts_with(MAGIC) {
        return None;
    }
    Some(u64::from_le_bytes(prefix[8..16].try_into().ok()?))
}

pub(super) fn encode_at(title: &str, data: &[u8], stamp: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(OVERHEAD + data.len());
    let title: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(TITLE / 4)
        .collect();
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&stamp.to_le_bytes());
    bytes.extend_from_slice(&(title.len() as u16).to_le_bytes());
    bytes.extend_from_slice(title.as_bytes());
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(&crc32(&bytes).to_le_bytes());
    bytes
}

pub(super) fn decode(bytes: &[u8]) -> Option<Record<'_>> {
    if bytes.len() <= HEADER + TRAILER || !bytes.starts_with(MAGIC) {
        return None;
    }
    let (body, tail) = bytes.split_at(bytes.len() - TRAILER);
    let crc = u32::from_le_bytes(tail.try_into().ok()?);
    if crc32(body) != crc {
        return None;
    }
    let stamp = u64::from_le_bytes(body[8..16].try_into().ok()?);
    let len = u16::from_le_bytes(body[16..HEADER].try_into().ok()?) as usize;
    if len > TITLE || HEADER + len >= body.len() {
        return None;
    }
    let title = std::str::from_utf8(&body[HEADER..HEADER + len]).ok()?;
    if title.chars().any(char::is_control) {
        return None;
    }
    Some(Record {
        stamp,
        title,
        data: &body[HEADER + len..],
        crc,
    })
}

fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut x = i as u32;
            let mut bit = 0;
            while bit < 8 {
                x = (x >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(x & 1));
                bit += 1;
            }
            table[i] = x;
            i += 1;
        }
        table
    };
    let mut x = !0u32;
    for b in bytes {
        x = (x >> 8) ^ TABLE[((x as u8) ^ *b) as usize];
    }
    !x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_crc_and_unicode_round_trip() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        let title = "\n年会彩排🎶".repeat(20);
        let data = br#"{"version":7}"#;
        let copy = encode(&title, data);
        assert!(copy.len() <= OVERHEAD + data.len());
        let decoded = decode(&copy).unwrap();
        assert_eq!(decoded.data, data);
        assert_eq!(decoded.title, "年会彩排🎶".repeat(8));
    }

    #[test]
    fn recovery_rejects_truncation_bit_flips_and_unknown_versions() {
        let copy = encode("Opening", b"show");
        for n in 0..copy.len() {
            assert!(decode(&copy[..n]).is_none());
            let mut changed = copy.clone();
            changed[n] ^= 1;
            assert!(decode(&changed).is_none());
        }
        let mut future = copy.clone();
        future[7] += 1;
        let n = future.len() - TRAILER;
        let crc = crc32(&future[..n]);
        future[n..].copy_from_slice(&crc.to_le_bytes());
        assert!(decode(&future).is_none());
    }
}
