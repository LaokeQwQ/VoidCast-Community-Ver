//! GPUI workspace controls. None of the layout actions change a show bus.
use super::*;
use crate::preferences::{Arrangement, Density};

mod global_tools;
pub(super) mod motion;
mod practice;
mod projects;
mod strip;

pub(super) use global_tools::compact_title_lights;
pub(super) use strip::ToolState;

// Only non-interactive islands make up the caption. Do not cover the
// menu, window controls or On-Air hold targets with an overlapping hitbox.
pub(super) fn title_region(region: Div) -> Div {
    super::window_move::caption(region)
}

/// First child of a relative drawer header. GPUI hit-tests in reverse paint
/// order. Every interactive sibling must occlude this background, including
/// the padding of its button; passive labels and gaps remain draggable.
pub(super) fn title_backdrop() -> Div {
    title_region(div().absolute().inset_0())
}

pub(super) fn title_spacer() -> Div {
    title_region(div().flex_1().min_w_0().h_full())
}

/// Use the existing draggable caption instead of placing a toast on the
/// instrument row. The caption can shrink, the play/lock targets cannot.
pub(super) struct Feedback {
    text: String,
    tint: Color,
    alert: bool,
}

impl Feedback {
    pub(super) fn caption(self, p: StudioPalette, width: f32, compact_lights: bool) -> Div {
        let Feedback { text, tint, alert } = self;
        // Allow for the widest localized menu, the lock button, LEDs and borders.
        // GPUI can clip a CJK run without drawing its native ellipsis on Windows.
        let room = global_tools::feedback_room(width, compact_lights);
        let short = layer_strip::pad_caption(&text, room, if width < 1150. { 12.5 } else { 13. });
        let label = SharedString::from(text);
        title_spacer()
            .flex().items_center().justify_center().overflow_hidden().px(px(6.))
            .child(
                div().id("desk-feedback")
                    .min_w_0().max_w_full().truncate()
                    .rounded(px(5.)).px(px(8.)).py(px(2.))
                    .bg(to_gpui_hsla_alpha(tint, if alert { 0.22 } else { 0.09 }))
                    .border_l_2().border_color(to_gpui_rgb(tint))
                    .text_size(crate::theme::compact_px(11.5))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(short)
                    .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)),
            )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Drawer {
    AutoShow,
    About,
    Deck,
    Welcome,
    Preferences,
    Beginner,
    Layout,
    Community,
    Network,
    Resolume,
    Conversion,
    Shows,
}

