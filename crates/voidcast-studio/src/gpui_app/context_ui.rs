//! Shared command surface. Rows remain PopupMenuItems so GPUI owns focus,
//! keyboard navigation, hit testing and dismissal (including submenus).
use super::*;
use gpui_component::{Icon, Side, menu::PopupMenu};

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Workspace,
    // Take timing and a read-only column review only. No edits when locked.
    Timing,
    Inspector,
}

impl Surface {
    fn available(self, desk: &VoidCastStudioView) -> bool {
        match self {
            Self::Workspace => desk.context_editable(),
            Self::Timing => desk.launch_allowed(),
            Self::Inspector => desk.inspector_editable(),
        }
    }
}

pub(super) struct Open {
    menu: Entity<PopupMenu>,
    surface: Surface,
    in_properties: bool,
    return_to: gpui::FocusHandle,
    position: gpui::Point<gpui::Pixels>,
    project: u64,
    deck: u16,
    _dismiss: gpui::Subscription,
    _escape: gpui::Subscription,
}

// GPUI component's generic context wrapper uses element bounds, including
// the occluded portion of a scrolled row. Register on the actual hitbox
// instead, and keep exactly one popup per operator window.
pub(super) trait StudioMenuExt: gpui::InteractiveElement + Sized {
    fn studio_menu(
        self,
        cx: &Context<VoidCastStudioView>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.studio_menu_for(Surface::Workspace, cx, build)
    }

    fn studio_inspector_menu(
        self,
        cx: &Context<VoidCastStudioView>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.studio_menu_for(Surface::Inspector, cx, build)
    }


    /// A button whose only action is to open this menu. Both mouse buttons
    /// must use the same modal hit shield and Escape/focus handling.
    fn studio_choice(
        self,
        cx: &Context<VoidCastStudioView>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static,
    ) -> Self {
        self.studio_menu(cx, build.clone()).studio_menu_button(
            gpui::MouseButton::Left,
            Surface::Workspace,
            cx,
            build,
        )
    }

    fn studio_menu_for(
        self,
        surface: Surface,
        cx: &Context<VoidCastStudioView>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        self.studio_menu_button(gpui::MouseButton::Right, surface, cx, build)
    }

    fn studio_menu_button(
        self,
        button: gpui::MouseButton,
        surface: Surface,
        cx: &Context<VoidCastStudioView>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        let owner = cx.weak_entity();
        self.on_mouse_down(button, move |ev, window, cx| {
            let Some(desk) = owner.upgrade() else {
                return;
            };
            if !window.is_window_active() || !surface.available(desk.read(cx)) {
                return;
            }
            cx.stop_propagation();
            window.prevent_default();
            // Right-clicking the queued TAKE must cancel at pointer down.
            // A menu can keep focus past the beat: stop other queued takes
            // before building it rather than firing behind that surface.
            if desk.read(cx).launch.pending() {
                desk.update(cx, |v, cx| {
                    v.launch.clear();
                    v.flash(v.tr(crate::msg::context_ui::QUEUED_TAKE_CANCELLED));
                    cx.notify();
                });
                if matches!(surface, Surface::Timing) {
                    return;
                }
            }
            let return_to = match surface {
                Surface::Workspace | Surface::Timing => desk.read(cx).focus_handle.clone(),
                Surface::Inspector => window
                    .focused(cx)
                    .unwrap_or_else(|| desk.read(cx).focus_handle.clone()),
            };
            let menu = PopupMenu::build(window, cx, &build);
            if menu.read(cx).is_empty() {
                return;
            }
            let position = ev.position;
            let view = owner.clone();
            let dismiss =
                window.subscribe(&menu, cx, move |id, _: &gpui::DismissEvent, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(open) = this.command_surface.take_if(|m| m.menu == id) {
                            if id.focus_handle(cx).contains_focused(window, cx) {
                                if open.surface.available(this) {
                                    open.return_to.focus(window);
                                } else {
                                    this.focus_handle.focus(window);
                                }
                            }
                            cx.notify();
                        }
                    });
                });
            // PopupMenu::dismiss refuses to close a parent while its submenu
            // is hovered. Capture plain Escape before either level consumes
            // it; modified stop/blackout shortcuts still reach the console.
            let handle = window.window_handle();
            let back = owner.clone();
            let expected = menu.downgrade();
            let escape = cx.intercept_keystrokes(move |event, window, cx| {
                let key = &event.keystroke;
                if handle != window.window_handle()
                    || key.key != "escape"
                    || key.modifiers.shift
                    || key.modifiers.control
                    || key.modifiers.platform
                    || key.modifiers.alt
                {
                    return;
                }
                // Stopping the key binding still delivers a raw key-down to
                // the workspace. Leave the menu in place for that capture,
                // otherwise the same Escape also closes Chat or cancels a
                // reply. A detached submenu can sit outside the root; close
                // only this menu after dispatch if capture didn't run.
                cx.stop_propagation();
                let back = back.clone();
                let expected = expected.clone();
                window.defer(cx, move |window, cx| {
                    let Some(menu) = expected.upgrade() else {
                        return;
                    };
                    let _ = back.update(cx, |this, cx| {
                        if this
                            .command_surface
                            .as_ref()
                            .is_some_and(|m| m.menu == menu)
                        {
                            this.close_command_surface(window);
                            cx.notify();
                        }
                    });
                });
            });
            menu.focus_handle(cx).focus(window);
            desk.update(cx, |this, cx| {
                this.command_surface = Some(Open {
                    menu,
                    surface,
                    in_properties: this.pad_properties.is_some(),
                    return_to,
                    position,
                    project: this.workspace.arena.project_generation,
                    deck: this.workspace.deck_start(),
                    _dismiss: dismiss,
                    _escape: escape,
                });
                cx.notify();
            });
        })
    }
}

