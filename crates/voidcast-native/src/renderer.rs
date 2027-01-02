//! Real `wgpu 31.0.1` offscreen WGSL procedural generator and multi-layer stage compositor.
//!
//! Renders straight into `wgpu::TextureFormat::Bgra8Unorm` with cached `(width, height)` targets
//! and staging readback buffers so 64px-aligned widths (`256x144`, `512x288`, `768x432`) copy
//! directly into GPUI `RenderImage` with zero CPU channel swap and zero row padding.
//!
//! On headless systems without a hardware GPU adapter (such as GPU-less Linux CI),
//! `OffscreenStageRenderer` falls back cleanly to a matching CPU rasterizer.

use std::collections::HashMap;
use std::sync::Arc;

use crate::{backend_name as wgpu_backend_name, block_on, device_type_priority};

const STAGE_COMPOSITOR_WGSL: &str = concat!(
    include_str!("../shaders/stage_compositor.wgsl"),
    "\n",
    include_str!("../shaders/ordered_fx.wgsl"),
);
mod gpu;
mod pages;
mod readback;
#[cfg(test)]
mod readback_tests;
#[cfg(test)]
mod ordered_tests;
mod plan;
mod cue;
mod upload;
use upload::TextureUpload;
pub use plan::{FxKind, FxOp, FxRack, RACK_CAPACITY};

// 4 stage vec4s + 4*5 per-layer vec4s + 4 warp vec4s, then a bounded
// program shared across the prepasses and output of a single frame.
const UNIFORM_HEADER_VECS: usize = 4 + 4 * 5 + 4;
const UNIFORM_BUFFER_SIZE: usize = 16 * (UNIFORM_HEADER_VECS + plan::MAX_OPS);

/// Built-in procedural WGSL starter shaders. Numeric IDs are persisted.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StarterShader {
    AudioFft = 0,
    PrismBeams = 1,
    GlitchWave = 2,
    PulseScan = 3,
    TestBars = 4,
    StageGrid = 5,
    ObsidianMonolith = 6,
    LiquidChrome = 7,
    HyperTunnel = 8,
    LaserLattice = 9,
    CausticGlass = 10,
    KineticRibbon = 11,
    BeatDot = 12,
}

impl StarterShader {
    /// All built-in procedural WGSL shaders in canonical index order.
    pub const ALL: [StarterShader; 13] = [
        Self::AudioFft,
        Self::PrismBeams,
        Self::GlitchWave,
        Self::PulseScan,
        Self::TestBars,
        Self::StageGrid,
        Self::ObsidianMonolith,
        Self::LiquidChrome,
        Self::HyperTunnel,
        Self::LaserLattice,
        Self::CausticGlass,
        Self::KineticRibbon,
        Self::BeatDot,
    ];

    /// Converts a numeric shader id into a `StarterShader`, defaulting safely.
    pub const fn from_u32(v: u32) -> Self {
        match v {
            0 => Self::AudioFft,
            1 => Self::PrismBeams,
            2 => Self::GlitchWave,
            3 => Self::PulseScan,
            4 => Self::TestBars,
            5 => Self::StageGrid,
            6 => Self::ObsidianMonolith,
            7 => Self::LiquidChrome,
            8 => Self::HyperTunnel,
            9 => Self::LaserLattice,
            10 => Self::CausticGlass,
            11 => Self::KineticRibbon,
            12 => Self::BeatDot,
            _ => Self::AudioFft,
        }
    }
}

/// GPU multi-layer blend modes.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendModeGpu {
    Alpha = 0,
    Add = 1,
    Screen = 2,
    Multiply = 3,
    Add50 = 4,
    LumaKey = 5,
}

/// A/B crossfader bus routing per layer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CrossfaderBusGpu {
    Thru = 0,
    BusA = 1,
    BusB = 2,
}

/// Render state for a single composition layer (`L1`..`L4`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerRenderInput {
    pub active: bool,
    pub shader: StarterShader,
    pub opacity: f32,
    pub blend: BlendModeGpu,
    pub bus: CrossfaderBusGpu,
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub rotation_rad: f32,
    /// Media only: 0 = Fill (center crop), 1 = Fit (transparent margins),
    /// 2 or unknown = Stretch (legacy default). Generators ignore this.
    pub fit_mode: u8,
    /// Static, highlight-safe source correction; 100 preserves the original pixels.
    pub media_gain_pct: u16,
    /// Legacy additive playhead for hosts which free-run on stage time.
    pub playhead: f32,
    /// Explicit source-local shader clock. Does not affect global FX or beat phase.
    pub source_time_sec: Option<f32>,
    /// Source-local visual controls [beat, low, mid, high]. A paused generator
    /// may hold these independently from time-varying stage and rack effects.
    pub source_signal: Option<[f32; 4]>,
    pub bypassed: bool,
    /// Per-clip variation seed (packed into `xform_b.w`; `0.0` = canonical framing).
    pub variant_seed: f32,
    /// Ordered effects attached to the current clip, ahead of the layer strip.
    pub clip_fx: FxRack,
    /// FX applied to this source before it is blended into the stage.
    pub fx: FxChainInput,
}

impl LayerRenderInput {
    fn media_gain_delta(&self) -> f32 {
        match self.media_gain_pct {
            pct @ 70..=180 => (f32::from(pct) - 100.) * 0.01,
            _ => 0.,
        }
    }

    // Inverse image placement: map centered, unrotated stage UVs to the
    // original upload's UVs, never those of the stage-sized FX scratch.
    fn media_uv_scale(&self, source: Option<[u32; 2]>, target: [u32; 2]) -> [f32; 2] {
        let Some([w, h]) = source else { return [1.; 2] };
        if self.fit_mode > 1 || w == 0 || h == 0 {
            return [1.; 2];
        }
        let x = f64::from(target[0]) * f64::from(h);
        let y = f64::from(target[1]) * f64::from(w);
        let ratio = [(x / y) as f32, (y / x) as f32];
        if self.fit_mode == 0 {
            ratio.map(|v| v.min(1.))
        } else {
            ratio.map(|v| v.max(1.))
        }
    }

    fn shader_signal(&self, stage: &StageCompositeParams) -> [f32; 4] {
        self.source_signal
            .filter(|v| v.iter().all(|x| x.is_finite()))
            .unwrap_or([stage.beat_phase, stage.fft_low, stage.fft_mid, stage.fft_high])
    }

    fn shader_time(&self, global: f32) -> f32 {
        self.source_time_sec.filter(|v| v.is_finite()).unwrap_or(global + self.playhead * 4.)
    }
}

impl Default for LayerRenderInput {
    fn default() -> Self {
        Self {
            active: false,
            shader: StarterShader::AudioFft,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            bus: CrossfaderBusGpu::Thru,
            scale: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            rotation_rad: 0.0,
            fit_mode: 2,
            media_gain_pct: 100,
            playhead: 0.0,
            source_time_sec: None,
            source_signal: None,
            bypassed: false,
            variant_seed: 0.0,
            clip_fx: FxRack::default(),
            fx: FxChainInput::default(),
        }
    }
}

/// Master post-processing FX chain parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxChainInput {
    /// Inspector slots, in project order. Independent of momentary live controls.
    pub rack: FxRack,
    /// Momentary pad effects for this frame, after the authored master rack.
    /// Only StageCompositeParams::fx consumes this field; layer copies ignore it.
    pub performance: FxRack,
    pub chroma_enabled: bool,
    pub chroma_sat: f32,
    pub rgb_shift_enabled: bool,
    pub rgb_shift_px: f32,
    pub vignette_enabled: bool,
    pub vignette_radius: f32,
    pub strobe_enabled: bool,
    pub strobe_rate: f32,
    /// Radial mirror kaleidoscope fold count (`0.0` = off, `>= 2.0` = e.g. `6.0`-fold mirror).
    pub kaleidoscope_segments: f32,
    /// Bilateral horizontal mirror symmetry around center X.
    pub mirror_x: bool,
    /// Single-pass HDR specular bloom boost (`0.0` = off, `0.0..=2.5` = bloom strength).
    pub bloom_intensity: f32,
    /// Spatial FX morph between unmodified and transformed UV coordinates.
    pub kaleidoscope_mix: f32,
    pub mirror_mix: f32,
    pub vignette_mix: f32,
    pub strobe_mix: f32,
    /// True: rate is an integer subdivision of the transport beat, otherwise Hz.
    pub strobe_beat_sync: bool,
    /// Normalized scanline displacement, beat impulse, and luminance palette mix.
    pub glitch_tear: f32,
    pub beat_refraction: f32,
    pub color_flow: f32,
    /// Highlight local color transitions in the stage composite.
    pub edge_glow: f32,
    /// Extra magnification for live FX pads (0 = off, 1 = 2x). This is a
    /// transient strip control, independent of the authored Zoom slot.
    pub punch_zoom: f32,
    /// Radial displacement per color channel in pixels at half the stage height.
    pub radial_shift_px: f32,
    /// Nominal block size at a 432-pixel canvas height; zero is unmodified.
    pub pixelate_px: f32,
    /// Reduction from 256 to 2 levels, and dry/wet ratio in display space.
    pub posterize: f32,
    pub posterize_mix: f32,
    /// One turn is the identity regardless of the wet ratio.
    pub hue_turns: f32,
    pub hue_mix: f32,
    pub invert_mix: f32,
    /// Beat-swept slats and brush wash. Both preserve the black floor.
    pub beat_blinds: f32,
    pub ink_tide: f32,
    /// Mirrored contact sheet and beat-driven radial twist.
    pub prism_tile: f32,
    pub orbit_twist: f32,
}

impl Default for FxChainInput {
    fn default() -> Self {
        Self {
            rack: FxRack::default(),
            performance: FxRack::default(),
            chroma_enabled: false,
            chroma_sat: 1.0,
            rgb_shift_enabled: false,
            rgb_shift_px: 0.0,
            vignette_enabled: false,
            vignette_radius: 0.85,
            strobe_enabled: false,
            strobe_rate: 4.0,
            kaleidoscope_segments: 0.0,
            mirror_x: false,
            bloom_intensity: 0.0,
            kaleidoscope_mix: 1.0,
            mirror_mix: 1.0,
            vignette_mix: 1.0,
            strobe_mix: 1.0,
            strobe_beat_sync: false,
            glitch_tear: 0.0,
            beat_refraction: 0.0,
            color_flow: 0.0,
            edge_glow: 0.0,
            punch_zoom: 0.0,
            radial_shift_px: 0.0,
            pixelate_px: 0.0,
            posterize: 0.0,
            posterize_mix: 1.0,
            hue_turns: 0.0,
            hue_mix: 1.0,
            invert_mix: 0.0,
            beat_blinds: 0.0,
            ink_tide: 0.0,
            prism_tile: 0.0,
            orbit_twist: 0.0,
        }
    }
}

/// 4-corner perspective slice warp and soft edge-blending configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceWarpInput {
    pub enabled: bool,
    /// Output quad corners in normalized `[0..1]` screen space: `[TL, TR, BR, BL]`.
    pub corners: [[f32; 2]; 4],
    /// Soft edge-blend feather widths in `[0..0.5]`: `[left, right, top, bottom]`.
    pub edge_blend: [f32; 4],
    /// Edge-blend gamma curve (default `2.2`).
    pub gamma: f32,
}

impl Default for SliceWarpInput {
    fn default() -> Self {
        Self {
            enabled: false,
            corners: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            edge_blend: [0.0; 4],
            gamma: 2.2,
        }
    }
}

/// Full composition parameters for a single stage render pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageCompositeParams {
    pub time_sec: f32,
    pub beat_phase: f32,
    pub fft_low: f32,
    pub fft_mid: f32,
    pub fft_high: f32,
    pub master_opacity: f32,
    pub crossfader: f32,
    pub blackout: bool,
    pub global_bypass: bool,
    pub transition_mix: f32,
    pub preview_shader: Option<StarterShader>,
    /// Bottom to top. Entries are physical indices into `layers`, not positions
    /// in a view. Textures, cue leases, shader state and FX stay at those indices.
    pub layer_order: [u8; 4],
    pub layers: [LayerRenderInput; 4],
    pub fx: FxChainInput,
}

impl Default for StageCompositeParams {
    fn default() -> Self {
        Self {
            time_sec: 0.0,
            beat_phase: 0.0,
            fft_low: 0.0,
            fft_mid: 0.0,
            fft_high: 0.0,
            master_opacity: 1.0,
            crossfader: 0.5,
            blackout: false,
            global_bypass: false,
            transition_mix: 0.0,
            preview_shader: None,
            layer_order: [0, 1, 2, 3],
            layers: [LayerRenderInput::default(); 4],
            fx: FxChainInput::default(),
        }
    }
}

impl StageCompositeParams {
    // Validate once per pass even for non-Studio clients of this public API.
    // Reject the whole permutation rather than silently dropping a source.
    fn draw_order(&self) -> [usize; 4] {
        let mut sorted = self.layer_order;
        sorted.sort_unstable();
        if sorted == [0, 1, 2, 3] {
            self.layer_order.map(usize::from)
        } else {
            [0, 1, 2, 3]
        }
    }
}

/// Rendered BGRA8 pixel buffer ready for GPUI `RenderImage` upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

struct TargetSlot {
    last_used: u64,
    fx: gpu::FxTargets,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    // Samples this exact view, not its current pixels or the proxy size.
    // Releasing the source target also retires its dependent binding.
    monitor_inputs: Option<wgpu::BindGroup>,
    staging_buffer: readback::Staging,
    secondary_staging: Option<readback::Staging>,
    take: Option<gpu::TakeTargets>,
}

struct LayerTextureSlot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: gpu::Pipelines,
    uniform_buffer: wgpu::Buffer,
    bind_group_layout: wgpu::BindGroupLayout,
    layer_textures: [LayerTextureSlot; 4],
    cue_texture: Option<LayerTextureSlot>,
    layer_sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    cue_binding: Option<(usize, wgpu::BindGroup)>,
    targets: HashMap<(u32, u32), TargetSlot>,
    monitor: Option<TargetSlot>,
    pages: pages::Pages,
    serial: u64,
}

/// Persistent offscreen `wgpu 31.0.1` WGSL renderer with cached targets and CPU CI fallback.
pub struct OffscreenStageRenderer {
    gpu: Option<GpuState>,
    adapter_name: String,
    backend_name: String,
    driver_info: String,
    gpu_accelerated: bool,
    cpu_layer_textures: LayerMedia,
    cpu_cue: Option<LayerPixels>,
    layer_use_texture: [bool; 4],
    slice_warp: SliceWarpInput,
}

impl Default for OffscreenStageRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl OffscreenStageRenderer {
    /// Probes the highest-priority `wgpu` hardware adapter and initializes the persistent WGSL pipeline.
    pub fn new() -> Self {
        match Self::try_init_gpu() {
            Some((gpu, adapter_name, backend_name, driver_info, gpu_accelerated)) => Self {
                gpu: Some(gpu),
                adapter_name,
                backend_name,
                driver_info,
                gpu_accelerated,
                cpu_layer_textures: [None, None, None, None],
                cpu_cue: None,
                layer_use_texture: [false; 4],
                slice_warp: SliceWarpInput::default(),
            },
            None => Self {
                gpu: None,
                adapter_name: "CPU Software Fallback".to_owned(),
                backend_name: "Software".to_owned(),
                driver_info: String::new(),
                gpu_accelerated: false,
                cpu_layer_textures: [None, None, None, None],
                cpu_cue: None,
                layer_use_texture: [false; 4],
                slice_warp: SliceWarpInput::default(),
            },
        }
    }

