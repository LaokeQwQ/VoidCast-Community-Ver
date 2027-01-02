//! Versioned .voidshow files. Snapshots describe authoring data only.
//! No Stage state, executable graph, network settings or device credentials.
use crate::fx::{Effect, Rack, MOD};
use crate::lyrics::LyricVisual;
use crate::resolume::{allowed_file, local_reference, plain_path, Resolver, Source};
use crate::smart_assist::{AssetKind, TrackRole};
use crate::workspace::{
    BlendMode, ClipTransport, CrossfaderBus, EffectClipKind, StudioMode, StudioWorkspace,
    DeckMetadata, TrackGroup, TrackMetadata, BEAT_DOT_SHADER, DECK_COLUMNS, MAX_DECKS,
    MAX_STAGE_COLUMNS, STAGE_LAYERS,
};
#[cfg(test)]
use crate::workspace::STAGE_COLUMNS;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

mod arrangement;
mod controls;
#[cfg(feature = "gpui-ui")]
mod recovery;
pub(crate) mod inspect;
#[cfg(test)]
mod manual_tests;
#[cfg(test)]
mod pad_tests;

use controls::ClipControls;

// Keep uncustomized two-deck shows in their original order readable by the previous
// release. Reordering is a visible compositing change, not just a preference.
pub(crate) const CURRENT_VERSION: u16 = 7;
const DECK_VERSION: u16 = 8;

pub(crate) fn write_version(ws: &StudioWorkspace) -> u16 {
    if ws.layer_indices() != crate::workspace::DEFAULT_LAYER_ORDER
        || ws.deck_count() != 2
        || ws.auto_show.is_some()
        || ws.drum_phrases.is_some()
        || ws.arena.decks.iter().any(|d| d.name.is_some() || d.color.is_some())
    {
        DECK_VERSION
    } else {
        CURRENT_VERSION
    }
}

const AUDIO_LABEL: &str = "Audio input";
use crate::show_limits::MAX_BYTES;
const SHOW_TOO_LARGE: &str = "工程超过 1 MiB，请减少时间线触发点、内嵌歌词或拆分工程 / Show exceeds 1 MiB; reduce cues or lyrics, or split the project.";
const MIX: [BlendMode; 6] = [
    BlendMode::Alpha,
    BlendMode::Add,
    BlendMode::Screen,
    BlendMode::FiftyAdd,
    BlendMode::Multiply,
    BlendMode::LumaKey,
];
const BUS: [CrossfaderBus; 3] = [CrossfaderBus::None, CrossfaderBus::A, CrossfaderBus::B];

fn id<T: PartialEq>(value: T, table: &[T]) -> u8 {
    table
        .iter()
        .position(|v| *v == value)
        .map_or(u8::MAX, |v| v as u8)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Strip {
    blend: u8,
    bus: u8,
    bypass: bool,
    solo: bool,
    opacity: f32,
    level: f32,
    transition: f32,
    scale: f32,
    x: f32,
    y: f32,
    rotation: f32,
    mod_sources: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackRecord {
    name: Option<String>,
    color: u8,
    group: u8,
    /// Added in v6. Older shows inherit the standard lane assignments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<TrackRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackLayout {
    tracks: [TrackRecord; 4],
    groups: [String; 2],
    /// Bottom to top, using the same zero-based L1–L4 rows as the pads.
    /// Omit the stock order to leave existing snapshots byte-compatible.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_layer_order"
    )]
    layer_order: Option<[u8; 4]>,
}

fn read_layer_order<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<[u8; 4]>, D::Error> {
    <[u8; 4]>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pad {
    row: u16,
    col: u16,
    label: String,
    pinned: bool,
    shader: Option<u8>,
    effect: Option<u8>,
    file: Option<String>,
    /// Added in v7. Lyrics are embedded and never retain the source path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lyric_record"
    )]
    lyrics: Option<Box<LyricVisual>>,
    /// The hardware profile is machine-local. Only an unbound socket travels.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "audio_marker"
    )]
    audio_input: Option<bool>,
}

// Omitted means an older/other source. Explicit null must not be used to
// smuggle v7 fields into legacy versions or create ambiguous source records.
fn lyric_record<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<LyricVisual>>, D::Error> {
    let raw = Box::<serde_json::value::RawValue>::deserialize(d)?;
    if !raw.get().starts_with('{') {
        return Err(serde::de::Error::custom("Expected a lyric object"));
    }
    serde_json::from_str(raw.get())
        .map(Some)
        .map_err(serde::de::Error::custom)
}

fn audio_marker<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}

impl Pad {
    /// Images and videos obey the same lane rules. Do not try to resolve or
    /// decode a file to tell whether its lane will play it.
    fn kind(&self) -> AssetKind {
        if self.file.is_some() {
            AssetKind::Video
        } else if self.lyrics.is_some() {
            AssetKind::Lyrics
        } else if self.audio_input.is_some() {
            AssetKind::Audio
        } else if self.effect.is_some() {
            AssetKind::Effect
        } else {
            AssetKind::Generator
        }
    }
}

/// A slot may have a preset before media is assigned, so these records use
/// stage coordinates independently of the populated pads in `clips`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipEffectsRecord {
    row: u16,
    col: u16,
    effects: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Show {
    version: u16,
    /// Added in v2. `None` keeps v1 .voidshow files readable without a rewrite.
    #[serde(default)]
    track_layout: Option<TrackLayout>,
    deck: usize,
    names: Vec<Option<String>>,
    layer_names: Vec<[Option<String>; 4]>,
    columns: Vec<Option<String>>,
    // Absent in earlier shows: imported labels still expire on pad replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custom_column_names: Option<Vec<bool>>,
    bpm: f32,
    master: f32,
    crossfader: f32,
    bypass: bool,
    strips: [Strip; 4],
    knobs: [(f32, u8); 8],
    effects: Vec<Effect>,
    /// Added in v3. `None` keeps v1/v2 .voidshow files readable without a rewrite.
    #[serde(default)]
    layer_effects: Option<[Vec<Effect>; 4]>,
    /// Added in v4. `None` keeps v1-v3 .voidshow files readable without a rewrite.
    #[serde(default)]
    clip_effects: Option<Vec<ClipEffectsRecord>>,
    /// Added in v5. Unlike FX presets, controls always belong to a source.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "controls::records"
    )]
    clip_controls: Option<Vec<ClipControls>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    beat_response: Option<crate::workspace::BeatResponse>,
    clips: Vec<Pad>,
    // The full deck table is mandatory for v8. V1–7 retain their exact shape.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deck_table")]
    decks: Option<Vec<DeckMetadata>>,
    // No playback cursors, active gates, undo stacks or device mappings.
    // Omitted means an earlier project; an explicit empty phrase bank is
    // different from a project that has not chosen to store phrases.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "arrangement::read_timeline"
    )]
    auto_show: Option<crate::autoshow::AutoShow>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "arrangement::read_phrases"
    )]
    drum_phrases: Option<[Option<crate::real_midi::DrumPhrase>; 4]>,
}

fn deck_table<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<DeckMetadata>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

fn valid_text(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 320 && !s.chars().any(char::is_control)
}
fn valid_track_text(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 32 && !s.chars().any(char::is_control)
}
fn unit(v: f32) -> bool {
    (0.0..=1.0).contains(&v)
}
pub(crate) fn media_reference(s: &str) -> bool {
    let normal = s.replace('\\', "/");
    s.len() <= 4096 && allowed_file(Path::new(&normal)) && local_reference(&normal)
}
fn show_path(path: &Path) -> Result<PathBuf, String> {
    if !path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("voidshow"))
        || !plain_path(path)
        || path.to_str().is_none()
    {
        return Err("Expected a local .voidshow file without symlinks".into());
    }
    std::path::absolute(path).map_err(|e| e.to_string())
}

// Use a relative reference for collected media; keep a local absolute
// fallback when assets live outside the project folder (including other drives).
fn save_path(base: &Path, raw: &str) -> Result<String, String> {
    if !media_reference(raw) {
        return Err("Use a supported local media file".into());
    }
    let normal = raw.replace('\\', "/");
    if crate::resolume::foreign_absolute_reference(&normal) {
        return Ok(normal);
    }
    let path = std::path::absolute(raw).map_err(|e| e.to_string())?;
    if !plain_path(&path) {
        return Err("Move media out of linked folders before saving".into());
    }
    let stored = path
        .strip_prefix(base)
        .unwrap_or(&path)
        .to_str()
        .ok_or("Expected UTF-8 path")?;
    Ok(stored.replace('\\', "/"))
}

fn decode_rack(effects: &[Effect]) -> Result<Rack, String> {
    effects
        .iter()
        .map(Effect::decode)
        .collect::<Option<_>>()
        .ok_or_else(|| "Invalid effect".into())
}

impl Show {
    /// Only v6+ projects have explicit roles. A parked pad is still present,
    /// but cannot be launched by the current lane even if its media is online.
    fn parked(&self, pad: &Pad) -> bool {
        self.track_layout
            .as_ref()
            .and_then(|layout| layout.tracks[usize::from(pad.row)].role)
            .is_some_and(|role| !pad.kind().fits(role))
    }

