//! Explainable, local-only VJ material suggestions.
//!
//! The ranker combines local mix history, BPM, descriptive tags, palette
//! and track role. The optional file inspector supplies coarse rhythm hints,
//! never a claim about a person's emotions. No decoder or network I/O occurs
//! in the ranker. Recommendations always explain their source.

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) mod materials;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) mod memory;
#[cfg(feature = "gpui-ui")]
pub(crate) mod portable;

use serde::{de, Deserialize, Deserializer, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

const MAX_HISTORY_EVENTS: usize = 4_096;
pub const MAX_FEEDBACK: usize = 256;
const MAX_EDITS: usize = 2 * MAX_FEEDBACK;
const MAX_ID_BYTES: usize = 256;
const BPM_WINDOW_OCTAVES: f32 = 0.10;
// A lone tag (or a single old launch) is not perfect evidence. Use the
// weight of a prior use + a proven pairing as a minimum for a full score.
const REFERENCE_WEIGHT: f32 = 0.13 + 0.25;
const RECENCY_HALF_LIFE_MS: f32 = 7.0 * 24.0 * 60.0 * 60.0 * 1_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackRole {
    #[default]
    Material,
    Overlay,
    Effect,
    Lyrics,
    Audio,
}

impl TrackRole {
    pub const ALL: [Self; 5] = [
        Self::Material,
        Self::Overlay,
        Self::Effect,
        Self::Lyrics,
        Self::Audio,
    ];

    pub const fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Material, false) => "素材层",
            (Self::Overlay, false) => "叠加层",
            (Self::Effect, false) => "效果层",
            (Self::Lyrics, false) => "歌词层",
            (Self::Audio, false) => "音频层",
            (Self::Material, true) => "Material",
            (Self::Overlay, true) => "Overlay",
            (Self::Effect, true) => "Effect",
            (Self::Lyrics, true) => "Lyrics",
            (Self::Audio, true) => "Audio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Video,
    Image,
    Generator,
    Effect,
    Lyrics,
    Audio,
}

impl AssetKind {
    pub const fn fits(self, role: TrackRole) -> bool {
        match role {
            TrackRole::Material => matches!(self, Self::Video | Self::Image | Self::Generator),
            TrackRole::Overlay => matches!(
                self,
                Self::Video | Self::Image | Self::Generator | Self::Lyrics
            ),
            TrackRole::Effect => matches!(self, Self::Effect),
            TrackRole::Lyrics => matches!(self, Self::Lyrics),
            TrackRole::Audio => matches!(self, Self::Audio),
        }
    }
}

/// Small, user-editable mood vocabulary. These are descriptive tags, not AI
/// emotion-detection output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoodTag {
    Calm,
    Dark,
    Dreamy,
    Driving,
    Euphoric,
    Playful,
    Warm,
    Cold,
    Organic,
    Futuristic,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgb {
    /// sRGB channel in the inclusive range 0..=1.
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    fn valid(self) -> bool {
        [self.r, self.g, self.b]
            .into_iter()
            .all(|channel| channel.is_finite() && (0.0..=1.0).contains(&channel))
    }
}

/// Extracted or manually authored metadata for a local asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetProfile {
    pub id: String,
    pub label: String,
    pub kind: AssetKind,
    pub bpm: Option<f32>,
    #[serde(default)]
    pub moods: Vec<MoodTag>,
    pub dominant_color: Option<Rgb>,
    pub duration_seconds: Option<f32>,
}

impl AssetProfile {
    fn valid(&self) -> bool {
        !self.id.trim().is_empty()
            && self.bpm.is_none_or(valid_bpm)
            && self.dominant_color.is_none_or(Rgb::valid)
            && self
                .duration_seconds
                .is_none_or(|v| v.is_finite() && v >= 0.0)
    }
}

fn valid_bpm(bpm: f32) -> bool {
    bpm.is_finite() && (20.0..=300.0).contains(&bpm)
}

/// Live, manually supplied context. `anchor_asset_ids` are the other assets
/// currently active in the scene; co-use suggestions are only computed when
/// the user explicitly provides this context.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SuggestionContext {
    pub role: Option<TrackRole>,
    /// Physical row L1–L4, not the renderer’s sparse layer key. Zero = unknown.
    pub layer: u8,
    pub bpm: Option<f32>,
    pub moods: Vec<MoodTag>,
    pub dominant_color: Option<Rgb>,
    pub anchor_asset_ids: Vec<String>,
    pub exclude_asset_ids: Vec<String>,
    pub now_ms: u64,
}

fn is_zero<T: PartialEq + Default>(v: &T) -> bool {
    *v == T::default()
}

/// A coarse local observation, not the duration of the underlying file.
/// Unknown (including legacy records) is not evidence of a quick dismissal.
pub fn dwell_bucket(elapsed_ms: u64) -> u16 {
    match elapsed_ms {
        0 => 0,
        1..=1_999 => 1,
        2_000..=7_999 => 3,
        8_000..=14_999 => 8,
        15_000..=29_999 => 15,
        30_000..=59_999 => 30,
        60_000..=119_999 => 60,
        120_000..=299_999 => 120,
        300_000..=599_999 => 300,
        _ => 600,
    }
}

