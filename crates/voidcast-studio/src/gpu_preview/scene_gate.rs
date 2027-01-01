//! Short, bounded scene-start barrier plus a separate no-picture guard.
//! A failed cold launch must neither replace the last picture with an empty
//! mix nor lock out a healthy rescue TAKE.
//! Decoder workers never wait on the renderer, and Preview remains independent.
use super::*;
use std::time::{Duration, Instant};

const START_BUDGET: Duration = Duration::from_millis(1500);
type Signature = [Option<(Key, u64)>; 4];

// Only pad identity and visibility matter for a continuing background.
// Time, live FX and audio modulation must remain free to change each frame.
#[derive(Clone, Copy, PartialEq)]
struct Source {
    column: u16,
    generation: u64,
    media_epoch: u64,
    shader: Option<u8>,
    visible: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Routes {
    sources: [Option<Source>; 4],
    order: [u8; 4],
}

fn routes(ws: &StudioWorkspace, params: &StageCompositeParams) -> Option<Routes> {
    if ws.arena.take_active || ws.arena.freeze_hold || ws.arena.show_test_card {
        return None;
    }
    let mut result = [None; 4];
    for (i, model) in STAGE_LAYERS.into_iter().enumerate() {
        let layer = &params.layers[i];
        let Some(id) = ws.clip_matrix.active_slot_per_layer[model as usize] else {
            if layer.active {
                return None;
            }
            continue;
        };
        let slot = ws.clip_matrix.slots.get(id as usize)?;
        if !slot.active || slot.layer != model || slot.lyrics.is_some() {
            return None;
        }
        result[i] = Some(Source {
            column: slot.column,
            generation: slot.transport.generation,
            media_epoch: slot.transport.media_epoch,
            shader: slot.shader_kind,
            visible: layer_visible(layer, params.crossfader),
        });
    }
    Some(Routes {
        sources: result,
        order: ws.layer_indices(),
    })
}

#[derive(Default)]
pub(super) struct Gate {
    staged: Option<Routes>,
    presented: Option<Routes>,
    deadline: Option<(Signature, Instant)>,
    holding: bool,
    protecting: bool,
    reusable: bool,
    // A file which already missed its launch while another picture was
    // visible must not resurrect that picture when its operator stops it.
    partial: Signature,
    pub(super) rescue_from: Option<Arc<RenderImage>>,
}

pub(super) fn layer_visible(layer: &LayerRenderInput, crossfader: f32) -> bool {
    layer.active && contributes(layer, crossfader)
}

// A missing first frame is inactive, but its strip can still be needed by the gate.
fn contributes(layer: &LayerRenderInput, crossfader: f32) -> bool {
    let muted_by_bus = match layer.bus {
        CrossfaderBusGpu::BusA => crossfader >= 1.,
        CrossfaderBusGpu::BusB => crossfader <= 0.,
        _ => false,
    };
    !layer.bypassed && layer.opacity > 0. && !muted_by_bus
}

impl Gate {
    // Record only properties of the actual Program image, not of a Preview
    // or a pending scene. Never extend a diagnostic, hidden or live capture
    // beyond its route. A user's explicit Freeze is handled in compose.
    pub(super) fn record_program(
        &mut self,
        params: &StageCompositeParams,
        test_card: bool,
        live: Option<u16>,
    ) {
        let visible = |i: usize| {
            let layer = &params.layers[i];
            layer_visible(layer, params.crossfader)
        };
        self.reusable = !test_card
            && !params.blackout
            && params.master_opacity > 0.
            && (0..4).any(visible)
            && !STAGE_LAYERS
                .iter()
                .enumerate()
                .any(|(i, &l)| live == Some(l) && visible(i));
        self.presented = self.staged.take().filter(|_| self.reusable);
    }

    /// A missed readback can retain a picture, but not through a cut,
    /// re-hit, capture, bus mute, diagnostic or change of assignment. Two
    /// unavailable route snapshots are *not* evidence of a match.
    pub(super) fn can_cover_retry(&self, params: &StageCompositeParams) -> bool {
        self.reusable
            && self.presented.is_some()
            && self.presented == self.staged
            && params.master_opacity > 0.
            && !params.blackout
    }

