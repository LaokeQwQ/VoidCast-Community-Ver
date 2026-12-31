//! Undo only authored FX. Never rewind transport, live inputs, pads or MIDI.
use super::*;
use crate::fx::Rack;

mod audition;
mod commands;

const STEPS: usize = 32;

/// The same file can be assigned to the same cell twice. Media epoch, unlike
/// transport generation, changes on assignment but not on play, seek or retrigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    target: FxTarget,
    project: u64,
    assignment: Option<u64>,
}

impl Key {
    pub(super) fn new(target: FxTarget, ws: &StudioWorkspace) -> Self {
        let assignment = match target {
            FxTarget::Clip { layer, column, .. } => ws
                .clip_matrix
                .slot(layer, column)
                .map(|slot| slot.transport.media_epoch),
            _ => None,
        };
        Self {
            target,
            project: ws.arena.project_generation,
            assignment,
        }
    }

    pub(super) fn matches(self, scope: FxScope, ws: &StudioWorkspace) -> bool {
        scope.resolve(ws) == Some(self.target) && self == Self::new(self.target, ws)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slider {
    Opacity(u8),
    Parameter(u8),
}

#[derive(Default)]
pub(super) struct History {
    owner: Option<Key>,
    frames: Vec<Rack>,
    cursor: usize,
    revision: u64,
    drag: Option<Slider>,
}

impl History {
    // Capture phase runs before the slider changes its value on mouse-down.
    // A double-click reset is part of the same gesture, not two extra edits.
    pub(super) fn pointer_down(&mut self, event: &gpui::MouseDownEvent) {
        if event.button != gpui::MouseButton::Left || event.click_count < 2 {
            self.drag = None;
        }
    }

    fn record(&mut self, key: Key, before: Rack, after: &Rack, slider: Option<Slider>) {
        if key.target == FxTarget::Preview || before == *after {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        if self.owner != Some(key) || self.frames.get(self.cursor) != Some(&before) {
            self.frames.clear();
            self.frames.push(before);
            self.cursor = 0;
            self.owner = Some(key);
            self.drag = None;
        }
        self.frames.truncate(self.cursor + 1);
        if slider.is_some() && self.drag == slider && self.cursor > 0 {
            if self.frames[self.cursor - 1] == *after {
                self.frames.pop();
                self.cursor -= 1;
                self.drag = None;
            } else {
                self.frames[self.cursor].clone_from(after);
            }
            return;
        }
        self.frames.push(after.clone());
        if self.frames.len() > STEPS + 1 {
            self.frames.remove(0);
        }
        self.cursor = self.frames.len() - 1;
        self.drag = slider;
    }

    fn change(
        &mut self,
        scope: FxScope,
        ws: &mut StudioWorkspace,
        key: Key,
        slider: Option<Slider>,
        apply: impl FnOnce(&mut StudioWorkspace) -> bool,
    ) -> bool {
        if !key.matches(scope, ws) {
            return false;
        }
        if key.target == FxTarget::Preview || ws.mode == StudioMode::OnAir {
            // Existing on-air bypass and preview controls retain their own rules.
            return apply(ws);
        }
        let Some(before) = key.target.rack(ws).cloned() else {
            return false;
        };
        if !apply(ws) {
            return false;
        }
        // A composition preset only opens the draft. Record the finished
        // transaction when Apply (including next beat) actually commits it.
        if key.matches(scope, ws) {
            if let Some(after) = key.target.rack(ws) {
                self.record(key, before, after, slider);
            }
        }
        true
    }

    fn edit(
        &mut self,
        scope: FxScope,
        ws: &mut StudioWorkspace,
        key: Key,
        kind: u8,
        edit: FxEdit,
    ) -> bool {
        let slider = match edit {
            FxEdit::Opacity(_) => Some(Slider::Opacity(kind)),
            FxEdit::Param(_) => Some(Slider::Parameter(kind)),
            _ => None,
        };
        self.change(scope, ws, key, slider, |ws| {
            key.target.edit(scope, ws, kind, edit)
        })
    }

    fn preset(&mut self, scope: FxScope, ws: &mut StudioWorkspace, key: Key, rack: Rack) -> bool {
        self.change(scope, ws, key, None, |ws| {
            key.target.apply_preset(scope, ws, rack)
        })
    }

    fn reorder(
        &mut self,
        scope: FxScope,
        ws: &mut StudioWorkspace,
        key: Key,
        kind: u8,
        up: bool,
    ) -> bool {
        self.change(scope, ws, key, None, |ws| {
            if ws.mode != StudioMode::Authoring {
                return false;
            }
            let Some(rack) = key.target.rack(ws) else {
                return false;
            };
            let Some(from) = rack.iter().position(|slot| slot.kind_id == kind) else {
                return false;
            };
            let Some(to) = from
                .checked_add_signed(if up { -1 } else { 1 })
                .filter(|&i| i < rack.len())
            else {
                return false;
            };
            let Some(rack) = key.target.rack_mut(ws) else {
                return false;
            };
            rack.swap(from, to);
            true
        })
    }

    // Both apply_rack and swap_rack save the outgoing program in previous.
    // Leave that command independent; history only writes the selected rack.
    pub(super) fn committed(&mut self, ws: &StudioWorkspace) {
        if ws.mode == StudioMode::Authoring && ws.arena.audition.draft.is_none() {
            if let Some(previous) = &ws.arena.audition.previous {
                self.record(
                    Key::new(FxTarget::Program, ws),
                    previous.clone(),
                    &ws.arena.effects_stack,
                    None,
                );
            }
        }
    }

    fn destination(&self, scope: FxScope, ws: &StudioWorkspace, redo: bool) -> Option<usize> {
        let key = self.owner?;
        if ws.mode != StudioMode::Authoring
            || ws.arena.freeze_hold
            || ws.arena.take_active
            || key.target == FxTarget::Preview
            || !key.matches(scope, ws)
            || key.target.rack(ws)? != self.frames.get(self.cursor)?
        {
            return None;
        }
        let next = if redo {
            self.cursor + 1
        } else {
            self.cursor.checked_sub(1)?
        };
        crate::fx::validate(self.frames.get(next)?).then_some(next)
    }

    fn step(
        &mut self,
        scope: FxScope,
        ws: &mut StudioWorkspace,
        redo: bool,
        revision: u64,
    ) -> bool {
        if self.revision != revision {
            return false;
        }
        let Some(next) = self.destination(scope, ws, redo) else {
            return false;
        };
        let Some(rack) = self.owner.and_then(|k| k.target.rack_mut(ws)) else {
            return false;
        };
        rack.clone_from(&self.frames[next]);
        self.cursor = next;
        self.revision = self.revision.wrapping_add(1);
        self.drag = None;
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn edit_fx(&mut self, key: Key, kind: u8, edit: FxEdit) -> bool {
        !self.fx_name_pending()
            && self.midi_routing() == MidiRouting::Perform
            && self
                .fx_history
                .edit(self.fx_scope, &mut self.workspace, key, kind, edit)
    }

    pub(super) fn preset_fx(&mut self, key: Key, rack: Rack) -> bool {
        !self.fx_name_pending()
            && self.midi_routing() == MidiRouting::Perform
            && self
                .fx_history
                .preset(self.fx_scope, &mut self.workspace, key, rack)
    }

    pub(super) fn commit_fx(&mut self, key: Key, swap: bool) -> bool {
        if self.fx_name_pending()
            || !key.matches(self.fx_scope, &self.workspace)
            || self.midi_routing() != MidiRouting::Perform
        {
            return false;
        }
        let ok = if swap {
            self.workspace.swap_rack()
        } else {
            self.workspace.apply_rack()
        };
        if ok {
            self.fx_history.committed(&self.workspace);
        }
        ok
    }

    pub(super) fn fx_history_controls(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let mut group = h_flex().flex_shrink_0().gap(px(3.));
        let revision = self.fx_history.revision;
        for (redo, label) in [
            (false, self.tr(crate::msg::shared::UNDO)),
            (true, self.tr(crate::msg::shared::REDO)),
        ] {
            let enabled = !self.fx_name_pending()
                && self.midi_routing() == MidiRouting::Perform
                && self
                    .fx_history
                    .destination(self.fx_scope, &self.workspace, redo)
                    .is_some();
            group = group.child(
                self.keycap(format!("fx-{id}-history-{redo}"), label, false)
                    .h(px(21.))
                    .px(px(6.))
                    .text_size(crate::theme::ui_px(10.))
                    .when(!enabled, |b| b.opacity(0.45).cursor_default())
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if !this.fx_name_pending()
                                && this.midi_routing() == MidiRouting::Perform
                                && this.fx_history.step(
                                    this.fx_scope,
                                    &mut this.workspace,
                                    redo,
                                    revision,
                                )
                            {
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        group
    }

    pub(super) fn fx_order(&self, key: Key, kind: u8, cx: &mut Context<Self>) -> Option<Div> {
        let rack = key.target.rack(&self.workspace)?;
        if self.fx_name_pending()
            || self.workspace.mode != StudioMode::Authoring
            || rack.len() < 2
            || self.midi_routing() != MidiRouting::Perform
        {
            return None;
        }
        let from = rack.iter().position(|s| s.kind_id == kind)?;
        let mut order = h_flex().flex_shrink_0().gap(px(2.));
        for (up, label, tip) in [
            (true, "↑", self.tr(crate::msg::fx_history::MOVE_FX_UP)),
            (false, "↓", self.tr(crate::msg::fx_history::MOVE_FX_DOWN)),
        ] {
            let enabled = if up { from > 0 } else { from + 1 < rack.len() };
            order = order.child(
                self.keycap(
                    format!("fx-order-{}-{up}", fx_identity((key, kind))),
                    label,
                    false,
                )
                .h(px(22.))
                .w(px(22.))
                .px_0()
                .when(!enabled, |b| b.opacity(0.45).cursor_default())
                .when(enabled, |b| {
                    b.tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.fx_name_pending()
                            && this.midi_routing() == MidiRouting::Perform
                            && this.fx_history.reorder(
                                this.fx_scope,
                                &mut this.workspace,
                                key,
                                kind,
                                up,
                            )
                        {
                            cx.notify();
                        }
                    }))
                }),
            );
        }
        Some(order)
    }
}

#[cfg(test)]
mod tests;
