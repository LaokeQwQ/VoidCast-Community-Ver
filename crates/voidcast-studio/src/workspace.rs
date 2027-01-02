//! Authoring vs On-Air Studio State & Layout Model.
//!
//! Enforces VoidCast Redline R7:
//! - Authoring Dock layout (Clip Matrix 500+ virtualized slots, Program/Preview/4x4 Multiview Atlas,
//!   Pull-Based Node Graph canvas, WGSL Shader Editor buffer, Inspector, GPU Profiler)
//! - On-Air Locked layout (high-contrast Tally bar, >=48px touch/hit targets,
//!   structural edit lock guard returning `StudioError::OnAirLocked`,
//!   and explicit two-step Hot-Fix Overlay confirmation state)

use std::fmt;

use crate::i18n::Strings;
use crate::smart_assist::{AssetKind, TrackRole};

mod manual;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) mod column_check;
mod transition;
use manual::SceneLane;
pub(crate) use manual::PictureSignals;
pub use manual::{AudioPad, AudioReaction, AudioReactionMode, BeatResponse};
#[cfg(feature = "gpui-ui")]
pub use manual::BeatBand;
#[cfg(feature = "gpui-ui")]
mod rhythm;
#[cfg(feature = "gpui-ui")]
pub(crate) use rhythm::{BeatMeter, MusicalHit};

#[cfg(feature = "gpui-ui")]
pub(crate) mod duplicate;
#[cfg(feature = "gpui-ui")]
pub(crate) mod replacement;

/// Portable builds carry samples next to Studio. Development builds use the repository tree.
pub fn samples_dir() -> std::path::PathBuf {
    static SAMPLES: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    SAMPLES.get_or_init(|| {
        std::env::current_exe().ok()
            .and_then(|p| {
                let dir = p.parent()?;
                #[cfg(target_os = "macos")]
                if dir.file_name().is_some_and(|name| name == "MacOS") {
                    let samples = dir.parent()?.join("Resources/assets/samples");
                    if samples.is_dir() {
                        return Some(samples);
                    }
                }
                Some(dir.join("assets/samples"))
            })
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| std::path::PathBuf::from("assets/samples"))
    }).clone()
}

/// Minimum interactive hit target dimension in On-Air live show mode (logical px).
pub const ON_AIR_MIN_HIT_TARGET_PX: f32 = 48.0;

mod program_size;
pub use program_size::valid_program_size;
#[cfg(feature = "gpui-ui")]
pub(crate) use program_size::{monitor_size, valid_ndi_size, valid_spout_size};

/// Program shortcuts. Custom dimensions are checked independently of the presets.
/// Resolution belongs to this machine, never to an imported show.
pub const PROGRAM_SIZES: [[u32; 2]; 4] = [
    [768, 432], [1280, 720], [1920, 1080], [3840, 2160],
];
pub const OUTPUT_HZ: u32 = 60;
pub const MAX_DELAY_BYTES: u64 = 512 * 1024 * 1024;

pub fn delay_capacity(delay_ms: u16) -> usize {
    // The spare image absorbs capture jitter, not another interval of delay.
    (u32::from(delay_ms) * OUTPUT_HZ).div_ceil(1_000) as usize + usize::from(delay_ms != 0)
}

pub fn delay_memory(size: [u32; 2], delay_ms: u16) -> u64 {
    (u64::from(size[0]) * u64::from(size[1]))
        .saturating_mul(4)
        .saturating_mul(delay_capacity(delay_ms) as u64)
}

/// CE uses four live buses. Model index 2 is a legacy, off-stage scratch row.
/// Matrix, network control, shared Looks and GPU textures use this single mapping.
pub const STAGE_LAYERS: [u16; 4] = [0, 1, 3, 4];

/// Zero-based L1–L4 identities in paint order, never sparse engine row IDs.
pub(crate) const DEFAULT_LAYER_ORDER: [u8; 4] = [0, 1, 2, 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerMove {
    Up,
    Down,
    Top,
    Bottom,
}

pub(crate) fn valid_layer_order(mut order: [u8; 4]) -> bool {
    order.sort_unstable();
    order == DEFAULT_LAYER_ORDER
}

/// Stable UI palette IDs for the four broadcast tracks. Colors are persisted as
/// palette IDs so a theme can change without rewriting project files.
pub const TRACK_COLOR_PALETTE: [u32; 8] = [
    0x42D9CC, 0x5CA8FF, 0xA67CFF, 0xFF6F91, 0xFFB84D, 0x8ED081, 0xF071D8, 0xE8E9EF,
];
pub const DECK_COLUMNS: u16 = 10;
/// The v1 controller/tally wire format and legacy show files always use two decks.
pub const STAGE_COLUMNS: u16 = 2 * DECK_COLUMNS;
pub const MAX_DECKS: usize = 6;
pub const MAX_STAGE_COLUMNS: u16 = MAX_DECKS as u16 * DECK_COLUMNS;
// Clip IDs encode layer * 64 + column. Appending a deck must not renumber any pad.
const _: () = assert!(MAX_STAGE_COLUMNS <= 64);

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeckMetadata {
    pub(crate) name: Option<String>,
    pub(crate) color: Option<u8>,
}

impl DeckMetadata {
    pub(crate) fn valid(&self) -> bool {
        self.name.as_deref().is_none_or(valid_deck_name)
            && self.color.is_none_or(|c| usize::from(c) < TRACK_COLOR_PALETTE.len())
    }
}

pub(crate) fn valid_deck_name(text: &str) -> bool {
    valid_column_name(text)
}

pub(crate) fn valid_column_name(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= 32
        && !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

/// Append-only IDs for local projects; shared Look v1 remains on 0..=11.
pub const BEAT_DOT_SHADER: u8 = 12;
pub const SHADER_COUNT: u8 = BEAT_DOT_SHADER + 1;

pub fn stage_layer(index: usize) -> Option<u16> {
    STAGE_LAYERS.get(index).copied()
}

/// Built-in 5-layer × 8-column procedural starter & Effect Clip layout `(layer, col, shader_id, fx_kind)`.
pub const STARTER_SLOT_LAYOUT: [(u16, u16, u8, Option<EffectClipKind>); 26] = [
    // L1 Main Background (layer 0) — TestBars moved quietly to Column 6 (index 5)
    (0, 0, 6, None),  // ObsidianMonolith
    (0, 1, 7, None),  // LiquidChrome
    (0, 2, 8, None),  // HyperTunnel
    (0, 3, 5, None),  // StageGrid
    (0, 4, 10, None), // CausticGlass
    (0, 5, 4, None),  // TestBars (Column 6 utility calibration)
    // L2 Geometric Motion (layer 1)
    (1, 0, 10, None), // CausticGlass
    (1, 1, 11, None), // KineticRibbon
    (1, 2, 0, None),  // AudioFft
    (1, 3, 7, None),  // LiquidChrome
    (1, 4, 5, None),  // StageGrid
    // L3 Audio Reactive (model layer 2)
    (2, 0, 0, None),  // AudioFft
    (2, 1, 2, None),  // GlitchWave
    (2, 2, 3, None),  // PulseScan
    (2, 3, 11, None), // KineticRibbon
    (2, 4, 0, None),  // AudioFft
    // L3 Spatial Beams in UI (model layer 3)
    (3, 0, 1, None), // PrismBeams
    (3, 1, 9, None), // LaserLattice
    (3, 2, 3, None), // PulseScan
    (3, 3, 2, None), // GlitchWave
    (3, 4, 8, None), // HyperTunnel
    // L4 Global Effect Clips in UI (model layer 4)
    (4, 0, 8, Some(EffectClipKind::Kaleidoscope)),
    (4, 1, 10, Some(EffectClipKind::MirrorX)),
    (4, 2, 2, Some(EffectClipKind::RgbGlitch)),
    (4, 3, 9, Some(EffectClipKind::BeatStrobe)),
    (4, 4, 1, Some(EffectClipKind::BloomSurge)),
];

/// A global effect pad. The original macros have their own parameters;
/// they are not aliases for the first five effects in the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectClipKind {
    Kaleidoscope,
    MirrorX,
    RgbGlitch,
    BeatStrobe,
    BloomSurge,
    Rack(u8),
}

impl EffectClipKind {
    // Stable show and poster IDs; never derive these from Rust discriminants.
    const RACK_START: u8 = 5;
    pub(crate) const COUNT: usize = Self::RACK_START as usize + crate::fx::COUNT;
    // Like the five macros, rack pads carry a base image for the poster.
    // This is not a generator to be composited into Program.
    pub(crate) const RACK_SHADER: u8 = 11; // KineticRibbon

    pub(crate) const fn code(self) -> Option<u8> {
        Some(match self {
            Self::Kaleidoscope => 0,
            Self::MirrorX => 1,
            Self::RgbGlitch => 2,
            Self::BeatStrobe => 3,
            Self::BloomSurge => 4,
            Self::Rack(kind) if (kind as usize) < crate::fx::COUNT => Self::RACK_START + kind,
            Self::Rack(_) => return None,
        })
    }

    pub(crate) const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::Kaleidoscope,
            1 => Self::MirrorX,
            2 => Self::RgbGlitch,
            3 => Self::BeatStrobe,
            4 => Self::BloomSurge,
            _ if (code as usize) < Self::COUNT => Self::Rack(code - Self::RACK_START),
            _ => return None,
        })
    }
}

const _: () = assert!(EffectClipKind::COUNT <= u8::MAX as usize + 1);

/// Studio operating mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StudioMode {
    Authoring,
    OnAir,
}

/// Errors returned by workspace operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioError {
    /// Structural topology/shader/slice mutations are forbidden while On-Air.
    OnAirLocked { action: &'static str },
    /// Pre-Flight Check failed before transitioning to On-Air.
    PreFlightFailed(Vec<&'static str>),
    /// Hot-Fix Overlay mapping adjustment attempted without explicit confirmation.
    HotFixNotConfirmed,
    /// Invalid slot, layer, or node index.
    OutOfBounds(&'static str),
}

impl fmt::Display for StudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OnAirLocked { action } => {
                write!(f, "ErrOnAirLocked: '{action}' blocked while ON-AIR")
            }
            Self::PreFlightFailed(reasons) => {
                write!(f, "Pre-Flight Check failed: {}", reasons.join(", "))
            }
            Self::HotFixNotConfirmed => {
                write!(f, "Hot-Fix Overlay requires explicit operator confirmation")
            }
            Self::OutOfBounds(what) => write!(f, "index out of bounds: {what}"),
        }
    }
}

impl std::error::Error for StudioError {}

/// Pre-Flight Check report required before entering On-Air mode (Redline R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreFlightCheck {
    pub assets_verified: bool,
    pub wgsl_precompiled: bool,
    pub edid_online: bool,
    pub vram_within_budget: bool,
    pub clock_locked: bool,
}

impl PreFlightCheck {
    pub const fn all_green() -> Self {
        Self {
            assets_verified: true,
            wgsl_precompiled: true,
            edid_online: true,
            vram_within_budget: true,
            clock_locked: true,
        }
    }

    pub fn validate(&self) -> Result<(), StudioError> {
        let mut failures = Vec::new();
        if !self.assets_verified {
            failures.push("assets_missing");
        }
        if !self.wgsl_precompiled {
            failures.push("wgsl_uncompiled");
        }
        if !self.edid_online {
            failures.push("edid_offline");
        }
        if !self.vram_within_budget {
            failures.push("vram_over_budget");
        }
        if !self.clock_locked {
            failures.push("clock_unlocked");
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(StudioError::PreFlightFailed(failures))
        }
    }
}

/// Authoring Dock panel identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockPanelKind {
    ClipMatrix,
    ProgramPreviewMultiview,
    NodeGraph,
    WgslEditor,
    Inspector,
    GpuProfiler,
}

/// Dock panel layout descriptor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockPanelState {
    pub kind: DockPanelKind,
    pub visible: bool,
    pub hit_target_px: f32,
}

/// Single slot in the virtualized 500+ Clip Matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSlot {
    pub id: u32,
    pub layer: u16,
    pub column: u16,
    pub label: String,
    pub has_media: bool,
    pub active: bool,
    pub persistent: bool,
    /// Built-in WGSL shader ID when populated with a procedural generator.
    pub shader_kind: Option<u8>,
    /// Global effect pad rather than a video source, on any visible track.
    pub effect_clip: Option<EffectClipKind>,
    /// Hand-performed text. The playhead never advances these lines.
    pub lyrics: Option<crate::lyrics::LyricVisual>,
    /// Local audio input, or an unbound placeholder in an imported show.
    pub audio_input: Option<AudioPad>,
    /// Per-clip effects. Legacy v4 files can also pre-arm an empty slot.
    pub clip_effects: Vec<ArenaEffectSlot>,
    /// Local filesystem media path when loaded from `LocalFileBrowser` / `LocalMediaPlayer`.
    pub media_path: Option<String>,
    pub offline_path: Option<String>,
    /// Decoded media codec tag (e.g. `"PNG"`, `"GIF"`, `"HAP1"`, `"H264"`).
    pub media_codec: Option<String>,
    /// Decoded media dimensions `(width, height)`.
    pub media_dims: Option<(u32, u32)>,
    // The inspector mirrors the selected slot. Only authored settings are serialized.
    pub(crate) transport: ClipTransport,
}

fn file_kind(codec: &str) -> AssetKind {
    if ["png", "jpeg", "jpg", "webp", "bmp", "gif"]
        .iter()
        .any(|image| image.eq_ignore_ascii_case(codec))
    {
        AssetKind::Image
    } else {
        AssetKind::Video
    }
}

impl ClipSlot {
    // Never reinterpret a corrupt effect pad as its poster, a file or a
    // manual control. Check this even for direct matrix/scene triggers.
    fn malformed_rack_pad(&self) -> bool {
        let Some(kind @ EffectClipKind::Rack(_)) = self.effect_clip else { return false; };
        kind.code().is_none() || !self.has_media || self.manual_only()
            || self.shader_kind != Some(EffectClipKind::RACK_SHADER)
            || self.media_path.is_some() || self.offline_path.is_some()
            || !self.clip_effects.is_empty()
    }

    // A v4 project may deliberately pre-arm a blank pad. Keep that rack on
    // first fill, never when replacing a clip (including offline media).
    fn prepare_replacement(&mut self) {
        if self.has_media || self.offline_path.is_some() {
            self.clip_effects.clear();
        }
        self.transport.reset();
        self.has_media = true;
        self.offline_path = None;
        self.effect_clip = None;
        self.lyrics = None;
        self.audio_input = None;
    }
}

// The static mix survives a handoff; the song clock, FX and fades do not.
// Owned by the running pad, not its decoder: replacing media in that same
// live cell must not unmask it. Not part of ClipTransport or show snapshots.
#[derive(Clone, Copy, Debug)]
struct HeldOpacity {
    project: u64,
    slot: u32,
    gain: f32,
}

/// Virtualized Clip Matrix backing 500+ slots without instantiating off-screen UI elements.
#[derive(Debug, Clone)]
pub struct ClipMatrixModel {
    pub layers: u16,
    pub columns: u16,
    pub slots: Vec<ClipSlot>,
    pub active_slot_per_layer: Vec<Option<u32>>,
    pub layer_opacity: Vec<f32>,
    held_opacity: [Option<HeldOpacity>; STAGE_LAYERS.len()],
}

impl ClipMatrixModel {
    /// Creates a matrix of `layers x columns` (e.g. `8 x 64 = 512` slots).
    /// Only the 6 built-in WGSL starter samples are pre-populated; all other slots start empty.
    pub fn new(layers: u16, columns: u16) -> Self {
        let total = usize::from(layers) * usize::from(columns);
        let mut slots = Vec::with_capacity(total);
        for layer in 0..layers {
            for column in 0..columns {
                let id = u32::from(layer) * u32::from(columns) + u32::from(column);
                let starter = STARTER_SLOT_LAYOUT
                    .iter()
                    .find(|&&(l, c, _, _)| l == layer && c == column);
                slots.push(ClipSlot {
                    id,
                    layer,
                    column,
                    label: format!("L{}-C{}", layer + 1, column + 1),
                    has_media: starter.is_some(),
                    active: false,
                    persistent: false,
                    shader_kind: starter.map(|&(_, _, s, _)| s),
                    effect_clip: starter.and_then(|&(_, _, _, fx)| fx),
                    lyrics: None,
                    audio_input: None,
                    clip_effects: Vec::new(),
                    media_path: None,
                    offline_path: None,
                    media_codec: None,
                    media_dims: None,
                    transport: ClipTransport::default(),
                });
            }
        }
        Self {
            layers,
            columns,
            slots,
            active_slot_per_layer: vec![None; usize::from(layers)],
            layer_opacity: vec![1.0; usize::from(layers)],
            held_opacity: [None; STAGE_LAYERS.len()],
        }
    }

    pub fn total_slots(&self) -> usize {
        self.slots.len()
    }

    /// Returns an immutable reference to a slot `(layer, column)`.
    pub fn slot(&self, layer: u16, column: u16) -> Option<&ClipSlot> {
        if layer >= self.layers || column >= self.columns {
            return None;
        }
        let idx = usize::from(layer) * usize::from(self.columns) + usize::from(column);
        self.slots.get(idx)
    }

    /// Returns a mutable reference to a slot `(layer, column)`.
    pub fn slot_mut(&mut self, layer: u16, column: u16) -> Option<&mut ClipSlot> {
        if layer >= self.layers || column >= self.columns {
            return None;
        }
        let idx = usize::from(layer) * usize::from(self.columns) + usize::from(column);
        self.slots.get_mut(idx)
    }

    /// Returns only the visible virtualized slice for a scrolled viewport (`O(viewport)`).
    pub fn visible_window(&self, first_col: u16, visible_cols: u16) -> Vec<&ClipSlot> {
        let end_col = first_col.saturating_add(visible_cols).min(self.columns);
        let mut out = Vec::with_capacity(
            usize::from(self.layers) * usize::from(end_col.saturating_sub(first_col)),
        );
        for layer in 0..self.layers {
            for col in first_col..end_col {
                let idx = usize::from(layer) * usize::from(self.columns) + usize::from(col);
                if let Some(slot) = self.slots.get(idx) {
                    out.push(slot);
                }
            }
        }
        out
    }

    fn valid_track_slot(&self, layer: u16, column: u16) -> bool {
        let id = u32::from(layer) * u32::from(self.columns) + u32::from(column);
        usize::from(layer) < self.active_slot_per_layer.len()
            && self.slot(layer, column).is_some_and(|s| {
                s.id == id && s.layer == layer && s.column == column && !s.malformed_rack_pad()
            })
    }

    /// Triggers a clip slot (permitted in both Authoring and On-Air modes).
    pub fn trigger_slot(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        // Only the workspace's explicit performance action may step text
        // or arm a local device. File playback and automatic paths may not.
        if self.slot(layer, column).is_some_and(ClipSlot::manual_only) {
            return Err(StudioError::OutOfBounds("manual_pad"));
        }
        let id = self.activate_slot(layer, column)?;
        let slot = &mut self.slots[id as usize];
        slot.transport.launch(slot.media_path.is_some());
        Ok(id)
    }

    // A completed TAKE promotes the running Preview instead of restarting it.
    fn activate_slot(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        if !self.valid_track_slot(layer, column) {
            return Err(StudioError::OutOfBounds("clip_slot"));
        }
        self.release_auto_gain(layer);
        let idx = usize::from(layer) * usize::from(self.columns) + usize::from(column);
        if let Some(prev_id) = self.active_slot_per_layer[usize::from(layer)] {
            if let Some(prev) = self.slots.get_mut(prev_id as usize).filter(|s| {
                prev_id as usize != idx && s.layer == layer
            }) {
                prev.deactivate();
            }
        }
        let slot = &mut self.slots[idx];
        slot.active = true;
        let id = slot.id;
        self.active_slot_per_layer[usize::from(layer)] = Some(id);
        Ok(id)
    }

    fn release_auto_gain(&mut self, layer: u16) {
        if let Some(i) = track_index_for_layer(usize::from(layer)) {
            self.held_opacity[i] = None;
        }
    }

    /// Sets layer master opacity clamped to `[0.0, 1.0]` (permitted in On-Air).
    pub fn set_layer_opacity(&mut self, layer: u16, opacity: f32) -> Result<(), StudioError> {
        let entry = self
            .layer_opacity
            .get_mut(usize::from(layer))
            .ok_or(StudioError::OutOfBounds("layer"))?;
        *entry = opacity.clamp(0.0, 1.0);
        self.release_auto_gain(layer);
        Ok(())
    }
}

