//! F7 keeps source IDs stable even when a ranked page or a filtered team
//! feed is shown. A result changes only the inspector, never Preview/Program.
use super::*;
use crate::community::discovery::{Lanes, Query, can_replace, empty_target};

// Recheck the same four pads when presenting the confirmation and on click.
// Replacing a file with the same path still changes the column's identity.
fn replacement_target(ws: &StudioWorkspace) -> Option<Column> {
    let col = selected_column(ws)?;
    if !can_replace(ws, col) || first_empty_column_in(ws, col..col + 1).is_some() {
        return None;
    }
    ws.column_at(col).ok()
}

impl Exchange {
    fn card(&self, index: usize) -> Option<&Card> {
        if self.tab == Tab::Team {
            self.team_index.get(index)
        } else {
            self.library.card(index)
        }
    }

    pub(super) fn find(&self, text: &str, lanes: Lanes) -> Vec<usize> {
        let query = Query::parse(text);
        let team = self.tab == Tab::Team;
        let items = if team {
            self.feed.as_slice()
        } else {
            self.library.entries()
        };
        let mut ids = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if (self.tab == Tab::Saved && self.library.is_builtin(i))
                    || (self.tab == Tab::Favorites && !self.library.is_favorite(i))
                    || !query.matches(self.card(i)?, item)
                {
                    return None;
                }
                Some(i)
            })
            .collect::<Vec<_>>();
        if let Some(reference) = &self.reference {
            ids.sort_by_cached_key(|&i| {
                self.card(i)
                    .map(|card| reference.rank(&items[i], card, lanes.count()))
            });
        }
        ids
    }

    pub(super) fn index_team(&mut self) {
        self.team_index = self.feed.iter().map(Card::new).collect();
    }

    fn select(&mut self, index: usize) {
        self.writes.detach();
        self.selected = index;
        self.confirm = None;
        self.zoom = None;
    }
}

fn page_slice(ids: &[usize], selected: usize, limit: usize) -> (&[usize], usize) {
    let start = ids.iter().position(|&i| i == selected).unwrap_or_default() / limit * limit;
    (&ids[start..(start + limit).min(ids.len())], start)
}

