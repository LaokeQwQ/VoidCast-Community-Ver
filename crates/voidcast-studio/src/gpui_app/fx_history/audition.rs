//! One set of actions for the preview header and the composition rack.
//! Seeing Program in the comparison view is not permission to apply a draft.
use super::*;
use press::FxAction::{self, *};

impl VoidCastStudioView {
    fn fx_blocked(&self) -> Option<&'static str> {
        let a = &self.workspace.arena;
        if !self.context_editable() || self.editing_phrases() || self.selecting() {
            Some(self.tr(crate::msg::fx_history::FINISH_EDITING_FIRST))
        } else if a.take_active {
            Some(self.tr(crate::msg::fx_history::WAIT_TRANSITION_FINISH))
        } else if a.freeze_hold || a.blackout || a.show_test_card {
            Some(self.tr(crate::msg::fx_history::RELEASE_BLACKOUT_FREEZE_TEST_CARD_FIRST))
        } else if a.global_bypass {
            Some(self.tr(crate::msg::fx_history::TURN_OFF_GLOBAL_BYPASS_FIRST))
        } else if a.audition.compare {
            Some(self.tr(crate::msg::fx_history::RETURN_PREVIEW_BEFORE_APPLYING_FX))
        } else if !self.gpu.fx_ready(&self.workspace) {
            Some(self.tr(crate::msg::fx_history::WAITING_FX_PREVIEW))
        } else {
            None
        }
    }

    fn run_fx_action(
        &mut self,
        key: Key,
        action: FxAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !key.matches(self.fx_scope, &self.workspace) || !self.context_editable() {
            return;
        }
        // Cancelling a queued action must never be blocked by an editor.
        if action != Pause && self.resume_fx_name(window, cx) {
            return;
        }
        let pending = self.workspace.arena.audition.next_beat;
        let ok = match action {
            Pause => {
                if !pending {
                    return;
                }
                self.workspace.arena.audition.next_beat = false;
                self.rack_requested = None;
                true
            }
            Preview => {
                self.workspace.arena.audition.draft.is_none()
                    && self
                        .workspace
                        .audition_rack(self.workspace.arena.effects_stack.clone())
            }
            Discard => {
                self.workspace.cancel_rack();
                self.rack_requested = None;
                true
            }
            Before | After => {
                if !self.workspace.compare_rack(action == Before) {
                    return;
                }
                self.rack_requested = None;
                if pending {
                    self.flash(self.tr(crate::msg::fx_history::NEXT_BEAT_CANCELLED));
                }
                true
            }
            Apply | Queue => {
                if pending {
                    return;
                }
                if let Some(message) = self.fx_blocked() {
                    self.flash(message);
                    cx.notify();
                    return;
                }
                if action == Queue {
                    let valid = (20.0..=400.).contains(&self.workspace.arena.bpm)
                        && self.workspace.arm_rack();
                    self.rack_requested = valid.then(Instant::now);
                    valid
                } else {
                    self.commit_fx(key, false)
                }
            }
            Restore => self.commit_fx(key, true),
        };
        if ok {
            self.focus_handle.focus(window);
        } else {
            self.flash(self.tr(crate::msg::fx_history::PROGRAM_UNCHANGED_CHECK_PREVIEW_TEMPO));
        }
        cx.notify();
    }

    fn rack_action(
        &self,
        key: Key,
        action: FxAction,
        header: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let label = match action {
            Preview => self.tr(crate::msg::fx_history::PREVIEW_LIVE_RACK),
            Discard => self.tr(crate::msg::fx_history::DISCARD_PREVIEW),
            Before => self.tr(crate::msg::fx_history::COMPARE_LIVE),
            After => self.tr(crate::msg::fx_history::BACK_FX),
            Apply if header => self.tr(crate::msg::fx_history::APPLY_FX),
            Apply => self.tr(crate::msg::shared::APPLY),
            Queue => self.tr(crate::msg::fx_history::NEXT_BEAT),
            Pause => self.tr(crate::msg::fx_history::CANCEL_BEAT),
            Restore => self.tr(crate::msg::fx_history::RESTORE_PREVIOUS),
        };
        let blocked = matches!(action, Apply | Queue)
            .then(|| self.fx_blocked())
            .flatten();
        let tip = blocked.or_else(|| match action {
            Apply => Some(self.tr(crate::msg::fx_history::APPLY_PROGRAM_SHIFT_CLICK_NEXT_BEAT)),
            Before if self.workspace.arena.audition.next_beat => {
                Some(self.tr(crate::msg::fx_history::COMPARING_CANCELS_QUEUED_CHANGE))
            }
            Pause => Some(self.tr(crate::msg::fx_history::KEEP_PREVIEW_LEAVE_PROGRAM_UNCHANGED)),
            _ => None,
        });
        let id = format!("fx-action-{header}-{action:?}");
        let button = if action == Apply && blocked.is_none() {
            flat_btn(
                id,
                label,
                p.arena_amber(),
                p.arena_active_clip_text(),
                p.arena_amber(),
            )
            .h(px(28.))
            .px(px(10.))
            .text_size(px(12.))
            .rounded(px(7.))
            .hover(move |style| style.bg(to_gpui_rgb(p.arena_amber_text())))
        } else {
            self.keycap(id, label, matches!(action, Pause | After))
        };
        button
            .when(header, |b| {
                b.h(px(21.))
                    .px(px(7.))
                    .text_size(crate::theme::compact_px(11.))
                    .flex_shrink_0()
            })
            .when(blocked.is_some(), |b| b.opacity(0.56).cursor_default())
            .when_some(tip, |b, tip| {
                b.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            })
            .stage_control(
                press::Hit::Rack(action, header),
                cx,
                move |this, event, w, cx| {
                    if event.click_count() > 1 || blocked.is_some() {
                        return;
                    }
                    let shift = match event {
                        gpui::ClickEvent::Mouse(e) => e.down.modifiers.shift,
                        _ => event.modifiers().shift,
                    };
                    this.run_fx_action(
                        key,
                        if shift && action == Apply {
                            Queue
                        } else {
                            action
                        },
                        w,
                        cx,
                    );
                },
            )
    }

    pub(in crate::gpui_app) fn rack_buttons(&self, key: Key, cx: &mut Context<Self>) -> Div {
        let a = &self.workspace.arena.audition;
        let mut row = h_flex().flex_wrap().items_center().gap(px(4.)).py(px(2.));
        if a.draft.is_none() {
            row = row.child(self.rack_action(key, Preview, false, cx));
            if a.previous.is_some() {
                row = row.child(self.rack_action(key, Restore, false, cx));
            }
            return row;
        }
        row = row
            .child(self.rack_action(key, Discard, false, cx))
            .child(self.rack_action(key, if a.compare { After } else { Before }, false, cx));
        if a.next_beat {
            row.child(self.rack_action(key, Pause, false, cx))
        } else if a.compare {
            row
        } else {
            row.child(self.rack_action(key, Apply, false, cx))
                .child(self.rack_action(key, Queue, false, cx))
        }
    }

    pub(in crate::gpui_app) fn preview_fx_buttons(&self, cx: &mut Context<Self>) -> Div {
        let a = &self.workspace.arena.audition;
        let action = if a.next_beat {
            Pause
        } else if a.compare {
            After
        } else {
            Apply
        };
        let key = Key::new(FxTarget::Preview, &self.workspace);
        h_flex()
            .gap(px(4.))
            .items_center()
            .flex_shrink_0()
            .when(
                self.expanded_fx_width().is_none() && !self.focused_editor(),
                |row| {
                    row.child(
                        self.keycap("preview-edit-fx", self.tr(crate::msg::fx_history::FX_RACK), false)
                            .h(px(21.))
                            .px(px(6.))
                            .text_size(crate::theme::compact_px(11.))
                            .on_click(cx.listener(|this, _, w, cx| {
                                if this.workspace.arena.audition.draft.is_some() {
                                    this.focus_fx(false, w, cx);
                                }
                            })),
                    )
                },
            )
            .child(self.rack_action(key, action, true, cx))
    }
}