/// Monitor bus target in the Preview/Multiview dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorBus {
    Program,
    Preview,
    Multiview4x4,
}

/// 4x4 Multiview Atlas tile metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiviewTile {
    pub index: u8,
    pub bus: MonitorBus,
    pub label_slot: u32,
    pub active_tally: bool,
}

/// Monitor & 4x4 Multiview Atlas model.
#[derive(Debug, Clone)]
pub struct MonitorAtlasState {
    pub primary_bus: MonitorBus,
    pub tiles: [MultiviewTile; 16],
}

impl Default for MonitorAtlasState {
    fn default() -> Self {
        let mut tiles = [MultiviewTile {
            index: 0,
            bus: MonitorBus::Multiview4x4,
            label_slot: 0,
            active_tally: false,
        }; 16];
        for (i, tile) in tiles.iter_mut().enumerate() {
            tile.index = i as u8;
            tile.label_slot = i as u32;
            tile.bus = match i {
                0 => MonitorBus::Program,
                1 => MonitorBus::Preview,
                _ => MonitorBus::Multiview4x4,
            };
            tile.active_tally = i == 0;
        }
        Self {
            primary_bus: MonitorBus::Program,
            tiles,
        }
    }
}

/// Pull-Based Node Graph node category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphNodeKind {
    Top,
    Chop,
    Compute,
    Output,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphNode {
    pub id: u32,
    pub kind: GraphNodeKind,
    pub title: String,
    pub x: f32,
    pub y: f32,
    pub cooked_this_frame: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphEdge {
    pub from_node: u32,
    pub to_node: u32,
}

/// Pull-Based Node Graph canvas model.
#[derive(Debug, Clone, Default)]
pub struct NodeGraphCanvas {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub selected_node: Option<u32>,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    next_id: u32,
}

impl NodeGraphCanvas {
    pub fn with_default_chain() -> Self {
        let mut canvas = Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            selected_node: Some(2),
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            next_id: 1,
        };
        let src = canvas.push_node_unchecked(GraphNodeKind::Top, "Audio Input", 32.0, 56.0);
        let chop = canvas.push_node_unchecked(GraphNodeKind::Chop, "Beat Envelope", 32.0, 152.0);
        let fx = canvas.push_node_unchecked(GraphNodeKind::Compute, "Stage Comp", 178.0, 102.0);
        let out = canvas.push_node_unchecked(GraphNodeKind::Output, "Program Out", 324.0, 102.0);
        canvas.edges.push(GraphEdge {
            from_node: src,
            to_node: fx,
        });
        canvas.edges.push(GraphEdge {
            from_node: chop,
            to_node: fx,
        });
        canvas.edges.push(GraphEdge {
            from_node: fx,
            to_node: out,
        });
        canvas
    }

    fn push_node_unchecked(&mut self, kind: GraphNodeKind, title: &str, x: f32, y: f32) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(GraphNode {
            id,
            kind,
            title: title.to_string(),
            x,
            y,
            cooked_this_frame: kind == GraphNodeKind::Output || id <= 4,
        });
        id
    }
}

/// WGSL Shader Editor buffer state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslEditorState {
    pub shader_name: String,
    pub source: String,
    pub dirty: bool,
    pub compiled_generation: u64,
    pub last_diagnostic: Option<String>,
}

impl Default for WgslEditorState {
    fn default() -> Self {
        Self {
            shader_name: "stage_compositor.wgsl".to_string(),
            source: "@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {\n    return vec4<f32>(uv, 0.25, 1.0);\n}".to_string(),
            dirty: false,
            compiled_generation: 1,
            last_diagnostic: None,
        }
    }
}

/// Inspector & GPU Profiler dock metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct InspectorState {
    pub selected_target: String,
    pub gpu_pass_heatmap_ms: [f32; 8],
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            selected_target: "LED_Main_Out (3840x2160@60)".to_string(),
            gpu_pass_heatmap_ms: [0.42, 1.15, 0.88, 0.35, 0.64, 0.21, 0.19, 0.30],
        }
    }
}

/// Output mapping slice (locked during On-Air except through confirmed Hot-Fix Overlay).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputSlice {
    pub id: u16,
    pub offset_x_px: f32,
    pub offset_y_px: f32,
    pub width_px: f32,
    pub height_px: f32,
}

/// Hot-Fix Overlay confirmation state for emergency On-Air mapping micro-adjustments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HotFixOverlayState {
    pub open: bool,
    pub operator_confirmed: bool,
    pub adjustments_applied: u32,
}

/// Top-level On-Air Tally bar descriptor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TallyBarState {
    pub on_air: bool,
    pub structural_locked: bool,
    pub exit_hotkey_inhibited: bool,
    pub control_hit_target_px: f32,
}

/// Bottom-left Composition / Layer / Knobs inspector tabs (Resolume Arena layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaInspectorTab {
    Composition,
    Layer,
    Knobs,
    Effects,
    NodeGraph,
}

/// Bottom-right Browser dock tabs (`Files` | `Effects` | `Generators` | `Sources` | `MIDI Map` | `Advanced Output`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaBrowserTab {
    Files,
    Effects,
    Generators,
    Sources,
    MidiMap,
    Outputs,
}

/// Active Show Sync / DJ Booth protocol view in the Multi-Protocol Sync Strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShowSyncProtocol {
    #[default]
    ProDjLink,
    StageLinQ,
    AbletonLink,
    SmpteLtc,
}

/// Live deck status for Pioneer Pro DJ Link (CDJ-3000) & Denon StageLinQ (SC6000).
#[derive(Debug, Clone, PartialEq)]
pub struct DjDeckStatus {
    pub deck_id: u8,
    pub player_name: &'static str,
    pub track_title: &'static str,
    pub artist: &'static str,
    pub key_camelot: &'static str,
    pub bpm: f32,
    pub pitch_pct: f32,
    pub on_air: bool,
    pub is_master: bool,
    pub sync_locked: bool,
    pub playing: bool,
    pub fader_level: f32,
    pub playhead_norm: f32,
    pub elapsed_sec: f32,
    pub remaining_sec: f32,
    pub bar_num: u16,
    pub beat_in_bar: u8,
    pub drop_bars_countdown: i16,
    pub hot_cues: [f32; 4],
}

/// Unified Multi-Protocol Show Sync Booth state (`Pro DJ Link`, `StageLinQ`, `Ableton Link`, `SMPTE LTC`).
#[derive(Debug, Clone)]
pub struct ProDjLinkBoothState {
    pub active_protocol: ShowSyncProtocol,
    pub lock_to_master_bpm: bool,
    pub auto_trigger_on_track: bool,
    pub decks: [DjDeckStatus; 4],
    pub link_peers: u8,
    pub link_quantum: u8,
    pub smpte_fps: f32,
    pub smpte_frames_total: u64,
    smpte_fraction: f64,
}

impl Default for ProDjLinkBoothState {
    fn default() -> Self {
        Self {
            active_protocol: ShowSyncProtocol::ProDjLink,
            lock_to_master_bpm: false,
            auto_trigger_on_track: false,
            decks: [1, 2, 3, 4].map(|deck_id| DjDeckStatus {
                deck_id,
                player_name: "",
                track_title: "",
                artist: "",
                key_camelot: "",
                bpm: 0.0,
                pitch_pct: 0.0,
                on_air: false,
                is_master: false,
                sync_locked: false,
                playing: false,
                fader_level: 0.0,
                playhead_norm: 0.0,
                elapsed_sec: 0.0,
                remaining_sec: 0.0,
                bar_num: 1,
                beat_in_bar: 1,
                drop_bars_countdown: 0,
                hot_cues: [0.0; 4],
            }),
            link_peers: 0,
            link_quantum: 4,
            smpte_fps: 30.0,
            smpte_fraction: 0.,
            smpte_frames_total: 0, // Free-running desk timer, not external timecode.
        }
    }
}

/// Rotary MIDI Dashboard knob (`D1..D8`) mapped via user MIDI Learn.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiKnobState {
    pub index: u8,
    pub cc_label: &'static str,
    pub value: f32,
    pub default_value: f32,
    pub mod_source: ModSource,
}

/// User-editable MIDI / OSC shortcut binding row.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiMappingEntry {
    pub target: &'static str,
    pub binding: String,
    pub mode: &'static str,
    pub range: &'static str,
}

/// Broadcast cue row in the On-Air Cue Stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CueStackItem {
    pub column: u16,
    pub transition_ms: u16,
}

/// Momentary Piano Flash/Strobe pads (`BLIND`, `STROBE`, `GLITCH`, `INVERT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PianoFlashState {
    pub blind: bool,
    pub strobe: bool,
    pub glitch: bool,
    pub invert: bool,
}

/// Resolume Arena crossfader bus assignment per layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrossfaderBus {
    None,
    A,
    B,
}

/// Parameter modulation source attached to any continuous slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ModSource {
    #[default]
    None,
    Fft,
    Bpm,
    Lfo,
    Env,
}

impl ModSource {
    pub const fn cycle(self) -> Self {
        match self {
            Self::None => Self::Fft,
            Self::Fft => Self::Bpm,
            Self::Bpm => Self::Lfo,
            Self::Lfo => Self::Env,
            Self::Env => Self::None,
        }
    }

    pub const fn short_label(self, s: &Strings) -> &'static str {
        match self {
            Self::None => s.mod_none,
            Self::Fft => s.mod_fft,
            Self::Bpm => s.mod_bpm,
            Self::Lfo => s.mod_lfo,
            Self::Env => s.mod_env,
        }
    }
}

/// Resolume Arena layer blend modes (mapped 1:1 to WGSL compositor modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum BlendMode {
    #[default]
    Alpha,
    Add,
    Screen,
    FiftyAdd,
    Multiply,
    LumaKey,
}

impl BlendMode {
    /// Stable numeric order used by `.voidshow` and other persisted payloads.
    /// Keep this table append-only so older shows continue to decode unchanged.
    pub const ALL: [Self; 6] = [
        Self::Alpha,
        Self::Add,
        Self::Screen,
        Self::FiftyAdd,
        Self::Multiply,
        Self::LumaKey,
    ];

    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Alpha),
            1 => Some(Self::Add),
            2 => Some(Self::Screen),
            3 => Some(Self::FiftyAdd),
            4 => Some(Self::Multiply),
            5 => Some(Self::LumaKey),
            _ => None,
        }
    }

    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Alpha => "Alpha",
            Self::Add => "Add",
            Self::Screen => "Screen",
            Self::FiftyAdd => "50 Add",
            Self::Multiply => "Multiply",
            Self::LumaKey => "LumaKey",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Alpha => Self::Add,
            Self::Add => Self::Screen,
            Self::Screen => Self::FiftyAdd,
            Self::FiftyAdd => Self::Multiply,
            Self::Multiply => Self::LumaKey,
            Self::LumaKey => Self::Alpha,
        }
    }
}

/// Clip transport playback mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipPlayMode {
    Loop,
    Bounce,
    OneShot,
    Pause,
}

impl ClipPlayMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Loop => "Loop",
            Self::Bounce => "Bounce",
            Self::OneShot => "One-Shot",
            Self::Pause => "Pause",
        }
    }
}

/// Only explicit discontinuities change the generation. A moving playhead must
/// never cause the decoder to be reopened on the next video frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ClipTransport {
    pub generation: u64,
    // Assignment identity survives GO/seek, but not a clear or a same-path reimport.
    pub(crate) media_epoch: u64,
    // A natural loop is NOT a new GO: the current texture and TAKE stay valid.
    pub wraps: u64,
    pub playing: bool,
    pub mode: ClipPlayMode,
    pub speed: f32,
    pub head: f32,
    pub(crate) duration: f32,
    pub(crate) in_norm: f32,
    pub(crate) out_norm: f32,
    pub(crate) reverse: bool,
    pub(crate) start_reverse: bool,
    pub(crate) held_beat: f32,
    /// A local visual preference, independent of the transport's loop mode.
    pub(crate) dot_bounce: bool,
    /// Operator-approved picture gain, not a running meter or audio level.
    pub(crate) video_gain_pct: Option<u16>,
    pub(crate) beat_loopr: Option<u8>,
    pub(crate) cues: [Option<f32>; 6],
    pub(crate) fit_mode: u8,
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
    pub(crate) pos_x: f32,
    pub(crate) pos_y: f32,
    pub(crate) rotation_deg: f32,
    active_cue: u8,
}

impl Default for ClipTransport {
    fn default() -> Self {
        Self {
            generation: 0,
            media_epoch: 0,
            wraps: 0,
            playing: true,
            mode: ClipPlayMode::Loop,
            speed: 1.,
            head: 0.,
            duration: 4.,
            in_norm: 0.,
            out_norm: 1.,
            reverse: false,
            start_reverse: false,
            held_beat: 0.,
            dot_bounce: false,
            video_gain_pct: None,
            beat_loopr: None,
            cues: [Some(0.), Some(0.25), Some(0.5), None, None, None],
            fit_mode: 2, // Legacy shows sampled the entire source without aspect correction.
            opacity: 1.,
            scale: 1.,
            pos_x: 0.,
            pos_y: 0.,
            rotation_deg: 0.,
            active_cue: 0,
        }
    }
}

impl ClipTransport {
    pub(crate) const VIDEO_GAIN_RANGE: std::ops::RangeInclusive<u16> = 70..=180;

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn position_seconds(self) -> f32 {
        self.head * self.duration
    }

    fn reset(&mut self) {
        static NEXT_MEDIA: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        *self = Self {
            generation: self.generation.wrapping_add(1),
            media_epoch: NEXT_MEDIA.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ..Self::default()
        };
    }

    fn seek(&mut self, position: f32) {
        self.generation = self.generation.wrapping_add(1);
        self.head = position.clamp(0., 1.);
    }

    fn forward_only(&mut self) {
        self.reverse = false;
        self.start_reverse = false;
        if self.mode == ClipPlayMode::Bounce {
            self.mode = ClipPlayMode::Loop;
        }
    }

    pub(crate) fn launch(&mut self, file: bool) {
        if file {
            self.forward_only();
        }
        self.reverse = self.start_reverse;
        self.playing = self.mode != ClipPlayMode::Pause;
        let (lo, hi) = self.range();
        self.seek(if self.reverse { hi } else { lo });
    }

    fn read(&mut self, a: &ArenaDeckState) {
        self.playing = a.clip_playing;
        self.mode = a.clip_play_mode;
        self.speed = a.clip_speed;
        self.head = a.clip_playhead;
        self.duration = a.clip_duration_sec;
        self.in_norm = a.clip_in_norm;
        self.out_norm = a.clip_out_norm;
        self.reverse = a.clip_reverse;
        if self.mode != ClipPlayMode::Bounce {
            self.start_reverse = self.reverse;
        }
        self.beat_loopr = a.beat_loopr;
        self.cues = a.clip_cues;
        self.fit_mode = a.clip_fit_mode;
        self.opacity = a.clip_opacity;
        self.scale = a.clip_scale;
        self.pos_x = a.clip_pos_x;
        self.pos_y = a.clip_pos_y;
        self.rotation_deg = a.clip_rot_deg;
        self.active_cue = a.active_cue;
    }

    pub(crate) fn show(self, a: &mut ArenaDeckState) {
        a.clip_playing = self.playing;
        a.clip_play_mode = self.mode;
        a.clip_speed = self.speed;
        a.clip_playhead = self.head;
        a.clip_duration_sec = self.duration;
        a.clip_in_norm = self.in_norm;
        a.clip_out_norm = self.out_norm;
        a.clip_reverse = self.reverse;
        a.beat_loopr = self.beat_loopr;
        a.clip_cues = self.cues;
        a.clip_fit_mode = self.fit_mode;
        a.clip_opacity = self.opacity;
        a.clip_scale = self.scale;
        a.clip_pos_x = self.pos_x;
        a.clip_pos_y = self.pos_y;
        a.clip_rot_deg = self.rotation_deg;
        a.active_cue = self.active_cue;
    }

    pub(crate) fn advance_procedural(&mut self, dt: f32, beat: f32) {
        if !self.playing || self.mode == ClipPlayMode::Pause {
            return;
        }
        let (lo, hi) = self.range();
        let span = hi - lo;
        let step = dt / self.duration.max(0.01) * self.speed.clamp(0.1, 4.);
        match self.mode {
            ClipPlayMode::Loop => {
                self.head = if self.reverse {
                    hi - (hi - self.head + step).rem_euclid(span)
                } else {
                    lo + (self.head - lo + step).rem_euclid(span)
                };
            }
            ClipPlayMode::Bounce => {
                let offset = (self.head - lo).clamp(0., span);
                let phase = if self.reverse { 2. * span - offset } else { offset };
                let next = (phase + step).rem_euclid(2. * span);
                self.reverse = next >= span;
                self.head = hi - (next - span).abs();
            }
            ClipPlayMode::OneShot => {
                let next = self.head + if self.reverse { -step } else { step };
                self.head = next.clamp(lo, hi);
                self.playing = if self.reverse { next > lo } else { next < hi };
                if !self.playing {
                    self.held_beat = beat;
                }
            }
            ClipPlayMode::Pause => {}
        }
    }

    pub(crate) fn range(&self) -> (f32, f32) {
        // A quick slice must never reopen the portion the operator trimmed away.
        let lo = self.in_norm.clamp(0., 0.95);
        let hi = self.out_norm.clamp((lo + 0.05).min(1.), 1.);
        let span = match self.beat_loopr {
            Some(1) => 1. / 16.,
            Some(2) => 1. / 8.,
            Some(3) => 1. / 4.,
            Some(4) => 1. / 2.,
            _ => 1.,
        };
        (lo, hi.min(lo + span))
    }
}

/// Per-layer Resolume Arena strip state (Layers 1..=4, displayed 4 down to 1).
#[derive(Debug, Clone, PartialEq)]
pub struct ArenaLayerState {
    pub name: &'static str,
    pub blend: BlendMode,
    pub bypassed: bool,
    pub solo: bool,
    pub bus: CrossfaderBus,
    pub audio_level: f32,
    pub auto_transition_sec: f32,
    pub scale: f32,
    pub pos_x: f32,
    pub pos_y: f32,
    pub rotation_deg: f32,
    pub mod_opacity: ModSource,
    pub mod_scale: ModSource,
    pub mod_rotation: ModSource,
}

/// Interactive effect slot inside the Layer Inspector Effects Stack.
#[derive(Debug, Clone, PartialEq)]
pub struct ArenaEffectSlot {
    pub kind_id: u8,
    pub name: &'static str,
    pub bypassed: bool,
    pub expanded: bool,
    pub opacity: f32,
    /// Per-effect compositing mode. This is independent of the containing layer mode.
    pub blend_mode: BlendMode,
    pub param_value: f32,
    pub param_summary: &'static str,
    pub trigger: crate::fx::Trigger,
    pub sequence: crate::fx::sequence::Sequence,
    pub mod_source: ModSource,
}

/// User-facing metadata for one of the four broadcast tracks. `name` is an
/// optional workspace label; imported Resolume layer names remain intact as
/// source metadata and can be used as a fallback in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackMetadata {
    pub name: Option<String>,
    pub color: u8,
    pub group: u8,
    /// Capability-limited lane role. Existing clips remain stored when the
    /// role changes; only compatible sources may be launched/rendered.
    pub role: TrackRole,
}

/// A presentation group, independent of both identity and paint order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackGroup {
    pub name: String,
}

impl TrackGroup {
    pub const fn new(name: String) -> Self { Self { name } }
}

/// Map the engine's sparse 0..=4 layer index to the user's stable L1..L4 slot.
pub fn track_index_for_layer(layer: usize) -> Option<usize> {
    STAGE_LAYERS.iter().position(|&candidate| usize::from(candidate) == layer)
}

// Transient identity of a file started by the latest column GO. The tally
// alone cannot distinguish a subsequent seek, pad hit or new assignment.
#[cfg(feature = "gpui-ui")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ColumnFile {
    column: u16,
    generation: u64,
    media_epoch: u64,
}

#[cfg(feature = "gpui-ui")]
impl ColumnFile {
    fn from_slot(slot: &ClipSlot) -> Option<Self> {
        slot.media_path.as_ref()?;
        Some(Self {
            column: slot.column,
            generation: slot.transport.generation,
            media_epoch: slot.transport.media_epoch,
        })
    }
}

