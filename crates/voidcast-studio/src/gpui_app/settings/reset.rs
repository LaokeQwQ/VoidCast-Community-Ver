//! Reset one page of local controls. No show, profile, routing or output
//! preferences are replaced wholesale. Review the deltas before any writes.
use super::*;

const GENERAL: &[(Row, Choice)] = &[
    (Row::Language, Choice::English(false)),
    (Row::Theme, Choice::Light(false)),
    (Row::Accent, Choice::Accent(Accent::Jade)),
    (Row::Hardware, Choice::HardwareMeter(false)),
    (Row::Layout, Choice::Workspace(Layout::Studio)),
];

const PICTURE: &[(Row, Choice)] = &[
    (Row::Text, Choice::Text(TextDensity::Standard)),
    (Row::Narrow, Choice::Split(false)),
    (Row::Hover, Choice::HoverPreview(true)),
    (Row::Quality, Choice::Monitor(0)),
];

type Change = (Row, Choice, Choice);

fn changes(page: Page, prefs: &Preferences) -> impl Iterator<Item = Change> + '_ {
    let fields: &'static [(Row, Choice)] = match page {
        Page::General => GENERAL,
        Page::Picture => PICTURE,
        _ => &[],
    };
    fields.iter().filter_map(move |&(row, default)| {
        let current = row.preference(prefs)?;
        (current != default).then_some((row, current, default))
    })
}

pub(super) fn changed(page: Page, prefs: &Preferences) -> bool {
    changes(page, prefs).next().is_some()
}

pub(super) struct Request {
    pub(super) page: Page,
    items: Vec<Change>,
}

impl Request {
    fn new(page: Page, prefs: &Preferences) -> Option<Self> {
        let items: Vec<_> = changes(page, prefs).collect();
        (!items.is_empty()).then_some(Self { page, items })
    }

    // Verify the exact list the user saw, including any field that used to
    // have its default value and would now have to be added to the list.
    fn current(&self, page: Page, prefs: &Preferences) -> bool {
        self.page == page && changes(page, prefs).eq(self.items.iter().copied())
    }

