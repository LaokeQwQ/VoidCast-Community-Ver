//! The menu operates on the effect that was under the pointer. Another
//! controller may keep changing the rack while the menu is open.
use super::*;
use crate::fx::Trigger;
use crate::workspace::ArenaEffectSlot;
use gpui_component::{menu::PopupMenu, Side};

#[derive(Clone, Copy)]
enum Change {
    Move(bool),
    Blend(BlendMode),
    Listen(Trigger),
    ResetLevels,
}

#[derive(Clone)]
struct Row {
    key: Key,
    index: usize,
    slot: ArenaEffectSlot,
    order: std::rc::Rc<[u8]>,
}

impl Row {
    fn capture(key: Key, kind: u8, ws: &StudioWorkspace) -> Option<Self> {
        let rack = key.target.rack(ws)?;
        let index = rack.iter().position(|s| s.kind_id == kind)?;
        Some(Self {
            key,
            index,
            slot: rack[index].clone(),
            order: rack.iter().map(|slot| slot.kind_id).collect(),
        })
    }

    fn apply(
        &self,
        change: Change,
        history: &mut History,
        scope: FxScope,
        ws: &mut StudioWorkspace,
    ) -> bool {
        if ws.mode != StudioMode::Authoring || !self.key.matches(scope, ws) {
            return false;
        }
        let Some(rack) = self.key.target.rack(ws) else {
            return false;
        };
        if rack.get(self.index) != Some(&self.slot)
            || !rack
                .iter()
                .map(|s| s.kind_id)
                .eq(self.order.iter().copied())
        {
            return false;
        }
        let mut next = self.slot.clone();
        match change {
            Change::Move(up) => {
                return history.reorder(scope, ws, self.key, next.kind_id, up);
            }
            Change::Blend(mode) => next.blend_mode = mode,
            Change::Listen(trigger) if next.kind_id != 3 => next.trigger = trigger,
            Change::Listen(_) => return false,
            Change::ResetLevels => {
                let Some(initial) = crate::fx::new_slot(next.kind_id) else {
                    return false;
                };
                next.param_value = initial.param_value;
                next.opacity = initial.opacity;
            }
        }
        // Do not disarm a next-beat take when clicking an already checked row.
        if next == self.slot {
            return true;
        }
        history.change(scope, ws, self.key, None, |ws| {
            let Some(rack) = self.key.target.rack_mut(ws) else {
                return false;
            };
            rack[self.index] = next;
            true
        })
    }