/// Resolume Arena workstation state layered cleanly over `StudioWorkspace`.
#[derive(Debug, Clone)]
pub struct ArenaDeckState {
    pub active_deck: usize,
    pub(crate) decks: Vec<DeckMetadata>,
    pub active_column: Option<u16>,
    #[cfg(feature = "gpui-ui")]
    column_files: [Option<ColumnFile>; STAGE_LAYERS.len()],
    /// A staged Look names the column until a clip is edited.
    pub imported_names: [Option<String>; MAX_DECKS],
    pub imported_layers: [[Option<String>; 5]; MAX_DECKS],
    /// Stable, user-editable metadata for visible L1–L4 tracks.
    pub track_metadata: [TrackMetadata; 4],
    /// Two optional presentation groups; grouping never changes render order.
    pub track_groups: [TrackGroup; 2],
    layer_order: [u8; 4],
    // Session-local; undo restores the permutation, never an old transport.
    layer_order_undo: Vec<[u8; 4]>,
    pub column_names: [Option<String>; MAX_STAGE_COLUMNS as usize],
    // An operator's label belongs to the column, not to the imported Look.
    pub(crate) custom_column_names: [bool; MAX_STAGE_COLUMNS as usize],
    pub selected_layer: usize,
    pub selected_clip: Option<(u16, u16)>,
    /// The grid's edit cursor is not the decoder, the preview or the TAKE target.
    /// Only local editing uses this state. Never serialize it into a show.
    pub(crate) edit_pad: Option<(u16, u16)>,
    pub(crate) project_generation: u64,
    pub preview_shader: Option<u8>,
    pub bpm: f32,
    pub beat_phase: f32,
    /// Operator clock, in calibrated beats within a bar. Never serialized.
    pub fx_clock: Option<f32>,
    pub fft_sync: bool,
    pub ltc_sync: bool,
    pub blackout: bool,
    pub freeze_hold: bool,
    pub global_bypass: bool,
    pub show_test_card: bool,
    pub show_shortcuts: bool,
    pub show_midi_map: bool,
    pub midi_learn_armed: Option<String>,
    pub master_opacity: f32,
    pub crossfader: f32,
    pub take_active: bool,
    pub take_mix: f32,
    take_duration: f32,
    pub(crate) take_target: Option<(u16, u16)>,
    pub(crate) take_returning: bool,
    take_serial: u64,
    waiting_preview: Option<transition::Waiting>,
    pub layer_strips: [ArenaLayerState; 5],
    pub knobs: [MidiKnobState; 8],
    pub piano_flash: PianoFlashState,
    pub drum: crate::real_midi::DrumState,
    /// Local, live-only modulation. Never included in project or device settings.
    pub audio_reaction: Option<AudioReaction>,
    pub beat_response: BeatResponse,
    pub pro_link: ProDjLinkBoothState,
    pub midi_mappings: Vec<MidiMappingEntry>,
    pub cue_stack: [CueStackItem; 6],
    pub selected_cue: usize,
    pub inspector_tab: ArenaInspectorTab,
    pub browser_tab: ArenaBrowserTab,
    pub browser_filter: &'static str,
    pub browser_search: String,
    pub browser_category: u8,
    pub selected_browser_idx: usize,
    pub clip_playing: bool,
    pub clip_play_mode: ClipPlayMode,
    pub clip_speed: f32,
    pub clip_playhead: f32,
    pub clip_duration_sec: f32,
    pub clip_in_norm: f32,
    pub clip_out_norm: f32,
    pub clip_reverse: bool,
    pub beat_loopr: Option<u8>,
    pub clip_cues: [Option<f32>; 6],
    pub active_cue: u8,
    pub preview_playing: bool,
    pub audition: crate::fx::Audition,
    /// Independent post-source FX racks for the four visible stage layers.
    /// The composition rack below remains the final post-composite rack.
    pub layer_effects: [Vec<ArenaEffectSlot>; 4],
    pub effects_stack: Vec<ArenaEffectSlot>,
    pub edge_blend_pct: f32,
    pub slice_corners: [[f32; 2]; 4],
    pub slice_warp_enabled: bool,
    pub edge_blend_4: [f32; 4],
    pub edge_blend_gamma: f32,
    pub show_dj_booth: bool,
    pub sec_dashboard: bool,
    pub sec_transform: bool,
    pub sec_fx: bool,
    pub sec_clip_transport: bool,
    pub sec_clip_video: bool,
    program_size: [u32; 2],
    pub clip_fit_mode: u8,
    pub clip_opacity: f32,
    pub clip_scale: f32,
    pub clip_pos_x: f32,
    pub clip_pos_y: f32,
    pub clip_rot_deg: f32,
    pub clip_timeline_mode: u8,
}

impl ArenaDeckState {
    pub(crate) fn restore_layer_order(&mut self, order: [u8; 4]) -> Result<(), String> {
        if !valid_layer_order(order) {
            return Err("Invalid layer order".into());
        }
        self.layer_order = order;
        self.layer_order_undo.clear();
        Ok(())
    }

    pub fn program_size(&self) -> [u32; 2] {
        self.program_size
    }

    pub fn take_seconds(&self) -> f32 {
        if self.take_active { return self.take_duration; }
        self.selected_clip
            .and_then(|(l, _)| self.layer_strips.get(usize::from(l)))
            .map(|strip| strip.auto_transition_sec)
            .filter(|v| (0.0..=3.).contains(v))
            .unwrap_or(0.5)
    }

    pub fn clip_range(&self) -> (f32, f32) {
        ClipTransport {
            in_norm: self.clip_in_norm,
            out_norm: self.clip_out_norm,
            beat_loopr: self.beat_loopr,
            ..ClipTransport::default()
        }.range()
    }
}

impl Default for ArenaDeckState {
    fn default() -> Self {
        Self {
            active_deck: 0,
            decks: vec![DeckMetadata::default(); 2],
            active_column: Some(0),
            imported_names: Default::default(),
            imported_layers: Default::default(),
            track_metadata: std::array::from_fn(|index| TrackMetadata {
                name: None,
                color: index as u8,
                group: u8::from(index >= 2),
                role: if index == 3 { TrackRole::Effect } else { TrackRole::Material },
            }),
            track_groups: [
                TrackGroup::new("内容轨道".into()),
                TrackGroup::new("视觉轨道".into()),
            ],
            layer_order: DEFAULT_LAYER_ORDER,
            layer_order_undo: Vec::new(),
            column_names: std::array::from_fn(|_| None),
            custom_column_names: [false; MAX_STAGE_COLUMNS as usize],
            selected_layer: 0,
            selected_clip: Some((0, 0)),
            edit_pad: None,
            project_generation: next_project_generation(),
            #[cfg(feature = "gpui-ui")]
            column_files: [None; STAGE_LAYERS.len()],
            preview_shader: Some(7), // LiquidChrome
            bpm: 128.00,
            beat_phase: 0.25,
            fx_clock: None,
            fft_sync: true,
            ltc_sync: false,
            blackout: false,
            freeze_hold: false,
            global_bypass: false,
            show_test_card: false,
            show_shortcuts: false,
            show_midi_map: false,
            midi_learn_armed: None,
            master_opacity: 1.0,
            crossfader: 0.50,
            take_active: false,
            take_mix: 0.0,
            take_duration: 0.5,
            take_target: None,
            take_returning: false,
            take_serial: 0,
            waiting_preview: None,
            layer_strips: [
                ArenaLayerState {
                    name: "L1 Main",
                    blend: BlendMode::Alpha,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::A,
                    audio_level: 0.85,
                    auto_transition_sec: 0.5,
                    scale: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    rotation_deg: 0.0,
                    mod_opacity: ModSource::None,
                    mod_scale: ModSource::None,
                    mod_rotation: ModSource::None,
                },
                ArenaLayerState {
                    name: "L2 Geo",
                    blend: BlendMode::Screen,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::None,
                    audio_level: 0.55,
                    auto_transition_sec: 0.8,
                    scale: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    rotation_deg: 0.0,
                    mod_opacity: ModSource::None,
                    mod_scale: ModSource::None,
                    mod_rotation: ModSource::None,
                },
                ArenaLayerState {
                    name: "L3 Audio",
                    blend: BlendMode::Screen,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::None,
                    audio_level: 0.72,
                    auto_transition_sec: 0.4,
                    scale: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    rotation_deg: 0.0,
                    mod_opacity: ModSource::Fft,
                    mod_scale: ModSource::Fft,
                    mod_rotation: ModSource::None,
                },
                ArenaLayerState {
                    name: "L4 Beams",
                    blend: BlendMode::Screen,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::B,
                    audio_level: 0.64,
                    auto_transition_sec: 1.0,
                    scale: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    rotation_deg: 0.0,
                    mod_opacity: ModSource::Bpm,
                    mod_scale: ModSource::None,
                    mod_rotation: ModSource::None,
                },
                ArenaLayerState {
                    name: "L5 FX",
                    blend: BlendMode::Alpha,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::None,
                    audio_level: 0.0,
                    auto_transition_sec: 0.25,
                    scale: 1.0,
                    pos_x: 0.0,
                    pos_y: 0.0,
                    rotation_deg: 0.0,
                    mod_opacity: ModSource::None,
                    mod_scale: ModSource::None,
                    mod_rotation: ModSource::None,
                },
            ],
            knobs: [
                MidiKnobState { index: 0, cc_label: "CC48", value: 0.62, default_value: 0.50, mod_source: ModSource::Fft },
                MidiKnobState { index: 1, cc_label: "CC49", value: 0.28, default_value: 0.00, mod_source: ModSource::Fft },
                MidiKnobState { index: 2, cc_label: "CC50", value: 0.58, default_value: 0.50, mod_source: ModSource::None },
                MidiKnobState { index: 3, cc_label: "CC51", value: 0.00, default_value: 0.00, mod_source: ModSource::None },
                MidiKnobState { index: 4, cc_label: "CC52", value: 0.00, default_value: 0.00, mod_source: ModSource::Bpm },
                MidiKnobState { index: 5, cc_label: "CC53", value: 0.50, default_value: 0.50, mod_source: ModSource::None },
                MidiKnobState { index: 6, cc_label: "CC54", value: 0.50, default_value: 0.50, mod_source: ModSource::None },
                MidiKnobState { index: 7, cc_label: "CC55", value: 0.24, default_value: 0.20, mod_source: ModSource::None },
            ],
            piano_flash: PianoFlashState::default(),
            drum: Default::default(),
            audio_reaction: None,
            beat_response: BeatResponse::default(),
            pro_link: ProDjLinkBoothState::default(),
            midi_mappings: vec![
                MidiMappingEntry { target: "L1–L4 轨道不透明度", binding: "通道 1 · 控制器 01–04".into(), mode: "拾取 Pickup", range: "0–100%" },
                MidiMappingEntry { target: "主输出不透明度", binding: "通道 1 · 控制器 14".into(), mode: "拾取 Pickup", range: "0–100%" },
                MidiMappingEntry { target: "A/B 交叉推子", binding: "通道 1 · 控制器 15".into(), mode: "绝对值 Abs", range: "A–B" },
                MidiMappingEntry { target: "效果旋钮 1–8", binding: "通道 1 · 控制器 48–55".into(), mode: "相对值 Rel", range: "0–100%" },
                MidiMappingEntry { target: "矩阵 4×8 触发", binding: "通道 1 · 音符 00–31".into(), mode: "常规 Normal", range: "LED 反馈" },
                MidiMappingEntry { target: "白闪 / 频闪垫", binding: "通道 1 · 音符 82–85".into(), mode: "点按 Piano", range: "瞬时" },
            ],
            cue_stack: [
                CueStackItem { column: 0, transition_ms: 500 },
                CueStackItem { column: 1, transition_ms: 500 },
                CueStackItem { column: 2, transition_ms: 750 },
                CueStackItem { column: 5, transition_ms: 500 },
                CueStackItem { column: 3, transition_ms: 1000 },
                CueStackItem { column: 4, transition_ms: 250 },
            ],
            selected_cue: 0,
            inspector_tab: ArenaInspectorTab::Layer,
            browser_tab: ArenaBrowserTab::Files,
            browser_filter: "",
            browser_search: String::new(),
            browser_category: 0,
            selected_browser_idx: 0,
            clip_playing: true,
            clip_play_mode: ClipPlayMode::Loop,
            clip_speed: 1.00,
            clip_playhead: 0.27,
            clip_duration_sec: 4.0,
            clip_in_norm: 0.0,
            clip_out_norm: 1.0,
            clip_reverse: false,
            beat_loopr: None,
            clip_cues: [Some(0.0), Some(0.25), Some(0.5), None, None, None],
            active_cue: 0,
            preview_playing: true,
            audition: Default::default(),
            layer_effects: std::array::from_fn(|_| Vec::new()),
            effects_stack: vec![
                ArenaEffectSlot {
                    trigger: crate::fx::Trigger::Off,
                    sequence: Default::default(),
                    kind_id: 1,
                    name: "RGB Shift",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.65,
                    blend_mode: BlendMode::Alpha,
                    param_value: 2.2,
                    param_summary: "2.2 px",
                    mod_source: ModSource::Fft,
                },
                ArenaEffectSlot {
                    trigger: crate::fx::Trigger::Off,
                    sequence: Default::default(),
                    kind_id: 0,
                    name: "Chroma Grade",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.88,
                    blend_mode: BlendMode::Alpha,
                    param_value: 1.18,
                    param_summary: "Sat 1.18",
                    mod_source: ModSource::None,
                },
                ArenaEffectSlot {
                    trigger: crate::fx::Trigger::Off,
                    sequence: Default::default(),
                    kind_id: 4,
                    name: "Stage Bloom",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.72,
                    blend_mode: BlendMode::Alpha,
                    param_value: 0.62,
                    param_summary: "0.62",
                    mod_source: ModSource::Fft,
                },
                ArenaEffectSlot {
                    trigger: crate::fx::Trigger::Off,
                    sequence: Default::default(),
                    kind_id: 2,
                    name: "Vignette",
                    bypassed: true,
                    expanded: false,
                    opacity: 0.60,
                    blend_mode: BlendMode::Alpha,
                    param_value: 0.82,
                    param_summary: "R 0.82",
                    mod_source: ModSource::None,
                },
            ],
            edge_blend_pct: 0.,
            slice_corners: [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
            slice_warp_enabled: false,
            edge_blend_4: [0.; 4],
            edge_blend_gamma: 2.2,
            show_dj_booth: true,
            sec_dashboard: true,
            sec_transform: true,
            sec_fx: true,
            sec_clip_transport: true,
            sec_clip_video: true,
            program_size: PROGRAM_SIZES[0],
            clip_fit_mode: 2,
            clip_opacity: 1.0,
            clip_scale: 1.0,
            clip_pos_x: 0.0,
            clip_pos_y: 0.0,
            clip_rot_deg: 0.0,
            clip_timeline_mode: 1,
        }
    }
}

pub(crate) fn next_project_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Complete Studio Workspace state combining Authoring Dock & On-Air Locked layouts.
#[derive(Debug, Clone)]
pub struct StudioWorkspace {
    pub mode: StudioMode,
    pub preflight: PreFlightCheck,
    pub tally: TallyBarState,
    pub hotfix: HotFixOverlayState,
    pub docks: Vec<DockPanelState>,
    pub clip_matrix: ClipMatrixModel,
    pub monitors: MonitorAtlasState,
    pub node_graph: NodeGraphCanvas,
    pub wgsl_editor: WgslEditorState,
    pub inspector: InspectorState,
    pub slices: Vec<OutputSlice>,
    pub arena: ArenaDeckState,
    /// Editable project data, not the transport or machine-local favorites.
    pub(crate) auto_show: Option<crate::autoshow::AutoShow>,
    pub(crate) drum_phrases: Option<[Option<crate::real_midi::DrumPhrase>; 4]>,
}

impl Default for StudioWorkspace {
    fn default() -> Self {
        Self::new()
    }
}

impl StudioWorkspace {
    /// Initializes Studio in Authoring mode with 8x64 (512) virtualized clip slots.
    pub fn new() -> Self {
        Self {
            mode: StudioMode::Authoring,
            preflight: PreFlightCheck::all_green(),
            tally: TallyBarState {
                on_air: false,
                structural_locked: false,
                exit_hotkey_inhibited: false,
                control_hit_target_px: 32.0,
            },
            hotfix: HotFixOverlayState::default(),
            docks: Self::authoring_docks(),
            clip_matrix: ClipMatrixModel::new(8, 64),
            monitors: MonitorAtlasState::default(),
            node_graph: NodeGraphCanvas::with_default_chain(),
            wgsl_editor: WgslEditorState::default(),
            inspector: InspectorState::default(),
            slices: vec![OutputSlice {
                id: 0,
                offset_x_px: 0.0,
                offset_y_px: 0.0,
                width_px: 3840.0,
                height_px: 2160.0,
            }],
            arena: ArenaDeckState::default(),
            auto_show: None,
            drum_phrases: None,
        }
    }

    /// Bottom to top. Reverse for the grid. IDs, MIDI, launch coordinates,
    /// upload slots and group membership are deliberately never reordered.
    pub fn layer_order(&self) -> [u16; 4] {
        self.arena.layer_order.map(|i| STAGE_LAYERS[usize::from(i)])
    }

    pub(crate) fn layer_indices(&self) -> [u8; 4] {
        self.arena.layer_order
    }

    // External output and recording checks live at the desk boundary.
    fn layer_order_editable(&self) -> bool {
        let a = &self.arena;
        self.mode == StudioMode::Authoring
            && !self.tally.structural_locked
            && !self.tally.on_air
            && !self.hotfix.open
            && !a.take_active
            && !a.take_returning
            && a.take_target.is_none()
            && self.waiting_preview().is_none()
            && !a.show_midi_map
            && !a.show_test_card
            && !a.freeze_hold
            && a.audition.draft.is_none()
            && !a.audition.next_beat
    }

    fn moved_order(&self, layer: u16, movement: LayerMove) -> Option<[u8; 4]> {
        if !self.layer_order_editable() {
            return None;
        }
        let mut order = self.layer_indices();
        let from = self.layer_order().iter().position(|&id| id == layer)?;
        let to = match movement {
            LayerMove::Up => (from + 1).min(order.len() - 1),
            LayerMove::Down => from.saturating_sub(1),
            LayerMove::Top => order.len() - 1,
            LayerMove::Bottom => 0,
        };
        match from.cmp(&to) {
            std::cmp::Ordering::Less => order[from..=to].rotate_left(1),
            std::cmp::Ordering::Greater => order[to..=from].rotate_right(1),
            std::cmp::Ordering::Equal => return None,
        }
        Some(order)
    }

    pub fn can_move_layer(&self, layer: u16, movement: LayerMove) -> bool {
        self.moved_order(layer, movement).is_some()
    }

    pub fn move_layer(&mut self, layer: u16, movement: LayerMove) -> Result<(), String> {
        let order = self
            .moved_order(layer, movement)
            .ok_or("当前无法调整图层顺序")?;
        let a = &mut self.arena;
        if a.layer_order_undo.len() >= 16 {
            a.layer_order_undo.remove(0);
        }
        a.layer_order_undo.push(a.layer_order);
        a.layer_order = order;
        Ok(())
    }

    pub fn can_undo_layer_order(&self) -> bool {
        self.layer_order_editable() && !self.arena.layer_order_undo.is_empty()
    }

    pub fn undo_layer_order(&mut self) -> Result<(), String> {
        if !self.layer_order_editable() {
            return Err("当前无法调整图层顺序".into());
        }
        self.arena.layer_order = self
            .arena
            .layer_order_undo
            .pop()
            .ok_or("没有可撤销的图层移动")?;
        Ok(())
    }

    /// Set the user-facing name for a stable L1–L4 track. Resolume-imported
    /// layer labels are retained separately and are used whenever this value
    /// is cleared. Track metadata is an authoring change and cannot be edited
    /// while On-Air is locked.
    pub fn rename_track(&mut self, layer: usize, name: &str) -> Result<(), String> {
        if self.mode != StudioMode::Authoring {
            return Err("轨道设置已锁定；请先退出 On-Air".into());
        }
        let index = track_index_for_layer(layer).ok_or("无效的 L1–L4 轨道")?;
        let trimmed = name.trim();
        if trimmed.chars().count() > 32 || trimmed.chars().any(char::is_control) {
            return Err("轨道名称最多 32 个字符，且不能包含控制字符".into());
        }
        self.arena.track_metadata[index].name = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        Ok(())
    }

