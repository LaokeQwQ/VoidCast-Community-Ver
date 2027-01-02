use super::*;

impl Destination {
    fn group(self, v: &VoidCastStudioView) -> Option<&'static str> {
        match self {
            Self::Tab(Page::General) => Some(v.tr(crate::msg::settings::WORKSPACE)),
            Self::Tab(Page::Outputs) => Some(v.tr(crate::msg::settings::INPUTS_OUTPUTS)),
            Self::Tab(Page::Domo) => Some(v.tr(crate::msg::settings::ASSISTANT)),
            Self::Tab(Page::Account) => Some(v.tr(crate::msg::shared::LOCAL_BROWSE)),
            _ => None,
        }
    }

    fn result_note(self, v: &VoidCastStudioView) -> Option<String> {
        match self {
            Self::Row(row) => Some(if let Some(value) = row.value(v) {
                format!("{}  ·  {value}", row.page().title(v.locale))
            } else {
                row.page().title(v.locale).to_owned()
            }),
            Self::Output(Channel::Program) => Some(v.output_format_label()),
            Self::Output(ch) => Some(v.local_output_label(ch).to_owned()),
            Self::Layout => Some(v.tr(crate::msg::settings::PANEL_LAYOUT).to_owned()),
            Self::Video | Self::Network | Self::Sharing | Self::Audio => {
                Some(v.tr(crate::msg::settings::DEVICES_NETWORK).to_owned())
            }
            _ => None,
        }
    }
}

impl VoidCastStudioView {
    fn settings_group(&self, label: impl Into<SharedString>, g: Geometry) -> Div {
        div()
            .w_full()
            .flex_shrink_0()
            .pt(px(if g.compact { 6. } else { 12. }))
            .pb(px(3.))
            .px(px(10.))
            .line_height(px(16.))
            .text_size(compact_px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(to_gpui_rgb(self.theme.palette.arena_muted()))
            .child(label.into())
    }

    fn settings_link(
        &self,
        dest: Destination,
        searching: bool,
        g: Geometry,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let selected = if searching {
            Some(dest) == self.settings_ui.cursor
        } else {
            dest == self.current_setting()
        };
        // Fade just the selection tint, never move a click target or rebuild
        // the modal shade during navigation. The desk already ticks at 30 ms.
        let alpha = self
            .settings_ui
            .changed_at
            .filter(|_| !searching && selected)
            .map_or(0.14, |when| {
                0.08 + 0.06 * (when.elapsed().as_secs_f32() / 0.13).min(1.)
            });
        let ink = if selected {
            p.arena_teal_bright()
        } else {
            p.arena_text()
        };
        let id = match dest {
            Destination::Tab(page) => format!("settings-tab-{page:?}"),
            _ => format!("settings-jump-{dest:?}"),
        };
        let title = dest.title(self.locale);
        let mut text = v_flex()
            .min_w_0()
            .flex_1()
            .gap(px(2.))
            .child(div().line_height(px(18.)).whitespace_nowrap().child(title));
        if searching {
            if let Some(detail) = dest.result_note(self) {
                text = text.child(
                    div()
                        .text_size(compact_px(12.))
                        .line_height(px(16.))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .whitespace_normal()
                        .child(detail),
                );
            }
        }
        h_flex()
            .id(SharedString::from(id))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .items_center()
            .px(px(9.))
            .gap(px(8.))
            .rounded(px(6.))
            .text_size(ui_px(13.))
            .text_color(to_gpui_rgb(ink))
            .when(searching, |s| s.py(px(8.)))
            .when(!searching, |s| s.h(px(if g.compact { 28. } else { 33. })))
            .when(selected, |s| {
                s.bg(to_gpui_hsla_alpha(p.arena_teal(), alpha))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!selected, |s| {
                s.hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            })
            .cursor_pointer()
            .child(icon_svg(
                dest.icon(),
                px(16.),
                if selected { ink } else { p.arena_muted() },
            ))
            .child(text)
            .when(
                matches!(dest, Destination::Layout | Destination::Audio),
                |s| {
                    s.child(
                        div()
                            .text_size(compact_px(12.))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(if dest == Destination::Layout {
                                "F6"
                            } else {
                                "F8"
                            }),
                    )
                },
            )
            .when(dest == Destination::Layout, |s| {
                s.child(icon_svg(
                    "icons/chevron-right.svg",
                    px(12.),
                    p.arena_muted(),
                ))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_setting(dest, window, cx)))
    }

    pub(super) fn settings_sidebar(
        &self,
        g: Geometry,
        searching: bool,
        hits: &[Destination],
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let mut nav = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .px(px(10.))
            .pb(px(10.))
            .gap(px(if g.compact { 1. } else { 2. }));
        if searching {
            nav = nav.child(self.settings_group(
                format!("{}   {}", self.tr(crate::msg::settings::RESULTS), hits.len()),
                g,
            ));
            if hits.is_empty() {
                nav = nav.child(
                    self.body_text(self.tr(crate::msg::settings::NO_MATCHES_TRY_TEXT_SIZE_MIC))
                    .w_full()
                    .px(px(10.))
                    .pt(px(8.))
                    .line_height(px(20.))
                    .whitespace_normal(),
                );
            }
        }
        for &dest in hits {
            if let Some(title) = dest.group(self).filter(|_| !searching) {
                nav = nav.child(self.settings_group(title, g));
            }
            nav = nav.child(self.settings_link(dest, searching, g, cx));
        }
        // Keep the input pinned and the results separately scrollable. The
        // first child of the results list is its count, followed by each hit.
        let list = div().relative().min_h_0().flex_1().w_full();
        let list = if searching {
            let scroll = &self.settings_ui.hits_scroll;
            list.child(
                nav.id("settings-nav-results")
                    .size_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(scroll),
            )
            .vertical_scrollbar(scroll)
            .into_any_element()
        } else {
            list.id("settings-nav-list")
                .overflow_y_scrollbar()
                .child(nav)
                .into_any_element()
        };
        let search = h_flex()
            .w_full()
            .min_w_0()
            .h(px(33.))
            .items_center()
            .px(px(8.))
            .gap(px(6.))
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .rounded(px(6.))
            .border_color(to_gpui_rgb(if searching {
                p.arena_teal_bright()
            } else {
                p.arena_seam()
            }))
            .child(icon_svg("icons/search.svg", px(15.), p.arena_muted()))
            .child(
                Input::new(&self.settings_search)
                    .small()
                    .appearance(false)
                    .cleanable(true)
                    .flex_1()
                    .min_w_0(),
            );
        v_flex()
            .h_full()
            .w(px(g.rail))
            .flex_shrink_0()
            .overflow_hidden()
            // GPUI clips children to a rectangle, not the parent's rounded border.
            .rounded_tl(px(g.radius() - 1.))
            .rounded_bl(px(g.radius() - 1.))
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(super::super::console::title_region(
                h_flex()
                    .h(px(g.header))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(ui_px(18.))
                    .child(self.tr(crate::msg::shared::SETTINGS))
                    .child(
                        div()
                            .text_size(compact_px(12.))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child("Community"),
                    ),
            ))
            .child(
                div()
                    .w_full()
                    .px(px(12.))
                    .pb(px(4.))
                    .flex_shrink_0()
                    .child(search),
            )
            .child(list)
    }
}
