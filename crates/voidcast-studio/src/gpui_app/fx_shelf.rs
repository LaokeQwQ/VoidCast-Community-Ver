//! Presets are data, not performance triggers. Inspecting, saving, importing and
//! changing pages never alter a rack. Only the explicit use action reaches FX history.
use super::*;
use crate::fx::{
    Rack,
    library::{Entry, Library},
};
use fx_history::Key;
use gpui_component::input::InputEvent;
use model::{Action, Card, Confirmation, Gate, Group, Id, PAGE, Trial, page_bounds};
use std::cell::OnceCell;

mod command;
mod model;
#[cfg(test)]
mod tests;
mod transfer;
mod view;

pub(super) fn numbered_preset_name(base: &str, index: usize) -> String {
    let suffix = format!(" {index}");
    let prefix: String = base.chars().take(48 - suffix.len()).collect();
    format!("{}{suffix}", prefix.trim_end())
}

pub(super) fn unique_preset_name(name: &str, entries: &[Entry]) -> String {
    transfer::unique(name, entries)
}

// A frame callback can run before the new input is mounted. Wait for its
// own focus event instead. Any previous focus, edit or blur consumes the
// initial selection, even if the user later types the default text again.
fn initial_selection(seed: &mut Option<String>, event: &InputEvent) -> Option<String> {
    seed.take().filter(|_| matches!(event, InputEvent::Focus))
}

struct Field {
    input: Entity<InputState>,
    _events: gpui::Subscription,
}

struct Name {
    field: Field,
    draft: NameDraft,
}

// Keep a copy of the rack along with the identity of the original selection.
// Finishing a name must never re-read a different target into the saved preset.
struct NameDraft {
    rack: Rack,
    source: Option<FxTarget>,
    key: Key,
}

impl NameDraft {
    fn matches(&self, scope: FxScope, ws: &StudioWorkspace) -> bool {
        self.key.matches(scope, ws) && self.source.is_none_or(|s| s.rack(ws) == Some(&self.rack))
    }
}

#[derive(Default)]
pub(super) struct Shelf {
    local: bool,
    group: Group,
    page: usize,
    query: Option<Field>,
    name: Option<Name>,
    detail: Option<Id>,
    confirm: Option<Confirmation>,
    trial: Option<Trial>,
    local_cards: OnceCell<Vec<Card>>,
    revision: u64,
    io: bool,
    writing: bool,
}

impl Shelf {
    pub(super) fn close(&mut self) {
        // A navigation event is not a cancellation. Only Cancel and a
        // successful save own the form, including the imported .voidfx rack.
        if self.name.is_some() {
            return;
        }
        self.reset_list();
        self.trial = None;
        self.local_cards.take();
    }

    pub(super) fn writing(&self) -> bool {
        self.writing
    }

    pub(super) fn busy(&self) -> bool {
        self.io || self.name.is_some()
    }

