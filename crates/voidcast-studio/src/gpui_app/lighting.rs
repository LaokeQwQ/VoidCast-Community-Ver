//! Incoming lighting control is deliberately opt-in. Editing or loading a patch
//! never arms the desk. Learn captures an address, not permission to perform.
use super::*;
use crate::dmx::{DmxBinding, DmxPatch, DmxPreset, DmxRouter, DmxTarget};
use crate::msg::{desk, shared, Text};
use crate::theme::compact_px;
use crate::workspace::MAX_STAGE_COLUMNS;
use gpui_component::input::InputEvent;
use std::net::IpAddr;

mod panel;
mod transfer;

const PAGE: usize = 8;
const BANK: u16 = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Patch,
    Mappings,
    Devices,
    Timecode,
}

#[derive(Clone, Copy)]
enum Field {
    Universe,
    Start,
    Width,
    Attribute,
    Column,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Master,
    Mix,
    Layer,
    Speed,
    Clip,
    Column,
    Intensity,
    Parameter,
}

impl Target {
    fn resolve(self, layer: u8, slot: u8, column: Option<u16>) -> Option<DmxTarget> {
        let col = || {
            column
                .filter(|n| (1..=MAX_STAGE_COLUMNS).contains(n))
                .map(|n| n - 1)
        };
        Some(match self {
            Self::Master => DmxTarget::MasterOpacity,
            Self::Mix => DmxTarget::Crossfader,
            Self::Layer => DmxTarget::LayerOpacity(layer),
            Self::Speed => DmxTarget::ClipSpeed,
            Self::Clip => DmxTarget::ClipTrigger(layer, col()?),
            Self::Column => DmxTarget::ColumnTrigger(col()?),
            Self::Intensity => DmxTarget::FxOpacity(slot),
            Self::Parameter => DmxTarget::FxParameter(slot),
        })
    }

    fn from_target(t: DmxTarget) -> Self {
        match t {
            DmxTarget::MasterOpacity => Self::Master,
            DmxTarget::Crossfader => Self::Mix,
            DmxTarget::LayerOpacity(_) => Self::Layer,
            DmxTarget::ClipSpeed => Self::Speed,
            DmxTarget::ClipTrigger(..) => Self::Clip,
            DmxTarget::ColumnTrigger(_) => Self::Column,
            DmxTarget::FxOpacity(_) => Self::Intensity,
            DmxTarget::FxParameter(_) => Self::Parameter,
        }
    }
}

fn preset_width(preset: DmxPreset) -> u16 {
    if preset == DmxPreset::FineFaders {
        16
    } else {
        8
    }
}

