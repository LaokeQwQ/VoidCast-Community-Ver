//! No modal veil and no keyboard grab. A click outside dismisses this
//! popover without swallowing a launch, blackout or emergency cut.
use super::*;
use gpui_component::tooltip::Tooltip;

impl VoidCastStudioView {
    fn domo_choice(
        &self,
        id: &'static str,
        label: &'static str,
        choice: Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let selected = choice == self.domo.settings;
        self.keycap(id, label, selected)
            .h(px(31.))
            .px_0()
            .flex_1()
            .min_w_0()
            .rounded(px(7.))
            .text_size(px(12.))
            .on_click(cx.listener(move |this, _, _, cx| this.change_domo(choice, cx)))
    }

    // Answer "what do I do next?" only when the operator opens Domo. The
    // assistant never launches a clip, switches an input or talks over a show.
    fn domo_tip(&self, live: bool) -> &'static str {
        let ws = &self.workspace;
        let a = &ws.arena;
        if a.blackout {
            return self.tr(crate::msg::companion::BLACKOUT_PRESS_B_RELEASE);
        }
        if a.freeze_hold {
            return self.tr(crate::msg::companion::FROZEN_CLIPS_KEEP_PLAYING_F_RELEASES);
        }
        if a.master_opacity <= 0.001 {
            return self.tr(crate::msg::companion::MASTER_AT_ZERO_CHECK_PREVIEW_BEFORE);
        }
        if a.show_test_card {
            return self.tr(crate::msg::companion::PROGRAM_SHOWING_TEST_CARD);
        }
        if self.board_open() {
            return self.tr(crate::msg::companion::CHECK_LAYERS_MARKED_STOP_KEEP_THEM);
        }
        if a.audition.next_beat && a.audition.draft.is_some() {
            return self.tr(crate::msg::companion::FX_CHANGE_QUEUED_NEXT_BEAT);
        }
        if self.domo.settings.movement != Movement::Still
            && matches!(self.domo.feed, Some(Feed::Waiting))
        {
            return if live {
                self.tr(crate::msg::companion::NO_AUDIO_SIGNAL_CHOOSE_BPM_FOLLOW)
            } else {
                self.tr(crate::msg::companion::NO_SIGNAL_YET_PICK_INPUT_F8)
            };
        }
        if live {
            return if self.pad_preview_only() {
                self.tr(crate::msg::companion::PREVIEW_MODE_TAP_PICTURE_CHECK_THEN)
            } else {
                self.tr(crate::msg::companion::DIRECT_MODE_CHOOSE_PREVIEW_CHECK_CLIP)
            };
        }
        // The edit cursor may point at a newly placed file while the
        // previous preview is still selected. Never call it an empty pad.
        if let Some((l, c)) = ws.edit_pad() {
            if ws.vacant_pad(l, c) {
                return match ws.track_role(l) {
                    Some(TrackRole::Audio) => self.tr(crate::msg::companion::DOUBLE_CLICK_PAD_CHOOSE_INPUT_SOURCES),
                    Some(TrackRole::Lyrics) => self.tr(crate::msg::companion::DOUBLE_CLICK_IMPORT_LRC_STYLE_THEN),
                    Some(TrackRole::Effect) => self.tr(crate::msg::companion::DOUBLE_CLICK_PAD_CHOOSE_EFFECT_FX),
                    Some(TrackRole::Overlay) => self.tr(crate::msg::companion::DOUBLE_CLICK_MEDIA_IMPORT_LRC_SOURCES),
                    _ => self.tr(crate::msg::companion::DOUBLE_CLICK_PAD_DROP_FILE_HERE),
                };
            }
            if ws
                .clip_matrix
                .slot(l, c)
                .is_some_and(|s| s.media_path.is_some() && s.offline_path.is_none())
            {
                return self.tr(crate::msg::companion::CLIP_ADDED_TAP_ITS_NAME_PREVIEW);
            }
        }
        if let Some((l, c)) = a.selected_clip {
            if let Some(slot) = ws.clip_matrix.slot(l, c) {
                if slot.offline_path.is_some() {
                    return self.tr(crate::msg::companion::FILE_MISSING_OPEN_SHOWS_RELINK_CLIP);
                }
                if slot.has_media && !ws.slot_role_compatible(l, c) {
                    return self.tr(crate::msg::companion::PAD_PARKED_CHOOSE_COMPATIBLE_LAYER_TYPE);
                }
                if slot.lyrics.is_some() {
                    return self.tr(crate::msg::companion::TAP_SHOW_THEN_TAP_NEXT_LINE);
                }
                if slot.audio_input.is_some() {
                    return self.tr(crate::msg::companion::CHOOSE_ENABLE_INPUT_SOURCES_THEN_TAP);
                }
            }
        }
        if self.beginner_practice && self.gpu.practice_pulse().is_some() {
            return self.tr(crate::msg::companion::SILENT_BEAT_TAP_STOP_BEAT_ABOVE);
        }
        if !a.take_active
            && a.selected_clip.is_some_and(|(l, c)| {
                ws.clip_matrix
                    .slot(l, c)
                    .is_some_and(|s| s.has_media && !s.active && !s.manual_only())
            })
            && self.gpu.cue_ready(ws)
        {
            return self.tr(crate::msg::companion::PREVIEW_READY_TAP_TAKE_WHEN_MOMENT);
        }
        if self.pad_preview_only() {
            return self.tr(crate::msg::companion::TAP_PAD_PREVIEW_HEADER_REVIEW_FOUR);
        }
        if self.prefs.desk_kind() == Layout::Perform {
            return self.tr(crate::msg::companion::HOLD_SHIFT_SOFTER_HIT_FX_PADS);
        }
        self.tr(crate::msg::companion::TAP_PICTURE_LAUNCH_ITS_NAME_PREVIEW)
    }

    pub(in crate::gpui_app) fn domo_controls(&self, live: bool, cx: &mut Context<Self>) -> Div {
        let cfg = self.domo.settings;
        let p = self.theme.palette;
        let mut modes = h_flex().w_full().gap(px(4.));
        for (id, name, movement) in [
            ("fluid", self.tr(crate::msg::companion::FLUID), Movement::Fluid),
            ("jump", self.tr(crate::msg::shared::BOUNCE), Movement::Jump),
            ("still", self.tr(crate::msg::companion::STILL), Movement::Still),
        ] {
            modes = modes.child(self.domo_choice(id, name, Settings { movement, ..cfg }, cx));
        }
        // Keep the time source separate from the four musical overrides.
        // Show saved single-drum filters without silently widening them.
        let heading = match cfg.source {
            Source::Kick => self.tr(crate::msg::companion::FOLLOW_KICK_ONLY),
            Source::Snare => self.tr(crate::msg::companion::FOLLOW_SNARE_ONLY),
            Source::Hats => self.tr(crate::msg::companion::FOLLOW_HATS_ONLY),
            _ => self.tr(crate::msg::companion::FOLLOW),
        };
        let timing = [
            ("domo-follow", self.tr(crate::msg::companion::FOLLOW_F8), Source::Follow),
            ("domo-auto", self.tr(crate::msg::shared::AUTO), Source::Auto),
            ("domo-bpm", "BPM", Source::Bpm),
        ];
        let instruments = [
            ("domo-drum", self.tr(crate::msg::shared::DRUM), Source::Drum),
            ("domo-inst", self.tr(crate::msg::shared::INST), Source::Inst),
            ("domo-vocal", self.tr(crate::msg::shared::VOCAL), Source::Vocal),
            ("domo-bass", self.tr(crate::msg::shared::BASS), Source::Bass),
        ];
        let mut sources = v_flex().w_full().gap(px(5.));
        for group in [timing.as_slice(), instruments.as_slice()] {
            let mut row = h_flex().w_full().gap(px(5.));
            for &(id, name, source) in group {
                let button = self.domo_choice(id, name, Settings { source, ..cfg }, cx);
                let hint = match source {
                    Source::Follow => Some(self.tr(crate::msg::companion::USE_SOURCE_CHOSEN_F8_INCLUDING_CUSTOM)),
                    Source::Auto => Some(self.tr(crate::msg::shared::FAVOR_KICKS_THEN_VOCALS_BASS)),
                    Source::Bpm => Some(self.tr(crate::msg::companion::FOLLOW_METRONOME)),
                    Source::Drum => Some(self.tr(crate::msg::shared::KICK_SNARE_CYMBALS)),
                    Source::Inst => Some(self.tr(crate::msg::shared::FOLLOW_MELODIC_ACCOMPANIMENT)),
                    _ => None,
                };
                row = row.child(button.when_some(hint.filter(|_| !live), |button, hint| {
                    button.tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
                }));
            }
            sources = sources.child(row);
        }
        let mut gain = h_flex()
            .items_center()
            .gap(px(6.))
            .w_full()
            .child(self.body_text(self.tr(crate::msg::companion::MOTION_SIZE)).flex_1());
        for (id, label, value) in [
            ("domo-down", "−", cfg.gain.saturating_sub(25).max(25)),
            ("domo-reset", "", 100),
            ("domo-up", "+", (cfg.gain + 25).min(200)),
        ] {
            let value_btn = label.is_empty();
            gain = gain.child(
                self.keycap(
                    id,
                    if value_btn {
                        format!("{}%", cfg.gain)
                    } else {
                        label.to_owned()
                    },
                    false,
                )
                .w(px(if value_btn { 58. } else { 30. }))
                .px_0()
                .rounded(px(7.))
                .text_size(px(if value_btn { 12. } else { 16. }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_domo(Settings { gain: value, ..cfg }, cx)
                })),
            );
        }
        let mut body = v_flex()
            .gap(px(9.))
            .w_full()
            .flex_shrink_0()
            .child(modes)
            .when(cfg.movement != Movement::Still, |b| {
                b.child(self.body_text(heading).text_size(px(12.)).mt(px(3.)))
                    .child(sources)
                    .child(gain)
            });
        if !live {
            body = body.child(
                h_flex()
                    .w_full()
                    .gap(px(7.))
                    .pt(px(3.))
                    .child(
                        self.keycap("domo-input", self.tr(crate::msg::companion::AUDIO_F8), false)
                            .h(px(34.))
                            .rounded(px(8.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_drawer(Some(Drawer::Network), window, cx)
                            })),
                    )
                    .child(
                        self.keycap("domo-tutor", self.tr(crate::msg::shared::PRACTICE_ME), true)
                            .h(px(34.))
                            .flex_1()
                            .rounded(px(8.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_drawer(Some(Drawer::Beginner), window, cx)
                            })),
                    ),
            );
        }
        if self.domo.save_error {
            body = body.child(
                self.body_text(self.tr(crate::msg::companion::COULDNT_SAVE_ACTIVE_SESSION))
                .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        body
    }

    pub(in crate::gpui_app) fn render_domo_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !self.domo.expanded || !self.domo_available() {
            return None;
        }
        let anchor = self.domo.anchor.get()?;
        let p = self.theme.palette;
        let live = self.workspace.mode == StudioMode::OnAir;
        let small = live || self.window_size.1 < 680.;
        let width = match (live, self.prefs.english) {
            (_, true) => 368.,
            (true, false) => 302.,
            (false, false) => 336.,
        };
        let left = (f32::from(anchor.center().x) - width * 0.5)
            .clamp(10., (self.window_size.0 - 10. - width).max(10.));
        // The anchor is in window pixels, while this popover is positioned
        // relative to the workspace below the always-visible output guard.
        let offset = if self.show_output_guard() {
            on_air::OUTPUT_GUARD_HEIGHT
        } else {
            0.
        };
        let top = f32::from(anchor.bottom()) + 8. - offset;
        let body = v_flex()
            .gap(px(9.))
            .w_full()
            .p(px(14.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.heading(self.tr(crate::msg::companion::ASSISTANT))
                            .flex_1()
                            .text_size(crate::theme::ui_px(15.))
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(
                        self.keycap("domo-help", "F1", false)
                            .w(px(34.))
                            .px_0()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_shortcut_overlay(window);
                                cx.notify();
                            })),
                    )
                    .child(
                        self.keycap("domo-close", "×", false)
                            .w(px(28.))
                            .px_0()
                            .text_size(px(17.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.domo.close();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .items_center()
                    .justify_center()
                    .bg(gpui::linear_gradient(
                        140.,
                        gpui::linear_color_stop(gpui::rgb(0x0c1620), 0.),
                        gpui::linear_color_stop(gpui::rgb(0x1c3340), 1.),
                    ))
                    .pb(px(9.))
                    .child(self.interactive_domo_portrait(if small { 100. } else { 150. }, cx))
                    .child(
                        div()
                            .text_color(gpui::rgb(0xb2f4eb))
                            .text_size(px(12.))
                            .child("Domo"),
                    ),
            )
            .child(
                self.heading(crate::gpui_app::welcome::greeting(self.locale))
                    .text_size(crate::theme::ui_px(14.)),
            )
            // A signal dropout or a status tip must not move a button
            // underneath the operator's pointer.
            .child(
                v_flex()
                    .w_full()
                    .h(px(34.))
                    .flex_shrink_0()
                    .justify_center()
                    .child(
                        self.body_text(self.domo_tip(live))
                            .w_full()
                            .line_height(px(17.))
                            .text_size(px(12.))
                            .text_color(to_gpui_rgb(p.arena_text())),
                    ),
            )
            .child(self.domo_controls(live, cx))
            .children(self.domo_quick_help(cx));
        Some(
            v_flex()
                .id("domo-panel")
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .max_h(px((self.window_size.1 - top - offset - 8.).max(140.)))
                .occlude()
                .rounded(px(16.))
                .bg(to_gpui_rgb(p.arena_panel()))
                .border_1()
                .border_color(to_gpui_rgb(p.border))
                .shadow(vec![BoxShadow {
                    color: gpui::rgba(0x00000073).into(),
                    offset: point(px(0.), px(12.)),
                    blur_radius: px(26.),
                    spread_radius: px(0.),
                }])
                .overflow_y_scroll()
                .track_scroll(&self.domo.panel_scroll)
                .on_mouse_down_out(cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    if !anchor.contains(&ev.position) {
                        this.domo.close();
                        cx.notify();
                    }
                }))
                .child(body),
        )
    }
}