pub fn bpm_bucket(bpm: Option<f32>) -> u16 {
    bpm.filter(|v| valid_bpm(*v))
        .map_or(0, |v| v.round() as u16)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    Favourite,
    Less,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEvent {
    pub asset_id: String,
    /// User/session-provided stable scene key. `None` does not form an
    /// association and is useful for simple playback-history tracking.
    pub scene_id: Option<String>,
    pub at_ms: u64,
    /// Sources already playing when this one entered the mix. Not extra launches.
    #[serde(
        default,
        deserialize_with = "read_alongside",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub alongside: Vec<String>,
    /// Source immediately replaced on the same layer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Coarse dwell time, rounded show tempo, and physical row at launch.
    /// The zero sentinel lets pre-learning histories retain their old meaning.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dwell: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bpm: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub layer: u8,
}

fn valid_key(id: &str) -> bool {
    id.len() <= MAX_ID_BYTES && !id.trim().is_empty()
}

impl UsageEvent {
    fn valid(&self) -> bool {
        valid_key(&self.asset_id)
            && self
                .scene_id
                .as_deref()
                .is_none_or(|s| s.len() <= MAX_ID_BYTES)
            && self.after.as_deref().is_none_or(valid_key)
            && self.alongside.len() <= 3
            && self.alongside.iter().all(|s| valid_key(s))
            && matches!(self.dwell, 0 | 1 | 3 | 8 | 15 | 30 | 60 | 120 | 300 | 600)
            && matches!(self.bpm, 0 | 20..=300)
            && self.layer <= 4
    }
}

// Enforce caps on imported histories too. Do not reserve an untrusted
// sequence's length, or silently delete older feedback to make it fit.
fn bounded<'de, D, T, const N: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Items<T, const N: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> de::Visitor<'de> for Items<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} local entries")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                if items.len() == N {
                    return Err(de::Error::invalid_length(N + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }
    d.deserialize_seq(Items::<T, N>(std::marker::PhantomData))
}

fn read_events<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<UsageEvent>, D::Error> {
    let events = bounded::<_, UsageEvent, MAX_HISTORY_EVENTS>(d)?;
    if !events.iter().all(UsageEvent::valid) {
        return Err(de::Error::custom("invalid local playback observation"));
    }
    Ok(events)
}

fn read_alongside<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    bounded::<_, String, 3>(d)
}

fn read_feedback<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, Feedback)>, D::Error> {
    let entries = bounded::<_, (String, Feedback), MAX_FEEDBACK>(d)?;
    let mut keys = HashSet::new();
    if entries
        .iter()
        .any(|(id, _)| !valid_key(id) || !keys.insert(id))
    {
        return Err(de::Error::custom("invalid or duplicate local preference"));
    }
    Ok(entries)
}

fn read_edits<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, u64)>, D::Error> {
    let entries = bounded::<_, (String, u64), MAX_EDITS>(d)?;
    let mut keys = HashSet::new();
    if entries
        .iter()
        .any(|(id, _)| !valid_key(id) || !keys.insert(id))
    {
        return Err(de::Error::custom("invalid or duplicate preference edit"));
    }
    Ok(entries)
}

/// User-controlled local history. `enabled` is false by default; while false,
/// events are not recorded and recommendations are withheld. Disabling does
/// not delete previous events; use `clear` for explicit erasure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAffinityHistory {
    pub enabled: bool,
    #[serde(default, deserialize_with = "read_events")]
    events: Vec<UsageEvent>,
    #[serde(
        default,
        deserialize_with = "read_feedback",
        skip_serializing_if = "Vec::is_empty"
    )]
    feedback: Vec<(String, Feedback)>,
    // A timestamp without a preference is an explicit undo. Retain it
    // across manual merges so a second device cannot resurrect a choice.
    #[serde(
        default,
        deserialize_with = "read_edits",
        skip_serializing_if = "Vec::is_empty"
    )]
    edits: Vec<(String, u64)>,
}

