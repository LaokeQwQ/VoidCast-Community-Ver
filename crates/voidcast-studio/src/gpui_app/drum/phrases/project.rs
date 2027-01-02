//! A key press is scoped to exactly one bank. Swapping banks swaps the
//! working prints too, so a local retry can never target the show.
use super::*;

#[derive(Default)]
pub(super) struct Alternate {
    book: PhraseBook,
    work: [Draft; 4],
}

impl PhraseDesk {
    pub(super) fn bound(local: PhraseBook, ws: &StudioWorkspace) -> Self {
        let mut desk = Self::init(PhraseBook::for_show(ws), ws.arena.project_generation);
        desk.other = Box::new(Alternate {
            work: std::array::from_fn(|i| Draft::from_saved(local.get(i))),
            book: local,
        });
        desk
    }

    fn rebind(&mut self, ws: &StudioWorkspace) {
        let local = if self.book.in_show() {
            std::mem::take(&mut self.other.book)
        } else {
            std::mem::take(&mut self.book)
        };
        let revision = self.revision.wrapping_add(1);
        *self = Self::bound(local, ws);
        self.revision = revision;
    }

    pub(super) fn hidden_drafts(&self) -> u8 {
        Self::dirty_mask(&self.other.work)
    }

    pub(super) fn other_phrase(&self, slot: usize) -> Option<&DrumPhrase> {
        if self.other.book.error().is_some() || self.other.book.busy() {
            return None;
        }
        self.other.book.get(slot)
    }

    pub(super) fn can_swap(&self, drum: &DrumState) -> bool {
        !self.book.busy()
            && !self.other.book.busy()
            && self.book.in_show() != self.other.book.in_show()
            && matches!(
                drum.loop_mode(),
                DrumLoopMode::Empty | DrumLoopMode::Stopped
            )
    }

    fn swap(&mut self, drum: &DrumState) -> bool {
        if !self.can_swap(drum) {
            return false;
        }
        std::mem::swap(&mut self.book, &mut self.other.book);
        std::mem::swap(&mut self.work, &mut self.other.work);
        self.page = Page::Steps;
        self.leave_source();
        self.seat = Default::default();
        self.invalidate();
        true
    }

