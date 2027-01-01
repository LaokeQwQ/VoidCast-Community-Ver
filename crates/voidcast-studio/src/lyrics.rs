//! Manually performed lyric visuals for VJs.
//!
//! This module is deliberately renderer- and clock-agnostic: importing an LRC
//! file never starts playback or shows text on Program. A performer explicitly
//! triggers a line, or explicitly opts into playback-follow mode in a future UI.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use std::io::Read;
use std::path::Path;

/// A timestamped lyric row. `at_ms` is the time in the source song after the
/// LRC global offset has been applied and clamped to the start of the track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LyricLine {
    pub at_ms: u64,
    pub text: String,
}

/// Parsed LRC content and the small subset of metadata useful to a VJ.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LrcDocument {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub lines: Vec<LyricLine>,
}

/// Recoverable LRC parse failure. Bad rows are skipped rather than aborting an
/// otherwise usable import; this error is reserved for whole-file limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LrcError {
    TooManyBytes { actual: usize, max: usize },
    TooManyLines,
    TextTooLong,
    ExpandedTooLong,
    InvalidText,
}

impl fmt::Display for LrcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyBytes { actual, max } => {
                write!(f, "歌词文件过大 / LRC is {actual} bytes; maximum is {max}")
            }
            Self::TooManyLines => write!(f, "歌词行数过多 / Maximum {MAX_LYRIC_LINES} timed lines"),
            Self::TextTooLong => write!(
                f,
                "单行过长 / Maximum {MAX_LYRIC_CHARS} characters per line"
            ),
            Self::ExpandedTooLong => write!(
                f,
                "展开后的歌词过大 / Expanded lyrics exceed {MAX_LYRIC_TEXT_BYTES} bytes"
            ),
            Self::InvalidText => write!(f, "歌词含无效字符 / Invalid characters in lyrics"),
        }
    }
}

impl std::error::Error for LrcError {}

/// Conservative import cap to protect the UI from accidentally loading a
/// binary/huge file through the lyric picker.
pub const MAX_LRC_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LYRIC_LINES: usize = 4096;
pub const MAX_LYRIC_CHARS: usize = 512;
pub const MAX_LYRIC_TEXT_BYTES: usize = 256 * 1024;

fn check_text(text: &str) -> Result<(), LrcError> {
    if text.len() > 4 * MAX_LYRIC_CHARS || text.chars().count() > MAX_LYRIC_CHARS {
        return Err(LrcError::TextTooLong);
    }
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(LrcError::InvalidText);
    }
    Ok(())
}

