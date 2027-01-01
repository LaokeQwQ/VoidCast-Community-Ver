//! The fifth texture is a cue buffer, not an additional stage layer.
//! The renderer is synchronous: leases are restored before the next frame.
use super::*;

impl GpuState {
    fn input_binding(&self) -> wgpu::BindGroup {
        build_stage_bind_group(
            &self.device,
            &self.bind_group_layout,
            &self.uniform_buffer,
            self.layer_textures.each_ref().map(|l| &l.view),
            &self.layer_sampler,
        )
    }

    pub(super) fn rebind_inputs(&mut self) {
        // Replacing a Program texture can change both sets of views.
        self.cue_binding = None;
        for target in self.targets.values_mut() {
            target.fx.reset_inputs();
        }
        self.bind_group = self.input_binding();
    }

    pub(super) fn discard_cue_binding(&mut self) {
        if self.cue_binding.take().is_some() {
            for target in self.targets.values_mut() {
                target.fx.discard_cue_inputs();
            }
        }
    }

    // The textures have just been exchanged. Alternate the two bindings,
    // not their pixels; same-size decoder writes preserve the views. Cache
    // only the current cue row and drop its references on a source change.
    fn exchange_inputs(&mut self, layer: usize) {
        if self.cue_binding.as_ref().is_none_or(|(i, _)| *i != layer) {
            self.discard_cue_binding();
            self.cue_binding = Some((layer, self.input_binding()));
        }
        let (_, alternate) = self.cue_binding.as_mut().expect("binding prepared above");
        std::mem::swap(&mut self.bind_group, alternate);
        for target in self.targets.values_mut() {
            target.fx.exchange_inputs();
        }
    }
}

impl OffscreenStageRenderer {
    /// Render a generator-only scene, independent of live input and stage warp.
    pub fn render_procedural(
        &mut self,
        scene: &StageCompositeParams,
        width: u32,
        height: u32,
    ) -> RenderedFrame {
        self.render_composite_internal(scene, &SliceWarpInput::default(), [false; 4], width, height)
    }

    /// Upload a new Preview frame without mutating any Program texture.
    pub fn upload_cue_texture(&mut self, width: u32, height: u32, bgra: &[u8]) -> bool {
        self.upload_cue(width, height, TextureUpload::Borrowed(bgra))
    }

    /// Upload a tightly packed file frame to Preview, not Program.
    pub fn upload_decoded_cue_texture(
        &mut self,
        width: u32,
        height: u32,
        bgra: &Arc<Vec<u8>>,
    ) -> bool {
        self.upload_cue(width, height, TextureUpload::Decoded(bgra))
    }

    fn upload_cue(&mut self, width: u32, height: u32, src: TextureUpload<'_>) -> bool {
        let limit = self.texture_limit();
        if src.resident(&self.cpu_cue, width, height)
            && self.gpu.as_ref().is_none_or(|gpu| {
                gpu.cue_texture
                    .as_ref()
                    .is_some_and(|bound| (bound.width, bound.height) == (width, height))
            })
        {
            return true;
        }
        let Some(bgra) = src.store(&mut self.cpu_cue, width, height, limit) else {
            self.clear_cue_texture();
            return false;
        };
        if let Some(gpu) = &mut self.gpu {
            if let Some(slot) = &gpu.cue_texture
                && slot.width == width
                && slot.height == height
            {
                write_layer_texture_bytes(&gpu.queue, &slot.texture, width, height, bgra);
            } else {
                gpu.discard_cue_binding();
                gpu.cue_texture = Some(create_layer_texture(
                    &gpu.device,
                    &gpu.queue,
                    4,
                    width,
                    height,
                    bgra,
                ));
            }
        }
        true
    }

