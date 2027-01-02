//! Session-scoped journal. An absent shelf must stay absent until an explicit
//! commit, even on machines where the operator has a full local collection.
use super::{DrumPhrase, PhraseBook, SLOTS};
use crate::workspace::{StudioMode, StudioWorkspace};
use std::collections::VecDeque;

type Slots = [Option<DrumPhrase>; SLOTS];
const LIMIT: usize = 24;

struct Change {
    slot: usize,
    phrase: Option<DrumPhrase>,
    // Undoing the first insertion restores the original legacy file version.
    attached: bool,
}

pub(super) struct Shelf {
    generation: u64,
    committed: Option<Slots>,
    past: VecDeque<Change>,
    future: Vec<Change>,
}

impl Shelf {
    pub(super) fn get(&self, slot: usize) -> Option<&DrumPhrase> {
        self.committed.as_ref()?.get(slot)?.as_ref()
    }

    fn accepts(&self, ws: &StudioWorkspace, slot: usize) -> bool {
        slot < SLOTS
            && self.generation == ws.arena.project_generation
            && ws.mode == StudioMode::Authoring
            && !ws.tally.on_air
            && !ws.tally.structural_locked
            && !ws.arena.drum.phrase_protected(slot as u64 + 1)
            && ws.drum_phrases == self.committed
    }

    fn apply(&mut self, ws: &mut StudioWorkspace, change: Change) -> Change {
        let slot = change.slot;
        let attached = self.committed.is_some();
        let phrase = std::mem::replace(
            &mut self.committed.get_or_insert_with(Default::default)[slot],
            change.phrase,
        );
        if !change.attached {
            debug_assert!(self.committed.as_ref().unwrap().iter().all(Option::is_none));
            self.committed = None;
        }
        ws.drum_phrases.clone_from(&self.committed);
        Change {
            slot,
            phrase,
            attached,
        }
    }

    fn next(&self, redo: bool) -> Option<&Change> {
        if redo {
            self.future.last()
        } else {
            self.past.back()
        }
    }
}

impl PhraseBook {
    pub(in crate::gpui_app::drum) fn for_show(ws: &StudioWorkspace) -> Self {
        let mut book = Self::default();
        book.show = Some(Box::new(Shelf {
            generation: ws.arena.project_generation,
            committed: ws.drum_phrases.clone(),
            past: Default::default(),
            future: Default::default(),
        }));
        book
    }

    pub(in crate::gpui_app::drum) fn in_show(&self) -> bool {
        self.show.is_some()
    }

    pub(in crate::gpui_app::drum) fn write_show(
        &mut self,
        ws: &mut StudioWorkspace,
        slot: usize,
        phrase: Option<DrumPhrase>,
    ) -> bool {
        let Some(show) = &mut self.show else {
            return false;
        };
        if !show.accepts(ws, slot)
            || show.get(slot) == phrase.as_ref()
            || phrase
                .as_ref()
                .is_some_and(|p| !ws.arena.drum.phrase_safe(p))
        {
            return false;
        }
        let back = show.apply(
            ws,
            Change {
                slot,
                phrase,
                attached: true,
            },
        );
        if show.past.len() == LIMIT {
            show.past.pop_front();
        }
        show.past.push_back(back);
        show.future.clear();
        true
    }

    pub(in crate::gpui_app::drum) fn history_slot(&self, redo: bool) -> Option<usize> {
        Some(self.show.as_ref()?.next(redo)?.slot)
    }

    pub(in crate::gpui_app::drum) fn travel_show(
        &mut self,
        ws: &mut StudioWorkspace,
        redo: bool,
    ) -> Option<usize> {
        let show = self.show.as_mut()?;
        let slot = show.next(redo)?.slot;
        if !show.accepts(ws, slot) {
            return None;
        }
        let step = if redo {
            show.future.pop()?
        } else {
            show.past.pop_back()?
        };
        let back = show.apply(ws, step);
        if redo {
            show.past.push_back(back);
        } else {
            show.future.push(back);
        }
        Some(slot)
    }
}
