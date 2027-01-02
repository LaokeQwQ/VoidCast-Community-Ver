//! A dedicated work surface, not a modal. Program, the private monitor and
//! all eight live pads remain visible while the operator sketches a phrase.
use super::transport::Transport;
use super::*;
use gpui::MouseButton;
use gpui_component::menu::PopupMenu;

impl VoidCastStudioView {
    pub(super) fn phrase_edit_key(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        edit: Edit,
        active: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let enabled = enabled && (!self.phrases.book.busy() || matches!(edit, Edit::Dismiss));
        let revision = self.phrases.revision;
        let project = self.phrases.project;
        self.keycap(id, label, active)
            .h(px(if self.window_size.1 < 700. { 26. } else { 30. }))
            .px(px(if self.window_size.0 < 1150. { 7. } else { 11. }))
            .rounded(px(6.))
            .text_size(crate::theme::compact_px(12.))
            .when(!enabled, |v| v.opacity(0.42).cursor_default())
            .when(enabled, |v| {
                v.on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if project == this.workspace.arena.project_generation
                        && revision == this.phrases.revision
                        && (!matches!(edit, Edit::Write(_)) || ev.click_count() == 1)
                    {
                        this.edit_phrase(edit, window, cx);
                    }
                }))
            })
    }

    fn phrase_action(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        action: Transport,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let enabled = self.transport_ready(action);
        let surface = self.phrases.surface;
        let show = self.phrases.book.in_show();
        let project = self.phrases.project;
        let active = enabled && matches!(action, Transport::Start(_, false));
        let live = surface == Surface::Live;
        self.keycap(id, label, active)
            .h(px(if live {
                36.
            } else if self.window_size.1 < 700. {
                26.
            } else {
                30.
            }))
            .px(px(if self.window_size.0 < 1150. { 8. } else { 13. }))
            .rounded(px(6.))
            .text_size(crate::theme::compact_px(if live { 13. } else { 12. }))
            .font_weight(FontWeight::SEMIBOLD)
            .when(enabled && !active, |button| {
                let color = if action == Transport::Stop {
                    p.arena_red_text()
                } else {
                    p.arena_amber_text()
                };
                button
                    .text_color(to_gpui_rgb(color))
                    .border_color(to_gpui_rgb(pad_tint(p.arena_control(), color, 0.46)))
            })
            .when(!enabled, |v| v.opacity(0.44).cursor_default())
            .when(enabled, |v| {
                v.on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if action == Transport::Stop
                        || (ev.click_count() == 1
                            && surface == this.phrases.surface
                            && show == this.phrases.book.in_show()
                            && project == this.workspace.arena.project_generation)
                    {
                        this.submit_transport(action, window, cx);
                    }
                }))
            })
    }

    fn phrase_bars(&self, pattern: [u8; 16], cursor: Option<usize>, tone: Color) -> Div {
        let p = self.theme.palette;
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .h(px(14.))
            .gap(px(1.))
            .items_end();
        for (i, v) in pattern.into_iter().enumerate() {
            let on = cursor == Some(i);
            let h = if v > 0 {
                3. + 11. * f32::from(v) / 127.
            } else if on {
                7.
            } else if i % 4 == 0 {
                4.
            } else {
                2.
            };
            let color = if on {
                p.arena_text()
            } else if v == 0 {
                pad_tint(
                    p.arena_control(),
                    p.arena_muted(),
                    if i % 4 == 0 { 0.47 } else { 0.22 },
                )
            } else {
                tone
            };
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(h))
                    .rounded(px(1.5))
                    .bg(to_gpui_rgb(color))
                    .when(i > 0 && i % 4 == 0, |v| v.ml(px(3.))),
            );
        }
        row
    }

    fn slot_status(&self, i: usize, live: bool) -> (&'static str, Color) {
        let drum = &self.workspace.arena.drum;
        let desk = &self.phrases;
        let p = self.theme.palette;
        let id = Some(i as u64 + 1);
        if desk.book.pending() == Some(i) {
            (self.tr(crate::msg::shared::SAVING), p.arena_muted())
        } else if drum.active_phrase() == id {
            (
                if drum.phrase_fill_active() {
                    self.tr(crate::msg::performance::FILL_SURFACE)
                } else {
                    self.tr(crate::msg::performance::PLAYING)
                },
                p.arena_teal_bright(),
            )
        } else if drum.queued_phrase() == id {
            (
                if drum.phrase_fill_active() {
                    self.tr(crate::msg::performance::RETURNING)
                } else if drum.queued_fill() {
                    self.tr(crate::msg::performance::FILL_NEXT)
                } else {
                    self.tr(crate::msg::performance::NEXT)
                },
                p.arena_amber_text(),
            )
        } else if desk.book.get(i).is_some_and(|f| !drum.phrase_safe(f)) {
            (self.tr(crate::msg::shared::MANUAL), p.arena_red_text())
        } else if !live && desk.work[i].changed {
            (self.tr(crate::msg::performance::DRAFT), p.arena_amber_text())
        } else if desk.book.get(i).is_some() {
            let status = if desk.book.in_show() {
                crate::msg::performance::IN_SHOW
            } else {
                crate::msg::performance::SAVED
            };
            (self.tr(status), p.arena_text())
        } else {
            (self.tr(crate::msg::shared::EMPTY_QUICK_PREVIEW), p.arena_muted())
        }
    }

    fn phrase_card(&self, i: usize, live: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let desk = &self.phrases;
        let p = self.theme.palette;
        let current = i == desk.slot && !live;
        let drum = &self.workspace.arena.drum;
        let playing = drum.active_phrase() == Some(i as u64 + 1);
        let saved = desk.book.get(i);
        let dirty = !live && desk.work[i].changed;
        let (status, tone) = self.slot_status(i, live);
        let fg = if playing {
            p.arena_teal_bright()
        } else if current {
            p.arena_text()
        } else {
            p.arena_muted()
        };
        let bg = if playing {
            pad_tint(p.arena_well(), p.arena_teal_bright(), 0.12)
        } else if current {
            p.arena_control()
        } else {
            p.arena_well()
        };
        let border = if current {
            p.arena_teal_bright()
        } else if playing {
            pad_tint(bg, fg, 0.35)
        } else {
            p.arena_seam()
        };
        // Waveforms show the saved performance, never a pending disk write.
        let bars = saved
            .or_else(|| (!live).then(|| desk.work[i].phrase()).flatten())
            .map_or([0; 16], DrumPhrase::pattern);
        let weak = cx.weak_entity();
        v_flex()
            .id(("phrase-card", i))
            .flex_1()
            .min_w_0()
            .h_full()
            .justify_between()
            .px(px(if self.window_size.0 < 1150. { 8. } else { 11. }))
            .py(px(5.))
            .rounded(px(8.))
            .border_1()
            .border_color(to_gpui_rgb(border))
            .bg(to_gpui_rgb(bg))
            .when(!live && !desk.book.busy(), |v| {
                v.cursor_pointer()
                    .hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    .studio_menu(cx, move |m, _, cx| {
                        let Some(owner) = weak.upgrade() else {
                            return m;
                        };
                        Self::phrase_slot_menu(m, &owner, i, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_phrase(Edit::Select(i), window, cx);
                    }))
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(15.))
                            .text_color(to_gpui_rgb(fg))
                            .child(LETTERS[i]),
                    )
                    .when(dirty && (saved.is_some() || playing), |v| {
                        v.child(
                            div()
                                .size(px(5.))
                                .rounded(px(3.))
                                .bg(to_gpui_rgb(p.arena_amber_text())),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_right()
                            .truncate()
                            .text_size(crate::theme::compact_px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(tone))
                            .child(status),
                    ),
            )
            .child(self.phrase_bars(
                bars,
                if playing { drum.loop_step() } else { None },
                if saved.is_some() { fg } else { tone },
            ))
    }

    fn phrase_slot_menu(
        menu: PopupMenu,
        entity: &Entity<Self>,
        i: usize,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let desk = entity.read(cx);
        if !desk.editing_phrases() || desk.phrases.book.busy() {
            return menu;
        }
        let p = desk.theme.palette;
        let weak = entity.downgrade();
        let revision = desk.phrases.revision;
        let item = |button: PopupMenuItem, edit: Edit| {
            let weak = weak.clone();
            button.on_click(move |_, window, cx| {
                let _ = weak.update(cx, |v, cx| {
                    if revision != v.phrases.revision
                        || !v.editing_phrases()
                        || v.phrases.book.busy()
                    {
                        return;
                    }
                    if v.phrases.slot != i || v.phrases.page == Page::Borrow {
                        v.edit_phrase(Edit::Select(i), window, cx);
                    }
                    v.edit_phrase(edit, window, cx);
                });
            })
        };
        let active = desk.workspace.arena.drum.phrase_protected(i as u64 + 1);
        let dirty = desk.phrases.work[i].changed;
        let exists = desk.phrases.book.get(i).is_some();
        let writable = desk.phrases.book.writable() && !active;
        let show = desk.phrases.book.in_show();
        let heading = if show {
            crate::msg::performance::SHOW_PHRASE
        } else {
            crate::msg::performance::LOCAL_PHRASE
        };
        let mut menu = context_ui::panel(menu, p, desk.tr(heading), LETTERS[i]);
        menu = menu
            .item(item(
                context_ui::action(p, "icons/grid.svg", desk.tr(crate::msg::performance::EDIT_DRAFT), ""),
                Edit::Select(i),
            ))
            .item(item(
                context_ui::action(
                    p,
                    "icons/grid.svg",
                    desk.tr(if show {
                        crate::msg::performance::DRAFT_FROM_LOCAL
                    } else {
                        crate::msg::performance::DRAFT_FROM_SHOW
                    }),
                    LETTERS[i],
                )
                .disabled(desk.phrases.other_phrase(i).is_none()
                    || desk.phrases.other_phrase(i) == desk.phrases.work[i].phrase()),
                Edit::OtherBank,
            ))
            .item(item(
                context_ui::action(
                    p,
                    "icons/history.svg",
                    desk.tr(crate::msg::performance::RESTORE_SAVED_VERSION),
                    "",
                )
                .disabled(!exists || !dirty),
                Edit::Restore,
            ))
            .item(item(
                context_ui::action(
                    p,
                    "icons/history.svg",
                    desk.tr(crate::msg::performance::RECOVER_LAST_TAKE),
                    "",
                )
                .disabled(desk.phrases.last_take.is_none()),
                Edit::LastTake,
            ))
            .item(item(
                context_ui::action(p, "icons/minus.svg", desk.tr(crate::msg::performance::CLEAR_DRAFT), "")
                    .disabled(desk.phrases.work[i].phrase().is_none()),
                Edit::Empty,
            ));
        for (redo, label) in [
            (false, crate::msg::performance::UNDO_SHOW_PHRASE),
            (true, crate::msg::performance::REDO_SHOW_PHRASE),
        ] {
            if let Some(slot) = desk.phrases.book.history_slot(redo) {
                let protected = desk.workspace.arena.drum.phrase_protected(slot as u64 + 1);
                menu = menu.item(item(
                    context_ui::action(p, "icons/history.svg", desk.tr(label), LETTERS[slot])
                        .disabled(protected || desk.phrases.work[slot].changed),
                    Edit::ShowHistory(redo),
                ));
            }
        }
        if active {
            return menu.separator().item(
                context_ui::action(
                    p,
                    "icons/lock.svg",
                    desk.tr(crate::msg::performance::USE_SAVE_ANOTHER_SLOT),
                    "",
                )
                .disabled(true),
            );
        }
        menu.separator()
            .item(item(
                context_ui::action(
                    p,
                    "icons/check.svg",
                    if exists {
                        desk.tr(crate::msg::performance::REPLACE_SAVED_VERSION)
                    } else {
                        desk.tr(crate::msg::performance::SAVE_SLOT)
                    },
                    LETTERS[i],
                )
                .disabled(!dirty || !writable || desk.phrases.work[i].phrase().is_none()),
                Edit::Write(Write::Save(i)),
            ))
            .item(item(
                context_ui::danger(
                    p,
                    "icons/trash.svg",
                    desk.tr(if show {
                        crate::msg::performance::REMOVE_SHOW_PHRASE
                    } else {
                        crate::msg::performance::REMOVE_FAVORITE
                    }),
                    LETTERS[i],
                )
                .disabled(!exists || !writable),
                Edit::Write(Write::Delete(i)),
            ))
    }

    pub(in crate::gpui_app::drum) fn phrase_live_label(&self) -> String {
        let drum = &self.workspace.arena.drum;
        let active = drum.active_phrase();
        let next = drum.queued_phrase();
        let title = if let Some(i) = active {
            letter(Some(i))
        } else {
            self.tr(crate::msg::performance::TAKE_SURFACE)
        };
        if drum.phrase_fill_active() {
            let dest = if next.is_some() {
                letter(next)
            } else {
                self.tr(crate::msg::performance::TAKE)
            };
            format!("{} {title}  →  {dest}", self.tr(crate::msg::performance::FILL))
        } else if let Some(n) = next {
            if drum.queued_fill() {
                format!("{title}  →  {}  →  {title}", letter(Some(n)))
            } else {
                format!("{title}  →  {}", letter(Some(n)))
            }
        } else if let Some(step) = drum.loop_step() {
            if drum.loop_mode() == DrumLoopMode::Recording {
                format!("{}  {}/4", self.tr(crate::msg::performance::REC), step / 4 + 1)
            } else {
                format!("{title}  ·  {}/4", step / 4 + 1)
            }
        } else if self.auto_drum.enabled() {
            self.tr(crate::msg::performance::AUTO_FX).to_owned()
        } else if drum.loop_mode() == DrumLoopMode::Armed {
            self.tr(crate::msg::performance::ARMED).to_owned()
        } else {
            if self.glide_is_live() {
                self.tr(crate::msg::shared::GLIDE).to_owned()
            } else {
                self.tr(crate::msg::performance::LOOP_OFF).to_owned()
            }
        }
    }

    fn phrase_status_text(&self) -> (&'static str, Color) {
        let p = self.theme.palette;
        let desk = &self.phrases;
        let drum = &self.workspace.arena.drum;
        let now = Instant::now();
        let amber = p.arena_amber_text();
        if let Some((request, _)) = desk.confirm.filter(|(_, until)| *until > now) {
            return (
                if matches!(request, Write::Delete(_)) {
                    self.tr(if desk.book.in_show() {
                        crate::msg::performance::CONFIRM_REMOVE_SHOW_PHRASE
                    } else {
                        crate::msg::performance::CONFIRM_REMOVAL_ESC_CANCEL
                    })
                } else {
                    self.tr(crate::msg::performance::CONFIRM_REPLACEMENT_ESC_CANCEL)
                },
                amber,
            );
        }
        if let Some((msg, _)) = desk.note.filter(|(_, until)| *until > now) {
            return (msg, amber);
        }
        if let Some(err) = desk.book.error() {
            return (err.label(self.prefs.english), p.arena_red_text());
        }
        if self.stage_disconnected {
            return (
                self.tr(crate::msg::performance::CHECK_DISCONNECTED_OUTPUT),
                amber,
            );
        }
        if desk.page == Page::Glide {
            return (
                self.tr(crate::msg::performance::DRAG_PLAY_SHIFT_HALF_STRENGTH_RECALL),
                amber,
            );
        }
        if desk.page == Page::Borrow {
            if let Some(source) = desk.source.as_ref() {
                return (source.hint(self.prefs.english), p.arena_muted());
            }
        }
        if self.auto_drum.enabled() {
            return (
                self.tr(crate::msg::performance::STOP_AUTO_FX_PLAY_PHRASES),
                amber,
            );
        }
        if !self.drums_enabled() || self.workspace.arena.show_test_card {
            return (
                self.tr(crate::msg::performance::RESTORE_OUTPUT_BEFORE_PLAYING),
                amber,
            );
        }
        if self.gpu.phrase_auditioning() {
            return (
                self.tr(crate::msg::performance::PREVIEW_ONLY_PLAY_USES_SAVED_VERSION),
                amber,
            );
        }
        if desk
            .selected()
            .phrase()
            .is_some_and(|p| !drum.phrase_safe(p))
        {
            return (
                self.tr(crate::msg::performance::RED_ROWS_ARE_MANUAL_ONLY_ERASE),
                amber,
            );
        }
        if desk.selected().changed && desk.book.get(desk.slot).is_some() {
            return (
                self.tr(crate::msg::performance::PLAY_USES_SAVED_VERSION_SAVE_COPY),
                p.arena_muted(),
            );
        }
        let label = match desk.page {
            Page::Glide => self.tr(crate::msg::performance::PLAY_BY_DRAGGING_PAD),
            Page::Borrow => self.tr(crate::msg::performance::CLICK_MUTE_RIGHT_CLICK_SOLO_DRAFT),
            Page::Templates => self.tr(crate::msg::performance::PICK_GESTURE_THEN_PREVIEW),
            Page::Variations => self.tr(crate::msg::performance::ONLY_DRAFT_CHANGES_UNDO_ANYTIME),
            Page::Steps => self.tr(crate::msg::performance::DRAG_DRAW_RIGHT_CLICK_EDIT_CLICK),
        };
        (label, p.arena_muted())
    }

    fn phrase_shelf_controls(&self, cx: &mut Context<Self>) -> Div {
        let desk = &self.phrases;
        let slot = desk.slot;
        let name = LETTERS[slot];
        let drum = &self.workspace.arena.drum;
        let saved = desk.book.get(slot).is_some();
        let changed = desk.selected().changed;
        let live = drum.loop_mode() == DrumLoopMode::Playing;
        let old = desk
            .confirm
            .filter(|(_, until)| *until > Instant::now())
            .map(|c| c.0);
        let show_cancel = drum.queued_phrase().is_some() && !drum.phrase_fill_active();
        let play_label = if drum.active_phrase() == Some(slot as u64 + 1) {
            format!("{name}  {}", self.tr(crate::msg::performance::PLAYING))
        } else if drum.phrase_fill_active() {
            if drum.queued_phrase() == Some(slot as u64 + 1) {
                format!("{} {name}", self.tr(crate::msg::performance::BACK))
            } else {
                self.tr(crate::msg::performance::FILLING).to_owned()
            }
        } else if live {
            format!("{} {name}", self.tr(crate::msg::performance::NEXT_SURFACE_2))
        } else {
            format!("{} {name}", self.tr(crate::msg::performance::PLAY))
        };
        let play = self.phrase_action("phr-play", play_label, Transport::Start(slot, false), cx);
        let fill = self.phrase_action(
            "phr-fill",
            self.tr(crate::msg::performance::FILL_ONCE),
            Transport::Start(slot, true),
            cx,
        );
        let cancel = self.phrase_action(
            "phr-cancel",
            self.tr(crate::msg::performance::CANCEL_SWITCH),
            Transport::Cancel,
            cx,
        );
        let stop = self.phrase_action(
            "phr-stop",
            if self.auto_drum.enabled() {
                self.tr(crate::msg::performance::STOP_AUTO)
            } else {
                self.tr(crate::msg::shared::STOP)
            },
            Transport::Stop,
            cx,
        );
        let controls = h_flex()
            .w_full()
            .items_center()
            .gap(px(5.))
            .flex_shrink_0()
            .when(show_cancel, |v| v.child(cancel.w(px(173.)).px_0()))
            .when(!show_cancel, |v| {
                v.child(play.w(px(88.)).px_0())
                    .child(fill.w(px(80.)).px_0())
            })
            .child(self.phrase_break_key(cx))
            .child(
                stop.w(px(if self.auto_drum.enabled() && self.prefs.english {
                    72.
                } else {
                    59.
                }))
                .px_0(),
            )
            .child(div().flex_1().min_w_0());
        if desk.page == Page::Borrow {
            return controls.child(self.rhythm_compare(cx));
        }
        let target = desk.save_target();
        let request = old.unwrap_or_else(|| Write::Save(target.unwrap_or(slot)));
        let i = request.slot();
        let writable = desk.book.writable() && !drum.phrase_protected(i as u64 + 1);
        let enable = writable
            && (old.is_some()
                || (desk.selected().phrase().is_some() && (target.is_some() || changed)));
        let label = if desk.book.busy() {
            self.tr(crate::msg::shared::SAVING)
        } else if old.is_some() {
            if matches!(request, Write::Delete(_)) {
                self.tr(crate::msg::performance::REMOVE)
            } else {
                self.tr(crate::msg::shared::REPLACE_SURFACE)
            }
        } else if !saved && desk.book.in_show() {
            self.tr(crate::msg::performance::ADD_SHOW_PHRASE)
        } else if !saved {
            self.tr(crate::msg::shared::SAVE_SURFACE)
        } else if target.is_some() && changed {
            self.tr(crate::msg::shared::SAVE_AS)
        } else if target.is_some() {
            self.tr(crate::msg::performance::COPY)
        } else if changed {
            self.tr(crate::msg::shared::REPLACE)
        } else if desk.book.in_show() {
            self.tr(crate::msg::performance::IN_SHOW)
        } else {
            self.tr(crate::msg::performance::SAVED)
        };
        let p = self.theme.palette;
        let save = self
            .phrase_edit_key(
                "phr-save",
                format!("{label} {}", LETTERS[i]),
                Edit::Write(request),
                false,
                enable,
                cx,
            )
            .when(enable, |btn| {
                let ink = if old.is_some() {
                    p.arena_red_text()
                } else {
                    p.arena_teal_bright()
                };
                btn.text_color(to_gpui_rgb(ink))
                    .border_color(to_gpui_rgb(ink))
            });
        let weak = cx.weak_entity();
        controls
            .when(desk.book.error().is_some(), |v| {
                v.child(self.phrase_edit_key(
                    "phr-refresh",
                    self.tr(crate::msg::performance::RELOAD),
                    Edit::Refresh,
                    false,
                    !live,
                    cx,
                ))
            })
            .child(save)
            .child(
                self.keycap("phr-opts", "•••", false)
                    .h(px(if self.window_size.1 < 700. { 26. } else { 30. }))
                    .w(px(36.))
                    .px_0()
                    .studio_choice(cx, move |menu, _, cx| {
                        let Some(owner) = weak.upgrade() else {
                            return menu;
                        };
                        Self::phrase_slot_menu(menu, &owner, slot, cx)
                    }),
            )
    }
}

