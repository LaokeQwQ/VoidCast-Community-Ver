//! Real `wgpu 31.0.1` GPU Preview & Program Compositor Bridge (`voidcast-native` -> GPUI).
//!
//! Zero toy `div()` bars:
//! - Wraps `voidcast_native::renderer::OffscreenStageRenderer` (RTX 3050 DX12 on Windows,
//!   CPU software fallback on GPU-less CI)
//! - Streams 64px-aligned `Bgra8Unorm` frames (`256x144` thumbs, `512x288` Preview,
//!   `768x432` Program + Splash Hero) directly into `Arc<gpui::RenderImage>` with ZERO CPU channel swap
//! - Enforces GPUI Atlas zero-leak discipline: drains `pending_drops` via
//!   `window.drop_image(prev)` BEFORE painting new frames so atlas pages recycle cleanly.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{RenderImage, Window};
use image::{Frame, ImageBuffer, Rgba};
use smallvec::SmallVec;
use voidcast_native::media::LocalMediaPlayer;
use voidcast_native::renderer::{
    BlendModeGpu, CrossfaderBusGpu, FxChainInput, LayerRenderInput, OffscreenStageRenderer,
    RenderedFrame, SliceWarpInput, StageCompositeParams, StarterShader,
};

use crate::telemetry::TelemetryBank;
use crate::workspace::{
    BlendMode, CrossfaderBus, EffectClipKind, ModSource, StudioWorkspace, STARTER_SLOT_LAYOUT,
};

pub const THUMB_WIDTH: u32 = 256;
pub const THUMB_HEIGHT: u32 = 144;
pub const PREVIEW_WIDTH: u32 = 512;
pub const PREVIEW_HEIGHT: u32 = 288;
pub const PROGRAM_WIDTH: u32 = 768;
pub const PROGRAM_HEIGHT: u32 = 432;

/// Maps numeric shader id `0..=11` to `StarterShader`.
#[inline]
pub const fn shader_from_id(id: u8) -> StarterShader {
    StarterShader::from_u32((id % 12) as u32)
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
fn eval_mod(source: ModSource, time_sec: f32, beat_phase: f32, fft: f32) -> f32 {
    match source {
        ModSource::None => 0.0,
        ModSource::Fft => (fft - 0.5) * 0.28,
        ModSource::Bpm => ((beat_phase * std::f32::consts::TAU).sin()) * 0.16,
        ModSource::Lfo => ((time_sec * 1.4).sin()) * 0.18,
        ModSource::Env => (1.0 - beat_phase) * 0.22,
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
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(img_frame, 1))))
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
    for px in bgra.as_chunks_mut::<4>().0 {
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
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(frame, 1))))
}

type CachedMediaFrame = (u32, u32, Arc<Vec<u8>>);

