//! Cached HDR source surfaces for ordered, per-pixel effects. One command
//! encoder for the entire frame, one submission, one final BGRA readback.
use super::{LayerTextureSlot, TargetSlot, build_stage_bind_group, plan::Plan, readback};

type Pipeline = wgpu::RenderPipeline;
const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DISPLAY: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub(super) struct Pipelines {
    direct: Pipeline,
    hdr: Pipeline,
    fx: Pipeline,
    final_fx: Pipeline,
    monitor: Pipeline,
    take: Option<Pipeline>,
    output: Pipeline,
}
impl Pipelines {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
    ) -> Self {
        let build = |entry: &str, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // TAKE is optional. A backend rejecting this extra pipeline must
        // not take down an otherwise usable Program renderer.
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let take = build("fs_take", DISPLAY);
        let errors = [
            crate::block_on(validation.pop()),
            crate::block_on(internal.pop()),
            crate::block_on(memory.pop()),
        ];
        let take = errors.iter().all(Option::is_none).then_some(take);
        Self {
            take,
            direct: build("fs_main", DISPLAY),
            hdr: build("fs_hdr", HDR),
            fx: build("fs_effect", HDR),
            final_fx: build("fs_effect_output", DISPLAY),
            output: build("fs_output", DISPLAY),
            monitor: build("fs_monitor", DISPLAY),
        }
    }
}

struct Surface {
    view: wgpu::TextureView,
    read: wgpu::BindGroup,
}

#[derive(Default)]
pub(super) struct FxTargets {
    surfaces: Vec<Surface>,
    composite: Option<(u8, wgpu::BindGroup)>,
    cue_composite: Option<(u8, wgpu::BindGroup)>,
}
impl FxTargets {
    pub fn reset_inputs(&mut self) {
        self.composite = None;
        self.discard_cue_inputs();
    }

    pub fn discard_cue_inputs(&mut self) {
        self.cue_composite = None;
    }

    pub fn exchange_inputs(&mut self) {
        std::mem::swap(&mut self.composite, &mut self.cue_composite);
    }
}

pub(super) struct Frame<'a> {
    pub device: &'a wgpu::Device,
    pub pipelines: &'a Pipelines,
    pub layout: &'a wgpu::BindGroupLayout,
    pub uniform: &'a wgpu::Buffer,
    pub sampler: &'a wgpu::Sampler,
    pub layers: &'a [LayerTextureSlot; 4],
    pub original: &'a wgpu::BindGroup,
    pub commands: &'a mut wgpu::CommandEncoder,
}

fn draw(
    commands: &mut wgpu::CommandEncoder,
    pipeline: &Pipeline,
    inputs: &wgpu::BindGroup,
    output: &wgpu::TextureView,
    tag: u32,
) {
    let mut pass = commands.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("stage-fullscreen"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, inputs, &[]);
    pass.draw(0..3, tag..tag + 1);
}