// One-based desk controls. Only offsets, layer, column and FX indices
// are converted to zero-based values on the wire.
fn make_patch(
    universe: u16,
    start: u16,
    width: u16,
    attribute: u16,
    fine: bool,
    target: DmxTarget,
) -> Option<DmxPatch> {
    let offset = attribute.checked_sub(1)?;
    if universe > 32767
        || start == 0
        || start.checked_add(width.checked_sub(1)?)? > 512
        || attribute.checked_add(u16::from(fine))? > width
    {
        return None;
    }
    Some(DmxPatch {
        binding: DmxBinding {
            universe,
            channel: start,
            target,
        },
        footprint: width,
        offset,
        fine,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    revision: u64,
    project: u64,
}

enum Change {
    Arm,
    Replace(DmxPatch, DmxPatch),
    Preset(DmxPreset, u16, u16),
    Clear,
    Import {
        json: String,
        count: usize,
        preferred: Option<IpAddr>,
    },
}

// When editing an explicit row, only its reservation may be reused.
// Validate against the original target to use the router's actual footprint
// rules; never take a second row as a side effect of moving a control.
fn patch_plan(
    router: &DmxRouter,
    editing: Option<DmxPatch>,
    patch: DmxPatch,
) -> Result<Option<DmxPatch>, ()> {
    let occupied = router
        .patches()
        .iter()
        .find(|p| p.binding.target == patch.binding.target)
        .copied();
    let mut probe = patch;
    if let Some(old) = editing {
        if !router.patches().contains(&old) || occupied.is_some_and(|p| p != old) {
            return Err(());
        }
        probe.binding.target = old.binding.target;
    }
    router
        .can_patch(probe)
        .then_some(editing.or(occupied))
        .ok_or(())
}

fn replace_patch(router: &mut DmxRouter, original: &str, old: DmxPatch, patch: DmxPatch) -> bool {
    if router.export_json() != original || patch_plan(router, Some(old), patch).is_err() {
        return false;
    }
    if old.binding.target == patch.binding.target {
        return router.patch(patch);
    }
    let mut next = DmxRouter::default();
    if !next.import_json(original) {
        return false;
    }
    next.remove(old.binding.target);
    next.patch(patch) && router.import_json(&next.export_json())
}

struct Review {
    change: Change,
    project: u64,
    original: String,
    opened: Instant,
}

impl Review {
    fn current(&self, project: u64, dmx: &DmxRouter) -> bool {
        self.project == project
            && self.opened.elapsed() < Duration::from_secs(60)
            && dmx.export_json() == self.original
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Visit(Tab),
    Adapters,
    Discovery(bool, std::net::Ipv4Addr),
    Source(Option<IpAddr>),
    Target(Target),
    Layer(u8),
    Slot(u8),
    Width(u16),
    Fine(bool),
    Channel(u16),
    Learn,
    Capture(DmxBinding),
    Bind,
    Manual,
    Arm,
    Edit(DmxPatch),
    Remove(DmxPatch),
    Page(usize),
    Undo,
    Preset(DmxPreset),
    Import,
    Export,
    PatchSheet,
    Clear,
    Confirm,
    Cancel,
}

pub(super) struct State {
    fields: [Entity<InputState>; 5],
    target: Target,
    layer: u8,
    slot: u8,
    fine: bool,
    page: usize,
    tab: Tab,
    review: Option<Review>,
    editing: Option<DmxPatch>,
    previous: Option<String>,
    revision: u64,
    busy: bool,
    notice: Option<(Text, bool)>,
}

impl State {
    pub(super) fn new(window: &mut Window, cx: &mut Context<VoidCastStudioView>) -> Self {
        let fields = std::array::from_fn(|i| {
            let len = [5, 3, 3, 3, 2][i];
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(if i == 0 { "0" } else { "1" })
                    .validate(move |s, _| s.len() <= len && s.bytes().all(|b| b.is_ascii_digit()))
            });
            cx.subscribe(&input, |view, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    view.cancel_lighting();
                    cx.notify();
                }
            })
            .detach();
            input
        });
        Self {
            fields,
            target: Target::Master,
            layer: 0,
            slot: 0,
            fine: false,
            page: 0,
            tab: Tab::Patch,
            review: None,
            editing: None,
            previous: None,
            revision: 0,
            busy: false,
            notice: None,
        }
    }

    fn read(&self, field: Field, cx: &App) -> Option<u16> {
        self.fields[field as usize].read(cx).value().parse().ok()
    }

    fn set(&self, field: Field, n: u16, window: &mut Window, cx: &mut Context<VoidCastStudioView>) {
        self.fields[field as usize].update(cx, |v, cx| v.set_value(n.to_string(), window, cx));
    }

    fn universe(&self, cx: &App) -> Option<u16> {
        self.read(Field::Universe, cx).filter(|&n| n <= 32767)
    }

    fn resolved(&self, cx: &App) -> Option<DmxTarget> {
        self.target
            .resolve(self.layer, self.slot, self.read(Field::Column, cx))
    }

    fn draft(&self, cx: &App) -> Option<DmxPatch> {
        make_patch(
            self.universe(cx)?,
            self.read(Field::Start, cx)?,
            self.read(Field::Width, cx)?,
            self.read(Field::Attribute, cx)?,
            self.fine,
            self.resolved(cx)?,
        )
    }

    fn select(
        &mut self,
        patch: DmxPatch,
        window: &mut Window,
        cx: &mut Context<VoidCastStudioView>,
    ) {
        let t = patch.binding.target;
        self.tab = Tab::Patch;
        self.editing = Some(patch);
        self.target = Target::from_target(t);
        self.fine = patch.fine;
        self.set(Field::Universe, patch.binding.universe, window, cx);
        self.set(Field::Start, patch.binding.channel, window, cx);
        self.set(Field::Width, patch.footprint, window, cx);
        self.set(Field::Attribute, patch.offset + 1, window, cx);
        if let DmxTarget::ClipTrigger(l, _) | DmxTarget::LayerOpacity(l) = t {
            self.layer = l;
        }
        if let DmxTarget::ClipTrigger(_, c) | DmxTarget::ColumnTrigger(c) = t {
            self.set(Field::Column, c + 1, window, cx);
        }
        if let DmxTarget::FxOpacity(s) | DmxTarget::FxParameter(s) = t {
            self.slot = s;
        }
    }
}

