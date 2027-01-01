//! Queue the current Program and Preview before waiting on either one. They
//! share the encoder resources in submission order, but never a mapped buffer.
//! All readbacks are drained on this call; no control or cue crosses a tick.
use std::sync::mpsc;
use std::time::Duration;

use super::{
    GpuState, OffscreenStageRenderer, RenderedFrame, SliceWarpInput, StageCompositeParams,
    TargetSlot, block_on, texture_sizes,
};

const LIVE_TIMEOUT: Duration = Duration::from_secs(1);

type Preview<'a> = (&'a StageCompositeParams, [u32; 2], Option<(usize, bool)>);
type Frame = Option<RenderedFrame>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Primary,
    Secondary,
    Take,
    Monitor,
    TakeMonitor([u32; 2]),
}

impl OffscreenStageRenderer {
    /// Hardware-only Program / Preview draw. A cue replaces just one layer
    /// (index, use uploaded cue media). Never start a costly software retry
    /// on the presentation thread; the caller owns blackout and recovery.
    pub fn try_render_realtime(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        size: [u32; 2],
        cue: Option<(usize, bool)>,
    ) -> Frame {
        let frame = self.submit_realtime(params, warp, size, cue, Kind::Primary)?;
        frame.finish(self.gpu.as_mut()?, LIVE_TIMEOUT)
    }

    /// Render Program first, then the current Preview while the CPU copies
    /// Program. Missing Preview media must not invalidate a good Program.
    /// No second render target is needed for same-size TAKE dissolves.
    pub fn try_render_realtime_pair(
        &mut self,
        params: &StageCompositeParams,
        cue_params: &StageCompositeParams,
        warp: &SliceWarpInput,
        program_size: [u32; 2],
        preview_size: [u32; 2],
        cue: Option<(usize, bool)>,
    ) -> (Frame, Frame) {
        let (program, preview, _) = self.try_render_realtime_monitored(
            params,
            warp,
            program_size,
            Some((cue_params, preview_size, cue)),
            None,
        );
        (program, preview)
    }

    /// Returns (full Program, optional Preview, optional Program monitor).
    /// The monitor is an exact 2x or 4x box reduction of the final BGRA
    /// output, including projection and blackout, never a second composition.
    /// A missing monitor is not a failed Program: the desk may scale it locally.
    pub fn try_render_realtime_monitored(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        program_size: [u32; 2],
        preview: Option<Preview<'_>>,
        monitor_size: Option<[u32; 2]>,
    ) -> (Frame, Frame, Frame) {
        let Some(gpu) = self.gpu.as_mut() else {
            return (None, None, None);
        };
        let mut monitor_size = monitor_size.filter(|&s| monitor_factor(program_size, s).is_some());
        if !gpu.prepare_targets(
            params,
            warp,
            program_size,
            preview.map(|(scene, size, _)| (scene, size)),
            &mut monitor_size,
        ) {
            return (
                self.try_render_realtime(params, warp, program_size, None),
                preview.and_then(|(scene, size, cue)| {
                    self.try_render_realtime(scene, warp, size, cue)
                }),
                None,
            );
        }

        let program = self.submit_realtime(params, warp, program_size, None, Kind::Primary);
        // Read the Program view before Preview can reuse the same target.
        let monitor = monitor_size.filter(|_| program.is_some()).and_then(|size| {
            let factor = monitor_factor(program_size, size)?;
            let frame = self
                .scoped_submission(|r| r.gpu.as_mut()?.submit_monitor(program_size, size, factor));
            if frame.is_none() {
                let gpu = self.gpu.as_mut()?;
                gpu.monitor = None;
                // Validation or OOM may have invalidated a newly created
                // binding. Retry it without evicting the live Program.
                if let Some(slot) = gpu.targets.get_mut(&(program_size[0], program_size[1])) {
                    slot.monitor_inputs = None;
                }
            }
            frame
        });
        let preview = preview.and_then(|(scene, size, cue)| {
            let kind = if program.is_some() && program_size == size {
                Kind::Secondary
            } else {
                Kind::Primary
            };
            self.submit_realtime(scene, warp, size, cue, kind)
        });
        let gpu = self.gpu.as_mut().expect("validated above");
        let program = program.and_then(|f| f.finish(gpu, LIVE_TIMEOUT));
        let preview = preview.and_then(|f| f.finish(gpu, LIVE_TIMEOUT));
        let monitor = monitor.and_then(|f| f.finish(gpu, Duration::from_millis(8)));
        let monitor = monitor.filter(|_| program.is_some());
        (program, preview, monitor)
    }

