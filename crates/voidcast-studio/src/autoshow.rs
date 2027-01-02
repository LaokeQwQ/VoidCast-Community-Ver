//! Offline, deterministic visual timeline. Planning has no access to the
//! renderer, filesystem or live transport. A cue addresses stable L1–L4
//! tracks, not the current paint order, selection or deck viewport.
use crate::{
    msg::{self, desk},
    workspace::{StudioWorkspace, MAX_STAGE_COLUMNS, STAGE_LAYERS},
};
use serde::{Deserialize, Serialize};
use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

mod catalog;
mod edit;
mod plan;
#[cfg(test)]
mod tests;
pub use catalog::{visual as is_visual, Preferences};
pub use edit::Edit;
use edit::History;

const MAX_DURATION_MS: u32 = 7_200_000;
const MAX_BEATS: usize = 36_000;
const MAX_SECTIONS: usize = 512;
const MAX_CUES: usize = 4096;
// Leave room for the rest of a portable project (clips, lyrics, racks).
const PLAN_BYTES: usize = 490 * 1024;
const SCHEMA: u8 = 1;

macro_rules! choices {
    ($kind:ident, $count:literal, $($name:ident => $label:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $kind { $($name),+ }
        impl $kind {
            pub const ALL: [Self; $count] = [$(Self::$name),+];
            pub const fn label(self, english: bool) -> &'static str {
                msg::get(english, match self { $(Self::$name => desk::$label),+ })
            }
        }
    }
}
choices!(Style, 8,
    Techno => AUTO_CORE_STYLE_TECHNO, Edm => AUTO_CORE_STYLE_EDM,
    House => AUTO_CORE_STYLE_HOUSE, Trap => AUTO_CORE_STYLE_TRAP,
    Guofeng => AUTO_CORE_STYLE_GUOFENG, Livehouse => AUTO_CORE_STYLE_LIVEHOUSE,
    Corporate => AUTO_CORE_STYLE_CORPORATE, Ambient => AUTO_CORE_STYLE_AMBIENT,
);
choices!(SectionKind, 5,
    Intro => AUTO_CORE_SECTION_INTRO, BuildUp => AUTO_CORE_SECTION_BUILD,
    Drop => AUTO_CORE_SECTION_DROP, Breakdown => AUTO_CORE_SECTION_BREAK,
    Outro => AUTO_CORE_SECTION_OUTRO,
);
choices!(Transition, 2, Cut => AUTO_CORE_CUT, Fade => AUTO_CORE_FADE);
choices!(AutoFx, 5, Off => AUTO_CORE_FX_OFF, Bloom => AUTO_CORE_FX_BLOOM,
    Mirror => AUTO_CORE_FX_MIRROR, Glitch => AUTO_CORE_FX_GLITCH,
    Kaleidoscope => AUTO_CORE_FX_KALEIDO,
);

macro_rules! diagnostics {
    ($($name:ident => $label:ident),+ $(,)?) => {
        $(const $name: &str = desk::$label.1;)+
        /// Headless callers get an actionable English error. The UI chooses
        /// the locale at display time, without persisting translated strings.
        pub fn message(error: &str, english: bool) -> &str {
            match error {
                $($name => msg::get(english, desk::$label),)+
                other => other,
            }
        }
    }
}
diagnostics!(
    BAD_SONG => AUTO_CORE_BAD_SONG, BAD_SECTION => AUTO_CORE_BAD_SECTION,
    BAD_LAYOUT => AUTO_CORE_BAD_LAYOUT, BAD_RANGE => AUTO_CORE_BAD_RANGE,
    NO_MEDIA => AUTO_CORE_NO_MEDIA, MISSING => AUTO_CORE_MISSING,
    EMPTY_LAYER => AUTO_CORE_EMPTY_LAYER, LOCKED => AUTO_CORE_LOCKED,
    BAD_EDIT => AUTO_CORE_BAD_EDIT, BLACK => AUTO_CORE_BLACK,
    OVERSIZE => AUTO_CORE_OVERSIZE, BAD_TIME => AUTO_CORE_BAD_TIME,
);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub start_ms: u32,
    /// Exclusive. Ranges tile the entire song without gaps.
    pub end_ms: u32,
    pub kind: SectionKind,
    pub energy: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SongAnalysis {
    pub duration_ms: u32,
    pub bpm: f32,
    /// Absolute beat grid, which may drift or change tempo. Empty means
    /// a fixed-tempo fallback anchored to each section downbeat.
    pub beats_ms: Vec<u32>,
    /// Explicit 4/4 downbeat in the first four grid pulses. None keeps the
    /// original segment-relative scheduling, including pre-calibration shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar_origin: Option<u8>,
    /// Uniform samples in [0, 1]; never audio samples, paths or titles.
    pub energy: Vec<f32>,
    pub segments: Vec<Segment>,
}