/// Read a local, ordinary file only. The byte cap applies while reading, not
/// just to a potentially stale file size. No path is kept with the document.
pub fn read_lrc(path: &Path) -> Result<LrcDocument, String> {
    const READ_ERROR: &str = "无法读取本机歌词文件 / Cannot read local LRC file";
    const SIZE_ERROR: &str = "歌词文件超过 2 MiB / LRC exceeds 2 MiB";
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lrc"))
        || !crate::resolume::plain_path(path)
    {
        return Err("请选择本机 .lrc 文件 / Select a local .lrc file".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| READ_ERROR)?;
    if !meta.is_file() {
        return Err(READ_ERROR.into());
    }
    if meta.len() > MAX_LRC_BYTES as u64 {
        return Err(SIZE_ERROR.into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path)
        .map_err(|_| READ_ERROR)?
        .take(MAX_LRC_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_ERROR)?;
    if bytes.len() > MAX_LRC_BYTES {
        return Err(SIZE_ERROR.into());
    }
    let input = decode_lrc(bytes)?;
    let doc = parse_lrc(&input).map_err(|e| e.to_string())?;
    if doc.lines.is_empty() {
        return Err("未找到带时间戳的歌词 / No timestamped lines found".into());
    }
    Ok(doc)
}

fn decode_lrc(bytes: Vec<u8>) -> Result<String, String> {
    const ENCODING: &str = "请用 UTF-8 或带 BOM 的 UTF-16 保存 / Use UTF-8 or UTF-16 with BOM";
    let decode = if bytes.starts_with(&[0xff, 0xfe]) {
        u16::from_le_bytes
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        u16::from_be_bytes
    } else {
        return String::from_utf8(bytes).map_err(|_| ENCODING.into());
    };
    if !bytes.len().is_multiple_of(2) {
        return Err(ENCODING.into());
    }
    let units = bytes[2..].as_chunks::<2>().0.iter().copied().map(decode);
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|_| ENCODING.into())
}

/// Parses basic enhanced LRC timestamps such as `[01:12.34]` and multiple
/// timestamps on a line. Invalid timestamp tags and metadata are ignored.
///
/// LRC fractional precision follows common practice: one digit means 100 ms,
/// two digits 10 ms, and three or more digits are truncated to milliseconds.
/// `[offset:+/-N]` is interpreted in milliseconds and applied globally.
pub fn parse_lrc(input: &str) -> Result<LrcDocument, LrcError> {
    if input.len() > MAX_LRC_BYTES {
        return Err(LrcError::TooManyBytes {
            actual: input.len(),
            max: MAX_LRC_BYTES,
        });
    }

    let mut result = LrcDocument::default();
    let mut offset_ms = 0_i64;
    let mut expanded_bytes = 0;

    // LRC is commonly UTF-8, but a leading BOM is harmless.
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    for raw in input.split(['\r', '\n']) {
        let row = raw.trim();
        if row.is_empty() {
            continue;
        }

        if let Some((tag, value)) = metadata_tag(row) {
            match tag.to_ascii_lowercase().as_str() {
                key @ ("ti" | "ar" | "al") if !value.is_empty() => {
                    check_text(value)?;
                    let field = match key {
                        "ti" => &mut result.title,
                        "ar" => &mut result.artist,
                        _ => &mut result.album,
                    };
                    *field = Some(value.to_owned());
                }
                "offset" => {
                    if let Ok(parsed) = value.trim().parse::<i64>() {
                        offset_ms = parsed;
                    }
                }
                _ => {}
            }
            continue;
        }

        let mut remainder = row;
        let mut stamps = Vec::new();
        while let Some(after_open) = remainder.strip_prefix('[') {
            let Some(close) = after_open.find(']') else {
                break;
            };
            let tag = &after_open[..close];
            let Some(time) = parse_timestamp(tag) else {
                break;
            };
            if stamps.len() == MAX_LYRIC_LINES {
                return Err(LrcError::TooManyLines);
            }
            stamps.push(time);
            remainder = &after_open[close + 1..];
        }
        if stamps.is_empty() {
            continue;
        }
        let words = strip_word_times(remainder);
        let lyric = words.trim();
        // Do not turn timing-only rows into visible black/blank flashes.
        if lyric.is_empty() {
            continue;
        }
        check_text(lyric)?;
        if result.lines.len() + stamps.len() > MAX_LYRIC_LINES {
            return Err(LrcError::TooManyLines);
        }
        // Charge every copy *before* expanding a multi-timestamp row. Both
        // factors are bounded above, including for 32-bit targets.
        expanded_bytes += stamps.len() * lyric.len();
        if expanded_bytes > MAX_LYRIC_TEXT_BYTES {
            return Err(LrcError::ExpandedTooLong);
        }
        result
            .lines
            .extend(stamps.into_iter().map(|at_ms| LyricLine {
                at_ms,
                text: lyric.to_owned(),
            }));
    }

    // The last valid offset applies to all rows, even when it is at EOF.
    // A stable sort preserves the performer's order for tied timestamps.
    for line in &mut result.lines {
        line.at_ms = line.at_ms.saturating_add_signed(offset_ms);
    }
    result.lines.sort_by_key(|line| line.at_ms);
    Ok(result)
}

/// Enhanced LRC marks the start of each word with <mm:ss.xx>. Manual mode
/// steps a whole row; those timestamps must not be painted on the screen.
/// Inspect each closing bracket once and preserve literal angle-bracket text.
fn strip_word_times(row: &str) -> Cow<'_, str> {
    if !row.contains('<') {
        return Cow::Borrowed(row);
    }
    let mut out = String::new();
    for chunk in row.split_inclusive('>') {
        let Some((prefix, time)) = chunk.strip_suffix('>').and_then(|s| s.rsplit_once('<')) else {
            out.push_str(chunk);
            continue;
        };
        out.push_str(if parse_timestamp(time).is_some() {
            prefix
        } else {
            chunk
        });
    }
    Cow::Owned(out)
}

