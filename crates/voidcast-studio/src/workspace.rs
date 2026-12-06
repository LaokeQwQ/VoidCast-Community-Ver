//! Authoring vs On-Air Studio State & Layout Model.
//!
//! Enforces VoidCast Redline R7:
//! - Authoring Dock layout (Clip Matrix 500+ virtualized slots, Program/Preview/4x4 Multiview Atlas,
//!   Pull-Based Node Graph canvas, WGSL Shader Editor buffer, Inspector, GPU Profiler)
//! - On-Air Locked layout (high-contrast Tally bar, >=48px touch/hit targets,
//!   structural edit lock guard returning `StudioError::OnAirLocked`,
//!   and explicit two-step Hot-Fix Overlay confirmation state)

use std::fmt;

/// Minimum interactive hit target dimension in On-Air live show mode (logical px).
pub const ON_AIR_MIN_HIT_TARGET_PX: f32 = 48.0;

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
    pub fn new(layers: u16, columns: u16) -> Self {
        let total = usize::from(layers) * usize::from(columns);
        let mut slots = Vec::with_capacity(total);
        for layer in 0..layers {
            for column in 0..columns {
                let id = u32::from(layer) * u32::from(columns) + u32::from(column);
                slots.push(ClipSlot {
                    id,
                    layer,
                    column,
                    label: format!("L{}-C{}", layer + 1, column + 1),
                    has_media: id % 3 == 0,
                    active: false,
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
            selected_node: Some(1),
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            next_id: 1,
        };
        let src = canvas.push_node_unchecked(GraphNodeKind::Top, "HAP_Deck_1", 80.0, 120.0);
        let fx = canvas.push_node_unchecked(GraphNodeKind::Top, "WGSL_ChromaKey", 320.0, 120.0);
        let out = canvas.push_node_unchecked(GraphNodeKind::Output, "LED_Main_Out", 580.0, 120.0);
        canvas.edges.push(GraphEdge {
            from_node: src,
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
            cooked_this_frame: kind == GraphNodeKind::Output || id <= 3,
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
            shader_name: "chroma_grade.wgsl".to_string(),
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

/// Bottom-left Layer / Composition / Node Graph inspector tabs (Resolume Arena layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaInspectorTab {
    Layer,
    Composition,
    NodeGraph,
}

/// Bottom-right Browser dock tabs (`Effects` | `Sources` | `Files` | `Outputs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArenaBrowserTab {
    Effects,
    Sources,
    Files,
    Outputs,
}

/// Resolume Arena crossfader bus assignment per layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrossfaderBus {
    None,
    A,
    B,
}

/// Resolume Arena layer blend modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendMode {
    Alpha,
    Add,
    Screen,
    FiftyAdd,
}

impl BlendMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Alpha => "Alpha",
            Self::Add => "Add",
            Self::Screen => "Screen",
            Self::FiftyAdd => "50 Add",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Alpha => Self::Add,
            Self::Add => Self::Screen,
            Self::Screen => Self::FiftyAdd,
            Self::FiftyAdd => Self::Alpha,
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
}

/// Interactive effect slot inside the Layer Inspector Effects Stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaEffectSlot {
    pub name: &'static str,
    pub bypassed: bool,
    pub param_summary: &'static str,
}

/// Resolume Arena workstation state layered cleanly over `StudioWorkspace`.
#[derive(Debug, Clone)]
pub struct ArenaDeckState {
    pub active_deck: usize,
    pub decks: Vec<&'static str>,
    pub active_column: Option<u16>,
    pub bpm: f32,
    pub beat_phase: f32,
    pub fft_sync: bool,
    pub ltc_sync: bool,
    pub blackout: bool,
    pub freeze_hold: bool,
    pub global_bypass: bool,
    pub master_opacity: f32,
    pub crossfader: f32,
    pub layer_strips: [ArenaLayerState; 4],
    pub inspector_tab: ArenaInspectorTab,
    pub browser_tab: ArenaBrowserTab,
    pub browser_filter: &'static str,
    pub clip_playing: bool,
    pub clip_play_mode: ClipPlayMode,
    pub clip_speed: f32,
    pub clip_playhead: f32,
    pub active_cue: u8,
    pub preview_playing: bool,
    pub effects_stack: Vec<ArenaEffectSlot>,
}

impl Default for ArenaDeckState {
    fn default() -> Self {
        Self {
            active_deck: 0,
            decks: vec!["Starter Deck"],
            active_column: Some(0),
            bpm: 128.00,
            beat_phase: 0.25,
            fft_sync: true,
            ltc_sync: false,
            blackout: false,
            freeze_hold: false,
            global_bypass: false,
            master_opacity: 1.0,
            crossfader: 0.22,
            layer_strips: [
                ArenaLayerState {
                    name: "L1 Main",
                    blend: BlendMode::Add,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::A,
                    audio_level: 0.85,
                },
                ArenaLayerState {
                    name: "L2 Tunnel",
                    blend: BlendMode::Screen,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::B,
                    audio_level: 0.62,
                },
                ArenaLayerState {
                    name: "L3 FX Over",
                    blend: BlendMode::Alpha,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::None,
                    audio_level: 0.0,
                },
                ArenaLayerState {
                    name: "L4 Text",
                    blend: BlendMode::FiftyAdd,
                    bypassed: false,
                    solo: false,
                    bus: CrossfaderBus::None,
                    audio_level: 0.0,
                },
            ],
            inspector_tab: ArenaInspectorTab::Layer,
            browser_tab: ArenaBrowserTab::Effects,
            browser_filter: "",
            clip_playing: true,
            clip_play_mode: ClipPlayMode::Loop,
            clip_speed: 1.00,
            clip_playhead: 0.42,
            active_cue: 1,
            preview_playing: true,
            effects_stack: vec![
                ArenaEffectSlot {
                    name: "Chroma Grade",
                    bypassed: false,
                    param_summary: "Sat 1.18 · Warm",
                },
                ArenaEffectSlot {
                    name: "RGB Shift",
                    bypassed: false,
                    param_summary: "Offset 2.4px",
                },
                ArenaEffectSlot {
                    name: "Vignette",
                    bypassed: true,
                    param_summary: "Radius 0.78",
                },
            ],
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

    /// Triggers all 4 visible Resolume Arena layers in `col` simultaneously.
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
        for layer in 0..4u16 {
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

    /// Cycles a layer's blend mode (`Alpha` -> `Add` -> `Screen` -> `50 Add`).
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
        assert_eq!(ws.arena.layer_strips[0].blend, BlendMode::Screen);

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
}
