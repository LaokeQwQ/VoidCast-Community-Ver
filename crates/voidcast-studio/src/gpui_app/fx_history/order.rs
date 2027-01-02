//! Rack order is committed immediately. Only the two affected labels ease into
//! place; their controls and drag targets stay still during the transition.
use super::*;
use crate::workspace::ArenaEffectSlot;
use gpui_component::tooltip::Tooltip;

pub(super) fn unlocked(key: Key, ws: &StudioWorkspace) -> bool {
    ws.mode == StudioMode::Authoring
        && !ws.arena.take_active
        && !ws.arena.freeze_hold
        && (key.target != FxTarget::Preview
            || !(ws.arena.audition.next_beat || ws.arena.audition.compare))
}

pub(super) fn neighbor(rack: &Rack, from: usize, up: bool) -> Option<(usize, u8)> {
    let to = from.checked_add_signed(if up { -1 } else { 1 })?;
    Some((to, rack.get(to)?.kind_id))
}

#[derive(Clone, Copy)]
pub(super) struct Motion {
    key: Key,
    // Source and destination each carry the kind now occupying that slot.
    source: (usize, u8),
    destination: (usize, u8),
    started: Instant,
}

impl Motion {
    pub(super) fn new(key: Key, source: (usize, u8), destination: (usize, u8)) -> Self {
        Self {
            key,
            source,
            destination,
            started: Instant::now(),
        }
    }

    fn sample(self, key: Key, row: (usize, u8), now: Instant) -> (f32, f32) {
        let primary = row == self.destination;
        if key != self.key || !(primary || row == self.source) {
            return (0., 0.);
        }
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let direction = if (self.source.0 > self.destination.0) == primary {
            1.
        } else {
            -1.
        };
        let shift = direction * 6. * (1. - elapsed / 0.18).max(0.).powi(2);
        // Keep the landing edge visible a little beyond the physical move.
        let edge = if primary {
            ((0.52 - elapsed) / 0.36).clamp(0., 1.)
        } else {
            0.
        };
        (shift.round(), edge)
    }
}