impl VoidCastStudioView {
    fn phrase_edit_tools(&self, cx: &mut Context<Self>) -> Div {
        let desk = &self.phrases;
        let drum = &self.workspace.arena.drum;
        let busy = matches!(
            drum.loop_mode(),
            DrumLoopMode::Armed | DrumLoopMode::Recording
        );
        let playing = matches!(
            drum.loop_mode(),
            DrumLoopMode::Playing | DrumLoopMode::Stopped
        );
        let has_last = desk.last_take.is_some() && (drum.active_phrase().is_some() || !playing);
        let source = if has_last {
            self.tr(crate::msg::performance::LAST_TAKE)
        } else {
            self.tr(crate::msg::performance::CAPTURE)
        };
        let can_recall = !busy && (has_last || playing);
        let active = desk.page;
        let audition = self.gpu.phrase_preview_step().is_some();
        let draft = desk.selected();
        let p = self.theme.palette;
        let marker = desk.work[desk.slot].changed;
        let undo = self.phrase_edit_key(
            "phr-undo",
            self.tr(crate::msg::shared::UNDO),
            Edit::Undo,
            false,
            draft.can_undo(),
            cx,
        );
        let redo = self.phrase_edit_key(
            "phr-redo",
            self.tr(crate::msg::shared::REDO),
            Edit::Redo,
            false,
            draft.can_redo(),
            cx,
        );
        h_flex()
            .w_full()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(
                div()
                    .mr(px(4.))
                    .text_size(crate::theme::compact_px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(if marker {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    }))
                    .child(format!(
                        "{} {}",
                        self.tr(crate::msg::performance::DRAFT_GROOVE),
                        LETTERS[desk.slot]
                    )),
            )
            .child(self.phrase_edit_key(
                "phr-capture",
                source,
                Edit::Capture,
                false,
                can_recall,
                cx,
            ))
            .child(self.phrase_edit_key(
                "phr-inspiration",
                self.tr(crate::msg::performance::PRESETS),
                if active == Page::Templates {
                    Edit::Back
                } else {
                    Edit::Templates
                },
                active == Page::Templates,
                true,
                cx,
            ))
            .child(self.phrase_edit_key(
                "phr-vary",
                self.tr(crate::msg::performance::VARIATIONS),
                if active == Page::Variations {
                    Edit::Back
                } else {
                    Edit::Variations
                },
                active == Page::Variations,
                draft.phrase().is_some(),
                cx,
            ))
            .child(self.phrase_edit_key(
                "phr-borrow",
                self.tr(crate::msg::shared::BORROW),
                if active == Page::Borrow {
                    Edit::Back
                } else {
                    Edit::Borrow
                },
                active == Page::Borrow,
                true,
                cx,
            ))
            .child(div().flex_1().min_w_0())
            .when(active == Page::Steps, |r| r.child(undo).child(redo))
            .when(active != Page::Steps, |r| {
                r.child(self.phrase_edit_key(
                    "phr-back",
                    self.tr(crate::msg::performance::STEPS),
                    Edit::Back,
                    false,
                    true,
                    cx,
                ))
            })
            .child(
                self.phrase_edit_key(
                    "phr-try",
                    if audition {
                        self.tr(crate::msg::performance::END_PREVIEW)
                    } else {
                        self.tr(crate::msg::performance::PREVIEW)
                    },
                    Edit::Audition,
                    false,
                    audition || desk.monitor_phrase().is_some(),
                    cx,
                )
                .text_color(to_gpui_rgb(p.arena_amber_text()))
                .border_color(to_gpui_rgb(pad_tint(
                    p.arena_control(),
                    p.arena_amber_text(),
                    if audition { 1. } else { 0.55 },
                )))
                .when(audition, |b| {
                    b.bg(to_gpui_rgb(pad_tint(
                        p.arena_well(),
                        p.arena_amber_text(),
                        0.18,
                    )))
                }),
            )
    }