impl Frame<'_> {
    fn bind(&self, views: [&wgpu::TextureView; 4]) -> wgpu::BindGroup {
        build_stage_bind_group(self.device, self.layout, self.uniform, views, self.sampler)
    }
    fn surface(&self, size: wgpu::Extent3d) -> Surface {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-rack-hdr"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let read = self.bind([&view; 4]);
        Surface { view, read }
    }
    /// Pass the half-open operation range via instance_index. All passes use
    /// the same uniform snapshot; there are no mid-frame queue writes.
    fn effect(
        &mut self,
        from: &Surface,
        to: &wgpu::TextureView,
        range: std::ops::Range<usize>,
        display: bool,
    ) {
        let pipeline = if display {
            &self.pipelines.final_fx
        } else {
            &self.pipelines.fx
        };
        let tag = ((range.start as u32) << 16) | range.end as u32;
        draw(self.commands, pipeline, &from.read, to, tag);
    }

    pub fn render(
        &mut self,
        target: &mut TargetSlot,
        plan: &Plan,
        warp: bool,
        incoming: bool,
    ) -> Option<()> {
        let display = if incoming {
            &target.take.as_ref()?.cue
        } else {
            &target.view
        };
        if plan.len == 0 {
            draw(
                self.commands,
                &self.pipelines.direct,
                self.original,
                display,
                0,
            );
            return Some(());
        }
        let scratch = &mut target.fx;
        // Each finished layer owns one image; recycle the spare across
        // remaining sources. After mixing those buffers serve the master.
        let count = scratch_count(plan, warp);
        while scratch.surfaces.len() < count {
            scratch.surfaces.push(self.surface(target.texture.size()));
        }
        let slots = &scratch.surfaces;
        let mut next = 0;
        let mut mask = 0_u8;
        let mut views = self.layers.each_ref().map(|l| &l.view);
        for (layer, range) in plan.sources.iter().enumerate() {
            if range.is_empty() {
                continue;
            }
            let mut cursor = plan.passes(range.clone()).count() % 2;
            draw(
                self.commands,
                &self.pipelines.hdr,
                self.original,
                &slots[next + cursor].view,
                layer as u32,
            );
            for pass in plan.passes(range.clone()) {
                self.effect(
                    &slots[next + cursor],
                    &slots[next + (1 - cursor)].view,
                    pass,
                    false,
                );
                cursor = 1 - cursor;
            }
            debug_assert_eq!(cursor, 0);
            views[layer] = &slots[next].view;
            mask |= 1 << layer;
            next += 1;
        }
        let inputs = if mask == 0 {
            self.original
        } else {
            if scratch
                .composite
                .as_ref()
                .is_none_or(|(previous, _)| *previous != mask)
            {
                scratch.composite = Some((mask, self.bind(views)));
            }
            &scratch.composite.as_ref().expect("initialized above").1
        };
        if plan.master.is_empty() {
            draw(self.commands, &self.pipelines.direct, inputs, display, 0);
            return Some(());
        }
        let mut cursor = next;
        draw(
            self.commands,
            &self.pipelines.hdr,
            inputs,
            &slots[cursor].view,
            4,
        );
        for pass in plan.passes(plan.master.clone()) {
            // With no projector warp the final effect already addresses
            // display pixels. Write BGRA directly instead of a full HDR
            // store followed by an identity texture sample and draw.
            if !warp && pass.end == plan.master.end {
                self.effect(&slots[cursor], display, pass, true);
                return Some(());
            }
            let to = usize::from(cursor == 0);
            self.effect(&slots[cursor], &slots[to].view, pass, false);
            cursor = to;
        }
        draw(
            self.commands,
            &self.pipelines.output,
            &slots[cursor].read,
            display,
            0,
        );
        Some(())
    }
}

// Leave space for decoders and live inputs while resizing viewports.
// One UHD target with five HDR surfaces costs ~380 MiB. Leave room
// alongside it for Preview and thumbnails, or every paint will evict PGM.
// A larger individual target is retained alone.
pub(super) const MAX_TARGETS: usize = 6;
const CACHE_BYTES: u64 = 416 * 1024 * 1024;

fn target_bytes((w, h): (u32, u32), hdr: usize, secondary: bool) -> u64 {
    let alignment = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let row = u64::from(w) * 4;
    let read = row.div_ceil(alignment) * alignment;
    (row * (1 + 2 * hdr as u64) + read * (1 + u64::from(secondary))) * u64::from(h)
}

fn scratch_count(plan: &Plan, warp: bool) -> usize {
    if plan.len == 0 {
        return 0;
    }
    let affected = plan.sources.iter().filter(|r| !r.is_empty()).count();
    if affected == 0 && !warp && plan.passes(plan.master.clone()).nth(1).is_none() {
        return 1;
    }
    (affected + 1).max(2)
}

type Size = [u32; 2];
type Key = (u32, u32);

// The same-size TAKE uses one scratch chain but two independent mappings.
// A desk proxy is always a distinct texture AND a padded readback buffer,
// even when its dimensions happen to match the operator's Preview.
#[derive(Clone, Copy)]
struct Demand {
    active: [(Key, usize); 2],
    count: usize,
    secondary: bool,
}

impl Demand {
    fn new((a, first): (Size, usize), other: Option<(Size, usize)>) -> Self {
        let (b, second) = other.unwrap_or((a, 0));
        let shared = a == b;
        Self {
            active: [
                (a.into(), if shared { first.max(second) } else { first }),
                (b.into(), second),
            ],
            count: if shared { 1 } else { 2 },
            secondary: shared && other.is_some(),
        }
    }

    fn bytes(&self) -> u64 {
        self.active[..self.count]
            .iter()
            .map(|&(size, hdr)| target_bytes(size, hdr, self.secondary))
            .sum()
    }
}

fn proxy_bytes(size: Option<Size>) -> u64 {
    size.map_or(0, |size| target_bytes(size.into(), 0, false))
}

fn valid_grid([w, h]: Size) -> bool {
    w != 0 && h != 0 && u64::from(w) * u64::from(h) <= 8192 * 4320
}

