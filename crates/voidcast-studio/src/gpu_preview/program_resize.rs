//! Program changes happen off-air. Keep the old targets usable until both
//! hardware allocation/readback and saving the preference have succeeded.
use super::{quality, GpuPreviewPipeline, SliceWarpInput, StageCompositeParams, HERO_SIZE};
use crate::workspace::{monitor_size, valid_program_size};

impl GpuPreviewPipeline {
    /// Cheap enough to use when painting size choices. Only the legacy
    /// resolution has an explicit software fallback.
    pub fn supports_program_size(&self, size: [u32; 2]) -> bool {
        size == HERO_SIZE
            || (valid_program_size(size) && self.renderer.supports_gpu_size(size[0], size[1]))
    }

    /// Run the actual GPU pipeline with scoped device errors. Do not merely
    /// check limits: a valid texture size can still exhaust HDR scratch space.
    /// The renderer retains the successful target for the first real frame.
    pub(crate) fn prepare_program_size(&mut self, size: [u32; 2]) -> bool {
        if size == HERO_SIZE {
            return true;
        }
        if !self.supports_program_size(size) {
            return false;
        }
        let ready = self
            .renderer
            .try_render_realtime(
                &StageCompositeParams::default(),
                &SliceWarpInput::default(),
                size,
                None,
            )
            .is_some_and(|frame| {
                [frame.width, frame.height] == size
                    && frame.bgra.len() == (size[0] * size[1] * 4) as usize
            });
        if !ready {
            self.discard_program_size(size);
        }
        ready
    }

    pub(crate) fn discard_program_size(&mut self, size: [u32; 2]) {
        if size != self.program_size {
            self.renderer.release_target(size);
        }
    }

    /// Adaptive Preview uses a finite set of targets *per aspect ratio*.
    /// Retire those too, or typing different banner widths grows the GPU
    /// cache indefinitely. A new Program may reuse a previous Preview slot.
    pub(super) fn release_previous_targets(&mut self, next: [u32; 2]) {
        let old = self.program_size;
        for size in std::iter::once(old).chain(quality::SIZES.map(|tier| monitor_size(old, tier))) {
            if size != next {
                self.renderer.release_target(size);
            }
        }
    }
}