    pub(super) fn travel_show(&mut self, ws: &mut StudioWorkspace, redo: bool) -> bool {
        let Some(i) = self.book.history_slot(redo) else {
            return false;
        };
        // The user must first save or discard an outstanding draft at the
        // destination. Undoing a show write never erases draft edits.
        if self.work[i].changed || self.book.travel_show(ws, redo) != Some(i) {
            return false;
        }
        self.slot = i;
        self.work[i].replace(self.book.get(i).cloned(), false);
        self.seat = Default::default();
        self.update_draft();
        true
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn can_replace_phrase_desk(&mut self, cx: &mut Context<Self>) -> bool {
        let reason = if self.phrase_save_pending() {
            self.tr(crate::msg::performance::WAIT_PHRASE_SAVE_FINISH)
        } else if self.unsaved_phrase_slots() != 0 {
            self.tr(crate::msg::performance::RESOLVE_PHRASE_DRAFTS)
        } else {
            return true;
        };
        self.show_panel.reset_confirmation();
        self.flash(reason);
        cx.notify();
        false
    }

    pub(in crate::gpui_app) fn reset_show_phrases(&mut self) {
        self.dismiss_phrases();
        // A deck-only import keeps the workspace and its draft history.
        if self.phrases.project == self.workspace.arena.project_generation {
            return;
        }
        // Normal replacement waits at the action guard. A forced boundary
        // must never commit a late local result into a new show's drafts.
        if self.phrases.book.busy() && self.phrases.book.poll().is_none() {
            return;
        }
        if self.capture_path.is_none() {
            self.phrases.rebind(&self.workspace);
        } else {
            self.phrases = PhraseDesk::init(
                PhraseBook::default(),
                self.workspace.arena.project_generation,
            );
        }
    }

    pub(super) fn select_phrase_bank(&mut self, show: bool) {
        if self.phrases.book.in_show() == show {
            return;
        }
        if !self.phrases.can_swap(&self.workspace.arena.drum) {
            self.phrases
                .notify(self.tr(crate::msg::performance::STOP_BEFORE_PHRASE_SWITCH));
            return;
        }
        self.reset_glide_surface();
        self.stop_draft_preview();
        self.phrases.swap(&self.workspace.arena.drum);
        let label = if show {
            crate::msg::performance::SHOW_BANK_HINT
        } else {
            crate::msg::performance::LOCAL_BANK_HINT
        };
        self.phrases.notify(self.tr(label));
    }

    pub(super) fn show_phrases_changed(&mut self) {
        self.show_guard.observe(&self.workspace, true);
        self.refresh_draft_preview();
        self.phrases
            .notify(self.tr(crate::msg::performance::SHOW_PHRASE_COMMITTED));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show_file::{edit_key, save, write_version, LoadedShow};

    fn tap(pad: usize, step: usize) -> DrumPhrase {
        DrumPhrase::single(pad, step, 98).unwrap()
    }

    fn store(desk: &mut PhraseDesk, ws: &mut StudioWorkspace, i: usize, value: Option<DrumPhrase>) {
        let action = if value.is_some() {
            Write::Save(i)
        } else {
            Write::Delete(i)
        };
        desk.slot = i;
        if value.is_some() {
            desk.work[i].replace(value.clone(), false);
            desk.update_draft();
        }
        assert!(desk.book.write_show(ws, i, value));
        desk.committed(action);
        assert!(!desk.work[i].changed);
    }

    #[test]
    fn phrase_project_journal_distinguishes_no_shelf_from_deliberately_cleared() {
        let mut ws = StudioWorkspace::new();
        let mut desk = PhraseDesk::bound(PhraseBook::default(), &ws);
        let key = edit_key(&ws).unwrap();
        assert!(desk.book.in_show() && desk.book.writable());
        assert_eq!(write_version(&ws), 7);
        assert!(!desk.book.write_show(&mut ws, 0, None));
        assert!(!desk.book.write_show(&mut ws, 4, Some(tap(0, 0))));
        let a = tap(1, 1);
        let b = tap(2, 4);
        store(&mut desk, &mut ws, 3, Some(a.clone()));
        let snapshot = ws.clone();
        assert_eq!(write_version(&ws), 8);
        assert_ne!(edit_key(&ws).unwrap(), key);
        store(&mut desk, &mut ws, 3, Some(b.clone()));
        assert_eq!(
            snapshot.drum_phrases.as_ref().unwrap()[3].as_ref(),
            Some(&a)
        );
        store(&mut desk, &mut ws, 3, None);
        assert_eq!(ws.drum_phrases, Some(Default::default()));
        assert_eq!(write_version(&ws), 8);
        assert!(desk.travel_show(&mut ws, false));
        assert_eq!(desk.selected().phrase(), Some(&b));
        assert!(desk.travel_show(&mut ws, false));
        assert_eq!(desk.selected().phrase(), Some(&a));
        assert!(desk.travel_show(&mut ws, false));
        assert!(!desk.travel_show(&mut ws, false));
        assert!(ws.drum_phrases.is_none());
        assert_eq!(edit_key(&ws).unwrap(), key);
        assert_eq!(write_version(&ws), 7);
        assert!(desk.travel_show(&mut ws, true));
        assert_eq!(ws.drum_phrases, snapshot.drum_phrases);
        store(&mut desk, &mut ws, 1, Some(tap(0, 8)));
        assert!(!desk.travel_show(&mut ws, true));
        assert_eq!(desk.book.get(3), Some(&a));
        assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Empty);
    }

    #[test]
    fn phrase_project_round_trip_never_migrates_or_overwrites_the_local_library() {
        let dir = tempfile::tempdir().unwrap();
        let local = tap(1, 5);
        {
            let mut book = PhraseBook::load(dir.path());
            book.submit(0, Some(local.clone())).unwrap();
            // Drop joins the explicit write.
        }
        let library = dir.path().join("drum-phrases-v1.json");
        let original = std::fs::read(&library).unwrap();
        let mut ws = StudioWorkspace::new();
        let mut desk = PhraseDesk::bound(PhraseBook::load(dir.path()), &ws);
        assert!(desk.book.get(0).is_none());
        assert_eq!(desk.other_phrase(0), Some(&local));
        assert!(desk.apply(&ws.arena.drum, Edit::OtherBank));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 1);
        assert!(ws.drum_phrases.is_none());
        assert!(desk.swap(&ws.arena.drum));
        assert_eq!(desk.book.get(0), Some(&local));
        assert_eq!(desk.hidden_drafts(), 1);
        assert_eq!(desk.dirty_slots(), 0);
        assert!(desk.swap(&ws.arena.drum));
        assert_eq!(desk.selected().phrase(), Some(&local));
        assert!(desk.apply(&ws.arena.drum, Edit::Undo));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 0);

        let legacy = save(&ws, &dir.path().join("old.voidshow"), None).unwrap();
        assert_eq!(legacy.version(), 7);
        let phrase = DrumPhrase::single_hold(0, 3, 6, 76).unwrap();
        store(&mut desk, &mut ws, 0, Some(phrase.clone()));
        let path = dir.path().join("tour.voidshow");
        save(&ws, &path, None).unwrap();
        let first = std::fs::read(&path).unwrap();
        store(&mut desk, &mut ws, 0, None);
        assert_eq!(std::fs::read(&path).unwrap(), first);
        let cleared = save(&ws, &dir.path().join("cleared.voidshow"), None).unwrap();
        let loaded = LoadedShow::open(&path, None).unwrap();
        assert_eq!(loaded.version(), 8);