    pub(super) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.name
            .as_ref()
            .map(|n| &n.field)
            .into_iter()
            .chain(self.query.as_ref())
            .any(|f| f.input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn navigate(&mut self, page: usize, detail: Option<Id>) {
        self.page = page;
        self.detail = detail;
        self.confirm = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn reset_list(&mut self) {
        self.group = Group::All;
        self.query = None;
        self.navigate(0, None);
    }

    fn entries(&self, bank: &Library) -> &[Card] {
        if self.local {
            self.local_cards.get_or_init(|| Card::local(bank.entries()))
        } else {
            Card::factory()
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn fx_name_pending(&self) -> bool {
        self.fx_shelf.name.is_some()
    }

    pub(super) fn guard_fx_name(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.fx_name_pending() {
            return false;
        }
        self.flash(if self.fx_shelf.io {
            self.tr(crate::msg::effects::SAVING_PRESET)
        } else {
            self.tr(crate::msg::effects::SAVE_CANCEL_PRESET_NAME_FIRST)
        });
        cx.notify();
        true
    }

    /// Route only FX navigation back to the existing field. A foreground
    /// dialog (especially F7) must retain its own focus and Enter/Esc keys.
    pub(super) fn resume_fx_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(name) = &self.fx_shelf.name else {
            return false;
        };
        if self.context_editable()
            && !self.editing_phrases()
            && !self.selecting()
            && window.is_window_active()
        {
            self.fx_browser.presets = true;
            self.workspace.arena.sec_fx = true;
            self.workspace.arena.inspector_tab = ArenaInspectorTab::Effects;
            self.perform_inspector = true;
            self.beginner_tools_for = MediaTarget::current(&self.workspace);
            if !self.fx_shelf.io {
                name.field.input.read(cx).focus_handle(cx).focus(window);
            }
            self.guard_fx_name(cx);
        }
        true
    }

    /// Resolve the saved card after the background write, not by the old
    /// index. This changes the editor only; a trial or reservation survives.
    pub(super) fn open_local_fx(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.resume_fx_name(window, cx) {
            return false;
        }
        let entries = self.fx_library.entries();
        let Some(i) = entries.iter().position(|entry| entry.name == name) else {
            return false;
        };
        let id = Id::Local(i);
        let Some(position) = Card::local(entries).iter().position(|c| c.id == id) else {
            return false;
        };
        if !self.focus_fx(false, window, cx) {
            return false;
        }
        self.fx_scope = FxScope::Composition;
        self.fx_browser.presets = true;
        self.fx_shelf.reset_list();
        self.fx_shelf.local_cards.take();
        self.fx_shelf.local = true;
        self.fx_shelf.navigate(position / PAGE, Some(id));
        cx.notify();
        true
    }

    pub(super) fn fx_preset_shelf(
        &self,
        target: FxTarget,
        key: Key,
        cx: &mut Context<Self>,
    ) -> Div {
        self.render_shelf(target, key, cx)
    }

    fn shelf_editable(&self, key: Key) -> bool {
        self.shelf_active() && key.matches(self.fx_scope, &self.workspace)
    }

    fn shelf_active(&self) -> bool {
        self.fx_browser.presets
            && self.workspace.arena.sec_fx
            && self.workspace.arena.inspector_tab == ArenaInspectorTab::Effects
            && self.context_editable()
            && !self.editing_phrases()
            && !self.selecting()
    }

    fn shelf_gate(&self, target: FxTarget, key: Key) -> Gate {
        if !self.shelf_editable(key) {
            return Gate::Locked;
        }
        Gate::get(target, &self.workspace, self.fx_shelf.trial.as_ref())
    }

    fn shelf_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fx_shelf.navigate(0, None);
        if self.fx_shelf.query.take().is_some() {
            self.focus_handle.focus(window);
        } else {
            let hint = self.tr(crate::msg::effects::NAME_FX_VOCAL);
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let events = cx.subscribe(&input, |this, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.fx_shelf.navigate(0, None);
                    cx.notify();
                }
            });
            input.update(cx, |s, cx| s.focus(window, cx));
            self.fx_shelf.query = Some(Field {
                input,
                _events: events,
            });
        }
        cx.notify();
    }