    fn validate(&self) -> Result<(), String> {
        let count = self.decks.as_ref().map_or(2, Vec::len);
        if !(2..=MAX_DECKS).contains(&count)
            || (self.version == DECK_VERSION) != self.decks.is_some()
            || self.decks.as_ref().is_some_and(|ds| ds.iter().any(|d| !d.valid()))
            || self.deck >= count
            || self.names.len() != count
            || self.layer_names.len() != count
            || self.columns.len() != count * usize::from(DECK_COLUMNS)
            || self.custom_column_names.as_ref().is_some_and(|flags| flags.len() != self.columns.len())
        {
            return Err("Invalid Deck table or column count".into());
        }
        let columns = self.columns.len() as u16;
        if (self.auto_show.is_some() || self.drum_phrases.is_some()) && self.version != DECK_VERSION {
            return Err("AutoShow and project phrases require .voidshow v8".into());
        }
        if let Some(timeline) = &self.auto_show {
            // Validate the allocated pages, not the six-page capacity.
            // Reconnecting media is a separate, explicit step after opening.
            timeline.validate_columns(columns)?;
        }
        if !matches!(self.version, 1..=DECK_VERSION)
            || self.track_layout.is_some() != (self.version >= 2)
            || self.layer_effects.is_some() != (self.version >= 3)
            || self.clip_effects.is_some() != (self.version >= 4)
            || self.clip_controls.is_some() != (self.version >= 5)
            || (self.version >= 6
                && self
                    .track_layout
                    .as_ref()
                    .is_some_and(|layout| layout.tracks.iter().any(|track| track.role.is_none())))
            || (self.version < 6
                && self
                    .track_layout
                    .as_ref()
                    .is_some_and(|layout| layout.tracks.iter().any(|track| track.role.is_some())))
            || self.beat_response.is_some_and(|settings| self.version < 7 || !settings.valid())
            || self.clips.len() > STAGE_LAYERS.len() * self.columns.len()
            || !(40.0..=240.).contains(&self.bpm)
            || !unit(self.master)
            || !unit(self.crossfader)
        {
            return Err("Invalid .voidshow version, tempo or mixer values".into());
        }
        if let Some(layout) = &self.track_layout {
            // Read transitional v7 files with an explicit order; the writer
            // always upgrades a non-default stack to v8 on the next save.
            if layout.layer_order.is_some_and(|order| {
                self.version < 7 || !crate::workspace::valid_layer_order(order)
            }) {
                return Err("Invalid layer order".into());
            }
            if layout.groups.iter().any(|name| !valid_track_text(name))
                || layout.tracks.iter().any(|track| {
                    track
                        .name
                        .as_deref()
                        .is_some_and(|name| !valid_track_text(name))
                        || usize::from(track.color) >= crate::workspace::TRACK_COLOR_PALETTE.len()
                        || track.group >= 2
                })
            {
                return Err("Invalid track name, color or group".into());
            }
        }
        if !self
            .names
            .iter()
            .chain(self.layer_names.iter().flatten())
            .chain(&self.columns)
            .flatten()
            .all(|name| valid_text(name))
        {
            return Err("Invalid Deck, layer or column name".into());
        }
        if let Some(custom) = &self.custom_column_names {
            if self.version < 7 || custom.iter().zip(&self.columns).any(|(&set, name)| {
                set && !name.as_deref().is_some_and(crate::workspace::valid_column_name)
            }) {
                return Err("Invalid custom column name".into());
            }
        }
        for s in &self.strips {
            if s.blend as usize >= MIX.len()
                || s.bus as usize >= BUS.len()
                || !unit(s.opacity)
                || !unit(s.level)
                || !(0.0..=3.).contains(&s.transition)
                || !(0.25..=3.).contains(&s.scale)
                || !(-0.5..=0.5).contains(&s.x)
                || !(-0.5..=0.5).contains(&s.y)
                || !(-180.0..=180.).contains(&s.rotation)
                || s.mod_sources.iter().any(|v| *v as usize >= MOD.len())
            {
                return Err("Invalid layer values".into());
            }
        }
        if self
            .knobs
            .iter()
            .any(|(value, m)| !unit(*value) || *m as usize >= MOD.len())
        {
            return Err("Invalid knob values".into());
        }
        let validate_rack = |rack: &[Effect]| {
            let mut unique = BTreeSet::new();
            rack.len() <= crate::fx::COUNT
                && rack.iter().all(|fx| {
                    (fx.kind_id as usize) < crate::fx::COUNT
                        && unique.insert(fx.kind_id)
                        && BlendMode::from_u8(fx.blend_mode).is_some()
                        && unit(fx.opacity)
                        && (0.0..=4.).contains(&fx.value)
                        && fx.sequence.valid()
                        && (fx.mod_source as usize) < MOD.len()
                })
        };
        if !validate_rack(&self.effects)
            || self
                .layer_effects
                .as_ref()
                .is_some_and(|racks| racks.iter().any(|rack| !validate_rack(rack)))
        {
            return Err("Invalid or duplicate effect".into());
        }
        if let Some(records) = &self.clip_effects {
            let mut used = BTreeSet::new();
            if records.len() > self.columns.len() * STAGE_LAYERS.len()
                || records.iter().any(|record| {
                    usize::from(record.row) >= STAGE_LAYERS.len()
                        || record.col >= columns
                        || record.effects.is_empty()
                        || !used.insert((record.row, record.col))
                        || !validate_rack(&record.effects)
                })
            {
                return Err("Invalid or duplicate clip effect record".into());
            }
        }
        let mut pads = BTreeMap::new();
        for pad in &self.clips {
            let valid = match (
                &pad.file,
                pad.shader,
                pad.effect,
                pad.lyrics.as_deref(),
                pad.audio_input,
            ) {
                (Some(file), None, None, None, None) => media_reference(file),
                (None, Some(0..=11), None, None, None) => true,
                (None, Some(shader @ 0..=11), Some(code), None, None) => {
                    match EffectClipKind::from_code(code) {
                        // Preserve the original five macros with any legacy poster.
                        Some(EffectClipKind::Rack(_)) => {
                            self.version >= 7 && shader == EffectClipKind::RACK_SHADER
                        }
                        Some(_) => true,
                        None => false,
                    }
                }
                (None, Some(BEAT_DOT_SHADER), None, None, None) => self.version >= 7,
                (None, None, None, Some(visual), None) => {
                    self.version >= 7 && visual.valid_for_columns(columns)
                }
                (None, None, None, None, Some(true)) => {
                    self.version >= 7 && pad.label == AUDIO_LABEL
                }
                _ => false,
            };
            if !valid
                || usize::from(pad.row) >= STAGE_LAYERS.len()
                || pad.col >= columns
                || !valid_text(&pad.label)
                || pads.insert((pad.row, pad.col), pad).is_some()
            {
                return Err("Invalid or duplicate clip".into());
            }
        }
        // Rack pads are already a single global operation. A second, hidden
        // processing chain on their poster could never be edited or seen.
        // Leave pre-armed blank pads and historical macro records untouched.
        if self.clip_effects.iter().flatten().any(|record| {
            matches!(
                pads.get(&(record.row, record.col))
                    .and_then(|pad| pad.effect)
                    .and_then(EffectClipKind::from_code),
                Some(EffectClipKind::Rack(_))
            )
        }) {
            return Err("Unexpected effects on a rack pad".into());
        }
        if let Some(records) = &self.clip_controls {
            // Consume one validated pad per record. This also rejects out-of-range,
            // orphaned or duplicate coordinates, including records on FX or manual pads.
            if records.len() > pads.len()
                || records.iter().any(|record| {
                    !pads.remove(&(record.row, record.col)).is_some_and(|pad| {
                        pad.effect.is_none()
                            && pad.lyrics.is_none()
                            && pad.audio_input.is_none()
                            && (!record.dot_bounce || pad.shader == Some(BEAT_DOT_SHADER))
                            && record.valid(pad.file.is_some())
                    })
                })
            {
                return Err("Invalid or duplicate clip controls".into());
            }
        }
        Ok(())
    }

    fn capture(ws: &StudioWorkspace, base: &Path) -> Result<Self, String> {
        Self::snapshot(ws, |raw| save_path(base, raw))
    }

    // Keep save and edit comparisons on one projection. Only the writer needs
    // to check the filesystem and rebase media references for the destination.
    fn snapshot(
        ws: &StudioWorkspace,
        file_ref: impl Fn(&str) -> Result<String, String>,
    ) -> Result<Self, String> {
        let arena = &ws.arena;
        if !(2..=MAX_DECKS).contains(&ws.deck_count()) {
            return Err("Invalid Deck table or column count".into());
        }
        let mut clips = Vec::new();
        let mut clip_effects = Vec::new();
        let mut clip_controls = Vec::new();
        for (row, l) in STAGE_LAYERS.into_iter().enumerate() {
            if usize::from(l) >= ws.clip_matrix.layer_opacity.len() {
                return Err("Missing stage opacity".into());
            }
            for col in 0..ws.stage_columns() {
                let slot = ws.clip_matrix.slot(l, col).ok_or("Missing stage slot")?;
                if !slot.clip_effects.is_empty() {
                    clip_effects.push(ClipEffectsRecord {
                        row: row as u16,
                        col,
                        effects: slot.clip_effects.iter().map(Effect::from).collect(),
                    });
                }
                if slot.manual_only()
                    && (!slot.has_media
                        || slot.media_path.is_some()
                        || slot.offline_path.is_some()
                        || slot.shader_kind.is_some()
                        || slot.effect_clip.is_some()
                        || (slot.lyrics.is_some() && slot.audio_input.is_some()))
                {
                    return Err("Invalid manual pad".into());
                }
                if slot.effect_clip.is_some()
                    && (!slot.has_media || (slot.layer, slot.column) != (l, col))
                {
                    return Err("Invalid effect pad".into());
                }
                if !slot.has_media && slot.offline_path.is_none() {
                    continue;
                }
                let file = slot
                    .media_path
                    .as_deref()
                    .or(slot.offline_path.as_deref())
                    .map(&file_ref)
                    .transpose()?;
                if slot.effect_clip.is_none() && !slot.manual_only() {
                    let transport = ws.clip_transport((l, col)).ok_or("Missing stage slot")?;
                    if let Some(record) = ClipControls::capture(row as u16, col, transport) {
                        clip_controls.push(record);
                    }
                }
                clips.push(Pad {
                    row: row as u16,
                    col,
                    label: if slot.audio_input.is_some() {
                        AUDIO_LABEL.to_owned()
                    } else {
                        slot.label.clone()
                    },
                    pinned: slot.persistent,
                    shader: slot.shader_kind,
                    effect: slot
                        .effect_clip
                        .map(|k| k.code().ok_or("Invalid effect pad ID"))
                        .transpose()?,
                    file,
                    lyrics: slot
                        .lyrics
                        .as_ref()
                        .map(|visual| Box::new(visual.authored())),
                    audio_input: slot.audio_input.as_ref().map(|_| true),
                });
            }
        }
        let version = write_version(ws);
        let columns = usize::from(ws.stage_columns());
        let custom = &arena.custom_column_names[..columns];
        let show = Self {
            version,
            decks: (version == DECK_VERSION).then(|| arena.decks.clone()),
            auto_show: ws.auto_show.as_ref().map(crate::autoshow::AutoShow::snapshot),
            drum_phrases: ws.drum_phrases.clone(),
            track_layout: Some(TrackLayout {
                tracks: std::array::from_fn(|index| {
                    let track = &arena.track_metadata[index];
                    TrackRecord {
                        name: track.name.clone(),
                        color: track.color,
                        group: track.group,
                        role: Some(track.role),
                    }
                }),
                groups: std::array::from_fn(|index| arena.track_groups[index].name.clone()),
                layer_order: (ws.layer_indices() != crate::workspace::DEFAULT_LAYER_ORDER)
                    .then(|| ws.layer_indices()),
            }),
            deck: arena.active_deck,
            names: arena.imported_names[..ws.deck_count()].to_vec(),
            columns: arena.column_names[..columns].to_vec(),
            custom_column_names: custom.contains(&true).then(|| custom.to_vec()),
            layer_names: (0..ws.deck_count()).map(|deck| {
                STAGE_LAYERS.map(|l| arena.imported_layers[deck][l as usize].clone())
            }).collect(),
            bpm: arena.bpm,
            master: arena.master_opacity,
            crossfader: arena.crossfader,
            bypass: arena.global_bypass,
            strips: STAGE_LAYERS.map(|layer| {
                let s = &arena.layer_strips[layer as usize];
                Strip {
                    blend: id(s.blend, &MIX),
                    bus: id(s.bus, &BUS),
                    bypass: s.bypassed,
                    solo: s.solo,
                    opacity: ws.clip_matrix.layer_opacity[layer as usize],
                    level: s.audio_level,
                    transition: s.auto_transition_sec,
                    scale: s.scale,
                    x: s.pos_x,
                    y: s.pos_y,
                    rotation: s.rotation_deg,
                    mod_sources: [s.mod_opacity, s.mod_scale, s.mod_rotation].map(|v| id(v, &MOD)),
                }
            }),
            knobs: std::array::from_fn(|i| {
                (arena.knobs[i].value, id(arena.knobs[i].mod_source, &MOD))
            }),
            effects: arena.effects_stack.iter().map(Effect::from).collect(),
            layer_effects: Some(std::array::from_fn(|layer| {
                arena.layer_effects[layer]
                    .iter()
                    .map(Effect::from)
                    .collect()
            })),
            clip_effects: Some(clip_effects),
            clip_controls: Some(clip_controls),
            beat_response: (arena.beat_response != Default::default()).then_some(arena.beat_response),
            clips,
        };
        show.validate()?;
        Ok(show)
    }

