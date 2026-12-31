//! Global actions belong beside the menu, not beside the live controls.
use super::*;

// Keep both names, the drag island and the full preflight target at 960 px.
// Only the protocol labels can give way; their status lights remain visible.
pub(in crate::gpui_app) fn compact_title_lights(width: f32, feedback: bool) -> bool {
    !width.is_finite() || width < if feedback { 1460. } else { 1240. }
}

pub(super) fn feedback_room(width: f32, compact_lights: bool) -> f32 {
    let other_controls = if compact_lights { 803. } else { 1030. };
    // Reserve room for the English labels even while switching locale.
    // Never pre-truncate the second-press blackout warning.
    (width - other_controls - 132.).max(132.)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GlobalTool {
    Settings,
    About,
}

impl VoidCastStudioView {
    fn global_tools_available(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.drawer.is_none()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_splash
            && !self.workspace.arena.show_shortcuts
    }

    pub(in crate::gpui_app) fn render_global_tools(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let compact = self.window_size.0 < 1240.;
        let project = self.workspace.arena.project_generation;
        // Independent hit boxes: neither these buttons nor their parent may be
        // title regions. The feedback / drag spacer starts after this group.
        let mut row = h_flex().flex_none().items_center().gap(px(2.)).child(
            div()
                .w(px(1.))
                .h(px(13.))
                .mx(px(3.))
                .bg(to_gpui_rgb(p.arena_seam())),
        );
        let shortcut = if cfg!(target_os = "macos") {
            "⌘,"
        } else {
            "Ctrl+,"
        };
        for (tool, id, label, tip) in [
            (
                GlobalTool::Settings,
                "desk-settings",
                self.tr(crate::msg::shared::SETTINGS),
                shortcut,
            ),
            (
                GlobalTool::About,
                "desk-about",
                self.tr(crate::msg::desk::ABOUT),
                self.tr(crate::msg::desk::ABOUT_VOIDCAST),
            ),
        ] {
            let button = flat_btn(
                id,
                label,
                p.arena_menu_bar(),
                p.arena_text(),
                p.arena_menu_bar(),
            )
            .h(px(24.))
            .min_w(px(38.))
            .px(px(if compact { 5. } else { 8. }))
            .whitespace_nowrap()
            .text_size(crate::theme::compact_px(if compact { 11.5 } else { 12. }))
            .hover(move |style| style.bg(to_gpui_rgb(p.arena_control_hover())))
            .active(move |style| style.border_color(to_gpui_rgb(p.arena_teal_bright())))
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .checked_press(
                (tool, project),
                cx,
                |v, &(action, generation), window, cx| {
                    if !v.global_tools_available()
                        || generation != v.workspace.arena.project_generation
                    {
                        return;
                    }
                    match action {
                        GlobalTool::Settings => {
                            v.show_drawer(Some(Drawer::Preferences), window, cx)
                        }
                        GlobalTool::About => v.open_about_card(window, cx),
                    }
                },
            );
            row = row.child(button);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_caption_keeps_the_blackout_warning_in_both_languages() {
        for width in [960., 1024., 1152., 1280., 1366., 1440., 1920.] {
            let lights = compact_title_lights(width, true);
            let room = feedback_room(width, lights);
            for warning in ["2 秒内再按将切黑", "Again in 2 s: black"] {
                assert_eq!(layer_strip::pad_caption(warning, room, 12.5), warning);
            }
        }
        assert!(compact_title_lights(960., false));
        assert!(compact_title_lights(1366., true));
        assert!(!compact_title_lights(1366., false));
        assert!(!compact_title_lights(1920., true));
    }
}
