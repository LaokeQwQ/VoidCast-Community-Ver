//! A receipt for the published image, not a second copy of its pixels.
//! Frame delivery, decoder polling, envelope advancement and cue preparation
//! still run at the desk/output rate, even for a slower capture or film clip.
use super::*;

#[derive(Default)]
pub(super) struct Program {
    image: Option<gpui::ImageId>,
    scene: Box<StageCompositeParams>,
    warp: SliceWarpInput,
    monitor: Option<[u32; 2]>,
}

impl Program {
    pub(super) fn invalidate(&mut self) {
        self.image = None;
    }

    // A slot number survives seeks, source replacement and lyric changes.
    // Uploads can happen between compose calls. Consult the published
    // receipt, not the desk's current mutes or its compositing order.
    pub(super) fn invalidate_layer(&mut self, index: usize) {
        if self.scene.layers[index].active {
            self.invalidate();
        }
    }

    /// On a miss, stage the inputs. Only a successful draw can commit them.
    pub(super) fn prepare(
        &mut self,
        image: Option<&RenderImage>,
        scene: Option<&StageCompositeParams>,
        warp: SliceWarpInput,
        monitor: Option<[u32; 2]>,
    ) -> bool {
        let Some(scene) = scene else {
            self.invalidate();
            return false;
        };
        // Only texture-backed sources with no clocked passes reach here.
        // Modulation has already been applied to transforms and FX values;
        // compare those exactly, not the raw signals they were derived from.
        let mut inputs = *scene;
        inputs.time_sec = 0.;
        inputs.beat_phase = 0.;
        inputs.fft_low = 0.;
        inputs.fft_mid = 0.;
        inputs.fft_high = 0.;
        for layer in &mut inputs.layers {
            // Only normalize the receipt, never the actual render or Preview.
            // Reopening a muted strip changes active, even for the same slot.
            // Master FX (including effects from pads) are already resolved.
            if scene_gate::layer_visible(layer, scene.crossfader) {
                layer.playhead = 0.;
            } else {
                *layer = LayerRenderInput::default();
            }
        }
        if image.is_some_and(|img| self.image == Some(img.id))
            && self.warp == warp
            && self.monitor == monitor
            && *self.scene == inputs
        {
            return true;
        }
        self.invalidate();
        *self.scene = inputs;
        self.warp = warp;
        self.monitor = monitor;
        false
    }

    /// Even on a cache hit the next decoded frame needs the resident Program
    /// target. Budget Preview against that target before skipping the draw.
    pub(super) fn schedule<'a>(
        program: Option<&'a StageCompositeParams>,
        reused: bool,
        preview: Option<&mut PreviewPlan>,
        size: [u32; 2],
        warp: &SliceWarpInput,
        monitor: Option<[u32; 2]>,
    ) -> Option<&'a StageCompositeParams> {
        let scene = program?;
        if let Some(next) = preview.filter(|_| size != HERO_SIZE) {
            next.fit_cache(scene, size, warp, monitor);
        }
        (!reused).then_some(scene)
    }

    pub(super) fn publish(&mut self, image: Option<&RenderImage>) {
        self.image = image.map(|img| img.id);
    }
}

fn clocked(fx: &FxChainInput) -> bool {
    fx.strobe_enabled
        || fx.glitch_tear != 0.
        || fx.beat_refraction != 0.
        || fx.color_flow != 0.
        || fx.edge_glow != 0.
        || fx.beat_blinds != 0.
        || fx.ink_tide != 0.
        || fx.orbit_twist != 0.
        || fx.rack.uses_clock()
        || fx.performance.uses_clock()
}