    /// Hardware-only TAKE of two completed scenes. The caller supplies the same
    /// half-up, 0..=256 eased weight as its reference CPU blend. No operation in
    /// either scene observes the other scene's uniforms, textures or controls.
    ///
    /// None asks the caller to use its existing paired/serial path. On success
    /// the first frame is always full size. A true flag means already blended;
    /// the optional second frame is a box-filtered view of the incoming scene
    /// for the operator only. False means keep dry Program and reject this cue.
    #[allow(clippy::too_many_arguments)]
    pub fn try_render_realtime_take(
        &mut self,
        program: &StageCompositeParams,
        candidate: &StageCompositeParams,
        warp: &SliceWarpInput,
        size: [u32; 2],
        cue: Option<(usize, bool)>,
        mix: u16,
        preview_size: Option<[u32; 2]>,
    ) -> Option<(RenderedFrame, Frame, bool)> {
        self.try_render_realtime_take_monitored(
            program,
            candidate,
            warp,
            size,
            cue,
            mix,
            preview_size,
            None,
        )
        .map(|(full, cue, _, ok)| (full, cue, ok))
    }

    /// Like try_render_realtime_take but also returns a best-effort Program
    /// monitor. The tuple is (full display, incoming Preview, mixed monitor,
    /// did blend). The monitor is reduced *after* integer dissolve rounding.
    /// Grids other than an exact 2x/4x reduction, budget pressure or a dropped map return None
    /// for that monitor only. A rejected cue never returns a mixed monitor.
    #[allow(clippy::too_many_arguments)]
    pub fn try_render_realtime_take_monitored(
        &mut self,
        program: &StageCompositeParams,
        candidate: &StageCompositeParams,
        warp: &SliceWarpInput,
        size: [u32; 2],
        cue: Option<(usize, bool)>,
        mix: u16,
        preview_size: Option<[u32; 2]>,
        monitor_size: Option<[u32; 2]>,
    ) -> Option<(RenderedFrame, Frame, Frame, bool)> {
        let [w, h] = size;
        if mix > 256
            || program.blackout
            || candidate.blackout
            || !self.supports_gpu_size(w, h)
            || u64::from(w) * u64::from(h) > 8192 * 4320
        {
            return None;
        }
        let proxy = match preview_size {
            Some(s) => Some((s, monitor_factor(size, s)?)),
            None => None,
        };
        let gpu = self.gpu.as_mut()?;
        if u64::from(stride(w)) * u64::from(h) > gpu.device.limits().max_buffer_size {
            return None;
        }
        if cue.is_some_and(|(i, media)| {
            i >= 4 || (media && (self.cpu_cue.is_none() || gpu.cue_texture.is_none()))
        }) {
            return Some((
                self.try_render_realtime(program, warp, size, None)?,
                None,
                None,
                false,
            ));
        }
        let a = super::plan::Plan::new(program);
        let b = super::plan::Plan::new(candidate);
        let mut monitor_size = monitor_size.filter(|&s| monitor_factor(size, s).is_some());
        if !gpu.prepare_take(size, &a, &b, warp.enabled, preview_size, &mut monitor_size) {
            return None;
        }
        // Submit A before writing the second uniform snapshot. Its display
        // texture stays intact until both the mix and requested proxy succeed.
        let submitted = self.scoped_submission(|r| {
            let inputs = texture_sizes(&r.cpu_layer_textures, r.layer_use_texture);
            let gpu = r.gpu.as_mut()?;
            let encoder = Self::encode_display(gpu, program, warp, inputs, size, &a, false)?;
            gpu.queue.submit(core::iter::once(encoder.finish()))
        });
        if submitted.is_none() {
            self.release_target(size);
            return None;
        }

        // The optional attachments do not replace Program's display or
        // staging buffer, even if their allocation is rejected.
        let gpu = self.gpu.as_ref()?;
        if (gpu.targets.get(&(w, h))?.take.is_none()
            || (preview_size.is_some() && gpu.monitor.is_none()))
            && self
                .scoped_submission(|r| r.gpu.as_mut()?.take_inputs(size, preview_size))
                .is_none()
        {
            let gpu = self.gpu.as_mut()?;
            gpu.targets.get_mut(&(w, h))?.take = None;
            gpu.monitor = None;
            return None;
        }
        // This is the only optional allocation in the TAKE. A failed proxy
        // must not prevent output or reuse an image from a previous tick.
        if let Some(grid) = monitor_size
            && self
                .gpu
                .as_ref()?
                .targets
                .get(&(w, h))?
                .take
                .as_ref()?
                .desk
                .is_none()
            && self
                .scoped_submission(|r| r.gpu.as_mut()?.take_desk(size, grid))
                .is_none()
        {
            self.gpu.as_mut()?.discard_take_desk(size);
        }

        let mixed = self.scoped_submission(|r| {
            r.with_cue(cue, |r, textures| {
                let inputs = texture_sizes(&r.cpu_layer_textures, textures);
                let gpu = r.gpu.as_mut()?;
                let encoder = Self::encode_display(gpu, candidate, warp, inputs, size, &b, true)?;
                gpu.submit_take(encoder, size, mix, proxy)
            })
        });
        let Some((mixed, small, desk)) = mixed else {
            self.gpu.as_mut()?.monitor = None;
            // A failed map/submission may have poisoned the shared staging
            // slot. Do not reuse it in the fallback.
            self.release_target(size);
            return Some((
                self.try_render_realtime(program, warp, size, None)?,
                None,
                None,
                false,
            ));
        };
        // All three copies were submitted together. Poll that one fence;
        // no second wait (or wait on a subsequent tick) for desk images.
        let gpu = self.gpu.as_mut()?;
        let blended = mixed.finish(gpu, LIVE_TIMEOUT);
        let preview = small.and_then(|pending| pending.collect(gpu, blended.is_some()));
        let monitor = desk.and_then(|pending| pending.collect(gpu, blended.is_some()));
        if proxy.is_some() && preview.is_none() {
            gpu.monitor = None;
            if blended.is_some() {
                let dry = self.scoped_submission(|r| {
                    let gpu = r.gpu.as_mut()?;
                    let slot = gpu.targets.get_mut(&(w, h))?;
                    let encoder = gpu.device.create_command_encoder(&Default::default());
                    Pending::submit(
                        &gpu.device,
                        &gpu.queue,
                        encoder,
                        slot,
                        Kind::Primary,
                        &mut gpu.pages,
                    )
                });
                if let Some(dry) = dry {
                    return Some((
                        dry.finish(self.gpu.as_mut()?, LIVE_TIMEOUT)?,
                        None,
                        None,
                        false,
                    ));
                }
                self.release_target(size);
            }
        } else if let Some(frame) = blended {
            return Some((frame, preview, monitor, true));
        }
        Some((
            self.try_render_realtime(program, warp, size, None)?,
            None,
            None,
            false,
        ))
    }