    fn apply(&self, page: Page, prefs: &mut Preferences) -> bool {
        if !self.current(page, prefs) {
            return false;
        }
        for &(_, _, target) in &self.items {
            match target {
                Choice::Light(value) => prefs.light = value,
                Choice::English(value) => prefs.english = value,
                Choice::Accent(value) => prefs.accent = value,
                Choice::HardwareMeter(value) => prefs.hardware_meter = value,
                Choice::Workspace(value) => prefs.layout = value,
                Choice::Text(value) => prefs.text_density = value,
                Choice::Split(value) => prefs.split_narrow = value,
                Choice::HoverPreview(value) => prefs.hover_preview = value,
                Choice::Monitor(value) => prefs.monitor_quality = value,
                // Domo manages its own preferences, outside these two allowlists.
                Choice::Interaction(_) => {}
            }
        }
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn can_reset_settings(&self) -> bool {
        self.drawer == Some(Drawer::Preferences)
            && self.workspace.mode == StudioMode::Authoring
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && !self.has_outputs()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
            && self.prefs_warning.is_none()
    }

    fn apply_settings_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.settings_ui.reset.take() else {
            return;
        };
        let layout = self.prefs.layout;
        let quality = self.prefs.monitor_quality;
        if self.can_reset_settings() && request.apply(self.settings_page, &mut self.prefs) {
            if request.page == Page::General {
                self.set_locale(self.prefs.locale(), window, cx);
                self.theme = self.prefs.theme();
                self.theme_dirty = true;
            }
            if self.prefs.monitor_quality != quality {
                self.gpu.set_monitor_quality(self.prefs.monitor_quality);
            }
            // layout() also saves. Write only after every change, never
            // persist an intermediate combination of language and theme.
            if self.prefs.layout != layout {
                self.layout(self.prefs.layout);
            } else {
                self.persist_preferences();
            }
        }
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(super) fn settings_reset_entry(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let page = self.settings_page;
        h_flex()
            .id("settings-reset-page")
            .gap(px(7.))
            .h(px(32.))
            .items_center()
            .rounded(px(6.))
            .px(px(11.))
            .text_size(ui_px(12.))
            .text_color(to_gpui_rgb(p.arena_text()))
            .cursor_pointer()
            .bg(to_gpui_rgb(p.arena_control()))
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .child(icon_svg("icons/refresh.svg", px(14.), p.arena_muted()))
            .child(self.tr(crate::msg::settings::RESET_PAGE))
            .on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                if event.click_count() > 1
                    || view.settings_page != page
                    || view.settings_ui.reset.is_some()
                    || !view.can_reset_settings()
                {
                    return;
                }
                view.clear_settings_search(window, cx);
                view.settings_ui.reset = Request::new(page, &view.prefs);
                view.settings_ui.jump(page, None);
                view.focus_handle.focus(window);
                cx.notify();
            }))
    }

    pub(super) fn settings_reset_review(&self, request: &Request, cx: &mut Context<Self>) -> Div {
        let available =
            self.can_reset_settings() && request.current(self.settings_page, &self.prefs);
        let p = self.theme.palette;
        let note = if !available {
            self.tr(crate::msg::settings::SETTINGS_OUTPUT_STATUS_CHANGED_CANCEL_REVIEW)
        } else if request.page == Page::Picture {
            self.tr(crate::msg::settings::ONLY_LISTED_SETTINGS_CHANGE_PROGRAM_SIZE)
        } else if self.practice_return_layout.is_some() {
            self.tr(crate::msg::settings::PRACTICE_RESTORES_PREVIOUS_LAYOUT_CUSTOM_PANELS)
        } else {
            self.tr(crate::msg::settings::ONLY_THESE_SETTINGS_CHANGE_CUSTOM_PANELS)
        };
        let mut review = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(12.))
            .child(
                self.heading(self.tr(crate::msg::settings::RESET_PAGE_DEFAULTS))
                    .text_size(ui_px(16.)),
            )
            .child(
                self.body_text(note)
                    .whitespace_normal()
                    .line_height(px(20.)),
            );
        for &(row, from, to) in &request.items {
            let target = if to == Choice::English(false) && self.locale == Locale::EnUs {
                "简体中文 · Chinese"
            } else {
                to.label(self)
            };
            review = review.child(
                h_flex()
                    .w_full()
                    .h(px(42.))
                    .items_center()
                    .gap(px(15.))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .child(self.heading(row.title(self.locale)).flex_1())
                    .child(self.body_text(from.label(self)).text_size(ui_px(13.)))
                    .child(icon_svg(
                        "icons/chevron-right.svg",
                        px(16.),
                        p.arena_muted(),
                    ))
                    .child(
                        div()
                            .w(px(170.))
                            .text_size(ui_px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(target),
                    ),
            );
        }
        let actions = h_flex()
            .pt(px(10.))
            .gap(px(10.))
            .child(
                self.keycap("settings-reset-cancel", self.tr(crate::msg::shared::CANCEL), false)
                    .h(px(35.))
                    .px(px(18.))
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.settings_ui.reset = None;
                        view.focus_handle.focus(window);
                        cx.notify();
                    })),
            )
            .when(available, |bar| {
                bar.child(
                    self.keycap(
                        "settings-reset-confirm",
                        self.tr(crate::msg::settings::RESET_SETTINGS),
                        true,
                    )
                    .h(px(35.))
                    .px(px(18.))
                    .on_click(cx.listener(|view, event: &gpui::ClickEvent, window, cx| {
                        if event.click_count() <= 1 {
                            view.apply_settings_reset(window, cx);
                        }
                    })),
                )
            });
        review.child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_uses_real_defaults_and_excludes_unrelated_pages() {
        let mut prefs = Preferences::default();
        for page in [Page::General, Page::Picture] {
            assert!(Request::new(page, &prefs).is_none());
        }
        prefs.domo_rate = 2;
        prefs.output_delay_ms = 1000;
        prefs.program_size = [3840, 2160];
        for page in [
            Page::General,
            Page::Picture,
            Page::Domo,
            Page::Outputs,
            Page::Account,
        ] {
            assert!(!changed(page, &prefs));
        }
    }

    #[test]
    fn desk_toggles_round_trip_and_reset_independently_on_older_preferences() {
        use Choice::{HardwareMeter, HoverPreview};

        let mut prefs: Preferences = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert_eq!(Row::Hardware.preference(&prefs), Some(HardwareMeter(false)));
        assert_eq!(Row::Hover.preference(&prefs), Some(HoverPreview(true)));
        prefs.hardware_meter = true;
        prefs.hover_preview = false;
        prefs.fx_library_cards = true;
        let stored = serde_json::to_string(&prefs).unwrap();
        let mut loaded: Preferences = serde_json::from_str(&stored).unwrap();
        let general = Request::new(Page::General, &loaded).unwrap();
        let picture = Request::new(Page::Picture, &loaded).unwrap();
        assert_eq!(
            general.items,
            [(Row::Hardware, HardwareMeter(true), HardwareMeter(false))]
        );
        assert_eq!(
            picture.items,
            [(Row::Hover, HoverPreview(false), HoverPreview(true))]
        );
        assert!(general.apply(Page::General, &mut loaded));
        assert!(!loaded.hardware_meter && !loaded.hover_preview);
        assert!(picture.apply(Page::Picture, &mut loaded));
        assert!(!loaded.hardware_meter && loaded.hover_preview && loaded.fx_library_cards);
    }

    #[test]
    fn review_is_pinned_to_the_exact_page_and_values_that_were_shown() {
        let mut prefs = Preferences::default();
        prefs.english = true;
        let request = Request::new(Page::General, &prefs).unwrap();
        assert_eq!(request.items.len(), 1);
        assert!(!request.apply(Page::Picture, &mut prefs));
        prefs.light = true;
        assert!(!request.apply(Page::General, &mut prefs));
        assert!(prefs.english && prefs.light);
        prefs.light = false;
        assert!(request.apply(Page::General, &mut prefs));
        assert!(!prefs.english);
        assert!(!request.apply(Page::General, &mut prefs));
    }

    #[test]
    fn neither_reset_replaces_show_preferences_or_custom_geometry() {
        let mut prefs = Preferences::default();
        prefs.english = true;
        prefs.light = true;
        prefs.accent = Accent::Ice;
        prefs.layout = Layout::Custom;
        prefs.custom.widths[0] = 880;
        prefs.split_narrow = true;
        prefs.text_density = TextDensity::Large;
        prefs.monitor_quality = 2;
        prefs.program_size = [3840, 2160];
        prefs.output_delay_ms = 500;
        prefs.domo_rate = 2;
        let mut expected = prefs.clone();
        let picture = Request::new(Page::Picture, &prefs).unwrap();
        assert_eq!(picture.items.len(), 3);
        assert!(picture.apply(Page::Picture, &mut prefs));
        expected.text_density = TextDensity::Standard;
        expected.split_narrow = false;
        expected.monitor_quality = 0;
        assert_eq!(prefs, expected);
        assert_eq!(prefs.layout, Layout::Custom);
        assert_eq!(prefs.accent, Accent::Ice);
        assert_eq!(prefs.text_density, TextDensity::Standard);
        assert_eq!(prefs.monitor_quality, 0);
        assert!(prefs.dock_plan(960.).tabs);
        assert!(!prefs.dock_plan(1280.).tabs);
        let general = Request::new(Page::General, &prefs).unwrap();
        assert_eq!(general.items.len(), 4);
        assert!(general.apply(Page::General, &mut prefs));
        expected.accent = Accent::Jade;
        expected.english = false;
        expected.light = false;
        expected.layout = Layout::Studio;
        assert_eq!(prefs, expected);
        assert_eq!(prefs.layout, Layout::Studio);
        assert_eq!(prefs.custom.widths[0], 880);
        assert_eq!(prefs.program_size, [3840, 2160]);
        assert_eq!(prefs.output_delay_ms, 500);
        assert_eq!(prefs.domo_rate, 2);
    }
}
