//! Independent hit regions: the name inspects or previews, the action button
//! edits a specific rack, and the chevron opens the same menu as right-click.
use super::*;
use gpui_component::tooltip::Tooltip;

fn list_icon(kind: u8) -> &'static str {
    match Group::of(kind) {
        Group::Motion => "icons/maximize.svg",
        Group::Filters => "icons/film.svg",
        Group::Color => "icons/sliders.svg",
        Group::Space => "icons/layers.svg",
        Group::Break => "icons/zap.svg",
        _ => "icons/sparkles.svg",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    project: u64,
    cards: bool,
    deck: u16,
    scope: FxScope,
    key: Option<fx_history::Key>,
    placement: Option<Placement>,
    enabled: Option<bool>,
    trial: Option<u8>,
}

impl Target {
    fn read(view: &VoidCastStudioView, kind: u8, placement: Option<Placement>) -> Self {
        let ws = &view.workspace;
        let scope = view.fx_scope;
        let target = scope.resolve(ws);
        let key = target.map(|t| fx_history::Key::new(t, ws));
        let enabled = target
            .and_then(|t| t.rack(ws))
            .and_then(|rack| rack.iter().find(|s| s.kind_id == kind))
            .map(|s| !s.bypassed);
        Self {
            project: ws.arena.project_generation,
            cards: view.prefs.fx_library_cards,
            deck: ws.deck_start(),
            scope,
            key,
            placement,
            enabled,
            trial: view.fx_browser.try_kind(ws),
        }
    }

    fn current(self, view: &VoidCastStudioView, kind: u8) -> bool {
        view.context_editable()
            && view.workspace.arena.browser_tab == ArenaBrowserTab::Effects
            && self == Self::read(view, kind, placement(&view.workspace))
    }

