//! Inline actions and the context menu share the same target, revision and checks.
//! In particular a menu left open during a beat change cannot address the new bus.
use super::*;
use gpui_component::menu::PopupMenu;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Use,
    Details,
    Copy,
    Export,
    Remove,
}

impl Op {
    pub(super) fn title(gate: Gate) -> Self {
        if gate == Gate::Preview {
            Self::Use
        } else {
            Self::Details
        }
    }
}

#[derive(Clone)]
pub(super) struct Hit {
    target: FxTarget,
    key: Key,
    gate: Gate,
    revision: u64,
    card: Rc<Card>,
}

pub(super) trait CardButton: Sized {
    fn card_op(self, hit: &Hit, op: Op, cx: &mut Context<VoidCastStudioView>) -> Self;
}

impl CardButton for gpui::Stateful<Div> {
    fn card_op(self, hit: &Hit, op: Op, cx: &mut Context<VoidCastStudioView>) -> Self {
        let guard = (hit.target, hit.key, hit.gate, hit.revision, hit.card.id, op);
        let hit = hit.clone();
        self.checked_press(guard, cx, move |v, _, w, cx| hit.run(op, v, w, cx))
    }
}

impl Hit {
    pub(super) fn new(target: FxTarget, key: Key, gate: Gate, revision: u64, card: &Card) -> Self {
        Self {
            target,
            key,
            gate,
            revision,
            card: Rc::new(card.clone()),
        }
    }

    fn run(
        &self,
        op: Op,
        desk: &mut VoidCastStudioView,
        window: &mut Window,
        cx: &mut Context<VoidCastStudioView>,
    ) {
        let shelf = &desk.fx_shelf;
        if !window.is_window_active()
            || shelf.busy()
            || shelf.confirm.is_some()
            || self.revision != shelf.revision
            || !desk.fx_browser.presets
            || !self.key.matches(desk.fx_scope, &desk.workspace)
            || !self.card.current(desk.fx_library.entries())
        {
            return;
        }
        if op == Op::Details {
            let detail = (shelf.detail != Some(self.card.id)).then_some(self.card.id);
            desk.fx_shelf.navigate(shelf.page, detail);
            cx.notify();
            return;
        }
        if !desk.shelf_editable(self.key) {
            return;
        }
        desk.focus_handle.focus(window);
        match op {
            Op::Use
                if self.gate.allowed() && desk.shelf_gate(self.target, self.key) == self.gate =>
            {
                desk.propose_fx(self.target, self.key, (*self.card).clone(), Action::Use, cx)
            }
            Op::Copy => {
                let name = transfer::unique(self.card.name(desk.locale), desk.fx_library.entries());
                desk.shelf_name(self.key, None, self.card.rack.clone(), name, window, cx);
            }
            Op::Export => desk.export_voidfx(self.key, &self.card, cx),
            Op::Remove if matches!(self.card.id, Id::Local(_)) => {
                desk.propose_fx(
                    self.target,
                    self.key,
                    (*self.card).clone(),
                    Action::Remove,
                    cx,
                );
            }
            _ => {}
        }
    }

    pub(super) fn menu(
        &self,
        cx: &Context<VoidCastStudioView>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let owner = cx.weak_entity();
        let hit = self.clone();
        move |menu, _, cx| {
            let Some(view) = owner.upgrade() else {
                return menu;
            };
            let desk = view.read(cx);
            let p = desk.theme.palette;
            let bind = |op, item: PopupMenuItem| {
                let hit = hit.clone();
                let owner = owner.clone();
                item.on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |desk, cx| hit.run(op, desk, window, cx));
                })
            };
            let local = matches!(hit.card.id, Id::Local(_));
            let label = if local {
                desk.tr(crate::msg::shared::LOCAL_BROWSE)
            } else {
                desk.tr(crate::msg::effects::FACTORY)
            };
            let mut menu = context_ui::panel(menu, p, hit.card.name(desk.locale).to_owned(), label);
            let first = match hit.gate {
                Gate::Preview if hit.card.strobe() => desk.tr(crate::msg::effects::PREVIEW_STROBE),
                Gate::Preview => desk.tr(crate::msg::effects::PREVIEW),
                Gate::Live => desk.tr(crate::msg::effects::REPLACE_RACK),
                _ => desk.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW),
            };
            if hit.gate.allowed() {
                let item = if hit.gate == Gate::Live {
                    context_ui::danger(p, "icons/layers.svg", first, "")
                } else {
                    context_ui::action(p, "icons/eye.svg", first, "")
                };
                menu = menu.item(bind(Op::Use, item));
            } else {
                let reason = match hit.gate {
                    Gate::Queued => desk.tr(crate::msg::shared::QUEUED),
                    Gate::Compare => desk.tr(crate::msg::effects::COMPARING),
                    Gate::KeepDraft => desk.tr(crate::msg::effects::USE),
                    _ => desk.tr(crate::msg::effects::LOCKED),
                };
                menu = menu.item(context_ui::unavailable(p, first, reason));
            }
            let detail = if desk.fx_shelf.detail == Some(hit.card.id) {
                desk.tr(crate::msg::effects::HIDE_DETAILS)
            } else {
                desk.tr(crate::msg::effects::SHOW_FX_CHAIN)
            };
            menu = menu.item(bind(
                Op::Details,
                context_ui::action(p, "icons/sliders.svg", detail, ""),
            ));
            if desk.shelf_editable(hit.key) {
                menu = menu
                    .separator()
                    .item(bind(
                        Op::Copy,
                        context_ui::action(
                            p,
                            "icons/clone.svg",
                            desk.tr(crate::msg::effects::SAVE_COPY),
                            "",
                        ),
                    ))
                    .item(bind(
                        Op::Export,
                        context_ui::action(
                            p,
                            "icons/folder.svg",
                            desk.tr(crate::msg::effects::EXPORT_VOIDFX),
                            "",
                        ),
                    ));
                if local {
                    menu = menu.separator().item(bind(
                        Op::Remove,
                        context_ui::danger(
                            p,
                            "icons/trash.svg",
                            desk.tr(crate::msg::effects::REMOVE_FROM_LIBRARY),
                            "",
                        ),
                    ));
                }
            }
            menu
        }
    }
}
