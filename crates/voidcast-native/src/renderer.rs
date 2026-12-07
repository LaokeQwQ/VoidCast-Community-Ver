//! Real `wgpu 31.0.1` offscreen WGSL procedural generator and multi-layer stage compositor.
//!
//! Renders straight into `wgpu::TextureFormat::Bgra8Unorm` with cached `(width, height)` targets
//! and staging readback buffers so 64px-aligned widths (`256x144`, `512x288`, `768x432`) copy
//! directly into GPUI `RenderImage` with zero CPU channel swap and zero row padding.
//!
//! On headless systems without a hardware GPU adapter (such as GPU-less Linux CI),
//! `OffscreenStageRenderer` falls back cleanly to a matching CPU rasterizer.

use std::collections::HashMap;
use std::sync::mpsc;

use crate::{backend_name as wgpu_backend_name, block_on, device_type_priority};

const STAGE_COMPOSITOR_WGSL: &str = include_str!("../shaders/stage_compositor.wgsl");
const UNIFORM_BUFFER_SIZE: usize = 304;

/// Built-in procedural WGSL starter shaders (`0..=11`).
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
}

impl StarterShader {
    /// All 12 built-in procedural WGSL shaders in canonical index order (`0..=11`).
    pub const ALL: [StarterShader; 12] = [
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
    ];

    /// Converts a numeric shader id (`0..=11`) into a `StarterShader`, defaulting safely.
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
    pub playhead: f32,
    pub bypassed: bool,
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
            playhead: 0.0,
            bypassed: false,
        }
    }
}

/// Master post-processing FX chain parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxChainInput {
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
}

impl Default for FxChainInput {
    fn default() -> Self {
        Self {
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
            layers: [LayerRenderInput::default(); 4],
            fx: FxChainInput::default(),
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
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging_buffer: wgpu::Buffer,
    padded_bytes_per_row: u32,
    unpadded_bytes_per_row: u32,
}

struct GpuState {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    targets: HashMap<(u32, u32), TargetSlot>,
}

/// Persistent offscreen `wgpu 31.0.1` WGSL renderer with cached targets and CPU CI fallback.
pub struct OffscreenStageRenderer {
    gpu: Option<GpuState>,
    adapter_name: String,
    backend_name: String,
    gpu_accelerated: bool,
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
            Some((gpu, adapter_name, backend_name, gpu_accelerated)) => Self {
                gpu: Some(gpu),
                adapter_name,
                backend_name,
                gpu_accelerated,
            },
            None => Self {
                gpu: None,
                adapter_name: "CPU Software Fallback".to_owned(),
                backend_name: "Software".to_owned(),
                gpu_accelerated: false,
            },
        }
    }