    fn phrase_bottom(&self, cx: &mut Context<Self>) -> Div {
        let (msg, color) = self.phrase_status_text();
        let mut footer = h_flex()
            .w_full()
            .gap(px(4.))
            .items_center()
            .flex_shrink_0()
            .h(px(if self.window_size.1 < 700. { 26. } else { 30. }));
        if self.phrases.page == Page::Steps {
            for (v, id, zh, en) in [
                (SOFT, "phr-soft", crate::msg::performance::SOFT.0, crate::msg::performance::SOFT.1),
                (MEDIUM, "phr-mid", crate::msg::shared::MID.0, crate::msg::shared::MID.1),
                (HARD, "phr-hard", crate::msg::performance::HARD.0, crate::msg::performance::HARD.1),
            ] {
                footer = footer.child(
                    self.phrase_edit_key(
                        id,
                        self.t(zh, en),
                        Edit::Velocity(v),
                        self.phrases.ink == v,
                        true,
                        cx,
                    )
                    .px(px(6.))
                    .min_w(px(32.)),
                );
            }
        }
        footer.child(
            div()
                .flex_1()
                .min_w_0()
                .ml(px(5.))
                .truncate()
                .text_color(to_gpui_rgb(color))
                .text_size(crate::theme::compact_px(11.5))
                .child(msg),
        )
    }

