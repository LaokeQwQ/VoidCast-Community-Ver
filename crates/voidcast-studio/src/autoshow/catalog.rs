//! Score only the visual pads already present in the show. Optional GPU
//! hints and opt-in recommendation results never enter the project file.
use super::*;
use crate::smart_assist::{
    compare_bpm,
    materials::{material_id, mood_tags, named_bpm},
    AssetProfile, Feedback, MoodTag, Rgb,
};
use std::collections::HashMap;

#[derive(Default, Clone, Debug)]
pub struct Preferences {
    /// Zero-based absolute columns, end exclusive. None uses all decks on
    /// creation, or the original pack's range on a subsequent regeneration.
    pub columns: Option<Range<u16>>,
    // Keyed by the sparse engine layer (0,1,3,4), not the displayed index.
    hints: HashMap<(u16, u16), Option<Hint>>,
}

#[derive(Clone, Debug)]
struct Hint {
    bpm: Option<f32>,
    moods: Vec<MoodTag>,
    color: Option<Rgb>,
    feedback: Option<Feedback>,
    affinity: f32,
}

impl Preferences {
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn folder_score(
        profile: &AssetProfile,
        feedback: Option<Feedback>,
        affinity: f32,
        style: Style,
        bpm: f32,
    ) -> f32 {
        Hint::from_profile(profile, feedback, affinity).rank(style, bpm, 1.).0
    }

    pub fn exclude(&mut self, layer: u16, column: u16) {
        self.hints.insert((layer, column), None);
    }

    pub fn include(
        &mut self,
        layer: u16,
        column: u16,
        profile: &AssetProfile,
        feedback: Option<Feedback>,
        affinity: f32,
    ) {
        self.hints.insert(
            (layer, column),
            Some(Hint::from_profile(profile, feedback, affinity)),
        );
    }

    pub fn excluded(&self, layer: u16, column: u16) -> bool {
        matches!(self.hints.get(&(layer, column)), Some(None))
    }
}

/// A compatible non-manual visual; never choose an FX macro, blank,
// missing source, or test card as if it were the operator's picture.
pub fn visual(ws: &StudioWorkspace, layer: u16, column: u16) -> bool {
    ws.can_trigger_remote_clip(layer, column)
        && ws.clip_matrix.slot(layer, column).is_some_and(|slot| {
            slot.effect_clip.is_none()
                && match (slot.media_path.as_deref(), slot.shader_kind) {
                    (Some(path), None) => !path.trim().is_empty(),
                    (None, Some(shader)) => shader != 4 && shader < crate::workspace::SHADER_COUNT,
                    _ => false,
                }
        })
}

#[derive(Clone, Copy)]
struct Pick {
    col: u16,
    id: u64,
    affinity: f32,
    motion: f32,
}

pub(super) struct Catalog {
    lanes: [Vec<Pick>; 4],
    /// Lowest available picture in the operator's current paint order.
    pub base: usize,
}

impl Style {
    fn palette(self) -> ([MoodTag; 3], [f32; 3]) {
        use MoodTag::*;
        match self {
            Self::Techno => ([Dark, Driving, Futuristic], [0.14, 0.17, 0.24]),
            Self::Edm => ([Euphoric, Futuristic, Driving], [0.87, 0.17, 0.78]),
            Self::House => ([Playful, Warm, Driving], [0.92, 0.48, 0.19]),
            Self::Trap => ([Dark, Playful, Cold], [0.47, 0.12, 0.64]),
            Self::Guofeng => ([Organic, Dreamy, Warm], [0.82, 0.24, 0.14]),
            Self::Livehouse => ([Driving, Warm, Organic], [0.86, 0.33, 0.07]),
            Self::Corporate => ([Cold, Calm, Futuristic], [0.14, 0.53, 0.83]),
            Self::Ambient => ([Calm, Dreamy, Organic], [0.31, 0.69, 0.72]),
        }
    }
}

impl Hint {
    fn from_profile(profile: &AssetProfile, feedback: Option<Feedback>, affinity: f32) -> Self {
        Self {
            bpm: profile.bpm,
            moods: profile.moods.clone(),
            color: profile.dominant_color,
            feedback,
            affinity: if affinity.is_finite() { affinity.clamp(0., 1.) } else { 0. },
        }
    }

