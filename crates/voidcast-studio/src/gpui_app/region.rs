//! Explicit grid editing. Picking an anchor, extending a range and staging a
//! destination do not write the edit cursor, Preview, Program or a media file.
use super::*;
use crate::workspace::duplicate::{
    DuplicateError,
    selection::{PasteUndo, Selection},
};
use pad_actions::Origin;
type Pad = (u16, u16);
type Order = [u16; crate::workspace::STAGE_LAYERS.len()];

fn origin(ws: &StudioWorkspace, (l, c): Pad) -> Option<Origin> {
    let slot = ws.clip_matrix.slot(l, c)?;
    Some((
        l,
        c,
        ws.arena.project_generation,
        slot.transport.media_epoch,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Landing {
    at: Origin,
    keys: Vec<Origin>,
    order: Order,
}

impl Landing {
    fn plan(
        ws: &StudioWorkspace,
        clipboard: &placement::PadClipboard,
        at: Origin,
    ) -> Result<Self, DuplicateError> {
        let keys = clipboard
            .preview_selection(ws, Some(at))?
            .into_iter()
            .map(|k| origin(ws, k).ok_or(DuplicateError::Stale))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            at,
            keys,
            order: ws.layer_order(),
        })
    }
    fn current(&self, ws: &StudioWorkspace, clipboard: &placement::PadClipboard) -> bool {
        self.keys.iter().all(|&s| pad_actions::current(ws, s))
            && Self::plan(ws, clipboard, self.at).is_ok_and(|plan| self == &plan)
    }
}

#[derive(Default)]
pub(super) struct Region {
    project: Option<u64>,
    deck: usize,
    order: Order,
    first: Option<Origin>,
    area: Option<Selection>,
    placing: bool,
    landing: Option<Landing>,
    undo: Option<PasteUndo>,
    revision: u64,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Mark {
    Anchor,
    Source,
    Landing,
    Placed,
}

impl Region {
    /// Range and paste deliberately leave the transport target untouched.
    /// Do not let a Space press stop that hidden target, or a digit fire a
    /// live column. Deck keys still choose the paste destination.
    pub(super) fn captures_transport(&self, ws: &StudioWorkspace, key: &str) -> bool {
        (key == "space" || (key.len() == 1 && key.as_bytes()[0].is_ascii_digit()))
            && self.active(ws)
    }

    pub(super) fn active(&self, ws: &StudioWorkspace) -> bool {
        ws.mode == StudioMode::Authoring
            && !ws.arena.show_midi_map
            && self.project == Some(ws.arena.project_generation)
    }
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
    pub(super) fn close(&mut self) {
        if self.project.is_some() {
            *self = Self {
                revision: self.revision.wrapping_add(1),
                ..Self::default()
            };
        }
    }
    fn restart(&mut self, ws: &StudioWorkspace) {
        *self = Self {
            project: Some(ws.arena.project_generation),
            deck: ws.arena.active_deck,
            order: ws.layer_order(),
            revision: self.revision.wrapping_add(1),
            ..Self::default()
        };
    }
    fn same_grid(&self, ws: &StudioWorkspace) -> bool {
        self.deck == ws.arena.active_deck && self.order == ws.layer_order()
    }

    pub(super) fn sync(&mut self, ws: &StudioWorkspace) {
        if !self.active(ws) {
            self.close();
        } else if !self.same_grid(ws) {
            // Corners and unconfirmed targets belong to a visual grid.
            // Saved copies and undo refer to physical pads, not row numbers.
            self.first = None;
            self.area = None;
            self.landing = None;
            self.deck = ws.arena.active_deck;
            self.order = ws.layer_order();
            self.revision = self.revision.wrapping_add(1);
        }
    }
    pub(super) fn mark(&self, ws: &StudioWorkspace, l: u16, c: u16) -> Option<Mark> {
        if !self.active(ws) || !self.same_grid(ws) {
            return None;
        }
        if self.placing {
            if self
                .landing
                .as_ref()
                .is_some_and(|d| d.keys.iter().any(|&(y, x, ..)| (y, x) == (l, c)))
            {
                return Some(Mark::Landing);
            }
            if self
                .undo
                .as_ref()
                .is_some_and(|u| u.keys().contains(&(l, c)))
            {
                return Some(Mark::Placed);
            }
            return None;
        }
        let is_anchor = self.first.is_some_and(|(y, x, ..)| (y, x) == (l, c));
        if let Some(area) = &self.area {
            return area.contains(l, c).then_some(if is_anchor {
                Mark::Anchor
            } else {
                Mark::Source
            });
        }
        is_anchor.then_some(Mark::Anchor)
    }
    fn select(
        &mut self,
        ws: &StudioWorkspace,
        at: Origin,
        extend: bool,
    ) -> Result<(), DuplicateError> {
        self.sync(ws);
        if !pad_actions::current(ws, at) {
            return Err(DuplicateError::Stale);
        }
        if !self.active(ws) {
            self.restart(ws)
        }
        let key = (at.0, at.1);
        self.placing = false;
        self.landing = None;
        self.revision = self.revision.wrapping_add(1);
        if extend {
            if let Some(area) = &mut self.area {
                area.shift(ws, key)?;
                if key == area.anchor() {
                    self.first = Some(at);
                }
                return Ok(());
            }
            if self.first == Some(at) {
                // Keep Range in charge even with nothing selected. A second
                // click must never fall through to Preview or Program.
                self.area = Some(Selection::cleared_anchor(ws, key)?);
                return Ok(());
            }
        }
        let start = if extend {
            self.first
                .or_else(|| ws.pad_address(None).ok().and_then(|k| origin(ws, k)))
        } else if self.area.is_some() {
            None
        } else {
            self.first
        };
        if let Some(begin) = start {
            if !pad_actions::current(ws, begin) {
                self.first = None;
                self.area = None;
                return Err(DuplicateError::Stale);
            }
            self.first = Some(begin);
            self.area = None;
            self.area = Some(Selection::new(ws, (begin.0, begin.1), key)?);
        } else {
            self.first = Some(at);
            self.area = None;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Start,
    Copy,
    Commit,
    Undo,
    Leave,
}

pub(super) fn modified(ev: &gpui::ClickEvent) -> bool {
    let modifier = |m: gpui::Modifiers| m.alt || m.platform || m.control || m.shift;
    modifier(ev.modifiers())
        || matches!(ev,gpui::ClickEvent::Mouse(e) if modifier(e.down.modifiers))
}
fn extend(ev: &gpui::ClickEvent) -> bool {
    ev.modifiers().shift || matches!(ev,gpui::ClickEvent::Mouse(e) if e.down.modifiers.shift)
}

impl VoidCastStudioView {
    pub(super) fn selecting(&self) -> bool {
        self.region.active(&self.workspace)
    }
    fn can_edit_region(&self) -> bool {
        self.context_editable()
            && !self.launch.pending()
            && !self.workspace.arena.take_active
            && self.workspace.arena.audition.draft.is_none()
            && !self.editing_phrases()
            && !self.beginner_practice
    }
    fn region_error(&mut self, err: DuplicateError) {
        use DuplicateError::*;
        self.flash(match err {
            Full => self.tr(crate::msg::region::NOT_ENOUGH_ROOM_TRY_DIFFERENT_TOP),
            NoSelection => self.tr(crate::msg::region::NO_CLIPS_RANGE),
            Occupied => self.tr(crate::msg::region::PAD_FILLED_LOCKED_NOTHING_CHANGED),
            Stale => self.tr(crate::msg::region::PADS_CHANGED_SELECT_RANGE_AGAIN),
            Incompatible | NeedsTrack(_) => self.tr(crate::msg::region::USE_VISUALS_COMPATIBLE_DESTINATION_LAYERS),
            Offline => self.tr(crate::msg::region::RELINK_OFFLINE_CLIPS_SELECT_SMALLER_RANGE),
            _ => self.tr(crate::msg::region::FINISH_AUDITION_DISSOLVE_QUEUED_CHANGE_FIRST),
        });
    }
    pub(super) fn mark_region(
        &mut self,
        at: Origin,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window);
        cx.notify();
        if !self.can_edit_region() {
            self.region_error(DuplicateError::Busy);
            return;
        }
        self.region.sync(&self.workspace);
        let result = if self.region.placing && !extend {
            self.region.landing = None;
            self.region.revision = self.region.revision.wrapping_add(1);
            Landing::plan(&self.workspace, &self.pad_clipboard, at)
                .map(|target| self.region.landing = Some(target))
        } else {
            self.region.select(&self.workspace, at, extend)
        };
        if let Err(e) = result {
            self.region_error(e);
        }
    }
    pub(super) fn region_click(
        &mut self,
        key: Pad,
        e: &gpui::ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.selecting() && !modified(e) {
            return false;
        }
        let shift = extend(e);
        if (e.click_count() == 1 || (shift && self.selecting()))
            && self.workspace.mode == StudioMode::Authoring
            && !self.workspace.arena.show_midi_map
        {
            if let Some(at) = origin(&self.workspace, key) {
                self.mark_region(at, shift, w, cx)
            }
        }
        true
    }
    fn copy_region(&mut self) -> Result<(), DuplicateError> {
        if !self.region.same_grid(&self.workspace) {
            return Err(DuplicateError::Stale);
        }
        let single;
        let selection = if let Some(area) = self.region.area.as_ref() {
            area
        } else {
            let a = self.region.first.ok_or(DuplicateError::NoSelection)?;
            if !pad_actions::current(&self.workspace, a) {
                return Err(DuplicateError::Stale);
            }
            single = Selection::new(&self.workspace, (a.0, a.1), (a.0, a.1))?;
            &single
        };
        self.pad_clipboard
            .copy_selection(&self.workspace, selection)?;
        self.region.placing = true;
        self.region.area = None;
        self.region.first = None;
        self.region.landing = None;
        Ok(())
    }
    pub(super) fn paste_region(&mut self, at: Option<Origin>) -> Result<(), DuplicateError> {
        if !self.can_edit_region() {
            return Err(DuplicateError::Busy);
        }
        let undo = self
            .pad_clipboard
            .paste_selection(&mut self.workspace, at)?;
        for &key in undo.keys() {
            self.gpu.clear_slot_media(key.0, key.1);
            self.gpu.queue_poster(&self.workspace, key);
        }
        self.last_media_error = None;
        self.region.restart(&self.workspace);
        self.region.placing = true;
        self.region.undo = Some(undo);
        Ok(())
    }
    fn commit_region(&mut self) -> Result<(), DuplicateError> {
        let plan = self
            .region
            .landing
            .take()
            .ok_or(DuplicateError::NoSelection)?;
        if !plan.current(&self.workspace, &self.pad_clipboard) {
            return Err(DuplicateError::Stale);
        }
        self.paste_region(Some(plan.at))
    }
    fn undo_region(&mut self) -> Result<(), DuplicateError> {
        let undo = self.region.undo.as_ref().ok_or(DuplicateError::Stale)?;
        undo.undo(&mut self.workspace)?;
        for &(l, c) in undo.keys() {
            self.gpu.clear_slot_media(l, c);
        }
        self.region.landing = None;
        self.region.undo = None;
        self.flash(self.tr(crate::msg::region::PASTE_UNDONE));
        Ok(())
    }
    fn region_action(&mut self, action: Edit, w: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(w);
        cx.notify();
        if action == Edit::Leave {
            self.region.close();
            return;
        }
        if !self.can_edit_region() {
            self.region_error(DuplicateError::Busy);
            return;
        }
        let result = match action {
            Edit::Start => {
                self.region.restart(&self.workspace);
                Ok(())
            }
            Edit::Copy if self.selecting() && !self.region.placing => self.copy_region(),
            Edit::Commit if self.selecting() && self.region.landing.is_some() => {
                self.commit_region()
            }
            Edit::Undo if self.selecting() && self.region.undo.is_some() => self.undo_region(),
            _ => return,
        };
        self.region.revision = self.region.revision.wrapping_add(1);
        if let Err(err) = result {
            self.region_error(err);
        }
    }
    pub(super) fn region_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.selecting() {
            return false;
        }
        match key {
            "c" => self.region_action(Edit::Copy, w, cx),
            "v" => {
                if self.region.landing.is_some() {
                    self.region_action(Edit::Commit, w, cx)
                } else {
                    self.flash(self.tr(crate::msg::region::COPY_RANGE_CHOOSE_DESTINATION_FIRST));
                    cx.notify();
                }
            }
            "z" => self.region_action(Edit::Undo, w, cx),
            "d" | "i" => {
                self.flash(self.tr(crate::msg::region::EXIT_RANGE_ESC_EDIT_ONE_PAD));
                cx.notify();
            }
            _ => return false,
        }
        true
    }
    fn region_control(
        &self,
        button: gpui::Stateful<Div>,
        action: Edit,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let rev = self.region.revision();
        button.stage_control(press::Hit::Region(rev), cx, move |v, e, w, cx| {
            if v.region.revision() == rev && e.click_count() == 1 {
                v.region_action(action, w, cx)
            }
        })
    }

    fn region_button(
        &self,
        action: Edit,
        label: &'static str,
        lit: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = match action {
            Edit::Start => "range-start",
            Edit::Leave => "range-done",
            Edit::Undo => "range-undo",
            Edit::Copy => "range-copy",
            Edit::Commit => "range-commit",
        };
        let button = self
            .keycap(id, label, lit)
            .flex_shrink_0()
            .h(px(21.))
            .px(px(7.))
            .text_size(crate::theme::compact_px(11.));
        self.region_control(button, action, cx)
    }

    pub(super) fn region_entry(&self, width: f32, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let label = self.tr(crate::msg::region::SELECT);
        let (id, action, state, tip) = if self.selecting() {
            (
                "range-exit-top",
                Edit::Leave,
                console::ToolState::Selected,
                format!("{} · Esc", self.tr(crate::msg::region::EXIT_SELECT)),
            )
        } else {
            (
                "range-start",
                Edit::Start,
                console::ToolState::Idle,
                format!(
                    "{label} · {}",
                    self.tr(crate::msg::region::PICK_TWO_CORNERS_SHIFT_CLICK_INSIDE)
                ),
            )
        };
        let button = self.console_tool(id, "icons/select-area.svg", label, tip, width, state);
        self.region_control(button, action, cx)
    }

    pub(super) fn region_footer(&self, decks: Div, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = &self.region;
        let mut text = self
            .tr(crate::msg::region::CLICK_TWO_OPPOSITE_CORNERS)
            .to_owned();
        let mut command = None;
        if s.placing {
            if let Some((width, height, count)) = self.pad_clipboard.group_shape(&self.workspace) {
                let note = if let Some(target) = &s.landing {
                    command = Some((Edit::Commit, self.tr(crate::msg::region::PASTE_HERE)));
                    let n = track_index_for_layer(target.at.0 as usize).unwrap_or_default() + 1;
                    format!(
                        "{}  {} {} · {} {n} / {:02}",
                        self.tr(crate::msg::region::TOP_LEFT),
                        self.tr(crate::msg::shared::DECK),
                        s.deck + 1,
                        self.tr(crate::msg::effects::LAYER),
                        target.at.1 % DECK_COLUMNS + 1
                    )
                } else if s.undo.is_some() {
                    self.tr(crate::msg::region::PASTED_PICK_ANOTHER_LOCATION)
                        .to_owned()
                } else {
                    self.tr(crate::msg::region::CHOOSE_TOP_LEFT_PAD)
                        .to_owned()
                };
                text = format!(
                    "{width} × {height}   ·   {count} {}   ·   {note}",
                    self.tr(crate::msg::region::CLIPS)
                );
            }
        } else if let Some(area) = &s.area {
            let (x, y) = area.dimensions();
            let pads = area.selected_count();
            let clips = area.count();
            text = crate::msg::region::PADS_CLIPS_SHIFT_CLICK_TOGGLE!(self.locale == Locale::EnUs, clips = clips, pads = pads, x = x, y = y);
            if clips > 0 {
                command = Some((Edit::Copy, self.tr(crate::msg::region::COPY_RANGE)));
            }
        } else if s.first.is_some() {
            text = self
                .tr(crate::msg::region::PADS_1_PICK_OPPOSITE_CORNER_SHIFT)
                .to_owned();
            command = Some((Edit::Copy, self.tr(crate::msg::region::COPY_ONE)));
        }
        let undo = s.undo.as_ref().is_some_and(|u| u.can_undo(&self.workspace));
        h_flex()
            .h(px(28.))
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .px(px(6.))
            .items_center()
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .child(decks)
            .child(
                self.heading(self.tr(crate::msg::region::RANGE))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .text_size(crate::theme::compact_px(11.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .text_size(crate::theme::compact_px(12.))
                    .child(text),
            )
            .when(undo, |r| {
                r.child(self.region_button(Edit::Undo, self.tr(crate::msg::region::UNDO_PASTE), false, cx))
            })
            .when(s.first.is_some() || s.placing, |r| {
                r.child(self.region_button(Edit::Start, self.tr(crate::msg::region::RESET), false, cx))
            })
            .when_some(command, |r, (act, label)| {
                r.child(self.region_button(act, label, true, cx))
            })
            .child(self.region_button(Edit::Leave, self.tr(crate::msg::region::DONE_ESC), false, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn select() -> (StudioWorkspace, Region) {
        let mut w = StudioWorkspace::new();
        w.trigger_clip_live(0, 0).unwrap();
        w.select_clip_for_preview(1, 2).unwrap();
        let mut r = Region::default();
        r.select(&w, origin(&w, (0, 0)).unwrap(), false).unwrap();
        r.select(&w, origin(&w, (1, 1)).unwrap(), false).unwrap();
        (w, r)
    }
    #[test]
    fn space_during_range_and_paste_never_pauses_the_playing_pad_behind_it() {
        let mut w = StudioWorkspace::new();
        w.trigger_clip_live(0, 0).unwrap();
        let mut r = Region::default();
        r.select(&w, origin(&w, (1, 1)).unwrap(), false).unwrap();
        let playing = w.arena.clip_playing;
        for placing in [false, true] {
            r.placing = placing;
            for key in ["space", "1", "0"] {
                assert!(r.captures_transport(&w, key));
            }
            for key in ["b", "escape", "[", "]", "f", "q"] {
                assert!(!r.captures_transport(&w, key));
            }
            assert_eq!(w.arena.clip_playing, playing);
        }
        r.close();
        assert!(!r.captures_transport(&w, "space"));
        assert!(w.toggle_transport_from_keyboard());
        assert_ne!(w.arena.clip_playing, playing);
    }

    #[test]
    fn extending_a_range_never_retargets_a_bus_and_changing_pages_drops_the_anchor() {
        let (mut w, mut r) = select();
        assert_eq!(w.running_slot(0).unwrap().column, 0);
        assert_eq!(w.arena.selected_clip, Some((1, 2)));
        assert_eq!(r.area.as_ref().unwrap().dimensions(), (2, 2));
        assert_eq!(r.mark(&w, 0, 0), Some(Mark::Anchor));
        assert_eq!(r.mark(&w, 1, 0), Some(Mark::Source));
        assert_eq!(r.mark(&w, 1, 4), None);
        r.select(&w, origin(&w, (1, 2)).unwrap(), true).unwrap();
        assert_eq!(r.area.as_ref().unwrap().dimensions(), (3, 2));
        w.select_deck(1);
        r.sync(&w);
        assert!(r.first.is_none() && r.area.is_none() && r.active(&w));
        w.mode = StudioMode::OnAir;
        r.sync(&w);
        assert!(!r.active(&w));
    }
    #[test]
    fn reordering_tracks_disarms_a_landing_even_when_its_only_target_is_unchanged() {
        let mut ws = StudioWorkspace::new();
        let mut range = Region::default();
        range
            .select(&ws, origin(&ws, (1, 0)).unwrap(), false)
            .unwrap();
        let area = Selection::new(&ws, (1, 0), (1, 0)).unwrap();
        let mut clips = placement::PadClipboard::default();
        clips.copy_selection(&ws, &area).unwrap();
        let landing = Landing::plan(&ws, &clips, origin(&ws, (1, 7)).unwrap()).unwrap();
        let rev = range.revision();
        ws.move_layer(0, crate::workspace::LayerMove::Top).unwrap();
        assert_eq!(range.mark(&ws, 1, 0), None);
        assert!(!landing.current(&ws, &clips));
        range.landing = Some(landing);
        range.sync(&ws);
        assert!(range.first.is_none() && range.landing.is_none());
        assert!(range.active(&ws));
        assert_ne!(range.revision(), rev);
    }

    #[test]
    fn shift_removes_or_restores_one_pad_even_if_it_is_the_anchor() {
        let (w, mut r) = select();
        let before = w.clip_matrix.slots.clone();
        let anchor = origin(&w, (0, 0)).unwrap();
        let rev = r.revision();
        r.select(&w, anchor, true).unwrap();
        assert_ne!(r.revision(), rev);
        assert_eq!(r.mark(&w, 0, 0), None);
        assert_eq!(r.mark(&w, 0, 1), Some(Mark::Source));
        assert_eq!(r.mark(&w, 1, 0), Some(Mark::Source));
        assert_eq!(r.mark(&w, 1, 1), Some(Mark::Source));
        assert_eq!(r.area.as_ref().unwrap().count(), 3);
        r.select(&w, origin(&w, (1, 2)).unwrap(), true).unwrap();
        assert_eq!(r.area.as_ref().unwrap().dimensions(), (3, 2));
        assert_eq!(r.mark(&w, 0, 0), None);
        r.select(&w, anchor, true).unwrap();
        assert_eq!(r.mark(&w, 0, 0), Some(Mark::Anchor));
        assert_eq!(r.area.as_ref().unwrap().selected_count(), 6);
        assert_eq!(w.arena.selected_clip, Some((1, 2)));
        assert_eq!(w.clip_matrix.slots, before);
    }

    #[test]
    fn deselecting_a_single_corner_keeps_transport_guarded_until_escape() {
        let (w, mut r) = select();
        let single = origin(&w, (0, 1)).unwrap();
        let start = origin(&w, (1, 0)).unwrap();
        r.select(&w, single, false).unwrap();
        assert_eq!(r.mark(&w, 0, 1), Some(Mark::Anchor));
        r.select(&w, single, true).unwrap();
        assert_eq!(r.mark(&w, 0, 1), None);
        assert_eq!(r.area.as_ref().unwrap().selected_count(), 0);
        assert!(r.active(&w) && r.captures_transport(&w, "space"));
        r.select(&w, single, true).unwrap();
        assert_eq!(r.mark(&w, 0, 1), Some(Mark::Anchor));
        r.select(&w, single, true).unwrap();
        r.select(&w, start, false).unwrap();
        assert_eq!(r.mark(&w, 1, 0), Some(Mark::Anchor));
        assert!(r.area.is_none());
        assert_eq!(w.running_slot(0).unwrap().column, 0);
        assert_eq!(w.arena.selected_clip, Some((1, 2)));
        r.close();
        assert!(!r.active(&w));
    }

    #[test]
    fn a_changed_interior_pad_invalidates_the_entire_highlight_even_when_empty_again() {
        let (mut ws, r) = select();
        let mut clips = placement::PadClipboard::default();
        clips.copy_selection(&ws, r.area.as_ref().unwrap()).unwrap();
        let landing = Landing::plan(&ws, &clips, origin(&ws, (1, 7)).unwrap()).unwrap();
        assert!(landing.current(&ws, &clips));
        assert_eq!(landing.keys.len(), 4);
        ws.clip_matrix.slot_mut(0, 8).unwrap().transport.media_epoch += 2;
        assert!(!landing.current(&ws, &clips));
        assert!(ws.clip_matrix.slot(1, 7).is_some_and(|s| !s.has_media));
    }
}