impl LocalAffinityHistory {
    pub fn new_enabled() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.feedback.clear();
        self.edits.clear();
    }

    pub fn feedback_count(&self) -> usize {
        self.feedback.len()
    }

    pub fn feedback_entries(&self) -> impl ExactSizeIterator<Item = (&str, Feedback)> + '_ {
        self.feedback
            .iter()
            .map(|(id, value)| (id.as_str(), *value))
    }

    pub fn feedback(&self, asset_id: &str) -> Option<Feedback> {
        self.feedback_entries()
            .find(|(id, _)| *id == asset_id)
            .map(|(_, value)| value)
    }

    /// Explicit preferences are asset-wide, not synthetic plays. None undoes
    /// a choice even when recording is paused. No implicit eviction at capacity.
    pub fn set_feedback(&mut self, asset_id: &str, value: Option<Feedback>) -> bool {
        if !valid_key(asset_id) || (!self.enabled && value.is_some()) {
            return false;
        }
        let existing = self.feedback.iter().position(|(key, _)| key == asset_id);
        match (existing, value) {
            (Some(i), Some(next)) if self.feedback[i].1 != next => self.feedback[i].1 = next,
            (Some(i), None) => {
                self.feedback.remove(i);
            }
            (None, Some(next)) if self.feedback.len() < MAX_FEEDBACK => {
                self.feedback.push((asset_id.to_owned(), next));
            }
            _ => return false,
        }
        true
    }

    #[cfg(any(feature = "gpui-ui", test))]
    fn set_preference(&mut self, id: &str, value: Option<Feedback>, at: u64) -> bool {
        if !self.set_feedback(id, value) {
            return false;
        }
        let prior = self.edits.iter().find(|(k, _)| k == id).map(|e| e.1);
        self.edits.retain(|(k, _)| k != id);
        let stamp = prior.map_or(at, |p| p.saturating_add(1).max(at));
        self.edits.push((id.to_owned(), stamp));
        if self.edits.len() > MAX_EDITS {
            // The preferences themselves never get evicted.
            if let Some((index, _)) = self
                .edits
                .iter()
                .enumerate()
                .filter(|(_, (k, _))| self.feedback(k).is_none())
                .min_by_key(|(_, (_, time))| *time)
            {
                self.edits.remove(index);
            }
        }
        true
    }

    /// Only the matching launch may be closed, and only once. Measure
    /// elapsed time on the caller's monotonic clock, not a file timestamp.
    pub fn finish_use(&mut self, asset_id: &str, started_ms: u64, elapsed_ms: u64) -> bool {
        if !self.enabled || elapsed_ms == 0 {
            return false;
        }
        let Some(event) = self
            .events
            .iter_mut()
            .rev()
            .find(|e| e.asset_id == asset_id && e.at_ms == started_ms)
        else {
            return false;
        };
        if event.dwell != 0 {
            return false;
        }
        event.dwell = dwell_bucket(elapsed_ms);
        true
    }

    /// Records one deliberate asset activation only when the user opted in.
    /// The bounded log drops its oldest event at capacity.
    pub fn record_use(
        &mut self,
        asset_id: impl Into<String>,
        scene_id: Option<&str>,
        at_ms: u64,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        let asset_id = asset_id.into();
        if !valid_key(&asset_id) || scene_id.is_some_and(|s| s.len() > MAX_ID_BYTES) {
            return false;
        }
        if self.events.len() >= MAX_HISTORY_EVENTS {
            self.events.drain(..=self.events.len() - MAX_HISTORY_EVENTS);
        }
        self.events.push(UsageEvent {
            asset_id,
            scene_id: scene_id.map(str::to_owned),
            at_ms,
            alongside: vec![],
            after: None,
            dwell: 0,
            bpm: 0,
            layer: 0,
        });
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BpmRelation {
    Exact,
    Near,
    HalfTime,
    DoubleTime,
    Mismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BpmMatch {
    pub reference_bpm: f32,
    pub asset_bpm: f32,
    /// Asset BPM divided by 0.5, 1, or 2 to show its closest musical tempo
    /// family; this is an advisory value and never changes a live clock.
    pub normalized_asset_bpm: f32,
    pub relation: BpmRelation,
    pub delta_percent: f32,
}

/// Compare an asset tempo with the current music, accepting half/double time.
/// Invalid or absent BPM is not guessed.
pub fn compare_bpm(reference_bpm: f32, asset_bpm: f32) -> Option<BpmMatch> {
    if !valid_bpm(reference_bpm) || !valid_bpm(asset_bpm) {
        return None;
    }
    let ratio = asset_bpm / reference_bpm;
    let (factor, relation) = [
        (1.0_f32, BpmRelation::Exact),
        (0.5, BpmRelation::HalfTime),
        (2.0, BpmRelation::DoubleTime),
    ]
    .into_iter()
    .min_by(|(a, _), (b, _)| (ratio / *a).ln().abs().total_cmp(&(ratio / *b).ln().abs()))?;
    let delta = (ratio / factor).ln().abs();
    let delta_percent = ((ratio / factor) - 1.0).abs() * 100.0;
    let relation = if delta > BPM_WINDOW_OCTAVES {
        BpmRelation::Mismatch
    } else if relation == BpmRelation::Exact && delta_percent > 2.0 {
        BpmRelation::Near
    } else {
        relation
    };
    Some(BpmMatch {
        reference_bpm,
        asset_bpm,
        normalized_asset_bpm: asset_bpm / factor,
        relation,
        delta_percent,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecommendationReason {
    Favourite,
    Less,
    Held {
        times: usize,
    },
    AtTempo {
        bpm: u16,
        times: usize,
    },
    OnLayer {
        layer: u8,
        times: usize,
    },
    Skipped {
        times: usize,
    },
    Tempo(BpmRelation),
    SharedMood(Vec<MoodTag>),
    SimilarPalette {
        similarity_percent: u8,
    },
    UsedBefore {
        count: usize,
    },
    RecentlyUsed {
        hours_ago: u32,
    },
    Followed {
        anchor_asset_id: String,
        times: usize,
    },
    OftenPaired {
        anchor_asset_id: String,
        shared_scenes: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Tentative,
    Supported,
    Strong,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recommendation {
    pub asset: AssetProfile,
    /// Relative score in 0..=1, normalized over signals available for this
    /// context—not a probability of artistic success.
    pub score: f32,
    /// Confidence summarizes evidence quantity, not the score itself.
    pub confidence: Confidence,
    pub reasons: Vec<RecommendationReason>,
}

/// Deterministic, explainable recommendation helper. It never reads files,
/// contacts services, modifies playback or changes BPM.
#[derive(Debug, Clone, Default)]
pub struct SmartAssist;

impl SmartAssist {
    pub fn recommend(
        &self,
        candidates: &[AssetProfile],
        context: &SuggestionContext,
        history: &LocalAffinityHistory,
        limit: usize,
    ) -> Vec<Recommendation> {
        if !history.enabled || limit == 0 {
            return Vec::new();
        }

        let excluded: HashSet<&str> = context
            .exclude_asset_ids
            .iter()
            .map(String::as_str)
            .collect();
        let anchors: HashSet<&str> = context
            .anchor_asset_ids
            .iter()
            .map(String::as_str)
            .collect();
        let mut seen = HashSet::new();
        let index = UsageIndex::build(&history.events, &anchors, context);
        let feedback: HashMap<_, _> = history.feedback_entries().collect();

        let requested: HashSet<MoodTag> = context.moods.iter().copied().collect();
        let mut output = Vec::new();
        for asset in candidates {
            if !asset.valid()
                || !seen.insert(asset.id.as_str())
                || excluded.contains(asset.id.as_str())
                || context.role.is_some_and(|role| !asset.kind.fits(role))
            {
                continue;
            }

            let mut weighted_score = 0.0_f32;
            let mut evidence_weight = 0.0_f32;
            let mut confidence_evidence = 0.0_f32;
            let mut reasons = Vec::new();

            if let (Some(reference), Some(bpm)) = (context.bpm, asset.bpm) {
                if let Some(match_info) = compare_bpm(reference, bpm) {
                    let delta_octaves = (bpm / reference / match_info_factor(match_info.relation))
                        .ln()
                        .abs();
                    let score = (1.0 - delta_octaves / BPM_WINDOW_OCTAVES).clamp(0.0, 1.0);
                    weighted_score += score * 0.28;
                    evidence_weight += 0.28;
                    confidence_evidence += score * 0.25;
                    if score > 0.05 {
                        reasons.push(RecommendationReason::Tempo(match_info.relation));
                    }
                }
            }

            if !context.moods.is_empty() && !asset.moods.is_empty() {
                let shared: BTreeSet<MoodTag> = asset
                    .moods
                    .iter()
                    .copied()
                    .filter(|m| requested.contains(m))
                    .collect();
                let score = shared.len() as f32 / requested.len().max(1) as f32;
                weighted_score += score * 0.22;
                evidence_weight += 0.22;
                confidence_evidence += score * 0.20;
                if !shared.is_empty() {
                    reasons.push(RecommendationReason::SharedMood(
                        shared.into_iter().collect(),
                    ));
                }
            }

            if let (Some(target), Some(candidate)) = (context.dominant_color, asset.dominant_color)
            {
                if target.valid() && candidate.valid() {
                    let dist = ((target.r - candidate.r).powi(2)
                        + (target.g - candidate.g).powi(2)
                        + (target.b - candidate.b).powi(2))
                    .sqrt();
                    let score = (1.0 - dist / 3.0_f32.sqrt()).clamp(0.0, 1.0);
                    weighted_score += score * 0.12;
                    evidence_weight += 0.12;
                    confidence_evidence += score * 0.10;
                    if score > 0.60 {
                        reasons.push(RecommendationReason::SimilarPalette {
                            similarity_percent: (score * 100.0).round() as u8,
                        });
                    }
                }
            }

            let preference = feedback.get(asset.id.as_str()).copied();
            let stats = index.stats.get(asset.id.as_str());
            let intrinsic = weighted_score / evidence_weight.max(REFERENCE_WEIGHT);
            if let Some(usage_count) = stats.map(|s| s.count).filter(|&n| n > 0) {
                // Three genuine launches suffice. A fixture played every night
                // cannot crowd out new material by accumulating thousands more.
                let score = (usage_count.min(3) as f32 / 3.).sqrt();
                weighted_score += score * 0.13;
                evidence_weight += 0.13;
                confidence_evidence += score * 0.15;
                reasons.push(RecommendationReason::UsedBefore { count: usage_count });
            }

            if let Some((anchor_asset_id, times)) = strongest(&index.followed, &asset.id) {
                // One transition is useful but weaker than a repeated pattern.
                let score = (times as f32 / 3.).min(1.);
                weighted_score += score * 0.25;
                evidence_weight += 0.25;
                confidence_evidence += score * 0.30;
                reasons.push(RecommendationReason::Followed {
                    anchor_asset_id: anchor_asset_id.to_owned(),
                    times,
                });
            }

            if let Some((anchor_asset_id, shared_scenes)) = strongest(&index.paired, &asset.id) {
                let score = (shared_scenes as f32 / 3.0).clamp(0.0, 1.0);
                weighted_score += score * 0.25;
                evidence_weight += 0.25;
                confidence_evidence += score * 0.30;
                reasons.push(RecommendationReason::OftenPaired {
                    anchor_asset_id: anchor_asset_id.to_owned(),
                    shared_scenes,
                });
            }

            // Never emit a seemingly smart choice without at least one visible
            // matching/relationship reason. A completely cold asset stays quiet.
            if reasons.is_empty() && preference != Some(Feedback::Favourite) {
                continue;
            }
            // A weak single launch must not *reduce* a matching cold-start
            // score; deliberate negative signals below can still reduce it.
            let mut score = intrinsic.max(weighted_score / evidence_weight.max(REFERENCE_WEIGHT));
            let mut attenuation = 1.;
            if let Some(stats) = stats {
                if stats.held > 0 {
                    let held = (stats.hold_credit / 3.).min(1.).sqrt();
                    score += held * 0.18;
                    confidence_evidence += held * 0.15;
                    reasons.push(RecommendationReason::Held { times: stats.held });
                }
                if let Some((bpm, times)) = stats.closest_tempo(bpm_bucket(context.bpm)) {
                    // This is the actual historical show tempo, never a claim
                    // about the asset's own BPM or an invented average.
                    score += 0.16 * (times.min(3) as f32 / 3.).sqrt();
                    confidence_evidence += 0.12;
                    reasons.push(RecommendationReason::AtTempo { bpm, times });
                }
                if stats.same_layer > 0 {
                    score += 0.11 * (stats.same_layer.min(3) as f32 / 3.).sqrt();
                    confidence_evidence += 0.08;
                    reasons.push(RecommendationReason::OnLayer {
                        layer: context.layer,
                        times: stats.same_layer,
                    });
                }
                if stats.skipped > 0 && preference != Some(Feedback::Favourite) {
                    // An isolated quick switch should not erase an established
                    // pattern. A run of them is not a positive popularity signal.
                    attenuation *=
                        1. - 0.9 * stats.skipped as f32 / (stats.count + stats.skipped) as f32;
                    reasons.push(RecommendationReason::Skipped {
                        times: stats.skipped,
                    });
                }
                if let Some((at_ms, dwell)) = stats.last {
                    let age = context.now_ms - at_ms;
                    let freshness = (-(age as f32) / RECENCY_HALF_LIFE_MS).exp();
                    if freshness > 0.05 {
                        reasons.push(RecommendationReason::RecentlyUsed {
                            hours_ago: (age / 3_600_000).min(u32::MAX as u64) as u32,
                        });
                        if dwell != 1 {
                            score += freshness * 0.07;
                            confidence_evidence += freshness * 0.08;
                        }
                    }
                    let since_exit = age.saturating_sub(u64::from(dwell) * 1_000);
                    let recovery = (since_exit as f32 / 120_000.).min(1.);
                    attenuation *= 0.18 + 0.82 * recovery;
                    if dwell == 1 && preference != Some(Feedback::Favourite) {
                        attenuation *= 0.4 + 0.6 * recovery;
                    }
                }
            }
            match preference {
                Some(Feedback::Favourite) => {
                    score = 0.83 + score * 0.64;
                    confidence_evidence += 0.3;
                    reasons.push(RecommendationReason::Favourite);
                }
                Some(Feedback::Less) => {
                    attenuation *= 0.08;
                    reasons.push(RecommendationReason::Less);
                }
                None => {}
            }
            let score = score * attenuation;
            let evidence_ratio = (confidence_evidence * attenuation).clamp(0.0, 1.0);
            let confidence = if evidence_ratio >= 0.62 {
                Confidence::Strong
            } else if evidence_ratio >= 0.28 {
                Confidence::Supported
            } else {
                Confidence::Tentative
            };
            output.push(Recommendation {
                asset: asset.clone(),
                score,
                confidence,
                reasons,
            });
        }

        output.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.asset.id.cmp(&b.asset.id))
        });
        output.truncate(limit);
        // Reserve headroom for several independent matches rather than
        // clipping all good choices to the same score and sorting by ID.
        let top = output.first().map_or(1., |r| r.score.max(1.));
        for item in &mut output {
            item.score /= top;
        }
        output
    }
}

fn match_info_factor(relation: BpmRelation) -> f32 {
    match relation {
        BpmRelation::Exact | BpmRelation::Near => 1.0,
        BpmRelation::HalfTime => 0.5,
        BpmRelation::DoubleTime => 2.0,
        BpmRelation::Mismatch => 1.0,
    }
}

// Compute history statistics once for the entire rack, not once per candidate.
// Indexed relationships are restricted to currently visible anchors. Ties use
// stable IDs so the explanation does not change between refreshes.
type Relationships<'a> = HashMap<&'a str, HashMap<&'a str, usize>>;

fn strongest<'a>(links: &Relationships<'a>, asset: &str) -> Option<(&'a str, usize)> {
    links
        .get(asset)?
        .iter()
        .map(|(&id, &count)| (id, count))
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
}

#[derive(Default)]
struct UsageStats {
    count: usize,
    skipped: usize,
    held: usize,
    hold_credit: f32,
    same_layer: usize,
    tempos: HashMap<u16, usize>,
    last: Option<(u64, u16)>,
}

impl UsageStats {
    fn closest_tempo(&self, target: u16) -> Option<(u16, usize)> {
        self.tempos
            .iter()
            .map(|(&bpm, &times)| (bpm, times))
            .min_by_key(|&(bpm, times)| (std::cmp::Reverse(times), bpm.abs_diff(target), bpm))
    }

    fn observe(&mut self, event: &UsageEvent, layer: u8, tempo: u16, now: u64) {
        if now > 0 && event.at_ms > 0 && self.last.is_none_or(|(at, _)| at <= event.at_ms) {
            self.last = Some((event.at_ms, event.dwell));
        }
        if event.dwell == 1 {
            self.skipped += 1;
            return;
        }
        self.count += 1;
        if event.dwell < 8 {
            return;
        }
        self.held += 1;
        // Saturate at thirty seconds per observation: unattended loops do
        // not carry more weight than repeated deliberate returns.
        self.hold_credit += match event.dwell {
            8 => 0.5,
            15 => 0.75,
            _ => 1.,
        };
        if (1..=4).contains(&layer) && event.layer == layer {
            self.same_layer += 1;
        }
        if tempo > 0 && u32::from(event.bpm.abs_diff(tempo)) * 100 <= u32::from(tempo) * 4 {
            *self.tempos.entry(event.bpm).or_default() += 1;
        }
    }
}

#[derive(Default)]
struct UsageIndex<'a> {
    stats: HashMap<&'a str, UsageStats>,
    paired: Relationships<'a>,
    followed: Relationships<'a>,
}

impl<'a> UsageIndex<'a> {
    fn build(
        events: &'a [UsageEvent],
        anchors: &HashSet<&str>,
        context: &SuggestionContext,
    ) -> Self {
        let mut result = Self::default();
        let mut scenes: HashMap<&str, HashSet<&str>> = HashMap::new();
        let tempo = bpm_bucket(context.bpm);
        for event in events {
            if context.now_ms > 0 && event.at_ms > context.now_ms {
                continue;
            }
            let id = event.asset_id.as_str();
            result.stats.entry(id).or_default().observe(
                event,
                context.layer,
                tempo,
                context.now_ms,
            );
            if anchors.is_empty() || event.dwell == 1 {
                continue;
            }
            if let Some(scene) = event.scene_id.as_deref() {
                scenes.entry(scene).or_default().insert(id);
            }
            if let Some(prior) = event.after.as_deref().filter(|prev| anchors.contains(prev)) {
                *result
                    .followed
                    .entry(id)
                    .or_default()
                    .entry(prior)
                    .or_default() += 1;
            }
            for other in event.alongside.iter().map(String::as_str) {
                if anchors.contains(other) {
                    *result
                        .paired
                        .entry(id)
                        .or_default()
                        .entry(other)
                        .or_default() += 1;
                }
                if anchors.contains(id) {
                    *result
                        .paired
                        .entry(other)
                        .or_default()
                        .entry(id)
                        .or_default() += 1;
                }
            }
        }
        for members in scenes.values() {
            for &anchor in members.iter().filter(|&&id| anchors.contains(id)) {
                for &candidate in members {
                    if candidate != anchor {
                        *result
                            .paired
                            .entry(candidate)
                            .or_default()
                            .entry(anchor)
                            .or_default() += 1;
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str, bpm: Option<f32>, moods: &[MoodTag]) -> AssetProfile {
        AssetProfile {
            id: id.into(),
            label: id.into(),
            kind: AssetKind::Video,
            bpm,
            moods: moods.to_vec(),
            dominant_color: None,
            duration_seconds: Some(8.0),
        }
    }

    fn play(h: &mut LocalAffinityHistory, id: &str, at: u64, bpm: u16, layer: u8, elapsed: u64) {
        assert!(h.record_use(id, None, at));
        let e = h.events.last_mut().unwrap();
        e.bpm = bpm;
        e.layer = layer;
        assert!(h.finish_use(id, at, elapsed));
    }

    #[test]
    fn legacy_use_is_neither_a_skip_nor_a_learned_duration_tempo_or_layer() {
        let old = serde_json::json!({
            "enabled": true, "events": [{"asset_id":"old","scene_id":null,"at_ms":12}]
        });
        let history: LocalAffinityHistory = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&history).unwrap(), old);
        let ctx = SuggestionContext {
            layer: 1,
            bpm: Some(128.),
            ..Default::default()
        };
        let out = SmartAssist.recommend(&[video("old", None, &[])], &ctx, &history, 1);
        assert_eq!(
            out[0].reasons,
            [RecommendationReason::UsedBefore { count: 1 }]
        );
    }

    #[test]
    fn dwell_only_closes_the_exact_launch_once_and_never_uses_a_file_duration() {
        let mut h = LocalAffinityHistory::new_enabled();
        h.record_use("loop", None, 100);
        h.record_use("loop", None, 200);
        assert!(!h.finish_use("other", 100, 8_000));
        assert!(!h.finish_use("loop", 150, 8_000));
        assert!(!h.finish_use("loop", 100, 0));
        h.enabled = false;
        assert!(!h.finish_use("loop", 100, 8_000));
        h.enabled = true;
        assert!(h.finish_use("loop", 100, 1_220));
        assert!(!h.finish_use("loop", 100, 9_000));
        assert_eq!((h.events[0].dwell, h.events[1].dwell), (1, 0));
        assert!(h.finish_use("loop", 200, u64::MAX));
        assert_eq!(h.events[1].dwell, 600);
        assert_eq!(
            [0, 1_999, 2_000, 7_999, 8_000, 16_000].map(dwell_bucket),
            [0, 1, 3, 3, 8, 15]
        );
        assert_eq!(
            [None, Some(f32::NAN), Some(301.), Some(127.9)].map(bpm_bucket),
            [0, 0, 0, 128]
        );
        h.clear();
        assert!(!h.finish_use("loop", 100, 500));
    }

    #[test]
    fn sustained_plays_learn_the_actual_tempo_and_row_not_the_most_popular_clip() {
        let mut h = LocalAffinityHistory::new_enabled();
        for at in 1..=80 {
            play(&mut h, "common", at, 93, 1, 40_000);
        }
        for (at, tempo) in [(81, 127), (82, 129), (83, 127)] {
            play(&mut h, "fit", at, tempo, 3, 25_000);
        }
        let ctx = SuggestionContext {
            layer: 3,
            bpm: Some(128.),
            ..Default::default()
        };
        let mut candidates = [video("common", None, &[]), video("fit", None, &[])];
        let rank = |items: &[AssetProfile], ctx: &SuggestionContext| {
            SmartAssist.recommend(items, ctx, &h, 3)
        };
        let out = rank(&candidates, &ctx);
        assert_eq!(out[0].asset.id, "fit");
        assert!(out[0].score > out[1].score);
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::Held { times: 3 }));
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::AtTempo { bpm: 127, times: 2 }));
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::OnLayer { layer: 3, times: 3 }));
        candidates.reverse();
        assert_eq!(rank(&candidates, &ctx), out);
        let alternate = SuggestionContext {
            layer: 1,
            bpm: Some(93.),
            ..Default::default()
        };
        assert_eq!(rank(&candidates, &alternate)[0].asset.id, "common");
        for r in rank(&candidates, &SuggestionContext::default()) {
            assert!(!r.reasons.iter().any(|reason| matches!(
                reason,
                RecommendationReason::AtTempo { .. } | RecommendationReason::OnLayer { .. }
            )));
        }
    }

    #[test]
    fn rapid_switches_do_not_teach_positive_relations_or_bury_fresh_matches() {
        use RecommendationReason::*;
        let mut h = LocalAffinityHistory::new_enabled();
        for at in 1..=100 {
            play(&mut h, "quick", at, 128, 2, 1_000);
            let e = h.events.last_mut().unwrap();
            e.alongside.push("mix".into());
            e.after = Some("mix".into());
        }
        play(&mut h, "just", 980_000, 128, 2, 15_000);
        play(&mut h, "future", 1_100_000, 128, 2, 30_000);
        let mut ctx = SuggestionContext {
            layer: 2,
            bpm: Some(128.),
            now_ms: 1_000_000,
            anchor_asset_ids: vec!["mix".into()],
            ..Default::default()
        };
        let items = ["quick", "just", "new"].map(|id| video(id, Some(128.), &[]));
        let out = SmartAssist.recommend(&items, &ctx, &h, 3);
        assert_eq!(
            out.iter().map(|r| r.asset.id.as_str()).collect::<Vec<_>>(),
            ["new", "just", "quick"]
        );
        assert!(out[2].reasons.contains(&Skipped { times: 100 }));
        assert!(!out[2].reasons.iter().any(|why| matches!(
            why,
            OftenPaired { .. } | Followed { .. } | Held { .. } | AtTempo { .. } | OnLayer { .. }
        )));
        let unknown = [video("quick", None, &[]), video("future", None, &[])];
        assert!(SmartAssist.recommend(&unknown, &ctx, &h, 3).is_empty());
        ctx.now_ms += 180_000;
        assert_eq!(
            SmartAssist.recommend(&items, &ctx, &h, 3)[0].asset.id,
            "just"
        );
    }

    #[test]
    fn global_feedback_is_opt_in_reversible_and_never_creates_a_launch() {
        let mut h = LocalAffinityHistory::default();
        assert!(!h.set_feedback("asset", Some(Feedback::Favourite)));
        h.enabled = true;
        let items = ["asset", "other"].map(|id| video(id, Some(120.), &[]));
        let ctx = SuggestionContext {
            bpm: Some(120.),
            ..Default::default()
        };
        let original = SmartAssist.recommend(&items, &ctx, &h, 2);
        assert!(h.set_feedback("asset", Some(Feedback::Less)));
        let out = SmartAssist.recommend(&items, &ctx, &h, 2);
        assert_eq!(out[1].asset.id, "asset");
        assert!(out[1].reasons.contains(&RecommendationReason::Less));
        assert!(h.set_feedback("asset", Some(Feedback::Favourite)));
        assert!(!h.set_feedback("asset", Some(Feedback::Favourite)));
        assert_eq!((h.event_count(), h.feedback_count()), (0, 1));
        assert_eq!(h.feedback("asset"), Some(Feedback::Favourite));
        let out = SmartAssist.recommend(&items, &SuggestionContext::default(), &h, 2);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].reasons, [RecommendationReason::Favourite]);
        let encoded = serde_json::to_vec(&h).unwrap();
        assert_eq!(
            serde_json::from_slice::<LocalAffinityHistory>(&encoded).unwrap(),
            h
        );
        h.enabled = false;
        assert!(SmartAssist.recommend(&items, &ctx, &h, 2).is_empty());
        assert!(h.set_feedback("asset", None));
        h.enabled = true;
        assert_eq!(SmartAssist.recommend(&items, &ctx, &h, 2), original);
    }

    #[test]
    fn history_caps_apply_on_record_and_import_and_clear_removes_both_collections() {
        let mut h = LocalAffinityHistory::new_enabled();
        for i in 0..=MAX_HISTORY_EVENTS {
            assert!(h.record_use("a", None, i as u64));
        }
        assert_eq!(h.event_count(), MAX_HISTORY_EVENTS);
        assert_eq!(h.events[0].at_ms, 1);
        for i in 0..MAX_FEEDBACK {
            assert!(h.set_feedback(&i.to_string(), Some(Feedback::Favourite)));
        }
        assert!(!h.set_feedback("more", Some(Feedback::Less)));
        assert!(h.set_feedback("0", Some(Feedback::Less)));
        assert!(h.set_feedback("1", None));
        assert!(h.set_feedback("more", Some(Feedback::Favourite)));
        let valid = |history: &LocalAffinityHistory| {
            serde_json::from_slice::<LocalAffinityHistory>(&serde_json::to_vec(history).unwrap())
                .is_ok()
        };
        assert!(valid(&h));
        h.events.push(h.events[0].clone());
        assert!(!valid(&h));
        h.events.clear();
        h.feedback.push(("new".into(), Feedback::Less));
        assert!(!valid(&h));
        h.clear();
        assert_eq!(h, LocalAffinityHistory::new_enabled());
        h.feedback = vec![
            ("same".into(), Feedback::Less),
            ("same".into(), Feedback::Favourite),
        ];
        assert!(!valid(&h));
        h.clear();
        h.record_use("a", None, 1);
        for (dwell, bpm, layer) in [(2, 0, 0), (8, 301, 2), (120, 128, 5)] {
            let e = &mut h.events[0];
            (e.dwell, e.bpm, e.layer) = (dwell, bpm, layer);
            assert!(!valid(&h));
        }
    }

    #[test]
    fn history_is_opt_in_and_bounded_contract_is_visible() {
        let mut history = LocalAffinityHistory::default();
        assert!(!history.record_use("a", Some("scene"), 10));
        assert_eq!(history.event_count(), 0);
        history.enabled = true;
        assert!(history.record_use("a", Some("scene"), 10));
        history.enabled = false;
        assert!(!history.record_use("b", Some("scene"), 20));
        assert_eq!(history.event_count(), 1);
        history.clear();
        assert_eq!(history.event_count(), 0);
    }

    #[test]
    fn tempo_comparison_reports_half_double_and_never_guesses_invalid_values() {
        assert_eq!(
            compare_bpm(128.0, 128.0).unwrap().relation,
            BpmRelation::Exact
        );
        assert_eq!(
            compare_bpm(128.0, 64.0).unwrap().relation,
            BpmRelation::HalfTime
        );
        assert_eq!(
            compare_bpm(64.0, 128.0).unwrap().relation,
            BpmRelation::DoubleTime
        );
        assert_eq!(
            compare_bpm(128.0, 114.0).unwrap().relation,
            BpmRelation::Mismatch
        );
        assert!(compare_bpm(0.0, 128.0).is_none());
        assert!(compare_bpm(f32::NAN, 128.0).is_none());
    }

    #[test]
    fn cold_start_only_shows_candidates_with_a_real_explanation() {
        let engine = SmartAssist;
        let history = LocalAffinityHistory::new_enabled();
        let candidates = [video("blank", None, &[]), video("tempo", Some(64.0), &[])];
        let context = SuggestionContext {
            bpm: Some(128.0),
            role: Some(TrackRole::Material),
            ..Default::default()
        };
        let out = engine.recommend(&candidates, &context, &history, 8);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].asset.id, "tempo");
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::Tempo(BpmRelation::HalfTime)));
        assert_eq!(out[0].confidence, Confidence::Tentative);
    }

    #[test]
    fn recommendations_are_withheld_when_assist_is_off() {
        let engine = SmartAssist;
        let history = LocalAffinityHistory::default();
        let candidate = video("v", Some(128.0), &[]);
        let context = SuggestionContext {
            bpm: Some(128.0),
            ..Default::default()
        };
        assert!(engine
            .recommend(&[candidate], &context, &history, 8)
            .is_empty());
    }

    #[test]
    fn mood_tempo_and_role_signals_are_explained_and_ranked() {
        let engine = SmartAssist;
        let history = LocalAffinityHistory::new_enabled();
        let candidates = [
            video("match", Some(128.0), &[MoodTag::Driving]),
            video("wrong", Some(90.0), &[MoodTag::Calm]),
            AssetProfile {
                id: "lyrics".into(),
                label: "lyrics".into(),
                kind: AssetKind::Lyrics,
                bpm: Some(128.0),
                moods: vec![MoodTag::Driving],
                dominant_color: None,
                duration_seconds: None,
            },
        ];
        let context = SuggestionContext {
            role: Some(TrackRole::Material),
            bpm: Some(128.0),
            moods: vec![MoodTag::Driving],
            ..Default::default()
        };
        let out = engine.recommend(&candidates, &context, &history, 8);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].asset.id, "match");
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::Tempo(BpmRelation::Exact)));
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::SharedMood(vec![MoodTag::Driving])));
        assert_eq!(out[0].confidence, Confidence::Supported);
    }

    #[test]
    fn scene_co_use_increases_rank_and_explains_the_link() {
        let engine = SmartAssist;
        let mut history = LocalAffinityHistory::new_enabled();
        for scene in ["s1", "s2", "s3"] {
            history.record_use("anchor", Some(scene), 100);
            history.record_use("paired", Some(scene), 101);
        }
        history.record_use("other", Some("s4"), 102);
        let candidates = [video("paired", None, &[]), video("other", None, &[])];
        let context = SuggestionContext {
            anchor_asset_ids: vec!["anchor".into()],
            ..Default::default()
        };
        let out = engine.recommend(&candidates, &context, &history, 8);
        assert_eq!(out[0].asset.id, "paired");
        assert!(out[0].reasons.contains(&RecommendationReason::OftenPaired {
            anchor_asset_id: "anchor".into(),
            shared_scenes: 3,
        }));
        assert_eq!(out[0].score, 1.0);
    }

    #[test]
    fn several_proven_pairings_beat_a_tie_on_named_tempo_alone() {
        let mut history = LocalAffinityHistory::new_enabled();
        for scene in ["a", "b", "c"] {
            history.record_use("playing", Some(scene), 1);
            history.record_use("z-favourite", Some(scene), 2);
        }
        let context = SuggestionContext {
            anchor_asset_ids: vec!["playing".into()],
            bpm: Some(126.0),
            ..Default::default()
        };
        let out = SmartAssist.recommend(
            &[
                video("a-tag", Some(126.), &[]),
                video("z-favourite", Some(126.), &[]),
            ],
            &context,
            &history,
            2,
        );
        assert_eq!(out[0].asset.id, "z-favourite");
        assert!(out[0].score > out[1].score);
    }

    #[test]
    fn recent_local_use_is_a_visible_ranking_signal() {
        let engine = SmartAssist;
        let mut history = LocalAffinityHistory::new_enabled();
        let now = 1_000_000 + 14 * 24 * 60 * 60 * 1_000;
        history.record_use("recent", None, now - 60 * 60 * 1_000);
        history.record_use("stale", None, 1_000_000);
        let candidates = [video("recent", None, &[]), video("stale", None, &[])];
        let context = SuggestionContext {
            now_ms: now,
            ..Default::default()
        };
        let out = engine.recommend(&candidates, &context, &history, 8);
        assert_eq!(out[0].asset.id, "recent");
        assert!(out[0]
            .reasons
            .contains(&RecommendationReason::RecentlyUsed { hours_ago: 1 }));
        assert!(out[1]
            .reasons
            .contains(&RecommendationReason::RecentlyUsed { hours_ago: 336 }));
        assert!(out[0].score > out[1].score);
    }

    #[test]
    fn invalid_profiles_and_excluded_ids_never_surface() {
        let engine = SmartAssist;
        let history = LocalAffinityHistory::new_enabled();
        let mut bad = video("bad", Some(f32::INFINITY), &[MoodTag::Driving]);
        let good = video("good", Some(128.0), &[MoodTag::Driving]);
        let context = SuggestionContext {
            bpm: Some(128.0),
            exclude_asset_ids: vec!["good".into()],
            ..Default::default()
        };
        let out = engine.recommend(&[bad.clone(), good], &context, &history, 8);
        assert!(out.is_empty());
        bad.id.clear();
        assert!(engine.recommend(&[bad], &context, &history, 8).is_empty());
    }
}
