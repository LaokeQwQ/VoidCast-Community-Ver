use super::*;
use crate::smart_assist::{
    materials::{mood_tags, named_bpm, poster_color},
    memory::key,
    portable::{local_mount, open_local_media},
    AssetKind, MoodTag, Rgb,
};
use std::fs;
use voidcast_native::media::LocalMediaPlayer;

const ENTRIES: usize = 2048;
const DIRECTORIES: usize = 96;

fn picture_kind(path: &Path) -> Option<AssetKind> {
    use crate::file_browser::classify_media_extension;
    if !MediaBatch::supported(path) {
        return None;
    }
    match classify_media_extension(path)? {
        FileEntryKind::Hap | FileEntryKind::Video => Some(AssetKind::Video),
        FileEntryKind::Image => {
            // A music library often contains cover images even if it has
            // no visuals. Avoid common sidecars; don't reject a real loop
            // merely because it contains "cover" somewhere in its title.
            let stem = path.file_stem()?.to_str()?.trim().to_ascii_lowercase();
            if matches!(
                stem.as_str(),
                "cover"
                    | "front"
                    | "back"
                    | "album"
                    | "album art"
                    | "album_art"
                    | "folder"
                    | "封面"
                    | "专辑封面"
            ) || stem.starts_with("albumart")
                || stem.starts_with("cover.")
            {
                return None;
            }
            Some(AssetKind::Image)
        }
        _ => None,
    }
}

fn candidate(path: PathBuf, history: &FolderHints) -> Option<Clip> {
    let kind = picture_kind(&path)?;
    let name = path.file_name()?.to_str()?;
    let id = material_id(path.to_str(), None)?;
    let cached = history.get(&id).and_then(|h| h.2.as_ref());
    let color = cached.and_then(|h| h.dominant_color);
    let mut moods = mood_tags(name, None, color);
    if let Some(profile) = cached {
        moods.extend(profile.moods.iter().copied());
        moods.sort_unstable();
        moods.dedup();
    }
    let profile = AssetProfile {
        id: key(id),
        kind,
        label: name.into(),
        bpm: named_bpm(name).or_else(|| cached.and_then(|h| h.bpm)),
        moods,
        dominant_color: color,
        duration_seconds: None,
    };
    Some(Clip { path, id, profile })
}

fn local_entry(meta: &fs::Metadata) -> bool {
    if crate::resolume::is_link(meta) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Do not hydrate offline or cloud files while looking for clips.
        if meta.file_attributes() & (0x40 | 0x400 | 0x1000 | 0x40000 | 0x100000 | 0x400000) != 0 {
            return false;
        }
    }
    #[cfg(target_os = "macos")]
    if crate::smart_assist::portable::mac_dataless(std::os::macos::fs::MetadataExt::st_flags(meta))
    {
        return false;
    }
    true
}

pub(super) fn collect(
    root: &Path,
    history: &FolderHints,
    stop: &impl Fn() -> bool,
) -> (Vec<Clip>, bool) {
    let mut clips = Vec::new();
    let mut ids = HashSet::new();
    let mut stack = vec![(root.to_owned(), 0)];
    let mut remaining = ENTRIES;
    let mut dirs = 1;
    let mut partial = false;
    while let Some((dir, depth)) = stack.pop() {
        if stop() {
            return (clips, true);
        }
        if !dir.is_absolute()
            || dir.as_os_str().len() > 4096
            || !local_mount(&dir)
            || !crate::resolume::plain_path(&dir)
            || !dir
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && local_entry(&m))
        {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            if remaining == 0 || stop() {
                return (clips, true);
            }
            remaining -= 1;
            let Ok(entry) = entry else {
                continue;
            };
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !local_entry(&meta) {
                continue;
            }
            if meta.is_dir() {
                if dirs >= DIRECTORIES || depth >= 8 {
                    partial = true;
                    continue;
                }
                dirs += 1;
                stack.push((entry.path(), depth + 1));
            } else if meta.is_file() && meta.len() > 0 {
                let Some(clip) = candidate(entry.path(), history) else {
                    continue;
                };
                if ids.insert(clip.id) {
                    clips.push(clip);
                }
            }
        }
    }
    (clips, partial)
}

