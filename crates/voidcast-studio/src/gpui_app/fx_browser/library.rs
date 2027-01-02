//! Display order and search are independent of the rack IDs on disk.
use super::*;

// "@Q" is explicit so typing "q" or "e" can still search ordinary names.
// Unmapped pads have their own performance voices: do not guess a rack ID.
fn search(group: Group, query: &str, bindings: &[Option<u8>; 8]) -> Vec<u8> {
    let query = query.trim();
    let mut filter = None;
    let mut words = query;
    if let Some(tail) = query.strip_prefix('@') {
        let (key, rest) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
        if !key.is_empty() {
            let Some(id) = DRUM_PADS
                .iter()
                .position(|pad| pad.key.eq_ignore_ascii_case(key))
                .and_then(|index| bindings[index])
            else {
                return Vec::new();
            };
            filter = Some(id);
        }
        words = rest;
    }
    group
        .ids(words)
        .filter(|&id| {
            if query.starts_with('@') {
                filter.map_or_else(|| bindings.contains(&Some(id)), |bound| bound == id)
            } else {
                true
            }
        })
        .collect()
}

fn columns(width: f32, english: bool, cards: bool) -> usize {
    if !cards {
        return 1;
    }
    // Reserve the power and destination buttons even with large text.
    let tile = if english { 187. } else { 136. };
    (((width - 16.) / tile).floor() as usize).clamp(1, 6)
}

