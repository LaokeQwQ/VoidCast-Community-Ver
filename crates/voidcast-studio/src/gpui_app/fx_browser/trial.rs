//! Try one unassigned effect over the composition without stacking candidates.
//! A borrowed preview is replaceable only while its entire rack still matches
//! the candidate *and* the live base is unchanged. An operator edit takes it
//! out of the browser's hands.
use super::*;
use crate::fx::Rack;

pub(super) struct Trial {
    project: u64,
    expected: Rack,
}

impl Trial {
    pub(super) fn current(&self, ws: &StudioWorkspace) -> Option<u8> {
        let a = &ws.arena;
        let (head, base) = self.expected.split_first()?;
        (a.project_generation == self.project
            && a.effects_stack.as_slice() == base
            && a.audition.draft.as_ref() == Some(&self.expected)
            && !a.audition.compare
            && !a.audition.next_beat)
            .then_some(head.kind_id)
    }
}

impl Browser {
    pub(super) fn try_kind(&self, ws: &StudioWorkspace) -> Option<u8> {
        self.trial.as_ref()?.current(ws)
    }

    fn candidate(&self, ws: &StudioWorkspace, kind: u8, labels: &Strings) -> Option<Rack> {
        let a = &ws.arena;
        if ws.mode != StudioMode::Authoring
            || a.take_active
            || a.freeze_hold
            || a.show_test_card
            || a.audition.compare
            || a.audition.next_beat
            || (a.audition.draft.is_some() && self.try_kind(ws).is_none())
            || kind == crate::fx::ids::BEAT_STROBE
            || a.effects_stack.iter().any(|s| s.kind_id == kind)
        {
            return None;
        }
        let mut slot = crate::fx::new_slot(kind)?;
        let &(name, category, ..) = labels.browser_effects.get(usize::from(kind))?;
        slot.name = name;
        slot.param_summary = category;
        if matches!(kind, 8 | 9) {
            slot.mod_source = ModSource::Bpm;
        }
        let mut rack = Vec::with_capacity(1 + a.effects_stack.len());
        rack.push(slot);
        rack.extend_from_slice(&a.effects_stack);
        crate::fx::validate(&rack).then_some(rack)
    }
}

impl VoidCastStudioView {

    // Only the existing composition trial is permitted here; a layer/clip
    // preset writes immediately and would make "Preview" a misleading verb.


    pub(super) fn try_browser_fx(
        &mut self,
        key: fx_history::Key,
        kind: u8,
        cx: &mut Context<Self>,
    ) {
        if self.guard_fx_name(cx)
            || !self.context_editable()
            || self.fx_scope != FxScope::Composition
            || !key.matches(self.fx_scope, &self.workspace)
            || placement(&self.workspace).is_some()
            || self.editing_phrases()
        {
            return;
        }
        let Some(rack) = self.fx_browser.candidate(&self.workspace, kind, self.desk_copy()) else {
            let msg = if kind == crate::fx::ids::BEAT_STROBE {
                self.tr(crate::msg::effects::STROBE_MANUAL_USE_ADD)
            } else if self.workspace.arena.audition.next_beat {
                self.tr(crate::msg::effects::PREVIEW_QUEUED_NO_CHANGES_MADE)
            } else if self.workspace.arena.audition.draft.is_some() {
                self.tr(crate::msg::effects::PREVIEW_KEPT_USE_ADD_ANOTHER_EFFECT)
            } else {
                self.tr(crate::msg::effects::PREVIEW_UNAVAILABLE)
            };
            self.flash(msg);
            cx.notify();
            return;
        };
        if !self.preset_fx(key, rack.clone()) {
            return;
        }
        self.fx_browser.trial = Some(Trial {
            project: self.workspace.arena.project_generation,
            expected: rack,
        });
        let preview = fx_history::Key::new(FxTarget::Preview, &self.workspace);
        self.use_fx(FxScope::Composition, preview, kind, UseFx::Inspect, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> (Browser, StudioWorkspace) {
        let mut ws = StudioWorkspace::new();
        ws.arena.effects_stack = vec![crate::fx::new_slot(2).unwrap()];
        ws.arena.show_test_card = false;
        (Browser::default(), ws)
    }

    #[test]
    fn browsing_candidates_never_builds_a_stack_or_applies_to_program() {
        let (mut browser, mut ws) = base();
        let initial = ws.arena.effects_stack.clone();
        for kind in [20, 8, 4] {
            let draft = browser.candidate(&ws, kind, strings(Locale::ZhCn)).unwrap();
            assert_eq!(&draft[1..], initial.as_slice());
            assert_eq!(draft[0].kind_id, kind);
            assert!(ws.audition_rack(draft.clone()));
            browser.trial = Some(Trial {
                project: ws.arena.project_generation,
                expected: draft,
            });
            assert_eq!(browser.try_kind(&ws), Some(kind));
            assert!(!ws.arena.audition.next_beat);
            assert_eq!(ws.arena.effects_stack, initial);
        }
        ws.cancel_rack();
        assert_eq!(browser.try_kind(&ws), None);
        assert_eq!(ws.arena.effects_stack, initial);
    }

    #[test]
    fn armed_compared_edited_and_foreign_previews_are_not_browser_candidates() {
        let (mut browser, mut ws) = base();
        let labels = strings(Locale::EnUs);
        assert!(browser.candidate(&ws, 2, labels).is_none());
        assert!(browser.candidate(&ws, 3, labels).is_none());
        assert!(browser.candidate(&ws, u8::MAX, labels).is_none());
        let first = browser.candidate(&ws, 7, labels).unwrap();
        assert!(ws.audition_rack(first.clone()));
        assert!(browser.candidate(&ws, 1, labels).is_none());
        browser.trial = Some(Trial {
            project: ws.arena.project_generation,
            expected: first,
        });
        ws.arena.audition.next_beat = true;
        assert!(browser.candidate(&ws, 1, labels).is_none());
        assert!(ws.arena.audition.next_beat);
        ws.arena.audition.next_beat = false;
        ws.arena.audition.compare = true;
        assert!(browser.candidate(&ws, 1, labels).is_none());
        ws.arena.audition.compare = false;
        ws.arena.audition.draft.as_mut().unwrap()[0].opacity = 0.13;
        assert!(browser.candidate(&ws, 1, labels).is_none());
        assert_eq!(ws.edited_rack()[0].opacity, 0.13);
        ws.cancel_rack();
        ws.arena.take_active = true;
        assert!(browser.candidate(&ws, 1, labels).is_none());
        ws.arena.take_active = false;
        ws.mode = StudioMode::OnAir;
        assert!(browser.candidate(&ws, 1, labels).is_none());
    }
}