/// Relative short-term visual change, not a BPM estimate. Ignore alpha,
/// sample at most 256 pixels and refuse mismatched or empty frames.
fn movement(a: &[u8], b: &[u8]) -> Option<MoodTag> {
    if a.len() != b.len() || a.len() < 4 || a.len() % 4 != 0 {
        return None;
    }
    let step = (a.len() / 4).div_ceil(256);
    let mut count = 0u32;
    let mut delta = 0u32;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)).step_by(step) {
        if p[3] < 192 || q[3] < 192 {
            continue;
        }
        for i in 0..3 {
            delta += u32::from(p[i].abs_diff(q[i]));
        }
        count += 3;
    }
    if count < 24 {
        return None;
    }
    if delta > count * 19 {
        Some(MoodTag::Driving)
    } else if delta < count * 3 {
        Some(MoodTag::Calm)
    } else {
        None
    }
}

fn image_color(file: fs::File) -> Option<Option<Rgb>> {
    if file.metadata().ok()?.len() > 24 * 1024 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let mut pixels = reader
        .decode()
        .ok()?
        .thumbnail(64, 36)
        .into_rgba8()
        .into_raw();
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some(poster_color(&pixels))
}

fn video_sample(path: &Path, cancel: &AtomicBool) -> Option<(Option<Rgb>, Option<MoodTag>)> {
    // The same silent, local-only software sampler as shelf hover. The
    // native V:0 probe excludes audio-only files and attached cover art.
    // No device selection, deck playback, Program or GPU work on this path.
    let mut sample = LocalMediaPlayer::open_hover_at(path, (0., 1.), cancel).ok()?;
    let (_, _, thumb) = sample.thumbnail()?;
    let mut color = poster_color(&thumb);
    let mut first: Option<Arc<Vec<u8>>> = None;
    let mut motion = None;
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(230) {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        if let Some((_, _, pixels)) = sample.poll_latest_frame() {
            color = color.or_else(|| poster_color(&pixels));
            if let Some(before) = first.as_ref() {
                if start.elapsed() >= Duration::from_millis(75) && !Arc::ptr_eq(before, &pixels) {
                    motion = movement(before, &pixels);
                    break;
                }
            } else {
                first = Some(pixels);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    Some((color, motion))
}

pub(super) fn measure(clip: &mut Clip, cancel: &AtomicBool) -> bool {
    let stopped = || cancel.load(Ordering::Acquire);
    let Some(file) = open_local_media(&clip.path, &stopped) else {
        return false;
    };
    let result = if clip.profile.kind == AssetKind::Image {
        image_color(file).map(|rgb| (rgb, None))
    } else {
        let result = video_sample(&clip.path, cancel);
        drop(file);
        result
    };
    let Some((color, motion)) = result else {
        return false;
    };
    if stopped() {
        return false;
    }
    let profile = &mut clip.profile;
    profile.dominant_color = color.or(profile.dominant_color);
    profile
        .moods
        .extend(mood_tags(&profile.label, None, profile.dominant_color));
    profile.moods.extend(motion);
    profile.moods.sort_unstable();
    profile.moods.dedup();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn album_art_audio_and_partial_exports_do_not_become_clips() {
        for path in [
            "song.mp3",
            "album.flac",
            "line.lrc",
            "cover.jpg",
            "AlbumArtSmall.jpg",
            "Folder.png",
            "封面.png",
            ".voidcast-x.partial.mp4",
        ] {
            assert_eq!(picture_kind(Path::new(path)), None, "{path}");
        }
        assert_eq!(
            picture_kind(Path::new("cover dance 130bpm.mov")),
            Some(AssetKind::Video)
        );
    }

    #[test]
    fn private_page_skips_the_selected_song_even_when_chosen_after_the_folder() {
        let mut ws = StudioWorkspace::new();
        let before = (ws.arena.active_deck, ws.arena.selected_clip);
        let mut history = FolderHints::default();
        let song = candidate("song.mp4".into(), &history).unwrap();
        let song_id = song.id;
        history.insert(
            song_id,
            (Some(crate::smart_assist::Feedback::Favourite), 1., None),
        );
        let mut clips = (0..VISIBLE_COLS + 2)
            .map(|i| candidate(format!("visual-{i}.mov").into(), &history).unwrap())
            .collect::<Vec<_>>();
        clips.push(song);
        let folder = Folder {
            count: clips.len(),
            clips,
            partial: false,
        };
        let mut prefs = Hints::default();
        folder
            .install(
                &mut ws,
                &mut prefs,
                &history,
                Style::Edm,
                128.,
                true,
                Some(song_id),
            )
            .unwrap();
        let range = prefs.columns.clone().unwrap();
        let mut added = Vec::new();
        for layer in STAGE_LAYERS {
            for col in range.clone() {
                if let Some(slot) = ws.clip_matrix.slot(layer, col).filter(|s| s.has_media) {
                    assert_ne!(material_id(slot.media_path.as_deref(), None), Some(song_id));
                    added.push((layer, col));
                }
            }
        }
        assert_eq!(added.len(), VISIBLE_COLS);
        let show =
            AutoShow::generate_with(&ws, SongAnalysis::preset(128., 90_000), Style::Edm, &prefs)
                .unwrap();
        show.validate_workspace(&ws).unwrap();
        let active: HashSet<_> = show
            .cues()
            .flat_map(|cue| cue.columns.iter().flatten().copied())
            .collect();
        assert!(!active.is_empty() && active.iter().all(|col| range.contains(col)));
        assert_eq!((ws.arena.active_deck, ws.arena.selected_clip), before);
        let only = added[0];
        let repeated = [only, only];
        let (_, receipt) = usage(&show, &repeated, true);
        let used = usize::from(show.cues().any(|cue| {
            cue.columns.iter().enumerate().any(|(i, col)| {
                STAGE_LAYERS[i] == only.0 && *col == Some(only.1) && cue.opacity[i] > 0.
            })
        }));
        assert!(receipt.ends_with(&format!("{} {used}", crate::msg::get(true, m::POOL_USED))));
    }

    #[test]
    fn visible_motion_is_not_an_audio_tempo() {
        let low = [12, 15, 11, 255].repeat(40);
        let high = [244, 196, 98, 255].repeat(40);
        assert_eq!(movement(&low, &high), Some(MoodTag::Driving));
        assert_eq!(movement(&low, &low), Some(MoodTag::Calm));
        assert_eq!(movement(&low, &high[..24]), None);
        assert_eq!(movement(&[0; 256], &[0; 256]), None);
    }

    #[test]
    fn explicit_tempo_feedback_and_color_reorder_before_the_ten_slot_limit() {
        let mut history = FolderHints::default();
        let mut pool = (0..25)
            .map(|i| candidate(format!("A{i}.png").into(), &history).unwrap())
            .collect::<Vec<_>>();
        let mut favorite = candidate("Z-128bpm.mov".into(), &history).unwrap();
        let id = favorite.id;
        assert_eq!(favorite.profile.bpm, Some(128.));
        favorite.profile.dominant_color = Some(Rgb {
            r: 0.87,
            g: 0.17,
            b: 0.78,
        });
        pool.push(favorite);
        sort(&mut pool, &history, Style::Edm, 128.);
        assert_eq!(pool[0].id, id);
        history.insert(id, (Some(crate::smart_assist::Feedback::Less), 0., None));
        sort(&mut pool, &history, Style::Edm, 128.);
        assert_eq!(pool.last().unwrap().id, id);
    }
}
