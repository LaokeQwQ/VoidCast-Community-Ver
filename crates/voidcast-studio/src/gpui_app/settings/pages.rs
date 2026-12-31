//! Native settings rows. Split controls and navigation deliberately:
//! a click outside a segmented choice must not change the live desk.
use super::*;

impl Choice {
    pub(super) fn label(self, v: &VoidCastStudioView) -> &'static str {
        match self {
            Self::Light(false) => v.tr(crate::msg::settings::DARK),
            Self::Light(true) => v.tr(crate::msg::settings::LIGHT),
            Self::English(false) => "简体中文",
            Self::English(true) => "English",
            Self::Accent(Accent::Jade) => v.tr(crate::msg::settings::JADE),
            Self::Accent(Accent::Ice) => v.tr(crate::msg::settings::ICE),
            Self::Accent(Accent::Gold) => v.tr(crate::msg::shared::AMBER),
            Self::HardwareMeter(false) | Self::HoverPreview(false) => v.tr(crate::msg::shared::OFF),
            Self::HardwareMeter(true) | Self::HoverPreview(true) => v.tr(crate::msg::shared::ON),
            Self::Workspace(Layout::Beginner) => v.tr(crate::msg::shared::BEGINNER),
            Self::Workspace(Layout::Studio) => v.tr(crate::msg::shared::STUDIO),
            Self::Workspace(Layout::Perform) => v.tr(crate::msg::shared::LIVE_LAYOUT),
            Self::Workspace(Layout::Browse) => v.tr(crate::msg::shared::BROWSE),
            Self::Workspace(Layout::Custom) => v.tr(crate::msg::shared::CUSTOM),
            Self::Text(TextDensity::Compact) => v.tr(crate::msg::shared::COMPACT),
            Self::Text(TextDensity::Standard) => v.tr(crate::msg::shared::STANDARD),
            Self::Text(TextDensity::Large) => v.tr(crate::msg::settings::LARGE),
            Self::Split(false) => v.tr(crate::msg::settings::USE_TABS),
            Self::Split(true) => v.tr(crate::msg::settings::SEPARATE),
            Self::Monitor(1) => v.tr(crate::msg::settings::ECONOMY),
            Self::Monitor(2) => v.tr(crate::msg::settings::DETAIL),
            Self::Monitor(_) => v.tr(crate::msg::shared::AUTO),
            Self::Interaction(0) => v.tr(crate::msg::settings::QUIET),
            Self::Interaction(2) => v.tr(crate::msg::settings::LIVELY),
            Self::Interaction(_) => v.tr(crate::msg::settings::RELAXED),
        }
    }
}

impl Row {
    pub(super) fn preference(self, prefs: &Preferences) -> Option<Choice> {
        Some(match self {
            Self::Language => Choice::English(prefs.english),
            Self::Theme => Choice::Light(prefs.light),
            Self::Accent => Choice::Accent(prefs.accent),
            Self::Hardware => Choice::HardwareMeter(prefs.hardware_meter),
            Self::Layout => Choice::Workspace(prefs.layout),
            Self::Text => Choice::Text(prefs.text_density),
            Self::Narrow => Choice::Split(prefs.split_narrow),
            Self::Hover => Choice::HoverPreview(prefs.hover_preview),
            Self::Quality => Choice::Monitor(prefs.monitor_quality),
            Self::Reactions => Choice::Interaction(prefs.domo_rate),
            _ => return None,
        })
    }

    pub(super) fn value(self, v: &VoidCastStudioView) -> Option<&'static str> {
        self.preference(&v.prefs).map(|choice| choice.label(v))
    }

    fn options(self) -> (&'static str, &'static [Choice]) {
        match self {
            Self::Language => ("lang", &[Choice::English(false), Choice::English(true)]),
            Self::Theme => ("theme", &[Choice::Light(false), Choice::Light(true)]),
            Self::Accent => (
                "accent",
                &[
                    Choice::Accent(Accent::Jade),
                    Choice::Accent(Accent::Ice),
                    Choice::Accent(Accent::Gold),
                ],
            ),
            Self::Hardware => (
                "hardware-meter",
                &[Choice::HardwareMeter(false), Choice::HardwareMeter(true)],
            ),
            Self::Layout => (
                "layout",
                &[
                    Choice::Workspace(Layout::Beginner),
                    Choice::Workspace(Layout::Studio),
                    Choice::Workspace(Layout::Perform),
                    Choice::Workspace(Layout::Browse),
                    Choice::Workspace(Layout::Custom),
                ],
            ),
            Self::Text => (
                "type",
                &[
                    Choice::Text(TextDensity::Compact),
                    Choice::Text(TextDensity::Standard),
                    Choice::Text(TextDensity::Large),
                ],
            ),
            Self::Narrow => ("narrow", &[Choice::Split(false), Choice::Split(true)]),
            Self::Hover => (
                "hover-preview",
                &[Choice::HoverPreview(false), Choice::HoverPreview(true)],
            ),
            Self::Quality => (
                "monitor",
                &[Choice::Monitor(0), Choice::Monitor(1), Choice::Monitor(2)],
            ),
            Self::Reactions => (
                "rate",
                &[
                    Choice::Interaction(0),
                    Choice::Interaction(1),
                    Choice::Interaction(2),
                ],
            ),
            _ => ("", &[]),
        }
    }
}