    /// Changes the content family for one visible track. Incompatible clips
    /// are retained but are not launched until the role is changed back.
    pub fn set_track_role(&mut self, layer: usize, role: TrackRole) -> Result<(), String> {
        if self.mode != StudioMode::Authoring {
            return Err("轨道设置已锁定；请先退出 On-Air".into());
        }
        let index = track_index_for_layer(layer).ok_or("无效的 L1–L4 轨道")?;
        let previous = self.arena.track_metadata[index].role;
        if previous != role {
            let layer = layer as u16;
            if self.running_slot(layer).is_some_and(|s| {
                !self.slot_kind(layer, s.column).is_some_and(|kind| kind.fits(role))
            }) {
                return Err("请先收起此轨正在演出的素材，再切换轨道类型".into());
            }
            if self.arena.take_target.is_some_and(|(l, c)| {
                l == layer && !self.slot_kind(l, c).is_some_and(|kind| kind.fits(role))
            }) {
                return Err("此轨正在切换画面，请在过渡结束后再更改轨道类型".into());
            }
            let control = |role| matches!(role, TrackRole::Audio | TrackRole::Effect);
            if control(role) && self.arena.audio_reaction.is_some_and(|r| r.layer == layer) {
                self.arena.audio_reaction = None;
            }
            // An FX solo must not turn into a solo of an empty picture lane
            // (or vice versa). Preserve it across visual-only role changes.
            if control(previous) || control(role) {
                self.arena.layer_strips[usize::from(layer)].solo = false;
            }
        }
        if previous != role && self.arena.edit_pad.is_some_and(|(l, _)| usize::from(l) == layer) {
            self.arena.edit_pad = None;
        }
        self.arena.track_metadata[index].role = role;
        Ok(())
    }

    pub fn track_role(&self, layer: u16) -> Option<TrackRole> {
        track_index_for_layer(usize::from(layer))
            .and_then(|index| self.arena.track_metadata.get(index))
            .map(|meta| meta.role)
    }

    /// Solo routing only; bypass, faders and source readiness are separate.
    /// Picture solos isolate the selected pictures and any explicitly soloed
    /// FX. An FX-only solo isolates the FX pads but needs the underlying mix.
    /// Audio never participates in either selection, even in restored shows.
    pub fn solo_allows(&self, layer: u16) -> bool {
        self.solo_allows_after(layer, None)
    }

    fn solo_allows_after(&self, layer: u16, toggle: Option<u16>) -> bool {
        let Some(role) = self.track_role(layer) else { return false; };
        let solo = |l| self.arena.layer_strips[usize::from(l)].solo ^ (toggle == Some(l));
        if role == TrackRole::Audio || solo(layer) {
            return true;
        }
        !STAGE_LAYERS.iter().enumerate().any(|(index, &other)| {
            solo(other)
                && match self.arena.track_metadata[index].role {
                    TrackRole::Audio => false,
                    TrackRole::Effect => role == TrackRole::Effect,
                    _ => true,
                }
        })
    }

    /// Classifies a populated pad without probing or opening its media file.
    pub fn slot_kind(&self, layer: u16, column: u16) -> Option<AssetKind> {
        let slot = self.clip_matrix.slot(layer, column)?;
        // Offline media retains its family. On a non-picture lane it is parked
        // just like a linked file, not a blank pad or a broken scene launch.
        if !slot.has_media && slot.offline_path.is_none() { return None; }
        if slot.malformed_rack_pad() { return None; }
        if slot.lyrics.is_some() { return Some(AssetKind::Lyrics); }
        if slot.audio_input.is_some() { return Some(AssetKind::Audio); }
        if slot.effect_clip.is_some() { return Some(AssetKind::Effect); }
        if slot.shader_kind.is_some() { return Some(AssetKind::Generator); }
        let path = slot.media_path.as_ref().or(slot.offline_path.as_ref())?;
        // Matrix tiles, the scene tally and GPU all ask for this every frame.
        let codec = slot.media_codec.as_deref().or_else(|| {
            std::path::Path::new(path).extension()?.to_str()
        });
        Some(file_kind(codec.unwrap_or_default()))
    }

    pub fn slot_role_compatible(&self, layer: u16, column: u16) -> bool {
        let Some(role) = self.track_role(layer) else { return false; };
        self.slot_kind(layer, column).is_some_and(|kind| kind.fits(role))
    }

    /// Cycle the eight stable accent colors assigned to a broadcast track.
    pub fn cycle_track_color(&mut self, layer: usize) -> Result<u8, String> {
        if self.mode != StudioMode::Authoring {
            return Err("轨道设置已锁定；请先退出 On-Air".into());
        }
        let index = track_index_for_layer(layer).ok_or("无效的 L1–L4 轨道")?;
        let track = &mut self.arena.track_metadata[index];
        track.color = (track.color.wrapping_add(1)) % TRACK_COLOR_PALETTE.len() as u8;
        Ok(track.color)
    }

    /// Move a track into one of the two vertical presentation groups. This is
    /// display metadata only; it never changes compositing or cue order.
    pub fn set_track_group(&mut self, layer: usize, group: usize) -> Result<(), String> {
        if self.mode != StudioMode::Authoring {
            return Err("轨道设置已锁定；请先退出 On-Air".into());
        }
        if group >= self.arena.track_groups.len() {
            return Err("无效的竖排组".into());
        }
        let index = track_index_for_layer(layer).ok_or("无效的 L1–L4 轨道")?;
        self.arena.track_metadata[index].group = group as u8;
        Ok(())
    }

    pub fn rename_track_group(&mut self, group: usize, name: &str) -> Result<(), String> {
        if self.mode != StudioMode::Authoring {
            return Err("轨道设置已锁定；请先退出 On-Air".into());
        }
        let target = self.arena.track_groups.get_mut(group).ok_or("无效的竖排组")?;
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 32 || trimmed.chars().any(char::is_control) {
            return Err("竖排组名称需为 1–32 个字符".into());
        }
        target.name = trimmed.to_owned();
        Ok(())
    }

    fn authoring_docks() -> Vec<DockPanelState> {
        vec![
            DockPanelState {
                kind: DockPanelKind::ClipMatrix,
                visible: true,
                hit_target_px: 36.0,
            },
            DockPanelState {
                kind: DockPanelKind::ProgramPreviewMultiview,
                visible: true,
                hit_target_px: 36.0,
            },
            DockPanelState {
                kind: DockPanelKind::NodeGraph,
                visible: true,
                hit_target_px: 32.0,
            },
            DockPanelState {
                kind: DockPanelKind::WgslEditor,
                visible: true,
                hit_target_px: 32.0,
            },
            DockPanelState {
                kind: DockPanelKind::Inspector,
                visible: true,
                hit_target_px: 32.0,
            },
            DockPanelState {
                kind: DockPanelKind::GpuProfiler,
                visible: true,
                hit_target_px: 32.0,
            },
        ]
    }

    fn on_air_docks() -> Vec<DockPanelState> {
        vec![
            DockPanelState {
                kind: DockPanelKind::ClipMatrix,
                visible: true,
                hit_target_px: 56.0,
            },
            DockPanelState {
                kind: DockPanelKind::ProgramPreviewMultiview,
                visible: true,
                hit_target_px: ON_AIR_MIN_HIT_TARGET_PX,
            },
            DockPanelState {
                kind: DockPanelKind::NodeGraph,
                visible: false,
                hit_target_px: ON_AIR_MIN_HIT_TARGET_PX,
            },
            DockPanelState {
                kind: DockPanelKind::WgslEditor,
                visible: false,
                hit_target_px: ON_AIR_MIN_HIT_TARGET_PX,
            },
            DockPanelState {
                kind: DockPanelKind::Inspector,
                visible: false,
                hit_target_px: ON_AIR_MIN_HIT_TARGET_PX,
            },
            DockPanelState {
                kind: DockPanelKind::GpuProfiler,
                visible: false,
                hit_target_px: ON_AIR_MIN_HIT_TARGET_PX,
            },
        ]
    }

    /// Runs Pre-Flight Check and locks workspace into On-Air mode.
    pub fn enter_on_air(&mut self) -> Result<(), StudioError> {
        self.preflight.validate()?;
        // Learning is an authoring tool: no outstanding target may consume
        // a GO, clip or fader event once the program bus is live.
        self.arena.show_midi_map = false;
        self.arena.midi_learn_armed = None;
        self.cancel_rack();
        self.arena.edit_pad = None;
        self.mode = StudioMode::OnAir;
        self.tally = TallyBarState {
            on_air: true,
            structural_locked: true,
            exit_hotkey_inhibited: true,
            control_hit_target_px: 56.0,
        };
        self.docks = Self::on_air_docks();
        self.hotfix = HotFixOverlayState::default();
        Ok(())
    }

    /// Returns from On-Air to Authoring mode, restoring full docks.
    pub fn exit_on_air(&mut self) {
        self.mode = StudioMode::Authoring;
        self.tally = TallyBarState {
            on_air: false,
            structural_locked: false,
            exit_hotkey_inhibited: false,
            control_hit_target_px: 32.0,
        };
        self.docks = Self::authoring_docks();
        self.hotfix = HotFixOverlayState::default();
    }

    fn require_authoring(&self, action: &'static str) -> Result<(), StudioError> {
        if self.mode == StudioMode::OnAir {
            Err(StudioError::OnAirLocked { action })
        } else {
            Ok(())
        }
    }

    /// Adds a node to the Pull-Based Node Graph (blocked in On-Air).
    pub fn add_graph_node(
        &mut self,
        kind: GraphNodeKind,
        title: &str,
        x: f32,
        y: f32,
    ) -> Result<u32, StudioError> {
        self.require_authoring("add_graph_node")?;
        Ok(self.node_graph.push_node_unchecked(kind, title, x, y))
    }

    /// Removes a node and attached edges from the Node Graph (blocked in On-Air).
    pub fn delete_graph_node(&mut self, node_id: u32) -> Result<(), StudioError> {
        self.require_authoring("delete_graph_node")?;
        let before = self.node_graph.nodes.len();
        self.node_graph.nodes.retain(|n| n.id != node_id);
        if self.node_graph.nodes.len() == before {
            return Err(StudioError::OutOfBounds("graph_node"));
        }
        self.node_graph
            .edges
            .retain(|e| e.from_node != node_id && e.to_node != node_id);
        Ok(())
    }

    /// Rewires a Node Graph edge (blocked in On-Air).
    pub fn connect_graph_nodes(&mut self, from_node: u32, to_node: u32) -> Result<(), StudioError> {
        self.require_authoring("connect_graph_nodes")?;
        self.node_graph
            .edges
            .push(GraphEdge { from_node, to_node });
        Ok(())
    }

    /// Edits WGSL shader buffer source (blocked in On-Air).
    pub fn update_wgsl_source(&mut self, new_source: String) -> Result<(), StudioError> {
        self.require_authoring("update_wgsl_source")?;
        self.wgsl_editor.source = new_source;
        self.wgsl_editor.dirty = true;
        self.wgsl_editor.compiled_generation += 1;
        Ok(())
    }

    /// Adds or deletes a layer in the Clip Matrix (blocked in On-Air).
    pub fn add_clip_layer(&mut self) -> Result<u16, StudioError> {
        self.require_authoring("add_clip_layer")?;
        let next_layer = self.clip_matrix.layers;
        let new_layers = next_layer
            .checked_add(1)
            .ok_or(StudioError::OutOfBounds("layer_limit"))?;
        for col in 0..self.clip_matrix.columns {
            let id = u32::from(next_layer) * u32::from(self.clip_matrix.columns) + u32::from(col);
            self.clip_matrix.slots.push(ClipSlot {
                id,
                layer: next_layer,
                column: col,
                label: format!("L{}-C{}", next_layer + 1, col + 1),
                has_media: false,
                active: false,
                persistent: false,
                shader_kind: None,
                effect_clip: None,
                lyrics: None,
                audio_input: None,
                clip_effects: Vec::new(),
                media_path: None,
                offline_path: None,
                media_codec: None,
                media_dims: None,
                transport: ClipTransport::default(),
            });
        }
        self.clip_matrix.layers = new_layers;
        self.clip_matrix.active_slot_per_layer.push(None);
        self.clip_matrix.layer_opacity.push(1.0);
        Ok(self.clip_matrix.layers)
    }

    /// Adds an output projection slice (blocked in On-Air).
    pub fn add_output_slice(&mut self, width_px: f32, height_px: f32) -> Result<u16, StudioError> {
        self.require_authoring("add_output_slice")?;
        let id = u16::try_from(self.slices.len())
            .map_err(|_| StudioError::OutOfBounds("slice_limit"))?;
        self.slices.push(OutputSlice {
            id,
            offset_x_px: 0.0,
            offset_y_px: 0.0,
            width_px,
            height_px,
        });
        Ok(id)
    }

    /// Opens the Hot-Fix Overlay (unconfirmed until operator explicitly confirms).
    pub fn open_hotfix_overlay(&mut self) {
        self.hotfix.open = true;
        self.hotfix.operator_confirmed = false;
    }

    /// Confirms emergency On-Air mapping adjustment inside Hot-Fix Overlay.
    pub fn confirm_hotfix_overlay(&mut self) {
        if self.hotfix.open {
            self.hotfix.operator_confirmed = true;
        }
    }

    /// Nudges an existing output slice's offset.
    /// In Authoring mode, allowed directly. In On-Air mode, ONLY allowed via confirmed Hot-Fix Overlay.
    pub fn nudge_slice_mapping(
        &mut self,
        slice_id: u16,
        dx_px: f32,
        dy_px: f32,
    ) -> Result<(), StudioError> {
        if self.mode == StudioMode::OnAir && !(self.hotfix.open && self.hotfix.operator_confirmed) {
            return Err(StudioError::HotFixNotConfirmed);
        }
        let slice = self
            .slices
            .get_mut(usize::from(slice_id))
            .ok_or(StudioError::OutOfBounds("output_slice"))?;
        slice.offset_x_px += dx_px;
        slice.offset_y_px += dy_px;
        if self.mode == StudioMode::OnAir {
            self.hotfix.adjustments_applied += 1;
        }
        Ok(())
    }

    /// Verifies that every On-Air interactive control meets >= 48px touch/hit target size.
    pub fn verify_on_air_hit_targets(&self) -> bool {
        if self.mode != StudioMode::OnAir {
            return true;
        }
        self.tally.control_hit_target_px >= ON_AIR_MIN_HIT_TARGET_PX
            && self
                .docks
                .iter()
                .filter(|d| d.visible)
                .all(|d| d.hit_target_px >= ON_AIR_MIN_HIT_TARGET_PX)
    }

    pub fn deck_count(&self) -> usize {
        self.arena.decks.len()
    }

    pub fn stage_columns(&self) -> u16 {
        self.deck_count() as u16 * DECK_COLUMNS
    }

    pub fn deck_start(&self) -> u16 {
        self.arena.active_deck.min(self.deck_count().saturating_sub(1)) as u16 * DECK_COLUMNS
    }

    pub fn deck_name(&self, deck: usize) -> Option<&str> {
        self.arena.decks.get(deck)?.name.as_deref()
            .or(self.arena.imported_names[deck].as_deref())
    }

    pub fn deck_custom_name(&self, deck: usize) -> Option<&str> {
        self.arena.decks.get(deck)?.name.as_deref()
    }

    pub fn deck_color(&self, deck: usize) -> Option<u8> {
        self.arena.decks.get(deck)?.color
    }

    fn require_deck_edit(&self) -> Result<(), String> {
        if self.mode != StudioMode::Authoring || self.tally.structural_locked
            || self.tally.on_air || self.arena.take_active || self.arena.take_returning
        {
            return Err("Deck locked during performance or transition".into());
        }
        Ok(())
    }

    /// Append without changing playback, preview, project identity or the viewport.
    pub fn add_deck(&mut self) -> Result<usize, String> {
        self.require_deck_edit()?;
        let index = self.deck_count();
        if index >= MAX_DECKS {
            return Err("Deck limit reached".into());
        }
        self.arena.decks.push(DeckMetadata::default());
        Ok(index)
    }

    pub fn set_deck_metadata(
        &mut self,
        deck: usize,
        name: Option<&str>,
        color: Option<u8>,
    ) -> Result<(), String> {
        self.require_deck_edit()?;
        let entry = self.arena.decks.get_mut(deck).ok_or("Unknown deck")?;
        let value = DeckMetadata { name: name.map(str::to_owned), color };
        if !value.valid() {
            return Err("Invalid deck name or color".into());
        }
        *entry = value;
        Ok(())
    }

    /// A previous column GO does not imply the same column is still on all buses.
    /// Keep the last launch in the model for community export, but don't light
    /// its header after a pad, TAKE, or ejection changed the running mix.
    pub fn current_scene_column(&self) -> Option<u16> {
        let col = self.arena.active_column?;
        for (layer, action) in STAGE_LAYERS.into_iter().zip(self.scene_plan(col)?) {
            match action {
                SceneLane::Preserve => {}
                SceneLane::Eject => {
                    if self.clip_matrix.active_slot_per_layer[usize::from(layer)].is_some() {
                        return None;
                    }
                }
                SceneLane::Launch(expected) => {
                    if self.running_slot(layer)?.id != expected {
                        return None;
                    }
                }
            }
        }
        Some(col)
    }

    pub fn column_has_content(&self, col: u16) -> bool {
        STAGE_LAYERS.iter().any(|&layer| {
            self.clip_matrix.slot(layer, col).is_some_and(|slot| slot.has_media)
        })
    }

