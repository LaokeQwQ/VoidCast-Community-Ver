//! Real `wgpu 31.0.1` GPU Preview & Program Compositor Bridge (`voidcast-native` -> GPUI).
//!
//! Zero toy `div()` bars:
//! - Wraps `voidcast_native::renderer::OffscreenStageRenderer` (RTX 3050 DX12 on Windows,
//!   CPU software fallback on GPU-less CI)
//! - Streams 64px-aligned `Bgra8Unorm` frames (`256x144` thumbs, `512x288` to `1280x720` Preview,
//!   selectable Program up to UHD + Splash Hero) directly into `Arc<gpui::RenderImage>` with ZERO CPU channel swap
//! - Enforces GPUI Atlas zero-leak discipline: drains `pending_drops` via
//!   `window.drop_image(prev)` BEFORE painting new frames so atlas pages recycle cleanly.

mod lyrics;
mod phrase_preview;
pub(crate) mod auto_preview;
mod preview_stamp;
mod program;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use program::reaction_strength;
pub(crate) use program::visual_signal;
mod program_resize;
mod quality;
mod reuse;
mod scene_gate;
mod storyboard;
pub(crate) use storyboard::SketchError;

use crate::playback::{Key, Playback};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{RenderImage, Window};
use image::{Frame, ImageBuffer, Rgba};
use smallvec::SmallVec;
use voidcast_native::audio_analysis::AudioFeatures;
use voidcast_native::media::MediaMetadata;
use voidcast_native::renderer::{
    BlendModeGpu, CrossfaderBusGpu, FxChainInput, LayerRenderInput, OffscreenStageRenderer,
    RenderedFrame, SliceWarpInput, StageCompositeParams, StarterShader,
};

use crate::smart_assist::AssetKind;
use crate::telemetry::TelemetryBank;
use crate::workspace::{
    BlendMode, CrossfaderBus, EffectClipKind, ModSource, StudioWorkspace, STAGE_LAYERS,
    SHADER_COUNT, STARTER_SLOT_LAYOUT,
};

pub const THUMB_WIDTH: u32 = 256;
pub const THUMB_HEIGHT: u32 = 144;
pub const PREVIEW_WIDTH: u32 = 512;
pub const PREVIEW_HEIGHT: u32 = 288;
const HERO_SIZE: [u32; 2] = crate::workspace::PROGRAM_SIZES[0];
const GPU_RETRY: Duration = Duration::from_secs(2);

/// Maps a persisted generator ID to the matching native shader.
#[inline]
pub const fn shader_from_id(id: u8) -> StarterShader {
    StarterShader::from_u32(id as u32)
}

#[inline]
const fn map_blend(blend: BlendMode) -> BlendModeGpu {
    match blend {
        BlendMode::Alpha => BlendModeGpu::Alpha,
        BlendMode::Add => BlendModeGpu::Add,
        BlendMode::Screen => BlendModeGpu::Screen,
        BlendMode::Multiply => BlendModeGpu::Multiply,
        BlendMode::FiftyAdd => BlendModeGpu::Add50,
        BlendMode::LumaKey => BlendModeGpu::LumaKey,
    }
}

#[inline]
const fn map_bus(bus: CrossfaderBus) -> CrossfaderBusGpu {
    match bus {
        CrossfaderBus::None => CrossfaderBusGpu::Thru,
        CrossfaderBus::A => CrossfaderBusGpu::BusA,
        CrossfaderBus::B => CrossfaderBusGpu::BusB,
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn eval_mod(
    source: ModSource,
    time_sec: f32,
    beat_phase: f32,
    fft: f32,
    audio_pulse: Option<f32>,
) -> f32 {
    match source {
        ModSource::None => 0.0,
        ModSource::Fft => (fft - 0.5) * 0.28,
        ModSource::Bpm => ((beat_phase * std::f32::consts::TAU).sin()) * 0.16,
        ModSource::Lfo => ((time_sec * 1.4).sin()) * 0.18,
        ModSource::Env => audio_pulse
            .map(|pulse| pulse.clamp(0.0, 1.0) * 0.22)
            .unwrap_or((1.0 - beat_phase) * 0.22),
    }
}

/// Converts raw BGRA8 pixels (`width * height * 4`) into `Arc<RenderImage>` with ZERO swap.
pub fn bgra_bytes_to_render_image(
    width: u32,
    height: u32,
    bgra: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    let buf: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(width, height, bgra)?;
    let img_frame = Frame::new(buf);
    Some(Arc::new(RenderImage::new(SmallVec::from_buf([img_frame]))))
}

/// Converts a 64px-aligned `Bgra8Unorm` frame from `OffscreenStageRenderer` into `Arc<RenderImage>`
/// with ZERO CPU channel swapping (`DirectXAtlas`/`BladeAtlas`/`MetalAtlas` consume BGRA8 directly).
pub fn bgra_frame_to_render_image(frame: RenderedFrame) -> Option<Arc<RenderImage>> {
    bgra_bytes_to_render_image(frame.width, frame.height, frame.bgra)
}

/// Synchronously decodes an embedded PNG into a GPUI-ready premultiplied-BGRA `Arc<RenderImage>`
/// once at boot (isolated onto Page 0).
pub fn load_png_as_render_image(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let rgba = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let a = px[3];
        let af = f32::from(a) / 255.0;
        px[0] = (f32::from(b) * af).round() as u8;
        px[1] = (f32::from(g) * af).round() as u8;
        px[2] = (f32::from(r) * af).round() as u8;
        px[3] = a;
    }
    let buf: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, bgra)?;
    let frame = Frame::new(buf);
    Some(Arc::new(RenderImage::new(SmallVec::from_buf([frame]))))
}

/// Built-ins are static posters. Animation belongs to Preview and Program.
/// The variant ID is the original layout index, not the visible row number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuiltinThumb {
    Shader(u8),
    Fx(u8),
    Variant(usize),
}

impl BuiltinThumb {
    fn for_slot(
        layer: usize,
        col: usize,
        shader_id: u8,
        fx: Option<EffectClipKind>,
    ) -> Option<Self> {
        if let Some(fx) = fx {
            return fx.code().map(Self::Fx);
        }
        if let Some(idx) = STARTER_SLOT_LAYOUT
            .iter()
            .position(|&(l, c, shader, effect)| {
                usize::from(l) == layer
                    && usize::from(c) == col
                    && shader == shader_id
                    && effect.is_none()
            })
        {
            return Some(Self::Variant(idx));
        }
        Some(Self::Shader(shader_id % SHADER_COUNT))
    }
}

/// GPUI asks for images through &self. Remember only misses from the last
/// paint; never grow a work queue or launch a readback in a cell renderer.
#[derive(Clone, Copy, Default)]
struct ThumbRequests {
    slots: [u64; 5],
    library: u16,
}

impl ThumbRequests {
    fn request_slot(&mut self, layer: usize, col: usize) {
        if let Some(row) = self.slots.get_mut(layer) {
            if col < usize::from(crate::workspace::MAX_STAGE_COLUMNS) {
                *row |= 1 << col;
            }
        }
    }

    fn jobs(self, ws: &StudioWorkspace) -> impl Iterator<Item = BuiltinThumb> + '_ {
        let start = ws.deck_start();
        let library = (0u8..SHADER_COUNT)
            .filter(move |id| self.library & (1 << id) != 0)
            .map(BuiltinThumb::Shader);
        let matrix = STAGE_LAYERS.into_iter().flat_map(move |layer| {
            let row = self.slots[usize::from(layer)];
            (start..start + crate::workspace::DECK_COLUMNS).filter_map(move |col| {
                if row & (1 << col) == 0 {
                    return None;
                }
                // Page, type or path may have changed since the previous paint.
                let slot = ws.clip_matrix.slot(layer, col)?;
                if !slot.has_media
                    || slot.manual_only()
                    || slot.media_path.is_some()
                    || slot.offline_path.is_some()
                    || !ws.slot_role_compatible(layer, col)
                {
                    return None;
                }
                BuiltinThumb::for_slot(
                    usize::from(layer),
                    usize::from(col),
                    slot.shader_kind.unwrap_or(0),
                    slot.effect_clip,
                )
            })
        });
        library.chain(matrix)
    }
}

type LiveInputFrame = (u16, u32, u32, Arc<Vec<u8>>);

struct PreviewPlan {
    scene: StageCompositeParams,
    size: [u32; 2],
    cue: Option<(usize, bool)>,
    ordinary: bool,
}

impl PreviewPlan {
    fn fit_cache(
        &mut self,
        program: &StageCompositeParams,
        size: [u32; 2],
        warp: &SliceWarpInput,
        monitor: Option<[u32; 2]>,
    ) {
        if self.ordinary {
            // Use the same fixed tiers as Auto. Do not latch a quality failure:
            // releasing an effect or changing pads restores the requested size.
            self.size = OffscreenStageRenderer::fit_ordinary_preview(
                (program, size),
                (&self.scene, self.size),
                warp,
                monitor,
                quality::SIZES
                    .into_iter()
                    .rev()
                    .map(|tier| crate::workspace::monitor_size(size, tier)),
            );
        }
    }
}

fn exact_frame(frame: RenderedFrame, size: [u32; 2]) -> Option<RenderedFrame> {
    ([frame.width, frame.height] == size
        && frame.bgra.len() == (size[0] * size[1] * 4) as usize)
        .then_some(frame)
}

/// Persistent GPU preview/compositor pipeline backing Studio monitors, built-in shaders,
/// 5 Effect Clips, local media textures (`LocalMediaPlayer`), and Splash Hero showcase renders.
pub struct GpuPreviewPipeline {
    renderer: OffscreenStageRenderer,
    pub program_image: Option<Arc<RenderImage>>,
    program_reuse: reuse::Program,
    texture_upload_pending: bool,
    held_under_blackout: Option<Arc<RenderImage>>,
    program_black: bool,
    program_size: [u32; 2],
    program_retry: Option<Instant>,
    preview_retry: Option<Instant>,
    phrase_preview: Option<Box<phrase_preview::Rehearsal>>,
    quality: quality::Quality,
    pub(crate) monitors: quality::Monitors,
    scene_gate: scene_gate::Gate,
    storyboard: storyboard::Desk,
    auto_bus: auto_preview::Bus,
    poster_epochs: HashMap<Key, u64>,
    pub preview_image: Option<Arc<RenderImage>>,
    ordinary_preview: Option<preview_stamp::Stamp>,
    fx_receipt: preview_stamp::FxReceipt,
    pub splash_hero_image: Option<Arc<RenderImage>>,
    pub splash_backdrop_image: Option<Arc<RenderImage>>,
    pub starter_thumbs: [Option<Arc<RenderImage>>; SHADER_COUNT as usize],
    pub fx_thumbs: [Option<Arc<RenderImage>>; EffectClipKind::COUNT],
    pub matrix_thumbs: [[Option<Arc<RenderImage>>; 10]; 5],
    pub custom_thumbs: HashMap<(u16, u16), Arc<RenderImage>>,
    playback: Playback,
    lyric_textures: lyrics::Textures,
    /// Latest local input analysis snapshot. This is process memory only and
    /// is not embedded into a show or sent on the network.
    audio_signal: program::AudioSignal,
    audio_motion: program::AudioMotion,
    source_history: program::SourceHistory,
    // Local rehearsal only: no synthetic samples or analyzer state.
    practice_pulse: Option<u16>,
    // Only a single source may hold the unsaved layer override.
    live_input: Option<LiveInputFrame>,
    live_input_owned: bool,
    pub(crate) input_monitor: Option<Arc<RenderImage>>,
    live_input_dirty: bool,
    media_preview: Option<Key>,
    pub media_notice: Option<String>,
    active_tex_slots: [Option<(u16, u16)>; 4],
    pending_drops: Vec<Arc<RenderImage>>,
    // These are the only image ids which could still have a Studio atlas entry.
    // Stage has a separate window/atlas and an independent retirement queue.
    presented: std::collections::HashSet<gpui::ImageId>,
    thumb_requests: std::cell::Cell<ThumbRequests>,
    next_thumb_at: Option<Instant>,
    frame_counter: u64,
    pub last_render_ms: f32,
}

impl Default for GpuPreviewPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuPreviewPipeline {
    pub fn new() -> Self {
        Self {
            renderer: OffscreenStageRenderer::new(),
            program_image: None,
            program_reuse: Default::default(),
            texture_upload_pending: false,
            held_under_blackout: None,
            program_black: false,
            program_size: HERO_SIZE,
            program_retry: None,
            preview_retry: None,
            phrase_preview: None,
            quality: quality::Quality::default(),
            monitors: quality::Monitors::default(),
            scene_gate: scene_gate::Gate::default(),
            storyboard: Default::default(),
            auto_bus: Default::default(),
            poster_epochs: HashMap::new(),
            preview_image: None,
            ordinary_preview: None,
            fx_receipt: preview_stamp::FxReceipt::default(),
            splash_hero_image: None,
            splash_backdrop_image: None,
            starter_thumbs: std::array::from_fn(|_| None),
            fx_thumbs: std::array::from_fn(|_| None),
            matrix_thumbs: std::array::from_fn(|_| std::array::from_fn(|_| None)),
            custom_thumbs: HashMap::new(),
            playback: Playback::default(),
            lyric_textures: lyrics::Textures::default(),
            audio_signal: program::AudioSignal::default(),
            audio_motion: program::AudioMotion::default(),
            source_history: program::SourceHistory::default(),
            practice_pulse: None,
            live_input: None,
            live_input_owned: false,
            input_monitor: None,
            live_input_dirty: false,
            media_preview: None,
            media_notice: None,
            active_tex_slots: [None; 4],
            pending_drops: Vec::with_capacity(64),
            presented: Default::default(),
            thumb_requests: Default::default(),
            next_thumb_at: None,
            frame_counter: 0,
            last_render_ms: 0.0,
        }
    }

    /// 0 = adaptive, 1 = economy, 2 = detail. Does not restart live clips.
    pub(crate) fn set_monitor_quality(&mut self, level: u8) {
        self.quality.select(level);
    }

    pub(crate) fn set_monitor_viewport(&mut self, physical_width: f32, fullscreen: bool) {
        self.quality.viewport(physical_width, fullscreen);
    }