impl VoidCastStudioView {
    fn lighting_stamp(&self) -> Stamp {
        Stamp {
            revision: self.lighting.revision,
            project: self.workspace.arena.project_generation,
        }
    }

    fn lighting_visible(&self) -> bool {
        self.drawer == Some(Drawer::Preferences)
            && self.settings_page == settings::Page::Lighting
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_panel.busy()
            && self.capture_path.is_none()
    }

    // A console connection is needed to learn or arm, not to inspect the
    // timecode sources or prepare a patch. A practice copy stays read-only.
    fn lighting_open(&self) -> bool {
        self.lighting_visible()
            && !self.beginner_practice
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
    }

    fn lighting_blocked_message(&self, fallback: Text) -> Text {
        if self.workspace.arena.show_midi_map {
            desk::DMX_EXIT_MIDI_LEARN
        } else {
            fallback
        }
    }

    fn lighting_can_arm(&self) -> bool {
        self.lighting_open()
            && self.net_sync.is_some()
            && !self.emergency_cut_latched
            && self.midi_routing() == MidiRouting::Perform
            && self.net_snapshot.ports.artnet_6454.is_listening()
            && self.dmx.manual()
            && !self.dmx.patches().is_empty()
    }

    pub(super) fn cancel_lighting(&mut self) {
        self.lighting.revision = self.lighting.revision.wrapping_add(1);
        self.lighting.review = None;
        self.lighting.notice = None;
        self.dmx.cancel_learn();
    }

    pub(super) fn lighting_blur(&mut self) {
        // A native file picker also blurs the window. Its result can only
        // open a review, and is fenced separately by the navigation token.
        if !self.lighting.busy {
            self.cancel_lighting();
        }
    }

    pub(super) fn lighting_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.drawer != Some(Drawer::Preferences)
            || self.settings_page != settings::Page::Lighting
        {
            return false;
        }
        let typing = self
            .lighting
            .fields
            .iter()
            .any(|field| field.read(cx).focus_handle(cx).is_focused(window));
        if ev.keystroke.key == "escape"
            && !ev.is_held
            && (typing
                || self.lighting.review.is_some()
                || self.dmx.learning().is_some()
                || self.dmx.learned().is_some())
        {
            self.cancel_lighting();
            self.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        typing
    }

    fn preview_dmx(&mut self, change: Change) {
        self.lighting.review = Some(Review {
            change,
            project: self.workspace.arena.project_generation,
            original: self.dmx.export_json(),
            opened: Instant::now(),
        });
    }

    fn remember_dmx(&mut self, before: String) {
        if self.dmx.export_json() != before {
            self.lighting.previous = Some(before);
        }
        self.lighting.notice = Some((desk::DMX_EDITED, false));
    }

    fn commit_dmx(&mut self, review: Review) {
        if !review.current(self.workspace.arena.project_generation, &self.dmx) {
            self.lighting.notice = Some((desk::DMX_EXPIRED, true));
            return;
        }
        let ok = match review.change {
            Change::Arm => {
                if self.lighting_can_arm() {
                    self.dmx.set_manual(false);
                } else {
                    self.lighting.notice = Some((self.lighting_blocked_message(desk::DMX_ARM_BLOCKED), true));
                }
                return;
            }
            Change::Replace(old, patch) => {
                replace_patch(&mut self.dmx, &review.original, old, patch)
            }
            Change::Preset(preset, u, start) => self.dmx.preset(preset, u, start),
            Change::Clear => {
                self.dmx.clear();
                true
            }
            Change::Import { json, .. } => self.dmx.import_json(&json),
        };
        if ok {
            self.lighting.editing = None;
            self.lighting.page = 0;
            self.lighting.tab = Tab::Mappings;
            self.remember_dmx(review.original);
        } else {
            self.lighting.notice = Some((desk::DMX_CONFLICT, true));
        }
    }

