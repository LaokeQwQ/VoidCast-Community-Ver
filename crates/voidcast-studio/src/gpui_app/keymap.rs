//! A read-only keyboard reference. Keycaps never dispatch performance actions.
use super::*;
use crate::real_midi::DRUM_PADS;

pub(super) fn cancel_escape(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "escape" && !crate::stage_output::pad_stop_shortcut(event)
}

fn keys(p: StudioPalette, labels: &[&'static str]) -> Div {
    let mut row = h_flex().items_center().flex_shrink_0().gap(px(3.));
    for &label in labels {
        let key = if matches!(label, "+" | "/" | "–") {
            div()
                .text_size(crate::theme::compact_px(11.))
                .text_color(to_gpui_rgb(p.arena_dim()))
        } else {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(24.))
                .h(px(24.))
                .px(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_b_2()
                .border_color(to_gpui_rgb(p.hairline()))
                .bg(to_gpui_rgb(p.arena_control()))
                .font_family(if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "Consolas"
                })
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.arena_text()))
                .text_size(px(12.))
        };
        row = row.child(key.child(label));
    }
    row
}

fn legend(p: StudioPalette, chord: &[&'static str], label: &'static str) -> Div {
    h_flex()
        .flex_1()
        .min_h(px(24.))
        .items_center()
        .gap(px(9.))
        .child(keys(p, chord))
        .child(div().text_size(px(13.)).child(label))
}

fn section(p: StudioPalette, icon: &'static str, title: &'static str) -> Div {
    h_flex()
        .h(px(25.))
        .items_center()
        .gap(px(8.))
        .text_color(to_gpui_rgb(p.arena_teal_bright()))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(icon_svg(icon, px(15.), p.arena_teal_bright()))
        .child(title)
}

impl VoidCastStudioView {
    fn keymap_performance(&self) -> Div {
        let p = self.theme.palette;
        let mut pads = v_flex().w_full().gap(px(9.));
        for group in DRUM_PADS.chunks(4) {
            let mut row = h_flex().w_full();
            for pad in group {
                row = row.child(legend(
                    p,
                    &[pad.key],
                    pad.label(self.locale == Locale::EnUs),
                ));
            }
            pads = pads.child(row);
        }
        v_flex()
            .flex_1()
            .gap(px(if self.window_size.1 < 685. { 7. } else { 10. }))
            .child(section(
                p,
                "icons/play.svg",
                self.tr(crate::msg::keymap::PERFORMANCE),
            ))
            .child(legend(
                p,
                &["1", "–", "9", "/", "0"],
                self.tr(crate::msg::keymap::LAUNCH_COLUMNS_DECK_0_FIRES_10),
            ))
            .child(legend(
                p,
                &["[", "/", "]"],
                self.tr(crate::msg::keymap::GO_DECK_1_DECK_2),
            ))
            .child(legend(
                p,
                &[deck_tabs::DECK_MODIFIER, "+", "[", "/", "]"],
                self.tr(crate::msg::keymap::PREVIOUS_NEXT_DECK),
            ))
            .child(legend(
                p,
                &["Space"],
                self.tr(crate::msg::keymap::PLAY_PAUSE_SELECTED_CLIP),
            ))
            .child(legend(
                p,
                &["Shift"],
                self.tr(crate::msg::keymap::FINE_TUNE_FADER_KNOB_WHILE_DRAGGING),
            ))
            .child(section(p, "icons/zap.svg", self.tr(crate::msg::shared::FX_PADS)).mt(px(5.)))
            .child(pads)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .child(legend(p, &["J"], self.tr(crate::msg::shared::PHRASES)))
                    .when(self.workspace.mode == StudioMode::Authoring, |row| {
                        row.child(legend(
                            p,
                            &["Shift", "+", "J"],
                            self.tr(crate::msg::shared::RECALL_4),
                        ))
                    }),
            )
            .child(self.body_text(self.tr(crate::msg::keymap::HOLD_SUSTAIN_SHIFT_SOFT_HITS_RIGHT)))
    }

    fn keymap_studio(&self, live: bool) -> Div {
        let p = self.theme.palette;
        let cmd = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let key = |chord: &[&'static str], label| legend(p, chord, label);
        let pair = |a: Div, b: Div| h_flex().w_full().gap(px(12.)).child(a).child(b);
        let title = if live {
            section(
                p,
                "icons/lock.svg",
                self.tr(crate::msg::keymap::STUDIO_SHOWS_LOCKED_AIR),
            )
        } else {
            section(
                p,
                "icons/sliders.svg",
                self.tr(crate::msg::keymap::STUDIO_SHOWS),
            )
        };
        v_flex()
            .flex_1()
            .gap(px(if self.window_size.1 < 685. { 7. } else { 10. }))
            .child(title)
            .child(pair(
                key(&[cmd, "+", ","], self.tr(crate::msg::keymap::SETTINGS)),
                key(
                    &["Shift", "+", "Esc"],
                    self.tr(crate::msg::keymap::STOP_LOOP_AUTO),
                ),
            ))
            .child(pair(
                key(&["F2"], self.tr(crate::msg::keymap::STUDIO_LAYOUT)),
                key(&["F3"], self.tr(crate::msg::shared::LIVE_LAYOUT)),
            ))
            .child(pair(
                key(&["F4"], self.tr(crate::msg::keymap::BROWSE_LAYOUT)),
                key(&["F5"], self.tr(crate::msg::keymap::CUSTOM_LAYOUT)),
            ))
            .child(pair(
                key(&["F6"], self.tr(crate::msg::keymap::LAYOUT_SETTINGS)),
                key(&["F7"], self.tr(crate::msg::keymap::COMMUNITY)),
            ))
            .child(pair(
                key(
                    &["F8"],
                    self.tr(crate::msg::shared::AUDIO_INPUTS_NETWORK),
                ),
                key(&["F9"], self.tr(crate::msg::shared::IMPORT_RESOLUME)),
            ))
            .child(pair(
                key(&["F10"], self.tr(crate::msg::keymap::CONVERT_MEDIA)),
                key(&["F11"], self.tr(crate::msg::keymap::MANAGE_SHOWS)),
            ))
            .child(div().h(px(1.)).w_full().bg(to_gpui_rgb(p.hairline())))
            .child(pair(
                key(&["M"], self.tr(crate::msg::keymap::TOGGLE_MIDI_LEARN)),
                key(&[cmd, "+", "D"], self.tr(crate::msg::keymap::COPY_LAYER)),
            ))
            .child(pair(
                key(&[cmd, "+", "S"], if self.editing_phrases() {
                    self.tr(crate::msg::keymap::SAVE_PHRASE_DRAFT)
                } else { self.tr(crate::msg::shared::SAVE_SHOW) }),
                if self.editing_phrases() {
                    key(&[cmd, "+", "Z"], self.tr(crate::msg::keymap::UNDO_PHRASE_EDIT))
                } else {key(&[cmd, "+", "Shift", "+", "S"], self.tr(crate::msg::shared::SAVE_AS_PANEL))},
            ))
    }

    fn keymap_safety(&self) -> Div {
        let p = self.theme.palette;
        h_flex()
            .w_full()
            .h(px(66.))
            .px(px(16.))
            .gap(px(16.))
            .items_center()
            .rounded(px(10.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(icon_svg("icons/stop.svg", px(18.), p.arena_red_text()))
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(
                        self.heading(self.tr(crate::msg::shared::EMERGENCY_CUT))
                            .text_color(to_gpui_rgb(p.arena_red_text())),
                    )
                    .child(self.body_text(self.tr(crate::msg::keymap::AIR_EXTERNAL_OUTPUT))),
            )
            // Always Control, including macOS. Command is not accepted for a cut.
            .child(keys(p, &["Ctrl", "+", "Shift", "+", "F12"]))
            .child(div().flex_1())
            .child(div().w(px(1.)).h(px(30.)).bg(to_gpui_rgb(p.hairline())))
            .child(
                h_flex()
                    .w(px(286.))
                    .gap(px(20.))
                    .items_center()
                    .child(legend(p, &["B"], self.tr(crate::msg::keymap::TOGGLE_BLACKOUT)))
                    .child(legend(p, &["F"], self.tr(crate::msg::keymap::TOGGLE_FREEZE))),
            )
    }

    fn keymap_can_practice(&self) -> bool {
        can_begin_beginner_practice(
            self.has_outputs(),
            self.workspace.mode == StudioMode::OnAir,
            self.preflight.is_some(),
        ) && !self.emergency_cut_latched
            && !self.workspace.arena.show_midi_map
            && !self.show_guard.reviewing()
            && !self.show_panel.busy()
            && self.drawer.is_none()
            && !self.show_splash
    }

    fn close_keymap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.arena.show_shortcuts = false;
        self.focus_handle.focus(window);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_shortcuts_overlay(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let live = self.workspace.mode == StudioMode::OnAir;
        let practice = self.keymap_can_practice();
        let hint = if self.emergency_cut_latched {
            self.tr(crate::msg::keymap::EMERGENCY_CUT_LATCHED_B_CANNOT_CLEAR)
        } else if self.workspace.arena.show_midi_map {
            self.tr(crate::msg::keymap::CLOSE_GUIDE_PRESS_M_LEAVE_MIDI)
        } else if live {
            self.tr(crate::msg::keymap::RETURN_STUDIO_CHANGE_LAYOUTS_PRACTICE)
        } else if self.has_outputs() {
            self.tr(crate::msg::keymap::STOP_EXTERNAL_OUTPUT_PRACTICE_DOMO)
        } else if practice {
            self.tr(crate::msg::keymap::PRACTICE_CLIP_CHANGES_FX_DOMO_EXTERNAL)
        } else {
            self.tr(crate::msg::keymap::PRESS_ESC_RETURN_DESK)
        };
        let subtitle = if live || self.has_outputs() {
            self.tr(crate::msg::keymap::PERFORMANCE_KEYS_ARE_PAUSED_EMERGENCY_CUT)
        } else {
            self.tr(crate::msg::keymap::WHILE_OPEN_KEYS_WONT_LAUNCH_CLIPS)
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(12.))
            .child(self.domo_portrait(if self.window_size.1 < 685. { 44. } else { 54. }))
            .child(
                v_flex()
                    .flex_1()
                    .gap(px(3.))
                    .child(
                        self.heading(self.tr(crate::msg::keymap::KEYBOARD_SHORTCUTS))
                            .text_size(px(21.)),
                    )
                    .child(self.body_text(subtitle)),
            )
            .child(keys(p, &["Esc", "/", "F1"]))
            .child(self.body_text(self.tr(crate::msg::shared::BACK)))
            .child(
                div()
                    .id("sc-close")
                    .size(px(34.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child(icon_svg("icons/x.svg", px(17.), p.arena_text()))
                    .on_click(cx.listener(|this, _, window, cx| this.close_keymap(window, cx))),
            );
        let footer = h_flex()
            .w_full()
            .items_center()
            .gap(px(16.))
            .min_h(px(38.))
            .child(self.body_text(hint).flex_1().text_size(px(13.)))
            .when(practice, |bar| {
                bar.child(
                    self.keycap("sc-practice", self.tr(crate::msg::shared::PRACTICE_ME), true)
                        .h(px(38.))
                        .px(px(18.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            if this.workspace.arena.show_shortcuts && this.keymap_can_practice() {
                                this.show_drawer(Some(Drawer::Beginner), window, cx);
                            }
                        })),
                )
            });
        let body = v_flex()
            .flex_shrink_0()
            .w_full()
            .p(px(if self.window_size.1 < 685. { 14. } else { 22. }))
            .gap(px(if self.window_size.1 < 685. { 8. } else { 16. }))
            .child(header)
            .child(self.keymap_safety())
            .child(
                h_flex()
                    .w_full()
                    .gap(px(22.))
                    .items_start()
                    .child(self.keymap_performance())
                    .child(div().w(px(1.)).h(px(282.)).bg(to_gpui_rgb(p.hairline())))
                    .child(self.keymap_studio(live)),
            )
            .child(div().h(px(1.)).w_full().bg(to_gpui_rgb(p.hairline())))
            .child(footer);

        // The dismiss target is a *sibling* behind the card. Clicking a
        // keycap, text or whitespace must not dismiss the card or hit a pad.
        v_flex()
            .id("shortcuts-modal-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(to_gpui_hsla_alpha(Color::hex(0x030811), 0.76))
            .child(
                div()
                    .id("sc-outside")
                    .absolute()
                    .inset_0()
                    .on_click(cx.listener(|this, _, window, cx| this.close_keymap(window, cx))),
            )
            .child(
                v_flex()
                    .id("sc-sheet")
                    .relative()
                    .occlude()
                    .w(px((self.window_size.0 - 44.).clamp(720., 884.)))
                    .max_h(px((self.window_size.1 - 32.).max(220.)))
                    .overflow_y_scroll()
                    .rounded(px(18.))
                    .border_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .shadow(vec![BoxShadow {
                        color: gpui::rgba(0x00000077).into(),
                        offset: point(px(0.), px(18.)),
                        blur_radius: px(42.),
                        spread_radius: px(0.),
                    }])
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_escape_never_enters_the_selection_or_hover_cancel_path() {
        for is_held in [false, true] {
            let event = |name| KeyDownEvent {
                keystroke: gpui::Keystroke::parse(name).unwrap(),
                is_held,
            };
            assert!(cancel_escape(&event("escape")));
            let stop = event("shift-escape");
            assert!(!cancel_escape(&stop));
            assert!(crate::stage_output::pad_stop_shortcut(&stop));
            assert!(!cancel_escape(&event("shift-f12")));
        }
    }
}