    fn item(
        &self,
        desk: &Entity<VoidCastStudioView>,
        item: PopupMenuItem,
        change: Change,
    ) -> PopupMenuItem {
        let owner = desk.downgrade();
        let row = self.clone();
        item.on_click(move |_, window, cx| {
            let _ = owner.update(cx, |v, cx| {
                if v.resume_fx_name(window, cx) {
                    return;
                }
                v.focus_handle.focus(window);
                if v.context_editable()
                    && !row.apply(change, &mut v.fx_history, v.fx_scope, &mut v.workspace)
                {
                    v.flash(v.tr(crate::msg::fx_history::EFFECT_CHANGED_CHOOSE_AGAIN));
                }
                cx.notify();
            });
        })
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn rack_commands(
        mut menu: PopupMenu,
        desk: &Entity<Self>,
        key: Key,
        kind: u8,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let ui = desk.read(cx);
        let Some(row) = Row::capture(key, kind, &ui.workspace) else {
            return menu;
        };
        let p = ui.theme.palette;
        let mix = ui.tr(crate::msg::fx_history::ORDER_BLEND);
        let listen = ui.tr(crate::msg::fx_history::FOLLOW_MUSIC);
        let up = ui.tr(crate::msg::fx_history::MOVE_UP);
        let down = ui.tr(crate::msg::fx_history::MOVE_DOWN);
        let reset = ui.tr(crate::msg::fx_history::RESET_PARAMETER_MIX);
        let sources = [
            (Trigger::Off, ui.tr(crate::msg::shared::FREE)),
            (Trigger::Hit, ui.tr(crate::msg::shared::HIT)),
            (Trigger::Band, ui.tr(crate::msg::fx_history::AUDIO_SETTINGS)),
            (Trigger::Drum, ui.tr(crate::msg::shared::DRUM)),
            (Trigger::Inst, ui.tr(crate::msg::shared::INST)),
            (Trigger::Vocal, ui.tr(crate::msg::shared::VOCAL)),
            (Trigger::BassLine, ui.tr(crate::msg::shared::BASS)),
        ];
        let owner = desk.downgrade();
        let mixer = row.clone();
        menu = menu.submenu_with_icon(
            Some(context_ui::icon("icons/layers.svg")),
            mix,
            window,
            cx,
            move |mut sub, _, _| {
                let Some(desk) = owner.upgrade() else {
                    return sub;
                };
                if mixer.order.len() > 1 {
                    for (forward, icon, title, disabled) in [
                        (true, "icons/arrow-up.svg", up, mixer.index == 0),
                        (
                            false,
                            "icons/arrow-down.svg",
                            down,
                            mixer.index + 1 == mixer.order.len(),
                        ),
                    ] {
                        sub = sub.item(mixer.item(
                            &desk,
                            context_ui::action(p, icon, title, "").disabled(disabled),
                            Change::Move(forward),
                        ));
                    }
                    sub = sub.separator();
                }
                for mode in BlendMode::ALL {
                    sub = sub.item(
                        mixer.item(
                            &desk,
                            context_ui::action(p, "icons/layers.svg", mode.label(), "")
                                .checked(mixer.slot.blend_mode == mode),
                            Change::Blend(mode),
                        ),
                    );
                }
                sub.separator()
                    .item(mixer.item(
                        &desk,
                        context_ui::action(p, "icons/refresh.svg", reset, ""),
                        Change::ResetLevels,
                    ))
                    .min_w(px(202.))
                    .check_side(Side::Right)
            },
        );
        if kind != 3 {
            let owner = desk.downgrade();
            menu = menu.submenu_with_icon(
                Some(context_ui::icon("icons/radio.svg")),
                listen,
                window,
                cx,
                move |mut sub, _, _| {
                    let Some(desk) = owner.upgrade() else {
                        return sub;
                    };
                    for (index, (trigger, name)) in sources.into_iter().enumerate() {
                        if index == 3 {
                            sub = sub.separator();
                        }
                        let hint = if trigger == Trigger::Band { "F8" } else { "" };
                        sub = sub.item(
                            row.item(
                                &desk,
                                context_ui::action(p, "icons/radio.svg", name, hint)
                                    .checked(trigger == row.slot.trigger),
                                Change::Listen(trigger),
                            ),
                        );
                    }
                    sub.min_w(px(194.)).check_side(Side::Right)
                },
            );
        }
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_actions_keep_order_identity_and_reset_both_controls_as_one_edit() {
        let scope = FxScope::Composition;
        let mut ws = StudioWorkspace::new();
        let mut slot = crate::fx::new_slot(2).unwrap();
        slot.opacity = 0.42;
        slot.param_value = 0.17;
        slot.trigger = Trigger::Vocal;
        slot.bypassed = true;
        ws.arena.effects_stack = vec![slot.clone(), crate::fx::new_slot(9).unwrap()];
        let key = Key::new(FxTarget::Program, &ws);
        let mut h = History::default();
        let row = Row::capture(key, 2, &ws).unwrap();
        assert!(row.apply(Change::Move(false), &mut h, scope, &mut ws));
        assert!(!row.apply(Change::ResetLevels, &mut h, scope, &mut ws));
        let moved = Row::capture(key, 2, &ws).unwrap();
        assert_eq!(moved.index, 1);
        assert!(moved.apply(Change::ResetLevels, &mut h, scope, &mut ws));
        let updated = &ws.arena.effects_stack[1];
        let default = crate::fx::new_slot(2).unwrap();
        assert_eq!(updated.param_value, default.param_value);
        assert_eq!(updated.opacity, default.opacity);
        assert_eq!(updated.trigger, Trigger::Vocal);
        assert!(updated.bypassed);
        assert!(h.step(scope, &mut ws, false, h.revision));
        assert_eq!(ws.arena.effects_stack[1], slot);
        assert!(h.step(scope, &mut ws, false, h.revision));
        assert_eq!(ws.arena.effects_stack[0], slot);
    }

    #[test]
    fn no_op_or_stale_menus_preserve_the_armed_preview() {
        let scope = FxScope::Composition;
        let mut ws = StudioWorkspace::new();
        let mut h = History::default();
        assert!(ws.audition_rack(vec![crate::fx::new_slot(3).unwrap()]));
        let key = Key::new(FxTarget::Preview, &ws);
        let menu = Row::capture(key, 3, &ws).unwrap();
        ws.arena.audition.next_beat = true;
        assert!(!menu.apply(Change::Listen(Trigger::Drum), &mut h, scope, &mut ws));
        assert!(menu.apply(Change::Blend(BlendMode::Alpha), &mut h, scope, &mut ws));
        assert!(!menu.apply(
            Change::Blend(BlendMode::Add),
            &mut h,
            FxScope::Layer,
            &mut ws
        ));
        assert!(ws.arena.audition.next_beat);
        ws.arena.audition.draft.as_mut().unwrap()[0].opacity = 0.31;
        assert!(!menu.apply(Change::ResetLevels, &mut h, scope, &mut ws));
        assert!(ws.arena.audition.next_beat);
        assert_eq!(ws.edited_rack()[0].opacity, 0.31);
    }
}
