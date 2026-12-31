//! F7 > Plugins. Only declarative packs; opening one never changes the desk.
use super::*;
use crate::fx::library::Entry;
use content::{Inspection, Item};
use midi_memory::{MemoryError, Slot};
use std::sync::Arc;

mod content;
#[path = "market.rs"]
mod market;
mod panel;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::gpui_app) struct Desk {
    pub(in crate::gpui_app) open: bool,
    revision: u64,
    active: Option<Arc<Inspection>>,
    // Keep an inspected file and any unsaved FX mix while browsing samples.
    // The local card is never actionable through a filtered marketplace.
    market: Option<market::Page>,
    // When opening a bad file, suspend the last card and its mix. A failed
    // drop must not leave its import/export buttons pointed at the old source.
    previous: Option<Arc<Inspection>>,
    look: Option<Look>,
    status: Option<(String, bool)>,
    busy: bool,
    mix: u8,
    page: usize,
    map_slot: Option<Slot>,
}

impl Desk {
    pub(in crate::gpui_app) fn dismiss(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
    }
    fn new_card(&mut self, item: Inspection) {
        let source = self.look.take();
        self.dismiss();
        self.look = source;
        self.active = Some(Arc::new(item));
        self.open = true;
        self.mix = 100;
    }
    fn failed_open(&mut self, message: &'static str) {
        if let Some(page) = &mut self.market {
            page.suspend();
        } else if let Some(old) = self.active.take() {
            self.previous = Some(old);
        }
        self.map_slot = None;
        self.revision = self.revision.wrapping_add(1);
        self.issue(message);
    }

    fn resume_previous(&mut self, revision: u64) -> bool {
        if !self.current(revision) || self.previous.is_none() {
            return false;
        }
        self.active = self.previous.take();
        self.status = None;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    fn current(&self, rev: u64) -> bool {
        self.open && self.revision == rev && !self.busy
    }

    fn selected_card(&self) -> Option<&Arc<Inspection>> {
        match &self.market {
            Some(page) => page.selected_card(),
            None => self.active.as_ref(),
        }
    }

    fn switch_market(&mut self, show: bool, query: &str) {
        if self.busy || !self.open || self.market.is_some() == show {
            return;
        }
        self.market = show.then(|| market::Page::new(query));
        self.map_slot = None;
        self.status = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn filter_market(&mut self, query: &str) {
        if let Some(page) = &mut self.market {
            page.filter(query);
            // A picker or write in flight owns its revision until completion.
            if !self.busy {
                self.status = None;
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }
    pub(super) fn request(&mut self) -> u64 {
        self.status = None;
        self.busy = true;
        self.map_slot = None;
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }
    pub(super) fn complete(&mut self, rev: u64) -> bool {
        if !self.open || !self.busy || self.revision != rev {
            return false;
        }
        self.busy = false;
        true
    }
    pub(super) fn issue(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), true));
    }
    pub(super) fn done(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), false));
    }
}

#[derive(Debug, Clone)]
enum Apply {
    Library,
    Preset(PresetAction),
    Gesture { slot: usize, project: u64 },
    Map(Slot),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PresetAction {
    Add,
    Copy(String),
    View(String),
}

// Use the very same Unicode length cap, suffix and whitespace rules as
// the writer. Compare only within that family, never across unrelated names.
fn same_family(base: &str, saved: &str) -> bool {
    if base.to_lowercase() == saved.to_lowercase() {
        return true;
    }
    let Some((_, n)) = saved.rsplit_once(' ') else {
        return false;
    };
    n.parse::<usize>().is_ok_and(|v| {
        v >= 2 && fx_shelf::numbered_preset_name(base, v).to_lowercase() == saved.to_lowercase()
    })
}

fn preset_action(entry: &Entry, library: &[Entry]) -> PresetAction {
    if library.contains(entry) {
        return PresetAction::View(entry.name.clone());
    }
    // Compare actual settings, not just names. A second attempt after saving
    // a mix must point to the existing preset instead of issuing more copies.
    for saved in library {
        if same_family(&entry.name, &saved.name) {
            let mut candidate = entry.clone();
            candidate.name.clone_from(&saved.name);
            if &candidate == saved {
                return PresetAction::View(saved.name.clone());
            }
        }
    }
    let name = fx_shelf::unique_preset_name(&entry.name, library);
    if name == entry.name {
        PresetAction::Add
    } else {
        PresetAction::Copy(name)
    }
}

#[derive(Debug, Clone, Copy)]
enum Source {
    Show,
    Factory(usize),
    Shelf(usize),
    Phrase(usize),
    Controller,
    Rack,
}

impl VoidCastStudioView {
    fn packs_ready(&self) -> bool {
        self.exchange_active() && !self.exchange.importing.busy() && !self.exchange.writing()
    }