    /// A GO requires a compatible picture and no offline file in a routed lane.
    pub fn is_launchable_column(&self, col: u16) -> bool {
        self.scene_plan(col).is_some()
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn is_launchable_with(&self, col: u16, signals: PictureSignals) -> bool {
        self.scene_plan_with(col, signals).is_some()
    }

    /// Deck changes only move the viewport. Ongoing playback and MIDI mappings stay absolute.
    pub fn select_deck(&mut self, deck: usize) {
        if deck >= self.deck_count() || self.arena.active_deck == deck {
            return;
        }
        if self.arena.take_active {
            self.arena.active_deck = deck;
            self.arena.edit_pad = None;
            self.arena.waiting_preview = None;
            return;
        }
        self.cancel_take();
        self.save_selected_transport();
        self.arena.edit_pad = None;
        self.arena.active_deck = deck;
        self.arena.selected_clip = None;
        self.arena.preview_shader = None;
    }

    fn invalidate_column_name(&mut self, column: u16) {
        if let Some(name) = self.arena.column_names.get_mut(usize::from(column)) {
            if !self.arena.custom_column_names[usize::from(column)] {
                *name = None;
            }
        }
    }

    /// Launches a populated clip on a visible bus. Blank pads never silence Program.
    pub fn trigger_clip_live(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        if self.mode == StudioMode::OnAir && self.would_blank_clip(layer, column, PictureSignals::default()) {
            return Err(StudioError::OutOfBounds("last_picture"));
        }
        self.commit_preflighted_clip(layer, column)
    }

    /// OSC validates visibility at the end of the atomic packet, not between hits.
    pub(crate) fn commit_preflighted_clip(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        self.check_clip_trigger(layer, column)?;
        if self.clip_matrix.slot(layer, column).is_some_and(ClipSlot::manual_only) {
            return self.trigger_manual_pad(layer, column);
        }
        self.save_selected_transport();
        let id = self.clip_matrix.trigger_slot(layer, column)?;
        self.clear_bound_lyrics(layer, id);
        self.arena.selected_clip = None;
        self.select_clip_for_preview(layer, column)?;
        Ok(id)
    }

    fn selected_file(&self) -> bool {
        self.arena.selected_clip.and_then(|(l, c)| self.clip_matrix.slot(l, c))
            .is_some_and(|slot| slot.media_path.is_some())
    }

    /// The file backend is forward-only. Reject rather than simulate reverse on the UI clock.
    pub fn set_clip_reverse(&mut self, reverse: bool) -> bool {
        if self.manual_selected() || (reverse && self.selected_file()) {
            return false;
        }
        if let Some(slot) = self.arena.selected_clip.and_then(|(l, c)| self.clip_matrix.slot_mut(l, c)) {
            slot.transport.start_reverse = reverse;
        }
        self.arena.clip_reverse = reverse;
        true
    }

    pub fn set_clip_play_mode(&mut self, mode: ClipPlayMode) -> bool {
        if self.manual_selected() || (mode == ClipPlayMode::Bounce && self.selected_file()) {
            return false;
        }
        if mode != ClipPlayMode::Bounce && self.arena.clip_play_mode == ClipPlayMode::Bounce {
            if let Some(t) = self.arena.selected_clip.and_then(|key| self.clip_transport(key)) {
                self.arena.clip_reverse = t.start_reverse;
            }
        }
        self.arena.clip_play_mode = mode;
        if mode == ClipPlayMode::Pause {
            self.play_selected(false);
        }
        true
    }

    /// A transport pause holds the generator, including its visual beat input.
    /// It does not hold the rest of the scene, its post-FX or the show clock.
    pub fn play_selected(&mut self, play: bool) {
        let Some((l, c)) = self.arena.selected_clip else { return; };
        let Some(slot) = self.clip_matrix.slot_mut(l, c)
            .filter(|s| s.has_media && !s.manual_only() && s.effect_clip.is_none() && s.offline_path.is_none())
        else { return; };
        let a = &mut self.arena;
        if play {
            if a.clip_play_mode == ClipPlayMode::Pause {
                a.clip_play_mode = ClipPlayMode::Loop;
            }
            let (lo, hi) = a.clip_range();
            if a.clip_playhead < lo || a.clip_playhead > hi
                || (a.clip_reverse && a.clip_playhead <= lo)
                || (!a.clip_reverse && a.clip_playhead >= hi)
            {
                slot.transport.seek(if a.clip_reverse { hi } else { lo });
                a.clip_playhead = slot.transport.head;
            }
        } else if a.clip_playing {
            slot.transport.held_beat = a.beat_phase;
        }
        a.clip_playing = play;
    }

    pub fn set_clip_trim(&mut self, lo: f32, hi: f32) -> bool {
        if !(0.0..=0.95).contains(&lo) || !(0.05..=1.).contains(&hi)
            || hi - lo < 0.05 - f32::EPSILON / 2.
        {
            return false;
        }
        self.change_window(lo, hi, None)
    }

    pub fn toggle_clip_slice(&mut self, index: u8) -> bool {
        if !(1..=4).contains(&index) { return false; }
        let a = &self.arena;
        let next = (a.beat_loopr != Some(index)).then_some(index);
        self.change_window(a.clip_in_norm, a.clip_out_norm, next)
    }

    fn change_window(&mut self, lo: f32, hi: f32, slice: Option<u8>) -> bool {
        if self.mode != StudioMode::Authoring || self.arena.take_active {
            return false;
        }
        let Some((l, c)) = self.arena.selected_clip else { return false; };
        let Some(slot) = self.clip_matrix.slot_mut(l, c)
            .filter(|s| s.has_media && !s.manual_only() && s.effect_clip.is_none() && s.offline_path.is_none())
        else { return false; };
        let a = &mut self.arena;
        a.clip_in_norm = lo;
        a.clip_out_norm = hi;
        a.beat_loopr = slice;
        let (lo, hi) = a.clip_range();
        let head = a.clip_playhead;
        if head < lo || head > hi || a.clip_playing && if a.clip_reverse {head == lo} else {head == hi} {
            slot.transport.seek(if a.clip_reverse { hi } else { lo });
            a.clip_playhead = slot.transport.head;
        }
        slot.transport.read(a);
        true
    }

    fn save_selected_transport(&mut self) {
        if self.manual_selected() { return; }
        if let Some(slot) = self.arena.selected_clip.and_then(|(l, c)| self.clip_matrix.slot_mut(l, c)) {
            slot.transport.read(&self.arena);
            if slot.media_path.is_some() {
                slot.transport.forward_only();
            }
        }
    }

    pub(crate) fn auto_layer_gain(&self, layer: u16) -> f32 {
        track_index_for_layer(usize::from(layer))
            .and_then(|i| self.clip_matrix.held_opacity[i])
            .filter(|hold| {
                hold.project == self.arena.project_generation
                    && self.running_slot(layer).is_some_and(|s| s.id == hold.slot)
            })
            .map_or(1., |hold| hold.gain)
    }

    /// Value under the operator's hand, before clip opacity and modulation.
    /// A replacement input uses only the strip, never a hidden pad's mix.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn layer_fader_readout(&self, layer: u16, input: Option<u16>) -> (f32, bool) {
        let base = self
            .clip_matrix
            .layer_opacity
            .get(usize::from(layer))
            .copied()
            .filter(|v| v.is_finite())
            .unwrap_or(0.)
            .clamp(0., 1.);
        let gain = if input == Some(layer) {
            1.
        } else {
            self.auto_layer_gain(layer)
        };
        (base * gain, gain < 1.)
    }

    #[cfg(feature = "gpui-ui")]
    fn hold_auto_gain(&mut self, index: usize, gain: f32) {
        let layer = STAGE_LAYERS[index];
        let hold = self
            .running_slot(layer)
            .filter(|_| gain < 1.)
            .map(|s| HeldOpacity {
                project: self.arena.project_generation,
                slot: s.id,
                gain,
            });
        self.clip_matrix.held_opacity[index] = hold;
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn set_manual_clip_opacity(&mut self, opacity: f32) {
        let Some((layer, col)) = self.arena.selected_clip else {
            return;
        };
        if !opacity.is_finite() {
            return;
        }
        self.arena.clip_opacity = opacity.clamp(0., 1.);
        if self.running_slot(layer).is_some_and(|s| s.column == col) {
            self.clip_matrix.release_auto_gain(layer);
        }
    }

    pub(crate) fn clip_transport(&self, key: (u16, u16)) -> Option<ClipTransport> {
        let slot = self.clip_matrix.slot(key.0, key.1)?;
        if slot.manual_only() { return None; }
        let mut t = slot.transport;
        if Some(key) == self.arena.selected_clip {
            t.read(&self.arena);
        }
        if slot.media_path.is_some() {
            t.forward_only();
        }
        Some(t)
    }

    pub fn use_clip_cue(&mut self, index: usize) -> bool {
        let Some(&cue) = self.arena.clip_cues.get(index) else { return false; };
        let Some((l,c)) = self.arena.selected_clip else { return false; };
        if !self.clip_matrix.slot(l,c).is_some_and(|s| s.has_media && !s.manual_only() && s.effect_clip.is_none() && s.offline_path.is_none()) {
            return false;
        }
        if let Some(pos) = cue {
            let (lo, hi) = self.arena.clip_range();
            if !(lo..=hi).contains(&pos) { return false; }
            self.seek_selected_clip(pos);
        } else {
            self.arena.clip_cues[index] = Some(self.arena.clip_playhead);
        }
        self.arena.active_cue = index as u8;
        true
    }

    pub fn seek_selected_clip(&mut self, position: f32) {
        if !position.is_finite() || self.manual_selected() {
            return;
        }
        if let Some(slot) = self.arena.selected_clip.and_then(|(l, c)| self.clip_matrix.slot_mut(l, c)) {
            let (lo, hi) = self.arena.clip_range();
            slot.transport.seek(position.clamp(lo, hi));
            self.arena.clip_playhead = slot.transport.head;
        }
    }

    /// Decoded clips only start counting once their first frame is published.
    /// Do not let a retired stream advance a new launch in the same pad.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn advance_file_clock(&mut self, key: (u16, u16), generation: u64, dt: f32, duration: f32, restart: bool) {
        let Some(mut t) = self.clip_transport(key) else { return };
        if t.generation != generation || !t.playing || t.mode == ClipPlayMode::Pause
            || !duration.is_finite() || duration <= 0. || dt <= 0.
        {
            return;
        }
        t.duration = duration;
        let next = t.head + dt / duration * t.speed.clamp(0.1, 4.);
        let (lo, hi) = t.range();
        if next < hi {
            t.head = next;
        } else if t.mode == ClipPlayMode::OneShot {
            t.head = hi;
            t.playing = false;
        } else {
            t.head = if restart { lo } else { lo + (next - hi).rem_euclid(hi - lo) };
            t.wraps = t.wraps.wrapping_add(1);
        }
        if let Some(slot) = self.clip_matrix.slot_mut(key.0, key.1) {
            slot.transport = t;
        }
        if Some(key) == self.arena.selected_clip {
            self.arena.clip_playing = t.playing;
            self.arena.clip_playhead = t.head;
            self.arena.clip_reverse = false;
            self.arena.clip_play_mode = t.mode;
        }
    }

    /// A selected empty pad can be filled without changing the current preview.
    /// A newly placed file keeps this cursor until the operator asks to preview it.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn edit_pad(&self) -> Option<(u16, u16)> {
        let (l, c) = self.arena.edit_pad?;
        let start = self.deck_start();
        (self.mode == StudioMode::Authoring
            && usize::from(l) == self.arena.selected_layer
            && (start..start + DECK_COLUMNS).contains(&c)
            && self.track_role(l).is_some()
            && self.clip_matrix.slot(l, c).is_some())
            .then_some((l, c))
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn vacant_pad(&self, layer: u16, column: u16) -> bool {
        let start = self.deck_start();
        self.mode == StudioMode::Authoring
            && self.track_role(layer).is_some()
            && (start..start + DECK_COLUMNS).contains(&column)
            && self.clip_matrix.slot(layer, column).is_some_and(|s| {
                !s.has_media && !s.active && !s.persistent
                    && s.offline_path.is_none() && s.media_path.is_none()
                    && s.lyrics.is_none() && s.audio_input.is_none()
                    && s.effect_clip.is_none() && s.shader_kind.is_none()
            })
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn select_empty_pad(&mut self, layer: u16, column: u16) -> bool {
        if self.arena.show_midi_map || !self.vacant_pad(layer, column) {
            return false;
        }
        self.arena.selected_layer = usize::from(layer);
        self.arena.edit_pad = Some((layer, column));
        true
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn place_effect_pad(&mut self, layer: u16, column: u16, kind: EffectClipKind) -> Result<(), StudioError> {
        self.require_authoring("place_effect_pad")?;
        let a = &self.arena;
        if self.edit_pad() != Some((layer, column)) || self.track_role(layer) != Some(TrackRole::Effect)
            || a.show_midi_map || a.take_active || a.take_target.is_some()
            || a.audition.draft.is_some() || a.audition.next_beat
            || !self.vacant_pad(layer, column) || !self.clip_matrix.valid_track_slot(layer, column)
        {
            return Err(StudioError::OutOfBounds("effect_pad"));
        }
        let shader = match kind {
            EffectClipKind::Rack(_) if kind.code().is_some() => Some(EffectClipKind::RACK_SHADER),
            EffectClipKind::Rack(_) => None,
            _ => STARTER_SLOT_LAYOUT.iter()
                .find(|(_, _, _, effect)| *effect == Some(kind))
                .map(|(_, _, shader, _)| *shader),
        }.ok_or(StudioError::OutOfBounds("effect_kind"))?;
        let active = self.clip_matrix.active_slot_per_layer[usize::from(layer)];
        let slot = self.clip_matrix.slot_mut(layer, column)
            .filter(|s| s.clip_effects.is_empty() && active != Some(s.id))
            .ok_or(StudioError::OutOfBounds("effect_pad"))?;
        slot.prepare_replacement();
        slot.effect_clip = Some(kind);
        slot.shader_kind = Some(shader);
        self.invalidate_column_name(column);
        Ok(())
    }

    /// Stop preview demand without ejecting the corresponding Program layer.
    pub fn close_clip_preview(&mut self) {
        if self.mode != StudioMode::Authoring || self.arena.take_active
            || self.arena.audition.draft.is_some() {
            return;
        }
        self.save_selected_transport();
        self.arena.selected_clip = None;
        self.arena.preview_shader = None;
    }

    /// Transfer the Preview lane to the column storyboard. It owns no file
    /// transport and does not eject anything on Program, even when locked.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn preview_storyboard(&mut self) -> bool {
        if self.arena.take_active || self.arena.audition.draft.is_some() || self.arena.show_midi_map {
            return false;
        }
        self.save_selected_transport();
        self.arena.selected_clip = None;
        self.arena.edit_pad = None;
        self.arena.preview_shader = None;
        self.arena.waiting_preview = None;
        true
    }

    /// Resolume Arena titlebar click: selects & previews clip WITHOUT interrupting live Program.
    pub fn select_clip_for_preview(&mut self, layer: u16, column: u16) -> Result<(), StudioError> {
        if column >= self.stage_columns() {
            return Err(StudioError::OutOfBounds("stage_clip"));
        }
        let Some(slot) = self.clip_matrix.slot(layer, column) else {
            return Err(StudioError::OutOfBounds("clip_slot"));
        };
        // Return the inspector to the incoming clip without resetting the
        // dissolve or replacing the exact transport it owns.
        if self.arena.take_active && self.arena.selected_clip == Some((layer, column))
            && self.arena.take_target == self.arena.selected_clip
        {
            self.arena.selected_layer = usize::from(layer);
            self.arena.edit_pad = None;
            self.arena.waiting_preview = None;
            return Ok(());
        }
        let shader = slot.shader_kind;
        let transport = slot.transport;
        if self.arena.selected_clip != Some((layer, column)) {
            self.save_selected_transport();
            transport.show(&mut self.arena);
        }
        self.reset_take();
        if usize::from(layer) < self.arena.layer_strips.len() {
            self.arena.selected_layer = usize::from(layer);
        }
        self.arena.edit_pad = None;
        self.arena.selected_clip = Some((layer, column));
        self.arena.preview_shader = shader;
        Ok(())
    }

    /// Opt this Beat Dot into jumping without restarting its transport.
    pub fn set_dot_bounce(
        &mut self,
        layer: u16,
        column: u16,
        enabled: bool,
    ) -> Result<(), StudioError> {
        self.require_authoring("set_dot_bounce")?;
        let slot = self.clip_matrix.slot_mut(layer, column)
            .filter(|slot| slot.shader_kind == Some(BEAT_DOT_SHADER) && slot.effect_clip.is_none())
            .ok_or(StudioError::OutOfBounds("beat_dot"))?;
        slot.transport.dot_bounce = enabled;
        Ok(())
    }

    /// Assigns a built-in shader source/sample into a clip slot (empty or occupied).
    pub fn assign_slot_shader(
        &mut self,
        layer: u16,
        column: u16,
        shader_id: u8,
        label: &str,
    ) -> Result<(), StudioError> {
        self.set_slot_shader(layer, column, shader_id, label)?;
        self.select_clip_for_preview(layer, column)
    }

    /// The menu's exact pad must still be vacant, visible and off both buses.
    /// An empty pad may have a rack prepared for its first visual.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn visual_pad_epoch(&self, layer: u16, column: u16) -> Option<u64> {
        if !self.vacant_pad(layer, column)
            || self.arena.selected_clip == Some((layer, column))
            || !matches!(self.track_role(layer), Some(TrackRole::Material | TrackRole::Overlay))
        {
            return None;
        }
        let slot = self.clip_matrix.slot(layer, column)?;
        let epoch = slot.transport.media_epoch;
        self.pad_address(Some((layer, column, self.arena.project_generation, epoch))).ok()?;
        (self.clip_matrix.active_slot_per_layer[usize::from(layer)] != Some(slot.id)).then_some(epoch)
    }

    /// Filling a pad edits the layout. Preview and Program are separate gestures.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn place_slot_shader(
        &mut self,
        layer: u16,
        column: u16,
        shader_id: u8,
        label: &str,
    ) -> Result<(), StudioError> {
        self.visual_pad_epoch(layer, column)
            .ok_or(StudioError::OutOfBounds("protected_pad"))?;
        self.set_slot_shader(layer, column, shader_id, label)?;
        self.arena.selected_layer = usize::from(layer);
        self.arena.edit_pad = Some((layer, column));
        Ok(())
    }

    pub(crate) fn set_slot_shader(
        &mut self,
        layer: u16,
        column: u16,
        shader_id: u8,
        label: &str,
    ) -> Result<(), StudioError> {
        self.require_authoring("assign_slot_shader")?;
        if column >= self.stage_columns() {
            return Err(StudioError::OutOfBounds("stage_clip"));
        }
        if shader_id >= SHADER_COUNT {
            return Err(StudioError::OutOfBounds("shader_id"));
        }
        if !self.track_role(layer).is_some_and(|role| AssetKind::Generator.fits(role)) {
            return Err(StudioError::OutOfBounds("track_role_incompatible"));
        }
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        if slot.manual_only() && (slot.active || slot.persistent) {
            return Err(StudioError::OutOfBounds("protected_pad"));
        }
        slot.prepare_replacement();
        slot.shader_kind = Some(shader_id);
        slot.media_path = None;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.label = label.to_string();
        if self.arena.selected_clip == Some((layer, column)) {
            self.arena.selected_clip = None;
        }
        self.invalidate_column_name(column);
        Ok(())
    }

    /// Assigns a real local media file (`.png`, `.gif`, `.hap`, `.mov`, `.mp4`, etc.) into a clip slot.
    pub fn assign_slot_media(
        &mut self,
        layer: u16,
        column: u16,
        path: String,
        label: String,
        codec: String,
        dims: (u32, u32),
    ) -> Result<(), StudioError> {
        self.place_slot_media(layer, column, path, label, codec, dims)?;
        self.select_clip_for_preview(layer, column)
    }

    /// Filing a clip and auditioning it are different actions. Import must
    /// not steal an existing cue, change its transport, or start a new stream.
    pub(crate) fn place_slot_media(
        &mut self,
        layer: u16,
        column: u16,
        path: String,
        label: String,
        codec: String,
        dims: (u32, u32),
    ) -> Result<(), StudioError> {
        self.require_authoring("assign_slot_media")?;
        if column >= self.stage_columns() {
            return Err(StudioError::OutOfBounds("stage_clip"));
        }
        let kind = file_kind(&codec);
        if !self.track_role(layer).is_some_and(|role| kind.fits(role)) {
            return Err(StudioError::OutOfBounds("track_role_incompatible"));
        }
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        if slot.manual_only() && (slot.active || slot.persistent) {
            return Err(StudioError::OutOfBounds("protected_pad"));
        }
        slot.prepare_replacement();
        slot.transport.fit_mode = 1; // Never crop or distort new files by default.
        slot.shader_kind = None;
        slot.media_path = Some(path);
        slot.media_codec = Some(codec);
        slot.media_dims = (dims.0 > 0 && dims.1 > 0).then_some(dims);
        slot.label = label;
        if self.arena.selected_clip == Some((layer, column)) {
            self.reset_take();
            self.arena.selected_clip = None;
            self.arena.preview_shader = None;
        }
        self.invalidate_column_name(column);
        Ok(())
    }

    /// Clears a clip slot back to empty state (and stops it if active).
    pub fn clear_slot(&mut self, layer: u16, column: u16) -> Result<(), StudioError> {
        self.require_authoring("clear_slot")?;
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        let was_active = slot.active;
        let slot_id = slot.id;
        slot.transport.reset();
        slot.has_media = false;
        slot.active = false;
        slot.persistent = false;
        slot.clip_effects.clear();
        slot.shader_kind = None;
        slot.effect_clip = None;
        slot.lyrics = None;
        slot.audio_input = None;
        slot.offline_path = None;
        slot.media_path = None;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.label = format!("L{}-C{}", layer + 1, column + 1);
        self.invalidate_column_name(column);
        if self.arena.selected_clip == Some((layer, column)) {
            self.reset_take();
            self.arena.selected_clip = None;
            self.arena.preview_shader = None;
        }
        if was_active {
            let l = usize::from(layer);
            if self.clip_matrix.active_slot_per_layer.get(l).copied().flatten() == Some(slot_id) {
                self.clip_matrix.active_slot_per_layer[l] = None;
                self.clip_matrix.release_auto_gain(layer);
            }
        }
        Ok(())
    }

    /// Toggles persistent flag on a clip slot.
    pub fn toggle_slot_persistent(&mut self, layer: u16, column: u16) -> Result<bool, StudioError> {
        self.require_authoring("toggle_slot_persistent")?;
        if column >= self.stage_columns() {
            return Err(StudioError::OutOfBounds("stage_clip"));
        }
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        slot.persistent = !slot.persistent;
        Ok(slot.persistent)
    }

    /// Toggles or appends an effect in the Effects Stack (active = not bypassed).
    pub fn toggle_or_add_effect(&mut self, kind_id: u8, name: &'static str, summary: &'static str) {
        let preview = self.arena.audition.draft.is_some();
        let locked = self.mode == StudioMode::OnAir;
        let Some(rack) = self.edited_rack_mut(preview) else { return };
        if let Some(existing) = rack.iter_mut().find(|fx| fx.kind_id == kind_id) {
            existing.bypassed = !existing.bypassed;
        } else if !locked {
            if let Some(mut slot) = crate::fx::new_slot(kind_id) {
                slot.name = name;
                slot.param_summary = summary;
                rack.insert(0, slot);
            }
        }
    }

