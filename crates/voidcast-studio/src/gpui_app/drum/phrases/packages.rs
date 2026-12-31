//! Community gestures enter a new, undoable scratch slot, never the playing loop.
use super::*;

impl PhraseDesk {
    pub(in crate::gpui_app) fn shared_gesture(&self, index: usize) -> Option<&DrumPhrase> {
        if self.book.busy() || self.pending.is_some() {
            return None;
        }
        self.book.get(index)
    }

    fn shared_destination(&self, drum: &DrumState) -> Option<usize> {
        if self.book.busy()
            || self.pending.is_some()
            || self.book.error().is_some()
            || !matches!(self.surface, Surface::Closed | Surface::Studio)
            || matches!(
                drum.loop_mode(),
                DrumLoopMode::Armed | DrumLoopMode::Recording
            )
        {
            return None;
        }
        // F7 sits over J. Honor a deliberately selected empty slot, but do
        // not replace its undo/redo history or a queued performance snapshot.
        let free = |&i: &usize| self.unused(i) && !drum.phrase_protected(i as u64 + 1);
        if self.surface == Surface::Studio && free(&self.slot) {
            return Some(self.slot);
        }
        (0..self.work.len()).find(free)
    }

    fn stage_gesture(&mut self, drum: &DrumState, slot: usize, next: &DrumPhrase) -> bool {
        if self.shared_destination(drum) != Some(slot)
            || !drum.phrase_safe(next)
            || !self.work[slot].replace(Some(next.clone()), false)
        {
            return false;
        }
        // Commit first; a rejected click must not dismiss a source,
        // invalidate a stroke, or switch the operator's selected draft.
        self.surface = Surface::Studio;
        self.leave_source();
        self.seat = Default::default();
        self.was_auditioning = false;
        self.selected_once = true;
        self.slot = slot;
        self.update_draft();
        true
    }
}