fn unit(value: f32) -> bool {
    (0.0..=1.0).contains(&value)
}

impl SongAnalysis {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_DURATION_MS).contains(&self.duration_ms)
            || !(20.0..=300.0).contains(&self.bpm)
            || self.beats_ms.len() > MAX_BEATS
            || self.bar_origin.is_some_and(|p| p >= 4 || self.beats_ms.len() < 4)
            || self
                .beats_ms
                .last()
                .is_some_and(|&ms| ms >= self.duration_ms)
            || self.beats_ms.windows(2).any(|b| b[0] >= b[1])
            || self.energy.len() > 65_536
            || self.energy.iter().any(|&e| !unit(e))
        {
            return Err(BAD_SONG.into());
        }
        if !(1..=MAX_SECTIONS).contains(&self.segments.len()) {
            return Err(BAD_SECTION.into());
        }
        let mut end = 0;
        for s in &self.segments {
            if s.start_ms != end || s.end_ms <= end || !unit(s.energy) {
                return Err(BAD_SECTION.into());
            }
            end = s.end_ms;
        }
        if end != self.duration_ms {
            return Err(BAD_SECTION.into());
        }
        Ok(())
    }
}

/// Full snapshot at an absolute time. A repeated column holds transport;
/// None means the operator retains that track, not a request to eject it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub at_ms: u32,
    pub columns: [Option<u16>; 4],
    pub opacity: [f32; 4],
    pub transition: Transition,
    pub fade_ms: u32,
    pub fx: AutoFx,
    pub intensity: f32,
}

