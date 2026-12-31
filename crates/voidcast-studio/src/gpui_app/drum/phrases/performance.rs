//! Fast gestures share the safety gates of the full phrase editor.
//! Neither recalling a performance nor stepping away from a loop writes
//! a favorite, fires a new clip, or changes the master fader.
use super::*;
use gpui_component::{menu::PopupMenu, tooltip::Tooltip};

mod score;

impl VoidCastStudioView {
    pub(in crate::gpui_app::drum) fn phrase_recall_key(
        &self,
        half: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let ready = self.phrase_recall_ready();
        let tip = if ready {
            self.tr(crate::msg::performance::COPY_LAST_FOUR_BEATS_INTO_DRAFT)
        } else {
            self.tr(crate::msg::performance::PLAY_PAD_FIRST_RECALL_LASTS_60)
        };
        self.phrase_edit_key(
            "phrase-recall",
            self.tr(crate::msg::shared::RECALL_4),
            Edit::Recall,
            false,
            ready,
            cx,
        )
        .w(px(84.))
        .h(px(half))
        .px(px(2.))
        .when(ready, |el| {
            el.text_color(to_gpui_rgb(p.arena_teal_bright()))
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
        })
        // A tooltip above the lower pad bank can otherwise cover the score
        // or remain over the first preview frames after recalling a take.
        .when(
            self.command_surface.is_none()
                && self.phrases.selected().phrase().is_none()
                && self.phrases.note.is_none()
                && self.phrases.confirm.is_none()
                && !self.gpu.phrase_auditioning(),
            |el| el.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
        )
    }