impl VoidCastStudioView {
    fn settings_link_blocker(&self, row: Row) -> Option<&'static str> {
        match row {
            Row::Guide if self.beginner_practice => Some(self.tr(crate::msg::settings::FINISH_PRACTICE_REOPEN_GUIDE)),
            Row::Guide if self.show_splash || self.capture_path.is_some() => {
                Some(self.tr(crate::msg::settings::AVAILABLE_FROM_EDITING_DESK))
            }
            Row::Guide => self.practice_blocker(),
            _ => None,
        }
    }

    fn preference_options(&self, row: Row, selected: Choice, cx: &mut Context<Self>) -> Div {
        let (id, options) = row.options();
        let p = self.theme.palette;
        let mut bar = h_flex()
            .w_full()
            .flex_shrink_0()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(7.))
            .bg(to_gpui_rgb(p.arena_well()));
        for (i, &choice) in options.iter().enumerate() {
            let on = choice == selected;
            let ink = if on {
                p.arena_teal_bright()
            } else {
                p.arena_text()
            };
            let mut button = h_flex()
                .id(SharedString::from(format!("settings-{id}-{i}")))
                .min_w_0()
                .flex_1()
                .gap(px(6.))
                .h(px(31.))
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .whitespace_nowrap()
                .text_size(ui_px(13.))
                .text_color(to_gpui_rgb(ink))
                .when(on, |s| {
                    s.font_weight(FontWeight::SEMIBOLD)
                        .bg(to_gpui_rgb(p.arena_control()))
                        .border_1()
                        .border_color(to_gpui_hsla_alpha(ink, 0.58))
                })
                .when(!on, |s| {
                    s.cursor_pointer()
                        .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() <= 1
                                && this.settings_page == row.page()
                                && row.preference(&this.prefs) == Some(selected)
                            {
                                this.settings_choice(choice, window, cx);
                            }
                        }))
                });
            if let Choice::Accent(accent) = choice {
                let color = StudioPalette { accent, ..p }.arena_teal();
                button = button.child(
                    div()
                        .size(px(13.))
                        .rounded(px(7.))
                        .flex_shrink_0()
                        .bg(to_gpui_rgb(color))
                        .border_1()
                        .border_color(to_gpui_hsla_alpha(p.arena_text(), 0.24)),
                );
            } else if on {
                button = button.child(icon_svg("icons/check.svg", px(14.), ink));
            }
            bar = bar.child(button.child(choice.label(self)));
        }
        bar
    }

    fn preference_hint(&self, label: impl Into<SharedString>) -> Div {
        self.body_text(label)
            .text_size(ui_px(13.))
            .min_w_0()
            .w_full()
            .line_height(px(20.))
            .whitespace_normal()
    }

    fn preference_label(&self, row: Row) -> Div {
        self.heading(row.title(self.locale))
            .text_size(ui_px(14.))
            .whitespace_nowrap()
    }

    fn preview_description(&self) -> &'static str {
        match self.prefs.monitor_quality {
            1 => self.tr(crate::msg::settings::USE_SMALLER_PREVIEW_REDUCE_GPU_LOAD),
            2 => self.tr(crate::msg::settings::GPU_ACCELERATION_PREVIEW_UP_720P_DECODE),
            _ => self.tr(crate::msg::settings::PREVIEW_FOLLOWS_WINDOW_SIZE_SCALES_DOWN),
        }
    }

    fn choice_row(&self, row: Row, choice: Choice, g: Geometry, cx: &mut Context<Self>) -> Div {
        let controls = self.preference_options(row, choice, cx);
        let caption = self.preference_label(row);
        if row == Row::Layout {
            let note = if self.practice_return_layout.is_some() {
                self.tr(crate::msg::settings::PRACTICE_RESTORES_PREVIOUS_LAYOUT_CUSTOM_PANEL)
            } else {
                self.tr(crate::msg::settings::CHANGING_LAYOUTS_DOES_NOT_PUT_SHOW)
            };
            return v_flex()
                .w_full()
                .gap(px(9.))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(18.))
                        .items_center()
                        .child(caption)
                        .child(self.preference_hint(note).flex_1()),
                )
                .child(controls);
        }
        let pair = h_flex()
            .w_full()
            .items_center()
            .gap(px(18.))
            .child(caption.flex_1())
            .child(controls.w(px(if g.compact { 366. } else { 410. })));
        let mut result = v_flex().w_full().gap(px(7.)).child(pair);
        match row {
            Row::Hardware => {
                result = result.child(self.preference_hint(self.tr(crate::msg::settings::SHOW_CPU_GPU_MEMORY_USAGE_TOP)));
            }
            Row::Hover => {
                result = result.child(self.preference_hint(self.tr(crate::msg::settings::AUTHORING_HOVER_OVER_CLIP_1_SECOND)));
            }
            Row::Narrow => {
                let hint = if self.prefs.desk_kind() == Layout::Studio
                    && self.prefs.dock_plan(self.window_size.0).tabs
                {
                    self.tr(crate::msg::settings::CLIP_LAYER_SHARE_TABS_HERE_THEY)
                } else {
                    self.tr(crate::msg::settings::BELOW_1280_ADJACENT_CLIP_LAYER_CAN)
                };
                result = result.child(self.preference_hint(hint));
            }
            Row::Quality => {
                result = result
                    .child(self.preference_hint(self.preview_description()))
                    .child(self.preference_hint(self.tr(crate::msg::settings::PLAYING_CLIPS_KEEP_RUNNING_PROGRAM_RESOLUTION)));
                if let Some(frame) = self.gpu.preview_image.as_ref() {
                    let size = frame.size(0);
                    let (w, h): (u32, u32) = (size.width.into(), size.height.into());
                    result = result.child(
                        self.preference_hint(format!(
                            "{}   {w} × {h}",
                            self.tr(crate::msg::settings::LAST_PREVIEW_FRAME)
                        ))
                        .text_color(to_gpui_rgb(self.theme.palette.arena_teal_bright())),
                    );
                }
            }
            Row::Text => {
                result = result.child(self.preference_hint(self.tr(crate::msg::settings::RESIZES_DESK_TEXT_NOT_LYRICS_CAPTIONS)));
            }
            Row::Reactions => {
                let hint = match self.prefs.domo_rate {
                    0 => self.tr(crate::msg::settings::KEEP_BEAT_SIMPLE_EXPRESSIONS_WITHOUT_PROPS),
                    2 => self.tr(crate::msg::settings::MORE_REACTIONS_STUDIO_SUBTLE_EXPRESSIONS_AIR),
                    _ => self.tr(crate::msg::settings::OCCASIONAL_GESTURES_BEAT_QUIETER_AIR),
                };
                result = result.child(self.preference_hint(hint));
            }
            _ => {}
        }
        result
    }

    fn preference_link(&self, row: Row, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let blocker = self.settings_link_blocker(row);
        let (id, hint, detail) = match row {
            Row::Guide => (
                "prefs-welcome",
                self.tr(crate::msg::settings::REVISIT_TUTORIAL_CHOOSE_HOW_START),
                String::new(),
            ),
            Row::Panels => (
                "prefs-layout",
                self.tr(crate::msg::settings::ARRANGE_SHOW_RESIZE_DESK_PANELS),
                "F6".into(),
            ),
            Row::Program => (
                "prefs-outputs",
                self.tr(crate::msg::settings::CHANGE_RESOLUTION_DELAY_OUTPUT),
                self.output_format_label(),
            ),
            _ => return div(),
        };
        let action = h_flex()
            .id(id)
            .w_full()
            .gap(px(13.))
            .items_center()
            .rounded(px(6.))
            .py(px(5.))
            .pr(px(6.))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(3.))
                    .child(self.preference_label(row))
                    .child(self.preference_hint(blocker.unwrap_or(hint))),
            )
            .when(!detail.is_empty(), |s| {
                s.child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(ui_px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_teal_bright()))
                        .child(detail),
                )
            })
            .when(blocker.is_none(), |s| {
                s.cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child(icon_svg(
                        "icons/chevron-right.svg",
                        px(16.),
                        p.arena_muted(),
                    ))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, w, cx| {
                        if event.click_count() > 1
                            || this.settings_ui.reset.is_some()
                            || this.drawer != Some(Drawer::Preferences)
                            || this.settings_page != row.page()
                            || this.settings_link_blocker(row).is_some()
                        {
                            return;
                        }
                        match row {
                            Row::Panels => this.open_setting(Destination::Layout, w, cx),
                            Row::Guide => this.reopen_welcome(w, cx),
                            Row::Program => {
                                this.open_setting(Destination::Output(Channel::Program), w, cx)
                            }
                            _ => {}
                        }
                    }))
            });
        v_flex().w_full().child(action)
    }

    fn motion_controls(&self, cx: &mut Context<Self>) -> Div {
        self.domo_motion_settings(cx)
    }

    fn version_details(&self, cx: &mut Context<Self>) -> Div {
        let edition = "Community";
        let os = match std::env::consts::OS {
            "windows" => "Windows",
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "ARM64",
            other => other,
        };
        let build = format!("VoidCast {edition}   {}", env!("CARGO_PKG_VERSION"));
        let platform = format!("{os} · {arch}");
        let copied = self
            .settings_ui
            .copied_version
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        let p = self.theme.palette;
        let text = format!("{build} ({os}, {arch})");
        let copy = h_flex()
            .id("settings-version-copy")
            .gap(px(8.))
            .rounded(px(6.))
            .px(px(12.))
            .h(px(32.))
            .items_center()
            .cursor_pointer()
            .bg(to_gpui_rgb(p.arena_control()))
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .text_size(ui_px(13.))
            .child(icon_svg(
                if copied {
                    "icons/check.svg"
                } else {
                    "icons/copy.svg"
                },
                px(15.),
                p.arena_text(),
            ))
            .child(if copied {
                self.tr(crate::msg::shared::COPIED)
            } else {
                self.tr(crate::msg::settings::COPY_VERSION)
            })
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.drawer == Some(Drawer::Preferences) && view.settings_page == Page::Account {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                    view.settings_ui.copied_version = Some(Instant::now());
                    cx.notify();
                }
            }));
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(self.heading(build))
                    .child(self.body_text(platform)),
            )
            .child(copy)
    }

    fn local_row(&self, row: Row, cx: &mut Context<Self>) -> Div {
        match row {
            Row::Local => {
                let hint = self.tr(crate::msg::settings::YOU_CAN_ARRANGE_PERFORM_WITHOUT_ACCOUNT);
                v_flex()
                    .w_full()
                    .gap(px(7.))
                    .child(self.preference_label(row))
                    .child(self.preference_hint(hint))
            }
            Row::Version => self.version_details(cx),
            Row::Attribution => v_flex()
                .w_full()
                .gap(px(7.))
                .child(self.ndi_heading("about", row.title(self.locale)))
                .child(self.preference_hint("NDI® is a registered trademark of Vizrt NDI AB.")),
            _ => div(),
        }
    }

    pub(super) fn preference_row(&self, row: Row, g: Geometry, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let selected = self.settings_ui.highlight(row);
        let body = if let Some(choice) = row.preference(&self.prefs) {
            self.choice_row(row, choice, g, cx)
        } else {
            match row {
                Row::Motion => self.motion_controls(cx),
                Row::Local | Row::Version | Row::Attribution => self.local_row(row, cx),
                _ => self.preference_link(row, cx),
            }
        };
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(px(10.))
            .py(px(if g.compact { 10. } else { 15. }))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .when(selected, |s| {
                s.bg(to_gpui_hsla_alpha(p.arena_teal(), 0.10))
                    .rounded(px(6.))
                    .border_color(to_gpui_rgb(p.arena_teal_bright()))
            })
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_value_is_always_named_by_the_actual_control() {
        for row in [
            Row::Language,
            Row::Theme,
            Row::Accent,
            Row::Hardware,
            Row::Layout,
            Row::Text,
            Row::Narrow,
            Row::Hover,
            Row::Quality,
            Row::Reactions,
        ] {
            let (id, options) = row.options();
            assert!(!id.is_empty());
            assert!(options.len() >= 2);
            for (index, current) in options.iter().enumerate() {
                assert!(!options[..index].contains(current));
            }
        }
    }
}