impl GpuPreviewPipeline {
    pub(super) fn texture_scene(&self, scene: &StageCompositeParams) -> bool {
        if scene.preview_shader.is_some()
            || scene.transition_mix != 0.
            || !scene.crossfader.is_finite()
            || (!scene.global_bypass && clocked(&scene.fx))
        {
            return false;
        }
        let mut picture = false;
        for (index, layer) in scene.layers.iter().enumerate() {
            if layer.active && !layer.opacity.is_finite() {
                return false;
            }
            if !scene_gate::layer_visible(layer, scene.crossfader) {
                continue;
            }
            if self.active_tex_slots[index].is_none()
                || !self.renderer.layer_use_texture(index)
                || (!scene.global_bypass && (layer.clip_fx.uses_clock() || clocked(&layer.fx)))
            {
                return false;
            }
            picture = true;
        }
        picture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_requires_the_exact_image_warp_proxy_and_final_controls() {
        let image = bgra_bytes_to_render_image(1, 1, vec![0, 0, 0, 255]).unwrap();
        let other = bgra_bytes_to_render_image(1, 1, vec![0, 0, 0, 255]).unwrap();
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let mut saved = Program::default();
        let mut warp = SliceWarpInput::default();
        let monitor = Some([960, 540]);
        assert!(!saved.prepare(Some(&image), Some(&scene), warp, monitor));
        assert!(!saved.prepare(Some(&image), Some(&scene), warp, monitor));
        saved.publish(Some(&image));
        scene.layers[0].playhead = 0.25;
        scene.layers[3].scale = 0.4;
        scene.time_sec = 0.25;
        scene.fft_low = 1.;
        assert!(saved.prepare(Some(&image), Some(&scene), warp, monitor));
        scene.layers[0].scale = 1.1;
        assert!(!saved.prepare(Some(&image), Some(&scene), warp, monitor));
        saved.publish(Some(&image));
        assert!(!saved.prepare(Some(&other), Some(&scene), warp, monitor));
        saved.publish(Some(&other));
        warp.enabled = true;
        assert!(!saved.prepare(Some(&other), Some(&scene), warp, monitor));
        saved.publish(Some(&other));
        assert!(!saved.prepare(Some(&other), Some(&scene), warp, None));
        saved.publish(Some(&other));
        saved.invalidate();
        assert!(!saved.prepare(Some(&other), Some(&scene), warp, None));
    }

    #[test]
    fn receipt_uses_physical_slots_and_the_last_published_visibility() {
        let image = bgra_bytes_to_render_image(1, 1, vec![10, 20, 30, 255]).unwrap();
        let mut scene = StageCompositeParams::default();
        scene.layer_order.swap(0, 1);
        scene.layers[0].active = true;
        scene.layers[1].active = true;
        scene.layers[1].bypassed = true;
        let mut saved = Program::default();
        let hit = |saved: &mut Program, scene: &StageCompositeParams| {
            saved.prepare(Some(&image), Some(scene), SliceWarpInput::default(), None)
        };
        assert!(!hit(&mut saved, &scene));
        saved.publish(Some(&image));
        saved.invalidate_layer(1);
        scene.layers[1].scale = 1.4;
        assert!(hit(&mut saved, &scene));
        saved.invalidate_layer(0);
        assert!(!hit(&mut saved, &scene));
        saved.publish(Some(&image));

        // A pad can alter the master even if it supplies no pixels itself.
        scene.fx.punch_zoom = 0.25;
        assert!(!hit(&mut saved, &scene));
        saved.publish(Some(&image));
        scene.layers[1].bypassed = false;
        assert!(!hit(&mut saved, &scene));
        saved.publish(Some(&image));
        // Mute, upload, then unmute before compose: same scene, new pixels.
        saved.invalidate_layer(1);
        assert!(!hit(&mut saved, &scene));
        saved.publish(Some(&image));
        scene.layer_order.swap(0, 1);
        assert!(!hit(&mut saved, &scene));
    }

    fn setup() -> (GpuPreviewPipeline, StudioWorkspace) {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.arena.selected_clip = None;
        ws.arena.global_bypass = true;
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        ws.clip_matrix.layer_opacity[0] = 1.;
        let mut pipe = GpuPreviewPipeline::new();
        pipe.set_live_input(Some((0, 1, 1, Arc::new(vec![230, 0, 0, 255]))));
        (pipe, ws)
    }

    #[test]
    fn new_desk_reuses_a_still_with_master_fx_but_respects_both_rotation_lfos() {
        let mut ws = StudioWorkspace::new();
        assert!(!ws.arena.global_bypass);
        assert_eq!(ws.arena.knobs[0].mod_source, ModSource::Fft);
        assert_eq!(ws.arena.knobs[4].mod_source, ModSource::Bpm);
        let mut pipe = GpuPreviewPipeline::new();
        pipe.set_live_input(Some((1, 1, 1, Arc::new(vec![80, 40, 190, 255]))));
        pipe.output_tick(&ws, 0., false);
        let still = pipe.program_image.clone().unwrap();
        let scene = pipe.scene(&ws, 0., None, None);
        assert!(scene.layers[1].active && !scene.global_bypass && !scene.fx.rack.is_empty());
        ws.arena.beat_phase = 0.72;
        pipe.output_tick(&ws, 0.24, false);
        assert!(Arc::ptr_eq(&still, pipe.program_image.as_ref().unwrap()));

        ws.arena.knobs[6].mod_source = ModSource::Lfo;
        pipe.output_tick(&ws, 0.50, false);
        let global = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&global, &still));
        ws.arena.knobs[6].mod_source = ModSource::None;
        ws.arena.layer_strips[1].mod_rotation = ModSource::Lfo;
        pipe.output_tick(&ws, 0.75, false);
        let local = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&local, &global));
        pipe.output_tick(&ws, 1., false);
        assert!(!Arc::ptr_eq(&local, pipe.program_image.as_ref().unwrap()));
    }

    #[test]
    fn muted_generator_does_not_block_a_still_or_leak_into_a_take() {
        let (mut pipe, mut ws) = setup();
        ws.arena.global_bypass = false;
        ws.trigger_clip_live(1, 0).unwrap();
        ws.arena.selected_clip = None;
        ws.arena.layer_strips[1].bypassed = true;
        pipe.output_tick(&ws, 0., false);
        let still = pipe.program_image.clone().unwrap();
        let scene = pipe.scene(&ws, 0., None, None);
        assert!(scene.layers[1].active && scene.layers[1].source_time_sec.is_some());
        assert!(pipe.texture_scene(&scene));
        ws.arena.layer_strips[1].bypassed = false;
        ws.clip_matrix.layer_opacity[1] = 0.;
        ws.arena.layer_strips[1].mod_rotation = ModSource::Lfo;
        pipe.output_tick(&ws, 0.4, false);
        assert!(Arc::ptr_eq(&still, pipe.program_image.as_ref().unwrap()));

        // At either hard stop the other bus is silent, not one step before.
        ws.clip_matrix.layer_opacity[1] = 1.;
        for (bus, stop, almost) in [
            (CrossfaderBus::A, 1., 0.9999),
            (CrossfaderBus::B, 0., 0.0001),
        ] {
            ws.arena.layer_strips[1].bus = bus;
            ws.arena.crossfader = stop;
            assert!(pipe.texture_scene(&pipe.scene(&ws, 0.5, None, None)));
            ws.arena.crossfader = almost;
            assert!(!pipe.texture_scene(&pipe.scene(&ws, 0.6, None, None)));
        }
        ws.arena.crossfader = 0.5;
        ws.arena.layer_strips[1].bypassed = true;
        ws.arena.selected_clip = Some((1, 1));
        ws.arena.take_active = true;
        ws.arena.take_mix = 0.5;
        pipe.output_tick(&ws, 0.8, false);
        assert!(pipe.program_reuse.image.is_none());
        assert!(!Arc::ptr_eq(&still, pipe.program_image.as_ref().unwrap()));
    }

    #[test]
    fn hidden_capture_and_decoder_keep_uploading_but_only_visible_writes_invalidate() {
        use crate::playback::column_tests::Mailbox;

        let (mut pipe, mut ws) = setup();
        ws.place_slot_media(1, 8, "still.mov".into(), "Still".into(), "video".into(), (1, 1))
            .unwrap();
        ws.trigger_clip_live(1, 8).unwrap();
        ws.arena.selected_clip = None;
        let decoder = Mailbox::open(&mut pipe.playback, &ws, (1, 8));
        decoder.deliver();
        ws.arena.layer_strips[0].bypassed = true;
        pipe.output_tick(&ws, 0., false);
        let still = pipe.program_image.clone().unwrap();
        assert_eq!(pipe.active_tex_slots[1], Some((1, 8)));

        // A capture disconnect, reconnect and same-slot refresh all happen
        // off screen, including uploads between successive output ticks.
        pipe.set_live_input(None);
        pipe.sync_workspace_media(&ws);
        assert!(pipe.active_tex_slots[0].is_none());
        for red in [100, 220] {
            pipe.set_live_input(Some((0, 1, 1, Arc::new(vec![0, 0, red, 255]))));
            pipe.sync_workspace_media(&ws);
            assert!(pipe.texture_upload_pending);
            pipe.output_tick(&ws, red as f32 / 1000., false);
            assert!(Arc::ptr_eq(&still, pipe.program_image.as_ref().unwrap()));
        }

        ws.arena.layer_strips[0].bypassed = false;
        ws.clip_matrix.layer_opacity[1] = 0.;
        pipe.output_tick(&ws, 0.3, false);
        let revealed = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&still, &revealed));
        decoder.deliver();
        pipe.sync_workspace_media(&ws);
        assert!(pipe.texture_upload_pending);
        pipe.output_tick(&ws, 0.4, false);
        assert!(Arc::ptr_eq(&revealed, pipe.program_image.as_ref().unwrap()));

        // Compare against an uncached draw with a fresh copy of the latest
        // capture. A missed upload while muted must not resurrect the blue frame.
        pipe.set_live_input(Some((0, 1, 1, Arc::new(vec![0, 0, 220, 255]))));
        pipe.output_tick(&ws, 0.5, false);
        let fresh = pipe.program_image.as_ref().unwrap();
        assert!(!Arc::ptr_eq(&revealed, fresh));
        assert!(revealed.as_bytes(0).unwrap() == fresh.as_bytes(0).unwrap());
    }

    #[test]
    fn immutable_capture_reuses_pixels_but_never_hides_a_replacement_or_blackout() {
        let (mut pipe, mut ws) = setup();
        pipe.output_tick(&ws, 0., false);
        let a = pipe.program_image.clone().unwrap();
        pipe.remember_presented();
        for t in 1..=6 {
            pipe.output_tick(&ws, t as f32 / 60., false);
            assert!(Arc::ptr_eq(pipe.program_image.as_ref().unwrap(), &a));
            assert!(!pipe.program_fault() && pipe.pending_drops.is_empty());
        }
        // New storage, same input row and dimensions, uploaded outside compose.
        pipe.set_live_input(Some((0, 1, 1, Arc::new(vec![0, 0, 230, 255]))));
        pipe.sync_workspace_media(&ws);
        pipe.output_tick(&ws, 0.25, false);
        let b = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(a.as_bytes(0) != b.as_bytes(0));
        assert_eq!(
            pipe.pending_drops
                .iter()
                .filter(|old| old.id == a.id)
                .count(),
            1
        );
        ws.arena.master_opacity = 0.5;
        pipe.output_tick(&ws, 0.3, false);
        let dim = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&dim, &b));
        ws.arena.freeze_hold = true;
        ws.arena.blackout = true;
        pipe.output_tick(&ws, 0.4, false);
        assert!(pipe.program_black());
        ws.arena.blackout = false;
        pipe.output_tick(&ws, 0.5, false);
        assert!(Arc::ptr_eq(pipe.program_image.as_ref().unwrap(), &dim));
        ws.arena.freeze_hold = false;
        pipe.output_tick(&ws, 0.6, false);
        assert!(!Arc::ptr_eq(pipe.program_image.as_ref().unwrap(), &dim));
        assert!(!pipe.program_black() && !pipe.program_fault());
    }

    #[test]
    #[ignore = "real GPU and UHD buffers; run serially in release with --nocapture"]
    fn gpu_repeated_uhd_capture_matches_forced_draws() {
        let (mut pipe, mut ws) = setup();
        assert!(pipe.is_gpu_accelerated(), "requires a hardware adapter");
        let size = [3840, 2160];
        assert!(ws.set_program_size(size));
        let pixels = [145, 30, 210, 255].repeat(3840 * 2160);
        let source = Arc::new(pixels);
        let draw = |pipe: &mut GpuPreviewPipeline, tick: u32| {
            pipe.set_live_input(Some((0, size[0], size[1], source.clone())));
            let t = Instant::now();
            pipe.output_tick(&ws, tick as f32 / 60., false);
            let elapsed = t.elapsed();
            assert!(!pipe.program_fault() && !pipe.program_black());
            (elapsed, pipe.program_image.clone().unwrap())
        };
        let (_, mut last) = draw(&mut pipe, 0);
        let mut hits = Vec::new();
        let mut misses = Vec::new();
        for i in 0..36 {
            let (hit, cached) = draw(&mut pipe, i * 2 + 1);
            assert!(Arc::ptr_eq(&last, &cached));
            pipe.program_reuse.invalidate();
            let (miss, fresh) = draw(&mut pipe, i * 2 + 2);
            assert!(!Arc::ptr_eq(&cached, &fresh));
            let expected = fresh.as_bytes(0).unwrap();
            assert_eq!(expected.len(), 3840 * 2160 * 4);
            assert!(cached.as_bytes(0).unwrap() == expected, "stale cached frame");
            assert!(pipe.pending_drops.is_empty(), "unpresented frame retained");
            last = fresh;
            if i >= 4 {
                hits.push(hit);
                misses.push(miss);
            }
        }
        for (label, mut timings) in [("cache", hits), ("draw", misses)] {
            timings.sort();
            eprintln!("UHD same capture · {label} · n={} p50={:.3} ms p95={:.3} ms",
                timings.len(),timings[16].as_secs_f64()*1e3,timings[30].as_secs_f64()*1e3);
        }
    }

    // Four affected sources need five HDR surfaces. At 3840x2160 the
    // 1280x720 Preview would evict Program; 960x540 fits with the proxy.
    fn detail_case() -> (StageCompositeParams, PreviewPlan) {
        let mut scene = StageCompositeParams::default();
        for layer in &mut scene.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.35;
        }
        let mut next = PreviewPlan {
            scene,
            size: [1280, 720],
            cue: None,
            ordinary: true,
        };
        next.scene.master_opacity = 0.75;
        (scene, next)
    }

    #[test]
    fn detail_preview_keeps_its_budget_between_repeated_uhd_frames() {
        let mut saved = Program::default();
        let mut image = None;
        let warp = SliceWarpInput::default();
        let monitor = Some([960, 540]);
        for tick in 0..6 {
            let (mut scene, mut next) = detail_case();
            scene.time_sec = tick as f32 / 60.;
            if tick % 2 == 0 {
                saved.invalidate(); // next decoded frame at 30 fps
            }
            let reused = saved.prepare(image.as_deref(), Some(&scene), warp, monitor);
            assert_eq!(reused, tick % 2 == 1);
            let draw = Program::schedule(
                Some(&scene), reused, Some(&mut next), [3840, 2160], &warp, monitor,
            );
            assert_eq!(next.size, [960, 540]);
            assert_eq!(draw.is_some(), !reused);
            if !reused {
                image = bgra_bytes_to_render_image(1, 1, vec![tick, 0, 0, 255]);
                saved.publish(image.as_deref());
            }
        }
        // A held Program (no requested draw) must not restrict Preview.
        let (_, mut next) = detail_case();
        assert!(Program::schedule(
            None, false, Some(&mut next), [3840, 2160], &warp, monitor,
        ).is_none());
        assert_eq!(next.size, [1280, 720]);
    }

    #[test]
    #[ignore = "requires a hardware GPU and UHD buffers; run serially"]
    fn gpu_detail_preview_keeps_its_grid_between_repeated_uhd_frames() {
        let mut pipe = GpuPreviewPipeline::new();
        assert!(pipe.is_gpu_accelerated(), "requires a hardware adapter");
        pipe.program_size = [3840, 2160];
        let warp = SliceWarpInput::default();
        let monitor = Some([960, 540]);
        let mut previous = None;
        for (tick, reused) in [false, true, false].into_iter().enumerate() {
            let (scene, mut next) = detail_case();
            if !reused {
                let pixels = if tick == 0 { [245, 0, 0, 255] } else { [0, 0, 245, 255] };
                for layer in 0..4 {
                    assert!(pipe.renderer.try_upload_layer_texture(layer, 1, 1, &pixels));
                }
            }
            let draw = Program::schedule(
                Some(&scene), reused, Some(&mut next), pipe.program_size, &warp, monitor,
            );
            let (main, preview, _) = pipe.draw_monitors(draw, Some(next), &warp, monitor);
            assert_eq!(main.is_some(), !reused);
            let frame = preview.unwrap();
            assert_eq!([frame.width, frame.height], [960, 540]);
            if let Some(old) = previous {
                assert_eq!(frame.bgra == old, reused);
            }
            previous = Some(frame.bgra);
        }
    }

    #[test]
    fn blackout_drains_video_uploads_without_drawing_the_source() {
        let (mut pipe, mut ws) = setup();
        ws.arena.blackout=true;
        for color in [4, 8, 12] {
            pipe.set_live_input(Some((0,1,1,Arc::new(vec![color,0,0,255]))));
            pipe.sync_workspace_media(&ws);
            assert!(pipe.texture_upload_pending);
            pipe.output_tick(&ws, (color as f32)/12., false);
            assert!(pipe.program_black());
            assert!(!pipe.texture_upload_pending);
        }
        ws.arena.blackout=false;
        pipe.output_tick(&ws,1.1,false);
        assert!(!pipe.program_black());
    }

    #[test]
    fn background_uploads_do_not_replace_a_static_program() {
        let (mut pipe, ws) = setup();
        pipe.output_tick(&ws, 0., false);
        let before = pipe.program_image.clone().unwrap();
        // Simulate off-screen preview uploads while PGM is already reusable.
        for frame in 1..=3 {
            pipe.texture_upload_pending = true;
            pipe.output_tick(&ws, frame as f32 * 0.1, false);
            assert!(!pipe.texture_upload_pending);
            assert!(Arc::ptr_eq(&before,pipe.program_image.as_ref().unwrap()));
        }
    }

    #[test]
    fn generators_and_clocked_passes_do_not_borrow_a_texture_receipt() {
        let (mut pipe, mut ws) = setup();
        pipe.sync_workspace_media(&ws);
        ws.arena.global_bypass = false;
        let mut scene = pipe.scene(&ws, 0., None, None);
        scene.fx = FxChainInput::default();
        assert!(pipe.texture_scene(&scene));
        scene.transition_mix = 0.5;
        assert!(!pipe.texture_scene(&scene));
        scene.transition_mix = 0.;
        scene.preview_shader = Some(StarterShader::TestBars);
        assert!(!pipe.texture_scene(&scene));
        scene.preview_shader = None;
        scene.fx.edge_glow = 0.6;
        assert!(!pipe.texture_scene(&scene));
        scene.fx.edge_glow = 0.;
        scene.layers[0].fx.strobe_enabled = true;
        assert!(!pipe.texture_scene(&scene));
        scene.layers[0].fx.strobe_enabled = false;
        scene.layers[1].active = true;
        assert!(!pipe.texture_scene(&scene));
        scene.layers[1].bypassed = true;
        assert!(pipe.texture_scene(&scene));
        scene.layers[0].opacity = 0.;
        assert!(!pipe.texture_scene(&scene)); // no visible texture left
    }
}