fn metadata_tag(row: &str) -> Option<(&str, &str)> {
    let body = row.strip_prefix('[')?.strip_suffix(']')?;
    let (key, value) = body.split_once(':')?;
    let key = key.trim();
    // Metadata keys consist of ASCII letters; timestamps are intentionally not
    // treated as metadata and are handled in the caller.
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    Some((key, value.trim()))
}

fn parse_timestamp(tag: &str) -> Option<u64> {
    let (minute, seconds) = tag.split_once(':')?;
    if !minute.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let minutes = minute.parse::<u64>().ok()?;
    let (whole, fraction) = match seconds.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (seconds, None),
    };
    if !whole.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let secs = whole.parse::<u64>().ok()?;
    if secs >= 60 {
        return None;
    }
    let sub_ms = match fraction {
        None => 0_u64,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            let mut ms = digits
                .chars()
                .take(3)
                .collect::<String>()
                .parse::<u64>()
                .ok()?;
            match digits.len().min(3) {
                1 => ms *= 100,
                2 => ms *= 10,
                _ => {}
            }
            ms
        }
        Some(_) => return None,
    };
    minutes
        .checked_mul(60_000)?
        .checked_add(secs.checked_mul(1_000)?)?
        .checked_add(sub_ms)
}

/// Style data for a lyric visual. Numeric setters should use `validated()` to
/// avoid NaN/Inf values entering the GPU path or persisted show data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LyricStyle {
    pub font_family: String,
    pub font_size_px: f32,
    pub color: [f32; 4],
    pub outline_color: [f32; 4],
    pub outline_width_px: f32,
    pub shadow_color: [f32; 4],
    pub shadow_blur_px: f32,
    /// Normalized stage position; (0.5, 0.82) places subtitles near the bottom.
    pub position: [f32; 2],
    pub max_width: f32,
    pub uppercase: bool,
}

impl Default for LyricStyle {
    fn default() -> Self {
        Self {
            font_family: "sans-serif".into(),
            font_size_px: 52.0,
            color: [1.0, 1.0, 1.0, 1.0],
            outline_color: [0.0, 0.0, 0.0, 0.82],
            outline_width_px: 2.0,
            shadow_color: [0.0, 0.0, 0.0, 0.55],
            shadow_blur_px: 8.0,
            position: [0.5, 0.82],
            max_width: 0.88,
            uppercase: false,
        }
    }
}

impl LyricStyle {
    /// Clamps finite style parameters to safe, renderable bounds. Non-finite
    /// components are replaced with defaults instead of propagating to shader
    /// math. Returns a normalized copy and does not mutate the original.
    pub fn validated(&self) -> Self {
        let defaults = Self::default();
        let finite = |value: f32, fallback: f32, lo: f32, hi: f32| {
            if value.is_finite() {
                value.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let color = |value: [f32; 4], fallback: [f32; 4]| {
            std::array::from_fn(|i| finite(value[i], fallback[i], 0.0, 1.0))
        };
        Self {
            font_family: if self.font_family.trim().is_empty() {
                defaults.font_family
            } else {
                self.font_family.trim().chars().take(128).collect()
            },
            font_size_px: finite(self.font_size_px, defaults.font_size_px, 8.0, 512.0),
            color: color(self.color, defaults.color),
            outline_color: color(self.outline_color, defaults.outline_color),
            outline_width_px: finite(self.outline_width_px, defaults.outline_width_px, 0.0, 32.0),
            shadow_color: color(self.shadow_color, defaults.shadow_color),
            shadow_blur_px: finite(self.shadow_blur_px, defaults.shadow_blur_px, 0.0, 64.0),
            position: [
                finite(self.position[0], defaults.position[0], 0.0, 1.0),
                finite(self.position[1], defaults.position[1], 0.0, 1.0),
            ],
            max_width: finite(self.max_width, defaults.max_width, 0.1, 1.0),
            uppercase: self.uppercase,
        }
    }
}

/// The lyric visual may follow a clip, or be a manual free-running overlay.
/// `clip_id` can be omitted to bind to any clip on a chosen track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LyricBinding {
    pub track_id: u16,
    pub clip_id: Option<u32>,
    /// When true, any other clip triggered on `track_id` hides the lyric.
    pub clear_on_other_clip_on_track: bool,
}

/// A simple manual-first lyric visual state machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LyricVisual {
    pub document: LrcDocument,
    pub style: LyricStyle,
    /// False means user-triggered only. Playback following is intentionally
    /// opt-in and is not implemented by the basic manual trigger path.
    #[serde(skip)]
    pub follow_playback: bool,
    pub binding: Option<LyricBinding>,
    /// Selected row in the editor. Selecting does not put text on Program.
    #[serde(skip)]
    pub selected_line: usize,
    /// Current Program row. `None` means no lyric is being rendered.
    #[serde(skip)]
    pub visible_line: Option<usize>,
}