    fn submit_realtime(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        size: [u32; 2],
        cue: Option<(usize, bool)>,
        kind: Kind,
    ) -> Option<Pending> {
        let [w, h] = size;
        if !self.supports_gpu_size(w, h) || u64::from(w) * u64::from(h) > 8192 * 4320 {
            return None;
        }
        // An absent cue is not a device failure. Keep the live slot cached.
        if cue.is_some_and(|(index, media)| index >= 4 || (media && self.cpu_cue.is_none())) {
            return None;
        }
        let frame = self.scoped_submission(|r| {
            r.with_cue(cue, |renderer, textures| {
                let sizes = texture_sizes(&renderer.cpu_layer_textures, textures);
                Self::submit_gpu(renderer.gpu.as_mut()?, params, warp, sizes, w, h, kind)
            })
        });
        if frame.is_none() {
            self.release_target(size);
        }
        frame
    }

    // Scope each allocation and submission independently. In particular a
    // failed desk downsample must not invalidate an already submitted Program.
    fn scoped_submission<T>(&mut self, submit: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let device = &self.gpu.as_ref()?.device;
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let frame = submit(self);
        let errors = [
            block_on(validation.pop()),
            block_on(internal.pop()),
            block_on(memory.pop()),
        ];
        if errors.iter().any(Option::is_some) {
            // A failed Preview allocation must not keep a bad alternate
            // binding alive on subsequent ticks. Program is already restored.
            self.gpu.as_mut()?.discard_cue_binding();
            return None;
        }
        frame
    }
}