    fn try_init_gpu() -> Option<(GpuState, String, String, bool)> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::PRIMARY;
        let instance = wgpu::Instance::new(desc);
        let adapters = block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));

        let best_from_enum = adapters.into_iter().min_by_key(|adapter| {
            let info = adapter.get_info();
            let backend_rank = match info.backend {
                wgpu::Backend::Dx12 => 0,
                wgpu::Backend::Vulkan => 1,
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
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: core::num::NonZeroU64::new(UNIFORM_BUFFER_SIZE as u64),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-compositor-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stage-compositor-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-compositor-uniforms"),
            size: UNIFORM_BUFFER_SIZE as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stage-compositor-bg"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let gpu_accelerated = info.device_type != wgpu::DeviceType::Cpu;
        let gpu_state = GpuState {
            device,
            queue,
            pipeline,
            uniform_buffer,
            bind_group,
            targets: HashMap::new(),
        };

        Some((
            gpu_state,
            info.name,
            wgpu_backend_name(info.backend).to_owned(),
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

    /// Returns `true` when backed by a non-CPU `wgpu` hardware adapter.
    pub fn is_gpu_accelerated(&self) -> bool {
        self.gpu_accelerated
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
        let mut params = StageCompositeParams {
            time_sec,
            beat_phase,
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
        self.render_composite(&params, width, height)
    }

    /// Renders the full 4-layer composite + transition + post-FX pass into a GPUI-ready BGRA8 frame.
    pub fn render_composite(
        &mut self,
        params: &StageCompositeParams,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        let w = width.max(1);
        let h = height.max(1);

        if let Some(gpu) = self.gpu.as_mut()
            && let Some(frame) = Self::render_gpu(gpu, params, w, h)
        {
            return frame;
        }

        cpu_fallback::render_composite(params, w, h)
    }

    fn render_gpu(
        gpu: &mut GpuState,
        params: &StageCompositeParams,
        width: u32,
        height: u32,
    ) -> Option<RenderedFrame> {
        let uniform_bytes = pack_uniforms(params, width, height);
        gpu.queue
            .write_buffer(&gpu.uniform_buffer, 0, &uniform_bytes);

        let slot = gpu.targets.entry((width, height)).or_insert_with(|| {
            let unpadded_bytes_per_row = width * 4;
            let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("voidcast-stage-target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let staging_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("voidcast-stage-readback"),
                size: (padded_bytes_per_row as u64) * (height as u64),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            TargetSlot {
                texture,
                view,
                staging_buffer,
                padded_bytes_per_row,
                unpadded_bytes_per_row,
            }
        });

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("voidcast-stage-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("voidcast-stage-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &slot.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &gpu.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &slot.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &slot.staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(slot.padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        gpu.queue.submit(core::iter::once(encoder.finish()));

        let slice = slot.staging_buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });

        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let map_res = rx.recv().ok()?;
        if map_res.is_err() {
            return None;
        }

        let Ok(mapped) = slice.get_mapped_range() else {
            slot.staging_buffer.unmap();
            return None;
        };
        let expected_len = (slot.unpadded_bytes_per_row as usize) * (height as usize);
        let mut bgra = Vec::with_capacity(expected_len);

        if slot.padded_bytes_per_row == slot.unpadded_bytes_per_row {
            // Fast path when width % 64 == 0: zero row padding, single contiguous slice copy.
            bgra.extend_from_slice(&mapped[..expected_len]);
        } else {
            let src_stride = slot.padded_bytes_per_row as usize;
            let dst_stride = slot.unpadded_bytes_per_row as usize;
            for row in 0..height as usize {
                let start = row * src_stride;
                bgra.extend_from_slice(&mapped[start..start + dst_stride]);
            }
        }

        drop(mapped);
        slot.staging_buffer.unmap();

        Some(RenderedFrame {
            width,
            height,
            bgra,
        })
    }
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

fn pack_uniforms(params: &StageCompositeParams, width: u32, height: u32) -> [u8; UNIFORM_BUFFER_SIZE] {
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
            if params.fx.chroma_enabled { 1.0 } else { 0.0 },
            params.fx.chroma_sat,
            if params.fx.rgb_shift_enabled { 1.0 } else { 0.0 },
            params.fx.rgb_shift_px,
        ],
    );
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            if params.fx.vignette_enabled { 1.0 } else { 0.0 },
            params.fx.vignette_radius,
            if params.fx.strobe_enabled { 1.0 } else { 0.0 },
            params.fx.strobe_rate,
        ],
    );
    push_vec4_f32(
        &mut out,
        &mut c,
        [
            params.fx.kaleidoscope_segments,
            if params.fx.mirror_x { 1.0 } else { 0.0 },
            params.fx.bloom_intensity,
            0.0,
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

    for layer in &params.layers {
        push_vec4_u32(
            &mut out,
            &mut c,
            [
                u32::from(layer.active),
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
                layer.playhead,
                if layer.bypassed { 1.0 } else { 0.0 },
                0.0,
            ],
        );
    }

    debug_assert_eq!(c, UNIFORM_BUFFER_SIZE);
    out
}

/// CPU software fallback matching the WGSL shaders & compositor for GPU-less headless CI.
pub(crate) mod cpu_fallback {
    use super::*;
    use core::f32::consts::{PI, TAU};

    const COL_VOID: [f32; 3] = [0.006, 0.007, 0.012];
    const COL_SLATE: [f32; 3] = [0.022, 0.028, 0.044];
    const COL_COBALT: [f32; 3] = [0.075, 0.420, 0.960];
    const COL_CYAN: [f32; 3] = [0.220, 0.741, 0.973];
    const COL_ICE_BLUE: [f32; 3] = [0.416, 0.608, 0.800];
    const COL_AMBER: [f32; 3] = [0.976, 0.451, 0.086];
    const COL_VIOLET: [f32; 3] = [0.480, 0.220, 0.960];
    const COL_WHITE: [f32; 3] = [0.973, 0.980, 0.988];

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
        let mut x = fract(px * 0.1031);
        let mut y = fract(py * 0.1031);
        let z = fract(px * 0.1031);
        let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
        x += d;
        y += d;
        fract((x + y) * x)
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

    fn fbm3(mut px: f32, mut py: f32) -> f32 {
        let mut val = 0.0;
        let mut amp = 0.5;
        for _ in 0..3 {
            val += amp * noise2(px, py);
            let nx = px * 1.6 - py * 1.2 + 1.7;
            let ny = px * 1.2 + py * 1.6 + 9.2;
            px = nx;
            py = ny;
            amp *= 0.5;
        }
        val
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
    }

    #[inline]
    fn to_centered(uv: [f32; 2], aspect: f32) -> [f32; 2] {
        [(uv[0] - 0.5) * aspect, uv[1] - 0.5]
    }

    fn shader_audio_fft(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let angle = p[1].atan2(if p[0].abs() < 1e-6 && p[1].abs() < 1e-6 { 1e-6 } else { p[0] });
        let px = px_scale(ctx.res_y);

        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let bass = (ctx.low + beat_env * 0.38).clamp(0.0, 1.6);
        let mids = ctx.mid.clamp(0.0, 1.6);
        let highs = ctx.high.clamp(0.0, 1.6);

        let mut col = COL_VOID;
        let horizon_band = (-(p[1] - 0.32).abs() * 18.0).exp() * 0.18;
        col = add3(col, scale3(COL_SLATE, horizon_band * (0.6 + 0.4 * (-p[0].abs() * 1.8).exp())));
        if p[1] > 0.32 {
            let floor_fade = (-(p[1] - 0.32) * 6.0).exp() * 0.16;
            col = add3(col, scale3(COL_COBALT, floor_fade * (0.2 + 0.15 * (p[0] * 24.0 + ctx.t).sin())));
        }

        let core_r = 0.115 + bass * 0.022;
        if r < core_r {
            let nr = r / core_r;
            let nz = (1.0 - nr * nr).max(0.0).sqrt();
            let fresnel = (1.0 - nz).max(0.0).powf(3.2);
            let ripple = 0.5 + 0.5 * (r * 95.0 - ctx.t * 6.0 + angle * 3.0).sin();
            col = mix3(scale3(COL_VOID, 1.4), COL_SLATE, nz * 0.5);
            col = add3(col, scale3(COL_CYAN, fresnel * (1.35 + beat_env * 0.8)));
            col = add3(col, scale3(COL_AMBER, (1.0 - nr).max(0.0).powf(2.0) * (0.28 + bass * 0.35) * ripple));
        }
        let core_rim = 1.0 - smoothstep(0.0, px * 2.2, (r - core_r).abs());
        col = add3(col, scale3(mix3(COL_CYAN, COL_WHITE, 0.65), core_rim * (1.2 + beat_env * 0.6)));

        let bars = 64.0;
        let spin_a = angle + ctx.t * 0.22;
        let norm_a = fract((spin_a + PI) / TAU);
        let sector = (norm_a * bars).floor();
        let local_a = fract(norm_a * bars) - 0.5;
        let bar_mask = 1.0 - smoothstep(0.16, 0.27, local_a.abs());

        let spec = 0.45
            + 0.30 * (sector * 0.9 + ctx.t * 4.2).sin()
            + 0.25 * (sector * 2.3 - ctx.t * 2.7).cos()
            + 0.18 * (sector * 4.7 + ctx.t * 6.1).sin();
        let amp = (0.075 + 0.185 * spec.clamp(0.05, 1.15)) * (0.62 + mids * 0.55 + highs * 0.32);

        let inner_edge = core_r + 0.028;
        let outer_edge = inner_edge + amp;
        let radial_seg = smoothstep(0.12, 0.32, (fract((r - inner_edge) * 65.0) - 0.5).abs());
        let bar_body = smoothstep(inner_edge - px, inner_edge + px, r)
            * (1.0 - smoothstep(outer_edge - px, outer_edge + px, r))
            * bar_mask
            * (0.72 + 0.28 * radial_seg);

        let grad = ((r - inner_edge) / amp.max(0.001)).clamp(0.0, 1.0);
        let bar_col = mix3(COL_COBALT, COL_CYAN, smoothstep(0.0, 0.7, grad));
        let bar_hot = mix3(bar_col, COL_WHITE, smoothstep(0.75, 1.0, grad));
        col = add3(col, scale3(bar_hot, bar_body * 1.45));

        let halo = (-(r - (inner_edge + amp * 0.65)).abs() * 22.0).exp() * bar_mask * 0.22;
        col = add3(col, scale3(COL_COBALT, halo));

        let peak_r = outer_edge + 0.022 + 0.015 * beat_env;
        let peak_tick = (1.0 - smoothstep(0.0, px * 1.8, (r - peak_r).abs())) * bar_mask;
        col = add3(col, scale3(mix3(COL_AMBER, COL_WHITE, 0.45), peak_tick * (1.1 + highs * 0.6)));

        let arc_a = smoothstep(0.0, 0.3, (angle * 4.0 - ctx.t * 0.8).sin());
        let ring1 = (1.0 - smoothstep(0.0, px * 1.4, (r - 0.39).abs())) * (0.28 + 0.72 * arc_a);
        let ring2 = 1.0 - smoothstep(0.0, px * 1.2, (r - 0.445).abs());
        col = add3(col, scale3(COL_ICE_BLUE, ring1 * 0.55));
        col = add3(col, scale3(COL_AMBER, ring2 * (0.25 + beat_env * 0.45)));

        let vig = 1.0 - smoothstep(0.55, 1.1, r) * 0.55;
        max3_zero(scale3(col, vig))
    }

    fn laser_ray(
        p: [f32; 2],
        apex: [f32; 2],
        dir_angle: f32,
        spread_rate: f32,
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
        let cone_w = 0.004 + along * spread_rate;
        let core = (-across / 0.0032).exp() * (-along * 0.42).exp();
        let vol = (-across / cone_w).exp() * (-along * 0.55).exp() * (0.30 + 0.70 * haze);
        [core * intensity, vol * intensity]
    }

    fn shader_prism_beams(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);
        let px = px_scale(ctx.res_y);

        let haze = fbm3(p[0] * 3.8 + ctx.t * 0.28, p[1] * 3.8 - ctx.t * 0.16);
        let mut col = add3(
            COL_VOID,
            scale3(COL_SLATE, haze * 0.22 * smoothstep(-0.45, 0.45, p[1])),
        );

        if p[1] < -0.415 {
            let truss_bar = 1.0 - smoothstep(0.0, px * 2.0, (p[1] + 0.435).abs());
            let truss_diag = 1.0 - smoothstep(0.0, px * 1.8, (fract(p[0] * 10.0) - 0.5).abs() * 0.08);
            col = add3(col, scale3(COL_SLATE, (0.4 + 0.6 * truss_bar.max(truss_diag)) * 0.45));
        }

        let s1 = core::f32::consts::FRAC_PI_2 + 0.46 * (ctx.t * 0.75).sin();
        let s2 = core::f32::consts::FRAC_PI_2 - 0.46 * (ctx.t * 0.75 + 0.35).sin();
        let s3 = core::f32::consts::FRAC_PI_2 + 0.28 * (ctx.t * 1.10).cos();

        let r0 = laser_ray(p, [-0.56, -0.44], s1 - 0.22, 0.055, 1.05 + ctx.low * 0.3, haze);
        let r1 = laser_ray(p, [-0.28, -0.44], s1 + 0.08, 0.042, 1.15, haze);
        let r2 = laser_ray(p, [0.0, -0.44], s3, 0.048, 1.25 + beat_env * 0.55, haze);
        let r3 = laser_ray(p, [0.28, -0.44], s2 - 0.08, 0.042, 1.15, haze);
        let r4 = laser_ray(p, [0.56, -0.44], s2 + 0.22, 0.055, 1.05 + ctx.mid * 0.3, haze);
        let r5 = laser_ray(p, [-0.78, -0.26], 0.42 + 0.16 * (ctx.t * 1.3).sin(), 0.025, 0.95 + ctx.high * 0.4, haze);
        let r6 = laser_ray(p, [0.78, -0.26], PI - 0.42 - 0.16 * (ctx.t * 1.3).sin(), 0.025, 0.95 + ctx.high * 0.4, haze);

        col = add3(col, scale3(COL_CYAN, (r0[1] + r2[1] + r4[1]) * 0.72));
        col = add3(col, scale3(COL_COBALT, (r1[1] + r3[1]) * 0.85));
        col = add3(col, scale3(COL_AMBER, (r5[1] + r6[1]) * 0.65));
        col = add3(col, scale3(COL_WHITE, (r0[0] + r1[0] + r2[0] + r3[0] + r4[0] + r5[0] + r6[0]) * 0.95));

        let mut flare = 0.0f32;
        for ex in [-0.56f32, -0.28, 0.0, 0.28, 0.56] {
            let epx = p[0] - ex;
            let epy = p[1] + 0.44;
            let d_e = epx.hypot(epy);
            let star = (-epy.abs() * 260.0).exp() * (-epx.abs() * 35.0).exp() * 0.9;
            flare += (-d_e * 55.0).exp() * 1.15 + star;
        }
        col = add3(col, scale3(mix3(COL_CYAN, COL_WHITE, 0.6), flare * (0.65 + 0.35 * beat_env)));

        let floor_line = (-(p[1] - 0.38).abs() * 38.0).exp() * (0.25 + 0.45 * haze);
        col = add3(col, scale3(mix3(COL_COBALT, COL_AMBER, 0.5 + 0.5 * (p[0] * 4.0 + ctx.t).sin()), floor_line));
        max3_zero(col)
    }

    fn data_wave_trace(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 2] {
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(3.0);
        let band = (uv[1] * 42.0).floor();
        let rnd = hash21(band, (ctx.t * 10.0).floor());
        let disp = if rnd > 0.88 { (rnd - 0.5) * 0.075 * (0.4 + beat_env) } else { 0.0 };
        let x = uv[0] + disp;
        let y = uv[1] - 0.5;

        let w_main = 0.14 * (x * 11.0 + ctx.t * 3.1 + (x * 4.0 - ctx.t * 1.8).sin() * 1.3).sin() * (0.65 + ctx.low * 0.65);
        let w_sub1 = 0.09 * (x * 23.0 - ctx.t * 4.6 + (x * 9.0 + ctx.t * 2.2).cos() * 0.9).sin() * (0.55 + ctx.mid * 0.6);
        let w_sub2 = 0.05 * (x * 37.0 + ctx.t * 5.8).cos();

        let d1 = (y - w_main).abs();
        let d2 = (y - (w_main * 0.5 + w_sub1)).abs();
        let d3 = (y + w_sub1 * 0.7 - w_sub2).abs();

        let sharp = (-d1 * 135.0).exp() * 1.45 + (-d2 * 165.0).exp() * 0.95 + (-d3 * 190.0).exp() * 0.70;
        let glow = (-d1 * 28.0).exp() * 0.25 + (-d2 * 36.0).exp() * 0.15;
        [sharp, glow]
    }

    fn shader_glitch_wave(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);
        let disp = 0.0035 + 0.0075 * ctx.high + 0.004 * beat_env;

        let r_t = data_wave_trace([uv[0] + disp, uv[1]], ctx);
        let g_t = data_wave_trace(uv, ctx);
        let b_t = data_wave_trace([uv[0] - disp, uv[1]], ctx);

        let mut col = COL_VOID;
        col = add3(col, scale3(COL_AMBER, r_t[0] * 0.55));
        col = add3(col, scale3(COL_CYAN, g_t[0] * 0.95));
        col = add3(col, scale3(COL_VIOLET, b_t[0] * 0.70));
        col = add3(col, scale3(COL_WHITE, g_t[0].max(0.0).powf(1.6) * 0.75));
        col = add3(col, scale3(COL_COBALT, (r_t[1] + g_t[1] + b_t[1]) * 0.35));

        let px = px_scale(ctx.res_y);
        let baseline = 1.0 - smoothstep(0.0, px * 1.1, (uv[1] - 0.5).abs());
        let ticks = (1.0 - smoothstep(0.0, px * 1.2, (fract(uv[0] * 32.0) - 0.5).abs() * 0.03))
            * if (uv[1] - 0.5).abs() <= 0.015 { 1.0 } else { 0.0 };
        col = add3(col, scale3(COL_ICE_BLUE, baseline * 0.20 + ticks * 0.35));

        let scan = 0.90 + 0.10 * (uv[1] * ctx.res_y * PI).sin();
        max3_zero(scale3(col, scan))
    }

    fn shader_pulse_scan(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let angle = p[1].atan2(if p[0].abs() < 1e-6 && p[1].abs() < 1e-6 { 1e-6 } else { p[0] });
        let px = px_scale(ctx.res_y);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);

        let mut col = COL_VOID;
        for (i, &rad) in [0.09f32, 0.18, 0.27, 0.36, 0.45].iter().enumerate() {
            let line_w = if i == 2 || i == 4 { px * 1.6 } else { px * 1.1 };
            let ring = 1.0 - smoothstep(0.0, line_w, (r - rad).abs());
            col = add3(col, scale3(COL_ICE_BLUE, ring * if i == 2 || i == 4 { 0.52 } else { 0.28 }));
        }

        let arc1_mask = if ((angle + ctx.t * 0.65) * 3.0).sin() >= 0.15 { 1.0 } else { 0.0 };
        let arc2_mask = if ((angle - ctx.t * 0.45) * 4.0).cos() >= 0.25 { 1.0 } else { 0.0 };
        let arc1 = (1.0 - smoothstep(0.0, px * 2.2, (r - 0.225).abs())) * arc1_mask;
        let arc2 = (1.0 - smoothstep(0.0, px * 1.8, (r - 0.315).abs())) * arc2_mask;
        col = add3(col, scale3(COL_CYAN, arc1 * (0.75 + ctx.mid * 0.4)));
        col = add3(col, scale3(COL_COBALT, arc2 * 0.65));

        let tick_phase = fract(((angle + PI) / TAU) * 60.0) - 0.5;
        let major_phase = fract(((angle + PI) / TAU) * 12.0) - 0.5;
        let is_tick = 1.0 - smoothstep(0.05, 0.14, tick_phase.abs());
        let is_major = 1.0 - smoothstep(0.02, 0.06, major_phase.abs());
        let tick_band = smoothstep(0.395, 0.40, r)
            * (1.0 - smoothstep(0.415 + 0.015 * is_major, 0.42 + 0.015 * is_major, r));
        col = add3(col, scale3(COL_ICE_BLUE, is_tick * tick_band * (0.35 + 0.45 * is_major)));

        let ch_mask = smoothstep(0.04, 0.06, r) * (1.0 - smoothstep(0.45, 0.47, r));
        let ch_x = (1.0 - smoothstep(0.0, px, p[0].abs())) * ch_mask;
        let ch_y = (1.0 - smoothstep(0.0, px, p[1].abs())) * ch_mask;
        col = add3(col, scale3(COL_ICE_BLUE, (ch_x + ch_y) * 0.25));

        let sweep = fract(ctx.t * 0.42) * TAU - PI;
        let delta = fract((sweep - angle) / TAU);
        let inside = 1.0 - smoothstep(0.445, 0.455, r);
        let trail = (1.0 - delta).max(0.0).powf(7.0) * inside;
        let leading = (-delta * 140.0).exp() * inside;
        col = add3(col, scale3(COL_COBALT, trail * (0.65 + ctx.mid * 0.45)));
        col = add3(col, scale3(COL_WHITE, leading * 1.25));

        let shock_r = fract(ctx.beat) * 0.46;
        let shock_fade = (1.0 - fract(ctx.beat)).max(0.0).powf(1.4);
        let shock = (1.0 - smoothstep(0.0, px * 2.4, (r - shock_r).abs())) * shock_fade;
        col = add3(col, scale3(COL_AMBER, shock * (1.2 + ctx.low * 0.6)));

        for [tx, ty] in [[0.21f32, -0.13], [-0.26, 0.16], [0.08, 0.28]] {
            let td = (p[0] - tx).hypot(p[1] - ty);
            let t_ang = ty.atan2(tx);
            let t_delta = fract((sweep - t_ang) / TAU);
            let t_lit = 0.25 + 0.95 * (1.0 - t_delta).max(0.0).powf(4.0);
            let dot_c = (-td * 110.0).exp() * 1.2;
            let ring_t = (1.0 - smoothstep(0.0, px * 1.2, (td - 0.024).abs())) * 0.85;
            col = add3(col, scale3(COL_AMBER, (dot_c + ring_t) * t_lit * (0.8 + ctx.high * 0.4)));
        }

        col = add3(col, scale3(COL_WHITE, (-r * 95.0).exp() * (0.9 + beat_env * 0.5)));
        max3_zero(col)
    }

    fn shader_test_bars(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let px = px_scale(ctx.res_y);
        let bar_idx = ((uv[0] * 7.0).floor() as i32).clamp(0, 6);
        let top_bar = match bar_idx {
            0 => [0.78, 0.78, 0.78],
            1 => [0.78, 0.78, 0.0],
            2 => [0.0, 0.78, 0.78],
            3 => [0.0, 0.78, 0.0],
            4 => [0.78, 0.0, 0.78],
            5 => [0.78, 0.0, 0.0],
            _ => [0.0, 0.0, 0.78],
        };
        let mid_bar = match bar_idx {
            0 => [0.0, 0.0, 0.78],
            2 => [0.78, 0.0, 0.78],
            4 => [0.0, 0.78, 0.78],
            6 => [0.78, 0.78, 0.78],
            _ => [0.06, 0.06, 0.06],
        };

        let mut col = if uv[1] < 0.67 {
            top_bar
        } else if uv[1] < 0.75 {
            mid_bar
        } else if uv[0] < 0.20 {
            [0.03, 0.14, 0.30]
        } else if uv[0] < 0.42 {
            [1.25, 1.25, 1.25]
        } else if uv[0] < 0.76 {
            let ramp = ((uv[0] - 0.42) / 0.34) * 1.1;
            [ramp, ramp, ramp]
        } else {
            let sub = (uv[0] - 0.76) / 0.24;
            if sub < 0.33 {
                [0.01, 0.01, 0.01]
            } else if sub < 0.66 {
                [0.045, 0.045, 0.045]
            } else {
                [0.11, 0.11, 0.11]
            }
        };

        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let circle_outer = 1.0 - smoothstep(0.0, px * 1.8, (r - 0.32).abs());
        let circle_inner = 1.0 - smoothstep(0.0, px * 1.3, (r - 0.16).abs());
        let cross_h = (1.0 - smoothstep(0.0, px * 1.2, p[1].abs())) * if p[0].abs() <= 0.42 { 1.0 } else { 0.0 };
        let cross_v = (1.0 - smoothstep(0.0, px * 1.2, p[0].abs())) * if p[1].abs() <= 0.42 { 1.0 } else { 0.0 };
        let safe_90 = ((uv[0] - 0.5).abs() - 0.45).max((uv[1] - 0.5).abs() - 0.45);
        let box_90 = 1.0 - smoothstep(0.0, px * 1.2, safe_90.abs());
        let overlay = (circle_outer + circle_inner * 0.7 + cross_h + cross_v + box_90 * 0.6).clamp(0.0, 1.0);
        col = mix3(col, scale3(COL_WHITE, 1.2), overlay * 0.88);

        let pulse = 0.5 + 0.5 * (ctx.t * 5.0).sin();
        let dot_mask = 1.0 - smoothstep(0.012, 0.020, r);
        max3_zero(mix3(col, mix3(scale3(COL_AMBER, 1.3), scale3(COL_WHITE, 1.3), pulse), dot_mask))
    }

    fn shader_stage_grid(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let horizon = 0.42;
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let px = px_scale(ctx.res_y);

        if uv[1] <= horizon {
            let sky_dist = (horizon - uv[1]).max(0.0);
            let mut sky = COL_VOID;
            let pillar_x = (fract(p[0] * 2.5 + 0.5) - 0.5).abs();
            let pillar_col = (-pillar_x * 28.0).exp() * (-sky_dist * 4.5).exp() * (0.25 + 0.35 * ctx.mid);
            let pillar_edge = (1.0 - smoothstep(0.0, px * 4.0, pillar_x * 0.4)) * (-sky_dist * 6.0).exp() * 0.25;
            sky = add3(sky, scale3(COL_COBALT, pillar_col));
            sky = add3(sky, scale3(COL_ICE_BLUE, pillar_edge));
            let h_line = (-sky_dist * 140.0).exp() * (0.75 + ctx.low * 0.45);
            sky = add3(sky, scale3(mix3(COL_CYAN, COL_WHITE, 0.45), h_line));
            return max3_zero(sky);
        }

        let depth = (uv[1] - horizon).max(0.005);
        let gx = (p[0] / depth) * 0.55;
        let gz = (0.36 / depth) + ctx.t * 1.45;

        let fx_maj = (fract(gx) - 0.5).abs();
        let fz_maj = (fract(gz) - 0.5).abs();
        let fx_min = (fract(gx * 4.0) - 0.5).abs();
        let fz_min = (fract(gz * 4.0) - 0.5).abs();

        let aa = 0.018 + 0.022 * (1.0 - smoothstep(0.0, 0.25, depth));
        let maj_grid = (1.0 - smoothstep(0.012, 0.012 + aa, fx_maj)).max(1.0 - smoothstep(0.014, 0.014 + aa, fz_maj));
        let min_grid = (1.0 - smoothstep(0.015, 0.045, fx_min)).max(1.0 - smoothstep(0.015, 0.045, fz_min));
        let fog = smoothstep(0.005, 0.22, depth);

        let mut col = COL_VOID;
        col = add3(col, scale3(COL_SLATE, min_grid * fog * 0.65));
        let wire_col = mix3(COL_ICE_BLUE, COL_CYAN, (0.35 + ctx.mid * 0.45).clamp(0.0, 1.0));
        col = add3(col, scale3(wire_col, maj_grid * fog * (0.85 + 0.35 * beat_env)));
        let wave_z = (-(fract(gz * 0.16 - ctx.beat * 0.5) - 0.5).abs() * 18.0).exp();
        col = add3(col, scale3(COL_AMBER, maj_grid * wave_z * fog * (0.75 + ctx.low * 0.5)));
        col = add3(col, scale3(COL_WHITE, (-fx_maj.hypot(fz_maj) * 22.0).exp() * fog * (0.35 + ctx.high * 0.55 + beat_env * 0.4)));
        col = add3(col, scale3(COL_CYAN, (-depth * 110.0).exp() * 0.65));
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

    fn map_monolith(q_in: [f32; 3], t: f32, beat_env: f32, low: f32) -> [f32; 2] {
        let qy_shift = q_in[1] - (t * 0.85).sin() * 0.06;
        let [qx, qz] = rot2([q_in[0], q_in[2]], t * 0.28);
        let [rx, ry] = rot2([qx, qy_shift], 0.12 * (t * 0.5).sin());
        let q = [rx, ry, qz];

        let d_body = sd_box3(q, [0.36, 0.72, 0.18]) - 0.025;
        let d_slot = sd_box3([q[0], q[1] - 0.08, q[2]], [0.13, 0.36, 0.30]);
        let d_main = d_body.max(-d_slot);

        let [s1x, s1z] = rot2([q_in[0] - 0.68 * (t * 0.6).cos(), q_in[2] - 0.68 * (t * 0.6).sin()], -t * 0.9);
        let d_s1 = sd_box3([s1x, q_in[1] - 0.18 * (t * 1.1).sin(), s1z], [0.09, 0.24, 0.07]) - 0.012;
        let d_total = d_main.min(d_s1);

        let seam_a = (q[1].abs() - (0.28 + 0.05 * low)).abs();
        let seam_b = (q[0] + q[1] * 0.45).abs();
        let fissure = (1.0 - smoothstep(0.008, 0.024, seam_a))
            + (1.0 - smoothstep(0.006, 0.020, seam_b)) * if d_main.abs() <= 0.04 { 1.0 } else { 0.0 };
        [d_total, (fissure * (0.7 + 0.55 * beat_env)).clamp(0.0, 1.5)]
    }

    fn shader_obsidian_monolith(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.4);
        let ro = [0.0f32, 0.14, -2.95];
        let r_len = (p[0] * p[0] + (-p[1] - 0.04) * (-p[1] - 0.04) + 1.65 * 1.65).sqrt();
        let rd = [p[0] / r_len, (-p[1] - 0.04) / r_len, 1.65 / r_len];

        let mut col = add3(COL_VOID, scale3(COL_COBALT, (-p[0].hypot(p[1]) * 3.8).exp() * (0.14 + 0.08 * ctx.mid)));
        let t_floor = if rd[1] < -0.001 {
            let tf = (-0.92 - ro[1]) / rd[1];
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
            let res = map_monolith(pos, ctx.t, beat_env, ctx.low);
            min_d = min_d.min(res[0]);
            if res[0] < 0.004 {
                hit = true;
                hit_glow = res[1];
                break;
            }
            t_ray += res[0] * 0.95;
        }

        if hit {
            let hp = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let e = 0.004;
            let dx = map_monolith([hp[0] + e, hp[1], hp[2]], ctx.t, beat_env, ctx.low)[0]
                - map_monolith([hp[0] - e, hp[1], hp[2]], ctx.t, beat_env, ctx.low)[0];
            let dy = map_monolith([hp[0], hp[1] + e, hp[2]], ctx.t, beat_env, ctx.low)[0]
                - map_monolith([hp[0], hp[1] - e, hp[2]], ctx.t, beat_env, ctx.low)[0];
            let dz = map_monolith([hp[0], hp[1], hp[2] + e], ctx.t, beat_env, ctx.low)[0]
                - map_monolith([hp[0], hp[1], hp[2] - e], ctx.t, beat_env, ctx.low)[0];
            let nl = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-5);
            let n = [dx / nl, dy / nl, dz / nl];
            let ndotv = (-n[0] * rd[0] - n[1] * rd[1] - n[2] * rd[2]).max(0.0);
            let fresnel = (1.0 - ndotv).max(0.0).powf(3.4);
            let mut surf = add3(scale3(COL_VOID, 1.8), scale3(COL_SLATE, (n[1] * 0.5 + 0.5) * 0.55));
            surf = add3(surf, scale3(COL_CYAN, fresnel * 1.35 * (-n[0] + 0.5).max(0.0)));
            surf = add3(surf, scale3(COL_AMBER, fresnel * 0.95 * (n[0] + 0.4).max(0.0)));
            let fissure_col = if hp[0] * hp[1] >= 0.0 { COL_CYAN } else { COL_AMBER };
            col = add3(surf, scale3(fissure_col, hit_glow * (1.35 + ctx.high * 0.55)));
        } else {
            if t_floor < 18.0 {
                let fx = ro[0] + rd[0] * t_floor;
                let fz = ro[2] + rd[2] * t_floor;
                let fog = (-t_floor * 0.24).exp();
                let aura = (-(fx.hypot(fz)) * 1.35).exp();
                col = add3(col, scale3(mix3(COL_CYAN, COL_AMBER, 0.4 + 0.4 * (ctx.t + fx).sin()), aura * fog * (0.45 + beat_env * 0.35)));
            }
            col = add3(col, scale3(COL_CYAN, (-min_d * 26.0).exp() * (0.28 + beat_env * 0.22)));
        }
        max3_zero(col)
    }

    fn liquid_height(px: f32, py: f32, t: f32, low: f32) -> f32 {
        let qx = fbm3(px * 2.1 + t * 0.16, py * 2.1 - t * 0.12);
        let qy = fbm3(px * 2.1 + 5.2 - t * 0.14, py * 2.1 + 1.3 + t * 0.19);
        let rx = fbm3(px * 2.4 + 1.65 * qx + 1.7 + t * 0.20, py * 2.4 + 1.65 * qy + 9.2 + t * 0.20);
        let ry = fbm3(px * 2.4 + 1.65 * qx + 8.3 - t * 0.17, py * 2.4 + 1.65 * qy + 2.8 - t * 0.17);
        fbm3(px * 2.5 + (1.45 + low * 0.35) * rx, py * 2.5 + (1.45 + low * 0.35) * ry)
    }

    fn shader_liquid_chrome(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.2);
        let eps = 0.008;
        let h0 = liquid_height(p[0], p[1], ctx.t, ctx.low);
        let hx = liquid_height(p[0] + eps, p[1], ctx.t, ctx.low);
        let hy = liquid_height(p[0], p[1] + eps, ctx.t, ctx.low);
        let gx = (h0 - hx) / eps;
        let gy = (h0 - hy) / eps;
        let nx = gx * 0.26;
        let ny = -gy * 0.26;
        let nl = (nx * nx + ny * ny + 1.0).sqrt();
        let n = [nx / nl, ny / nl, 1.0 / nl];
        let ndotv = n[2].max(0.0);
        let fresnel = (1.0 - ndotv).max(0.0).powf(2.8);

        let band1 = smoothstep(0.55, 0.92, (n[1] * 6.5 + n[0] * 2.4 + ctx.t * 0.4).sin());
        let band2 = smoothstep(0.68, 0.96, (n[0] * 7.2 - n[1] * 3.1).cos());
        let ridge_spec = (gx.hypot(gy) * 0.22).clamp(0.0, 1.0).powf(2.0);
        let irid_p = ndotv * 1.35 + h0 * 1.4 + ctx.t * 0.12;
        let irid = [
            0.5 + 0.5 * (TAU * irid_p).cos(),
            0.5 + 0.5 * (TAU * (irid_p + 0.33)).cos(),
            0.5 + 0.5 * (TAU * (irid_p + 0.67)).cos(),
        ];

        let mut col = scale3(COL_VOID, 1.5);
        col = add3(col, scale3(mix3(COL_SLATE, COL_COBALT, 0.45), band1 * 0.85));
        col = add3(col, scale3(mix3(COL_CYAN, COL_WHITE, 0.55), band2 * (0.95 + ctx.high * 0.45)));
        col = add3(col, scale3(irid, fresnel * (0.85 + ctx.mid * 0.45)));
        col = add3(col, scale3(mix3(COL_AMBER, COL_WHITE, 0.5), ridge_spec * (0.45 + beat_env * 0.45)));
        max3_zero(scale3(col, 1.0 - smoothstep(0.5, 1.08, p[0].hypot(p[1])) * 0.45))
    }

    fn shader_hyper_tunnel(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.5);
        let cam_sway = [0.09 * (ctx.t * 0.7).sin(), 0.07 * (ctx.t * 0.55).cos()];
        let ro = [cam_sway[0], cam_sway[1], ctx.t * 2.6];
        let [rx, ry] = rot2([p[0], -p[1]], 0.18 * (ctx.t * 0.4).sin());
        let rl = (rx * rx + ry * ry + 1.25 * 1.25).sqrt();
        let rd = [rx / rl, ry / rl, 1.25 / rl];

        let mut t_ray = 0.2f32;
        let mut col = COL_VOID;
        let mut min_rib = 10.0f32;

        for _ in 0..24 {
            let px = ro[0] + rd[0] * t_ray;
            let py = ro[1] + rd[1] * t_ray;
            let pz = ro[2] + rd[2] * t_ray;
            let twist = rot2([px - cam_sway[0] * 0.6, py - cam_sway[1] * 0.6], pz * 0.14 + 0.3 * (ctx.t * 0.35).sin());
            let ax = twist[0].abs();
            let ay = twist[1].abs();
            let oct_r = ax.max(ay).max(0.707_106_77 * (ax + ay));
            let z_cell = fract(pz * 0.65) - 0.5;
            let rib_indent = 0.10 * (-z_cell.abs() * 14.0).exp();
            let d_wall = (0.92 - rib_indent - 0.04 * ctx.low * (pz * 1.5).sin()) - oct_r;
            min_rib = min_rib.min(d_wall.abs() + z_cell.abs() * 0.35);

            if d_wall < 0.01 || t_ray > 12.0 {
                let z_fog = (-t_ray * 0.22).exp();
                let led = (-z_cell.abs() * 28.0).exp();
                let chase = (-(fract(pz * 0.18 - ctx.beat * 0.5) - 0.5).abs() * 16.0).exp();
                let mut wall = add3(COL_VOID, scale3(COL_SLATE, 0.55));
                wall = add3(wall, scale3(COL_CYAN, led * (1.25 + ctx.mid * 0.55)));
                wall = add3(wall, scale3(COL_AMBER, chase * (1.1 + beat_env * 0.7)));
                wall = add3(wall, scale3(COL_WHITE, led.powf(3.0) * 0.85));
                col = scale3(wall, z_fog);
                break;
            }
            t_ray += (d_wall * 0.75).max(0.045);
        }
        col = add3(col, scale3(COL_COBALT, (-p[0].hypot(p[1]) * 6.5).exp() * (0.35 + beat_env * 0.3)));
        col = add3(col, scale3(COL_CYAN, (-min_rib * 18.0).exp() * 0.25));
        max3_zero(col)
    }

    fn shader_laser_lattice(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.3);
        let rl = (p[0] * p[0] + p[1] * p[1] + 1.45 * 1.45).sqrt();
        let rd = [p[0] / rl, -p[1] / rl, 1.45 / rl];

        let mut col = COL_VOID;
        for i in 0u32..6 {
            let fi = i as f32;
            let z_plane = 1.15 + fi * 0.42;
            let hx = (rd[0] / rd[2]) * z_plane;
            let hy = (rd[1] / rd[2]) * z_plane;
            let spin = ctx.t * (0.28 + 0.05 * fi) * if i & 1 == 0 { 1.0 } else { -1.0 };
            let rp = rot2([hx, hy], spin);
            let scale = 2.2 + 0.25 * ctx.low;
            let gx = (fract(rp[0] * scale) - 0.5).abs();
            let gy = (fract(rp[1] * scale) - 0.5).abs();
            let gd = (fract((rp[0] + rp[1]) * scale * 0.707_106_77) - 0.5).abs();
            let beam_o = (-gx.min(gy) * (85.0 - 10.0 * fi)).exp() * (0.95 + ctx.mid * 0.45);
            let beam_d = (-gd * 95.0).exp() * (0.65 + ctx.high * 0.45);
            let node = (-gx.hypot(gy) * 22.0).exp() * (0.7 + beat_env * 0.6);
            let atten = (-fi * 0.26).exp() * smoothstep(2.4, 0.3, hx.hypot(hy));
            col = add3(col, scale3(mix3(COL_CYAN, COL_VIOLET, fi / 5.0), beam_o * atten * 0.75));
            col = add3(col, scale3(COL_AMBER, beam_d * atten * 0.42));
            col = add3(col, scale3(COL_WHITE, node * atten * 0.85));
        }
        max3_zero(scale3(col, 1.0 - smoothstep(0.45, 1.05, p[0].hypot(p[1])) * 0.55))
    }

    fn caustic_pattern(p_in: [f32; 2], t: f32, low: f32) -> f32 {
        let mut px = p_in[0] * 3.4 + 0.7;
        let mut py = p_in[1] * 3.4 - 0.5;
        let mut acc = 0.0f32;
        for i in 0..4 {
            let fi = i as f32;
            let ti = t * (0.65 - 0.12 * fi);
            let nx = px + ((ti - py * 1.35).cos() + (ti * 0.8 + px * 1.15).sin()) * (0.58 + 0.08 * low);
            let ny = py + ((ti - px * 1.35).sin() + (ti * 0.8 - py * 1.15).cos()) * (0.58 + 0.08 * low);
            px = nx;
            py = ny;
            let s = (px + ti * 0.5).sin() + (py - ti * 0.45).cos();
            let ridge = 1.0 / (1.0 + (s * s) * 28.0);
            acc += ridge * ridge;
        }
        (acc * 0.62).clamp(0.0, 2.2)
    }

    fn shader_caustic_glass(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let r = p[0].hypot(p[1]);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.2);
        let len = (p[0] + 0.002).hypot(p[1] - 0.001).max(1e-4);
        let dx = (p[0] + 0.002) / len;
        let dy = (p[1] - 0.001) / len;
        let disp = (0.018 + 0.016 * ctx.high + 0.010 * beat_env) * (0.45 + r);

        let c_r = caustic_pattern([p[0] + dx * disp, p[1] + dy * disp], ctx.t, ctx.low);
        let c_g = caustic_pattern(p, ctx.t + 0.03, ctx.low);
        let c_b = caustic_pattern([p[0] - dx * disp, p[1] - dy * disp], ctx.t + 0.06, ctx.low);

        let mut col = add3(COL_VOID, scale3(COL_SLATE, 0.45 * (1.0 - smoothstep(0.0, 0.95, r))));
        col = add3(col, scale3(COL_COBALT, (0.14 + c_g * 0.22) * (1.0 - smoothstep(0.1, 1.05, r))));
        col = add3(col, scale3(COL_AMBER, c_r * (0.85 + beat_env * 0.25)));
        col = add3(col, scale3(COL_CYAN, c_g * (1.10 + ctx.mid * 0.35)));
        col = add3(col, scale3(COL_COBALT, c_b * 1.15));
        col = add3(col, scale3(COL_VIOLET, (c_b - c_r).max(0.0) * 0.85));
        col = add3(col, scale3(COL_WHITE, c_g.max(0.0).powf(1.65) * 0.78));
        max3_zero(scale3(col, 1.0 - smoothstep(0.62, 1.18, r) * 0.42))
    }

    fn map_ribbon(q_in: [f32; 3], t: f32, low: f32, mid: f32) -> f32 {
        let [qx, qz] = rot2([q_in[0], q_in[2]], t * 0.42);
        let qy = q_in[1];
        let ang = qz.atan2(if qx.abs() < 1e-6 && qz.abs() < 1e-6 { 1e-6 } else { qx });
        let major_r = 0.64 + 0.07 * (ang * 2.0 + t * 1.1).sin() * (0.7 + low * 0.5);
        let wave_y = 0.19 * (ang * 3.0 - t * 1.35).sin() * (0.75 + mid * 0.45);
        let twisted = rot2([qx.hypot(qz) - major_r, qy - wave_y], ang * 2.5 + t * 0.95);
        let dx = twisted[0].abs() - 0.135;
        let dy = twisted[1].abs() - 0.022;
        (dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 0.008) * 0.68
    }

    fn shader_kinetic_ribbon(uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
        let p = to_centered(uv, ctx.aspect);
        let beat_env = (1.0 - fract(ctx.beat)).max(0.0).powf(2.3);
        let ro = [0.0f32, 0.24, -2.35];
        let rl = (p[0] * p[0] + (-p[1] - 0.09) * (-p[1] - 0.09) + 1.65 * 1.65).sqrt();
        let rd = [p[0] / rl, (-p[1] - 0.09) / rl, 1.65 / rl];

        let mut t_ray = 0.9f32;
        let mut hit = false;
        let mut min_d = 10.0f32;
        for _ in 0..24 {
            if t_ray > 4.2 {
                break;
            }
            let pos = [ro[0] + rd[0] * t_ray, ro[1] + rd[1] * t_ray, ro[2] + rd[2] * t_ray];
            let d = map_ribbon(pos, ctx.t, ctx.low, ctx.mid);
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
            let dx = map_ribbon([hp[0] + e, hp[1], hp[2]], ctx.t, ctx.low, ctx.mid)
                - map_ribbon([hp[0] - e, hp[1], hp[2]], ctx.t, ctx.low, ctx.mid);
            let dy = map_ribbon([hp[0], hp[1] + e, hp[2]], ctx.t, ctx.low, ctx.mid)
                - map_ribbon([hp[0], hp[1] - e, hp[2]], ctx.t, ctx.low, ctx.mid);
            let dz = map_ribbon([hp[0], hp[1], hp[2] + e], ctx.t, ctx.low, ctx.mid)
                - map_ribbon([hp[0], hp[1], hp[2] - e], ctx.t, ctx.low, ctx.mid);
            let nl = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-5);
            let n = [dx / nl, dy / nl, dz / nl];
            let ndotv = (-n[0] * rd[0] - n[1] * rd[1] - n[2] * rd[2]).max(0.0);
            let fresnel = (1.0 - ndotv).max(0.0).powf(2.8);
            col = scale3(COL_SLATE, 0.35 + (n[1] * 0.5 + 0.5) * 0.85);
            col = add3(col, scale3(COL_CYAN, fresnel * 1.25));
            col = add3(col, scale3(COL_AMBER, (n[0] * 0.5 + 0.5).powf(2.5) * (0.85 + beat_env * 0.55)));
            col = add3(col, scale3(COL_WHITE, fresnel.powf(2.0) * (1.1 + ctx.high * 0.5)));
        } else {
            col = add3(col, scale3(COL_COBALT, (-min_d * 20.0).exp() * (0.28 + beat_env * 0.25)));
        }
        max3_zero(scale3(col, 1.0 - smoothstep(0.5, 1.08, p[0].hypot(p[1])) * 0.45))
    }

    fn eval_shader(shader: StarterShader, uv: [f32; 2], ctx: &ShaderCtx) -> [f32; 3] {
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
            BlendModeGpu::Multiply => mix3(dst, mul3(dst, clamp3(scale3(src, 1.0))), a),
            BlendModeGpu::Add50 => max3_zero(add3(dst, scale3(src, 0.5 * a))),
            BlendModeGpu::LumaKey => {
                let luma = 0.2126 * src[0] + 0.7152 * src[1] + 0.0722 * src[2];
                let key = smoothstep(0.08, 0.30, luma);
                mix3(dst, src, a * key)
            }
        }
    }

    fn transform_uv(uv: [f32; 2], layer: &LayerRenderInput, aspect: f32) -> [f32; 2] {
        let scale = layer.scale.max(0.05);
        let mut px = uv[0] - 0.5 - layer.offset_x;
        let py = uv[1] - 0.5 - layer.offset_y;
        px *= aspect;
        let (s, c) = (-layer.rotation_rad).sin_cos();
        let rx = (px * c - py * s) / scale;
        let ry = (px * s + py * c) / scale;
        [rx / aspect + 0.5, ry + 0.5]
    }

    fn apply_spatial_fx_uv(params: &StageCompositeParams, uv_raw: [f32; 2], aspect: f32) -> [f32; 2] {
        if params.global_bypass {
            return uv_raw;
        }
        let mut uv = uv_raw;
        if params.fx.mirror_x {
            uv[0] = 0.5 - (uv[0] - 0.5).abs();
        }
        let segs = params.fx.kaleidoscope_segments;
        if segs >= 2.0 {
            let px = (uv[0] - 0.5) * aspect;
            let py = uv[1] - 0.5;
            let r = px.hypot(py);
            let a = py.atan2(if px.abs() < 1e-6 && py.abs() < 1e-6 { 1e-6 } else { px });
            let sector_angle = TAU / segs;
            let folded = (fract((a + PI) / sector_angle) * 2.0 - 1.0).abs() * (sector_angle * 0.5);
            let (s, c) = folded.sin_cos();
            uv = [(c * r) / aspect + 0.5, s * r + 0.5];
        }
        uv
    }

    fn eval_composite(params: &StageCompositeParams, uv_raw: [f32; 2], aspect: f32, res_y: f32) -> [f32; 3] {
        let uv = apply_spatial_fx_uv(params, uv_raw, aspect);
        let crossfader = params.crossfader.clamp(0.0, 1.0);
        let mut canvas = [0.0f32, 0.0, 0.0];

        for layer in &params.layers {
            if !layer.active || layer.bypassed {
                continue;
            }
            let luv = transform_uv(uv, layer, aspect);
            let edge_x = smoothstep(0.0, 0.008, luv[0]) * (1.0 - smoothstep(0.992, 1.0, luv[0]));
            let edge_y = smoothstep(0.0, 0.008, luv[1]) * (1.0 - smoothstep(0.992, 1.0, luv[1]));
            let bounds_mask = edge_x * edge_y;
            if bounds_mask <= 0.0001 {
                continue;
            }

            let bus_weight = match layer.bus {
                CrossfaderBusGpu::Thru => 1.0,
                CrossfaderBusGpu::BusA => 1.0 - crossfader,
                CrossfaderBusGpu::BusB => crossfader,
            };
            let eff_alpha = layer.opacity.clamp(0.0, 1.0) * bus_weight * bounds_mask;
            if eff_alpha <= 0.0001 {
                continue;
            }

            let layer_time = params.time_sec + layer.playhead * 4.0;
            let ctx = ShaderCtx {
                aspect,
                res_y,
                t: layer_time,
                beat: params.beat_phase,
                low: params.fft_low,
                mid: params.fft_mid,
                high: params.fft_high,
            };
            let src = eval_shader(layer.shader, luv, &ctx);
            canvas = apply_blend(canvas, src, eff_alpha, layer.blend);
        }

        let t_mix = params.transition_mix.clamp(0.0, 1.0);
        if let Some(prev_shader) = params.preview_shader
            && t_mix > 0.0001
        {
            let ctx = ShaderCtx {
                aspect,
                res_y,
                t: params.time_sec,
                beat: params.beat_phase,
                low: params.fft_low,
                mid: params.fft_mid,
                high: params.fft_high,
            };
            let prev_col = eval_shader(prev_shader, uv, &ctx);
            canvas = mix3(canvas, prev_col, smoothstep(0.0, 1.0, t_mix));
        }
        canvas
    }

    pub fn render_composite(params: &StageCompositeParams, width: u32, height: u32) -> RenderedFrame {
        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        if params.blackout {
            for px in bgra.chunks_exact_mut(4) {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 255;
            }
            return RenderedFrame {
                width,
                height,
                bgra,
            };
        }

        let wf = width as f32;
        let hf = height as f32;
        let aspect = wf / hf;
        let inv_w = 1.0 / wf;
        let master = params.master_opacity.clamp(0.0, 1.0);

        for y in 0..height {
            let v = (y as f32 + 0.5) / hf;
            for x in 0..width {
                let u = (x as f32 + 0.5) / wf;
                let mut col = eval_composite(params, [u, v], aspect, hf);

                if !params.global_bypass {
                    if params.fx.rgb_shift_enabled && params.fx.rgb_shift_px > 0.001 {
                        let dx = params.fx.rgb_shift_px * inv_w;
                        let r_tap = eval_composite(params, [u + dx, v], aspect, hf)[0];
                        let b_tap = eval_composite(params, [u - dx, v], aspect, hf)[2];
                        col = [r_tap, col[1], b_tap];
                    }
                    if params.fx.bloom_intensity > 0.001 {
                        let bloom = params.fx.bloom_intensity.clamp(0.0, 2.5);
                        let luma = 0.2126 * col[0] + 0.7152 * col[1] + 0.0722 * col[2];
                        let knee = smoothstep(0.18, 1.15, luma);
                        col = add3(col, scale3(col, knee * bloom * 1.15));
                        col = add3(
                            col,
                            scale3(mix3(COL_COBALT, COL_CYAN, 0.5), luma.max(0.0).powf(1.4) * bloom * 0.14),
                        );
                    }
                    if params.fx.chroma_enabled {
                        let luma = 0.2126 * col[0] + 0.7152 * col[1] + 0.0722 * col[2];
                        let sat = params.fx.chroma_sat.clamp(0.0, 3.0);
                        col = [
                            luma + (col[0] - luma) * sat,
                            luma + (col[1] - luma) * sat,
                            luma + (col[2] - luma) * sat,
                        ];
                    }
                    if params.fx.vignette_enabled {
                        let d = (u - 0.5).hypot(v - 0.5) * core::f32::consts::SQRT_2;
                        let rad = params.fx.vignette_radius.clamp(0.1, 2.0);
                        let vig = (1.0 - smoothstep(rad * 0.45, rad * 1.15, d)).clamp(0.0, 1.0);
                        col = scale3(col, vig);
                    }
                    if params.fx.strobe_enabled {
                        let rate = params.fx.strobe_rate.max(1.0);
                        let duty = fract(params.time_sec * rate);
                        if duty < 0.18 {
                            let flash = 1.0 - (duty / 0.18);
                            col = mix3(col, [1.6, 1.6, 1.6], flash * 0.85);
                        }
                    }
                }

                let out = clamp3(scale3(aces_tonemap(col), master));
                let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
                bgra[idx] = (out[2] * 255.0 + 0.5) as u8;
                bgra[idx + 1] = (out[1] * 255.0 + 0.5) as u8;
                bgra[idx + 2] = (out[0] * 255.0 + 0.5) as u8;
                bgra[idx + 3] = 255;
            }
        }

        RenderedFrame {
            width,
            height,
            bgra,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    static SHARED_RENDERER: Mutex<Option<OffscreenStageRenderer>> = Mutex::new(None);

    fn with_renderer<R>(f: impl FnOnce(&mut OffscreenStageRenderer) -> R) -> R {
        let mut guard = SHARED_RENDERER.lock().unwrap_or_else(|e| e.into_inner());
        let renderer = guard.get_or_insert_with(OffscreenStageRenderer::new);
        f(renderer)
    }

    fn frame_signature(frame: &RenderedFrame) -> (u64, u64, u64) {
        let mut r_sum = 0u64;
        let mut g_sum = 0u64;
        let mut b_sum = 0u64;
        let mut weighted = 0u64;
        for (i, px) in frame.bgra.chunks_exact(4).enumerate() {
            b_sum += px[0] as u64;
            g_sum += px[1] as u64;
            r_sum += px[2] as u64;
            weighted = weighted.wrapping_add(((px[0] as u64) ^ ((px[1] as u64) << 8) ^ ((px[2] as u64) << 16)).wrapping_mul((i as u64) + 1));
        }
        (r_sum + g_sum + b_sum, weighted, r_sum.wrapping_mul(31) ^ b_sum)
    }

    #[test]
    fn all_twelve_shaders_render_distinct_non_blank_bgra_frames() {
        with_renderer(|renderer| {
        assert_eq!(StarterShader::ALL.len(), 12);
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
            for px in frame.bgra.chunks_exact(4) {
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

        // All 12 shaders must produce mutually distinct signatures.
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
        for px in frame.bgra.chunks_exact(4) {
            assert_eq!(px, [0, 0, 0, 255]);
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
        for px in frame.bgra.chunks_exact(4) {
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
    fn cpu_fallback_matches_contract_for_all_12_shaders() {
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
                frame.bgra.chunks_exact(4).any(|px| px[0] > 12 || px[1] > 12 || px[2] > 12),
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
}