    /// Ordinary empty lanes clear their bus. Manual pads and incompatible
    /// destinations are left alone. Validate before changing any on-stage state.
    pub fn trigger_arena_column(&mut self, col: u16) -> Result<(), StudioError> {
        if self.mode == StudioMode::OnAir && self.would_blank_column(col) {
            return Err(StudioError::OutOfBounds("column"));
        }
        self.commit_preflighted_column(col)
    }

    pub(crate) fn commit_preflighted_column(&mut self, col: u16) -> Result<(), StudioError> {
        let plan = self.project_scene(col, &mut self.picture_route())
            .ok_or(StudioError::OutOfBounds("column"))?;
        self.commit_scene_plan(plan, Some(col))
    }

    // Both callers validate every Launch against the same matrix before
    // entering this transaction. Clearing a lyric can only deactivate pads;
    // it cannot change any planned slot's identity, coordinates or kind.
    fn commit_scene_plan(
        &mut self,
        plan: [SceneLane; STAGE_LAYERS.len()],
        active_column: Option<u16>,
    ) -> Result<(), StudioError> {
        // A newer column GO supersedes an unfinished click/TAKE. Never
        // commit the old preview over the incoming scene on the next tick.
        self.cancel_take();
        self.save_selected_transport();
        for (layer, action) in STAGE_LAYERS.into_iter().zip(plan) {
            match action {
                SceneLane::Preserve => {}
                SceneLane::Eject => self.eject_arena_layer(layer),
                SceneLane::Launch(target) => {
                    let column = self.clip_matrix.slots[target as usize].column;
                    let id = self.clip_matrix.trigger_slot(layer, column)?;
                    self.clear_bound_lyrics(layer, id);
                }
            }
        }
        if active_column.is_none() {
            // A mixed-deck reprise has no single preview cell or column.
            self.arena.selected_clip = None;
            self.arena.edit_pad = None;
            self.arena.preview_shader = None;
        } else if let Some((layer, c)) = self.arena.selected_clip {
            if Some(c) == active_column && STAGE_LAYERS.contains(&layer) {
                if let Some(slot) = self.clip_matrix.slot(layer, c).filter(|s| s.active && !s.manual_only()) {
                    slot.transport.show(&mut self.arena);
                }
            }
        }
        #[cfg(feature = "gpui-ui")]
        {
            self.arena.column_files = std::array::from_fn(|i| match plan[i] {
                SceneLane::Launch(id) => ColumnFile::from_slot(&self.clip_matrix.slots[id as usize]),
                _ => None,
            });
        }
        self.arena.active_column = active_column;
        Ok(())
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn is_column_file_launch(&self, (layer, col): (u16, u16)) -> bool {
        let Some(file) = track_index_for_layer(usize::from(layer))
            .and_then(|i| self.arena.column_files[i])
        else { return false; };
        file.column == col && self.running_slot(layer).and_then(ColumnFile::from_slot) == Some(file)
    }

    /// Ejects the active clip on a single layer (`[X]` button).
    pub fn eject_arena_layer(&mut self, layer: u16) {
        self.clip_matrix.release_auto_gain(layer);
        if self.arena.take_target.is_some_and(|(l, _)| l == layer) {
            self.cancel_take();
        }
        let l = usize::from(layer);
        if l < self.clip_matrix.active_slot_per_layer.len() {
            if let Some(prev_id) = self.clip_matrix.active_slot_per_layer[l].take() {
                if let Some(slot) = self.clip_matrix.slots.get_mut(prev_id as usize)
                    .filter(|s| s.layer == layer && s.id == prev_id)
                {
                    slot.deactivate();
                }
            }
        }
    }

    /// Ejects all visible layers (`Composition [X]`).
    pub fn eject_all_arena_layers(&mut self) {
        self.arena.drum.clear();
        self.arena.audio_reaction = None;
        for layer in 0..5u16 {
            self.eject_arena_layer(layer);
        }
        self.arena.active_column = None;
    }

    /// Toggles A/B Crossfader Bus assignment for a layer.
    pub fn set_layer_bus(&mut self, layer: usize, bus: CrossfaderBus) {
        if let Some(strip) = self.arena.layer_strips.get_mut(layer) {
            strip.bus = if strip.bus == bus {
                CrossfaderBus::None
            } else {
                bus
            };
        }
    }

    /// Cycles a layer's blend mode (`Alpha` -> `Add` -> `Screen` -> `50 Add` -> `Multiply` -> `LumaKey`).
    pub fn cycle_layer_blend(&mut self, layer: usize) {
        if let Some(strip) = self.arena.layer_strips.get_mut(layer) {
            strip.blend = strip.blend.next();
        }
    }

    /// Adjusts BPM clamped to `[40.0, 240.0]`.
    pub fn adjust_bpm(&mut self, delta: f32) {
        self.arena.bpm = (self.arena.bpm + delta).clamp(40.0, 240.0);
    }

    /// Scales BPM by factor (e.g. `0.5` for `÷2`, `2.0` for `×2`).
    pub fn scale_bpm(&mut self, factor: f32) {
        self.arena.bpm = (self.arena.bpm * factor).clamp(40.0, 240.0);
    }

    pub fn cancel_take(&mut self) {
        // During a dissolve it is legal to browse a different deck. Abort
        // must release an off-page target just like a successful transition.
        if self.arena.take_target == self.arena.selected_clip
            && self.arena.take_target.is_some_and(|(_, c)| c / DECK_COLUMNS != self.arena.active_deck as u16)
        {
            self.save_selected_transport();
            self.arena.selected_clip = None;
            self.arena.preview_shader = None;
        }
        self.reset_take();
    }

    fn reset_take(&mut self) {
        self.arena.waiting_preview = None;
        self.arena.take_returning = false;
        self.arena.take_active = false;
        self.arena.take_mix = 0.;
        self.arena.take_target = None;
    }

    // Keep the draft and recorded loop, not a pending performance.
    pub(crate) fn disarm_covered_fx(&mut self) {
        self.arena.audition.next_beat = false;
        self.arena.drum.end_rehearsal();
    }

    /// Switching the test card on and off can happen between two clock
    /// ticks. Disarm both edges without clearing the recorded pattern.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn set_test_card(&mut self, enabled: bool) {
        if enabled || self.arena.show_test_card {
            self.disarm_covered_fx();
        }
        self.arena.show_test_card = enabled;
    }

    /// The UI also checks output transports, the delay budget and the GPU.
    pub fn set_program_size(&mut self, size: [u32; 2]) -> bool {
        if self.mode != StudioMode::Authoring || self.arena.freeze_hold
            || self.arena.take_active || !valid_program_size(size)
        {
            return false;
        }
        self.arena.program_size = size;
        true
    }

    /// Snapshot the destination layer's dissolve time. A zero-duration TAKE
    /// promotes the current cue without rewinding it or starting a fade.
    pub fn start_take_transition(&mut self) {
        self.start_take_with(PictureSignals::default());
    }

    pub(crate) fn start_take_with(&mut self, signals: PictureSignals) {
        self.start_take_timed(signals, self.arena.take_seconds());
    }

    /// A one-off cut or beat length does not edit the layer's saved default.
    pub(crate) fn start_take_timed(&mut self, signals: PictureSignals, seconds: f32) {
        if !(0.0..=3.0).contains(&seconds) { return; }
        let arena = &self.arena;
        if arena.audition.draft.is_some() || arena.take_active || arena.show_test_card || arena.freeze_hold {
            return;
        }
        let Some((l, c)) = arena.selected_clip else { return; };
        if !self.can_trigger_remote_clip(l, c) || self.take_would_blank(false, signals) {
            return;
        }
        self.arena.take_serial = self.arena.take_serial.wrapping_add(1);
        self.arena.take_returning = false;
        self.arena.waiting_preview = None;
        if seconds == 0. {
            self.promote_preview(l, c);
            return;
        }
        self.arena.take_duration = seconds;
        self.arena.take_target = Some((l, c));
        self.arena.take_active = true;
        self.arena.take_mix = 0.;
    }

    /// Advances playback, BPM beat clock, BeatLoopr slicing, and the armed TAKE crossfade.
    pub fn advance_playback(&mut self, dt_sec: f32) {
        self.advance_with_signals(dt_sec, PictureSignals::default());
    }

    pub(crate) fn advance_with_signals(&mut self, dt_sec: f32, signals: PictureSignals) {
        self.advance_transports(dt_sec, signals, true);
    }

    /// Headless playback uses the internal beat. The live desk takes its
    /// edge from the calibrated click after any pending controller input.
    pub(crate) fn advance_transports(&mut self, dt_sec: f32, signals: PictureSignals, use_local_beat: bool) {
        self.advance_clocks(dt_sec, dt_sec, signals, use_local_beat);
    }

