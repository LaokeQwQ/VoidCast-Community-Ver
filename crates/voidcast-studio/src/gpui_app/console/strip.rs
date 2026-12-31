//! The menu row owns project and layout actions. The performance row
//! keeps a drag target and never folds the safety keys into a popup.
use super::*;
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Strip {
    pub(super) tight: bool,
    pub(super) compact: bool,
    pub(super) wide: bool,
    pub(super) abbreviated: bool,
    pub(super) icon_tools: bool,
}

impl Strip {
    pub(super) fn at(width: f32, english: bool, meter: bool) -> Self {
        let width = if width.is_finite() { width } else { 0. };
        // Reserve room for the larger English captions and a GPU with
        // temperature + dedicated VRAM, even while the first sample loads.
        let available = width - if meter { 322. } else { 0. } - if english { 100. } else { 0. };
        Self {
            abbreviated: available < 746.,
            icon_tools: available < 876.,
            tight: available < 1060.,
            compact: available < 1210.,
            wide: available >= 1390.,
        }
    }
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
    fn title_tool(&self, id: &'static str, label: &'static str) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        flat_btn(id, label, p.arena_menu_bar(), p.arena_text(), p.arena_menu_bar())
            .h(px(24.)).px(px(if self.window_size.0 < 1240. { 5. } else { 8. }))
            .whitespace_nowrap()
            .text_size(crate::theme::compact_px(12.))
            .hover(move |style| style.bg(to_gpui_rgb(p.arena_control_hover())))
            .active(move |style| style.border_color(to_gpui_rgb(p.arena_teal_bright())))
    }

    pub(in crate::gpui_app) fn title_file_tools(&self, cx: &mut Context<Self>) -> Div {
        let hint = self.tr(crate::msg::desk::OPEN_SAVE_PROJECT_F11_RIGHT_CLICK);
        let project = self.title_tool("tool-4", self.tr(crate::msg::shared::PROJECT))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint).build(w, cx));
        let import = self.title_tool("tool-5", self.tr(crate::msg::shared::IMPORT));
        h_flex().flex_none().items_center().gap(px(1.))
            .child(self.project_tools(project, cx).on_click(cx.listener(|this, _, w, cx| {
                if this.context_editable() {
                    this.show_drawer(Some(Drawer::Shows), w, cx);
                }
            })))
            .child(self.import_tools(import, cx))
    }

    pub(in crate::gpui_app) fn title_layout(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;
        let owner = cx.weak_entity();
        let build = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            let Some(view) = owner.upgrade() else { return menu };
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
                context_ui::action(p, "icons/sliders.svg", desk.tr(crate::msg::desk::EDIT_LAYOUT), "F6")
                    .on_click(move |_, w, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if this.context_editable() {
                                this.show_drawer(Some(Drawer::Layout), w, cx);
                            }
                        });
                    }))
        };
        let label = self.layout_label(self.prefs.layout);
        self.title_tool("console-current-layout",self.tr(crate::msg::desk::LAYOUT))
            .relative().children(self.layout_mark()).gap(px(3.))
            .child(icon_svg("icons/chevron-down.svg", px(11.), p.arena_muted()))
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
            for w in [960., f32::NAN, 0.] {
                let s = Strip::at(w, en, true);
                assert!(s.abbreviated && s.icon_tools && s.tight && s.compact && !s.wide);
            }
            assert!(Strip::at(1920., en, true).wide);
            for w in 960..2000 {
                let normal = Strip::at(w as f32, en, false);
                let measured = Strip::at(w as f32, en, true);
                assert!(!normal.tight || measured.tight);
                assert!(!measured.abbreviated || measured.icon_tools);
                assert!(!measured.icon_tools || measured.tight);
            }
        }
    }
}
