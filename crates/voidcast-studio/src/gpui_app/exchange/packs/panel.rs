use super::*;
use crate::real_midi::{DRUM_PADS, DrumPhrase};
use gpui::ExternalPaths;

fn summary(s: &str, max: usize) -> String {
    let mut text: String = s.chars().take(max).collect();
    if s.len() > text.len() {
        text.push('…')
    }
    text
}
// IDs may have 160 unbroken characters. Keep the card a single line
// and wrap even an all-CJK identifier inside the hover details.
fn detail_lines(value: &str) -> String {
    let mut lines = String::new();
    for (i, c) in value.chars().enumerate() {
        if i > 0 && i % 26 == 0 {
            lines.push('\n');
        }
        lines.push(c);
    }
    lines
}

// A long generated name must still show the distinguishing numeric suffix.
fn preset_title(name: &str) -> String {
    if name.chars().count() <= 16 {
        return name.into();
    }
    if let Some((base, n)) = name.rsplit_once(' ') {
        let digits = n.strip_prefix('#').unwrap_or(n);
        if (1..=4).contains(&digits.len()) && digits.bytes().all(|d| d.is_ascii_digit()) {
            return format!("{} {n}", summary(base, 10));
        }
    }
    summary(name, 15)
}

fn version_label(version: &str, english: bool) -> String {
    let label = crate::msg::get(english, crate::msg::exchange::CONTENT_CHECKED);
    format!("{label} · v{}", summary(version, 12))
}

// A truncated label directly in a flex column can be measured at zero.
// Always use this under a full-width horizontal row so the label gets the
// space left by its siblings. Keep the unshortened value available on hover.
fn pack_text(id: impl Into<SharedString>, value: &str) -> gpui::Stateful<Div> {
    let text = SharedString::from(value.to_owned());
    div()
        .id(id.into())
        .flex_1()
        .min_w_0()
        .truncate()
        .child(text.clone())
        .when(value.chars().count() > 12, |label| {
            label.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(detail_lines(&text)).build(window, cx)
            })
        })
}