impl LyricVisual {
    pub fn new(document: LrcDocument) -> Self {
        Self {
            document,
            style: LyricStyle::default(),
            follow_playback: false,
            binding: None,
            selected_line: 0,
            visible_line: None,
        }
    }

    /// The editor cursor, follow toggle and Program visibility are never
    /// authored show state and must not participate in dirty tracking.
    pub(crate) fn authored(&self) -> Self {
        Self {
            document: self.document.clone(),
            style: self.style.clone(),
            binding: self.binding,
            follow_playback: false,
            selected_line: 0,
            visible_line: None,
        }
    }

    /// Enforce the same bounds on imported, edited and reopened documents.
    pub fn valid(&self) -> bool {
        self.valid_for_columns(crate::workspace::MAX_STAGE_COLUMNS)
    }

    pub(crate) fn valid_for_columns(&self, columns: u16) -> bool {
        let doc = &self.document;
        if !(1..=MAX_LYRIC_LINES).contains(&doc.lines.len())
            || self.style != self.style.validated()
            || self.style.font_family.chars().any(char::is_control)
            || [&doc.title, &doc.artist, &doc.album]
                .into_iter()
                .flatten()
                .any(|text| check_text(text).is_err())
        {
            return false;
        }
        if let Some(binding) = self.binding {
            let base = u32::from(binding.track_id) * 64;
            if !crate::workspace::STAGE_LAYERS.contains(&binding.track_id)
                || binding.clip_id.is_some_and(|id| {
                    !(base..base + u32::from(columns.min(crate::workspace::MAX_STAGE_COLUMNS))).contains(&id)
                })
            {
                return false;
            }
        }
        let mut bytes = 0;
        let mut previous = 0;
        for line in &doc.lines {
            if line.at_ms < previous || check_text(&line.text).is_err() {
                return false;
            }
            previous = line.at_ms;
            bytes += line.text.len();
            if bytes > MAX_LYRIC_TEXT_BYTES {
                return false;
            }
        }
        true
    }

    pub fn set_binding(&mut self, binding: Option<LyricBinding>) {
        self.binding = binding;
        self.hide();
    }

    /// Selects a row for the next trigger without showing it on Program.
    pub fn select_line(&mut self, index: usize) -> bool {
        if index >= self.document.lines.len() {
            return false;
        }
        self.selected_line = index;
        true
    }

    /// Manual pad behavior: first press shows the selected row; subsequent
    /// presses advance exactly one row. At end-of-document, the next press
    /// hides it; the following press starts again at row zero.
    pub fn trigger_manual(&mut self) -> Option<&str> {
        if self.document.lines.is_empty() {
            self.visible_line = None;
            self.selected_line = 0;
            return None;
        }
        let next = match self.visible_line {
            None => self.selected_line.min(self.document.lines.len() - 1),
            Some(index) if index < self.document.lines.len() - 1 => index + 1,
            Some(_) => {
                self.visible_line = None;
                self.selected_line = 0;
                return None;
            }
        };
        self.visible_line = Some(next);
        self.selected_line = next;
        self.current_text()
    }

