//! Session-only pad combinations. Identity is independent of the playhead,
//! transport generation and live faders. A GO receipt deliberately is not.
use super::*;
use crate::workspace::SHADER_COUNT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pad {
    #[cfg(feature = "gpui-ui")]
    epoch: u64,
    id: u32,
    column: u16,
    kind: AssetKind,
    shader: Option<u8>,
    effect: Option<EffectClipKind>,
}

impl Pad {
    fn read(ws: &StudioWorkspace, layer: u16, column: u16) -> Option<Self> {
        // Same sparse-coordinate, slot identity and role checks as a trigger.
        let s = ws.check_clip_trigger(layer, column).ok()?;
        let kind = ws.slot_kind(layer, column)?;
        if s.manual_only() || s.shader_kind.is_some_and(|id| id >= SHADER_COUNT) {
            return None;
        }
        match kind {
            AssetKind::Generator if s.media_path.is_none() => {}
            AssetKind::Effect if s.media_path.is_none() && s.effect_clip?.code().is_some() => {}
            AssetKind::Video | AssetKind::Image if !s.media_path.as_deref()?.trim().is_empty() => {}
            _ => return None,
        }
        Some(Self {
            #[cfg(feature = "gpui-ui")]
            epoch: s.transport.media_epoch,
            id: s.id,
            column,
            kind,
            shader: s.shader_kind,
            effect: s.effect_clip,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reprise {
    #[cfg(feature = "gpui-ui")]
    project: u64,
    mode: StudioMode,
    layer_order: [u8; 4],
    roles: [TrackRole; STAGE_LAYERS.len()],
    pads: [Option<Pad>; STAGE_LAYERS.len()],
}

// A stale active pointer is not an empty row. Treat it as a failed snapshot
// rather than accidentally scheduling a stop or overwriting a manual input.
fn running(ws: &StudioWorkspace) -> Option<[Option<u16>; STAGE_LAYERS.len()]> {
    let mut columns = [None; STAGE_LAYERS.len()];
    for (i, l) in STAGE_LAYERS.into_iter().enumerate() {
        if ws
            .clip_matrix
            .active_slot_per_layer
            .get(usize::from(l))?
            .is_some()
        {
            let s = ws.running_slot(l)?;
            if s.manual_only() || s.column >= ws.stage_columns() {
                return None;
            }
            columns[i] = Some(s.column);
        }
    }
    Some(columns)
}

fn switching(ws: &StudioWorkspace) -> bool {
    let a = &ws.arena;
    a.take_active || a.take_target.is_some() || a.take_returning
}

impl Reprise {
    /// The renderer must also verify a successful frame and no live-video
    /// override: decoder and capture state intentionally do not live here.
    pub(crate) fn capture(ws: &StudioWorkspace) -> Option<Self> {
        let a = &ws.arena;
        if a.blackout || a.freeze_hold || a.show_test_card || ws.hotfix.open || switching(ws) {
            return None;
        }
        let route = ws.picture_route();
        if !route.master.is_finite()
            || route.master <= 0.
            || !(0..STAGE_LAYERS.len()).any(|i| route.visible(ws, i))
        {
            return None;
        }
        let columns = running(ws)?;
        let mut pads = [None; STAGE_LAYERS.len()];
        for (i, l) in STAGE_LAYERS.into_iter().enumerate() {
            if let Some(c) = columns[i] {
                pads[i] = Some(Pad::read(ws, l, c)?);
            }
        }
        Some(Self {
            #[cfg(feature = "gpui-ui")]
            project: a.project_generation,
            mode: ws.mode,
            layer_order: ws.layer_indices(),
            roles: a.track_metadata.each_ref().map(|t| t.role),
            pads,
        })
    }

    /// Index into STAGE_LAYERS, not a sparse engine row or deck-relative cell.
    pub(crate) fn at(self, i: usize) -> Option<u16> {
        self.pads.get(i)?.map(|p| p.column)
    }

    pub(crate) fn valid_for(self, ws: &StudioWorkspace) -> bool {
        #[cfg(feature = "gpui-ui")]
        if self.project != ws.arena.project_generation {
            return false;
        }
        self.mode == ws.mode
            && self.layer_order == ws.layer_indices()
            && STAGE_LAYERS.into_iter().enumerate().all(|(i, layer)| {
                ws.track_role(layer) == Some(self.roles[i])
                    && self.pads[i].is_none_or(|p| Pad::read(ws, layer, p.column) == Some(p))
            })
    }
}

impl StudioWorkspace {
    pub(crate) fn reprise_check(
        &self,
        memory: Reprise,
        signals: PictureSignals,
    ) -> Option<ColumnCheck> {
        self.reprise_plan(memory, signals).map(|(check, _)| check)
    }

    fn reprise_plan(
        &self,
        memory: Reprise,
        signals: PictureSignals,
    ) -> Option<(ColumnCheck, [SceneLane; STAGE_LAYERS.len()])> {
        if switching(self)
            || self.hotfix.open
            || signals.capture.is_some()
            || !memory.valid_for(self)
        {
            return None;
        }
        let current = running(self)?;
        let before = signals.route(self);
        let mut after = before;
        let mut plan = [SceneLane::Preserve; STAGE_LAYERS.len()];
        let mut changed = false;
        for (i, pad) in memory.pads.iter().enumerate() {
            let target = pad.map(|p| p.column);
            if target == current[i] {
                // PictureSignals may logically protect an all-pending Program.
                // Its held frame cannot certify a retained row after a change.
                if pending(self, signals, i) {
                    after.columns[i] = None;
                }
                continue;
            }
            changed = true;
            after.project_pad(i, target, 1.);
            plan[i] = pad.map_or(SceneLane::Eject, |p| SceneLane::Launch(p.id));
        }
        if !changed {
            return None;
        }
        let anchor = memory.pads.iter().flatten().next()?.column;
        let check = self.describe_column(anchor, Some(memory), Some(plan), signals, before, after);
        Some((check, plan))
    }

    /// Nothing moves until every row, route and generation still matches.
    pub(crate) fn commit_reprise(
        &mut self,
        expected: &ColumnCheck,
        signals: PictureSignals,
        outputs: bool,
    ) -> bool {
        let Some(memory) = expected.reprise else {
            return false;
        };
        let Some((actual, plan)) = self.reprise_plan(memory, signals) else {
            return false;
        };
        if actual != *expected
            || !actual.can_launch(outputs)
            || self.arena.show_midi_map
            || self.arena.audition.draft.is_some()
        {
            return false;
        }
        self.commit_scene_plan(plan, None).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{LyricVisual, parse_lrc};
    use crate::preferences::{AudioInputBackend, AudioInputSource};

    fn mixed() -> (StudioWorkspace, Reprise) {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_shader(1, 12, 1, "Overlay").unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(1, 12).unwrap();
        ws.trigger_clip_live(4, 1).unwrap();
        let memory = Reprise::capture(&ws).unwrap();
        (ws, memory)
    }

    fn unchanged(ws: &mut StudioWorkspace, check: &ColumnCheck, signals: PictureSignals) {
        let cells = ws.clip_matrix.slots.clone();
        let rows = ws.clip_matrix.active_slot_per_layer.clone();
        let selected = ws.arena.selected_clip;
        let cursor = ws.arena.edit_pad;
        let column = ws.arena.active_column;
        let serial = ws.take_serial();
        assert!(!ws.commit_reprise(check, signals, false));
        assert_eq!(ws.clip_matrix.slots, cells);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, rows);
        assert_eq!(ws.arena.selected_clip, selected);
        assert_eq!(ws.arena.edit_pad, cursor);
        assert_eq!(ws.arena.active_column, column);
        assert_eq!(ws.take_serial(), serial);
    }

    #[test]
    fn checking_and_recalling_the_last_page_uses_absolute_slots() {
        let mut ws = StudioWorkspace::new();
        let signals = PictureSignals::default();
        for _ in 2..crate::workspace::MAX_DECKS {
            ws.add_deck().unwrap();
        }
        let last = ws.stage_columns() - 1;
        ws.assign_slot_shader(1, last, 1, "Finale").unwrap();
        assert!(ws.column_check(last, signals).valid);
        assert!(!ws.column_check(last + 1, signals).valid);
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(1, last).unwrap();
        let memory = Reprise::capture(&ws).unwrap();
        assert_eq!(memory.at(1), Some(last));
        ws.trigger_clip_live(1, 0).unwrap();
        ws.select_deck(2);
        let receipt = ws.reprise_check(memory, signals).unwrap();
        assert!(ws.commit_reprise(&receipt, signals, true));
        assert_eq!(ws.running_slot(1).unwrap().column, last);
        assert_eq!(ws.arena.active_deck, 2);
    }

    #[test]
    fn reprise_is_a_combination_not_a_transport_or_mixer_snapshot() {
        let (mut ws, memory) = mixed();
        let signals = PictureSignals::default();
        assert_eq!(
            [0, 1, 2, 3].map(|i| memory.at(i)),
            [Some(0), Some(12), None, Some(1)]
        );
        assert_eq!(memory.at(4), None);
        assert!(!std::mem::needs_drop::<Reprise>());
        ws.advance_playback(0.1);
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.layer_strips[1].bypassed = true;
        ws.arena.master_opacity = 0.5;
        ws.arena.crossfader = 0.2;
        ws.clip_matrix.set_layer_opacity(0, 0.75).unwrap();
        ws.select_deck(1);
        assert_eq!(Reprise::capture(&ws), Some(memory));
        assert!(ws.reprise_check(memory, signals).is_none());
        let normal = ws.column_check(1, signals);
        assert!(normal.reprise.is_none());
        assert!(
            normal
                .lanes
                .iter()
                .all(|lane| normal.target(lane) == Some(1))
        );
        unchanged(&mut ws, &normal, signals);
    }

    #[test]
    fn reprise_across_decks_only_restarts_changed_lanes_and_clears_preview() {
        let (mut ws, memory) = mixed();
        ws.trigger_clip_live(1, 0).unwrap();
        ws.trigger_clip_live(3, 2).unwrap();
        ws.select_deck(1);
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.arena.edit_pad = Some((1, 13));
        let signals = PictureSignals::default();
        let check = ws.reprise_check(memory, signals).unwrap();
        assert_eq!(check.reprise, Some(memory));
        assert_eq!(
            check.lanes.map(|l| check.target(&l)),
            [Some(0), Some(12), None, Some(1)]
        );
        assert_eq!(
            check.lanes.map(|l| l.action),
            [
                LaneAction::KeepRunning,
                LaneAction::Launch,
                LaneAction::Stop,
                LaneAction::KeepRunning
            ]
        );
        assert_eq!(check.lanes.map(|l| l.changed), [false, true, true, false]);
        ws.advance_playback(0.125);
        ws.arena.crossfader = 0.33;
        ws.arena.master_opacity = 0.65;
        ws.clip_matrix.set_layer_opacity(1, 0.42).unwrap();
        let rack = ws.arena.effects_stack.clone();
        let retained = ws.clip_transport((0, 0)).unwrap();
        let fx = ws.clip_transport((4, 1)).unwrap();
        let incoming = ws.clip_transport((1, 12)).unwrap();
        assert!(retained.head > 0.);
        assert!(ws.commit_reprise(&check, signals, true));
        assert_eq!(retained, ws.clip_transport((0, 0)).unwrap());
        assert_eq!(fx, ws.clip_transport((4, 1)).unwrap());
        assert_eq!(ws.running_slot(1).unwrap().column, 12);
        assert_eq!(
            ws.running_slot(1).unwrap().transport.generation,
            incoming.generation + 1
        );
        assert!(ws.running_slot(3).is_none());
        assert_eq!(ws.arena.active_deck, 1);
        assert_eq!(ws.arena.active_column, None);
        assert!(ws.current_scene_column().is_none());
        assert!(
            ws.arena.selected_clip.is_none()
                && ws.arena.preview_shader.is_none()
                && ws.arena.edit_pad.is_none()
        );
        assert_eq!(ws.arena.effects_stack, rack);
        assert_eq!(
            (
                ws.arena.master_opacity,
                ws.arena.crossfader,
                ws.clip_matrix.layer_opacity[1]
            ),
            (0.65, 0.33, 0.42)
        );
        assert_eq!(Reprise::capture(&ws), Some(memory));
        unchanged(&mut ws, &check, signals);
    }

    #[test]
    fn reprise_rejects_retired_slots_changed_roles_and_bad_last_lane_atomically() {
        let (mut ws, memory) = mixed();
        let signals = PictureSignals::default();
        ws.trigger_arena_column(2).unwrap();
        let check = ws.reprise_check(memory, signals).unwrap();
        ws.mode = StudioMode::OnAir;
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &check, signals);
        ws.mode = StudioMode::Authoring;
        let previous = ws.track_role(0).unwrap();
        let role = if previous == TrackRole::Material {
            TrackRole::Overlay
        } else {
            TrackRole::Material
        };
        ws.set_track_role(0, role).unwrap();
        assert!(!memory.valid_for(&ws));
        ws.set_track_role(0, previous).unwrap();
        assert!(memory.valid_for(&ws));
        ws.clip_matrix.slot_mut(4, 1).unwrap().effect_clip = Some(EffectClipKind::BeatStrobe);
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &check, signals);
        ws.clip_matrix.slot_mut(4, 1).unwrap().effect_clip = Some(EffectClipKind::MirrorX);
        ws.clip_matrix.slot_mut(1, 12).unwrap().shader_kind = Some(3);
        assert!(!memory.valid_for(&ws));
        ws.clip_matrix.slot_mut(1, 12).unwrap().shader_kind = Some(1);
        ws.clip_matrix.slot_mut(4, 1).unwrap().id += 1;
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &check, signals);
    }

    #[test]
    fn reprise_honors_cover_master_last_picture_transition_and_capture() {
        let mut ws = StudioWorkspace::new();
        let signals = PictureSignals::default();
        ws.eject_all_arena_layers();
        assert!(Reprise::capture(&ws).is_none());
        ws.trigger_clip_live(4, 1).unwrap();
        assert!(Reprise::capture(&ws).is_none());
        ws.trigger_clip_live(0, 0).unwrap();
        let memory = Reprise::capture(&ws).unwrap();
        ws.eject_arena_layer(0);
        ws.trigger_clip_live(1, 1).unwrap();
        let check = ws.reprise_check(memory, signals).unwrap();
        assert!(check.can_launch(true));
        for ready in [true, false] {
            let live = PictureSignals::observe(&ws, Some(3), [ready; 4]);
            assert!(ws.reprise_check(memory, live).is_none());
            unchanged(&mut ws, &check, live);
        }
        ws.arena.layer_strips[0].bypassed = true;
        let dark = ws.reprise_check(memory, signals).unwrap();
        assert!(dark.would_blank && !dark.can_launch(false));
        unchanged(&mut ws, &dark, signals);
        ws.arena.layer_strips[0].bypassed = false;
        for edge in 0..4 {
            ws.arena.blackout = edge == 0;
            ws.arena.freeze_hold = edge == 1;
            ws.arena.show_test_card = edge == 2;
            ws.arena.master_opacity = if edge == 3 { 0. } else { 1. };
            assert!(Reprise::capture(&ws).is_none());
            unchanged(&mut ws, &check, signals);
            let covered = ws.reprise_check(memory, signals).unwrap();
            assert!(!covered.can_launch(false));
            unchanged(&mut ws, &covered, signals);
        }
        ws.arena.master_opacity = 1.;
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.start_take_timed(signals, 1.);
        assert!(ws.arena.take_active);
        assert!(Reprise::capture(&ws).is_none());
        assert!(ws.reprise_check(memory, signals).is_none());
        unchanged(&mut ws, &check, signals);
        assert!(ws.arena.take_active);
    }

    #[test]
    fn reprise_never_ejects_or_advances_manual_rows() {
        let signals = PictureSignals::default();
        for role in [TrackRole::Audio, TrackRole::Lyrics] {
            let mut ws = StudioWorkspace::new();
            ws.eject_all_arena_layers();
            ws.set_track_role(3, role).unwrap();
            ws.trigger_clip_live(0, 0).unwrap();
            let memory = Reprise::capture(&ws).unwrap();
            ws.trigger_clip_live(0, 1).unwrap();
            let check = ws.reprise_check(memory, signals).unwrap();
            if role == TrackRole::Lyrics {
                let text = LyricVisual::new(parse_lrc("[00:00]Word\n[00:01]Next").unwrap());
                ws.assign_slot_lyrics(3, 10, text, "Verse").unwrap();
            } else {
                let input = AudioInputSource {
                    backend: AudioInputBackend::DirectShow,
                    device: "Test pad".into(),
                    host: String::new(),
                    buffer_ms: 100,
                    sample_rate_hz: 48_000,
                    buffer_frames: 0,
                    channel_pair: 0,
                    auto_gain: false,
                    continuous: true,
                };
                ws.assign_slot_audio(3, 10, input).unwrap();
            }
            ws.trigger_clip_live(3, 10).unwrap();
            assert!(Reprise::capture(&ws).is_none());
            assert!(ws.reprise_check(memory, signals).is_none());
            unchanged(&mut ws, &check, signals);
            assert_eq!(ws.running_slot(3).unwrap().column, 10);
        }
    }

    #[test]
    fn another_visible_layer_cannot_vouch_for_a_stalled_continuation() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_media(
            0,
            8,
            "test.mov".into(),
            "A".into(),
            "video".into(),
            (32, 24),
        )
        .unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        ws.trigger_clip_live(1, 1).unwrap();
        let memory = Reprise::capture(&ws).unwrap();
        ws.trigger_clip_live(1, 2).unwrap();
        let pending = PictureSignals::observe(&ws, None, [false, true, true, true]);
        let cold = ws.reprise_check(memory, pending).unwrap();
        assert!(cold.lanes[1].visible && cold.lanes[0].waiting_to_continue());
        assert!(!cold.can_launch(true) && !cold.can_launch(false));
        unchanged(&mut ws, &cold, pending);
        let ready = PictureSignals::default();
        let confirmed = ws.reprise_check(memory, ready).unwrap();
        assert!(confirmed.can_launch(true));
        unchanged(&mut ws, &confirmed, pending);
        assert!(ws.commit_reprise(&confirmed, ready, true));
        assert_eq!(ws.running_slot(1).unwrap().column, 1);
    }

