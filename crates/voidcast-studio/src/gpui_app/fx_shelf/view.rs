use super::command::{CardButton, Hit, Op};
use super::*;
use crate::theme::compact_px;

fn row() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .flex_wrap()
}

// GPUI can cache a truncated run from the first, zero-width flex measure.
// Clip the actual glyphs instead; expanded cards always show the full text.
pub(super) fn shelf_caption(text: &str, pane: f32, em: f32, open: bool) -> String {
    if open {
        return text.to_owned();
    }
    // Inspector seam and insets, list padding, row border, name padding and
    // the separate More hit target. Keep a readable prefix during a resize.
    let reserved = 2. + 12. + 10. + 2. + 14. + 2. + 54.;
    layer_strip::pad_caption(text, (pane - reserved).max(96.), em)
}

impl VoidCastStudioView {
    fn shelf_pane_width(&self) -> f32 {
        // The full-height editor splits the two FX columns evenly.
        if let Some(width) = self.expanded_fx_width() {
            return width;
        }
        let screen = self.window_size.0;
        let mut plan = self.prefs.dock_plan(screen);
        self.include_transient_browser(&mut plan.layout);
        let panel = if plan.tabs { Panel::Clip } else { Panel::Mixer };
        plan.layout
            .sizes(screen)
            .into_iter()
            .find(|(kind, _)| *kind == panel)
            .map_or(panel.min_width(), |(_, width)| width)
    }

    fn shelf_btn(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        on: bool,
    ) -> gpui::Stateful<Div> {
        self.keycap(id, text, on)
            .px(px(6.))
            .h(px(25.))
            .text_size(compact_px(11.))
    }

    fn shelf_note(&self, label: impl Into<SharedString>) -> Div {
        self.body_text(label)
            .text_size(compact_px(11.))
            .whitespace_normal()
            .min_w_0()
    }