    /// Shows one specific row immediately, preserving all other document data.
    pub fn trigger_line(&mut self, index: usize) -> Option<&str> {
        if index >= self.document.lines.len() {
            return None;
        }
        self.selected_line = index;
        self.visible_line = Some(index);
        self.current_text()
    }

    pub fn current_text(&self) -> Option<&str> {
        self.visible_line
            .and_then(|index| self.document.lines.get(index))
            .map(|line| line.text.as_str())
    }

    /// Synchronizes from media time only when playback-follow is explicitly
    /// enabled. It does not infer a clock, start a player, or enable itself on
    /// import. At positions before the first lyric, the overlay is hidden.
    pub fn update_from_playback_position(&mut self, position_ms: u64) -> Option<&str> {
        if !self.follow_playback {
            return self.current_text();
        }
        let line = self
            .document
            .lines
            .partition_point(|row| row.at_ms <= position_ms);
        if line == 0 {
            self.visible_line = None;
            return None;
        }
        self.visible_line = Some(line - 1);
        self.current_text()
    }

    /// Clears only the active on-stage lyric. The imported text and style stay
    /// editable and can be triggered again without re-importing.
    pub fn hide(&mut self) {
        self.visible_line = None;
    }

    /// Preview can project a bound lane switch without changing Program.
    pub fn clears_on_trigger(&self, track_id: u16, clip_id: u32) -> bool {
        self.binding.is_some_and(|binding| {
            binding.track_id == track_id
                && binding.clear_on_other_clip_on_track
                && binding.clip_id != Some(clip_id)
        })
    }

