//! Project management and media placement are deliberately separate. Opening
//! a show is never the default action of the media menu.
use super::*;
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy)]
enum Pick {
    One,
    Files,
    Folder,
}

impl Pick {
    // Only resolve destinations on an explicit menu open. Reuse the same
    // placement rules as the picker, including the current deck and FX racks.
    fn target(self, ws: &StudioWorkspace, live: Option<u16>) -> Option<MediaDestination> {
        if ws.arena.take_active || crate::show_file::pending_fx(ws) {
            return None;
        }
        let layer = u16::try_from(ws.arena.selected_layer).ok()?;
        MediaDestination::new(ws, live, layer, !matches!(self, Self::One))
    }
}

fn layer_badge(ws: &StudioWorkspace, english: bool) -> String {
    let deck = ws.arena.active_deck + 1;
    let (page, layer) = if english {
        (crate::msg::shared::DECK.1, crate::msg::effects::LAYER.1)
    } else {
        (crate::msg::shared::DECK.0, crate::msg::effects::LAYER.0)
    };
    match track_index_for_layer(ws.arena.selected_layer) {
        Some(i) => format!("{page} {deck} · {layer} {}", i + 1),
        None => format!("{page} {deck}"),
    }
}

fn placement_hint(dest: &MediaDestination, english: bool) -> String {
    let col = dest.slots[0].0;
    let pad = col % DECK_COLUMNS + 1;
    if dest.batch {
        let count = dest.slots.len();
        return crate::msg::desk::FROM_FREE!(english, count = count, pad = pad);
    }
    let explicit = dest.selection.edit == Some((dest.layer, col));
    let label = match (english, explicit) {
        (true, true) => "Selected",
        (true, false) => "Free pad",
        (false, true) => "选中空位",
        (false, false) => "首个空位",
    };
    let mut hint = format!("{label} {pad:02}");
    if !dest.preset.is_empty() {
        let (zh, en) = crate::msg::shared::FX;
        hint.push_str(" + ");
        hint.push_str(if english { en } else { zh });
    }
    hint
}