    fn try_init_gpu() -> Option<(GpuState, String, String, String, bool)> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(desc);
        let adapters = block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));

        // On Windows, the legacy FXC optimizer can take minutes on this compositor.
        // Prefer a hardware Vulkan device there, keeping DX12 and Metal available.
        let prefer_dx12 = std::env::var("VOIDCAST_GPU_BACKEND")
            .is_ok_and(|s| s.eq_ignore_ascii_case("dx12"));
        let best_from_enum = adapters.into_iter().min_by_key(|adapter| {
            let info = adapter.get_info();
            let backend_rank = match info.backend {
                wgpu::Backend::Dx12 => u8::from(!prefer_dx12),
                wgpu::Backend::Vulkan => u8::from(prefer_dx12),
                wgpu::Backend::Metal => 0,
                wgpu::Backend::Gl => 2,
                wgpu::Backend::BrowserWebGpu => 3,
                wgpu::Backend::Noop => 4,
            };
            (device_type_priority(info.device_type), backend_rank)
        });

        let adapter = match best_from_enum {
            Some(a) => a,
            None => block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                ..Default::default()
            }))
            .ok()?,
        };

        let info = adapter.get_info();
        if info.backend == wgpu::Backend::Noop || info.device_type == wgpu::DeviceType::Cpu {
            return None;
        }

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("voidcast-offscreen-stage-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            default_queue: wgpu::QueueDescriptor::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            trace: wgpu::Trace::Off,
        }))
        .ok()?;

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-compositor-wgsl"),
            source: wgpu::ShaderSource::Wgsl(STAGE_COMPOSITOR_WGSL.into()),
        });
        let comp_info = block_on(shader.get_compilation_info());
        let mut has_shader_err = false;
        for msg in &comp_info.messages {
            if msg.message_type == wgpu::CompilationMessageType::Error {
                has_shader_err = true;
                eprintln!("[WGSL ERROR] {:?}: {}", msg.location, msg.message);
            }
        }
        if block_on(scope.pop()).is_some() || has_shader_err {
            return None;
        }

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-compositor-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: core::num::NonZeroU64::new(UNIFORM_BUFFER_SIZE as u64),
                    },
                    count: None,
                },
                layer_tex_bgl_entry(1),
                layer_tex_bgl_entry(2),
                layer_tex_bgl_entry(3),
                layer_tex_bgl_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-compositor-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = gpu::Pipelines::new(&device, &pipeline_layout, &shader);
        if let Some(err) = block_on(scope.pop()) {
            eprintln!("[WGSL PIPELINE] {err}");
            return None;
        }

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-compositor-uniforms"),
            size: UNIFORM_BUFFER_SIZE as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let default_px = [0u8, 0, 0, 255];
        let layer_textures = [
            create_layer_texture(&device, &queue, 0, 1, 1, &default_px),
            create_layer_texture(&device, &queue, 1, 1, 1, &default_px),
            create_layer_texture(&device, &queue, 2, 1, 1, &default_px),
            create_layer_texture(&device, &queue, 3, 1, 1, &default_px),
        ];

        let layer_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-layer-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let bind_group = build_stage_bind_group(
            &device,
            &bind_group_layout,
            &uniform_buffer,
            layer_textures.each_ref().map(|l| &l.view),
            &layer_sampler,
        );

        let gpu_accelerated = info.device_type != wgpu::DeviceType::Cpu;
        let gpu_state = GpuState {
            device,
            queue,
            pipelines,
            uniform_buffer,
            bind_group_layout,
            layer_textures,
            cue_texture: None,
            layer_sampler,
            bind_group,
            cue_binding: None,
            targets: HashMap::new(),
            monitor: None,
            pages: Default::default(),
            serial: 0,
        };

        Some((
            gpu_state,
            info.name,
            wgpu_backend_name(info.backend).to_owned(),
            info.driver_info,
            gpu_accelerated,
        ))
    }

    /// Name of the active `wgpu` adapter (or software fallback label).
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Graphics backend name (`Dx12`, `Metal`, `Vulkan`, or `Software`).
    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    /// Driver details reported by the active `wgpu` adapter, when the backend exposes them.
    pub fn driver_info(&self) -> &str {
        &self.driver_info
    }

    /// Returns `true` when backed by a non-CPU `wgpu` hardware adapter.
    pub fn is_gpu_accelerated(&self) -> bool {
        self.gpu_accelerated
    }

    /// Shape check, not a performance or available-VRAM guarantee.
    pub fn supports_gpu_size(&self, width: u32, height: u32) -> bool {
        self.gpu_accelerated && width > 0 && height > 0 && width.max(height) <= self.texture_limit()
            && self.gpu.as_ref().is_some_and(|gpu| {
                let alignment=u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                let stride=(u64::from(width)*4).div_ceil(alignment)*alignment;
                stride.saturating_mul(u64::from(height)) <= gpu.device.limits().max_buffer_size
            })
    }

    /// Release an obsolete viewport and its HDR scratch surfaces on an
    /// explicit output resize instead of waiting for cache pressure.
    pub fn release_target(&mut self, [width, height]: [u32; 2]) {
        if let Some(gpu) = &mut self.gpu {
            gpu.targets.remove(&(width, height));
        }
    }

    /// Renders a single procedural starter shader thumbnail into a GPUI-ready BGRA8 frame.
    pub fn render_thumbnail(
        &mut self,
        shader: StarterShader,
        time_sec: f32,
        beat_phase: f32,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        self.render_thumbnail_variant(shader, time_sec, beat_phase, 0.0, width, height)
    }

    /// Renders a single procedural starter shader thumbnail with an explicit per-clip variation seed.
    pub fn render_thumbnail_variant(
        &mut self,
        shader: StarterShader,
        time_sec: f32,
        beat_phase: f32,
        variant_seed: f32,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        let mut params = StageCompositeParams {
            time_sec,
            beat_phase,
            layer_order: [0, 1, 2, 3],
            fft_low: 0.55,
            fft_mid: 0.45,
            fft_high: 0.35,
            master_opacity: 1.0,
            crossfader: 0.5,
            blackout: false,
            global_bypass: false,
            transition_mix: 0.0,
            preview_shader: None,
            layers: [LayerRenderInput::default(); 4],
            fx: FxChainInput::default(),
        };
        params.layers[0].active = true;
        params.layers[0].shader = shader;
        params.layers[0].variant_seed = variant_seed;
        if shader == StarterShader::BeatDot {
            // Static library portrait: smiling, never caught mid-blink.
            params.layers[0].source_signal = Some([0., 0.63, 0., 0.58]);
        }
        self.render_composite_internal(&params, &SliceWarpInput::default(), [false; 4], width, height)
    }

    /// Uploads a BGRA8 image/video frame to `layer_idx` (`0..4`) and enables texture sampling
    /// for that layer. Reallocates the GPU texture if dimensions change and updates the CPU fallback copy.
    pub fn upload_layer_texture(
        &mut self,
        layer_idx: usize,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) {
        self.try_upload_layer_texture(layer_idx, width, height, bgra);
    }

    /// A rejected upload clears the previous texture. Callers tracking a
    /// media identity must not mark it ready until this returns true.
    pub fn try_upload_layer_texture(
        &mut self,
        layer_idx: usize,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> bool {
        self.upload_layer(layer_idx, width, height, TextureUpload::Borrowed(bgra))
    }

    /// Upload immutable, tightly packed BGRA from a file or an owned bridge reply.
    /// The CPU fallback can share it. Recyclable buffers must use the slice API.
    pub fn try_upload_decoded_layer_texture(
        &mut self,
        layer_idx: usize,
        width: u32,
        height: u32,
        bgra: &Arc<Vec<u8>>,
    ) -> bool {
        self.upload_layer(layer_idx, width, height, TextureUpload::Decoded(bgra))
    }

    fn upload_layer(
        &mut self,
        layer_idx: usize,
        width: u32,
        height: u32,
        src: TextureUpload<'_>,
    ) -> bool {
        let limit = self.texture_limit();
        let Some(slot) = self.cpu_layer_textures.get_mut(layer_idx) else {
            return false;
        };
        // A freshly triggered transport may refer to the exact warm still
        // already on this layer. Skip only the redundant queue write.
        if src.resident(slot, width, height)
            && self.gpu.as_ref().is_none_or(|gpu| {
                let bound = &gpu.layer_textures[layer_idx];
                (bound.width, bound.height) == (width, height)
            })
        {
            // Muting sampling did not release the texture or its CPU copy.
            self.layer_use_texture[layer_idx] = true;
            return true;
        }
        let Some(pixels) = src.store(slot, width, height, limit) else {
            self.clear_layer_texture(layer_idx);
            return false;
        };
        self.layer_use_texture[layer_idx] = true;

        if let Some(gpu) = self.gpu.as_mut() {
            let slot = &mut gpu.layer_textures[layer_idx];
            if slot.width != width || slot.height != height {
                *slot = create_layer_texture(&gpu.device, &gpu.queue, layer_idx, width, height, pixels);
                gpu.rebind_inputs();
            } else {
                write_layer_texture_bytes(&gpu.queue, &slot.texture, width, height, pixels);
            }
        }
        true
    }

    /// Submit queued texture writes without drawing, mapping or waiting.
    /// Use only on upload-only ticks (e.g. a held Program with no Preview);
    /// a normal draw already flushes the writes with its command buffer.
    pub fn flush_texture_uploads(&self) {
        if let Some(gpu) = &self.gpu {
            let _ = gpu.queue.submit([]);
        }
    }

    /// Releases `layer_idx` (`0..4`) uploaded media and resets its GPU texture to 1×1 black.
    pub fn clear_layer_texture(&mut self, layer_idx: usize) {
        if layer_idx >= 4 {
            return;
        }
        self.layer_use_texture[layer_idx] = false;
        if self.cpu_layer_textures[layer_idx].take().is_none() {
            return;
        }

        if let Some(gpu) = self.gpu.as_mut() {
            let default_px = [0u8, 0, 0, 255];
            let slot = &mut gpu.layer_textures[layer_idx];
            if slot.width != 1 || slot.height != 1 {
                *slot = create_layer_texture(&gpu.device, &gpu.queue, layer_idx, 1, 1, &default_px);
                gpu.rebind_inputs();
            } else {
                write_layer_texture_bytes(&gpu.queue, &slot.texture, 1, 1, &default_px);
            }
        }
    }

    /// Toggles whether `layer_idx` (`0..4`) samples its uploaded texture instead of its procedural shader.
    pub fn set_layer_use_texture(&mut self, layer_idx: usize, enabled: bool) {
        if layer_idx < 4 {
            self.layer_use_texture[layer_idx] = enabled;
        }
    }

    /// Returns whether `layer_idx` (`0..4`) currently samples an uploaded texture.
    pub fn layer_use_texture(&self, layer_idx: usize) -> bool {
        self.layer_use_texture.get(layer_idx).copied().unwrap_or(false)
    }

    /// Sets the active 4-corner perspective slice warp and edge-blend configuration for `render_composite`.
    pub fn set_slice_warp(&mut self, warp: SliceWarpInput) {
        self.slice_warp = warp;
    }

    /// Returns the active 4-corner perspective slice warp configuration.
    pub fn slice_warp(&self) -> SliceWarpInput {
        self.slice_warp
    }

    /// Renders the full 4-layer composite + transition + post-FX + configured slice warp into BGRA8.
    pub fn render_composite(
        &mut self,
        params: &StageCompositeParams,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        let warp = self.slice_warp;
        let use_tex = self.layer_use_texture;
        self.render_composite_internal(params, &warp, use_tex, width, height)
    }

    /// Renders the full 4-layer composite with an explicit 4-corner perspective slice warp override.
    pub fn render_composite_with_warp(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        let use_tex = self.layer_use_texture;
        self.render_composite_internal(params, warp, use_tex, width, height)
    }

    fn render_composite_internal(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        use_texture: [bool; 4],
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        let w = width.max(1);
        let h = height.max(1);
        // Reject unusable target geometry before resource creation or CPU
        // fallback allocation. A sentinel is opaque black, never stale media.
        if w.max(h) > self.texture_limit() || u64::from(w) * u64::from(h) > 8192 * 4320 {
            return RenderedFrame { width: 1, height: 1, bgra: vec![0,0,0,255] };
        }

        if let Some(gpu) = self.gpu.as_mut()
            && let Some(frame) = Self::render_gpu(
                gpu,
                params,
                warp,
                texture_sizes(&self.cpu_layer_textures, use_texture),
                w,
                h,
                std::time::Duration::from_secs(3),
            )
        {
            return frame;
        }

        cpu_fallback::render_composite_full(params, warp, &self.cpu_layer_textures, use_texture, w, h)
    }

    fn render_gpu(
        gpu: &mut GpuState,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        sizes: [Option<[u32; 2]>; 4],
        width: u32,
        height: u32,
        timeout: std::time::Duration,
    ) -> Option<RenderedFrame> {
        Self::submit_gpu(
            gpu,
            params,
            warp,
            sizes,
            width,
            height,
            readback::Kind::Primary,
        )?
        .finish(gpu, timeout)
    }

    fn submit_gpu(
        gpu: &mut GpuState,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        sizes: [Option<[u32; 2]>; 4],
        width: u32,
        height: u32,
        kind: readback::Kind,
    ) -> Option<readback::Pending> {
        let stride = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        if u64::from(stride) * u64::from(height) > gpu.device.limits().max_buffer_size {
            return None;
        }
        let plan = plan::Plan::new(params);
        gpu.reserve_target(
            (width, height),
            &plan,
            warp.enabled,
            kind == readback::Kind::Secondary,
        );
        let encoder = Self::encode_display(gpu, params, warp, sizes, [width, height], &plan, false)?;
        let slot = gpu.targets.get_mut(&(width, height))?;
        readback::Pending::submit(&gpu.device, &gpu.queue, encoder, slot, kind, &mut gpu.pages)
    }

    // The caller reserves the entire draw before encoding. Submit before another scene's
    // uniform write; the outgoing and incoming scenes share one HDR scratch chain.
    fn encode_display(
        gpu: &mut GpuState,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        sizes: [Option<[u32; 2]>; 4],
        [width, height]: [u32; 2],
        plan: &plan::Plan,
        incoming: bool,
    ) -> Option<wgpu::CommandEncoder> {
        let uniform_bytes = pack_uniforms(params, warp, sizes, width, height, plan);
        gpu.queue
            .write_buffer(&gpu.uniform_buffer, 0, &uniform_bytes);

        let slot = gpu
            .targets
            .entry((width, height))
            .or_insert_with(|| TargetSlot::new(&gpu.device, width, height, gpu.serial));
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("voidcast-stage-encoder"),
            });

        gpu::Frame {
            device: &gpu.device,
            pipelines: &gpu.pipelines,
            layout: &gpu.bind_group_layout,
            uniform: &gpu.uniform_buffer,
            sampler: &gpu.layer_sampler,
            layers: &gpu.layer_textures,
            original: &gpu.bind_group,
            commands: &mut encoder,
        }
        .render(slot, plan, warp.enabled, incoming)?;
        Some(encoder)
    }
}

fn layer_tex_bgl_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn write_layer_texture_bytes(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bgra: &[u8],
) {
    #[cfg(test)]
    upload::GPU_WRITES.with(|count| count.set(count.get() + 1));
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bgra,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn create_layer_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    idx: usize,
    width: u32,
    height: u32,
    bgra: &[u8],
) -> LayerTextureSlot {
    let label = format!("voidcast-layer-tex-{idx}");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    write_layer_texture_bytes(queue, &texture, width, height, bgra);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    LayerTextureSlot {
        texture,
        view,
        width,
        height,
    }
}

fn build_stage_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    views: [&wgpu::TextureView; 4],
    layer_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-compositor-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(views[1]),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(views[2]),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(views[3]),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(layer_sampler),
            },
        ],
    })
}

/// Computes the 3x3 inverse projective homography mapping normalized screen `(sx, sy)` to
/// source stage `(u, v) in [0, 1]^2` for output quad corners `[TL, TR, BR, BL]`.
pub fn compute_inverse_homography(corners: &[[f32; 2]; 4]) -> [[f32; 3]; 3] {
    let [x0, y0] = corners[0];
    let [x1, y1] = corners[1];
    let [x2, y2] = corners[2];
    let [x3, y3] = corners[3];

    let dx1 = x1 - x2;
    let dy1 = y1 - y2;
    let dx2 = x3 - x2;
    let dy2 = y3 - y2;
    let sx = x0 - x1 + x2 - x3;
    let sy = y0 - y1 + y2 - y3;
    let denom = dx1 * dy2 - dx2 * dy1;

    if denom.abs() < 1e-8 {
        // Degenerate quad: map every pixel outside [0, 1]^2 so it renders pure black safely.
        return [[0.0, 0.0, -1.0], [0.0, 0.0, -1.0], [0.0, 0.0, 1.0]];
    }

    let (g, h) = if sx.abs() < 1e-7 && sy.abs() < 1e-7 {
        (0.0, 0.0)
    } else {
        (
            (sx * dy2 - sy * dx2) / denom,
            (dx1 * sy - dy1 * sx) / denom,
        )
    };

    let a = x1 - x0 + g * x1;
    let b = x3 - x0 + h * x3;
    let c = x0;
    let d = y1 - y0 + g * y1;
    let e = y3 - y0 + h * y3;
    let f = y0;

    let c00 = e - f * h;
    let c01 = -(d - f * g);
    let c02 = d * h - e * g;
    let det = a * c00 + b * c01 + c * c02;

    if det.abs() < 1e-9 || !det.is_finite() {
        return [[0.0, 0.0, -1.0], [0.0, 0.0, -1.0], [0.0, 0.0, 1.0]];
    }

    let inv_det = 1.0 / det;
    [
        [(e - f * h) * inv_det, (c * h - b) * inv_det, (b * f - c * e) * inv_det],
        [(f * g - d) * inv_det, (a - c * g) * inv_det, (c * d - a * f) * inv_det],
        [(d * h - e * g) * inv_det, (b * g - a * h) * inv_det, (a * e - b * d) * inv_det],
    ]
}

fn push_vec4_f32(buf: &mut [u8], cursor: &mut usize, v: [f32; 4]) {
    for x in v {
        buf[*cursor..*cursor + 4].copy_from_slice(&x.to_le_bytes());
        *cursor += 4;
    }
}

fn push_vec4_u32(buf: &mut [u8], cursor: &mut usize, v: [u32; 4]) {
    for x in v {
        buf[*cursor..*cursor + 4].copy_from_slice(&x.to_le_bytes());
        *cursor += 4;
    }
}

type LayerPixels = (u32, u32, Arc<Vec<u8>>);
type LayerMedia = [Option<LayerPixels>; 4];

/// Private column sketch for the operator. This takes only small BGRA
/// posters already in memory. It cannot attach to the renderer, the
/// output warp, GPU targets or any decoder.
pub fn render_storyboard(
    params: &StageCompositeParams,
    media: &LayerMedia,
    [w, h]: [u32; 2],
) -> Option<RenderedFrame> {
    if w == 0 || h == 0 || w > 1024 || h > 1024 || w * h > 512 * 288 {
        return None;
    }
    for (width, height, bytes) in media.iter().flatten() {
        if *width == 0
            || *height == 0
            || *width > 2048
            || *height > 2048
            || width * height > 1024 * 1024
            || bytes.len() != (width * height * 4) as usize
        {
            return None;
        }
    }
    let image = cpu_fallback::render_composite_full(
        params,
        &SliceWarpInput::default(),
        media,
        std::array::from_fn(|i| media[i].is_some()),
        w,
        h,
    );
    (image.width == w && image.height == h && image.bgra.len() == (w * h * 4) as usize)
        .then_some(image)
}

// Cue swaps both the uploaded texture and its CPU copy before rendering.
// None selects a generator. An explicitly selected black placeholder has
// no real source rectangle and must retain legacy full-stage coverage.
fn texture_sizes(media: &LayerMedia, selected: [bool; 4]) -> [Option<[u32; 2]>; 4] {
    std::array::from_fn(|i| {
        selected[i].then(|| media[i].as_ref().map_or([0, 0], |(w, h, _)| [*w, *h]))
    })
}