    /// A slow paint must not stretch the four-beat loop or move recorded hits.
    /// Only the pad engine can skip missed strikes; keep the animation budget
    /// for playback, transitions, and the local fallback transport.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn advance_desk_transports(
        &mut self,
        dt_sec: f32,
        elapsed: f32,
        signals: PictureSignals,
    ) {
        self.advance_clocks(dt_sec, elapsed, signals, false);
    }

    fn advance_clocks(
        &mut self,
        dt_sec: f32,
        drum_elapsed: f32,
        signals: PictureSignals,
        use_local_beat: bool,
    ) {
        if !dt_sec.is_finite() || dt_sec <= 0. { return; }
        let dt = dt_sec;
        // Suppressed visuals must not run a queued phrase under cover.
        if self.arena.blackout || self.arena.freeze_hold || self.arena.show_test_card {
            self.disarm_covered_fx();
        } else if self.arena.global_bypass || self.arena.show_midi_map {
            self.arena.drum.end_rehearsal();
        }
        self.arena
            .drum
            .advance_with_bpm(drum_elapsed, self.arena.bpm);
        // Advance beat phase (0..1 per beat)
        let beats_per_sec = self.arena.bpm / 60.0;
        let prev_phase = self.arena.beat_phase;
        let position = prev_phase + dt * beats_per_sec;
        self.arena.beat_phase = position.fract();
        if self.arena.audition.next_beat {
            // Covered changes were cancelled before advancing the clock.
            if self.arena.take_active {
                self.arena.audition.next_beat = false;
            } else if use_local_beat && position >= 1.0 {
                self.apply_rack();
            }
        }

        // Advance Pro DJ Link / StageLinQ deck playheads & SMPTE frame counter
        let deck0 = &mut self.arena.pro_link.decks[0];
        if deck0.playing {
            deck0.playhead_norm = (deck0.playhead_norm + dt * 0.004).fract();
            deck0.elapsed_sec += dt;
            deck0.remaining_sec = (deck0.remaining_sec - dt).max(0.0);
            let crossed = position.floor() as u32;
            if crossed != 0 {
                let beats = u32::from(deck0.beat_in_bar.saturating_sub(1)).saturating_add(crossed);
                deck0.beat_in_bar = (beats % 4 + 1) as u8;
                deck0.bar_num = deck0.bar_num.saturating_add(u16::try_from(beats / 4).unwrap_or(u16::MAX));
            }
        }
        // Frame time is independent of UI refresh (e.g. 30 fps on a 144 Hz desk).
        let booth = &mut self.arena.pro_link;
        let frames = booth.smpte_fraction + f64::from(dt) * f64::from(booth.smpte_fps.max(1.));
        booth.smpte_fraction = frames.fract();
        booth.smpte_frames_total = booth.smpte_frames_total.saturating_add(frames as u64);

        if self.arena.take_active {
            if self.arena.show_test_card || self.arena.selected_clip != self.arena.take_target
                || !self.arena.take_target.is_some_and(|(l, c)| self.can_trigger_remote_clip(l, c))
                || self.take_would_blank(false, signals)
            {
                self.cancel_take();
            } else if !self.arena.freeze_hold {
                self.advance_take_mix(dt);
            }
        }

        // Advance each live generator even if the inspector moved to another
        // pad or deck. A shared Program/Preview pad advances exactly once.
        let selected = self.arena.selected_clip;
        for layer in STAGE_LAYERS {
            let Some(id) = self.clip_matrix.active_slot_per_layer.get(usize::from(layer))
                .copied().flatten() else { continue };
            let Some(slot) = self.clip_matrix.slots.get_mut(id as usize) else { continue };
            if Some((slot.layer, slot.column)) != selected && slot.shader_kind.is_some()
                && slot.media_path.is_none() && slot.offline_path.is_none()
            {
                slot.transport.advance_procedural(dt, self.arena.beat_phase);
            }
        }
        // An animated file owns its clock; the inspector is only its mirror.
        if selected.and_then(|(l, c)| self.clip_matrix.slot(l,c))
            .is_some_and(|slot| slot.has_media && slot.shader_kind.is_some() && slot.effect_clip.is_none()) {
            let mut t = ClipTransport::default();
            t.read(&self.arena);
            t.advance_procedural(dt, self.arena.beat_phase);
            if self.arena.clip_playing && !t.playing {
                if let Some(slot) = selected.and_then(|(l, c)| self.clip_matrix.slot_mut(l, c)) {
                    slot.transport.held_beat = t.held_beat;
                }
            }
            self.arena.clip_playhead = t.head;
            self.arena.clip_reverse = t.reverse;
            self.arena.clip_playing = t.playing;
        }
    }

    /// Resets selected layer transform parameters back to neutral defaults.
    pub fn reset_layer_transform(&mut self, layer: usize) {
        if self.arena.audio_reaction.is_some_and(|r| usize::from(r.layer) == layer) {
            self.arena.audio_reaction = None;
        }
        if let Some(strip) = self.arena.layer_strips.get_mut(layer) {
            strip.scale = 1.0;
            strip.pos_x = 0.0;
            strip.pos_y = 0.0;
            strip.rotation_deg = 0.0;
        }
        let _ = self.clip_matrix.set_layer_opacity(layer as u16, 1.0);
    }

    /// Resets output slice offsets & 4-corner perspective quad (blocked in On-Air).
    pub fn reset_slice_warp(&mut self) -> Result<(), StudioError> {
        self.require_authoring("reset_slice_warp")?;
        if let Some(slice) = self.slices.first_mut() {
            slice.offset_x_px = 0.0;
            slice.offset_y_px = 0.0;
        }
        self.arena.slice_corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        self.arena.edge_blend_pct = 0.;
        self.arena.edge_blend_4 = [0.; 4];
        Ok(())
    }

    /// The initial picture uses only generators. Bundled samples are pads,
    /// not instructions to decode a GIF or start a preview on every launch.
    pub fn apply_default_scene(&mut self) {
        let still_path = samples_dir().join("stage_monolith_still.png");
        if still_path.is_file() {
            let _ = self.place_slot_media(
                0,
                4,
                still_path.to_string_lossy().into_owned(),
                "stage_monolith_still.png".to_string(),
                "PNG".to_string(),
                (1920, 1080),
            );
        }
        let gif_path = samples_dir().join("stage_kinetic_loop.gif");
        if gif_path.is_file() {
            let _ = self.place_slot_media(
                1,
                4,
                gif_path.to_string_lossy().into_owned(),
                "stage_kinetic_loop.gif".to_string(),
                "GIF".to_string(),
                (640, 360),
            );
        }

        let _ = self.clip_matrix.trigger_slot(0, 0); // ObsidianMonolith
        let _ = self.clip_matrix.trigger_slot(3, 0); // PrismBeams
        let _ = self.clip_matrix.set_layer_opacity(0, 1.00);
        let _ = self.clip_matrix.set_layer_opacity(1, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(2, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(3, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(4, 1.00);
        self.arena.active_column = Some(0);
        self.arena.edit_pad = None;
        self.arena.selected_layer = 0;
        self.arena.selected_clip = None;
        self.arena.preview_shader = None;
    }

    /// Resets the entire composition to default starter state (blocked in On-Air).
    pub fn reset_composition(&mut self) -> Result<(), StudioError> {
        self.require_authoring("reset_composition")?;
        // A layout reset must not promote a connected controller from
        // protected Learn to live performance behind the operator's back.
        let learning = self.arena.show_midi_map;
        *self = Self::new();
        self.apply_default_scene();
        if learning {
            self.arena.show_midi_map = true;
            self.arena.browser_tab = ArenaBrowserTab::MidiMap;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reset_projection_clears_all_four_edges_and_offsets() {
        let mut ws = super::StudioWorkspace::new();
        let unit = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        assert_eq!(ws.arena.slice_corners, unit);
        ws.arena.slice_corners[0] = [0.1, 0.2];
        ws.arena.edge_blend_4 = [0.15; 4];
        ws.arena.edge_blend_pct = 0.2;
        ws.slices[0].offset_x_px = 26.;
        ws.slices[0].offset_y_px = -54.;
        ws.reset_slice_warp().unwrap();
        assert_eq!(ws.arena.slice_corners, unit);
        assert_eq!(ws.arena.edge_blend_4, [0.; 4]);
        assert_eq!(ws.arena.edge_blend_pct, 0.);
        assert_eq!([ws.slices[0].offset_x_px, ws.slices[0].offset_y_px], [0., 0.]);
    }

    use super::*;

    #[test]
    fn layer_order_moves_only_the_stack_and_preserves_every_physical_binding() {
        let mut ws = StudioWorkspace::new();
        ws.rename_track(3, "Sky").unwrap();
        ws.assign_slot_shader(3, 5, 1, "Sky").unwrap();
        ws.trigger_clip_live(3, 5).unwrap();
        let tracks = ws.arena.track_metadata.clone();
        let mappings = ws.arena.midi_mappings.clone();
        let transport = ws.running_slot(3).unwrap().transport;
        let preview = ws.arena.selected_clip;
        let check = ws.column_check(5, PictureSignals::default());
        assert_eq!(ws.layer_order(), STAGE_LAYERS);
        assert!(ws.move_layer(2, LayerMove::Up).is_err());
        assert!(ws.move_layer(4, LayerMove::Top).is_err());
        assert!(ws.move_layer(0, LayerMove::Down).is_err());
        assert!(!ws.can_undo_layer_order());
        ws.move_layer(3, LayerMove::Top).unwrap();
        assert_eq!(ws.layer_order(), [0, 1, 4, 3]);
        assert_ne!(ws.column_check(5, PictureSignals::default()), check);
        ws.move_layer(3, LayerMove::Bottom).unwrap();
        assert_eq!(ws.layer_order(), [3, 0, 1, 4]);
        ws.move_layer(3, LayerMove::Up).unwrap();
        assert_eq!(ws.layer_order(), [0, 3, 1, 4]);
        ws.move_layer(3, LayerMove::Down).unwrap();
        assert_eq!(ws.layer_order(), [3, 0, 1, 4]);
        assert_eq!(ws.arena.track_metadata, tracks);
        assert_eq!(ws.arena.midi_mappings, mappings);
        assert_eq!(ws.running_slot(3).unwrap().transport, transport);
        assert_eq!(ws.arena.selected_clip, preview);
        ws.rename_track(3, "Clouds").unwrap();
        for _ in 0..4 {
            ws.undo_layer_order().unwrap();
        }
        assert_eq!(ws.layer_order(), STAGE_LAYERS);
        assert_eq!(ws.arena.track_metadata[2].name.as_deref(), Some("Clouds"));
        assert!(!ws.can_undo_layer_order());
    }

    #[test]
    fn layer_order_locks_also_protect_undo_and_never_consume_history() {
        let mut base = StudioWorkspace::new();
        base.move_layer(0, LayerMove::Top).unwrap();
        for protection in 0..8 {
            let mut ws = base.clone();
            match protection {
                0 => ws.mode = StudioMode::OnAir,
                1 => ws.arena.take_active = true,
                2 => ws.arena.take_returning = true,
                3 => ws.arena.take_target = Some((0, 0)),
                4 => ws.arena.freeze_hold = true,
                5 => ws.arena.show_midi_map = true,
                6 => ws.arena.show_test_card = true,
                _ => ws.arena.audition.draft = Some(Default::default()),
            }
            assert!(!ws.can_move_layer(0, LayerMove::Down));
            assert!(ws.move_layer(0, LayerMove::Down).is_err());
            assert!(!ws.can_undo_layer_order());
            assert!(ws.undo_layer_order().is_err());
            assert_eq!(ws.layer_order(), base.layer_order());
            assert_eq!(ws.arena.layer_order_undo, base.arena.layer_order_undo);
        }
    }

    #[test]
    fn desk_loop_tracks_real_time_without_catching_up_missed_hits_or_animation() {
        use crate::real_midi::DrumPhrase;

        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 120.;
        ws.arena.beat_phase = 0.;
        let take = DrumPhrase::single(0, 1, 100).unwrap();
        assert!(ws.arena.drum.launch_phrase(&take, 1, false));
        ws.advance_desk_transports(0.1, 0.35, PictureSignals::default());
        assert_eq!(ws.arena.drum.loop_step(), Some(2));
        assert_eq!(ws.arena.drum.level(0), 0.);
        assert!((ws.arena.beat_phase - 0.2).abs() < 0.0001);

        // A long stall can span both the fill and the return. Its last
        // tick must not re-attack even when it lands on a recorded stroke.
        let fill = DrumPhrase::single(3, 0, 127).unwrap();
        assert!(ws.arena.drum.launch_phrase(&fill, 2, true));
        ws.advance_desk_transports(0.1, 3.775, PictureSignals::default());
        let drum = &ws.arena.drum;
        assert_eq!(drum.active_phrase(), Some(1));
        assert_eq!(drum.queued_phrase(), None);
        assert!(!drum.phrase_fill_active());
        assert_eq!(drum.loop_step(), Some(1));
        assert_eq!(drum.level(0), 0.);
        assert_eq!(drum.level(3), 0.);
    }

    #[test]
    fn desk_recording_does_not_compress_a_slow_frame_into_the_previous_step() {
        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 120.;
        ws.arena.drum.arm_loop();
        ws.arena.drum.mouse(0, 100);
        ws.advance_desk_transports(0.1, 0.35, PictureSignals::default());
        ws.arena.drum.mouse(1, 96);
        let mut expected = [0; 16];
        expected[0] = 100;
        expected[2] = 96;
        assert_eq!(ws.arena.drum.loop_pattern(), expected);
    }

    #[test]
    fn test_card_stops_pending_switches_and_restores_the_original_after_a_fill() {
        use crate::real_midi::{DrumLoopMode, DrumPhrase};

        let original = DrumPhrase::single(0, 0, 100).unwrap();
        let other = DrumPhrase::single(3, 0, 127).unwrap();
        for (fill, in_fill) in [(false, false), (true, false), (true, true)] {
            let mut ws = StudioWorkspace::new();
            ws.arena.bpm = 120.;
            assert!(ws.arena.drum.launch_phrase(&original, 1, false));
            assert!(ws.arena.drum.launch_phrase(&other, 2, fill));
            if in_fill {
                ws.advance_playback(2.);
                assert!(ws.arena.drum.phrase_fill_active());
                assert!(ws.arena.drum.matches_phrase(&other));
            } else {
                assert_eq!(ws.arena.drum.queued_phrase(), Some(2));
            }
            ws.arena.drum.keyboard(1, 96);
            ws.arena.drum.mouse_hold(2, 80);
            ws.arena.drum.midi(4, 111);
            assert!(ws.arena.drum.recall_ready());
            // No intervening tick: toggling twice must not hide a queued cut.
            ws.set_test_card(true);
            assert!(!ws.arena.drum.manual_active());
            assert!(!ws.arena.drum.recall_ready());
            assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Stopped);
            assert!(ws.arena.drum.matches_phrase(&original));
            assert!(ws.arena.drum.active_phrase().is_none());
            assert!(ws.arena.drum.queued_phrase().is_none());
            assert!(!ws.arena.drum.phrase_fill_active());
            ws.set_test_card(false);
            ws.arena.drum.keyboard(1, 0);
            ws.arena.drum.mouse_hold(2, 0);
            ws.advance_playback(2.);
            assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Stopped);
            assert!(ws.arena.drum.recall_phrase().is_none());
            assert!((0..crate::real_midi::DRUM_PADS.len()).all(|pad| !ws.arena.drum.pad_busy(pad)));
            assert!(ws.arena.drum.play_loop());
            assert!(ws.arena.drum.level(0) > 0.);
        }
    }

    #[test]
    fn test_card_clock_rejects_late_hits_but_keeps_clip_and_beat_running() {
        use crate::real_midi::DrumLoopMode;

        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let selected = ws.arena.selected_clip;
        let before = ws.arena.clip_playhead;
        ws.arena.bpm = 120.;
        ws.arena.beat_phase = 0.;
        ws.arena.drum.automatic(3, 127);
        assert!(ws.arena.drum.pad_busy(3));
        ws.set_test_card(true);
        assert!(!ws.arena.drum.pad_busy(3));
        // Even a late packet must not leave recording armed, keep a
        // strike held or permit recall after leaving the test card.
        ws.arena.drum.arm_loop();
        ws.arena.drum.keyboard(1, 112);
        assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Recording);
        ws.advance_playback(0.25);
        assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Stopped);
        assert!(!ws.arena.drum.manual_active());
        assert!(!ws.arena.drum.recall_ready());
        assert_eq!(ws.arena.beat_phase, 0.5);
        assert_ne!(ws.arena.clip_playhead, before);
        assert_eq!(ws.arena.selected_clip, selected);
        assert!(ws.arena.clip_playing);
        ws.arena.drum.automatic(4, 127);
        ws.advance_playback(0.001);
        assert!(!ws.arena.drum.pad_busy(4));
        ws.arena.drum.midi(5, 120);
        ws.set_test_card(false);
        assert!(!ws.arena.drum.pad_busy(5));
        assert!(ws.arena.drum.recall_phrase().is_none());
        assert!(!ws.arena.show_test_card);
    }

    #[test]
    fn resetting_the_composition_never_arms_a_controller_in_learn() {
        for learning in [false, true] {
            let mut ws = StudioWorkspace::new();
            ws.arena.show_midi_map = learning;
            ws.reset_composition().unwrap();
            assert_eq!(ws.arena.show_midi_map, learning);
            if learning {
                assert_eq!(ws.arena.browser_tab, ArenaBrowserTab::MidiMap);
            }
        }
    }

    #[test]
    fn clip_racks_follow_content_and_selections_not_old_projects() {
        let mut ws = StudioWorkspace::new();
        let fill = |ws: &mut StudioWorkspace| {
            ws.assign_slot_media(3, 7, "frame.png".into(), "frame".into(), "PNG".into(), (8, 8))
                .unwrap();
        };
        let arm = |ws: &mut StudioWorkspace| {
            ws.clip_matrix
                .slot_mut(3, 7)
                .unwrap()
                .clip_effects
                .push(crate::fx::new_slot(0).unwrap());
        };
        let count = |ws: &StudioWorkspace| ws.clip_matrix.slot(3, 7).unwrap().clip_effects.len();
        ws.clear_slot(3, 7).unwrap();
        arm(&mut ws);
        fill(&mut ws);
        assert_eq!(count(&ws), 1);
        assert_eq!(ws.arena.selected_layer, 3);
        assert_eq!(ws.arena.preview_shader, None);
        ws.assign_slot_shader(3, 7, 4, "Ink").unwrap();
        assert_eq!(count(&ws), 0);
        assert_eq!(ws.arena.preview_shader, Some(4));
        arm(&mut ws);
        fill(&mut ws);
        assert_eq!(count(&ws), 0);
        assert_eq!(ws.arena.preview_shader, None);
        ws.clear_slot(3, 7).unwrap();
        arm(&mut ws);
        ws.assign_slot_shader(3, 7, 4, "Ink").unwrap();
        assert_eq!(count(&ws), 1);
        ws.trigger_clip_live(3, 7).unwrap();
        ws.clear_slot(3, 7).unwrap();
        assert_eq!(count(&ws), 0);
        assert_eq!(ws.arena.selected_clip, None);
        assert_eq!(ws.arena.preview_shader, None);
        assert_eq!(ws.clip_matrix.active_slot_per_layer[3], None);
        arm(&mut ws);
        ws.clip_matrix.slot_mut(3, 7).unwrap().offline_path = Some("old.png".into());
        fill(&mut ws);
        assert_eq!(count(&ws), 0);
    }

    #[test]
    fn clip_matrix_supports_over_500_virtualized_slots() {
        let mut ws = StudioWorkspace::new();
        assert!(
            ws.clip_matrix.total_slots() >= 500,
            "expected >=500 clip slots, got {}",
            ws.clip_matrix.total_slots()
        );
        assert_eq!(ws.clip_matrix.total_slots(), 512);

        // Only the 26 built-in starter & FX samples are populated initially
        let populated = ws.clip_matrix.slots.iter().filter(|s| s.has_media).count();
        assert_eq!(populated, 26);

        // Virtualized viewport returns only requested visible columns
        let window = ws.clip_matrix.visible_window(10, 8);
        assert_eq!(window.len(), 8 * 8);

        let triggered = ws.clip_matrix.trigger_slot(2, 15).unwrap();
        assert_eq!(triggered, 2 * 64 + 15);
        assert_eq!(ws.clip_matrix.active_slot_per_layer[2], Some(triggered));
    }

    #[test]
    fn preflight_failure_blocks_on_air_transition() {
        let mut ws = StudioWorkspace::new();
        ws.preflight.edid_online = false;
        let err = ws.enter_on_air().unwrap_err();
        assert_eq!(err, StudioError::PreFlightFailed(vec!["edid_offline"]));
        assert_eq!(ws.mode, StudioMode::Authoring);
    }

    #[test]
    fn successful_on_air_transition_disarms_learning_until_explicitly_reopened() {
        let mut ws = StudioWorkspace::new();
        ws.arena.show_midi_map = true;
        ws.arena.midi_learn_armed = Some("master".into());
        ws.preflight.edid_online = false;
        assert!(ws.enter_on_air().is_err());
        assert!(ws.arena.show_midi_map);
        assert_eq!(ws.arena.midi_learn_armed.as_deref(), Some("master"));

        ws.preflight.edid_online = true;
        ws.enter_on_air().unwrap();
        assert!(!ws.arena.show_midi_map);
        assert_eq!(ws.arena.midi_learn_armed, None);
        ws.exit_on_air();
        assert!(!ws.arena.show_midi_map);
    }

    #[test]
    fn on_air_lock_blocks_structural_mutations_but_allows_live_triggers() {
        let mut ws = StudioWorkspace::new();

        // Authoring mode allows structural edits
        let added_node = ws
            .add_graph_node(GraphNodeKind::Compute, "LUT_3D", 400.0, 200.0)
            .unwrap();
        assert!(added_node >= 4);

        ws.enter_on_air().unwrap();
        assert_eq!(ws.mode, StudioMode::OnAir);
        assert!(ws.tally.on_air);
        assert!(ws.tally.structural_locked);
        assert!(ws.tally.exit_hotkey_inhibited);
        assert!(ws.verify_on_air_hit_targets());

        // Editor docks hidden during On-Air
        assert!(
            !ws.docks
                .iter()
                .find(|d| d.kind == DockPanelKind::WgslEditor)
                .unwrap()
                .visible
        );

        // Structural edits MUST fail with OnAirLocked
        assert_eq!(
            ws.add_graph_node(GraphNodeKind::Top, "Illegal", 0.0, 0.0)
                .unwrap_err(),
            StudioError::OnAirLocked {
                action: "add_graph_node"
            }
        );
        assert_eq!(
            ws.delete_graph_node(added_node).unwrap_err(),
            StudioError::OnAirLocked {
                action: "delete_graph_node"
            }
        );
        assert_eq!(
            ws.connect_graph_nodes(1, 2).unwrap_err(),
            StudioError::OnAirLocked {
                action: "connect_graph_nodes"
            }
        );
        assert_eq!(
            ws.update_wgsl_source("bad".into()).unwrap_err(),
            StudioError::OnAirLocked {
                action: "update_wgsl_source"
            }
        );
        assert_eq!(
            ws.add_clip_layer().unwrap_err(),
            StudioError::OnAirLocked {
                action: "add_clip_layer"
            }
        );
        assert_eq!(
            ws.add_output_slice(1920.0, 1080.0).unwrap_err(),
            StudioError::OnAirLocked {
                action: "add_output_slice"
            }
        );

        // Live performance controls remain active in On-Air
        assert!(ws.clip_matrix.trigger_slot(0, 3).is_ok());
        assert!(ws.clip_matrix.set_layer_opacity(0, 0.75).is_ok());
        assert_eq!(ws.clip_matrix.layer_opacity[0], 0.75);
    }

    #[test]
    fn on_air_hotfix_overlay_requires_explicit_confirmation() {
        let mut ws = StudioWorkspace::new();
        ws.enter_on_air().unwrap();

        // Direct slice nudge blocked without Hot-Fix Overlay confirmation
        assert_eq!(
            ws.nudge_slice_mapping(0, 2.0, -1.0).unwrap_err(),
            StudioError::HotFixNotConfirmed
        );

        // Opening overlay alone is not enough
        ws.open_hotfix_overlay();
        assert_eq!(
            ws.nudge_slice_mapping(0, 2.0, -1.0).unwrap_err(),
            StudioError::HotFixNotConfirmed
        );

        // Confirming allows bounded mapping micro-adjustment
        ws.confirm_hotfix_overlay();
        ws.nudge_slice_mapping(0, 2.5, -1.5).unwrap();
        assert_eq!(ws.slices[0].offset_x_px, 2.5);
        assert_eq!(ws.slices[0].offset_y_px, -1.5);
        assert_eq!(ws.hotfix.adjustments_applied, 1);

        // Exiting On-Air restores Authoring docks and clears locks
        ws.exit_on_air();
        assert_eq!(ws.mode, StudioMode::Authoring);
        assert!(!ws.tally.structural_locked);
        assert!(ws.add_clip_layer().is_ok());
    }

    #[test]
    fn scene_tally_changes_only_when_program_changes() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(2).unwrap();
        assert_eq!(ws.current_scene_column(), Some(2));
        ws.select_clip_for_preview(0, 1).unwrap();
        assert_eq!(ws.current_scene_column(), Some(2));
        ws.start_take_transition();
        for _ in 0..7 { ws.advance_playback(0.1); }
        assert_eq!(ws.current_scene_column(), None);
        ws.trigger_arena_column(2).unwrap();
        assert_eq!(ws.current_scene_column(), Some(2));
        ws.eject_arena_layer(3);
        assert_eq!(ws.current_scene_column(), None);
    }

    #[test]
    fn arena_column_trigger_crossfader_and_bpm_controls_work() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(2).unwrap();
        assert_eq!(ws.arena.active_column, Some(2));
        for layer in STAGE_LAYERS {
            assert!(ws.clip_matrix.active_slot_per_layer[usize::from(layer)].is_some());
        }
        assert_eq!(ws.clip_matrix.active_slot_per_layer[2], None);

        ws.set_layer_bus(0, CrossfaderBus::A);
        assert_eq!(ws.arena.layer_strips[0].bus, CrossfaderBus::None);
        ws.set_layer_bus(0, CrossfaderBus::B);
        assert_eq!(ws.arena.layer_strips[0].bus, CrossfaderBus::B);

        ws.cycle_layer_blend(0);
        assert_eq!(ws.arena.layer_strips[0].blend, BlendMode::Add);

        ws.adjust_bpm(4.0);
        assert!((ws.arena.bpm - 132.0).abs() < 0.01);
        ws.scale_bpm(0.5);
        assert!((ws.arena.bpm - 66.0).abs() < 0.01);

        ws.eject_all_arena_layers();
        assert_eq!(ws.arena.active_column, None);
        for layer in STAGE_LAYERS {
            assert_eq!(ws.clip_matrix.active_slot_per_layer[usize::from(layer)], None);
        }
        assert_eq!(ws.clip_matrix.active_slot_per_layer[2], None);
    }

    #[test]
    fn new_decks_only_expose_append_only_absolute_slots() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let generation = ws.arena.project_generation;
        let selected = ws.arena.selected_clip;
        assert_eq!(ws.stage_columns(), STAGE_COLUMNS);
        assert!(ws.assign_slot_shader(0, 20, 2, "Hidden").is_err());
        assert!(ws.select_clip_for_preview(0, 20).is_err());
        for i in 2..MAX_DECKS {
            assert_eq!(ws.add_deck().unwrap(), i);
        }
        assert!(ws.add_deck().is_err());
        assert_eq!(ws.arena.project_generation, generation);
        assert_eq!(ws.arena.selected_clip, selected);
        assert_eq!(ws.arena.active_deck, 0);
        ws.select_deck(5);
        ws.select_deck(6);
        assert_eq!(ws.deck_start(), 50);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        ws.assign_slot_shader(1, 59, 2, "Finale").unwrap();
        assert_eq!(ws.trigger_clip_live(1, 59).unwrap(), 64 + 59);
        ws.trigger_arena_column(59).unwrap();
        assert!(ws.assign_slot_shader(1, 60, 2, "No").is_err());
        assert!(ws.trigger_arena_column(60).is_err());
        assert_eq!(ws.arena.active_column, Some(59));
    }

    #[test]
    fn deck_custom_metadata_is_atomic_and_restores_imported_name() {
        let mut ws = StudioWorkspace::new();
        ws.arena.imported_names[1] = Some("Imported".into());
        ws.set_deck_metadata(1, Some("海边"), Some(3)).unwrap();
        assert!(ws.set_deck_metadata(2, None, None).is_err());
        assert!(ws.set_deck_metadata(1, Some("bad\nname"), None).is_err());
        assert!(ws.set_deck_metadata(1, Some("OK"), Some(8)).is_err());
        assert_eq!(ws.deck_name(1), Some("海边"));
        assert_eq!(ws.deck_color(1), Some(3));
        ws.set_deck_metadata(1, None, None).unwrap();
        assert_eq!(ws.deck_name(1), Some("Imported"));
        assert_eq!(ws.deck_custom_name(1), None);
        ws.arena.take_active = true;
        assert!(ws.add_deck().is_err());
        ws.arena.take_active = false;
        ws.tally.structural_locked = true;
        assert!(ws.set_deck_metadata(1, Some("Locked"), None).is_err());
        assert_eq!(ws.deck_name(1), Some("Imported"));
    }

    #[test]
    fn deck_switch_and_blank_pads_do_not_clear_the_live_output() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        ws.select_deck(1);
        assert_eq!(ws.deck_start(), 10);
        assert!(ws.trigger_arena_column(10).is_err());
        assert!(ws.trigger_clip_live(0, 10).is_err());
        assert!(ws.trigger_clip_live(2, 0).is_err());
        assert_eq!(live, ws.clip_matrix.active_slot_per_layer);
        assert!(ws.set_track_role(4, TrackRole::Material).is_err());
        ws.eject_arena_layer(4);
        ws.set_track_role(4, TrackRole::Material).unwrap();
        ws.assign_slot_shader(4, 10, 11, "Ribbon").unwrap();
        ws.arena.column_names[10] = Some("Glacier".into());
        ws.trigger_arena_column(10).unwrap();
        assert_eq!(ws.arena.active_column, Some(10));
        assert_eq!(&ws.clip_matrix.active_slot_per_layer[..4], &[None; 4]);
        assert_eq!(ws.clip_matrix.active_slot_per_layer[4], Some(4 * 64 + 10));
        ws.select_deck(0);
        assert_eq!(ws.arena.active_column, Some(10));
        ws.clear_slot(4, 10).unwrap();
        assert!(ws.arena.column_names[10].is_none());
    }

    #[test]
    fn output_preset_and_take_duration_are_fixed_during_each_transition() {
        let mut ws = StudioWorkspace::new();
        assert_eq!(ws.arena.program_size(), [768,432]);
        assert!(ws.set_program_size([2500, 600]));
        for invalid in [[0, 0], [8192, 1081], [63, 2048], [u32::MAX, u32::MAX]] {
            assert!(!ws.set_program_size(invalid));
            assert_eq!(ws.arena.program_size(), [2500, 600]);
        }
        assert!(ws.set_program_size([1080, 1920]));
        assert!(ws.set_program_size([1920, 1080]));
        ws.arena.freeze_hold = true;
        assert!(!ws.set_program_size(PROGRAM_SIZES[1]));
        ws.arena.freeze_hold = false;
        ws.trigger_clip_live(1, 0).unwrap();
        ws.select_clip_for_preview(1, 1).unwrap();
        ws.arena.layer_strips[1].auto_transition_sec = 2.;
        ws.start_take_transition();
        ws.arena.layer_strips[1].auto_transition_sec = 0.;
        ws.advance_playback(0.5);
        assert_eq!(ws.arena.take_mix, 0.25);
        assert_eq!(ws.arena.take_seconds(), 2.);
        assert!(!ws.set_program_size(PROGRAM_SIZES[3]));
        ws.advance_playback(1.5);
        assert!(ws.clip_matrix.slot(1,1).unwrap().active);
        ws.select_clip_for_preview(1, 0).unwrap();
        ws.seek_selected_clip(0.72);
        ws.start_take_transition();
        assert!(!ws.arena.take_active);
        assert!(ws.clip_matrix.slot(1,0).unwrap().active);
        assert_eq!(ws.arena.clip_playhead, 0.72);
        ws.mode = StudioMode::OnAir;
        assert!(!ws.set_program_size(PROGRAM_SIZES[0]));
        assert_eq!(ws.arena.program_size(), [1920,1080]);
    }

    #[test]
    fn cues_never_jump_outside_the_active_slice_or_move_on_rejection() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0,0).unwrap();
        ws.arena.clip_cues = [Some(0.), None, None, None, None, None];
        assert!(ws.set_clip_trim(0.2, 0.8));
        ws.seek_selected_clip(0.4);
        assert!(ws.use_clip_cue(2));
        assert!(ws.toggle_clip_slice(1));
        let head = ws.arena.clip_playhead;
        for index in [0,2,6] {
            assert!(!ws.use_clip_cue(index));
            assert_eq!(ws.arena.clip_playhead,head);
        }
        ws.toggle_clip_slice(1);
        assert!(ws.use_clip_cue(2));
        assert_eq!(ws.arena.clip_playhead,0.4);
        ws.select_clip_for_preview(0,19).unwrap();
        assert!(!ws.use_clip_cue(0));
    }

    #[test]
    fn newer_go_and_selection_changes_cannot_be_overwritten_by_a_pending_take() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.start_take_transition();
        ws.advance_playback(0.2);
        assert!(ws.arena.take_active);
        assert!(ws.trigger_arena_column(19).is_err());
        assert!(ws.arena.take_active, "inert triggers do not interrupt an active take");
        ws.trigger_arena_column(2).unwrap();
        ws.advance_playback(0.4);
        assert!(!ws.arena.take_active && ws.arena.take_target.is_none());
        assert!(ws.clip_matrix.slot(0, 2).unwrap().active);
        ws.start_take_transition();
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.advance_playback(0.6);
        assert!(ws.clip_matrix.slot(0, 2).unwrap().active);
        ws.start_take_transition();
        ws.advance_playback(0.5);
        assert!(ws.clip_matrix.slot(0, 0).unwrap().active);
        ws.arena.freeze_hold = true;
        ws.start_take_transition();
        assert!(!ws.arena.take_active);
    }

    #[test]
    fn solo_follows_visual_roles_but_never_moves_between_audio_fx_and_pictures() {
        let mut ws = StudioWorkspace::new();
        assert!(!ws.solo_allows(2));
        assert!(!ws.solo_allows(u16::MAX));
        ws.arena.layer_strips[2].solo = true; // off-stage legacy row
        assert!(STAGE_LAYERS.iter().all(|&layer| ws.solo_allows(layer)));

        ws.arena.layer_strips[4].solo = true;
        ws.trigger_clip_live(4, 1).unwrap();
        assert!(ws.set_track_role(4, TrackRole::Material).is_err());
        assert!(ws.arena.layer_strips[4].solo);
        ws.eject_arena_layer(4);
        ws.set_track_role(4, TrackRole::Material).unwrap();
        assert!(!ws.arena.layer_strips[4].solo);
        assert!(ws.solo_allows(0));

        ws.arena.layer_strips[4].solo = true;
        ws.set_track_role(4, TrackRole::Overlay).unwrap();
        assert!(!ws.solo_allows(0));
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        assert!(!ws.arena.layer_strips[4].solo);
        assert!(ws.solo_allows(0));
        ws.arena.layer_strips[4].solo = true; // saved audio solo
        ws.set_track_role(4, TrackRole::Effect).unwrap();
        assert!(!ws.arena.layer_strips[4].solo);
    }

    #[test]
    fn typed_tracks_keep_incompatible_material_safe_and_restore_when_role_returns() {
        let mut ws = StudioWorkspace::new();
        assert_eq!(ws.track_role(0), Some(TrackRole::Material));
        assert_eq!(ws.track_role(4), Some(TrackRole::Effect));
        assert!(ws.slot_role_compatible(4, 0), "starter FX lives on the FX lane");

        ws.assign_slot_shader(0, 8, 2, "Glitch").unwrap();
        assert!(ws.slot_role_compatible(0, 8));
        ws.set_track_role(0, TrackRole::Effect).unwrap();
        assert!(!ws.slot_role_compatible(0, 8));
        assert!(ws.trigger_clip_live(0, 8).is_err());
        assert!(ws.clip_matrix.slot(0, 8).unwrap().has_media,
            "role change must not delete material or mutate the source pad");

        ws.set_track_role(0, TrackRole::Material).unwrap();
        assert!(ws.slot_role_compatible(0, 8));
        assert!(ws.trigger_clip_live(0, 8).is_ok());

        ws.enter_on_air().unwrap();
        assert!(ws.set_track_role(0, TrackRole::Overlay).is_err());
    }

    #[test]
    fn role_rejects_wrong_media_assignment_without_replacing_existing_content() {
        let mut ws = StudioWorkspace::new();
        let before = ws.clip_matrix.slot(4, 0).unwrap().clone();
        assert!(ws.assign_slot_media(4, 0, "ignored.mov".into(), "wrong lane".into(), "H264".into(), (1, 1)).is_err());
        assert_eq!(ws.clip_matrix.slot(4, 0).unwrap(), &before);
        assert!(ws.assign_slot_media(0, 9, "visual.mov".into(), "visual".into(), "H264".into(), (640, 360)).is_ok());
    }

    #[test]
    fn scene_preflight_rejects_fx_only_missing_or_incomplete_tracks_atomically() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(0, TrackRole::Effect).unwrap();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(1, 1).unwrap();
        ws.start_take_transition();
        let fx = ws.clip_matrix.slots.iter().find_map(|s| s.effect_clip).unwrap();
        let slot = ws.clip_matrix.slot_mut(0, 18).unwrap();
        slot.has_media = true;
        slot.shader_kind = Some(0);
        slot.effect_clip = Some(fx);
        let before = ws.clip_matrix.active_slot_per_layer.clone();
        assert!(ws.trigger_arena_column(18).is_err());
        let slot = ws.clip_matrix.slot_mut(1, 18).unwrap();
        slot.has_media = true;
        slot.shader_kind = Some(1);
        assert!(ws.is_launchable_column(18));
        ws.clip_matrix.slot_mut(3, 18).unwrap().offline_path = Some("missing.mov".to_owned());
        assert!(ws.trigger_arena_column(18).is_err());
        assert!(ws.arena.take_active);
        assert_eq!(ws.arena.active_column, Some(0));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, before);
        ws.clip_matrix.slot_mut(3, 18).unwrap().offline_path = None;
        ws.clip_matrix.active_slot_per_layer.truncate(4);
        assert!(ws.trigger_arena_column(18).is_err());
        assert_eq!(ws.clip_matrix.active_slot_per_layer, before[..4]);
        assert!(ws.trigger_clip_live(0, 18).is_ok(), "single FX pad remains playable");
    }

    #[test]
    fn file_launch_and_clocks_are_per_slot_and_take_promotes_without_seeking() {
        let mut ws = StudioWorkspace::new();
        let a = (0, 9);
        let b = (1, 9);
        for (key, speed, start) in [(a, 2., 0.25), (b, 0.5, 0.1)] {
            ws.assign_slot_media(key.0, key.1, "fixture.mp4".into(), "clip".into(), "AVC".into(), (1, 1)).unwrap();
            ws.arena.clip_play_mode = ClipPlayMode::OneShot;
            ws.arena.clip_in_norm = start;
            ws.arena.clip_out_norm = 0.75;
            ws.arena.clip_speed = speed;
            ws.arena.clip_playing = false;
            ws.seek_selected_clip(0.65);
        }
        ws.trigger_arena_column(9).unwrap();
        let first_a = ws.clip_transport(a).unwrap();
        let first_b = ws.clip_transport(b).unwrap();
        assert_eq!((first_a.head, first_b.head), (0.25, 0.1));
        assert!(first_a.playing && first_b.playing);
        ws.advance_playback(1.);
        assert_eq!(ws.arena.clip_playhead, 0.1, "opening decoder must not consume playback");
        ws.advance_file_clock(a, first_a.generation, 1., 4., false);
        ws.advance_file_clock(b, first_b.generation, 1., 4., false);
        let ended = ws.clip_transport(a).unwrap();
        assert_eq!(ended.head, 0.75);
        assert!(!ended.playing);
        assert!((ws.arena.clip_playhead - 0.225).abs() < 1e-5);
        ws.trigger_clip_live(a.0, a.1).unwrap();
        ws.advance_file_clock(a, first_a.generation, 3., 4., false);
        assert_eq!(ws.arena.clip_playhead, 0.25, "obsolete clock was discarded");
        assert_eq!(ws.arena.clip_speed, 2.);
        assert!(ws.arena.clip_playing);
        assert_eq!(ws.clip_transport(b).unwrap().generation, first_b.generation);
        ws.seek_selected_clip(f32::NAN);
        assert_eq!(ws.arena.clip_playhead, 0.25);
        ws.seek_selected_clip(0.4);
        let cue = ws.clip_transport(a).unwrap();
        ws.start_take_transition();
        ws.advance_playback(0.6);
        assert_eq!(ws.clip_transport(a).unwrap(), cue);
        ws.select_deck(1);
        ws.select_clip_for_preview(a.0, a.1).unwrap();
        assert_eq!(ws.arena.clip_playhead, 0.4);
        ws.assign_slot_media(a.0, a.1, "other.mp4".into(), "clip".into(), "AVC".into(), (1, 1)).unwrap();
        assert_eq!(ws.arena.clip_playhead, 0.);
        assert_eq!(ws.arena.clip_speed, 1.);
        assert_eq!(ws.arena.clip_play_mode, ClipPlayMode::Loop);
        assert_ne!(ws.clip_transport(a).unwrap().generation, cue.generation);
    }

    #[test]
    fn live_generators_keep_independent_time_while_previewing_files_or_changing_decks() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.clip_speed = 2.;
        ws.trigger_clip_live(1, 0).unwrap();
        ws.arena.clip_speed = 0.5;
        ws.set_clip_reverse(true);
        ws.set_clip_play_mode(ClipPlayMode::OneShot);
        ws.trigger_clip_live(1, 0).unwrap();
        ws.advance_playback(1.);
        assert_eq!(ws.clip_transport((0, 0)).unwrap().head, 0.5);
        assert_eq!(ws.arena.clip_playhead, 0.875, "selected live pad stepped only once");
        ws.assign_slot_media(1, 8, "fixture.mp4".into(), "file".into(), "AVC".into(), (1, 1)).unwrap();
        ws.advance_playback(0.5);
        assert_eq!(ws.clip_transport((0, 0)).unwrap().head, 0.75);
        assert_eq!(ws.clip_transport((1, 0)).unwrap().head, 0.8125);
        assert_eq!(ws.arena.clip_playhead, 0., "a file waits for the scheduler");
        ws.select_deck(1);
        ws.advance_playback(0.5);
        assert_eq!(ws.clip_transport((0, 0)).unwrap().head, 0.);
        assert_eq!(ws.clip_transport((1, 0)).unwrap().head, 0.75);
        ws.select_clip_for_preview(1, 0).unwrap();
        assert_eq!(ws.arena.clip_playhead, 0.75);
        ws.advance_playback(6.);
        assert!(!ws.arena.clip_playing && ws.arena.clip_reverse);
        assert_eq!(ws.arena.clip_playhead, 0.);
    }

    #[test]
    fn procedural_reverse_respects_range_and_forward_only_files_reject_it() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_out_norm = 0.75;
        ws.arena.clip_duration_sec = 4.;
        assert!(ws.set_clip_reverse(true));
        ws.trigger_clip_live(0, 0).unwrap();
        assert_eq!(ws.arena.clip_playhead, 0.75);
        ws.advance_playback(2.5);
        assert_eq!(ws.arena.clip_playhead, 0.625);
        assert!(ws.set_clip_play_mode(ClipPlayMode::OneShot));
        ws.trigger_arena_column(0).unwrap();
        assert_eq!(ws.arena.clip_playhead, 0.75);
        ws.advance_playback(2.5);
        assert_eq!(ws.arena.clip_playhead, 0.25);
        assert!(!ws.arena.clip_playing);

        ws.assign_slot_media(0, 1, "clip.mov".into(), "file".into(), "h264".into(), (1, 1)).unwrap();
        assert!(!ws.set_clip_reverse(true));
        assert!(!ws.set_clip_play_mode(ClipPlayMode::Bounce));
        assert_eq!(ws.arena.clip_play_mode, ClipPlayMode::Loop);
        assert!(!ws.arena.clip_reverse);
        ws.arena.clip_reverse = true;
        ws.arena.clip_play_mode = ClipPlayMode::Bounce;
        ws.trigger_clip_live(0, 1).unwrap();
        assert_eq!(ws.arena.clip_play_mode, ClipPlayMode::Loop);
        assert!(!ws.arena.clip_reverse);
        ws.select_clip_for_preview(0, 0).unwrap();
        assert!(ws.arena.clip_reverse);
        assert!(ws.set_clip_reverse(false));
        ws.trigger_clip_live(0, 0).unwrap();
        ws.advance_playback(2.5);
        assert_eq!(ws.arena.clip_playhead, 0.75);
        assert!(!ws.arena.clip_playing);
    }

    #[test]
    fn edited_ranges_and_replaying_a_completed_clip_follow_the_same_transport() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        assert!(ws.set_clip_trim(0.2, 0.4));
        assert_eq!(ws.arena.clip_playhead, 0.2);
        assert!(ws.toggle_clip_slice(4));
        assert_eq!(ws.arena.clip_range(), (0.2, 0.4));
        assert!(ws.toggle_clip_slice(1));
        assert_eq!(ws.arena.clip_range(), (0.2, 0.2 + 0.0625));
        assert!(!ws.toggle_clip_slice(5));
        assert!(!ws.set_clip_trim(0.38, 0.4));
        assert!(!ws.set_clip_trim(f32::NAN, 1.));
        assert!(ws.set_clip_trim(0.25, 0.5));
        assert!(ws.arena.beat_loopr.is_none());
        ws.seek_selected_clip(1.);
        assert_eq!(ws.arena.clip_playhead, 0.5);
        ws.set_clip_play_mode(ClipPlayMode::OneShot);
        ws.advance_playback(0.1);
        assert!(!ws.arena.clip_playing);
        ws.play_selected(true);
        assert!(ws.arena.clip_playing);
        assert_eq!(ws.arena.clip_playhead, 0.25);
        ws.set_clip_reverse(true);
        ws.play_selected(true);
        assert_eq!(ws.arena.clip_playhead, 0.5);
        ws.set_clip_play_mode(ClipPlayMode::Pause);
        assert!(!ws.arena.clip_playing);
        ws.play_selected(true);
        assert_eq!(ws.arena.clip_play_mode, ClipPlayMode::Loop);
        ws.trigger_clip_live(0, 1).unwrap();
        assert_eq!(ws.arena.clip_range(), (0., 1.));
        ws.select_clip_for_preview(0, 0).unwrap();
        assert_eq!(ws.arena.clip_range(), (0.25, 0.5));
        ws.assign_slot_media(0, 0, "fixture.mp4".into(), "video".into(), "H264".into(), (1, 1)).unwrap();
        ws.set_clip_trim(0.4, 0.45);
        let first = ws.clip_transport((0, 0)).unwrap();
        ws.set_clip_play_mode(ClipPlayMode::OneShot);
        ws.advance_file_clock((0,0), first.generation, 1., 3., false);
        assert!(!ws.arena.clip_playing);
        ws.play_selected(true);
        assert_eq!(ws.arena.clip_playhead, 0.4);
        assert_ne!(ws.clip_transport((0,0)).unwrap().generation, first.generation);
        ws.mode = StudioMode::OnAir;
        assert!(!ws.set_clip_trim(0.,1.));
    }

    #[test]
    fn file_loop_wrap_preserves_generation_and_excess_time() {
        let mut ws = StudioWorkspace::new();
        let key = (0, 9);
        ws.assign_slot_media(key.0, key.1, "clip.mov".into(), "file".into(), "h264".into(), (1, 1)).unwrap();
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_out_norm = 0.5;
        ws.trigger_clip_live(key.0, key.1).unwrap();
        let first = ws.clip_transport(key).unwrap();
        ws.advance_file_clock(key, first.generation, 2.25, 4., false);
        let second = ws.clip_transport(key).unwrap();
        assert_eq!(first.generation, second.generation);
        assert_ne!(first.wraps, second.wraps);
        assert_eq!(second.head, 0.3125);
        ws.seek_selected_clip(0.4);
        assert_ne!(first.generation, ws.clip_transport(key).unwrap().generation);
    }

    #[test]
    fn column_go_restarts_selected_one_shot_and_smpte_ignores_ui_rate() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.clip_play_mode = ClipPlayMode::OneShot;
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_playhead = 1.;
        ws.arena.clip_playing = false;
        ws.trigger_arena_column(2).unwrap();
        assert!(!ws.arena.clip_playing);
        ws.trigger_arena_column(1).unwrap();
        assert!(ws.arena.clip_playing);
        assert_eq!(ws.arena.clip_playhead, 0.25);
        let initial = ws.arena.pro_link.smpte_frames_total;
        for dt in [0., -1., f32::NAN, f32::INFINITY] {
            ws.advance_playback(dt);
        }
        assert_eq!(ws.arena.pro_link.smpte_frames_total, initial);
        for _ in 0..144 {
            ws.advance_playback(1. / 144.);
        }
        assert_eq!(ws.arena.pro_link.smpte_frames_total, initial + 30);
    }

    #[test]
    fn preview_selection_does_not_interrupt_live_program_and_playback_modes_differ() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        assert_eq!(ws.clip_matrix.active_slot_per_layer[0], Some(0));

        // Selecting clip (2, 2) for preview MUST NOT alter active Program on layer 2
        ws.select_clip_for_preview(2, 2).unwrap();
        assert_eq!(ws.clip_matrix.active_slot_per_layer[2], None);
        assert_eq!(ws.arena.selected_clip, Some((2, 2)));
        assert_eq!(ws.arena.preview_shader, Some(3));

        // Bounce reverses at range_out
        ws.arena.clip_play_mode = ClipPlayMode::Bounce;
        ws.arena.clip_playhead = 0.95;
        ws.arena.clip_reverse = false;
        ws.advance_playback(0.5);
        assert!(ws.arena.clip_reverse);

        // Explicitly return to forward after Bounce reversed the direction.
        assert!(ws.set_clip_reverse(false));
        ws.arena.clip_play_mode = ClipPlayMode::OneShot;
        ws.arena.clip_playing = true;
        ws.arena.clip_playhead = 0.96;
        ws.advance_playback(0.5);
        assert!(!ws.arena.clip_playing);

        // Pause holds playhead steady
        ws.arena.clip_play_mode = ClipPlayMode::Pause;
        ws.arena.clip_playhead = 0.33;
        ws.advance_playback(1.0);
        assert!((ws.arena.clip_playhead - 0.33).abs() < 1e-6);

        // Assign & clear empty slot
        ws.assign_slot_shader(0, 6, 2, "Custom Glitch").unwrap();
        assert!(ws.clip_matrix.slot(0, 6).unwrap().has_media);
        ws.toggle_slot_persistent(0, 6).unwrap();
        assert!(ws.clip_matrix.slot(0, 6).unwrap().persistent);
        ws.clear_slot(0, 6).unwrap();
        assert!(!ws.clip_matrix.slot(0, 6).unwrap().has_media);

        // Effects toggle
        let initial_bypassed = ws
            .arena
            .effects_stack
            .iter()
            .find(|f| f.kind_id == 0)
            .unwrap()
            .bypassed;
        ws.toggle_or_add_effect(0, "Chroma Grade", "Sat");
        let after_bypassed = ws
            .arena
            .effects_stack
            .iter()
            .find(|f| f.kind_id == 0)
            .unwrap()
            .bypassed;
        assert_ne!(after_bypassed, initial_bypassed);
    }
}