    fn rank(&self, style: Style, bpm: f32, speed: f32) -> (f32, f32) {
        use MoodTag::*;
        let (tags, target) = style.palette();
        let mut rank = self.affinity * 0.55
            + match self.feedback {
                Some(Feedback::Favourite) => 1.6,
                Some(Feedback::Less) => -3.,
                None => 0.,
            };
        for (tag, weight) in tags.into_iter().zip([0.46, 0.32, 0.21]) {
            if self.moods.contains(&tag) {
                rank += weight;
            }
        }
        if let Some(c) = self.color.filter(|c| unit(c.r) && unit(c.g) && unit(c.b)) {
            let error = [c.r, c.g, c.b]
                .into_iter()
                .zip(target)
                .map(|(a, b)| (a - b).abs())
                .sum::<f32>()
                / 3.;
            rank += 0.45 * (1. - 2. * error);
        }
        let speed = if speed.is_finite() {
            speed.abs().clamp(0., 4.)
        } else {
            1.
        };
        let tempo = self.bpm.map(|v| v * speed);
        if let Some(info) = tempo.and_then(|t| compare_bpm(bpm, t)) {
            // Accept halftime/double time. A bad tempo match is worse than
            // an unknown one; never infer BPM from duration or filename digits.
            rank += 0.54 - 0.78 * (info.delta_percent / 12.).min(1.);
        }
        let motion = if self
            .moods
            .iter()
            .any(|tag| matches!(tag, Driving | Euphoric | Playful))
        {
            0.8
        } else if self
            .moods
            .iter()
            .any(|tag| matches!(tag, Calm | Dreamy | Organic))
        {
            0.24
        } else {
            0.5
        };
        (rank, (motion * speed).clamp(0., 1.))
    }
}

impl Catalog {
    pub fn new(
        ws: &StudioWorkspace,
        prefs: &Preferences,
        scope: &Option<Range<u16>>,
        style: Style,
        bpm: f32,
    ) -> Result<Self, String> {
        let width = ws.stage_columns();
        check_range(scope, width)?;
        let range = scope.clone().unwrap_or(0..width);
        let lanes: [Vec<Pick>; 4] = std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            let mut picks = Vec::new();
            for col in range.clone() {
                if prefs.excluded(layer, col) || !visual(ws, layer, col) {
                    continue;
                }
                let Some(slot) = ws.clip_matrix.slot(layer, col) else {
                    continue;
                };
                let Some(id) = material_id(slot.media_path.as_deref(), slot.shader_kind) else {
                    continue;
                };
                let fallback;
                let hint = if let Some(Some(hint)) = prefs.hints.get(&(layer, col)) {
                    hint
                } else {
                    let file = slot
                        .media_path
                        .as_deref()
                        .and_then(|p| p.rsplit(['/', '\\']).next())
                        .unwrap_or("");
                    let description = format!("{} {file}", slot.label);
                    fallback = Hint {
                        bpm: named_bpm(&description),
                        moods: mood_tags(&description, slot.shader_kind, None),
                        color: None,
                        feedback: None,
                        affinity: 0.,
                    };
                    &fallback
                };
                let (affinity, motion) = hint.rank(style, bpm, slot.transport.speed);
                picks.push(Pick {
                    col,
                    id,
                    affinity,
                    motion,
                });
            }
            picks
        });
        let base = ws
            .layer_indices()
            .into_iter()
            .map(usize::from)
            .find(|&i| !lanes[i].is_empty())
            .ok_or(NO_MEDIA)?;
        Ok(Self { lanes, base })
    }

    pub fn has_layer(&self, lane: usize) -> bool {
        self.lanes.get(lane).is_some_and(|v| !v.is_empty())
    }

    /// Rank within the correct track; never rebind a clip onto a different
    /// lane. Penalize repeats and duplicate physical material across tracks.
    pub fn choose(&self, energy: f32, variation: u32, previous: Option<&Cue>) -> [Option<u16>; 4] {
        let mut columns = [None; 4];
        let mut used = [None; 4];
        for step in 0..4 {
            let lane = (self.base + step) % 4;
            let picks = &self.lanes[lane];
            let prior = previous
                .and_then(|c| c.columns[lane])
                .and_then(|col| picks.iter().find(|p| p.col == col));
            let score = |p: &Pick| {
                let mut weight = p.affinity - (p.motion - energy).abs() * 0.65;
                if used.contains(&Some(p.id)) {
                    weight -= 1.4;
                }
                if prior.is_some_and(|old| old.id == p.id) {
                    weight -= 2.6;
                }
                if columns[self.base] == Some(p.col) {
                    weight += 0.17;
                }
                // A reproducible tie-breaker spreads near-equal candidates
                // without any time, device state, or process-local RNG.
                let x = variation.wrapping_mul(0x9e37_79b9)
                    ^ u32::from(p.col).wrapping_mul(0x85eb_ca6b);
                let mix = (x ^ (x >> 16)).wrapping_mul(0xc2b2_ae35);
                weight + ((mix >> 16) as f32 / 65535.) * 0.58
            };
            if let Some(best) = picks.iter().max_by(|a, b| score(a).total_cmp(&score(b))) {
                columns[lane] = Some(best.col);
                used[lane] = Some(best.id);
            }
        }
        columns
    }
}
