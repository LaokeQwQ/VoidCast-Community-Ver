//! Catalog hints from data already in Studio. No media probes or directory scans.
use super::{valid_bpm, MoodTag, Rgb};

/// Stable non-secret local lookup key. Not a content digest: moving a file
/// creates a new identity. Keep paths, titles, thumbnails and lyrics off disk.
pub(crate) fn material_id(path: Option<&str>, shader: Option<u8>) -> Option<u64> {
    if let Some(path) = path.filter(|s| !s.trim().is_empty()) {
        let bytes = path.strip_prefix(r"\\?\").unwrap_or(path).bytes();
        // FNV-1a with a separate namespace for built-in generators.
        let hash = bytes.fold(0xcbf29ce484222325_u64, |hash, byte| {
            #[cfg(windows)]
            let byte = if byte == b'/' {
                b'\\'
            } else {
                byte.to_ascii_lowercase()
            };
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
        Some(hash | (1 << 63))
    } else {
        shader.filter(|&s| s < crate::workspace::SHADER_COUNT && s != 4).map(u64::from)
    }
}

/// Read explicit labels only. Do not treat frame rates, resolutions, arbitrary
/// numbers or a guessed four-beat loop duration as an authored tempo.
pub(crate) fn named_bpm(name: &str) -> Option<f32> {
    let folded = name.to_ascii_lowercase();
    let numeric = |c: char| c.is_ascii_digit() || c == '.';
    let gap = |c: char| c.is_whitespace() || matches!(c, '_' | '-' | ':' | '=');
    let mut bpm = None;
    for (offset, _) in folded.match_indices("bpm") {
        let (before, after) = (&folded[..offset], &folded[offset + 3..]);
        if before.ends_with(|c: char| c.is_ascii_alphabetic())
            || after.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            continue;
        }
        let left = before.trim_end_matches(gap);
        let right = after.trim_start_matches(gap);
        let prefix = left.trim_end_matches(numeric);
        let suffix = right.trim_start_matches(numeric);
        let l = left[prefix.len()..].trim_start_matches('.');
        let r = right[..right.len() - suffix.len()].trim_end_matches('.');
        let value = if !l.is_empty() && !prefix.ends_with(|c: char| c.is_ascii_alphabetic()) {
            l
        } else if !suffix.starts_with(|c: char| c.is_ascii_alphabetic()) {
            r
        } else {
            continue;
        };
        if let Some(v) = value.parse::<f32>().ok().filter(|&v| valid_bpm(v)) {
            if bpm.is_some_and(|prior| prior != v) {
                return None;
            }
            bpm = Some(v);
        }
    }
    bpm
}

pub(crate) fn mood_tags(name: &str, shader: Option<u8>, color: Option<Rgb>) -> Vec<MoodTag> {
    use MoodTag::*;
    // Curated descriptors, independent of the translated generator title.
    let mut tags = match shader {
        Some(0) => vec![Driving],
        Some(1) => vec![Euphoric, Dreamy],
        Some(2 | 8 | 9) => vec![Futuristic, Driving],
        Some(3 | 5) => vec![Futuristic, Cold],
        Some(6) => vec![Dark, Futuristic],
        Some(7) => vec![Dreamy, Cold],
        Some(10) => vec![Dreamy, Organic],
        Some(11 | crate::workspace::BEAT_DOT_SHADER) => vec![Driving, Playful],
        _ => Vec::new(),
    };
    let lower = name.to_ascii_lowercase();
    for word in lower.split(|c: char| !c.is_ascii_alphabetic()) {
        let mood = match word {
            "calm" | "chill" | "ambient" | "soft" | "slow" => Calm,
            "dark" | "noir" | "shadow" | "midnight" => Dark,
            "dream" | "dreamy" | "haze" | "ethereal" => Dreamy,
            "driving" | "rave" | "pulse" | "bass" | "hard" | "techno" => Driving,
            "euphoria" | "euphoric" | "uplifting" | "festival" => Euphoric,
            "playful" | "fun" | "pop" | "cute" => Playful,
            "warm" | "sunset" | "fire" | "flame" | "gold" => Warm,
            "cold" | "blue" | "icy" | "ice" => Cold,
            "organic" | "nature" | "waves" | "forest" | "ocean" => Organic,
            "neon" | "futuristic" | "cyber" | "glitch" | "laser" => Futuristic,
            _ => continue,
        };
        tags.push(mood);
    }
    for (mood, words) in [
        (Calm, ["舒缓", "平静", "放松"]),
        (Dark, ["暗黑", "深夜", "幽暗"]),
        (Dreamy, ["梦幻", "梦境", "空灵"]),
        (Driving, ["动感", "鼓点", "律动"]),
        (Euphoric, ["高燃", "狂欢", "欢腾"]),
        (Playful, ["俏皮", "可爱", "趣味"]),
        (Warm, ["暖色", "火焰", "夕阳"]),
        (Cold, ["冷色", "冰雪", "寒冰"]),
        (Organic, ["自然", "海浪", "森林"]),
        (Futuristic, ["未来", "霓虹", "赛博"]),
    ] {
        if words.iter().any(|word| lower.contains(word)) {
            tags.push(mood);
        }
    }
    if let Some(rgb) = color {
        if rgb.r - rgb.b > 0.28 {
            tags.push(Warm);
        } else if rgb.b - rgb.r > 0.28 {
            tags.push(Cold);
        }
    }
    tags.sort_unstable();
    tags.dedup();
    tags
}

/// Approximate the hue of the main non-transparent region from the cached
/// BGRA8 poster. Sample at most 97 pixels and never lock a decoder or GPU.
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn poster_color(bytes: &[u8]) -> Option<Rgb> {
    if !bytes.len().is_multiple_of(4) || bytes.is_empty() {
        return None;
    }
    // Four bins per channel. Ignore transparency, letterboxing and white titles.
    let mut bins = [[0_u32; 4]; 64];
    let step = (bytes.len() / 4).div_ceil(97);
    for px in bytes.as_chunks::<4>().0.iter().step_by(step) {
        let [b, g, r] = [px[0], px[1], px[2]];
        if px[3] < 220 || r.max(g).max(b) < 15 || r.min(g).min(b) > 245 {
            continue;
        }
        let bin = ((r >> 6) << 4) | ((g >> 6) << 2) | (b >> 6);
        let entry = &mut bins[bin as usize];
        for (dst, value) in entry.iter_mut().zip([r, g, b, 1]) {
            *dst += u32::from(value);
        }
    }
    let [r, g, b, count] = bins.into_iter().max_by_key(|bin| bin[3])?;
    if count == 0 {
        return None;
    }
    let by = count as f32 * 255.;
    Some(Rgb {
        r: r as f32 / by,
        g: g as f32 / by,
        b: b as f32 / by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_unambiguous_tempos_are_accepted() {
        for (name, tempo) in [
            ("loop-128bpm.mov", 128.),
            ("BPM 125.7_HAP", 125.7),
            ("夜色_64 BPM", 64.),
            ("打击【Bpm=132】", 132.),
            ("RAVE_96_BPM.mp4", 96.),
            ("128BPM_128BPM", 128.),
        ] {
            assert_eq!(named_bpm(name), Some(tempo), "{name}");
        }
        for name in [
            "Club.1080p.60fps.mp4",
            "Loop_128_4bar",
            "1280x720",
            "240x120_BPM",
            "600BPM",
            "BPM0",
            "123bpm_124bpm",
            "30bpms",
            "ABPM125",
            "BPM125fps",
        ] {
            assert_eq!(named_bpm(name), None, "{name}");
        }
    }

    #[test]
    fn visual_hints_exclude_invisible_pixels_and_use_bgra_order() {
        let color =
            poster_color(&[0, 0, 255, 255, 1, 0, 255, 235, 255, 0, 0, 0, 0, 0, 0, 255]).unwrap();
        assert_eq!(color.r, 1.);
        assert!(color.b < 0.01);
        let tags = mood_tags("梦幻_CYBER_techno_霓虹.mov", None, Some(color));
        assert_eq!(
            tags,
            [
                MoodTag::Dreamy,
                MoodTag::Driving,
                MoodTag::Warm,
                MoodTag::Futuristic
            ]
        );
        assert!(mood_tags("iceberg_football", None, None).is_empty());
        assert_eq!(poster_color(&[0; 1024]), None);
        assert_eq!(poster_color(&[0; 31]), None);
        assert_eq!(poster_color(&[]), None);
    }

    #[test]
    fn independent_media_and_generator_keys_exclude_calibration() {
        let key = material_id(Some("A/loop.mov"), None);
        assert_ne!(key, material_id(Some("B/loop.mov"), None));
        assert_ne!(key, material_id(None, Some(0)));
        assert_eq!(key, material_id(Some("A/loop.mov"), None));
        assert_eq!(material_id(None, Some(4)), None);
        assert_eq!(material_id(None, None), None);
    }
}