impl VoidCastStudioView {
    fn pack_origin(&self, card: &Inspection) -> Div {
        let p = self.theme.palette;
        let mut row = v_flex().w_full().min_w_0().gap(px(4.));
        let Some(source) = &card.source else {
            return row.child(self.body_text(self.tr(crate::msg::exchange::LOCAL_SNAPSHOT_NO_MEDIA_PATHS_DEVICE)));
        };
        let content::Origin::Package(source) = source else {
            return row.child(self.body_text(self.tr(crate::msg::exchange::VOIDFX_PRESET_ORIGINAL_FILE_UNCHANGED)));
        };
        let tip = format!(
            "{}\nID: {}\nv{}\nSHA-256:\n{}",
            self.tr(crate::msg::exchange::PACKAGE_CHECKSUM_MATCHES_AUTHOR_NOT_VERIFIED),
            detail_lines(&source.id),
            detail_lines(&source.version),
            detail_lines(&source.hash)
        );
        // This line has a bounded version string; it never needs an ellipsis.
        // Keep the hash and package ID in the tooltip, not in the busy grid.
        row = row.child(
            h_flex()
                .id("pack-origin-info")
                .w_full()
                .min_w_0()
                .gap(px(7.))
                .items_center()
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(5.))
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(crate::theme::compact_px(12.))
                        .bg(to_gpui_rgb(p.arena_control()))
                        .child(".voidpkg"),
                )
                .child(
                    self.body_text(version_label(&source.version, self.prefs.english))
                        .flex_1()
                        .min_w_0()
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
        if !source.author.is_empty() || !source.license.is_empty() {
            let mut credit = h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .text_size(crate::theme::compact_px(12.));
            for (id, label, value) in [
                ("pack-author", self.tr(crate::msg::exchange::AUTHOR), &source.author),
                ("pack-license", self.tr(crate::msg::exchange::LICENSE), &source.license),
            ] {
                if !value.is_empty() {
                    credit = credit
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .child(label),
                        )
                        .child(pack_text(id, value));
                }
            }
            row = row.child(credit);
        }
        row
    }

    fn gesture_grid(&self, phrase: &DrumPhrase) -> Div {
        let p = self.theme.palette;
        let mut grid = v_flex().w_full().gap(px(4.));
        for (pad, values) in phrase.lanes().iter().enumerate() {
            let mut row = h_flex()
                .w_full()
                .items_center()
                .gap(px(3.))
                .child(self.body_text(DRUM_PADS[pad].key).w(px(17.)));
            for (i, &v) in values.iter().enumerate() {
                let t = if v == 0 {
                    p.arena_control()
                } else if v >= 98 {
                    p.arena_teal_bright()
                } else {
                    p.arena_teal()
                };
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(2.))
                        .h(px(14.))
                        .when(i != 0 && i % 4 == 0, |d| d.ml(px(4.)))
                        .bg(to_gpui_rgb(t))
                        .when(v > 0, |d| d.opacity(0.4 + v as f32 / 212.)),
                );
            }
            grid = grid.child(row);
        }
        grid
    }

    fn pack_apply_key(
        &self,
        to: Apply,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let desk = &self.exchange.packs;
        let rev = desk.revision;
        let chosen = match &to {
            Apply::Map(slot) => desk.map_slot == Some(*slot),
            _ => true,
        };
        let key = if matches!(to, Apply::Preset(_)) {
            format!("pack-use-Preset-{rev}")
        } else {
            format!("pack-use-{to:?}-{rev}")
        };
        self.keycap(key, label, chosen).on_click(cx.listener(
            move |v, event: &gpui::ClickEvent, w, cx| {
                if event.click_count() <= 1 {
                    v.install_pack(rev, to.clone(), w, cx);
                }
            },
        ))
    }
    fn pack_content(&self, card: &Inspection, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let en = self.prefs.english;
        let t = &self.exchange.packs;
        let rev = t.revision;
        let label = match card.item {
            Item::Scene(_) => self.tr(crate::msg::exchange::LOOK),
            Item::Filter(..) => self.tr(crate::msg::exchange::FX_RACK),
            Item::Gesture(_) => self.tr(crate::msg::exchange::GESTURE_PANEL),
            Item::Map(_) => self.tr(crate::msg::exchange::MIDI_MAP_PANEL),
        };
        let blocked = self.has_outputs()
            || self.workspace.tally.structural_locked
            || self.workspace.tally.on_air
            || self.beginner_practice;
        let mut detail = v_flex()
            .flex_1()
            .min_w_0()
            .p(px(16.))
            .gap(px(11.))
            .rounded(px(9.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        pack_text("pack-current-name", &card.name)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::ui_px(16.)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(7.))
                            .py(px(3.))
                            .rounded(px(5.))
                            .bg(to_gpui_hsla_alpha(p.arena_teal_bright(), 0.10))
                            .text_size(crate::theme::compact_px(12.))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(label),
                    ),
            )
            .child(self.pack_origin(card));
        let mut actions = h_flex().w_full().flex_wrap().gap(px(7.)).items_center();
        let mut extra = None;
        match &card.item {
            Item::Scene(look) => {
                detail = detail.child(self.look_strip(look, 88.));
                if let Some(text) = t.market.as_ref().and_then(|page| page.description(en)) {
                    detail = detail
                        .child(div().w_full().child(text))
                        .child(self.body_text(look.tags.join("   ·   ")));
                } else {
                    detail = detail.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .text_size(crate::theme::compact_px(13.))
                            .child(pack_text("pack-look-name", &look.name))
                            .child(
                                pack_text("pack-look-author", &look.author)
                                    .text_color(to_gpui_rgb(p.arena_muted())),
                            )
                            .child(div().flex_shrink_0().child(format!("{:.1} BPM", look.bpm))),
                    );
                }
                detail = detail.child(self.body_text(self.tr(crate::msg::exchange::ONLY_LOOK_SAVED_STAGE_LATER_LOOKS)));
                if !blocked && !t.busy {
                    let found = self.exchange.library.entries().contains(look);
                    actions = actions.child(self.pack_apply_key(
                        Apply::Library,
                        if found {
                            self.tr(crate::msg::exchange::FIND_LIBRARY)
                        } else {
                            self.tr(crate::msg::exchange::ADD_LOOKS)
                        },
                        cx,
                    ));
                }
            }
            Item::Filter(entry, rack) => {
                let mut list = v_flex().w_full().min_w_0().gap(px(6.));
                if entry.name != card.name {
                    list = list.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(self.body_text(self.tr(crate::msg::exchange::PRESET)).flex_shrink_0())
                            .child(pack_text("pack-preset-name", &entry.name)),
                    );
                }
                for (i, fx) in rack.iter().enumerate().take(5) {
                    let title = self.desk_copy().browser_effects[fx.kind_id as usize].0;
                    let amount = if fx.bypassed {
                        0.
                    } else {
                        fx.opacity * t.mix as f32
                    };
                    list = list.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(9.))
                            .child(self.body_text(format!("{:02}", i + 1)).flex_shrink_0())
                            .child(
                                pack_text(format!("pack-fx-{i}"), title)
                                    .text_size(crate::theme::ui_px(12.)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(6.))
                                    .rounded(px(3.))
                                    .bg(to_gpui_rgb(p.arena_control()))
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded(px(3.))
                                            .w(gpui::relative(amount / 100.))
                                            .bg(to_gpui_rgb(p.arena_teal())),
                                    ),
                            )
                            .child(
                                self.body_text(if fx.bypassed {
                                    self.tr(crate::msg::exchange::OFF).to_owned()
                                } else {
                                    format!("{amount:.0}%")
                                })
                                .w(px(46.)),
                            ),
                    );
                }
                if rack.len() > 5 {
                    list = list.child(self.body_text(format!(
                        "+ {} {}",
                        rack.len() - 5,
                        self.tr(crate::msg::exchange::MORE_EFFECTS)
                    )));
                }
                let mut row = h_flex()
                    .items_center()
                    .gap(px(5.))
                    .child(self.heading(self.tr(crate::msg::shared::MIX)));
                for mix in [25u8, 50, 75, 100] {
                    row = row.child(
                        self.keycap(format!("mix-{mix}"), format!("{mix}%"), t.mix == mix)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let desk = &mut v.exchange.packs;
                                if !desk.current(rev) || desk.mix == mix {
                                    return;
                                }
                                desk.mix = mix;
                                desk.status = None;
                                desk.revision = desk.revision.wrapping_add(1);
                                cx.notify();
                            })),
                    );
                }
                detail = detail.child(list).child(row);
                if !blocked && !t.busy {
                    if let Some(entry) = card.item.scaled(t.mix) {
                        let action = preset_action(&entry, self.fx_library.entries());
                        let (note, label, name) = match &action {
                            PresetAction::Add => (
                                self.tr(crate::msg::exchange::MIX_CHANGES_ONLY_COPY_SAVE_TRY),
                                self.tr(crate::msg::exchange::SAVE_AS_FX_PRESET).to_owned(),
                                entry.name,
                            ),
                            PresetAction::Copy(name) => (
                                self.tr(crate::msg::exchange::NAME_USE_SAVE_SEPARATE_COPY),
                                format!("{} {}", self.tr(crate::msg::shared::SAVE_AS_PANEL), preset_title(name)),
                                name.clone(),
                            ),
                            PresetAction::View(name) => (
                                self.tr(crate::msg::exchange::ALREADY_SAVED_VIEWING_DOES_NOT_APPLY),
                                self.tr(crate::msg::exchange::VIEW_MY_PRESETS).to_owned(),
                                name.clone(),
                            ),
                        };
                        detail = detail.child(self.body_text(note));
                        actions = actions.child(
                            self.pack_apply_key(Apply::Preset(action), label, cx)
                                .tooltip(move |w, cx| {
                                    gpui_component::tooltip::Tooltip::new(detail_lines(&name))
                                        .build(w, cx)
                                }),
                        );
                    }
                }
            }
            Item::Gesture(phrase) => {
                detail = detail
                    .child(self.gesture_grid(phrase))
                    .child(self.body_text(self.tr(crate::msg::exchange::USES_PADS_IMPORTS_TIMING_VELOCITY_WITHOUT)));
                if !blocked && !t.busy {
                    match self.pack_gesture_target(phrase) {
                        Ok(slot) => {
                            actions = actions.child(self.pack_apply_key(
                                Apply::Gesture {
                                    slot,
                                    project: self.workspace.arena.project_generation,
                                },
                                format!(
                                    "{} {}",
                                    self.tr(crate::msg::exchange::OPEN_DRAFT),
                                    letter(slot)
                                ),
                                cx,
                            ));
                        }
                        Err(message) => extra = Some(message),
                    }
                }
            }
            Item::Map(map) => {
                detail = detail.child(self.heading(format!(
                    "{} {}",
                    map.count,
                    self.tr(crate::msg::exchange::BINDINGS)
                )));
                const PAGE: usize = 5;
                let pages = map.count.div_ceil(PAGE);
                for (i, pair) in map
                    .targets
                    .iter()
                    .enumerate()
                    .skip(t.page * PAGE)
                    .take(PAGE)
                {
                    let text = if en { &pair.1 } else { &pair.0 };
                    detail = detail.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(self.body_text(format!("{:02}", i + 1)).flex_shrink_0())
                            .child(
                                pack_text(format!("pack-map-{i}"), text)
                                    .text_size(crate::theme::ui_px(12.)),
                            ),
                    );
                }
                if pages > 1 {
                    let mut row = h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(self.body_text(format!("{} / {pages}", t.page + 1)));
                    for (label, to) in [
                        (self.tr(crate::msg::exchange::PREV), t.page.checked_sub(1)),
                        (
                            self.tr(crate::msg::exchange::NEXT),
                            (t.page + 1 < pages).then_some(t.page + 1),
                        ),
                    ] {
                        if let Some(to) = to {
                            row = row.child(
                                self.keycap(format!("map-page-{to}"), label, false)
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        if v.exchange.packs.current(rev) {
                                            v.exchange.packs.page = to;
                                            v.exchange.packs.map_slot = None;
                                            cx.notify();
                                        }
                                    })),
                            );
                        }
                    }
                    detail = detail.child(row);
                }
                if map.phrases {
                    detail = detail.child(
                        self.body_text(self.tr(crate::msg::exchange::INCLUDES_PHRASE_CONTROLS_LOCAL_SLOTS))
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                    );
                }
                if card.source.is_some() && !blocked && !t.busy {
                    detail = detail.child(self.body_text(self.tr(crate::msg::exchange::SAVE_FREE_SLOT_PRESS_M_LOAD)));
                    for slot in [Slot::A, Slot::B, Slot::C] {
                        let prefix = if t.map_slot == Some(slot) {
                            self.tr(crate::msg::exchange::CONFIRM)
                        } else {
                            self.tr(crate::msg::exchange::SLOT)
                        };
                        actions = actions.child(self.pack_apply_key(
                            Apply::Map(slot),
                            format!("{} {}", prefix, slot.label()),
                            cx,
                        ));
                    }
                }
            }
        }
        if card.source.is_none() && !t.busy {
            actions = actions.child(
                self.keycap(
                    "export-voidpkg",
                    self.tr(crate::msg::exchange::EXPORT_VOIDPKG),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| v.export_pack(rev, cx))),
            );
        }
        if blocked {
            extra = Some(self.tr(crate::msg::exchange::READ_ONLY_WHILE_OUTPUTS_LOCKS_PRACTICE))
        }
        if let Some(note) = extra {
            detail = detail.child(self.body_text(note));
        }
        detail.child(actions)
    }

    fn source_key(
        &self,
        label: impl Into<SharedString>,
        src: Source,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let rev = self.exchange.packs.revision;
        let full = match src {
            Source::Show => self.exchange.packs.look.as_ref().map(|l| l.name.as_str()),
            Source::Shelf(i) => self.fx_library.entries().get(i).map(|fx| fx.name.as_str()),
            _ => None,
        };
        let label: SharedString = label.into();
        let tip = full
            .filter(|name| *name != label.as_ref())
            .map(detail_lines);
        self.keycap(format!("pack-{src:?}"), label, false)
            .when_some(tip, |key, text| {
                key.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                })
            })
            .on_click(cx.listener(move |v, _, _, cx| {
                if v.packs_ready() && v.exchange.packs.current(rev) {
                    v.choose_pack_source(src);
                    cx.notify();
                }
            }))
    }

    pub(in crate::gpui_app::exchange) fn render_packs(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let desk = &self.exchange.packs;
        let revision = desk.revision;
        let mut title = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(9.))
            .child(
                self.keycap("look-return", self.tr(crate::msg::exchange::BACK_LOOKS), false)
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.close_packs(w, cx);
                    })),
            );
        for (market, label) in [
            (true, self.tr(crate::msg::exchange::MARKETPLACE)),
            (false, self.tr(crate::msg::exchange::LOCAL_PACKS)),
        ] {
            let selected = desk.market.is_some() == market;
            title = title.child(
                self.keycap(format!("pack-tab-{market}"), label, selected)
                    .when(desk.busy, |key| key.opacity(0.5).cursor_default())
                    .when(!desk.busy && !selected, |key| {
                        key.on_click(cx.listener(move |view, _, window, cx| {
                            if view.packs_ready() && view.exchange.packs.current(revision) {
                                let query = view.exchange.market_query.read(cx).value();
                                view.exchange.packs.switch_market(market, &query);
                                view.focus_handle.focus(window);
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        title = title
            .child(div().flex_1())
            .child(self.body_text(self.tr(crate::msg::exchange::DROP_VOIDPKG_VOIDFX)));
        if !desk.busy {
            title = title.child(
                self.keycap("open-voidpkg", self.tr(crate::msg::exchange::OPEN_FILE), false)
                    .on_click(cx.listener(|v, _, _, cx| v.pick_pack(None, cx))),
            );
        }
        let mut top = v_flex()
            .w_full()
            .px(px(18.))
            .py(px(14.))
            .gap(px(12.))
            .text_size(crate::theme::ui_px(13.))
            .child(title);
        if desk.busy {
            top = top.child(self.body_text(if self.exchange.writing() {
                self.tr(crate::msg::exchange::SAVING_YOU_CAN_LEAVE_LIBRARY)
            } else {
                self.tr(crate::msg::shared::WORKING)
            }));
        } else if let Some((message, failed)) = &desk.status {
            top = top.child(
                self.body_text(message.clone())
                    .text_color(to_gpui_rgb(if *failed {
                        p.arena_amber_text()
                    } else {
                        p.arena_teal_bright()
                    })),
            );
        }
        let shelf = match &desk.market {
            Some(page) => self.market_shelf(page, cx),
            None => self.local_pack_shelf(cx),
        };
        let detail = desk
            .selected_card()
            .map(|card| self.pack_content(card, cx))
            .unwrap_or_else(|| {
                if let Some(page) = &desk.market {
                    return v_flex()
                        .flex_1()
                        .min_w_0()
                        .p(px(16.))
                        .child(self.body_text(page.empty_message(self.prefs.english)));
                }
                self.empty_pack_content(cx)
            });
        top.child(
            h_flex()
                .id("package-drop")
                .w_full()
                .items_start()
                .gap(px(12.))
                .child(shelf)
                .child(detail)
                .border_1()
                .rounded(px(9.))
                .border_color(to_gpui_rgb(p.arena_seam()))
                .drag_over::<ExternalPaths>(move |s, _, _, _| {
                    s.border_color(to_gpui_rgb(p.arena_teal_bright()))
                })
                .on_drop::<ExternalPaths>(cx.listener(|v, files: &ExternalPaths, _, cx| {
                    if files.paths().len() == 1 {
                        v.pick_pack(Some(files.paths()[0].clone()), cx);
                    } else if v.packs_ready() && v.exchange.packs.open && !v.exchange.packs.busy {
                        let msg = v.tr(crate::msg::exchange::DROP_ONE_FILE_AT_TIME);
                        v.exchange.packs.failed_open(msg);
                        cx.notify();
                    }
                    cx.stop_propagation();
                })),
        )
    }

    fn local_pack_shelf(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let desk = &self.exchange.packs;
        let mut personal = h_flex().w_full().flex_wrap().gap(px(6.));
        if let Some(look) = &desk.look {
            personal = personal.child(self.source_key(summary(&look.name, 14), Source::Show, cx));
        }
        if !self.workspace.arena.effects_stack.is_empty() {
            personal = personal.child(self.source_key(
                self.tr(crate::msg::exchange::ACTIVE_RACK),
                Source::Rack,
                cx,
            ));
        }
        if !self.midi_router.bindings().is_empty() {
            personal = personal.child(self.source_key(
                self.tr(crate::msg::exchange::MIDI_MAP),
                Source::Controller,
                cx,
            ));
        }
        for i in 0..4 {
            if self.phrases.shared_gesture(i).is_some() {
                personal = personal.child(self.source_key(
                    format!("{} {}", self.tr(crate::msg::exchange::GESTURE), letter(i)),
                    Source::Phrase(i),
                    cx,
                ));
            }
        }
        let mut shelf = v_flex()
            .w(px(286.))
            .flex_shrink_0()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(9.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(self.heading(self.tr(crate::msg::exchange::PACK_FROM_DESK)))
            .child(personal);
        let mut featured = h_flex().w_full().flex_wrap().gap(px(5.));
        for (i, fx) in crate::fx::PRESETS.iter().enumerate().rev().take(6) {
            featured =
                featured.child(self.source_key(self.t(fx.zh, fx.en), Source::Factory(i), cx));
        }
        shelf = shelf
            .child(self.heading(self.tr(crate::msg::exchange::STARTER_RACKS)))
            .child(featured);
        if !self.fx_library.entries().is_empty() {
            let mut local = h_flex().w_full().flex_wrap().gap(px(5.));
            for (i, entry) in self.fx_library.entries().iter().enumerate() {
                local =
                    local.child(self.source_key(preset_title(&entry.name), Source::Shelf(i), cx));
            }
            shelf = shelf
                .child(self.heading(self.tr(crate::msg::exchange::SAVED_FX)))
                .child(local);
        }
        shelf
    }

    fn empty_pack_content(&self, cx: &mut Context<Self>) -> Div {
        let desk = &self.exchange.packs;
        if let Some(previous) = desk.previous.as_ref().filter(|_| !desk.busy) {
            let revision = desk.revision;
            return v_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .p(px(12.))
                .gap(px(9.))
                .child(
                    h_flex().w_full().min_w_0().child(
                        pack_text("pack-previous-name", &previous.name)
                            .text_size(crate::theme::ui_px(14.))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
                )
                .child(
                    self.keycap(
                        "pack-resume",
                        self.tr(crate::msg::exchange::BACK_PREVIOUS_PREVIEW),
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.packs_ready() && v.exchange.packs.resume_previous(revision) {
                            cx.notify();
                        }
                    })),
                );
        }
        v_flex().flex_1().p(px(12.)).child(self.body_text(self.tr(crate::msg::exchange::IMPORT_LOOKS_RACKS_GESTURES_MIDI_MAPS)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_names_keep_copy_numbers_visible() {
        assert_eq!(preset_title("Night"), "Night");
        let assigned = fx_shelf::numbered_preset_name(&"晚".repeat(48), 12);
        assert!(preset_title(&assigned).ends_with("… 12"));
        assert!(preset_title(&format!("{} #12", "晚".repeat(44))).ends_with("… #12"));
    }

    #[test]
    fn long_ids_fit_in_details_and_check_is_not_a_signature_claim() {
        let id = "幕".repeat(160);
        let lines = detail_lines(&id);
        assert!(lines.lines().all(|line| line.chars().count() <= 26));
        assert_eq!(lines.replace('\n', ""), id);
        assert_eq!(version_label("1.0", false), "内容校验通过 · v1.0");
        assert_eq!(version_label("1.0", true), "Content checked · v1.0");
        assert!(version_label(&id, false).chars().count() < 25);
    }
}