    #[test]
    fn reprise_rechecks_pending_retained_files_and_new_trigger_generations() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_media(
            0,
            8,
            "test.mov".into(),
            "Test".into(),
            "video".into(),
            (32, 24),
        )
        .unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        ws.trigger_clip_live(4, 0).unwrap();
        let memory = Reprise::capture(&ws).unwrap();
        ws.trigger_clip_live(4, 1).unwrap();
        let ready = PictureSignals::default();
        let check = ws.reprise_check(memory, ready).unwrap();
        let pending = PictureSignals::observe(&ws, None, [false, true, true, true]);
        let cold = ws.reprise_check(memory, pending).unwrap();
        assert_ne!(check, cold);
        assert!(!cold.lanes[0].visible && !cold.can_launch(true));
        unchanged(&mut ws, &check, pending);
        unchanged(&mut ws, &cold, pending);
        ws.trigger_clip_live(0, 8).unwrap();
        assert!(memory.valid_for(&ws));
        unchanged(&mut ws, &check, ready);
        let current = ws.reprise_check(memory, ready).unwrap();
        assert_eq!(ws.reprise_check(memory, pending), Some(current));
        ws.clip_matrix.slot_mut(0, 8).unwrap().offline_path = Some("test.mov".into());
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &current, ready);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn reprise_invalidates_same_path_reimports_and_arms_only_new_file_clocks() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let assign = |ws: &mut StudioWorkspace, layer, column| {
            ws.assign_slot_media(
                layer,
                column,
                "local.mov".into(),
                "Test".into(),
                "video".into(),
                (32, 24),
            )
            .unwrap();
        };
        for (l, c) in [(0, 8), (1, 11), (3, 12)] {
            assign(&mut ws, l, c);
            ws.trigger_clip_live(l, c).unwrap();
        }
        let memory = Reprise::capture(&ws).unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.eject_arena_layer(3);
        let signals = PictureSignals::default();
        let check = ws.reprise_check(memory, signals).unwrap();
        assert!(ws.commit_reprise(&check, signals, true));
        assert!(ws.is_column_file_launch((0, 8)));
        assert!(!ws.is_column_file_launch((1, 11)));
        assert!(ws.is_column_file_launch((3, 12)));
        ws.trigger_clip_live(0, 0).unwrap();
        let check = ws.reprise_check(memory, signals).unwrap();
        ws.arena.project_generation += 1;
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &check, signals);
        ws.arena.project_generation -= 1;
        assert!(memory.valid_for(&ws));
        assign(&mut ws, 0, 8);
        assert!(!memory.valid_for(&ws));
        unchanged(&mut ws, &check, signals);
    }
}