impl VoidCastStudioView {
    pub(super) fn tr(&self, (zh, en): crate::msg::Text) -> &'static str {
        self.t(zh, en)
    }

    pub(super) fn t(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.locale == Locale::ZhCn { zh } else { en }
    }

    pub(super) fn flash(&mut self, message: impl Into<String>) {
        self.notice = Some((message.into(), self.elapsed_sec + 4.0));
    }

    pub(super) fn persist_preferences(&mut self) {
        self.save_applied_preferences();
    }

    // The current desk already uses these values. Saving the in-memory
    // preferences again is a meaningful retry (including applied routes).
    pub(super) fn save_applied_preferences(&mut self) -> bool {
        let saved = self.write_preferences();
        self.settings_ui.saved(saved);
        saved
    }

    // Output edits are transactional. All callers restore the old values
    // on failure, so a generic retry would persist the wrong configuration.
    pub(super) fn try_save_preferences(&mut self) -> bool {
        let saved = self.write_preferences();
        if saved {
            self.settings_ui.saved(true);
        } else {
            self.settings_ui.output_rejected();
        }
        saved
    }

    fn write_preferences(&mut self) -> bool {
        if let Some(warning) = &self.prefs_warning {
            self.flash(format!(
                "{} · {warning}",
                self.tr(crate::msg::desk::PREFERENCES_READ_ONLY)
            ));
            return false;
        }
        // The practice arrangement is temporary. Saving a source or a theme
        // mid-lesson must not replace the operator's original startup layout.
        let mut saved = self.prefs.clone();
        if let Some(previous) = self.practice_return_layout {
            saved.layout = previous;
        }
        if let Err(e) = saved.save(&studio_dir().join("studio.json")) {
            self.flash(format!(
                "{} · {e}",
                self.tr(crate::msg::desk::SETTINGS_NOT_SAVED)
            ));
            return false;
        }
        true
    }

    pub(super) fn layout(&mut self, layout: Layout) {
        if self.editing_phrases() && self.drawer.is_none() {
            self.dismiss_phrases();
        }
        self.cancel_safety_gesture();
        // F2-F5 and Settings may audition a layout during a lesson. Keep
        // the real startup choice for preference writes and lesson exit.
        if !self.beginner_practice {
            self.practice_return_layout = None;
        }
        self.region.close();
        self.dock.close();
        self.beginner_tools_for = None;
        self.prefs.layout = layout;
        if !self.beginner_practice && matches!(layout, Layout::Studio | Layout::Beginner) {
            self.set_auto_advanced(layout == Layout::Studio);
        }
        self.perform_inspector = false;
        self.workspace.arena.show_dj_booth = self.prefs.arrangement().booth;
        self.persist_preferences();
    }

    pub(super) fn customize(&mut self, change: impl FnOnce(&mut Arrangement)) {
        self.prefs.customize(change);
        self.layout(self.prefs.layout);
    }

    pub(super) fn settings_tab(
        &mut self, page: super::settings::Page, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.settings_visible() {
            return;
        }
        if self.drawer == Some(Drawer::Network) {
            // Select the final page before entering it. Visiting Outputs
            // transiently here would reinitialize the wrong tab's editor.
            self.settings_page = page;
            self.show_drawer(Some(Drawer::Preferences), window, cx);
            return;
        }
        if self.settings_page == page {
            return;
        }
        self.mark_setting_change();
        self.settings_page = page;
        self.refresh_output_tab(window, cx);
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(super) fn open_output_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer == Some(Drawer::Preferences) {
            self.settings_tab(super::settings::Page::Outputs, window, cx);
        } else {
            self.settings_page = super::settings::Page::Outputs;
            self.show_drawer(Some(Drawer::Preferences), window, cx);
        }
    }

    // A tool opened from Preferences is a child of that page, not an
    // unrelated modal. Only explicit back/Esc returns to the previous page.
    pub(super) fn leave_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(section) = self.take_settings_return() {
            self.open_routes_at(section, window, cx);
            return;
        }
        let back = self.settings_tool && matches!(self.drawer, Some(Drawer::Layout | Drawer::Network));
        self.show_drawer(back.then_some(Drawer::Preferences), window, cx);
    }

    pub(super) fn show_drawer(
        &mut self,
        mode: Option<Drawer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if mode.is_some() && (self.workspace.mode == StudioMode::OnAir || self.preflight.is_some())
        {
            return;
        }
        if self.show_guard.reviewing() {
            return;
        }
        let mode = self.welcome_transition(mode, cx);
        if self.drawer == Some(Drawer::Beginner) && mode != Some(Drawer::Beginner) {
            self.prefs.beginner_dismissed = true;
            self.persist_preferences();
        }
        if matches!(mode, Some(Drawer::Shows | Drawer::Resolume)) {
            self.show_guard.observe(&self.workspace, true);
        }
        self.workspace.arena.show_shortcuts = false;
        #[cfg(windows)]
        if mode != Some(Drawer::Network) && self.network_panel.capture.monitoring_only() {
            self.network_panel.capture.stop(&mut self.gpu);
        }
        #[cfg(any(windows, target_os = "macos"))]
        if mode != Some(Drawer::Network) {
            self.close_audio_monitor();
        }
        if mode.is_some() {
            self.cancel_take_on_press();
            self.cancel_midi_assignment();
        }
        self.cancel_safety_gesture();
        self.close_pad_editor();
        self.workspace.arena.drum.cancel_local();
        self.domo.close();
        self.coach.pause();
        if mode == Some(Drawer::Beginner) { self.domo.hello(); }
        let from_settings = self.settings_visible()
            || (self.settings_tool && self.drawer == Some(Drawer::Layout));
        let settings_child = from_settings && matches!(mode, Some(Drawer::Network | Drawer::Layout));
        let to_settings = mode == Some(Drawer::Preferences) || settings_child;
        if self.settings_visible() && mode != self.drawer {
            self.clear_settings_search(window, cx);
        }
        if from_settings && to_settings && self.drawer != mode {
            self.mark_setting_change();
        }
        // A device opened from the settings sheet shares the same unsaved
        // routes until that sheet closes. Never carry a press or approval.
        if from_settings || to_settings {
            self.cancel_settings_actions();
        }
        if (from_settings != to_settings) || (mode == Some(Drawer::Network) && !settings_child) {
            self.network_panel.draft = self.prefs.network;
        }
        if self.drawer == Some(Drawer::Network) && mode != self.drawer {
            self.stop_click_preview();
        }
        if mode != Some(Drawer::Community) {
            self.dismiss_import_look();
            self.exchange.packs.dismiss();
        }
        self.settings_tool = settings_child;
        if mode != self.drawer {
            self.dock.motion.opened = (mode.is_some() && self.motion_allowed()).then(Instant::now);
        }
        if mode != Some(Drawer::Deck) {
            self.deck_editor = None;
        }
        if mode != Some(Drawer::About) {
            self.lab.disarm();
        }
        self.auto_editor_transition(mode);
        self.drawer = mode;
        self.refresh_output_tab(window, cx);
        self.exchange.confirm = None;
        self.resolume_import.reset_confirmation();
        self.show_panel.reset_confirmation();
        if mode == Some(Drawer::Conversion) {
            self.check_profiles(cx);
        }
        self.focus_handle.focus(window);
        self.notice = None;
        if mode == Some(Drawer::Network) {
            self.network_panel.section = if settings_child {
                routing::Section::Audio
            } else {
                routing::Section::All
            };
            self.refresh_adapters(cx);
            #[cfg(any(windows, target_os = "macos"))]
            cx.defer_in(window, |this, _, cx| {
                this.prepare_audio_choices();
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn desk_feedback(&self) -> Option<Feedback> {
        let p = self.theme.palette;
        if self.picture_warning().is_some() {
            return Some(Feedback {
                text: self.tr(crate::msg::desk::AGAIN_2_S_BLACK).into(),
                tint: p.arena_red(),
                alert: true,
            });
        }
        if let Some((text, expiry)) = &self.notice {
            if *expiry > self.elapsed_sec && !self.obsolete_notice(text) {
                return Some(Feedback { text: text.clone(), tint: p.arena_teal_bright(), alert: false });
            }
        }
        self.dj_coach.current_hint(Instant::now()).map(|hint| Feedback {
            text: format!("DJ  ·  {}", self.format_dj_hint(hint)),
            tint: p.arena_amber(),
            alert: false,
        })
    }

    // Modal surfaces cover the caption, so keep their feedback inside the overlay.
    pub(super) fn render_notice(&self, message: &str) -> Div {
        let p = self.theme.palette;
        div()
            .absolute()
            .left(px(16.))
            .bottom(px(if self.workspace.arena.show_midi_map || self.editing_phrases() { 84. } else { 18. }))
            .max_w(px(750.))
            .border_l_2()
            .border_color(to_gpui_rgb(p.arena_teal_bright()))
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .px(px(14.))
            .py(px(10.))
            .text_color(to_gpui_rgb(p.arena_text()))
            .text_size(crate::theme::ui_px(13.))
            .child(message.to_owned())
    }

    pub(super) fn keycap(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        active: bool,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let foreground = if active {
            p.arena_active_clip_text()
        } else {
            p.arena_text()
        };
        let base = if active {
            p.arena_teal()
        } else {
            p.arena_control()
        };
        flat_btn(
            id,
            label,
            base,
            foreground,
            if active { base } else { p.arena_seam() },
        )
        .h(px(28.))
        .px(px(10.))
        .text_size(px(12.))
        .rounded(px(7.))
        .hover(move |style| {
            style
                .bg(to_gpui_rgb(if active {
                    p.arena_teal()
                } else {
                    p.arena_control_hover()
                }))
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
        })
        // Keep pressed keys tactile without changing size or replacing a
        // danger/confirmation colour supplied by the caller.
        .active(move |style| style.border_color(to_gpui_hsla_alpha(foreground, 0.88)))
    }

    pub(super) fn body_text(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(crate::theme::ui_px(12.))
            .text_color(to_gpui_rgb(self.theme.palette.arena_muted()))
            .child(text.into())
    }

    pub(super) fn heading(&self, text: impl Into<SharedString>) -> Div {
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(crate::theme::ui_px(14.))
            .child(text.into())
    }

    fn layout_label(&self, kind: Layout) -> &'static str {
        match kind {
            Layout::Beginner => self.tr(crate::msg::practice::SIMPLE),
            Layout::Studio => self.tr(crate::msg::practice::PROFESSIONAL),
            Layout::Perform => self.tr(crate::msg::shared::LIVE_LAYOUT),
            Layout::Browse => self.tr(crate::msg::shared::BROWSE),
            Layout::Custom => self.tr(crate::msg::shared::CUSTOM),
        }
    }

    fn layout_switches(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut row = h_flex()
            .items_center().gap(px(2.)).flex_shrink_0()
            .p(px(3.)).rounded(px(10.)).bg(to_gpui_rgb(p.arena_well()));
        for (i, kind) in Layout::ALL.into_iter().enumerate() {
            let active = self.prefs.layout == kind;
            row = row.child(
                self.keycap(format!("preset-{i}"), self.layout_label(kind), active)
                    .when(active, |key| key.relative().children(self.layout_mark()))
                    .when(!active, |key| key
                        .bg(to_gpui_rgb(p.arena_well()))
                        .border_color(to_gpui_rgb(p.arena_well()))
                        .text_color(to_gpui_rgb(p.arena_muted())))
                    .when(self.window_size.0 < 1260., |b| b.px(px(6.)).text_size(crate::theme::compact_px(11.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout(kind);
                        cx.notify();
                    })),
            );
        }
        row
    }

    pub(super) fn render_console_bar(&self, fullscreen: bool, cx: &mut Context<Self>) -> Div {
        #[cfg(target_os = "macos")]
        let _ = fullscreen;
        let press = self.cover_press();
        let p = self.theme.palette;
        let live = &self.workspace.arena;
        let diagnostics = self.diagnostics_chip();
        let strip = strip::Strip::at(
            self.window_size.0,
            self.prefs.english,
            self.prefs.hardware_meter,
            diagnostics.is_some(),
        );
        let mut bar = h_flex()
            .w_full()
            .h(px(46.))
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .when(strip.brand, |bar| {
                bar.child(
                    title_region(h_flex().h_full())
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(6.))
                        .mr(px(4.))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(15.))
                                .child("VoidCast"),
                        )
                        .child(
                            div()
                                .text_size(crate::theme::compact_px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                .child(if strip.wide { "COMMUNITY" } else { "CE" }),
                        ),
                )
            })
            .when(!live.show_midi_map, |bar| {
                bar.child(self.pad_mode_key(strip.modes, cx))
            });
        let live_index = self
            .gpu
            .live_input_layer()
            .and_then(|l| STAGE_LAYERS.iter().position(|&v| v == l));
        #[cfg(any(windows, target_os = "macos"))]
        let audio_active = self.network_panel.audio.source().is_some();
        #[cfg(not(any(windows, target_os = "macos")))]
        let audio_active = false;
        let mut tools = h_flex().flex_none().items_center().gap(px(2.));
        for (id, kind, path, label, tip) in [
            (
                "tool-autoshow",
                Drawer::AutoShow,
                "icons/arrange.svg",
                "AutoShow",
                self.tr(crate::msg::desk::AUTO_STUDIO_OPEN),
            ),
            (
                "tool-3",
                Drawer::Network,
                "icons/radio.svg",
                self.tr(crate::msg::desk::INPUTS),
                self.tr(crate::msg::desk::AUDIO_VIDEO_CONNECTIONS_F8),
            ),
            (
                "tool-2",
                Drawer::Community,
                "icons/community.svg",
                self.tr(crate::msg::desk::COMMUNITY),
                self.tr(crate::msg::desk::SCENE_LIBRARY_PLUGINS_F7),
            ),
        ] {
            if kind == Drawer::Community && !strip.community {
                continue;
            }
            let open = self.drawer == Some(kind);
            let width = if kind == Drawer::AutoShow { strip.auto } else { strip.tools };
            let input = kind == Drawer::Network;
            let active = open || (input && (live_index.is_some() || audio_active));
            let tip = if let Some(i) = live_index.filter(|_| input) {
                format!("{tip} · {} {}", self.tr(crate::msg::effects::LAYER), i + 1)
            } else {
                tip.to_owned()
            };
            let state = if active {
                ToolState::Selected
            } else {
                ToolState::Idle
            };
            tools = tools.child(
                self.console_tool(id, path, label, tip, width, state)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.show_drawer(if open { None } else { Some(kind) }, w, cx);
                    })),
            );
        }
        bar = bar.child(tools);
        if self.prefs.hardware_meter {
            bar = bar.child(self.hardware_strip());
        }
        bar = bar.children(diagnostics);
        if strip.progress {
            if self.conversions.running() {
                bar = bar.child(
                    self.keycap("running-conversion", self.conversions.badge(), false)
                        .max_w(px(112.))
                        .truncate()
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.show_drawer(Some(Drawer::Conversion), w, cx);
                        })),
                );
            } else if let Some(progress) = self.network_panel.progress_label() {
                bar = bar.child(self.body_text(progress).max_w(px(112.)).truncate());
            }
        }
        let mapping = midi_mapping_active(&self.workspace, self.preflight.is_some());
        let cover_state = |target, active, tone| {
            if mapping {
                if self.midi_router.armed_target() == Some(target) {
                    ToolState::Selected
                } else {
                    ToolState::Idle
                }
            } else if active {
                tone
            } else {
                ToolState::Idle
            }
        };
        let freeze_tip = self.tr(if mapping {
            crate::msg::desk::MAP_FREEZE
        } else {
            crate::msg::desk::FREEZE_F
        });
        let black_tip = self.tr(if mapping {
            crate::msg::desk::MAP_BLACKOUT
        } else {
            crate::msg::desk::BLACKOUT_B
        });
        let spacer = || {
            div()
                .flex_shrink_0()
                .w(px(1.))
                .h(px(18.))
                .bg(to_gpui_rgb(p.arena_seam()))
        };
        let mut controls = h_flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(
                self.console_tool(
                    "desk-freeze",
                    "icons/freeze.svg",
                    self.tr(crate::msg::shared::FREEZE),
                    freeze_tip,
                    strip.covers,
                    cover_state(MidiTarget::Freeze, live.freeze_hold, ToolState::Live),
                )
                .stage_control(
                    press::Hit::Freeze,
                    cx,
                    move |this, ev, window, cx| {
                        this.click_cover(press, MidiTarget::Freeze, ev, window, cx);
                    },
                ),
            )
            .child(
                self.console_tool(
                    "desk-blackout",
                    "icons/blackout.svg",
                    self.tr(crate::msg::shared::BLACKOUT),
                    black_tip,
                    strip.covers,
                    cover_state(MidiTarget::Blackout, live.blackout, ToolState::Blackout),
                )
                .stage_control(
                    press::Hit::Black,
                    cx,
                    move |this, ev, window, cx| {
                        this.click_cover(press, MidiTarget::Blackout, ev, window, cx);
                    },
                ),
            );
        controls = controls.child(
            self.console_tool(
                "desk-help",
                "icons/help.svg",
                "",
                format!("{} · F1", self.tr(crate::msg::keymap::KEYBOARD_SHORTCUTS)),
                strip::ICON,
                if live.show_shortcuts {
                    ToolState::Selected
                } else {
                    ToolState::Idle
                },
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_shortcut_overlay(window);
                cx.notify();
            })),
        );
        let bar = bar
            .child(title_spacer())
            .when(strip.progress && self.network_panel.ndi_live(), |row| {
                row.child(
                    self.body_text("NDI")
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                )
            })
            .child(self.render_domo_badge(false, !strip.progress, cx))
            .child(spacer())
            .child(controls);
        #[cfg(not(target_os = "macos"))]
        let bar = {
            let (path, tip) = if fullscreen {
                (
                    "icons/window-restore.svg",
                    self.tr(crate::msg::desk::EXIT_FULLSCREEN),
                )
            } else {
                (
                    "icons/window-expand.svg",
                    self.tr(crate::msg::shared::FULLSCREEN),
                )
            };
            let windows = h_flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(
                    self.console_tool(
                        "window-minimize",
                        "icons/window-minimize.svg",
                        "",
                        self.tr(crate::msg::desk::MINIMIZE_WINDOW),
                        strip::ICON,
                        ToolState::Idle,
                    )
                    .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    self.console_tool(
                        "window-fullscreen",
                        path,
                        "",
                        tip,
                        strip::ICON,
                        ToolState::Idle,
                    )
                    .on_click(|_, window, _| window.toggle_fullscreen()),
                )
                .child(
                    self.console_tool(
                        "window-close",
                        "icons/window-dismiss.svg",
                        "",
                        self.tr(crate::msg::desk::CLOSE_WINDOW),
                        strip::ICON,
                        ToolState::Close,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.allow_studio_close(cx) {
                            window.remove_window();
                        }
                    })),
                );
            bar.child(spacer()).child(windows)
        };
        bar
    }

    pub(super) fn cut_button(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        flat_btn(id, label, p.arena_red(), p.destructive_foreground, p.arena_red())
            .h(px(28.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(move |s| s.border_color(to_gpui_rgb(p.destructive_foreground)))
            .on_click(cx.listener(|this, _, _, cx| this.emergency_cut(cx)))
    }

    /// Large, deliberately reduced control surface used while the show is locked On-Air.
    pub(super) fn render_on_air_bar(&self, cx: &mut Context<Self>) -> Div {
        let press = self.cover_press();
        let p = self.theme.palette;
        let arena = &self.workspace.arena;
        let column = self.workspace.current_scene_column().map_or_else(
            || self.tr(crate::msg::desk::FREE_MIX).to_owned(),
            |col| {
                format!(
                    "{} {}  ·  {} {:02}",
                    self.tr(crate::msg::shared::DECK),
                    col / crate::workspace::DECK_COLUMNS + 1,
                    self.tr(crate::msg::shared::COLUMN),
                    col % crate::workspace::DECK_COLUMNS + 1
                )
            },
        );
        let hit_height = px(crate::workspace::ON_AIR_MIN_HIT_TARGET_PX);
        let compact = self.window_size.0 < if self.prefs.english { 1260. } else { 1100. };
        let mut bar = h_flex()
            .w_full()
            .h(px(58.))
            .px(px(if compact { 9. } else { 16. }))
            .gap(px(if compact { 6. } else { 14. }))
            .items_center()
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                title_region(h_flex().h_full())
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("VoidCast"),
                    )
                    .child(
                        div()
                            .px(px(11.))
                            .py(px(5.))
                            .rounded(px(7.))
                            .bg(to_gpui_rgb(p.arena_red()))
                            .text_color(to_gpui_rgb(p.destructive_foreground))
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .child(self.tr(crate::msg::desk::AIR_CONSOLE)),
                    ),
            )
            .child(div().w(px(1.)).h(px(24.)).bg(to_gpui_rgb(p.arena_seam())))
            .child(div().text_size(px(13.)).min_w_0().truncate()
                .font_weight(FontWeight::SEMIBOLD).child(column))
            .when(!compact, |row| {
                let speed = if self.holding_tempo() {
                    format!("{} {:.1}", self.tr(crate::msg::shared::HOLD), arena.bpm)
                } else {
                    format!("{:.1} BPM", arena.bpm)
                };
                row.child(self.body_text(speed).min_w_0().truncate())
            });

        #[cfg(any(windows, target_os = "macos"))]
        if self.network_panel.audio.source().is_some() {
            let text = if self.window_size.0 >= 1400. {
                format!("{} · {}",self.audio_badge(),self.tr(crate::msg::shared::STOP_INPUT_CONTROLS))
            } else {self.tr(crate::msg::desk::STOP_CONSOLE).to_owned()};
            bar = bar.child(self.keycap("on-air-stop-audio",text,false)
                .child(self.audio_pulse_indicator())
                .px(px(if compact { 6. } else { 10. }))
                .h(hit_height).flex_shrink_0().text_color(to_gpui_rgb(p.arena_teal_bright()))
                .on_click(cx.listener(|this,_,_,cx| { this.stop_audio_input(); cx.notify(); })));
        }
        bar = bar.child(self.render_domo_badge(true, compact, cx)).child(title_spacer());
        bar = bar.child(
            self.keycap(
                "live-freeze",
                if compact { self.tr(crate::msg::shared::FREEZE) } else { self.tr(crate::msg::desk::FREEZE_FRAME) },
                arena.freeze_hold,
            )
            .h(hit_height)
            .px(px(16.))
            .text_size(px(14.))
            .rounded(px(8.))
            .stage_control(press::Hit::Freeze, cx, move |this, ev, window, cx| {
                this.click_cover(press, MidiTarget::Freeze, ev, window, cx);
            }),
        );
        bar = bar.child(
            self.keycap("live-blackout", self.tr(crate::msg::shared::BLACKOUT), arena.blackout)
                .h(hit_height)
                .px(px(18.))
                .text_size(px(14.))
                .rounded(px(8.))
                .when(arena.blackout, |button| {
                    button
                        .bg(to_gpui_rgb(p.arena_red()))
                        .text_color(to_gpui_rgb(p.destructive_foreground))
                })
                .stage_control(press::Hit::Black, cx, move |this, ev, window, cx| {
                    this.click_cover(press, MidiTarget::Blackout, ev, window, cx);
                }),
        );
        // Reserve both cells in both states. Neither the timer expiring nor
        // the operator releasing their first hold may move Cut, Blackout or
        // Freeze under the second press. The right-hand hold never moves.
        let armed = self.on_air_hold.armed();
        let stay_width = px(if compact { 58. } else { 104. });
        let caption = match (armed, compact) {
            (false, _) => self.tr(crate::msg::desk::BACK_STUDIO),
            (true, true) => self.tr(crate::msg::desk::EXIT),
            (true, false) => self.tr(crate::msg::desk::CONFIRM_EXIT),
        };
        let side = h_flex().w(stay_width).h(hit_height).items_center().justify_center().flex_shrink_0();
        let side = if armed {
            side.child(
                self.keycap("live-exit-cancel",
                    if compact { self.tr(crate::msg::desk::STAY) } else { self.tr(crate::msg::desk::STAY_AIR) },
                    false)
                    .h(hit_height).w(stay_width).px_0().rounded(px(8.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_safety_gesture();
                        cx.notify();
                    })),
            )
        } else {
            if self.dmx.manual() {
                side.child(icon_svg("icons/lock.svg", px(16.), p.arena_muted()))
            } else {
                // Reuse the existing lock badge cell. Never displace an
                // emergency button or borrow the pending exit confirmation.
                side.child(self.dmx_takeover(false, cx).w(stay_width).h(hit_height))
            }
        };
        bar.child(
            self.cut_button("live-emergency-cut", self.tr(crate::msg::desk::EMERGENCY_CUT), cx)
                .h(hit_height)
                .px(px(15.))
                .rounded(px(8.)),
        )
        .child(side)
        .child(
            self.hold_button(
                self.keycap(
                    if armed { "live-exit-confirm" } else { "live-exit" },
                    self.hold_caption(caption),
                    armed,
                )
                .h(hit_height)
                .w(px(if !compact { 208. } else if self.prefs.english { 180. } else { 156. }))
                .px(px(6.))
                .rounded(px(8.)),
                cx,
            ),
        )
    }

    pub(super) fn render_drawer(
        &self,
        kind: Drawer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let (title, code, width, content) = match kind {
            Drawer::Deck => return self.render_deck_editor(cx),
            Drawer::AutoShow => return self.render_auto_editor(cx),
            Drawer::About => return self.render_about(cx),
            Drawer::Welcome => return self.render_welcome(cx),
            Drawer::Resolume if self.welcome.importing() => return self.render_welcome_import(cx),
            Drawer::Preferences => return self.render_settings(cx),
            Drawer::Network if self.settings_tool => return self.render_settings(cx),
            Drawer::Beginner => return self.render_beginner_guide(cx),
            Drawer::Layout => (
                self.tr(crate::msg::shared::WORKSPACE_LAYOUT),
                "F6",
                534.,
                self.render_layout_options(cx),
            ),
            Drawer::Community => (
                self.tr(crate::msg::desk::LOOKS_PLUGINS),
                "F7",
                880.,
                self.render_exchange(cx),
            ),
            Drawer::Shows => (
                self.tr(crate::msg::desk::SHOW_FILES_CONSOLE),
                "F11",
                745.,
                self.render_show_library(cx),
            ),
            Drawer::Resolume => (
                self.tr(crate::msg::shared::IMPORT_RESOLUME_CONSOLE),
                "F9",
                790.,
                self.render_resolume_import(cx),
            ),
            Drawer::Conversion => (
                self.tr(crate::msg::desk::MEDIA_CONVERSION),
                "F10",
                820.,
                self.render_conversions(cx),
            ),
            Drawer::Network => (
                self.tr(crate::msg::shared::AUDIO_INPUTS_NETWORK),
                "F8",
                routing::NETWORK_DRAWER_WIDTH,
                self.render_routes(cx),
            ),
        };
        let width = if kind == Drawer::Community {
            (self.window_size.0 - 36.).clamp(880., 1120.)
        } else {
            width
        };
        h_flex()
            .id("desk-drawer")
            .absolute()
            .inset_0()
            .occlude()
            .bg(to_gpui_hsla_alpha(Color::hex(0x060809), 0.58))
            .child(
                div().id("dismiss-drawer").h_full().flex_1().on_click(
                    cx.listener(|this, _, window, cx| this.show_drawer(None, window, cx)),
                ),
            )
            .child(
                v_flex()
                    .h_full()
                    .w(px(width))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .border_l_1()
                    .border_color(to_gpui_rgb(p.arena_control_hover()))
                    .child(
                        h_flex()
                            .h(px(59.))
                            .w_full()
                            .px(px(20.))
                            .gap(px(10.))
                            .items_center()
                            .bg(to_gpui_rgb(p.arena_menu_bar()))
                            .border_b_1()
                            .border_color(to_gpui_rgb(p.arena_seam()))
                            .relative()
                            .child(title_backdrop())
                            .children(self.pane_mark(None))
                            .when(self.settings_tool, |bar| {
                                bar.child(
                                    self.keycap("tool-back", self.tr(crate::msg::desk::SETTINGS_ESC), false)
                                        .occlude()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.leave_tool(window, cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(title),
                            )
                            .child(self.body_text(code).font_family(crate::theme::mono_family()))
                            .child(div().flex_1())
                            .child(
                                self.keycap("close-tool", if self.settings_tool {
                                    self.tr(crate::msg::shared::CLOSE)
                                } else {
                                    self.tr(crate::msg::shared::CLOSE_ESC)
                                }, false)
                                    .occlude()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_drawer(None, window, cx)
                                    })),
                            ),
                    )
                    .when(kind == Drawer::Network, |col| col.child(self.route_sections(cx)))
                    .child(
                        div()
                            .id(SharedString::from(if kind == Drawer::Network {
                                format!("f8-scroll-{:?}", self.network_panel.section)
                            } else {
                                format!("tool-scroll-{code}")
                            }))
                            .min_h_0()
                            .flex_1()
                            .w_full()
                            .overflow_y_scrollbar()
                            .child(content),
                    ),
            )
    }

    fn render_layout_options(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let layout = self.prefs.arrangement();
        let mut rows = v_flex()
            .w_full()
            .p(px(22.))
            .gap(px(13.))
            .text_size(crate::theme::ui_px(13.))
            .child(self.heading(self.tr(crate::msg::desk::WORKSPACE_PRESETS)))
            .child(self.layout_switches(cx))
            .child(self.body_text(self.tr(crate::msg::desk::F2F5_SWITCH_INTERFACE_WHILE_SHOW_CONTINUES)))
            .when(self.prefs.desk_kind() == Layout::Beginner, |rows| {
                rows.child(self.body_text(self.tr(crate::msg::desk::USE_MIDDLE_TABS_SWITCH_BETWEEN_CLIPS)))
            })
            .when(self.prefs.desk_kind() == Layout::Studio, |rows| {
                rows.child(
                    self.keycap("layout-separate", self.tr(crate::msg::desk::COMBINE_CLIP_LAYER_NARROW_SCREENS), !self.prefs.split_narrow)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prefs.split_narrow = !this.prefs.split_narrow;
                            this.persist_preferences();
                            cx.notify();
                        })),
                )
            })
            .child(self.heading(self.tr(crate::msg::desk::LOWER_PANELS)));
        for (i, panel) in layout.order.into_iter().enumerate() {
            let label = match panel {
                Panel::Monitors => self.tr(crate::msg::desk::PROGRAM_PREVIEW),
                Panel::Mixer => self.tr(crate::msg::desk::LAYER_COMPOSITION),
                Panel::Clip => self.tr(crate::msg::desk::CLIP_INSPECTOR),
                Panel::Browser => self.tr(crate::msg::desk::MEDIA_OUTPUTS),
            };
            let visible = layout.visible[panel as usize];
            let mut row = h_flex()
                .w_full()
                .h(px(34.))
                .gap(px(6.))
                .items_center()
                .child(
                    self.body_text(format!("0{}", i + 1))
                        .font_family(crate::theme::mono_family()),
                )
                .child(div().flex_1().child(label))
                .child(
                    self.keycap(
                        format!("show-pane-{i}"),
                        if visible {
                            self.tr(crate::msg::desk::SHOWN)
                        } else {
                            self.tr(crate::msg::desk::HIDDEN)
                        },
                        visible,
                    )
                    .w(px(72.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut a = this.prefs.arrangement();
                        if a.toggle(panel) {
                            this.customize(|v| *v = a);
                        } else {
                            this.flash(
                                this.tr(crate::msg::desk::KEEP_AT_LEAST_ONE_PANEL_VISIBLE),
                            );
                        }
                        cx.notify();
                    })),
                );
            for (dir, icon) in [
                (-1, "icons/chevron-left.svg"),
                (1, "icons/chevron-right.svg"),
            ] {
                let to = i as i32 + dir;
                let enabled = (0..4).contains(&to);
                row = row.child(
                    self.keycap(format!("pane-move-{i}-{dir}"), "", false)
                        .w(px(32.))
                        .child(icon_svg(icon, px(13.), p.arena_text()))
                        .when(!enabled, |v| v.opacity(0.3).cursor_default())
                        .when(enabled, |v| {
                            v.on_click(cx.listener(move |this, _, _, cx| {
                                this.customize(|a| a.order.swap(i, to as usize));
                                cx.notify();
                            }))
                        }),
                );
            }
            rows = rows.child(row);
        }
        let mut heights = h_flex().gap(px(6.));
        for (density, label) in Density::ALL.into_iter().zip([
            self.tr(crate::msg::shared::COMPACT),
            self.tr(crate::msg::shared::STANDARD),
            self.tr(crate::msg::desk::LARGE),
        ]) {
            heights = heights.child(
                self.keycap(
                    format!("density-{density:?}"),
                    label,
                    layout.density == density,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.customize(|a| a.density = density);
                    cx.notify();
                })),
            );
        }
        rows.child(self.body_text(self.tr(crate::msg::desk::USE_ARROWS_REORDER_DRAG_DIVIDERS_DESK)))
            .child(self.heading(self.tr(crate::msg::desk::MATRIX_HEIGHT)))
            .child(heights.child(div().flex_1()).child(self.keycap("layout-booth",self.strip_title(),layout.booth)
                .on_click(cx.listener(|this, _, _, cx| { this.customize(|a| a.booth = !a.booth); cx.notify(); }))))
            .child(self.keycap("layout-reset",self.tr(crate::msg::desk::RESET_CUSTOM_LAYOUT),false)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prefs.reset_desk();
                    this.layout(Layout::Custom);
                    cx.notify();
                })))
            .when_some(self.prefs_warning.clone(), |this, warning| this.child(self.body_text(warning)))
    }
}
