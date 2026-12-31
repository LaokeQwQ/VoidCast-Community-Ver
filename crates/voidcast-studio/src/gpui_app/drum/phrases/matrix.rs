//! Eight hit regions, not 128 widgets. Painted steps and the pointer use
//! exactly the same half-open coordinate system at fractional DPI.
use super::*;
use gpui::{Bounds, MouseButton, Pixels};
use gpui_component::menu::PopupMenu;
use std::{cell::Cell, rc::Rc};

mod route;
mod timing;

/// The source of a one-way move can have zero strength: the user may be
/// rescuing a gesture. A swap must have two visible destinations.
pub(super) fn lane_destination_allowed(
    drum: &DrumState,
    from: usize,
    to: usize,
    swap: bool,
) -> bool {
    from != to
        && drum.allows_automation(from)
        && drum.allows_automation(to)
        && drum.config(to).strength > 0
        && (!swap || drum.config(from).strength > 0)
}

fn step_at(width: f32, x: f32) -> Option<usize> {
    (width.is_finite() && x.is_finite() && width >= 16. && x >= 0. && x < width)
        .then(|| ((x / width * 16.).floor() as usize).min(15))
}

fn hit(b: Bounds<Pixels>, pt: gpui::Point<Pixels>) -> Option<usize> {
    if !b.contains(&pt) {
        return None;
    }
    step_at(f32::from(b.size.width), f32::from(pt.x - b.left()))
}

struct PaintedLane {
    levels: [u8; 16],
    timing: [(u32, u32); 16],
}

fn paint_steps(
    b: Bounds<Pixels>,
    window: &mut Window,
    p: StudioPalette,
    lane: PaintedLane,
    cursor: Option<usize>,
    preview: bool,
    safe: bool,
) {
    let h = f32::from(b.size.height);
    let w = f32::from(b.size.width) / 16.;
    if w < 6. || h < 7. {
        return;
    }
    let hover = hit(b, window.mouse_position());
    let highlight = if preview {
        p.arena_amber_text()
    } else {
        p.arena_teal_bright()
    };
    let ink = if safe {
        p.arena_teal_bright()
    } else {
        p.arena_red_text()
    };
    let base = p.arena_control();
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        Bounds::new(point(b.left() + px(x), b.top() + px(y)), size(px(w), px(h)))
    };
    for (i, value) in lane.levels.into_iter().enumerate() {
        let pos = (i as f32) * w;
        let x = pos + if i % 4 == 0 { 3. } else { 1.5 };
        let width = w - if i % 4 == 0 || i % 4 == 3 { 4.5 } else { 3. };
        let level = f32::from(value) / 127.;
        let hot = cursor == Some(i);
        let over = hover == Some(i);
        let bg = if value != 0 {
            pad_tint(base, ink, 0.10 + level * 0.38)
        } else if hot {
            pad_tint(base, highlight, 0.32)
        } else if over {
            p.arena_control_hover()
        } else if i % 4 == 0 {
            base
        } else {
            pad_tint(
                p.arena_well(),
                base,
                if (i / 4) % 2 == 0 { 0.57 } else { 0.40 },
            )
        };
        let radius = px((h * 0.18).clamp(2., 5.));
        let mut step =
            gpui::fill(rect(x, 1.5, width, h - 3.), to_gpui_rgb(bg)).corner_radii(radius);
        if hot || over {
            step = step
                .border_widths(px(if hot { 2. } else { 1. }))
                .border_color(to_gpui_rgb(if hot { highlight } else { p.arena_muted() }));
        }
        window.paint_quad(step);
        if value != 0 {
            let bar_w = (width - 5.).max(1.);
            let left = x + 2.5;
            let bottom = h - 4.;
            let bar = timing::Bar::new(bar_w, h, level);
            window.paint_quad(
                gpui::fill(
                    rect(left, bottom - bar.height, bar_w, bar.height),
                    to_gpui_rgb(ink),
                )
                .corner_radii(px(2.)),
            );
            bar.marks(lane.timing[i], |dx, up, width, height| {
                window.paint_quad(
                    gpui::fill(
                        rect(left + dx, bottom - up, width, height),
                        to_gpui_rgb(p.arena_well()),
                    )
                    .corner_radii(px(0.8)),
                );
            });
        } else if over && safe {
            let center = x + width * 0.5;
            for (dx, dy) in [(7., 1.4), (1.4, 7.)] {
                window.paint_quad(gpui::fill(
                    rect(center - dx * 0.5, (h - dy) * 0.5, dx, dy),
                    to_gpui_rgb(p.arena_text()),
                ));
            }
        }
    }
}