    fn select_dmx_channel(&mut self, ch: u16, window: &mut Window, cx: &mut Context<Self>) {
        if !(1..=512).contains(&ch) {
            return;
        }
        let ui = &mut self.lighting;
        let u = ui.universe(cx);
        let covers = |p: &DmxPatch| {
            u == Some(p.binding.universe)
                && (p.binding.channel..p.binding.channel + p.footprint).contains(&ch)
        };
        // Picking a channel inside a known fixture preserves that fixture's
        // base address. Outside any fixture, slide the whole draft instead.
        if let Some(p) = self
            .dmx
            .patches()
            .iter()
            .find(|p| covers(p))
            .copied()
            .or_else(|| ui.draft(cx).filter(covers))
        {
            ui.set(Field::Start, p.binding.channel, window, cx);
            ui.set(Field::Width, p.footprint, window, cx);
            ui.set(Field::Attribute, 1 + ch - p.binding.channel, window, cx);
        } else {
            let offset = ui.read(Field::Attribute, cx).unwrap_or(1).saturating_sub(1);
            let base = ch.saturating_sub(offset).max(1);
            ui.set(Field::Start, base, window, cx);
            ui.set(Field::Attribute, 1 + ch - base, window, cx);
        }
    }

    fn dmx_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let review = self.lighting.review.take();
        let learned = self.dmx.learned();
        self.cancel_lighting();
        self.focus_handle.focus(window);
        cx.notify();
        match action {
            Action::Visit(tab) => {
                self.lighting.editing = None;
                self.lighting.tab = tab;
                if tab == Tab::Devices
                    && self.lighting_open()
                    && self.net_sync.is_some()
                    && !self.prefs.network.control.is_unspecified()
                {
                    self.refresh_adapters(cx);
                }
            }
            Action::Adapters => self.open_routes_at(routing::Section::Adapters, window, cx),
            Action::Discovery(enabled, ip) => {
                // An adapter change cannot transfer a previous opt-in to a new route.
                if enabled == self.dmx_discovery_enabled() {
                    return;
                }
                if enabled && (ip != self.prefs.network.control || !self.dmx_discovery_available())
                {
                    self.lighting.notice = Some((desk::DMX_DISCOVER_BLOCKED, true));
                } else if !self.set_dmx_discovery(enabled) {
                    self.lighting.notice = Some((desk::DMX_DISCOVER_BLOCKED, true));
                }
            }
            Action::Source(ip) => {
                if self.dmx.preferred_source() == ip {
                    return;
                }
                let before = self.dmx.export_json();
                self.dmx.set_source(ip);
                self.remember_dmx(before);
            }
            Action::Target(t) => self.lighting.target = t,
            Action::Slot(n) => self.lighting.slot = n,
            Action::Layer(n) => self.lighting.layer = n,
            Action::Width(width) => {
                self.lighting.set(Field::Width, width, window, cx);
                self.lighting.set(Field::Attribute, 1, window, cx);
                if width == 1 {
                    self.lighting.fine = false;
                }
            }
            Action::Fine(fine) => {
                self.lighting.fine = fine;
                if fine && self.lighting.read(Field::Width, cx) == Some(1) {
                    self.lighting.set(Field::Width, 2, window, cx);
                }
            }
            Action::Channel(ch) => self.select_dmx_channel(ch, window, cx),
            Action::Learn => {
                if self.net_sync.is_none()
                    || self.midi_routing() != MidiRouting::Perform
                    || !self.net_snapshot.ports.artnet_6454.is_listening()
                {
                    self.lighting.notice = Some((self.lighting_blocked_message(desk::DMX_LEARN_BLOCKED), true));
                    return;
                }
                if let Some(patch) = self.lighting.draft(cx) {
                    self.dmx.learn_patch(patch);
                }
            }
            Action::Capture(binding) => {
                if Some(binding) == learned
                    && self.lighting.universe(cx) == Some(binding.universe)
                    && self.lighting.resolved(cx) == Some(binding.target)
                {
                    self.select_dmx_channel(binding.channel, window, cx);
                }
            }
            Action::Bind => {
                let Some(patch) = self.lighting.draft(cx) else {
                    return;
                };
                match patch_plan(&self.dmx, self.lighting.editing, patch) {
                    Err(()) => self.lighting.notice = Some((desk::DMX_CONFLICT, true)),
                    Ok(Some(old)) => self.preview_dmx(Change::Replace(old, patch)),
                    Ok(None) => {
                        let old = self.dmx.export_json();
                        if self.dmx.patch(patch) {
                            self.remember_dmx(old);
                        }
                    }
                }
            }
            Action::Manual => self.dmx.set_manual(true),
            Action::Arm => {
                if self.lighting_can_arm() {
                    self.preview_dmx(Change::Arm);
                } else {
                    self.lighting.notice = Some((self.lighting_blocked_message(desk::DMX_ARM_BLOCKED), true));
                }
            }
            Action::Edit(p) => self.lighting.select(p, window, cx),
            Action::Remove(p) => {
                let old = self.dmx.export_json();
                self.dmx.remove(p.binding.target);
                self.remember_dmx(old);
            }
            Action::Page(page) => self.lighting.page = page,
            Action::Undo => {
                self.lighting.editing = None;
                if let Some(json) = self.lighting.previous.take() {
                    if self.dmx.import_json(&json) {
                        self.lighting.notice = Some((desk::DMX_EDITED, false));
                    }
                }
            }
            Action::Preset(preset) => {
                if let (Some(u), Some(start)) = (
                    self.lighting.universe(cx),
                    self.lighting.read(Field::Start, cx),
                ) {
                    if (1..=513 - preset_width(preset)).contains(&start)
                        && self.dmx.can_preset(preset, u, start)
                    {
                        self.preview_dmx(Change::Preset(preset, u, start));
                        return;
                    }
                }
                self.lighting.notice = Some((desk::DMX_PRESET_RANGE, true));
            }
            Action::Import => self.import_dmx_map(cx),
            Action::Export => self.export_dmx_map(false, cx),
            Action::PatchSheet => self.export_dmx_map(true, cx),
            Action::Clear => self.preview_dmx(Change::Clear),
            Action::Confirm => {
                if let Some(review) = review {
                    self.commit_dmx(review)
                }
            }
            Action::Cancel => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_ranges_and_attributes_are_one_based_and_never_wrap() {
        let make = |u, start, width, attr, fine| {
            make_patch(u, start, width, attr, fine, DmxTarget::MasterOpacity)
        };
        let final_pair = make(32767, 505, 8, 7, true).unwrap();
        assert_eq!(
            (
                final_pair.binding.channel,
                final_pair.offset,
                final_pair.coarse()
            ),
            (505, 6, 511)
        );
        assert_eq!(make(0, 1, 512, 512, false).unwrap().coarse(), 512);
        for p in [
            make(32768, 1, 1, 1, false),
            make(0, 0, 1, 1, false),
            make(0, 1, 0, 1, false),
            make(0, 1, 1, 0, false),
            make(0, 505, 8, 8, true),
            make(0, 506, 8, 1, false),
            make(0, u16::MAX, u16::MAX, 1, false),
        ] {
            assert!(p.is_none());
        }
    }

    #[test]
    fn ui_positions_are_not_wire_indices() {
        assert_eq!(
            Target::Clip.resolve(3, 0, Some(60)),
            Some(DmxTarget::ClipTrigger(3, 59))
        );
        assert_eq!(Target::Column.resolve(0, 0, Some(0)), None);
        assert_eq!(
            Target::Column.resolve(0, 0, Some(MAX_STAGE_COLUMNS + 1)),
            None
        );
        assert_eq!(
            Target::Intensity.resolve(0, 7, None),
            Some(DmxTarget::FxOpacity(7))
        );
    }

    #[test]
    fn retargeting_keeps_other_fixtures_and_rejects_a_second_occupied_target() {
        let mut router = DmxRouter::default();
        assert!(router.preset(DmxPreset::FineFaders, 32767, 497));
        let old = router.patches()[0];
        let mut patch = old;
        patch.binding.target = DmxTarget::Crossfader;
        let original = router.export_json();
        assert!(!replace_patch(&mut router, &original, old, patch));
        assert_eq!(router.export_json(), original);
        patch.binding.target = DmxTarget::ClipSpeed;
        assert!(replace_patch(&mut router, &original, old, patch));
        assert_eq!(router.patches()[0], patch);
        assert_eq!(router.patches().len(), 8);
        assert!(router.manual());
    }

    #[test]
    fn review_cannot_arm_a_different_show_or_a_changed_map() {
        let mut router = DmxRouter::default();
        let review = Review {
            change: Change::Arm,
            project: 5,
            original: router.export_json(),
            opened: Instant::now(),
        };
        assert!(!review.current(6, &router));
        assert!(review.current(5, &router));
        assert!(router.preset(DmxPreset::Faders, 0, 1));
        assert!(!review.current(5, &router));
        assert!(router.manual());
    }
}