    fn pack_source(&self, src: Source) -> Result<Inspection, &'static str> {
        let en = self.prefs.english;
        let gone = self.tr(crate::msg::exchange::ITEM_CHANGED_PICK_AGAIN);
        match src {
            Source::Show => {
                let look = self.exchange.packs.look.as_ref().ok_or(gone)?;
                Ok(Inspection::create(
                    look.name.clone(),
                    Item::Scene(look.clone()),
                ))
            }
            Source::Factory(i) => {
                let p = crate::fx::PRESETS.get(i).ok_or(gone)?;
                let name = self.t(p.zh, p.en).to_owned();
                let entry = Entry::create(&name, &p.rack()).map_err(|_| gone)?;
                Ok(Inspection::create(name, Item::filter(entry, en)?))
            }
            Source::Shelf(i) => {
                let entry = self.fx_library.entries().get(i).ok_or(gone)?;
                Ok(Inspection::create(
                    entry.name.clone(),
                    Item::filter(entry.clone(), en)?,
                ))
            }
            Source::Rack => {
                let name = self.tr(crate::msg::exchange::MY_COMPOSITION_FX);
                let rack = &self.workspace.arena.effects_stack;
                let entry = Entry::create(name, rack)
                    .map_err(|_| self.tr(crate::msg::exchange::COMPOSITION_RACK_EMPTY))?;
                Ok(Inspection::create(name.into(), Item::filter(entry, en)?))
            }
            Source::Phrase(i) => {
                let phrase = self.phrases.shared_gesture(i).ok_or(gone)?;
                Ok(Inspection::create(
                    format!("{} {}", self.tr(crate::msg::exchange::GESTURE_PACKS), letter(i)),
                    Item::Gesture(phrase.clone()),
                ))
            }
            Source::Controller => {
                let item = Item::mapping(&self.midi_router.export_json(), en)?;
                Ok(Inspection::create(
                    self.tr(crate::msg::exchange::MY_MIDI_MAP).into(),
                    item,
                ))
            }
        }
    }

    fn choose_pack_source(&mut self, src: Source) {
        match self.pack_source(src) {
            Ok(card) => self.exchange.packs.new_card(card),
            Err(msg) => self.exchange.packs.failed_open(msg),
        }
    }