fn step_menu(
    menu: PopupMenu,
    entity: &Entity<VoidCastStudioView>,
    pad: usize,
    step: usize,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let desk = entity.read(cx);
    if !desk.editing_phrases() || desk.phrases.book.busy() || desk.phrases.page != Page::Steps {
        return menu;
    }
    let owner = entity.downgrade();
    let revision = desk.phrases.revision;
    let which = desk.phrases.slot;
    let p = desk.theme.palette;
    let safe = desk.workspace.arena.drum.allows_automation(pad);
    let velocity = desk
        .phrases
        .selected()
        .phrase()
        .map_or(0, |d| d.lanes()[pad][step]);
    let menu = context_ui::panel(
        menu,
        p,
        format!("{}  ·  {}", DRUM_PADS[pad].key, desk.lane_caption(pad)),
        format!("{}   {}.{}", LETTERS[which], step / 4 + 1, step % 4 + 1),
    );
    let entry = |button: PopupMenuItem, velocity: u8, hold: usize| {
        let owner = owner.clone();
        button.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |this, cx| {
                if this.phrases.slot == which
                    && this.phrases.revision == revision
                    && this.phrases.page == Page::Steps
                {
                    this.edit_phrase(
                        Edit::Set {
                            pad,
                            step,
                            velocity,
                            hold,
                        },
                        window,
                        cx,
                    );
                }
            });
        })
    };
    let mut menu = menu;
    if safe {
        for (v, zh, en) in [
            (SOFT, crate::msg::performance::SOFT_MATRIX.0, crate::msg::performance::SOFT_MATRIX.1),
            (MEDIUM, crate::msg::performance::MEDIUM.0, crate::msg::performance::MEDIUM.1),
            (HARD, crate::msg::performance::HARD_MATRIX.0, crate::msg::performance::HARD_MATRIX.1),
        ] {
            menu = menu.item(entry(
                context_ui::action(p, "icons/zap.svg", desk.t(zh, en), v.to_string()),
                v,
                0,
            ));
        }
        menu = menu.separator();
        let v = if velocity != 0 {
            velocity
        } else {
            desk.phrases.ink
        };
        for (count, zh, en) in [
            (1, crate::msg::performance::HOLD_ONE_STEP.0, crate::msg::performance::HOLD_ONE_STEP.1),
            (2, crate::msg::performance::HOLD_HALF_BEAT.0, crate::msg::performance::HOLD_HALF_BEAT.1),
            (4, crate::msg::performance::HOLD_ONE_BEAT.0, crate::msg::performance::HOLD_ONE_BEAT.1),
        ] {
            let button =
                context_ui::action(p, "icons/clock.svg", desk.t(zh, en), format!("×{count}"));
            menu = menu.item(if count <= 16 - step {
                entry(button, v, count)
            } else {
                button.disabled(true)
            });
        }
    } else {
        menu = menu.item(
            context_ui::action(
                p,
                "icons/lock.svg",
                desk.tr(crate::msg::performance::MANUAL_TRIGGERS_ONLY),
                "",
            )
            .disabled(true),
        );
    }
    menu.separator().item(entry(
        context_ui::danger(p, "icons/trash.svg", desk.tr(crate::msg::performance::ERASE_STEP), "")
            .disabled(velocity == 0),
        0,
        0,
    ))
}