impl VoidCastStudioView {
    // Keep the switch above the scroll viewport: changing presentation does
    // not change the search, group, placement cursor, trial or rack target.
    pub(super) fn fx_view_picker(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let cards = self.prefs.fx_library_cards;
        let mut picker = h_flex()
            .flex_shrink_0()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(6.))
            .bg(to_gpui_rgb(p.arena_well()));
        for (next, path, label) in [
            (false, "icons/list.svg", self.tr(crate::msg::effects::LIST)),
            (true, "icons/grid.svg", self.tr(crate::msg::effects::CARDS)),
        ] {
            let selected = cards == next;
            picker = picker.child(
                h_flex()
                    .id(if next {
                        "fx-view-cards"
                    } else {
                        "fx-view-list"
                    })
                    .w(px(26.))
                    .h(px(24.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .when(self.surface_hints(), |b| {
                        b.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(label).build(window, cx)
                        })
                    })
                    .when(selected, |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
                    .when(!selected, |b| {
                        b.cursor_pointer()
                            .hover(move |el| el.bg(to_gpui_rgb(p.arena_control())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if window.is_window_active()
                                    && this.workspace.arena.browser_tab == ArenaBrowserTab::Effects
                                    && !this.fx_name_pending()
                                    && this.prefs.fx_library_cards != next
                                {
                                    this.prefs.fx_library_cards = next;
                                    this.persist_preferences();
                                    cx.notify();
                                }
                            }))
                    })
                    .child(icon_svg(
                        path,
                        px(15.),
                        if selected {
                            p.arena_teal_bright()
                        } else {
                            p.arena_muted()
                        },
                    )),
            );
        }
        picker
    }

    pub(in crate::gpui_app) fn render_browser_effects(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.detailed_bank() && !self.pads_on_strip() {
            return self.render_drums(cx).into_any_element();
        }
        let p = self.theme.palette;
        let cursor = placement(&self.workspace);
        let selected = self.fx_browser.group;
        let en = self.prefs.english;
        let cards = self.prefs.fx_library_cards;
        let mut panel = v_flex()
            .w_full()
            .p(px(if cards && self.library_height() < 152. { 3. } else { 5. }))
            .gap(px(if cards { 5. } else { 1. }));
        let query = self.fx_search.read(cx).value();
        let query = query.trim();
        let bindings = std::array::from_fn(|pad| self.bound_drum_effect(pad));
        let ids = search(selected, query, &bindings);
        if ids.is_empty() {
            let text = if query.starts_with('@') {
                self.tr(crate::msg::effects::NO_MATCHING_PAD_USE_ARROW_ASSIGN)
            } else {
                self.tr(crate::msg::effects::NO_MATCHING_EFFECTS)
            };
            return panel
                .child(self.body_text(text))
                .child(
                    self.keycap(
                        "fx-search-reset",
                        self.tr(crate::msg::effects::SHOW_ALL_EFFECTS),
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.fx_browser.group = Group::All;
                        this.fx_search
                            .update(cx, |field, cx| field.set_value("", window, cx));
                        this.focus_handle.focus(window);
                        cx.notify();
                    })),
                )
                .into_any_element();
        }

        let width = self.fx_panel_width();
        let n = if cards && self.library_height() < 152. {
            (((width - 16.) / 240.).floor() as usize).clamp(1, 6)
        } else {
            columns(width, en, cards)
        };
        let tile_width = (width - 10. - (n - 1) as f32 * 4.) / n as f32;
        let grouped = selected == Group::All && query.is_empty();
        let sections = if grouped {
            &Group::ALL[1..]
        } else {
            &Group::ALL[..1]
        };
        for &group in sections {
            let items: Vec<_> = ids
                .iter()
                .copied()
                .filter(|&id| !grouped || Group::of(id) == group)
                .collect();
            if grouped && self.fx_show_heading() {
                let hint = group.hint(en);
                panel = panel.child(
                    h_flex()
                        .id(("fx-section", group as usize))
                        .w_full()
                        .h(px(23.))
                        .flex_shrink_0()
                        .items_center()
                        .px(px(6.))
                        .gap(px(7.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(crate::theme::compact_px(12.))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(group.name(en)),
                        )
                        .child(div().flex_1().h(px(1.)).bg(to_gpui_rgb(p.arena_seam())))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(crate::theme::mono_family())
                                .text_size(crate::theme::compact_px(11.))
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .child(items.len().to_string()),
                        )
                        .when(self.surface_hints(), |row| {
                            row.tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(hint).build(window, cx)
                            })
                        }),
                );
            }
            for chunk in items.chunks(n) {
                let mut row = h_flex().w_full().flex_shrink_0().gap(px(4.)).items_center();
                for &kind in chunk {
                    row = row.child(self.fx_tile(kind, cursor, tile_width, cx));
                }
                for _ in chunk.len()..n {
                    row = row.child(div().flex_1());
                }
                panel = panel.child(row);
            }
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_combine_with_bilingual_names_and_explicit_pad_search() {
        let mut keys = [None; 8];
        keys[0] = Some(20);
        keys[1] = Some(1);
        keys[7] = Some(20);
        for query in ["推镜", "PUNCH 推镜", "@Q", "@q zoom", "@p"] {
            assert_eq!(search(Group::All, query, &keys), vec![20], "{query}");
        }
        assert_eq!(search(Group::All, "@", &keys), vec![20, 1]);
        assert_eq!(search(Group::All, "滤镜", &keys), vec![25, 26, 27]);
        assert_eq!(search(Group::Filters, "黑白 film", &keys), vec![25]);
        assert_eq!(search(Group::Filters, "热浪 infrared", &keys), vec![26]);
        assert_eq!(search(Group::Filters, "网点 comic", &keys), vec![27]);
        assert!(search(Group::All, "@w zoom", &keys).is_empty());
        assert!(search(Group::Light, "@q", &keys).is_empty());
        assert!(search(Group::All, "@X", &keys).is_empty());
        assert!(search(Group::All, "@q", &[None; 8]).is_empty());
        assert!(search(Group::All, "glitch 色散", &keys).contains(&1));
    }
    #[test]
    fn list_is_single_column_and_cards_reserve_room_for_actions() {
        assert_eq!(columns(260., true, true), 1);
        assert_eq!(columns(260., false, true), 1);
        assert_eq!(columns(405., true, true), 2);
        assert_eq!(columns(620., true, true), 3);
        assert_eq!(columns(1280., true, true), 6);
        assert_eq!(columns(1280., false, false), 1);
        assert_eq!(columns(1280., true, false), 1);
    }
}