impl VoidCastStudioView {
    // Left-click remains the one-step F11 action, including its coach pin.
    pub(super) fn project_tools(
        &self,
        button: gpui::Stateful<Div>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let owner = cx.weak_entity();
        button
            .relative()
            .children(self.guide_pin(Spot::Shows))
            .studio_menu(cx, move |menu: PopupMenu, _, cx| {
                let Some(view) = owner.upgrade() else {
                    return menu;
                };
                let desk = view.read(cx);
                let project = desk.workspace.arena.project_generation;
                let mut menu = context_ui::panel(menu, p, desk.tr(crate::msg::desk::SHOW_FILES), "")
                    .min_w(px(300.));
                let (save, copy) = if cfg!(target_os = "macos") {
                    ("⌘S", "⇧⌘S")
                } else {
                    ("Ctrl+S", "Ctrl+Shift+S")
                };
                for (kind, icon, label, chord) in [
                    (
                        None,
                        "icons/folder.svg",
                        desk.tr(crate::msg::desk::OPEN_MANAGE_SHOWS),
                        "F11",
                    ),
                    (
                        Some(false),
                        "icons/grid.svg",
                        desk.tr(crate::msg::shared::SAVE_SHOW),
                        save,
                    ),
                    (
                        Some(true),
                        "icons/copy.svg",
                        desk.tr(crate::msg::desk::SAVE_AS),
                        copy,
                    ),
                ] {
                    let owner = owner.clone();
                    menu = menu.item(context_ui::action(p, icon, label, chord).on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if !this.context_editable()
                                    || this.workspace.arena.project_generation != project
                                {
                                    return;
                                }
                                if let Some(copy) = kind {
                                    this.save_shortcut(copy, window, cx);
                                } else {
                                    this.show_drawer(Some(Drawer::Shows), window, cx);
                                }
                            });
                        },
                    ));
                }
                menu = menu.separator();
                for (drawer, icon, label, key) in [
                    (
                        Drawer::AutoShow,
                        "icons/arrange.svg",
                        desk.tr(crate::msg::desk::AUTO_STUDIO_MENU),
                        if cfg!(target_os = "macos") { "⇧⌘A" } else { "Ctrl+Shift+A" },
                    ),
                    (
                        Drawer::Community,
                        "icons/community.svg",
                        desk.tr(crate::msg::desk::COMMUNITY),
                        "F7",
                    ),
                ] {
                    let owner = owner.clone();
                    menu = menu.item(context_ui::action(p, icon, label, key).on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if this.context_editable()
                                    && this.workspace.arena.project_generation == project
                                {
                                    this.show_drawer(Some(drawer), window, cx);
                                }
                            });
                        },
                    ));
                }
                menu
            })
    }

    fn import_block(&self) -> Option<&'static str> {
        let ws = &self.workspace;
        let layer = ws.arena.selected_layer as u16;
        if self.selecting() {
            Some(self.tr(crate::msg::desk::EXIT_MULTI_SELECT_FIRST))
        } else if ws.arena.take_active {
            Some(self.tr(crate::msg::desk::WAIT_TRANSITION))
        } else if crate::show_file::pending_fx(ws) {
            Some(self.tr(crate::msg::desk::APPLY_CANCEL_FX_PREVIEW))
        } else if self.show_panel.busy() || !self.media_grid_ready() {
            Some(self.tr(crate::msg::desk::FINISH_CURRENT_EDIT))
        } else if self.gpu.live_input_layer() == Some(layer) {
            Some(self.tr(crate::msg::desk::LIVE_INPUT_ACTIVE_SELECT_ANOTHER_LAYER))
        } else if !matches!(
            ws.track_role(layer),
            Some(TrackRole::Material | TrackRole::Overlay)
        ) {
            Some(self.tr(crate::msg::desk::SELECT_MATERIAL_OVERLAY_LAYER))
        } else {
            None
        }
    }

    pub(super) fn import_tools(
        &self,
        button: gpui::Stateful<Div>,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let owner = cx.weak_entity();
        let available = self.context_editable();
        button
            .when(!available, |b| b.opacity(0.6).cursor_default())
            .studio_choice(cx, move |menu: PopupMenu, _, cx| {
                let Some(view) = owner.upgrade() else {
                    return menu;
                };
                let desk = view.read(cx);
                let ws = &desk.workspace;
                let project = ws.arena.project_generation;
                let mut menu = context_ui::panel(
                    menu,
                    p,
                    desk.tr(crate::msg::desk::IMAGES_VIDEOS),
                    layer_badge(ws, desk.locale == Locale::EnUs),
                );
                if let Some(reason) = desk.import_block() {
                    menu = menu.label(reason);
                } else {
                    for (kind, icon, label) in [
                        (
                            Pick::One,
                            "icons/image.svg",
                            desk.tr(crate::msg::desk::ONE_FILE),
                        ),
                        (
                            Pick::Files,
                            "icons/film.svg",
                            desk.tr(crate::msg::desk::MULTIPLE_FILES),
                        ),
                        (
                            Pick::Folder,
                            "icons/folder.svg",
                            desk.tr(crate::msg::desk::FOLDER_SUBFOLDERS),
                        ),
                    ] {
                        let Some(dest) = kind.target(ws, desk.gpu.live_input_layer()) else {
                            if matches!(kind, Pick::One) {
                                menu = menu.label(desk.tr(crate::msg::desk::NO_FREE_PADS_SWITCH_LAYER_DECK));
                            } else {
                                menu = menu.label(
                                    desk.tr(crate::msg::desk::NO_FREE_PADS_BATCH_IMPORT),
                                );
                            }
                            break;
                        };
                        let hint = placement_hint(&dest, desk.prefs.english);
                        let owner = owner.clone();
                        menu = menu.item(context_ui::action(p, icon, label, hint).on_click(
                            move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    // The menu itself can outlive the click's original pad.
                                    // Never silently retarget to a new first free slot.
                                    if let Some(reason) = this.import_block() {
                                        this.flash(reason);
                                        cx.notify();
                                        return;
                                    }
                                    if !dest.current(&this.workspace, this.gpu.live_input_layer()) {
                                        this.flash(this.tr(crate::msg::desk::IMPORT_TARGET_CHANGED_CHOOSE_AGAIN));
                                        cx.notify();
                                        return;
                                    }
                                    this.focus_handle.focus(window);
                                    match kind {
                                        Pick::One => this.prompt_open_local_file(cx),
                                        Pick::Files => this.prompt_import_media(false, cx),
                                        Pick::Folder => this.prompt_import_media(true, cx),
                                    }
                                });
                            },
                        ));
                    }
                }
                let tools = owner.clone();
                let owner = owner.clone();
                context_ui::panel(menu.separator(), p, desk.tr(crate::msg::desk::PROJECTS_TOOLS), "")
                    .min_w(px(356.))
                    .item(
                        context_ui::action(
                            p,
                            "icons/link.svg",
                            desk.tr(crate::msg::desk::IMPORT_RESOLUME_SHOW),
                            "F9",
                        )
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if this.context_editable()
                                    && this.workspace.arena.project_generation == project
                                {
                                    this.show_drawer(Some(Drawer::Resolume), window, cx);
                                }
                            });
                        }),
                    )
                    .item(context_ui::action(
                        p, "icons/film.svg", desk.tr(crate::msg::desk::BATCH_CONVERSION), "F10"
                    ).on_click(move |_, w, cx| {
                        let _ = tools.update(cx, |this, cx| {
                            if this.context_editable()
                                && this.workspace.arena.project_generation == project
                            {
                                this.show_drawer(Some(Drawer::Conversion), w, cx);
                            }
                        });
                    }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_advertises_the_real_layer_pad_and_remaining_capacity() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(3, 17));
        assert_eq!(layer_badge(&ws, true), "Deck 2 · Layer 3");
        assert_eq!(layer_badge(&ws, false), "素材页 2 · 图层 3");
        ws.clip_matrix
            .slot_mut(3, 17)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        let one = Pick::One.target(&ws, None).unwrap();
        assert_eq!(placement_hint(&one, true), "Selected 08 + FX");
        assert_eq!(placement_hint(&one, false), "选中空位 08 + 效果");
        let files = Pick::Files.target(&ws, None).unwrap();
        let folder = Pick::Folder.target(&ws, None).unwrap();
        assert!(files == folder);
        assert_eq!(placement_hint(&folder, true), "From 09 · 2 free");
        assert_eq!(placement_hint(&files, false), "09 起 · 2 格");
        ws.clip_matrix.slot_mut(3, 19).unwrap().persistent = true;
        assert!(!files.current(&ws, None));
        assert!(one.current(&ws, None));
        ws.select_deck(0);
        assert!(!one.current(&ws, None));
    }

    #[test]
    fn import_never_falls_through_to_another_layer_or_an_on_air_desk() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.arena.selected_layer = 4;
        assert!(Pick::Files.target(&ws, None).is_none());
        ws.arena.selected_layer = 0;
        let one = Pick::One.target(&ws, None).unwrap();
        assert_eq!(placement_hint(&one, false), "首个空位 01");
        assert_eq!(placement_hint(&one, true), "Free pad 01");
        assert!(Pick::One.target(&ws, Some(0)).is_none());
        ws.arena.take_active = true;
        assert!(Pick::Files.target(&ws, None).is_none());
        ws.arena.take_active = false;
        ws.mode = StudioMode::OnAir;
        assert!(!one.current(&ws, None));
        assert!(Pick::One.target(&ws, None).is_none());
        assert!(Pick::Folder.target(&ws, None).is_none());
    }
}
