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
const UNIFORM_BUFFER_SIZE: usize = 288;

/// Built-in procedural WGSL starter shaders.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StarterShader {
    AudioFft = 0,
    PrismBeams = 1,
    GlitchWave = 2,
    PulseScan = 3,
    TestBars = 4,
    StageGrid = 5,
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
        if info.backend == wgpu::Backend::Noop {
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

    const COL_OBSIDIAN: [f32; 3] = [0.045, 0.045, 0.052];
    const COL_TERRACOTTA: [f32; 3] = [0.851, 0.467, 0.341];
    const COL_ICE_BLUE: [f32; 3] = [0.416, 0.608, 0.800];
    const COL_BONE: [f32; 3] = [0.980, 0.976, 0.961];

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
    fn hash21(px: f32, py: f32) -> f32 {
        let mut x = fract(px * 0.1031);
        let mut y = fract(py * 0.1031);
        let mut z = fract(px * 0.1031);
        let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
        x += d;
        y += d;
        z += d;
        let _ = z;
        fract((x + y) * x)
    }

    fn shader_audio_fft(uv: [f32; 2], aspect: f32, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> [f32; 3] {
        let px = (uv[0] - 0.5) * aspect;
        let py = uv[1] - 0.5;
        let r = (px * px + py * py).sqrt();
        let angle = py.atan2(px);

        let beat_env = (1.0 - fract(beat)).powf(2.2);
        let bass = (low + beat_env * 0.35).clamp(0.0, 1.5);
        let mids = mid.clamp(0.0, 1.5);
        let highs = high.clamp(0.0, 1.5);

        let mut col = scale3(COL_OBSIDIAN, 1.0 - smoothstep(0.15, 0.9, r) * 0.45);
        let core_r = 0.13 + bass * 0.06;
        let core_glow = (-(r - core_r).abs() * 28.0).exp() * 1.15
            + (-r * 6.5).exp() * (0.28 + bass * 0.3);
        col = add3(col, scale3(COL_TERRACOTTA, core_glow));

        let petals = 24.0;
        let spin_a = angle + t * 0.35;
        let sector = (((spin_a + PI) / TAU) * petals).floor();
        let local_a = fract(((spin_a + PI) / TAU) * petals) - 0.5;
        let bar_mask = smoothstep(0.42, 0.12, local_a.abs());

        let spec = 0.5 + 0.28 * (sector * 1.7 + t * 3.4).sin() + 0.22 * (sector * 3.1 - t * 2.1).cos();
        let amp = (0.12 + 0.19 * spec) * (0.65 + mids * 0.65 + highs * 0.35);
        let inner_edge = core_r + 0.035;
        let outer_edge = inner_edge + amp;

        let radial_band = smoothstep(inner_edge - 0.01, inner_edge + 0.008, r)
            * (1.0 - smoothstep(outer_edge - 0.015, outer_edge + 0.012, r));
        let petal_energy = radial_band * bar_mask;

        let petal_grad = ((r - inner_edge) / amp.max(0.001)).clamp(0.0, 1.0);
        let petal_col = mix3(COL_TERRACOTTA, COL_ICE_BLUE, smoothstep(0.15, 0.85, petal_grad));
        col = add3(col, scale3(petal_col, petal_energy * 1.25));

        let tip_ring = (-(r - outer_edge).abs() * 70.0).exp() * bar_mask * (0.5 + highs * 0.7);
        col = add3(col, scale3(COL_BONE, tip_ring));

        let ring1 = (-(r - (0.34 + 0.02 * (t * 2.0).sin())).abs() * 65.0).exp() * 0.45;
        let ring2 = (-(r - (0.43 + 0.015 * beat_env)).abs() * 80.0).exp() * (0.35 + highs * 0.4);
        col = add3(col, scale3(COL_ICE_BLUE, ring1));
        col = add3(col, scale3(mix3(COL_TERRACOTTA, COL_BONE, 0.5), ring2));

        let vig = 1.0 - smoothstep(0.45, 0.95, r) * 0.55;
        clamp3(scale3(col, vig))
    }

    fn beam_cone(p: [f32; 2], apex: [f32; 2], dir_angle: f32, half_width: f32, intensity: f32) -> f32 {
        let dx = p[0] - apex[0];
        let dy = p[1] - apex[1];
        let dir_x = dir_angle.cos();
        let dir_y = dir_angle.sin();
        let along = dx * dir_x + dy * dir_y;
        if along <= 0.0 {
            return 0.0;
        }
        let across = (dx * (-dir_y) + dy * dir_x).abs();
        let spread = 0.012 + along * half_width;
        let core = (-(across / spread) * 2.6).exp();
        let haze = (-(across / (spread * 2.8)) * 1.3).exp() * 0.38;
        let atten = (-along * 0.72).exp();
        (core + haze) * atten * intensity
    }

    fn shader_prism_beams(uv: [f32; 2], aspect: f32, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> [f32; 3] {
        let p = [(uv[0] - 0.5) * aspect, uv[1] - 0.5];
        let beat_env = (1.0 - fract(beat)).powf(2.5);
        let mut col = scale3(COL_OBSIDIAN, 0.7 + 0.3 * (1.0 - uv[1]));

        let apex_l = [-0.42, -0.58];
        let apex_r = [0.42, -0.58];
        let apex_c = [0.0, -0.60];

        let sweep_a = 1.22 + 0.38 * (t * 0.85).sin();
        let sweep_b = 1.92 - 0.38 * (t * 0.85 + 0.7).sin();
        let sweep_c = 1.57 + 0.25 * (t * 1.15).cos();

        let b1 = beam_cone(p, apex_l, sweep_a, 0.14 + low * 0.04, 0.95);
        let b2 = beam_cone(p, apex_r, sweep_b, 0.14 + mid * 0.04, 0.95);
        let b3 = beam_cone(p, apex_c, sweep_c, 0.09 + high * 0.03, 0.85 + beat_env * 0.4);
        let b4 = beam_cone(p, apex_l, sweep_a + 0.24, 0.055, 0.65);
        let b5 = beam_cone(p, apex_r, sweep_b - 0.24, 0.055, 0.65);

        col = add3(col, scale3(COL_TERRACOTTA, b1 * 0.95 + b4 * 0.7));
        col = add3(col, scale3(COL_ICE_BLUE, b2 * 0.95 + b5 * 0.7));
        col = add3(col, scale3(COL_BONE, b3 * 0.55 + (b1 * b2).powf(0.75) * 1.35));

        let caustic = (p[0] * 14.0 + t * 2.2).sin() * (p[1] * 10.0 - t * 1.6).cos();
        let caustic_band = (-(p[1] - 0.18).abs() * 9.0).exp() * caustic.max(0.0);
        col = add3(
            col,
            scale3(
                mix3(COL_TERRACOTTA, COL_ICE_BLUE, 0.5 + 0.5 * (t + p[0] * 3.0).sin()),
                caustic_band * 0.42,
            ),
        );
        clamp3(col)
    }

    fn glitch_wave_intensity(uv: [f32; 2], t: f32, beat: f32, low: f32, mid: f32) -> f32 {
        let y = uv[1];
        let slice = (y * 26.0).floor();
        let slice_rnd = hash21(slice, (t * 8.0).floor());
        let glitch_shift = if slice_rnd > 0.84 {
            (slice_rnd - 0.5) * 0.09
        } else {
            0.0
        };
        let x = uv[0] + glitch_shift;

        let w1 = (x * 10.0 + t * 3.2 + (y * 8.0 - t * 2.0).sin() * 1.4).sin();
        let w2 = (x * 23.0 - t * 4.5 + y * 15.0).sin();
        let crest = (-(y - 0.5 - 0.18 * w1 - 0.06 * w2 * (0.5 + mid)).abs() * (26.0 - low * 6.0)).exp();
        let crest2 = (-(y - 0.5 + 0.14 * (x * 8.0 - t * 2.7).cos()).abs() * 34.0).exp() * 0.65;
        let pulse = 0.75 + 0.35 * (1.0 - fract(beat)).powi(2);
        (crest + crest2) * pulse
    }

    fn shader_glitch_wave(
        uv: [f32; 2],
        res_y: f32,
        t: f32,
        beat: f32,
        low: f32,
        mid: f32,
        high: f32,
    ) -> [f32; 3] {
        let disp = 0.008 + 0.012 * high + 0.006 * (1.0 - fract(beat)).powi(3);
        let r_val = glitch_wave_intensity([uv[0] + disp, uv[1]], t, beat, low, mid);
        let g_val = glitch_wave_intensity(uv, t, beat, low, mid);
        let b_val = glitch_wave_intensity([uv[0] - disp, uv[1]], t, beat, low, mid);

        let mut col = COL_OBSIDIAN;
        col = add3(col, scale3(mul3([r_val * 0.95, g_val * 0.55, b_val * 0.42], COL_TERRACOTTA), 1.15));
        col = add3(col, scale3(mul3([r_val * 0.35, g_val * 0.72, b_val * 1.05], COL_ICE_BLUE), 1.15));
        col = add3(col, scale3(COL_BONE, g_val.powf(2.5) * 0.55));

        let scan = 0.84 + 0.16 * (uv[1] * res_y * PI * 0.95).sin();
        clamp3(scale3(col, scan))
    }

    fn shader_pulse_scan(uv: [f32; 2], aspect: f32, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> [f32; 3] {
        let px = (uv[0] - 0.5) * aspect;
        let py = uv[1] - 0.5;
        let r = (px * px + py * py).sqrt();
        let angle = py.atan2(px);

        let mut col = COL_OBSIDIAN;
        let ring_dist = (fract(r * 7.0) - 0.5).abs() / 7.0;
        let rings = (-ring_dist * 170.0).exp() * smoothstep(0.62, 0.08, r);
        col = add3(col, scale3(COL_ICE_BLUE, rings * 0.42));

        let sweep = fract(t * 0.45) * TAU - PI;
        let delta = fract((sweep - angle) / TAU);
        let trail = (1.0 - delta).powf(5.5) * smoothstep(0.58, 0.02, r);
        let beam_edge = (-delta * 60.0).exp() * smoothstep(0.58, 0.02, r);
        col = add3(col, scale3(COL_ICE_BLUE, trail * (0.65 + mid * 0.4)));
        col = add3(col, scale3(COL_BONE, beam_edge * 0.85));

        let shock_r = fract(beat) * 0.58;
        let shock_fade = 1.0 - fract(beat);
        let shock = (-(r - shock_r).abs() * 75.0).exp() * shock_fade;
        col = add3(col, scale3(COL_TERRACOTTA, shock * (1.1 + low * 0.5)));

        let b1 = (-((px - 0.18).hypot(py + 0.11)) * 45.0).exp() * (0.4 + 0.6 * trail);
        let b2 = (-((px + 0.24).hypot(py - 0.15)) * 45.0).exp() * (0.4 + 0.6 * trail);
        col = add3(col, scale3(COL_TERRACOTTA, (b1 + b2) * (0.9 + high * 0.5)));
        col = add3(col, scale3(COL_BONE, (-r * 65.0).exp() * 0.8));

        clamp3(col)
    }

    fn shader_test_bars(uv: [f32; 2], aspect: f32, t: f32) -> [f32; 3] {
        let bar_idx = ((uv[0] * 7.0).floor() as i32).clamp(0, 6);
        let top_bar = match bar_idx {
            0 => [0.75, 0.75, 0.75],
            1 => [0.75, 0.75, 0.0],
            2 => [0.0, 0.75, 0.75],
            3 => [0.0, 0.75, 0.0],
            4 => [0.75, 0.0, 0.75],
            5 => [0.75, 0.0, 0.0],
            _ => [0.0, 0.0, 0.75],
        };
        let mid_bar = match bar_idx {
            0 => [0.0, 0.0, 0.75],
            2 => [0.75, 0.0, 0.75],
            4 => [0.0, 0.75, 0.75],
            6 => [0.75, 0.75, 0.75],
            _ => [0.08, 0.08, 0.08],
        };

        let mut col = if uv[1] < 0.67 {
            top_bar
        } else if uv[1] < 0.75 {
            mid_bar
        } else if uv[0] < 0.25 {
            [0.04, 0.16, 0.30]
        } else if uv[0] < 0.50 {
            [0.95, 0.95, 0.95]
        } else if uv[0] < 0.75 {
            let ramp = (uv[0] - 0.50) * 4.0;
            [ramp, ramp, ramp]
        } else {
            let sub = (uv[0] - 0.75) * 4.0;
            if sub < 0.33 {
                [0.02, 0.02, 0.02]
            } else if sub < 0.66 {
                [0.075, 0.075, 0.075]
            } else {
                [0.14, 0.14, 0.14]
            }
        };

        let px = (uv[0] - 0.5) * aspect;
        let py = uv[1] - 0.5;
        let r = px.hypot(py);
        let circle = 1.0 - smoothstep(0.002, 0.009, (r - 0.32).abs());
        let cross_h = (1.0 - smoothstep(0.0015, 0.005, py.abs())) * if px.abs() <= 0.42 { 1.0 } else { 0.0 };
        let cross_v = (1.0 - smoothstep(0.0015, 0.005, px.abs())) * if py.abs() <= 0.42 { 1.0 } else { 0.0 };
        let overlay = (circle + cross_h + cross_v).clamp(0.0, 1.0);
        col = mix3(col, COL_BONE, overlay * 0.85);

        let pulse = 0.5 + 0.5 * (t * 5.0).sin();
        let dot_mask = 1.0 - smoothstep(0.015, 0.024, r);
        col = mix3(col, mix3(COL_TERRACOTTA, COL_BONE, pulse), dot_mask);
        clamp3(col)
    }

    fn shader_stage_grid(uv: [f32; 2], aspect: f32, t: f32, beat: f32, low: f32, mid: f32, high: f32) -> [f32; 3] {
        let horizon = 0.40;
        let px = (uv[0] - 0.5) * aspect;
        let beat_env = (1.0 - fract(beat)).powf(2.2);

        if uv[1] <= horizon {
            let sky_t = ((horizon - uv[1]) / horizon).clamp(0.0, 1.0);
            let mut sky = mix3(scale3(COL_TERRACOTTA, 0.42), COL_OBSIDIAN, sky_t.powf(0.55));
            let sun_r = px.hypot(uv[1] - (horizon - 0.11));
            let sun_mask = 1.0 - smoothstep(0.115, 0.125, sun_r);
            let sun_col = mix3(COL_TERRACOTTA, COL_BONE, 0.35 + beat_env * 0.3);
            sky = mix3(sky, sun_col, sun_mask * 0.92);
            let h_glow = (-(uv[1] - horizon).abs() * 65.0).exp() * (0.9 + low * 0.5);
            sky = add3(sky, scale3(mix3(COL_TERRACOTTA, COL_ICE_BLUE, 0.35), h_glow));
            return clamp3(sky);
        }

        let depth = (uv[1] - horizon).max(0.006);
        let gx = (px / depth) * 0.65;
        let gz = (0.34 / depth) + t * 1.65;

        let fx = (fract(gx) - 0.5).abs();
        let fz = (fract(gz) - 0.5).abs();
        let line_x = 1.0 - smoothstep(0.025, 0.06, fx);
        let line_z = 1.0 - smoothstep(0.030, 0.075, fz);
        let grid = line_x.max(line_z);
        let fog = smoothstep(0.006, 0.24, depth);

        let mut col = COL_OBSIDIAN;
        let wire_col = mix3(COL_ICE_BLUE, COL_TERRACOTTA, (0.25 + mid * 0.35).clamp(0.0, 1.0));
        col = add3(col, scale3(wire_col, grid * fog * (0.85 + 0.25 * beat_env)));
        let node_glow = (-fx.hypot(fz) * 14.0).exp() * fog * (0.45 + high * 0.6 + beat_env * 0.55);
        col = add3(col, scale3(COL_BONE, node_glow));
        col = add3(col, scale3(COL_TERRACOTTA, (-depth * 42.0).exp() * (0.85 + low * 0.45)));
        clamp3(col)
    }

    struct ShaderCtx {
        aspect: f32,
        res_y: f32,
        t: f32,
        beat: f32,
        low: f32,
        mid: f32,
        high: f32,
    }

    fn eval_shader(shader: StarterShader, uv: [f32; 2], ctx: ShaderCtx) -> [f32; 3] {
        match shader {
            StarterShader::AudioFft => {
                shader_audio_fft(uv, ctx.aspect, ctx.t, ctx.beat, ctx.low, ctx.mid, ctx.high)
            }
            StarterShader::PrismBeams => {
                shader_prism_beams(uv, ctx.aspect, ctx.t, ctx.beat, ctx.low, ctx.mid, ctx.high)
            }
            StarterShader::GlitchWave => {
                shader_glitch_wave(uv, ctx.res_y, ctx.t, ctx.beat, ctx.low, ctx.mid, ctx.high)
            }
            StarterShader::PulseScan => {
                shader_pulse_scan(uv, ctx.aspect, ctx.t, ctx.beat, ctx.low, ctx.mid, ctx.high)
            }
            StarterShader::TestBars => shader_test_bars(uv, ctx.aspect, ctx.t),
            StarterShader::StageGrid => {
                shader_stage_grid(uv, ctx.aspect, ctx.t, ctx.beat, ctx.low, ctx.mid, ctx.high)
            }
        }
    }

    fn apply_blend(dst: [f32; 3], src: [f32; 3], alpha: f32, mode: BlendModeGpu) -> [f32; 3] {
        let a = alpha.clamp(0.0, 1.0);
        match mode {
            BlendModeGpu::Alpha => mix3(dst, src, a),
            BlendModeGpu::Add => clamp3(add3(dst, scale3(src, a))),
            BlendModeGpu::Screen => {
                let screened = [
                    1.0 - (1.0 - dst[0]) * (1.0 - src[0]),
                    1.0 - (1.0 - dst[1]) * (1.0 - src[1]),
                    1.0 - (1.0 - dst[2]) * (1.0 - src[2]),
                ];
                mix3(dst, screened, a)
            }
            BlendModeGpu::Multiply => mix3(dst, mul3(dst, src), a),
            BlendModeGpu::Add50 => clamp3(add3(dst, scale3(src, 0.5 * a))),
            BlendModeGpu::LumaKey => {
                let luma = 0.2126 * src[0] + 0.7152 * src[1] + 0.0722 * src[2];
                let key = smoothstep(0.12, 0.35, luma);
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

    fn eval_composite(params: &StageCompositeParams, uv: [f32; 2], aspect: f32, res_y: f32) -> [f32; 3] {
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
            let src = eval_shader(
                layer.shader,
                luv,
                ShaderCtx {
                    aspect,
                    res_y,
                    t: layer_time,
                    beat: params.beat_phase,
                    low: params.fft_low,
                    mid: params.fft_mid,
                    high: params.fft_high,
                },
            );
            canvas = apply_blend(canvas, src, eff_alpha, layer.blend);
        }

        let t_mix = params.transition_mix.clamp(0.0, 1.0);
        if let Some(prev_shader) = params.preview_shader
            && t_mix > 0.0001
        {
            let prev_col = eval_shader(
                prev_shader,
                uv,
                ShaderCtx {
                    aspect,
                    res_y,
                    t: params.time_sec,
                    beat: params.beat_phase,
                    low: params.fft_low,
                    mid: params.fft_mid,
                    high: params.fft_high,
                },
            );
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
                            col = mix3(col, [1.0, 1.0, 1.0], flash * 0.85);
                        }
                    }
                }

                let out = clamp3(scale3(col, master));
                let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
                bgra[idx] = (out[2] * 255.0 + 0.5) as u8;     // B
                bgra[idx + 1] = (out[1] * 255.0 + 0.5) as u8; // G
                bgra[idx + 2] = (out[0] * 255.0 + 0.5) as u8; // R
                bgra[idx + 3] = 255;                          // A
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
    use std::time::Instant;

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
    fn all_six_shaders_render_distinct_non_blank_bgra_frames() {
        let mut renderer = OffscreenStageRenderer::new();
        let shaders = [
            StarterShader::AudioFft,
            StarterShader::PrismBeams,
            StarterShader::GlitchWave,
            StarterShader::PulseScan,
            StarterShader::TestBars,
            StarterShader::StageGrid,
        ];

        let mut sigs = Vec::with_capacity(shaders.len());
        for shader in shaders {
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
                non_black > 500,
                "shader {:?} produced nearly blank frame (non_black={})",
                shader,
                non_black
            );
            sigs.push(frame_signature(&frame));
        }

        // All 6 shaders must produce mutually distinct signatures.
        for i in 0..sigs.len() {
            for j in (i + 1)..sigs.len() {
                assert_ne!(
                    sigs[i], sigs[j],
                    "shaders {:?} and {:?} produced identical output",
                    shaders[i], shaders[j]
                );
            }
        }
    }

    #[test]
    fn blackout_produces_pure_black_opaque_pixels() {
        let mut renderer = OffscreenStageRenderer::new();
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
    }

    #[test]
    fn blend_modes_crossfader_fx_and_transition_produce_distinct_composites() {
        let mut renderer = OffscreenStageRenderer::new();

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
    }

    #[test]
    fn cpu_fallback_matches_contract() {
        let mut params = StageCompositeParams {
            time_sec: 1.0,
            beat_phase: 0.4,
            ..Default::default()
        };
        params.layers[0].active = true;
        params.layers[0].shader = StarterShader::StageGrid;
        let frame = cpu_fallback::render_composite(&params, 256, 144);
        assert_eq!(frame.bgra.len(), 256 * 144 * 4);
        assert!(frame.bgra.chunks_exact(4).any(|px| px[2] > 20 || px[0] > 20));
    }

    #[test]
    fn real_gpu_composite_and_frame_timing() {
        let mut renderer = OffscreenStageRenderer::new();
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
            shader: StarterShader::StageGrid,
            opacity: 1.0,
            blend: BlendModeGpu::Alpha,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };
        params.layers[1] = LayerRenderInput {
            active: true,
            shader: StarterShader::AudioFft,
            opacity: 0.85,
            blend: BlendModeGpu::Screen,
            bus: CrossfaderBusGpu::Thru,
            ..Default::default()
        };

        // Warmup target allocation + pipeline
        let _ = renderer.render_composite(&params, 256, 144);
        let _ = renderer.render_composite(&params, 512, 288);
        let _ = renderer.render_composite(&params, 768, 432);

        let iters = 20u32;
        let t0 = Instant::now();
        for i in 0..iters {
            params.time_sec += 0.016;
            params.beat_phase = (i as f32) * 0.05;
            let frame = renderer.render_composite(&params, 768, 432);
            assert_eq!(frame.bgra.len(), 768 * 432 * 4);
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

        eprintln!(
            "[OffscreenStageRenderer] adapter='{}' backend='{}' gpu_accelerated={} 768x432_avg_ms={:.3}",
            renderer.adapter_name(),
            renderer.backend_name(),
            renderer.is_gpu_accelerated(),
            avg_ms
        );

        if crate::probe_gpu_json().is_some() {
            assert!(
                renderer.is_gpu_accelerated(),
                "expected hardware GPU acceleration when probe_gpu_json() found an adapter (got adapter='{}', backend='{}')",
                renderer.adapter_name(),
                renderer.backend_name()
            );
        }
    }
}
