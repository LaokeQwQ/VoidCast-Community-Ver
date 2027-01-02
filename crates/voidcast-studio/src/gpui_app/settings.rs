//! Operator settings. Opening the sheet or changing sections never starts a
//! service, touches Program, or creates a user identity.
mod catalog;
mod devices;
mod navigation;
mod pages;
mod reset;
mod sidebar;
use super::output_settings::Channel;
use catalog::Row;
use gpui::ScrollHandle;
use navigation::Destination;
use std::time::{Duration, Instant};

pub(super) use navigation::search_input;

use super::*;
use crate::theme::{Accent, TextDensity, compact_px, desk_font, ui_px};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    General,
    Picture,
    Outputs,
    Lighting,
    Domo,
    Account,
}

impl Page {
    fn title(self, locale: Locale) -> &'static str {
        let (zh, en) = match self {
            Self::General => crate::msg::settings::GENERAL,
            Self::Picture => crate::msg::settings::TEXT_PREVIEW,
            Self::Outputs => crate::msg::settings::PROGRAM_OUTPUT,
            Self::Lighting => crate::msg::desk::DMX_TITLE,
            Self::Domo => crate::msg::settings::DOMO_MOTION,
            Self::Account => crate::msg::settings::ACCOUNT_VERSION,
        };
        if locale == Locale::ZhCn { zh } else { en }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::General => "icons/sliders.svg",
            Self::Picture => "icons/image.svg",
            Self::Outputs => "icons/monitor.svg",
            Self::Lighting => "icons/midi.svg",
            Self::Domo => "icons/sparkles.svg",
            Self::Account => "icons/folder.svg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Light(bool),
    English(bool),
    Accent(Accent),
    HardwareMeter(bool),
    Workspace(Layout),
    Text(TextDensity),
    Split(bool),
    HoverPreview(bool),
    Monitor(u8),
    Interaction(u8),
}

// Neither search nor window state belongs in studio.json. Independent
// handles keep a long provider form from moving other tabs off screen.
#[derive(Default)]
pub(super) struct State {
    scroll: [ScrollHandle; Page::Account as usize + 1],
    located: Option<(Row, Instant)>,
    devices: devices::DevicePages,
    changed_at: Option<Instant>,
    hits_scroll: ScrollHandle,
    cursor: Option<Destination>,
    reset: Option<reset::Request>,
    copied_version: Option<Instant>,
    receipt: Option<(bool, Instant)>,
    reverted: Option<Instant>,
}

impl State {
    pub(super) fn saved(&mut self, ok: bool) {
        self.receipt = Some((ok, Instant::now()));
        self.reverted = None;
    }

    pub(super) fn output_rejected(&mut self) {
        // Discard a stale success, but retain any unrelated unsaved desk edit.
        self.receipt = self.receipt.filter(|(ok, _)| !*ok);
        self.reverted = Some(Instant::now());
    }

    fn rejected(&self, now: Instant) -> bool {
        self.reverted
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(8))
    }

    fn can_retry(&self, now: Instant) -> bool {
        !self.rejected(now) && self.receipt(now) == Some(false)
    }

    fn receipt(&self, now: Instant) -> Option<bool> {
        self.receipt
            .filter(|(ok, at)| !*ok || now.saturating_duration_since(*at) < Duration::from_secs(3))
            .map(|(ok, _)| ok)
    }

    fn jump(&mut self, page: Page, row: Option<Row>) {
        let index = row.and_then(|r| page.rows().iter().position(|&other| other == r));
        self.located = row
            .filter(|_| index.is_some())
            .map(|item| (item, Instant::now()));
        let handle = &self.scroll[page as usize];
        if let Some(index) = index {
            handle.scroll_to_top_of_item(index);
        } else {
            handle.set_offset(Default::default());
        }
    }

    fn highlight(&self, row: Row) -> bool {
        self.located
            .is_some_and(|(target, when)| target == row && when.elapsed() < Duration::from_secs(3))
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    outer: f32,
    rail: f32,
    header: f32,
    pad: f32,
    compact: bool,
}

impl Geometry {
    const SHEET_WIDTH: f32 = 1160.;
    const SHEET_HEIGHT: f32 = 836.;
    // Desk top inset + borders + menu + console.
    const CAPTION_BOTTOM: f32 = 8. + 2. + 30. + 46.;

    fn body_width(self, width: f32) -> f32 {
        (width - 2. * self.outer).min(Self::SHEET_WIDTH) - 2. - self.rail - 2. * self.pad
    }