        // Discard the old selection, undo frames, captured take and scratch
        // records even when both shows use the same A–D addresses.
        desk.last_take = Some(tap(2, 7));
        desk.confirm = Some((Write::Delete(2), Instant::now()));
        desk.slot = 2;
        let rev = desk.revision;
        loaded.apply(&mut ws, true).unwrap();
        desk.rebind(&ws);
        assert_ne!(desk.revision, rev);
        assert!(desk.last_take.is_none() && desk.confirm.is_none());
        assert_eq!(desk.book.get(0), Some(&phrase));
        assert_eq!(desk.work[0].phrase(), Some(&phrase));
        assert_eq!(desk.other_phrase(0), Some(&local));
        assert!(!desk.travel_show(&mut ws, false));
        assert!(!desk.work[0].can_undo());
        assert_eq!(ws.arena.drum.loop_mode(), DrumLoopMode::Empty);
        cleared.apply(&mut ws, true).unwrap();
        desk.rebind(&ws);
        assert_eq!(ws.drum_phrases, Some(Default::default()));
        assert!(desk.book.get(0).is_none());
        assert_eq!(desk.other_phrase(0), Some(&local));
        legacy.apply(&mut ws, true).unwrap();
        desk.rebind(&ws);
        assert!(desk.book.get(0).is_none());
        assert!(ws.drum_phrases.is_none());
        assert_eq!(std::fs::read(&library).unwrap(), original);
    }

    #[test]
    fn phrase_project_local_write_cannot_cross_banks_or_change_a_show() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        let mut desk = PhraseDesk::bound(PhraseBook::load(dir.path()), &ws);
        let a = tap(0, 1);
        store(&mut desk, &mut ws, 1, Some(a.clone()));
        let key = edit_key(&ws).unwrap();
        assert!(desk.swap(&ws.arena.drum));
        assert_eq!(desk.other_phrase(1), Some(&a));
        assert!(desk.apply(&ws.arena.drum, Edit::OtherBank));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 2);
        desk.book.submit(1, Some(a.clone())).unwrap();
        assert!(!desk.swap(&ws.arena.drum));
        assert!(!desk.travel_show(&mut ws, false));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(done) = desk.book.poll() {
                assert_eq!(done, Ok(1));
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        desk.committed(Write::Save(1));
        assert_eq!(edit_key(&ws).unwrap(), key);
        assert!(desk.swap(&ws.arena.drum));
        assert!(desk.travel_show(&mut ws, false));
        assert!(ws.drum_phrases.is_none());
        assert_eq!(desk.other_phrase(1), Some(&a));
        assert_eq!(PhraseBook::load(dir.path()).get(1), Some(&a));
    }

    #[test]
    fn phrase_project_is_independent_of_an_incompatible_local_file() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("drum-phrases-v1.json");
        let untouched = br#"{"version":2,"slots":[null,null,null,null]}"#;
        std::fs::write(&library, untouched).unwrap();
        let mut ws = StudioWorkspace::new();
        let mut desk = PhraseDesk::bound(PhraseBook::load(dir.path()), &ws);
        store(&mut desk, &mut ws, 1, Some(tap(0, 1)));
        assert!(desk.swap(&ws.arena.drum));
        assert!(!desk.book.writable());
        assert!(desk.book.error().is_some());
        assert!(desk.swap(&ws.arena.drum));
        assert!(desk.book.writable());
        assert!(desk.book.error().is_none());
        assert_eq!(std::fs::read(&library).unwrap(), *untouched);
    }

    #[test]
    fn phrase_project_rejects_stale_writes_and_preserves_live_and_dirty_slots() {
        let mut ws = StudioWorkspace::new();
        let mut desk = PhraseDesk::bound(PhraseBook::default(), &ws);
        let a = tap(0, 0);
        store(&mut desk, &mut ws, 0, Some(a.clone()));
        assert!(desk.apply(&ws.arena.drum, Edit::Empty));
        desk.update_draft();
        assert!(!desk.travel_show(&mut ws, false));
        assert_eq!(desk.book.get(0), Some(&a));
        assert!(desk.apply(&ws.arena.drum, Edit::Undo));
        desk.update_draft();

        assert!(ws.arena.drum.launch_phrase(&a, 1, false));
        assert!(!desk.swap(&ws.arena.drum));
        assert!(!desk.book.write_show(&mut ws, 0, None));
        assert!(!desk.travel_show(&mut ws, false));
        assert!(ws.arena.drum.matches_phrase(&a));
        ws.arena.drum.stop_loop();
        ws.tally.structural_locked = true;
        assert!(!desk.travel_show(&mut ws, false));
        ws.tally.structural_locked = false;
        let previous = ws.drum_phrases.take();
        assert!(!desk.book.write_show(&mut ws, 1, Some(tap(2, 3))));
        assert!(ws.drum_phrases.is_none());
        ws.drum_phrases = previous;
        let old_generation = ws.arena.project_generation;
        ws.reset_composition().unwrap();
        assert_ne!(ws.arena.project_generation, old_generation);
        assert!(ws.drum_phrases.is_none());
        assert!(!desk.book.write_show(&mut ws, 1, Some(tap(2, 3))));
        assert!(!desk.travel_show(&mut ws, false));
        desk.rebind(&ws);
        assert_eq!(desk.project, ws.arena.project_generation);
        assert!(desk.book.get(0).is_none());
        assert!(!desk.work[0].can_undo() && !desk.work[0].can_redo());
        assert_eq!(desk.hidden_drafts() | desk.dirty_slots(), 0);
        assert!(!desk.travel_show(&mut ws, true));
    }
}
