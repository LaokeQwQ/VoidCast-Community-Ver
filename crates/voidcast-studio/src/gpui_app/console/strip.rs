//! The menu row owns project and layout actions. The performance row
//! keeps a drag target and never folds the safety keys into a popup.
use super::*;
use gpui_component::menu::PopupMenu;

pub(super) const ICON: f32 = 30.;
const DRAG: f32 = 64.;
// Both 8px frame and toolbar insets, mode inset, 11 icons, two separators,
// 44px assistant, and all gaps including the meter and diagnostics chip.
const CORE: f32 = 34. + 8. + 11. * ICON + 2. + 44. + 58.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Strip {
    pub(super) modes: f32,
    pub(super) tools: f32,
    pub(super) auto: f32,
    pub(super) community: bool,
    pub(super) covers: f32,
    pub(super) brand: bool,
    pub(super) progress: bool,
    pub(super) wide: bool,
}

fn meter_width(width: f32, meter: bool) -> f32 {
    // Match the VRAM threshold and expanded spacing in hardware_strip.
    if !meter {
        0.
    } else if width < 1160. {
        300.
    } else if width < 1480. {
        364.
    } else {
        420.
    }
}

impl Strip {
    pub(super) fn at(width: f32, english: bool, meter: bool, diagnostics: bool) -> Self {
        let width = if width.is_finite() { width } else { 0. };
        let mut room =
            width - CORE - DRAG - meter_width(width, meter) - if diagnostics { 120. } else { 0. };
        // Use the widest state of each group. A pad mode switch, blackout
        // or a changed meter sample must never move a safety target.
        let mut fit = |cost: f32| {
            if room < cost {
                return false;
            }
            room -= cost;
            true
        };
        // The second tool slot belongs to AutoShow. Pack Community only
        // when it leaves the drag target intact. It stays on the project
        // menu and F7 regardless of how much room the meters take up.
        let community = fit(ICON + 2.);
        let auto = if fit(96. - ICON) { 96. } else { ICON };
        let modes = if fit(3. * (80. - ICON)) { 80. } else { ICON };
        let cover = if english { 84. } else { 64. };
        let covers = if fit(2. * (cover - ICON)) {
            cover
        } else {
            ICON
        };
        let tool = if english { 100. } else { 64. };
        let tools = if fit(2. * (tool - ICON)) { tool } else { ICON };
        let brand = fit(116.);
        let progress = fit(150.);
        let wide = brand && fit(68.);
        Self {
            modes,
            tools,
            auto,
            community,
            covers,
            brand,
            progress,
            wide,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) enum ToolState {
    Idle,
    Selected,
    Live,
    Blackout,
    #[cfg(not(target_os = "macos"))]
    Close,
}

fn mode_hint(layout: Layout) -> (&'static str, &'static str) {
    match layout {
        Layout::Beginner => ("icons/help.svg", ""),
        Layout::Studio => ("icons/grid.svg", "F2"),
        Layout::Perform => ("icons/play.svg", "F3"),
        Layout::Browse => ("icons/film.svg", "F4"),
        Layout::Custom => ("icons/sliders.svg", "F5"),
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn title_tool(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let width = self.window_size.0;
        let narrow = width < 1120. && self.prefs.english;
        let pad = if narrow {
            3.
        } else if width < 1240. {
            5.
        } else {
            7.
        };
        flat_btn(
            id,
            label,
            p.arena_menu_bar(),
            p.arena_text(),
            p.arena_menu_bar(),
        )
        .h(px(26.))
        .px(px(pad))
        .py_0()
        .line_height(px(18.))
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM)
        .text_size(if narrow {
            px(11.5)
        } else {
            crate::theme::compact_px(12.)
        })
        .hover(move |style| style.bg(to_gpui_rgb(p.arena_control_hover())))
        .active(move |style| style.border_color(to_gpui_rgb(p.arena_teal_bright())))
    }

    pub(in crate::gpui_app) fn console_tool(
        &self,
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        tip: impl Into<SharedString>,
        width: f32,
        state: ToolState,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let (bg, fg, edge) = match state {
            ToolState::Selected => (p.arena_teal(), p.arena_active_clip_text(), p.arena_teal()),
            ToolState::Live => (p.arena_amber(), p.arena_active_clip_text(), p.arena_amber()),
            ToolState::Blackout => (p.arena_red(), p.destructive_foreground, p.arena_red()),
            _ => (p.arena_control(), p.arena_text(), p.arena_seam()),
        };
        let tip = tip.into();
        h_flex()
            .id(id)
            .flex_shrink_0()
            .w(px(width))
            .h(px(28.))
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(px(6.))
            .border_1()
            .border_color(to_gpui_rgb(edge))
            .bg(to_gpui_rgb(bg))
            .text_color(to_gpui_rgb(fg))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(crate::theme::compact_px(11.5))
            .line_height(px(16.))
            .cursor_pointer()
            .child(icon_svg(icon, px(16.), fg))
            .when(width > ICON && !label.is_empty(), |button| {
                button.child(div().min_w_0().truncate().child(label))
            })
            .hover(move |button| match state {
                ToolState::Idle => button
                    .bg(to_gpui_rgb(p.arena_control_hover()))
                    .border_color(to_gpui_rgb(p.arena_teal_bright())),
                #[cfg(not(target_os = "macos"))]
                ToolState::Close => button
                    .bg(to_gpui_hsla_alpha(p.arena_red(), 0.22))
                    .border_color(to_gpui_rgb(p.arena_red_text())),
                _ => button.border_color(to_gpui_rgb(fg)),
            })
            .active(move |button| button.border_color(to_gpui_rgb(fg)))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
    }

    pub(in crate::gpui_app) fn title_file_tools(&self, cx: &mut Context<Self>) -> Div {
        let hint = self.tr(crate::msg::desk::OPEN_SAVE_PROJECT_F11_RIGHT_CLICK);
        let project = self
            .title_tool("tool-4", self.tr(crate::msg::shared::PROJECT))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint).build(w, cx));
        let import = self.title_tool("tool-5", self.tr(crate::msg::shared::IMPORT));
        h_flex()
            .flex_none()
            .items_center()
            .gap(px(1.))
            .child(
                self.project_tools(project, cx)
                    .on_click(cx.listener(|this, _, w, cx| {
                        if this.context_editable() {
                            this.show_drawer(Some(Drawer::Shows), w, cx);
                        }
                    })),
            )
            .child(self.import_tools(import, cx))
    }

