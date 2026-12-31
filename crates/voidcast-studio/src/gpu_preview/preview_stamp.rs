//! Evidence that the candidate was actually drawn. Input readiness alone
//! cannot identify the image still displayed between two output ticks.
use super::*;
use crate::workspace::{ClipPlayMode, StudioMode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    File,
    Shader(u8),
    Effect(EffectClipKind),
    Lyrics(usize),
}

// A copy-only receipt, never a second frame, GPU resource, rack or workspace.
// Continuous playback and beat modulation are not new launch identities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    image: gpui::ImageId,
    project: u64,
    layer_order: [u8; 4],
    key: Key,
    generation: u64,
    media_epoch: u64,
    video_gain_pct: Option<u16>,
    source: Source,
    play_mode: ClipPlayMode,
    studio: StudioMode,
    take: bool,
    take_serial: u64,
    program_size: [u32; 2],
    live_layer: Option<u16>,
}

impl Stamp {
    pub(super) fn current(pipe: &GpuPreviewPipeline, ws: &StudioWorkspace) -> Option<Self> {
        let arena = &ws.arena;
        let key = arena.selected_clip?;
        if arena.show_test_card
            || arena.audition.draft.is_some()
            || pipe.phrase_auditioning()
            || arena.take_target != arena.take_active.then_some(key)
        {
            return None;
        }
        let slot = ws.clip_matrix.slot(key.0, key.1)?;
        if slot.audio_input.is_some() || !slot.has_media || slot.offline_path.is_some() {
            return None;
        }
        let source = if let Some(visual) = &slot.lyrics {
            // The binding checks text, style, target, size and upload. Still
            // require the selected row and an image drawn from that binding.
            pipe.lyric_preview_binding(ws)?;
            Source::Lyrics(visual.selected_line)
        } else if let Some(fx) = slot.effect_clip {
            Source::Effect(fx)
        } else if slot.media_path.is_some() {
            Source::File
        } else {
            Source::Shader(slot.shader_kind?)
        };
        Some(Self {
            image: pipe.preview_image.as_ref()?.id,
            project: arena.project_generation,
            layer_order: ws.layer_indices(),
            key,
            generation: slot.transport.generation,
            media_epoch: slot.transport.media_epoch,
            video_gain_pct: slot.transport.video_gain_pct,
            source,
            play_mode: arena.clip_play_mode,
            studio: ws.mode,
            take: arena.take_active,
            take_serial: ws.take_serial(),
            program_size: arena.program_size(),
            live_layer: pipe.live_stage_layer(ws),
        })
    }

    pub(super) fn targets(self, key: Key) -> bool {
        self.key == key
    }
}

impl GpuPreviewPipeline {
    // A manual lyric frame must never grant TAKE permission, even when
    // Program and Preview share a matching on-air texture.
    pub(crate) fn lyric_preview_matches(&self, ws: &StudioWorkspace) -> bool {
        !self.program_fault()
            && self.ordinary_preview.is_some_and(|stamp| {
                matches!(stamp.source, Source::Lyrics(_))
                    && Stamp::current(self, ws) == Some(stamp)
            })
    }

    /// Strict TAKE entry check. This is not preview planning or display logic.
    /// A transition changes the monitor mode before the first dissolve draw;
    /// its ongoing safety checks must continue to use cue_ready independently.
    pub(crate) fn ordinary_preview_matches(&self, ws: &StudioWorkspace) -> bool {
        self.ordinary_preview.is_some_and(|stamp| {
            !matches!(stamp.source, Source::Lyrics(_)) && Stamp::current(self, ws) == Some(stamp)
        }) && self.cue_ready(ws)
    }

    /// Output rendering can be on another clock. Leave exactly the just-approved
    /// preview visible until the first mixed frame, never for TAKE permission.
    pub(crate) fn monitor_preview_matches(&self, ws: &StudioWorkspace) -> bool {
        let (Some(previous), Some(current)) = (self.ordinary_preview, Stamp::current(self, ws))
        else {
            return false;
        };
        if matches!(current.source, Source::Lyrics(_)) {
            return false;
        }
        (previous == current
            || (!previous.take
                && current.take
                && Stamp {
                    take: true,
                    take_serial: previous.take_serial.wrapping_add(1),
                    ..previous
                } == current))
            && self.cue_ready(ws)
    }
}

