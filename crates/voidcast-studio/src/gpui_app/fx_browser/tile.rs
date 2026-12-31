//! Independent hit regions: the name inspects or previews, the left button
//! edits a specific rack, and the chevron opens the same menu as right-click.
use super::*;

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
        let (_, _, _, description) = self.desk_copy().browser_effects[usize::from(kind)];
        let cards = target.cards;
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
            .rounded(px(if cards { 4. } else { 2. }))
            .bg(to_gpui_rgb(if active {
                p.arena_control_hover()
            } else if !cards {
                p.arena_well()
            } else {
                p.arena_control()
            }))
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
                            .border_1()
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
        let name = h_flex()
            .id(SharedString::from(format!("fx-tile-{kind}")))
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(4.))
            .pl(px(5.))
            .items_center()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(crate::theme::ui_px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(if active { accent } else { p.arena_text() }))
                    .child(label),
            )
            .when(!cards && width >= 355., |row| {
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
            .when(!cards && self.surface_hints(), |tile| {
                tile.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(format!("{label} · {description}"))
                        .build(window, cx)
                })
            });
        let controls = h_flex()
            .w_full()
            .h(px(if cards { sample::FOOTER } else { 23. }))
            .flex_shrink_0()
            .items_center()
            .child(action)
            .child(interactive(name, cx))
            .child(
                h_flex()
                    .id(("fx-destination", usize::from(kind)))
                    .w(px(22.))
                    .h_full()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child(icon_svg("icons/chevron-down.svg", px(13.), p.arena_muted()))
                    .studio_choice(cx, popup.clone()),
            );
        v_flex()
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
                    .border_color(to_gpui_rgb(accent))
                    .bg(to_gpui_rgb(p.arena_control()))
            })
            .studio_menu(cx, popup)
            .when(cards, |tile| {
                let thumb = div()
                    .id(("fx-sample", usize::from(kind)))
                    .w_full()
                    .h(px(sample::thumb_height(width)))
                    .flex_shrink_0();
                tile.child(sample::picture(
                    kind,
                    self.surface_hints() && !self.fx_name_pending(),
                    self.prefs.english,
                ))
                .child(interactive(thumb, cx))
            })
            .child(controls)
            .into_any_element()
    }
}