    fn shelf_name(
        &mut self,
        key: Key,
        source: Option<FxTarget>,
        rack: Rack,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fx_shelf.busy() || !self.shelf_editable(key) || rack.is_empty() {
            return;
        }
        if self.workspace.arena.audition.next_beat {
            self.flash(self.tr(crate::msg::effects::WAIT_QUEUED_SWITCH_CANCEL_FIRST));
            cx.notify();
            return;
        }
        let hint = self.tr(crate::msg::effects::PRESET_NAME);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(initial.clone())
        });
        let mut seed = Some(initial);
        let events = cx.subscribe_in(
            &input,
            window,
            move |this, field, event: &InputEvent, window, cx| {
                let select = initial_selection(&mut seed, event);
                let enter = matches!(event, InputEvent::PressEnter { secondary: false });
                if (select.is_none() && !enter)
                    || !field.read(cx).focus_handle(cx).is_focused(window)
                    || !this.owns_fx_name(field)
                {
                    return;
                }
                if enter {
                    this.submit_fx_name(window, cx);
                } else if select.as_deref() == Some(field.read(cx).value().as_ref()) {
                    window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
                }
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        let field = Field {
            input,
            _events: events,
        };
        self.fx_shelf.navigate(self.fx_shelf.page, None);
        self.fx_shelf.name = Some(Name {
            field,
            draft: NameDraft { rack, source, key },
        });
        cx.notify();
    }

    fn owns_fx_name(&self, input: &Entity<InputState>) -> bool {
        !self.fx_shelf.io
            && self.context_editable()
            && !self.editing_phrases()
            && !self.selecting()
            && self
                .fx_shelf
                .name
                .as_ref()
                .is_some_and(|n| n.field.input == *input)
    }

    fn submit_fx_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.fx_shelf.name.as_ref() else {
            return;
        };
        if self.fx_shelf.io {
            return;
        }
        if !self.shelf_active() || !form.draft.matches(self.fx_scope, &self.workspace) {
            self.flash(self.tr(crate::msg::effects::RACK_CHANGED_START_NEW_SAVE));
        } else {
            let name = form.field.input.read(cx).value();
            match Entry::create(name.as_ref(), &form.draft.rack) {
                Err(_) => self.flash(self.tr(crate::msg::effects::USE_148_CHARACTERS)),
                Ok(entry) if transfer::taken(&entry.name, self.fx_library.entries()) => {
                    self.flash(self.tr(crate::msg::effects::NAME_USE_CHOOSE_ANOTHER))
                }
                Ok(entry) => {
                    self.focus_handle.focus(window);
                    self.shelf_write(transfer::Change::Add(entry), cx);
                }
            }
        }
        cx.notify();
    }

    fn propose_fx(
        &mut self,
        target: FxTarget,
        key: Key,
        card: Card,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        let gate = self.shelf_gate(target, key);
        if self.fx_shelf.busy()
            || !self.shelf_editable(key)
            || !card.current(self.fx_library.entries())
            || (action == Action::Use && !gate.allowed())
        {
            self.flash(self.tr(crate::msg::effects::TARGET_CHANGED_LOCKED_NO_CHANGES));
        } else if action == Action::Remove || gate == Gate::Live || card.strobe() {
            let Some(before) = target.rack(&self.workspace).cloned() else {
                return;
            };
            self.fx_shelf.navigate(self.fx_shelf.page, Some(card.id));
            self.fx_shelf.confirm = Some(Confirmation {
                action,
                key,
                card,
                before,
                opened: Instant::now(),
            });
        } else {
            self.use_shelf_rack(key, gate, card);
        }
        cx.notify();
    }

    fn confirm_fx(
        &mut self,
        target: FxTarget,
        key: Key,
        revision: u64,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        if revision != self.fx_shelf.revision
            || self.fx_shelf.busy()
            || !self
                .fx_shelf
                .confirm
                .as_ref()
                .is_some_and(|c| c.ready(clicks, Instant::now()))
        {
            return;
        }
        let Some(check) = self.fx_shelf.confirm.take() else {
            return;
        };
        let gate = self.shelf_gate(target, key);
        if !self.shelf_editable(key)
            || !check.current(key, target, &self.workspace, self.fx_library.entries())
            || (check.action == Action::Use && !gate.allowed())
        {
            self.flash(self.tr(crate::msg::effects::TARGET_CHANGED_LOCKED_NO_CHANGES));
        } else if check.action == Action::Remove {
            if let Id::Local(index) = check.card.id {
                self.shelf_write(transfer::Change::Remove(index), cx);
            }
        } else {
            self.use_shelf_rack(key, gate, check.card);
        }
        cx.notify();
    }

    fn use_shelf_rack(&mut self, key: Key, gate: Gate, card: Card) {
        if !gate.allowed() || !self.preset_fx(key, card.rack.clone()) {
            self.flash(self.tr(crate::msg::effects::PRESET_NOT_LOADED));
            return;
        }
        self.fx_shelf.revision = self.fx_shelf.revision.wrapping_add(1);
        self.fx_shelf.trial =
            (gate == Gate::Preview).then(|| Trial::started(&self.workspace, card));
        if gate == Gate::Live {
            self.flash(self.tr(crate::msg::effects::RACK_REPLACED_USE_FX_UNDO_RESTORE));
        }
    }
}