    // Called by the file writer and recovery worker, never the periodic
    // edit-key comparison. Dense tick and beat arrays are compact from the
    // start; old projects keep the existing pretty-printed representation.
    fn encode(&self) -> Result<Vec<u8>, String> {
        let compact = || serde_json::to_vec(self).map_err(|e| e.to_string());
        let data = if self.auto_show.is_some() || self.drum_phrases.is_some() {
            compact()?
        } else {
            let pretty = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
            if pretty.len() as u64 > MAX_BYTES {
                compact()?
            } else {
                pretty
            }
        };
        if data.len() as u64 > MAX_BYTES {
            return Err(SHOW_TOO_LARGE.into());
        }
        if Self::parse(&data)? != *self {
            return Err("Show round-trip check failed".into());
        }
        Ok(data)
    }

    fn parse(data: &[u8]) -> Result<Self, String> {
        if data.len() as u64 > MAX_BYTES
            || data.iter().find(|v| !v.is_ascii_whitespace()) != Some(&b'{')
        {
            return Err("Expected a .voidshow JSON object ≤1 MiB".into());
        }
        let result: Self = serde_json::from_slice(data)
            .map_err(|e| format!("Invalid .voidshow JSON ({}:{})", e.line(), e.column()))?;
        result.validate()?;
        Ok(result)
    }
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) use crate::show_limits::lyric_fits;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) use arrangement::check_project_budget;

/// A validated, canonical in-memory projection of exactly what would be saved.
/// Never log or publish the projection: it can contain local media paths. No
/// JSON re-encoding or disk I/O is needed for the live 4 Hz comparison.
#[cfg(any(feature = "gpui-ui", test))]
#[derive(Debug, PartialEq)]
pub(crate) struct EditKey(Box<Show>);