    // A single cold overlay on a previously empty lane cannot replace
    // anything on air. Keep the unchanged background moving, but never
    // split a column launch or reveal a replacement's underlying layers.
    fn adding_overlay(&mut self, missing: Signature) -> bool {
        let (Some(previous), Some(mut next)) = (self.presented, self.staged) else {
            return false;
        };
        let mut pending = missing.iter().enumerate().filter(|(_, key)| key.is_some());
        let Some((i, _)) = pending.next() else {
            return false;
        };
        if pending.next().is_some()
            || next.sources[i].is_none_or(|s| s.visible)
            || !previous
                .order
                .into_iter()
                .map(usize::from)
                .take_while(|&j| j != i)
                .any(|j| previous.sources[j].is_some_and(|s| s.visible))
        {
            return false;
        }
        // The still-loading overlay has not contributed any pixels. Record
        // the original empty lane until a successful draw includes it.
        next.sources[i] = None;
        if next != previous {
            return false;
        }
        self.staged = Some(next);
        true
    }

    fn update(&mut self, launches: Signature, waiting: bool, now: Instant) -> bool {
        if !waiting {
            self.deadline = None;
            self.holding = false;
            return false;
        }
        let deadline = match self.deadline {
            Some((signature, t)) if signature == launches => t,
            _ => {
                let until = now + START_BUDGET;
                self.deadline = Some((launches, until));
                until
            }
        };
        self.holding = now < deadline;
        self.holding
    }
}

impl GpuPreviewPipeline {
    pub fn waiting_for_scene(&self) -> bool {
        self.scene_gate.holding
    }

    /// Persistent operator warning only. Do NOT use this to disable TAKE.
    pub fn holding_for_media_failure(&self) -> bool {
        self.scene_gate.protecting
    }

    pub(super) fn stage_scene(
        &mut self,
        ws: &StudioWorkspace,
        params: &StageCompositeParams,
        freeze_program: bool,
        now: Instant,
    ) -> bool {
        let loading = self.wait_for_scene(ws, params, now);
        // Only the bounded launch barrier may delay the first frame. Freeze
        // holds pixels, not clocks, and no-picture protection can be indefinite.
        self.playback.release_column_frames(
            ws,
            self.scene_gate.holding && !freeze_program,
            now,
        );
        loading
    }