fn pack_uniforms(
    params: &StageCompositeParams,
    warp: &SliceWarpInput,
    sizes: [Option<[u32; 2]>; 4],
    width: u32,
    height: u32,
    plan: &plan::Plan,
) -> [u8; UNIFORM_BUFFER_SIZE] {
    let mut out = [0u8; UNIFORM_BUFFER_SIZE];
    let mut c = 0usize;

    push_vec4_f32(
        &mut out,
        &mut c,
        [params.time_sec, params.beat_phase, params.fft_low, params.fft_mid],
    );
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            params.fft_high,
            params.master_opacity,
            params.crossfader,
            params.transition_mix,
        ],
    );
    push_vec4_u32(
        &mut out,
        &mut c,
        [
            u32::from(params.blackout),
            u32::from(params.global_bypass),
            u32::from(params.preview_shader.is_some()),
            params.preview_shader.map(|s| s as u32).unwrap_or(0),
        ],
    );
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            width as f32,
            height as f32,
            1.0 / (width as f32),
            1.0 / (height as f32),
        ],
    );

    let order = params.draw_order();
    for (idx, layer) in params.layers.iter().enumerate() {
        let active_mode = if !layer.active {
            0u32
        } else if sizes[idx].is_some() {
            2u32
        } else {
            1u32
        };
        push_vec4_u32(
            &mut out,
            &mut c,
            [
                active_mode + 2 * u32::from(!plan.sources[idx].is_empty()),
                layer.shader as u32,
                layer.blend as u32,
                layer.bus as u32,
            ],
        );
        push_vec4_f32(
            &mut out,
            &mut c,
            [layer.opacity, layer.scale, layer.offset_x, layer.offset_y],
        );
        push_vec4_f32(
            &mut out,
            &mut c,
            [
                layer.rotation_rad,
                layer.shader_time(params.time_sec),
                if layer.bypassed { 1.0 } else { 0.0 },
                layer.variant_seed,
            ],
        );
        let [sx, sy] = layer.media_uv_scale(sizes[idx], [width, height]);
        // Only the final composite consumes the order table in the spare W
        // lanes. Source passes and bind-group cache keys stay in physical order.
        push_vec4_f32(
            &mut out,
            &mut c,
            [sx, sy, layer.media_gain_delta(), order[idx] as f32],
        );
        push_vec4_f32(&mut out, &mut c, layer.shader_signal(params));
    }

    let h_inv = if warp.enabled {
        compute_inverse_homography(&warp.corners)
    } else {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    };
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            h_inv[0][0],
            h_inv[0][1],
            h_inv[0][2],
            if warp.enabled { 1.0 } else { 0.0 },
        ],
    );
    push_vec4_f32(
        &mut out,
        &mut c,
        [h_inv[1][0], h_inv[1][1], h_inv[1][2], warp.gamma.max(0.1)],
    );
    push_vec4_f32(&mut out, &mut c, [h_inv[2][0], h_inv[2][1], h_inv[2][2], 0.0]);
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            warp.edge_blend[0].clamp(0.0, 0.5),
            warp.edge_blend[1].clamp(0.0, 0.5),
            warp.edge_blend[2].clamp(0.0, 0.5),
            warp.edge_blend[3].clamp(0.0, 0.5),
        ],
    );

    debug_assert_eq!(c, UNIFORM_HEADER_VECS * 16);
    for op in &plan.ops[..plan.len] {
        push_vec4_f32(
            &mut out, &mut c,
            [op.kind as u32 as f32, op.value, op.mix, op.blend as u32 as f32],
        );
    }
    debug_assert!(c <= UNIFORM_BUFFER_SIZE);
    out
}

/// CPU software fallback matching the WGSL shaders & compositor for GPU-less headless CI.
pub(crate) mod cpu_fallback {
    use super::*;
    use core::f32::consts::{PI, TAU};

    const COL_VOID: [f32; 3] = [0.004, 0.005, 0.009];
    const COL_SLATE: [f32; 3] = [0.016, 0.020, 0.030];
    const COL_STEEL: [f32; 3] = [0.290, 0.455, 0.650];
    const COL_ICE_BLUE: [f32; 3] = [0.480, 0.675, 0.860];
    const COL_AMBER: [f32; 3] = [0.910, 0.430, 0.130];
    const COL_TERRA: [f32; 3] = [0.800, 0.410, 0.270];
    const COL_PLATINUM: [f32; 3] = [0.800, 0.835, 0.890];
    const COL_WHITE: [f32; 3] = [0.955, 0.965, 0.980];

