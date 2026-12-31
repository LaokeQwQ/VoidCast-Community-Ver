//! An operator-only drum transport. There is no reference from the workspace,
//! output routing, scene history, or the MIDI router to this player.
use super::*;
use crate::real_midi::{DrumPhrase, DrumState};
use crate::workspace::StudioMode;
use voidcast_native::renderer::{FxKind, FxRack};

pub(super) struct Rehearsal {
    generation: u64,
    drum: DrumState,
}

impl Rehearsal {
    fn matches(&self, ws: &StudioWorkspace) -> bool {
        self.generation == ws.arena.project_generation && self.drum.same_patch(&ws.arena.drum)
    }
}

impl GpuPreviewPipeline {
    fn rehearsal_allowed(&self, ws: &StudioWorkspace) -> bool {
        let a = &ws.arena;
        ws.mode == StudioMode::Authoring
            && !a.take_active
            && a.take_target.is_none()
            && !a.freeze_hold
            && !a.blackout
            && !a.global_bypass
            && !a.show_test_card
            && !a.show_midi_map
            && a.midi_learn_armed.is_none()
            && a.audition.draft.is_none()
            && !a.audition.next_beat
            && !a.piano_flash.strobe
            && a.knobs[4].value <= 0.08
            && a.bpm.is_finite()
            && a.bpm > 0.
            && self.program_retry.is_none()
            && self.preview_retry.is_none()
            && self.media_notice.is_none()
            && !self.waiting_for_scene()
            && !self.holding_for_media_failure()
    }

    pub(crate) fn audition_phrase(&mut self, ws: &StudioWorkspace, phrase: &DrumPhrase) -> bool {
        self.stop_phrase_audition();
        if !self.rehearsal_allowed(ws) {
            return false;
        }
        let mut drum = ws.arena.drum.blank_patch();
        // This player may accept edits, but cannot occupy a live shelf slot.
        if !drum.start_rehearsal(phrase) {
            return false;
        }
        self.install_rehearsal(ws, drum);
        true
    }

    fn install_rehearsal(&mut self, ws: &StudioWorkspace, drum: DrumState) {
        self.retire_preview();
        self.phrase_preview = Some(Box::new(Rehearsal {
            generation: ws.arena.project_generation,
            drum,
        }));
    }

    /// The desk advances its independent hand voices first. Never inject
    /// events into Program, advance the private loop twice or mix two racks.
    pub(crate) fn sync_phrase_hands(&mut self, ws: &StudioWorkspace, hands: &DrumState) -> bool {
        self.sync_phrase_voices(ws, hands, false)
    }

    pub(crate) fn sync_phrase_voices(
        &mut self,
        ws: &StudioWorkspace,
        hands: &DrumState,
        hold_dry: bool,
    ) -> bool {
        let live = &ws.arena.drum;
        if !self.rehearsal_allowed(ws) || std::ptr::eq(live, hands) {
            self.stop_phrase_audition();
            return false;
        }
        let sounding = hands.manual_active();
        if let Some(player) = self.phrase_preview.as_mut() {
            if !player.matches(ws) || !player.drum.copy_preview_hands(hands) {
                self.stop_phrase_audition();
                return false;
            }
            if !sounding && !hold_dry && player.drum.loop_step().is_none() {
                self.stop_phrase_audition();
            }
        } else if sounding {
            let mut drum = live.blank_patch();
            if !drum.copy_preview_hands(hands) {
                return false;
            }
            self.install_rehearsal(ws, drum);
        } else {
            // Idle sync must not allocate a player or retire a selected cue.
            return live.accepts_preview_hands(hands);
        }
        true
    }

    pub(crate) fn phrase_preview_drum(&self) -> Option<&DrumState> {
        self.phrase_preview.as_ref().map(|player| &player.drum)
    }