    pub(super) fn wait_for_scene(
        &mut self,
        ws: &StudioWorkspace,
        params: &StageCompositeParams,
        now: Instant,
    ) -> bool {
        let live = self.live_stage_layer(ws);
        self.scene_gate.staged = if live.is_none() {
            routes(ws, params)
        } else {
            None
        };
        let mut launches = [None; 4];
        let mut missing = [None; 4];
        let mut waiting = false;
        let mut picture = false;
        // Never recall a pre-blackout frame when the operator releases black.
        // A test card, a zero master and an explicit cut always win.
        if !params.blackout
            && !self.program_black
            && !ws.arena.show_test_card
            && params.master_opacity > 0.
            && self.program_image.is_some()
            && self.scene_gate.reusable
        {
            for (i, model) in STAGE_LAYERS.into_iter().enumerate() {
                if !ws.solo_allows(model) {
                    continue;
                }
                let strip = &params.layers[i];
                if !contributes(strip, params.crossfader) {
                    continue;
                }
                // scene() already disabled file layers without the correct
                // uploaded texture. Never infer readiness from a poster.
                picture |= strip.active;
                if live == Some(model) {
                    continue;
                }
                let Some(slot) = ws.clip_matrix.active_slot_per_layer[usize::from(model)]
                    .and_then(|id| ws.clip_matrix.slots.get(id as usize))
                else {
                    continue;
                };
                if !slot.active
                    || slot.layer != model
                    || slot.media_path.is_none()
                    || slot.offline_path.is_some()
                    || !ws.slot_role_compatible(model, slot.column)
                {
                    continue;
                }
                let key = (model, slot.column);
                let generation = slot.transport.generation;
                if strip.active && self.active_tex_slots[i] == Some(key) {
                    // sync_media keeps the Program texture only for the same
                    // assignment. Scrubbing/re-hitting it must not freeze FX
                    // or other layers. Preserve any sibling's original start
                    // deadline even when this row finishes or seeks again.
                    launches[i] = self.scene_gate.deadline.and_then(|(pending, _)| pending[i]);
                    continue;
                }
                launches[i] = Some((key, generation));
                if !strip.active {
                    missing[i] = launches[i];
                }
                if self.playback.error(key).is_none() && !self.playback.frame_ready(key, generation)
                {
                    waiting = true;
                }
            }
        }
        let held = self.scene_gate.holding;
        let protected = self.scene_gate.protecting;
        if waiting && picture && !held && !protected && self.scene_gate.adding_overlay(missing) {
            waiting = false;
        }
        let missing_picture = !picture && missing.iter().any(Option::is_some);
        let stopped_other_picture = missing_picture
            && missing
                .iter()
                .enumerate()
                .all(|(i, key)| key.is_none() || *key == self.scene_gate.partial[i]);
        // Never pin stale words to the screen while a different lane loads
        // a file. Release this launch permanently so next tick cannot re-hold
        // the partially ready image we just showed instead.
        let lyric_change = (waiting || missing_picture) && !self.lyric_textures.can_hold(params);
        if lyric_change || stopped_other_picture {
            self.scene_gate.deadline = Some((launches, now));
        }
        let hold = self.scene_gate.update(launches, waiting, now);
        if !missing_picture {
            self.scene_gate.partial = missing;
        }
        self.scene_gate.protecting =
            !hold && missing_picture && !lyric_change && !stopped_other_picture;
        if self.scene_gate.protecting && !protected {
            let why = if waiting {
                "首帧超时"
            } else {
                "素材不可用"
            };
            let detail = self.media_notice.take().unwrap_or_default();
            self.media_notice = Some(format!(
                "{why} · 保留上幅，请切换或重试 / Holding last picture · switch or retry {detail}"
            ));
        } else if held
            && waiting
            && !hold
            && picture
            && !lyric_change
            && self.media_notice.is_none()
        {
            self.media_notice =
                Some("部分首帧仍在加载 · 已切换到就绪图层 / Waiting for media".into());
        }
        hold || self.scene_gate.protecting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_is_per_launch_not_per_missing_texture() {
        let mut gate = Gate::default();
        let t = Instant::now();
        let mut requests = [Some(((0, 1), 42)), Some(((1, 2), 23)), None, None];
        assert!(gate.update(requests, true, t));
        assert!(gate.update(requests, true, t + START_BUDGET / 2));
        assert!(!gate.update(requests, true, t + START_BUDGET));
        assert!(!gate.update(requests, true, t + START_BUDGET * 2));
        requests[0] = Some(((0, 1), 43));
        assert!(gate.update(requests, true, t + START_BUDGET * 2));
        assert!(!gate.update(requests, false, t + START_BUDGET * 2));
        assert!(gate.deadline.is_none());
    }

    fn cold_bottom() -> (GpuPreviewPipeline, StudioWorkspace) {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        let scene = pipe.scene(&ws, 0., None, None);
        pipe.scene_gate.record_program(&scene, false, None);
        pipe.program_image = bgra_bytes_to_render_image(1, 1, vec![1, 2, 3, 255]);
        ws.assign_slot_media(
            0,
            8,
            "unstarted.mp4".into(),
            "Cold".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        (pipe, ws)
    }

    fn gate(pipe: &mut GpuPreviewPipeline, ws: &StudioWorkspace, now: Instant) -> bool {
        let params = pipe.scene(ws, 0., None, None);
        pipe.wait_for_scene(ws, &params, now)
    }

    #[test]
    fn column_first_frames_obey_actual_gate_deadline_rehit_and_freeze_offscreen() {
        use crate::playback::column_tests::Mailbox;
        let (mut pipe, mut ws) = cold_bottom();
        ws.place_slot_media(1, 8, "slow.mov".into(), "Slow".into(), "video".into(), (1, 1)).unwrap();
        let stage = |pipe: &mut GpuPreviewPipeline, ws: &StudioWorkspace, now| {
            // Minimized studio, active external output. No paint or decoder thread.
            pipe.sync_media(ws, false, true);
            let params = pipe.scene(ws, 0., None, None);
            pipe.stage_scene(ws, &params, ws.arena.freeze_hold, now)
        };
        let start = Instant::now();
        ws.trigger_arena_column(8).unwrap();
        let fast = Mailbox::open(&mut pipe.playback, &ws, (0, 8));
        let slow = Mailbox::open(&mut pipe.playback, &ws, (1, 8));
        fast.deliver();
        assert!(stage(&mut pipe, &ws, start));
        assert!(stage(&mut pipe, &ws, start + Duration::from_millis(799)));
        assert!(!fast.started() && !slow.started());
        slow.deliver();
        assert!(!stage(&mut pipe, &ws, start + Duration::from_millis(800)));
        assert!(fast.started() && slow.started());
        assert_eq!(pipe.active_tex_slots[..2], [Some((0, 8)), Some((1, 8))]);

        // Retrigger the SAME column. Neither old row constitutes readiness.
        ws.trigger_arena_column(8).unwrap();
        let again = start + Duration::from_secs(1);
        assert!(stage(&mut pipe, &ws, again));
        assert!(fast.stopped() && slow.stopped());
        assert_eq!(pipe.active_tex_slots[..2], [None, None]);
        let fast = Mailbox::open(&mut pipe.playback, &ws, (0, 8));
        let slow = Mailbox::open(&mut pipe.playback, &ws, (1, 8));
        fast.deliver();
        assert!(stage(&mut pipe, &ws, again + START_BUDGET - Duration::from_millis(1)));
        assert!(!fast.started());
        assert!(!stage(&mut pipe, &ws, again + START_BUDGET));
        assert!(fast.started() && !slow.started());
        slow.deliver();
        assert!(!stage(&mut pipe, &ws, again + START_BUDGET * 2));
        assert!(slow.started());

        ws.trigger_arena_column(8).unwrap();
        let hold = again + START_BUDGET * 3;
        assert!(stage(&mut pipe, &ws, hold));
        let hit = Mailbox::open(&mut pipe.playback, &ws, (0, 8));
        hit.deliver();
        ws.arena.freeze_hold = true;
        assert!(stage(&mut pipe, &ws, hold + Duration::from_millis(50)));
        assert!(hit.started(), "Freeze holds pixels, not file clocks");
    }

    #[test]
    fn timeout_protects_only_a_missing_picture_without_blocking_rescue() {
        let (mut pipe, mut ws) = cold_bottom();
        let now = Instant::now();
        assert!(gate(&mut pipe, &ws, now));
        assert!(pipe.waiting_for_scene() && !pipe.holding_for_media_failure());
        assert!(gate(&mut pipe, &ws, now + START_BUDGET));
        assert!(!pipe.waiting_for_scene() && pipe.holding_for_media_failure());
        assert!(pipe.media_notice.take().unwrap().contains("首帧超时"));
        assert!(gate(&mut pipe, &ws, now + START_BUDGET * 4));
        assert!(pipe.media_notice.is_none());
        ws.trigger_clip_live(0, 1).unwrap();
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET * 5));
        assert!(!pipe.holding_for_media_failure());
    }