    /// Move an already uploaded Preview frame to Program. A matching pad
    /// alone is insufficient: a seek, relink or new decoder frame may have
    /// superseded the Preview pixels. A miss leaves both bindings intact.
    pub fn try_promote_cue_texture(
        &mut self,
        layer: usize,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> bool {
        let Some((w, h, pixels)) = &self.cpu_cue else {
            return false;
        };
        if layer >= self.layer_use_texture.len()
            || (*w, *h) != (width, height)
            // Slice pointer equality includes length. Equal bytes from a
            // different allocation still qualify after a decoder restart.
            || (!std::ptr::eq(pixels.as_slice(), bgra) && pixels.as_slice() != bgra)
        {
            return false;
        }
        self.exchange_cue(layer);
        self.layer_use_texture[layer] = true;
        self.clear_cue_texture();
        true
    }

    pub fn clear_cue_texture(&mut self) {
        self.cpu_cue = None;
        if let Some(gpu) = &mut self.gpu {
            gpu.discard_cue_binding();
            gpu.cue_texture = None;
        }
    }

    pub(super) fn texture_limit(&self) -> u32 {
        self.gpu
            .as_ref()
            .map_or(8192, |gpu| gpu.device.limits().max_texture_dimension_2d)
    }

    fn exchange_cue(&mut self, layer: usize) {
        std::mem::swap(&mut self.cpu_layer_textures[layer], &mut self.cpu_cue);
        if let Some(gpu) = &mut self.gpu {
            std::mem::swap(
                &mut gpu.layer_textures[layer],
                gpu.cue_texture.as_mut().expect("uploaded cue"),
            );
            gpu.exchange_inputs(layer);
        }
    }

    /// Render a would-be TAKE of one clip, preserving all four Program sources.
    /// For generators or FX pads, explicitly silence the media on that row.
    /// A missing media cue must never reveal a placeholder or old frame.
    pub fn render_cue(
        &mut self,
        params: &StageCompositeParams,
        warp: &SliceWarpInput,
        layer: usize,
        media: bool,
        size: [u32; 2],
    ) -> Option<RenderedFrame> {
        self.with_cue(Some((layer, media)), |renderer, textures| {
            Some(renderer.render_composite_internal(params, warp, textures, size[0], size[1]))
        })
    }

    /// Restore the original bindings even when a hardware draw returns None.
    pub(super) fn with_cue<T>(
        &mut self,
        cue: Option<(usize, bool)>,
        render: impl FnOnce(&mut Self, [bool; 4]) -> Option<T>,
    ) -> Option<T> {
        let mut textures = self.layer_use_texture;
        let Some((layer, media)) = cue else {
            return render(self, textures);
        };
        *textures.get_mut(layer)? = media;
        if media {
            self.cpu_cue.as_ref()?;
            self.exchange_cue(layer);
        }
        let frame = render(self, textures);
        if media {
            self.exchange_cue(layer);
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::with_renderer;
    use super::*;

    #[test]
    fn promotion_moves_only_the_exact_preview_frame_and_consumes_it_once() {
        with_renderer(|r| {
            let old = [245, 60, 30, 255];
            let pixels = [10, 50, 220, 255].repeat(6);
            let mut newer = pixels.clone();
            *newer.last_mut().unwrap() -= 1;
            assert!(r.try_upload_layer_texture(0, 1, 1, &old));
            assert!(r.upload_cue_texture(3, 2, &pixels));
            let cue_ptr = r.cpu_cue.as_ref().unwrap().2.as_ptr();
            let mut scene = StageCompositeParams::default();
            scene.layers[0].active = true;
            let warp = SliceWarpInput::default();
            let expected = r.render_cue(&scene, &warp, 0, true, [64, 32]).unwrap();

            assert!(!r.try_promote_cue_texture(4, 3, 2, &pixels));
            assert!(!r.try_promote_cue_texture(0, 2, 3, &pixels));
            assert!(!r.try_promote_cue_texture(0, 3, 2, &newer));
            assert_eq!(r.cpu_layer_textures[0].as_ref().unwrap().2.as_slice(), old);
            assert_eq!(r.cpu_cue.as_ref().unwrap().2.as_ptr(), cue_ptr);

            r.set_layer_use_texture(0, false);
            assert!(r.try_promote_cue_texture(0, 3, 2, &pixels));
            assert!(r.layer_use_texture(0));
            assert_eq!(
                r.cpu_layer_textures[0].as_ref().unwrap().2.as_ptr(),
                cue_ptr
            );
            assert!(r.cpu_cue.is_none());
            assert!(!r.try_promote_cue_texture(0, 3, 2, &pixels));
            assert!(r.render_cue(&scene, &warp, 0, true, [64, 32]).is_none());
            let actual = r.render_composite_with_warp(&scene, &warp, 64, 32);
            assert!(actual == expected);
            r.clear_layer_texture(0);
        });
    }
}