pub(super) fn monitor_factor(source: [u32; 2], size: [u32; 2]) -> Option<u32> {
    let [w, h] = size;
    // Match half-resolution DCI, portrait and long LED walls, not just UHD.
    // The target budget also charges this texture and its padded staging.
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > (4096 * 2160) / 4 {
        return None;
    }
    [2, 4].into_iter().find(|&n| [w * n, h * n] == source)
}

fn stride(width: u32) -> u32 {
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    (width * 4).div_ceil(alignment) * alignment
}

fn staging(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("voidcast-stage-readback"),
        size: u64::from(stride(width)) * u64::from(height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// A second staging allocation can overlap the first host copy with GPU
/// transfer of the remaining rows. It replaces those rows in the first
/// allocation: the combined charge is still exactly pitch * height.
#[derive(Clone)]
pub(super) struct Staging {
    head: wgpu::Buffer,
    tail: Option<(u32, wgpu::Buffer)>,
}

impl Staging {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let split =
            if cfg!(target_os = "windows") && u64::from(width) * u64::from(height) >= 1280 * 720 {
                let info = device.adapter_info();
                info.device_type == wgpu::DeviceType::DiscreteGpu
                    && info.backend == wgpu::Backend::Vulkan
            } else {
                false
            };
        // Pre-faulted destinations copy faster: leave about one third of
        // the rows on the GPU. Without page prep use two equal transfers.
        let first = if !split || height < 2 {
            height
        } else if super::pages::can_prepare(width, height) {
            height * 2 / 3
        } else {
            height / 2
        };
        Self {
            head: staging(device, width, first),
            tail: (first < height).then(|| (first, staging(device, width, height - first))),
        }
    }
}

impl TargetSlot {
    pub(super) fn new(device: &wgpu::Device, width: u32, height: u32, serial: u64) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            last_used: serial,
            fx: Default::default(),
            view: texture.create_view(&Default::default()),
            texture,
            monitor_inputs: None,
            staging_buffer: Staging::new(device, width, height),
            secondary_staging: None,
            take: None,
        }
    }
}

struct Mapping {
    buffer: wgpu::Buffer,
    submitted: wgpu::SubmissionIndex,
    ready: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl Mapping {
    fn new(buffer: wgpu::Buffer, submitted: wgpu::SubmissionIndex) -> Self {
        let (tx, ready) = mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        Self {
            buffer,
            submitted,
            ready,
        }
    }

    fn complete(&self) -> bool {
        matches!(self.ready.try_recv(), Ok(Ok(())))
    }

    fn wait(&self, device: &wgpu::Device, timeout: Duration, shared: bool) -> bool {
        // Another submission may already have delivered this callback.
        // TAKE always drives all sibling maps on its single shared fence.
        if !shared {
            match self.ready.try_recv() {
                Ok(result) => return result.is_ok(),
                Err(mpsc::TryRecvError::Disconnected) => return false,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(self.submitted.clone()),
                timeout: Some(timeout),
            })
            .is_ok()
            && self.complete()
    }

    fn append(&self, width: u32, bgra: &mut Vec<u8>) -> Option<()> {
        let Ok(mapped) = self.buffer.slice(..).get_mapped_range() else {
            self.buffer.unmap();
            return None;
        };
        let row = width as usize * 4;
        let pitch = stride(width) as usize;
        if pitch == row {
            bgra.extend_from_slice(&mapped);
        } else {
            for source in mapped.chunks_exact(pitch) {
                bgra.extend_from_slice(&source[..row]);
            }
        }
        drop(mapped);
        self.buffer.unmap();
        Some(())
    }
}

pub(super) struct Pending {
    prepared: Option<super::pages::Prepared>,
    head: Mapping,
    tail: Option<Mapping>,
    width: u32,
    height: u32,
    kind: Kind,
}

pub(super) struct RecordedCopy {
    buffers: Staging,
    width: u32,
    height: u32,
    kind: Kind,
}

fn record_rows(
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Texture,
    buffer: &wgpu::Buffer,
    row: u32,
) {
    let mut size = source.size();
    let pitch = stride(size.width);
    size.height = (buffer.size() / u64::from(pitch)) as u32;
    let mut from = source.as_image_copy();
    from.origin.y = row;
    encoder.copy_texture_to_buffer(
        from,
        wgpu::TexelCopyBufferInfo {
            buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(size.height),
            },
        },
        size,
    );
}

