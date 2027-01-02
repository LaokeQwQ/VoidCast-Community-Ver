//! Read-only column storyboard. A receipt can be compared across UI events;
//! it never owns a decoded frame or opens a file. Recheck immediately before
//! GO: the real launch path still owns validation and the atomic commit.
use super::{
    ClipSlot, CrossfaderBus, EffectClipKind, PictureSignals, SceneLane, StudioMode,
    StudioWorkspace, STAGE_LAYERS,
};
#[cfg(test)]
use super::STAGE_COLUMNS;
use crate::smart_assist::{AssetKind, TrackRole};

mod reprise;
#[cfg(feature = "gpui-ui")]
mod auto_runtime;
pub(crate) use reprise::Reprise;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaneAction {
    Launch,
    Stop,
    Empty,
    KeepManual,
    KeepIncompatible,
    /// Reprise only: this exact pad stays on the same running transport.
    KeepRunning,
    Offline,
    Invalid,
    ClearLyrics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Source {
    id: u32,
    generation: u64,
    epoch: u64,
    kind: Option<AssetKind>,
    shader: Option<u8>,
    effect: Option<EffectClipKind>,
    offline: bool,
    opaque: bool,
    manual_line: Option<usize>,
}

impl Source {
    fn of(ws: &StudioWorkspace, s: &ClipSlot) -> Self {
        let key = (s.layer, s.column);
        Self {
            id: s.id,
            generation: s.transport.generation,
            epoch: s.transport.media_epoch,
            kind: ws.slot_kind(key.0, key.1),
            shader: s.shader_kind,
            effect: s.effect_clip,
            offline: s.offline_path.is_some(),
            opaque: ws.clip_transport(key).is_some_and(|t| t.opacity > 0.),
            manual_line: s
                .lyrics
                .as_ref()
                .filter(|v| !v.follow_playback)
                .and_then(|v| v.visible_line),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaneCheck {
    /// Sparse model layer, not the display row.
    pub layer: u16,
    pub current: Option<u16>,
    pub action: LaneAction,
    /// A repeated GO restarts the same pad, so that too counts as a change.
    /// A rejected column never partially commits the other rows.
    pub changed: bool,
    /// A live input owns this lane even if its latest upload failed.
    pub capture: Option<bool>,
    /// Expected backing picture on the lane after GO, not a decode promise.
    /// Effects, lyrics and audio are not backing pictures.
    pub visible: bool,
    pub clears_lyrics: bool,
    role: Option<TrackRole>,
    running: Option<Source>,
    target: Option<Source>,
    before_visible: bool,
    bypassed: bool,
    solo: bool,
    bus: CrossfaderBus,
    fader_up: bool,
    pending: bool,
    routed: bool,
}

impl LaneCheck {
    /// Switching the other lanes will not restart this file. A different
    /// visible row or a warmed replacement cannot make it continue.
    pub(crate) fn waiting_to_continue(&self) -> bool {
        self.action == LaneAction::KeepRunning && self.pending
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ColumnCheck {
    /// A reprise can span decks. Its column is an internal anchor only.
    pub column: u16,
    pub reprise: Option<Reprise>,
    pub lanes: [LaneCheck; STAGE_LAYERS.len()],
    /// Structural validity, including at least one compatible picture.
    pub valid: bool,
    pub would_blank: bool,
    project: u64,
    mode: StudioMode,
    take_serial: u64,
    layer_order: [u8; 4],
    transitioning: bool,
    blackout: bool,
    freeze: bool,
    test_card: bool,
    master_up: bool,
    global_bypass: bool,
}

impl ColumnCheck {
    pub(crate) fn target(&self, lane: &LaneCheck) -> Option<u16> {
        match self.reprise {
            None => Some(self.column),
            Some(memory) => memory.at(super::track_index_for_layer(usize::from(lane.layer))?),
        }
    }

    /// Same picture guard as the pointer/MIDI path, including live outputs
    /// while still in Authoring. Other desk locks remain the caller's job.
    pub(crate) fn can_launch(&self, has_outputs: bool) -> bool {
        if self.reprise.is_some() {
            // A recalled mix must actually supply a backing picture, even in
            // Authoring or when the previous Program was already blank.
            return self.valid
                && !self.transitioning
                && !self.blackout
                && !self.freeze
                && !self.test_card
                && self.master_up
                && !self.lanes.iter().any(LaneCheck::waiting_to_continue)
                && self.lanes.iter().any(|lane| lane.visible);
        }
        self.valid && !(self.would_blank && (self.mode == StudioMode::OnAir || has_outputs))
    }
}

fn pending(ws: &StudioWorkspace, signals: PictureSignals, index: usize) -> bool {
    signals.pending[index].is_some_and(|key| {
        ws.running_slot(STAGE_LAYERS[index])
            .is_some_and(|s| (s.column, s.transport.generation) == key)
    })
}

fn describe(
    ws: &StudioWorkspace,
    layer: u16,
    col: u16,
    running: Option<&ClipSlot>,
    planned: Option<SceneLane>,
) -> LaneAction {
    use LaneAction::*;
    let empty = || if running.is_some() { Stop } else { Empty };
    // Never infer a commit from the illustrations below. Only project_scene
    // can authorize a column and specify what each lane actually does.
    match planned {
        Some(SceneLane::Launch(_)) => return Launch,
        Some(SceneLane::Eject) => return empty(),
        _ => {}
    }
    // A rejected column has no plan. Explain all its cells, including any
    // after the first offline pad, without permitting a partial launch.
    if col >= ws.stage_columns() || !ws.clip_matrix.valid_track_slot(layer, col) {
        return Invalid;
    }
    let Some(slot) = ws.clip_matrix.slot(layer, col) else {
        return Invalid;
    };
    if slot.manual_only() {
        return KeepManual;
    }
    if !slot.has_media && slot.offline_path.is_none() {
        return if running.is_some_and(ClipSlot::manual_only) {
            KeepManual
        } else {
            empty()
        };
    }
    match (ws.slot_kind(layer, col), ws.track_role(layer)) {
        (Some(kind), Some(role)) if !kind.fits(role) => KeepIncompatible,
        (Some(_), Some(_)) if slot.offline_path.is_some() => Offline,
        (Some(_), Some(_)) if planned.is_none() => Launch,
        _ => Invalid,
    }
}

impl StudioWorkspace {
    pub(crate) fn column_check(&self, col: u16, signals: PictureSignals) -> ColumnCheck {
        let before = signals.route(self);
        let mut after = before;
        let plan = self.project_scene(col, &mut after);
        if plan.is_none() {
            // project_scene can have visited several rows before rejecting.
            after = before;
        }
        self.describe_column(col, None, plan, signals, before, after)
    }

    fn describe_column(
        &self,
        col: u16,
        reprise: Option<Reprise>,
        plan: Option<[SceneLane; STAGE_LAYERS.len()]>,
        signals: PictureSignals,
        before: super::manual::PictureRoute,
        after: super::manual::PictureRoute,
    ) -> ColumnCheck {
        let would_blank = plan.is_some() && before.loses_picture(self, &after);
        let lanes = std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            let current = self.running_slot(layer);
            let lyrics = current.and_then(|s| s.lyrics.as_ref());
            let target = reprise.map_or(Some(col), |memory| memory.at(i));
            let mut action = match (reprise, plan) {
                (None, _) => describe(self, layer, col, current, plan.map(|p| p[i])),
                (Some(_), Some(p)) => match p[i] {
                    SceneLane::Launch(_) => LaneAction::Launch,
                    SceneLane::Eject => LaneAction::Stop,
                    SceneLane::Preserve if current.is_some() => LaneAction::KeepRunning,
                    SceneLane::Preserve => LaneAction::Empty,
                },
                _ => LaneAction::Invalid,
            };
            // A preserved manual lane can still be cleared by another row.
            // Use the same predicate as clear_bound_lyrics, not the selected
            // preview line or the title on the destination pad.
            if let (Some(p), Some(v)) = (plan, lyrics) {
                if matches!(p[i], SceneLane::Preserve)
                    && STAGE_LAYERS.into_iter().zip(p).any(|(other, op)| {
                        other != layer
                            && matches!(op, SceneLane::Launch(id) if v.clears_on_trigger(other, id))
                    })
                {
                    action = LaneAction::ClearLyrics;
                }
            }
            let changed = plan.is_some()
                && matches!(
                    action,
                    LaneAction::Launch | LaneAction::Stop | LaneAction::ClearLyrics
                );
            let strip = &self.arena.layer_strips[usize::from(layer)];
            LaneCheck {
                layer,
                current: current.map(|s| s.column),
                action,
                changed,
                capture: signals
                    .capture
                    .filter(|&(l, _)| l == layer)
                    .map(|(_, ready)| ready),
                visible: after.visible(self, i),
                clears_lyrics: changed && lyrics.is_some(),
                role: self.track_role(layer),
                running: current.map(|s| Source::of(self, s)),
                target: target
                    .and_then(|column| self.clip_matrix.slot(layer, column))
                    .map(|s| Source::of(self, s)),
                before_visible: before.visible(self, i),
                bypassed: strip.bypassed,
                solo: strip.solo,
                bus: strip.bus,
                fader_up: before.opacity[i] > 0.,
                pending: reprise.is_some() && pending(self, signals, i),
                routed: reprise.is_some() && before.visible_if(self, i, None, true),
            }
        });
        ColumnCheck {
            column: col,
            reprise,
            lanes,
            valid: plan.is_some(),
            would_blank,
            project: self.arena.project_generation,
            mode: self.mode,
            take_serial: self.take_serial(),
            layer_order: self.layer_indices(),
            transitioning: self.arena.take_active,
            blackout: self.arena.blackout,
            freeze: self.arena.freeze_hold,
            test_card: self.arena.show_test_card,
            master_up: before.master > 0.,
            global_bypass: reprise.is_some() && self.arena.global_bypass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{parse_lrc, LyricBinding, LyricVisual};

    fn show() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_shader(0, 8, 1, "Incoming").unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(1, 1).unwrap();
        ws
    }

    #[test]
    fn column_check_describes_actual_go_without_touching_program_or_preview() {
        let mut ws = show();
        ws.select_clip_for_preview(3, 2).unwrap();
        let before = ws.clip_matrix.slots.clone();
        let selected = ws.arena.selected_clip;
        let check = ws.column_check(8, PictureSignals::default());
        assert!(check.can_launch(true));
        assert_eq!(check.lanes.map(|s| s.layer), STAGE_LAYERS);
        assert_eq!(
            check.lanes.map(|s| s.action),
            [
                LaneAction::Launch,
                LaneAction::Stop,
                LaneAction::Empty,
                LaneAction::Empty,
            ]
        );
        assert_eq!(check.lanes.map(|s| s.changed), [true, true, false, false]);
        assert_eq!(
            check.lanes.map(|s| s.current),
            [Some(0), Some(1), None, None]
        );
        assert_eq!(ws.clip_matrix.slots, before);
        assert_eq!(ws.arena.selected_clip, selected);
        ws.commit_preflighted_column(8).unwrap();
        assert_eq!(ws.running_slot(0).unwrap().column, 8);
        assert!(ws.running_slot(1).is_none());
        let repeat = ws.column_check(8, PictureSignals::default());
        assert!(repeat.lanes[0].changed);
        assert_eq!(repeat.lanes[1].action, LaneAction::Empty);
        assert_ne!(check, repeat);
    }

    #[test]
    fn column_check_offline_and_parked_follow_the_exact_same_atomic_plan() {
        let mut ws = show();
        let missing = ws.clip_matrix.slot_mut(1, 8).unwrap();
        missing.offline_path = Some("not-on-this-machine.mov".into());
        let check = ws.column_check(8, PictureSignals::default());
        assert_eq!(check.lanes[1].action, LaneAction::Offline);
        assert!(!check.valid && !check.can_launch(false));
        assert!(check.lanes.iter().all(|l| !l.changed));
        assert!(ws.commit_preflighted_column(8).is_err());
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
        ws.eject_arena_layer(1);
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        let parked = ws.column_check(8, PictureSignals::default());
        assert_eq!(parked.lanes[1].action, LaneAction::KeepIncompatible);
        assert!(parked.can_launch(true));
        assert!(ws.commit_preflighted_column(8).is_ok());
        for col in [STAGE_COLUMNS, u16::MAX] {
            let invalid = ws.column_check(col, PictureSignals::default());
            assert!(!invalid.valid);
            assert!(invalid
                .lanes
                .iter()
                .all(|s| s.action == LaneAction::Invalid));
        }
        ws.clip_matrix.slot_mut(3, 8).unwrap().id = u32::MAX;
        assert_eq!(
            ws.column_check(8, PictureSignals::default()).lanes[2].action,
            LaneAction::Invalid
        );
    }

    #[test]
    fn column_check_identifies_bound_lyrics_and_never_advances_manual_lines() {
        let mut ws = show();
        ws.set_track_role(4, TrackRole::Lyrics).unwrap();
        let mut visual = LyricVisual::new(parse_lrc("[00:00]Verse\n[00:01]Chorus").unwrap());
        visual.binding = Some(LyricBinding {
            track_id: 0,
            clip_id: Some(ws.clip_matrix.slot(0, 0).unwrap().id),
            clear_on_other_clip_on_track: true,
        });
        ws.assign_slot_lyrics(4, 12, visual, "Verse").unwrap();
        ws.trigger_clip_live(4, 12).unwrap();
        let signals = PictureSignals::default();
        let unchanged = ws.column_check(0, signals);
        assert!(!unchanged.lanes[3].changed && !unchanged.lanes[3].clears_lyrics);
        let manual = ws.column_check(12, signals);
        assert_eq!(manual.lanes[3].action, LaneAction::KeepManual);
        assert!(!manual.valid);
        let clear = ws.column_check(8, signals);
        assert_eq!(clear.lanes[3].action, LaneAction::ClearLyrics);
        assert!(clear.lanes[3].changed && clear.lanes[3].clears_lyrics);
        assert_eq!(
            ws.running_slot(4)
                .unwrap()
                .lyrics
                .as_ref()
                .unwrap()
                .current_text(),
            Some("Verse")
        );
        ws.commit_preflighted_column(8).unwrap();
        assert!(ws.running_slot(4).is_none());
    }

    #[test]
    fn column_check_same_lane_replacement_reports_both_picture_and_lyric_change() {
        let mut ws = show();
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        let visual = LyricVisual::new(parse_lrc("[00:00]Verse").unwrap());
        ws.assign_slot_lyrics(1, 12, visual, "Verse").unwrap();
        ws.trigger_clip_live(1, 12).unwrap();
        let signals = PictureSignals::default();
        assert_eq!(
            ws.column_check(8, signals).lanes[1].action,
            LaneAction::KeepManual
        );
        let replace = ws.column_check(0, signals).lanes[1];
        assert_eq!(replace.action, LaneAction::Launch);
        assert!(replace.clears_lyrics && replace.changed);
        ws.commit_preflighted_column(0).unwrap();
        assert_eq!(ws.running_slot(1).unwrap().column, 0);
    }

    #[test]
    fn column_check_matches_last_picture_guard_with_capture_and_pending_files() {
        let mut ws = show();
        ws.arena.layer_strips[0].bypassed = true;
        let signals = PictureSignals::default();
        let masked = ws.column_check(8, signals);
        assert!(masked.valid && masked.would_blank && !masked.lanes[0].visible);
        assert!(masked.can_launch(false) && !masked.can_launch(true));
        ws.mode = StudioMode::OnAir;
        assert!(!ws.column_check(8, signals).can_launch(false));
        ws.arena.layer_strips[0].bypassed = false;
        for ready in [true, false] {
            let input = PictureSignals::observe(&ws, Some(0), [ready, true, true, true]);
            let check = ws.column_check(8, input);
            assert_eq!(check.lanes[0].capture, Some(ready));
            assert_eq!(check.lanes[0].visible, ready);
            assert_eq!(check.can_launch(true), ready);
            assert_eq!(
                check.can_launch(false),
                ws.scene_plan_with(8, input).is_some()
            );
        }
        ws.mode = StudioMode::Authoring;
        ws.assign_slot_media(
            1,
            10,
            "waiting.mov".into(),
            "Pending".into(),
            "video".into(),
            (1, 1),
        )
        .unwrap();
        ws.trigger_clip_live(1, 10).unwrap();
        let pending = PictureSignals::observe(&ws, None, [true, false, true, true]);
        assert_ne!(ws.column_check(8, signals), ws.column_check(8, pending));
        for col in 0..STAGE_COLUMNS {
            let check = ws.column_check(col, pending);
            assert_eq!(check.valid, ws.is_launchable_with(col, pending));
            assert_eq!(check.would_blank, ws.would_blank_column_with(col, pending));
        }
    }

    #[test]
    fn column_check_fingerprint_ignores_phase_but_tracks_pads_routes_and_go() {
        let mut ws = show();
        let check = |ws: &StudioWorkspace| ws.column_check(8, PictureSignals::default());
        let original = check(&ws);
        ws.advance_playback(0.15);
        ws.select_clip_for_preview(3, 2).unwrap();
        ws.clip_matrix.set_layer_opacity(0, 0.75).unwrap();
        assert_eq!(original, check(&ws));
        ws.trigger_clip_live(0, 0).unwrap();
        let hit = check(&ws);
        assert_ne!(original, hit);
        ws.assign_slot_shader(0, 8, 1, "Reassigned").unwrap();
        let assigned = check(&ws);
        assert_ne!(hit, assigned);
        ws.arena.layer_strips[0].bypassed = true;
        assert_ne!(assigned, check(&ws));
        ws.arena.layer_strips[0].bypassed = false;
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        assert_ne!(assigned, check(&ws));
        {
            let before = check(&ws);
            ws.clip_matrix.slot_mut(0, 8).unwrap().transport.media_epoch += 1;
            assert_ne!(before, check(&ws));
        }
    }
}