    /// A bound clip remains active when it is retriggered; another clip
    /// on the bound track can explicitly clear it.
    pub fn on_clip_triggered(&mut self, track_id: u16, clip_id: u32) -> bool {
        let should_clear = self.clears_on_trigger(track_id, clip_id);
        if should_clear {
            self.hide();
        }
        should_clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_metadata_offsets_unicode_and_multi_timestamp_rows() {
        let doc = parse_lrc(
            "\u{feff}[ti:夜航]\n[ar:歌手 A]\n[al:Live]\n[offset:+120]\n[00:01.2][00:02.34]霓虹再亮一点\n[00:00.05]先开场\n",
        )
        .unwrap();
        assert_eq!(doc.title.as_deref(), Some("夜航"));
        assert_eq!(doc.artist.as_deref(), Some("歌手 A"));
        assert_eq!(doc.album.as_deref(), Some("Live"));
        assert_eq!(
            doc.lines[0],
            LyricLine {
                at_ms: 170,
                text: "先开场".into()
            }
        );
        assert_eq!(
            doc.lines[1],
            LyricLine {
                at_ms: 1_320,
                text: "霓虹再亮一点".into()
            }
        );
        assert_eq!(
            doc.lines[2],
            LyricLine {
                at_ms: 2_460,
                text: "霓虹再亮一点".into()
            }
        );
    }

    #[test]
    fn enhanced_lrc_hides_word_clock_tags_but_preserves_literal_text() {
        let doc = parse_lrc(
            "[00:01.00]<00:01.000>A <00:01.5>B<00:01.9>\n[00:02]<label> <3 <00:02.1>末<00:60>\n[00:03]<00:03.00>",
        )
        .unwrap();
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(doc.lines[0].text, "A B");
        assert_eq!(doc.lines[1].text, "<label> <3 末<00:60>");
    }

    #[test]
    fn malformed_timestamps_and_blank_rows_are_skipped() {
        let doc = parse_lrc(
            "[00:60.00]invalid seconds\n[1:04.x]bad fraction\n[00:04.1]valid\n[00:05.00]\nnot lrc\n[broken]oops\n",
        )
        .unwrap();
        assert_eq!(
            doc.lines,
            vec![LyricLine {
                at_ms: 4_100,
                text: "valid".into()
            }]
        );
    }

    #[test]
    fn negative_offsets_clamp_at_zero_and_large_minute_values_work() {
        let doc = parse_lrc("[offset:-900]\n[00:00.20]start\n[120:00.00]long\n").unwrap();
        assert_eq!(doc.lines[0].at_ms, 0);
        assert_eq!(doc.lines[1].at_ms, 7_199_100);
    }

    #[test]
    fn imports_refuse_oversized_files() {
        let large = "x".repeat(MAX_LRC_BYTES + 1);
        assert!(matches!(
            parse_lrc(&large),
            Err(LrcError::TooManyBytes { .. })
        ));
    }

    #[test]
    fn offset_at_end_applies_once_and_ties_keep_input_order() {
        let doc = parse_lrc("[00:02]A\r[offset:90]\r[00:01]B\r[00:03]C\r[offset:-2000]").unwrap();
        let rows: Vec<_> = doc
            .lines
            .iter()
            .map(|l| (l.at_ms, l.text.as_str()))
            .collect();
        assert_eq!(rows, vec![(0, "A"), (0, "B"), (1000, "C")]);
    }

    #[test]
    fn bounds_are_checked_before_expanding_repeated_timestamps() {
        let stamps = "[00:01]".repeat(MAX_LYRIC_LINES + 1);
        assert_eq!(parse_lrc(&(stamps + "x")), Err(LrcError::TooManyLines));
        let stamps = "[00:01]".repeat(MAX_LYRIC_TEXT_BYTES / MAX_LYRIC_CHARS + 1);
        let line = "a".repeat(MAX_LYRIC_CHARS);
        assert_eq!(parse_lrc(&(stamps + &line)), Err(LrcError::ExpandedTooLong));
        assert_eq!(
            parse_lrc(&format!("[00:00]{line}x")),
            Err(LrcError::TextTooLong)
        );
        assert_eq!(parse_lrc("[00:00]A\0B"), Err(LrcError::InvalidText));
        let rows = "[00:00]x\n".repeat(MAX_LYRIC_LINES);
        assert!(LyricVisual::new(parse_lrc(&rows).unwrap()).valid());
        assert_eq!(parse_lrc(&(rows + "[00:01]y")), Err(LrcError::TooManyLines));
    }

    #[test]
    fn reads_utf8_and_bom_utf16_and_rejects_invalid_or_large_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.LRC");
        let text = "[00:00]行1🎛";
        let expected = parse_lrc(text).unwrap();
        for bytes in [
            text.as_bytes().to_vec(),
            format!("\u{feff}{text}").into_bytes(),
            format!("\u{feff}{text}")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect(),
            format!("\u{feff}{text}")
                .encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect(),
        ] {
            std::fs::write(&file, bytes).unwrap();
            assert_eq!(read_lrc(&file).unwrap(), expected);
        }
        for bytes in [
            &b"[ti:title]"[..],
            b"\xff",
            b"\xff\xfe\x00",
            b"\xfe\xff\xd8\x00",
        ] {
            std::fs::write(&file, bytes).unwrap();
            assert!(read_lrc(&file).is_err());
        }
        std::fs::File::create(&file)
            .unwrap()
            .set_len(MAX_LRC_BYTES as u64 + 1)
            .unwrap();
        assert!(read_lrc(&file).is_err());
    }

    #[test]
    fn authored_state_rejects_invalid_edits_but_ignores_the_live_cursor() {
        let mut v = sample_visual();
        v.set_binding(Some(LyricBinding {
            track_id: 3,
            clip_id: Some(3 * 64 + 2),
            clear_on_other_clip_on_track: true,
        }));
        let authored = v.clone();
        v.trigger_line(1);
        v.follow_playback = true;
        assert!(v.valid());
        assert_eq!(v.authored(), authored);
        assert_eq!(
            serde_json::from_str::<LyricVisual>(&serde_json::to_string(&v).unwrap()).unwrap(),
            authored
        );
        v.binding.as_mut().unwrap().clip_id = Some(64);
        assert!(!v.valid());
        v.binding = None;
        v.style.font_size_px = f32::INFINITY;
        assert!(!v.valid());
        v.style = LyricStyle::default();
        v.document.lines.swap(0, 1);
        assert!(!v.valid());
        v.document.lines.clear();
        assert!(!v.valid());
    }