impl VoidCastStudioView {
    fn switch_look_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let x = &mut self.exchange;
        x.tab = tab;
        x.reference = None;
        x.select(0);
        x.query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus_handle.focus(window);
        cx.notify();
    }

    fn look_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let x = &self.exchange;
        let mut tabs = h_flex().w_full().flex_shrink_0().gap(px(5.)).items_center();
        for (i, (tab, label)) in [
            (Tab::All, self.tr(crate::msg::shared::LOCAL_BROWSE)),
            (Tab::Saved, self.tr(crate::msg::exchange::MINE)),
            (Tab::Favorites, self.tr(crate::msg::exchange::FAVORITES)),
            (Tab::Team, self.tr(crate::msg::exchange::TEAM_HUB)),
            (Tab::Create, self.tr(crate::msg::exchange::FROM_COLUMN)),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                self.keycap(format!("look-tab-{i}"), label, x.tab == tab)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch_look_tab(tab, window, cx)
                    })),
            );
        }
        tabs.child(div().flex_1())
            .child(
                self.keycap(
                    "look-import",
                    if x.importing.busy() {
                        self.tr(crate::msg::exchange::WORKING)
                    } else {
                        self.tr(crate::msg::exchange::IMPORT_JSON)
                    },
                    false,
                )
                .when(x.files_busy(), |b| b.opacity(0.5).cursor_default())
                .when(!x.files_busy(), |b| {
                    b.on_click(cx.listener(|this, _, window, cx| this.import_look(window, cx)))
                }),
            )
            .child(
                self.keycap("look-plugins", self.tr(crate::msg::exchange::PLUGINS), false)
                    .child(icon_svg(
                        "icons/chevron-right.svg",
                        px(14.),
                        self.theme.palette.arena_muted(),
                    ))
                    .when(x.files_busy(), |b| b.opacity(0.5).cursor_default())
                    .when(!x.files_busy(), |b| {
                        b.on_click(cx.listener(|this, _, window, cx| this.open_packs(window, cx)))
                    }),
            )
    }

    fn look_filters(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let x = &self.exchange;
        let matching = x.reference.is_some();
        let bpm = x
            .reference
            .as_ref()
            .map_or(self.workspace.arena.bpm, |r| r.bpm);
        let label = if !bpm.is_finite() {
            self.tr(crate::msg::exchange::MATCH_STYLE).to_owned()
        } else {
            format!("{} · {:.1} BPM", self.tr(crate::msg::exchange::MATCH), bpm)
        };
        let hint = if matching {
            self.tr(crate::msg::exchange::SORTED_BY_TEMPO_STYLE_AT_SELECTION)
        } else {
            self.tr(crate::msg::exchange::RANK_BY_AVAILABLE_LAYERS_TEMPO_VISUAL)
        };
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&x.query).small().cleanable(true).w_full()),
            )
            .child(
                div()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(self.theme.palette.arena_muted()))
                    .child(format!("{} {}", count, self.tr(crate::msg::exchange::LOOKS))),
            )
            .child(
                self.keycap("look-match", label, matching)
                    .when(matching, |b| b.child("×"))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(hint).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        let lanes = Lanes::read(&this.workspace);
                        let snapshot = this.exchange.reference.is_none().then(|| {
                            let ws = &this.workspace;
                            let live = this.gpu.live_stage_layer(ws);
                            Reference::capture(ws, |layer| {
                                Some(layer) != live && this.gpu.picture_uploaded(ws, layer)
                            })
                        });
                        let x = &mut this.exchange;
                        x.reference = snapshot;
                        let ids = x.find(&x.query.read(cx).value(), lanes);
                        x.select(ids.first().copied().unwrap_or_default());
                        this.focus_handle.focus(window);
                        cx.notify();
                    })),
            )
            .when(x.tab == Tab::Team, |row| {
                row.child(
                    self.keycap(
                        "look-refresh",
                        if x.busy {
                            self.tr(crate::msg::exchange::WORKING_BROWSE)
                        } else {
                            self.tr(crate::msg::exchange::REFRESH_HUB)
                        },
                        false,
                    )
                    .when(x.busy, |b| b.opacity(0.55).cursor_default())
                    .when(!x.busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.request_hub(None, cx);
                            cx.notify();
                        }))
                    }),
                )
            })
    }

    fn look_list(&self, ids: &[usize], selected: Option<usize>, cx: &mut Context<Self>) -> Div {
        let x = &self.exchange;
        let p = self.theme.palette;
        let limit = (((self.window_size.1 - 248.) / 76.).floor() as usize).clamp(3, 9);
        let (page, start) = page_slice(ids, x.selected, limit);
        let mut list = v_flex()
            .min_w_0()
            .w(px(if self.window_size.0 < 1070. {
                303.
            } else {
                354.
            }))
            .flex_shrink_0()
            .gap(px(6.));
        if ids.len() > limit {
            let mut bar = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(self.body_text(format!(
                    "{}–{} / {}",
                    start + 1,
                    start + page.len(),
                    ids.len()
                )));
            for (key, label, pos) in [
                (
                    "look-prev",
                    self.tr(crate::msg::exchange::PREV),
                    start.checked_sub(limit),
                ),
                ("look-next", self.tr(crate::msg::exchange::NEXT), Some(start + limit)),
            ] {
                let next = pos.and_then(|i| ids.get(i)).copied();
                bar = bar.child(
                    self.keycap(key, label, false)
                        .when(next.is_none(), |b| b.opacity(0.45).cursor_default())
                        .when_some(next, |b, i| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.exchange.select(i);
                                this.focus_handle.focus(window);
                                cx.notify();
                            }))
                        }),
                );
            }
            list = list.child(bar);
        }
        for &i in page {
            let Some(item) = x.entry(i) else {
                continue;
            };
            let chosen = Some(i) == selected;
            let fav = x.tab != Tab::Team && x.library.is_favorite(i);
            let detail = if let (Some(reference), Some(card)) = (&x.reference, x.card(i)) {
                reference.reason(item, card, self.prefs.english)
            } else {
                item.tags
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            list = list.child(
                h_flex()
                    .id(("look-row", i))
                    .w_full()
                    .h(px(70.))
                    .flex_shrink_0()
                    .p(px(7.))
                    .gap(px(9.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_gpui_rgb(if chosen {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    }))
                    .bg(to_gpui_rgb(if chosen {
                        p.arena_header()
                    } else {
                        p.arena_well()
                    }))
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .cursor_pointer()
                    .items_center()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.exchange.select(i);
                        this.focus_handle.focus(window);
                        cx.notify();
                    }))
                    .child(self.look_mosaic(item, 92., 54.))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(1.))
                            .line_height(px(17.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::compact_px(12.))
                                    .truncate()
                                    .child(format!("{:.1} BPM · {}", item.bpm, item.author)),
                            )
                            .when(!detail.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_size(crate::theme::compact_px(12.))
                                        .text_color(to_gpui_rgb(if x.reference.is_some() {
                                            p.arena_teal_bright()
                                        } else {
                                            p.arena_muted()
                                        }))
                                        .truncate()
                                        .child(detail),
                                )
                            }),
                    )
                    .when(fav, |row| {
                        row.child(
                            div()
                                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                .child("★"),
                        )
                    }),
            );
        }
        list
    }

    fn inspect_layers(&self, index: usize, layers: [Option<u8>; 4], cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        if let Some((_, row)) = self
            .exchange
            .zoom
            .filter(|&(id, row)| id == index && row < 4)
        {
            if let Some(id) = layers[row] {
                return v_flex()
                    .w_full()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(self.heading(format!(
                                "L{} · {}",
                                row + 1,
                                shader_title(id, self.desk_copy())
                            )))
                            .child(
                                self.keycap(
                                    "look-zoom-close",
                                    self.tr(crate::msg::exchange::ALL_LAYERS),
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.exchange.zoom = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        self.look_frame(Some(id), ObjectFit::Contain)
                            .w_full()
                            .h(px(if self.window_size.1 < 720. {
                                108.
                            } else {
                                170.
                            }))
                            .rounded(px(7.)),
                    );
            }
        }
        let mut strip = h_flex().w_full().gap(px(5.));
        for (row, id) in layers.into_iter().enumerate() {
            let caption = id.map_or("—", |id| shader_title(id, self.desk_copy()));
            let frame = self
                .look_frame(id, ObjectFit::Cover)
                .w_full()
                .h(px(if self.window_size.1 < 720. { 57. } else { 82. }))
                .rounded(px(6.));
            strip = strip.child(
                v_flex()
                    .id(("look-inspect", row))
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .when(id.is_some(), |b| {
                        b.cursor_pointer()
                            .hover(move |style| {
                                style.text_color(to_gpui_rgb(p.arena_teal_bright()))
                            })
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(caption).build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.exchange.confirm = None;
                                this.exchange.zoom = Some((index, row));
                                cx.notify();
                            }))
                    })
                    .child(frame)
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(crate::theme::compact_px(12.))
                            .child(format!("L{} · {caption}", row + 1)),
                    ),
            );
        }
        strip
    }

    fn inspect_look(&self, index: usize, look: &Look, lanes: Lanes, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let x = &self.exchange;
        let team = x.tab == Tab::Team;
        let mapped = lanes.fit(look);
        let layers = mapped.unwrap_or(look.layers);
        let needed = look.layers.iter().flatten().count();
        let source = if team {
            "Hub"
        } else if x.library.is_builtin(index) {
            self.tr(crate::msg::shared::BUILT)
        } else {
            self.tr(crate::msg::shared::LOCAL_BROWSE)
        };
        let fit = match mapped {
            None => self.tr(crate::msg::exchange::MORE_LAYERS_NEEDED),
            Some(_) if layers != look.layers => self.tr(crate::msg::exchange::REMAPPED),
            Some(_) => self.tr(crate::msg::exchange::DIRECT_FIT),
        };
        let lane_word = self.tr(crate::msg::exchange::LAYERS);
        let accent = if mapped.is_some() {
            p.arena_teal_bright()
        } else {
            p.arena_amber_text()
        };
        let mut details = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(9.))
            .p(px(12.))
            .rounded(px(9.))
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::ui_px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(look.name.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(5.))
                            .items_center()
                            .text_size(crate::theme::compact_px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(icon_svg("icons/clock.svg", px(14.), p.arena_muted()))
                            .child(format!("{:.1} BPM", look.bpm)),
                    ),
            )
            .child(
                // Truncate only the flex child: a percentage-width text node
                // in the outer column can measure at zero in GPUI's first pass.
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.))
                    .text_size(crate::theme::compact_px(12.))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .flex_shrink_0()
                            .bg(to_gpui_rgb(p.arena_control()))
                            .child(source),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(look.author.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(5.))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(to_gpui_hsla_alpha(accent, 0.10))
                            .text_color(to_gpui_rgb(accent))
                            .child(icon_svg("icons/layers.svg", px(14.), accent))
                            .child(format!("{fit}  ·  {needed}/{} {lane_word}", lanes.count())),
                    ),
            )
            .child(self.inspect_layers(index, layers, cx));
        if !look.tags.is_empty() {
            let mut tags = h_flex().w_full().gap(px(4.)).flex_wrap();
            for (n, tag) in look.tags.iter().enumerate() {
                let text = format!("#{tag}");
                let query = text.clone();
                tags = tags.child(
                    div()
                        .id(("look-tag", n))
                        .px(px(7.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .max_w(px(164.))
                        .truncate()
                        .text_size(crate::theme::compact_px(12.))
                        .bg(to_gpui_rgb(p.arena_control()))
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .cursor_pointer()
                        .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.exchange.select(index);
                            this.exchange
                                .query
                                .update(cx, |input, cx| input.set_value(query.clone(), window, cx));
                            this.focus_handle.focus(window);
                            cx.notify();
                        }))
                        .child(text),
                );
            }
            details = details.child(tags);
        }
        let replace = replacement_target(&self.workspace);
        if mapped.is_none() {
            details = details.child(
                self.body_text(crate::msg::exchange::NEEDS_MATERIAL_OVERLAY_LAYERS_AVAILABLE!(self.prefs.english, lanes.count(), needed = needed))
                .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        } else if self.emergency_cut_latched {
            details =
                details.child(self.body_text(self.tr(crate::msg::exchange::EMERGENCY_CUT_LOCKED)));
        } else if !self.can_stage_look() {
            details = details.child(self.body_text(self.tr(crate::msg::exchange::FINISH_TRANSITION_RETURN_STUDIO)));
        } else {
            let mut row = h_flex().w_full().gap(px(7.)).flex_wrap().items_center();
            if let Some(dest) = empty_target(&self.workspace) {
                let project = self.workspace.arena.project_generation;
                let item = look.clone();
                row = row.child(
                    self.keycap(
                        "look-stage",
                        format!(
                            "{}  ·  {} / {} {}",
                            self.tr(crate::msg::exchange::STAGE),
                            self.deck_page_label(usize::from(dest / DECK_COLUMNS)),
                            self.tr(crate::msg::shared::COL),
                            dest % DECK_COLUMNS + 1
                        ),
                        true,
                    )
                    .h(px(34.))
                    .px(px(13.))
                    .gap(px(8.))
                    .text_size(crate::theme::compact_px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(icon_svg(
                        "icons/chevron-right.svg",
                        px(15.),
                        p.arena_active_clip_text(),
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if (this.exchange.tab == Tab::Team) != team {
                            return;
                        }
                        if this.exchange.entry(index) == Some(&item)
                            && this.workspace.arena.project_generation == project
                            && empty_target(&this.workspace) == Some(dest)
                            && Lanes::read(&this.workspace) == lanes
                        {
                            this.stage_look(&item, dest, false, window, cx);
                        }
                    })),
                );
            } else {
                row = row.child(self.body_text(self.tr(crate::msg::exchange::NO_FREE_COLUMNS)));
            }
            if let Some(column) = replace {
                row = row.child(self.look_confirm_button(
                    "look-replace",
                    format!(
                        "{} {}",
                        self.tr(crate::msg::exchange::REPLACE_COL),
                        column.col % DECK_COLUMNS + 1
                    ),
                    Confirm::Replace(column, index),
                    cx,
                ));
            }
            details = details.child(row);
            let hint = if layers != look.layers {
                self.tr(crate::msg::exchange::MAPPED_AS_SHOWN_TRACK_TYPES_PROGRAM)
            } else {
                self.tr(crate::msg::exchange::CLICK_LAYER_ENLARGE_STAGING_KEEPS_PROGRAM)
            };
            details = details.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .child(icon_svg("icons/eye.svg", px(14.), p.arena_muted()))
                    .child(
                        self.body_text(hint)
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::compact_px(12.))
                            .line_height(px(17.)),
                    ),
            );
        }
        let mut actions = h_flex().w_full().gap(px(5.)).flex_wrap();
        if team {
            let item = look.clone();
            let stored = x.library.entries().contains(look);
            actions = actions.child(
                self.keycap(
                    "look-add-local",
                    if stored {
                        self.tr(crate::msg::exchange::OPEN_LOCAL_COPY)
                    } else {
                        self.tr(crate::msg::exchange::SAVE_LOCALLY)
                    },
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.exchange.tab != Tab::Team || this.exchange.entry(index) != Some(&item) {
                        return;
                    }
                    this.commit_look(LookChange::Import(vec![item.clone()]), false, window, cx);
                })),
            );
        } else {
            let favorite = x.library.is_favorite(index);
            let star_target = look.clone();
            let export_target = look.clone();
            actions = actions
                .child(
                    self.keycap(
                        "look-star",
                        if favorite {
                            self.tr(crate::msg::exchange::STARRED)
                        } else {
                            self.tr(crate::msg::exchange::FAVORITE)
                        },
                        favorite,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if matches!(this.exchange.tab, Tab::Team | Tab::Create)
                            || this.exchange.entry(index) != Some(&star_target)
                            || this.exchange.library.is_favorite(index) != favorite
                        {
                            return;
                        }
                        this.commit_look(LookChange::Favorite(index), false, window, cx);
                    })),
                )
                .child(
                    self.keycap("look-export", self.tr(crate::msg::exchange::EXPORT_JSON), false)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.exchange.entry(index) == Some(&export_target) {
                                this.export_look(index, window, cx);
                            }
                        })),
                );
            if !x.library.is_builtin(index) {
                actions = actions
                    .when(!x.busy, |row| {
                        row.child(self.look_confirm_button(
                            "look-publish",
                            self.tr(crate::msg::exchange::PUBLISH_HUB),
                            Confirm::Publish(index),
                            cx,
                        ))
                    })
                    .child(self.look_confirm_button(
                        "look-delete",
                        self.tr(crate::msg::exchange::DELETE),
                        Confirm::Delete(index),
                        cx,
                    ));
            }
        }
        details = details.child(actions);
        if let Some(action) = x.confirm {
            if let Some(confirm) = self.look_confirmation(action, index, look, replace, lanes, cx) {
                details = details.child(confirm);
            }
        }
        details
    }

    pub(super) fn can_stage_look(&self) -> bool {
        self.drawer == Some(Drawer::Community)
            && !self.exchange.packs.open
            && self.workspace.mode == StudioMode::Authoring
            && !self.show_guard.reviewing()
            && self.preflight.is_none()
            && !self.emergency_cut_latched
            && !self.workspace.arena.take_active
            && self.workspace.arena.take_target.is_none()
    }

    fn look_confirm_button(
        &self,
        id: &'static str,
        title: impl Into<SharedString>,
        action: Confirm,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.keycap(id, title, false)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.exchange.files_busy() {
                    return;
                }
                // Never let a quick double click confirm at the same coordinates.
                this.exchange.confirm = Some(action);
                cx.notify();
            }))
    }

    fn look_confirmation(
        &self,
        action: Confirm,
        index: usize,
        item: &Look,
        replace: Option<Column>,
        lanes: Lanes,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let team = self.exchange.tab == Tab::Team;
        let (prompt, label) = match action {
            Confirm::Replace(c, i)
                if i == index
                    && replace == Some(c)
                    && self.can_stage_look()
                    && lanes.fit(item).is_some() =>
            {
                let impact = self.tr(crate::msg::exchange::CLEARS_EVERY_CLIP_PAD_EFFECT_COLUMN);
                let message = format!(
                    "D{} / {} · {impact}",
                    c.col / DECK_COLUMNS + 1,
                    c.col % DECK_COLUMNS + 1
                );
                (message, self.tr(crate::msg::shared::REPLACE_SURFACE))
            }
            Confirm::Delete(i) if i == index && !team && !self.exchange.library.is_builtin(i) => {
                let message = self.tr(crate::msg::exchange::REMOVE_LOOK_FROM_LIBRARY_STAGED_CLIPS);
                (message.to_owned(), self.tr(crate::msg::exchange::DELETE_BROWSE))
            }
            Confirm::Publish(i)
                if i == index
                    && !team
                    && !self.exchange.busy
                    && !self.exchange.library.is_builtin(i) =>
            {
                let origin = Hub::configured()
                    .map(|hub| hub.origin())
                    .unwrap_or_else(|e| e.message(self.prefs.english).into());
                let fields = self.tr(crate::msg::exchange::SHARES_NAME_AUTHOR_TAGS_BPM_GENERATOR);
                (
                    format!("{origin} · {fields}"),
                    self.tr(crate::msg::exchange::PUBLISH),
                )
            }
            _ => return None,
        };
        let expected = item.clone();
        Some(
            v_flex()
                .w_full()
                .gap(px(6.))
                .rounded(px(7.))
                .p(px(9.))
                .bg(to_gpui_rgb(self.theme.palette.arena_well()))
                .child(
                    self.body_text(prompt)
                        .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
                )
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(6.))
                        .child(
                            self.keycap("look-cancel", self.tr(crate::msg::shared::CANCEL), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.exchange.confirm = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            self.keycap("look-confirm", label, false)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let x = &mut this.exchange;
                                    if this.drawer != Some(Drawer::Community)
                                        || x.packs.open
                                        || x.files_busy()
                                        || x.confirm != Some(action)
                                        || (x.tab == Tab::Team) != team
                                        || x.entry(index) != Some(&expected)
                                    {
                                        return;
                                    }
                                    x.confirm = None;
                                    match action {
                                        Confirm::Delete(i) => this.commit_look(
                                            LookChange::Delete(i),
                                            false,
                                            window,
                                            cx,
                                        ),
                                        Confirm::Publish(_) => {
                                            this.request_hub(Some(expected.clone()), cx)
                                        }
                                        Confirm::Replace(c, _)
                                            if replacement_target(&this.workspace) == Some(c)
                                                && Lanes::read(&this.workspace) == lanes =>
                                        {
                                            this.stage_look(&expected, c.col, true, window, cx)
                                        }
                                        _ => {}
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    pub(super) fn render_look_browser(&self, cx: &mut Context<Self>) -> Div {
        let x = &self.exchange;
        let p = self.theme.palette;
        let mut root = v_flex()
            .w_full()
            .px(px(18.))
            .py(px(13.))
            .gap(px(10.))
            .text_size(crate::theme::ui_px(13.))
            .child(self.look_toolbar(cx));
        match &x.writes {
            Writes::Saving { .. } => {
                root = root.child(self.body_text(self.tr(crate::msg::exchange::SAVING_YOU_CAN_LEAVE_LIBRARY)));
            }
            Writes::Receipt { message, failed } => {
                root = root.child(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            self.body_text(message.clone())
                                .flex_1()
                                .min_w_0()
                                .text_color(to_gpui_rgb(if *failed {
                                    p.arena_amber_text()
                                } else {
                                    p.arena_teal_bright()
                                })),
                        )
                        .child(
                            self.keycap("look-receipt", self.tr(crate::msg::exchange::DISMISS), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.exchange.writing() {
                                        this.exchange.writes = Writes::Idle;
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
            Writes::Idle => (),
        }
        if let Some(warning) = &x.library.warning {
            root = root.child(
                self.body_text(warning.clone())
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        if x.tab == Tab::Create {
            return root.child(self.render_create_look(cx));
        }
        let query = x.query.read(cx).value();
        let lanes = Lanes::read(&self.workspace);
        let ids = x.find(&query, lanes);
        let selected = ids
            .iter()
            .find(|i| **i == x.selected)
            .or(ids.first())
            .copied();
        root = root.child(self.look_filters(ids.len(), cx));
        let team = x.tab == Tab::Team;
        if let Some((index, item)) = selected.and_then(|i| x.entry(i).map(|l| (i, l))) {
            root=root.child(h_flex().w_full().gap(px(12.)).items_start()
                .child(self.look_list(&ids,selected,cx))
                .child(v_flex().flex_1().min_w_0().gap(px(10.))
                    .child(self.inspect_look(index,item,lanes,cx))
                    .when(!team,|col| col.child(self.body_text(
                        self.tr(crate::msg::exchange::LOOK_JSON_V1_UP_FOUR_BUILT))
                        .line_height(px(17.)).text_size(crate::theme::compact_px(12.))))));
        } else if !query.trim().is_empty() || !team {
            let filtered = !query.trim().is_empty();
            let message = if filtered {
                self.tr(crate::msg::exchange::NO_MATCHES_TRY_TAG_AUTHOR_RANGE)
            } else if x.tab == Tab::Favorites {
                self.tr(crate::msg::exchange::STARRED_LOOKS_APPEAR_HERE)
            } else {
                self.tr(crate::msg::exchange::IMPORT_LOOK_JSON_SAVE_GENERATOR_COLUMN)
            };
            root = root.child(
                v_flex()
                    .w_full()
                    .p(px(25.))
                    .rounded(px(9.))
                    .gap(px(12.))
                    .items_center()
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(self.body_text(message))
                    .child(
                        self.keycap(
                            "look-browse-all",
                            if filtered {
                                self.tr(crate::msg::exchange::CLEAR_SEARCH)
                            } else {
                                self.tr(crate::msg::exchange::BROWSE_LOCAL)
                            },
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if filtered {
                                    this.exchange
                                        .query
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    cx.notify();
                                } else {
                                    this.switch_look_tab(Tab::All, window, cx);
                                }
                            },
                        )),
                    ),
            );
        }
        if team {
            let origin = Hub::configured()
                .map(|hub| hub.origin())
                .unwrap_or_else(|e| e.message(self.prefs.english).into());
            root = root.child(self.render_hub_status(&origin));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_and_reimport_retire_a_previous_column_replacement() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 1).unwrap();
        let first = replacement_target(&ws).unwrap();
        assert_eq!(first.col, 1);
        assert!(ws.select_empty_pad(0, 9));
        assert_eq!(empty_target(&ws), Some(9));
        assert_eq!(replacement_target(&ws), None);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));

        let put = |ws: &mut StudioWorkspace| {
            ws.place_slot_media(
                0,
                9,
                "fill.mp4".into(),
                "Fill".into(),
                "MP4".into(),
                (640, 480),
            )
            .unwrap();
        };
        put(&mut ws);
        let second = replacement_target(&ws).unwrap();
        assert_eq!(second.col, 9);
        assert_ne!(second, first);
        put(&mut ws);
        assert_ne!(replacement_target(&ws), Some(second));
        let updated = replacement_target(&ws).unwrap();
        ws.arena.project_generation += 1;
        assert_ne!(replacement_target(&ws), Some(updated));
        ws.arena.take_target = Some((0, 9));
        assert!(replacement_target(&ws).is_none());
    }

    #[test]
    fn ranked_pages_keep_original_ids_even_after_search_or_removal() {
        let ids = [48, 7, 109, 17, 99, 6, 8];
        assert_eq!(page_slice(&ids, 17, 3), (&ids[3..6], 3));
        assert_eq!(page_slice(&ids, 8, 3), (&ids[6..], 6));
        assert_eq!(page_slice(&ids, 998, 3), (&ids[..3], 0));
        assert_eq!(page_slice(&[], 3, 4), (&[][..], 0));
    }
}