/// A rehearsal of the master rack is not an ordinary clip preview. Remember
/// exactly which programmed sources and controls produced the visible frame.
/// The image stays in the atlas. Reuse one small allocation for a changed rack.
#[derive(Default)]
pub(super) struct FxReceipt {
    identity: Option<RenderedFx>,
    rack: crate::fx::Rack,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RenderedFx {
    image: gpui::ImageId,
    project: u64,
    layer_order: [u8; 4],
    size: [u32; 2],
    sources: [Option<(u16, u64, u64)>; 4],
    input: Option<u16>,
    compare: bool,
    bypass: bool,
}

impl RenderedFx {
    fn current(pipe: &GpuPreviewPipeline, ws: &StudioWorkspace) -> Option<Self> {
        let a = &ws.arena;
        if a.audition.draft.is_none()
            || a.take_active
            || a.show_test_card
            || pipe.phrase_auditioning()
            || ws.mode != StudioMode::Authoring
        {
            return None;
        }
        Some(Self {
            image: pipe.preview_image.as_ref()?.id,
            project: a.project_generation,
            layer_order: ws.layer_indices(),
            size: a.program_size(),
            sources: STAGE_LAYERS.map(|l| {
                let slot = ws.running_slot(l)?;
                Some((
                    slot.column,
                    slot.transport.media_epoch,
                    slot.transport.generation,
                ))
            }),
            input: pipe.live_stage_layer(ws),
            compare: a.audition.compare,
            bypass: a.global_bypass,
        })
    }

    fn shown(self, ws: &StudioWorkspace) -> &crate::fx::Rack {
        if self.compare {
            &ws.arena.effects_stack
        } else {
            ws.edited_rack()
        }
    }
}

impl GpuPreviewPipeline {
    pub(super) fn clear_fx_receipt(&mut self) {
        self.fx_receipt.identity = None;
    }

    pub(super) fn record_fx_frame(&mut self, ws: &StudioWorkspace) {
        if let Some(render) = RenderedFx::current(self, ws) {
            self.fx_receipt.identity = Some(render);
            let shown = render.shown(ws);
            if &self.fx_receipt.rack != shown {
                self.fx_receipt.rack.clone_from(shown);
            }
        }
    }

    pub(crate) fn fx_preview_matches(&self, ws: &StudioWorkspace) -> bool {
        self.fx_receipt.identity.is_some_and(|render| {
            RenderedFx::current(self, ws) == Some(render)
                && render.shown(ws) == &self.fx_receipt.rack
        })
    }