    /// Edit only a running private player. Leave its last monitor image in
    /// place until the next draw; never launch a player just because the
    /// operator changed a cell or asked for a variation.
    pub(crate) fn update_phrase_audition(
        &mut self,
        ws: &StudioWorkspace,
        phrase: &DrumPhrase,
    ) -> bool {
        let updated = self.rehearsal_allowed(ws)
            && self
                .phrase_preview
                .as_mut()
                .is_some_and(|player| player.matches(ws) && player.drum.update_rehearsal(phrase));
        if !updated {
            self.stop_phrase_audition();
        }
        updated
    }

    pub(crate) fn stop_phrase_audition(&mut self) {
        if self.phrase_preview.take().is_some() {
            self.retire_preview();
        }
    }

    pub(crate) fn phrase_auditioning(&self) -> bool {
        self.phrase_preview.is_some()
    }

    pub(crate) fn phrase_preview_step(&self) -> Option<usize> {
        self.phrase_preview_drum()?.loop_step()
    }

    pub(crate) fn advance_phrase_audition(&mut self, ws: &StudioWorkspace, dt: f32) {
        let Some(player) = &self.phrase_preview else {
            return;
        };
        if !self.rehearsal_allowed(ws) || !player.matches(ws) || !dt.is_finite() || dt < 0. {
            self.stop_phrase_audition();
            return;
        }
        if let Some(player) = &mut self.phrase_preview {
            player.drum.advance_with_bpm(dt, ws.arena.bpm);
        }
    }

