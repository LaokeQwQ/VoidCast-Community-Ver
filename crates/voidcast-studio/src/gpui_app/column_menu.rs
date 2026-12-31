//! Column taps obey the deck's pad policy. Right-click never triggers GO.
use super::*;
use crate::workspace::duplicate::column::{Column, ColumnIssue, NameError};
use gpui_component::{input::InputEvent, menu::PopupMenu};

pub(super) struct Rename {
    source: Column,
    previous: Option<String>,
    field: Entity<InputState>,
    invalid: bool,
    _submit: gpui::Subscription,
}

enum Command {
    Preview(u16),
    SelectEmpty(u16),
    Copy(Column),
    Name {
        previous: Option<String>,
        clear: bool,
    },
}

impl Command {
    fn item(
        self,
        desk: &Entity<VoidCastStudioView>,
        source: Column,
        item: PopupMenuItem,
    ) -> PopupMenuItem {
        let owner = desk.downgrade();
        item.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |v, cx| {
                v.focus_handle.focus(window);
                if !v.context_editable() || v.workspace.column_at(source.col) != Ok(source) {
                    v.flash(v.tr(crate::msg::column_menu::COLUMN_CHANGED_CHOOSE_AGAIN));
                } else if v.show_action_allowed(false, cx) {
                    let col = source.col;
                    match self {
                        Self::Name {
                            ref previous,
                            clear,
                        } => {
                            if v.workspace.arena.column_names[usize::from(col)] != *previous {
                                v.flash(v.tr(crate::msg::column_menu::COLUMN_NAME_CHANGED_CHOOSE_AGAIN));
                            } else if clear {
                                if v.workspace
                                    .name_column(source, previous.as_deref(), None)
                                    .is_err()
                                {
                                    v.flash(v.tr(crate::msg::column_menu::COLUMN_NAME_UNCHANGED));
                                }
                            } else {
                                v.open_column_rename(source, previous.clone(), window, cx);
                            }
                        }
                        Self::Preview(l) if v.workspace.column_picture(l, col) => {
                            let _ = v.operator_preview(l, col);
                        }
                        Self::SelectEmpty(l) if v.workspace.vacant_pad(l, col) => {
                            v.point_at_empty_pad(l, col, 1, cx);
                        }
                        Self::Copy(target) => match v.workspace.copy_column_exact(source, target) {
                            Ok(keys) => {
                                for key in keys {
                                    v.gpu.clear_slot_media(key.0, key.1);
                                    v.gpu.queue_poster(&v.workspace, key);
                                }
                                v.flash(format!(
                                    "{} {:02}",
                                    v.tr(crate::msg::column_menu::COPIED_COLUMN),
                                    target.col % DECK_COLUMNS + 1
                                ));
                            }
                            Err(_) => {
                                v.flash(v.tr(crate::msg::column_menu::COLUMN_CHANGED_NOTHING_COPIED))
                            }
                        },
                        _ => {
                            v.flash(v.tr(crate::msg::column_menu::PAD_CHANGED_CHOOSE_AGAIN))
                        }
                    }
                }
                cx.notify();
            });
        })
    }
}