impl VoidCastStudioView {
    // The drawer is still open here. Unlike a J keypress, the next step is
    // always an editor, never a toggle. Recheck both at render and at click.
    pub(in crate::gpui_app) fn pack_gesture_target(
        &self,
        next: &DrumPhrase,
    ) -> Result<usize, &'static str> {
        if self.workspace.mode != StudioMode::Authoring
            || self.phrases.surface == Surface::Live
            || self.on_air_hold.armed()
            || self.show_splash
            || self.workspace.arena.show_midi_map
            || self.pad_properties.is_some()
            || self.column_rename.is_some()
            || self.track_rename_index.is_some()
            || self.pad_editor_open()
            || self.fx_name_pending()
        {
            return Err(self.tr(crate::msg::performance::FINISH_CURRENT_EDIT_STUDIO_FIRST));
        }
        let drum = &self.workspace.arena.drum;
        if !drum.phrase_safe(next) {
            return Err(self.tr(crate::msg::performance::PHRASE_USES_MANUAL_ONLY_PAD));
        }
        if let Some(slot) = self.phrases.shared_destination(drum) {
            return Ok(slot);
        }
        if matches!(
            drum.loop_mode(),
            DrumLoopMode::Armed | DrumLoopMode::Recording
        ) {
            Err(self.tr(crate::msg::performance::FINISH_RECORDING_LOOP_FIRST))
        } else if let Some(error) = self.phrases.book.error() {
            Err(error.label(self.prefs.english))
        } else if self.phrases.book.busy() || self.phrases.pending.is_some() {
            Err(self.tr(crate::msg::performance::WAIT_PHRASE_SAVE_FINISH))
        } else {
            Err(self.tr(crate::msg::performance::NO_FREE_DRAFTS_UNDO_REDO_HISTORY))
        }
    }

    pub(in crate::gpui_app) fn open_pack_gesture(
        &mut self,
        project: u64,
        slot: usize,
        next: &DrumPhrase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if !window.is_window_active()
            || project != self.workspace.arena.project_generation
            || project != self.phrases.project
            || self.pack_gesture_target(next)? != slot
            || !self
                .phrases
                .stage_gesture(&self.workspace.arena.drum, slot, next)
        {
            return Err(self.tr(crate::msg::performance::SHOW_SLOT_CHANGED_PICK_AGAIN));
        }

        // No Program transport call: retire only private gestures, including
        // queued controller strikes from the previous rehearsal.
        self.reset_glide_surface();
        self.stop_draft_preview();
        self.phrases.practice = Default::default();
        self.midi_router.end_pad_preview(Instant::now());
        self.pad_desk.confirm = None;
        self.show_drawer(None, window, cx);
        self.phrases
            .notify(self.tr(crate::msg::performance::ADDED_DRAFT_UNDO_AVAILABLE));
        cx.stop_propagation();
        cx.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_is_undoable_not_saved_or_played_and_cannot_take_a_redo_slot() {
        let drum = DrumState::default();
        let mut desk = PhraseDesk::default();
        let image = DrumPhrase::single(0, 1, 93).unwrap();
        assert!(drum.phrase_safe(&image));
        assert_eq!(desk.shared_destination(&drum), Some(0));
        assert!(!desk.stage_gesture(&drum, usize::MAX, &image));
        assert!(desk.stage_gesture(&drum, 0, &image));
        assert_eq!(desk.surface, Surface::Studio);
        assert_eq!(desk.page, Page::Steps);
        assert_eq!(desk.dirty_slots(), 1);
        assert!(desk.shared_gesture(0).is_none());
        assert_eq!(desk.selected().phrase(), Some(&image));
        assert!(!desk.stage_gesture(&drum, 0, &image));
        assert!(desk.apply(&drum, Edit::Undo));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 0);
        assert_eq!(desk.shared_destination(&drum), Some(1));
        assert!(!desk.stage_gesture(&drum, 0, &image));
        assert!(desk.work[0].can_redo());
        for i in 1..4 {
            assert!(desk.stage_gesture(&drum, i, &image));
        }
        assert_eq!(desk.shared_destination(&drum), None);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Empty);
    }

    #[test]
    fn open_studio_uses_the_selected_clean_slot_and_rejects_a_stale_target() {
        let drum = DrumState::default();
        let mut desk = PhraseDesk {
            surface: Surface::Studio,
            slot: 2,
            page: Page::Templates,
            ..Default::default()
        };
        let image = DrumPhrase::single_hold(0, 2, 4, 91).unwrap();
        assert_eq!(desk.shared_destination(&drum), Some(2));
        assert!(!desk.stage_gesture(&drum, 0, &image));
        assert_eq!(desk.page, Page::Templates);
        assert_eq!(desk.dirty_slots(), 0);
        assert!(desk.stage_gesture(&drum, 2, &image));
        assert_eq!(desk.slot, 2);
        assert_eq!(desk.selected().phrase(), Some(&image));
        assert_eq!(desk.page, Page::Steps);
    }

    #[test]
    fn studio_import_and_undo_leave_program_queue_and_original_draft_in_place() {
        let mut drum = DrumState::default();
        let playing = DrumPhrase::single(0, 0, 80).unwrap();
        let fill = DrumPhrase::single(2, 3, 90).unwrap();
        let original = DrumPhrase::single(1, 4, 103).unwrap();
        let imported = DrumPhrase::single_hold(3, 1, 4, 94).unwrap();
        assert!(drum.launch_phrase(&playing, 1, false));
        assert!(drum.launch_phrase(&fill, 3, true));
        let cursor = drum.loop_step();
        for page in [Page::Borrow, Page::Glide, Page::Variations, Page::Steps] {
            let mut desk = PhraseDesk {
                surface: Surface::Studio,
                slot: 1,
                last_take: Some(playing.clone()),
                ..Default::default()
            };
            assert!(desk.work[1].replace(Some(original.clone()), false));
            desk.update_draft();
            desk.page = page;
            desk.source = (page == Page::Borrow).then(Box::default);
            desk.was_auditioning = true;
            desk.confirm = Some((Write::Delete(1), Instant::now()));
            let rev = desk.revision;
            assert_eq!(desk.shared_destination(&drum), Some(3));
            assert!(desk.stage_gesture(&drum, 3, &imported));
            assert_eq!(desk.surface, Surface::Studio);
            assert_eq!(desk.page, Page::Steps);
            assert_eq!(desk.selected().phrase(), Some(&imported));
            assert_eq!(desk.dirty_slots(), 0b1010);
            assert_ne!(desk.revision, rev);
            assert!(desk.source.is_none() && desk.confirm.is_none() && !desk.was_auditioning);
            assert!(desk.apply(&drum, Edit::Undo));
            desk.update_draft();
            assert!(desk.selected().phrase().is_none() && desk.selected().can_redo());
            assert_eq!(desk.dirty_slots(), 0b0010);
            assert_eq!(desk.shared_destination(&drum), None);
            assert!(desk.apply(&drum, Edit::Redo));
            desk.update_draft();
            assert_eq!(desk.selected().phrase(), Some(&imported));
            assert_eq!(desk.work[1].phrase(), Some(&original));
            assert_eq!(desk.last_take.as_ref(), Some(&playing));
            assert_eq!(drum.loop_mode(), DrumLoopMode::Playing);
            assert_eq!(drum.loop_step(), cursor);
            assert!(drum.matches_phrase(&playing));
            assert_eq!(drum.active_phrase(), Some(1));
            assert_eq!(drum.queued_phrase(), Some(3));
            assert!(drum.queued_fill());
        }
    }

    #[test]
    fn rejected_import_preserves_current_page_preview_and_redo() {
        let mut drum = DrumState::default();
        let mut desk = PhraseDesk {
            surface: Surface::Studio,
            ..Default::default()
        };
        let original = DrumPhrase::single(1, 4, 100).unwrap();
        let next = DrumPhrase::single(0, 5, 90).unwrap();
        assert!(desk.work[0].replace(Some(original.clone()), false));
        assert!(desk.work[0].replace(Some(next.clone()), false));
        assert!(desk.apply(&drum, Edit::Undo));
        desk.update_draft();
        desk.source = Some(Box::default());
        desk.page = Page::Borrow;
        desk.was_auditioning = true;
        let rev = desk.revision;
        assert_eq!(desk.shared_destination(&drum), Some(1));
        assert!(!desk.stage_gesture(&drum, 0, &next));
        desk.surface = Surface::Live;
        assert!(!desk.stage_gesture(&drum, 1, &next));
        assert_eq!(desk.surface, Surface::Live);
        desk.surface = Surface::Studio;
        desk.pending = Some(Write::Save(0));
        assert!(!desk.stage_gesture(&drum, 1, &next));
        desk.pending = None;
        assert!(drum.set_effect(0, Some(3)));
        assert!(!desk.stage_gesture(&drum, 1, &next));
        assert!(drum.set_effect(0, None));
        drum.arm_loop();
        assert!(!desk.stage_gesture(&drum, 1, &next));
        drum.keyboard(2, 96);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Recording);
        assert!(!desk.stage_gesture(&drum, 1, &next));
        assert_eq!(desk.slot, 0);
        assert_eq!(desk.page, Page::Borrow);
        assert_eq!(desk.revision, rev);
        assert!(desk.source.is_some() && desk.was_auditioning);
        assert_eq!(desk.selected().phrase(), Some(&original));
        assert!(desk.selected().can_redo() && desk.unused(1));
    }
}
