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

/// Minimum interactive hit target dimension in On-Air live show mode (logical px).
pub const ON_AIR_MIN_HIT_TARGET_PX: f32 = 48.0;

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

/// Built-in Effect Clip variants on Layer 5 (`L5 全局特效`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectClipKind {
    Kaleidoscope = 0,
    MirrorX = 1,
    RgbGlitch = 2,
    BeatStrobe = 3,
    BloomSurge = 4,
}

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
    /// Built-in WGSL shader id (`0..=11`) when populated with a procedural generator.
    pub shader_kind: Option<u8>,
    /// Non-None when this slot acts as a Layer-5 Effect Clip.
    pub effect_clip: Option<EffectClipKind>,
    /// Local filesystem media path when loaded from `LocalFileBrowser` / `LocalMediaPlayer`.
    pub media_path: Option<String>,
    /// Decoded media codec tag (e.g. `"PNG"`, `"GIF"`, `"HAP1"`, `"H264"`).
    pub media_codec: Option<String>,
    /// Decoded media dimensions `(width, height)`.
    pub media_dims: Option<(u32, u32)>,
}

/// Virtualized Clip Matrix backing 500+ slots without instantiating off-screen UI elements.
#[derive(Debug, Clone)]
pub struct ClipMatrixModel {
    pub layers: u16,
    pub columns: u16,
    pub slots: Vec<ClipSlot>,
    pub active_slot_per_layer: Vec<Option<u32>>,
    pub layer_opacity: Vec<f32>,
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
                    media_path: None,
                    media_codec: None,
                    media_dims: None,
                });
            }
        }
        Self {
            layers,
            columns,
            slots,
            active_slot_per_layer: vec![None; usize::from(layers)],
            layer_opacity: vec![1.0; usize::from(layers)],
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

    /// Triggers a clip slot (permitted in both Authoring and On-Air modes).
    pub fn trigger_slot(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        if layer >= self.layers || column >= self.columns {
            return Err(StudioError::OutOfBounds("clip_slot"));
        }
        let idx = usize::from(layer) * usize::from(self.columns) + usize::from(column);
        if let Some(prev_id) = self.active_slot_per_layer[usize::from(layer)] {
            if let Some(prev) = self.slots.get_mut(prev_id as usize) {
                prev.active = false;
            }
        }
        let slot = &mut self.slots[idx];
        slot.active = true;
        let id = slot.id;
        self.active_slot_per_layer[usize::from(layer)] = Some(id);
        Ok(id)
    }

    /// Sets layer master opacity clamped to `[0.0, 1.0]` (permitted in On-Air).
    pub fn set_layer_opacity(&mut self, layer: u16, opacity: f32) -> Result<(), StudioError> {
        let entry = self
            .layer_opacity
            .get_mut(usize::from(layer))
            .ok_or(StudioError::OutOfBounds("layer"))?;
        *entry = opacity.clamp(0.0, 1.0);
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
    NodeGraph,
}

/// Bottom-right Browser dock tabs (`Files` | `Effects` | `Sources` | `MIDI Map` | `Advanced Output`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaBrowserTab {
    Files,
    Effects,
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

/// Clip Trigger Style (`Normal` vs `Piano` momentary).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TriggerStyle {
    #[default]
    Normal,
    Piano,
}

/// Beat Snap quantization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BeatSnapMode {
    #[default]
    OneBeat,
    OneBar,
}

/// Autopilot progression mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AutopilotMode {
    #[default]
    Off,
    Next,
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
}