impl super::OffscreenStageRenderer {
    /// Choose a size only for an ordinary, non-output Preview. Supply smaller
    /// tiers in descending order. Never call this for TAKE or a full-size FX
    /// comparison: those pixels belong to the requested grid, even if serial.
    pub fn fit_ordinary_preview(
        program: (&super::StageCompositeParams, Size),
        preview: (&super::StageCompositeParams, Size),
        warp: &super::SliceWarpInput,
        monitor: Option<Size>,
        smaller: impl IntoIterator<Item = Size>,
    ) -> Size {
        let (params, full) = program;
        let (scene, requested) = preview;
        if !valid_grid(full) || !valid_grid(requested) {
            return requested;
        }
        let proxy = proxy_bytes(monitor.filter(|&s| readback::monitor_factor(full, s).is_some()));
        // Avoid evaluating both FX plans in the common, comfortable case.
        const MAX_HDR: usize = 5;
        let upper = Demand::new((full, MAX_HDR), Some((requested, MAX_HDR)));
        if upper.bytes() + proxy <= CACHE_BYTES {
            return requested;
        }
        let a = scratch_count(&Plan::new(params), warp.enabled);
        let b = scratch_count(&Plan::new(scene), warp.enabled);
        let mut without_proxy = None;
        for size in std::iter::once(requested).chain(smaller) {
            if !valid_grid(size) || size[0] > requested[0] || size[1] > requested[1] {
                continue;
            }
            let bytes = Demand::new((full, a), Some((size, b))).bytes();
            if bytes + proxy <= CACHE_BYTES {
                return size;
            }
            if bytes <= CACHE_BYTES && without_proxy.is_none() {
                without_proxy = Some(size);
            }
        }
        // If the proxy itself cannot fit, retain the best Preview that can.
        // Impossible grids still use the original safe, sequential path.
        without_proxy.unwrap_or(requested)
    }
}

/// Only the incoming display and the result are additional targets. The
/// outgoing display and its staging buffer are the normal Program slot.
pub(super) struct TakeTargets {
    cue: wgpu::TextureView,
    pub(super) mixed: wgpu::Texture,
    output: wgpu::TextureView,
    inputs: wgpu::BindGroup,
    cue_inputs: wgpu::BindGroup,
    pub(super) desk: Option<TakeDesk>,
}

// A second small readback, never a second full-size staging buffer. Its
// bindings reference the completed integer blend, NOT the outgoing display.
pub(super) struct TakeDesk {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging: readback::Staging,
    inputs: wgpu::BindGroup,
    factor: u32,
}

impl TakeDesk {
    fn size(&self) -> Size {
        [self.texture.width(), self.texture.height()]
    }
}

impl TakeTargets {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
        slot: &TargetSlot,
    ) -> Self {
        let texture = |label: &'static str, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: slot.texture.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DISPLAY,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let cue = texture("stage-take-cue", wgpu::TextureUsages::TEXTURE_BINDING)
            .create_view(&Default::default());
        let mixed = texture(
            "stage-take-output",
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let cue_inputs = build_stage_bind_group(device, layout, uniform, [&cue; 4], sampler);
        let inputs = build_stage_bind_group(
            device,
            layout,
            uniform,
            [&slot.view, &cue, &slot.view, &cue],
            sampler,
        );
        let output = mixed.create_view(&Default::default());
        Self {
            cue,
            mixed,
            output,
            inputs,
            cue_inputs,
            desk: None,
        }
    }

    fn bytes(&self, key: Key) -> u64 {
        take_bytes(key) + proxy_bytes(self.desk.as_ref().map(TakeDesk::size))
    }
}

fn take_bytes((width, height): Key) -> u64 {
    u64::from(width) * u64::from(height) * 8
}

fn cached_bytes(key: Key, slot: &TargetSlot) -> u64 {
    target_bytes(
        key,
        slot.fx.surfaces.len(),
        slot.secondary_staging.is_some(),
    ) + slot.take.as_ref().map_or(0, |pair| pair.bytes(key))
}