impl<E: gpui::InteractiveElement> StudioMenuExt for E {}

pub(super) fn icon(path: &'static str) -> Icon {
    Icon::empty().path(path)
}

// PopupMenu already supplies the icon slot, the leading gap, text_sm and
// the 26px minimum row height for both ElementItem and Submenu. Only lay
// out the two columns after the icon, using the native submenu's gap.
fn menu_columns() -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .items_center()
        .justify_between()
}

pub(super) fn panel(
    menu: PopupMenu,
    p: StudioPalette,
    title: impl Into<SharedString>,
    badge: impl Into<SharedString>,
) -> PopupMenu {
    let title = title.into();
    let badge = badge.into();
    // Let GPUI reserve space for a child menu when picking its anchor.
    // Setting max_w to the width of just the parent opens it past the edge.
    menu.min_w(px(238.))
        .check_side(Side::Right)
        .item(
            PopupMenuItem::element(move |_, _| {
                menu_columns()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::ui_px(12.))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(layer_strip::pad_caption(
                                title.as_ref(),
                                if badge.is_empty() { 190. } else { 134. },
                                12.5,
                            )),
                    )
                    .when(!badge.is_empty(), |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .rounded(px(4.))
                                .px(px(6.))
                                .line_height(px(20.))
                                .bg(to_gpui_rgb(p.arena_well()))
                                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                .text_size(crate::theme::compact_px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(layer_strip::pad_caption(badge.as_ref(), 105., 11.5)),
                        )
                    })
            })
            .disabled(true),
        )
        .separator()
}

// The right column also carries addresses, memory slots (A–D), gain,
// and status text. Only known key legends get a keycap. This is visual:
// GPUI retains focus, arrow navigation and all pointer hit testing.
fn key_legend(hint: &str) -> bool {
    match hint {
        "" => false,
        "J" | "M" | "Shift J" | "Shift+J" => true,
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12" => {
            true
        }
        "Ctrl+C" | "Ctrl+V" | "Ctrl+D" | "Ctrl+I" | "⌘C" | "⌘V" | "⌘D" | "⌘I" => true,
        _ => {
            hint.len() == 1
                && crate::real_midi::DRUM_PADS
                    .iter()
                    .any(|pad| hint == pad.key)
        }
    }
}

// A caller can disable an item after constructing it. Resolve semantic
// colors inside the native menu row, after it has applied its text style.
#[derive(gpui::IntoElement)]
struct MenuCaption {
    label: SharedString,
    ink: Option<Color>,
}

impl gpui::RenderOnce for MenuCaption {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_component::ActiveTheme as _;

        let ink = self
            .ink
            .filter(|_| window.text_style().color == cx.theme().foreground);
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .when_some(ink, |caption, color| caption.text_color(to_gpui_rgb(color)))
            .child(self.label)
    }
}