    pub(in crate::gpui_app) fn phrase_entry_menu(
        menu: PopupMenu,
        owner: &Entity<Self>,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let view = owner.read(cx);
        if view.workspace.mode != StudioMode::Authoring || !view.phrase_surface_allowed() {
            return menu;
        }
        let p = view.theme.palette;
        let weak = owner.downgrade();
        let project = view.workspace.arena.project_generation;
        let revision = view.phrases.revision;
        let open = view.editing_phrases();
        let ready = view.phrase_recall_ready() && !view.phrases.book.busy();
        let item = |button: PopupMenuItem, recall: bool| {
            let weak = weak.clone();
            button.on_click(move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if !window.is_window_active()
                        || this.workspace.mode != StudioMode::Authoring
                        || !this.phrase_surface_allowed()
                        || this.phrases.revision != revision
                        || this.workspace.arena.project_generation != project
                        || (recall && (!this.phrase_recall_ready() || this.phrases.book.busy()))
                    {
                        return;
                    }
                    this.open_phrase_action(recall, window, cx);
                });
            })
        };
        let menu = context_ui::panel(
            menu,
            p,
            view.tr(crate::msg::shared::PHRASES),
            view.tr(crate::msg::shared::STUDIO),
        );
        menu.item(item(
            context_ui::action(
                p,
                "icons/grid.svg",
                if open {
                    view.tr(crate::msg::performance::BACK_DECK)
                } else {
                    view.tr(crate::msg::performance::OPEN_PHRASE_DESK)
                },
                "J",
            ),
            false,
        ))
        .item(item(
            context_ui::action(
                p,
                "icons/history.svg",
                view.tr(crate::msg::performance::RECALL_LAST_FOUR_BEATS),
                "Shift J",
            )
            .disabled(!ready),
            true,
        ))
    }

    pub(in crate::gpui_app) fn phrase_standby(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let amber = p.arena_amber_text();
        let small = self.window_size.1 < 700. || self.beginner_practice;
        let panel = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .justify_center()
            .items_center()
            .px(px(if self.window_size.0 < 1170. { 13. } else { 23. }))
            .py(px(if small { 6. } else { 11. }))
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()));
        let action = |label: &'static str, edit: Edit, cx: &mut Context<Self>| {
            self.phrase_edit_key("phrase-in-monitor", label, edit, false, true, cx)
                .px(px(if small { 10. } else { 14. }))
                .h(px(if small { 27. } else { 32. }))
                .text_color(to_gpui_rgb(amber))
                .border_color(to_gpui_rgb(pad_tint(p.arena_control(), amber, 0.68)))
        };
        let borrowing = self.phrases.page == Page::Borrow;
        if let Some(phrase) = self.phrases.monitor_phrase() {
            let text = if self.phrases.viewing_original() {
                self.tr(crate::msg::performance::PREVIEW_ORIGINAL)
            } else if borrowing {
                self.tr(crate::msg::performance::PREVIEW_2)
            } else {
                self.tr(crate::msg::performance::PREVIEW_DRAFT)
            };
            let preview = action(text, Edit::Audition, cx);
            return panel.child(score::staff(self, phrase, preview));
        }

        let (title, hint, label, edit) = if borrowing {
            (
                self.tr(crate::msg::performance::TRY_BEFORE_YOU_KEEP),
                self.tr(crate::msg::performance::PICK_RHYTHM_DRAFT_STAYS_INTACT),
                self.tr(crate::msg::performance::BACK_STEPS),
                Edit::Back,
            )
        } else if self.phrase_recall_ready() {
            (
                self.tr(crate::msg::performance::LAST_TAKE_HERE),
                self.tr(crate::msg::performance::RECALL_EDIT_TIMING_STRENGTH),
                self.tr(crate::msg::performance::RECALL_4_BEATS),
                Edit::Recall,
            )
        } else if self.phrases.page == Page::Glide {
            (
                self.tr(crate::msg::performance::SWEEP_FROM_LOW_LEFT_HIGH_RIGHT),
                self.tr(crate::msg::performance::UP_STRENGTH_ACROSS_BLEND_TWO_FX),
                self.tr(crate::msg::performance::BACK_STEPS),
                Edit::Back,
            )
        } else if self.phrases.page == Page::Templates {
            (
                self.tr(crate::msg::performance::PICK_STARTING_POINT),
                self.tr(crate::msg::performance::PICK_PRESET_RIGHT_DRAW_OWN),
                self.tr(crate::msg::performance::DRAW_PATTERN),
                Edit::Back,
            )
        } else {
            (
                self.tr(crate::msg::performance::TRY_PADS_BELOW),
                self.tr(crate::msg::performance::PLAY_FEW_HITS_THEN_CHOOSE_RECALL),
                self.tr(crate::msg::performance::BROWSE_PRESETS),
                Edit::Templates,
            )
        };
        panel
            .gap(px(if small { 8. } else { 12. }))
            .child(self.heading(title))
            .child(
                div()
                    .text_center()
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .text_size(crate::theme::compact_px(12.))
                    .child(hint),
            )
            .child(action(label, edit, cx))
    }

    fn break_ready(&self) -> bool {
        let drum = &self.workspace.arena.drum;
        self.drums_enabled()
            && !self.stage_disconnected
            && self.desk_active
            && self.phrase_surface_allowed()
            && !self.on_air_hold.armed()
            && self.command_surface.is_none()
            && !self.auto_drum.enabled()
            && (self.phrase_strip_open() || self.editing_phrases())
            && drum.loop_mode() == DrumLoopMode::Playing
            && drum.queued_phrase().is_none()
            && !drum.phrase_fill_active()
    }

    pub(super) fn phrase_break_key(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let drum = &self.workspace.arena.drum;
        let held = drum.loop_break_held();
        let ready = self.break_ready();
        let live = self.phrase_strip_open();
        let amount = 1. - drum.loop_gain();
        let tip = self.tr(crate::msg::performance::HOLD_DROP_LOOP_FX_LIVE_PADS);
        let tone = p.arena_amber_text();
        self.keycap(
            "phrase-break",
            if held {
                self.tr(crate::msg::performance::RELEASE_2)
            } else {
                self.tr(crate::msg::performance::HOLD_BREAK)
            },
            false,
        )
        .w(px(if live { 100. } else { 90. }))
        .px(px(2.))
        .text_size(crate::theme::compact_px(12.))
        .h(px(if live {
            36.
        } else if self.window_size.1 < 700. {
            26.
        } else {
            30.
        }))
        .rounded(px(6.))
        .when(!ready && !held, |b| b.cursor_default().opacity(0.44))
        .when(amount > 0. || held, |b| {
            b.bg(to_gpui_rgb(pad_tint(p.arena_well(), tone, 0.16 * amount)))
                .text_color(to_gpui_rgb(tone))
                .border_color(to_gpui_rgb(tone))
        })
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if window.is_window_active()
                    && this.break_ready()
                    && this.workspace.arena.drum.set_loop_break(true)
                {
                    this.phrases.confirm = None;
                    this.focus_handle.focus(window);
                    cx.notify();
                }
            }),
        )
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.workspace.arena.drum.set_loop_break(false) {
                    cx.notify();
                }
            }),
        )
    }
}