    #[test]
    fn rescue_take_requires_a_routed_picture_but_normal_fx_takes_still_work() {
        let (mut pipe, mut ws) = cold_bottom();
        let now = Instant::now();
        assert!(gate(&mut pipe, &ws, now));
        assert!(gate(&mut pipe, &ws, now + START_BUDGET));
        assert!(pipe.holding_for_media_failure());

        ws.select_clip_for_preview(4, 0).unwrap();
        assert!(ws.can_trigger_remote_clip(4, 0));
        assert!(
            !pipe.cue_ready(&ws),
            "FX cannot replace the missing picture"
        );
        ws.select_clip_for_preview(1, 0).unwrap();
        ws.arena.layer_strips[1].bypassed = true;
        assert!(!pipe.cue_ready(&ws));
        ws.arena.layer_strips[1].bypassed = false;
        ws.arena.layer_strips[0].solo = true;
        assert!(!pipe.cue_ready(&ws));
        ws.arena.layer_strips[0].solo = false;
        ws.arena.layer_strips[1].bus = CrossfaderBus::B;
        ws.arena.crossfader = 0.;
        assert!(!pipe.cue_ready(&ws));
        ws.arena.crossfader = 0.5;
        assert!(pipe.cue_ready(&ws));

        ws.trigger_clip_live(0, 0).unwrap();
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET));
        ws.select_clip_for_preview(4, 0).unwrap();
        assert!(
            pipe.cue_ready(&ws),
            "healthy Program retains ordinary FX TAKE"
        );
    }

    #[test]
    fn stop_blackout_zero_opacity_and_hidden_buses_always_release_the_guard() {
        let changes: [fn(&mut StudioWorkspace); 7] = [
            |ws| ws.arena.blackout = true,
            |ws| ws.arena.show_test_card = true,
            |ws| ws.arena.master_opacity = 0.,
            |ws| ws.arena.layer_strips[0].bypassed = true,
            |ws| ws.clip_matrix.layer_opacity[0] = 0.,
            |ws| {
                ws.arena.layer_strips[0].bus = CrossfaderBus::A;
                ws.arena.crossfader = 1.;
            },
            |ws| ws.eject_all_arena_layers(),
        ];
        for change in changes {
            let (mut pipe, mut ws) = cold_bottom();
            let now = Instant::now();
            assert!(gate(&mut pipe, &ws, now));
            assert!(gate(&mut pipe, &ws, now + START_BUDGET));
            change(&mut ws);
            assert!(!gate(&mut pipe, &ws, now + START_BUDGET * 2));
            assert!(!pipe.waiting_for_scene() && !pipe.holding_for_media_failure());
        }
    }

    #[test]
    fn layer_order_decides_if_the_cold_row_covers_or_sits_behind_a_live_background() {
        use crate::workspace::LayerMove;

        for (cold, backing) in [(0, 1), (1, 0)] {
            let mut ws = StudioWorkspace::new();
            ws.eject_all_arena_layers();
            ws.move_layer(0, LayerMove::Top).unwrap();
            ws.trigger_clip_live(backing, 0).unwrap();
            ws.assign_slot_media(
                cold,
                8,
                "cold.mp4".into(),
                "Cold".into(),
                "video".into(),
                (80, 48),
            )
            .unwrap();
            let mut scene = StageCompositeParams::default();
            scene.layers[usize::from(backing)].active = true;
            let mut gate = Gate {
                presented: routes(&ws, &scene),
                ..Default::default()
            };
            ws.trigger_clip_live(cold, 8).unwrap();
            gate.staged = routes(&ws, &scene);
            let mut missing = [None; 4];
            missing[usize::from(cold)] = Some(((cold, 8), 1));
            assert_eq!(gate.adding_overlay(missing), cold == 0);
            ws.undo_layer_order().unwrap();
            gate.staged = routes(&ws, &scene);
            assert!(!gate.adding_overlay(missing));
        }
    }

    #[test]
    fn cold_overlay_does_not_freeze_a_continuing_background_or_revive_it_on_stop() {
        let (mut pipe, mut ws) = cold_bottom();
        ws.trigger_clip_live(0, 0).unwrap();
        let now = Instant::now();
        assert!(!gate(&mut pipe, &ws, now));
        let background = pipe.scene(&ws, 0., None, None);
        pipe.scene_gate.record_program(&background, false, None);
        ws.assign_slot_media(
            1,
            8,
            "cold-overlay.mp4".into(),
            "Overlay".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(1, 8).unwrap();
        for n in 1..=4 {
            let params = pipe.scene(&ws, n as f32 / 60., None, None);
            assert!(!pipe.wait_for_scene(&ws, &params, now + Duration::from_millis(n * 16)));
            assert!(!pipe.waiting_for_scene() && !pipe.holding_for_media_failure());
            pipe.scene_gate.record_program(&params, false, None);
        }
        ws.eject_arena_layer(0);
        assert!(!gate(&mut pipe, &ws, now + Duration::from_millis(100)));
        assert!(!pipe.holding_for_media_failure());
    }

    #[test]
    fn reloading_a_background_and_adding_an_overlay_is_still_atomic() {
        let (mut pipe, mut ws) = cold_bottom();
        ws.trigger_clip_live(0, 0).unwrap();
        let now = Instant::now();
        assert!(!gate(&mut pipe, &ws, now));
        let background = pipe.scene(&ws, 0., None, None);
        pipe.scene_gate.record_program(&background, false, None);
        ws.assign_slot_media(
            1,
            8,
            "column.mp4".into(),
            "Column".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(1, 8).unwrap();
        ws.trigger_clip_live(0, 1).unwrap();
        assert!(gate(&mut pipe, &ws, now));
        assert!(pipe.waiting_for_scene());
    }

    #[test]
    fn partial_launch_does_not_resurrect_a_manually_stopped_picture() {
        let (mut pipe, mut ws) = cold_bottom();
        ws.trigger_clip_live(1, 0).unwrap();
        let now = Instant::now();
        assert!(gate(&mut pipe, &ws, now));
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET));
        assert!(pipe.media_notice.take().unwrap().contains("就绪图层"));
        ws.eject_arena_layer(1);
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET * 2));
        assert!(!pipe.holding_for_media_failure());
    }

    #[test]
    fn same_pad_seek_never_stalls_the_mix_or_extends_a_cold_sibling_deadline() {
        let (mut pipe, mut ws) = cold_bottom();
        let now = Instant::now();
        // The layer still owns its prior Program texture, but its new
        // decoder generation has not delivered a frame for TAKE yet.
        pipe.active_tex_slots[0] = Some((0, 8));
        for position in [0.2, 0.6, 0.1] {
            ws.seek_selected_clip(position);
            assert!(!gate(&mut pipe, &ws, now));
            assert!(!pipe.waiting_for_scene() && !pipe.cue_ready(&ws));
        }
        ws.assign_slot_media(
            1,
            8,
            "slow.mp4".into(),
            "Slow".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(1, 8).unwrap();
        assert!(gate(&mut pipe, &ws, now));
        ws.trigger_clip_live(0, 8).unwrap();
        assert!(gate(&mut pipe, &ws, now + START_BUDGET / 2));
        ws.seek_selected_clip(0.4);
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET));
        assert!(!pipe.waiting_for_scene() && !pipe.cue_ready(&ws));
        pipe.active_tex_slots[0] = None;
        assert!(gate(&mut pipe, &ws, now + START_BUDGET));
    }

    #[test]
    fn no_stale_test_card_live_feed_or_previous_show_after_a_miss() {
        let (mut pipe, ws) = cold_bottom();
        let mut before = StageCompositeParams {
            master_opacity: 1.,
            ..Default::default()
        };
        before.layers[0].active = true;
        before.layers[0].opacity = 1.;
        let now = Instant::now();
        pipe.scene_gate.record_program(&before, true, None);
        assert!(!gate(&mut pipe, &ws, now));
        pipe.scene_gate.record_program(&before, false, Some(0));
        assert!(!gate(&mut pipe, &ws, now));
        pipe.scene_gate.record_program(&before, false, None);
        assert!(gate(&mut pipe, &ws, now));
        assert!(gate(&mut pipe, &ws, now + START_BUDGET));
        pipe.reset_media();
        assert!(pipe.program_image.is_none());
        assert!(!gate(&mut pipe, &ws, now + START_BUDGET * 2));
        assert!(!pipe.holding_for_media_failure());
    }

    #[test]
    fn failed_cold_launch_keeps_pixels_for_both_clocks_and_a_cancelled_rescue_take() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("broken.png");
        std::fs::write(&file, b"not an image").unwrap();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        pipe.render_tick(&ws, &bank, 0., false);
        let good = pipe.program_image.clone().unwrap();
        let key = (0, 8);
        ws.assign_slot_media(
            key.0,
            key.1,
            file.to_str().unwrap().into(),
            "Broken".into(),
            "png".into(),
            (8, 8),
        )
        .unwrap();
        ws.trigger_clip_live(key.0, key.1).unwrap();
        // No actual output. Drive the same timer entry point used by
        // Stage, NDI and Spout while Studio has stopped painting.
        let deadline = Instant::now() + Duration::from_secs(5);
        while pipe.media_error(key).is_none() {
            pipe.output_tick(&ws, 0.1, false);
            assert!(Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!pipe.waiting_for_scene() && pipe.holding_for_media_failure());
        assert!(!pipe.cue_ready(&ws));
        assert!(pipe.media_notice.take().unwrap().contains("保留上幅"));
        pipe.render_tick(&ws, &bank, 0.2, false);
        assert!(Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.take_target = Some((0, 1));
        ws.arena.take_active = true;
        for mix in [0.25, 0.75] {
            ws.arena.take_mix = mix;
            pipe.output_tick(&ws, 0.3, false);
            let [width, height] = ws.arena.program_size();
            let mut expected = RenderedFrame {
                width,
                height,
                bgra: good.as_bytes(0).unwrap().to_vec(),
            };
            let preview = pipe.preview_image.as_ref().unwrap();
            let candidate = RenderedFrame {
                width,
                height,
                bgra: preview.as_bytes(0).unwrap().to_vec(),
            };
            GpuPreviewPipeline::dissolve(&mut expected, &candidate, mix);
            assert!(pipe.program_image.as_ref().unwrap().as_bytes(0).unwrap() == expected.bgra);
        }
        ws.cancel_take();
        pipe.output_tick(&ws, 0.4, false);
        assert!(Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));

        // Freeze halfway through another rescue. A momentary blackout
        // must not turn the partial mix into the new cancellation target.
        ws.arena.take_target = Some((0, 1));
        ws.arena.take_active = true;
        ws.arena.take_mix = 0.5;
        pipe.output_tick(&ws, 0.41, false);
        let mixed = pipe.program_image.clone().unwrap();
        assert!(!Arc::ptr_eq(&good, &mixed));
        ws.arena.freeze_hold = true;
        ws.arena.blackout = true;
        pipe.output_tick(&ws, 0.42, false);
        assert!(pipe.program_black());
        ws.select_clip_for_preview(0, 0).unwrap();
        assert!(!ws.arena.take_active);
        ws.arena.blackout = false;
        pipe.output_tick(&ws, 0.43, false);
        assert!(Arc::ptr_eq(&mixed, pipe.program_image.as_ref().unwrap()));
        ws.arena.freeze_hold = false;
        pipe.output_tick(&ws, 0.44, false);
        assert!(Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));
        assert!(pipe.holding_for_media_failure());
        pipe.clear_slot_media(key.0, key.1);
        pipe.output_tick(&ws, 0.5, false);
        assert!(Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));
        ws.trigger_clip_live(0, 1).unwrap();
        pipe.output_tick(&ws, 0.6, false);
        assert!(!Arc::ptr_eq(&good, pipe.program_image.as_ref().unwrap()));
        assert!(!pipe.holding_for_media_failure());
    }

    #[test]
    fn new_file_switch_holds_previous_pixels_but_blackout_and_test_card_win() {
        let mut ws = StudioWorkspace::new();
        let mut gpu = GpuPreviewPipeline::new();
        gpu.frame_counter = 1;
        let bank = TelemetryBank::new();
        ws.trigger_clip_live(0, 0).unwrap();
        gpu.render_tick(&ws, &bank, 0., false);
        let before = gpu.program_image.clone().unwrap();
        // Do not start any worker: exercise the deterministic interval
        // between a launch command and the first mailbox delivery.
        ws.assign_slot_media(
            0,
            3,
            "no-worker.mp4".into(),
            "A".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(0, 3).unwrap();
        let t = Instant::now();
        let hold = |pipe: &mut GpuPreviewPipeline, ws: &StudioWorkspace| {
            let scene = program::scene(ws, 0., None, None, None);
            pipe.wait_for_scene(ws, &scene, t)
        };
        assert!(hold(&mut gpu, &ws));
        assert!(Arc::ptr_eq(&before, gpu.program_image.as_ref().unwrap()));
        // An FX solo keeps the picture and its first-frame barrier. A solo
        // on a different picture lane must not wait on the hidden file.
        ws.arena.layer_strips[4].solo = true;
        assert!(hold(&mut gpu, &ws));
        ws.arena.layer_strips[1].solo = true;
        assert!(!hold(&mut gpu, &ws));
        ws.arena.layer_strips[1].solo = false;
        assert!(hold(&mut gpu, &ws));
        ws.arena.blackout = true;
        assert!(!hold(&mut gpu, &ws));
        ws.arena.blackout = false;
        ws.arena.show_test_card = true;
        assert!(!hold(&mut gpu, &ws));
        ws.arena.show_test_card = false;
        ws.arena.master_opacity = 0.;
        assert!(!hold(&mut gpu, &ws));
        ws.arena.master_opacity = 1.;
        ws.arena.layer_strips[0].bypassed = true;
        assert!(!hold(&mut gpu, &ws));
        ws.arena.layer_strips[0].bypassed = false;
        assert!(hold(&mut gpu, &ws));
        ws.trigger_clip_live(0, 0).unwrap();
        assert!(!hold(&mut gpu, &ws));
    }
}
