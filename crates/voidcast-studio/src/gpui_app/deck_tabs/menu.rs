use super::*;

#[derive(Clone, Copy)]
enum Action {
    Visit,
    Edit,
    SetColor(Option<u8>),
    Restore,
}

impl Page {
    fn item(
        &self,
        view: &Entity<VoidCastStudioView>,
        item: PopupMenuItem,
        action: Action,
    ) -> PopupMenuItem {
        let owner = view.downgrade();
        let page = self.clone();
        item.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |desk, cx| {
                if !window.is_window_active() || !page.current(&desk.workspace) {
                    return;
                }
                if matches!(action, Action::Visit) {
                    desk.navigate_page(page.index, window, cx);
                    return;
                }
                if !desk.deck_edit_allowed(false) || !desk.show_action_allowed(false, cx) {
                    return;
                }
                desk.focus_handle.focus(window);
                match action {
                    Action::Visit => {}
                    Action::Edit => desk.open_deck_editor(page.clone(), window, cx),
                    Action::Restore => {
                        page.update(&mut desk.workspace, None, None);
                    }
                    Action::SetColor(color) => {
                        page.update(&mut desk.workspace, page.custom.as_deref(), color);
                    }
                }
                cx.notify();
            });
        })
    }
}

impl VoidCastStudioView {
    // Shared controls for the top Deck menu and a right-clicked, possibly
    // inactive tab. Editing an inactive deck must not switch the viewport.
    fn manage_page(
        mut menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<Self>,
        page: Page,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let p = desk.theme.palette;
        let edit = desk.deck_edit_allowed(false);
        let en = desk.locale == Locale::EnUs;
        let index = page.index;
        let title = desk.tr(crate::msg::desk::NAME_COLOR);
        let colors = desk.tr(crate::msg::desk::TAB_COLOR);
        let reset = desk.tr(crate::msg::desk::RESTORE_NAME_COLOR);
        let plain = desk.tr(crate::msg::shared::DEFAULT);
        let create = desk.tr(crate::msg::desk::NEW_EMPTY_DECK);
        let request = Append::at(&desk.workspace).filter(|_| edit);
        let can_open = edit && !desk.workspace.arena.drum.manual_active();
        let hint = if page.count == MAX_DECKS {
            desk.tr(crate::msg::shared::FULL).to_string()
        } else {
            format!("{}/{}", page.count, MAX_DECKS)
        };
        let details =
            context_ui::action(p, "icons/sliders.svg", title, desk.deck_page_label(index));
        menu = menu.item(if can_open {
            page.item(view, details, Action::Edit)
        } else {
            details.disabled(true)
        });
        if edit {
            let owner = view.downgrade();
            let clicked = page.clone();
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/image.svg")),
                colors,
                window,
                cx,
                move |sub, _, _| {
                    let Some(owner) = owner.upgrade() else {
                        return sub;
                    };
                    let mut sub = sub.min_w(px(152.)).check_side(gpui_component::Side::Right);
                    let default = PopupMenuItem::new(plain).checked(clicked.color.is_none());
                    sub = sub
                        .item(clicked.item(&owner, default, Action::SetColor(None)))
                        .separator();
                    for (i, (zh, english)) in SWATCHES.iter().copied().enumerate() {
                        let value = Some(i as u8);
                        let item = PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .flex_1()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .size(px(12.))
                                        .rounded(px(4.))
                                        .bg(to_gpui_rgb(Color::hex(TRACK_COLOR_PALETTE[i]))),
                                )
                                .child(if en { english } else { zh })
                        })
                        .checked(clicked.color == value);
                        sub = sub.item(clicked.item(&owner, item, Action::SetColor(value)));
                    }
                    sub
                },
            );
            if page.custom.is_some() || page.color.is_some() {
                let item = context_ui::action(p, "icons/refresh.svg", reset, "");
                menu = menu.item(page.item(view, item, Action::Restore));
            }
        }
        let add = context_ui::action(p, "icons/plus.svg", create, hint);
        let owner = view.downgrade();
        menu.separator().item(if let Some(request) = request {
            add.on_click(move |_, w, cx| {
                if !w.is_window_active() {
                    return;
                }
                let _ = owner.update(cx, |desk, cx| desk.append_page(request, w, cx));
            })
        } else {
            add.disabled(true)
        })
    }

    pub(super) fn deck_context(
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<Self>,
        index: usize,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let Some(page) = Page::capture(&desk.workspace, index) else {
            return menu;
        };
        let p = desk.theme.palette;
        let summary = Tally::read(&desk.workspace, index);
        let label = layer_strip::pad_caption(&desk.deck_title(index), 166., 13.);
        let menu = context_ui::panel(menu, p, label, desk.deck_page_label(index));
        let active = index == page.active;
        let label = if active {
            desk.tr(crate::msg::desk::CURRENT_DECK)
        } else {
            desk.tr(crate::msg::desk::GO_DECK)
        };
        let used = format!(
            "{} / {}",
            summary.filled,
            STAGE_LAYERS.len() * usize::from(DECK_COLUMNS)
        );
        let visit = context_ui::action(p, "icons/grid.svg", label, used).checked(active);
        let mut menu = menu.item(page.item(view, visit, Action::Visit));
        if summary.missing > 0 {
            menu = menu.item(
                context_ui::action(
                    p,
                    "icons/link.svg",
                    desk.tr(crate::msg::shared::OFFLINE_CLIPS),
                    summary.missing.to_string(),
                )
                .disabled(true),
            );
        }
        Self::manage_page(menu.separator(), window, cx, view, page)
    }

    pub(in crate::gpui_app) fn deck_actions(
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<Self>,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let ws = &desk.workspace;
        let p = desk.theme.palette;
        let Some(selected) = Page::capture(ws, ws.arena.active_deck) else {
            return menu;
        };
        let mut menu = menu.min_w(px(252.));
        for index in 0..selected.count.min(MAX_DECKS) {
            let Some(page) = Page::capture(ws, index) else {
                continue;
            };
            let title = desk.deck_title(index);
            let name = layer_strip::pad_caption(&title, 178., 13.);
            let tally = Tally::read(ws, index);
            let tone = tab_tint(page.color, desk.theme);
            let item = PopupMenuItem::element(move |_, _| {
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(TAB_MARKER))
                            .h(px(15.))
                            .rounded(px(TAB_MARKER / 2.))
                            .bg(to_gpui_rgb(tone)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(11.))
                            .text_color(to_gpui_rgb(if tally.missing > 0 {
                                p.arena_amber_text()
                            } else {
                                p.arena_muted()
                            }))
                            .child(format!("{:02}", index + 1)),
                    )
            })
            .checked(selected.index == index);
            menu = menu.item(page.item(view, item, Action::Visit));
        }
        Self::manage_page(menu.separator(), window, cx, view, selected)
    }
}
