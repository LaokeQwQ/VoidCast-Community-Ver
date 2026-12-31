//! Bounded, in-session reuse of work done for actual Program / Preview demand.
//! Never start a decoder to fill this cache. Only a consumed mailbox can seed
//! it; stale or cancelled launches cannot mutate the next generation.
use super::{Key, LocalMediaPlayer, MediaMetadata, Pixels, poster_cache::Fingerprint};
use std::collections::VecDeque;
use voidcast_native::media::{GifReplay, PlaybackProbe};

const MAX_ENTRIES: usize = 12;
// Fits a pair of 640×360 / 40-frame loops, or a UHD still and one such GIF.
const MAX_PIXEL_BYTES: usize = 80 * 1024 * 1024;

#[derive(Clone)]
pub(super) enum Data {
    Still(u32, MediaMetadata, Pixels),
    Gif(GifReplay),
    Video(PlaybackProbe),
}

impl Data {
    pub(super) fn gif(player: &LocalMediaPlayer) -> Option<Self> {
        player.gif_replay(MAX_PIXEL_BYTES).map(Self::Gif)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Still(_, _, (_, _, pixels)) => pixels.capacity(),
            Self::Gif(gif) => gif.retained_pixel_bytes(),
            Self::Video(probe) => probe.retained_pixel_bytes(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub stamp: Fingerprint,
    pub epoch: u64,
    pub data: Data,
}

#[derive(Default)]
pub(super) struct Cache(VecDeque<(Key, Entry)>);

impl Cache {
    pub(super) fn get(&self, key: Key) -> Option<Entry> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, entry)| entry.clone())
    }

    pub(super) fn forget(&mut self, key: Key) {
        self.0.retain(|(k, _)| *k != key);
    }

    pub(super) fn put(&mut self, key: Key, entry: Entry) {
        self.forget(key);
        let size = entry.data.bytes();
        if size > MAX_PIXEL_BYTES {
            return;
        }
        let mut total = size + self.0.iter().map(|(_, e)| e.data.bytes()).sum::<usize>();
        while self.0.len() >= MAX_ENTRIES || total > MAX_PIXEL_BYTES {
            let Some((_, old)) = self.0.pop_front() else { break };
            total -= old.data.bytes();
        }
        self.0.push_back((key, entry));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::{Playback, StudioWorkspace, poster_cache};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn hot_stills_are_full_detail_and_rechecked_on_every_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let file = home.join("A.png");
        let save = |path: &std::path::Path, width, red| {
            image::RgbaImage::from_pixel(width, 12, image::Rgba([red, 5, 9, 146]))
                .save(path).unwrap();
        };
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.arena.selected_clip = None;
        let mut p = Playback::default();
        p.posters.test_home = Some(home.clone());
        for (col, name, red) in [(0, "A.png", 92), (1, "B.png", 174)] {
            let path = home.join(name);
            save(&path, 320, red);
            ws.place_slot_media(0, col, path.to_string_lossy().into_owned(),
                name.into(), "PNG".into(), (320, 12)).unwrap();
        }
        let launch = |p: &mut Playback, ws: &mut StudioWorkspace, col, width, red| {
            let key = (0, col);
            ws.trigger_clip_live(0, col).unwrap();
            let generation = ws.clip_transport(key).unwrap().generation;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let changes = p.tick_with_visibility(ws, false, true);
                assert!(changes.errors.is_empty(), "{:?}", changes.errors);
                if p.frame_ready(key, generation) {
                    let (w, h, bgra) = p.frame(key).unwrap();
                    assert_eq!((*w, *h), (width, 12));
                    assert_eq!(&bgra[..4], &[9, 5, red, 146]);
                    return bgra.clone();
                }
                assert!(Instant::now() < deadline, "no frame");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let a = launch(&mut p, &mut ws, 0, 320, 92);
        let _ = launch(&mut p, &mut ws, 1, 320, 174);
        assert!(Arc::ptr_eq(&a, &launch(&mut p, &mut ws, 0, 320, 92)));
        save(&file, 385, 65);
        let b = launch(&mut p, &mut ws, 0, 385, 65);
        assert!(!Arc::ptr_eq(&a, &b));
        p.clear((0, 0));
        assert!(p.recent.get((0, 0)).is_none());
        assert!(p.recent.get((0, 1)).is_some());
        p.reset();
        assert!(p.recent.0.is_empty());
    }

    #[test]
    fn cache_evicts_by_allocated_bytes_and_by_entry_count() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().canonicalize().unwrap().join("sample");
        std::fs::write(&file, [1]).unwrap();
        let stamp = poster_cache::fingerprint(&file).unwrap();
        let entry = |capacity| Entry {
            stamp: stamp.clone(),
            epoch: 1,
            data: Data::Still(1280, MediaMetadata {
                path: "sample".into(), codec: "PNG".into(), width: 1, height: 1,
                fps: 0., duration_sec: 0., is_animated: false,
            }, (1, 1, Arc::new(Vec::with_capacity(capacity)))),
        };
        let mut cache = Cache::default();
        for col in 0..=MAX_ENTRIES {
            cache.put((0, col as u16), entry(4));
        }
        assert_eq!(cache.0.len(), MAX_ENTRIES);
        assert!(cache.get((0, 0)).is_none());
        // Count each reservation conservatively, even when pads share pixels.
        let shared = entry(MAX_PIXEL_BYTES / 10);
        for col in 0..11 {
            cache.put((1, col), shared.clone());
        }
        assert_eq!(cache.0.len(), 10);
        assert!(cache.get((1, 0)).is_none());
        assert!(cache.get((1, 10)).is_some());
    }
}