    fn rack_summary(&self, rack: &Rack) -> String {
        rack.iter()
            .map(|s| {
                let title = self
                    .desk_copy()
                    .browser_effects
                    .get(usize::from(s.kind_id))
                    .map_or("FX", |(title, ..)| *title);
                let title = if self.locale == Locale::ZhCn {
                    title.split_whitespace().next().unwrap_or(title)
                } else {
                    title
                };
                if s.bypassed {
                    format!("({title})")
                } else {
                    title.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" › ")
    }

    fn target_title(&self, target: FxTarget) -> String {
        match target {
            FxTarget::Program => self.tr(crate::msg::shared::PROGRAM).into(),
            FxTarget::Preview => self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW).into(),
            FxTarget::Layer(track) => format!("L{}", track + 1),
            FxTarget::Clip { layer, column, .. } => format!(
                "L{} · {} {:02}",
                track_index_for_layer(usize::from(layer)).unwrap_or_default() + 1,
                self.tr(crate::msg::shared::CLIP),
                column % DECK_COLUMNS + 1
            ),
        }
    }

    pub(in crate::gpui_app) fn fx_name_panel(&self, cx: &mut Context<Self>) -> Div {
        let panel = v_flex().w_full().min_w_0().flex_shrink_0().p(px(6.));
        let Some(form) = self.fx_shelf.name.as_ref() else {
            return panel;
        };
        if self.fx_shelf.io {
            return panel.child(self.shelf_note(self.tr(crate::msg::effects::SAVING_PRESET)));
        }
        let valid = self.fx_browser.presets
            && self.workspace.arena.sec_fx
            && form.draft.matches(self.fx_scope, &self.workspace);
        let text = match form.draft.source {
            Some(source) => format!(
                "{} · {}",
                self.tr(crate::msg::effects::SAVE_LIBRARY),
                self.target_title(source)
            ),
            None => self
                .tr(crate::msg::effects::SAVE_COPY_NO_CHANGE_OUTPUT)
                .into(),
        };
        let back = form.field.input.clone();
        let save = back.clone();
        let mut body = panel
            .gap(px(6.))
            .child(self.shelf_note(text))
            .child(Input::new(&form.field.input).small().w_full());
        if !valid {
            body =
                body.child(self.shelf_note(
                    self.tr(crate::msg::effects::RACK_CHANGED_CANCEL_RETRY),
                ));
        }
        body.child(
            row()
                .child(
                    self.shelf_btn("rack-save-back", self.tr(crate::msg::shared::CANCEL), false)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.owns_fx_name(&back) {
                                return;
                            }
                            this.fx_shelf.name = None;
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                )
                .when(valid, |r| {
                    r.child(
                        self.shelf_btn("rack-save-ok", self.tr(crate::msg::shared::SAVE), true)
                            .on_click(cx.listener(move |this, _, w, c| {
                                if this.owns_fx_name(&save) {
                                    this.submit_fx_name(w, c);
                                }
                            })),
                    )
                }),
        )
        .child(self.shelf_note(self.rack_summary(&form.draft.rack)))
    }

    fn review_preset(
        &self,
        check: &Confirmation,
        target: FxTarget,
        key: Key,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let remove = check.action == Action::Remove;
        let ready = self.shelf_editable(key)
            && check.current(key, target, &self.workspace, self.fx_library.entries())
            && (remove || self.shelf_gate(target, key).allowed());
        let live = matches!(target, FxTarget::Layer(_) | FxTarget::Clip { .. });
        let warning = if !ready {
            self.tr(crate::msg::effects::TARGET_PRESET_CHANGED_NO_CHANGES)
            .into()
        } else if remove {
            self.tr(crate::msg::effects::REMOVE_FROM_LIBRARY_EXPORTED_FILES_STAY)
            .into()
        } else if live {
            format!(
                "{} · {} FX → {} FX\n{}",
                self.target_title(target),
                check.before.len(),
                check.card.rack.len(),
                self.tr(crate::msg::effects::REPLACES_RACK_IMMEDIATELY_WITHOUT_PREVIEW)
            )
        } else {
            self.tr(crate::msg::effects::PREVIEW_ONLY_PROGRAM_STAYS_UNCHANGED)
            .into()
        };
        let label = if remove {
            self.tr(crate::msg::effects::REMOVE)
        } else if live {
            self.tr(crate::msg::effects::REPLACE_NOW)
        } else {
            self.tr(crate::msg::effects::PREVIEW)
        };
        let revision = self.fx_shelf.revision;
        let reviewing = !check.ready(1, Instant::now());
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .child(
                self.shelf_note(warning)
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            )
            .child(
                self.shelf_note(check.card.name(self.locale).to_owned())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text())),
            )
            .child(self.shelf_note(self.rack_summary(&check.card.rack)))
            .when(!remove && check.card.strobe(), |body| {
                body.child(
                    self.shelf_note(self.tr(crate::msg::effects::CONTAINS_STROBE))
                        .text_color(to_gpui_rgb(p.arena_red_text())),
                )
            })
            .child(
                row()
                    .child(
                        self.shelf_btn("rack-back", self.tr(crate::msg::shared::CANCEL), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fx_shelf.confirm = None;
                                cx.notify();
                            })),
                    )
                    .when(ready, |r| {
                        r.child(
                            self.shelf_btn("rack-accept", label, false)
                                .text_color(to_gpui_rgb(p.arena_red_text()))
                                .when(reviewing, |button| button.opacity(0.5))
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, _, cx| {
                                        this.confirm_fx(
                                            target,
                                            key,
                                            revision,
                                            event.click_count(),
                                            cx,
                                        );
                                    },
                                )),
                        )
                    }),
            )
    }

    fn shelf_filters(&self, cx: &mut Context<Self>) -> Div {
        let shelf = &self.fx_shelf;
        let mut tabs = row();
        for (local, label) in [
            (false, self.tr(crate::msg::effects::FACTORY)),
            (true, self.tr(crate::msg::effects::MY_PRESETS)),
        ] {
            tabs = tabs.child(
                self.shelf_btn(format!("rack-local-{local}"), label, shelf.local == local)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.fx_shelf.local != local {
                            this.fx_shelf.local = local;
                            this.fx_shelf.reset_list();
                            this.focus_handle.focus(w);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut body = v_flex().w_full().gap(px(4.)).child(
            tabs.child(
                self.shelf_btn("rack-search", self.tr(crate::msg::shared::FIND), shelf.query.is_some())
                    .on_click(cx.listener(|this, _, w, cx| this.shelf_search(w, cx))),
            ),
        );
        if let Some(field) = &shelf.query {
            body = body.child(self.browser_filter_for(&field.input));
        }
        body
    }

    fn shelf_pager(&self, page: usize, pages: usize, gate: Gate, cx: &mut Context<Self>) -> Div {
        let group = self.fx_shelf.group;
        let owner = cx.weak_entity();
        let choices = Group::ALL.map(|g| (g, g.label(self)));
        let mut bar = row().justify_between().child(
            self.shelf_btn("rack-group", format!("{} ▾", group.label(self)), false)
                .studio_choice(cx, move |mut menu, _, _| {
                    for (g, label) in choices {
                        let owner = owner.clone();
                        menu = menu.item(PopupMenuItem::new(label).checked(group == g).on_click(
                            move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    this.fx_shelf.group = g;
                                    this.fx_shelf.navigate(0, None);
                                    this.focus_handle.focus(window);
                                    cx.notify();
                                });
                            },
                        ));
                    }
                    menu
                }),
        );
        if gate.allowed() {
            let label = if gate == Gate::Preview {
                self.tr(crate::msg::effects::CLICK_PREVIEW)
            } else {
                self.tr(crate::msg::effects::MORE_REPLACE)
            };
            bar = bar.child(self.shelf_note(label).whitespace_nowrap().flex_shrink_0());
        }
        if pages > 1 {
            let mut controls = h_flex().items_center().gap(px(4.));
            for (next, label) in [(false, "‹"), (true, "›")] {
                if next {
                    controls = controls.child(self.shelf_note(format!("{} / {pages}", page + 1)));
                }
                let dst = if next {
                    (page + 1) % pages
                } else {
                    (page + pages - 1) % pages
                };
                controls = controls.child(
                    self.shelf_btn(format!("rack-step-{next}"), label, false)
                        .w(px(26.))
                        .text_size(px(17.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.fx_shelf.navigate(dst, None);
                            cx.notify();
                        })),
                );
            }
            bar = bar.child(controls);
        }
        bar
    }

    fn shelf_item(
        &self,
        target: FxTarget,
        key: Key,
        card: &Card,
        gate: Gate,
        pane: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let id = card.id;
        let open = self.fx_shelf.detail == Some(id);
        let selected = target == FxTarget::Preview
            && self
                .fx_shelf
                .trial
                .as_ref()
                .is_some_and(|trial| trial.selected(&self.workspace, card));
        let hit = Hit::new(target, key, gate, self.fx_shelf.revision, card);
        let accent = if selected {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        let title_em = compact_px(12.);
        let info_em = compact_px(11.);
        let title = div()
            .w_full()
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(title_em)
            .text_color(to_gpui_rgb(if selected || open {
                accent
            } else {
                p.arena_text()
            }))
            .when(open, |s| s.whitespace_normal())
            .when(!open, |s| s.whitespace_nowrap().overflow_hidden())
            .child(shelf_caption(
                card.name(self.locale),
                pane,
                f32::from(title_em),
                open,
            ));
        let status = match gate {
            Gate::Queued if selected => self.tr(crate::msg::effects::QUEUED),
            Gate::Compare if selected => self.tr(crate::msg::effects::COMPARING_VIEW),
            _ if selected => self.tr(crate::msg::effects::PREVIEWING),
            _ if card.strobe() => self.tr(crate::msg::effects::STROBE),
            _ => "",
        };
        let usage = format!(
            "{status}{} FX · {}",
            card.rack.len(),
            card.usage(self.locale)
        );
        let info = div()
            .w_full()
            .min_w_0()
            .text_size(info_em)
            .text_color(to_gpui_rgb(if selected || card.strobe() {
                p.arena_amber_text()
            } else {
                p.arena_muted()
            }))
            .when(open, |s| s.whitespace_normal())
            .when(!open, |s| s.whitespace_nowrap().overflow_hidden())
            .child(shelf_caption(&usage, pane, f32::from(info_em), open));
        let name = v_flex()
            .id(SharedString::from(format!("rack-name-{id:?}")))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .px(px(7.))
            .py(px(4.))
            .gap(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .child(title)
            .child(info)
            .card_op(&hit, Op::title(gate), cx);
        let more = h_flex()
            .id(SharedString::from(format!("rack-more-{id:?}")))
            .flex_shrink_0()
            .min_w(px(48.))
            .h(px(34.))
            .items_center()
            .justify_center()
            .px(px(7.))
            .rounded(px(4.))
            .text_size(compact_px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(to_gpui_rgb(p.arena_teal_bright()))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .child(if open {
                self.tr(crate::msg::effects::LESS)
            } else {
                self.tr(crate::msg::effects::MORE)
            })
            .card_op(&hit, Op::Details, cx);
        let mut item = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .border_l_2()
            .border_color(to_gpui_rgb(if selected || open {
                accent
            } else {
                p.arena_seam()
            }))
            .when(open || selected, |s| s.bg(to_gpui_rgb(p.arena_header())))
            .studio_menu(cx, hit.menu(cx))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(2.))
                    .child(name)
                    .child(more),
            );
        if !open {
            return item;
        }
        item = item.child(
            self.shelf_note(self.rack_summary(&card.rack))
                .w_full()
                .px(px(7.))
                .pb(px(5.))
                .text_color(to_gpui_rgb(p.arena_text())),
        );
        if self.shelf_editable(key) {
            let mut actions = row().px(px(5.)).pb(px(5.));
            if gate == Gate::Live {
                actions = actions.child(
                    self.shelf_btn("rack-replace", self.tr(crate::msg::effects::REPLACE), false)
                        .card_op(&hit, Op::Use, cx),
                );
            }
            actions = actions
                .child(
                    self.shelf_btn("rack-copy", self.tr(crate::msg::effects::SAVE_COPY_VIEW), false)
                        .card_op(&hit, Op::Copy, cx),
                )
                .child(
                    self.shelf_btn(
                        "rack-export",
                        self.tr(crate::msg::effects::EXPORT_VOIDFX),
                        false,
                    )
                    .card_op(&hit, Op::Export, cx),
                );
            if matches!(id, Id::Local(_)) {
                actions = actions.child(
                    self.shelf_btn("rack-remove", self.tr(crate::msg::effects::REMOVE_VIEW), false)
                        .text_color(to_gpui_rgb(p.arena_red_text()))
                        .card_op(&hit, Op::Remove, cx),
                );
            }
            item = item.child(actions);
        }
        item
    }

    pub(super) fn render_shelf(&self, target: FxTarget, key: Key, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let shelf = &self.fx_shelf;
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p(px(5.))
            .gap(px(4.))
            .rounded(px(7.))
            .bg(to_gpui_rgb(p.arena_well()));
        if shelf.io {
            return body.child(self.shelf_note(self.tr(crate::msg::effects::WORKING_PRESETS)));
        }
        if self.fx_name_pending() {
            return self.fx_name_panel(cx);
        }
        if let Some(confirm) = &shelf.confirm {
            return body.child(self.review_preset(confirm, target, key, cx));
        }
        body = body.child(self.shelf_filters(cx));
        let gate = self.shelf_gate(target, key);
        let note = match gate {
            Gate::Locked => Some(self.tr(crate::msg::effects::SWITCHING_LOCKED)),
            Gate::KeepDraft => Some(self.tr(crate::msg::effects::PREVIEW_KEPT_APPLY_CANCEL_TRY_ANOTHER)),
            Gate::Queued => Some(self.tr(crate::msg::effects::PREVIEW_QUEUED_SWITCHING_LOCKED)),
            Gate::Compare => Some(self.tr(crate::msg::effects::COMPARING_PREVIEW_KEPT)),
            Gate::Preview | Gate::Live => None,
        };
        if let Some(note) = note {
            body = body.child(self.shelf_note(note));
        }
        let query = shelf
            .query
            .as_ref()
            .map(|f| f.input.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let cards = shelf
            .entries(&self.fx_library)
            .iter()
            .filter(|it| it.matches(shelf.group, &query))
            .collect::<Vec<_>>();
        let (page, pages) = page_bounds(cards.len(), shelf.page);
        body = body.child(self.shelf_pager(page, pages, gate, cx));
        let pane = self.shelf_pane_width();
        for card in cards.iter().skip(page * PAGE).take(PAGE) {
            body = body.child(self.shelf_item(target, key, card, gate, pane, cx));
        }
        if cards.is_empty() {
            let text = if shelf.local && self.fx_library.load_error().is_some() {
                self.tr(crate::msg::effects::CANNOT_READ_LIBRARY_REFRESH_RETRY)
            } else if shelf.local && self.fx_library.entries().is_empty() {
                self.tr(crate::msg::effects::NO_SAVED_PRESETS_YET)
            } else {
                self.tr(crate::msg::effects::NO_MATCHING_PRESETS)
            };
            body = body.child(self.shelf_note(text));
        }
        if self.shelf_editable(key) {
            let mut actions = row().pt(px(2.));
            if target
                .rack(&self.workspace)
                .is_some_and(|rack| !rack.is_empty())
            {
                let label = format!("{} {}", self.tr(crate::msg::shared::SAVE), self.target_title(target));
                actions = actions.child(self.shelf_btn("rack-store", label, false).on_click(
                    cx.listener(move |this, _, w, cx| {
                        let Some(rack) = target.rack(&this.workspace).cloned() else {
                            return;
                        };
                        let name = next_fx_name(
                            this.tr(crate::msg::effects::MY_FX_RACK),
                            this.fx_library.entries(),
                        );
                        this.shelf_name(key, Some(target), rack, name, w, cx);
                    }),
                ));
            }
            if shelf.local {
                actions = actions
                    .child(
                        self.shelf_btn(
                            "rack-import",
                            self.tr(crate::msg::effects::IMPORT_VOIDFX),
                            false,
                        )
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.import_voidfx(key, w, cx)),
                        ),
                    )
                    .child(
                        self.shelf_btn("rack-refresh", self.tr(crate::msg::shared::REFRESH), false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.shelf_editable(key) {
                                    this.shelf_write(transfer::Change::Reload, cx);
                                }
                            })),
                    );
            }
            body = body.child(actions);
        }
        body
    }
}
