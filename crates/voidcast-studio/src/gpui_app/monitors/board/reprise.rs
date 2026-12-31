//! Return to a previous pad combination without firing, changing Deck,
//! replacing a warm clip, or committing against a stale menu selection.
use super::*;
use crate::workspace::column_check::Reprise;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Choice {
    revision: u64,
    value: Reprise,
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn board_open(&self) -> bool {
        self.launch.board.is_some()
    }

    pub(in crate::gpui_app) fn reprise_board(&self) -> Option<ColumnCheck> {
        let check = self.launch.board.as_ref()?.seen.check;
        check.reprise.map(|_| check)
    }


    pub(in crate::gpui_app::monitors) fn reprise_choices(
        &self,
    ) -> impl Iterator<Item = Reprise> + '_ {
        let ws = &self.workspace;
        let signals = self.picture_signals();
        self.gpu
            .recent_program(ws)
            .filter(move |&m| ws.reprise_check(m, signals).is_some())
            .take(8)
    }

    pub(in crate::gpui_app::monitors) fn can_open_reprise(&self) -> bool {
        self.column_available(self.workspace.deck_start())
            && !self.launch.pending()
            && self.command_surface.is_none()
            && !self.workspace.arena.blackout
            && !self.workspace.arena.show_test_card
            && !self.workspace.arena.freeze_hold
            && self.gpu.live_stage_layer(&self.workspace).is_none()
            && self.waiting_spout_layer().is_none()
    }

    pub(in crate::gpui_app::monitors) fn open_reprise(&mut self, wanted: Reprise) {
        if !self.can_open_reprise() || !self.reprise_choices().any(|m| m == wanted) {
            return;
        }
        let Some(plan) = self.workspace.reprise_check(wanted, self.picture_signals()) else {
            return;
        };
        if !self.workspace.preview_storyboard() {
            return;
        }
        self.launch.clear();
        self.gpu.stop_sketch();
        self.launch.board = Some(Box::new(Board::new(self.review_check(plan))));
    }

    pub(in crate::gpui_app::monitors) fn reprise_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !self.can_open_reprise() || self.reprise_board().is_some() {
            return None;
        }
        let value = self.reprise_choices().next()?;
        let tip = self.tr(crate::msg::outputs::REVIEW_PREVIOUS_PADS_CURRENT_FADERS_FX);
        let p = self.theme.palette;
        Some(
            self.keycap("program-reprise", self.tr(crate::msg::shared::REPRISE), false)
                .h(px(21.))
                .px(px(6.))
                .flex_none()
                .text_color(to_gpui_rgb(p.arena_amber_text()))
                .text_size(crate::theme::compact_px(11.))
                .when(self.surface_hints(), |e| {
                    e.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
                })
                .checked_press(
                    Choice {
                        revision: self.launch.revision,
                        value,
                    },
                    cx,
                    |v, c, w, _| {
                        if c.revision == v.launch.revision {
                            v.focus_handle.focus(w);
                            v.open_reprise(c.value);
                        }
                    },
                ),
        )
    }

    pub(super) fn reprise_navigation(&self, board: &Board, cx: &mut Context<Self>) -> Option<Div> {
        let selected = board.seen.check.reprise?;
        if board.pending() {
            return None;
        }
        let choices: smallvec::SmallVec<[Reprise; 8]> = self.reprise_choices().collect();
        let index = choices.iter().position(|m| *m == selected)?;
        if choices.len() <= 1 {
            return None;
        }
        let p = self.theme.palette;
        let arrow = |older: bool, cx: &mut Context<Self>| {
            let next = if older {
                index.checked_add(1)
            } else {
                index.checked_sub(1)
            }
            .and_then(|i| choices.get(i))
            .copied();
            let id = if older {
                "older-reprise"
            } else {
                "newer-reprise"
            };
            let title = if older {
                self.tr(crate::msg::outputs::OLDER_PADS)
            } else {
                self.tr(crate::msg::outputs::NEWER_PADS)
            };
            let key = self
                .keycap(id, if older { "‹" } else { "›" }, false)
                .h(px(22.))
                .w(px(26.))
                .px_0()
                .flex_none()
                .text_size(px(17.));
            match next {
                Some(value) => key
                    .when(self.surface_hints(), |e| {
                        e.tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(title).build(w, cx)
                        })
                    })
                    .checked_press(
                        Choice {
                            revision: self.launch.revision,
                            value,
                        },
                        cx,
                        |v, c, w, _| {
                            if c.revision == v.launch.revision {
                                v.focus_handle.focus(w);
                                v.open_reprise(c.value);
                            }
                        },
                    ),
                None => key.opacity(0.35).cursor_default(),
            }
        };
        Some(
            h_flex()
                .flex_none()
                .gap(px(4.))
                .items_center()
                .child(arrow(true, cx))
                .child(
                    div()
                        .w(px(29.))
                        .text_center()
                        .text_size(px(11.))
                        .font_family(crate::theme::mono_family())
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(format!("{}/{}", index + 1, choices.len())),
                )
                .child(arrow(false, cx)),
        )
    }

    pub(super) fn commit_reviewed(&mut self, check: ColumnCheck) {
        if check.reprise.is_none() {
            self.fire_live_column(check.column);
            return;
        }
        let signals = self.picture_signals();
        let outputs = self.has_outputs();
        let ok = self
            .launch
            .board
            .as_ref()
            .is_some_and(|b| b.seen.check == check && b.seen.ready(&self.review_check(check)))
            && self.board_current(&check)
            && self.workspace.commit_reprise(&check, signals, outputs);
        self.launch.clear();
        self.gpu.stop_sketch();
        self.picture_guard.reset();
        if !ok {
            self.flash(self.tr(crate::msg::outputs::REPRISE_CANCELLED_REVIEW_PADS_AGAIN));
        }
    }
}