#[cfg(any(all(windows, feature = "gpui-ui"), test))]
impl EditKey {
    /// Cues address row + column, not the operator's label. Live fader moves,
    /// tempo, trims and FX count as edits but must not invalidate all addresses.
    pub(crate) fn same_targets(&self, other: &Self) -> bool {
        self.0.columns.len() == other.0.columns.len()
            && self.0.clips.len() == other.0.clips.len()
            && self.0.clips.iter().zip(&other.0.clips).all(|(a, b)| {
                a.row == b.row
                    && a.col == b.col
                    && a.shader == b.shader
                    && a.effect == b.effect
                    && a.file == b.file
                    && a.lyrics.is_some() == b.lyrics.is_some()
                    && a.audio_input == b.audio_input
                    && self.0.parked(a) == other.0.parked(b)
                    && a.pinned == b.pinned
            })
    }
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn edit_key(ws: &StudioWorkspace) -> Result<EditKey, String> {
    Show::snapshot(ws, |raw| Ok(raw.replace('\\', "/")))
        .map(Box::new)
        .map(EditKey)
}

/// A rehearsal draft is unsaved only if taking it would change the stored rack.
/// Compare the same ordered fields as save, not display text or audition history.
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn pending_fx(ws: &StudioWorkspace) -> bool {
    let arena = &ws.arena;
    arena.audition.draft.as_ref().is_some_and(|draft| {
        draft
            .iter()
            .map(Effect::from)
            .ne(arena.effects_stack.iter().map(Effect::from))
    })
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES) {
        return Err("Expected regular file ≤1 MiB".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// Save As never overwrites. Re-saving requires an unchanged snapshot of an
/// opened file. Keep the previous version as a separate local recovery copy.
pub fn save(
    ws: &StudioWorkspace,
    path: &Path,
    previous: Option<&LoadedShow>,
) -> Result<LoadedShow, String> {
    if ws.mode != StudioMode::Authoring {
        return Err("On-Air lock".into());
    }
    let path = show_path(path)?;
    let parent = path.parent().ok_or("Missing parent folder")?;
    let show = Show::capture(ws, parent)?;
    let data = show.encode()?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(&data)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if let Some(old) = previous {
        if old.path != path || old.bytes != read_file(&path)? {
            return Err("File changed on disk. Use Save As.".into());
        }
        let mut backup = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        backup
            .write_all(&old.bytes)
            .and_then(|_| backup.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let bak = path.with_extension(format!("previous-{stamp}.voidshow"));
        backup.persist_noclobber(&bak).map_err(|e| e.to_string())?;
        temp.persist(&path).map_err(|e| e.to_string())?;
    } else {
        temp.persist_noclobber(&path).map_err(|e| e.to_string())?;
    }
    let result = LoadedShow::open(&path, None)?;
    if result.bytes != data {
        return Err("Saved file failed verification".into());
    }
    Ok(result)
}

#[derive(Debug, Clone)]
pub struct LoadedShow {
    pub path: PathBuf,
    #[cfg(all(windows, feature = "gpui-ui"))]
    pub(crate) source_hash: [u8; 32],
    bytes: Vec<u8>,
    show: Show,
    links: Vec<Option<Source>>,
}

impl LoadedShow {
    pub fn open(path: &Path, root: Option<&Path>) -> Result<Self, String> {
        let path = show_path(path)?;
        let bytes = read_file(&path)?;
        Self::from_bytes(path, bytes, root)
    }
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn open_bundle_preview(
        path: &Path,
        root: Option<&Path>,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<Self, String> {
        let path = show_path(path)?;
        let bytes = read_file(&path)?;
        Self::from_bytes_guarded(path, bytes, root, allowed)
    }

    /// File integrity alone cannot detect a timeline that targets an empty
    /// pad. Reconstruct only the offline model, never the operator's desk.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn bundle_cue_gap(&self) -> Result<Option<String>, String> {
        let Some(timeline) = &self.show.auto_show else { return Ok(None); };
        let mut offline = StudioWorkspace::new();
        self.apply(&mut offline, true)?;
        Ok(timeline.first_unavailable(&offline).map(|(ms, row, col)| {
            format!("{:02}:{:02}.{:03}  ·  D{} / L{} / C{:02}",
                ms / 60_000, ms / 1000 % 60, ms % 1000,
                col / crate::workspace::DECK_COLUMNS + 1, row + 1, col + 1)
        }))
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn bundle_snapshot_matches(&self) -> bool {
        plain_path(&self.path) && read_file(&self.path).is_ok_and(|data| data == self.bytes)
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn update_bundle_links(&mut self, matches: impl Fn(&str) -> bool) {
        let Some(root) = self.path.parent() else { return; };
        for (clip, source) in self.show.clips.iter().zip(&mut self.links) {
            let Some(raw) = clip.file.as_deref() else { continue; };
            if let Some(source @ (Source::Linked(_) | Source::Missing)) = source.as_mut() {
                *source = if matches(raw) {
                    Source::Linked(root.join(raw))
                } else {
                    Source::Missing
                };
            }
        }
    }

    fn from_bytes(path: PathBuf, bytes: Vec<u8>, root: Option<&Path>) -> Result<Self, String> {
        Self::from_bytes_guarded(path, bytes, root, |_| true)
    }

    fn from_bytes_guarded(
        path: PathBuf, bytes: Vec<u8>, root: Option<&Path>,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<Self, String> {
        let show = Show::parse(&bytes)?;
        let mut resolver = Resolver::new(&path, root)?;
        let mut links: Vec<_> = show
            .clips
            .iter()
            .map(|clip| clip.file.as_deref().map(|s| {
                if allowed(s) { resolver.resolve(s) } else { Source::Blocked }
            }))
            .collect();
        if root.is_some() {
            let mut claims = crate::resolume::Claims::default();
            for (slot, link) in show.clips.iter().zip(&links) {
                if let (Some(raw), Some(source)) = (slot.file.as_deref(), link) {
                    claims.observe(raw, source);
                }
            }
            for source in links.iter_mut().flatten() {
                claims.defer(source);
            }
        }
        Ok(Self {
            path,
            #[cfg(all(windows, feature = "gpui-ui"))]
            source_hash: {
                use sha2::{Digest, Sha256};
                Sha256::digest(&bytes).into()
            },
            bytes,
            show,
            links,
        })
    }
    pub fn version(&self) -> u16 {
        self.show.version
    }
    /// The original v8 reader rejects unknown fields. Warn on the first
    /// arrangement save even when the source already used extended decks.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn adds_arrangement(&self, ws: &StudioWorkspace) -> bool {
        self.show.auto_show.is_none()
            && self.show.drum_phrases.is_none()
            && (ws.auto_show.is_some() || ws.drum_phrases.is_some())
    }
    pub fn clip_count(&self) -> usize {
        self.show.clips.len()
    }
    pub fn fx_count(&self) -> usize {
        let layers = self
            .show
            .layer_effects
            .iter()
            .flatten()
            .map(Vec::len)
            .sum::<usize>();
        let clips = self
            .show
            .clip_effects
            .iter()
            .flatten()
            .map(|record| record.effects.len())
            .sum::<usize>();
        self.show.effects.len() + layers + clips
    }
    pub fn bpm(&self) -> f32 {
        self.show.bpm
    }
    pub fn deck_count(&self) -> usize {
        self.show.names.len()
    }
    pub fn name(&self, deck: usize) -> Option<&str> {
        let imported = self.show.names.get(deck)?.as_deref();
        self.show.decks.as_ref().and_then(|ds| ds.get(deck))
            .and_then(|d| d.name.as_deref())
            .or(imported)
    }
    pub fn files(&self) -> impl Iterator<Item = (u16, u16, &str, &Source)> {
        self.show
            .clips
            .iter()
            .zip(&self.links)
            .filter_map(|(slot, link)| {
                Some((slot.row, slot.col, slot.file.as_deref()?, link.as_ref()?))
            })
    }
    /// Changes only this preview. Loading the show still requires confirmation.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn accept_shared(&mut self, row: u16, col: u16, raw: &str, path: &Path) -> bool {
        self.show.clips.iter().zip(&mut self.links).any(|(clip, link)| {
            (clip.row, clip.col) == (row, col)
                && clip.file.as_deref() == Some(raw)
                && link.as_mut().is_some_and(|s| s.accept_shared(path))
        })
    }

    pub fn missing(&self) -> usize {
        self.files()
            .filter(|(_, _, _, s)| s.path().is_none())
            .count()
    }

    /// A full load is a deliberate off-air edit. Leave output routing, blackout
    /// and hardware state untouched. Never restore live cue or pending TAKE.
    pub fn apply(&self, ws: &mut StudioWorkspace, confirmed: bool) -> Result<(), String> {
        if ws.mode != StudioMode::Authoring || ws.arena.take_active || !confirmed {
            return Err("Unlock On-Air, finish the transition and confirm replacement".into());
        }
        self.show.validate()?;
        let mut next = ws.clone();
        next.eject_all_arena_layers();
        for l in STAGE_LAYERS {
            // Reopening a short show must not leave pads, FX or pins behind
            // that would reappear the next time a deck is appended.
            for col in 0..MAX_STAGE_COLUMNS {
                next.clear_slot(l, col).map_err(|e| e.to_string())?;
            }
        }
        let data = &self.show;
        // Replace both, including absence, so loading an older project
        // cannot inherit the previous session's timeline or phrase shelf.
        next.auto_show = data.auto_show.clone();
        next.drum_phrases = data.drum_phrases.clone();
        let base = self.path.parent().ok_or("No project folder")?;
        for (pad, link) in data.clips.iter().zip(&self.links) {
            let l = STAGE_LAYERS[pad.row as usize];
            let slot = next
                .clip_matrix
                .slot_mut(l, pad.col)
                .ok_or("Missing stage slot")?;
            slot.label = pad.label.clone();
            slot.persistent = pad.pinned;
            slot.effect_clip = pad
                .effect
                .map(|v| EffectClipKind::from_code(v).ok_or("Invalid effect pad ID"))
                .transpose()?;
            slot.shader_kind = pad.shader;
            slot.lyrics = pad.lyrics.as_deref().map(LyricVisual::authored);
            slot.audio_input = pad
                .audio_input
                .map(|_| crate::workspace::AudioPad::default());
            if slot.manual_only() {
                slot.transport.playing = false;
            }
            if let Some(source) = link {
                if let Some(file) = source.path() {
                    slot.media_path = Some(file.to_string_lossy().into_owned());
                    slot.media_codec = file
                        .extension()
                        .map(|s| s.to_string_lossy().to_ascii_uppercase());
                } else if let Some(raw) = pad.file.as_deref() {
                    slot.offline_path = Some(offline_path(base, raw));
                }
            }
            slot.has_media =
                slot.manual_only() || slot.shader_kind.is_some() || slot.media_path.is_some();
        }
        for record in data.clip_effects.as_deref().unwrap_or(&[]) {
            let l = STAGE_LAYERS[record.row as usize];
            let slot = next
                .clip_matrix
                .slot_mut(l, record.col)
                .ok_or("Missing stage slot")?;
            slot.clip_effects = decode_rack(&record.effects)?;
        }
        for record in data.clip_controls.as_deref().unwrap_or(&[]) {
            let layer = STAGE_LAYERS[record.row as usize];
            let slot = next
                .clip_matrix
                .slot_mut(layer, record.col)
                .ok_or("Missing stage slot")?;
            let file = slot.media_path.is_some() || slot.offline_path.is_some();
            record.apply(&mut slot.transport, file);
        }
        let arena = &mut next.arena;
        arena.active_deck = data.deck;
        arena.edit_pad = None;
        arena.project_generation = crate::workspace::next_project_generation();
        arena.selected_layer = 0;
        arena.selected_clip = None;
        arena.preview_shader = None;
        arena.beat_phase = 0.;
        arena.take_active = false;
        arena.freeze_hold = false;
        arena.show_test_card = false;
        arena.take_mix = 0.;
        arena.take_target = None;
        ClipTransport::default().show(arena);
        arena.bpm = data.bpm;
        arena.beat_response = data.beat_response.unwrap_or_default();
        arena.master_opacity = data.master;
        arena.crossfader = data.crossfader;
        arena.global_bypass = data.bypass;
        arena.decks = data.decks.clone().unwrap_or_else(|| vec![DeckMetadata::default(); 2]);
        arena.imported_names.fill(None);
        arena.imported_names[..data.names.len()].clone_from_slice(&data.names);
        arena.column_names.fill(None);
        arena.column_names[..data.columns.len()].clone_from_slice(&data.columns);
        arena.custom_column_names.fill(false);
        if let Some(flags) = &data.custom_column_names {
            arena.custom_column_names[..flags.len()].copy_from_slice(flags);
        }
        arena.imported_layers = Default::default();
        arena.restore_layer_order(
            data.track_layout
                .as_ref()
                .and_then(|layout| layout.layer_order)
                .unwrap_or(crate::workspace::DEFAULT_LAYER_ORDER),
        )?;
        if let Some(layout) = &data.track_layout {
            arena.track_metadata = std::array::from_fn(|index| TrackMetadata {
                name: layout.tracks[index].name.clone(),
                color: layout.tracks[index].color,
                group: layout.tracks[index].group,
                role: layout.tracks[index]
                    .role
                    .unwrap_or_else(|| legacy_track_role(index, &data.clips)),
            });
            arena.track_groups =
                std::array::from_fn(|index| TrackGroup::new(layout.groups[index].clone()));
        } else {
            // v1 snapshots did not store custom track presentation. Restore the
            // standard four-track labels, stable colors and two vertical groups.
            arena.track_metadata = std::array::from_fn(|index| TrackMetadata {
                name: None,
                color: index as u8,
                group: u8::from(index >= 2),
                role: legacy_track_role(index, &data.clips),
            });
            arena.track_groups = [
                TrackGroup::new("内容轨道".into()),
                TrackGroup::new("视觉轨道".into()),
            ];
        }
        for (row, l) in STAGE_LAYERS.into_iter().enumerate() {
            let data_strip = &data.strips[row];
            for (layers, names) in arena.imported_layers.iter_mut().zip(&data.layer_names) {
                layers[l as usize] = names[row].clone();
            }
            let s = &mut arena.layer_strips[l as usize];
            s.bus = BUS[data_strip.bus as usize];
            s.blend = MIX[data_strip.blend as usize];
            s.bypassed = data_strip.bypass;
            s.solo = data_strip.solo;
            s.audio_level = data_strip.level;
            s.auto_transition_sec = data_strip.transition;
            s.scale = data_strip.scale;
            s.pos_x = data_strip.x;
            s.pos_y = data_strip.y;
            s.rotation_deg = data_strip.rotation;
            [s.mod_opacity, s.mod_scale, s.mod_rotation] =
                data_strip.mod_sources.map(|v| MOD[v as usize]);
            next.clip_matrix
                .set_layer_opacity(l, data_strip.opacity)
                .map_err(|e| e.to_string())?;
        }
        for (knob, &(value, m)) in arena.knobs.iter_mut().zip(&data.knobs) {
            knob.value = value;
            knob.mod_source = MOD[m as usize];
        }
        arena.audition = Default::default();
        arena.effects_stack = decode_rack(&data.effects)?;
        if let Some(racks) = &data.layer_effects {
            for (layer, rack) in arena.layer_effects.iter_mut().zip(racks) {
                *layer = decode_rack(rack)?;
            }
        } else {
            arena.layer_effects = Default::default();
        }
        *ws = next;
        Ok(())
    }
}

fn offline_path(base: &Path, raw: &str) -> String {
    let normal = raw.replace('\\', "/");
    if normal.contains(':') || normal.starts_with('/') {
        normal
    } else {
        base.join(normal).to_string_lossy().into_owned()
    }
}

/// v1–v5 did not have typed tracks. Prefer visible material when an old lane
/// contains both visual sources and effect pads; this keeps the legacy image
/// intact instead of silently turning a former video row into an FX-only row.
/// Effect-only and empty lanes retain the normal last-row FX default.
fn legacy_track_role(index: usize, clips: &[Pad]) -> TrackRole {
    let row = index as u16;
    let (has_visual, has_effect) =
        clips
            .iter()
            .filter(|pad| pad.row == row)
            .fold((false, false), |(visual, effect), pad| {
                (
                    // An effect pad also stores a shader ID. Counting that ID as a
                    // picture would silently park every FX-only row on migration.
                    visual || pad.effect.is_none(),
                    effect || pad.effect.is_some(),
                )
            });
    if has_visual {
        TrackRole::Material
    } else if has_effect || index == 3 {
        TrackRole::Effect
    } else {
        TrackRole::Material
    }
}

#[derive(Debug)]
pub struct Reconnect {
    slots: Vec<(u16, u16, String, PathBuf)>,
    #[cfg(any(feature = "gpui-ui", test))]
    held: Vec<(u16, u16, String, PathBuf)>,
    pub unresolved: usize,
}

impl Reconnect {
    /// Scan outside the render loop. Only replace offline paths if the original
    /// slot is still the same at confirmation time, preserving current edits.
    pub fn scan(ws: &StudioWorkspace, root: &Path) -> Result<Self, String> {
        let mut resolver = Resolver::new(Path::new("current.voidshow"), Some(root))?;
        let mut claims = crate::resolume::Claims::default();
        let mut scanned = vec![];
        let mut slots = vec![];
        let mut held = vec![];
        let mut unresolved = 0;
        for row in STAGE_LAYERS {
            for col in 0..ws.stage_columns() {
                let Some(slot) = ws.clip_matrix.slot(row, col) else {
                    continue;
                };
                let Some(raw) = slot.offline_path.as_deref().or(slot.media_path.as_deref()) else {
                    continue;
                };
                let source = resolver.resolve(raw);
                claims.observe(raw, &source);
                match source {
                    Source::Relinked(_) => scanned.push((row, col, raw.to_owned(), source)),
                    Source::Linked(path) if slot.offline_path.is_some() => {
                        slots.push((row, col, raw.to_owned(), path))
                    }
                    Source::Linked(_) => {}
                    _ => unresolved += 1,
                }
            }
        }
        for (row, col, raw, mut source) in scanned {
            claims.defer(&mut source);
            match source {
                Source::Shared(path) => held.push((row, col, raw, path)),
                Source::Relinked(path) => slots.push((row, col, raw, path)),
                _ => unreachable!("only inferred links are scanned"),
            }
        }
        unresolved += held.len();
        Ok(Self {
            slots,
            #[cfg(any(feature = "gpui-ui", test))]
            held,
            unresolved,
        })
    }
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn held(&self) -> &[(u16, u16, String, PathBuf)] {
        &self.held
    }
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn accept_shared(&mut self, row: u16, col: u16, raw: &str, path: &Path) -> bool {
        let Some(index) = self.held.iter().position(|(l, c, old, new)| {
            (*l, *c) == (row, col) && old == raw && new.as_path() == path
        }) else {
            return false;
        };
        self.slots.push(self.held.remove(index));
        self.unresolved -= 1;
        true
    }
    pub fn changes(&self) -> &[(u16, u16, String, PathBuf)] {
        &self.slots
    }
    pub fn apply(&self, ws: &mut StudioWorkspace) -> Result<(), String> {
        if ws.mode != StudioMode::Authoring || ws.arena.take_active {
            return Err("On-Air or TAKE active".into());
        }
        let mut next = ws.clone();
        for (l, c, raw, new) in &self.slots {
            if *c >= next.stage_columns() {
                return Err("Deck changed. Scan again.".into());
            }
            let slot = next
                .clip_matrix
                .slot_mut(*l, *c)
                .ok_or("Missing stage slot")?;
            if slot.active || slot.offline_path.as_ref().or(slot.media_path.as_ref()) != Some(raw) {
                return Err("Clip active or changed. Scan again.".into());
            }
            slot.media_path = Some(new.to_string_lossy().into_owned());
            slot.media_codec = new
                .extension()
                .map(|s| s.to_string_lossy().to_ascii_uppercase());
            slot.media_dims = None;
            slot.offline_path = None;
            slot.has_media = true;
        }
        *ws = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn v7_saved_rotation_lfos_override_the_new_fixed_defaults() {
        use crate::workspace::ModSource;

        let dir = tempdir().unwrap();
        let path = dir.path().join("rotating.voidshow");
        let mut ws = StudioWorkspace::new();
        assert_eq!(ws.arena.knobs[6].mod_source, ModSource::None);
        assert_eq!(ws.arena.layer_strips[1].mod_rotation, ModSource::None);
        let mut legacy = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        assert_eq!(legacy.version, 7);
        // The on-disk LFO id in shows authored before the default changed.
        legacy.knobs[6].1 = 3;
        legacy.strips[1].mod_sources[2] = 3;
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        LoadedShow::open(&path, None)
            .unwrap()
            .apply(&mut ws, true)
            .unwrap();
        assert_eq!(ws.arena.knobs[6].mod_source, ModSource::Lfo);
        assert_eq!(ws.arena.layer_strips[1].mod_rotation, ModSource::Lfo);
        let saved = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        assert_eq!(saved.knobs[6].1, 3);
        assert_eq!(saved.strips[1].mod_sources[2], 3);
    }

    #[test]
    fn layer_order_is_optional_validated_and_never_restores_previous_undo() {
        use crate::workspace::LayerMove;

        let dir = tempdir().unwrap();
        let legacy = dir.path().join("default.voidshow");
        let changed = dir.path().join("moved.voidshow");
        let mut ws = StudioWorkspace::new();
        ws.rename_track(3, "Sky").unwrap();
        let original = save(&ws, &legacy, None).unwrap();
        assert_eq!(original.version(), 7);
        assert!(!fs::read_to_string(&legacy).unwrap().contains("layer_order"));
        ws.move_layer(3, LayerMove::Bottom).unwrap();
        assert_eq!(write_version(&ws), 8);
        let reordered = save(&ws, &changed, None).unwrap();
        assert_eq!(reordered.version(), 8);
        assert_eq!(reordered.deck_count(), 2);
        ws.move_layer(0, LayerMove::Top).unwrap();
        LoadedShow::open(&changed, None)
            .unwrap()
            .apply(&mut ws, true)
            .unwrap();
        assert_eq!(ws.layer_order(), [3, 0, 1, 4]);
        assert_eq!(ws.arena.track_metadata[2].name.as_deref(), Some("Sky"));
        assert!(!ws.can_undo_layer_order());
        LoadedShow::open(&legacy, None)
            .unwrap()
            .apply(&mut ws, true)
            .unwrap();
        assert_eq!(ws.layer_order(), STAGE_LAYERS);
        assert!(!ws.can_undo_layer_order());
        assert_eq!(write_version(&ws), 7);
        let reset = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        assert_eq!(reset.track_layout, original.show.track_layout);
        assert!(reset.decks.is_none());
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&changed).unwrap()).unwrap();
        assert_eq!(
            json["track_layout"]["layer_order"],
            serde_json::json!([2, 0, 1, 3])
        );
        for bad in ["null", "[0,1,1,3]", "[0,1,3,4]", "[0,1,2]", "[0,1,2,3,4]"] {
            json["track_layout"]["layer_order"] = serde_json::from_str(bad).unwrap();
            assert!(Show::parse(&serde_json::to_vec(&json).unwrap()).is_err());
        }
    }

    #[test]
    fn resetting_the_stack_only_downgrades_unmodified_two_deck_shows() {
        use crate::workspace::LayerMove;
        let mut ws = StudioWorkspace::new();
        ws.move_layer(3, LayerMove::Bottom).unwrap();
        ws.undo_layer_order().unwrap();
        assert_eq!(write_version(&ws), 7);
        ws.set_deck_metadata(1, Some("Dusk"), None).unwrap();
        ws.move_layer(3, LayerMove::Bottom).unwrap();
        ws.undo_layer_order().unwrap();
        assert_eq!(write_version(&ws), 8);
        ws.set_deck_metadata(1, None, None).unwrap();
        assert_eq!(write_version(&ws), 7);
        ws.add_deck().unwrap();
        ws.move_layer(3, LayerMove::Bottom).unwrap();
        ws.undo_layer_order().unwrap();
        assert_eq!(write_version(&ws), 8);
        let expanded = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        assert!(expanded.track_layout.unwrap().layer_order.is_none());
    }

    #[test]
    fn transitional_layer_order_is_preserved_and_upgraded_on_save() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let mut input = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        assert_eq!(input.version, 7);
        input.track_layout.as_mut().unwrap().layer_order = Some([2, 0, 1, 3]);
        let old = dir.path().join("previous.voidshow");
        fs::write(&old, serde_json::to_vec(&input).unwrap()).unwrap();
        LoadedShow::open(&old, None).unwrap().apply(&mut ws, true).unwrap();
        assert_eq!(ws.layer_order(), [3, 0, 1, 4]);
        let migrated = save(&ws, &dir.path().join("current.voidshow"), None).unwrap();
        assert_eq!(migrated.version(), 8);
        assert_eq!(migrated.show.track_layout.unwrap().layer_order, Some([2, 0, 1, 3]));
    }

    #[test]
    fn extended_decks_round_trip_without_leaking_into_a_shorter_show() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let original = save(&ws, &dir.path().join("old.voidshow"), None).unwrap();
        assert_eq!(original.version(), 7);
        assert!(!String::from_utf8_lossy(&original.bytes).contains("\"decks\""));
        for _ in 2..MAX_DECKS {
            ws.add_deck().unwrap();
        }
        ws.select_deck(5);
        ws.arena.imported_names[5] = Some("Imported".into());
        ws.arena.imported_layers[5][4] = Some("FX bank".into());
        ws.set_deck_metadata(5, Some("返场"), Some(3)).unwrap();
        ws.assign_slot_shader(0, 59, 2, "Sky").unwrap();
        ws.toggle_slot_persistent(0, 59).unwrap();
        ws.arena.column_names[59] = Some("Outro".into());
        ws.arena.custom_column_names[59] = true;
        ws.clip_matrix.slot_mut(0, 59).unwrap().clip_effects = crate::fx::PRESETS[1].rack();
        let file = dir.path().join("expanded.voidshow");
        save(&ws, &file, None).unwrap();
        let expanded = LoadedShow::open(&file, None).unwrap();
        assert_eq!(expanded.version(), DECK_VERSION);
        assert_eq!(expanded.deck_count(), MAX_DECKS);
        assert_eq!(expanded.name(5), Some("返场"));
        let mut restored = StudioWorkspace::new();
        expanded.apply(&mut restored, true).unwrap();
        assert_eq!(restored.deck_start(), 50);
        assert_eq!(restored.deck_color(5), Some(3));
        assert_eq!(restored.arena.imported_layers[5][4].as_deref(), Some("FX bank"));
        assert_eq!(restored.arena.column_names[59].as_deref(), Some("Outro"));
        assert!(restored.arena.custom_column_names[59]);
        let slot = restored.clip_matrix.slot(0, 59).unwrap();
        assert!(slot.has_media && slot.persistent && !slot.active && !slot.clip_effects.is_empty());
        restored.set_deck_metadata(5, None, None).unwrap();
        assert_eq!(restored.deck_name(5), Some("Imported"));
        original.apply(&mut restored, true).unwrap();
        assert_eq!(restored.stage_columns(), STAGE_COLUMNS);
        for _ in 2..MAX_DECKS {
            restored.add_deck().unwrap();
        }
        let blank = restored.clip_matrix.slot(0, 59).unwrap();
        assert!(!blank.has_media && !blank.persistent && blank.clip_effects.is_empty());
        assert_eq!(restored.deck_name(5), None);
        assert_eq!(restored.arena.imported_layers[5][4], None);
        assert_eq!(restored.arena.column_names[59], None);
        assert!(!restored.arena.custom_column_names[59]);
    }

    #[test]
    fn reject_invalid_deck_counts_names_colors_and_unallocated_columns() {
        let mut ws = StudioWorkspace::new();
        let snapshot = |ws: &StudioWorkspace| Show::snapshot(ws, |s| Ok(s.to_owned())).unwrap();
        let legacy = snapshot(&ws);
        let mut bad = legacy.clone();
        bad.columns.push(None);
        assert!(bad.validate().is_err());
        bad = legacy.clone();
        bad.version = DECK_VERSION;
        assert!(bad.validate().is_err());
        ws.set_deck_metadata(0, None, Some(0)).unwrap();
        assert_eq!(snapshot(&ws).version, DECK_VERSION);
        ws.set_deck_metadata(0, None, None).unwrap();
        assert_eq!(snapshot(&ws), legacy);
        ws.add_deck().unwrap();
        let show = snapshot(&ws);
        assert_eq!(show.columns.len(), 30);
        let reject = |mut bad: Show, edit: fn(&mut Show)| {
            edit(&mut bad);
            assert!(bad.validate().is_err());
        };
        reject(show.clone(), |v| v.version = CURRENT_VERSION);
        reject(show.clone(), |v| v.deck = 3);
        reject(show.clone(), |v| v.names.truncate(2));
        reject(show.clone(), |v| v.layer_names.truncate(2));
        reject(show.clone(), |v| v.columns.truncate(29));
        reject(show.clone(), |v| v.custom_column_names = Some(vec![false; 31]));
        reject(show.clone(), |v| v.decks.as_mut().unwrap()[1].name = Some(" ".into()));
        reject(show.clone(), |v| v.decks.as_mut().unwrap()[1].color = Some(8));
        reject(show.clone(), |v| v.decks.as_mut().unwrap().resize(7, DeckMetadata::default()));
        reject(show.clone(), |v| v.clips[0].col = 30);
        let mut null = serde_json::to_value(&legacy).unwrap();
        null["decks"] = serde_json::Value::Null;
        assert!(Show::parse(&serde_json::to_vec(&null).unwrap()).is_err());
    }

    #[test]
    fn lyric_targets_must_exist_in_the_current_deck_table() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let mut visual = LyricVisual::new(crate::lyrics::parse_lrc("[00:00]Test").unwrap());
        visual.binding = Some(crate::lyrics::LyricBinding {
            track_id: 0,
            clip_id: Some(20),
            clear_on_other_clip_on_track: true,
        });
        assert!(ws.assign_slot_lyrics(3, 10, visual.clone(), "Verse").is_err());
        ws.add_deck().unwrap();
        ws.assign_slot_lyrics(3, 10, visual, "Verse").unwrap();
        let mut show = Show::snapshot(&ws, |s| Ok(s.to_owned())).unwrap();
        let lyrics = show.clips.iter_mut().find_map(|p| p.lyrics.as_mut()).unwrap();
        lyrics.binding.as_mut().unwrap().clip_id = Some(30);
        assert!(show.validate().is_err());
    }

    #[test]
    fn old_column_labels_expire_and_custom_markers_need_valid_names() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.arena.column_names[16] = Some("Imported".into());
        let path = dir.path().join("legacy.voidshow");
        save(&ws, &path, None).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("custom_column_names"));
        ws.arena.custom_column_names[16] = true;
        LoadedShow::open(&path, None).unwrap().apply(&mut ws, true).unwrap();
        assert!(!ws.arena.custom_column_names[16]);
        ws.assign_slot_shader(0, 16, 1, "Pulse").unwrap();
        assert!(ws.arena.column_names[16].is_none());