    pub(in crate::gpui_app) fn title_layout(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;
        let owner = cx.weak_entity();
        let build = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            let Some(view) = owner.upgrade() else {
                return menu;
            };
            let desk = view.read(cx);
            let mut menu = context_ui::panel(menu, p, desk.tr(crate::msg::desk::LAYOUT), "");
            for mode in Layout::ALL {
                let (icon, key) = mode_hint(mode);
                let owner = owner.clone();
                menu = menu.item(
                    context_ui::action(p, icon, desk.layout_label(mode), key)
                        .checked(desk.prefs.layout == mode)
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if this.context_editable() {
                                    this.layout(mode);
                                    this.focus_handle.focus(window);
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            let owner = owner.clone();
            menu.separator().item(
                context_ui::action(
                    p,
                    "icons/sliders.svg",
                    desk.tr(crate::msg::desk::EDIT_LAYOUT),
                    "F6",
                )
                .on_click(move |_, w, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        if this.context_editable() {
                            this.show_drawer(Some(Drawer::Layout), w, cx);
                        }
                    });
                }),
            )
        };
        let label = self.layout_label(self.prefs.layout);
        self.title_tool("console-current-layout", self.tr(crate::msg::desk::LAYOUT))
            .relative()
            .children(self.layout_mark())
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(label).build(w, cx))
            .studio_choice(cx, build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_console_keeps_the_meter_and_minimizes_chrome_first() {
        for en in [false, true] {
            for width in [960., f32::NAN, 0.] {
                let s = Strip::at(width, en, true, true);
                assert_eq!([s.modes, s.covers, s.tools], [ICON; 3]);
                assert!(!s.brand && !s.progress && !s.wide);
                assert!(!s.community);
                assert_eq!(s.auto, ICON);
            }
            assert!(Strip::at(1920., en, true, true).wide);
            assert_eq!(Strip::at(960., en, false, false).auto, 96.);
            assert!(Strip::at(960., en, false, false).community);
            for meter in [false, true] {
                for trace in [false, true] {
                    for width in 960..=2100 {
                        let width = width as f32;
                        let s = Strip::at(width, en, meter, trace);
                        let used = CORE
                            + meter_width(width, meter)
                            + if trace { 120. } else { 0. }
                            + if s.community { ICON + 2. } else { 0. }
                            + s.auto - ICON
                            + 3. * (s.modes - ICON)
                            + 2. * (s.tools + s.covers - 2. * ICON)
                            + if s.brand { 116. } else { 0. }
                            + if s.wide { 68. } else { 0. }
                            + if s.progress { 150. } else { 0. };
                        assert!(width - used >= DRAG, "{width} {s:?}");
                    }
                }
            }
        }
    }
}