    #[test]
    fn style_validation_clamps_values_and_replaces_nan() {
        let style = LyricStyle {
            font_family: "   ".into(),
            font_size_px: f32::NAN,
            color: [2.0, -1.0, f32::INFINITY, 0.4],
            position: [-0.2, 1.4],
            ..Default::default()
        };
        let style = style.validated();
        assert_eq!(style.font_family, "sans-serif");
        assert_eq!(style.font_size_px, 52.0);
        assert_eq!(style.color, [1.0, 0.0, 1.0, 0.4]);
        assert_eq!(style.position, [0.0, 1.0]);
    }

    fn sample_visual() -> LyricVisual {
        LyricVisual::new(LrcDocument {
            lines: vec![
                LyricLine {
                    at_ms: 0,
                    text: "One".into(),
                },
                LyricLine {
                    at_ms: 1_000,
                    text: "Two".into(),
                },
            ],
            ..LrcDocument::default()
        })
    }

    #[test]
    fn manual_trigger_shows_first_then_advances_then_hides_and_restarts() {
        let mut lyrics = sample_visual();
        assert!(!lyrics.follow_playback);
        assert_eq!(lyrics.current_text(), None);
        assert_eq!(lyrics.trigger_manual(), Some("One"));
        assert_eq!(lyrics.trigger_manual(), Some("Two"));
        assert_eq!(lyrics.trigger_manual(), None);
        assert_eq!(lyrics.current_text(), None);
        assert_eq!(lyrics.trigger_manual(), Some("One"));
    }

    #[test]
    fn selecting_a_line_does_not_show_it_until_a_manual_trigger() {
        let mut lyrics = sample_visual();
        assert!(lyrics.select_line(1));
        assert_eq!(lyrics.current_text(), None);
        assert_eq!(lyrics.trigger_manual(), Some("Two"));
    }

    #[test]
    fn specific_line_trigger_and_clear_are_explicit() {
        let mut lyrics = sample_visual();
        assert_eq!(lyrics.trigger_line(1), Some("Two"));
        assert_eq!(lyrics.trigger_line(2), None);
        assert_eq!(lyrics.current_text(), Some("Two"));
        lyrics.hide();
        assert_eq!(lyrics.current_text(), None);
        assert_eq!(lyrics.trigger_manual(), Some("Two"));
    }

    #[test]
    fn playback_follow_is_opt_in_and_uses_lrc_timestamps() {
        let mut lyrics = sample_visual();
        lyrics.document.lines[0].at_ms = 1_000;
        lyrics.document.lines[1].at_ms = 2_000;
        assert_eq!(lyrics.update_from_playback_position(1_500), None);
        lyrics.follow_playback = true;
        assert_eq!(lyrics.update_from_playback_position(500), None);
        assert_eq!(lyrics.update_from_playback_position(1_500), Some("One"));
        assert_eq!(lyrics.update_from_playback_position(2_500), Some("Two"));
        assert_eq!(lyrics.update_from_playback_position(0), None);
    }

    #[test]
    fn same_track_other_clip_can_clear_but_unrelated_track_does_not() {
        let mut lyrics = sample_visual();
        lyrics.set_binding(Some(LyricBinding {
            track_id: 3,
            clip_id: Some(42),
            clear_on_other_clip_on_track: true,
        }));
        lyrics.trigger_manual();
        assert!(lyrics.clears_on_trigger(3, 43));
        assert_eq!(lyrics.current_text(), Some("One"));
        assert!(!lyrics.on_clip_triggered(4, 99));
        assert_eq!(lyrics.current_text(), Some("One"));
        assert!(!lyrics.on_clip_triggered(3, 42));
        assert_eq!(lyrics.current_text(), Some("One"));
        assert!(lyrics.on_clip_triggered(3, 43));
        assert_eq!(lyrics.current_text(), None);
    }

    #[test]
    fn changing_binding_hides_current_line_but_preserves_lrc() {
        let mut lyrics = sample_visual();
        lyrics.trigger_manual();
        lyrics.set_binding(Some(LyricBinding {
            track_id: 1,
            clip_id: None,
            clear_on_other_clip_on_track: true,
        }));
        assert_eq!(lyrics.document.lines.len(), 2);
        assert_eq!(lyrics.current_text(), None);
    }
}
