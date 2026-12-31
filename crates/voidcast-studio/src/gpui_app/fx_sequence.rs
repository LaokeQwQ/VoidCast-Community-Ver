//! One-bar automation. Every path, including the step menu, goes through
//! the normal rack, assignment, preview and undo checks.
use super::*;
use crate::fx::sequence::{Curve, Sequence};
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy)]
struct Lane {
    key: fx_history::Key,
    kind: u8,
    current: Sequence,
}

impl Lane {
    // Check before asking for a mutable rack. Merely borrowing a preview
    // mutably clears its A/B comparison and scheduled next-beat take.
    fn matches(self, scope: FxScope, ws: &StudioWorkspace) -> bool {
        ws.mode == StudioMode::Authoring
            && self.key.matches(scope, ws)
            && scope
                .resolve(ws)
                .and_then(|target| target.rack(ws))
                .and_then(|rack| rack.iter().find(|slot| slot.kind_id == self.kind))
                .is_some_and(|slot| slot.sequence == self.current)
    }

    fn commit(
        self,
        v: &mut VoidCastStudioView,
        next: Sequence,
        cx: &mut Context<VoidCastStudioView>,
    ) {
        if next == self.current {
            return;
        }
        if !v.context_editable()
            || !next.valid()
            || !self.matches(v.fx_scope, &v.workspace)
            || !v.edit_fx(self.key, self.kind, FxEdit::Sequence(self.current, next))
        {
            v.flash(v.tr(crate::msg::fx_sequence::FX_CHANGED_LOCKED));
        }
        cx.notify();
    }

    fn item(
        self,
        desk: &Entity<VoidCastStudioView>,
        item: PopupMenuItem,
        next: Sequence,
    ) -> PopupMenuItem {
        let owner = desk.downgrade();
        item.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |v, cx| {
                v.focus_handle.focus(window);
                self.commit(v, next, cx);
            });
        })
    }

    fn step_menu(
        self,
        mut menu: PopupMenu,
        desk: &Entity<VoidCastStudioView>,
        i: usize,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let v = desk.read(cx);
        if !self.matches(v.fx_scope, &v.workspace) {
            return menu.label(v.tr(crate::msg::fx_sequence::SELECT_EFFECT_AGAIN));
        }
        let p = v.theme.palette;
        let steps = self.current.steps;
        let number = i / (16 / usize::from(steps)) + 1;
        let title = crate::msg::fx_sequence::STEP_STRENGTH!(v.prefs.english, number = number);
        menu = context_ui::panel(menu, p, title, format!("{steps} {}", v.tr(crate::msg::fx_sequence::STEPS)));
        for (level, name, amount) in [
            (0, v.tr(crate::msg::fx_sequence::REST), "0%"),
            (1, v.tr(crate::msg::fx_sequence::TAP), "25%"),
            (2, v.tr(crate::msg::fx_sequence::SOFT), "50%"),
            (3, v.tr(crate::msg::fx_sequence::STRONG), "75%"),
            (4, v.tr(crate::msg::fx_sequence::FULL), "100%"),
        ] {
            let mut next = self.current;
            next.levels[i] = level;
            let icon = if level == 0 {
                "icons/pause.svg"
            } else {
                "icons/zap.svg"
            };
            let item = context_ui::action(p, icon, name, amount).checked(next == self.current);
            menu = menu.item(self.item(desk, item, next));
        }
        let owner = desk.downgrade();
        let variations = [
            (
                Variation::Earlier,
                "icons/chevron-left.svg",
                v.tr(crate::msg::fx_sequence::SHIFT_LEFT),
            ),
            (
                Variation::Later,
                "icons/chevron-right.svg",
                v.tr(crate::msg::fx_sequence::SHIFT_RIGHT_2),
            ),
            (
                Variation::Beat,
                "icons/clock.svg",
                v.tr(crate::msg::fx_sequence::EVERY_BEAT),
            ),
            (
                Variation::Backbeat,
                "icons/grid.svg",
                v.tr(crate::msg::fx_sequence::BEATS_2_4),
            ),
            (
                Variation::Offbeat,
                "icons/radio.svg",
                v.tr(crate::msg::fx_sequence::OFFBEATS),
            ),
        ];
        let whole_bar = v.tr(crate::msg::fx_sequence::VARY_WHOLE_BAR);
        menu.separator().submenu_with_icon(
            Some(context_ui::icon("icons/repeat.svg")),
            whole_bar,
            window,
            cx,
            move |mut sub, _, _| {
                let Some(desk) = owner.upgrade() else {
                    return sub;
                };
                for (variation, icon, label) in variations {
                    if let Some(next) = variation.apply(self.current) {
                        let item = context_ui::action(p, icon, label, "");
                        sub = sub.item(self.item(&desk, item, next));
                    }
                }
                sub
            },
        )
    }
}