    pub(crate) fn fx_ready(&self, ws: &StudioWorkspace) -> bool {
        !ws.arena.audition.compare
            && !ws.arena.global_bypass
            && !ws.arena.blackout
            && !ws.arena.freeze_hold
            && !self.program_black
            && self.program_retry.is_none()
            && !self.waiting_for_scene()
            && self.fx_preview_matches(ws)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::column_tests::Mailbox;

    #[test]
    fn fx_apply_requires_this_rack_program_assignment_and_view_after_a_valid_draw() {
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        assert!(ws.audition_rack(crate::fx::PRESETS[0].rack()));
        assert!(!pipe.fx_ready(&ws));
        pipe.render_tick(&ws, &bank, 0.2, false);
        assert!(pipe.fx_preview_matches(&ws) && pipe.fx_ready(&ws));
        assert!(!pipe.ordinary_preview_matches(&ws));
        assert!(ws.audition_rack(crate::fx::PRESETS[1].rack()));
        assert!(!pipe.fx_ready(&ws));
        pipe.render_tick(&ws, &bank, 0.3, false);
        assert!(pipe.fx_ready(&ws));
        let c = ws.running_slot(0).unwrap().column;
        ws.clip_matrix.slot_mut(0, c).unwrap().transport.generation += 1;
        assert!(!pipe.fx_preview_matches(&ws));
        pipe.render_tick(&ws, &bank, 0.4, false);
        assert!(pipe.fx_ready(&ws));
        ws.arena.global_bypass = true;
        assert!(!pipe.fx_ready(&ws));
        pipe.render_tick(&ws, &bank, 0.5, false);
        assert!(pipe.fx_preview_matches(&ws) && !pipe.fx_ready(&ws));
        ws.arena.global_bypass = false;
        assert!(!pipe.fx_ready(&ws));
        pipe.render_tick(&ws, &bank, 0.6, false);
        assert!(pipe.fx_ready(&ws));
        ws.arena.project_generation += 1;
        assert!(!pipe.fx_preview_matches(&ws));
        pipe.retire_preview();
        assert!(!pipe.fx_ready(&ws));
    }

    #[test]
    fn ordinary_preview_requires_a_completed_draw_for_this_pad_project_and_mode() {
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        assert!(pipe.cue_ready(&ws) && !pipe.ordinary_preview_matches(&ws));
        pipe.render_tick(&ws, &bank, 0.5, false);
        assert!(Arc::ptr_eq(
            pipe.program_image.as_ref().unwrap(),
            pipe.preview_image.as_ref().unwrap()
        ));
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.arena.active_deck = 1;
        assert!(pipe.ordinary_preview_matches(&ws));
        // The following clip is on deck A. A cancelled off-page TAKE
        // intentionally retires Preview (covered in workspace::transition).
        ws.arena.active_deck = 0;
        assert!(!pipe.ordinary_preview_matches(&StudioWorkspace::new()));

        // A and B are both renderable shaders. Until the independent output
        // tick actually draws B, A is still in the atlas and cannot be taken.
        ws.select_clip_for_preview(0, 1).unwrap();
        assert!(pipe.cue_ready(&ws) && pipe.preview_image.is_some());
        assert!(!pipe.ordinary_preview_matches(&ws));
        pipe.output_tick(&ws, 0.6, true);
        assert!(pipe.ordinary_preview_matches(&ws));
        let correct = pipe
            .preview_image
            .replace(pipe.program_image.clone().unwrap())
            .unwrap();
        assert!(!pipe.ordinary_preview_matches(&ws));
        pipe.preview_image = Some(correct);
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.move_layer(0, crate::workspace::LayerMove::Top).unwrap();
        assert!(!pipe.ordinary_preview_matches(&ws));
        assert!(!pipe.monitor_preview_matches(&ws));
        ws.undo_layer_order().unwrap();
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.mode = StudioMode::OnAir;
        assert!(!pipe.ordinary_preview_matches(&ws));
        ws.mode = StudioMode::Authoring;
        ws.seek_selected_clip(0.45);
        assert!(!pipe.ordinary_preview_matches(&ws));
        pipe.output_tick(&ws, 0.7, true);
        assert!(pipe.ordinary_preview_matches(&ws));

        ws.arena.layer_strips[0].auto_transition_sec = 0.5;
        ws.start_take_transition();
        assert!(ws.arena.take_active && pipe.cue_ready(&ws));
        assert!(!pipe.ordinary_preview_matches(&ws));
        pipe.output_tick(&ws, 0.8, false);
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.cancel_take();
        assert!(!pipe.ordinary_preview_matches(&ws));
        pipe.output_tick(&ws, 0.9, false);
        assert!(pipe.preview_image.is_none() && !pipe.ordinary_preview_matches(&ws));
        pipe.render_tick(&ws, &bank, 1., false);
        assert!(pipe.ordinary_preview_matches(&ws));
        pipe.reset_media();
        assert!(!pipe.ordinary_preview_matches(&ws));
    }

    #[test]
    fn monitor_bridges_only_the_just_approved_preview_until_first_dissolve_draw() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        pipe.output_tick(&ws, 0.5, true);
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.start_take_timed(Default::default(), 1.);
        assert!(ws.arena.take_active && !pipe.ordinary_preview_matches(&ws));
        assert!(pipe.monitor_preview_matches(&ws));
        ws.mode = StudioMode::OnAir;
        assert!(!pipe.monitor_preview_matches(&ws));
        ws.mode = StudioMode::Authoring;
        let saved = pipe.ordinary_preview;
        for stamp in [
            Stamp {
                media_epoch: saved.unwrap().media_epoch.wrapping_add(1),
                ..saved.unwrap()
            },
            Stamp {
                project: saved.unwrap().project.wrapping_add(1),
                ..saved.unwrap()
            },
            Stamp {
                program_size: [11, 9],
                ..saved.unwrap()
            },
            Stamp {
                key: (0, 0),
                ..saved.unwrap()
            },
        ] {
            pipe.ordinary_preview = Some(stamp);
            assert!(!pipe.monitor_preview_matches(&ws));
        }
        pipe.ordinary_preview = saved;
        ws.cancel_take();
        assert!(!pipe.monitor_preview_matches(&ws));
        ws.start_take_timed(Default::default(), 1.);
        assert!(ws.arena.take_active && !pipe.monitor_preview_matches(&ws));
        pipe.output_tick(&ws, 0.7, false);
        assert!(pipe.monitor_preview_matches(&ws));
        ws.cancel_take();
        assert!(!pipe.monitor_preview_matches(&ws));
    }

