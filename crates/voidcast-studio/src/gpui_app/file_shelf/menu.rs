//! File actions are bound to the visible listing and the exact empty cells
//! shown in the menu. Opening a menu performs no filesystem work.
use super::*;
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy)]
struct Row {
    index: usize,
    revision: u64,
    project: u64,
    selection: Option<MediaTarget>,
}

impl Row {
    fn current(self, desk: &VoidCastStudioView, cx: &App) -> bool {
        desk.media_grid_ready()
            && desk.workspace.arena.browser_tab == ArenaBrowserTab::Files
            && !desk.shelf.loading()
            && self.revision == desk.shelf.revision
            && desk.file_search.read(cx).value().as_ref() == desk.shelf.query.as_str()
            && self.project == desk.workspace.arena.project_generation
            && self.selection == MediaTarget::current(&desk.workspace)
            && desk.file_browser.entries().get(self.index).is_some()
    }
}

type Destination = MediaDestination;

enum Command {
    Open,
    Place(Destination),
    Reveal,
    CopyName,
    CopyPath,
}

fn item(
    view: &Entity<VoidCastStudioView>,
    row: Row,
    button: PopupMenuItem,
    command: Option<Command>,
) -> PopupMenuItem {
    let Some(command) = command else {
        return button.disabled(true);
    };
    let view = view.downgrade();
    button.on_click(move |_, window, cx| {
        let _ = view.update(cx, |desk, cx| {
            if !row.current(desk, cx) {
                return;
            }
            desk.focus_handle.focus(window);
            let entry = &desk.file_browser.entries()[row.index];
            match &command {
                Command::Open => {
                    let path = entry.path.clone();
                    if entry.kind == FileEntryKind::Dir {
                        desk.open_folder(path, window, cx);
                    } else if desk.show_action_allowed(false, cx) {
                        // Lyrics, VoidCast and Resolume keep their existing review flow.
                        desk.open_file(&path, cx);
                    }
                }
                Command::Place(dest) => desk.place_from_shelf(row, dest.clone(), cx),
                Command::Reveal => cx.reveal_path(&entry.path),
                Command::CopyName => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(entry.name.clone()));
                }
                Command::CopyPath => {
                    if let Some(path) = entry.path.to_str() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.to_owned()));
                    }
                }
            }
            cx.notify();
        });
    })
}

impl VoidCastStudioView {
    fn place_from_shelf(&mut self, row: Row, dest: Destination, cx: &mut Context<Self>) {
        let entry = &self.file_browser.entries()[row.index];
        let folder = entry.kind == FileEntryKind::Dir;
        let path = entry.path.clone();
        if !dest.current(&self.workspace, self.gpu.live_input_layer())
            || !self.show_action_allowed(false, cx)
        {
            return;
        }
        let Some(token) = self.file_browser.begin_file_check(row.index, &path) else {
            self.flash(self.tr(crate::msg::clips::STILL_READING_MEDIA_TRY_AGAIN_SHORTLY));
            return;
        };
        cx.spawn(async move |this, cx| {
            let batch = cx
                .background_executor()
                .spawn(async move { MediaBatch::prepare(vec![path], folder) })
                .await;
            let _ = this.update(cx, |desk, cx| {
                if !desk.file_browser.finish_file_check(token) {
                    return;
                }
                if !row.current(desk, cx) {
                    if desk.context_editable() {
                        desk.flash(desk.tr(crate::msg::clips::TARGET_CHANGED_IMPORT_CANCELLED));
                        cx.notify();
                    }
                    return;
                }
                if !desk.show_action_allowed(false, cx) {
                    return;
                }
                let Some((count, skipped)) = desk.import_media_paths(&batch, &dest) else {
                    desk.flash(desk.tr(crate::msg::shared::IMPORT_CANCELLED_CHOOSE_DESTINATION_AGAIN));
                    cx.notify();
                    return;
                };
                let status = if count == 0 {
                    desk.tr(crate::msg::clips::NO_AVAILABLE_MEDIA_REFRESH_FILES)
                    .to_owned()
                } else {
                    let result = desk.import_media_status(count, skipped, "");
                    format!("{}  ·  {result}", dest.label())
                };
                desk.flash(status);
                cx.notify();
            });
        })
        .detach();
    }
}