    pub fn sync_transport_clocks(&mut self, ws: &mut StudioWorkspace) {
        self.playback.sync_transport_clocks(ws);
    }
    pub(crate) fn warm_stills(&mut self, ws: &StudioWorkspace) -> Result<usize, &'static str> {
        self.playback.warm_stills(ws)
    }
    pub(crate) fn still_is_warm(&self, ws: &StudioWorkspace, key: Key) -> bool {
        self.playback.still_is_warm(ws, key)
    }
    pub(crate) fn release_warm_stills(&mut self) {
        self.playback.release_warm_stills();
    }
    pub(crate) fn still_status(&self) -> crate::playback::still_bank::Status {
        self.playback.still_status()
    }
    pub(crate) fn still_notice(&mut self) -> Option<crate::playback::still_bank::Notice> {
        self.playback.still_notice()
    }
    // Coordinates are reused when a pad is replaced. Old decoder metadata
    // must not set the new transport length, codec badge or preflight status.
    pub fn media_info(&self, slot: &crate::workspace::ClipSlot) -> Option<&MediaMetadata> {
        let path = slot.media_path.as_deref()?;
        self.playback
            .metadata((slot.layer, slot.column))
            .filter(|info| info.path == path)
    }
    pub(crate) fn video_gain(
        &self,
        slot: &crate::workspace::ClipSlot,
    ) -> Option<crate::playback::VideoGain> {
        self.playback.video_gain(slot)
    }
    pub fn media_error(&self, key: Key) -> Option<&str> {
        self.playback.error(key)
    }

    pub(crate) fn fx_trigger_level(&self, trigger: crate::fx::Trigger) -> Option<f32> {
        self.audio_signal.trigger_level(trigger)
    }

    pub(crate) fn control_meter(&self, source: ModSource) -> Option<f32> {
        self.audio_signal.control_meter(source)
    }

    // A warmed replacement is ready to *launch*, not yet on screen.
    // Preflight and tally must still see any current-generation failure.
    pub(crate) fn media_retry_error(&self, key: Key) -> Option<&str> {
        self.playback.retry_error(key)
    }

    pub fn live_input_layer(&self) -> Option<u16> {
        self.live_input.as_ref().map(|frame| frame.0)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn arm_audio_input(&mut self) {
        self.audio_signal.arm();
    }

    pub fn set_audio_features(&mut self, features: Option<AudioFeatures>) {
        if features.is_none() {
            self.audio_motion = program::AudioMotion::default();
        }
        self.audio_signal.update(features);
    }

    /// Select a sparse stage layer for an optional silent rehearsal accent.
    /// Live audio, on-air mode and bypass always take priority at render time.
    pub fn set_practice_pulse(&mut self, layer: Option<u16>) {
        self.practice_pulse = layer.filter(|layer| STAGE_LAYERS.contains(layer));
    }

    /// The operator's requested layer, not a claim that audio is present.
    pub fn practice_pulse(&self) -> Option<u16> {
        self.practice_pulse
    }

    pub(crate) fn set_input_monitor(&mut self, next: Option<Arc<RenderImage>>) {
        if matches!((&self.input_monitor, &next), (Some(a), Some(b)) if Arc::ptr_eq(a, b)) {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.input_monitor, next) {
            self.pending_drops.push(old);
        }
    }

    /// A bridge reply transfers the allocation outright. Unlike NDI and
    /// local capture, no producer will try to reclaim this frame on replacement.
    pub(crate) fn set_owned_live_input(&mut self, layer: u16, w: u32, h: u32, pixels: Vec<u8>) {
        self.set_live_input(Some((layer, w, h, Arc::new(pixels))));
        self.live_input_owned = self.live_input.is_some();
    }

    pub fn set_live_input(&mut self, frame: Option<LiveInputFrame>) {
        // A capture source may be polled more often than it produces frames.
        // Reusing the same immutable buffer must not upload a second UHD copy.
        if let (Some((l, w, h, pixels)), Some((nl, nw, nh, next))) = (&self.live_input, &frame) {
            if (l, w, h) == (nl, nw, nh) && Arc::ptr_eq(pixels, next) {
                return;
            }
        }
        self.live_input_owned = false;
        self.live_input = frame.filter(|(layer, w, h, pixels)| {
            STAGE_LAYERS.contains(layer)
                && (1..=8192).contains(w)
                && (1..=8192).contains(h)
                && pixels.len() == (*w as usize) * (*h as usize) * 4
        });
        self.live_input_dirty = self.live_input.is_some();
    }

    pub fn clear_slot_media(&mut self, layer: u16, col: u16) {
        let key = (layer, col);
        if self.ordinary_preview.is_some_and(|stamp| stamp.targets(key))
            || self.active_tex_slots.contains(&Some(key))
        {
            self.ordinary_preview = None;
        }
        self.playback.clear(key);
        self.source_history.forget(key);
        self.poster_epochs.remove(&key);
        if let Some(prev) = self.custom_thumbs.remove(&key) {
            self.pending_drops.push(prev);
        }
        if self.media_preview == Some(key) {
            self.media_preview = None;
            self.renderer.clear_cue_texture();
        }
        if let Some(i) = self.active_tex_slots.iter().position(|k| *k == Some(key)) {
            self.program_reuse.invalidate_layer(i);
            self.renderer.clear_layer_texture(i);
            self.active_tex_slots[i] = None;
        }
    }

    pub(crate) fn queue_poster(&mut self, ws: &StudioWorkspace, key: Key) -> bool {
        self.playback.queue_poster(ws, key)
    }

    pub(crate) fn reading_posters(&self) -> bool {
        self.playback.reading_posters()
    }

    pub(crate) fn generating_posters(&self) -> bool {
        self.playback.generating_posters()
    }

    pub(crate) fn cancel_posters(&mut self) {
        self.playback.cancel_posters();
    }

    pub fn reset_media(&mut self) {
        self.auto_release();
        self.stop_sketch();
        self.storyboard.clear_history();
        self.poster_epochs.clear();
        self.stop_phrase_audition();
        // The new project must not inherit a frozen or loading image from
        // the old one, even when its media uses the same slot numbers.
        self.retire_preview();
        self.pending_drops.extend(self.program_image.take());
        self.program_reuse.invalidate();
        self.pending_drops.extend(self.held_under_blackout.take());
        self.program_black = false;
        self.program_retry = None;
        self.preview_retry = None;
        self.scene_gate = Default::default();
        self.audio_signal = program::AudioSignal::default();
        self.source_history = program::SourceHistory::default();
        self.audio_motion = program::AudioMotion::default();
        self.practice_pulse = None;
        self.thumb_requests.take();
        self.next_thumb_at = None;
        self.playback.reset();
        self.lyric_textures = lyrics::Textures::default();
        self.renderer.clear_cue_texture();
        self.media_preview = None;
        self.media_notice = None;
        self.pending_drops
            .extend(self.custom_thumbs.drain().map(|(_, img)| img));
        for i in 0..4 {
            self.renderer.clear_layer_texture(i);
        }
        self.active_tex_slots = [None; 4];
        self.live_input_dirty = self.live_input.is_some();
    }

    // Distinguish routing intent from an actual usable texture. Posters and
    // Preview must never count as a fallback picture on Program.
    pub(crate) fn picture_uploaded(&self, ws: &StudioWorkspace, layer: u16) -> bool {
        let Some(index) = crate::workspace::track_index_for_layer(usize::from(layer)) else { return false };
        if self.live_stage_layer(ws) == Some(layer) {
            return self.active_tex_slots[index] == Some((layer, u16::MAX));
        }
        let Some(slot) = ws.running_slot(layer) else { return false };
        let key = (layer, slot.column);
        slot.shader_kind.is_some() || (slot.media_path.is_some()
            && self.active_tex_slots[index] == Some(key)
            && self.playback.error(key).is_none()
            && self.playback.frame_ready(key, slot.transport.generation))
    }

    pub(crate) fn live_stage_layer(&self, ws: &StudioWorkspace) -> Option<u16> {
        self.live_input_layer().filter(|layer| {
            ws.track_role(*layer)
                .is_some_and(|role| AssetKind::Video.fits(role))
        })
    }

    pub fn sync_workspace_media(&mut self, ws: &StudioWorkspace) {
        self.sync_media(ws, true, false);
    }

    fn sync_media(&mut self, ws: &StudioWorkspace, visible: bool, output: bool) {
        let live = self.live_stage_layer(ws);
        self.lyric_textures.poll(&mut self.media_notice);
        let video_hd = self.quality.video_hd(
            crate::playback::still_budget(ws.arena.program_size()),
            self.renderer.supports_gpu_size(1920, 1080),
        );
        self.playback.set_video_hd(video_hd);
        let previous_slots = self.active_tex_slots;
        let updates = self.playback.tick_with_visibility(ws, visible, output);
        for (layer, col) in updates.removed {
            // A replacement may already be opening. Retire only the old UI resources.
            let key = (layer, col);
            self.poster_epochs.remove(&key);
            if let Some(prev) = self.custom_thumbs.remove(&key) {
                self.pending_drops.push(prev);
            }
            if self.media_preview == Some(key) {
                self.media_preview = None;
                self.renderer.clear_cue_texture();
            }
            for k in &mut self.active_tex_slots {
                if *k == Some(key) {
                    *k = None;
                }
            }
        }
        for (key, (w, h, thumb)) in updates.posters {
            if let Some(img) = bgra_bytes_to_render_image(w, h, Arc::unwrap_or_clone(thumb)) {
                let Some(slot) = ws.clip_matrix.slot(key.0, key.1) else { continue; };
                self.poster_epochs.insert(key, slot.transport.media_epoch);
                if let Some(prev) = self.custom_thumbs.insert(key, img) {
                    self.pending_drops.push(prev);
                }
            }
        }
        for (key, err) in updates.errors {
            if ws.arena.selected_clip == Some(key)
                || ws
                    .clip_matrix
                    .slot(key.0, key.1)
                    .is_some_and(|slot| slot.active)
            {
                self.media_notice = Some(err);
            }
        }
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            if ws.arena.show_test_card {
                self.lyric_textures.forget_layer(i);
                self.renderer.set_layer_use_texture(i, false);
                self.active_tex_slots[i] = None;
                continue;
            }
            if let Some((_, w, h, frame)) = self.live_input.as_ref().filter(|_| live == Some(layer))
            {
                self.lyric_textures.forget_layer(i);
                let key = (layer, u16::MAX);
                if self.live_input_dirty || self.active_tex_slots[i] != Some(key) {
                    self.program_reuse.invalidate_layer(i);
                    self.texture_upload_pending = true;
                    let uploaded = if self.live_input_owned {
                        self.renderer
                            .try_upload_decoded_layer_texture(i, *w, *h, frame)
                    } else {
                        // Capture and NDI recycle their previous Arc as soon as
                        // set_live_input returns, before the following sync.
                        self.renderer.try_upload_layer_texture(i, *w, *h, frame)
                    };
                    self.active_tex_slots[i] = uploaded.then_some(key);
                    self.live_input_dirty = false;
                    if self.active_tex_slots[i].is_none() {
                        self.media_notice = Some(format!("Live input rejected: {w}×{h}"));
                    }
                }
                continue;
            }
            if self.sync_lyric_layer(ws, i, layer) {
                continue;
            }
            let active = ws
                .clip_matrix
                .active_slot_per_layer
                .get(layer as usize)
                .copied()
                .flatten()
                .and_then(|id| ws.clip_matrix.slots.get(id as usize))
                .filter(|slot| {
                    slot.active
                        && slot.layer == layer
                        && slot.media_path.is_some()
                        && ws.slot_role_compatible(layer, slot.column)
                })
                .map(|slot| (layer, slot.column));
            if let Some((key, (w, h, frame))) =
                active.and_then(|key| self.playback.frame(key).map(|v| (key, v)))
            {
                if self.active_tex_slots[i] != Some(key) || updates.frames.contains(&key) {
                    self.program_reuse.invalidate_layer(i);
                    let promoted = self.media_preview == Some(key)
                        && ws
                            .clip_transport(key)
                            .is_some_and(|t| self.playback.frame_ready(key, t.generation))
                        && self.renderer.try_promote_cue_texture(i, *w, *h, frame);
                    if promoted {
                        self.media_preview = None;
                    }
                    self.texture_upload_pending |= !promoted;
                    self.active_tex_slots[i] = (promoted
                        || self.renderer
                            .try_upload_decoded_layer_texture(i, *w, *h, frame))
                    .then_some(key);
                    if self.active_tex_slots[i].is_none() {
                        self.media_notice = Some(format!("Media frame rejected: {w}×{h}"));
                    }
                }
            } else if active.is_none()
                || self.active_tex_slots[i] != active
                || active.is_some_and(|key| {
                    self.playback.error(key).is_some() || ws.is_column_file_launch(key)
                })
            {
                // A same-pad seek can retain its texture, but a column GO
                // must not mix this row's old phase with siblings' frame 0.
                // The previous composite, not a stale row, covers that wait.
                self.renderer.set_layer_use_texture(i, false);
                self.active_tex_slots[i] = None;
            }
        }
        // Disabling sampling alone pins both CPU and GPU copies, including
        // a disconnected capture. Release them on unbind, not during seeks.
        for (i, previous) in previous_slots.into_iter().enumerate() {
            if previous != self.active_tex_slots[i] {
                self.program_reuse.invalidate_layer(i);
            }
            if previous.is_some() && self.active_tex_slots[i].is_none() {
                self.renderer.clear_layer_texture(i);
            }
        }
        let lyric_preview = self.sync_lyric_preview(ws);
        self.lyric_textures.warm_deck(ws, &mut self.media_notice);
        if lyric_preview {
            return;
        }
        let selected = ws.arena.selected_clip.filter(|&(l, c)| {
            ws.arena.audition.draft.is_none()
                && !ws.arena.show_test_card
                && !self.active_tex_slots.contains(&Some((l, c)))
                && live != Some(l)
                && ws.slot_role_compatible(l, c)
                && ws
                    .clip_matrix
                    .slot(l, c)
                    .is_some_and(|slot| slot.media_path.is_some())
        });
        if let Some(key) = selected {
            if self.playback.frame(key).is_none() {
                if self.media_preview.take().is_some() {
                    self.renderer.clear_cue_texture();
                }
            } else if self.media_preview != Some(key) || updates.frames.contains(&key) {
                // The independent preview texture does not affect Program.
                self.texture_upload_pending = true;
                self.media_preview = self.playback.frame(key).and_then(|(w, h, frame)| {
                    self.renderer
                        .upload_decoded_cue_texture(*w, *h, frame)
                        .then_some(key)
                });
            }
        } else if self.media_preview.take().is_some() {
            self.renderer.clear_cue_texture();
        }
    }

    pub fn adapter_name(&self) -> &str {
        self.renderer.adapter_name()
    }

    pub fn backend_name(&self) -> &str {
        self.renderer.backend_name()
    }

    pub fn driver_info(&self) -> &str {
        self.renderer.driver_info()
    }

    /// The actual published Program image is black, whether by an operator
    /// blackout or a failed realtime draw. Do not paint test labels over it.
    pub fn program_black(&self) -> bool {
        self.program_black
    }

    /// True during a failed Program draw, including a guarded hold. A
    /// requested black frame and a normal operator freeze are not faults.
    pub fn program_fault(&self) -> bool {
        self.program_retry.is_some()
    }

    pub fn is_gpu_accelerated(&self) -> bool {
        self.renderer.is_gpu_accelerated()
    }

    /// Drains stale streaming `Arc<RenderImage>` handles through `window.drop_image` BEFORE
    /// `img(new_arc)` paints the next frame, guaranteeing bounded VRAM without atlas leaks.
    pub fn flush_dropped_images(&mut self, window: &mut Window) {
        self.monitors.prepare(
            [self.program_image.as_ref(), self.preview_image.as_ref()],
            &mut self.pending_drops,
        );
        for old in self.pending_drops.drain(..) {
            let _ = window.drop_image(old);
        }
        self.remember_presented();
    }

    fn remember_presented(&mut self) {
        self.presented.clear();
        self.presented.extend(
            [
                &self.program_image,
                &self.held_under_blackout,
                &self.preview_image,
                &self.input_monitor,
                &self.splash_hero_image,
                &self.splash_backdrop_image,
            ]
            .into_iter()
            .chain(&self.starter_thumbs)
            .chain(&self.fx_thumbs)
            .chain(self.matrix_thumbs.iter().flatten())
            .flatten()
            .chain(self.custom_thumbs.values())
            .chain(self.storyboard.visible())
            .chain(self.auto_bus.image.as_ref())
            .map(|image| image.id),
        );
    }

    /// Call after input polling even without external outputs: the F8 monitor
    /// can keep replacing thumbnails while Studio is minimized. Only images
    /// from the last paint may need a later `window.drop_image` for the atlas.
    pub(super) fn retire_unpresented(&mut self) {
        self.pending_drops
            .retain(|image| self.presented.contains(&image.id));
    }

    /// Renders the Splash Screen live `wgpu` showcase frames (`ObsidianMonolith` backdrop +
    /// `ObsidianMonolith` × `PrismBeams` hero composite).
    pub fn render_splash_assets(&mut self, time_sec: f32) {
        let backdrop_frame = self.renderer.render_thumbnail(
            StarterShader::ObsidianMonolith,
            time_sec,
            0.25,
            PREVIEW_WIDTH,
            PREVIEW_HEIGHT,
        );
        if let Some(new_img) = bgra_frame_to_render_image(backdrop_frame) {
            if let Some(prev) = self.splash_backdrop_image.replace(new_img) {
                self.pending_drops.push(prev);
            }
        }

        let mut hero_params = StageCompositeParams {
            layer_order: [0, 1, 2, 3],
            time_sec,
            beat_phase: 0.25,
            fft_low: 0.72,
            fft_mid: 0.56,
            fft_high: 0.48,
            master_opacity: 1.0,
            crossfader: 0.5,
            blackout: false,
            global_bypass: false,
            transition_mix: 0.0,
            preview_shader: None,
            layers: [LayerRenderInput::default(); 4],
            fx: FxChainInput {
                bloom_intensity: 0.85,
                chroma_enabled: true,
                chroma_sat: 1.15,
                ..Default::default()
            },
        };
        hero_params.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::ObsidianMonolith,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            ..Default::default()
        };
        hero_params.layers[1] = LayerRenderInput {
            active: true,
            shader: StarterShader::PrismBeams,
            opacity: 0.78,
            blend: BlendModeGpu::Screen,
            ..Default::default()
        };
        hero_params.layers[2] = LayerRenderInput {
            active: true,
            shader: StarterShader::CausticGlass,
            opacity: 0.36,
            blend: BlendModeGpu::Screen,
            ..Default::default()
        };

        let hero_frame = self
            .renderer
            .render_procedural(&hero_params, HERO_SIZE[0], HERO_SIZE[1]);
        if let Some(new_hero) = bgra_frame_to_render_image(hero_frame) {
            if let Some(prev) = self.splash_hero_image.replace(new_hero) {
                self.pending_drops.push(prev);
            }
        }
    }

    /// Pure Program snapshot for offline checks and external integrations.
    pub fn build_composite_params(
        ws: &StudioWorkspace,
        _telemetry: &TelemetryBank,
        time_sec: f32,
    ) -> StageCompositeParams {
        program::scene(ws, time_sec, None, None, None)
    }

    fn scene(
        &self,
        ws: &StudioWorkspace,
        time: f32,
        cue: Option<Key>,
        draft: Option<&[crate::workspace::ArenaEffectSlot]>,
    ) -> StageCompositeParams {
        let mut scene = self.base_scene(ws, time, cue, draft);
        program::apply_live_drums(ws, &mut scene);
        scene
    }

    fn base_scene(
        &self,
        ws: &StudioWorkspace,
        time: f32,
        cue: Option<Key>,
        draft: Option<&[crate::workspace::ArenaEffectSlot]>,
    ) -> StageCompositeParams {
        self.source_scene(ws, time, cue, draft, None)
    }

    fn source_scene(
        &self,
        ws: &StudioWorkspace,
        time: f32,
        cue: Option<Key>,
        draft: Option<&[crate::workspace::ArenaEffectSlot]>,
        shot: Option<auto_preview::Shot>,
    ) -> StageCompositeParams {
        let live = self.live_stage_layer(ws);
        let mut scene = if let Some(shot) = shot {
            let mut scene = program::timeline_scene(ws, shot, self.audio_signal, &self.audio_motion);
            shot.apply(&mut scene);
            scene
        } else {
            program::base_scene(
                ws, time, live, cue, draft, self.audio_signal, self.practice_pulse,
                Some(&self.audio_motion),
            )
        };
        if ws.arena.show_test_card {
            return scene;
        }
        for (index, model) in STAGE_LAYERS.into_iter().enumerate() {
            if live == Some(model) {
                // Live input owns this row even when its upload failed. Do
                // not reveal the old texture or the default generator.
                scene.layers[index].active &=
                    self.active_tex_slots[index] == Some((model, u16::MAX));
                continue;
            }
            if cue.is_some_and(|(l, _)| l == model) {
                continue;
            }
            let active = ws.clip_matrix.active_slot_per_layer[model as usize]
                .and_then(|id| ws.clip_matrix.slots.get(id as usize));
            if active.is_some_and(|slot| {
                (slot.media_path.is_some() || slot.lyrics.is_some())
                    && self.active_tex_slots[index] != Some((model, slot.column))
            }) {
                // Never substitute a demo shader or stale texture for a pending frame.
                scene.layers[index].active = false;
            }
        }
        scene
    }

    /// Do not start a timed transition to a file until the first real frame.
    pub fn cue_ready(&self, ws: &StudioWorkspace) -> bool {
        if self.phrase_auditioning() {
            return false;
        }
        if self.program_retry.is_some() || self.preview_retry.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        let Some(key) = ws.arena.selected_clip else {
            return false;
        };
        let Some(idx) = STAGE_LAYERS.iter().position(|&layer| layer == key.0) else {
            return false;
        };
        if ws.arena.show_test_card
            || self.live_stage_layer(ws) == Some(key.0)
            || !ws.can_trigger_remote_clip(key.0, key.1)
        {
            return false;
        }
        if self.holding_for_media_failure() {
            // Program is a saved composite, not a live layer in Preview.
            // A hidden pad or an FX-only TAKE would dissolve it to an empty
            // scene and then snap back. The rescue needs a routed picture.
            let mut route = ws.picture_route();
            route.project_pad(idx, Some(key.1), 1.);
            if !route.visible_if(ws, idx, None, false) {
                return false;
            }
        }
        ws.clip_matrix.slot(key.0, key.1).is_some_and(|slot| {
            slot.media_path.is_none()
                || (self.playback.frame_ready(key, slot.transport.generation)
                    && (self.active_tex_slots[idx] == Some(key) || self.media_preview == Some(key)))
        })
    }

    // Only the compatibility preset may fall back to software in the UI.
    // A short or sentinel-sized readback is never a valid TAKE candidate.
    fn draw_frame(
        &mut self,
        scene: &StageCompositeParams,
        warp: &SliceWarpInput,
        size: [u32; 2],
        cue: Option<(usize, bool)>,
    ) -> Option<RenderedFrame> {
        // The compatibility Program may be smaller than a HiDPI Preview.
        // Never retry a large failed GPU readback on the UI software path.
        let large_preview = size[0] * size[1] > HERO_SIZE[0] * HERO_SIZE[1];
        let frame = if self.program_size != HERO_SIZE || large_preview {
            self.renderer.try_render_realtime(scene, warp, size, cue)?
        } else if let Some((layer, media)) = cue {
            self.renderer.render_cue(scene, warp, layer, media, size)?
        } else {
            self.renderer
                .render_composite_with_warp(scene, warp, size[0], size[1])
        };
        exact_frame(frame, size)
    }

    fn preview_size(&self) -> [u32; 2] {
        crate::workspace::monitor_size(
            self.program_size,
            self.quality.size(self.renderer.supports_gpu_size(1280, 720)),
        )
    }

    fn preview_plan(&mut self, ws: &StudioWorkspace, time: f32) -> Option<PreviewPlan> {
        let (mut candidate, size, cue) = if let Some(draft) = &ws.arena.audition.draft {
            // Blackout and freeze apply to Program only.
            let draft = (!ws.arena.audition.compare).then_some(draft.as_slice());
            (self.scene(ws, time, None, draft), self.program_size, None)
        } else {
            let key = ws.arena.selected_clip?;
            let idx = STAGE_LAYERS.iter().position(|&l| l == key.0)?;
            let slot = ws.clip_matrix.slot(key.0, key.1)?;
            let size = if ws.arena.take_active {
                self.program_size
            } else {
                self.preview_size()
            };
            let cue = if slot.lyrics.is_some() {
                self.lyric_preview_binding(ws)?.then_some((idx, true))
            } else {
                if !self.cue_ready(ws) {
                    return None;
                }
                (self.active_tex_slots[idx] != Some(key))
                    .then_some((idx, slot.media_path.is_some()))
            };
            (self.scene(ws, time, Some(key), None), size, cue)
        };
        let preview_pad = ws.arena.selected_clip.filter(|_| ws.arena.audition.draft.is_none());
        self.source_history.apply(ws, preview_pad, &mut candidate);
        candidate.blackout = false;
        Some(PreviewPlan {
            scene: candidate,
            size,
            cue,
            ordinary: !ws.arena.take_active && ws.arena.audition.draft.is_none(),
        })
    }

    // Keep the final mix at native resolution. Only the operator's B
    // monitor may be reduced. Odd aspect ratios never get stretched.
    fn take_monitor([w, h]: [u32; 2]) -> Option<[u32; 2]> {
        [2, 4].into_iter().find_map(|scale| {
            let pixels = u64::from(w / scale) * u64::from(h / scale);
            (w % scale == 0 && h % scale == 0 && pixels > 0 && pixels <= 1280 * 720)
                .then_some([w / scale, h / scale])
        })
    }

    fn fast_take(
        &mut self,
        params: &StageCompositeParams,
        plan: Option<&PreviewPlan>,
        warp: &SliceWarpInput,
        progress: f32,
        visible: bool,
        monitor: Option<[u32; 2]>,
    ) -> Option<(RenderedFrame, Option<RenderedFrame>, Option<RenderedFrame>, bool)> {
        let plan = plan?;
        let size = self.program_size;
        if plan.ordinary
            || plan.size != size
            || u64::from(size[0]) * u64::from(size[1]) < 1920 * 1080
            || !self.renderer.is_gpu_accelerated()
        {
            return None;
        }
        let proxy = if visible { Some(Self::take_monitor(size)?) } else { None };
        let (main, small, desk, mixed) = self.renderer.try_render_realtime_take_monitored(
            params, &plan.scene, warp, size, plan.cue, Self::mix_weight(progress), proxy, monitor,
        )?;
        let main = exact_frame(main, size)?;
        let small = small.zip(proxy).and_then(|(frame, size)| exact_frame(frame, size));
        if !mixed {
            // B failed. The renderer has already recovered A, unmodified.
            // Reject the candidate and let the transport cancel the TAKE.
            self.preview_retry = Some(Instant::now() + GPU_RETRY);
            self.media_notice = Some("预监渲染失败，保留原画面 · 2 秒后重试".into());
            return Some((main, None, None, false));
        }
        if visible && small.is_none() {
            return None;
        }
        let desk = desk.zip(monitor).and_then(|(frame, size)| exact_frame(frame, size));
        Some((main, small, desk, true))
    }

    /// Submit both hardware passes before waiting for Program readback.
    /// The legacy preset keeps its software fallback. A held Program costs
    /// no draw; a missing operator proxy never counts as an output failure.
    fn draw_monitors(
        &mut self,
        program: Option<&StageCompositeParams>,
        preview: Option<PreviewPlan>,
        warp: &SliceWarpInput,
        monitor: Option<[u32; 2]>,
    ) -> (Option<RenderedFrame>, Option<RenderedFrame>, Option<RenderedFrame>) {
        let size = self.program_size;
        let (main, mut frame, proxy) = if let Some(scene) = program.filter(|_| size != HERO_SIZE) {
            let plan = preview.as_ref().map(|p| (&p.scene, p.size, p.cue));
            let (main, candidate, reduced) = self.renderer.try_render_realtime_monitored(
                scene, warp, size, plan, monitor,
            );
            (
                main.and_then(|f| exact_frame(f, size)),
                candidate.zip(plan).and_then(|(f, (_, s, _))| exact_frame(f, s)),
                reduced.zip(monitor).and_then(|(f, s)| exact_frame(f, s)),
            )
        } else {
            let main = program.and_then(|p| self.draw_frame(p, warp, size, None));
            let frame = preview.as_ref().and_then(|p| self.draw_frame(&p.scene, warp, p.size, p.cue));
            (main, frame, None)
        };
        if program.is_some() && main.is_none() {
            // A Preview from a failed Program submission is not a TAKE target.
            return (None, None, None);
        }
        let Some(next) = preview else {
            return (main, None, proxy);
        };
        let small = crate::workspace::monitor_size(size, [PREVIEW_WIDTH, PREVIEW_HEIGHT]);
        if frame.is_none() && next.ordinary && next.size != small {
            // A smaller monitor can recover independently. Never feed those
            // pixels to the dissolve or substitute them for Program.
            self.quality.reject_target();
            frame = self.draw_frame(&next.scene, warp, small, next.cue);
        }
        if frame.is_none() && !self.phrase_auditioning() {
            self.preview_retry = Some(Instant::now() + GPU_RETRY);
            self.media_notice = Some(format!(
                "预览 {}×{} 渲染失败 · 2 秒后重试",
                next.size[0], next.size[1]
            ));
        }
        (main, frame, proxy)
    }

    #[cfg(test)]
    fn preview_frame(
        &mut self,
        ws: &StudioWorkspace,
        time: f32,
        warp: &SliceWarpInput,
    ) -> Option<RenderedFrame> {
        let preview = self.preview_plan(ws, time);
        self.draw_monitors(None, preview, warp, None).1
    }

    // Compare may borrow the very same atlas entry as Program. Only the
    // owning Program / held slot should retire it when that happens.
    fn retire_preview(&mut self) {
        self.clear_fx_receipt();
        self.ordinary_preview = None;
        let Some(old) = self.preview_image.take() else {
            return;
        };
        if ![&self.program_image, &self.held_under_blackout]
            .into_iter()
            .flatten()
            .any(|owner| Arc::ptr_eq(owner, &old))
        {
            self.pending_drops.push(old);
        }
    }

    fn mix_weight(progress: f32) -> u16 {
        (smoothstep(0., 1., progress) * 256.).round() as u16
    }

    // Weights sum to 256, so even two white pixels top out at 65408.
    // Keep the same rounding in the in-place and immutable-source paths.
    #[inline]
    fn mix_channel(a: u8, b: u8, mix: u16) -> u8 {
        ((u16::from(a) * (256 - mix) + u16::from(b) * mix + 128) >> 8) as u8
    }

    // The held rescue image can still be referenced in the output delay.
    // Write the result once rather than cloning 32 MiB and then mixing it.
    fn rescue_dissolve(
        base: &[u8],
        cue: &RenderedFrame,
        size: [u32; 2],
        progress: f32,
    ) -> Option<RenderedFrame> {
        if [cue.width, cue.height] != size
            || cue.bgra.len() != base.len()
            || base.len() != size[0] as usize * size[1] as usize * 4
        {
            return None;
        }
        let mix = Self::mix_weight(progress);
        let bgra = match mix {
            0 => base.to_vec(),
            256 => cue.bgra.clone(),
            _ => base.iter().zip(&cue.bgra)
                .map(|(&a, &b)| Self::mix_channel(a, b, mix))
                .collect(),
        };
        Some(RenderedFrame { width: size[0], height: size[1], bgra })
    }

    /// Crossfade the two *final* frames. The preview contains the entire
    /// candidate scene, not a bare shader that replaces unrelated layers.
    fn dissolve(out: &mut RenderedFrame, cue: &RenderedFrame, progress: f32) {
        if (out.width, out.height) != (cue.width, cue.height) || cue.bgra.len() != out.bgra.len() {
            return;
        }
        let mix = Self::mix_weight(progress);
        match mix {
            0 => return,
            256 => return out.bgra.copy_from_slice(&cue.bgra),
            _ => {}
        }
        for (dst, &src) in out.bgra.iter_mut().zip(&cue.bgra) {
            *dst = Self::mix_channel(*dst, src, mix);
        }
    }

    /// Render Program and Preview, then service at most one visible poster miss.
    pub fn render_tick(
        &mut self,
        ws: &StudioWorkspace,
        _telemetry: &TelemetryBank,
        time_sec: f32,
        freeze_program: bool,
    ) {
        self.compose(ws, time_sec, freeze_program, true, false);
    }

    /// Called only on a minimized desk between zero-subscriber heartbeats.
    /// Decoders, cues and live textures need their usual polling and upload
    /// sequence. Restrict the shortcut to purely procedural pictures so no
    /// write_texture can accumulate waiting for the next command submission.
    pub(super) fn rest_unused_program(&mut self, ws: &StudioWorkspace, time: f32) -> bool {
        let media = |slot: &crate::workspace::ClipSlot| {
            slot.media_path.is_some() || slot.offline_path.is_some() || slot.lyrics.is_some()
        };
        let arena = &ws.arena;
        if self.program_image.is_none()
            || self.program_size != arena.program_size()
            || self.program_retry.is_some() || self.preview_retry.is_some()
            || self.program_black || self.held_under_blackout.is_some()
            || self.waiting_for_scene() || self.scene_gate.rescue_from.is_some()
            || self.media_notice.is_some() || self.live_input.is_some()
            || self.media_preview.is_some() || self.active_tex_slots.iter().any(Option::is_some)
            || arena.freeze_hold || arena.blackout || arena.show_test_card
            || arena.master_opacity <= 0. || arena.take_active
            || arena.audition.draft.is_some() || self.phrase_auditioning()
            || STAGE_LAYERS.iter().any(|&layer| ws.running_slot(layer).is_some_and(media))
            || arena.selected_clip.and_then(|(l,c)|ws.clip_matrix.slot(l,c)).is_some_and(media)
        {
            return false;
        }
        // The envelope continues to decay between two rendered frames.
        self.audio_motion.advance(self.audio_signal, time, arena.beat_response.sensitivity);
        self.retire_unpresented();
        true
    }

    /// The output clock is independent of repaint callbacks. Keep TAKE
    /// candidates alive off-screen, not idle preview and thumbnail work.
    pub(super) fn output_tick(&mut self, ws: &StudioWorkspace, time_sec: f32, visible: bool) {
        self.compose(ws, time_sec, ws.arena.freeze_hold, visible, true);
        self.retire_unpresented();
    }

    // Launch normally leaves the on-air pad selected. A second render of
    // that exact scene costs a full FX pass and another GPU readback. Match
    // texture bindings separately: they are not part of the scene uniforms.
    fn mirrors_program(
        &self,
        ws: &StudioWorkspace,
        params: &StageCompositeParams,
        plan: &PreviewPlan,
        monitor: Option<[u32; 2]>,
    ) -> bool {
        let [w, h] = monitor.unwrap_or(self.program_size);
        if !plan.ordinary || w < plan.size[0] || h < plan.size[1] || plan.scene != *params {
            return false;
        }
        let Some((layer, column)) = ws.arena.selected_clip else {
            return false;
        };
        let matrix = &ws.clip_matrix;
        if !matrix.slot(layer, column).is_some_and(|slot| {
            slot.active && matrix.active_slot_per_layer[layer as usize] == Some(slot.id)
        }) {
            return false;
        }
        match plan.cue {
            None => true,
            Some((i, false)) => !self.renderer.layer_use_texture(i),
            Some((_, true)) => false,
        }
    }

    fn compose(
        &mut self,
        ws: &StudioWorkspace,
        time_sec: f32,
        freeze_program: bool,
        visible: bool,
        output: bool,
    ) {
        let t0 = Instant::now();
        self.storyboard.begin(ws);
        self.retire_preview();
        let size = ws.arena.program_size();
        if size != self.program_size {
            // Never carry a held or black frame across a size change.
            self.pending_drops.extend(self.program_image.take());
            self.pending_drops.extend(self.held_under_blackout.take());
            self.release_previous_targets(size);
            self.program_size = size;
            self.scene_gate = Default::default();
            self.program_retry = None;
            self.preview_retry = None;
            self.program_black = false;
        }
        self.sync_media(ws, visible, output);
        // Advance once, not once per Preview/Program/transition render.
        self.audio_motion.advance(self.audio_signal, time_sec, ws.arena.beat_response.sensitivity);
        let shot = self.auto_program_shot(ws);
        let auto_fade = shot.is_some() && self.auto_fading() && !freeze_program;
        let mut params = self.source_scene(ws, time_sec, None, None, shot);
        self.source_history.apply(ws, None, &mut params);
        let dry_fx = if self.phrase_auditioning() { Some(params.fx) } else { None };
        program::apply_live_drums(ws, &mut params);

        let warp = SliceWarpInput {
            enabled: ws.arena.slice_warp_enabled,
            corners: ws.arena.slice_corners,
            edge_blend: if ws.arena.slice_warp_enabled {
                ws.arena.edge_blend_4
            } else {
                [0.0; 4]
            },
            gamma: ws.arena.edge_blend_gamma,
        };
        self.renderer.set_slice_warp(warp);
        let loading = self.stage_scene(ws, &params, freeze_program, Instant::now());
        // Blackout temporarily disables the gate, but a frozen rescue
        // dissolve still needs its original base for resume or cancellation.
        if !loading && !freeze_program {
            self.scene_gate.rescue_from = None;
        } else if !ws.arena.take_active && !freeze_program {
            // A cancelled rescue TAKE must not leave a partial dissolve on air.
            if let Some(source) = self.scene_gate.rescue_from.take() {
                self.pending_drops.extend(self.program_image.replace(source));
            }
        }

        // Blackout always wins over freeze, including on the external outputs.
        // Keep at most one hidden frame to restore the held image on release.
        if !freeze_program {
            self.pending_drops.extend(self.held_under_blackout.take());
        } else if params.blackout && !self.program_black {
            self.held_under_blackout = self.program_image.take();
        } else if !params.blackout && self.program_black {
            if let Some(held) = self.held_under_blackout.take() {
                self.pending_drops.extend(self.program_image.replace(held));
                self.program_black = false;
            }
        }
        // Freeze captures what was actually published, even a fallback
        // black. Expiry of a retry timer must never take a new source live.
        let redraw = self.program_image.is_none()
            || (!freeze_program
                && (self.program_black != params.blackout || (!loading && !params.blackout)));
        if redraw && !params.blackout && self.program_retry.is_some_and(|at| t0 >= at) {
            self.program_retry = None;
        }
        if self.preview_retry.is_some_and(|at| t0 >= at) {
            self.preview_retry = None;
        }
        let draw_program = redraw && !params.blackout && self.program_retry.is_none();
        // Revalidate on the output clock too: a TAKE, warning or mode
        // switch can land between the operator tick and this submission.
        let rehearsal = dry_fx.and_then(|fx| {
            let ready = visible && draw_program && !freeze_program && !loading;
            self.phrase_plan(ws, &params, fx, ready)
        });
        let isolated = rehearsal.is_some();
        let compare = draw_program
            && !freeze_program
            && !loading
            && !ws.arena.take_active
            && ws.arena.audition.draft.is_some()
            && ws.arena.audition.compare;
        let plan = if isolated {
            rehearsal
        } else if (!visible && !ws.arena.take_active)
            || compare
            || self.program_retry.is_some()
            || self.preview_retry.is_some()
        {
            None
        } else {
            self.preview_plan(ws, time_sec)
        };
        // During a TAKE only the GPU blend can provide a final monitor.
        // Never use the pre-mix proxy from the ordinary two-scene path.
        let mut monitor = if visible && draw_program && !auto_fade {
            self.monitors.request(size)
        } else {
            None
        };
        let mirror = draw_program
            && !auto_fade
            && !freeze_program
            && !loading
            && plan
                .as_ref()
                .is_some_and(|p| self.mirrors_program(ws, &params, p, monitor));
        // Keep the ordinary delivery clock, but don't draw, map and upload
        // another UHD image for a repeated texture. B is still independent.
        let reusable = draw_program
            && !auto_fade
            && !freeze_program
            && !loading
            && !ws.arena.take_active
            && !ws.arena.show_test_card
            && ws.arena.audition.draft.is_none()
            && !isolated
            && self.preview_retry.is_none()
            && self.texture_scene(&params);
        let reused = self.program_reuse.prepare(
            self.program_image.as_deref(),
            reusable.then_some(&params),
            warp,
            monitor,
        );
        let take = if draw_program
            && ws.arena.take_active
            && !freeze_program
            && !loading
            && !ws.arena.show_test_card
            && ws.arena.audition.draft.is_none()
            && !isolated && !compare && !mirror
        {
            self.fast_take(&params, plan.as_ref(), &warp, ws.arena.take_mix, visible, monitor)
        } else {
            None
        };
        let (mut program, preview, proxy, gpu_mixed) = match take {
            Some((frame, cue, desk, mixed)) => (Some(frame), cue, desk, mixed),
            None => {
                if ws.arena.take_active { monitor = None; }
                let mut preview = plan.filter(|_| !mirror);
                let draw = reuse::Program::schedule(
                    draw_program.then_some(&params),
                    reused,
                    preview.as_mut(),
                    size,
                    &warp,
                    monitor,
                );
                let (a, b, proxy) = self.draw_monitors(draw, preview, &warp, monitor);
                (a, b, proxy, false)
            }
        };
        // Media or a preview can keep uploading behind a frozen/cached
        // Program, including while minimized. Flush the pending GPU writes
        // if neither render submitted them; no readback or device wait.
        if std::mem::take(&mut self.texture_upload_pending) && program.is_none() && preview.is_none() {
            self.renderer.flush_texture_uploads();
        }
        // Only an ordinary Preview may be consumed by rescue, TAKE or
        // quality feedback below. Route private frames directly to the desk.
        let (preview, phrase_frame) = if isolated {
            if preview.is_none() {
                self.stop_phrase_audition();
            }
            (None, preview)
        } else {
            (preview, None)
        };
        let share_program = (compare || mirror) && (program.is_some() || reused);
        let missed = draw_program && !reused && program.is_none();
        if missed {
            self.program_retry = Some(Instant::now() + GPU_RETRY);
        }
        let hold_retry = self.program_fault()
            && !self.program_black
            && self.program_image.is_some()
            && (freeze_program || self.scene_gate.can_cover_retry(&params));
        if missed {
            let fallback = if hold_retry { "保留上一帧" } else { "已切黑" };
            self.media_notice = Some(format!(
                "主画面 {}×{} 渲染失败，{fallback} · 2 秒后重试",
                size[0], size[1]
            ));
        }
        let rescuing = loading && ws.arena.take_active && !freeze_program && !params.blackout
            && ws.arena.audition.draft.is_none() && preview.is_some();
        if rescuing {
            // Dissolve from the *same* held pixels at every step, never a
            // black render of the failed file or the previous mixed frame.
            if let (Some(base), Some(cue)) = (&self.program_image, &preview) {
                let source = self.scene_gate.rescue_from.get_or_insert_with(|| base.clone());
                program = source.as_bytes(0).and_then(|pixels| {
                    Self::rescue_dissolve(pixels, cue, size, ws.arena.take_mix)
                });
            }
        }
        let published = program.is_some() || reused;
        if let Some(mut frame) = program {
            if auto_fade && !loading && !rescuing {
                self.auto_fade(&mut frame);
            }
            if let Some(candidate) = preview.as_ref().filter(|_| {
                !rescuing && !gpu_mixed && ws.arena.take_active && !freeze_program
                    && ws.arena.audition.draft.is_none()
            }) {
                Self::dissolve(&mut frame, candidate, ws.arena.take_mix);
            }
            self.program_black = false;
            self.pending_drops.extend(std::mem::replace(
                &mut self.program_image,
                bgra_frame_to_render_image(frame),
            ));
            if reusable {
                self.program_reuse.publish(self.program_image.as_deref());
            }
            self.monitors.stage(
                self.program_image.as_ref(),
                monitor,
                proxy.and_then(bgra_frame_to_render_image),
            );
        } else if (params.blackout || (self.program_fault() && !hold_retry))
            && (!self.program_black || self.program_image.is_none())
        {
            // Reuse one opaque, correctly sized image throughout the outage.
            let black = [0, 0, 0, 255].repeat((size[0] * size[1]) as usize);
            self.pending_drops.extend(std::mem::replace(
                &mut self.program_image,
                bgra_bytes_to_render_image(size[0], size[1], black),
            ));
            self.program_black = true;
        }
        if published && !rescuing {
            self.lyric_textures.record_frame(&params);
            let live = self.live_stage_layer(ws);
            self.scene_gate.record_program(&params, ws.arena.show_test_card, live);
            if !loading && !freeze_program {
                self.record_composition(ws, &params);
            }
        }
        // Compare can borrow Program too, but only a fresh exact mirror
        // represents the selected pad. A missing draw never inherits a stamp.
        let candidate_drawn = preview.is_some() || (mirror && share_program);
        if candidate_drawn
            && !(mirror && reused)
            && !ws.arena.take_active
            && ws.arena.audition.draft.is_none()
        {
            self.quality.observe(t0.elapsed().as_secs_f32() * 1000.);
        }
        self.preview_image = if share_program {
            self.program_image.clone()
        } else {
            phrase_frame.or(preview).and_then(bgra_frame_to_render_image)
        };
        if ws.arena.audition.draft.is_some() && !isolated && (candidate_drawn || share_program) {
            self.record_fx_frame(ws);
        } else if candidate_drawn && !isolated && !compare {
            // B may be a reduced monitor of a real TAKE. Its serial and
            // active flag prevent reuse as a new ordinary preview.
            self.ordinary_preview = preview_stamp::Stamp::current(self, ws);
        }

        // Consume (and forget) the previous paint's requests even when
        // minimized. A new paint will ask again for any still-missing image.
        let requests = self.thumb_requests.take();
        if !visible || self.program_retry.is_some() || self.preview_retry.is_some() {
            self.last_render_ms = t0.elapsed().as_secs_f32() * 1000.;
            return;
        }
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let on_air = ws.mode == crate::workspace::StudioMode::OnAir;
        if (requests.library != 0 || requests.slots != [0; 5])
            && !self.waiting_for_scene()
            && !ws.arena.take_active
            && self.next_thumb_at.is_none_or(|at| t0 >= at)
        {
            // Never block the first window paint with a deck-wide warmup.
            // At most one synchronous readback, after both monitors.
            if let Some(job) = requests
                .jobs(ws)
                .find(|&job| self.builtin_image(job).is_none())
            {
                self.draw_builtin(job, time_sec, ws.arena.beat_phase);
                // Throttle slow devices too, but never starve a deck just
                // because every Program readback takes longer than 12 ms.
                let slow = t0.elapsed() >= Duration::from_millis(12);
                self.next_thumb_at = match (on_air, slow) {
                    (true, true) => Some(Instant::now() + Duration::from_millis(500)),
                    (true, false) => Some(Instant::now() + Duration::from_millis(120)),
                    (false, true) => Some(Instant::now() + Duration::from_millis(50)),
                    (false, false) => None,
                };
            }
        }
        self.last_render_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    /// Explicit screenshot/self-check only: capture may read the very first
    /// presented frame. Fill just this page and any requested library tiles.
    pub(crate) fn prime_capture_thumbnails(&mut self, ws: &StudioWorkspace, time_sec: f32) {
        if self.program_retry.is_some() || self.preview_retry.is_some() {
            return;
        }
        let mut requests = self.thumb_requests.take();
        requests.slots.fill(u64::MAX);
        for job in requests.jobs(ws) {
            if self.builtin_image(job).is_none() {
                self.draw_builtin(job, time_sec, ws.arena.beat_phase);
            }
        }
    }

    fn builtin_image(&self, job: BuiltinThumb) -> Option<&Arc<RenderImage>> {
        match job {
            BuiltinThumb::Shader(id) => self.starter_thumbs[usize::from(id)].as_ref(),
            BuiltinThumb::Fx(id) => self.fx_thumbs.get(usize::from(id))?.as_ref(),
            BuiltinThumb::Variant(idx) => {
                let (layer, col, ..) = STARTER_SLOT_LAYOUT[idx];
                self.matrix_thumbs[usize::from(layer)][usize::from(col)].as_ref()
            }
        }
    }

    fn draw_builtin(&mut self, job: BuiltinThumb, time_sec: f32, beat_phase: f32) {
        match job {
            BuiltinThumb::Shader(id) => self.update_thumb(id, time_sec, beat_phase),
            BuiltinThumb::Fx(id) => self.update_fx_thumb(id, time_sec, beat_phase),
            BuiltinThumb::Variant(idx) => {
                let (layer, col, id, _) = STARTER_SLOT_LAYOUT[idx];
                self.update_matrix_thumb(
                    usize::from(layer),
                    usize::from(col),
                    id,
                    idx as u32,
                    time_sec,
                    beat_phase,
                );
            }
        }
    }

    /// Scene library tiles request the canonical shader, not a matrix variant.
    pub(crate) fn starter_thumb(&self, id: u8) -> Option<Arc<RenderImage>> {
        let image = self.starter_thumbs.get(usize::from(id))?;
        if image.is_none() {
            let mut requests = self.thumb_requests.get();
            requests.library |= 1 << id;
            self.thumb_requests.set(requests);
        }
        image.clone()
    }

    pub fn slot_thumb(
        &self,
        layer: usize,
        col: usize,
        shader_id: u8,
        fx_kind: Option<EffectClipKind>,
    ) -> Option<Arc<RenderImage>> {
        // A just-cleared movie may still have a cached image at this address.
        if fx_kind.is_none() {
            if let Some(custom) = self.custom_thumbs.get(&(layer as u16, col as u16)) {
                return Some(custom.clone());
            }
        }
        let job = BuiltinThumb::for_slot(layer, col, shader_id, fx_kind)?;
        if let Some(image) = self.builtin_image(job) {
            return Some(image.clone());
        }
        let mut requests = self.thumb_requests.get();
        requests.request_slot(layer, col);
        self.thumb_requests.set(requests);
        // A previously cached shader is an acceptable temporary substitute
        // only for its own variant, never for an effect or a file.
        if matches!(job, BuiltinThumb::Variant(_)) {
            return self.starter_thumbs[usize::from(shader_id % SHADER_COUNT)].clone();
        }
        None
    }

    fn update_matrix_thumb(
        &mut self,
        layer: usize,
        col: usize,
        shader_idx: u8,
        variant_seed: u32,
        time_sec: f32,
        beat_phase: f32,
    ) {
        let seed_f = (variant_seed as f32) * 1.37 + 0.19;
        let frame = self.renderer.render_thumbnail_variant(
            shader_from_id(shader_idx),
            time_sec,
            beat_phase,
            seed_f,
            THUMB_WIDTH,
            THUMB_HEIGHT,
        );
        if let Some(new_thumb) = bgra_frame_to_render_image(frame) {
            if let Some(prev) = self.matrix_thumbs[layer][col].replace(new_thumb) {
                self.pending_drops.push(prev);
            }
        }
    }

    fn update_thumb(&mut self, shader_idx: u8, time_sec: f32, beat_phase: f32) {
        let frame = self.renderer.render_thumbnail(
            shader_from_id(shader_idx),
            time_sec,
            beat_phase,
            THUMB_WIDTH,
            THUMB_HEIGHT,
        );
        if let Some(new_thumb) = bgra_frame_to_render_image(frame) {
            if let Some(prev) = self.starter_thumbs[usize::from(shader_idx)].replace(new_thumb) {
                self.pending_drops.push(prev);
            }
        }
    }

    fn update_fx_thumb(&mut self, fx_idx: u8, time_sec: f32, beat_phase: f32) {
        let mut p = StageCompositeParams {
            time_sec,
            beat_phase,
            fft_low: 0.75,
            fft_mid: 0.55,
            fft_high: 0.45,
            master_opacity: 1.0,
            crossfader: 0.5,
            ..Default::default()
        };
        let Some(effect) = EffectClipKind::from_code(fx_idx) else {
            return;
        };
        let base_shader = match effect {
            EffectClipKind::Kaleidoscope => StarterShader::HyperTunnel,
            EffectClipKind::MirrorX => StarterShader::KineticRibbon,
            EffectClipKind::RgbGlitch => StarterShader::GlitchWave,
            EffectClipKind::BeatStrobe => StarterShader::LaserLattice,
            EffectClipKind::BloomSurge => StarterShader::PrismBeams,
            EffectClipKind::Rack(_) => shader_from_id(EffectClipKind::RACK_SHADER),
        };
        p.layers[0] = LayerRenderInput {
            active: true,
            shader: base_shader,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            ..Default::default()
        };
        match effect {
            EffectClipKind::Kaleidoscope => p.fx.kaleidoscope_segments = 6.0,
            EffectClipKind::MirrorX => {
                p.fx.mirror_x = true;
                p.fx.bloom_intensity = 0.75;
            }
            EffectClipKind::RgbGlitch => {
                p.fx.rgb_shift_enabled = true;
                p.fx.rgb_shift_px = 8.0;
            }
            EffectClipKind::BeatStrobe => {
                p.fx.strobe_enabled = true;
                p.fx.strobe_rate = 6.0;
                p.fx.bloom_intensity = 1.2;
            }
            EffectClipKind::BloomSurge => {
                p.fx.bloom_intensity = 1.8;
                p.fx.chroma_enabled = true;
                p.fx.chroma_sat = 1.4;
            }
            EffectClipKind::Rack(id) => {
                // Freeze a visible phase so posters do not depend on request timing.
                p.time_sec = 0.42;
                p.beat_phase = 0.05;
                if !crate::real_midi::DrumState::push_performance(&mut p.fx, id, 1.0) {
                    return;
                }
            }
        }
        let frame = self
            .renderer
            .render_procedural(&p, THUMB_WIDTH, THUMB_HEIGHT);
        if let Some(new_fx) = bgra_frame_to_render_image(frame) {
            if let Some(prev) = self.fx_thumbs[usize::from(fx_idx)].replace(new_fx) {
                self.pending_drops.push(prev);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ordinary_preview_can_step_down_for_the_target_budget() {
        let mut scene = StageCompositeParams::default();
        for layer in &mut scene.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.35;
        }
        let warp = SliceWarpInput::default();
        let fit = |size: [u32; 2], ordinary: bool| {
            let mut preview = PreviewPlan {
                scene,
                size: if ordinary {
                    crate::workspace::monitor_size(size, [1280, 720])
                } else {
                    size
                },
                cue: Some((2, true)),
                ordinary,
            };
            preview.fit_cache(&scene, size, &warp, Some(size.map(|d| d / 4)));
            assert_eq!(preview.cue, Some((2, true)));
            assert_eq!(preview.scene, scene);
            preview.size
        };
        for (program, expected) in [
            ([3840, 2160], [960, 540]),
            ([4096, 2160], [512, 270]),
            ([2160, 4096], [270, 512]),
            ([8192, 1080], [960, 127]),
            ([1920, 1080], [1280, 720]),
        ] {
            assert_eq!(fit(program, true), expected);
            assert_eq!(fit(program, false), program);
        }
    }

    #[test]
    fn project_switch_retires_held_and_shared_images_exactly_once() {
        let mut pipe = GpuPreviewPipeline::new();
        let image = bgra_bytes_to_render_image(1, 1, vec![12, 12, 12, 255]).unwrap();
        pipe.preview_image = Some(image.clone());
        pipe.held_under_blackout = Some(image.clone());
        pipe.program_image = bgra_bytes_to_render_image(1, 1, vec![0, 0, 0, 255]);
        pipe.program_black = true;
        pipe.program_retry = Some(Instant::now() + GPU_RETRY);
        pipe.set_practice_pulse(Some(2)); // legacy scratch row
        assert_eq!(pipe.practice_pulse(), None);
        pipe.set_practice_pulse(Some(1));
        assert_eq!(pipe.practice_pulse(), Some(1));
        pipe.reset_media();
        assert_eq!(pipe.practice_pulse(), None);
        assert!(
            pipe.preview_image.is_none()
                && pipe.program_image.is_none()
                && pipe.held_under_blackout.is_none()
        );
        assert_eq!(pipe.pending_drops.len(), 2);
        assert_eq!(
            pipe.pending_drops
                .iter()
                .filter(|v| Arc::ptr_eq(v, &image))
                .count(),
            1
        );
        assert!(!pipe.program_black() && pipe.program_retry.is_none());
    }

    #[test]
    fn minimized_without_outputs_retires_unseen_f8_thumbnails() {
        let mut pipe = GpuPreviewPipeline::new();
        let thumbnail = |b| bgra_bytes_to_render_image(1, 1, vec![b, 0, 0, 255]).unwrap();
        let painted = thumbnail(0);
        pipe.set_input_monitor(Some(painted.clone()));
        pipe.remember_presented();

        // No output_tick or Studio paint between these input polls.
        for b in 1..=255 {
            let next = thumbnail(b);
            pipe.set_input_monitor(Some(next.clone()));
            pipe.retire_unpresented();
            assert_eq!(pipe.pending_drops.len(), 1);
            assert!(Arc::ptr_eq(&pipe.pending_drops[0], &painted));
            assert!(Arc::ptr_eq(pipe.input_monitor.as_ref().unwrap(), &next));
        }

        // Stopping the input must free the last unseen frame, not the one
        // that still needs to be dropped from the atlas on restore.
        let last = Arc::downgrade(pipe.input_monitor.as_ref().unwrap());
        pipe.set_input_monitor(None);
        pipe.retire_unpresented();
        assert!(last.upgrade().is_none());
        assert_eq!(pipe.pending_drops.len(), 1);
        assert!(Arc::ptr_eq(&pipe.pending_drops[0], &painted));
    }

    #[test]
    fn idle_ndi_cannot_skip_a_take_recovery_media_or_fresh_subscriber_frame() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        assert!(!pipe.rest_unused_program(&ws, 0.0));
        pipe.output_tick(&ws, 0.01, false);
        let first = pipe.program_image.clone().unwrap();
        assert!(pipe.rest_unused_program(&ws, 0.02));
        assert!(Arc::ptr_eq(pipe.program_image.as_ref().unwrap(), &first));
        ws.arena.take_active = true;
        assert!(!pipe.rest_unused_program(&ws, 0.03));
        ws.arena.take_active = false;
        ws.arena.freeze_hold = true;
        assert!(!pipe.rest_unused_program(&ws, 0.04));
        ws.arena.freeze_hold = false;
        ws.arena.blackout = true;
        assert!(!pipe.rest_unused_program(&ws, 0.05));
        ws.arena.blackout = false;
        pipe.program_retry = Some(Instant::now());
        assert!(!pipe.rest_unused_program(&ws, 0.06));
        pipe.program_retry = None;
        pipe.output_tick(&ws, 0.07, false);
        assert!(!Arc::ptr_eq(pipe.program_image.as_ref().unwrap(), &first));
        ws.arena.selected_clip = Some((0,1));
        ws.clip_matrix.slot_mut(0,1).unwrap().media_path = Some("test-file.mp4".into());
        assert!(!pipe.rest_unused_program(&ws, 0.08));
    }

    #[test]
    fn minimized_studio_keeps_advancing_take_and_retires_only_painted_frames() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        pipe.frame_counter = 1;
        pipe.output_tick(&ws, 0.1, true);
        let first = pipe.program_image.clone().unwrap();
        pipe.remember_presented();
        let bound = pipe.presented.len();
        ws.arena.selected_clip = Some((0, 1));
        ws.arena.take_active = true;
        ws.arena.take_mix = 0.5;
        pipe.output_tick(&ws, 0.2, false);
        let take = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&first, &take));
        assert!(pipe.preview_image.is_some());
        ws.cancel_take();
        for i in 1..=8 {
            pipe.output_tick(&ws, 0.2 + 0.05 * i as f32, false);
            assert!(pipe.pending_drops.len() <= bound);
            assert!(pipe
                .pending_drops
                .iter()
                .all(|img| pipe.presented.contains(&img.id)));
            assert!(pipe.preview_image.is_none());
        }
        assert!(pipe
            .pending_drops
            .iter()
            .any(|img| Arc::ptr_eq(img, &first)));
        assert_eq!(Arc::strong_count(&take), 1);
        ws.arena.blackout = true;
        pipe.output_tick(&ws, 0.9, false);
        assert!(pipe.program_black());
        assert!(pipe
            .program_image
            .as_ref()
            .unwrap()
            .as_bytes(0)
            .unwrap()
            .chunks_exact(4)
            .all(|px| px == [0, 0, 0, 255]));
        assert_eq!(
            pipe.frame_counter, 2,
            "hidden output must not advance thumbnails"
        );
    }

    #[test]
    fn bgra_upload_moves_the_buffer_including_excess_bytes_for_sender_validation() {
        for n in [8, 12] {
            let bytes = vec![63; n];
            let ptr = bytes.as_ptr();
            let image = bgra_bytes_to_render_image(2, 1, bytes).unwrap();
            let frame = image.as_bytes(0).unwrap();
            assert_eq!(frame.as_ptr(), ptr);
            assert_eq!(frame.len(), n);
        }
    }

    #[test]
    fn selected_live_pad_shares_only_the_identical_fresh_draw() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        let shared = |p: &GpuPreviewPipeline| {
            Arc::ptr_eq(
                p.program_image.as_ref().unwrap(),
                p.preview_image.as_ref().unwrap(),
            )
        };
        pipe.render_tick(&ws, &bank, 0.5, false);
        assert!(shared(&pipe));
        let mut plan = pipe.preview_plan(&ws, 0.5).unwrap();
        let scene = plan.scene;
        assert!(pipe.mirrors_program(&ws, &scene, &plan, None));
        assert!(!pipe.mirrors_program(&ws, &scene, &plan, Some([64, 32])));
        plan.cue = Some((0, true));
        assert!(!pipe.mirrors_program(&ws, &scene, &plan, None));
        plan.cue = None;
        plan.scene.master_opacity = 0.125;
        assert!(!pipe.mirrors_program(&ws, &scene, &plan, None));

        pipe.render_tick(&ws, &bank, 0.6, true);
        assert!(!shared(&pipe));
        ws.arena.blackout = true;
        pipe.render_tick(&ws, &bank, 0.7, false);
        assert!(!shared(&pipe));
        ws.arena.blackout = false;
        ws.select_clip_for_preview(0, 1).unwrap();
        pipe.render_tick(&ws, &bank, 0.8, false);
        assert!(!shared(&pipe));
    }

    #[test]
    fn compare_shares_only_fresh_program_and_retires_its_atlas_entry_once() {
        let mut ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        pipe.frame_counter = 1;
        let bank = TelemetryBank::new();
        ws.trigger_arena_column(0).unwrap();
        assert!(ws.audition_rack(crate::fx::PRESETS[0].rack()));
        ws.arena.audition.compare = true;
        pipe.render_tick(&ws, &bank, 0.5, false);
        let shared = pipe.program_image.clone().unwrap();
        let is_shared = |img: &Arc<RenderImage>| Arc::ptr_eq(img, &shared);
        assert!(is_shared(pipe.preview_image.as_ref().unwrap()));
        pipe.render_tick(&ws, &bank, 0.6, true);
        assert!(is_shared(pipe.program_image.as_ref().unwrap()));
        assert!(!is_shared(pipe.preview_image.as_ref().unwrap()));
        ws.arena.blackout = true;
        pipe.render_tick(&ws, &bank, 0.7, true);
        assert!(is_shared(pipe.held_under_blackout.as_ref().unwrap()));
        assert!(!is_shared(pipe.preview_image.as_ref().unwrap()));
        ws.arena.blackout = false;
        pipe.render_tick(&ws, &bank, 0.8, true);
        assert!(is_shared(pipe.program_image.as_ref().unwrap()));
        assert!(!pipe.pending_drops.iter().any(is_shared));
        pipe.render_tick(&ws, &bank, 0.9, false);
        assert_eq!(
            pipe.pending_drops
                .iter()
                .filter(|img| is_shared(img))
                .count(),
            1
        );
        let newer = pipe.program_image.clone().unwrap();
        assert!(Arc::ptr_eq(&newer, pipe.preview_image.as_ref().unwrap()));
        pipe.render_tick(&ws, &bank, 1., false);
        assert_eq!(
            pipe.pending_drops
                .iter()
                .filter(|img| Arc::ptr_eq(img, &newer))
                .count(),
            1
        );
    }

    #[test]
    fn backoff_reuses_sized_black_and_resize_allows_recovery_without_waiting() {
        let mut ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        pipe.frame_counter = 2;
        ws.arena.show_test_card = true;
        assert!(ws.set_program_size([1280, 720]));
        // Simulate a failed hardware submission without disconnecting a real device.
        pipe.program_size = [1280, 720];
        pipe.program_retry = Some(Instant::now() + Duration::from_secs(60));
        pipe.render_tick(&ws, &bank, 0.5, false);
        assert!(pipe.program_black());
        let black = pipe.program_image.clone().unwrap();
        let data = black.as_bytes(0).unwrap();
        assert_eq!(data.len(), 1280 * 720 * 4);
        assert!(data.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
        pipe.render_tick(&ws, &bank, 0.6, false);
        assert!(Arc::ptr_eq(&black, pipe.program_image.as_ref().unwrap()));
        assert!(pipe.preview_image.is_none() && !pipe.cue_ready(&ws));
        assert!(ws.set_program_size(HERO_SIZE));
        pipe.render_tick(&ws, &bank, 0.7, false);
        assert!(pipe.program_retry.is_none() && !pipe.program_black());
        let data = pipe.program_image.as_ref().unwrap().as_bytes(0).unwrap();
        assert_eq!(data.len(), (HERO_SIZE[0] * HERO_SIZE[1] * 4) as usize);
        assert!(data.chunks_exact(4).any(|p| p[2] > 0));
    }

    #[test]
    fn readback_retry_protects_only_the_unchanged_source_and_obeys_blackout() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        pipe.frame_counter = 2;
        pipe.render_tick(&ws, &bank, 0.1, false);
        let first = pipe.program_image.clone().unwrap();
        assert!(!pipe.program_black());
        pipe.program_retry = Some(Instant::now() + Duration::from_secs(60));
        pipe.output_tick(&ws, 0.2, false);
        assert!(pipe.program_fault() && !pipe.program_black());
        assert!(Arc::ptr_eq(&first, pipe.program_image.as_ref().unwrap()));
        ws.arena.freeze_hold = true;
        ws.arena.blackout = true;
        pipe.output_tick(&ws, 0.3, false);
        assert!(pipe.program_black());
        ws.arena.blackout = false;
        pipe.output_tick(&ws, 0.4, false);
        assert!(Arc::ptr_eq(&first, pipe.program_image.as_ref().unwrap()));
        ws.arena.freeze_hold = false;
        ws.trigger_clip_live(0, 1).unwrap();
        pipe.output_tick(&ws, 0.5, false);
        assert!(pipe.program_black() && pipe.program_fault());
        assert!(!Arc::ptr_eq(&first, pipe.program_image.as_ref().unwrap()));
        let black = pipe.program_image.clone().unwrap();
        ws.arena.freeze_hold = true;
        pipe.program_retry = Some(Instant::now());
        pipe.output_tick(&ws, 0.6, true);
        pipe.render_tick(&ws, &bank, 0.7, true);
        assert!(pipe.program_fault() && pipe.program_black());
        assert!(Arc::ptr_eq(&black, pipe.program_image.as_ref().unwrap()));
        ws.arena.freeze_hold = false;
        pipe.output_tick(&ws, 0.8, true);
        assert!(!pipe.program_black() && !pipe.program_fault());
        assert!(!Arc::ptr_eq(&black, pipe.program_image.as_ref().unwrap()));
    }

    #[test]
    fn readback_retry_never_resurrects_a_rehit_stopped_or_muted_layer() {
        let mut pipe = GpuPreviewPipeline::new();
        for mode in 0..4 {
            let mut ws = StudioWorkspace::new();
            ws.eject_all_arena_layers();
            ws.trigger_clip_live(0, 0).unwrap();
            pipe.program_retry = None;
            pipe.output_tick(&ws, 0.1, false);
            assert!(!pipe.program_black());
            pipe.program_retry = Some(Instant::now() + Duration::from_secs(60));
            match mode {
                0 => { ws.trigger_clip_live(0, 0).unwrap(); }
                1 => ws.eject_all_arena_layers(),
                2 => ws.arena.master_opacity = 0.,
                _ => ws.arena.show_test_card = true,
            }
            pipe.output_tick(&ws, 0.3, false);
            assert!(pipe.program_black(), "mode={mode}");
        }
    }

    #[test]
    fn take_proxy_preserves_real_output_aspect_and_cannot_authorize_another_take() {
        let reduced = GpuPreviewPipeline::take_monitor;
        assert_eq!(reduced([1920, 1080]), Some([960, 540]));
        assert_eq!(reduced([2160, 4096]), Some([540, 1024]));
        assert_eq!(reduced([3840, 2160]), Some([960, 540]));
        assert_eq!(reduced([3840, 2159]), None);
        assert_eq!(reduced([0, 0]), None);
        let mut pipe = GpuPreviewPipeline::new();
        if !pipe.renderer.supports_gpu_size(1920, 1080) {
            return;
        }
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        assert!(ws.set_program_size([1920, 1080]));
        ws.arena.selected_clip = Some((0, 1));
        ws.start_take_timed(crate::workspace::PictureSignals::default(), 1.);
        assert!(ws.arena.take_active);
        ws.arena.take_mix = 0.5;
        pipe.output_tick(&ws, 0.5, true);
        assert!(!pipe.program_black() && !pipe.program_fault());
        assert_eq!(pipe.program_image.as_ref().unwrap().as_bytes(0).unwrap().len(), 1920 * 1080 * 4);
        let shown = pipe.preview_image.as_ref().unwrap().as_bytes(0).unwrap().len();
        // A hardware budget miss can legitimately choose the reference path.
        assert!(shown == 960 * 540 * 4 || shown == 1920 * 1080 * 4);
        assert!(pipe.ordinary_preview_matches(&ws));
        let pgm = pipe.program_image.clone().unwrap();
        let stamp = pipe.ordinary_preview;
        pipe.output_tick(&ws, 0.5, false);
        assert!(pipe.program_image.as_ref().unwrap().as_bytes(0) == pgm.as_bytes(0));
        ws.cancel_take();
        assert!(!pipe.ordinary_preview_matches(&ws));
        ws.start_take_timed(crate::workspace::PictureSignals::default(), 1.);
        assert!(ws.arena.take_active);
        assert!(stamp != preview_stamp::Stamp::current(&pipe, &ws));
    }

    #[test]
    fn dissolve_keeps_reference_rounding_for_dark_light_and_alpha() {
        let from = RenderedFrame {
            width: 64,
            height: 1,
            bgra: (0..=255).collect(),
        };
        for bgra in [vec![0; 256], vec![255; 256], (0..=255).rev().collect()] {
            let cue = RenderedFrame { width: 64, height: 1, bgra };
            for step in -1..=1025 {
                let t = step as f32 / 1024.;
                let mix = (smoothstep(0., 1., t) * 256.).round() as u32;
                let mut actual = from.clone();
                GpuPreviewPipeline::dissolve(&mut actual, &cue, t);
                let rescue = GpuPreviewPipeline::rescue_dissolve(&from.bgra, &cue, [64, 1], t)
                    .expect("matching held image");
                assert_eq!(rescue.bgra, actual.bgra);
                for (&value, (&a, &b)) in actual.bgra.iter().zip(from.bgra.iter().zip(&cue.bgra)) {
                    let sum = u32::from(a) * (256 - mix) + u32::from(b) * mix;
                    assert_eq!(u32::from(value), (sum + 128) >> 8);
                }
            }
        }
    }

    #[test]
    fn dissolve_does_not_use_wrong_size_or_short_cues() {
        let mut out = RenderedFrame {
            width: 2,
            height: 1,
            bgra: vec![11; 8],
        };
        for cue in [
            RenderedFrame {
                width: 1,
                height: 2,
                bgra: vec![77; 8],
            },
            RenderedFrame {
                width: 2,
                height: 1,
                bgra: vec![77; 4],
            },
        ] {
            GpuPreviewPipeline::dissolve(&mut out, &cue, 0.5);
            assert_eq!(out.bgra, [11; 8]);
            assert!(GpuPreviewPipeline::rescue_dissolve(&out.bgra, &cue, [2, 1], 0.5).is_none());
        }
    }

    #[test]
    fn file_frames_are_released_on_unbind_slot_clear_and_project_reset() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.arena.show_test_card = true;
        let pixels = Arc::new(vec![42, 12, 121, 255]);
        for step in 0..4 {
            assert!(pipe.renderer.try_upload_decoded_layer_texture(0, 1, 1, &pixels));
            pipe.active_tex_slots[0] = Some((0, if step == 3 { u16::MAX } else { 1 }));
            assert!(pipe.renderer.upload_decoded_cue_texture(1, 1, &pixels));
            pipe.media_preview = Some((0, 2));
            assert_eq!(Arc::strong_count(&pixels), 3);
            match step {
                0 | 3 => pipe.sync_workspace_media(&ws),
                1 => {
                    pipe.clear_slot_media(0, 1);
                    assert_eq!(Arc::strong_count(&pixels), 2);
                    pipe.clear_slot_media(0, 2);
                }
                _ => pipe.reset_media(),
            }
            assert_eq!(Arc::strong_count(&pixels), 1);
            assert!(!pipe.renderer.layer_use_texture(0));
        }
    }

    #[test]
    fn owned_bridge_shares_tight_pixels_without_delaying_capture_recycling() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let bgra = [7, 52, 190, 255];
        let pixels = bgra.to_vec();
        let ptr = pixels.as_ptr();
        pipe.set_owned_live_input(0, 1, 1, pixels);
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.active_tex_slots[0], Some((0, u16::MAX)));
        let first = &pipe.live_input.as_ref().unwrap().3;
        assert_eq!(first.as_ptr(), ptr);
        assert_eq!(Arc::strong_count(first), 2); // pipeline and renderer
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let reference = pipe.renderer.render_composite(&scene, 8, 4);

        // Retain no excess capacity in the renderer's CPU fallback.
        let mut spare = Vec::with_capacity(256);
        spare.extend_from_slice(&bgra);
        pipe.set_owned_live_input(0, 1, 1, spare);
        pipe.sync_workspace_media(&ws);
        assert_eq!(Arc::strong_count(&pipe.live_input.as_ref().unwrap().3), 1);
        assert!(pipe.renderer.render_composite(&scene, 8, 4) == reference);

        // A camera or NDI session can replace the bridge on the same row.
        // Its producer recycles the old Arc *before* the next sync_media.
        let pooled = Arc::new(bgra.to_vec());
        pipe.set_live_input(Some((0, 1, 1, pooled.clone())));
        pipe.sync_workspace_media(&ws);
        assert!(pipe.renderer.render_composite(&scene, 8, 4) == reference);
        pipe.set_live_input(Some((0, 1, 1, Arc::new(vec![17, 50, 80, 255]))));
        assert_eq!(Arc::try_unwrap(pooled).unwrap(), bgra);
        pipe.sync_workspace_media(&ws);
        assert!(pipe.renderer.render_composite(&scene, 8, 4) != reference);
    }

    #[test]
    fn failed_upload_unbinds_the_previous_source_and_hides_the_placeholder() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let key = (0, u16::MAX);
        let valid = (0, 1, 1, Arc::new(vec![10, 22, 240, 255]));
        pipe.set_live_input(Some(valid.clone()));
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.active_tex_slots[0], Some(key));
        assert!(pipe.scene(&ws, 0., None, None).layers[0].active);

        pipe.set_live_input(Some(valid.clone()));
        assert!(!pipe.live_input_dirty);
        let monitor = bgra_bytes_to_render_image(1, 1, vec![10, 22, 240, 255]).unwrap();
        pipe.set_input_monitor(Some(monitor.clone()));
        pipe.set_input_monitor(Some(monitor.clone()));
        assert!(!pipe.pending_drops.iter().any(|image| Arc::ptr_eq(image, &monitor)));
        pipe.set_input_monitor(None);
        assert!(pipe.pending_drops.iter().any(|image| Arc::ptr_eq(image, &monitor)));

        // Simulate a frame rejected at the renderer after input validation.
        pipe.live_input = Some((0, 2, 2, valid.3.clone()));
        pipe.live_input_dirty = true;
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.active_tex_slots[0], None);
        assert!(!pipe.renderer.layer_use_texture(0));
        assert!(!pipe.scene(&ws, 0., None, None).layers[0].active);
        assert!(pipe.media_notice.is_some());

        pipe.set_live_input(Some(valid));
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.active_tex_slots[0], Some(key));
        assert!(pipe.renderer.layer_use_texture(0));
        assert!(pipe.scene(&ws, 0., None, None).layers[0].active);
    }

    #[test]
    fn zero_mix_or_bypass_disables_every_effect_including_modulation() {
        let mut ws = StudioWorkspace::new();
        ws.arena.effects_stack.clear();
        ws.arena.beat_phase = 0.25;
        let bank = TelemetryBank::new();
        let build =
            |ws: &StudioWorkspace| GpuPreviewPipeline::build_composite_params(ws, &bank, 0.9).fx;
        let clean = build(&ws);
        for kind in 0..crate::fx::COUNT as u8 {
            ws.arena.effects_stack.clear();
            ws.toggle_or_add_effect(kind, "fx", "test");
            let slot = &mut ws.arena.effects_stack[0];
            slot.param_value = 1.2;
            slot.opacity = 0.0;
            slot.mod_source = ModSource::Bpm;
            assert_eq!(build(&ws), clean, "zero mix leaked effect {kind}");
            ws.arena.effects_stack[0].opacity = 0.5;
            let bpm = build(&ws);
            assert_ne!(bpm, clean, "no mapping for effect {kind}");
            ws.arena.effects_stack[0].mod_source = ModSource::Lfo;
            assert_ne!(build(&ws), bpm, "unmodulated effect {kind}");
            ws.arena.effects_stack[0].bypassed = true;
            assert_eq!(build(&ws), clean, "bypass leaked effect {kind}");
        }
    }

    #[test]
    fn fx_audition_is_isolated_through_take_compare_freeze_and_blackout() {
        let mut pipe = GpuPreviewPipeline::new();
        // No thumbnail work is required to exercise the actual PGM and PVW frames.
        pipe.frame_counter = 1;
        let bank = TelemetryBank::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.arena.slice_warp_enabled = true;
        let program = |pipe: &GpuPreviewPipeline| {
            pipe.program_image
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .to_vec()
        };
        let preview = |pipe: &GpuPreviewPipeline| {
            pipe.preview_image
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .to_vec()
        };
        pipe.render_tick(&ws, &bank, 0.65, false);
        let before = program(&pipe);
        assert!(ws.audition_rack(crate::fx::PRESETS[0].rack()));
        pipe.render_tick(&ws, &bank, 0.65, false);
        let rehearsal = preview(&pipe);
        assert!(before != rehearsal);
        assert!(before == program(&pipe));
        ws.arena.audition.compare = true;
        pipe.render_tick(&ws, &bank, 0.65, false);
        assert!(preview(&pipe) == before);
        assert!(pipe.fx_preview_matches(&ws) && !pipe.fx_ready(&ws));
        assert!(!ws.apply_rack());
        ws.arena.audition.compare = false;
        assert!(!pipe.fx_preview_matches(&ws) && !pipe.fx_ready(&ws));
        pipe.render_tick(&ws, &bank, 0.65, false);
        assert!(pipe.fx_ready(&ws));
        assert!(ws.apply_rack());
        pipe.render_tick(&ws, &bank, 0.65, false);
        assert!(program(&pipe) == rehearsal);
        assert!(ws.swap_rack());
        pipe.render_tick(&ws, &bank, 0.65, false);
        assert!(program(&pipe) == before);
        ws.arena.blackout = true;
        pipe.render_tick(&ws, &bank, 1.1, true);
        assert!(program(&pipe)
            .chunks_exact(4)
            .all(|px| px == [0, 0, 0, 255]));
        assert!(ws.audition_rack(crate::fx::PRESETS[1].rack()));
        pipe.render_tick(&ws, &bank, 1.3, true);
        assert!(preview(&pipe) != program(&pipe));
        ws.arena.blackout = false;
        pipe.render_tick(&ws, &bank, 1.5, true);
        assert!(program(&pipe) == before);
    }

    #[test]
    fn stage_layers_match_visible_matrix_and_fx_pads_are_not_video() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        let bank = TelemetryBank::new();
        let fx_scene = GpuPreviewPipeline::build_composite_params(&ws, &bank, 0.);
        assert!(fx_scene.fx.mirror_x);
        assert!(!fx_scene.layers[3].active);
        assert_eq!(fx_scene.layers[2].shader, shader_from_id(9));
        ws.eject_arena_layer(4);
        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        ws.assign_slot_shader(4, 12, 7, "Mercury").unwrap();
        ws.trigger_arena_column(12).unwrap();
        let look = GpuPreviewPipeline::build_composite_params(&ws, &bank, 0.);
        assert!(!look.fx.mirror_x);
        assert!(look.layers[3].active);
        assert_eq!(look.layers[3].shader, shader_from_id(7));
        assert!(look.layers[..3].iter().all(|layer| !layer.active));
    }

    #[test]
    fn active_clip_fx_runs_before_and_composes_with_layer_fx() {
        let mut ws = StudioWorkspace::new();
        let slot = ws.clip_matrix.slot_mut(STAGE_LAYERS[0], 0).unwrap();
        let mut clip_fx = crate::fx::new_slot(1).unwrap();
        clip_fx.opacity = 0.5;
        clip_fx.param_value = 1.0;
        slot.clip_effects.push(clip_fx);
        let mut clip_hue = crate::fx::new_slot(14).unwrap();
        clip_hue.opacity = 0.5;
        clip_hue.param_value = 1.0;
        slot.clip_effects.push(clip_hue);

        let mut layer_fx = crate::fx::new_slot(1).unwrap();
        layer_fx.opacity = 0.5;
        layer_fx.param_value = 2.0;
        let mut layer_hue = crate::fx::new_slot(14).unwrap();
        layer_hue.opacity = 0.5;
        layer_hue.param_value = 3.0;
        ws.arena.layer_effects[0] = vec![layer_fx, layer_hue];
        ws.clip_matrix.trigger_slot(STAGE_LAYERS[0], 0).unwrap();

        let params = GpuPreviewPipeline::build_composite_params(&ws, &TelemetryBank::new(), 0.0);
        let layer = &params.layers[0];
        let clip = layer.clip_fx.as_slice();
        let rack = layer.fx.rack.as_slice();
        assert_eq!(clip.len(), 2);
        assert_eq!(rack.len(), 2);
        assert_eq!((clip[0].value, clip[0].mix), (1., 0.5));
        assert_eq!((rack[0].value, rack[0].mix), (2., 0.5));
        assert_eq!((clip[1].value, rack[1].value), (0.25, 0.75));
    }

    #[test]
    fn live_inputs_displace_clip_racks_and_fx_pads_not_layer_processing() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        let slot = ws.clip_matrix.slot_mut(0, 1).unwrap();
        slot.clip_effects.push(crate::fx::new_slot(15).unwrap());
        ws.arena.layer_effects[0].push(crate::fx::new_slot(1).unwrap());
        let normal = program::scene(&ws, 0., None, None, None);
        assert!(!normal.layers[0].clip_fx.is_empty());
        let live = program::scene(&ws, 0., Some(0), None, None);
        assert_eq!(live.layers[0].fit_mode, 1);
        assert!(live.layers[0].active && live.layers[0].clip_fx.is_empty());
        assert_eq!(live.layers[0].fx.rack, normal.layers[0].fx.rack);
        let live_on_pad = program::scene(&ws, 0., Some(4), None, None);
        assert!(normal.fx.mirror_x && !live_on_pad.fx.mirror_x && live_on_pad.layers[3].active);
        ws.arena.show_test_card = true;
        ws.arena.piano_flash.invert = true;
        ws.arena.audition.draft = Some(crate::fx::PRESETS[0].rack());
        let card = program::scene(&ws, 0., Some(0), None, ws.arena.audition.draft.as_deref());
        assert_eq!(
            card.layers[0],
            LayerRenderInput {
                active: true,
                shader: StarterShader::TestBars,
                ..Default::default()
            }
        );
        assert!(card.layers[1..].iter().all(|l| !l.active));
        assert!(card.global_bypass && card.fx == FxChainInput::default());
    }

    #[test]
    fn effects_follow_the_visible_row_and_bus_not_a_fixed_model_id() {
        for (idx, model) in STAGE_LAYERS.into_iter().enumerate() {
            let mut ws = StudioWorkspace::new();
            ws.set_track_role(usize::from(model), crate::smart_assist::TrackRole::Effect)
                .unwrap();
            let slot = ws.clip_matrix.slot_mut(model, 0).unwrap();
            slot.has_media = true;
            slot.effect_clip = Some(EffectClipKind::MirrorX);
            ws.trigger_clip_live(model, 0).unwrap();
            ws.arena.layer_strips[model as usize].bus = CrossfaderBus::A;
            ws.arena.layer_strips[model as usize].mod_opacity = ModSource::None;
            ws.clip_matrix.layer_opacity[model as usize] = 0.8;
            ws.arena.crossfader = 0.25;
            let scene = |ws: &StudioWorkspace| program::scene(ws, 0., None, None, None);
            let p = scene(&ws);
            assert!(!p.layers[idx].active);
            assert!(p.fx.mirror_x && (p.fx.mirror_mix - 0.6).abs() < 1e-6);
            ws.arena.crossfader = 1.;
            assert!(!scene(&ws).fx.mirror_x);
            ws.arena.crossfader = 0.;
            ws.arena.layer_strips[model as usize].bypassed = true;
            assert!(!scene(&ws).fx.mirror_x);
            ws.arena.layer_strips[model as usize].bypassed = false;
            ws.arena.layer_strips[usize::from(STAGE_LAYERS[(idx + 1) % 4])].solo = true;
            assert!(!scene(&ws).fx.mirror_x);
        }
    }

    #[test]
    fn active_shader_uses_its_own_transport_not_the_preview_cursor_or_master_clock() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.arena.clip_speed = 2.;
        ws.advance_playback(0.5);
        ws.select_clip_for_preview(1, 1).unwrap();
        ws.seek_selected_clip(0.6);
        ws.arena.clip_playing = false;
        let input = program::scene(&ws, 35., None, Some((1, 1)), None);
        assert_eq!(input.layers[0].source_time_sec, Some(1.));
        assert_eq!(input.layers[1].source_time_sec, Some(2.4));
        ws.advance_playback(0.25);
        let next = program::scene(&ws, 44., None, Some((1, 1)), None);
        assert_eq!(next.layers[0].source_time_sec, Some(1.5));
        assert_eq!(next.layers[1].source_time_sec, Some(2.4));
    }

    #[test]
    fn take_dissolves_the_complete_next_scene_without_exposing_the_fx_thumbnail() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(4, 1).unwrap();
        let bank = TelemetryBank::new();
        let mut pipe = GpuPreviewPipeline::new();
        pipe.frame_counter = 1;
        let pixels = |pipe: &GpuPreviewPipeline| {
            pipe.program_image
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .to_vec()
        };
        pipe.render_tick(&ws, &bank, 0.5, false);
        let before = pixels(&pipe);
        assert!(pipe.cue_ready(&ws));
        ws.start_take_transition();
        ws.arena.take_mix = 0.5;
        pipe.render_tick(&ws, &bank, 0.5, false);
        let middle = pixels(&pipe);
        let cue = pipe
            .preview_image
            .as_ref()
            .unwrap()
            .as_bytes(0)
            .unwrap()
            .to_vec();
        ws.trigger_clip_live(4, 1).unwrap();
        pipe.render_tick(&ws, &bank, 0.5, false);
        let after = pixels(&pipe);
        assert!(cue == after && cue != before);
        assert!(before
            .iter()
            .zip(&after)
            .zip(&middle)
            .all(|((&a, &b), &m)| (u16::from(a) + u16::from(b)).div_ceil(2) == u16::from(m)));
    }

    #[test]
    fn switching_program_size_invalidates_black_and_keeps_take_pixels_aligned() {
        let mut ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        pipe.frame_counter = 2;
        ws.arena.show_test_card = true;
        ws.arena.blackout = true;
        let pixels =
            |p: &GpuPreviewPipeline| p.program_image.as_ref().unwrap().as_bytes(0).unwrap().len();
        for [width, height] in [[768, 432], [1280, 720], [1920, 1080], [768, 432]] {
            assert!(ws.set_program_size([width, height]));
            pipe.render_tick(&ws, &bank, 1., false);
            assert_eq!(pixels(&pipe), (width * height * 4) as usize);
        }
        ws.arena.show_test_card = false;
        ws.arena.blackout = false;
        ws.arena.global_bypass = true;
        if !pipe.supports_program_size([1280, 720]) {
            // Forced high presets on software-only hosts must fail closed,
            // not spend a full frame doing an HD rasterization on the UI.
            assert!(ws.set_program_size([1280, 720]));
            pipe.render_tick(&ws, &bank, 1., false);
            assert_eq!(pixels(&pipe), 1280 * 720 * 4);
            assert!(pipe.program_black && pipe.media_notice.is_some());
            assert!(pipe.program_retry.is_some() && pipe.preview_image.is_none());
        }
        let hd = [1280, 720];
        let size = if pipe.supports_program_size(hd) {
            // Mirror the output settings: adapter limits alone do not mean
            // a cold GPU can allocate and read back the new target. One
            // off-air retry is safe only if the rejected size was not used.
            let held = pipe.program_image.clone().unwrap();
            if !pipe.prepare_program_size(hd) {
                assert_eq!(ws.arena.program_size(), HERO_SIZE);
                assert_eq!(pipe.program_size, HERO_SIZE);
                assert!(Arc::ptr_eq(&held, pipe.program_image.as_ref().unwrap()));
                assert!(
                    pipe.prepare_program_size(hd),
                    "{}: 720p preflight failed twice",
                    pipe.adapter_name()
                );
            }
            hd
        } else {
            HERO_SIZE
        };
        assert!(ws.set_program_size(size));
        ws.assign_slot_shader(0, 0, 4, "bars").unwrap();
        ws.start_take_transition();
        assert!(ws.arena.take_active);
        ws.arena.take_mix = 0.5;
        // A same-sized fallback black image must not pass as a real TAKE.
        pipe.render_tick(&ws, &bank, 1., false);
        assert!(
            !pipe.program_black() && !pipe.program_fault() && pipe.preview_retry.is_none(),
            "{} at {size:?}: {:?}",
            pipe.adapter_name(),
            pipe.media_notice
        );
        assert_eq!(pixels(&pipe), (size[0] * size[1] * 4) as usize);
        assert_eq!(
            pipe.preview_image
                .as_ref()
                .expect("TAKE must produce a preview on its first tick")
                .as_bytes(0)
                .unwrap()
                .len(),
            pixels(&pipe)
        );
    }

    #[test]
    #[ignore = "Silent practice pixel readback; requires an accelerated GPU"]
    fn gpu_practice_pulse_zooms_l2_and_releases_to_the_original_pixels() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.arena.beat_phase = 0.;
        ws.arena.effects_stack.clear();
        ws.arena.layer_strips[1].bus = CrossfaderBus::None;
        ws.clip_matrix.layer_opacity[1] = 1.;
        let mut pipe = GpuPreviewPipeline::new();
        assert!(pipe.is_gpu_accelerated());
        // Static, centered test image. No capture device or audio input.
        let mut texels = vec![0u8; 32 * 32 * 4];
        for y in 8..24 {
            for x in 8..24 {
                let i = 4 * (32 * y + x);
                texels[i..i + 4].copy_from_slice(&[210, 210, 210, 255]);
            }
        }
        pipe.set_live_input(Some((1, 32, 32, Arc::new(texels))));
        let frame = |pipe: &mut GpuPreviewPipeline| {
            pipe.output_tick(&ws, 0., false);
            assert!(pipe.media_notice.is_none());
            pipe.program_image
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .to_vec()
        };
        let coverage = |frame: &[u8]| frame.chunks_exact(4).filter(|px| px[1] > 40).count();
        let dry = frame(&mut pipe);
        pipe.set_practice_pulse(Some(1));
        let hit = frame(&mut pipe);
        assert!(coverage(&dry) > 0 && coverage(&hit) > coverage(&dry) * 13 / 10);
        pipe.set_practice_pulse(None);
        assert!(frame(&mut pipe) == dry);
    }

    #[test]
    #[ignore = "Offscreen presets and custom canvases; requires an accelerated GPU"]
    fn gpu_program_all_presets_and_readback() {
        let mut ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        assert!(pipe.is_gpu_accelerated());
        assert!(!pipe.prepare_program_size([4096, 2161]));
        pipe.frame_counter = 1;
        ws.arena.show_test_card = true;
        for size in crate::workspace::PROGRAM_SIZES
            .into_iter()
            .chain([[3840, 1080], [1080, 1920], [1365, 767], [640, 360]])
        {
            assert!(pipe.supports_program_size(size));
            assert!(pipe.prepare_program_size(size));
            assert!(ws.set_program_size(size));
            pipe.render_tick(&ws, &bank, 1., false);
            assert!(pipe.media_notice.is_none());
            let image = pipe.program_image.as_ref().unwrap();
            let actual = image.size(0);
            let actual: [u32; 2] = [actual.width.into(), actual.height.into()];
            assert_eq!(actual, size);
            let data = image.as_bytes(0).unwrap();
            assert_eq!(data.len(), (size[0] * size[1] * 4) as usize);
            assert!(data.chunks_exact(4).any(|px| px[2] > 32 && px[3] == 255));
            assert!(data.chunks_exact(4).any(|px| px[0] > 32 && px[3] == 255));
            eprintln!(
                "{} {:?} actual frame bytes: {} · warmup tick {:.2}ms",
                pipe.backend_name(),
                size,
                data.len(),
                pipe.last_render_ms
            );
            pipe.pending_drops.clear();
        }
    }

    #[test]
    fn thumbnail_masks_cover_deck_six_without_aliasing_the_first_page() {
        let mut ws = StudioWorkspace::new();
        for _ in 2..crate::workspace::MAX_DECKS {
            ws.add_deck().unwrap();
        }
        ws.assign_slot_shader(0, 59, 9, "Beam").unwrap();
        let mut requests = ThumbRequests::default();
        for col in [59, 60, 64, usize::MAX] {
            requests.request_slot(0, col);
        }
        assert_eq!(requests.slots[0], 1u64 << 59);
        assert!(requests.jobs(&ws).next().is_none());
        ws.select_deck(5);
        assert_eq!(requests.jobs(&ws).collect::<Vec<_>>(), [BuiltinThumb::Shader(9)]);
    }

    #[test]
    fn thumbnail_requests_recheck_the_current_page_and_slot_type() {
        let mut ws = StudioWorkspace::new();
        let mut requests = ThumbRequests::default();
        assert!(requests.jobs(&ws).next().is_none());
        requests.request_slot(0, 0);
        requests.request_slot(0, 0); // multiple consumers in a single paint
        requests.request_slot(2, 0); // off-stage scratch row
        requests.request_slot(0, 9); // empty
        requests.request_slot(4, 0);
        requests.request_slot(1, 0);
        requests.request_slot(3, 0);
        requests.request_slot(0, 10);
        ws.clip_matrix.slot_mut(1, 0).unwrap().media_path = Some("poster.mp4".into());
        ws.clip_matrix.slot_mut(3, 0).unwrap().offline_path = Some("missing.mov".into());
        ws.assign_slot_shader(0, 10, 9, "Beam").unwrap();
        ws.select_deck(0);
        assert_eq!(
            requests.jobs(&ws).collect::<Vec<_>>(),
            [BuiltinThumb::Variant(0), BuiltinThumb::Fx(0)]
        );
        ws.select_deck(1);
        assert_eq!(
            requests.jobs(&ws).collect::<Vec<_>>(),
            [BuiltinThumb::Shader(9)]
        );
        ws.clear_slot(0, 10).unwrap();
        assert!(requests.jobs(&ws).next().is_none());
    }

    #[test]
    fn rack_pad_posters_do_not_alias_macros_or_queue_invalid_effects() {
        let mut ws = StudioWorkspace::new();
        let mut requests = ThumbRequests::default();
        requests.request_slot(4, 6);
        for id in 0..crate::fx::COUNT as u8 {
            let kind = EffectClipKind::Rack(id);
            assert!(ws.select_empty_pad(4, 6));
            ws.place_effect_pad(4, 6, kind).unwrap();
            assert_eq!(requests.jobs(&ws).collect::<Vec<_>>(), [BuiltinThumb::Fx(5 + id)]);
            ws.clear_slot(4, 6).unwrap();
        }
        let invalid = EffectClipKind::Rack(u8::MAX);
        ws.clip_matrix.slot_mut(4, 0).unwrap().effect_clip = Some(invalid);
        requests.request_slot(4, 0);
        assert!(requests.jobs(&ws).next().is_none());
        assert!(BuiltinThumb::for_slot(4, 0, 8, Some(invalid)).is_none());
    }

    #[test]
    fn thumbnail_readback_is_bounded_and_a_cached_tile_stays_resident() {
        let ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        assert!(pipe.slot_thumb(0, 0, 6, None).is_none());
        pipe.output_tick(&ws, 0.1, false);
        pipe.output_tick(&ws, 0.2, true);
        assert!(pipe.matrix_thumbs[0][0].is_none(), "hidden paint discarded");
        assert!(pipe.slot_thumb(0, 0, 6, None).is_none());
        assert!(pipe.slot_thumb(1, 0, 10, None).is_none());
        pipe.output_tick(&ws, 0.3, true);
        let first = pipe.slot_thumb(0, 0, 6, None).unwrap();
        assert!(
            pipe.slot_thumb(1, 0, 10, None).is_none(),
            "one readback per tick"
        );
        pipe.next_thumb_at = Some(Instant::now() + Duration::from_secs(60));
        pipe.output_tick(&ws, 0.35, true);
        assert!(
            pipe.slot_thumb(1, 0, 10, None).is_none(),
            "respect readback budget"
        );
        pipe.next_thumb_at = None;
        pipe.output_tick(&ws, 0.4, true);
        assert!(pipe.slot_thumb(1, 0, 10, None).is_some());
        assert!(Arc::ptr_eq(
            &first,
            &pipe.slot_thumb(0, 0, 6, None).unwrap()
        ));
        assert_eq!(pipe.thumb_requests.get().slots, [0; 5]);
        assert!(pipe.starter_thumbs.iter().all(Option::is_none));
        assert!(pipe.fx_thumbs.iter().all(Option::is_none));
    }

    #[test]
    fn gpu_preview_pipeline_renders_all_starters_five_fx_and_composite() {
        let mut ws = StudioWorkspace::new();
        ws.apply_default_scene();
        assert!(ws.arena.selected_clip.is_none());
        assert!(!ws.clip_matrix.slots.iter().any(|s| s.active && s.media_path.is_some()));
        ws.select_clip_for_preview(0, 0).unwrap();
        let bank = TelemetryBank::seeded_demo(false);
        let mut pipe = GpuPreviewPipeline::new();
        pipe.render_splash_assets(0.42);
        pipe.render_tick(&ws, &bank, 0.42, false);
        assert!(pipe.starter_thumbs.iter().all(Option::is_none));
        assert!(pipe.fx_thumbs.iter().all(Option::is_none));
        assert!(pipe.matrix_thumbs.iter().flatten().all(Option::is_none));
        assert_eq!(StarterShader::ALL.len(), usize::from(SHADER_COUNT));
        assert_eq!(shader_from_id(crate::workspace::BEAT_DOT_SHADER), StarterShader::BeatDot);
        for id in 0..SHADER_COUNT {
            assert!(pipe.starter_thumb(id).is_none());
        }
        pipe.prime_capture_thumbnails(&ws, 0.42);
        assert!(pipe.matrix_thumbs[0][0].is_some());
        assert!(pipe.matrix_thumbs[2].iter().all(Option::is_none));
        assert!(pipe.splash_hero_image.is_some());
        assert!(pipe.splash_backdrop_image.is_some());
        assert!(pipe.program_image.is_some());
        assert!(pipe.preview_image.is_some());
        for (idx, thumb) in pipe.starter_thumbs.iter().enumerate() {
            assert!(thumb.is_some(), "starter thumb {idx} should be populated");
        }
        for (idx, fx) in pipe.fx_thumbs.iter().enumerate() {
            assert_eq!(fx.is_some(), idx < 5, "only starter FX should be primed: {idx}");
        }
    }
}