#[derive(Clone, Copy)]
enum Variation {
    Earlier,
    Later,
    Beat,
    Backbeat,
    Offbeat,
}

impl Variation {
    // A four-step lane has no eighth notes; don't offer an offbeat that
    // silently changes the grid or writes hits the operator can't see.
    fn apply(self, current: Sequence) -> Option<Sequence> {
        if !current.valid() || (matches!(self, Self::Offbeat) && current.steps == 4) {
            return None;
        }
        let stride = 16 / usize::from(current.steps);
        let mut next = current;
        for i in (0..16).step_by(stride) {
            next.levels[i] = match self {
                Self::Earlier => current.levels[(i + stride) % 16],
                Self::Later => current.levels[(i + 16 - stride) % 16],
                Self::Beat => u8::from(i % 4 == 0) * 4,
                Self::Backbeat => u8::from(i % 8 == 4) * 4,
                Self::Offbeat => u8::from(i % 4 == 2) * 4,
            };
        }
        Some(next)
    }
}

impl VoidCastStudioView {
    pub(super) fn render_fx_sequence(
        &self,
        key: fx_history::Key,
        kind: u8,
        current: Sequence,
        cx: &mut Context<Self>,
    ) -> Div {
        if !current.valid() {
            return h_flex();
        }
        let pattern = Lane { key, kind, current };
        let p = self.theme.palette;
        let id = fx_identity((key, kind, "pattern"));
        let command = |tag: &str,
                       label: SharedString,
                       active: bool,
                       next: Sequence,
                       cx: &mut Context<Self>| {
            self.keycap(format!("seq-{id}-{tag}"), label, active)
                .h(px(25.))
                .px(px(7.))
                .text_size(crate::theme::compact_px(11.5))
                .on_click(cx.listener(move |v, _, _, cx| pattern.commit(v, next, cx)))
        };
        let enabled = current.enabled;
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .child(command(
                "on",
                self.tr(crate::msg::fx_sequence::BEAT_SEQUENCE).into(),
                enabled,
                Sequence {
                    enabled: !enabled,
                    ..current
                },
                cx,
            ));
        if !enabled {
            return row;
        }
        let length = match current.steps {
            4 => 8,
            8 => 16,
            _ => 4,
        };
        let curve = match current.curve {
            Curve::Pulse => Curve::Hold,
            Curve::Hold => Curve::Glide,
            Curve::Glide => Curve::Pulse,
        };
        let name = match current.curve {
            Curve::Pulse => self.tr(crate::msg::fx_sequence::PULSE),
            Curve::Hold => self.tr(crate::msg::shared::HOLD),
            Curve::Glide => self.tr(crate::msg::fx_sequence::GLIDE),
        };
        let depth = match current.depth {
            0..=25 => 50,
            26..=50 => 75,
            51..=75 => 100,
            _ => 25,
        };
        row = row
            .child(command(
                "steps",
                format!("{} {}", current.steps, self.tr(crate::msg::fx_sequence::STEPS)).into(),
                false,
                Sequence {
                    steps: length,
                    ..current
                },
                cx,
            ))
            .child(command(
                "curve",
                name.into(),
                false,
                Sequence { curve, ..current },
                cx,
            ))
            .child(command(
                "depth",
                format!("{} {}%", self.tr(crate::msg::fx_sequence::DEPTH), current.depth).into(),
                false,
                Sequence { depth, ..current },
                cx,
            ));
        let mut lines = v_flex().w_full().gap(px(4.)).flex_shrink_0().child(row);
        let width = usize::from(current.steps);
        let step = 16 / width;
        let pos = self
            .workspace
            .arena
            .fx_clock
            .unwrap_or(self.workspace.arena.beat_phase);
        let current_step = current.position(pos).0;
        for start in (0..width).step_by(8) {
            let mut lane = h_flex().w_full().gap(px(3.)).items_center();
            for index in start..(start + 8).min(width) {
                let i = index * step;
                let n = current.levels[i];
                let mut change = current;
                change.levels[i] = if n == 0 { 4 } else { 0 };
                let owner = cx.weak_entity();
                let text = if i % 4 == 0 {
                    (i / 4 + 1).to_string()
                } else if i % 4 == 2 {
                    "&".into()
                } else {
                    "·".into()
                };
                let cell = v_flex()
                    .id(SharedString::from(format!("seq-{id}-step-{i}")))
                    .flex_1()
                    .min_w_0()
                    .h(px(35.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .gap(px(4.))
                    .border_1()
                    .border_color(to_gpui_rgb(if i == current_step {
                        p.arena_amber()
                    } else {
                        p.arena_seam()
                    }))
                    .bg(to_gpui_rgb(if n > 0 {
                        p.arena_control_hover()
                    } else {
                        p.arena_well()
                    }))
                    .text_color(to_gpui_rgb(if i == current_step {
                        p.arena_amber_text()
                    } else {
                        p.arena_text()
                    }))
                    .text_size(crate::theme::compact_px(12.))
                    .cursor_pointer()
                    .hover(move |b| b.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    .child(text)
                    .child(
                        div()
                            .w(gpui::relative(f32::from(n) * 0.18))
                            .h(px(3.))
                            .rounded(px(2.))
                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| pattern.commit(v, change, cx)))
                    .studio_menu(cx, move |menu, window, cx| {
                        let Some(desk) = owner.upgrade() else {
                            return menu;
                        };
                        pattern.step_menu(menu, &desk, i, window, cx)
                    });
                lane = lane.child(cell);
            }
            lines = lines.child(lane);
        }
        let mut patterns = h_flex().w_full().gap(px(4.)).items_center().flex_wrap();
        for (i, name) in [
            self.tr(crate::msg::fx_sequence::BEAT),
            self.tr(crate::msg::fx_sequence::OFFBEAT),
            self.tr(crate::msg::fx_sequence::SYNCOPATE),
            self.tr(crate::msg::fx_sequence::BUILD),
            self.tr(crate::msg::fx_sequence::BREATHE),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(next) = Sequence::preset(i) {
                patterns = patterns.child(command(
                    &i.to_string(),
                    name.into(),
                    next == current,
                    next,
                    cx,
                ));
            }
        }
        if let Some(rotate) = Variation::Later.apply(current) {
            patterns = patterns.child(command(
                "rotate",
                self.tr(crate::msg::fx_sequence::SHIFT_RIGHT).into(),
                false,
                rotate,
                cx,
            ));
        }
        lines.child(patterns).child(
            self.body_text(self.tr(crate::msg::fx_sequence::CLICK_TOGGLE_STEP_RIGHT_CLICK_STRENGTH))
            .text_size(crate::theme::compact_px(11.5))
            .whitespace_normal(),
        )
    }
}
#[cfg(test)]
mod tests;