impl super::GpuState {
    /// Decline before touching the current slot or evicting a monitor. Large
    /// 5-surface racks retain the regular paired or serial fallback.
    pub(super) fn prepare_take(
        &mut self,
        size: Size,
        program: &Plan,
        cue: &Plan,
        warp: bool,
        preview: Option<Size>,
        monitor: &mut Option<Size>,
    ) -> bool {
        if !valid_grid(size) || self.pipelines.take.is_none() {
            return false;
        }
        let key: Key = size.into();
        let count = scratch_count(program, warp).max(scratch_count(cue, warp));
        let display = take_bytes(key) + proxy_bytes(preview);
        let required = target_bytes(key, count, false) + display;
        if required > CACHE_BYTES {
            return false;
        }
        // Prioritize the requested candidate over an optional desk view.
        // Account independently even when they have identical dimensions.
        if required + proxy_bytes(*monitor) > CACHE_BYTES {
            *monitor = None;
        }
        let display = display + proxy_bytes(*monitor);
        let required = required + proxy_bytes(*monitor);
        self.serial = self.serial.wrapping_add(1);
        if self
            .monitor
            .as_ref()
            .is_some_and(|slot| Some([slot.texture.width(), slot.texture.height()]) != preview)
        {
            self.monitor = None;
        }
        let mut retained = required;
        if let Some(slot) = self.targets.get_mut(&key) {
            slot.last_used = self.serial;
            slot.secondary_staging = None;
            if let Some(pair) = &mut slot.take
                && pair
                    .desk
                    .as_ref()
                    .is_some_and(|desk| Some(desk.size()) != *monitor)
            {
                pair.desk = None;
            }
            let max = count.max(slot.fx.surfaces.len());
            let total = target_bytes(key, max, false) + display;
            if total <= CACHE_BYTES {
                retained = total;
            } else {
                slot.fx.reset_inputs();
                slot.fx.surfaces.truncate(count);
            }
        }
        // Reserve the future pair and proxy too, even on the very first draw.
        self.trim_cache(&[(key, count)], retained, preview.is_some());
        true
    }

    pub(super) fn take_inputs(&mut self, size: Size, preview: Option<Size>) -> Option<()> {
        if let Some([width, height]) = preview
            && self.monitor.is_none()
        {
            self.monitor = Some(TargetSlot::new(&self.device, width, height, self.serial));
        }
        let slot = self.targets.get_mut(&Key::from(size))?;
        if slot.take.is_none() {
            slot.take = Some(TakeTargets::new(
                &self.device,
                &self.bind_group_layout,
                &self.uniform_buffer,
                &self.layer_sampler,
                slot,
            ));
        }
        Some(())
    }