impl VoidCastStudioView {
    fn rack_icon(
        &self,
        id: String,
        path: &'static str,
        ink: Color,
        tip: SharedString,
        enabled: bool,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        h_flex()
            .id(SharedString::from(id))
            .size(px(22.))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .when(self.surface_hints(), |b| {
                b.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .when(!enabled, |b| b.opacity(0.35).cursor_default())
            .when(enabled, |b| {
                b.cursor_pointer()
                    .hover(move |style| style.bg(to_gpui_rgb(p.arena_control_hover())))
                    .active(move |style| style.bg(to_gpui_rgb(p.arena_well())))
            })
            .child(icon_svg(path, px(14.), ink))
    }

    fn fx_order(
        &self,
        key: Key,
        from: usize,
        expanded: Option<u8>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let rack = key.target.rack(&self.workspace)?;
        if rack.len() < 2 || self.workspace.mode != StudioMode::Authoring {
            return None;
        }
        let kind = rack.get(from)?.kind_id;
        let p = self.theme.palette;
        let ready =
            self.context_editable() && !self.fx_name_pending() && unlocked(key, &self.workspace);
        let mut order = h_flex()
            .flex_shrink_0()
            .gap(px(1.))
            .rounded(px(4.))
            .bg(to_gpui_rgb(p.arena_well()));
        for (up, path, label) in [
            (
                true,
                "icons/arrow-up.svg",
                self.tr(crate::msg::fx_history::MOVE_FX_UP),
            ),
            (
                false,
                "icons/arrow-down.svg",
                self.tr(crate::msg::fx_history::MOVE_FX_DOWN),
            ),
        ] {
            let pair = neighbor(rack, from, up);
            let enabled = ready && pair.is_some();
            let tip = match pair {
                Some((to, _)) => format!("{label}  ·  {} → {}", from + 1, to + 1).into(),
                None => SharedString::from(label),
            };
            let button = self.rack_icon(
                format!("fx-order-{}-{up}", fx_identity((key, kind))),
                path,
                p.arena_text(),
                tip,
                enabled,
            );
            order = order.child(button.when(enabled, |b| {
                b.on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if ev.click_count() != 1
                        || !window.is_window_active()
                        || !this.context_editable()
                        || this.fx_name_pending()
                    {
                        return;
                    }
                    // Do not move a different pair after another controller edits the chain.
                    let unchanged = key.target.rack(&this.workspace).is_some_and(|rack| {
                        rack.get(from).map(|fx| fx.kind_id) == Some(kind)
                            && neighbor(rack, from, up) == pair
                    });
                    if unchanged
                        && this.fx_history.reorder(
                            this.fx_scope,
                            &mut this.workspace,
                            key,
                            kind,
                            up,
                        )
                    {
                        // The implicit first expanded slot must follow its FX, not its index.
                        this.fx_browser.open = Some((key, expanded));
                        cx.notify();
                    } else {
                        this.flash(this.tr(crate::msg::fx_history::EFFECT_CHANGED_CHOOSE_AGAIN));
                        cx.notify();
                    }
                }))
            }));
        }
        Some(order)
    }

    pub(in crate::gpui_app) fn fx_rack_header(
        &self,
        key: Key,
        position: usize,
        fx: &ArenaEffectSlot,
        expanded: Option<u8>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let kind = fx.kind_id;
        let id = fx_identity((key, kind));
        let p = self.theme.palette;
        let open = expanded == Some(kind);
        let enabled = self.context_editable() && !self.fx_name_pending();
        let title = self
            .desk_copy()
            .browser_effects
            .get(kind as usize)
            .map_or(fx.name, |s| s.0);
        let label = if self.prefs.english {
            title
        } else {
            title.split_whitespace().next().unwrap_or(title)
        };
        let (shift, edge) = self
            .fx_history
            .motion
            .map(|m| m.sample(key, (position, kind), Instant::now()))
            .unwrap_or_default();
        let fold = h_flex()
            .id(SharedString::from(format!("fx-fold-{id}")))
            .h_full()
            .min_w_0()
            .flex_1()
            .gap(px(4.))
            .items_center()
            .cursor_pointer()
            .child(icon_svg(
                if open {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                px(13.),
                p.arena_muted(),
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .top(px(shift))
                    .items_center()
                    .gap(px(5.))
                    .when(width >= 280., |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .font_family(crate::theme::mono_family())
                                .text_size(crate::theme::compact_px(10.))
                                .text_color(to_gpui_rgb(if edge > 0. {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_muted()
                                }))
                                .child(format!("{:02}", position + 1)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::ui_px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(if fx.bypassed {
                                p.arena_muted()
                            } else {
                                p.arena_text()
                            }))
                            .child(label),
                    ),
            )
            .when(self.surface_hints(), |b| {
                b.tooltip(move |window, cx| Tooltip::new(title).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if key.matches(this.fx_scope, &this.workspace) {
                    this.fx_browser.open = Some((key, (!open).then_some(kind)));
                    cx.notify();
                }
            }))
            .on_drag(
                FxDrag {
                    kind,
                    project: key.project,
                },
                move |_, _, _, cx| cx.new(|_| fx_browser::DragLabel { label: title, p }),
            );

        let menu_owner = cx.entity();
        h_flex()
            .id(SharedString::from(format!("fx-row-{id}")))
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .rounded(px(4.))
            .border_1()
            .border_color(to_gpui_hsla_alpha(p.arena_teal_bright(), edge))
            .items_center()
            .bg(to_gpui_rgb(p.arena_header()))
            .gap(px(2.))
            .px(px(3.))
            .child(fold)
            .when(open, |row| {
                let mode = fx.blend_mode.label();
                let tip = format!("{} · {mode}", self.tr(crate::msg::shared::BLEND));
                row.child(
                    self.rack_icon(
                        format!("fx-blend-{id}"),
                        "icons/layers.svg",
                        p.arena_muted(),
                        tip.into(),
                        enabled,
                    )
                    .when(width >= 370., |button| {
                        button
                            .w(px(82.))
                            .gap(px(4.))
                            .text_size(crate::theme::compact_px(10.))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(mode)
                    })
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_fx(key, kind, FxEdit::Blend);
                            cx.notify();
                        }))
                    }),
                )
            })
            .children(self.fx_order(key, position, expanded, cx))
            .child(
                self.rack_icon(
                    format!("fx-tog-{id}"),
                    "icons/power.svg",
                    if fx.bypassed {
                        p.arena_muted()
                    } else {
                        p.arena_teal_bright()
                    },
                    self.tr(if fx.bypassed {
                        crate::msg::shared::ENABLE
                    } else {
                        crate::msg::shared::BYPASS
                    })
                    .into(),
                    true,
                )
                .when(!fx.bypassed, |button| {
                    button.bg(to_gpui_hsla_alpha(p.arena_teal(), 0.15))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_fx(key, kind, FxEdit::Bypass);
                    cx.notify();
                })),
            )
            .child(
                self.rack_icon(
                    format!("fx-remove-{id}"),
                    "icons/trash.svg",
                    p.arena_muted(),
                    self.tr(crate::msg::effects::REMOVE_EFFECT).into(),
                    enabled,
                )
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        if !this.edit_fx(key, kind, FxEdit::Remove) {
                            this.flash(this.tr(crate::msg::desk::FX_TARGET_CHANGED_LOCKED));
                        }
                        cx.notify();
                    }))
                }),
            )
            .studio_menu(cx, move |menu, window, cx| {
                Self::fx_menu(menu, window, cx, &menu_owner, kind)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_feedback_is_directional_short_and_bound_to_the_actual_pair() {
        let ws = StudioWorkspace::new();
        let key = Key::new(FxTarget::Program, &ws);
        let m = Motion::new(key, (1, 3), (0, 7));
        let start = m.started;
        let (primary, edge) = m.sample(key, (0, 7), start);
        assert!(primary > 0. && edge > 0.);
        assert_eq!(m.sample(key, (1, 3), start), (-primary, 0.));
        assert_eq!(m.sample(key, (1, 7), start), (0., 0.));
        assert_eq!(
            m.sample(Key::new(FxTarget::Preview, &ws), (0, 7), start),
            (0., 0.)
        );
        let settled = m.sample(key, (0, 7), start + Duration::from_millis(210));
        assert_eq!(settled.0, 0.);
        assert!(settled.1 > 0.);
        assert_eq!(
            m.sample(key, (0, 7), start + Duration::from_millis(550)),
            (0., 0.)
        );
    }

    #[test]
    fn locked_preview_reorder_keeps_the_pending_take_and_no_history() {
        let mut ws = StudioWorkspace::new();
        let scope = FxScope::Composition;
        let mut history = History::default();
        let rack = vec![
            crate::fx::new_slot(4).unwrap(),
            crate::fx::new_slot(8).unwrap(),
        ];
        assert!(ws.audition_rack(rack.clone()));
        let key = Key::new(FxTarget::Preview, &ws);
        ws.arena.audition.next_beat = true;
        assert!(!history.reorder(scope, &mut ws, key, 8, true));
        assert!(ws.arena.audition.next_beat);
        assert_eq!(ws.edited_rack(), &rack);
        assert!(history.motion.is_none());
        ws.arena.audition.next_beat = false;
        assert!(history.reorder(scope, &mut ws, key, 8, true));
        assert!(history.motion.is_some());
        assert_eq!(ws.edited_rack()[0].kind_id, 8);
        assert!(history.frames.is_empty());
    }
}