impl Cue {
    fn validate(&self, width: u16) -> Result<(), String> {
        if self.columns.iter().flatten().any(|&col| col >= width)
            || self.opacity.iter().any(|&v| !unit(v))
            || !unit(self.intensity)
            || (self.fx == AutoFx::Off && self.intensity != 0.)
            || !match self.transition {
                Transition::Cut => self.fade_ms == 0,
                Transition::Fade => (1..=5000).contains(&self.fade_ms),
            }
        {
            return Err(BAD_LAYOUT.into());
        }
        if !self
            .columns
            .iter()
            .zip(self.opacity)
            .any(|(col, opacity)| col.is_some() && opacity > 0.)
        {
            return Err(BLACK.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub segment: Segment,
    pub locked: bool,
    pub layer_locks: [bool; 4],
    pub beats_per_cue: u16,
    pub strength: f32,
    pub cues: Vec<Cue>,
}

impl Section {
    pub fn cue_at(&self, ms: u32) -> Option<&Cue> {
        if ms >= self.segment.end_ms {
            return None;
        }
        let n = self.cues.partition_point(|cue| cue.at_ms <= ms);
        self.cues.get(n.checked_sub(1)?)
    }
}

fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoShow {
    schema: u8,
    pub style: Style,
    pub song: SongAnalysis,
    pub sections: Vec<Section>,
    /// Restricts automatic picks only. Explicit assignments may use any deck.
    #[serde(skip_serializing_if = "Option::is_none")]
    columns: Option<Range<u16>>,
    variation: u32,
    #[serde(skip, default = "next_revision")]
    revision: u64,
    #[serde(skip)]
    history: History,
}

impl PartialEq for AutoShow {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.style == other.style
            && self.song == other.song
            && self.sections == other.sections
            && self.columns == other.columns
            && self.variation == other.variation
    }
}

fn check_range(range: &Option<Range<u16>>, width: u16) -> Result<(), String> {
    if !(1..=MAX_STAGE_COLUMNS).contains(&width)
        || range
            .as_ref()
            .is_some_and(|x| x.is_empty() || x.end > width)
    {
        return Err(BAD_RANGE.into());
    }
    Ok(())
}

impl AutoShow {
    /// Clones and disk snapshots retain neither a live playhead nor devices.
    /// Clones share immutable history; a snapshot drops that history too.
    pub fn snapshot(&self) -> Self {
        Self {
            history: History::default(),
            ..self.clone()
        }
    }

    /// A pack or folder can constrain automatic picks to a subset of decks.
    pub fn column_scope(&self) -> Option<Range<u16>> {
        self.columns.clone()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn section_at(&self, ms: u32) -> Option<usize> {
        let i = self.sections.partition_point(|s| s.segment.end_ms <= ms);
        self.sections
            .get(i)
            .filter(|s| s.segment.start_ms <= ms)
            .map(|_| i)
    }

    pub fn cue_at(&self, ms: u32) -> Option<&Cue> {
        self.sections.get(self.section_at(ms)?)?.cue_at(ms)
    }

    pub fn cues(&self) -> impl Iterator<Item = &Cue> {
        self.sections.iter().flat_map(|s| s.cues.iter())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_columns(MAX_STAGE_COLUMNS)
    }

    /// Structural check for imports and autosave. An unplugged drive must
    /// not make the timeline impossible to save, inspect or relink.
    pub fn validate_columns(&self, columns: u16) -> Result<(), String> {
        check_range(&self.columns, columns)?;
        self.song.validate()?;
        if self.schema != SCHEMA || self.sections.len() != self.song.segments.len() {
            return Err(BAD_LAYOUT.into());
        }
        let mut remaining = MAX_CUES;
        for (s, segment) in self.sections.iter().zip(&self.song.segments) {
            if s.segment != *segment
                || !(1..=128).contains(&s.beats_per_cue)
                || !unit(s.strength)
                || s.cues.first().map(|c| c.at_ms) != Some(segment.start_ms)
            {
                return Err(BAD_LAYOUT.into());
            }
            remaining = remaining.checked_sub(s.cues.len()).ok_or(OVERSIZE)?;
            let mut prev = None;
            for cue in &s.cues {
                if prev.is_some_and(|t| t >= cue.at_ms) || cue.at_ms >= segment.end_ms {
                    return Err(BAD_LAYOUT.into());
                }
                cue.validate(columns)?;
                prev = Some(cue.at_ms);
            }
        }
        Ok(())
    }

    /// Additional pre-playback gate on the current workspace. Device, GPU
    /// and on-air checks still belong to the runtime, not the document.
    pub fn validate_workspace(&self, ws: &StudioWorkspace) -> Result<(), String> {
        self.validate_columns(ws.stage_columns())?;
        if self.first_unavailable(ws).is_some() {
            return Err(MISSING.into());
        }
        Ok(())
    }

    /// First unresolved target in show order, with a zero-based display row
    /// (not the sparse engine layer) and absolute column.
    pub(crate) fn first_unavailable(&self, ws: &StudioWorkspace) -> Option<(u32, u16, u16)> {
        for cue in self.cues() {
            for (row, (layer, col)) in STAGE_LAYERS.into_iter().zip(cue.columns).enumerate() {
                if let Some(col) = col.filter(|&c| !catalog::visual(ws, layer, c)) {
                    return Some((cue.at_ms, row as u16, col));
                }
            }
        }
        None
    }

    // Measure only during creation and explicit edits. The high-frequency
    // autosave validation path above never serializes the timeline.
    pub(crate) fn check_size(&self) -> Result<(), String> {
        if !serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= PLAN_BYTES) {
            return Err(OVERSIZE.into());
        }
        Ok(())
    }
}