        let mut saved = Show::parse(&bytes).unwrap();
        let mut flags = [false; 20];
        flags[17] = true;
        saved.custom_column_names = Some(flags.to_vec());
        assert!(saved.validate().is_err());
        saved.columns[17] = Some("x".repeat(33));
        assert!(saved.validate().is_err());
        saved.columns[17] = Some("Drop".into());
        assert!(saved.validate().is_ok());
    }

    fn sample(path: &Path) -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.arena.column_names[1] = Some("间奏".into());
        ws.arena.imported_names[1] = Some("绿光".into());
        ws.arena.imported_layers[1][3] = Some("主画面".into());
        ws.arena.bpm = 112.5;
        ws.arena.effects_stack[0].kind_id = 11;
        ws.arena.layer_strips[3].pos_x = 0.25;
        ws.arena.layer_strips[1].solo = true;
        ws.arena.knobs[3].value = 0.04;
        ws.assign_slot_media(
            3,
            15,
            path.to_string_lossy().into_owned(),
            "主片段".into(),
            "MOV".into(),
            (1920, 1080),
        )
        .unwrap();
        ws.toggle_slot_persistent(3, 15).unwrap();
        ws.select_deck(1);
        ws.trigger_clip_live(3, 15).unwrap();
        ws
    }

    #[test]
    #[ignore = "requires an installed Resolume Avenue 7.4 Example composition"]
    fn installed_example_round_trip() {
        use crate::resolume::{Composition, Selection};
        let path = std::env::var_os("VOIDCAST_RESOLUME_EXAMPLE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from("C:/Program Files/Resolume Arena/default/Example.avc")
            });
        let project = Composition::open(&path, None).unwrap();
        let mut ws = StudioWorkspace::new();
        for i in [0, 1] {
            let page = project
                .page(Selection {
                    deck: i,
                    target: i,
                    apply_bpm: true,
                    apply_layers: true,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(page.apply(&mut ws, true).unwrap(), [15, 18][i]);
        }
        let dir = tempdir().unwrap();
        let path = dir.path().join("导入示例.voidshow");
        save(&ws, &path, None).unwrap();
        let checked = LoadedShow::open(&path, None).unwrap();
        assert_eq!(checked.files().count(), 33);
        assert_eq!(checked.missing(), 0);
        assert_eq!(checked.name(0), Some("Footage Shop"));
        assert_eq!(checked.name(1), Some("Audio Visual"));
        let mut loaded = StudioWorkspace::new();
        checked.apply(&mut loaded, true).unwrap();
        assert_eq!(loaded.arena.column_names, ws.arena.column_names);
        for col in (0..5).chain(10..16) {
            loaded.trigger_arena_column(col).unwrap();
            for row in [0, 1, 3] {
                let after = loaded.clip_matrix.slot(row, col).unwrap();
                let before = ws.clip_matrix.slot(row, col).unwrap();
                assert!(after.active);
                assert_eq!(after.label, before.label);
                assert_eq!(
                    fs::canonicalize(after.media_path.as_ref().unwrap()).unwrap(),
                    fs::canonicalize(before.media_path.as_ref().unwrap()).unwrap()
                );
            }
        }
    }

    #[test]
    fn edit_key_ignores_playback_and_media_availability_but_not_relinking() {
        let mut ws = sample(Path::new("media/take.mov"));
        let key = edit_key(&ws).unwrap();
        ws.arena.clip_playhead = 0.75;
        ws.arena.clip_playing = false;
        ws.arena.active_cue = 2;
        ws.arena.beat_phase = 0.5;
        ws.arena.blackout = true;
        ws.arena.freeze_hold = true;
        ws.arena.midi_mappings.clear();
        ws.select_clip_for_preview(0, 0).unwrap();
        let slot = ws.clip_matrix.slot_mut(3, 15).unwrap();
        slot.transport.generation += 1;
        slot.transport.wraps += 1;
        slot.active = false;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.media_path = None;
        slot.offline_path = Some(r"media\take.mov".into());
        slot.has_media = false;
        assert_eq!(edit_key(&ws).unwrap(), key);
        ws.clip_matrix.slot_mut(3, 15).unwrap().offline_path = Some("media/other.mov".into());
        assert_ne!(edit_key(&ws).unwrap(), key);
    }

    #[test]
    fn edit_key_tracks_saved_controls_racks_and_mix_and_rejects_invalid_state() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 0).unwrap();
        let original = edit_key(&ws).unwrap();
        ws.arena.clip_speed = 1.75;
        let controls = edit_key(&ws).unwrap();
        assert_ne!(controls, original);
        ws.arena.layer_effects[1].push(crate::fx::new_slot(7).unwrap());
        let layer = edit_key(&ws).unwrap();
        assert_ne!(layer, controls);
        ws.clip_matrix
            .slot_mut(1, 7)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(4).unwrap());
        let clip = edit_key(&ws).unwrap();
        assert_ne!(clip, layer);
        ws.arena.knobs[0].value = 0.125;
        let mix = edit_key(&ws).unwrap();
        assert_ne!(mix, clip);
        // Without media references the typed key is exactly the saved projection.
        assert_eq!(
            Show::parse(&serde_json::to_vec(&mix.0).unwrap()).unwrap(),
            Show::capture(&ws, Path::new(".")).unwrap()
        );
        ws.arena.master_opacity = f32::NAN;
        assert!(edit_key(&ws).is_err());
        ws.arena.master_opacity = 1.;
        ws.clip_matrix.layer_opacity.clear();
        assert!(edit_key(&ws).is_err());
    }

    #[test]
    fn pending_fx_distinguishes_draft_changes_from_take_and_history() {
        let mut ws = StudioWorkspace::new();
        ws.arena.effects_stack = vec![
            crate::fx::new_slot(0).unwrap(),
            crate::fx::new_slot(1).unwrap(),
        ];
        let original = edit_key(&ws).unwrap();
        assert!(!pending_fx(&ws));
        let mut draft = ws.arena.effects_stack.clone();
        draft[0].name = "Translated";
        draft[0].param_summary = "Display only";
        assert!(ws.audition_rack(draft));
        assert!(ws.arm_rack());
        assert!(!pending_fx(&ws));
        ws.arena.audition.draft.as_mut().unwrap().swap(0, 1);
        assert!(ws.compare_rack(true));
        assert!(pending_fx(&ws));
        assert_eq!(edit_key(&ws).unwrap(), original);
        assert!(!ws.apply_rack());
        assert!(ws.compare_rack(false));
        assert!(ws.apply_rack());
        assert!(!pending_fx(&ws));
        assert_ne!(edit_key(&ws).unwrap(), original);
        assert!(ws.swap_rack());
        assert_eq!(edit_key(&ws).unwrap(), original);
        assert!(!pending_fx(&ws));
        assert!(ws.audition_rack(Vec::new()));
        assert!(pending_fx(&ws));
        ws.cancel_rack();
        assert!(!pending_fx(&ws));
    }

    #[test]
    fn snapshots_exclude_rehearsal_but_round_trip_all_effects_after_take() {
        let mut ws = StudioWorkspace::new();
        let folder = tempfile::tempdir().unwrap();
        let capture = |ws: &StudioWorkspace| Show::capture(ws, folder.path()).unwrap();
        let original = capture(&ws);
        let rack = (0..crate::fx::COUNT as u8)
            .map(|id| crate::fx::new_slot(id).unwrap())
            .collect::<Vec<_>>();
        assert!(ws.audition_rack(rack.clone()));
        ws.arm_rack();
        assert_eq!(capture(&ws), original);
        assert!(ws.apply_rack());
        let bytes = serde_json::to_vec(&capture(&ws)).unwrap();
        let saved = Show::parse(&bytes).unwrap();
        assert_eq!(
            saved
                .effects
                .iter()
                .map(|item| item.decode().unwrap())
                .collect::<Vec<_>>(),
            rack
        );
    }

    #[test]
    fn musical_controls_round_trip_without_devices_and_old_shows_reset_them() {
        let mut ws = StudioWorkspace::new();
        let dir = tempdir().unwrap();
        let path = dir.path().join("response.voidshow");
        let legacy = dir.path().join("no-response.voidshow");
        save(&ws, &legacy, None).unwrap();
        assert!(!std::fs::read_to_string(&legacy).unwrap().contains("beat_response"));
        let before = edit_key(&ws).unwrap();
        ws.arena.beat_response = serde_json::from_str(
            r#"{"band":"custom","low_hz":72,"high_hz":120,"sensitivity":135}"#,
        ).unwrap();
        assert_ne!(before, edit_key(&ws).unwrap());
        save(&ws, &path, None).unwrap();
        let mut restored = StudioWorkspace::new();
        LoadedShow::open(&path, None).unwrap().apply(&mut restored, true).unwrap();
        assert_eq!(restored.arena.beat_response, ws.arena.beat_response);
        LoadedShow::open(&legacy, None).unwrap().apply(&mut restored, true).unwrap();
        assert_eq!(restored.arena.beat_response, Default::default());
        for (lo, hi, gain) in [(19, 40, 80), (90, 80, 50), (60, 79, 1), (50, 16_001, 60), (20, 50, 201)] {
            let mut bad = Show::capture(&ws, dir.path()).unwrap();
            let b = bad.beat_response.as_mut().unwrap();
            (b.low_hz, b.high_hz, b.sensitivity) = (lo, hi, gain);
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn beat_dot_is_a_local_generator_not_a_file_or_an_effect() {
        let mut ws = StudioWorkspace::new();
        let dir = tempdir().unwrap();
        let path = dir.path().join("dot.voidshow");
        for layer in [0, 3] {
            ws.assign_slot_shader(layer, 10, BEAT_DOT_SHADER, "节拍圆点").unwrap();
            assert!(ws.assign_slot_shader(layer, 10, 13, "Invalid").is_err());
        }
        assert!(ws.set_dot_bounce(0, 0, true).is_err());
        ws.set_dot_bounce(3, 10, true).unwrap();
        assert!(ws.clip_transport((3, 10)).unwrap().dot_bounce);
        assert!(!ws.clip_transport((0, 10)).unwrap().dot_bounce);
        save(&ws, &path, None).unwrap();
        let saved = LoadedShow::open(&path, None).unwrap();
        let mut restored = StudioWorkspace::new();
        saved.apply(&mut restored, true).unwrap();
        assert_eq!(restored.arena.selected_clip, None);
        for layer in [0, 3] {
            let slot = restored.clip_matrix.slot(layer, 10).unwrap();
            assert_eq!(slot.shader_kind, Some(BEAT_DOT_SHADER));
            assert_eq!(slot.transport.dot_bounce, layer == 3);
            assert!(slot.has_media && !slot.active && slot.media_path.is_none());
            assert!(slot.effect_clip.is_none() && !slot.manual_only());
        }
        restored.trigger_arena_column(10).unwrap();
        assert!(restored.clip_matrix.slot(3, 10).unwrap().active);
        restored.set_dot_bounce(3, 10, false).unwrap();
        assert!(!restored.clip_transport((3, 10)).unwrap().dot_bounce);
        restored.set_dot_bounce(3, 10, true).unwrap();
        restored.clear_slot(3, 10).unwrap();
        restored.assign_slot_shader(3, 10, BEAT_DOT_SHADER, "Beat Dot").unwrap();
        assert!(!restored.clip_transport((3, 10)).unwrap().dot_bounce);
    }

    #[test]
    fn layer_effect_racks_round_trip_independently() {
        let mut ws = StudioWorkspace::new();
        let folder = tempfile::tempdir().unwrap();
        ws.arena.layer_effects[1] = vec![
            crate::fx::new_slot(12).unwrap(),
            crate::fx::new_slot(17).unwrap(),
        ];
        ws.arena.layer_effects[1][0].opacity = 0.42;
        ws.arena.layer_effects[3] = vec![crate::fx::new_slot(19).unwrap()];
        let saved = save(&ws, &folder.path().join("layers.voidshow"), None).unwrap();
        assert_eq!(saved.version(), CURRENT_VERSION);
        let mut loaded = StudioWorkspace::new();
        saved.apply(&mut loaded, true).unwrap();
        assert_eq!(loaded.arena.layer_effects, ws.arena.layer_effects);
    }

    #[test]
    fn sparse_clip_effects_round_trip() {
        let d = tempdir().unwrap();
        let path = d.path().join("clip-effects.voidshow");
        let mut ws = sample(&d.path().join("missing.mov"));
        let mut fx = crate::fx::new_slot(14).unwrap();
        fx.opacity = 0.37;
        fx.param_value = 2.4;
        fx.mod_source = MOD[2];
        fx.trigger = crate::fx::Trigger::Bass;
        fx.blend_mode = BlendMode::LumaKey;
        fx.bypassed = true;
        fx.expanded = false;

        // One generator, one offline pad, and a preset staged before picking media.
        for (layer, col) in [(4, 0), (3, 15), (1, 7)] {
            ws.clip_matrix.slot_mut(layer, col).unwrap().clip_effects =
                vec![fx.clone(), crate::fx::new_slot(9).unwrap()];
        }
        fx.blend_mode = BlendMode::Multiply;
        fx.trigger = crate::fx::Trigger::Band;
        ws.arena.layer_effects[2] = vec![fx.clone()];
        fx.blend_mode = BlendMode::Screen;
        fx.trigger = crate::fx::Trigger::Hit;
        ws.arena.effects_stack = vec![fx];
        let loaded = save(&ws, &path, None).unwrap();
        assert_eq!(loaded.fx_count(), 8);
        assert_eq!(loaded.show.clip_effects.as_ref().unwrap().len(), 3);
        let mut restored = StudioWorkspace::new();
        for col in [0, 7] {
            restored.clip_matrix.slot_mut(0, col).unwrap().clip_effects =
                crate::fx::PRESETS[0].rack();
        }
        loaded.apply(&mut restored, true).unwrap();
        for (layer, col) in [(4, 0), (3, 15), (1, 7), (0, 0), (0, 7)] {
            assert_eq!(
                restored.clip_matrix.slot(layer, col).unwrap().clip_effects,
                ws.clip_matrix.slot(layer, col).unwrap().clip_effects,
                "rack mismatch at ({layer}, {col})"
            );
        }
        assert_eq!(Show::capture(&restored, d.path()).unwrap(), loaded.show);
        assert!(!restored.clip_matrix.slot(1, 7).unwrap().has_media);
        assert!(restored
            .clip_matrix
            .slot(3, 15)
            .unwrap()
            .offline_path
            .is_some());
        assert_eq!(restored.arena.layer_effects, ws.arena.layer_effects);
        assert_eq!(restored.arena.effects_stack, ws.arena.effects_stack);
    }

    #[test]
    fn switching_shows_releases_freeze_and_pattern_but_never_lifts_blackout() {
        let d = tempdir().unwrap();
        let loaded = save(
            &StudioWorkspace::new(),
            &d.path().join("show.voidshow"),
            None,
        )
        .unwrap();
        let mut ws = StudioWorkspace::new();
        ws.arena.show_test_card = true;
        ws.arena.freeze_hold = true;
        ws.arena.blackout = true;
        assert!(loaded.apply(&mut ws, false).is_err());
        assert!(ws.arena.show_test_card && ws.arena.freeze_hold);
        loaded.apply(&mut ws, true).unwrap();
        assert!(!ws.arena.show_test_card && !ws.arena.freeze_hold);
        assert!(ws.arena.blackout);
    }

    #[test]
    fn legacy_shows_default_blend_and_clear_absent_racks() {
        let d = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.arena.track_metadata[0].name = Some("Custom".into());
        ws.arena.effects_stack = vec![crate::fx::new_slot(3).unwrap()];
        ws.arena.layer_effects[2] = vec![crate::fx::new_slot(11).unwrap()];
        let mut json = serde_json::to_value(Show::capture(&ws, d.path()).unwrap()).unwrap();
        for field in ["/effects/0", "/layer_effects/2/0"] {
            json.pointer_mut(field)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("blend_mode");
        }
        for (version, absent) in [
            (4u16, "clip_controls"),
            (3, "clip_effects"),
            (2, "layer_effects"),
            (1, "track_layout"),
        ] {
            json["version"] = version.into();
            json.as_object_mut().unwrap().remove(absent);
            if version < 6 {
                if let Some(tracks) = json
                    .pointer_mut("/track_layout/tracks")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for track in tracks {
                        track.as_object_mut().unwrap().remove("role");
                    }
                }
            }
            let path = d.path().join(format!("legacy-{version}.voidshow"));
            fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
            let loaded = LoadedShow::open(&path, None).unwrap();
            assert_eq!(loaded.version(), version);
            let mut restored = StudioWorkspace::new();
            restored.arena.layer_effects[0] = crate::fx::PRESETS[0].rack();
            restored.arena.clip_speed = 3.;
            restored
                .clip_matrix
                .slot_mut(0, 0)
                .unwrap()
                .transport
                .fit_mode = 0;
            restored.clip_matrix.slot_mut(1, 7).unwrap().clip_effects =
                crate::fx::PRESETS[1].rack();
            loaded.apply(&mut restored, true).unwrap();
            assert_eq!(restored.arena.effects_stack, ws.arena.effects_stack);
            assert!(restored
                .clip_matrix
                .slot(1, 7)
                .unwrap()
                .clip_effects
                .is_empty());
            assert_eq!(
                restored.arena.track_metadata[0].name.as_deref(),
                (version >= 2).then_some("Custom")
            );
            assert_eq!(restored.track_role(4), Some(TrackRole::Effect));
            assert!(restored.can_trigger_remote_clip(4, 0));
            assert_eq!(restored.track_role(0), Some(TrackRole::Material));
            assert_eq!(restored.arena.clip_speed, 1.);
            assert_eq!(restored.clip_transport((0, 0)).unwrap().fit_mode, 2);
            assert!(Show::capture(&restored, d.path())
                .unwrap()
                .clip_controls
                .unwrap()
                .is_empty());
            if version >= 3 {
                assert_eq!(restored.arena.layer_effects, ws.arena.layer_effects);
            } else {
                assert!(restored.arena.layer_effects.iter().all(Vec::is_empty));
            }
        }
    }

    #[test]
    fn v5_legacy_visual_on_effect_default_row_is_kept_visible() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Material).unwrap();
        ws.assign_slot_shader(4, 9, 7, "Old L4 visual").unwrap();
        let mut json = serde_json::to_value(Show::capture(&ws, dir.path()).unwrap()).unwrap();
        json["version"] = 5.into();
        for track in json
            .pointer_mut("/track_layout/tracks")
            .unwrap()
            .as_array_mut()
            .unwrap()
        {
            track.as_object_mut().unwrap().remove("role");
        }

        let path = dir.path().join("legacy-l4-visual.voidshow");
        fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let loaded = LoadedShow::open(&path, None).unwrap();
        let mut restored = StudioWorkspace::new();
        loaded.apply(&mut restored, true).unwrap();

        assert_eq!(restored.track_role(4), Some(TrackRole::Material));
        assert_eq!(
            restored.clip_matrix.slot(4, 9).unwrap().shader_kind,
            Some(7)
        );
        assert!(restored.slot_role_compatible(4, 9));
    }

    #[test]
    fn v6_persists_typed_tracks_and_round_trips_roles() {
        let dir = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        ws.set_track_role(4, TrackRole::Lyrics).unwrap();
        let show = Show::capture(&ws, dir.path()).unwrap();
        assert_eq!(show.version, CURRENT_VERSION);
        assert_eq!(
            show.track_layout.as_ref().unwrap().tracks[1].role,
            Some(TrackRole::Overlay)
        );
        let path = dir.path().join("typed.voidshow");
        let mut legacy = show;
        legacy.version = 6;
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let loaded = LoadedShow::open(&path, None).unwrap();
        assert_eq!(loaded.version(), 6);
        let mut next = StudioWorkspace::new();
        loaded.apply(&mut next, true).unwrap();
        assert_eq!(next.track_role(1), Some(TrackRole::Overlay));
        assert_eq!(next.track_role(4), Some(TrackRole::Lyrics));
        let current = save(&next, &path, Some(&loaded)).unwrap();
        assert_eq!(current.version(), 7);
        assert_eq!(current.show.track_layout, legacy.track_layout);
    }

    #[test]
    fn rejects_invalid_effects_in_each_scope_before_loading() {
        let d = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        ws.arena.layer_effects[0] = crate::fx::PRESETS[0].rack();
        ws.clip_matrix.slot_mut(1, 7).unwrap().clip_effects = crate::fx::PRESETS[1].rack();
        let valid = serde_json::to_value(Show::capture(&ws, d.path()).unwrap()).unwrap();
        Show::parse(&serde_json::to_vec(&valid).unwrap()).unwrap();
        let rejects = |json: &serde_json::Value| {
            assert!(Show::parse(&serde_json::to_vec(json).unwrap()).is_err());
        };
        for scope in ["/effects", "/layer_effects/0", "/clip_effects/0/effects"] {
            let mut invalid = valid.clone();
            invalid.pointer_mut(scope).unwrap()[0]["blend_mode"] = BlendMode::ALL.len().into();
            rejects(&invalid);
            let mut duplicate = valid.clone();
            let rack = duplicate
                .pointer_mut(scope)
                .unwrap()
                .as_array_mut()
                .unwrap();
            rack.push(rack[0].clone());
            rejects(&duplicate);
        }
        let mut duplicate = valid.clone();
        let records = duplicate["clip_effects"].as_array_mut().unwrap();
        records.push(records[0].clone());
        rejects(&duplicate);
        for (key, value) in [
            ("effects", serde_json::json!([])),
            ("row", STAGE_LAYERS.len().into()),
            ("col", STAGE_COLUMNS.into()),
        ] {
            let mut invalid = valid.clone();
            invalid["clip_effects"][0][key] = value;
            rejects(&invalid);
        }
        for field in [
            "track_layout",
            "layer_effects",
            "clip_effects",
            "clip_controls",
        ] {
            let mut invalid = valid.clone();
            invalid.as_object_mut().unwrap().remove(field);
            rejects(&invalid);
        }
    }

    #[test]
    fn foreign_absolute_media_stays_offline_after_save_and_recovery() {
        let dir = tempdir().unwrap();
        let foreign = if cfg!(windows) {
            "/Volumes/Guest/现场.mov"
        } else {
            "D:/Guest/现场.mov"
        };
        let path = dir.path().join("imported.voidshow");
        let saved = save(&sample(Path::new(foreign)), &path, None).unwrap();
        let check = |show: &LoadedShow| {
            let (_, _, raw, source) = show.files().next().unwrap();
            assert_eq!(raw, foreign);
            assert!(matches!(source, Source::Missing));
        };
        check(&saved);
        let mut desk = StudioWorkspace::new();
        saved.apply(&mut desk, true).unwrap();
        let slot = desk.clip_matrix.slot(3, 15).unwrap();
        assert!(slot.media_path.is_none());
        assert_eq!(slot.offline_path.as_deref(), Some(foreign));
        check(&save(&desk, &dir.path().join("copy.voidshow"), None).unwrap());
        #[cfg(feature = "gpui-ui")]
        {
            let data = edit_key(&desk).unwrap().recovery_bytes().unwrap();
            check(&LoadedShow::from_recovery(dir.path(), data).unwrap());
        }
        // URL, share, and drive-relative inputs must not become offline aliases.
        for bad in [
            "https://invalid.example/a.mov",
            "//server/x.mov",
            "D:clip.mov",
        ] {
            assert!(save_path(dir.path(), bad).is_err());
        }
    }

    #[test]
    fn portable_round_trip_saved_off_air() {
        let d = tempdir().unwrap();
        let base = d.path().join("project");
        fs::create_dir(&base).unwrap();
        let src = base.join("中文 片段.mov");
        fs::write(&src, []).unwrap();
        let ws = sample(&src);
        let path = base.join("夜场.voidshow");
        let snapshot = save(&ws, &path, None).unwrap();
        assert!(snapshot
            .files()
            .any(|(_, _, raw, _)| raw == "中文 片段.mov"));
        let moved = d.path().join("演出现场");
        fs::rename(&base, &moved).unwrap();
        let new = LoadedShow::open(&moved.join("夜场.voidshow"), None).unwrap();
        assert_eq!(new.missing(), 0);
        let mut dest = StudioWorkspace::new();
        dest.apply_default_scene();
        let program = dest.clip_matrix.active_slot_per_layer.clone();
        assert!(new.apply(&mut dest, false).is_err());
        dest.enter_on_air().unwrap();
        assert!(new.apply(&mut dest, true).is_err());
        assert_eq!(dest.clip_matrix.active_slot_per_layer, program);
        dest.exit_on_air();
        new.apply(&mut dest, true).unwrap();
        assert_eq!(new.show, Show::capture(&dest, &moved).unwrap());
        assert!(dest
            .clip_matrix
            .active_slot_per_layer
            .iter()
            .all(Option::is_none));
        assert_eq!(dest.arena.selected_clip, None);
        assert_eq!(dest.arena.imported_names[1], Some("绿光".to_owned()));
        assert_eq!(dest.arena.layer_strips[3].pos_x, 0.25);
        assert_eq!(dest.arena.effects_stack[0].kind_id, 11);
        dest.trigger_arena_column(15).unwrap();
        assert!(dest.clip_matrix.slot(3, 15).unwrap().active);
    }

    #[test]
    fn same_named_offline_files_do_not_merge_on_preview_or_workspace_scan() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("restored");
        fs::create_dir(&root).unwrap();
        let candidate = root.join("loop.mov");
        fs::write(&candidate, b"one clip").unwrap();
        let intact = root.join("repeat.mov");
        fs::write(&intact, b"shared reference").unwrap();
        let mut ws = StudioWorkspace::new();
        for _ in 0..4 {
            ws.add_deck().unwrap();
        }
        for (column, name) in [
            (0, "Offline/001/loop.mov"),
            (59, "Offline/002/loop.mov"),
            (1, "old/repeat.mov"),
            (2, "old/repeat.mov"),
        ] {
            ws.assign_slot_media(
                0, column, dir.path().join(name).to_string_lossy().into_owned(),
                name.into(), "MOV".into(), (1920, 1080),
            ).unwrap();
        }
        let path = dir.path().join("show.voidshow");
        let saved = save(&ws, &path, None).unwrap();
        assert_eq!(saved.missing(), 4);
        let mut preview = LoadedShow::open(&path, Some(&root)).unwrap();
        assert_eq!(preview.missing(), 2);
        // Two slots referencing the very same original still relink normally.
        assert_eq!(preview.files().filter(|(_, _, _, s)| s.path() == Some(intact.as_path())).count(), 2);
        let raw = preview.files().find(|(_, c, _, _)| *c == 59).unwrap().2.to_owned();
        assert!(!preview.accept_shared(0, 59, &raw, &intact));
        assert!(preview.accept_shared(0, 59, &raw, &candidate));
        assert_eq!(preview.missing(), 1);
        preview.apply(&mut ws, true).unwrap();
        assert!(ws.clip_matrix.slot(0, 0).unwrap().offline_path.is_some());
        let last = ws.clip_matrix.slot(0, 59).unwrap();
        assert_eq!(last.media_path.as_deref(), candidate.to_str());
        assert!(!last.active);
        // Already-online files reserve their target on later scans.
        let again = Reconnect::scan(&ws, &root).unwrap();
        assert_eq!(again.held().len(), 1);
        assert!(again.changes().is_empty());

        saved.apply(&mut ws, true).unwrap();
        let mut scan = Reconnect::scan(&ws, &root).unwrap();
        assert_eq!((scan.changes().len(), scan.held().len(), scan.unresolved), (2, 2, 2));
        let (l, c, old, new) = scan.held().iter().find(|(_, c, _, _)| *c == 59).unwrap().clone();
        assert!(!scan.accept_shared(l, c, "stale", &new));
        assert!(scan.accept_shared(l, c, &old, &new));
        assert!(!scan.accept_shared(l, c, &old, &new));
        assert_eq!((scan.changes().len(), scan.held().len(), scan.unresolved), (3, 1, 1));
        scan.apply(&mut ws).unwrap();
        assert!(ws.clip_matrix.slot(0, 0).unwrap().offline_path.is_some());
        assert_eq!(ws.clip_matrix.slot(0, 59).unwrap().media_path.as_deref(), candidate.to_str());
        assert!(!ws.clip_matrix.slot(0, 59).unwrap().active);
        assert_eq!(LoadedShow::open(&path, None).unwrap().missing(), 4);
    }

    #[test]
    fn reconnect_offline_without_resetting_edited_bpm() {
        let d = tempdir().unwrap();
        let media = d.path().join("media.mov");
        let mut source = sample(&media);
        let rack = crate::fx::PRESETS[0].rack();
        source.clip_matrix.slot_mut(3, 15).unwrap().clip_effects = rack.clone();
        let saved = save(&source, &d.path().join("a.voidshow"), None).unwrap();
        assert_eq!(saved.missing(), 1);
        let mut ws = StudioWorkspace::new();
        saved.apply(&mut ws, true).unwrap();
        assert!(ws.trigger_clip_live(3, 15).is_err());
        let media_dir = d.path().join("media");
        fs::create_dir(&media_dir).unwrap();
        fs::write(media_dir.join("media.mov"), []).unwrap();
        let relink = Reconnect::scan(&ws, &media_dir).unwrap();
        assert_eq!(relink.changes().len(), 1);
        ws.arena.bpm = 143.0;
        relink.apply(&mut ws).unwrap();
        assert_eq!(ws.arena.bpm, 143.);
        assert!(ws.clip_matrix.slot(3, 15).unwrap().persistent);
        assert!(ws.clip_matrix.slot(3, 15).unwrap().offline_path.is_none());
        assert_eq!(ws.clip_matrix.slot(3, 15).unwrap().clip_effects, rack);
        assert!(ws.trigger_clip_live(3, 15).is_ok());
        assert!(relink.apply(&mut ws).is_err());
    }
    #[test]
    fn write_checks_and_previous_file() {
        let d = tempdir().unwrap();
        let path = d.path().join("project.voidshow");
        let mut ws = StudioWorkspace::new();
        let saved = save(&ws, &path, None).unwrap();
        ws.arena.bpm = 144.;
        assert!(save(&ws, &path, None).is_err());
        let current = save(&ws, &path, Some(&saved)).unwrap();
        assert_eq!(current.bpm(), 144.);
        let backup = fs::read_dir(d.path())
            .unwrap()
            .find_map(|x| {
                let p = x.unwrap().path();
                (p != path).then_some(p)
            })
            .unwrap();
        assert_eq!(LoadedShow::open(&backup, None).unwrap().bpm(), 128.);
        fs::write(&path, b"changed").unwrap();
        assert!(save(&ws, &path, Some(&current)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        assert!(save(&ws, &d.path().join("lost.avc"), None).is_err());
    }
    #[test]
    fn rejects_invalid_shapes_values_and_remote_paths() {
        let d = tempdir().unwrap();
        let ws = sample(&d.path().join("media.mov"));
        let show = Show::capture(&ws, d.path()).unwrap();
        let mut malformed = show.clone();
        malformed.clips.push(malformed.clips[0].clone());
        assert!(malformed.validate().is_err());
        for bad in [
            "//host/a.mov",
            "C:/file.unknown",
            "http://host/remote.gif",
            r"\\host\a.mov",
        ] {
            let mut badshow = show.clone();
            badshow
                .clips
                .iter_mut()
                .find(|p| p.file.is_some())
                .unwrap()
                .file = Some(bad.to_owned());
            assert!(badshow.validate().is_err());
        }
        let mut bad = show.clone();
        bad.effects[1].kind_id = crate::fx::COUNT as u8;
        assert!(bad.validate().is_err());
        bad = show.clone();
        bad.strips[0].mod_sources[0] = 5;
        assert!(bad.validate().is_err());
        bad = show.clone();
        bad.strips[3].opacity = f32::NAN;
        assert!(bad.validate().is_err());
        bad = show.clone();
        bad.version = 3;
        bad.clip_controls = None;
        bad.clip_effects = None;
        bad.layer_effects = None;
        assert!(bad.validate().is_err());
        assert!(Show::parse(b"[]").is_err());
        assert!(Show::parse(&vec![b' '; MAX_BYTES as usize + 1]).is_err());
    }
}