    pub(super) fn phrase_plan(
        &mut self,
        ws: &StudioWorkspace,
        program: &StageCompositeParams,
        mut dry_fx: FxChainInput,
        ready: bool,
    ) -> Option<PreviewPlan> {
        let player = self.phrase_preview.as_ref()?;
        if !ready || !self.rehearsal_allowed(ws) || !player.matches(ws) {
            self.stop_phrase_audition();
            return None;
        }
        // Reuse the Program layers after media gating and paused-source
        // correction. Never re-run selection, lyric binding or source history.
        player.drum.apply_fx(&mut dry_fx);
        let scene = StageCompositeParams {
            fx: dry_fx,
            ..*program
        };
        // If a routed clip or authored rack would add a strobe, yield the
        // monitor instead of changing the artist's rack in either scene.
        let flashes = |rack: &FxRack| rack.as_slice().iter().any(|op| op.kind == FxKind::Strobe);
        if scene.fx.strobe_enabled
            || flashes(&scene.fx.rack)
            || flashes(&scene.fx.performance)
            || scene
                .layers
                .iter()
                .any(|layer| layer.active && (flashes(&layer.clip_fx) || flashes(&layer.fx.rack)))
        {
            self.stop_phrase_audition();
            return None;
        }
        Some(PreviewPlan {
            scene,
            size: self.preview_size(),
            cue: None,
            ordinary: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::DrumTail;

    fn pixels(image: &Option<Arc<RenderImage>>) -> &[u8] {
        image.as_ref().unwrap().as_bytes(0).unwrap()
    }

    #[test]
    fn phrase_monitor_replaces_live_strikes_without_touching_outputs_or_selection() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = 0.4;
        ws.arena.drum.keyboard(6, 127);
        let live = ws.arena.drum.clone();
        let selected = ws.arena.selected_clip;
        let mut p = GpuPreviewPipeline::new();
        p.output_tick(&ws, 0.5, true);
        let program = pixels(&p.program_image).to_vec();
        let selected_image = pixels(&p.preview_image).to_vec();
        assert!(p.cue_ready(&ws));

        // Only the independent performance is active on the monitor.
        let phrase = DrumPhrase::single(0, 0, 127).unwrap();
        assert!(p.audition_phrase(&ws, &phrase));
        assert!(p.preview_image.is_none());
        assert!(!p.cue_ready(&ws));
        p.output_tick(&ws, 0.5, true);
        assert!(p.phrase_auditioning());
        assert!(pixels(&p.program_image) == program);
        assert!(!Arc::ptr_eq(
            p.program_image.as_ref().unwrap(),
            p.preview_image.as_ref().unwrap()
        ));
        let mut expected = p.base_scene(&ws, 0.5, None, None);
        let mut reference = DrumState::default();
        reference.midi(0, 127);
        reference.apply_fx(&mut expected.fx);
        assert_eq!(expected.fx.color_flow, 0.);
        assert!(p.scene(&ws, 0.5, None, None).fx.color_flow > 0.);
        let target = p.preview_size();
        let warp = p.renderer.slice_warp();
        let frame = p.draw_frame(&expected, &warp, target, None).unwrap();
        assert!(pixels(&p.preview_image) == frame.bgra);
        assert!(pixels(&p.preview_image) != selected_image);
        assert_eq!(ws.arena.drum, live);
        assert_eq!(ws.arena.selected_clip, selected);
        let shown = p.preview_image.clone().unwrap();
        p.stop_phrase_audition();
        p.stop_phrase_audition();
        assert!(p.preview_image.is_none());
        assert_eq!(
            p.pending_drops
                .iter()
                .filter(|f| Arc::ptr_eq(&shown, f))
                .count(),
            1
        );
        p.output_tick(&ws, 0.5, true);
        assert!(pixels(&p.preview_image) == selected_image);
        assert!(p.cue_ready(&ws));

        // Simulate a forced TAKE after the last UI check. The display-only
        // frame must never be used as a transition destination.
        assert!(p.audition_phrase(&ws, &phrase));
        ws.start_take_transition();
        assert!(ws.arena.take_active);
        ws.arena.take_mix = 1.;
        p.output_tick(&ws, 0.5, true);
        assert!(!p.phrase_auditioning());
        assert!(pixels(&p.program_image) == pixels(&p.preview_image));
        assert!(pixels(&p.program_image) != program);
        assert_eq!(ws.arena.drum, live);
    }

    #[test]
    fn phrase_clock_copies_only_the_patch_tracks_bpm_and_refuses_unsafe_changes() {
        let mut ws = StudioWorkspace::new();
        ws.arena.selected_clip = None;
        ws.arena.bpm = 120.;
        let drum = &mut ws.arena.drum;
        drum.tail = DrumTail::Long;
        let mut config = drum.config(2);
        config.strength = 25;
        drum.set_config(2, config);
        assert!(drum.set_effect(2, Some(crate::fx::FRAME_ZOOM)));
        assert!(drum.set_effect(5, Some(3)));
        let live_phrase = DrumPhrase::single(1, 0, 127).unwrap();
        assert!(drum.launch_phrase(&live_phrase, 1, false));
        assert!(drum.launch_phrase(&live_phrase, 2, true));
        drum.keyboard(4, 110);
        let snapshot = drum.clone();
        let mut p = GpuPreviewPipeline::new();
        let phrase = DrumPhrase::single(2, 0, 127).unwrap();
        assert!(p.audition_phrase(&ws, &phrase));
        let private = &p.phrase_preview.as_ref().unwrap().drum;
        assert_eq!(private.config(2), config);
        assert_eq!(private.tail, DrumTail::Long);
        assert_eq!(private.effect(2), Some(crate::fx::FRAME_ZOOM));
        assert_eq!(private.queued_phrase(), None);
        assert!(private.level(2) > 0.);
        assert_eq!(private.level(1), 0.);
        assert_eq!(private.level(4), 0.);
        assert_eq!(p.phrase_preview_step(), Some(0));
        p.advance_phrase_audition(&ws, 0.125);
        assert_eq!(p.phrase_preview_step(), Some(1));
        ws.arena.bpm = 60.;
        p.advance_phrase_audition(&ws, 0.25);
        assert_eq!(p.phrase_preview_step(), Some(2));
        let bad = phrase.with_step(5, 13, 20).unwrap();
        assert!(!p.audition_phrase(&ws, &bad));
        assert_eq!(p.phrase_preview_step(), None);
        assert_eq!(ws.arena.drum, snapshot);
        assert_eq!(ws.arena.selected_clip, None);
        assert!(p.audition_phrase(&ws, &phrase));
        p.program_size = [3840, 2160];
        let base = p.base_scene(&ws, 0., None, None);
        let plan = p.phrase_plan(&ws, &base, base.fx, true).unwrap();
        assert_eq!(plan.size, [PREVIEW_WIDTH, PREVIEW_HEIGHT]);
        assert!(!plan.ordinary && plan.cue.is_none());
        assert!(!plan.scene.fx.performance.is_empty());
        assert_eq!(plan.scene.layers, base.layers);
        let mut strobe = base.fx;
        assert!(strobe.rack.push(3, 1., 0.1, 0., BlendModeGpu::Alpha));
        assert!(p.phrase_plan(&ws, &base, strobe, true).is_none());
        assert!(!p.phrase_auditioning());
        assert_eq!(ws.arena.drum, snapshot);
    }

    #[test]
    fn phrase_edits_keep_fractional_phase_and_never_start_or_retarget_program() {
        use crate::real_midi::DrumVariation;

        let mut p = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.arena.bpm = 120.;
        assert!(ws.arena.drum.set_effect(5, Some(3)));
        let original = DrumPhrase::single(2, 12, 90).unwrap();
        assert!(ws.arena.drum.launch_phrase(&original, 1, false));
        ws.arena.drum.keyboard(7, 96);
        let live = ws.arena.drum.clone();
        let selected = ws.arena.selected_clip;
        let edited = original.with_step(0, 2, 124).unwrap();
        let softer = edited.variant(DrumVariation::HalfStrength).unwrap();

        let image = bgra_bytes_to_render_image(1, 1, vec![1, 2, 3, 255]).unwrap();
        p.preview_image = Some(image.clone());
        assert!(!p.update_phrase_audition(&ws, &edited));
        assert!(!p.phrase_auditioning());
        assert!(Arc::ptr_eq(p.preview_image.as_ref().unwrap(), &image));
        assert!(p.audition_phrase(&ws, &original));
        p.advance_phrase_audition(&ws, 0.1875); // 1½ sixteenths at 120 BPM
        let shown = bgra_bytes_to_render_image(1, 1, vec![4, 5, 6, 255]).unwrap();
        p.preview_image = Some(shown.clone());
        let program = bgra_bytes_to_render_image(1, 1, vec![7, 8, 9, 255]).unwrap();
        p.program_image = Some(program.clone());
        for change in [&edited, &softer] {
            assert!(p.update_phrase_audition(&ws, change));
            assert_eq!(p.phrase_preview_step(), Some(1));
            let player = &p.phrase_preview.as_ref().unwrap().drum;
            assert!(player.matches_phrase(change));
            assert_eq!(player.level(0), 0.);
            assert!(Arc::ptr_eq(p.preview_image.as_ref().unwrap(), &shown));
            assert!(!p.cue_ready(&ws));
        }

        // The remaining half-step takes 125ms at the new tempo. Rounding
        // to a step boundary or re-launching would miss this strike.
        ws.arena.bpm = 60.;
        p.advance_phrase_audition(&ws, 0.09375);
        assert_eq!(p.phrase_preview_step(), Some(1));
        p.advance_phrase_audition(&ws, 0.03125);
        assert_eq!(p.phrase_preview_step(), Some(2));
        let amount = p.phrase_preview.as_ref().unwrap().drum.level(0);
        assert!((amount - 62. / 127.).abs() < 0.001);
        let rejected = edited.with_step(5, 6, 127).unwrap();
        assert!(!p.update_phrase_audition(&ws, &rejected));
        assert!(p.preview_image.is_none() && !p.phrase_auditioning());
        assert!(!p.update_phrase_audition(&ws, &edited));
        assert!(Arc::ptr_eq(p.program_image.as_ref().unwrap(), &program));
        assert_eq!(ws.arena.drum, live);
        assert_eq!(ws.arena.selected_clip, selected);

        assert!(p.audition_phrase(&ws, &original));
        ws.arena.drum.clear();
        assert!(ws.arena.drum.set_effect(0, Some(crate::fx::FRAME_ZOOM)));
        assert!(!p.update_phrase_audition(&ws, &edited));
        assert!(!p.phrase_auditioning());
        assert!(p.audition_phrase(&ws, &original));
        ws.arena.take_active = true;
        assert!(!p.update_phrase_audition(&ws, &edited));
        ws.arena.take_active = false;
        assert!(!p.update_phrase_audition(&ws, &edited));
        assert!(!p.phrase_auditioning());
    }

    #[test]
    fn private_hands_render_on_the_monitor_and_merge_once_without_restarting_the_loop() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.bpm = 120.;
        // Two pads and a phrase share one zoom operation, never three passes.
        for pad in [0, 1] {
            assert!(ws.arena.drum.set_effect(pad, Some(crate::fx::FRAME_ZOOM)));
        }
        ws.arena.drum.keyboard(6, 127);
        let live = ws.arena.drum.clone();
        let mut hands = live.blank_patch();
        let mut p = GpuPreviewPipeline::new();
        p.output_tick(&ws, 0.5, true);
        let before = pixels(&p.program_image).to_vec();
        let cue = p.preview_image.as_ref().unwrap().clone();
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert!(!p.phrase_auditioning());
        assert!(Arc::ptr_eq(&cue, p.preview_image.as_ref().unwrap()));

        hands.keyboard(0, 74);
        hands.mouse_hold(1, 52);
        hands.midi(2, 99);
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert!(p.phrase_auditioning() && p.phrase_preview_step().is_none());
        assert!(!p.cue_ready(&ws));
        let check = |p: &mut GpuPreviewPipeline, reference: &DrumState| {
            p.output_tick(&ws, 0.5, true);
            assert!(pixels(&p.program_image) == before);
            assert_eq!(ws.arena.drum, live);
            assert_eq!(ws.arena.selected_clip, Some((0, 1)));
            let mut expected = p.base_scene(&ws, 0.5, None, None);
            reference.apply_fx(&mut expected.fx);
            assert_eq!(expected.fx.performance.as_slice().len(), 1);
            assert_eq!(expected.fx.color_flow, 0.);
            let warp = p.renderer.slice_warp();
            let target = p.preview_size();
            let frame = p.draw_frame(&expected, &warp, target, None).unwrap();
            assert!(pixels(&p.preview_image) == frame.bgra);
            assert!(!p.phrase_preview_drum().unwrap().recall_ready());
        };
        check(&mut p, &hands);
        let phrase = DrumPhrase::single_hold(0, 0, 16, 112).unwrap();
        assert!(p.audition_phrase(&ws, &phrase));
        p.advance_phrase_audition(&ws, 0.1875);
        hands.advance_with_bpm(0.1875, ws.arena.bpm);
        let snapshot = hands.clone();
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert_eq!(hands, snapshot);
        assert_eq!(p.phrase_preview_step(), Some(1));
        let mut reference = hands.clone();
        reference.midi(0, 112);
        check(&mut p, &reference);
        p.advance_phrase_audition(&ws, 0.0625);
        hands.silence_practice();
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert_eq!(p.phrase_preview_step(), Some(2));
        let player = p.phrase_preview_drum().unwrap();
        assert!(!player.manual_active() && player.level(0) > 0.);
        p.stop_phrase_audition();
        hands.midi(3, 120);
        assert!(p.sync_phrase_hands(&ws, &hands));
        hands.advance(2.);
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert!(!p.phrase_auditioning() && p.preview_image.is_none());
        p.output_tick(&ws, 0.5, true);
        assert!(p.cue_ready(&ws));
        assert_eq!(ws.arena.drum, live);
    }

    #[test]
    fn private_hands_reject_live_auto_loops_strobe_and_stale_projects() {
        let mut p = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        assert!(ws.arena.drum.set_effect(5, Some(3)));
        ws.arena.drum.keyboard(4, 77);
        let live = ws.arena.drum.clone();
        let safe = DrumPhrase::single(0, 1, 80).unwrap();
        let mut hands = live.blank_patch();
        hands.mouse_hold(3, 90);
        assert!(p.sync_phrase_hands(&ws, &hands));
        assert!(!p.sync_phrase_hands(&ws, &ws.arena.drum));
        assert!(!p.phrase_auditioning());
        let invalid: &[fn(&mut DrumState)] = &[
            |d| d.automatic(1, 84),
            |d| d.arm_loop(),
            |d| {
                d.arm_loop();
                d.midi(1, 96);
            },
            |d| {
                d.arm_loop();
                d.midi(1, 96);
                d.stop_loop();
            },
            |d| {
                assert!(d.launch_phrase(&DrumPhrase::single(0, 0, 64).unwrap(), 1, false));
            },
            |d| d.keyboard(5, 96),
            |d| d.tail = DrumTail::Short,
            |d| {
                assert!(d.set_effect(3, Some(2)));
            },
            |d| {
                let mut config = d.config(0);
                config.strength = 19;
                d.set_config(0, config);
            },
        ];
        for setup in invalid {
            let mut input = live.blank_patch();
            setup(&mut input);
            assert!(!p.sync_phrase_hands(&ws, &input));
            assert!(p.audition_phrase(&ws, &safe));
            assert!(!p.sync_phrase_hands(&ws, &input));
            assert!(!p.phrase_auditioning());
        }
        assert!(p.sync_phrase_hands(&ws, &hands));
        ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
        assert!(!p.sync_phrase_hands(&ws, &hands));
        assert!(!p.phrase_auditioning());
        ws.arena.show_test_card = true;
        assert!(!p.sync_phrase_hands(&ws, &hands));
        ws.arena.show_test_card = false;
        p.advance_phrase_audition(&ws, 0.1);
        assert!(!p.phrase_auditioning());
        assert_eq!(ws.arena.drum, live);
    }

    #[test]
    fn phrase_preemption_never_arms_a_delayed_restart() {
        let mut p = GpuPreviewPipeline::new();
        let phrase = DrumPhrase::single(0, 0, 127).unwrap();
        let gates: &[fn(&mut StudioWorkspace)] = &[
            |w| w.mode = StudioMode::OnAir,
            |w| w.arena.freeze_hold = true,
            |w| w.arena.blackout = true,
            |w| w.arena.global_bypass = true,
            |w| w.arena.show_test_card = true,
            |w| w.arena.show_midi_map = true,
            |w| w.arena.midi_learn_armed = Some("fader".into()),
            |w| w.arena.audition.draft = Some(Default::default()),
            |w| w.arena.audition.next_beat = true,
            |w| w.arena.take_active = true,
            |w| w.arena.take_target = Some((0, 0)),
            |w| w.arena.bpm = f32::NAN,
            |w| w.arena.piano_flash.strobe = true,
            |w| w.arena.knobs[4].value = 1.,
        ];
        for gate in gates {
            let mut ws = StudioWorkspace::new();
            assert!(p.audition_phrase(&ws, &phrase));
            gate(&mut ws);
            p.advance_phrase_audition(&ws, 0.);
            assert!(!p.phrase_auditioning());
            assert!(!p.audition_phrase(&ws, &phrase));
        }
        let mut ws = StudioWorkspace::new();
        assert!(p.audition_phrase(&ws, &phrase));
        ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
        p.advance_phrase_audition(&ws, 0.1);
        assert!(!p.phrase_auditioning());
        assert!(p.audition_phrase(&ws, &phrase));
        assert!(ws.arena.drum.set_effect(0, Some(3)));
        p.advance_phrase_audition(&ws, 0.01);
        assert!(!p.phrase_auditioning());
        assert!(ws.arena.drum.set_effect(0, None));
        p.advance_phrase_audition(&ws, 0.01);
        assert!(!p.phrase_auditioning());
        assert!(p.audition_phrase(&ws, &phrase));
        p.media_notice = Some("test".into());
        p.advance_phrase_audition(&ws, 0.);
        assert!(!p.phrase_auditioning());
        p.media_notice = None;
        assert!(p.audition_phrase(&ws, &phrase));
        p.reset_media();
        assert!(p.phrase_preview_step().is_none());
    }
}
