//! On both surfaces the first click opens the instrument. Only a new
//! pointer-down in the field can play. A menu choice is always silent.
use super::*;

impl VoidCastStudioView {
    pub(in crate::gpui_app::drum::phrases) fn glide_toggle(
        &self,
        live: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let active = if live {
            self.glide_is_live()
        } else {
            self.phrases.page == Page::Glide
        };
        let project = self.phrases.project;
        let label = if live && active {
            self.tr(crate::msg::performance::SLOTS)
        } else {
            self.tr(crate::msg::shared::GLIDE)
        };
        self.keycap("glide-show", label, active)
            .h(px(if live { 36. } else { 27. }))
            .px(px(if live { 9. } else { 11. }))
            .text_size(crate::theme::compact_px(12.))
            .on_click(
                cx.listener(move |desk, event: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if !window.is_window_active()
                        || event.click_count() > 1
                        || !desk.phrase_surface_allowed()
                        || project != desk.workspace.arena.project_generation
                    {
                        return;
                    }
                    if live && desk.phrase_strip_open() {
                        if active != desk.glide_is_live() {
                            return;
                        }
                        desk.reset_glide_surface();
                        desk.phrases.glide.live_open = !active;
                        desk.phrases.invalidate();
                        desk.focus_handle.focus(window);
                        cx.notify();
                    } else if !live && desk.editing_phrases() {
                        desk.edit_phrase(if active { Edit::Back } else { Edit::Glide }, window, cx);
                    }
                }),
            )
    }

    fn glide_selector(&self, side: usize, bus: Bus, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let palette = self.theme.palette;
        let pads = self.phrases.glide.pads;
        let pad = pads[side];
        let possible = voice(&self.workspace.arena.drum, pad).is_some();
        let tint = if !possible {
            palette.arena_red_text()
        } else if side == 0 {
            palette.arena_teal_bright()
        } else if palette.background.r < 0x40 {
            Color::hex(0xc8b1ff)
        } else {
            Color::hex(0x6449ac)
        };
        let owner = cx.weak_entity();
        let which = if side == 0 {
            self.tr(crate::msg::performance::LEFT_FX)
        } else {
            self.tr(crate::msg::performance::RIGHT_FX)
        };
        let project = self.phrases.project;
        let label = format!("{}   {}   ▾", DRUM_PADS[pad].key, self.lane_caption(pad));
        let button = self
            .keycap(
                if side == 0 {
                    "glide-left"
                } else {
                    "glide-right"
                },
                label,
                false,
            )
            .px(px(8.))
            .min_w(px(94.))
            .h(px(27.))
            .text_size(crate::theme::compact_px(12.))
            .text_color(to_gpui_rgb(tint))
            .border_color(to_gpui_rgb(pad_tint(palette.arena_control(), tint, 0.41)));
        // In performance mode a desktop context menu would steal focus
        // and can overlap both the slide field and Stop. Use the gap
        // between the two stationary selectors for silent pad choices.
        if bus == Bus::Program {
            let chosen = self.phrases.glide.live_side == Some(side);
            return button
                .w(px(113.))
                .px_0()
                .when(chosen, |v| v.border_2().border_color(to_gpui_rgb(tint)))
                .on_click(cx.listener(move |desk, ev: &gpui::ClickEvent, w, cx| {
                    cx.stop_propagation();
                    if ev.click_count() > 1
                        || !w.is_window_active()
                        || !desk.glide_is_live()
                        || desk.workspace.arena.project_generation != project
                        || desk.phrases.glide.pads != pads
                        || desk.phrases.glide.touch.is_some()
                        || !desk.phrase_surface_allowed()
                    {
                        return;
                    }
                    desk.phrases.glide.live_side = (!chosen).then_some(side);
                    desk.focus_handle.focus(w);
                    cx.notify();
                }));
        }
        button.studio_choice(cx, move |menu, _, cx| {
            let Some(owner) = owner.upgrade() else {
                return menu;
            };
            let view = owner.read(cx);
            if view.glide_bus() != Some(bus)
                || view.phrases.glide.pads != pads
                || view.phrases.project != project
            {
                return menu;
            }
            let mut menu =
                context_ui::panel(menu, palette, which, view.tr(crate::msg::shared::GLIDE)).min_w(px(234.));
            for (i, key) in DRUM_PADS.iter().enumerate() {
                let label = format!("{}    {}", key.key, view.lane_caption(i));
                let chosen = pads.contains(&i);
                let disabled = voice(&view.workspace.arena.drum, i).is_none();
                let mark = if i == pad {
                    view.tr(crate::msg::shared::CURRENT)
                } else if chosen {
                    view.tr(crate::msg::performance::OTHER_SIDE)
                } else if disabled {
                    view.tr(crate::msg::performance::UNAVAILABLE)
                } else {
                    ""
                };
                let icon = if chosen {
                    "icons/check.svg"
                } else if disabled {
                    "icons/lock.svg"
                } else {
                    "icons/zap.svg"
                };
                let entry = context_ui::action(palette, icon, label, mark);
                if chosen || disabled {
                    menu = menu.item(entry.disabled(true));
                    continue;
                }
                let weak = owner.downgrade();
                let patch = (
                    view.workspace.arena.drum.effect(i),
                    view.workspace.arena.drum.config(i),
                );
                menu = menu.item(entry.on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |desk, cx| {
                        let drum = &desk.workspace.arena.drum;
                        if !window.is_window_active()
                            || desk.glide_bus() != Some(bus)
                            || desk.workspace.arena.project_generation != project
                            || !desk.phrase_surface_allowed()
                            || desk.phrases.glide.pads != pads
                            || desk.phrases.glide.touch.is_some()
                            || patch != (drum.effect(i), drum.config(i))
                            || voice(drum, i).is_none()
                        {
                            return;
                        }
                        desk.phrases.glide.pads[side] = i;
                        desk.phrases.glide.trail.clear();
                        desk.focus_handle.focus(window);
                        cx.notify();
                    });
                }));
            }
            menu
        })
    }

    fn glide_live_keys(&self, side: usize, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex().items_center().gap(px(4.)).min_w_0().flex_1();
        let pads = self.phrases.glide.pads;
        let project = self.phrases.project;
        for (i, key) in DRUM_PADS.iter().enumerate() {
            let allowed = !pads.contains(&i) && voice(&self.workspace.arena.drum, i).is_some();
            let button = self
                .keycap(format!("glide-pick-{i}"), key.key, pads[side] == i)
                .px_0()
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .text_size(crate::theme::compact_px(12.))
                .when(!allowed, |v| {
                    v.cursor_default()
                        .when(pads[side] != i, |v| v.opacity(0.38))
                })
                .when(allowed, |v| {
                    v.on_click(cx.listener(move |desk, ev: &gpui::ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if ev.click_count() > 1
                            || !w.is_window_active()
                            || !desk.glide_is_live()
                            || desk.workspace.arena.project_generation != project
                            || !desk.phrase_surface_allowed()
                            || desk.phrases.glide.pads != pads
                            || desk.phrases.glide.live_side != Some(side)
                            || desk.phrases.glide.touch.is_some()
                            || voice(&desk.workspace.arena.drum, i).is_none()
                        {
                            return;
                        }
                        desk.phrases.glide.pads[side] = i;
                        desk.phrases.glide.trail.clear();
                        desk.cancel_glide_choice();
                        desk.focus_handle.focus(w);
                        cx.notify();
                    }))
                });
            row = row.child(button);
        }
        row
    }

    pub(in crate::gpui_app::drum::phrases) fn glide_surface(&self, cx: &mut Context<Self>) -> Div {
        let Some(bus) = self.glide_bus() else {
            return div();
        };
        let p = self.theme.palette;
        let live = bus == Bus::Program;
        let g = &self.phrases.glide;
        let target = self.glide_target();
        let label = if Target::new(
            bus,
            self.phrases.project,
            g.pads,
            &self.workspace.arena.drum,
        )
        .is_none()
        {
            self.tr(crate::msg::performance::CHOOSE_TWO_AVAILABLE_PADS)
                .to_string()
        } else if target.is_none() {
            self.tr(crate::msg::performance::GLIDE_PAUSED).to_string()
        } else if let Some(touch) = &g.touch {
            let [a, b] = pressure(touch.xy, touch.soft);
            format!(
                "{}   {:>3}%      {}   {:>3}%",
                DRUM_PADS[g.pads[0]].key,
                (u32::from(a) * 100 + 63) / 127,
                DRUM_PADS[g.pads[1]].key,
                (u32::from(b) * 100 + 63) / 127
            )
        } else {
            self.tr(crate::msg::performance::BLEND_LEFT_RIGHT_STRENGTH)
                .to_string()
        };
        let band = h_flex()
            .w_full()
            .items_center()
            .flex_shrink_0()
            .gap(px(8.))
            .child(self.glide_selector(0, bus, cx))
            .child(if let Some(side) = g.live_side.filter(|_| live) {
                self.glide_live_keys(side, cx)
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_center()
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(if g.touch.is_some() {
                        p.arena_text()
                    } else {
                        p.arena_muted()
                    }))
                    .child(label)
            })
            .child(self.glide_selector(1, bus, cx));
        let cursor = g.touch.as_ref().map(|t| t.xy);
        let field = div()
            .id("glide-surface")
            .relative()
            .w_full()
            .min_h_0()
            .flex_1()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()))
            .when(target.is_none(), |v| v.opacity(0.49))
            .when_some(target, |v, target| {
                let frame = Rc::new(Cell::new(Bounds::<Pixels>::default()));
                let measure = frame.clone();
                let owner = cx.weak_entity();
                v.cursor(gpui::CursorStyle::Crosshair)
                    .child(
                        gpui::canvas(
                            move |b, _, _| measure.set(b),
                            move |b, _, window, _| {
                                window.on_mouse_event(
                                    move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                                        if phase.capture() && ev.dragging() {
                                            let _ = owner.update(cx, |desk, cx| {
                                                if desk.phrases.glide.touch.is_none() {
                                                    return;
                                                }
                                                if let Some(xy) = location(b, ev.position) {
                                                    desk.move_glide(target, xy, None, window, cx);
                                                } else if desk.release_glide() {
                                                    cx.notify();
                                                }
                                            });
                                        }
                                    },
                                );
                            },
                        )
                        .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |desk, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if ev.modifiers.platform || ev.modifiers.control || ev.modifiers.alt {
                                return;
                            }
                            if let Some(xy) = location(frame.get(), ev.position) {
                                desk.move_glide(target, xy, Some(ev.modifiers.shift), window, cx);
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|desk, _, _, cx| {
                            if desk.release_glide() {
                                cx.notify();
                            }
                        }),
                    )
            })
            .child(
                pad::pad(p, g.trace(Instant::now()), cursor, live)
                    .absolute()
                    .left_0()
                    .top_0(),
            );
        v_flex()
            .w_full()
            .min_h_0()
            .gap(px(6.))
            .when(live, |v| v.h(px(134.)))
            .when(!live, |v| v.h_full())
            .child(band)
            .child(field)
    }
}