fn row(
    p: StudioPalette,
    path: &'static str,
    label: SharedString,
    hint: SharedString,
    ink: Option<Color>,
) -> PopupMenuItem {
    let keycap = key_legend(hint.as_ref());
    let hint = if hint.as_ref() == "Shift J" {
        SharedString::from("Shift+J")
    } else {
        hint
    };
    PopupMenuItem::element(move |_, _| {
        menu_columns()
            .child(MenuCaption {
                label: label.clone(),
                ink,
            })
            .when(!hint.is_empty(), |r| {
                r.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .text_size(crate::theme::compact_px(11.5))
                        .whitespace_nowrap()
                        // Keep the native selected/disabled foreground for both
                        // value hints and key legends.
                        .when(!keycap, |hint| hint.opacity(0.84))
                        .when(keycap, |key| {
                            key.justify_center()
                                .min_w(px(24.))
                                .h(px(20.))
                                .px(px(5.))
                                .rounded(px(5.))
                                .bg(to_gpui_rgb(p.arena_well()))
                                .border_1()
                                .border_color(to_gpui_rgb(p.arena_seam()))
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .child(hint.clone()),
                )
            })
    })
    .icon(icon(path))
}

pub(super) fn action(
    p: StudioPalette,
    path: &'static str,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
) -> PopupMenuItem {
    row(p, path, label.into(), hint.into(), None)
}

// Immediate playback or input, distinct from Preview and destructive edits.
pub(super) fn trigger(
    p: StudioPalette,
    label: impl Into<SharedString>,
    status: impl Into<SharedString>,
) -> PopupMenuItem {
    row(
        p,
        "icons/play.svg",
        label.into(),
        status.into(),
        Some(p.arena_amber_text()),
    )
}

pub(super) fn danger(
    p: StudioPalette,
    path: &'static str,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
) -> PopupMenuItem {
    row(p, path, label.into(), hint.into(), Some(p.arena_red_text()))
}

// A disabled row may still become the hovered index in PopupMenu.
// Leave it with neither an action nor a click handler, including for Enter.
pub(super) fn unavailable(
    p: StudioPalette,
    label: impl Into<SharedString>,
    reason: impl Into<SharedString>,
) -> PopupMenuItem {
    row(p, "icons/lock.svg", label.into(), reason.into(), None).disabled(true)
}

impl VoidCastStudioView {
    pub(super) fn close_command_surface(&mut self, window: &mut Window) {
        if let Some(open) = self.command_surface.take() {
            if open.surface.available(self) {
                open.return_to.focus(window);
            } else {
                self.focus_handle.focus(window);
            }
        }
    }

    pub(super) fn command_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.command_surface.as_ref()?;
        if !open.surface.available(self)
            || open.in_properties != self.pad_properties.is_some()
            || !window.is_window_active()
            || open.project != self.workspace.arena.project_generation
            || open.deck != self.workspace.deck_start()
        {
            if open.menu.focus_handle(cx).contains_focused(window, cx) {
                self.focus_handle.focus(window);
            }
            self.command_surface = None;
            return None;
        }
        // Consume the outside press used to close the menu. In particular,
        // the picture under the pointer must not launch on that same press.
        Some(
            gpui::deferred(
                gpui::anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .occlude()
                        .w(window.viewport_size().width)
                        .h(window.viewport_size().height)
                        .child(
                            gpui::anchored()
                                .position(open.position)
                                .snap_to_window_with_margin(px(8.))
                                .child(open.menu.clone()),
                        ),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    // Check both at menu construction and again before applying an edit. The
    // caller must also revalidate its own slot, FX key or selected output.
    pub(super) fn context_editable(&self) -> bool {
        self.pad_properties.is_none() && self.inspector_editable()
    }

    pub(super) fn inspector_editable(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.midi_routing() == MidiRouting::Perform
            && self.drawer.is_none()
            && !self.show_splash
            && !self.workspace.arena.show_shortcuts
            && !self.pad_editor_open()
            && self.column_rename.is_none()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_keycaps_do_not_turn_values_or_phrase_slots_into_shortcuts() {
        for key in [
            "Ctrl+C", "⌘I", "Ctrl+D", "⌘V", "Q", "P", "F1", "F11", "J", "Shift J", "M",
        ] {
            assert!(key_legend(key), "{key}");
        }
        for text in [
            "", "A", "B", "C", "D", "F0", "F13", "L2 · 03", "128 BPM", "50%", "双击", "On air",
        ] {
            assert!(!key_legend(text), "{text}");
        }
    }

    #[test]
    fn menu_actions_keep_the_native_icon_check_and_disabled_slots() {
        let p = StudioPalette::DARK_STUDIO;
        for item in [
            action(p, "icons/grid.svg", "Grid", ""),
            action(p, "icons/copy.svg", "Copy", "Ctrl+C"),
            trigger(p, "Play", "A"),
            danger(p, "icons/stop.svg", "Stop", ""),
        ] {
            assert!(matches!(
                item.checked(true).disabled(true),
                PopupMenuItem::ElementItem {
                    icon: Some(_),
                    checked: true,
                    disabled: true,
                    handler: None,
                    action: None,
                    ..
                }
            ));
        }
    }

    #[test]
    fn unavailable_commands_have_no_pointer_or_keyboard_action() {
        for p in [StudioPalette::DARK_STUDIO, StudioPalette::WARM_LIGHT] {
            assert!(matches!(
                unavailable(p, "Paste", "Copy first"),
                PopupMenuItem::ElementItem {
                    disabled: true,
                    handler: None,
                    action: None,
                    ..
                }
            ));
        }
    }
}