impl VoidCastStudioView {
    pub(super) fn lane_caption(&self, pad: usize) -> &'static str {
        self.workspace.arena.drum.effect(pad).map_or_else(
            || DRUM_PADS[pad].label(self.prefs.english),
            |id| bound_caption(id, self.prefs.english, true),
        )
    }

    pub(in crate::gpui_app) fn end_phrase_stroke(&mut self) {
        self.phrases.stroke = None;
        self.release_glide();
    }

    fn brush_cell(
        &mut self,
        pad: usize,
        step: usize,
        begin: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editing_phrases()
            || !self.phrase_surface_allowed()
            || self.command_surface.is_some()
            || self.phrases.page != Page::Steps
            || self.phrases.book.busy()
            || !window.is_window_active()
        {
            self.end_phrase_stroke();
            return;
        }
        let (first, velocity, more) = if let Some(soft) = begin {
            self.end_phrase_stroke();
            self.focus_handle.focus(window);
            let filled = self
                .phrases
                .selected()
                .phrase()
                .is_some_and(|p| p.lanes()[pad][step] > 0);
            let v = if filled {
                0
            } else if soft {
                SOFT
            } else {
                self.phrases.ink
            };
            if v > 0 && !self.workspace.arena.drum.allows_automation(pad) {
                self.phrases
                    .notify(self.tr(crate::msg::performance::PAD_ONLY_ACCEPTS_MANUAL_HITS_MATRIX));
                cx.notify();
                return;
            }
            (step, v, false)
        } else if let Some(Stroke {
            pad: from,
            last,
            velocity,
        }) = self.phrases.stroke
        {
            if from != pad || last == step {
                return;
            }
            let first = if step > last { last + 1 } else { last - 1 };
            (first, velocity, true)
        } else {
            return;
        };
        let slot = self.phrases.slot;
        if self.phrases.work[slot].stroke(pad, first, step, velocity, more) {
            self.phrases.update_draft();
            self.refresh_draft_preview();
            cx.notify();
        }
        self.phrases.stroke = Some(Stroke {
            pad,
            last: step,
            velocity,
        });
        cx.stop_propagation();
    }

    pub(super) fn phrase_grid(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let slot = self.phrases.slot;
        let drum = &self.workspace.arena.drum;
        let draft = self.phrases.selected();
        let preview = self.gpu.phrase_preview_step().is_some();
        let playing = drum.active_phrase() == Some(slot as u64 + 1) && !draft.changed;
        let cursor = if preview {
            self.gpu.phrase_preview_step()
        } else if playing {
            drum.loop_step()
        } else {
            None
        };
        let name_width = if self.window_size.0 >= 1300. {
            117.
        } else {
            91.
        };
        let lanes = draft.phrase().map_or([[0; 16]; 8], DrumPhrase::lanes);
        let mut ruler = h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(20.))
            .items_center()
            .child(
                div()
                    .w(px(name_width))
                    .px(px(4.))
                    .text_size(crate::theme::compact_px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(if preview {
                        p.arena_amber_text()
                    } else if playing {
                        p.arena_teal_bright()
                    } else {
                        p.arena_muted()
                    }))
                    .child(if preview {
                        self.tr(crate::msg::performance::PREVIEW_MATRIX)
                    } else if playing {
                        self.tr(crate::msg::performance::PLAYING)
                    } else {
                        self.tr(crate::msg::performance::DRAFT_GROOVE)
                    }),
            );
        for beat in 0..4 {
            let active = cursor.is_some_and(|step| step / 4 == beat);
            let ink = if !active {
                p.arena_muted()
            } else if preview {
                p.arena_amber_text()
            } else {
                p.arena_teal_bright()
            };
            ruler = ruler.child(
                h_flex()
                    .flex_1()
                    .mx(px(3.))
                    .gap(px(7.))
                    .items_center()
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(ink))
                            .child(["1", "2", "3", "4"][beat]),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(if active { 2. } else { 1. }))
                            .bg(to_gpui_rgb(if active { ink } else { p.arena_control() })),
                    ),
            );
        }
        let mut rows = v_flex().size_full().child(ruler);
        for (pad, lane) in lanes.into_iter().enumerate() {
            let safe = drum.allows_automation(pad);
            let enabled = safe || lane.iter().any(|v| *v > 0);
            let tone = if !safe {
                p.arena_red_text()
            } else if lane.iter().any(|n| *n != 0) {
                p.arena_teal_bright()
            } else {
                p.arena_text()
            };
            let painted = PaintedLane {
                levels: lane,
                timing: draft
                    .phrase()
                    .map_or([(0, 0); 16], |phrase| phrase.stroke_timing(pad)),
            };
            let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
            let read = bounds.clone();
            let down = bounds.clone();
            let movement = bounds.clone();
            let view = cx.weak_entity();
            let steps = div()
                .id(("phrase-lane", pad))
                .flex_1()
                .min_w_0()
                .h_full()
                .when(enabled, |v| v.cursor_pointer())
                .child(
                    gpui::canvas(
                        move |b, _, _| read.set(b),
                        move |b, _, window, _| {
                            paint_steps(b, window, p, painted, cursor, preview, safe)
                        },
                    )
                    .size_full(),
                )
                .studio_menu(cx, move |menu, window, cx| {
                    let Some(owner) = view.upgrade() else {
                        return menu;
                    };
                    let Some(step) = hit(bounds.get(), window.mouse_position()) else {
                        return menu;
                    };
                    step_menu(menu, &owner, pad, step, cx)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if ev.modifiers.control || ev.modifiers.platform || ev.modifiers.alt {
                            return;
                        }
                        if let Some(step) = hit(down.get(), ev.position) {
                            this.brush_cell(pad, step, Some(ev.modifiers.shift), window, cx);
                        }
                    }),
                )
                .on_mouse_move(
                    cx.listener(move |this, ev: &gpui::MouseMoveEvent, window, cx| {
                        if ev.dragging() && this.phrases.stroke.is_some() {
                            if let Some(step) = hit(movement.get(), ev.position) {
                                this.brush_cell(pad, step, None, window, cx);
                            }
                        }
                    }),
                );
            rows = rows.child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .items_center()
                    .child(
                        h_flex()
                            .id(("phrase-lane-head", pad))
                            .w(px(name_width))
                            .flex_shrink_0()
                            .h_full()
                            .rounded(px(4.))
                            .gap(px(4.))
                            .items_center()
                            .child(
                                div()
                                    .w(px(20.))
                                    .flex_shrink_0()
                                    .text_center()
                                    .rounded(px(4.))
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .font_family(crate::theme::mono_family())
                                    .font_weight(FontWeight::BOLD)
                                    .bg(to_gpui_rgb(p.arena_well()))
                                    .text_color(to_gpui_rgb(tone))
                                    .child(DRUM_PADS[pad].key),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::compact_px(11.5))
                                    .text_color(to_gpui_rgb(if safe {
                                        p.arena_text()
                                    } else {
                                        tone
                                    }))
                                    .child(if safe {
                                        self.lane_caption(pad)
                                    } else {
                                        self.tr(crate::msg::shared::MANUAL)
                                    }),
                            )
                            .when(!self.phrases.book.busy(), |v| {
                                let weak = cx.weak_entity();
                                v.cursor_pointer()
                                    .hover(move |v| v.bg(to_gpui_rgb(p.arena_control_hover())))
                                    .child(icon_svg(
                                        if safe {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/lock.svg"
                                        },
                                        px(11.),
                                        if enabled { tone } else { p.arena_muted() },
                                    ))
                                    .studio_choice(cx, move |menu, _, cx| {
                                        let Some(owner) = weak.upgrade() else {
                                            return menu;
                                        };
                                        route::menu(menu, &owner, pad, cx)
                                    })
                            }),
                    )
                    .child(steps),
            );
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_lane_boundaries_never_wrap_to_the_next_beat() {
        for width in [431.5, 784., 1260.2] {
            for step in 0..16 {
                assert_eq!(
                    step_at(width, width * (step as f32 + 0.5) / 16.),
                    Some(step)
                );
            }
            assert_eq!(step_at(width, 0.), Some(0));
            assert_eq!(step_at(width, width), None);
            assert_eq!(step_at(width, -0.01), None);
        }
        assert_eq!(step_at(f32::NAN, 0.), None);
        assert_eq!(step_at(0., 0.), None);
    }
}