    // Only the exposed part of the underlying desk title bar: the top
    // strip and two side strips (x, y, width, height). Never reach into
    // the centered sheet, even where it covers the bar on short laptops.
    fn shade_captions(self, width: f32, height: f32) -> [(f32, f32, f32, f32); 3] {
        let bottom = height.min(Self::CAPTION_BOTTOM);
        let top = self
            .outer
            .max((height - Self::SHEET_HEIGHT) * 0.5)
            .min(bottom);
        let side = self
            .outer
            .max((width - Self::SHEET_WIDTH) * 0.5)
            .min(width * 0.5);
        [
            (0., 0., width, top),
            (0., top, side, bottom - top),
            (width - side, top, side, bottom - top),
        ]
    }

    fn radius(self) -> f32 {
        if self.compact { 10. } else { 14. }
    }

    fn new(width: f32, height: f32) -> Self {
        // A regular sheet at 720p clips the last entry at the baseline.
        let compact = width < 1100. || height < 752.;
        if compact {
            Self {
                outer: 8.,
                rail: 218.,
                header: 52.,
                pad: 18.,
                compact,
            }
        } else {
            Self {
                outer: 24.,
                rail: 240.,
                header: 64.,
                pad: 28.,
                compact,
            }
        }
    }
}

const FIND: &str = if cfg!(target_os = "macos") {
    "⌘F"
} else {
    "Ctrl+F"
};

impl VoidCastStudioView {
    pub(super) fn settings_body_width(&self) -> f32 {
        Geometry::new(self.window_size.0, self.window_size.1).body_width(self.window_size.0)
    }

    fn settings_choice(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer != Some(Drawer::Preferences)
            || self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.settings_ui.reset.is_some()
            || self.show_guard.reviewing()
        {
            return;
        }
        match choice {
            Choice::Light(light) => {
                if light != self.prefs.light {
                    self.toggle_theme(cx);
                }
                return;
            }
            Choice::English(english) => {
                if english != (self.locale == Locale::EnUs) {
                    self.toggle_locale(window, cx);
                }
                return;
            }
            Choice::Workspace(layout) => {
                self.layout(layout);
                cx.notify();
                return;
            }
            Choice::Accent(accent) => {
                self.prefs.accent = accent;
                self.theme = self.prefs.theme();
                self.theme_dirty = true;
            }
            Choice::Text(density) => self.prefs.text_density = density,
            Choice::Split(split) => self.prefs.split_narrow = split,
            Choice::HardwareMeter(enabled) => self.prefs.hardware_meter = enabled,
            Choice::HoverPreview(enabled) => self.prefs.hover_preview = enabled,
            Choice::Monitor(level) => {
                self.prefs.monitor_quality = level;
                self.gpu.set_monitor_quality(level);
            }
            Choice::Interaction(rate) => self.prefs.domo_rate = rate,
        }
        self.persist_preferences();
        cx.notify();
    }

    fn pane_header(&self, g: Geometry, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let device = self.inline_device();
        let mut bar = h_flex()
            .h(px(g.header))
            .w_full()
            .pr(px(g.pad - 6.))
            .flex_shrink_0()
            .items_center()
            .gap(px(15.))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .relative()
            .child(super::console::title_backdrop())
            .children(self.pane_mark(self.settings_ui.changed_at))
            .when(device.is_some(), |bar| {
                bar.pl(px(g.pad)).child(self.device_back(cx).occlude())
            })
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .when(device.is_none(), |title| title.pl(px(g.pad)))
                    .gap(px(14.))
                    .items_center()
                    .child(
                        self.heading(self.current_setting().title(self.locale))
                            .min_w_0()
                            .truncate()
                            .text_size(ui_px(18.)),
                    ),
            );
        let readonly = self.prefs_warning.is_some();
        let now = Instant::now();
        if !readonly && self.settings_ui.rejected(now) {
            bar = bar.child(
                self.body_text(self.tr(crate::msg::settings::OUTPUT_UNCHANGED_APPLY_CHANGES_AGAIN))
                .text_size(compact_px(12.))
                .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        } else if readonly || self.settings_ui.can_retry(now) {
            let issue = if readonly {
                self.tr(crate::msg::settings::PREFERENCES_READ_ONLY)
            } else {
                self.tr(crate::msg::settings::PREFERENCES_NOT_SAVED)
            };
            bar = bar.child(
                self.body_text(issue)
                    .text_size(compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
            if !readonly {
                bar = bar.child(
                    self.keycap("prefs-retry", self.tr(crate::msg::settings::RETRY_SAVE), false)
                        .occlude()
                        .on_click(cx.listener(|view, _, _, cx| {
                            if view.settings_visible()
                                && view.settings_ui.can_retry(Instant::now())
                                && view.prefs_warning.is_none()
                            {
                                view.save_applied_preferences();
                                cx.notify();
                            }
                        })),
                );
            }
        } else if device.is_none()
            && self.settings_ui.reset.is_none()
            && self.settings_ui.receipt(Instant::now()) == Some(true)
            && matches!(
                self.settings_page,
                Page::General | Page::Picture | Page::Domo
            )
            && self.practice_return_layout.is_none()
        {
            bar = bar.child(
                h_flex()
                    .gap(px(5.))
                    .items_center()
                    .text_size(compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(icon_svg("icons/check.svg", px(14.), p.arena_teal_bright()))
                    .child(self.tr(crate::msg::settings::PREFERENCES_SAVED)),
            );
        }
        if self.can_reset_settings()
            && self.settings_ui.reset.is_none()
            && reset::changed(self.settings_page, &self.prefs)
        {
            bar = bar.child(self.settings_reset_entry(cx).occlude());
        }
        bar.child(
            h_flex()
                .id("settings-close")
                .occlude()
                .items_center()
                .justify_center()
                .gap(px(9.))
                .cursor_pointer()
                .px(px(10.))
                .h(px(32.))
                .rounded(px(6.))
                .text_size(compact_px(12.))
                .text_color(to_gpui_rgb(p.arena_muted()))
                .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                .when(device.is_none() && self.settings_ui.reset.is_none(), |s| {
                    s.child("Esc")
                })
                .child(icon_svg("icons/x.svg", px(16.), p.arena_text()))
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                    if event.click_count() <= 1 && this.settings_visible() {
                        this.show_drawer(None, window, cx);
                    }
                })),
        )
    }