impl Default for ProDjLinkBoothState {
    fn default() -> Self {
        Self {
            active_protocol: ShowSyncProtocol::ProDjLink,
            lock_to_master_bpm: true,
            auto_trigger_on_track: true,
            decks: [
                DjDeckStatus {
                    deck_id: 1,
                    player_name: "CDJ-1",
                    track_title: "SOLARIS (Club Mix)",
                    artist: "Sub-Zero Protocol",
                    key_camelot: "8A",
                    bpm: 128.00,
                    pitch_pct: 0.0,
                    on_air: true,
                    is_master: true,
                    sync_locked: true,
                    playing: true,
                    fader_level: 1.0,
                    playhead_norm: 0.62,
                    elapsed_sec: 161.0,
                    remaining_sec: 79.0,
                    bar_num: 62,
                    beat_in_bar: 3,
                    drop_bars_countdown: -2,
                    hot_cues: [0.12, 0.34, 0.58, 0.78],
                },
                DjDeckStatus {
                    deck_id: 2,
                    player_name: "CDJ-2",
                    track_title: "NEON MONOLITH (VIP)",
                    artist: "Kinetix",
                    key_camelot: "8A",
                    bpm: 128.00,
                    pitch_pct: 0.4,
                    on_air: false,
                    is_master: false,
                    sync_locked: true,
                    playing: false,
                    fader_level: 0.0,
                    playhead_norm: 0.14,
                    elapsed_sec: 16.0,
                    remaining_sec: 242.0,
                    bar_num: 8,
                    beat_in_bar: 1,
                    drop_bars_countdown: 16,
                    hot_cues: [0.05, 0.25, 0.50, 0.75],
                },
                DjDeckStatus {
                    deck_id: 3,
                    player_name: "CDJ-3",
                    track_title: "USB-A STANDBY",
                    artist: "Ready",
                    key_camelot: "7A",
                    bpm: 128.00,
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
                },
                DjDeckStatus {
                    deck_id: 4,
                    player_name: "CDJ-4",
                    track_title: "LINKED · 128.0",
                    artist: "Stage Deck",
                    key_camelot: "9A",
                    bpm: 128.00,
                    pitch_pct: 0.0,
                    on_air: false,
                    is_master: false,
                    sync_locked: true,
                    playing: false,
                    fader_level: 0.0,
                    playhead_norm: 0.0,
                    elapsed_sec: 0.0,
                    remaining_sec: 0.0,
                    bar_num: 1,
                    beat_in_bar: 1,
                    drop_bars_countdown: 0,
                    hot_cues: [0.0; 4],
                },
            ],
            link_peers: 3,
            link_quantum: 4,
            smpte_fps: 30.0,
            smpte_frames_total: 134_898, // 01:14:56:18 @ 30fps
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendMode {
    Alpha,
    Add,
    Screen,
    FiftyAdd,
    Multiply,
    LumaKey,
}

impl BlendMode {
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
    pub param_value: f32,
    pub param_summary: &'static str,
    pub mod_source: ModSource,
}

/// Resolume Arena workstation state layered cleanly over `StudioWorkspace`.
#[derive(Debug, Clone)]
pub struct ArenaDeckState {
    pub active_deck: usize,
    pub decks: Vec<&'static str>,
    pub active_column: Option<u16>,
    pub selected_layer: usize,
    pub selected_clip: Option<(u16, u16)>,
    pub preview_shader: Option<u8>,
    pub bpm: f32,
    pub beat_phase: f32,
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
    pub layer_strips: [ArenaLayerState; 5],
    pub knobs: [MidiKnobState; 8],
    pub piano_flash: PianoFlashState,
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
    pub clip_in_norm: f32,
    pub clip_out_norm: f32,
    pub clip_reverse: bool,
    pub beat_loopr: Option<u8>,
    pub clip_cues: [Option<f32>; 6],
    pub active_cue: u8,
    pub trigger_style: TriggerStyle,
    pub beat_snap: BeatSnapMode,
    pub autopilot: AutopilotMode,
    pub preview_playing: bool,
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
    pub comp_width: u32,
    pub comp_height: u32,
    pub clip_fit_mode: u8,
    pub clip_opacity: f32,
    pub clip_scale: f32,
    pub clip_pos_x: f32,
    pub clip_pos_y: f32,
    pub clip_rot_deg: f32,
    pub clip_timeline_mode: u8,
}

impl Default for ArenaDeckState {
    fn default() -> Self {
        Self {
            active_deck: 0,
            decks: vec!["Deck 1", "Deck 2"],
            active_column: Some(0),
            selected_layer: 0,
            selected_clip: Some((0, 0)),
            preview_shader: Some(7), // LiquidChrome
            bpm: 128.00,
            beat_phase: 0.25,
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
                    mod_rotation: ModSource::Lfo,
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
                MidiKnobState { index: 6, cc_label: "CC54", value: 0.50, default_value: 0.50, mod_source: ModSource::Lfo },
                MidiKnobState { index: 7, cc_label: "CC55", value: 0.24, default_value: 0.20, mod_source: ModSource::None },
            ],
            piano_flash: PianoFlashState::default(),
            pro_link: ProDjLinkBoothState::default(),
            midi_mappings: vec![
                MidiMappingEntry { target: "L1..L4 不透明度", binding: "CH1 CC01..04".into(), mode: "拾取 Pickup", range: "0–100%" },
                MidiMappingEntry { target: "总输出 Master M", binding: "CH1 CC14".into(), mode: "拾取 Pickup", range: "0–100%" },
                MidiMappingEntry { target: "A/B 交叉推子", binding: "CH1 CC15".into(), mode: "绝对值 Abs", range: "A–B" },
                MidiMappingEntry { target: "D1..D8 效果旋钮", binding: "CH1 CC48..55".into(), mode: "相对值 Rel", range: "0–100%" },
                MidiMappingEntry { target: "矩阵 4×8 触发", binding: "CH1 N00..31".into(), mode: "常规 Normal", range: "LED 反馈" },
                MidiMappingEntry { target: "白闪 / 频闪垫", binding: "CH1 N82..85".into(), mode: "点按 Piano", range: "瞬时" },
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
            clip_in_norm: 0.0,
            clip_out_norm: 1.0,
            clip_reverse: false,
            beat_loopr: None,
            clip_cues: [Some(0.0), Some(0.25), Some(0.5), None, None, None],
            active_cue: 1,
            trigger_style: TriggerStyle::Normal,
            beat_snap: BeatSnapMode::OneBeat,
            autopilot: AutopilotMode::Off,
            preview_playing: true,
            effects_stack: vec![
                ArenaEffectSlot {
                    kind_id: 1,
                    name: "RGB Shift",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.65,
                    param_value: 2.2,
                    param_summary: "2.2 px",
                    mod_source: ModSource::Fft,
                },
                ArenaEffectSlot {
                    kind_id: 0,
                    name: "Chroma Grade",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.88,
                    param_value: 1.18,
                    param_summary: "Sat 1.18",
                    mod_source: ModSource::None,
                },
                ArenaEffectSlot {
                    kind_id: 4,
                    name: "Stage Bloom",
                    bypassed: false,
                    expanded: true,
                    opacity: 0.72,
                    param_value: 0.62,
                    param_summary: "0.62",
                    mod_source: ModSource::Fft,
                },
                ArenaEffectSlot {
                    kind_id: 2,
                    name: "Vignette",
                    bypassed: true,
                    expanded: false,
                    opacity: 0.60,
                    param_value: 0.82,
                    param_summary: "R 0.82",
                    mod_source: ModSource::None,
                },
            ],
            edge_blend_pct: 0.18,
            slice_corners: [[0.09, 0.11], [0.92, 0.04], [0.96, 0.93], [0.04, 0.89]],
            slice_warp_enabled: false,
            edge_blend_4: [0.14, 0.14, 0.04, 0.04],
            edge_blend_gamma: 2.2,
            show_dj_booth: true,
            sec_dashboard: true,
            sec_transform: true,
            sec_fx: true,
            sec_clip_transport: true,
            sec_clip_video: true,
            comp_width: 1920,
            comp_height: 1080,
            clip_fit_mode: 0,
            clip_opacity: 1.0,
            clip_scale: 1.0,
            clip_pos_x: 0.0,
            clip_pos_y: 0.0,
            clip_rot_deg: 0.0,
            clip_timeline_mode: 0,
        }
    }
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
        }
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
                media_path: None,
                media_codec: None,
                media_dims: None,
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

    /// Resolume Arena thumbnail click: triggers the clip live on its layer.
    pub fn trigger_clip_live(&mut self, layer: u16, column: u16) -> Result<u32, StudioError> {
        let id = self.clip_matrix.trigger_slot(layer, column)?;
        if usize::from(layer) < self.arena.layer_strips.len() {
            self.arena.selected_layer = usize::from(layer);
        }
        self.arena.selected_clip = Some((layer, column));
        if let Some(slot) = self.clip_matrix.slot(layer, column) {
            if let Some(shader) = slot.shader_kind {
                self.arena.preview_shader = Some(shader);
            }
        }
        if self.arena.clip_play_mode == ClipPlayMode::OneShot {
            self.arena.clip_playhead = self.arena.clip_in_norm;
            self.arena.clip_playing = true;
        }
        Ok(id)
    }

    /// Resolume Arena titlebar click: selects & previews clip WITHOUT interrupting live Program.
    pub fn select_clip_for_preview(&mut self, layer: u16, column: u16) -> Result<(), StudioError> {
        let Some(slot) = self.clip_matrix.slot(layer, column) else {
            return Err(StudioError::OutOfBounds("clip_slot"));
        };
        let shader = slot.shader_kind;
        if usize::from(layer) < self.arena.layer_strips.len() {
            self.arena.selected_layer = usize::from(layer);
        }
        self.arena.selected_clip = Some((layer, column));
        if let Some(sh) = shader {
            self.arena.preview_shader = Some(sh);
        }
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
        self.require_authoring("assign_slot_shader")?;
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        slot.has_media = true;
        slot.shader_kind = Some(shader_id % 12);
        slot.effect_clip = None;
        slot.media_path = None;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.label = label.to_string();
        self.arena.selected_clip = Some((layer, column));
        self.arena.preview_shader = Some(shader_id % 12);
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
        self.require_authoring("assign_slot_media")?;
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        slot.has_media = true;
        slot.shader_kind = None;
        slot.effect_clip = None;
        slot.media_path = Some(path);
        slot.media_codec = Some(codec);
        slot.media_dims = Some(dims);
        slot.label = label;
        self.arena.selected_clip = Some((layer, column));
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
        slot.has_media = false;
        slot.active = false;
        slot.persistent = false;
        slot.shader_kind = None;
        slot.effect_clip = None;
        slot.media_path = None;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.label = format!("L{}-C{}", layer + 1, column + 1);
        if was_active {
            let l = usize::from(layer);
            if self.clip_matrix.active_slot_per_layer.get(l).copied().flatten() == Some(slot_id) {
                self.clip_matrix.active_slot_per_layer[l] = None;
            }
        }
        Ok(())
    }

    /// Toggles persistent flag on a clip slot.
    pub fn toggle_slot_persistent(&mut self, layer: u16, column: u16) -> Result<bool, StudioError> {
        self.require_authoring("toggle_slot_persistent")?;
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        slot.persistent = !slot.persistent;
        Ok(slot.persistent)
    }

    /// Toggles or appends an effect in the Effects Stack (active = not bypassed).
    pub fn toggle_or_add_effect(&mut self, kind_id: u8, name: &'static str, summary: &'static str) {
        if let Some(existing) = self
            .arena
            .effects_stack
            .iter_mut()
            .find(|fx| fx.kind_id == kind_id)
        {
            existing.bypassed = !existing.bypassed;
        } else {
            self.arena.effects_stack.push(ArenaEffectSlot {
                kind_id,
                name,
                bypassed: false,
                expanded: true,
                opacity: 0.85,
                param_value: 1.0,
                param_summary: summary,
                mod_source: ModSource::None,
            });
        }
    }

    /// Triggers all visible layers (L1..L4) in `col` simultaneously (leaving L5 Effect Clips undisturbed unless on col).
    pub fn trigger_arena_column(&mut self, col: u16) -> Result<(), StudioError> {
        if col >= self.clip_matrix.columns {
            return Err(StudioError::OutOfBounds("column"));
        }
        for layer in 0..4u16 {
            self.clip_matrix.trigger_slot(layer, col)?;
        }
        self.arena.active_column = Some(col);
        Ok(())
    }

    /// Ejects the active clip on a single layer (`[X]` button).
    pub fn eject_arena_layer(&mut self, layer: u16) {
        let l = usize::from(layer);
        if l < self.clip_matrix.active_slot_per_layer.len() {
            if let Some(prev_id) = self.clip_matrix.active_slot_per_layer[l].take() {
                if let Some(slot) = self.clip_matrix.slots.get_mut(prev_id as usize) {
                    slot.active = false;
                }
            }
        }
    }

    /// Ejects all visible layers (`Composition [X]`).
    pub fn eject_all_arena_layers(&mut self) {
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

    /// Starts a 500ms Smoothstep GPU TAKE transition from Preview to Program.
    pub fn start_take_transition(&mut self) {
        self.arena.take_active = true;
        self.arena.take_mix = 0.0;
    }

    /// Advances playback, BPM beat clock, BeatLoopr slicing, and 500ms TAKE crossfade.
    pub fn advance_playback(&mut self, dt_sec: f32) {
        let dt = dt_sec.max(0.0);
        // Advance beat phase (0..1 per beat)
        let beats_per_sec = self.arena.bpm / 60.0;
        let prev_phase = self.arena.beat_phase;
        self.arena.beat_phase = (prev_phase + dt * beats_per_sec).fract();

        // Advance Pro DJ Link / StageLinQ deck playheads & SMPTE frame counter
        let deck0 = &mut self.arena.pro_link.decks[0];
        if deck0.playing {
            deck0.playhead_norm = (deck0.playhead_norm + dt * 0.004).fract();
            deck0.elapsed_sec += dt;
            deck0.remaining_sec = (deck0.remaining_sec - dt).max(0.0);
            if self.arena.beat_phase < prev_phase {
                deck0.beat_in_bar = (deck0.beat_in_bar % 4) + 1;
                if deck0.beat_in_bar == 1 {
                    deck0.bar_num = deck0.bar_num.saturating_add(1);
                }
            }
        }
        let fps = self.arena.pro_link.smpte_fps.max(24.0);
        self.arena.pro_link.smpte_frames_total = self
            .arena
            .pro_link
            .smpte_frames_total
            .wrapping_add(((dt * fps).round() as u64).max(1));

        // Advance 500ms Smoothstep TAKE transition
        if self.arena.take_active {
            self.arena.take_mix = (self.arena.take_mix + dt * 2.0).min(1.0);
            if self.arena.take_mix >= 1.0 {
                self.arena.take_active = false;
                self.arena.take_mix = 0.0;
                // Commit preview clip/shader onto selected layer
                if let Some((l, c)) = self.arena.selected_clip {
                    let _ = self.clip_matrix.trigger_slot(l, c);
                } else {
                    let next_col = match self.arena.active_column {
                        Some(0) => 1,
                        _ => 0,
                    };
                    let _ = self.trigger_arena_column(next_col);
                }
            }
        }

        // Advance clip playhead obeying Loop / Bounce / OneShot / Pause & BeatLoopr
        if !self.arena.clip_playing || self.arena.clip_play_mode == ClipPlayMode::Pause {
            return;
        }
        let (range_in, range_out) = if let Some(loopr) = self.arena.beat_loopr {
            let span = match loopr {
                1 => 0.0625, // 1/4 beat of 4-beat bar
                2 => 0.125,  // 1/2 beat
                3 => 0.25,   // 1 beat
                _ => 0.5,    // 2 beats
            };
            let start = self.arena.clip_in_norm.clamp(0.0, 1.0 - span);
            (start, (start + span).min(1.0))
        } else {
            let lo = self.arena.clip_in_norm.clamp(0.0, 0.95);
            let hi = self.arena.clip_out_norm.clamp(lo + 0.05, 1.0);
            (lo, hi)
        };

        let speed = self.arena.clip_speed.clamp(0.1, 4.0);
        let step = dt * 0.25 * speed;
        match self.arena.clip_play_mode {
            ClipPlayMode::Loop => {
                let mut next = self.arena.clip_playhead + step;
                if next > range_out || next < range_in {
                    next = range_in + ((next - range_in).rem_euclid((range_out - range_in).max(0.01)));
                }
                self.arena.clip_playhead = next;
            }
            ClipPlayMode::Bounce => {
                if self.arena.clip_reverse {
                    let next = self.arena.clip_playhead - step;
                    if next <= range_in {
                        self.arena.clip_playhead = range_in;
                        self.arena.clip_reverse = false;
                    } else {
                        self.arena.clip_playhead = next;
                    }
                } else {
                    let next = self.arena.clip_playhead + step;
                    if next >= range_out {
                        self.arena.clip_playhead = range_out;
                        self.arena.clip_reverse = true;
                    } else {
                        self.arena.clip_playhead = next;
                    }
                }
            }
            ClipPlayMode::OneShot => {
                let next = self.arena.clip_playhead + step;
                if next >= range_out {
                    self.arena.clip_playhead = range_out;
                    self.arena.clip_playing = false;
                } else {
                    self.arena.clip_playhead = next;
                }
            }
            ClipPlayMode::Pause => {}
        }
    }

    /// Resets selected layer transform parameters back to neutral defaults.
    pub fn reset_layer_transform(&mut self, layer: usize) {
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
        self.arena.slice_corners = [[0.09, 0.11], [0.92, 0.04], [0.96, 0.93], [0.04, 0.89]];
        self.arena.edge_blend_pct = 0.18;
        self.arena.edge_blend_4 = [0.14, 0.14, 0.04, 0.04];
        Ok(())
    }

    /// Configures Default Active Scene 1 (Cohesive multi-layer architectural composition:
    /// L1 Obsidian Pillars Alpha 100% + L2 Sample Kinetic Loop Screen 55% + L3 Volumetric Beams Screen 65%,
    /// Preview = Liquid Mercury, Column 5 populated with real sample media files when present).
    pub fn apply_default_scene(&mut self) {
        let still_path = std::path::Path::new("assets/samples/stage_monolith_still.png");
        if still_path.is_file() {
            let _ = self.assign_slot_media(
                0,
                4,
                still_path.to_string_lossy().into_owned(),
                "stage_monolith_still.png".to_string(),
                "PNG".to_string(),
                (512, 288),
            );
        }
        let gif_path = std::path::Path::new("assets/samples/stage_kinetic_loop.gif");
        if gif_path.is_file() {
            let _ = self.assign_slot_media(
                1,
                4,
                gif_path.to_string_lossy().into_owned(),
                "stage_kinetic_loop.gif".to_string(),
                "GIF".to_string(),
                (256, 144),
            );
            let _ = self.clip_matrix.trigger_slot(1, 4);
        }

        let _ = self.clip_matrix.trigger_slot(0, 0); // ObsidianMonolith
        let _ = self.clip_matrix.trigger_slot(3, 0); // PrismBeams
        let _ = self.clip_matrix.set_layer_opacity(0, 1.00);
        let _ = self.clip_matrix.set_layer_opacity(1, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(2, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(3, 0.65);
        let _ = self.clip_matrix.set_layer_opacity(4, 1.00);
        self.arena.active_column = Some(0);
        self.arena.selected_layer = 0;
        self.arena.selected_clip = Some((0, 0));
        self.arena.preview_shader = Some(7); // LiquidChrome
    }

    /// Resets the entire composition to default starter state (blocked in On-Air).
    pub fn reset_composition(&mut self) -> Result<(), StudioError> {
        self.require_authoring("reset_composition")?;
        *self = Self::new();
        self.apply_default_scene();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn arena_column_trigger_crossfader_and_bpm_controls_work() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(2).unwrap();
        assert_eq!(ws.arena.active_column, Some(2));
        for layer in 0..4 {
            assert!(ws.clip_matrix.active_slot_per_layer[layer].is_some());
        }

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
        for layer in 0..4 {
            assert_eq!(ws.clip_matrix.active_slot_per_layer[layer], None);
        }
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

        // OneShot stops at range_out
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