impl VoidCastStudioView {
    /// The live menu has no path to Authoring commands or to a GO.
    pub(super) fn column_preview_menu(
        menu: PopupMenu,
        desk: &Entity<Self>,
        col: u16,
        cx: &App,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let ws = &ui.workspace;
        let p = ui.theme.palette;
        let page = ws.deck_start();
        let project = ws.arena.project_generation;
        let name = ws.arena.column_names[usize::from(col)]
            .as_deref()
            .unwrap_or(ui.tr(crate::msg::column_menu::SCENE_COLUMN));
        let address = format!("{} {:02}", ui.tr(crate::msg::shared::COL), col % DECK_COLUMNS + 1);
        let menu = context_ui::panel(menu, p, name.to_owned(), address);
        if ui.beginner_practice || ui.coach.active {
            return menu;
        }
        let owner = desk.downgrade();
        menu.item(
            context_ui::action(p, "icons/eye.svg", ui.tr(crate::msg::column_menu::REVIEW_COLUMN), "")
                .checked(ui.board_column() == Some(col))
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |v, cx| {
                        if project == v.workspace.arena.project_generation
                            && page == v.workspace.deck_start()
                        {
                            v.focus_handle.focus(window);
                            v.inspect_column(col);
                            cx.notify();
                        }
                    });
                }),
        )
    }

    pub(super) fn column_menu(
        menu: PopupMenu,
        desk: &Entity<Self>,
        col: u16,
        cx: &App,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let ws = &ui.workspace;
        let p = ui.theme.palette;
        let Ok(source) = ws.column_at(col) else {
            return menu.label(ui.tr(crate::msg::column_menu::FINISH_TRANSITION_MAPPING_FX_PREVIEW_FIRST));
        };
        let previous = &ws.arena.column_names[usize::from(col)];
        let mut menu = Self::column_preview_menu(menu, desk, col, cx);
        let mut has_rows = false;
        // Match the order on screen. Engine layer 2 isn't a stage track.
        for (index, layer) in STAGE_LAYERS.into_iter().enumerate().rev() {
            let Some(slot) = ws.clip_matrix.slot(layer, col) else {
                continue;
            };
            let hint = format!("L{}", index + 1);
            let (command, item) = if ws.column_picture(layer, col) {
                let name =
                    layer_strip::pad_caption(placement::pad_title(slot, ui.locale), 105., 12.);
                let label = format!("{}  {}", ui.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW), name);
                (
                    Command::Preview(layer),
                    context_ui::action(p, "icons/eye.svg", label, hint)
                        .checked(ws.arena.selected_clip == Some((layer, col))),
                )
            } else if ws.vacant_pad(layer, col) {
                let track = &ws.arena.track_metadata[index];
                let name = track
                    .name
                    .as_deref()
                    .unwrap_or_else(|| track.role.label(ui.prefs.english));
                let label = format!(
                    "{}  {}",
                    ui.tr(crate::msg::column_menu::SELECT_EMPTY),
                    layer_strip::pad_caption(name, 92., 12.)
                );
                (
                    Command::SelectEmpty(layer),
                    context_ui::action(p, "icons/grid.svg", label, hint)
                        .checked(ws.edit_pad() == Some((layer, col))),
                )
            } else {
                continue;
            };
            menu = menu.item(command.item(desk, source, item));
            has_rows = true;
        }
        if has_rows {
            menu = menu.separator();
        }
        menu = menu.item(
            Command::Name {
                previous: previous.clone(),
                clear: false,
            }
            .item(
                desk,
                source,
                context_ui::action(
                    p,
                    "icons/settings.svg",
                    ui.tr(crate::msg::column_menu::RENAME_COLUMN_2),
                    "",
                ),
            ),
        );
        if previous.is_some() {
            menu = menu.item(
                Command::Name {
                    previous: previous.clone(),
                    clear: true,
                }
                .item(
                    desk,
                    source,
                    context_ui::action(p, "icons/x.svg", ui.tr(crate::msg::column_menu::CLEAR_COLUMN_NAME), ""),
                ),
            );
        }
        match ws.column_copy_target(source) {
            Ok(target) => {
                let label = ui.tr(crate::msg::column_menu::COPY_COLUMN);
                let hint = format!("{} {:02}", ui.tr(crate::msg::shared::COL), target.col % DECK_COLUMNS + 1);
                menu.item(Command::Copy(target).item(
                    desk,
                    source,
                    context_ui::action(p, "icons/copy.svg", label, hint),
                ))
            }
            Err(ColumnIssue::Empty) => menu,
            Err(issue) => menu.label(match issue {
                ColumnIssue::Manual => ui.tr(crate::msg::column_menu::COPY_LYRICS_AUDIO_ONE_PAD_AT),
                ColumnIssue::Protected => {
                    ui.tr(crate::msg::column_menu::PINNED_PAD_RESERVED_FX_SLOT)
                }
                ColumnIssue::Offline => ui.tr(crate::msg::column_menu::RELINK_OFFLINE_MEDIA_BEFORE_COPYING),
                ColumnIssue::Full => ui.tr(crate::msg::column_menu::NO_FREE_COLUMN_PAGE),
                _ => ui.tr(crate::msg::column_menu::CHECK_MEDIA_TRACK_TYPES),
            }),
        }
    }

    fn open_column_rename(
        &mut self,
        source: Column,
        previous: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.track_rename_index = None;
        self.domo.close();
        self.coach.pause();
        let placeholder = self.tr(crate::msg::column_menu::INTRO_BREAK_DROP);
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(previous.clone().unwrap_or_default())
        });
        let submit = cx.subscribe_in(
            &field,
            window,
            |this, field, event: &InputEvent, window, cx| {
                let Some(edit) = this.column_rename.as_mut().filter(|e| e.field == *field) else {
                    return;
                };
                match event {
                    InputEvent::PressEnter { secondary: false } => {
                        this.commit_column_rename(window, cx)
                    }
                    InputEvent::Change if edit.invalid => {
                        edit.invalid = false;
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        self.column_rename = Some(Rename {
            source,
            previous,
            field: field.clone(),
            invalid: false,
            _submit: submit,
        });
        field.update(cx, |input, cx| input.focus(window, cx));
        // The field first joins the dispatch tree after the popup dismisses.
        // Select only the original label, never text the operator already typed.
        if let Some(original) = self
            .column_rename
            .as_ref()
            .and_then(|edit| edit.previous.clone())
        {
            window.on_next_frame(move |window, cx| {
                let input = field.read(cx);
                if input.focus_handle(cx).is_focused(window)
                    && input.value().as_ref() == original.as_str()
                {
                    window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn close_column_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.column_rename = None;
        self.focus_handle.focus(window);
        cx.notify();
    }

    fn commit_column_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Take the editor first: context_editable deliberately excludes an open dialog.
        let Some(mut edit) = self.column_rename.take() else {
            return;
        };
        if self.context_editable() && self.show_action_allowed(false, cx) {
            let value = edit.field.read(cx).value();
            match self.workspace.name_column(
                edit.source,
                edit.previous.as_deref(),
                Some(value.as_ref()),
            ) {
                Ok(()) => {}
                Err(NameError::Invalid) => {
                    edit.invalid = true;
                    edit.field.update(cx, |input, cx| input.focus(window, cx));
                    self.column_rename = Some(edit);
                    cx.notify();
                    return;
                }
                Err(NameError::Changed) => {
                    self.flash(self.tr(crate::msg::column_menu::COLUMN_CHANGED_NAME_NOT_SAVED))
                }
            }
        }
        self.close_column_rename(window, cx);
    }

    pub(super) fn prune_column_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.column_rename.take() else {
            return;
        };
        if self.context_editable() && self.workspace.column_at(edit.source.col) == Ok(edit.source) {
            self.column_rename = Some(edit);
        } else if edit.field.read(cx).focus_handle(cx).is_focused(window) {
            self.focus_handle.focus(window);
        }
    }

    pub(super) fn column_name_dialog(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let edit = self.column_rename.as_ref()?;
        let p = self.theme.palette;
        let title = format!(
            "{} {:02}",
            self.tr(crate::msg::column_menu::RENAME_COLUMN),
            edit.source.col % DECK_COLUMNS + 1
        );
        let message = if edit.invalid {
            self.tr(crate::msg::column_menu::USE_132_CHARACTERS_WITHOUT_LINE_BREAKS)
        } else {
            self.tr(crate::msg::column_menu::UP_32_CHARACTERS)
        };
        let card =
            v_flex()
                .w(px(360.))
                .max_w(px((self.window_size.0 - 36.).max(240.)))
                .p(px(18.))
                .gap(px(12.))
                .rounded(px(12.))
                .shadow_lg()
                .border_1()
                .border_color(to_gpui_rgb(p.arena_control_hover()))
                .bg(to_gpui_rgb(p.arena_panel()))
                .child(
                    div()
                        .text_size(crate::theme::ui_px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(Input::new(&edit.field).w_full())
                .child(self.body_text(message).when(edit.invalid, |label| {
                    label.text_color(to_gpui_rgb(p.arena_amber()))
                }))
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            self.keycap(
                                "column-rename-cancel",
                                self.tr(crate::msg::shared::CANCEL_ESC),
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| this.close_column_rename(window, cx),
                            )),
                        )
                        .child(
                            self.keycap(
                                "column-rename-ok",
                                self.tr(crate::msg::column_menu::SAVE_ENTER),
                                true,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| this.commit_column_rename(window, cx),
                            )),
                        ),
                );
        Some(
            h_flex()
                .id("column-rename")
                .absolute()
                .inset_0()
                .occlude()
                .items_center()
                .justify_center()
                .bg(to_gpui_hsla_alpha(Color::hex(0x050708), 0.64))
                .child(card),
        )
    }
}