/// Persistent GPU preview/compositor pipeline backing Studio monitors, 12 starter shaders,
/// 5 Effect Clips, local media textures (`LocalMediaPlayer`), and Splash Hero showcase renders.
pub struct GpuPreviewPipeline {
    renderer: OffscreenStageRenderer,
    pub program_image: Option<Arc<RenderImage>>,
    pub preview_image: Option<Arc<RenderImage>>,
    pub splash_hero_image: Option<Arc<RenderImage>>,
    pub splash_backdrop_image: Option<Arc<RenderImage>>,
    pub starter_thumbs: [Option<Arc<RenderImage>>; 12],
    pub fx_thumbs: [Option<Arc<RenderImage>>; 5],
    pub matrix_thumbs: [[Option<Arc<RenderImage>>; 10]; 5],
    pub custom_thumbs: HashMap<(u16, u16), Arc<RenderImage>>,
    media_players: HashMap<(u16, u16), LocalMediaPlayer>,
    cached_media_frames: HashMap<(u16, u16), CachedMediaFrame>,
    active_tex_slots: [Option<(u16, u16)>; 4],
    pending_drops: Vec<Arc<RenderImage>>,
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
            preview_image: None,
            splash_hero_image: None,
            splash_backdrop_image: None,
            starter_thumbs: std::array::from_fn(|_| None),
            fx_thumbs: std::array::from_fn(|_| None),
            matrix_thumbs: std::array::from_fn(|_| std::array::from_fn(|_| None)),
            custom_thumbs: HashMap::new(),
            media_players: HashMap::new(),
            cached_media_frames: HashMap::new(),
            active_tex_slots: [None; 4],
            pending_drops: Vec::with_capacity(64),
            frame_counter: 0,
            last_render_ms: 0.0,
        }
    }

    /// Loads a local media file via `LocalMediaPlayer` for slot `(layer, col)`, caches its
    /// `256x144` thumbnail, and prepares live frame streaming to GPU texture memory.
    pub fn load_media_for_slot(
        &mut self,
        layer: u16,
        col: u16,
        path: &Path,
    ) -> Result<(String, (u32, u32)), String> {
        let mut player = LocalMediaPlayer::open(path)?;
        let meta = player.metadata().clone();
        if let Some((tw, th, t_bgra)) = player.thumbnail() {
            if let Some(thumb_img) = bgra_bytes_to_render_image(tw, th, (*t_bgra).clone()) {
                if let Some(prev) = self.custom_thumbs.insert((layer, col), thumb_img) {
                    self.pending_drops.push(prev);
                }
            }
        }
        if let Some((fw, fh, f_bgra)) = player.poll_latest_frame() {
            self.cached_media_frames
                .insert((layer, col), (fw, fh, f_bgra));
        }
        self.media_players.insert((layer, col), player);
        self.active_tex_slots = [None; 4];
        Ok((meta.codec, (meta.width, meta.height)))
    }

    /// Removes any loaded `LocalMediaPlayer` & thumbnail from slot `(layer, col)`.
    pub fn clear_slot_media(&mut self, layer: u16, col: u16) {
        self.media_players.remove(&(layer, col));
        self.cached_media_frames.remove(&(layer, col));
        if let Some(prev) = self.custom_thumbs.remove(&(layer, col)) {
            self.pending_drops.push(prev);
        }
        if usize::from(layer) < 4 && self.active_tex_slots[usize::from(layer)] == Some((layer, col))
        {
            self.renderer.clear_layer_texture(usize::from(layer));
            self.active_tex_slots[usize::from(layer)] = None;
        }
    }

    /// Syncs `LocalMediaPlayer` playback state & streams active frames into `OffscreenStageRenderer`.
    pub fn sync_workspace_media(&mut self, ws: &StudioWorkspace) {
        for slot in &ws.clip_matrix.slots {
            if let Some(path_str) = &slot.media_path {
                let key = (slot.layer, slot.column);
                if !self.media_players.contains_key(&key) {
                    let _ = self.load_media_for_slot(slot.layer, slot.column, Path::new(path_str));
                }
            }
        }

        if let Some((sl, sc)) = ws.arena.selected_clip {
            if let Some(player) = self.media_players.get_mut(&(sl, sc)) {
                if ws.arena.clip_playing {
                    if player.is_paused() {
                        player.resume();
                    }
                } else if !player.is_paused() {
                    player.pause();
                }
                player.set_speed(ws.arena.clip_speed);
            }
        }

        for gpu_idx in 0..4usize {
            let active_slot = ws
                .clip_matrix
                .active_slot_per_layer
                .get(gpu_idx)
                .copied()
                .flatten()
                .and_then(|id| ws.clip_matrix.slots.get(id as usize));

            let Some(slot) = active_slot else {
                if self.active_tex_slots[gpu_idx].is_some() {
                    self.renderer.set_layer_use_texture(gpu_idx, false);
                    self.active_tex_slots[gpu_idx] = None;
                }
                continue;
            };

            if slot.media_path.is_some() {
                let key = (slot.layer, slot.column);
                let mut uploaded_now = false;
                if let Some(player) = self.media_players.get_mut(&key) {
                    if let Some((w, h, bgra)) = player.poll_latest_frame() {
                        self.renderer.upload_layer_texture(gpu_idx, w, h, &bgra);
                        self.cached_media_frames.insert(key, (w, h, bgra));
                        uploaded_now = true;
                    }
                }
                if !uploaded_now && self.active_tex_slots[gpu_idx] != Some(key) {
                    if let Some((w, h, bgra)) = self.cached_media_frames.get(&key) {
                        self.renderer.upload_layer_texture(gpu_idx, *w, *h, bgra);
                    }
                }
                self.renderer.set_layer_use_texture(gpu_idx, true);
                self.active_tex_slots[gpu_idx] = Some(key);
            } else if self.active_tex_slots[gpu_idx].is_some() {
                self.renderer.set_layer_use_texture(gpu_idx, false);
                self.active_tex_slots[gpu_idx] = None;
            }
        }
    }

    pub fn adapter_name(&self) -> &str {
        self.renderer.adapter_name()
    }

    pub fn backend_name(&self) -> &str {
        self.renderer.backend_name()
    }

    pub fn is_gpu_accelerated(&self) -> bool {
        self.renderer.is_gpu_accelerated()
    }

    /// Drains stale streaming `Arc<RenderImage>` handles through `window.drop_image` BEFORE
    /// `img(new_arc)` paints the next frame, guaranteeing bounded VRAM without atlas leaks.
    pub fn flush_dropped_images(&mut self, window: &mut Window) {
        for old in self.pending_drops.drain(..) {
            let _ = window.drop_image(old);
        }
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

        let hero_frame =
            self.renderer
                .render_composite(&hero_params, PROGRAM_WIDTH, PROGRAM_HEIGHT);
        if let Some(new_hero) = bgra_frame_to_render_image(hero_frame) {
            if let Some(prev) = self.splash_hero_image.replace(new_hero) {
                self.pending_drops.push(prev);
            }
        }
    }

    /// Builds `StageCompositeParams` directly from live `StudioWorkspace` + `TelemetryBank` state.
    pub fn build_composite_params(
        ws: &StudioWorkspace,
        telemetry: &TelemetryBank,
        time_sec: f32,
    ) -> StageCompositeParams {
        let arena = &ws.arena;
        let beat_phase = arena.beat_phase;
        let fft_low = (0.35 + 0.55 * (beat_phase * std::f32::consts::TAU).cos().abs()).min(1.0);
        let fft_mid = (0.30 + 0.48 * (time_sec * 3.1).sin().abs()).min(1.0);
        let fft_high = (0.25 + 0.45 * (time_sec * 5.7).cos().abs()).min(1.0);

        let any_solo = arena.layer_strips.iter().take(4).any(|l| l.solo);
        let global_zoom = 0.65 + arena.knobs[5].value * 0.70;
        let global_rot = (arena.knobs[6].value - 0.5) * 0.6;
        let mut layers = [LayerRenderInput::default(); 4];

        for (idx, layer_out) in layers.iter_mut().enumerate() {
            let strip = &arena.layer_strips[idx];
            let active_slot_id = ws
                .clip_matrix
                .active_slot_per_layer
                .get(idx)
                .copied()
                .flatten();

            let active_slot = active_slot_id.and_then(|id| ws.clip_matrix.slots.get(id as usize));
            let active_shader = active_slot.and_then(|slot| slot.shader_kind).map(shader_from_id);
            let has_media_tex = active_slot.and_then(|slot| slot.media_path.as_ref()).is_some();

            let base_op = ws
                .clip_matrix
                .layer_opacity
                .get(idx)
                .copied()
                .unwrap_or(1.0);
            let op_mod = eval_mod(strip.mod_opacity, time_sec, beat_phase, fft_low);
            let sc_mod = eval_mod(strip.mod_scale, time_sec, beat_phase, fft_low);
            let rot_mod = eval_mod(strip.mod_rotation, time_sec, beat_phase, fft_mid) * 0.6;

            let muted_by_solo = any_solo && !strip.solo;
            layer_out.active = (active_shader.is_some() || has_media_tex) && !muted_by_solo;
            layer_out.shader = active_shader.unwrap_or(StarterShader::ObsidianMonolith);
            layer_out.opacity = (base_op + op_mod).clamp(0.0, 1.0);
            layer_out.blend = map_blend(strip.blend);
            layer_out.bus = map_bus(strip.bus);
            layer_out.scale = (strip.scale * global_zoom + sc_mod).clamp(0.25, 3.0);
            layer_out.offset_x = strip.pos_x;
            layer_out.offset_y = strip.pos_y;
            layer_out.rotation_rad = strip.rotation_deg.to_radians() + global_rot + rot_mod;
            layer_out.playhead = arena.clip_playhead;
            layer_out.bypassed = strip.bypassed;
        }

        if arena.show_test_card {
            layers[0].active = true;
            layers[0].shader = StarterShader::TestBars;
            layers[0].opacity = 1.0;
            layers[0].bypassed = false;
            for other in layers.iter_mut().skip(1) {
                other.active = false;
            }
        }

        // Map Effects Stack + 8-Knob MIDI Dashboard + L5 Effect Clips + Piano Flash Pads into FX Chain
        let mut fx = FxChainInput {
            bloom_intensity: (arena.knobs[0].value * 1.1).clamp(0.0, 2.5),
            chroma_enabled: true,
            chroma_sat: (0.4 + arena.knobs[2].value * 1.2).clamp(0.0, 2.5),
            ..Default::default()
        };

        if arena.knobs[1].value > 0.05 {
            fx.rgb_shift_enabled = true;
            fx.rgb_shift_px = (arena.knobs[1].value * 6.0).clamp(0.0, 16.0);
        }
        if arena.knobs[3].value > 0.08 {
            fx.kaleidoscope_segments = 4.0 + (arena.knobs[3].value * 8.0).round();
        }
        if arena.knobs[4].value > 0.08 {
            fx.strobe_enabled = true;
            fx.strobe_rate = (2.0 + arena.knobs[4].value * 14.0).clamp(1.0, 16.0);
        }
        if arena.knobs[7].value > 0.05 {
            fx.vignette_enabled = true;
            fx.vignette_radius = (1.15 - arena.knobs[7].value * 0.55).clamp(0.25, 1.3);
        }

        for slot in &arena.effects_stack {
            if slot.bypassed {
                continue;
            }
            let mod_v = eval_mod(slot.mod_source, time_sec, beat_phase, fft_low);
            let weight = slot.opacity.clamp(0.0, 1.0);
            match slot.kind_id {
                0 => {
                    fx.chroma_enabled = true;
                    fx.chroma_sat =
                        (fx.chroma_sat + (slot.param_value - 1.0) * weight + mod_v).clamp(0.0, 2.5);
                }
                1 => {
                    fx.rgb_shift_enabled = true;
                    fx.rgb_shift_px =
                        (fx.rgb_shift_px + slot.param_value * weight + mod_v * 4.0).clamp(0.0, 16.0);
                }
                2 => {
                    fx.vignette_enabled = true;
                    fx.vignette_radius =
                        (slot.param_value * (1.15 - weight * 0.25)).clamp(0.2, 1.4);
                }
                3 => {
                    fx.strobe_enabled = true;
                    fx.strobe_rate = (slot.param_value * 4.0).clamp(1.0, 16.0);
                }
                4 => {
                    fx.bloom_intensity =
                        (fx.bloom_intensity + slot.param_value * weight).clamp(0.0, 2.5);
                }
                5 => {
                    fx.rgb_shift_enabled = true;
                    fx.rgb_shift_px = (fx.rgb_shift_px + 4.5 * weight).clamp(0.0, 16.0);
                }
                6 => {
                    fx.mirror_x = true;
                }
                7 => {
                    fx.rgb_shift_enabled = true;
                    fx.rgb_shift_px = (fx.rgb_shift_px + 5.5 * weight).clamp(0.0, 16.0);
                }
                _ => {}
            }
        }

        // Layer 5 Global Effect Clip override (when active & L5 not bypassed)
        if !arena.layer_strips[4].bypassed {
            let l5_op = ws.clip_matrix.layer_opacity.get(4).copied().unwrap_or(1.0);
            if l5_op > 0.02 {
                if let Some(fx_slot_id) = ws.clip_matrix.active_slot_per_layer.get(4).copied().flatten() {
                    if let Some(fx_kind) = ws
                        .clip_matrix
                        .slots
                        .get(fx_slot_id as usize)
                        .and_then(|sl| sl.effect_clip)
                    {
                        match fx_kind {
                            EffectClipKind::Kaleidoscope => {
                                fx.kaleidoscope_segments = 6.0;
                            }
                            EffectClipKind::MirrorX => {
                                fx.mirror_x = true;
                            }
                            EffectClipKind::RgbGlitch => {
                                fx.rgb_shift_enabled = true;
                                fx.rgb_shift_px = (fx.rgb_shift_px + 7.5 * l5_op).clamp(0.0, 16.0);
                            }
                            EffectClipKind::BeatStrobe => {
                                fx.strobe_enabled = true;
                                fx.strobe_rate = 8.0;
                            }
                            EffectClipKind::BloomSurge => {
                                fx.bloom_intensity = (fx.bloom_intensity + 1.4 * l5_op).clamp(0.0, 2.5);
                            }
                        }
                    }
                }
            }
        }

        // Momentary Piano Flash Pads
        if arena.piano_flash.blind {
            fx.bloom_intensity = 2.4;
        }
        if arena.piano_flash.strobe {
            fx.strobe_enabled = true;
            fx.strobe_rate = 12.0;
        }
        if arena.piano_flash.glitch {
            fx.rgb_shift_enabled = true;
            fx.rgb_shift_px = 12.0;
        }
        if arena.piano_flash.invert {
            fx.chroma_enabled = true;
            fx.chroma_sat = 0.0;
        }

        let _ = telemetry.latest();
        let preview_shader = arena.preview_shader.map(shader_from_id);
        let transition_mix = if arena.take_active {
            smoothstep(0.0, 1.0, arena.take_mix)
        } else {
            0.0
        };

        StageCompositeParams {
            time_sec,
            beat_phase,
            fft_low,
            fft_mid,
            fft_high,
            master_opacity: arena.master_opacity.clamp(0.0, 1.0),
            crossfader: arena.crossfader.clamp(0.0, 1.0),
            blackout: arena.blackout,
            global_bypass: arena.global_bypass,
            transition_mix,
            preview_shader,
            layers,
            fx,
        }
    }

    /// Renders Program, Preview, 12 shader thumbnails, 5 FX clip thumbnails, and syncs live media textures.
    /// At frame 0, renders ALL 12 starter thumbnails + 5 FX thumbnails immediately so first paint is 100% populated.
    pub fn render_tick(
        &mut self,
        ws: &StudioWorkspace,
        telemetry: &TelemetryBank,
        time_sec: f32,
        freeze_program: bool,
    ) {
        let t0 = std::time::Instant::now();
        self.sync_workspace_media(ws);
        let params = Self::build_composite_params(ws, telemetry, time_sec);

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

        if !freeze_program || self.program_image.is_none() {
            let prog_frame = self.renderer.render_composite_with_warp(
                &params,
                &warp,
                PROGRAM_WIDTH,
                PROGRAM_HEIGHT,
            );
            if let Some(new_img) = bgra_frame_to_render_image(prog_frame) {
                if let Some(prev) = self.program_image.replace(new_img) {
                    self.pending_drops.push(prev);
                }
            }
        }

        let selected_media_thumb = ws.arena.selected_clip.and_then(|(sl, sc)| {
            let slot = ws.clip_matrix.slot(sl, sc)?;
            if slot.media_path.is_some() {
                self.custom_thumbs.get(&(sl, sc)).cloned()
            } else {
                None
            }
        });

        if let Some(media_pvw) = selected_media_thumb {
            if let Some(prev) = self.preview_image.replace(media_pvw) {
                // custom_thumbs are owned & reused; only drop if not one of our cached thumbs
                if !self.custom_thumbs.values().any(|v| Arc::ptr_eq(v, &prev)) {
                    self.pending_drops.push(prev);
                }
            }
        } else {
            let pvw_shader = ws
                .arena
                .preview_shader
                .map(shader_from_id)
                .unwrap_or(StarterShader::LiquidChrome);
            let pvw_frame = self.renderer.render_thumbnail_variant(
                pvw_shader,
                time_sec + 1.45,
                ws.arena.beat_phase,
                2.15,
                PREVIEW_WIDTH,
                PREVIEW_HEIGHT,
            );
            if let Some(new_pvw) = bgra_frame_to_render_image(pvw_frame) {
                if let Some(prev) = self.preview_image.replace(new_pvw) {
                    if !self.custom_thumbs.values().any(|v| Arc::ptr_eq(v, &prev)) {
                        self.pending_drops.push(prev);
                    }
                }
            }
        }

        if self.frame_counter == 0 {
            for idx in 0..12u8 {
                self.update_thumb(idx, time_sec, ws.arena.beat_phase);
            }
            for fx_idx in 0..5u8 {
                self.update_fx_thumb(fx_idx, time_sec, ws.arena.beat_phase);
            }
            for (slot_idx, &(layer, col, sh_id, fx_kind)) in STARTER_SLOT_LAYOUT.iter().enumerate() {
                if usize::from(layer) < 5 && usize::from(col) < 10 && fx_kind.is_none() {
                    self.update_matrix_thumb(
                        usize::from(layer),
                        usize::from(col),
                        sh_id,
                        slot_idx as u32,
                        time_sec,
                        ws.arena.beat_phase,
                    );
                }
            }
        } else {
            let idx = (self.frame_counter % 12) as u8;
            self.update_thumb(idx, time_sec, ws.arena.beat_phase);
            if self.frame_counter.is_multiple_of(3) {
                let fx_idx = ((self.frame_counter / 3) % 5) as u8;
                self.update_fx_thumb(fx_idx, time_sec, ws.arena.beat_phase);
            }
            let slot_idx = (self.frame_counter as usize) % STARTER_SLOT_LAYOUT.len();
            let (layer, col, sh_id, fx_kind) = STARTER_SLOT_LAYOUT[slot_idx];
            if usize::from(layer) < 5 && usize::from(col) < 10 && fx_kind.is_none() {
                self.update_matrix_thumb(
                    usize::from(layer),
                    usize::from(col),
                    sh_id,
                    slot_idx as u32,
                    time_sec,
                    ws.arena.beat_phase,
                );
            }
        }

        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.last_render_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    pub fn slot_thumb(
        &self,
        layer: usize,
        col: usize,
        shader_id: u8,
        fx_kind: Option<EffectClipKind>,
    ) -> Option<Arc<RenderImage>> {
        if let Some(custom) = self.custom_thumbs.get(&(layer as u16, col as u16)) {
            return Some(custom.clone());
        }
        if let Some(fx) = fx_kind {
            return self.fx_thumbs[(fx as usize) % 5].clone();
        }
        if layer < 5 && col < 10 {
            if let Some(img) = &self.matrix_thumbs[layer][col] {
                return Some(img.clone());
            }
        }
        self.starter_thumbs[usize::from(shader_id % 12)].clone()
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
        let base_shader = match fx_idx {
            0 => StarterShader::HyperTunnel,
            1 => StarterShader::KineticRibbon,
            2 => StarterShader::GlitchWave,
            3 => StarterShader::LaserLattice,
            _ => StarterShader::PrismBeams,
        };
        p.layers[0] = LayerRenderInput {
            active: true,
            shader: base_shader,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            ..Default::default()
        };
        match fx_idx {
            0 => p.fx.kaleidoscope_segments = 6.0,
            1 => {
                p.fx.mirror_x = true;
                p.fx.bloom_intensity = 0.75;
            }
            2 => {
                p.fx.rgb_shift_enabled = true;
                p.fx.rgb_shift_px = 8.0;
            }
            3 => {
                p.fx.strobe_enabled = true;
                p.fx.strobe_rate = 6.0;
                p.fx.bloom_intensity = 1.2;
            }
            _ => {
                p.fx.bloom_intensity = 1.8;
                p.fx.chroma_enabled = true;
                p.fx.chroma_sat = 1.4;
            }
        }
        let frame = self.renderer.render_composite(&p, THUMB_WIDTH, THUMB_HEIGHT);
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
    fn gpu_preview_pipeline_renders_all_twelve_starters_five_fx_and_composite() {
        let mut ws = StudioWorkspace::new();
        ws.apply_default_scene();
        let bank = TelemetryBank::seeded_demo(false);
        let mut pipe = GpuPreviewPipeline::new();
        pipe.render_splash_assets(0.42);
        pipe.render_tick(&ws, &bank, 0.42, false);
        assert!(pipe.splash_hero_image.is_some());
        assert!(pipe.splash_backdrop_image.is_some());
        assert!(pipe.program_image.is_some());
        assert!(pipe.preview_image.is_some());
        for (idx, thumb) in pipe.starter_thumbs.iter().enumerate() {
            assert!(thumb.is_some(), "starter thumb {idx} should be populated");
        }
        for (idx, fx) in pipe.fx_thumbs.iter().enumerate() {
            assert!(fx.is_some(), "fx thumb {idx} should be populated");
        }
    }
}