    pub(super) fn open_packs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.packs_ready() {
            return;
        }
        self.exchange.confirm = None;
        self.exchange.zoom = None;
        self.exchange.packs.dismiss();
        self.exchange.packs.open = true;
        if !matches!(self.exchange.tab, Tab::Team | Tab::Create) {
            let x = &self.exchange;
            let ids = x.find(&x.query.read(cx).value(), Lanes::read(&self.workspace));
            self.exchange.packs.look = ids
                .iter()
                .find(|i| **i == x.selected)
                .or(ids.first())
                .and_then(|i| x.entry(*i))
                .cloned();
        }
        self.choose_pack_source(Source::Factory(crate::fx::PRESETS.len().saturating_sub(2)));
        self.exchange
            .market_query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.exchange.packs.switch_market(true, "");
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(in crate::gpui_app) fn close_packs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.exchange.packs.open {
            return false;
        }
        self.exchange.packs.dismiss();
        self.focus_handle.focus(window);
        cx.notify();
        true
    }

    fn pick_pack(&mut self, dropped: Option<PathBuf>, cx: &mut Context<Self>) {
        if !self.packs_ready() || !self.exchange.packs.open || self.exchange.packs.busy {
            return;
        }
        let choice = dropped.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                directories: false,
                files: true,
                multiple: false,
                prompt: Some(
                    self.tr(crate::msg::exchange::INSPECT_VOIDPKG_VOIDFX)
                        .into(),
                ),
            })
        });
        let en = self.prefs.english;
        let rev = self.exchange.packs.request();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let path = match choice {
                None => Ok(dropped),
                Some(choose) => match choose.await {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => Ok(paths.pop()),
                    Ok(Ok(None)) => Ok(None),
                    _ => Err(crate::msg::get(en, crate::msg::exchange::COULD_NOT_OPEN_SELECTED_FILE)),
                },
            };
            let checked = match path {
                Ok(Some(path)) => Some(
                    cx.background_executor()
                        .spawn(async move { content::inspect(&path, en) })
                        .await,
                ),
                Ok(None) => None,
                Err(message) => Some(Err(message)),
            };
            let _ = view.update(cx, |v, cx| {
                if !v.exchange.packs.complete(rev) {
                    return;
                }
                if let Some(check) = checked {
                    match check {
                        Ok(card) => v.exchange.packs.new_card(card),
                        Err(message) => v.exchange.packs.failed_open(message),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_pack(&mut self, expected: u64, cx: &mut Context<Self>) {
        if !self.packs_ready() || !self.exchange.packs.current(expected) {
            return;
        }
        let Some(card) = self.exchange.packs.selected_card().cloned() else {
            return;
        };
        // An inspected third-party pack is read-only. Never rebrand its metadata.
        if card.source.is_some() {
            return;
        }
        let name = match card.item {
            Item::Scene(_) => "My-Look.voidpkg",
            Item::Filter(..) => "My-Rack.voidpkg",
            Item::Gesture(_) => "My-Gesture.voidpkg",
            Item::Map(_) => "My-MIDI.voidpkg",
        };
        let en = self.prefs.english;
        let mix = self.exchange.packs.mix;
        let rev = self.exchange.packs.request();
        let target = cx.prompt_for_new_path(&self.export_folder(), Some(name));
        cx.notify();
        cx.spawn(async move |view, cx| {
            let path = target.await;
            // A pending Save As dialog is cancellable. After the handoff the
            // writer belongs to F7, not the lifetime of the package card.
            let path = view.update(cx, |v, cx| {
                if !v.packs_ready() || v.exchange.packs.revision != rev || !v.exchange.packs.busy {
                    if v.exchange.packs.complete(rev) {
                        cx.notify();
                    }
                    return None;
                }
                match path {
                    Ok(Ok(Some(path))) if v.exchange.writes.begin() => {
                        cx.notify();
                        Some(path)
                    }
                    other => {
                        v.exchange.packs.complete(rev);
                        if !matches!(other, Ok(Ok(None))) {
                            let message =
                                v.tr(crate::msg::exchange::COULD_NOT_OPEN_SAVE_DIALOG);
                            v.exchange.packs.issue(message);
                        }
                        cx.notify();
                        None
                    }
                }
            });
            let Ok(Some(path)) = path else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    let data = card.encode(mix, en)?;
                    content::publish(&path, &data, en)
                })
                .await;
            let _ = view.update(cx, |v, cx| {
                let ok = v.tr(crate::msg::exchange::EXPORTED_OPEN_F7_PLUGINS);
                v.finish_exchange_write(
                    Some(rev),
                    result.map(|()| ok.into()).map_err(str::to_owned),
                    cx,
                );
            });
        })
        .detach();
    }

    fn import_controller(&mut self, json: String, dest: Slot, cx: &mut Context<Self>) {
        if self.exchange.packs.map_slot != Some(dest) {
            self.exchange.packs.map_slot = Some(dest);
            self.exchange.packs.status = None;
            self.exchange.packs.revision = self.exchange.packs.revision.wrapping_add(1);
            cx.notify();
            return;
        }
        if !self.exchange.writes.begin() {
            return;
        }
        let rev = self.exchange.packs.request();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { dest.store_package(&json) })
                .await;
            let _ = view.update(cx, |v, cx| {
                let ok = format!(
                    "{} {} · {}",
                    v.tr(crate::msg::exchange::SAVED),
                    dest.label(),
                    v.tr(crate::msg::exchange::PRESS_M_LOAD_ACTIVE_MAP_UNCHANGED)
                );
                let fail = if result == Err(MemoryError::Occupied) {
                    v.tr(crate::msg::exchange::SLOT_OCCUPIED_SELECT_UNUSED_SLOT)
                } else {
                    v.tr(crate::msg::exchange::CANNOT_WRITE_LOCAL_MIDI_BANK)
                };
                let receipt = if result.is_ok() {
                    Ok(ok)
                } else {
                    Err(fail.into())
                };
                v.finish_exchange_write(Some(rev), receipt, cx);
            });
        })
        .detach();
    }

    fn install_pack(&mut self, rev: u64, to: Apply, window: &mut Window, cx: &mut Context<Self>) {
        if !self.packs_ready() || !self.exchange.packs.current(rev) {
            return;
        }
        let Some(card) = self.exchange.packs.selected_card().cloned() else {
            return;
        };
        if self.has_outputs()
            || self.workspace.tally.structural_locked
            || self.workspace.tally.on_air
            || self.beginner_practice
        {
            let msg = self.tr(crate::msg::exchange::STOP_OUTPUTS_RETURN_REGULAR_STUDIO_SESSION);
            self.exchange.packs.issue(msg);
            cx.notify();
            return;
        }
        let issue = match (&card.item, to) {
            (Item::Scene(look), Apply::Library) => {
                self.commit_look(LookChange::Import(vec![look.clone()]), true, window, cx);
                return;
            }
            (Item::Filter(..), Apply::Preset(expected)) => {
                if let Some(mut entry) = card.item.scaled(self.exchange.packs.mix) {
                    if preset_action(&entry, self.fx_library.entries()) != expected {
                        let msg = self.tr(crate::msg::exchange::PRESET_LIBRARY_CHANGED_SELECT_AGAIN);
                        self.exchange.packs.issue(msg);
                        cx.notify();
                        return;
                    }
                    match expected {
                        PresetAction::View(name) => {
                            if self.fx_shelf.busy() {
                                let msg = self.tr(crate::msg::shared::FINISH_EDITING_PRESET_FIRST);
                                self.exchange.packs.issue(msg);
                                cx.notify();
                                return;
                            }
                            self.show_drawer(None, window, cx);
                            if self.drawer.is_none() && !self.open_local_fx(&name, window, cx) {
                                self.flash(self.tr(crate::msg::exchange::FIND_UNDER_EFFECTS_PRESETS_SAVE_MY));
                            }
                            cx.notify();
                            return;
                        }
                        PresetAction::Add => (),
                        PresetAction::Copy(name) => entry.name = name,
                    }
                    if !self.exchange.writes.begin() {
                        return;
                    }
                    let rev = self.exchange.packs.request();
                    self.save_pack_preset(entry, cx, move |this, result, cx| {
                        let ok = this.tr(crate::msg::exchange::SAVED_MY_PRESETS_ACTIVE_FX_UNCHANGED);
                        this.finish_exchange_write(Some(rev), result.map(|()| ok.into()), cx);
                    });
                    return;
                }
                self.tr(crate::msg::exchange::INVALID_EFFECTS)
            }
            (Item::Gesture(phrase), Apply::Gesture { slot, project }) => {
                if !self.show_action_allowed(false, cx) {
                    return;
                }
                match self.open_pack_gesture(project, slot, phrase, window, cx) {
                    Ok(()) => return,
                    Err(message) => message,
                }
            }
            (Item::Map(map), Apply::Map(dest)) if card.source.is_some() => {
                self.import_controller(map.json.clone(), dest, cx);
                return;
            }
            _ => return,
        };
        self.exchange.packs.revision = self.exchange.packs.revision.wrapping_add(1);
        self.exchange.packs.issue(issue);
        cx.notify();
    }
}

fn letter(i: usize) -> &'static str {
    ["A", "B", "C", "D"].get(i).copied().unwrap_or("–")
}