    pub(super) fn take_desk(&mut self, size: Size, grid: Size) -> Option<()> {
        let factor = readback::monitor_factor(size, grid)?;
        let pair = self.targets.get_mut(&Key::from(size))?.take.as_mut()?;
        let inputs = build_stage_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.uniform_buffer,
            [&pair.output; 4],
            &self.layer_sampler,
        );
        let target = TargetSlot::new(&self.device, grid[0], grid[1], self.serial);
        pair.desk = Some(TakeDesk {
            texture: target.texture,
            view: target.view,
            staging: target.staging_buffer,
            inputs,
            factor,
        });
        Some(())
    }

    pub(super) fn discard_take_desk(&mut self, size: Size) {
        if let Some(pair) = self
            .targets
            .get_mut(&Key::from(size))
            .and_then(|slot| slot.take.as_mut())
        {
            pair.desk = None;
        }
    }

    pub(super) fn submit_take(
        &mut self,
        mut encoder: wgpu::CommandEncoder,
        size: Size,
        mix: u16,
        preview: Option<(Size, u32)>,
    ) -> Option<(
        readback::Pending,
        Option<readback::Pending>,
        Option<readback::Pending>,
    )> {
        use readback::{Kind, RecordedCopy};
        let slot = self.targets.get(&Key::from(size))?;
        let pair = slot.take.as_ref()?;
        draw(
            &mut encoder,
            self.pipelines.take.as_ref()?,
            &pair.inputs,
            &pair.output,
            u32::from(mix),
        );
        // One command buffer for B, dissolve, both reductions and all copies.
        // No host wait or intervening uniform write can split their snapshots.
        let full =
            RecordedCopy::encode(&mut encoder, &pair.mixed, &slot.staging_buffer, Kind::Take);
        let small = if let Some((grid, factor)) = preview {
            let cue = self.monitor.as_ref()?;
            debug_assert_eq!(grid, [cue.texture.width(), cue.texture.height()]);
            draw(
                &mut encoder,
                &self.pipelines.monitor,
                &pair.cue_inputs,
                &cue.view,
                factor,
            );
            Some(RecordedCopy::encode(
                &mut encoder,
                &cue.texture,
                &cue.staging_buffer,
                Kind::Monitor,
            ))
        } else {
            None
        };
        let desk = pair.desk.as_ref().map(|desk| {
            draw(
                &mut encoder,
                &self.pipelines.monitor,
                &desk.inputs,
                &desk.view,
                desk.factor,
            );
            RecordedCopy::encode(
                &mut encoder,
                &desk.texture,
                &desk.staging,
                Kind::TakeMonitor(size),
            )
        });
        let submitted = self.queue.submit(core::iter::once(encoder.finish()))?;
        Some((
            full.map(submitted.clone(), &mut self.pages),
            small.map(|copy| copy.map(submitted.clone(), &mut self.pages)),
            desk.map(|copy| copy.map(submitted, &mut self.pages)),
        ))
    }

    pub(super) fn submit_monitor(
        &mut self,
        [pw, ph]: [u32; 2],
        [width, height]: [u32; 2],
        factor: u32,
    ) -> Option<readback::Pending> {
        let source = self.targets.get_mut(&(pw, ph))?;
        // A single, bounded desk slot, independent of Preview. It is valid
        // for Preview and monitor to have exactly the same pixel dimensions.
        if self
            .monitor
            .as_ref()
            .is_none_or(|m| m.texture.width() != width || m.texture.height() != height)
        {
            self.monitor = Some(TargetSlot::new(&self.device, width, height, self.serial));
        }
        let output = self.monitor.as_mut()?;
        // The factor and destination change with desk layout. Neither is
        // part of this binding; the Program view is stable for the slot.
        let view = &source.view;
        let inputs = source.monitor_inputs.get_or_insert_with(|| {
            build_stage_bind_group(
                &self.device,
                &self.bind_group_layout,
                &self.uniform_buffer,
                [view; 4],
                &self.layer_sampler,
            )
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("voidcast-monitor-encoder"),
            });
        draw(
            &mut encoder,
            &self.pipelines.monitor,
            inputs,
            &output.view,
            factor,
        );
        readback::Pending::submit(
            &self.device,
            &self.queue,
            encoder,
            output,
            readback::Kind::Monitor,
            &mut self.pages,
        )
    }

    // Account for both in-flight draws and the optional proxy before any
    // submission. A missed proxy never sacrifices a Program or a TAKE.
    pub(super) fn prepare_targets(
        &mut self,
        program: &super::StageCompositeParams,
        warp: &super::SliceWarpInput,
        program_size: Size,
        preview: Option<(&super::StageCompositeParams, Size)>,
        monitor: &mut Option<Size>,
    ) -> bool {
        if !valid_grid(program_size) || preview.is_some_and(|(_, s)| !valid_grid(s)) {
            return false;
        }
        // Normal dual-display work takes priority over obsolete TAKE resources.
        for slot in self.targets.values_mut() {
            slot.take = None;
        }
        if preview.is_none() && monitor.is_none() {
            self.monitor = None;
            return true;
        }
        let demand = Demand::new(
            (
                program_size,
                scratch_count(&Plan::new(program), warp.enabled),
            ),
            preview.map(|(scene, size)| (size, scratch_count(&Plan::new(scene), warp.enabled))),
        );
        let required = demand.bytes();
        if required + proxy_bytes(*monitor) > CACHE_BYTES {
            *monitor = None;
        }
        if self
            .monitor
            .as_ref()
            .is_some_and(|slot| Some([slot.texture.width(), slot.texture.height()]) != *monitor)
        {
            self.monitor = None;
        }
        let active = &demand.active[..demand.count];
        let proxy = proxy_bytes(*monitor);
        let mut retained = proxy;
        let mut growing = false;
        for &(key, count) in active {
            let slot = self.targets.get(&key);
            let previous = slot.map_or(0, |t| t.fx.surfaces.len());
            let extra = slot.is_some_and(|t| t.secondary_staging.is_some());
            growing |= slot.is_none() || previous < count || (demand.secondary && !extra);
            retained += target_bytes(key, count.max(previous), demand.secondary || extra);
        }
        // A completed UHD TAKE can leave ~32 MiB of idle readback storage.
        // Free that and stale HDR surfaces before an ordinary small Preview
        // could otherwise evict and recreate the complete Program every tick.
        if retained > CACHE_BYTES {
            for &(key, count) in active {
                if let Some(target) = self.targets.get_mut(&key) {
                    if !demand.secondary || required > CACHE_BYTES {
                        target.secondary_staging = None;
                    }
                    if target.fx.surfaces.len() > count {
                        target.fx.reset_inputs();
                        target.fx.surfaces.truncate(count);
                    }
                }
            }
            retained = required + proxy;
        }
        if required > CACHE_BYTES {
            return false;
        }
        // Reserve both active grids before growing either one. Otherwise a
        // Program resize can evict the oldest cached Preview, only to rebuild
        // it a few microseconds later. The proxy is outside the targets map.
        if growing || (monitor.is_some() && self.monitor.is_none()) {
            self.trim_cache(active, retained, true);
        }
        true
    }

    pub(super) fn reserve_target(
        &mut self,
        key: (u32, u32),
        plan: &Plan,
        warp: bool,
        secondary: bool,
    ) {
        self.serial = self.serial.wrapping_add(1);
        let count = scratch_count(plan, warp);
        let mut extra = secondary;
        let retained = if let Some(slot) = self.targets.get_mut(&key) {
            slot.last_used = self.serial;
            slot.take = None;
            if slot.fx.surfaces.len() >= count && (!secondary || slot.secondary_staging.is_some()) {
                return;
            }
            extra |= slot.secondary_staging.is_some();
            slot.fx.surfaces.len()
        } else {
            0
        };
        let mut total = target_bytes(key, count.max(retained), extra);
        if let Some(proxy) = &self.monitor {
            let bytes = target_bytes((proxy.texture.width(), proxy.texture.height()), 0, false);
            if total + bytes <= CACHE_BYTES {
                total += bytes;
            } else {
                // A standalone allocation (resize, emergency retry) takes
                // priority over a retained optional desk proxy.
                self.monitor = None;
            }
        }
        self.trim_cache(&[(key, count)], total, false);
    }

    fn trim_cache(&mut self, pinned: &[(Key, usize)], mut total: u64, proxy_pinned: bool) {
        let protected = |size: Key| pinned.iter().any(|&(key, _)| size == key);
        let mut entries = pinned.len();
        for (&size, target) in &self.targets {
            if !protected(size) {
                total += cached_bytes(size, target);
                entries += 1;
            }
        }
        // A poster requested after both displays have consumed this tick
        // must not sacrifice the oldest full-size Program for a tiny tile.
        // Never evict a pre-charged proxy: the TAKE submission would have
        // to recreate it after the budget check, even at thumbnail sizes.
        if !proxy_pinned
            && let [(size, _)] = pinned
            && u64::from(size.0) * u64::from(size.1) <= 256 * 144
            && total > CACHE_BYTES
            && let Some(proxy) = &self.monitor
        {
            let bytes = target_bytes((proxy.texture.width(), proxy.texture.height()), 0, false);
            if total - bytes <= CACHE_BYTES {
                self.monitor = None;
                total -= bytes;
            }
        }
        while entries > MAX_TARGETS || (total > CACHE_BYTES && entries > pinned.len()) {
            let Some((&old, _)) = self
                .targets
                .iter()
                .filter(|(k, _)| !protected(**k))
                .min_by_key(|(_, t)| t.last_used)
            else {
                break;
            };
            if entries <= MAX_TARGETS
                && let Some(target) = self.targets.get_mut(&old)
                && let Some(pair) = target.take.take()
            {
                total -= pair.bytes(old);
                continue;
            }
            if entries <= MAX_TARGETS
                && let Some(target) = self.targets.get_mut(&old)
                && target.secondary_staging.take().is_some()
            {
                total -= target_bytes(old, 0, true) - target_bytes(old, 0, false);
                continue;
            }
            if let Some(target) = self.targets.remove(&old) {
                total -= cached_bytes(old, &target);
                entries -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::{OffscreenStageRenderer, SliceWarpInput, StageCompositeParams};

    #[test]
    fn resizing_program_does_not_evict_this_ticks_preview() {
        super::super::tests::with_renderer(|r| {
            if !r.is_gpu_accelerated() {
                return;
            }
            let gpu = r.gpu.as_mut().unwrap();
            gpu.targets.clear();
            // Preview was drawn before five temporary poster targets.
            for i in 0..MAX_TARGETS {
                let w = 64 + i as u32;
                gpu.targets
                    .insert((w, 36), TargetSlot::new(&gpu.device, w, 36, i as u64));
            }
            let preview = gpu.targets[&(64, 36)].texture.clone();
            let scene = StageCompositeParams::default();
            let (a, b) = r.try_render_realtime_pair(
                &scene,
                &scene,
                &SliceWarpInput::default(),
                [128, 72],
                [64, 36],
                None,
            );
            assert!(a.is_some() && b.is_some());
            let gpu = r.gpu.as_mut().unwrap();
            assert_eq!(gpu.targets[&(64, 36)].texture, preview);
            assert!(!gpu.targets.contains_key(&(65, 36)));
            assert_eq!(gpu.targets.len(), MAX_TARGETS);
            gpu.targets.clear();
        });
    }

    #[test]
    fn cue_views_and_source_fx_are_reused_but_not_their_pixels() {
        super::super::tests::with_renderer(|r| {
            if !r.is_gpu_accelerated() {
                return;
            }
            let mut scene = StageCompositeParams::default();
            scene.layers[0].active = true;
            scene.layers[0].fx.punch_zoom = 0.42;
            let warp = SliceWarpInput::default();
            let size = [68, 36];
            let draw = |r: &mut OffscreenStageRenderer, layer| {
                let (a, b) = r.try_render_realtime_pair(
                    &scene,
                    &scene,
                    &warp,
                    size,
                    size,
                    Some((layer, true)),
                );
                (a.unwrap(), b.unwrap())
            };
            let bindings = |r: &OffscreenStageRenderer| {
                let gpu = r.gpu.as_ref().unwrap();
                let fx = &gpu.targets[&(68, 36)].fx;
                (
                    gpu.bind_group.clone(),
                    gpu.cue_binding.clone().unwrap(),
                    fx.composite.clone().unwrap(),
                    fx.cue_composite.clone().unwrap(),
                )
            };
            assert!(r.try_upload_layer_texture(0, 1, 1, &[12, 26, 192, 255]));
            assert!(r.upload_cue_texture(1, 1, &[220, 26, 11, 255]));
            let (red, blue) = draw(r, 0);
            let first = bindings(r);
            assert!(r.upload_cue_texture(1, 1, &[12, 184, 11, 255]));
            let (program, green) = draw(r, 0);
            assert!(red == program && green != blue && green != red);
            assert_eq!(first, bindings(r));

            // Temporarily cueing an inactive row must not resample the
            // previous cue texture in row zero, even after a failed draw.
            assert!(r.with_cue::<()>(Some((1, true)), |_, _| None).is_none());
            let (program, other) = draw(r, 1);
            assert!(program == red && other == red);
            let changed = bindings(r);
            assert_eq!(first.0, changed.0);
            assert_eq!(first.2, changed.2);
            assert_ne!(first.1, changed.1);
            assert_ne!(first.3, changed.3);

            let pixels = [220, 26, 11, 255].repeat(4);
            assert!(r.upload_cue_texture(2, 2, &pixels));
            assert!(r.gpu.as_ref().unwrap().cue_binding.is_none());
            let (program, incoming) = draw(r, 0);
            assert!(program == red && incoming == blue);
            assert!(r.try_promote_cue_texture(0, 2, 2, &pixels));
            assert!(r.gpu.as_ref().unwrap().cue_binding.is_none());
            assert!(r.try_render_realtime(&scene, &warp, size, None) == Some(blue));
            r.clear_layer_texture(0);
            r.release_target(size);
        });
    }

    #[test]
    fn gpu_take_budget_charges_three_displays_but_only_one_full_staging() {
        let charge = |key, surfaces, preview| {
            target_bytes(key, surfaces, false) + take_bytes(key) + proxy_bytes(preview)
        };
        // 65 pixels = 260 bytes padded to 512; 2 extra unpadded BGRA textures.
        assert_eq!(charge((65, 2), 0, None), 2 * (3 * 260 + 512));
        assert_eq!(
            charge((260, 8), 2, Some([65, 2])),
            8 * (3 * 1040 + 1280 + 2 * 2080) + 2 * (260 + 512)
        );
        for size in [(3840, 2160), (4096, 2160), (2160, 4096)] {
            assert!(charge(size, 5, None) > CACHE_BYTES);
            let quarter = Some([size.0 / 4, size.1 / 4]);
            assert!(charge(size, 4, quarter) <= CACHE_BYTES);
        }
    }

    #[test]
    fn gpu_take_small_grid_pins_a_reserved_proxy_under_cache_pressure() {
        super::super::tests::with_renderer(|r| {
            let Some(gpu) = r.gpu.as_mut() else { return };
            // Simulate a near-full cache without allocating hundreds of MiB.
            // Both evictions would fit; a TAKE still owes its proxy to the desk.
            gpu.targets.clear();
            gpu.monitor = Some(TargetSlot::new(&gpu.device, 64, 36, 0));
            let pinned = [((128, 72), 0)];
            let idle = (160, 90);
            let charge = CACHE_BYTES - target_bytes(idle, 0, false) + 1;
            for protect in [true, false] {
                gpu.targets
                    .insert(idle, TargetSlot::new(&gpu.device, idle.0, idle.1, 0));
                gpu.trim_cache(&pinned, charge, protect);
                assert_eq!(gpu.monitor.is_some(), protect);
                assert_eq!(gpu.targets.contains_key(&idle), !protect);
            }
            gpu.targets.clear();
        });
    }

    #[test]
    fn demand_counts_padding_shared_staging_and_distinct_proxy() {
        let size = [65, 2];
        let base = 2 * (260 + 512);
        assert_eq!(proxy_bytes(Some(size)), base);
        assert_eq!(Demand::new((size, 0), None).bytes(), base);
        let take = Demand::new((size, 1), Some((size, 3)));
        assert_eq!(take.bytes(), base + 2 * 512 + 3 * 65 * 2 * 8);
        let pair = Demand::new((size, 0), Some(([64, 2], 0)));
        assert_eq!(pair.bytes() + proxy_bytes(Some(size)), base * 2 + 2 * 512);
        assert_eq!(target_bytes((4096, 2160), 5, false), 405 * 1024 * 1024);
        assert_eq!(
            target_bytes((2160, 4096), 5, false),
            405 * 1024 * 1024 + 262144
        );
    }

    #[test]
    fn proxy_is_optional_under_dci_pressure_and_staging_is_not_free() {
        let mut heavy = StageCompositeParams::default();
        for layer in &mut heavy.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.5;
        }
        let blank = StageCompositeParams::default();
        let warp = super::super::SliceWarpInput::default();
        let tier = |program, preview, monitor| {
            super::super::OffscreenStageRenderer::fit_ordinary_preview(
                (&heavy, program),
                (&heavy, preview),
                &warp,
                monitor,
                [[960, 540], [768, 432], [512, 288]],
            )
        };
        assert_eq!(tier([3840, 2160], [1280, 720], None), [960, 540]);
        assert_eq!(
            tier([3840, 2160], [1280, 720], Some([1920, 1080])),
            [768, 432]
        );
        assert_eq!(
            tier([3840, 2160], [512, 288], Some([1920, 1080])),
            [512, 288]
        );
        assert_eq!(
            tier([3840, 2160], [1280, 720], Some([0, u32::MAX])),
            [960, 540]
        );
        assert_eq!(
            tier([1920, 1080], [1280, 720], Some([960, 540])),
            [1280, 720]
        );
        assert_eq!(
            super::super::OffscreenStageRenderer::fit_ordinary_preview(
                (&heavy, [3840, 2160]),
                (&blank, [1280, 720]),
                &warp,
                Some([1920, 1080]),
                [],
            ),
            [1280, 720]
        );
        assert_eq!(
            super::super::OffscreenStageRenderer::fit_ordinary_preview(
                (&heavy, [4096, 2160]),
                (&heavy, [1280, 675]),
                &warp,
                Some([2048, 1080]),
                [[960, 506], [768, 405], [512, 270]],
            ),
            [512, 270]
        );
    }

    #[test]
    fn unwarped_one_pass_master_saves_one_full_hdr_surface() {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        assert_eq!(scratch_count(&Plan::new(&scene), false), 0);
        scene.fx.punch_zoom = 0.8;
        scene.fx.bloom_intensity = 0.4;
        let plan = Plan::new(&scene);
        assert_eq!(scratch_count(&plan, false), 1);
        assert_eq!(scratch_count(&plan, true), 2);
        let uhd = (3840, 2160);
        assert_eq!(
            target_bytes(uhd, 2, false) - target_bytes(uhd, 1, false),
            66_355_200
        );
        assert_eq!(
            target_bytes(uhd, 1, true) - target_bytes(uhd, 1, false),
            33_177_600
        );
        let preview = target_bytes((960, 540), 1, false);
        assert!(target_bytes(uhd, 5, true) + preview > CACHE_BYTES);
        assert!(target_bytes(uhd, 5, false) + preview <= CACHE_BYTES);
        scene.fx.rgb_shift_enabled = true;
        scene.fx.rgb_shift_px = 6.;
        assert_eq!(scratch_count(&Plan::new(&scene), false), 2);
        for layer in &mut scene.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.3;
        }
        assert_eq!(scratch_count(&Plan::new(&scene), false), 5);
        scene.blackout = true;
        assert_eq!(scratch_count(&Plan::new(&scene), false), 0);
    }
}