    pub(in crate::gpui_app) fn render_phrase_studio(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let width = self.window_size.0;
        let short = self.window_size.1 < 700. || self.beginner_practice;
        let dock = (width * 0.60).clamp(590., 1150.);
        let mut cards = h_flex()
            .w_full()
            .gap(px(6.))
            .items_center()
            .h(px(if short { 50. } else { 60. }))
            .flex_shrink_0();
        for i in 0..4 {
            cards = cards.child(self.phrase_card(i, false, cx));
        }
        let mut banks = h_flex().items_center().gap(px(2.)).flex_shrink_0();
        for (show, id, label) in [
            (true, "phr-bank-show", crate::msg::performance::PHRASE_BANK_SHOW),
            (false, "phr-bank-local", crate::msg::performance::PHRASE_BANK_LOCAL),
        ] {
            let current = self.phrases.book.in_show() == show;
            let label = self.tr(label);
            let text = if !current && self.phrases.hidden_drafts() != 0 {
                format!("{label} •")
            } else {
                label.to_owned()
            };
            banks = banks.child(
                self.phrase_edit_key(id, text, Edit::Bank(show), current, true, cx)
                    .px(px(6.))
            );
        }
        let section = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .text_size(crate::theme::ui_px(16.))
                    .font_weight(FontWeight::BOLD)
                    .child(self.tr(crate::msg::shared::PHRASES)),
            )
            .child(banks)
            .when(dock >= 680., |v| v.child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(format!("{:.1} BPM", self.workspace.arena.bpm)),
            ))
            .child(
                div()
                    .w(px(1.))
                    .h(px(15.))
                    .bg(to_gpui_rgb(p.arena_control())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .text_size(crate::theme::compact_px(12.))
                    .child(format!(
                        "{}  ·  {}",
                        self.tr(crate::msg::shared::PROGRAM_SURFACE),
                        self.phrase_live_label()
                    )),
            )
            .child(self.glide_toggle(false, cx))
            .child(self.phrase_edit_key(
                "phr-dismiss",
                self.tr(crate::msg::performance::BACK_ESC),
                Edit::Dismiss,
                false,
                true,
                cx,
            ));
        let editor = match self.phrases.page {
            Page::Steps => self.phrase_grid(cx),
            Page::Borrow => self.source_panel(cx),
            Page::Glide => self.glide_surface(cx),
            Page::Templates => self.phrase_picker(false, cx),
            Page::Variations => self.phrase_picker(true, cx),
        };
        let body = v_flex()
            .h_full()
            .w(px(dock))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_panel()))
            .px(px(if dock < 680. { 10. } else { 16. }))
            .py(px(if short { 7. } else { 13. }))
            .gap(px(if short { 5. } else { 9. }))
            .child(section)
            .child(cards)
            .child(self.phrase_shelf_controls(cx))
            .child(
                div()
                    .w_full()
                    .h(px(1.))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.arena_control())),
            )
            .child(self.phrase_edit_tools(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(editor),
            )
            .child(self.phrase_bottom(cx));
        h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .items_start()
            .gap(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_col1_monitors(width - dock - 2., cx)),
            )
            .child(body)
    }

    pub(in crate::gpui_app) fn render_phrase_live(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let has_slots = (0..4).any(|i| self.phrases.book.get(i).is_some());
        let drum = &self.workspace.arena.drum;
        let active = drum.loop_mode() == DrumLoopMode::Playing;
        let next = drum.queued_phrase().is_some() && !drum.phrase_fill_active();
        let dismiss = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.dismiss_phrases();
            this.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
        };
        let title = h_flex()
            .items_center()
            .gap(px(7.))
            .w_full()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(crate::theme::ui_px(15.))
                    .child(self.tr(if self.phrases.book.in_show() {
                        crate::msg::performance::SHOW_PHRASE
                    } else {
                        crate::msg::performance::LOCAL_PHRASE
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(crate::theme::compact_px(13.))
                    .child(format!(
                        "{}  ·  {}",
                        self.tr(crate::msg::shared::PROGRAM_SURFACE),
                        self.phrase_live_label()
                    )),
            )
            .child(self.glide_toggle(true, cx))
            .when(next, |v| {
                v.child(self.phrase_action(
                    "phr-live-cancel",
                    self.tr(crate::msg::performance::CANCEL),
                    Transport::Cancel,
                    cx,
                ))
            })
            .child(self.phrase_break_key(cx))
            .child(self.phrase_action(
                "phr-live-stop",
                if self.auto_drum.enabled() {
                    self.tr(crate::msg::performance::STOP_AUTO)
                } else {
                    self.tr(crate::msg::shared::STOP)
                },
                Transport::Stop,
                cx,
            ))
            .child(
                self.keycap("phr-live-close", "×", false)
                    .w(px(38.))
                    .h(px(36.))
                    .text_size(px(17.))
                    .on_click(cx.listener(move |this, _, window, cx| dismiss(this, window, cx))),
            );
        let mut row = h_flex().w_full().items_center().gap(px(6.));
        for (i, letter) in LETTERS.into_iter().enumerate() {
            let play = if drum.active_phrase() == Some(i as u64 + 1) {
                format!("{letter}  {}", self.tr(crate::msg::performance::PLAYING))
            } else if drum.queued_phrase() == Some(i as u64 + 1) {
                if drum.phrase_fill_active() {
                    format!("{} {letter}", self.tr(crate::msg::performance::BACK))
                } else {
                    self.tr(crate::msg::shared::QUEUED).to_owned()
                }
            } else if active {
                format!("{} {letter}", self.tr(crate::msg::performance::NEXT_SURFACE))
            } else {
                format!("{} {letter}", self.tr(crate::msg::performance::PLAY))
            };
            row = row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(51.))
                            .child(self.phrase_card(i, true, cx)),
                    )
                    .child(
                        self.phrase_action(
                            format!("live-play-{i}"),
                            play,
                            Transport::Start(i, false),
                            cx,
                        )
                        .w_full(),
                    )
                    .child(
                        self.phrase_action(
                            format!("live-fill-{i}"),
                            self.tr(crate::msg::performance::FILL_ONCE),
                            Transport::Start(i, true),
                            cx,
                        )
                        .w_full(),
                    ),
            );
        }
        let note = if self.glide_is_live() {
            row = self.glide_surface(cx);
            if self.glide_choosing() {
                self.tr(crate::msg::performance::CLICK_LETTER_CHOOSE_PAD_SILENTLY_ESC)
            } else {
                self.tr(crate::msg::performance::DRAG_PLAY_PROGRAM_CLICK_SIDE_CHANGE)
            }
        } else if !has_slots {
            self.tr(crate::msg::performance::SAVE_FOUR_BEAT_PHRASE_STUDIO_FIRST)
        } else if self.auto_drum.enabled() {
            self.tr(crate::msg::performance::STOP_AUTO_FX_FIRST)
        } else if drum.phrase_fill_active() {
            self.tr(crate::msg::performance::RETURNING_AT_NEXT_DOWNBEAT)
        } else {
            self.tr(crate::msg::performance::FILL_PLAYS_FOUR_BEATS_THEN_RETURNS)
        };
        let panel = v_flex()
            .id("phrase-live-panel")
            .w(px(546.))
            .gap(px(10.))
            .p(px(11.))
            .rounded(px(13.))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .shadow_lg()
            .bg(to_gpui_rgb(p.arena_panel()))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(title)
            .child(row)
            .child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(note),
            );
        // The outside shield ends before both the top emergency controls
        // and the live pads. A dismissal cannot launch the clip behind it.
        div()
            .id("phrase-live-shield")
            .absolute()
            .top(px(120.))
            .left_0()
            .right_0()
            .bottom(px(self.strip_height()))
            .flex()
            .items_end()
            .justify_end()
            .p(px(8.))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| dismiss(this, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| dismiss(this, window, cx)),
            )
            .child(panel)
    }

    /// Replace the tiny status legend, not the record/stop target.
    pub(in crate::gpui_app::drum) fn phrase_entry(
        &self,
        bank: PadBank,
        readout: Div,
        idle: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let open = self.phrases.surface != Surface::Closed;
        let ready =
            !open && self.workspace.mode == StudioMode::Authoring && self.phrase_recall_ready();
        let can_open = self.capture_path.is_none() && self.phrase_surface_allowed();
        let help = if self.workspace.mode == StudioMode::OnAir {
            self.tr(crate::msg::performance::J_OPENS_SAVED_PHRASES_GLIDE_PADS)
        } else if ready {
            self.tr(crate::msg::performance::J_PHRASES_SHIFT_J_RECALL_LAST)
        } else {
            self.tr(crate::msg::performance::J_PHRASES_RIGHT_CLICK_ACTIONS)
        };
        let weak = cx.weak_entity();
        let id = match bank {
            PadBank::Rack => "phrase-rack",
            PadBank::Live => "phrase-live",
            PadBank::Jam => "phrase-jam",
        };
        let shortcut = idle && can_open && !open;
        let live_strip = bank == PadBank::Live;
        h_flex()
            .id(id)
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(3.))
            .min_h(px(if bank == PadBank::Live { 28. } else { 22. }))
            .px(px(4.))
            .when(live_strip, |el| el.px(px(8.)).gap(px(5.)))
            .rounded(px(5.))
            .bg(to_gpui_rgb(if open {
                p.arena_control()
            } else {
                p.arena_well()
            }))
            .when(can_open, |btn| {
                btn.cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .studio_menu(cx, move |menu, _, cx| {
                        let Some(owner) = weak.upgrade() else {
                            return menu;
                        };
                        Self::phrase_entry_menu(menu, &owner, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_phrases(window, cx)))
            })
            .when(can_open && !open && self.surface_hints(), |el| {
                el.tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(help).build(w, cx))
            })
            .child(readout)
            .when(shortcut, |el| {
                el.child(
                    div()
                        .flex_none()
                        .rounded(px(4.))
                        .px(px(4.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(11.))
                        .bg(to_gpui_rgb(p.arena_control()))
                        .text_color(to_gpui_rgb(if ready {
                            p.arena_amber_text()
                        } else {
                            p.arena_text()
                        }))
                        .child("J"),
                )
            })
            .when(ready && !idle, |el| {
                el.child(
                    div()
                        .flex_none()
                        .size(px(5.))
                        .rounded(px(3.))
                        .bg(to_gpui_rgb(p.arena_amber_text())),
                )
            })
            .when(!live_strip || (!shortcut && can_open), |el| {
                el.child(icon_svg(
                    if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-up.svg"
                    },
                    px(12.),
                    p.arena_muted(),
                ))
            })
    }
}
