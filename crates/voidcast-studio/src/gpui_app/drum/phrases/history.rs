//! Work prints are operator-only copies. Neither changing a cell nor picking
//! another slot can replace a saved phrase or touch the live loop.
use super::*;
use std::collections::VecDeque;

// 4 slots × 24 revisions × about 10 KiB, independent of the show size.
const LIMIT: usize = 24;

#[derive(Default)]
pub(super) struct Draft {
    current: Option<DrumPhrase>,
    past: VecDeque<Option<DrumPhrase>>,
    future: Vec<Option<DrumPhrase>>,
    pub(super) changed: bool,
}

impl Draft {
    pub(super) fn from_saved(phrase: Option<&DrumPhrase>) -> Self {
        Self {
            current: phrase.cloned(),
            ..Self::default()
        }
    }

    pub(super) fn phrase(&self) -> Option<&DrumPhrase> {
        self.current.as_ref()
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub(super) fn compare(&mut self, saved: Option<&DrumPhrase>) {
        self.changed = self.current.as_ref() != saved;
    }

    pub(super) fn replace(&mut self, next: Option<DrumPhrase>, continuation: bool) -> bool {
        if next == self.current {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, next);
        if !continuation || self.past.is_empty() {
            if self.past.len() == LIMIT {
                self.past.pop_front();
            }
            self.past.push_back(previous);
        }
        self.future.clear();
        true
    }

    pub(super) fn travel(&mut self, redo: bool) -> bool {
        if redo {
            let Some(next) = self.future.pop() else {
                return false;
            };
            self.past
                .push_back(std::mem::replace(&mut self.current, next));
        } else {
            let Some(next) = self.past.pop_back() else {
                return false;
            };
            self.future.push(std::mem::replace(&mut self.current, next));
        }
        true
    }

    /// A drag can skip several cells between two frames. Fill the gap on
    /// this pad alone, grouping the entire stroke as one undoable change.
    pub(super) fn stroke(
        &mut self,
        pad: usize,
        first: usize,
        last: usize,
        velocity: u8,
        continuation: bool,
    ) -> bool {
        if pad >= 8 || first >= 16 || last >= 16 || velocity > 127 {
            return false;
        }
        let mut next = self.current.clone();
        for step in first.min(last)..=first.max(last) {
            // Crossing an existing hit must not quantize its micro-timing
            // or truncate a recorded hold. Erasing is an explicit action.
            let on = next.as_ref().is_some_and(|p| p.lanes()[pad][step] != 0);
            if on == (velocity > 0) {
                continue;
            }
            next = if let Some(old) = next {
                old.with_step(pad, step, velocity)
            } else {
                DrumPhrase::single(pad, step, velocity)
            };
        }
        self.replace(next, continuation)
    }

    pub(super) fn set_cell(&mut self, pad: usize, step: usize, velocity: u8, hold: usize) -> bool {
        if pad >= 8
            || step >= 16
            || velocity > 127
            || hold > 16 - step
            || (hold > 0 && velocity == 0)
        {
            return false;
        }
        let next = match (&self.current, hold) {
            (None, 0) => DrumPhrase::single(pad, step, velocity),
            (None, n) => DrumPhrase::single_hold(pad, step, n, velocity),
            (Some(old), 0) => old.with_step(pad, step, velocity),
            (Some(old), n) => old.with_hold(pad, step, n, velocity),
        };
        self.replace(next, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagonal_misses_and_long_fast_strokes_do_not_write_another_pad() {
        let mut draft = Draft::default();
        assert!(draft.stroke(7, 13, 13, 80, false));
        assert!(draft.stroke(7, 12, 6, 80, true));
        assert!(draft.stroke(7, 5, 2, 80, true));
        assert!(!draft.stroke(7, 16, 2, 120, true));
        let rows = draft.phrase().unwrap().lanes();
        assert_eq!(rows[7][2..14], [80; 12]);
        assert_eq!(rows[..7], [[0; 16]; 7]);
        assert!(draft.travel(false));
        assert!(draft.phrase().is_none());
        assert!(!draft.can_undo());
        assert!(draft.can_redo());
        assert!(draft.travel(true));
        assert_eq!(draft.phrase().unwrap().lanes(), rows);
    }

    #[test]
    fn brushing_preserves_original_hold_and_undo_restores_microtiming() {
        let source = DrumPhrase::single_hold(1, 5, 4, 110).unwrap();
        let mut draft = Draft::from_saved(Some(&source));
        assert!(draft.stroke(1, 3, 10, 47, false));
        assert_eq!(
            draft.phrase().unwrap().lanes()[1][3..11],
            [47, 47, 110, 110, 110, 110, 47, 47]
        );
        draft.compare(Some(&source));
        assert!(draft.changed);
        assert!(draft.travel(false));
        draft.compare(Some(&source));
        assert!(!draft.changed);
        assert_eq!(draft.phrase(), Some(&source));
        assert!(!draft.set_cell(1, 15, 70, 2));
        assert!(draft.set_cell(1, 0, 70, 1));
        assert!(!draft.can_redo());
    }

    #[test]
    fn final_clear_is_reversible_and_memory_is_bounded() {
        let mut draft = Draft::default();
        for i in 1..=110 {
            assert!(draft.set_cell(5, 0, i, 0));
        }
        assert!(draft.set_cell(5, 0, 0, 0));
        assert!(draft.phrase().is_none());
        assert_eq!(draft.past.len(), LIMIT);
        for _ in 0..LIMIT {
            assert!(draft.travel(false));
        }
        assert_eq!(draft.future.len(), LIMIT);
        assert_eq!(draft.phrase().unwrap().lanes()[5][0], 87);
        assert!(!draft.travel(false));
    }
}