    #[test]
    fn ordinary_preview_never_inherits_private_compare_or_manual_images() {
        use crate::lyrics::{LyricVisual, parse_lrc};
        use crate::real_midi::DrumPhrase;
        use crate::smart_assist::TrackRole;
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        pipe.output_tick(&ws, 0.1, true);
        assert!(pipe.ordinary_preview_matches(&ws));
        assert!(pipe.audition_phrase(&ws, &DrumPhrase::single(0, 0, 127).unwrap()));
        pipe.output_tick(&ws, 0.2, true);
        assert!(pipe.preview_image.is_some() && !pipe.ordinary_preview_matches(&ws));
        pipe.stop_phrase_audition();
        assert!(!pipe.ordinary_preview_matches(&ws));
        for compare in [false, true] {
            assert!(ws.audition_rack(crate::fx::PRESETS[0].rack()));
            ws.arena.audition.compare = compare;
            pipe.output_tick(&ws, 0.3, true);
            assert!(pipe.preview_image.is_some() && !pipe.ordinary_preview_matches(&ws));
            ws.cancel_rack();
            assert!(pipe.cue_ready(&ws) && !pipe.ordinary_preview_matches(&ws));
            pipe.output_tick(&ws, 0.4, true);
            assert!(pipe.ordinary_preview_matches(&ws));
        }
        // An ordinary FX pad is a valid candidate, unlike a rack rehearsal.
        ws.select_clip_for_preview(4, 1).unwrap();
        pipe.output_tick(&ws, 0.5, true);
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        let lyric = LyricVisual::new(parse_lrc("[00:00]Verse").unwrap());
        ws.assign_slot_lyrics(1, 12, lyric, "Verse").unwrap();
        ws.select_clip_for_preview(1, 12).unwrap();
        assert!(Stamp::current(&pipe, &ws).is_none());
        assert!(!pipe.ordinary_preview_matches(&ws));
        let audio = ws.clip_matrix.slot_mut(1, 12).unwrap();
        audio.lyrics = None;
        audio.audio_input = Some(Default::default());
        assert!(Stamp::current(&pipe, &ws).is_none());
    }

    #[test]
    fn ordinary_preview_rejects_ready_but_unrendered_file_and_same_key_reload() {
        let mut pipe = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        pipe.output_tick(&ws, 0.1, true);
        assert!(pipe.ordinary_preview_matches(&ws));
        ws.assign_slot_media(
            0,
            9,
            "fixture.mov".into(),
            "File".into(),
            "video".into(),
            (1, 1),
        )
        .unwrap();
        for n in 0..2 {
            let file = Mailbox::open(&mut pipe.playback, &ws, (0, 9));
            file.deliver();
            pipe.sync_media(&ws, false, true);
            assert!(pipe.cue_ready(&ws) && !pipe.ordinary_preview_matches(&ws));
            pipe.output_tick(&ws, 0.3 + n as f32, true);
            assert!(pipe.ordinary_preview_matches(&ws));
            // A gain edit must retire the old TAKE receipt, not the decoder.
            ws.clip_matrix.slot_mut(0, 9).unwrap().transport.video_gain_pct = Some(153);
            assert!(pipe.cue_ready(&ws) && !pipe.ordinary_preview_matches(&ws));
            ws.clip_matrix.slot_mut(0, 9).unwrap().transport.video_gain_pct = None;
            assert!(pipe.ordinary_preview_matches(&ws));
            let slot = ws.clip_matrix.slot_mut(0, 9).unwrap();
            slot.transport.media_epoch = slot.transport.media_epoch.wrapping_add(1);
            assert!(!pipe.ordinary_preview_matches(&ws));
            pipe.clear_slot_media(0, 9);
            assert!(!pipe.ordinary_preview_matches(&ws));
        }
    }
}
