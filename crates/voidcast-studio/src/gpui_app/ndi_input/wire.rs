//! Input only: one finite discovery document OR a stream of VND1 frames.
//! Keep this in sync with cmd/voidcast-network. Never pass a source name,
//! host or URL from an advertisement to a command line.
use serde::Deserialize;
use std::{collections::HashSet, io::Read, sync::Arc, time::Instant};

const MAX_LIST: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    #[cfg(target_os = "macos")]
    LocalNetwork,
    Start,
    Timeout,
    Invalid,
    NoFrames,
    Lost,
    Route,
    Size,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Directory {
    ndi_available: bool,
    pub sources: Vec<Source>,
    #[serde(default)]
    pub truncated: bool,
}

impl Directory {
    pub fn read(reader: impl Read) -> Result<Self, Issue> {
        let mut json = Vec::new();
        reader
            .take((MAX_LIST + 1) as u64)
            .read_to_end(&mut json)
            .map_err(|_| Issue::Start)?;
        if json.is_empty() {
            return Err(Issue::Start);
        }
        if json.len() > MAX_LIST {
            return Err(Issue::Invalid);
        }
        let mut data: Self = serde_json::from_slice(&json).map_err(|_| Issue::Invalid)?;
        if !data.ndi_available || data.sources.len() > 128 {
            return Err(Issue::Invalid);
        }
        let mut ids = HashSet::new();
        for source in &mut data.sources {
            if source.id.len() != 64
                || !source
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                || !ids.insert(&source.id)
                || source.name.len() > 512
            {
                return Err(Issue::Invalid);
            }
            // Source identifiers refer to the exact raw name in the helper.
            // Only the display copy is normalized, not its identity.
            source.name.retain(|c| {
                !c.is_control() && !matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            });
            source.name = source.name.trim().to_string();
            if source.name.is_empty() {
                return Err(Issue::Invalid);
            }
        }
        Ok(data)
    }
}

#[derive(Debug, Clone)]
pub(super) struct Frame {
    pub size: [u32; 2],
    pub pixels: Arc<Vec<u8>>,
    pub arrived: Instant,
}

impl Frame {
    pub fn read(reader: &mut impl Read, mut pixels: Vec<u8>) -> Result<Self, Issue> {
        let mut h = [0; 16];
        reader.read_exact(&mut h).map_err(|_| Issue::Lost)?;
        let word = |offset| u32::from_le_bytes(h[offset..offset + 4].try_into().unwrap());
        let size = [word(4), word(8)];
        if &h[..4] != b"VND1"
            || !crate::workspace::valid_ndi_size(size)
            || word(12) != size[0] * size[1] * 4
        {
            return Err(Issue::Invalid);
        }
        pixels.resize(word(12) as usize, 0);
        reader.read_exact(&mut pixels).map_err(|_| Issue::Lost)?;
        Ok(Self {
            size,
            pixels: Arc::new(pixels),
            arrived: Instant::now(),
        })
    }

    /// Only the monitor gets premultiplied pixels and a small image. Sending it
    /// to a layer must retain the original alpha and full source resolution.
    pub fn thumbnail(&self) -> ([u32; 2], Vec<u8>) {
        let [w, h] = self.size;
        let scale = (w as f32 / 192.).max(h as f32 / 108.).max(1.);
        let [width, height] = self
            .size
            .map(|n| ((n as f32 / scale).round() as u32).max(1));
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let row = (y * h / height) * w;
            for x in 0..width {
                let offset = ((row + x * w / width) * 4) as usize;
                let px = &self.pixels[offset..offset + 4];
                for &c in &px[..3] {
                    out.push(((c as u16 * px[3] as u16 + 127) / 255) as u8);
                }
                out.push(px[3]);
            }
        }
        ([width, height], out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn directory(id: &str, name: &str, count: usize) -> Result<Directory, Issue> {
        let source = serde_json::json!({"id":id,"name":name});
        let data = serde_json::json!({"ndi_available":true,"sources":vec![source;count]});
        Directory::read(data.to_string().as_bytes())
    }
    #[test]
    fn discovery_is_bounded_and_names_are_display_only() {
        let id = "e9".repeat(32);
        let list = directory(&id, "\t主屏\u{202e}\r\n 画面", 1).unwrap();
        assert_eq!(list.sources[0].name, "主屏 画面");
        assert_eq!(list.sources[0].id, id);
        assert!(directory("", "", 0).unwrap().sources.is_empty());
        for bad in [
            "--source-id",
            "\\host\\camera",
            &"e".repeat(65),
            &"E".repeat(64),
        ] {
            assert_eq!(directory(bad, "Deck", 1).unwrap_err(), Issue::Invalid);
        }
        assert!(directory(&id, "Deck", 2).is_err());
        assert!(directory(&id, "  ", 1).is_err());
        assert!(directory(&id, &"X".repeat(513), 1).is_err());
        assert!(directory(&id, "Deck", 129).is_err());
        assert_eq!(
            Directory::read(std::io::repeat(b' ')).unwrap_err(),
            Issue::Invalid
        );
    }

    fn header(w: u32, h: u32, len: u32) -> Vec<u8> {
        let mut out = b"VND1".to_vec();
        for v in [w, h, len] {
            out.extend(v.to_le_bytes());
        }
        out
    }
    #[test]
    fn bad_frames_and_short_reads_never_reach_a_layer() {
        for (w, h, n) in [
            (64, 0, 0),
            (64, 64, 123),
            (65, 64, 65 * 64 * 4),
            (8192, 1081, 8192 * 1081 * 4),
            (u32::MAX, u32::MAX, 0),
        ] {
            assert_eq!(
                Frame::read(&mut header(w, h, n).as_slice(), Vec::new()).unwrap_err(),
                Issue::Invalid
            );
        }
        let mut wrong = header(64, 64, 64 * 64 * 4);
        wrong[3] = b'2';
        assert_eq!(
            Frame::read(&mut wrong.as_slice(), Vec::new()).unwrap_err(),
            Issue::Invalid
        );
        assert_eq!(
            Frame::read(&mut header(64, 64, 64 * 64 * 4).as_slice(), Vec::new()).unwrap_err(),
            Issue::Lost
        );
        assert_eq!(
            Frame::read(&mut &b"VND1"[..], Vec::new()).unwrap_err(),
            Issue::Lost
        );
    }
    #[test]
    fn format_change_and_transparency_in_consecutive_frames() {
        let mut stream = vec![];
        for (w, h) in [(64, 128), (192, 64)] {
            stream.extend(header(w, h, w * h * 4));
            stream.extend([200, 100, 20, 128].repeat((w * h) as usize));
        }
        let mut r = stream.as_slice();
        let frame = Frame::read(&mut r, vec![]).unwrap();
        let (shape, monitor) = frame.thumbnail();
        assert_eq!(shape, [54, 108]);
        assert_eq!(monitor.len(), 54 * 108 * 4);
        assert_eq!(&monitor[..4], &[100, 50, 10, 128]);
        assert_eq!(&frame.pixels[..4], &[200, 100, 20, 128]);
        let next = Frame::read(&mut r, Arc::try_unwrap(frame.pixels).unwrap()).unwrap();
        assert_eq!(next.size, [192, 64]);
        assert!(r.is_empty());
    }
}
