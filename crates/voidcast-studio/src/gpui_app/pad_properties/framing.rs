//! Session-local framing A/B and layer FX mix. No decoder, playhead, layer
//! transform, clipboard or media bytes are part of a framing operation.
use super::*;
use gpui_component::menu::PopupMenu;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Frame {
    x: f32,
    y: f32,
    scale: f32,
    rotation: f32,
}

impl Frame {
    const RESET: Self = Self {
        x: 0.,
        y: 0.,
        scale: 1.,
        rotation: 0.,
    };
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Value {
    Picture(Frame),
    Mix(f32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Target {
    pad: Anchor,
    generation: u64,
    role: TrackRole,
    // FX faders affect the running pad even when a *different* pad is selected.
    running: Option<(u16, u64, u64)>,
    value: Value,
}

impl Target {
    fn at(ws: &StudioWorkspace, l: u16, c: u16) -> Option<Self> {
        let slot = ws.clip_matrix.slot(l, c)?;
        let pad = (
            l,
            c,
            ws.arena.project_generation,
            slot.transport.media_epoch,
        );
        ws.pad_address(Some(pad)).ok()?;
        if !slot.has_media
            || slot.manual_only()
            || slot.offline_path.is_some()
            || !ws.slot_role_compatible(l, c)
        {
            return None;
        }
        let running = ws.running_slot(l);
        if slot.active != running.is_some_and(|s| s.column == c) {
            return None;
        }
        let value = if slot.effect_clip.is_some() {
            let mix = *ws.clip_matrix.layer_opacity.get(usize::from(l))?;
            if !(0.0..=1.0).contains(&mix) {
                return None;
            }
            Value::Mix(mix)
        } else {
            // clip_transport reads the selected pad's still-unsaved inspector
            // controls, rather than the last copy flushed to its matrix slot.
            let t = ws.clip_transport((l, c))?;
            if !(-0.5..=0.5).contains(&t.pos_x)
                || !(-0.5..=0.5).contains(&t.pos_y)
                || !(0.25..=3.).contains(&t.scale)
                || !(-180.0..=180.0).contains(&t.rotation_deg)
            {
                return None;
            }
            Value::Picture(Frame {
                x: t.pos_x,
                y: t.pos_y,
                scale: t.scale,
                rotation: t.rotation_deg,
            })
        };
        let running = running
            .filter(|s| slot.effect_clip.is_some() || s.column == c)
            .map(|s| (s.column, s.transport.media_epoch, s.transport.generation));
        Some(Self {
            pad,
            generation: slot.transport.generation,
            role: ws.track_role(l)?,
            running,
            value,
        })
    }

    fn valid(self, ws: &StudioWorkspace) -> bool {
        Self::at(ws, self.pad.0, self.pad.1) == Some(self)
    }

    fn locked(self, outputs: bool) -> bool {
        self.running.is_some() && outputs
    }
}

#[derive(Clone, Copy)]
enum Action {
    Compare,
    CopyFrom(Target),
    Center,
    Reset,
    Step(i8),
}

// The shared pointer identifies this particular opening of the inspector,
// even if a delayed menu callback refers to the same pad after a reopen.
pub(super) struct Session {
    pad: Anchor,
    initial: Rc<Value>,
    alternate: Option<Value>,
}

fn nudge(mix: f32, step: i8) -> f32 {
    ((mix * 100.).round() + f32::from(step)).clamp(0., 100.) / 100.
}

impl Session {
    pub(super) fn open(ws: &StudioWorkspace, pad: Anchor) -> Option<Self> {
        let target = Target::at(ws, pad.0, pad.1)?;
        (target.pad == pad && current(ws, pad)).then(|| Self {
            pad,
            initial: Rc::new(target.value),
            alternate: None,
        })
    }

    fn comparison(&self, value: Value) -> Option<Value> {
        if value == *self.initial {
            self.alternate
        } else {
            Some(*self.initial)
        }
    }

    fn apply(
        &mut self,
        ws: &mut StudioWorkspace,
        dest: Target,
        action: Action,
        outputs: bool,
    ) -> bool {
        if self.pad != dest.pad || dest.locked(outputs) || !current(ws, dest.pad) || !dest.valid(ws)
        {
            return false;
        }
        let next = match (dest.value, action) {
            (_, Action::Compare) => self.comparison(dest.value),
            (Value::Picture(_), Action::CopyFrom(source))
                if source.pad.0 == dest.pad.0 && source.pad.1 != dest.pad.1 && source.valid(ws) =>
            {
                Some(source.value)
            }
            (Value::Picture(f), Action::Center) => {
                Some(Value::Picture(Frame { x: 0., y: 0., ..f }))
            }
            (Value::Picture(_), Action::Reset) => Some(Value::Picture(Frame::RESET)),
            (Value::Mix(mix), Action::Step(step)) => Some(Value::Mix(nudge(mix, step))),
            _ => None,
        };
        let Some(next) = next.filter(|&value| value != dest.value) else {
            return false;
        };
        match (dest.value, next) {
            (Value::Picture(_), Value::Picture(f)) => {
                let a = &mut ws.arena;
                a.clip_pos_x = f.x;
                a.clip_pos_y = f.y;
                a.clip_scale = f.scale;
                a.clip_rot_deg = f.rotation;
            }
            (Value::Mix(_), Value::Mix(mix)) => {
                if ws.clip_matrix.set_layer_opacity(dest.pad.0, mix).is_err() {
                    return false;
                }
            }
            _ => return false,
        }
        self.alternate =
            (matches!(action, Action::Compare) && next == *self.initial).then_some(dest.value);
        true
    }
}

#[derive(Clone)]
struct Selection {
    initial: Rc<Value>,
    dest: Target,
}

impl Selection {
    fn item(
        &self,
        desk: &Entity<VoidCastStudioView>,
        row: PopupMenuItem,
        action: Action,
    ) -> PopupMenuItem {
        let owner = desk.downgrade();
        let picked = self.clone();
        row.on_click(move |_, _, cx| {
            let _ = owner.update(cx, |ui, cx| {
                if !ui.inspector_editable() || !ui.show_action_allowed(false, cx) {
                    return;
                }
                let outputs = ui.has_outputs();
                let session = ui
                    .pad_properties
                    .as_mut()
                    .filter(|e| e.pad == picked.dest.pad)
                    .and_then(|e| e.framing.as_mut());
                if !session.is_some_and(|s| {
                    Rc::ptr_eq(&s.initial, &picked.initial)
                        && s.apply(&mut ui.workspace, picked.dest, action, outputs)
                }) {
                    ui.flash(ui.tr(crate::msg::pad_properties::PAD_CHANGED_CHOOSE_AGAIN));
                }
                cx.notify();
            });
        })
    }

    fn menu(
        &self,
        desk: &Entity<VoidCastStudioView>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let ws = &ui.workspace;
        let Some(session) = ui
            .pad_properties
            .as_ref()
            .filter(|e| e.pad == self.dest.pad && current(ws, e.pad))
            .and_then(|e| e.framing.as_ref())
            .filter(|s| Rc::ptr_eq(&s.initial, &self.initial) && self.dest.valid(ws))
        else {
            return menu.label(ui.tr(crate::msg::pad_properties::SELECT_PAD_AGAIN));
        };
        let p = ui.theme.palette;
        let status = if self.dest.locked(ui.has_outputs()) {
            ui.tr(crate::msg::pad_properties::AIR)
        } else if self.dest.running.is_some() {
            ui.tr(crate::msg::pad_properties::AFFECTS_MIX_FRAMING)
        } else if matches!(self.dest.value, Value::Mix(_)) {
            ui.tr(crate::msg::pad_properties::WHOLE_LAYER)
        } else {
            ui.tr(crate::msg::pad_properties::PAD)
        };
        let title = match self.dest.value {
            Value::Picture(_) => ui.tr(crate::msg::pad_properties::X_Y_ZOOM_ANGLE),
            Value::Mix(_) => ui.tr(crate::msg::pad_properties::LAYER_MIX),
        };
        let mut menu = context_ui::panel(menu, p, title, status).min_w(px(270.));
        if self.dest.locked(ui.has_outputs()) {
            return menu.label(match self.dest.value {
                Value::Picture(_) => ui.tr(crate::msg::pad_properties::SELECT_PAD_THAT_NOT_USE),
                Value::Mix(_) => ui.tr(crate::msg::pad_properties::QUICK_EDITS_LOCKED_LIVE_FX),
            });
        }
        let compare = session.comparison(self.dest.value);
        let label = if compare.is_some() && *self.initial == self.dest.value {
            ui.tr(crate::msg::pad_properties::REAPPLY_CHANGES)
        } else {
            ui.tr(crate::msg::pad_properties::RESTORE_OPENING_VALUES)
        };
        let hint = match compare {
            Some(Value::Mix(v)) => format!("{:.0}%", v * 100.),
            None => ui.tr(crate::msg::pad_properties::UNCHANGED).into(),
            _ => String::new(),
        };
        menu = menu.item(self.item(
            desk,
            context_ui::action(p, "icons/skip-back.svg", label, hint).disabled(compare.is_none()),
            Action::Compare,
        ));
        match self.dest.value {
            Value::Picture(frame) => {
                let l = self.dest.pad.0;
                let options: Vec<_> = (ws.deck_start()..ws.deck_start() + DECK_COLUMNS)
                    .filter(|&c| c != self.dest.pad.1)
                    .filter_map(|c| {
                        let other = Target::at(ws, l, c)?;
                        let Value::Picture(source) = other.value else {
                            return None;
                        };
                        let slot = ws.clip_matrix.slot(l, c)?;
                        let name = layer_strip::pad_caption(
                            placement::pad_title(slot, ui.locale),
                            120.,
                            12.5,
                        );
                        let label = format!("{:02} · {name}", c % DECK_COLUMNS + 1);
                        let hint = if other.value == self.dest.value {
                            ui.tr(crate::msg::pad_properties::SAME).to_owned()
                        } else {
                            format!("{:.0}% · {:.0}°", source.scale * 100., source.rotation)
                        };
                        Some((other, label, hint))
                    })
                    .collect();
                if !options.is_empty() {
                    let owner = desk.downgrade();
                    let selected = self.clone();
                    menu = menu.submenu_with_icon(
                        Some(context_ui::icon("icons/copy.svg")),
                        ui.tr(crate::msg::pad_properties::MATCH_ANOTHER_PAD),
                        window,
                        cx,
                        move |mut menu, _, _| {
                            let Some(desk) = owner.upgrade() else {
                                return menu;
                            };
                            menu = menu.min_w(px(298.));
                            for (other, name, hint) in &options {
                                let row = context_ui::action(
                                    p,
                                    "icons/image.svg",
                                    name.clone(),
                                    hint.clone(),
                                )
                                .disabled(other.value == selected.dest.value);
                                menu =
                                    menu.item(selected.item(&desk, row, Action::CopyFrom(*other)));
                            }
                            menu
                        },
                    );
                }
                let ui = desk.read(cx);
                menu.separator()
                    .item(
                        self.item(
                            desk,
                            context_ui::action(
                                p,
                                "icons/grid.svg",
                                ui.tr(crate::msg::pad_properties::CENTER_ONLY),
                                "X/Y 0",
                            )
                            .disabled(frame.x == 0. && frame.y == 0.),
                            Action::Center,
                        ),
                    )
                    .item(
                        self.item(
                            desk,
                            context_ui::action(
                                p,
                                "icons/refresh.svg",
                                ui.tr(crate::msg::pad_properties::RESET_FRAMING),
                                "100% · 0°",
                            )
                            .disabled(frame == Frame::RESET),
                            Action::Reset,
                        ),
                    )
            }
            Value::Mix(mix) => {
                menu = menu.separator();
                for step in [-10i8, -1, 1, 10] {
                    let value = nudge(mix, step);
                    let label = format!("{} {step:+}%", ui.tr(crate::msg::pad_properties::LAYER_MIX));
                    let row = context_ui::action(
                        p,
                        "icons/sliders.svg",
                        label,
                        format!("{:.0}%", value * 100.),
                    )
                    .disabled(value == mix);
                    menu = menu.item(self.item(desk, row, Action::Step(step)));
                }
                menu
            }
        }
    }
}

pub(super) fn button(
    ui: &VoidCastStudioView,
    editor: &Editor,
    cx: &mut Context<VoidCastStudioView>,
) -> Option<gpui::Stateful<Div>> {
    let session = editor.framing.as_ref()?;
    let dest = Target::at(&ui.workspace, editor.pad.0, editor.pad.1)?;
    let label = match dest.value {
        Value::Picture(_) => ui.tr(crate::msg::pad_properties::FRAMING),
        Value::Mix(_) => ui.tr(crate::msg::pad_properties::FINE_MIX),
    };
    let owner = cx.weak_entity();
    let selected = Selection {
        initial: session.initial.clone(),
        dest,
    };
    let build = move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
        let Some(desk) = owner.upgrade() else {
            return menu;
        };
        selected.menu(&desk, menu, window, cx)
    };
    let changed = *session.initial != dest.value;
    Some(
        ui.keycap("pad-properties-framing", format!("{label} ▾"), false)
            .flex_shrink_0()
            .px(px(7.))
            .when(changed, |b| {
                b.text_color(to_gpui_rgb(ui.theme.palette.arena_teal_bright()))
            })
            .studio_inspector_menu(cx, build.clone())
            .studio_menu_button(
                gpui::MouseButton::Left,
                context_ui::Surface::Inspector,
                cx,
                build,
            ),
    )
}

#[cfg(test)]
mod tests;