    fn settings_footer(&self, g: Geometry, searching: bool, count: usize) -> Div {
        let p = self.theme.palette;
        let confirming = self.settings_ui.reset.is_some();
        let scope = if confirming {
            self.tr(crate::msg::settings::NO_CHANGES_APPLIED)
        } else if let Some(device) = self.inline_device() {
            device.scope(self)
        } else if self.practice_return_layout.is_some() && self.settings_page == Page::General {
            self.tr(crate::msg::settings::LAYOUT_RESETS_AFTER_PRACTICE)
        } else {
            match self.settings_page {
                Page::Outputs => self.tr(crate::msg::settings::APPLY_OUTPUTS_SEPARATELY),
                Page::Lighting => self.tr(crate::msg::desk::DMX_SCOPE),
                Page::General | Page::Picture => self.tr(crate::msg::settings::APPLIES_IMMEDIATELY_COMPUTER),
                Page::Domo => self.tr(crate::msg::settings::DESK_ONLY),
                Page::Account => self.tr(crate::msg::settings::LOCAL_PROFILE),
            }
        };
        h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .h(px(if g.compact { 34. } else { 40. }))
            .px(px(g.pad))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .text_size(compact_px(12.))
            .text_color(to_gpui_rgb(p.arena_muted()))
            .child(scope)
            .child(
                h_flex()
                    .gap(px(16.))
                    .items_center()
                    .when(!searching, |bar| {
                        bar.child(format!("{FIND}   {}", self.tr(crate::msg::settings::FIND)))
                    })
                    .when(searching && count > 1, |bar| {
                        bar.child(self.tr(crate::msg::settings::SELECT))
                    })
                    .when(
                        searching && (count == 1 || self.settings_ui.cursor.is_some()),
                        |bar| bar.child(self.tr(crate::msg::settings::ENTER_OPEN)),
                    )
                    .child(if searching {
                        self.tr(crate::msg::settings::ESC_CLEAR)
                    } else if confirming {
                        self.tr(crate::msg::settings::ESC_CANCEL)
                    } else if self.inline_device().is_some() {
                        self.tr(crate::msg::settings::ESC_BACK)
                    } else {
                        self.tr(crate::msg::settings::ESC_CLOSE)
                    }),
            )
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let page = self.settings_page;
        let g = Geometry::new(self.window_size.0, self.window_size.1);
        let scroll = self.settings_scroll();
        let device = self.inline_device();
        let query = self.settings_query(cx);
        let hits = navigation::results(&query, self.settings_offline());
        let searching = !query.is_empty();
        let typed = self.settings_search.read(cx).text().len() != 0;
        let mut body = v_flex()
            .id(SharedString::from(match device {
                Some(tab) => format!("settings-device-scroll-{tab:?}"),
                None => format!("settings-scroll-{page:?}"),
            }))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .px(px(g.pad))
            .pt(px(if g.compact { 8. } else { 16. }))
            .pb(px(g.pad));
        // Each native row is a direct scroll target. Opening a deep link
        // never dispatches the control itself.
        body = if device.is_some() {
            body.child(self.render_route_content(cx))
        } else if let Some(request) = self.settings_ui.reset.as_ref().filter(|r| r.page == page) {
            body.child(self.settings_reset_review(request, cx))
        } else {
            match page {
                Page::Outputs => body.child(self.render_output_settings(cx).flex_shrink_0()),
                Page::Lighting => body.child(self.render_lighting(cx).flex_shrink_0()),
                _ => {
                    for &row in page.rows() {
                        body = body.child(self.preference_row(row, g, cx));
                    }
                    body
                }
            }
        };
        let shade_height = if self.show_output_guard() {
            self.window_size.1 - on_air::OUTPUT_GUARD_HEIGHT
        } else {
            self.window_size.1
        };
        v_flex()
            .id("settings-shade")
            .absolute()
            .inset_0()
            .occlude()
            .p(px(g.outer))
            .items_center()
            .justify_center()
            .bg(to_gpui_hsla_alpha(Color::hex(0x040915), 0.72))
            .children(
                g.shade_captions(self.window_size.0, shade_height)
                    .into_iter()
                    .filter(|&(_, _, w, h)| w > 0. && h > 0.)
                    .map(|(x, y, w, h)| {
                        super::console::title_region(
                            div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)),
                        )
                    }),
            )
            .child(
                h_flex()
                    .id("settings-sheet")
                    .relative()
                    .occlude()
                    .size_full()
                    .max_w(px(Geometry::SHEET_WIDTH))
                    .max_h(px(Geometry::SHEET_HEIGHT))
                    .rounded(px(g.radius()))
                    .overflow_hidden()
                    .border_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .font(desk_font())
                    .text_size(ui_px(14.))
                    .child(self.settings_sidebar(g, searching, &hits, cx))
                    .child(
                        v_flex()
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .child(self.pane_header(g, cx))
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .min_h_0()
                                    .flex_1()
                                    .child(body)
                                    .vertical_scrollbar(scroll),
                            )
                            .child(self.settings_footer(
                                g,
                                typed,
                                if searching { hits.len() } else { 0 },
                            )),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_write_errors_are_not_a_success_receipt_and_never_expire() {
        let mut state = State::default();
        let now = Instant::now();
        assert_eq!(state.receipt(now), None);
        state.saved(false);
        assert_eq!(state.receipt(now + Duration::from_secs(10)), Some(false));
        state.saved(true);
        assert_eq!(state.receipt(Instant::now()), Some(true));
        assert_eq!(state.receipt(Instant::now() + Duration::from_secs(4)), None);
    }

    #[test]
    fn a_reverted_output_never_offers_to_save_the_old_values_as_a_retry() {
        let mut state = State::default();
        state.saved(true);
        state.output_rejected();
        let now = Instant::now();
        assert!(state.rejected(now));
        assert_eq!(state.receipt(now), None);
        assert!(!state.can_retry(now));
        assert!(!state.can_retry(now + Duration::from_secs(60)));

        state.saved(false);
        state.output_rejected();
        assert!(!state.can_retry(Instant::now()));
        // Once the rollback message expires, a previous *desk* edit remains dirty.
        assert!(state.can_retry(Instant::now() + Duration::from_secs(60)));
        state.saved(true);
        assert!(!state.rejected(Instant::now()));
        assert!(!state.can_retry(Instant::now()));
    }

    #[test]
    fn settings_drag_strips_cover_only_the_exposed_desk_caption() {
        // Compact, regular, centered on one axis, centered on both axes,
        // and a monitor where the entire desk caption remains exposed.
        for (w, h, left, top) in [
            (960., 600., 8., 8.),
            (1280., 720., 60., 8.),
            (1120., 752., 24., 24.),
            (1366., 768., 103., 24.),
            (1281., 901., 60.5, 32.5),
            (1920., 1080., 380., 122.),
        ] {
            let strips = Geometry::new(w, h).shade_captions(w, h);
            for x in [0., left - 0.5, left, w / 2., w - left - 0.5, w - left, w - 0.5] {
                for y in [0., top - 0.5, top, top + 40., 85.5, 86., h / 2.] {
                    let hits = strips
                        .iter()
                        .filter(|&&(l, t, width, height)| {
                            x >= l && x < l + width && y >= t && y < t + height
                        })
                        .count();
                    let exposed = y < 86. && (y < top || x < left || x >= w - left);
                    assert_eq!(hits, exposed as usize, "{w}x{h} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn short_laptop_leaves_room_for_english_output_and_workspace_controls() {
        for (w, h) in [(960., 600.), (1024., 768.), (1280., 720.), (1920., 1080.)] {
            let g = Geometry::new(w, h);
            let pane = (w - 2. * g.outer).min(1160.) - g.rail - 2. - 2. * g.pad;
            assert!(pane >= 680.);
            // Header + search + group headings + links + gaps + bottom inset.
            let rail = g.header
                + 37.
                + 4. * if g.compact { 25. } else { 31. }
                + 13. * if g.compact { 28. } else { 33. }
                + 16. * if g.compact { 1. } else { 2. }
                + 10.;
            assert!(rail <= (h - 2. * g.outer).min(836.) - 2., "{w}x{h}");
            assert!(h - 2. * g.outer - g.header - 40. >= 480.);
        }
    }
}