pub(super) fn popup(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    view: &Entity<VoidCastStudioView>,
    index: usize,
    revision: u64,
) -> PopupMenu {
    let desk = view.read(cx);
    let ws = &desk.workspace;
    let row = Row {
        index,
        revision,
        project: ws.arena.project_generation,
        selection: MediaTarget::current(ws),
    };
    if !row.current(desk, cx) {
        return menu;
    }
    let p = desk.theme.palette;
    let entry = &desk.file_browser.entries()[index];
    let folder = entry.kind == FileEntryKind::Dir;
    let valid = entry.path.is_absolute() && entry.path.to_str().is_some();
    let extension = entry
        .path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let badge = if folder {
        desk.tr(crate::msg::clips::FOLDER).to_owned()
    } else {
        format!(
            "{} · {}",
            extension.to_ascii_uppercase(),
            format_bytes(entry.size_bytes)
        )
    };
    let mut menu = context_ui::panel(menu, p, entry.name.clone(), badge);
    let action = |icon, label: &'static str, hint: &str, command| {
        item(
            view,
            row,
            context_ui::action(p, icon, label, hint.to_owned()),
            command,
        )
    };
    let open = match entry.kind {
        FileEntryKind::Dir => Some(("icons/folder.svg", desk.tr(crate::msg::clips::OPEN_FOLDER))),
        FileEntryKind::Lyrics => {
            Some(("icons/sparkles.svg", desk.tr(crate::msg::clips::IMPORT_LYRICS)))
        }
        FileEntryKind::Project if extension.eq_ignore_ascii_case("voidshow") => {
            Some(("icons/eye.svg", desk.tr(crate::msg::clips::REVIEW_SHOW)))
        }
        FileEntryKind::Project => Some((
            "icons/layers.svg",
            desk.tr(crate::msg::clips::IMPORT_RESOLUME),
        )),
        _ => None,
    };
    if let Some((icon, label)) = open {
        menu = menu.item(action(icon, label, "", valid.then_some(Command::Open)));
    }
    if folder || open.is_none() {
        let destination = |layer| {
            if !valid || (!folder && !MediaBatch::supported(&entry.path)) {
                return None;
            }
            Destination::new(ws, desk.gpu.live_input_layer(), layer, folder)
        };
        let direct = destination(ws.arena.selected_layer as u16);
        let hint = direct.as_ref().map(Destination::label).unwrap_or_default();
        let label = if folder {
            desk.tr(crate::msg::clips::IMPORT_INCL_SUBFOLDERS)
        } else {
            desk.tr(crate::msg::clips::PLACE_EMPTY_PAD)
        };
        menu = menu.item(action(
            "icons/plus.svg",
            label,
            &hint,
            direct.map(Command::Place),
        ));
        if !folder {
            let english = desk.prefs.english;
            let choices: Vec<_> = STAGE_LAYERS
                .into_iter()
                .rev()
                .filter_map(|layer| {
                    let i = track_index_for_layer(usize::from(layer))?;
                    let role = ws.track_role(layer)?;
                    if !matches!(role, TrackRole::Material | TrackRole::Overlay) {
                        return None;
                    }
                    let dest = destination(layer);
                    let name = ws.arena.track_metadata[i]
                        .name
                        .as_deref()
                        .unwrap_or(role.label(english));
                    let label =
                        format!("L{}  {}", i + 1, layer_strip::pad_caption(name, 110., 12.5));
                    let hint = dest.as_ref().map_or_else(
                        || "—".to_owned(),
                        |d| {
                            format!(
                                "{} {:02}",
                                desk.tr(crate::msg::shared::COL),
                                d.slots[0].0 % DECK_COLUMNS + 1
                            )
                        },
                    );
                    Some((label, hint, dest))
                })
                .collect();
            if !choices.is_empty() {
                let label = desk.tr(crate::msg::clips::PLACE_LAYER);
                let weak = view.downgrade();
                menu = menu.submenu_with_icon(
                    Some(context_ui::icon("icons/layers.svg")),
                    label,
                    window,
                    cx,
                    move |mut menu, _, _| {
                        let Some(view) = weak.upgrade() else {
                            return menu;
                        };
                        menu = menu.min_w(px(216.));
                        for (label, hint, dest) in &choices {
                            let button = context_ui::action(
                                p,
                                "icons/layers.svg",
                                label.clone(),
                                hint.clone(),
                            );
                            menu = menu.item(item(
                                &view,
                                row,
                                button,
                                dest.clone().map(Command::Place),
                            ));
                        }
                        menu
                    },
                );
            }
        }
    }
    // The browser may include non-Unicode filenames. Never copy a lossy path.
    let desk = view.read(cx);
    let reveal = if cfg!(target_os = "macos") {
        desk.tr(crate::msg::clips::SHOW_FINDER)
    } else {
        desk.tr(crate::msg::clips::SHOW_FILE_MANAGER)
    };
    menu.separator()
        .item(action(
            "icons/search.svg",
            reveal,
            "",
            valid.then_some(Command::Reveal),
        ))
        .item(action(
            "icons/copy.svg",
            desk.tr(crate::msg::clips::COPY_NAME),
            "",
            valid.then_some(Command::CopyName),
        ))
        .item(action(
            "icons/link.svg",
            desk.tr(crate::msg::clips::COPY_PATH),
            "",
            valid.then_some(Command::CopyPath),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_destination_tracks_later_cells_even_when_the_first_one_did_not_change() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(0, 14));
        ws.clip_matrix.slot_mut(0, 15).unwrap().persistent = true;
        ws.clip_matrix.slot_mut(0, 17).unwrap().offline_path = Some("missing.mov".into());
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        let folder = Destination::new(&ws, None, 0, true).unwrap();
        let single = Destination::new(&ws, None, 0, false).unwrap();
        assert_eq!(single.label(), "L1 · 05");
        assert_eq!(single.slots, folder.slots[..1]);
        let columns: Vec<_> = folder.slots.iter().map(|&(c, _)| c).collect();
        assert_eq!(columns, [14, 16, 18, 19]);
        ws.place_slot_media(0, 18, "new.mov".into(), "new".into(), "MOV".into(), (0, 0))
            .unwrap();
        ws.clear_slot(0, 18).unwrap();
        assert!(Destination::new(&ws, None, 0, true) != Some(folder));
        assert!(Destination::new(&ws, None, 0, false) == Some(single));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.selected_clip, preview);
    }

    #[test]
    fn layer_choice_cannot_target_hidden_tracks_live_inputs_or_locked_pads() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(0, 19));
        assert!(Destination::new(&ws, None, 2, false).is_none());
        assert!(Destination::new(&ws, None, 4, false).is_none());
        assert!(Destination::new(&ws, Some(3), 3, false).is_none());
        ws.clear_slot(3, 10).unwrap();
        let other = Destination::new(&ws, None, 3, false).unwrap();
        assert_eq!(other.label(), "L3 · 01");
        assert_eq!(ws.edit_pad(), Some((0, 19)));
        ws.arena.take_target = Some((0, 10));
        assert!(Destination::new(&ws, None, 3, false).is_none());
        ws.arena.take_target = None;
        ws.mode = StudioMode::OnAir;
        assert!(Destination::new(&ws, None, 3, true).is_none());
    }

    #[test]
    fn stale_batch_does_not_move_the_second_file_or_write_the_first() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(0, 14));
        ws.clip_matrix.slot_mut(0, 15).unwrap().persistent = true;
        let paths = ["one.mov".into(), "two.mp4".into()];
        let dest = Destination::new(&ws, None, 0, true).unwrap();
        assert_eq!(dest.slots[1].0, 16);
        ws.clip_matrix.slot_mut(0, 15).unwrap().persistent = false;
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        let dest = Destination::new(&ws, None, 0, true).unwrap();
        ws.place_slot_media(0, 15, "new.mov".into(), "new".into(), "MOV".into(), (0, 0))
            .unwrap();
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        ws.clear_slot(0, 15).unwrap();
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        assert!(ws.vacant_pad(0, 14));
        assert!(ws.vacant_pad(0, 15));
        assert!(ws.vacant_pad(0, 16));
        assert_eq!(ws.edit_pad(), Some((0, 14)));
    }

    #[test]
    fn batch_respects_racks_selects_first_new_pad_and_keeps_preview_and_program() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(0, 12, 1, "Running").unwrap();
        ws.trigger_clip_live(0, 12).unwrap();
        ws.assign_slot_shader(0, 13, 2, "Next").unwrap();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        assert!(ws.select_empty_pad(0, 14));
        let before = Destination::new(&ws, None, 0, true).unwrap();
        ws.clip_matrix
            .slot_mut(0, 15)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        let paths = ["one.mov".into(), "two.mp4".into()];
        assert_eq!(before.commit(&mut ws, None, &paths), None);
        assert!(ws.vacant_pad(0, 14));
        let plan = Destination::new(&ws, None, 0, true).unwrap();
        assert_eq!(plan.commit(&mut ws, None, &paths), Some(2));
        assert_eq!(ws.edit_pad(), Some((0, 14)));
        assert_eq!(
            ws.clip_matrix.slot(0, 14).unwrap().media_path.as_deref(),
            Some("one.mov")
        );
        assert!(ws.vacant_pad(0, 15));
        assert_eq!(
            ws.clip_matrix.slot(0, 16).unwrap().media_path.as_deref(),
            Some("two.mp4")
        );
        assert!(MediaTarget::file(&mut ws, Path::new("three.mov"), 0, 17));
        assert_eq!(ws.edit_pad(), Some((0, 17)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.selected_clip, preview);
    }

    #[test]
    fn only_explicit_single_placement_uses_a_prepared_rack_and_checks_its_settings() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.clip_matrix
            .slot_mut(0, 10)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        assert_ne!(
            Destination::new(&ws, None, 0, false).unwrap().slots[0].0,
            10
        );
        assert!(!MediaTarget::file(&mut ws, Path::new("skip.mov"), 0, 10));
        assert!(ws.select_empty_pad(0, 10));
        let plan = Destination::new(&ws, None, 0, false).unwrap();
        assert_eq!(plan.slots[0].0, 10);
        let paths = ["one.mov".into()];
        ws.clip_matrix.slot_mut(0, 10).unwrap().clip_effects[0].opacity = 0.37;
        assert_eq!(plan.commit(&mut ws, None, &paths), None);
        assert!(ws.vacant_pad(0, 10));
        let plan = Destination::new(&ws, None, 0, false).unwrap();
        assert_eq!(plan.commit(&mut ws, None, &paths), Some(1));
        assert_eq!(
            ws.clip_matrix.slot(0, 10).unwrap().clip_effects,
            plan.preset
        );
    }

    #[test]
    fn media_scan_cannot_outlive_the_view_or_change_a_reserved_target() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(0, 14));
        let dest = Destination::new(&ws, None, 0, true).unwrap();
        let paths = ["one.mov".into(), "two.mp4".into()];
        assert_eq!(dest.commit(&mut ws, Some(0), &paths), None);
        assert_eq!(
            dest.commit(&mut ws, None, &["one.mov".into(), "two.lrc".into()]),
            None
        );
        ws.arena.show_midi_map = true;
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        ws.arena.show_midi_map = false;
        ws.arena.take_target = Some((0, 19));
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        ws.arena.take_target = None;
        ws.mode = StudioMode::OnAir;
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        ws.mode = StudioMode::Authoring;
        ws.arena.browser_tab = ArenaBrowserTab::Effects;
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        ws.arena.browser_tab = ArenaBrowserTab::Files;
        assert!(dest.current(&ws, None));
        ws.arena.project_generation += 1;
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        assert!(ws.vacant_pad(0, 14));
        let dest = Destination::new(&ws, None, 0, true).unwrap();
        ws.select_deck(0);
        assert_eq!(dest.commit(&mut ws, None, &paths), None);
        assert!(!ws.clip_matrix.slot(0, 14).unwrap().has_media);
    }
}