    #[inline]
    fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
    }

    #[inline]
    fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
    }

    #[inline]
    fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
        [a[0] * s, a[1] * s, a[2] * s]
    }

    #[inline]
    fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
        let k = t.clamp(0.0, 1.0);
        [
            a[0] + (b[0] - a[0]) * k,
            a[1] + (b[1] - a[1]) * k,
            a[2] + (b[2] - a[2]) * k,
        ]
    }

    #[inline]
    fn max3_zero(a: [f32; 3]) -> [f32; 3] {
        [a[0].max(0.0), a[1].max(0.0), a[2].max(0.0)]
    }

    #[inline]
    fn clamp3(a: [f32; 3]) -> [f32; 3] {
        [
            a[0].clamp(0.0, 1.0),
            a[1].clamp(0.0, 1.0),
            a[2].clamp(0.0, 1.0),
        ]
    }

    #[inline]
    fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    fn fract(x: f32) -> f32 {
        x - x.floor()
    }

    #[inline]
    fn rot2(p: [f32; 2], a: f32) -> [f32; 2] {
        let (s, c) = a.sin_cos();
        [p[0] * c - p[1] * s, p[0] * s + p[1] * c]
    }

    #[inline]
    fn hash21(px: f32, py: f32) -> f32 {
        // stage_compositor.wgsl: fract((p3.x + p3.y) * dot(p3, p3.yzx + 33.33)).
        let x = fract(px * 0.1031);
        let y = fract(py * 0.1031);
        let z = x;
        let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
        fract((x + y) * d)
    }

    fn noise2(px: f32, py: f32) -> f32 {
        let ix = px.floor();
        let iy = py.floor();
        let fx = fract(px);
        let fy = fract(py);
        let sx = fx * fx * (3.0 - 2.0 * fx);
        let sy = fy * fy * (3.0 - 2.0 * fy);
        let a = hash21(ix, iy);
        let b = hash21(ix + 1.0, iy);
        let c = hash21(ix, iy + 1.0);
        let d = hash21(ix + 1.0, iy + 1.0);
        let x0 = a + (b - a) * sx;
        let x1 = c + (d - c) * sx;
        x0 + (x1 - x0) * sy
    }

    fn fbm2(px: f32, py: f32) -> f32 {
        let mut val = 0.55 * noise2(px, py);
        let nx = px * 1.6 - py * 1.2 + 1.7;
        let ny = px * 1.2 + py * 1.6 + 9.2;
        val += 0.30 * noise2(nx, ny);
        val * 1.15
    }

    #[inline]
    fn seed_params(seed: f32) -> [f32; 4] {
        if seed.abs() < 1e-5 {
            return [0.0, 0.0, 0.0, 0.0];
        }
        [
            fract((seed * 12.9898 + 0.41).sin() * 43_758.547),
            fract((seed * 78.233 + 1.73).sin() * 24_634.635),
            fract((seed * 39.425 + 2.97).sin() * 19_384.271),
            0.5 + 0.5 * (seed * 2.399963).sin(),
        ]
    }

    #[inline]
    fn studio_accent(temp: f32) -> [f32; 3] {
        mix3(COL_ICE_BLUE, COL_TERRA, temp.clamp(0.0, 1.0))
    }

    #[inline]
    fn aces_tonemap(x: [f32; 3]) -> [f32; 3] {
        let map_c = |v: f32| -> f32 {
            let v = v.max(0.0);
            ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
        };
        [map_c(x[0]), map_c(x[1]), map_c(x[2])]
    }

    #[inline]
    fn px_scale(res_y: f32) -> f32 {
        (1.35 / res_y.max(1.0)).max(0.0014)
    }

    #[derive(Clone, Copy)]
    struct ShaderCtx {
        aspect: f32,
        res_y: f32,
        t: f32,
        beat: f32,
        low: f32,
        mid: f32,
        high: f32,
        seed: f32,
    }

    #[inline]
    fn to_centered(uv: [f32; 2], aspect: f32) -> [f32; 2] {
        [(uv[0] - 0.5) * aspect, uv[1] - 0.5]
    }

    // Keep this phase basis in sync with stage_compositor.wgsl. The orbit
    // traverses one loop in four seconds with unit tangential speed.
    const LOOP_RATE: f32 = TAU * 0.25;
    #[inline]
    fn cycle_orbit(t: f32) -> [f32; 2] {
        let (sn, cs) = (t * LOOP_RATE).sin_cos();
        [sn / LOOP_RATE, (1.0 - cs) / LOOP_RATE]
    }

    fn shader_audio_fft(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let orb = cycle_orbit(ctx.t);
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p_raw = to_centered(uv, ctx.aspect);
        let cam_sx = (sv[0] - 0.5) * 0.14 * has_seed;
        let cam_sy = (sv[1] - 0.5) * 0.06 * has_seed;
        let scale_var = 1.0 + (sv[2] - 0.5) * 0.22 * has_seed;
        let p = [(p_raw[0] - cam_sx) * scale_var, (p_raw[1] - cam_sy) * scale_var];

        let r = p[0].hypot(p[1]);
        let angle = p[1].atan2(if p[0].abs() < 1e-6 && p[1].abs() < 1e-6 { 1e-6 } else { p[0] });
        let px = px_scale(ctx.res_y) * scale_var;

        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.6);
        let bass = (ctx.low + beat_env * 0.35).clamp(0.0, 1.5);
        let mids = ctx.mid.clamp(0.0, 1.5);
        let highs = ctx.high.clamp(0.0, 1.5);

        let mut col = COL_VOID;
        let horizon_line = (1.0 - smoothstep(0.0, px * 1.1, p[1].abs())) * smoothstep(0.46, 0.52, p[0].abs()) * 0.22;
        col = add3(col, scale3(COL_STEEL, horizon_line));

        let core_r = 0.082 + bass * 0.012;
        let core_ring = 1.0 - smoothstep(0.0, px * 1.35, (r - core_r).abs());
        let inner_ring = 1.0 - smoothstep(0.0, px * 1.0, (r - core_r * 0.52).abs());
        let cross_mask = smoothstep(0.010, 0.014, r) * (1.0 - smoothstep(core_r * 0.76, core_r * 0.84, r));
        let cross_h = (1.0 - smoothstep(0.0, px * 0.9, p[1].abs())) * cross_mask;
        let cross_v = (1.0 - smoothstep(0.0, px * 0.9, p[0].abs())) * cross_mask;
        col = add3(col, scale3(COL_PLATINUM, core_ring * 0.85 + inner_ring * 0.35 + (cross_h + cross_v) * 0.32));
        col = add3(col, scale3(COL_TERRA, (-r * 130.0).exp() * (0.75 + beat_env * 0.55)));

        let tick_count = 96.0 + (sv[0] * 36.0).floor();
        let spin_a = angle + orb[0] * (0.14 + 0.08 * sv[1]) + sv[2] * TAU;
        let norm_a = fract((spin_a + PI) / TAU);
        let sector = (norm_a * tick_count).floor();
        let local_a = (fract(norm_a * tick_count) - 0.5).abs();
        let ang_w = (px / r.max(0.12) * tick_count / TAU).max(0.045);
        let tick_mask = 1.0 - smoothstep(ang_w * 0.55, ang_w * 1.45, local_a);

        let harm = 0.42
            + 0.28 * (sector * (0.65 + 0.25 * sv[0]) + ctx.t * (2.0 * LOOP_RATE)).sin()
            + 0.20 * (sector * 1.9 - ctx.t * LOOP_RATE + sv[1] * 4.0).cos()
            + 0.14 * (sector * 4.1 + ctx.t * (3.0 * LOOP_RATE)).sin();
        let tick_len = (0.042 + 0.155 * harm.clamp(0.05, 1.1)) * (0.62 + mids * 0.48 + highs * 0.28);

        let r_start = core_r + 0.032;
        let r_end = r_start + tick_len;
        let tick_body = smoothstep(r_start - px, r_start + px, r)
            * (1.0 - smoothstep(r_end - px, r_end + px, r))
            * tick_mask;

        let grad = ((r - r_start) / tick_len.max(0.001)).clamp(0.0, 1.0);
        let is_major = if fract(sector / 8.0 + 0.01) >= 0.92 { 1.0 } else { 0.0 };
        let cool_tone = mix3(COL_STEEL, COL_ICE_BLUE, grad);
        let warm_tone = mix3(cool_tone, COL_PLATINUM, smoothstep(0.65, 1.0, grad));
        col = add3(col, scale3(mix3(warm_tone, COL_WHITE, is_major * 0.35), tick_body * (1.05 + 0.25 * is_major)));

        let peak_r = r_end + 0.018 + 0.010 * beat_env;
        let peak_tick = (1.0 - smoothstep(0.0, px * 1.25, (r - peak_r).abs())) * tick_mask;
        let accent = studio_accent(0.72 - sv[3] * 0.35);
        col = add3(col, scale3(accent, peak_tick * (0.95 + highs * 0.5)));

        let arc_a = smoothstep(0.15, 0.35, (angle * 3.0 - ctx.t * LOOP_RATE + sv[0] * TAU).sin());
        let arc_b = smoothstep(-0.1, 0.2, (angle * 2.0 + ctx.t * LOOP_RATE + sv[1] * TAU).cos());
        let ring1 = (1.0 - smoothstep(0.0, px * 1.15, (r - 0.335).abs())) * (0.22 + 0.78 * arc_a);
        let ring2 = (1.0 - smoothstep(0.0, px * 1.05, (r - 0.388).abs())) * (0.25 + 0.75 * arc_b);
        let ring3 = 1.0 - smoothstep(0.0, px * 1.0, (r - 0.435).abs());
        let deg12 = 1.0 - smoothstep(0.02, 0.055, (fract(((angle + PI) / TAU) * 12.0) - 0.5).abs());
        let deg_band = smoothstep(0.425, 0.430, r) * (1.0 - smoothstep(0.452, 0.458, r));

        col = add3(col, scale3(COL_STEEL, ring1 * 0.65));
        col = add3(col, scale3(COL_PLATINUM, ring2 * 0.45));
        col = add3(col, scale3(accent, ring3 * (0.30 + beat_env * 0.35)));
        col = add3(col, scale3(COL_PLATINUM, deg12 * deg_band * 0.75));

        let vig = 1.0 - smoothstep(0.55, 1.05, r) * 0.50;
        max3_zero(scale3(col, vig))
    }

    fn light_curtain_shaft(
        p: [f32; 2],
        apex: [f32; 2],
        dir_angle: f32,
        spread: f32,
        intensity: f32,
        haze: f32,
    ) -> [f32; 2] {
        let dx = p[0] - apex[0];
        let dy = p[1] - apex[1];
        let (dir_y, dir_x) = dir_angle.sin_cos();
        let along = dx * dir_x + dy * dir_y;
        if along <= 0.0 {
            return [0.0, 0.0];
        }
        let across = (dx * (-dir_y) + dy * dir_x).abs();
        let cone_w = 0.0035 + along * spread;
        let core = (-across / 0.0024).exp() * (-along * 0.48).exp();
        let vol = (-across / cone_w).exp() * (-along * 0.58).exp() * (0.28 + 0.72 * haze);
        [core * intensity, vol * intensity]
    }

    fn shader_prism_beams(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let orb = cycle_orbit(ctx.t);
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);
        let px = px_scale(ctx.res_y);

        let haze_scale = 3.2 + sv[2] * 1.4;
        let haze = fbm2(p[0] * haze_scale + orb[0] * 0.22 + sv[0] * 5.0, p[1] * haze_scale - orb[1] * 0.16 + sv[1] * 3.0);
        let mut col = add3(
            COL_VOID,
            scale3(COL_SLATE, haze * 0.20 * smoothstep(-0.48, 0.48, p[1])),
        );

        if p[1] < -0.41 {
            let truss_bar = 1.0 - smoothstep(0.0, px * 1.6, (p[1] + 0.435).abs());
            col = add3(col, scale3(COL_SLATE, (0.35 + 0.55 * truss_bar) * 0.55));
        }

        let global_tilt = (sv[0] - 0.5) * 0.34 * has_seed;
        let fan_spread = (0.14 + 0.18 * sv[1]) * (0.85 + 0.15 * (ctx.t * LOOP_RATE).sin());
        let sway = 0.044 * (ctx.t * LOOP_RATE + 0.9 + sv[2] * TAU).sin();
        let base_ang = core::f32::consts::FRAC_PI_2 + global_tilt + sway;

        let b0 = light_curtain_shaft(p, [-0.56, -0.44], base_ang - fan_spread, 0.042, 0.95 + ctx.low * 0.25, haze);
        let b1 = light_curtain_shaft(p, [-0.28, -0.44], base_ang - fan_spread * 0.5, 0.036, 1.08 + ctx.mid * 0.20, haze);
        let b2 = light_curtain_shaft(p, [0.0, -0.44], base_ang + 0.03 * (ctx.t * LOOP_RATE).cos(), 0.040, 1.18 + beat_env * 0.45, haze);
        let b3 = light_curtain_shaft(p, [0.28, -0.44], base_ang + fan_spread * 0.5, 0.036, 1.08 + ctx.mid * 0.20, haze);
        let b4 = light_curtain_shaft(p, [0.56, -0.44], base_ang + fan_spread, 0.042, 0.95 + ctx.high * 0.25, haze);
        let b5 = light_curtain_shaft(p, [-0.76, -0.44], base_ang - fan_spread * 1.35, 0.085, 0.55 + ctx.low * 0.20, haze);
        let b6 = light_curtain_shaft(p, [0.76, -0.44], base_ang + fan_spread * 1.35, 0.085, 0.55 + ctx.high * 0.20, haze);

        let warm_mix = (0.25 + 0.55 * sv[3] * has_seed).clamp(0.0, 0.85);
        let cool_col = mix3(COL_ICE_BLUE, COL_STEEL, 0.35);
        let warm_col = mix3(COL_TERRA, COL_AMBER, 0.45);

        let cool_vol = b0[1] + b2[1] + b4[1];
        let warm_vol = b1[1] + b3[1] + (b5[1] + b6[1]) * 0.7;
        let core_sum = b0[0] + b1[0] + b2[0] + b3[0] + b4[0] + (b5[0] + b6[0]) * 0.4;

        col = add3(col, scale3(mix3(cool_col, warm_col, warm_mix * 0.45), cool_vol * 0.72));
        col = add3(col, scale3(mix3(warm_col, cool_col, (1.0 - warm_mix) * 0.35), warm_vol * 0.58));
        col = add3(col, scale3(COL_WHITE, core_sum * 0.92));

        let mut flare = 0.0f32;
        for ex in [-0.56f32, -0.28, 0.0, 0.28, 0.56] {
            let epx = p[0] - ex;
            let epy = p[1] + 0.44;
            let d_e = epx.hypot(epy);
            let anamorphic = (-epy.abs() * 300.0).exp() * (-epx.abs() * 42.0).exp() * 0.75;
            flare += (-d_e * 70.0).exp() * 0.95 + anamorphic;
        }
        col = add3(col, scale3(mix3(COL_ICE_BLUE, COL_WHITE, 0.65), flare * (0.60 + 0.35 * beat_env)));

        let floor_line = (-(p[1] - 0.39).abs() * 46.0).exp() * (0.18 + 0.35 * haze);
        col = add3(col, scale3(mix3(COL_STEEL, warm_col, 0.35 + 0.35 * (p[0] * 2.5 + ctx.t * LOOP_RATE).sin()), floor_line));
        max3_zero(col)
    }

    fn data_wave_trace(uv: [f32; 2], ctx: &ShaderCtx, sv: [f32; 4], has_seed: f32) -> [f32; 2] {
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(3.0);
        let band = (uv[1] * (36.0 + 18.0 * sv[0])).floor();
        // Repeat the 36 glitch cells without snapping the displacement on a boundary.
        let tick = ctx.t * 9.0 + sv[1] * 13.0;
        let cell = (tick + 0.5).floor();
        let rnd = hash21(band, cell - 36.0 * (cell / 36.0).floor());
        let gate = 1.0 - smoothstep(0.22, 0.5, (tick - cell).abs());
        let disp = if rnd > 0.90 { gate * (rnd - 0.5) * 0.055 * (0.35 + beat_env) } else { 0.0 };
        let x = uv[0] + disp;
        let y = uv[1] - 0.5 - (sv[2] - 0.5) * 0.12 * has_seed;

        let f1 = 9.5 + sv[0] * 5.0 * has_seed;
        let f2 = 21.0 + sv[1] * 7.0 * has_seed;
        let w_main = 0.13 * (x * f1 + ctx.t * (2.0 * LOOP_RATE) + (x * 3.8 - ctx.t * LOOP_RATE).sin() * 1.15).sin() * (0.65 + ctx.low * 0.55);
        let w_sub1 = 0.075 * (x * f2 - ctx.t * (3.0 * LOOP_RATE) + (x * 8.5 + ctx.t * LOOP_RATE).cos() * 0.85).sin() * (0.50 + ctx.mid * 0.55);
        let w_sub2 = 0.035 * (x * 35.0 + ctx.t * (3.0 * LOOP_RATE) + sv[2] * 6.0).cos();

        let d1 = (y - w_main).abs();
        let d2 = (y - (w_main * 0.55 + w_sub1)).abs();
        let d3 = (y + w_sub1 * 0.65 - w_sub2).abs();

        let sharp = (-d1 * 175.0).exp() * 1.35 + (-d2 * 210.0).exp() * 0.85 + (-d3 * 240.0).exp() * 0.55;
        let glow = (-d1 * 32.0).exp() * 0.16 + (-d2 * 40.0).exp() * 0.10;
        [sharp, glow]
    }

    fn shader_glitch_wave(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);
        let disp = 0.0022 + 0.0055 * ctx.high + 0.003 * beat_env;

        let r_t = data_wave_trace([uv[0] + disp, uv[1]], ctx, sv, has_seed);
        let g_t = data_wave_trace(uv, ctx, sv, has_seed);
        let b_t = data_wave_trace([uv[0] - disp, uv[1]], ctx, sv, has_seed);

        let mut col = COL_VOID;
        col = add3(col, scale3(COL_TERRA, (r_t[0] - g_t[0] * 0.6).max(0.0) * 0.85));
        col = add3(col, scale3(COL_ICE_BLUE, g_t[0] * 0.72));
        col = add3(col, scale3(COL_STEEL, b_t[0] * 0.55));
        col = add3(col, scale3(COL_PLATINUM, g_t[0].max(0.0).powf(1.35) * 0.85));
        col = add3(col, scale3(COL_STEEL, (r_t[1] + g_t[1] + b_t[1]) * 0.35));

        let px = px_scale(ctx.res_y);
        let base_y = 0.5 + (sv[2] - 0.5) * 0.12 * has_seed;
        let baseline = 1.0 - smoothstep(0.0, px * 1.0, (uv[1] - base_y).abs());
        let ticks = (1.0 - smoothstep(0.0, px * 1.1, (fract(uv[0] * 32.0) - 0.5).abs() * 0.03))
            * if (uv[1] - base_y).abs() <= 0.014 { 1.0 } else { 0.0 };
        col = add3(col, scale3(COL_STEEL, baseline * 0.18 + ticks * 0.32));

        let scan = 0.93 + 0.07 * (uv[1] * ctx.res_y * PI).sin();
        max3_zero(scale3(col, scan))
    }

    fn shader_pulse_scan(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let angle = p[1].atan2(if p[0].abs() < 1e-6 && p[1].abs() < 1e-6 { 1e-6 } else { p[0] });
        let px = px_scale(ctx.res_y);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);

        let mut col = COL_VOID;
        let accent = studio_accent(0.75 - 0.45 * sv[3] * has_seed);

        for (i, &rad) in [0.09f32, 0.18, 0.27, 0.36, 0.45].iter().enumerate() {
            let line_w = if i == 2 || i == 4 { px * 1.45 } else { px * 1.0 };
            let ring = 1.0 - smoothstep(0.0, line_w, (r - rad).abs());
            col = add3(col, scale3(COL_STEEL, ring * if i == 2 || i == 4 { 0.46 } else { 0.24 }));
        }

        let arc1_mask = if ((angle + ctx.t * (LOOP_RATE / 3.0) + sv[0] * TAU) * 3.0).sin() >= 0.18 { 1.0 } else { 0.0 };
        let arc2_mask = if ((angle - ctx.t * (LOOP_RATE / 4.0) + sv[1] * TAU) * 4.0).cos() >= 0.26 { 1.0 } else { 0.0 };
        let arc1 = (1.0 - smoothstep(0.0, px * 1.9, (r - 0.225).abs())) * arc1_mask;
        let arc2 = (1.0 - smoothstep(0.0, px * 1.6, (r - 0.315).abs())) * arc2_mask;
        col = add3(col, scale3(COL_ICE_BLUE, arc1 * (0.68 + ctx.mid * 0.35)));
        col = add3(col, scale3(COL_STEEL, arc2 * 0.55));

        let tick_phase = fract(((angle + PI) / TAU) * 60.0) - 0.5;
        let major_phase = fract(((angle + PI) / TAU) * 12.0) - 0.5;
        let is_tick = 1.0 - smoothstep(0.04, 0.13, tick_phase.abs());
        let is_major = 1.0 - smoothstep(0.02, 0.06, major_phase.abs());
        let tick_band = smoothstep(0.395, 0.40, r)
            * (1.0 - smoothstep(0.415 + 0.014 * is_major, 0.42 + 0.014 * is_major, r));
        col = add3(col, scale3(COL_PLATINUM, is_tick * tick_band * (0.28 + 0.45 * is_major)));

        let ch_mask = smoothstep(0.04, 0.06, r) * (1.0 - smoothstep(0.45, 0.47, r));
        let ch_x = (1.0 - smoothstep(0.0, px * 0.95, p[0].abs())) * ch_mask;
        let ch_y = (1.0 - smoothstep(0.0, px * 0.95, p[1].abs())) * ch_mask;
        col = add3(col, scale3(COL_STEEL, (ch_x + ch_y) * 0.24));

        let sweep = fract(ctx.t * 0.5 + sv[2]) * TAU - PI;
        let delta = fract((sweep - angle) / TAU);
        let inside = 1.0 - smoothstep(0.445, 0.455, r);
        // Soften the leading edge across the angular wrap, including the center row.
        let edge = smoothstep(0.998, 1.0, delta);
        let trail = (1.0 - delta).max(0.0).powf(8.0).max(edge) * inside;
        let leading = (-delta * 150.0).exp().max(edge) * inside;
        col = add3(col, scale3(COL_STEEL, trail * (0.58 + ctx.mid * 0.38)));
        col = add3(col, scale3(COL_PLATINUM, leading * 1.15));

        let shock_r = fract(ctx.beat) * 0.46;
        let shock_fade = (1.0 - fract(ctx.beat)).max(0.0).powf(1.5);
        let shock = (1.0 - smoothstep(0.0, px * 2.0, (r - shock_r).abs())) * shock_fade;
        col = add3(col, scale3(accent, shock * (0.95 + ctx.low * 0.45)));

        let rot_t = sv[0] * 1.9 * has_seed;
        for base_t in [[0.21f32, -0.13], [-0.26, 0.16], [0.08, 0.28]] {
            let [tx, ty] = rot2(base_t, rot_t);
            let td = (p[0] - tx).hypot(p[1] - ty);
            let t_ang = ty.atan2(tx);
            let t_delta = fract((sweep - t_ang) / TAU);
            let t_lit = 0.22 + 0.92 * (1.0 - t_delta).max(0.0).powf(4.0);
            let dot_c = (-td * 120.0).exp() * 1.05;
            let ring_t = (1.0 - smoothstep(0.0, px * 1.15, (td - 0.022).abs())) * 0.80;
            col = add3(col, scale3(COL_AMBER, (dot_c + ring_t) * t_lit * (0.75 + ctx.high * 0.35)));
        }

        col = add3(col, scale3(COL_PLATINUM, (-r * 105.0).exp() * (0.85 + beat_env * 0.45)));
        max3_zero(col)
    }

    fn shader_test_bars(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let px = px_scale(ctx.res_y);

        if uv[0] < 0.03 || uv[0] > 0.97 || uv[1] < 0.04 || uv[1] > 0.96 {
            let border = 1.0 - smoothstep(0.0, px * 1.2, ((uv[0] - 0.5).abs() - 0.47).max((uv[1] - 0.5).abs() - 0.46).abs());
            return add3(add3(COL_VOID, scale3(COL_SLATE, 0.85)), scale3(COL_STEEL, border * 0.28));
        }

        let cu = (uv[0] - 0.03) / 0.94;
        let cv = (uv[1] - 0.04) / 0.92;
        let raw_idx = ((cu * 7.0).floor() as i32).clamp(0, 6);
        let bar_idx = if has_seed > 0.5 && sv[0] > 0.5 { 6 - raw_idx } else { raw_idx };

        let top_bar = match bar_idx {
            0 => [0.36, 0.37, 0.39],
            1 => [0.34, 0.32, 0.11],
            2 => [0.11, 0.30, 0.33],
            3 => [0.11, 0.29, 0.14],
            4 => [0.30, 0.12, 0.29],
            5 => [0.33, 0.11, 0.12],
            _ => [0.11, 0.14, 0.34],
        };
        let mid_bar = match bar_idx {
            0 => [0.11, 0.14, 0.34],
            2 => [0.30, 0.12, 0.29],
            4 => [0.11, 0.30, 0.33],
            6 => [0.36, 0.37, 0.39],
            _ => [0.025, 0.028, 0.035],
        };

        let mut col = if cv < 0.66 {
            top_bar
        } else if cv < 0.74 {
            mid_bar
        } else if cu < 0.18 {
            [0.025, 0.075, 0.155]
        } else if cu < 0.38 {
            [0.58, 0.59, 0.61]
        } else if cu < 0.74 {
            let luma = 0.02 + ((cu - 0.38) / 0.36) * 0.48;
            [luma, luma, luma * 1.02]
        } else {
            let sub = (cu - 0.74) / 0.26;
            if sub < 0.33 {
                [0.005, 0.005, 0.005]
            } else if sub < 0.66 {
                [0.018, 0.018, 0.018]
            } else {
                [0.048, 0.048, 0.048]
            }
        };

        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let ret_r = 0.29 - 0.04 * sv[1] * has_seed;
        let circle_outer = 1.0 - smoothstep(0.0, px * 1.25, (r - ret_r).abs());
        let circle_inner = 1.0 - smoothstep(0.0, px * 0.95, (r - ret_r * 0.5).abs());
        let cross_h = (1.0 - smoothstep(0.0, px * 0.95, p[1].abs())) * if p[0].abs() <= 0.38 { 1.0 } else { 0.0 };
        let cross_v = (1.0 - smoothstep(0.0, px * 0.95, p[0].abs())) * if p[1].abs() <= 0.36 { 1.0 } else { 0.0 };
        let safe_90 = ((uv[0] - 0.5).abs() - 0.43).max((uv[1] - 0.5).abs() - 0.42);
        let safe_80 = ((uv[0] - 0.5).abs() - 0.38).max((uv[1] - 0.5).abs() - 0.37);
        let box_90 = 1.0 - smoothstep(0.0, px * 1.0, safe_90.abs());
        let box_80 = 1.0 - smoothstep(0.0, px * 0.85, safe_80.abs());
        let overlay = (circle_outer * 0.75 + circle_inner * 0.45 + (cross_h + cross_v) * 0.55 + box_90 * 0.45 + box_80 * 0.28).clamp(0.0, 1.0);
        col = mix3(col, COL_PLATINUM, overlay * 0.72);

        let pulse = 0.45 + 0.55 * (ctx.t * (3.0 * LOOP_RATE) + sv[2] * TAU).sin();
        let dot_mask = 1.0 - smoothstep(0.008, 0.014, r);
        max3_zero(mix3(col, mix3(COL_TERRA, COL_PLATINUM, pulse), dot_mask))
    }

    fn shader_stage_grid(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let horizon = 0.42 + (sv[1] - 0.5) * 0.08 * has_seed;
        let p = rot2(to_centered(uv, ctx.aspect), (sv[0] - 0.5) * 0.14 * has_seed);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let px = px_scale(ctx.res_y);
        let accent = studio_accent(0.70 - 0.35 * sv[3] * has_seed);

        if uv[1] <= horizon {
            let sky_dist = (horizon - uv[1]).max(0.0);
            let mut sky = COL_VOID;
            let col_freq = 2.4 + 0.8 * sv[2] * has_seed;
            let pillar_x = (fract(p[0] * col_freq + 0.5) - 0.5).abs();
            let pillar_col = (-pillar_x * 32.0).exp() * (-sky_dist * 4.8).exp() * (0.20 + 0.30 * ctx.mid);
            let pillar_edge = (1.0 - smoothstep(0.0, px * 3.5, pillar_x * 0.4)) * (-sky_dist * 6.5).exp() * 0.20;
            sky = add3(sky, scale3(COL_STEEL, pillar_col));
            sky = add3(sky, scale3(COL_ICE_BLUE, pillar_edge));
            let h_line = (-sky_dist * 160.0).exp() * (0.70 + ctx.low * 0.40);
            sky = add3(sky, scale3(mix3(COL_ICE_BLUE, COL_PLATINUM, 0.55), h_line));
            return max3_zero(sky);
        }

        let depth = (uv[1] - horizon).max(0.005);
        let gx = (p[0] / depth) * (0.52 + 0.16 * sv[2] * has_seed) + (sv[0] - 0.5) * 0.6 * has_seed;
        // Advance exactly six grid cells and one chase wavelength per loop.
        let gz = (0.36 / depth) + ctx.t * 1.5;

        let fx_maj = (fract(gx) - 0.5).abs();
        let fz_maj = (fract(gz) - 0.5).abs();
        let fx_min = (fract(gx * 4.0) - 0.5).abs();
        let fz_min = (fract(gz * 4.0) - 0.5).abs();

        let aa = 0.016 + 0.020 * (1.0 - smoothstep(0.0, 0.25, depth));
        let maj_grid = (1.0 - smoothstep(0.010, 0.010 + aa, fx_maj)).max(1.0 - smoothstep(0.012, 0.012 + aa, fz_maj));
        let min_grid = (1.0 - smoothstep(0.014, 0.042, fx_min)).max(1.0 - smoothstep(0.014, 0.042, fz_min));
        let fog = smoothstep(0.005, 0.22, depth);

        let mut col = COL_VOID;
        col = add3(col, scale3(COL_SLATE, min_grid * fog * 0.65));
        let wire_col = mix3(COL_STEEL, COL_ICE_BLUE, (0.30 + ctx.mid * 0.45).clamp(0.0, 1.0));
        col = add3(col, scale3(wire_col, maj_grid * fog * (0.78 + 0.30 * beat_env)));
        let wave_z = (-(fract(gz / 6.0 - ctx.beat * 0.5) - 0.5).abs() * 18.0).exp();
        col = add3(col, scale3(accent, maj_grid * wave_z * fog * (0.70 + ctx.low * 0.45)));
        col = add3(col, scale3(COL_PLATINUM, (-fx_maj.hypot(fz_maj) * 24.0).exp() * fog * (0.28 + ctx.high * 0.45 + beat_env * 0.35)));
        col = add3(col, scale3(COL_ICE_BLUE, (-depth * 120.0).exp() * 0.55));
        max3_zero(col)
    }

    #[inline]
    fn sd_box3(p: [f32; 3], b: [f32; 3]) -> f32 {
        let qx = p[0].abs() - b[0];
        let qy = p[1].abs() - b[1];
        let qz = p[2].abs() - b[2];
        let out_len = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0) + qz.max(0.0) * qz.max(0.0)).sqrt();
        out_len + qx.max(qy.max(qz)).min(0.0)
    }

    fn map_monolith(q_in: [f32; 3], pose: [f32; 4], beat_env: f32, low: f32, sv: [f32; 4], has_seed: f32) -> [f32; 2] {
        let qy_shift = q_in[1] - pose[0];
        let base_yaw = (sv[0] - 0.5) * 1.35 * has_seed;
        let [qx, qz] = rot2([q_in[0], q_in[2]], pose[1] + base_yaw);
        let tilt = (sv[1] - 0.5) * 0.22 * has_seed + pose[2];
        let [rx, ry] = rot2([qx, qy_shift], tilt);
        let q = [rx, ry, qz];

        let d_body = sd_box3(q, [0.34, 0.76, 0.15]) - 0.018;
        let slot_y = 0.06 + (sv[2] - 0.5) * 0.14 * has_seed;
        let d_slot = sd_box3([q[0], q[1] - slot_y, q[2]], [0.11, 0.38, 0.28]);
        let d_main = d_body.max(-d_slot);

        let fin_x = 0.54 + 0.08 * sv[2] * has_seed;
        let fin_y = pose[3];
        let d_fin_r = sd_box3([q[0] - fin_x, q[1] - fin_y, q[2] + 0.06], [0.065, 0.48, 0.11]) - 0.010;
        let d_fin_l = sd_box3([q[0] + fin_x, q[1] + fin_y * 0.7, q[2] - 0.08], [0.055, 0.34, 0.09]) - 0.010;
        let d_total = d_main.min(d_fin_r.min(d_fin_l));

        let portal_rim = 1.0 - smoothstep(0.004, 0.016, d_slot.abs());
        let datum_cut = 1.0 - smoothstep(0.003, 0.013, (q[1] - (slot_y - 0.24 - 0.03 * low)).abs());
        let glow_mask = ((portal_rim * 0.75 + datum_cut * 0.55) * (0.65 + 0.45 * beat_env)).clamp(0.0, 1.3);
        [d_total, glow_mask]
    }

    fn shader_obsidian_monolith(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let orb = cycle_orbit(ctx.t);
        let pose = [
            0.032 * (ctx.t * LOOP_RATE + sv[0] * 2.0).sin(),
            0.30 * orb[0] + 0.14 * orb[1],
            0.055 * orb[1],
            0.09 * (ctx.t * LOOP_RATE + sv[1] * 3.0 + 0.55).sin(),
        ];
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);

        let cam_elev = 0.14 + (sv[1] - 0.5) * 0.22 * has_seed;
        let ro = [0.0f32, cam_elev, -3.05];
        let r_len = (p[0] * p[0] + (-p[1] - 0.04) * (-p[1] - 0.04) + 1.68 * 1.68).sqrt();
        let rd = [p[0] / r_len, (-p[1] - 0.04) / r_len, 1.68 / r_len];

        let mut col = COL_VOID;
        let beam_tilt = rot2([p[0] - (sv[0] - 0.5) * 0.24 * has_seed, p[1]], 0.24 - 0.48 * sv[2] * has_seed);
        let back_blade = (-beam_tilt[0].abs() * 11.5).exp() * (-p[1].abs() * 1.4).exp();
        let back_core = (-beam_tilt[0].abs() * 42.0).exp() * (-p[1].abs() * 1.9).exp();
        let back_col = mix3(COL_STEEL, COL_TERRA, 0.28 + 0.35 * sv[3] * has_seed);
        col = add3(col, scale3(back_col, back_blade * (0.28 + 0.18 * ctx.mid)));
        col = add3(col, scale3(COL_PLATINUM, back_core * (0.22 + 0.15 * beat_env)));

        let t_floor = if rd[1] < -0.001 {
            let tf = (-0.88 - ro[1]) / rd[1];
            if tf > 0.0 && tf < 18.0 { tf } else { 100.0 }
        } else {
            100.0
        };

        let mut t_ray = 0.85f32;
        let mut hit = false;
        let mut min_d = 10.0f32;
        let mut hit_glow = 0.0f32;
        for _ in 0..24 {
            if t_ray > t_floor.min(5.2) {
                break;
            }
            let pos = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let res = map_monolith(pos, pose, beat_env, ctx.low, sv, has_seed);
            min_d = min_d.min(res[0]);
            if res[0] < 0.004 {
                hit = true;
                hit_glow = res[1];
                break;
            }
            t_ray += res[0] * 0.94;
        }

        if hit {
            let hp = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let e = 0.004;
            let dx = map_monolith([hp[0] + e, hp[1], hp[2]], pose, beat_env, ctx.low, sv, has_seed)[0]
                - map_monolith([hp[0] - e, hp[1], hp[2]], pose, beat_env, ctx.low, sv, has_seed)[0];
            let dy = map_monolith([hp[0], hp[1] + e, hp[2]], pose, beat_env, ctx.low, sv, has_seed)[0]
                - map_monolith([hp[0], hp[1] - e, hp[2]], pose, beat_env, ctx.low, sv, has_seed)[0];
            let dz = map_monolith([hp[0], hp[1], hp[2] + e], pose, beat_env, ctx.low, sv, has_seed)[0]
                - map_monolith([hp[0], hp[1], hp[2] - e], pose, beat_env, ctx.low, sv, has_seed)[0];
            let nl = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-5);
            let n = [dx / nl, dy / nl, dz / nl];
            let ndotv = (-n[0] * rd[0] - n[1] * rd[1] - n[2] * rd[2]).max(0.0);
            let fresnel = (1.0 - ndotv).max(0.0).powf(3.6);
            let mut surf = add3(scale3(COL_VOID, 1.4), scale3(COL_SLATE, (n[1] * 0.5 + 0.5) * 0.55));
            surf = add3(surf, scale3(COL_TERRA, fresnel * 1.20 * (n[0] + 0.35).max(0.0)));
            surf = add3(surf, scale3(COL_ICE_BLUE, fresnel * 1.10 * (-n[0] + 0.35).max(0.0)));
            let reveal_col = if hp[0] >= 0.0 { COL_ICE_BLUE } else { COL_AMBER };
            col = add3(surf, scale3(reveal_col, hit_glow * (0.95 + ctx.high * 0.40)));
        } else {
            if t_floor < 18.0 {
                let fx = ro[0] + rd[0] * t_floor;
                let fz = ro[2] + rd[2] * t_floor;
                let fog = (-t_floor * 0.25).exp();
                let refl_blade = (-(fx - (sv[0] - 0.5) * 0.35 * has_seed).abs() * 2.2).exp() * (-fz.abs() * 0.55).exp();
                let floor_fresnel = (1.0 - rd[1].abs()).max(0.0).powf(3.0);
                col = add3(col, scale3(COL_SLATE, floor_fresnel * fog * 0.45));
                col = add3(col, scale3(mix3(COL_STEEL, COL_TERRA, 0.38 + 0.25 * (fx * 1.8 + orb[0] * 0.4).sin()), refl_blade * fog * (0.42 + beat_env * 0.28)));
            }
            col = add3(col, scale3(mix3(COL_ICE_BLUE, COL_TERRA, 0.35), (-min_d * 32.0).exp() * (0.20 + beat_env * 0.16)));
        }
        max3_zero(col)
    }

    fn liquid_height(p_in: [f32; 2], orb: [f32; 2], low: f32, sv: [f32; 4], has_seed: f32) -> f32 {
        let p = rot2(p_in, (sv[0] - 0.5) * 2.1 * has_seed);
        let freq = 2.15 + 0.75 * sv[1] * has_seed;
        let wx = (p[1] * 2.6 + orb[0] * 0.42 + sv[2] * 3.1).sin() * 0.48
            + (fbm2(p[0] * 1.35 + orb[0] * 0.13, p[1] * 1.35 - orb[1] * 0.09) - 0.5) * 0.62;
        let wy = (p[0] * 2.4 - orb[1] * 0.36 + sv[3] * 2.7).cos() * 0.48
            + (fbm2(p[0] * 1.35 + 3.7 - orb[1] * 0.10, p[1] * 1.35 - 2.1 + orb[0] * 0.14) - 0.5) * 0.62;
        let qx = p[0] * freq + wx * (0.95 + low * 0.25);
        let qy = p[1] * freq + wy * (0.95 + low * 0.25);
        let swell1 = (qx * 2.1 + (qy * 1.7 + orb[1] * 0.32).cos() * 1.35).sin();
        let swell2 = (qy * 2.3 - (qx * 1.5 - orb[0] * 0.26).sin() * 1.20).cos();
        let swell3 = (fbm2(qx * 1.10 + orb[0] * 0.12, qy * 1.10 + orb[1] * 0.08) - 0.5) * 1.45;
        0.48 * swell1 + 0.38 * swell2 + 0.46 * swell3
    }

    #[inline]
    fn norm3(v: [f32; 3]) -> [f32; 3] {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    }

    #[inline]
    fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn shader_liquid_chrome(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let orb = cycle_orbit(ctx.t);
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let eps = 0.011;

        let h0 = liquid_height(p, orb, ctx.low, sv, has_seed);
        let hx = liquid_height([p[0] + eps, p[1]], orb, ctx.low, sv, has_seed);
        let hy = liquid_height([p[0], p[1] + eps], orb, ctx.low, sv, has_seed);
        let gx = (h0 - hx) / eps;
        let gy = (h0 - hy) / eps;
        let n = norm3([gx * 0.56, -gy * 0.56, 1.0]);
        let v = norm3([-p[0] * 0.28, p[1] * 0.28, 1.0]);
        let ndotv = dot3(n, v).max(0.0);
        let r_vec = [
            2.0 * ndotv * n[0] - v[0],
            2.0 * ndotv * n[1] - v[1],
            2.0 * ndotv * n[2] - v[2],
        ];
        let fresnel = (1.0 - ndotv).max(0.0).powf(2.2);

        let key_elev = 0.52 + (sv[1] - 0.5) * 0.32 * has_seed;
        let l_top = norm3([-0.18 + (sv[0] - 0.5) * 0.4 * has_seed, key_elev, 0.78]);
        let l_left = norm3([-0.82, 0.22, 0.52]);
        let l_right = norm3([0.80, -0.18, 0.57]);

        let dome_env = smoothstep(-0.55, 0.75, r_vec[1]);
        let strip_top = (-(r_vec[1] - 0.42 - 0.14 * sv[2] * has_seed).abs() * 5.2).exp() * smoothstep(-0.35, 0.65, r_vec[2]);
        let strip_left = (-(dot3(r_vec, l_left) - 0.68).abs() * 5.8).exp();
        let strip_right = (-(dot3(r_vec, l_right) - 0.70).abs() * 6.2).exp();

        let diff_top = dot3(n, l_top).max(0.0).powf(3.0);
        let spec_top = dot3(r_vec, l_top).max(0.0).powf(18.0);
        let tight_spec = dot3(r_vec, l_top).max(0.0).powf(72.0);
        let rim_left = dot3(n, l_left).max(0.0).powf(5.0);
        let key_right = dot3(n, l_right).max(0.0).powf(6.0);

        let brush = 0.91 + 0.09 * ((p[0] * n[1] - p[1] * n[0]) * 75.0 + h0 * 3.0).sin();
        let ridge_crest = smoothstep(-0.25, 0.85, h0);

        let warm_shift = sv[3] * has_seed;
        let warm_champagne = mix3(COL_PLATINUM, COL_TERRA, 0.52 + 0.22 * warm_shift);
        let cool_rim_col = mix3(COL_STEEL, COL_ICE_BLUE, 0.55 - 0.20 * warm_shift);

        let mut col = scale3([0.022, 0.026, 0.038], 0.75 + 0.50 * ridge_crest);
        col = add3(col, scale3(mix3(COL_SLATE, scale3(COL_STEEL, 0.42), dome_env), 0.85 + 0.25 * ctx.mid));
        col = add3(col, scale3(mix3(COL_STEEL, COL_PLATINUM, 0.55), diff_top * (0.48 + 0.16 * beat_env) * brush));
        col = add3(col, scale3(COL_PLATINUM, (strip_top * 0.58 + spec_top * 0.62) * brush));
        col = add3(col, scale3(COL_WHITE, tight_spec * (0.75 + 0.25 * ctx.high)));
        col = add3(col, scale3(cool_rim_col, (rim_left * 0.52 + strip_left * 0.44) * (0.85 + 0.20 * ctx.mid)));
        col = add3(col, scale3(warm_champagne, (key_right * 0.50 + strip_right * 0.46) * (0.85 + 0.22 * ctx.low + 0.18 * beat_env)));
        col = add3(col, scale3(mix3(COL_PLATINUM, cool_rim_col, 0.35), fresnel * (0.48 + 0.22 * dome_env)));
        max3_zero(scale3(col, 1.0 - smoothstep(0.65, 1.25, p[0].hypot(p[1])) * 0.36))
    }

    fn shader_hyper_tunnel(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        // Ten units of travel = six ribs, two chase wavelengths. Twist stays camera-relative.
        let twist_offset = 0.10 * (1.0 - (ctx.t * LOOP_RATE).cos());
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);

        let cam_sway = [0.055 * (ctx.t * LOOP_RATE + sv[0] * 2.0).sin(), 0.045 * (ctx.t * LOOP_RATE + sv[1] * 2.0).cos()];
        let ro = [cam_sway[0], cam_sway[1], ctx.t * 2.5];
        let roll = (sv[2] - 0.5) * 0.65 * has_seed + 0.12 * (ctx.t * LOOP_RATE).sin();
        let [rx, ry] = rot2([p[0], -p[1]], roll);
        let rl = (rx * rx + ry * ry + 1.32 * 1.32).sqrt();
        let rd = [rx / rl, ry / rl, 1.32 / rl];

        let corr_aspect = 1.0 + (sv[1] - 0.5) * 0.34 * has_seed;
        let twist_rate = 0.07 + 0.08 * sv[0] * has_seed;

        let mut t_ray = 0.2f32;
        let mut col = COL_VOID;
        let mut min_rib = 10.0f32;

        for _ in 0..24 {
            let px = ro[0] + rd[0] * t_ray;
            let py = ro[1] + rd[1] * t_ray;
            let pz = ro[2] + rd[2] * t_ray;
            let twist = rot2([px - cam_sway[0] * 0.5, py - cam_sway[1] * 0.5], rd[2] * t_ray * twist_rate + twist_offset);
            let ax = twist[0].abs();
            let ay = twist[1].abs() * corr_aspect;
            let oct_r = ax.max(ay).max(0.707_106_77 * (ax + ay));
            let z_cell = fract(pz * 0.60) - 0.5;
            let rib_indent = 0.085 * (-z_cell.abs() * 18.0).exp();
            let d_wall = (0.90 - rib_indent - 0.025 * ctx.low * (pz * (TAU / 5.0)).sin()) - oct_r;
            min_rib = min_rib.min(d_wall.abs() + z_cell.abs() * 0.38);

            if d_wall < 0.01 || t_ray > 10.5 {
                let z_fog = (-t_ray * 0.26).exp();
                let led = (-z_cell.abs() * 52.0).exp();
                let chase = (-(fract(pz * 0.2 - ctx.beat * 0.5) - 0.5).abs() * 22.0).exp();
                let corner_line = (-(ax - ay).abs() * 32.0).exp();
                let panel_shade = 0.45 + 0.35 * (-z_cell.abs() * 6.0).exp();
                let strip_tint = mix3(COL_PLATINUM, COL_ICE_BLUE, 0.35);
                let accent = studio_accent(0.75 - 0.40 * sv[3] * has_seed);

                let mut wall = add3(COL_VOID, scale3(COL_SLATE, panel_shade));
                wall = add3(wall, scale3(strip_tint, led * (1.05 + ctx.mid * 0.35)));
                wall = add3(wall, scale3(COL_STEEL, corner_line * (0.32 + ctx.high * 0.25)));
                wall = add3(wall, scale3(accent, chase * led * (1.15 + beat_env * 0.65)));
                wall = add3(wall, scale3(COL_WHITE, led.powf(2.5) * 0.55));
                col = scale3(wall, z_fog);
                break;
            }
            t_ray += (d_wall * 0.85).max(0.055);
        }
        col = add3(col, scale3(COL_SLATE, (-p[0].hypot(p[1]) * 5.0).exp() * 0.35));
        col = add3(col, scale3(COL_ICE_BLUE, (-min_rib * 24.0).exp() * (0.16 + beat_env * 0.14)));
        max3_zero(col)
    }

    fn shader_laser_lattice(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let orb = cycle_orbit(ctx.t);
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.3);
        let dx = p[0] + (sv[0] - 0.5) * 0.22 * has_seed;
        let dy = -p[1] + (sv[1] - 0.5) * 0.16 * has_seed;
        let rl = (dx * dx + dy * dy + 1.48 * 1.48).sqrt();
        let rd = [dx / rl, dy / rl, 1.48 / rl];

        let mut col = COL_VOID;
        let accent = studio_accent(0.72 - 0.35 * sv[3] * has_seed);
        for i in 0u32..5 {
            let fi = i as f32;
            let z_plane = 1.15 + fi * 0.48;
            let hx = (rd[0] / rd[2]) * z_plane;
            let hy = (rd[1] / rd[2]) * z_plane;
            let spin = (orb[0] * (0.22 + 0.04 * fi) + orb[1] * (0.055 * fi - 0.11)) * if i & 1 == 0 { 1.0 } else { -1.0 } + sv[2] * 1.4 * fi * has_seed;
            let rp = rot2([hx, hy], spin);
            let scale = 2.1 + 0.35 * sv[1] * has_seed + 0.18 * ctx.low;
            let gx = (fract(rp[0] * scale) - 0.5).abs();
            let gy = (fract(rp[1] * scale) - 0.5).abs();
            let gd = (fract((rp[0] + rp[1]) * scale * 0.707_106_77) - 0.5).abs();
            let beam_o = (-gx.min(gy) * (105.0 - 10.0 * fi)).exp() * (0.85 + ctx.mid * 0.35);
            let beam_d = (-gd * 115.0).exp() * (0.45 + ctx.high * 0.35);
            let node = (-gx.hypot(gy) * 28.0).exp() * (0.55 + beat_env * 0.50);
            let atten = (-fi * 0.32).exp() * smoothstep(2.3, 0.3, hx.hypot(hy));
            col = add3(col, scale3(mix3(COL_ICE_BLUE, COL_STEEL, fi / 4.0), beam_o * atten * 0.72));
            col = add3(col, scale3(accent, beam_d * atten * 0.40));
            col = add3(col, scale3(COL_PLATINUM, node * atten * 0.75));
        }
        max3_zero(scale3(col, 1.0 - smoothstep(0.45, 1.05, p[0].hypot(p[1])) * 0.55))
    }

    fn caustic_filaments(p_in: [f32; 2], t: f32, low: f32, sv: [f32; 4], has_seed: f32) -> [f32; 2] {
        let orb = cycle_orbit(t);
        let p_rot = rot2(p_in, (sv[0] - 0.5) * 2.2 * has_seed);
        let scale = 2.6 + 0.65 * sv[1] * has_seed;
        let mut px = p_rot[0] * scale + 0.7 + sv[2] * 2.4;
        let mut py = p_rot[1] * scale - 0.5 + sv[3] * 1.8;
        for i in 0..2 {
            let fi = i as f32;
            let ti = orb[0] * (0.42 - 0.11 * fi) + orb[1] * 0.14 * fi;
            let nx = px + ((ti - py * 1.15).cos() + (ti * 0.7 + px * 0.95).sin()) * (0.42 + 0.06 * low);
            let ny = py + ((ti - px * 1.15).sin() + (ti * 0.7 - py * 0.95).cos()) * (0.42 + 0.06 * low);
            px = nx;
            py = ny;
        }
        let w1 = ((px * 1.35 + orb[0] * 0.35).sin() + (py * 1.35 - orb[1] * 0.28).cos()).abs();
        let w2 = (((px - py) * 0.95 - orb[1] * 0.24).sin() - ((px + py) * 0.95 + orb[0] * 0.21).cos()).abs();
        let fil1 = (-w1 * 18.0).exp();
        let fil2 = (-w2 * 22.0).exp();
        [fil1.max(fil2 * 0.82), fil1 * fil2]
    }

    fn shader_caustic_glass(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let len = (p[0] + 0.003).hypot(p[1] - 0.002).max(1e-4);
        let dx = (p[0] + 0.003) / len;
        let dy = (p[1] - 0.002) / len;
        let disp = (0.009 + 0.008 * ctx.high + 0.004 * beat_env) * (0.35 + r);

        let c_r = caustic_filaments([p[0] + dx * disp, p[1] + dy * disp], ctx.t, ctx.low, sv, has_seed);
        let c_g = caustic_filaments(p, ctx.t + 0.015, ctx.low, sv, has_seed);
        let c_b = caustic_filaments([p[0] - dx * disp, p[1] - dy * disp], ctx.t + 0.030, ctx.low, sv, has_seed);

        let mut col = COL_VOID;
        col = add3(col, scale3(COL_STEEL, c_g[0] * 0.16 * (1.0 + 0.25 * ctx.mid)));
        let ice_edge = (c_b[0] - c_g[0] * 0.45).max(0.0);
        let warm_edge = (c_r[0] - c_g[0] * 0.45).max(0.0);
        col = add3(col, scale3(COL_ICE_BLUE, c_b[0] * 0.58 + ice_edge * 0.85));
        col = add3(col, scale3(mix3(COL_TERRA, COL_AMBER, 0.4), c_r[0] * 0.26 + warm_edge * 1.15));
        col = add3(col, scale3(COL_PLATINUM, c_g[0].max(0.0).powf(2.1) * (0.78 + 0.22 * beat_env)));
        col = add3(col, scale3(COL_WHITE, c_g[1] * (0.85 + 0.35 * ctx.high)));
        max3_zero(scale3(col, 1.0 - smoothstep(0.52, 1.08, r) * 0.55))
    }

    fn map_ribbon(q_in: [f32; 3], t: f32, low: f32, mid: f32, sv: [f32; 4], has_seed: f32) -> f32 {
        let base_yaw = (sv[0] - 0.5) * 2.2 * has_seed;
        let [qx, qz] = rot2([q_in[0], q_in[2]], 0.22 * (t * LOOP_RATE).sin() + base_yaw);
        let qy = q_in[1];
        let ang = qz.atan2(if qx.abs() < 1e-6 && qz.abs() < 1e-6 { 1e-6 } else { qx });
        let lobe_f = 2.0 + (sv[2] * 2.0).floor() * has_seed;
        let major_r = 0.62 + 0.065 * (ang * lobe_f + t * LOOP_RATE).sin() * (0.7 + low * 0.45);
        let wave_y = 0.18 * (ang * 3.0 - t * LOOP_RATE + sv[1] * 2.5).sin() * (0.75 + mid * 0.40);
        // The rectangular cross-section repeats after a half-turn, including at atan2's seam.
        let twist_rate = 2.0 + 0.5 * (sv[1] * 3.0).floor() * has_seed + 0.5 * (1.0 - has_seed);
        let twisted = rot2([qx.hypot(qz) - major_r, qy - wave_y], ang * twist_rate + t * (0.5 * LOOP_RATE));
        let dx = twisted[0].abs() - 0.132;
        let dy = twisted[1].abs() - 0.020;
        (dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 0.008) * 0.68
    }

    fn shader_kinetic_ribbon(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let sv = seed_params(ctx.seed);
        let has_seed = if ctx.seed.abs() >= 1e-4 { 1.0 } else { 0.0 };
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.3);
        let cam_y = 0.24 + (sv[1] - 0.5) * 0.30 * has_seed;
        let ro = [0.0f32, cam_y, -2.38];
        let rl = (p[0] * p[0] + (-p[1] - cam_y * 0.38) * (-p[1] - cam_y * 0.38) + 1.65 * 1.65).sqrt();
        let rd = [p[0] / rl, (-p[1] - cam_y * 0.38) / rl, 1.65 / rl];

        let mut t_ray = 0.9f32;
        let mut hit = false;
        let mut min_d = 10.0f32;
        for _ in 0..24 {
            if t_ray > 4.2 {
                break;
            }
            let pos = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let d = map_ribbon(pos, ctx.t, ctx.low, ctx.mid, sv, has_seed);
            min_d = min_d.min(d);
            if d < 0.004 {
                hit = true;
                break;
            }
            t_ray += d;
        }

        let mut col = COL_VOID;
        if hit {
            let hp = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let e = 0.004;
            let dx = map_ribbon([hp[0] + e, hp[1], hp[2]], ctx.t, ctx.low, ctx.mid, sv, has_seed)
                - map_ribbon([hp[0] - e, hp[1], hp[2]], ctx.t, ctx.low, ctx.mid, sv, has_seed);
            let dy = map_ribbon([hp[0], hp[1] + e, hp[2]], ctx.t, ctx.low, ctx.mid, sv, has_seed)
                - map_ribbon([hp[0], hp[1] - e, hp[2]], ctx.t, ctx.low, ctx.mid, sv, has_seed);
            let dz = map_ribbon([hp[0], hp[1], hp[2] + e], ctx.t, ctx.low, ctx.mid, sv, has_seed)
                - map_ribbon([hp[0], hp[1], hp[2] - e], ctx.t, ctx.low, ctx.mid, sv, has_seed);
            let nl = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-5);
            let n = [dx / nl, dy / nl, dz / nl];
            let ndotv = (-n[0] * rd[0] - n[1] * rd[1] - n[2] * rd[2]).max(0.0);
            let fresnel = (1.0 - ndotv).max(0.0).powf(2.8);
            col = scale3(COL_SLATE, 0.28 + (n[1] * 0.5 + 0.5) * 0.75);
            col = add3(col, scale3(mix3(COL_STEEL, COL_ICE_BLUE, 0.45), fresnel * 1.05));
            col = add3(col, scale3(mix3(COL_TERRA, COL_AMBER, 0.35), (n[0] * 0.5 + 0.5).powf(2.5) * (0.72 + beat_env * 0.45)));
            col = add3(col, scale3(COL_PLATINUM, fresnel.powf(2.0) * (0.95 + ctx.high * 0.45)));
        } else {
            col = add3(col, scale3(COL_STEEL, (-min_d * 24.0).exp() * (0.20 + beat_env * 0.18)));
        }
        max3_zero(scale3(col, 1.0 - smoothstep(0.5, 1.08, p[0].hypot(p[1])) * 0.45))
    }

    /// Straight-alpha generator, mirrored in stage_compositor.wgsl::beat_dot.
    fn beat_dot(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 4] {
        let phase = ctx.beat.abs().clamp(0., 1.);
        let pulse = ctx.low.clamp(0., 1.);
        let mood = ctx.high.clamp(0., 1.);
        let radius = ctx.aspect.min(1.) * (0.105 + 0.084 * pulse);
        let f = ((phase - 0.11) / 0.75).clamp(0., 1.);
        let arc = 4. * f * (1. - f);
        let drive = smoothstep(0.044, 0.59, pulse);
        let jump = if ctx.beat > 0. { drive } else { 0. };
        let flight = arc * arc;
        let load = 1. - smoothstep(0., 0.092, (phase - 0.095).abs());
        let land = 1. - smoothstep(0., 0.092, (phase - 0.90).abs());
        let spring = jump
            * (0.47 * flight * (1. - flight) - 0.16 * load - 0.12 * land);
        let squash = 1. + spring;
        let lift_y = ctx.aspect.min(1.) * 0.15 * flight * jump + radius * spring.min(0.);
        let [x, y] = to_centered(uv, ctx.aspect);
        let (x, y) = (x * squash / radius, (y + lift_y) / (squash * radius));
        let distance = (x * x + y * y).sqrt();
        if distance >= 1.64 {
            return [0.; 4];
        }
        let (nx, ny) = (x / distance.max(0.0001), y / distance.max(0.0001));
        let pair = [nx * nx - ny * ny, 2. * nx * ny];
        let quad = [pair[0] * pair[0] - pair[1] * pair[1], 2. * pair[0] * pair[1]];
        let six = quad[0] * pair[0] - quad[1] * pair[1];
        let wave = quad[1] + (six - quad[1]) * (0.22 + 0.65 * flight);
        let ripple = drive * (0.043 + 0.049 * flight) * wave;
        let r = distance / (1. + ripple * smoothstep(0.63, 0.97, distance));
        if r >= 1.48 {
            return [0.; 4];
        }
        let edge = (0.85 / (ctx.res_y * radius)).max(0.004);
        let disc = 1. - smoothstep(1. - edge, 1. + edge, r);
        let halo = 1. - smoothstep(0.97, 1.48, r);
        let alpha = disc + (1. - disc) * (0.10 + 0.14 * pulse) * halo * halo;
        let lift = 1. - smoothstep(0., 1.18, (x + 0.24).hypot(y + 0.31));
        let accent = mix3([0.08, 0.58, 0.92], [0.04, 0.88, 0.78], mood);
        let tint = mix3(accent, [0.55, 0.31, 0.96], fract(ctx.seed * 0.31));
        let body = mix3(tint, [0.76, 1., 0.96], lift * lift);
        let rim = 1. - smoothstep(0., 0.10, (r - 0.93).abs());
        let color = mix3(body, [0.68, 0.98, 1.], 0.58 * rim);
        let mut lit = scale3(color, 0.68 + 0.32 * pulse);
        if r < 0.78 {
            let wow = smoothstep(0.69, 0.88, mood);
            let joy = smoothstep(0.13, 0.52, mood) * (1. - wow);
            let closed = joy.max(ctx.mid.clamp(0., 1.));
            let x = x + 0.044 * (mood - 0.45);
            let y = y + 0.042 * flight * jump;
            let ex = x.abs() - 0.325;
            let ey = y + 0.135 - joy * (6.2 * ex * ex - 0.047);
            let dx = (ex.abs() - 0.112 * closed).max(0.);
            let dy = (ey.abs() - (0.09 + 0.065 * wow) * (1. - closed)).max(0.);
            let eye = dx.hypot(dy) - 0.082;
            let span = 0.13 + 0.115 * joy;
            let arc = 0.29 + 0.082 * joy - 1.82 * x * x;
            let smile = (x.abs() - span).max(0.).hypot(y - arc) - 0.047;
            let gasp = x.hypot((y - 0.33) * 0.82) - (0.108 + 0.027 * pulse);
            let ink = 1. - smoothstep(-edge, edge, eye.min(smile + (gasp - smile) * wow));
            lit = mix3(lit, [0.018, 0.045, 0.105], ink);
        }
        [lit[0], lit[1], lit[2], alpha]
    }

    fn eval_shader(shader: StarterShader, uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let ctx = &ShaderCtx { t: fract(ctx.t * 0.25) * 4.0, ..*ctx };
        match shader {
            StarterShader::AudioFft => shader_audio_fft(uv, ctx),
            StarterShader::PrismBeams => shader_prism_beams(uv, ctx),
            StarterShader::GlitchWave => shader_glitch_wave(uv, ctx),
            StarterShader::PulseScan => shader_pulse_scan(uv, ctx),
            StarterShader::TestBars => shader_test_bars(uv, ctx),
            StarterShader::StageGrid => shader_stage_grid(uv, ctx),
            StarterShader::ObsidianMonolith => shader_obsidian_monolith(uv, ctx),
            StarterShader::LiquidChrome => shader_liquid_chrome(uv, ctx),
            StarterShader::HyperTunnel => shader_hyper_tunnel(uv, ctx),
            StarterShader::LaserLattice => shader_laser_lattice(uv, ctx),
            StarterShader::CausticGlass => shader_caustic_glass(uv, ctx),
            StarterShader::KineticRibbon => shader_kinetic_ribbon(uv, ctx),
            StarterShader::BeatDot => {
                let [r, g, b, a] = beat_dot(uv, &ShaderCtx { beat: 0., mid: 0., ..*ctx });
                scale3([r, g, b], a)
            }
        }
    }

    #[test]
    fn starter_shaders_close_without_a_visible_cut() {
        // Keep external audio fixed. A modulo clock alone passes the exact-end
        // check even if the image jumps, so also sample just before the wrap.
        for shader in StarterShader::ALL {
            for seed in [0.0, 0.522] {
                let ctx = ShaderCtx {
                    t: 0.0,
                    aspect: 16.0 / 9.0,
                    res_y: 540.0,
                    beat: 0.36,
                    low: 0.6,
                    mid: 0.7,
                    high: 0.4,
                    seed,
                };
                let mut jump = 0.0;
                for y in 0..27 {
                    for x in 0..48 {
                        let uv = [(x as f32 + 0.5) / 48.0, (y as f32 + 0.5) / 27.0];
                        let at = |t| aces_tonemap(eval_shader(shader, uv, &ShaderCtx { t, ..ctx }));
                        let first = at(0.0);
                        assert_eq!(first, at(4.0));
                        let last = at(4.0 - 1.0 / 16384.0);
                        assert_eq!(last, at(-1.0 / 16384.0));
                        for (a, b) in first.into_iter().zip(last) {
                            jump += (a - b).abs();
                        }
                    }
                }
                let mean = jump / (48.0 * 27.0 * 3.0);
                assert!(mean < 0.003, "{shader:?} seed {seed} seam: {mean}");
            }
        }
    }

    fn apply_blend(dst: [f32; 3], src: [f32; 3], alpha: f32, mode: BlendModeGpu) -> [f32; 3] {
        let a = alpha.clamp(0.0, 1.0);
        match mode {
            BlendModeGpu::Alpha => mix3(dst, src, a),
            BlendModeGpu::Add => max3_zero(add3(dst, scale3(src, a))),
            BlendModeGpu::Screen => {
                let d_c = clamp3(dst);
                let s_c = clamp3(src);
                let screened = [
                    1.0 - (1.0 - d_c[0]) * (1.0 - s_c[0]),
                    1.0 - (1.0 - d_c[1]) * (1.0 - s_c[1]),
                    1.0 - (1.0 - d_c[2]) * (1.0 - s_c[2]),
                ];
                mix3(dst, [dst[0].max(screened[0]), dst[1].max(screened[1]), dst[2].max(screened[2])], a)
            }
            BlendModeGpu::Multiply => mix3(dst, mul3(dst, src.map(|v| v.clamp(0., 1.5))), a),
            BlendModeGpu::Add50 => max3_zero(add3(dst, scale3(src, 0.5 * a))),
            BlendModeGpu::LumaKey => {
                let luma = 0.2126 * src[0] + 0.7152 * src[1] + 0.0722 * src[2];
                let key = smoothstep(0.08, 0.30, luma);
                mix3(dst, src, a * key)
            }
        }
    }

    mod rack;
    #[cfg(test)]
    pub(crate) use rack::render_composite;
    pub(crate) use rack::render_composite_full;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    static SHARED_RENDERER: Mutex<Option<OffscreenStageRenderer>> = Mutex::new(None);

    pub(super) fn with_renderer<R>(f: impl FnOnce(&mut OffscreenStageRenderer) -> R) -> R {
        let mut guard = SHARED_RENDERER.lock().unwrap_or_else(|e| e.into_inner());
        let renderer = guard.get_or_insert_with(OffscreenStageRenderer::new);
        f(renderer)
    }

    #[test]
    fn layer_order_keeps_source_fx_and_cue_on_their_physical_textures() {
        with_renderer(|renderer| {
            let warp = SliceWarpInput::default();
            let mut scene = StageCompositeParams::default();
            let colors = [
                [0, 0, 235, 255],
                [0, 210, 0, 255],
                [190, 0, 0, 255],
                [20, 200, 245, 255],
            ];
            for (i, color) in colors.into_iter().enumerate() {
                renderer.upload_layer_texture(i, 8, 4, &color.repeat(32));
                scene.layers[i].active = true;
            }
            let draw = |r: &mut OffscreenStageRenderer, s: &StageCompositeParams| {
                r.render_composite_with_warp(s, &warp, 32, 16)
            };
            let initial = draw(renderer, &scene);
            assert_eq!(initial.bgra.len(), 32 * 16 * 4);
            for bad in [[0, 1, 2, 255], [3, 3, 3, 3]] {
                scene.layer_order = bad;
                assert!(draw(renderer, &scene) == initial);
            }
            scene.layer_order = [2, 3, 1, 0];
            let moved = draw(renderer, &scene);
            assert!(moved.bgra[2] > 170 && moved.bgra[1] < 2);
            assert!(renderer.upload_cue_texture(8, 4, &[250, 1, 1, 255].repeat(32)));
            let cue = renderer
                .render_cue(&scene, &warp, 0, true, [32, 16])
                .unwrap();
            assert!(cue.bgra[0] > 170 && cue.bgra[2] < 12);
            assert!(draw(renderer, &scene) == moved);
            renderer.clear_cue_texture();

            // Mix direct sources between two independently processed layers.
            // The CPU reference physically permutes the data before drawing
            // in the original order; hardware must not rebind its inputs.
            scene.layers[3].fx.invert_mix = 0.21;
            scene.layers[1].fx.chroma_enabled = true;
            scene.layers[1].fx.chroma_sat = 0.52;
            for (i, layer) in scene.layers.iter_mut().enumerate() {
                layer.opacity = 0.45 + i as f32 * 0.15;
            }
            for order in [[3, 0, 1, 2], [1, 2, 0, 3], [2, 0, 3, 1], [0, 1, 2, 3]] {
                scene.layer_order = order;
                let physical = order.map(usize::from);
                let reference = StageCompositeParams {
                    layers: physical.map(|i| scene.layers[i]),
                    layer_order: [0, 1, 2, 3],
                    ..scene
                };
                let inputs = physical.map(|i| renderer.cpu_layer_textures[i].clone());
                let cpu = render_storyboard(&reference, &inputs, [32, 16]).unwrap();
                let board =
                    render_storyboard(&scene, &renderer.cpu_layer_textures, [32, 16]).unwrap();
                assert!(board == cpu, "CPU: {order:?}");
                let actual = draw(renderer, &scene);
                assert_eq!(actual.bgra.len(), cpu.bgra.len());
                assert!(
                    actual
                        .bgra
                        .iter()
                        .zip(&cpu.bgra)
                        .all(|(a, b)| a.abs_diff(*b) <= 2),
                    "stage and CPU differed: {order:?}"
                );
            }
            for i in 0..4 {
                renderer.clear_layer_texture(i);
            }
        });
    }

    #[test]
    fn storyboard_rejects_malformed_posters_and_never_needs_a_render_device() {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.layers[0].opacity = 1.;
        let mut posters: LayerMedia = Default::default();
        assert!(render_storyboard(&scene, &posters, [3840, 2160]).is_none());
        assert!(render_storyboard(&scene, &posters, [u32::MAX, u32::MAX]).is_none());
        posters[0] = Some((16, 9, Arc::new(vec![0; 16 * 9 * 4 - 1])));
        assert!(render_storyboard(&scene, &posters, [16, 9]).is_none());
        posters[0] = Some((16, 9, Arc::new([0, 0, 255, 255].repeat(16 * 9))));
        let red = render_storyboard(&scene, &posters, [64, 36]).unwrap();
        posters[0] = Some((16, 9, Arc::new([255, 0, 0, 255].repeat(16 * 9))));
        let blue = render_storyboard(&scene, &posters, [64, 36]).unwrap();
        assert!(red.bgra != blue.bgra);
        assert!(red.bgra[2] > red.bgra[0] && blue.bgra[0] > blue.bgra[2]);
    }

    fn frame_signature(frame: &RenderedFrame) -> (u64, u64, u64) {
        let mut r_sum = 0u64;
        let mut g_sum = 0u64;
        let mut b_sum = 0u64;
        let mut weighted = 0u64;
        for (i, px) in frame.bgra.as_chunks::<4>().0.iter().enumerate() {
            b_sum += px[0] as u64;
            g_sum += px[1] as u64;
            r_sum += px[2] as u64;
            weighted = weighted.wrapping_add(((px[0] as u64) ^ ((px[1] as u64) << 8) ^ ((px[2] as u64) << 16)).wrapping_mul((i as u64) + 1));
        }
        (r_sum + g_sum + b_sum, weighted, r_sum.wrapping_mul(31) ^ b_sum)
    }

    #[test]
    fn stage_effects_on_video_match_cpu_and_bypass_cleanly() {
        with_renderer(|renderer| {
            let (w, h) = (128, 72);
            let texture = (0..w * h).flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [((x * 9 + y) % 255) as u8, (y * 3) as u8, (x * 2) as u8, 255]
            }).collect::<Vec<_>>();
            renderer.upload_layer_texture(0, w, h, &texture);
            let mut scene = StageCompositeParams {
                time_sec: 1.21,
                beat_phase: 0.025,
                ..Default::default()
            };
            scene.layers[0].active = true;
            let render = |r: &mut OffscreenStageRenderer, p: &StageCompositeParams| {
                r.render_composite_internal(p, &SliceWarpInput::default(), [true, false, false, false], w, h)
            };
            let baseline = render(renderer, &scene);
            let mut signatures = std::collections::HashSet::new();
            signatures.insert(frame_signature(&baseline));
            for kind in 0..20 {
                let mut params = scene;
                let fx = &mut params.fx;
                match kind {
                    0 => { fx.chroma_enabled = true; fx.chroma_sat = 0.3; }
                    1 => { fx.rgb_shift_enabled = true; fx.rgb_shift_px = 3.0; }
                    2 => { fx.vignette_enabled = true; fx.vignette_mix = 0.6; }
                    3 => { fx.strobe_enabled = true; fx.strobe_mix = 0.4; fx.strobe_beat_sync = true; }
                    4 => fx.bloom_intensity = 0.9,
                    5 => { fx.kaleidoscope_segments = 6.0; fx.kaleidoscope_mix = 0.8; }
                    6 => { fx.mirror_x = true; fx.mirror_mix = 0.65; }
                    7 => fx.glitch_tear = 0.7,
                    8 => fx.beat_refraction = 0.6,
                    9 => fx.color_flow = 0.8,
                    10 => fx.edge_glow = 0.75,
                    11 => fx.radial_shift_px = 4.0,
                    12 => fx.pixelate_px = 27.0,
                    13 => { fx.posterize = 0.88; fx.posterize_mix = 0.71; }
                    14 => { fx.hue_turns = 0.4; fx.hue_mix = 0.7; }
                    15 => fx.invert_mix = 0.77,
                    16 => fx.beat_blinds = 0.91,
                    17 => fx.ink_tide = 0.85,
                    18 => fx.prism_tile = 0.85,
                    19 => fx.orbit_twist = 0.85,
                    _ => unreachable!(),
                }
                let frame = render(renderer, &params);
                assert!(signatures.insert(frame_signature(&frame)), "effect {kind} is inert or duplicate");
                let cpu = cpu_fallback::render_composite_full(
                    &params, &SliceWarpInput::default(), &renderer.cpu_layer_textures,
                    [true, false, false, false], w, h,
                );
                // Driver interpolation of 8-bit samples near contour thresholds
                // can round either way. Compare the mean absolute byte error.
                let error = frame.bgra.iter().zip(&cpu.bgra)
                    .map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f32 / (w * h * 3) as f32;
                eprintln!("FX {kind:02} GPU/CPU mean RGB delta {error:.3}");
                assert!(error < 2.0, "effect {kind} mismatched fallback, mean RGB error {error}");
                params.global_bypass = true;
                assert!(render(renderer, &params) == baseline, "bypass leaked effect {kind}");
            }
            renderer.clear_layer_texture(0);
        });
    }

    #[test]
    fn print_effects_respect_transport_color_and_safety_controls() {
        let mut scene = StageCompositeParams::default();
        let render = |p: &StageCompositeParams| cpu_fallback::render_composite(p, 64, 36);
        let black = render(&scene);
        scene.fx.ink_tide = 1.0;
        assert!(render(&scene) == black);
        scene.layers[0].active = true;
        scene.layers[0].shader = StarterShader::TestBars;
        scene.fx = FxChainInput::default();
        let dry = render(&scene);
        scene.fx.hue_turns = 1.0;
        assert!(render(&scene) == dry);
        scene.fx.hue_turns = 0.3;
        scene.fx.hue_mix = 0.0;
        scene.fx.posterize = 0.85;
        scene.fx.posterize_mix = 0.0;
        assert!(render(&scene) == dry);
        scene.fx.invert_mix = 1.0;
        let negative = render(&scene);
        for (a, b) in negative.bgra.as_chunks::<4>().0.iter().zip(dry.bgra.as_chunks::<4>().0) {
            for i in 0..3 {
                assert!(a[i].abs_diff(255 - b[i]) <= 1);
            }
            assert_eq!(a[3], 255);
        }
        scene.blackout = true;
        assert!(render(&scene) == black);
        scene.blackout = false;
        scene.master_opacity = 0.0;
        assert!(render(&scene) == black);
        scene.master_opacity = 1.0;
        for kind in [16, 17, 19] {
            scene.fx = FxChainInput::default();
            match kind {
                16 => scene.fx.beat_blinds = 0.8,
                17 => scene.fx.ink_tide = 0.8,
                _ => scene.fx.orbit_twist = 0.8,
            }
            scene.beat_phase = 0.0;
            let hit = render(&scene);
            scene.beat_phase = 0.5;
            assert!(render(&scene) != hit, "effect {kind} did not follow the beat");
        }
    }

    #[test]
    fn performance_pad_matches_an_appended_effect_and_releases_without_residue() {
        let mut dry = StageCompositeParams::default();
        dry.layers[0].active = true;
        dry.layers[0].shader = StarterShader::TestBars;
        assert!(dry.fx.rack.push(0, 0.7, 1., 0., BlendModeGpu::Alpha));
        let mut pressed = dry;
        let mut appended = dry;
        for rack in [&mut pressed.fx.performance, &mut appended.fx.rack] {
            assert!(rack.push(FxKind::Negative as u8, 4., 1., 0., BlendModeGpu::Alpha));
        }
        let check = |render: &mut dyn FnMut(&StageCompositeParams) -> RenderedFrame| {
            let base = render(&dry);
            let wet = render(&pressed);
            assert!(wet != base);
            assert!(wet == render(&appended));
            assert!(render(&dry) == base);
        };
        check(&mut |scene| cpu_fallback::render_composite(scene, 64, 36));
        with_renderer(|renderer| {
            check(&mut |scene| {
                renderer.render_composite_internal(
                    scene,
                    &SliceWarpInput::default(),
                    [false; 4],
                    64,
                    36,
                )
            });
        });
    }

    #[test]
    fn half_mirror_preserves_detail_across_the_fold() {
        let mut params = StageCompositeParams::default();
        params.layers[0].active = true;
        params.fx.mirror_x = true;
        params.fx.mirror_mix = 0.5;
        let pixels = (0..32).flat_map(|x| [32, 48, 8 * x, 255]).collect();
        let image = cpu_fallback::render_composite_full(
            &params, &SliceWarpInput::default(), &[Some((32, 1, Arc::new(pixels))), None, None, None],
            [true, false, false, false], 32, 1,
        );
        let red = |x: usize| image.bgra[4 * x + 2];
        assert_ne!(red(17), red(23));
        assert_eq!(red(17), red(30));
        assert_eq!(red(23), red(24));
    }

    #[test]
    fn beat_strobe_tracks_phase_independent_of_wall_clock() {
        let mut params = StageCompositeParams::default();
        params.fx.strobe_enabled = true;
        params.fx.strobe_beat_sync = true;
        params.fx.strobe_rate = 2.0;
        let first = cpu_fallback::render_composite(&params, 8, 8);
        params.time_sec = 1.275;
        params.beat_phase = 0.5;
        assert!(first == cpu_fallback::render_composite(&params, 8, 8));
        params.beat_phase = 0.25;
        assert!(first != cpu_fallback::render_composite(&params, 8, 8));
    }

    #[test]
    fn beat_dot_is_round_expressive_and_transparent_with_and_without_layer_fx() {
        // Alpha is tested over a live background, not against black.
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.layers[0].shader = StarterShader::TestBars;
        let render = |scene: &StageCompositeParams| cpu_fallback::render_composite(scene, 256, 144);
        let background = render(&scene);
        scene.layers[1].active = true;
        scene.layers[1].shader = StarterShader::BeatDot;
        scene.layers[1].source_signal = Some([0.; 4]);
        let rest = render(&scene);
        scene.layers[1].source_signal = Some([0., 0., 1., 0.]);
        let blink = render(&scene);
        scene.layers[1].source_signal = Some([0., 0.62, 0., 0.58]);
        let smile = render(&scene);
        scene.layers[1].source_signal = Some([0., 1., 0., 0.96]);
        let hit = render(&scene);
        scene.layers[1].fx.bloom_intensity = 0.25;
        let processed = render(&scene);
        let px = |frame: &RenderedFrame, x: usize, y: usize| {
            let index = (y * 256 + x) * 4;
            [frame.bgra[index], frame.bgra[index + 1], frame.bgra[index + 2]]
        };
        for frame in [&rest, &blink, &smile, &hit, &processed] {
            for (x, y) in [(24, 72), (127, 11), (210, 80)] {
                assert_eq!(px(frame, x, y), px(&background, x, y));
            }
        }
        assert_ne!(rest, blink);
        assert_ne!(smile, hit);
        assert_ne!(processed, background);
        for (x, y) in [(151, 72), (128, 95)] {
            assert_eq!(px(&rest, x, y), px(&background, x, y));
            assert_ne!(px(&hit, x, y), px(&background, x, y));
        }
        assert!(px(&hit, 128, 72)[1] > px(&rest, 128, 72)[1]);
        for x in [119, 136] {
            assert!(px(&hit, x, 68)[1] < 80, "both eyes visible");
        }
    }

    #[test]
    fn beat_dot_lifts_squashes_lands_and_returns_to_rest() {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.layers[0].shader = StarterShader::BeatDot;
        let mut bounds = |phase, mood| {
            scene.layers[0].source_signal = Some([phase, 0.8, 0., mood]);
            let frame = cpu_fallback::render_composite(&scene, 192, 192);
            let (mut left, mut top, mut right, mut bottom) = (192, 192, 0, 0);
            for (i, px) in frame.bgra.as_chunks::<4>().0.iter().enumerate() {
                if px[1] > 100 {
                    let (x, y) = (i % 192, i / 192);
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            (right - left, bottom - top, (top + bottom) / 2, frame)
        };
        let rest = bounds(0., 0.);
        let crouch = bounds(0.095, 0.);
        let jump = bounds(0.49, 0.);
        let land = bounds(0.90, 0.);
        let fluid = bounds(-0.49, 0.);
        assert_eq!(fluid.2, rest.2);
        assert_ne!(fluid.3, rest.3);
        assert_eq!(rest, bounds(1., 0.));
        assert!(crouch.0 > rest.0 && crouch.1 < rest.1 && crouch.2 > rest.2);
        assert!(jump.2 + 20 < rest.2);
        assert!(land.0 > rest.0 && land.1 < rest.1);
        assert_ne!(rest.3, bounds(0., 0.55).3);
        assert_ne!(bounds(0., 0.55).3, bounds(0., 1.).3);
        scene.layers[0].source_signal = Some([0.49, 0., 0., 0.]);
        let silent = cpu_fallback::render_composite(&scene, 192, 192);
        scene.layers[0].source_signal = Some([0.; 4]);
        assert_eq!(silent, cpu_fallback::render_composite(&scene, 192, 192));
    }

    #[test]
    fn all_starter_shaders_render_distinct_non_blank_bgra_frames() {
        with_renderer(|renderer| {
        assert_eq!(StarterShader::ALL.len(), 13);
        for (idx, &shader) in StarterShader::ALL.iter().enumerate() {
            assert_eq!(shader as u32, idx as u32);
            assert_eq!(StarterShader::from_u32(idx as u32), shader);
        }
        assert_eq!(StarterShader::from_u32(999), StarterShader::AudioFft);

        let mut sigs = Vec::with_capacity(StarterShader::ALL.len());
        for shader in StarterShader::ALL {
            let frame = renderer.render_thumbnail(shader, 1.25, 0.35, 256, 144);
            assert_eq!(frame.width, 256);
            assert_eq!(frame.height, 144);
            assert_eq!(frame.bgra.len(), 256 * 144 * 4);

            // Alpha must be 255 everywhere and pixels must not be all black/blank.
            let mut non_black = 0usize;
            for px in frame.bgra.as_chunks::<4>().0 {
                assert_eq!(px[3], 255);
                if px[0] > 4 || px[1] > 4 || px[2] > 4 {
                    non_black += 1;
                }
            }
            assert!(
                non_black > 400,
                "shader {:?} produced nearly blank frame (non_black={})",
                shader,
                non_black
            );
            sigs.push(frame_signature(&frame));
        }

        // All shaders must produce mutually distinct signatures.
        for i in 0..sigs.len() {
            for j in (i + 1)..sigs.len() {
                assert_ne!(
                    sigs[i], sigs[j],
                    "shaders {:?} and {:?} produced identical output",
                    StarterShader::ALL[i],
                    StarterShader::ALL[j]
                );
            }
        }
        });
    }

    #[test]
    fn blackout_produces_pure_black_opaque_pixels() {
        with_renderer(|renderer| {
        let mut params = StageCompositeParams {
            time_sec: 2.5,
            beat_phase: 0.25,
            blackout: true,
            ..Default::default()
        };
        params.layers[0].active = true;
        params.layers[0].shader = StarterShader::TestBars;

        let frame = renderer.render_composite(&params, 256, 144);
        assert_eq!(frame.bgra.len(), 256 * 144 * 4);
        for px in frame.bgra.as_chunks::<4>().0 {
            assert_eq!(*px, [0, 0, 0, 255]);
        }
        });
    }

    #[test]
    fn blend_modes_crossfader_fx_and_transition_produce_distinct_composites() {
        with_renderer(|renderer| {

        let mut base = StageCompositeParams {
            time_sec: 1.8,
            beat_phase: 0.2,
            fft_low: 0.7,
            fft_mid: 0.6,
            fft_high: 0.5,
            crossfader: 0.0,
            ..Default::default()
        };
        base.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::AudioFft,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            bus: CrossfaderBusGpu::BusA,
            ..Default::default()
        };
        base.layers[1] = LayerRenderInput {
            active: true,
            shader: StarterShader::PrismBeams,
            opacity: 1.0,
            blend: BlendModeGpu::Add,
            bus: CrossfaderBusGpu::BusB,
            ..Default::default()
        };

        // Crossfader 0.0 (BusA only) vs 1.0 (BusB only)
        let cf_a = renderer.render_composite(&base, 256, 144);
        let mut cf_b_params = base;
        cf_b_params.crossfader = 1.0;
        let cf_b = renderer.render_composite(&cf_b_params, 256, 144);
        assert_ne!(cf_a.bgra, cf_b.bgra, "crossfader 0.0 vs 1.0 must differ");

        // BlendModeGpu::Add vs Multiply at crossfader = 0.5
        let mut add_params = base;
        add_params.crossfader = 0.5;
        add_params.layers[1].blend = BlendModeGpu::Add;
        let add_frame = renderer.render_composite(&add_params, 256, 144);

        let mut mul_params = add_params;
        mul_params.layers[1].blend = BlendModeGpu::Multiply;
        let mul_frame = renderer.render_composite(&mul_params, 256, 144);
        assert_ne!(add_frame.bgra, mul_frame.bgra, "Add vs Multiply must differ");

        // Post-FX vs global_bypass
        let mut fx_params = add_params;
        fx_params.fx = FxChainInput {
            chroma_enabled: true,
            chroma_sat: 0.0, // monochrome
            rgb_shift_enabled: true,
            rgb_shift_px: 6.0,
            vignette_enabled: true,
            vignette_radius: 0.55,
            strobe_enabled: false,
            strobe_rate: 4.0,
            kaleidoscope_segments: 0.0,
            mirror_x: false,
            bloom_intensity: 0.0,
            ..Default::default()
        };
        let fx_on = renderer.render_composite(&fx_params, 256, 144);
        fx_params.global_bypass = true;
        let fx_bypassed = renderer.render_composite(&fx_params, 256, 144);
        assert_ne!(fx_on.bgra, fx_bypassed.bgra, "FX vs global_bypass must differ");

        // TAKE transition_mix 0.0 vs 1.0 toward preview_shader
        let mut trans_params = add_params;
        trans_params.preview_shader = Some(StarterShader::TestBars);
        trans_params.transition_mix = 0.0;
        let t0 = renderer.render_composite(&trans_params, 256, 144);
        trans_params.transition_mix = 1.0;
        let t1 = renderer.render_composite(&trans_params, 256, 144);
        assert_ne!(t0.bgra, t1.bgra, "transition_mix 0.0 vs 1.0 must differ");
        });
    }

    #[test]
    fn kaleidoscope_mirror_and_bloom_post_fx_transform_stage() {
        with_renderer(|renderer| {
        let mut base = StageCompositeParams {
            time_sec: 1.5,
            beat_phase: 0.1,
            fft_low: 0.75,
            fft_mid: 0.6,
            fft_high: 0.55,
            ..Default::default()
        };
        base.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::PrismBeams,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };

        let clean = renderer.render_composite(&base, 256, 144);

        let mut kaleid = base;
        kaleid.fx.kaleidoscope_segments = 6.0;
        let kaleid_frame = renderer.render_composite(&kaleid, 256, 144);
        assert_ne!(clean.bgra, kaleid_frame.bgra, "6-fold kaleidoscope must transform stage");

        // Asymmetric shader (PulseScan target blips) must change under mirror_x and stay symmetric
        let mut asym = base;
        asym.layers[0].shader = StarterShader::PulseScan;
        let asym_clean = renderer.render_composite(&asym, 256, 144);
        let mut mirrored = asym;
        mirrored.fx.mirror_x = true;
        let mirrored_frame = renderer.render_composite(&mirrored, 256, 144);
        assert_ne!(asym_clean.bgra, mirrored_frame.bgra, "mirror_x must transform asymmetric stage");

        let mut bloomed = base;
        bloomed.fx.bloom_intensity = 1.4;
        let bloom_frame = renderer.render_composite(&bloomed, 256, 144);
        assert_ne!(clean.bgra, bloom_frame.bgra, "bloom_intensity must transform stage highlights");

        // global_bypass disables kaleidoscope, mirror_x, and bloom
        let mut bypassed = kaleid;
        bypassed.fx.mirror_x = true;
        bypassed.fx.bloom_intensity = 1.4;
        bypassed.global_bypass = true;
        let bypassed_frame = renderer.render_composite(&bypassed, 256, 144);
        assert_eq!(clean.bgra, bypassed_frame.bgra, "global_bypass must bypass spatial and bloom FX");
        });
    }

    #[test]
    fn aces_tonemap_prevents_multi_layer_add_clipping_and_keeps_blacks_crisp() {
        with_renderer(|renderer| {
        let mut params = StageCompositeParams {
            time_sec: 2.0,
            beat_phase: 0.05,
            fft_low: 0.9,
            fft_mid: 0.85,
            fft_high: 0.8,
            ..Default::default()
        };
        for (i, shader) in [
            StarterShader::ObsidianMonolith,
            StarterShader::PrismBeams,
            StarterShader::AudioFft,
            StarterShader::LaserLattice,
        ]
        .into_iter()
        .enumerate()
        {
            params.layers[i] = LayerRenderInput {
                active: true,
                shader,
                opacity: 1.0,
                blend: if i == 0 { BlendModeGpu::Alpha } else { BlendModeGpu::Add },
                bus: CrossfaderBusGpu::Thru,
                ..Default::default()
            };
        }

        let frame = renderer.render_composite(&params, 256, 144);
        let mut dark_pixels = 0usize;
        let mut clipped_white = 0usize;
        let total = frame.bgra.len() / 4;
        for px in frame.bgra.as_chunks::<4>().0 {
            if px[0] < 18 && px[1] < 18 && px[2] < 18 {
                dark_pixels += 1;
            }
            if px[0] >= 254 && px[1] >= 254 && px[2] >= 254 {
                clipped_white += 1;
            }
        }
        assert!(
            dark_pixels > 200,
            "expected deep obsidian background pixels to remain crisp (dark_pixels={})",
            dark_pixels
        );
        assert!(
            clipped_white < total / 4,
            "ACES tonemap must prevent flat white/orange blowout across 4 Add layers (clipped_white={}/{})",
            clipped_white,
            total
        );
        });
    }

    #[test]
    fn cpu_fallback_matches_contract_for_all_starter_shaders() {
        for shader in StarterShader::ALL {
            let mut params = StageCompositeParams {
                time_sec: 1.25,
                beat_phase: 0.35,
                fft_low: 0.65,
                fft_mid: 0.55,
                fft_high: 0.45,
                ..Default::default()
            };
            params.layers[0].active = true;
            params.layers[0].shader = shader;
            let frame = cpu_fallback::render_composite(&params, 128, 72);
            assert_eq!(frame.bgra.len(), 128 * 72 * 4);
            assert!(
                frame.bgra.as_chunks::<4>().0.iter()
                    .any(|px| px[0] > 12 || px[1] > 12 || px[2] > 12),
                "CPU fallback for {:?} produced blank frame",
                shader
            );
        }

        // Verify CPU fallback spatial FX (kaleidoscope + mirror_x + bloom)
        let mut fx_params = StageCompositeParams {
            time_sec: 1.25,
            beat_phase: 0.35,
            ..Default::default()
        };
        fx_params.layers[0].active = true;
        fx_params.layers[0].shader = StarterShader::PrismBeams;
        let base_cpu = cpu_fallback::render_composite(&fx_params, 128, 72);
        fx_params.fx.kaleidoscope_segments = 6.0;
        fx_params.fx.mirror_x = true;
        fx_params.fx.bloom_intensity = 1.0;
        let fx_cpu = cpu_fallback::render_composite(&fx_params, 128, 72);
        assert_ne!(base_cpu.bgra, fx_cpu.bgra);
    }

    #[test]
    fn variant_seed_produces_distinct_frames_across_all_shaders() {
        with_renderer(|renderer| {
            for shader in StarterShader::ALL {
                let f0 = renderer.render_thumbnail(shader, 1.25, 0.35, 192, 108);
                let f0_explicit = renderer.render_thumbnail_variant(shader, 1.25, 0.35, 0.0, 192, 108);
                assert_eq!(
                    f0.bgra, f0_explicit.bgra,
                    "render_thumbnail must match render_thumbnail_variant(..., 0.0) for {:?}",
                    shader
                );

                let f1 = renderer.render_thumbnail_variant(shader, 1.25, 0.35, 1.0, 192, 108);
                let f2 = renderer.render_thumbnail_variant(shader, 1.25, 0.35, 2.0, 192, 108);
                assert_ne!(
                    frame_signature(&f0),
                    frame_signature(&f1),
                    "variant_seed 0.0 vs 1.0 must produce distinct output for {:?}",
                    shader
                );
                assert_ne!(
                    frame_signature(&f1),
                    frame_signature(&f2),
                    "variant_seed 1.0 vs 2.0 must produce distinct output for {:?}",
                    shader
                );
            }
        });
    }

    #[test]
    #[ignore = "Optional GPU timing probe for a rehearsal machine"]
    fn rehearsal_fx_timing() {
        with_renderer(|renderer| {
            assert!(renderer.is_gpu_accelerated(), "requires a hardware GPU");
            let mut scene = StageCompositeParams::default();
            for (layer, shader) in scene.layers.iter_mut().zip([
                StarterShader::ObsidianMonolith, StarterShader::PrismBeams, StarterShader::AudioFft,
            ]) {
                layer.active = true;
                layer.shader = shader;
                layer.blend = BlendModeGpu::Screen;
            }
            let warp = SliceWarpInput::default();
            for (label, split, edges) in [
                ("dry", false, false), ("split", true, false),
                ("edges", false, true), ("stack", true, true), ("print", false, false),
            ] {
                scene.fx = FxChainInput {
                    edge_glow: if edges { 0.8 } else { 0.0 },
                    rgb_shift_enabled: split,
                    rgb_shift_px: 4.0,
                    radial_shift_px: if split { 2.0 } else { 0.0 },
                    ..Default::default()
                };
                if label == "print" {
                    scene.fx.ink_tide = 0.83;
                    scene.fx.beat_blinds = 0.74;
                    scene.fx.prism_tile = 0.58;
                    scene.fx.orbit_twist = 0.70;
                    scene.fx.hue_turns = 0.2;
                    scene.fx.invert_mix = 0.12;
                    scene.fx.posterize = 0.62;
                    scene.fx.pixelate_px = 9.0;
                }
                if label == "stack" {
                    scene.fx.glitch_tear = 0.45;
                    scene.fx.beat_refraction = 0.65;
                    scene.fx.color_flow = 0.60;
                    scene.fx.kaleidoscope_segments = 8.0;
                    scene.fx.bloom_intensity = 1.0;
                }
                let mut stamps = [0.0_f64; 100];
                for n in 0..110 {
                    scene.time_sec = n as f32 / 60.0;
                    scene.beat_phase = (scene.time_sec * 2.0).fract();
                    let begin = Instant::now();
                    let frame = renderer.render_composite_internal(&scene, &warp, [false; 4], 768, 432);
                    if n >= 10 {
                        stamps[n - 10] = begin.elapsed().as_secs_f64() * 1000.0;
                    }
                    assert_eq!(frame.bgra.len(), 768 * 432 * 4);
                }
                stamps.sort_by(f64::total_cmp);
                eprintln!(
                    "{} {} 768x432 {label}: p50={:.3} p95={:.3} p99={:.3} ms",
                    renderer.adapter_name(), renderer.backend_name(),
                    stamps[49], stamps[94], stamps[98]
                );
            }
        });
    }

    #[test]
    fn real_gpu_composite_and_frame_timing() {
        with_renderer(|renderer| {
        let mut params = StageCompositeParams {
            time_sec: 3.1,
            beat_phase: 0.15,
            fft_low: 0.8,
            fft_mid: 0.65,
            fft_high: 0.5,
            master_opacity: 1.0,
            crossfader: 0.5,
            ..Default::default()
        };
        params.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::ObsidianMonolith,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };
        params.layers[1] = LayerRenderInput {
            active: true,
            shader: StarterShader::PrismBeams,
            opacity: 0.85,
            blend: BlendModeGpu::Add,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };
        params.layers[2] = LayerRenderInput {
            active: true,
            shader: StarterShader::AudioFft,
            opacity: 0.70,
            blend: BlendModeGpu::Screen,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };

        let has_hw_gpu = crate::probe_gpu_json()
            .as_deref()
            .is_some_and(|json| !json.contains(r#""device_type":"Cpu""#));

        let (bench_w, bench_h, iters) = if renderer.is_gpu_accelerated() {
            // Warmup target allocations + pipeline on real hardware GPU
            let _ = renderer.render_composite(&params, 256, 144);
            let _ = renderer.render_composite(&params, 512, 288);
            let _ = renderer.render_composite(&params, 768, 432);
            (768u32, 432u32, 20u32)
        } else {
            // Software CPU fallback (GPU-less CI VMs)
            (256u32, 144u32, 2u32)
        };

        let t0 = Instant::now();
        for i in 0..iters {
            params.time_sec += 0.016;
            params.beat_phase = (i as f32) * 0.05;
            let frame = renderer.render_composite(&params, bench_w, bench_h);
            assert_eq!(frame.bgra.len(), (bench_w * bench_h * 4) as usize);
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

        eprintln!(
            "[OffscreenStageRenderer] adapter='{}' backend='{}' gpu_accelerated={} {}x{}_avg_ms={:.3}",
            renderer.adapter_name(),
            renderer.backend_name(),
            renderer.is_gpu_accelerated(),
            bench_w,
            bench_h,
            avg_ms
        );

        if has_hw_gpu {
            assert!(
                renderer.is_gpu_accelerated(),
                "expected hardware GPU acceleration when probe_gpu_json() found a hardware adapter (got adapter='{}', backend='{}')",
                renderer.adapter_name(),
                renderer.backend_name()
            );
            assert!(
                avg_ms < 12.0,
                "expected 768x432 3-layer raymarched composite under 12.0ms on hardware GPU, got {:.3}ms",
                avg_ms
            );
        }
        });
    }

    #[test]
    fn png_media_uploads_to_gpu_texture_and_composites_with_blend_and_fx() {
        use crate::media::{MediaKind, LocalMediaPlayer};
        use image::RgbaImage;
        use std::fs;

        let dir = std::env::temp_dir().join("voidcast_gpu_png_composite");
        let _ = fs::create_dir_all(&dir);
        let png_path = dir.join("terracotta_test.png");

        // Bright orange-red RGBA (R=240, G=100, B=30, A=255)
        let mut img = RgbaImage::new(64, 64);
        for px in img.pixels_mut() {
            *px = image::Rgba([240, 100, 30, 255]);
        }
        img.save(&png_path).unwrap();

        let mut player = LocalMediaPlayer::open(&png_path).unwrap();
        assert_eq!(player.kind(), MediaKind::Image);
        let (tw, th, bgra) = player.poll_latest_frame().unwrap();

        with_renderer(|renderer| {
            renderer.upload_layer_texture(0, tw, th, &bgra);
            assert!(renderer.layer_use_texture(0));

            let mut params = StageCompositeParams::default();
            params.layers[0] = LayerRenderInput {
                active: true,
                opacity: 1.0,
                blend: BlendModeGpu::Alpha,
                bus: CrossfaderBusGpu::Thru,
                ..Default::default()
            };

            let frame = renderer.render_composite(&params, 256, 144);
            let center = ((72 * 256) + 128) * 4;
            let b = frame.bgra[center];
            let g = frame.bgra[center + 1];
            let r = frame.bgra[center + 2];
            assert!(
                r > g && g > b && r > 150,
                "expected ACES-tonemapped terracotta center pixel (R > G > B, R > 150), got BGRA=[{b},{g},{r},{}]",
                frame.bgra[center + 3]
            );

            // Verify chroma saturation FX works on real uploaded texture
            let mut mono_params = params;
            mono_params.fx.chroma_enabled = true;
            mono_params.fx.chroma_sat = 0.0;
            let mono = renderer.render_composite(&mono_params, 256, 144);
            assert_eq!(mono.bgra[center], mono.bgra[center + 1]);
            assert_eq!(mono.bgra[center + 1], mono.bgra[center + 2]);

            // Verify rotated layer texture has crisp black borders (no stretched edge streaks)
            let mut rot_params = params;
            rot_params.layers[0].scale = 0.45;
            rot_params.layers[0].rotation_rad = 0.4;
            let rot = renderer.render_composite(&rot_params, 256, 144);
            assert_eq!(&rot.bgra[0..4], &[0, 0, 0, 255]);

            renderer.clear_layer_texture(0);
            assert!(!renderer.layer_use_texture(0));
        });

        let _ = fs::remove_file(&png_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn animated_gif_uploads_multiple_frames_to_gpu_compositor() {
        use crate::media::LocalMediaPlayer;
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame, RgbaImage};
        use std::fs;
        use std::thread;
        use std::time::Duration;

        let dir = std::env::temp_dir().join("voidcast_gpu_gif_composite");
        let _ = fs::create_dir_all(&dir);
        let gif_path = dir.join("anim_bars.gif");

        {
            let f = fs::File::create(&gif_path).unwrap();
            let mut enc = GifEncoder::new(f);
            let mut f1 = RgbaImage::new(32, 32);
            for p in f1.pixels_mut() {
                *p = image::Rgba([255, 20, 20, 255]);
            }
            let mut f2 = RgbaImage::new(32, 32);
            for p in f2.pixels_mut() {
                *p = image::Rgba([20, 20, 255, 255]);
            }
            enc.encode_frame(Frame::from_parts(f1, 0, 0, Delay::from_numer_denom_ms(20, 1)))
                .unwrap();
            enc.encode_frame(Frame::from_parts(f2, 0, 0, Delay::from_numer_denom_ms(500, 1)))
                .unwrap();
        }

        let mut player = LocalMediaPlayer::open(&gif_path).unwrap();
        let (w1, h1, bgra1) = player.poll_latest_frame().unwrap();
        thread::sleep(Duration::from_millis(30));
        let (w2, h2, bgra2) = player.poll_latest_frame().unwrap();

        with_renderer(|renderer| {
            let mut params = StageCompositeParams::default();
            params.layers[1] = LayerRenderInput {
                active: true,
                opacity: 1.0,
                blend: BlendModeGpu::Alpha,
                ..Default::default()
            };

            renderer.upload_layer_texture(1, w1, h1, &bgra1);
            let out1 = renderer.render_composite(&params, 128, 72);
            renderer.upload_layer_texture(1, w2, h2, &bgra2);
            let out2 = renderer.render_composite(&params, 128, 72);

            let c = ((36 * 128) + 64) * 4;
            assert!(out1.bgra[c + 2] > out1.bgra[c]); // frame 1 red > blue
            assert!(out2.bgra[c] > out2.bgra[c + 2]); // frame 2 blue > red

            renderer.clear_layer_texture(1);
        });

        let _ = fs::remove_file(&gif_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn slice_warp_4corner_homography_and_edge_blend_gpu_and_cpu() {
        let warp = SliceWarpInput {
            enabled: true,
            // Skewed inset quad inside [0.2..0.8] x [0.15..0.85]
            corners: [[0.22, 0.16], [0.80, 0.24], [0.76, 0.84], [0.20, 0.80]],
            edge_blend: [0.20, 0.20, 0.0, 0.0],
            gamma: 2.2,
        };

        // Solid bright white-ish texture (200, 200, 200, 255) on layer 0
        let tex_w = 32u32;
        let tex_h = 32u32;
        let mut tex_bgra = vec![0u8; (tex_w * tex_h * 4) as usize];
        for px in tex_bgra.as_chunks_mut::<4>().0 {
            px[0] = 220;
            px[1] = 220;
            px[2] = 220;
            px[3] = 255;
        }

        let mut params = StageCompositeParams::default();
        params.layers[0] = LayerRenderInput {
            active: true,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            ..Default::default()
        };

        with_renderer(|renderer| {
            renderer.upload_layer_texture(0, tex_w, tex_h, &tex_bgra);
            let gpu_frame = renderer.render_composite_with_warp(&params, &warp, 256, 144);

            // Outer screen corners must be pure stage black (#000000)
            assert_eq!(&gpu_frame.bgra[0..4], &[0, 0, 0, 255]);
            let br_idx = ((143 * 256) + 255) * 4;
            assert_eq!(&gpu_frame.bgra[br_idx..br_idx + 4], &[0, 0, 0, 255]);

            // Center of quad (128, 72) must be bright (> 150)
            let center_idx = ((72 * 256) + 128) * 4;
            let center_luma = gpu_frame.bgra[center_idx];
            assert!(
                center_luma > 150,
                "expected bright center pixel inside warped quad, got {center_luma}"
            );

            // Pixel near left edge of warped quad (~x = 64 -> normalized 0.25, inside 20% left feather)
            // must be significantly attenuated compared to center_luma!
            let left_blend_idx = ((72 * 256) + 64) * 4;
            let left_luma = gpu_frame.bgra[left_blend_idx];
            assert!(
                left_luma > 0 && left_luma < center_luma / 2,
                "expected soft edge-blend attenuation near left quad edge (left={left_luma}, center={center_luma})"
            );

            renderer.clear_layer_texture(0);
        });

        // Verify CPU fallback parity for slice_warp + texture sampling
        let textures: LayerMedia = [
            Some((tex_w, tex_h, Arc::new(tex_bgra))),
            None,
            None,
            None,
        ];
        let cpu_frame = cpu_fallback::render_composite_full(
            &params,
            &warp,
            &textures,
            [true, false, false, false],
            256,
            144,
        );
        assert_eq!(&cpu_frame.bgra[0..4], &[0, 0, 0, 255]);
        let center_idx = ((72 * 256) + 128) * 4;
        let left_blend_idx = ((72 * 256) + 64) * 4;
        assert!(cpu_frame.bgra[center_idx] > 150);
        assert!(cpu_frame.bgra[left_blend_idx] > 0 && cpu_frame.bgra[left_blend_idx] < cpu_frame.bgra[center_idx] / 2);
    }
}
