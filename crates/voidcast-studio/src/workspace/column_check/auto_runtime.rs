//! One mixed-deck GO. Preserve every unassigned row and already running
//! transport. Use the same transaction and first-frame barrier as column GO.
use super::*;
use crate::autoshow::Cue;

impl StudioWorkspace {
    /// Only the ordinary authoring transport owns these transactions. A
    /// partially updated mode or tally is not permission to change a bus.
    pub(crate) fn auto_editor_unlocked(&self) -> bool {
        self.mode == StudioMode::Authoring
            && !self.tally.structural_locked
            && !self.tally.on_air
            && !self.tally.exit_hotkey_inhibited
            && !self.hotfix.open
    }

    pub(crate) fn commit_auto_cue(&mut self, cue: &Cue, signals: PictureSignals) -> bool {
        let a = &self.arena;
        if !self.auto_editor_unlocked()
            || a.take_active
            || a.take_target.is_some()
            || a.take_returning
            || self.waiting_preview().is_some()
            || a.freeze_hold
            || a.blackout
            || a.show_midi_map
            || a.show_test_card
            || a.midi_learn_armed.is_some()
            || a.global_bypass
            || a.audition.draft.is_some()
            || a.audition.next_beat
            || a.piano_flash.strobe
            || !(0.0..=0.08).contains(&a.knobs[4].value)
            || !(a.master_opacity > 0. && a.master_opacity <= 1.)
            || !(0.0..=1.0).contains(&a.crossfader)
            || signals.capture.is_some()
        {
            return false;
        }
        let before = signals.route(self);
        let mut after = before;
        let mut plan = [SceneLane::Preserve; 4];
        let mut changed = false;
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            let running = self.running_slot(layer);
            if self
                .clip_matrix
                .active_slot_per_layer
                .get(usize::from(layer))
                .copied()
                != Some(running.map(|slot| slot.id))
                || pending(self, signals, i)
            {
                return false;
            }
            let Some(col) = cue.columns[i] else {
                continue;
            };
            let Ok(slot) = self.check_clip_trigger(layer, col) else {
                return false;
            };
            if !self.picture_pad(layer, col)
                || slot.manual_only()
                || slot.effect_clip.is_some()
                || running.is_some_and(ClipSlot::manual_only)
                || !(0.0..=1.0).contains(&cue.opacity[i])
                || !(0.0..=1.0).contains(&after.opacity[i])
            {
                return false;
            }
            after.opacity[i] *= cue.opacity[i];
            after.columns[i] = Some(col);
            if running.is_none_or(|s| s.column != col) {
                plan[i] = SceneLane::Launch(slot.id);
                changed = true;
            }
        }
        // Never let automation release a lyric binding as a side effect.
        let clears_text = STAGE_LAYERS.into_iter().any(|l| {
            self.running_slot(l)
                .and_then(|s| s.lyrics.as_ref())
                .is_some_and(|v| {
                    STAGE_LAYERS.into_iter().zip(plan).any(|(other, op)| {
                        matches!(op, SceneLane::Launch(id) if v.clears_on_trigger(other, id))
                    })
                })
        });
        // Check visibility AFTER the temporary per-cue gains, even without
        // external outputs, and require one of the assigned pictures.
        if clears_text
            || before.loses_picture(self, &after)
            || !(0..4).any(|i| cue.columns[i].is_some() && after.visible(self, i))
        {
            return false;
        }
        !changed || self.commit_scene_plan(plan, None).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autoshow::{AutoFx, Transition};
    fn cue() -> Cue {
        Cue {
            at_ms: 0,
            columns: [Some(0), Some(12), None, None],
            opacity: [1., 0.7, 1., 1.],
            transition: Transition::Cut,
            fade_ms: 0,
            fx: AutoFx::Bloom,
            intensity: 0.4,
        }
    }
    fn desk() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.assign_slot_shader(1, 12, 1, "Top").unwrap();
        ws.trigger_clip_live(4, 1).unwrap();
        ws
    }
    #[test]
    fn auto_cues_commit_together_keep_manual_lanes_and_do_not_restart() {
        let mut ws = desk();
        let manual = ws.running_slot(4).unwrap().clone();
        let mut bad = cue();
        bad.columns[1] = Some(ws.stage_columns());
        assert!(!ws.commit_auto_cue(&bad, Default::default()));
        assert!(ws.running_slot(0).is_none());
        assert!(ws.commit_auto_cue(&cue(), Default::default()));
        let slot = ws.running_slot(0).unwrap().clone();
        assert_eq!(ws.running_slot(1).unwrap().column, 12);
        assert!(ws.commit_auto_cue(&cue(), Default::default()));
        assert_eq!(ws.running_slot(0), Some(&slot));
        assert_eq!(ws.running_slot(4), Some(&manual));
    }

    #[test]
    fn auto_editor_never_commits_a_current_score_while_locked() {
        use crate::autoshow::{AutoShow, SongAnalysis, Style};
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let show =
            AutoShow::generate(&ws, SongAnalysis::preset(120., 30_000), Style::Techno).unwrap();
        let revision = show.revision();
        let first = *show.cue_at(0).unwrap();
        ws.auto_show = Some(show);
        ws.enter_on_air().unwrap();
        let before = ws.clip_matrix.slots.clone();
        let rack = ws.arena.effects_stack.clone();
        let strips = ws.arena.layer_strips.clone();
        assert!(!ws.auto_editor_unlocked());
        assert!(!ws.commit_auto_cue(&first, Default::default()));
        assert_eq!(ws.clip_matrix.slots, before);
        assert_eq!(ws.arena.effects_stack, rack);
        assert_eq!(ws.arena.layer_strips, strips);
        assert_eq!(ws.auto_show.as_ref().unwrap().revision(), revision);
        assert_eq!(ws.mode, StudioMode::OnAir);
        assert!(ws.tally.structural_locked && ws.tally.on_air && ws.tally.exit_hotkey_inhibited);

        // No single contradictory mode or tally flag enables playback.
        ws.exit_on_air();
        assert!(ws.auto_editor_unlocked());
        let conflicts: &[fn(&mut StudioWorkspace)] = &[
            |w| w.mode = StudioMode::OnAir,
            |w| w.tally.on_air = true,
            |w| w.tally.structural_locked = true,
            |w| w.tally.exit_hotkey_inhibited = true,
            |w| w.hotfix.open = true,
        ];
        for change in conflicts {
            let mut changed = ws.clone();
            change(&mut changed);
            assert!(!changed.commit_auto_cue(&first, Default::default()));
            assert_eq!(changed.clip_matrix.slots, before);
        }
        assert!(ws.commit_auto_cue(&first, Default::default()));
    }

    #[test]
    fn auto_cues_cannot_override_transitions_covers_or_route_guards() {
        let gates: &[fn(&mut StudioWorkspace)] = &[
            |ws| ws.arena.freeze_hold = true,
            |ws| ws.arena.blackout = true,
            |ws| ws.mode = StudioMode::OnAir,
            |ws| ws.arena.take_active = true,
            |ws| ws.arena.show_midi_map = true,
            |ws| ws.arena.master_opacity = 0.,
            |ws| ws.arena.audition.next_beat = true,
            |ws| ws.arena.piano_flash.strobe = true,
            |ws| ws.clip_matrix.layer_opacity.fill(0.),
        ];
        for guard in gates {
            let mut ws = desk();
            guard(&mut ws);
            let slots = ws.clip_matrix.slots.clone();
            assert!(!ws.commit_auto_cue(&cue(), Default::default()));
            assert_eq!(slots, ws.clip_matrix.slots);
        }
        let mut ws = desk();
        let signals = PictureSignals::observe(&ws, Some(0), [true; 4]);
        assert!(!ws.commit_auto_cue(&cue(), signals));
        let mut blank = cue();
        blank.opacity.fill(0.);
        assert!(!ws.commit_auto_cue(&blank, Default::default()));
        assert!(ws.running_slot(0).is_none());
    }
}