impl RecordedCopy {
    // A TAKE and its reductions must remain one submission. Both regions
    // are copied on the same encoder and drained under the same fence.
    pub(super) fn encode(
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        buffers: &Staging,
        kind: Kind,
    ) -> Self {
        record_rows(encoder, source, &buffers.head, 0);
        if let Some((row, tail)) = &buffers.tail {
            record_rows(encoder, source, tail, *row);
        }
        Self {
            buffers: buffers.clone(),
            width: source.width(),
            height: source.height(),
            kind,
        }
    }

    pub(super) fn map(
        self,
        submitted: wgpu::SubmissionIndex,
        pages: &mut super::pages::Pages,
    ) -> Pending {
        Pending {
            head: Mapping::new(self.buffers.head, submitted.clone()),
            tail: self
                .buffers
                .tail
                .map(|(_, buffer)| Mapping::new(buffer, submitted)),
            prepared: pages.request(self.width, self.height),
            width: self.width,
            height: self.height,
            kind: self.kind,
        }
    }
}

impl Pending {
    pub(super) fn submit(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        slot: &mut TargetSlot,
        kind: Kind,
        pages: &mut super::pages::Pages,
    ) -> Option<Self> {
        let source = &slot.texture;
        let (width, height) = (source.width(), source.height());
        let buffers = if kind == Kind::Secondary {
            &*slot
                .secondary_staging
                .get_or_insert_with(|| Staging::new(device, width, height))
        } else {
            &slot.staging_buffer
        };
        // Do not register either map until both submissions succeed. No
        // draw or uniform update may intervene, even for a same-size cue.
        let prepared = pages.request(width, height);
        record_rows(&mut encoder, source, &buffers.head, 0);
        let submitted = queue.submit(core::iter::once(encoder.finish()))?;
        let tail = if let Some((row, buffer)) = &buffers.tail {
            let mut extra = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("voidcast-stage-transfer-tail"),
            });
            record_rows(&mut extra, source, buffer, *row);
            let second = queue.submit(core::iter::once(extra.finish()))?;
            Some(Mapping::new(buffer.clone(), second))
        } else {
            None
        };
        Some(Self {
            head: Mapping::new(buffers.head.clone(), submitted),
            tail,
            prepared,
            width,
            height,
            kind,
        })
    }

    pub(super) fn finish(self, gpu: &mut GpuState, timeout: Duration) -> Frame {
        let shared = self.kind == Kind::Take;
        // A split transfer has one total wait budget, not two timeouts.
        let deadline =
            (!shared && self.tail.is_some()).then(|| std::time::Instant::now() + timeout);
        let ready = self.head.wait(&gpu.device, timeout, shared);
        self.read(gpu, ready, deadline)
    }

    fn collect(self, gpu: &mut GpuState, complete: bool) -> Frame {
        let ready = complete && self.head.complete();
        self.read(gpu, ready, None)
    }

    fn read(self, gpu: &mut GpuState, ready: bool, deadline: Option<std::time::Instant>) -> Frame {
        let kind = self.kind;
        let key = (self.width, self.height);
        let result = ready.then(|| self.copy(gpu, deadline)).flatten();
        if result.is_none() {
            // Never publish a partial frame or reuse a failed mapping.
            match kind {
                Kind::Monitor => gpu.monitor = None,
                Kind::TakeMonitor(size) => gpu.discard_take_desk(size),
                _ => {
                    gpu.targets.remove(&key);
                }
            }
        }
        result
    }

    fn copy(self, gpu: &mut GpuState, deadline: Option<std::time::Instant>) -> Frame {
        let mut bgra = self
            .prepared
            .and_then(|p| gpu.pages.claim(p))
            .unwrap_or_default();
        debug_assert!(bgra.is_empty());
        let bytes = self.width as usize * self.height as usize * 4;
        if bgra.try_reserve_exact(bytes).is_err() {
            self.head.buffer.unmap();
            return None;
        }
        self.head.append(self.width, &mut bgra)?;
        if let Some(tail) = self.tail {
            let mapped = match deadline {
                Some(limit) => tail.wait(
                    &gpu.device,
                    limit.saturating_duration_since(std::time::Instant::now()),
                    false,
                ),
                None => tail.complete(),
            };
            if !mapped {
                return None;
            }
            tail.append(self.width, &mut bgra)?;
        }
        (bgra.len() == bytes).then_some(RenderedFrame {
            width: self.width,
            height: self.height,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::with_renderer;
    use super::*;

    #[test]
    fn split_maps_preserve_odd_rows_shared_take_and_retry_after_loss() {
        with_renderer(|r| {
            if !r.is_gpu_accelerated() {
                return;
            }
            let mut scene = StageCompositeParams::default();
            scene.layers[0].active = true;
            let warp = SliceWarpInput::default();
            let cue = Some((0, true));
            for (w, h) in [(128, 79), (131, 77)] {
                let size = [w, h];
                let pixels: Vec<u8> = (0..h)
                    .flat_map(|row| {
                        (0..w).flat_map(move |column| [row as u8, column as u8, 220, 255])
                    })
                    .collect();
                let next: Vec<u8> = (0..h)
                    .flat_map(|row| {
                        (0..w).flat_map(move |column| [100, column as u8, row as u8, 255])
                    })
                    .collect();
                assert!(r.try_upload_layer_texture(0, w, h, &pixels));
                assert!(r.upload_cue_texture(w, h, &next));
                let expected = r.try_render_realtime_pair(&scene, &scene, &warp, size, size, cue);
                let take = r
                    .try_render_realtime_take(&scene, &scene, &warp, size, cue, 109, None)
                    .unwrap();
                assert!(
                    expected.0.is_some()
                        && expected.1.is_some()
                        && expected.0 != expected.1
                        && take.2
                );

                // Force the split even on unified memory, on a tiny test
                // grid, without requiring UHD-capable CI hardware.
                let gpu = r.gpu.as_mut().unwrap();
                let split = |row| {
                    let head = staging(&gpu.device, w, row);
                    let tail = staging(&gpu.device, w, h - row);
                    assert_eq!(
                        head.size() + tail.size(),
                        u64::from(stride(w)) * u64::from(h)
                    );
                    Staging {
                        head,
                        tail: Some((row, tail)),
                    }
                };
                let slot = gpu.targets.get_mut(&(w, h)).unwrap();
                slot.staging_buffer = split(h * 2 / 3);
                slot.secondary_staging = Some(split(h / 2));
                let actual = r.try_render_realtime_pair(&scene, &scene, &warp, size, size, cue);
                assert!(actual == expected);
                let mixed = r
                    .try_render_realtime_take(&scene, &scene, &warp, size, cue, 109, None)
                    .unwrap();
                assert!(mixed == take);

                // Simulate a lost tail callback. The partly assembled frame
                // cannot escape. The next tick must use fresh staging.
                let mut pending = r
                    .submit_realtime(&scene, &warp, size, None, Kind::Primary)
                    .unwrap();
                pending.tail.as_mut().unwrap().ready = mpsc::channel().1;
                let gpu = r.gpu.as_mut().unwrap();
                assert!(pending.finish(gpu, LIVE_TIMEOUT).is_none());
                assert!(!gpu.targets.contains_key(&(w, h)));
                assert!(r.try_render_realtime(&scene, &warp, size, None) == expected.0);
                r.release_target(size);
            }
            r.clear_layer_texture(0);
            r.clear_cue_texture();
        });
    }
}