    fn activate(
        self,
        view: &mut VoidCastStudioView,
        kind: u8,
        direct: bool,
        window: &mut Window,
        cx: &mut Context<VoidCastStudioView>,
    ) {
        cx.stop_propagation();
        if !window.is_window_active() || !self.current(view, kind) || view.command_surface.is_some()
        {
            return;
        }
        if view.resume_fx_name(window, cx) {
            return;
        }
        view.focus_handle.focus(window);
        if let Some(cursor) = self.placement {
            if let Some(origin) = cursor.destination {
                view.place_browser_fx(origin, kind, cx);
            } else {
                view.flash(view.tr(crate::msg::effects::LAYER_FULL_SELECT_EMPTY_PAD));
                cx.notify();
            }
            return;
        }
        let Some(key) = self.key else {
            view.flash(view.tr(crate::msg::effects::SELECT_CLIP_USE_ARROW_PICK_TARGET));
            cx.notify();
            return;
        };
        if direct {
            view.use_fx(self.scope, key, kind, UseFx::Toggle, cx);
        } else if self.enabled.is_some() {
            view.use_fx(self.scope, key, kind, UseFx::Inspect, cx);
        } else if self.scope == FxScope::Composition {
            view.try_browser_fx(key, kind, cx);
        } else {
            // There is no private program bus for a clip or layer. Show its
            // parameter and target without silently adding to that rack.
            let index = usize::from(kind);
            let (_, _, _, desc) = view.desk_copy().browser_effects[index];
            let label = crate::fx::CONTROLS[index].label(view.locale);
            view.flash(format!(
                "{label} · {desc}   {}",
                view.tr(crate::msg::effects::USE_ADD)
            ));
            cx.notify();
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn fx_tile(
        &self,
        kind: u8,
        cursor: Option<Placement>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.theme.palette;
        let target = Target::read(self, kind, cursor);
        let assigned = cursor.is_none() && target.enabled.is_some();
        let active = assigned && target.enabled == Some(true);
        let trial = cursor.is_none() && target.trial == Some(kind);
        let accent = if kind == crate::fx::ids::BEAT_STROBE || trial {
            p.arena_amber_text()
        } else {
            p.arena_teal_bright()
        };
        let label = self.fx_short_title(kind);
        let (title, _, _, description) = self.desk_copy().browser_effects[usize::from(kind)];
        let hints = self.surface_hints();
        let cards = target.cards;
        let side = cards && self.library_height() < 152.;
        // At 960 x 600 the remaining height after the two tools rows can
        // be just 36 px. Place the thumbnail beside the controls so the
        // name, add and destination remain visible and clickable.
        let side_h = (self.library_height() - 72.).clamp(32., 48.);
        let side_w = (side_h * 20. / 9.).min((width - 150.).max(58.)).floor();
        let keys: String = DRUM_PADS
            .iter()
            .enumerate()
            .filter(|(index, _)| self.bound_drum_effect(*index) == Some(kind))
            .map(|(_, pad)| pad.key)
            .collect();
        let owner = cx.weak_entity();
        let popup = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
            let Some(view) = owner.upgrade() else {
                return menu;
            };
            if !target.current(view.read(cx), kind) {
                return menu;
            }
            Self::fx_menu(menu, window, cx, &view, kind)
        };
        let action_icon = if cursor.is_some() {
            "icons/grid.svg"
        } else if assigned {
            "icons/power.svg"
        } else {
            "icons/plus.svg"
        };
        let direct = !self.fx_name_pending()
            && cursor.map_or_else(
                || {
                    target.key.is_some()
                        && !self.workspace.arena.audition.next_beat
                        && !self.workspace.arena.audition.compare
                },
                |c| c.destination.is_some(),
            );
        let action = h_flex()
            .id(("fx-direct", usize::from(kind)))
            .h_full()
            .w(px(24.))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(to_gpui_hsla_alpha(accent, 0.))
            .when(active, |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
            .when(hints, |b| {
                let tip = self.tr(if self.fx_name_pending() {
                    crate::msg::effects::SAVE_CANCEL_PRESET_NAME_FIRST
                } else if let Some(cursor) = cursor {
                    if cursor.destination.is_some() {
                        crate::msg::effects::PLACE_FX_LAYER
                    } else {
                        crate::msg::effects::LAYER_FULL_SELECT_EMPTY_PAD
                    }
                } else if target.key.is_none() {
                    crate::msg::effects::SELECT_CLIP_USE_ARROW_PICK_TARGET
                } else if !direct {
                    crate::msg::effects::CANCEL_QUEUED_SWITCH_EXIT_COMPARISON_BEFORE
                } else if active {
                    crate::msg::shared::BYPASS
                } else if assigned {
                    crate::msg::shared::ENABLE
                } else {
                    match target.scope {
                        FxScope::Clip => crate::msg::effects::ADD_CLIP,
                        FxScope::Layer => crate::msg::effects::ADD_LAYER,
                        FxScope::Composition if self.workspace.arena.audition.draft.is_some() => {
                            crate::msg::effects::ADD_PREVIEW
                        }
                        FxScope::Composition => crate::msg::effects::ADD_PROGRAM,
                    }
                });
                b.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            })
            .child(icon_svg(
                action_icon,
                px(14.),
                if active || kind == crate::fx::ids::BEAT_STROBE {
                    accent
                } else {
                    p.arena_muted()
                },
            ))
            .when(!direct, |b| b.opacity(0.45).cursor_default())
            .when(direct, |b| {
                b.cursor_pointer()
                    .hover(move |b| {
                        b.bg(to_gpui_rgb(p.arena_control_hover()))
                            .border_color(to_gpui_rgb(accent))
                    })
                    .on_click(cx.listener(move |view, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() == 1 {
                            target.activate(view, kind, true, window, cx);
                        }
                    }))
            });
        // The label and sample have identical click/drag semantics; the
        // small +/power and destination buttons remain separate hit regions.
        let interactive = |row: gpui::Stateful<Div>, cx: &Context<Self>| {
            row.cursor_pointer()
                .when(!self.fx_name_pending(), |tile| {
                    tile.on_drag(
                        FxDrag {
                            kind,
                            project: target.project,
                        },
                        move |_, _, _, cx| cx.new(|_| DragLabel { label, p }),
                    )
                })
                .on_click(cx.listener(move |view, ev: &gpui::ClickEvent, window, cx| {
                    if ev.click_count() == 1 {
                        target.activate(view, kind, false, window, cx);
                    }
                }))
        };
        // The description column starts at the same x for every row, even
        // when only some effects have drum bindings. Cards keep their entire
        // footer for the title; never put a tooltip over the sample plate.
        // In a narrow dock prefer a legible name and key binding to
        // a second, clipped sentence. The full text lives on hover.
        let details = !cards && width >= if self.prefs.english { 460. } else { 380. };
        let name = h_flex()
            .id(SharedString::from(format!("fx-tile-{kind}")))
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(if cards { 4. } else { 8. }))
            .pl(px(6.))
            .items_center()
            .when(!cards, |row| {
                row.pr(px(4.)).child(icon_svg(
                    list_icon(kind),
                    px(15.),
                    if active || trial || kind == crate::fx::ids::BEAT_STROBE {
                        accent
                    } else {
                        p.arena_muted()
                    },
                ))
            })
            .child(
                div()
                    .min_w_0()
                    .when(details, |title| {
                        title
                            .w(px(if self.prefs.english { 128. } else { 86. }))
                            .flex_shrink_0()
                    })
                    .when(!details, |title| title.flex_1())
                    .truncate()
                    .text_size(crate::theme::ui_px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(if active { accent } else { p.arena_text() }))
                    .child(label),
            )
            .when(details, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::compact_px(11.))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(description),
                )
            })
            .when(!keys.is_empty(), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .when(!cards, |tag| {
                            tag.px(px(4.))
                                .rounded(px(3.))
                                .bg(to_gpui_rgb(p.arena_well()))
                        })
                        .font_family(crate::theme::mono_family())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(crate::theme::compact_px(11.))
                        .text_color(to_gpui_rgb(accent))
                        .child(if keys.len() > 2 {
                            format!("{}+", &keys[..1])
                        } else {
                            keys
                        }),
                )
            })
            .when(hints, |name| {
                name.tooltip(move |window, cx| {
                    Tooltip::element(move |_, _| {
                        v_flex()
                            .max_w(px(320.))
                            .py(px(2.))
                            .gap(px(3.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(
                                div()
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(description),
                            )
                    })
                    .build(window, cx)
                })
            });
        let controls = h_flex()
            .when(!side, |row| row.w_full().flex_shrink_0())
            .when(side, |row| row.flex_1().min_w_0())
            .h(px(if side { side_h } else if cards { sample::FOOTER } else { 26. }))
            .items_center()
            .child(interactive(name, cx))
            .child(action)
            .child(
                h_flex()
                    .id(("fx-destination", usize::from(kind)))
                    .w(px(if cards { 22. } else { 24. }))
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .when(hints, |b| {
                        let tip = self.tr(crate::msg::effects::MORE);
                        b.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    })
                    .child(icon_svg("icons/chevron-down.svg", px(13.), p.arena_muted()))
                    .studio_choice(cx, popup.clone()),
            );
        v_flex()
            .when(side, |row| row.flex_row().items_center())
            .id((if cards { "fx-card" } else { "fx-list" }, usize::from(kind)))
            .flex_1()
            .min_w_0()
            .relative()
            .rounded(px(if cards { 6. } else { 3. }))
            .overflow_hidden()
            .bg(to_gpui_rgb(if cards || active || trial {
                p.arena_well()
            } else {
                p.arena_panel()
            }))
            .border_1()
            .border_color(to_gpui_rgb(if active || trial {
                accent
            } else if cards {
                p.arena_seam()
            } else {
                p.arena_panel()
            }))
            .hover(move |style| {
                style
                    .border_color(to_gpui_rgb(if cards || active || trial {
                        accent
                    } else {
                        p.arena_control()
                    }))
                    .bg(to_gpui_rgb(p.arena_control()))
            })
            .studio_menu(cx, popup)
            .when(cards, |tile| {
                let thumb = div()
                    .id(("fx-sample", usize::from(kind)))
                    .when(side, |thumb| thumb.w(px(side_w)).h(px(side_h)))
                    .when(!side, |thumb| thumb.w_full().h(px(self.fx_card_height(width))))
                    .flex_shrink_0();
                tile.child(sample::picture(
                    kind,
                    sample::policy(self, kind),
                    self.prefs.english,
                    side.then_some(side_w),
                ))
                .child(interactive(thumb, cx))
            })
            .child(controls)
            .into_any_element()
    }
}
