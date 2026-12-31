//! A Studio selection follows the visible grid, never the engine's scratch row.
//! Dragging back towards the top-left changes the bounds, not the original anchor.
use super::{Anchor, ClipSlot, DuplicateError, Key, PadClipboard, Snapshot, StudioWorkspace};
use crate::smart_assist::{AssetKind, TrackRole};
use crate::workspace::{DECK_COLUMNS, SHADER_COUNT, STAGE_LAYERS};
use std::sync::Arc;

type Order = [u16; STAGE_LAYERS.len()];

fn row(order: Order, layer: u16) -> Result<usize, DuplicateError> {
    order
        .iter()
        .rev()
        .position(|&candidate| candidate == layer)
        .ok_or(DuplicateError::Stale)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Bounds {
    order: Order,
    left: u16,
    top: usize,
    width: u16,
    height: usize,
}

impl Bounds {
    fn keys(self) -> impl Iterator<Item = Key> {
        (self.top..self.top + self.height).flat_map(move |y| {
            let layer = self.order[self.order.len() - 1 - y];
            (self.left..self.left + self.width).map(move |col| (layer, col))
        })
    }

    fn index(self, (layer, col): Key) -> Option<usize> {
        let x = col.checked_sub(self.left)?;
        let y = row(self.order, layer).ok()?.checked_sub(self.top)?;
        (x < self.width && y < self.height).then(|| y * usize::from(self.width) + usize::from(x))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    epoch: u64,
    generation: u64,
    active: bool,
    role: TrackRole,
    kind: Option<AssetKind>,
}

impl Stamp {
    fn read(ws: &StudioWorkspace, (l, c): Key) -> Result<Self, DuplicateError> {
        use DuplicateError::*;
        let slot = ws.clip_matrix.slot(l, c).ok_or(Stale)?;
        let epoch = slot.transport.media_epoch;
        ws.pad_address(Some((l, c, ws.arena.project_generation, epoch)))?;
        if slot.offline_path.is_some() {
            return Err(Offline);
        }
        if slot.persistent {
            return Err(Occupied);
        }
        if slot.manual_only() {
            return Err(Incompatible);
        }
        let kind = if ws.free_copy_pad(l, c) {
            None
        } else {
            if !slot.has_media {
                return Err(Occupied); // e.g. a pre-armed rack on an otherwise empty slot
            }
            let visual = match (&slot.media_path, slot.shader_kind) {
                (Some(path), None) => !path.trim().is_empty() && slot.effect_clip.is_none(),
                (None, Some(shader)) => shader < SHADER_COUNT,
                _ => false,
            };
            if !visual || !ws.can_trigger_remote_clip(l, c) {
                return Err(Incompatible);
            }
            Some(ws.slot_kind(l, c).ok_or(Incompatible)?)
        };
        Ok(Self {
            epoch,
            generation: slot.transport.generation,
            active: slot.active,
            role: ws.track_role(l).ok_or(Stale)?,
            kind,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    anchor: Key,
    project: u64,
    bounds: Bounds,
    // None is an explicit hole, unlike a selected but currently empty pad.
    // Keep its position so removing an edge never shifts any other clip.
    cells: Arc<[Option<Stamp>]>,
}

impl Selection {
    pub(crate) fn new(ws: &StudioWorkspace, anchor: Key, end: Key) -> Result<Self, DuplicateError> {
        let selection = Self::grid(ws, anchor, end, |_| true)?;
        if selection.count() == 0 {
            return Err(DuplicateError::NoSelection);
        }
        Ok(selection)
    }

    pub(crate) fn cleared_anchor(
        ws: &StudioWorkspace,
        anchor: Key,
    ) -> Result<Self, DuplicateError> {
        Self::grid(ws, anchor, anchor, |_| false)
    }

    fn grid(
        ws: &StudioWorkspace,
        anchor: Key,
        end: Key,
        include: impl Fn(Key) -> bool,
    ) -> Result<Self, DuplicateError> {
        let deck = ws.deck_start()..ws.deck_start() + DECK_COLUMNS;
        if !deck.contains(&anchor.1) || !deck.contains(&end.1) {
            return Err(DuplicateError::Stale);
        }
        let order = ws.layer_order();
        let (a, b) = (row(order, anchor.0)?, row(order, end.0)?);
        let bounds = Bounds {
            order,
            left: anchor.1.min(end.1),
            top: a.min(b),
            width: anchor.1.abs_diff(end.1) + 1,
            height: a.abs_diff(b) + 1,
        };
        let cells: Vec<_> = bounds
            .keys()
            .map(|key| include(key).then(|| Stamp::read(ws, key)).transpose())
            .collect::<Result<_, _>>()?;
        Ok(Self {
            anchor,
            project: ws.arena.project_generation,
            bounds,
            cells: cells.into(),
        })
    }

    /// Inside the frame, change exactly one pad. Outside it, preserve the
    /// original anchor and the gaps that still lie in the extended rectangle.
    pub(crate) fn shift(&mut self, ws: &StudioWorkspace, key: Key) -> Result<(), DuplicateError> {
        if !self.current(ws) {
            return Err(DuplicateError::Stale);
        }
        if let Some(i) = self.bounds.index(key) {
            let next = match self.cells[i] {
                Some(_) => None,
                None => Some(Stamp::read(ws, key)?),
            };
            Arc::make_mut(&mut self.cells)[i] = next;
        } else {
            *self = Self::grid(ws, self.anchor, key, |pad| {
                self.bounds
                    .index(pad)
                    .is_none_or(|i| self.cells[i].is_some())
            })?;
        }
        Ok(())
    }

    pub(crate) fn current(&self, ws: &StudioWorkspace) -> bool {
        self.project == ws.arena.project_generation
            && self.bounds.order == ws.layer_order()
            && (ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&self.anchor.1)
            && self
                .bounds
                .keys()
                .zip(self.cells.iter())
                .all(|(key, stamp)| stamp.is_none_or(|s| Stamp::read(ws, key) == Ok(s)))
    }

    pub(crate) fn contains(&self, layer: u16, col: u16) -> bool {
        self.bounds
            .index((layer, col))
            .is_some_and(|i| self.cells[i].is_some())
    }

    pub(crate) fn selected_count(&self) -> usize {
        self.cells.iter().flatten().count()
    }

    pub(crate) fn count(&self) -> usize {
        self.cells
            .iter()
            .flatten()
            .filter(|s| s.kind.is_some())
            .count()
    }

    pub(crate) fn dimensions(&self) -> (usize, usize) {
        (usize::from(self.bounds.width), self.bounds.height)
    }

    pub(crate) fn anchor(&self) -> Key {
        self.anchor
    }
}

impl Snapshot {
    // The destination is the visible top-left corner regardless of selection direction.
    // Keep even trailing holes inside the deck and never collapse a sparse rectangle.
    pub(super) fn group_targets(
        &self,
        ws: &StudioWorkspace,
        clicked: Option<Anchor>,
    ) -> Result<Vec<Key>, DuplicateError> {
        use DuplicateError::*;
        let bounds = self.bounds.ok_or(EmptyClipboard)?;
        if self.project != ws.arena.project_generation {
            return Err(EmptyClipboard);
        }
        let (l, left) = ws.pad_address(clicked)?;
        let order = ws.layer_order();
        let top = row(order, l)?;
        if top + bounds.height > order.len() || left + bounds.width > ws.deck_start() + DECK_COLUMNS
        {
            return Err(Full);
        }
        let mut keys = Vec::with_capacity(self.pads.len());
        for (kind, src) in &self.pads {
            // Read the original visual offset, then apply it to today's order.
            let y = top + (row(bounds.order, src.layer)? - bounds.top);
            let key = (
                order[order.len() - 1 - y],
                left + (src.column - bounds.left),
            );
            if ws.arena.selected_clip == Some(key) {
                return Err(Busy);
            }
            ws.check_copy_destination(key, *kind, src)?;
            keys.push(key);
        }
        Ok(keys)
    }
}

#[derive(Debug)]
struct Change {
    before: ClipSlot,
    after: ClipSlot,
    role: TrackRole,
}

#[derive(Debug)]
pub(crate) struct PasteUndo {
    project: u64,
    keys: Vec<Key>,
    changes: Vec<Change>,
}

impl PasteUndo {
    pub(crate) fn keys(&self) -> &[Key] {
        &self.keys
    }

    fn validate(&self, ws: &StudioWorkspace) -> Result<(), DuplicateError> {
        use DuplicateError::*;
        for (&key, change) in self.keys.iter().zip(&self.changes) {
            let (l, c) = key;
            ws.pad_address(Some((
                l,
                c,
                self.project,
                change.after.transport.media_epoch,
            )))?;
            if ws.arena.selected_clip == Some(key)
                || ws.clip_matrix.active_slot_per_layer[usize::from(l)] == Some(change.after.id)
            {
                return Err(Busy);
            }
            // Compare all controls, effects, labels and source metadata, not just
            // the path. A seek or a same-path replacement must also revoke undo.
            if ws.track_role(l) != Some(change.role)
                || ws.clip_matrix.slot(l, c) != Some(&change.after)
            {
                return Err(Stale);
            }
        }
        Ok(())
    }

    pub(crate) fn can_undo(&self, ws: &StudioWorkspace) -> bool {
        self.validate(ws).is_ok()
    }

    pub(crate) fn undo(&self, ws: &mut StudioWorkspace) -> Result<(), DuplicateError> {
        self.validate(ws)?;
        for change in &self.changes {
            let slot = &mut ws.clip_matrix.slots[change.after.id as usize];
            // Fresh assignment identity: old empty-pad menu callbacks cannot revive.
            StudioWorkspace::replace_empty_pad(slot, change.before.clone());
        }
        Ok(())
    }
}

impl PadClipboard {
    pub(crate) fn is_group(&self, ws: &StudioWorkspace) -> bool {
        self.0
            .as_ref()
            .is_some_and(|s| s.project == ws.arena.project_generation && s.bounds.is_some())
    }

    pub(crate) fn group_shape(&self, ws: &StudioWorkspace) -> Option<(usize, usize, usize)> {
        let group = self
            .0
            .as_deref()
            .filter(|s| s.project == ws.arena.project_generation)?;
        let bounds = group.bounds?;
        Some((usize::from(bounds.width), bounds.height, group.pads.len()))
    }

    /// Dry run for the UI. Paste always revalidates this same footprint.
    pub(crate) fn preview_selection(
        &self,
        ws: &StudioWorkspace,
        clicked: Option<Anchor>,
    ) -> Result<Vec<Key>, DuplicateError> {
        self.0
            .as_deref()
            .ok_or(DuplicateError::EmptyClipboard)?
            .group_targets(ws, clicked)
    }

    pub(crate) fn copy_selection(
        &mut self,
        ws: &StudioWorkspace,
        selection: &Selection,
    ) -> Result<usize, DuplicateError> {
        if !selection.current(ws) {
            return Err(DuplicateError::Stale);
        }
        let count = selection.count();
        if count == 0 {
            return Err(DuplicateError::NoSelection);
        }
        let mut pads = Vec::with_capacity(count);
        for ((l, c), stamp) in selection.bounds.keys().zip(selection.cells.iter()) {
            if let Some(kind) = stamp.and_then(|s| s.kind) {
                let slot = ws.clip_matrix.slot(l, c).ok_or(DuplicateError::Stale)?;
                let mut copy = ws.snapshot_pad(slot);
                copy.transport.playing = false;
                pads.push((kind, copy));
            }
        }
        self.0 = Some(Box::new(Snapshot {
            project: selection.project,
            bounds: Some(selection.bounds),
            pads,
        }));
        Ok(count)
    }

    pub(crate) fn paste_selection(
        &self,
        ws: &mut StudioWorkspace,
        clicked: Option<Anchor>,
    ) -> Result<PasteUndo, DuplicateError> {
        let group = self.0.as_deref().ok_or(DuplicateError::EmptyClipboard)?;
        let keys = group.group_targets(ws, clicked)?;
        let &(layer, col) = keys.first().ok_or(DuplicateError::NoSelection)?;
        let mut changes = Vec::with_capacity(keys.len());
        for (&(l, c), (_, src)) in keys.iter().zip(&group.pads) {
            let role = ws.track_role(l).ok_or(DuplicateError::Stale)?;
            let dest = ws.clip_matrix.slot(l, c).ok_or(DuplicateError::Stale)?;
            let mut after = dest.clone();
            StudioWorkspace::replace_empty_pad(&mut after, src.clone());
            changes.push(Change {
                before: dest.clone(),
                after,
                role,
            });
        }
        // Nothing fallible below. The transport, launch state, preview, automatic
        // and custom column names all belong to the operator, not this copy.
        for change in &changes {
            ws.clip_matrix.slots[change.after.id as usize] = change.after.clone();
        }
        ws.arena.selected_layer = usize::from(layer);
        ws.arena.edit_pad = Some((layer, col));
        Ok(PasteUndo {
            project: group.project,
            keys,
            changes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{LyricVisual, parse_lrc};
    use crate::workspace::{AudioPad, StudioMode, replacement::BakedTrim};

    fn at(ws: &StudioWorkspace, l: u16, c: u16) -> Anchor {
        (
            l,
            c,
            ws.arena.project_generation,
            ws.clip_matrix.slot(l, c).unwrap().transport.media_epoch,
        )
    }

    fn rectangle(ws: &StudioWorkspace) -> PadClipboard {
        let mut clipboard = PadClipboard::default();
        let selection = Selection::new(ws, (0, 1), (3, 0)).unwrap();
        assert_eq!(clipboard.copy_selection(ws, &selection), Ok(6));
        clipboard
    }

    #[test]
    fn rectangular_paste_and_one_undo_leave_program_preview_and_names_alone() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 1).unwrap();
        ws.select_clip_for_preview(3, 0).unwrap();
        ws.arena.clip_opacity = 0.375;
        ws.arena.column_names[6] = Some("Drop".into());
        ws.arena.custom_column_names[6] = true;
        let names = ws.arena.column_names.clone();
        let preview = ws.clip_transport((3, 0));
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let group = Selection::new(&ws, (0, 1), (3, 0)).unwrap();
        assert_eq!(group.anchor(), (0, 1));
        assert_eq!(group.dimensions(), (2, 3));
        assert!(group.contains(1, 1));
        assert!(!group.contains(2, 1));
        assert!(!group.contains(1, 2));
        let clipboard = rectangle(&ws);
        assert!(ws.select_empty_pad(3, 6));
        let old = at(&ws, 3, 6);
        assert!(clipboard.can_paste_at(&ws, old));
        let undo = clipboard.paste_selection(&mut ws, None).unwrap();
        assert_eq!(
            undo.keys(),
            &[(3, 6), (3, 7), (1, 6), (1, 7), (0, 6), (0, 7)]
        );
        assert_eq!(ws.edit_pad(), Some((3, 6)));
        assert_eq!(ws.clip_transport((3, 6)).unwrap().opacity, 0.375);
        for &(l, c) in undo.keys() {
            let copy = ws.clip_matrix.slot(l, c).unwrap();
            let src = ws.clip_matrix.slot(l, c - 6).unwrap();
            assert_eq!(copy.shader_kind, src.shader_kind);
            assert!(!copy.transport.playing && !copy.active);
        }
        assert_eq!(ws.arena.selected_clip, Some((3, 0)));
        assert_eq!(ws.clip_transport((3, 0)), preview);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.column_names, names);
        ws.advance_playback(0.05);
        assert!(undo.can_undo(&ws));
        undo.undo(&mut ws).unwrap();
        assert!(undo.keys().iter().all(|&(l, c)| ws.vacant_pad(l, c)));
        assert!(!undo.can_undo(&ws) && !clipboard.can_paste_at(&ws, old));
        assert!(clipboard.can_paste_at(&ws, at(&ws, 3, 6)));
        assert_eq!(ws.arena.selected_clip, Some((3, 0)));
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.arena.column_names, names);
    }

    #[test]
    fn clipboard_uses_source_order_for_gaps_and_destination_order_for_writes() {
        use crate::workspace::LayerMove;
        let mut ws = StudioWorkspace::new();
        let mut area = Selection::new(&ws, (0, 0), (1, 1)).unwrap();
        area.shift(&ws, (1, 0)).unwrap();
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &area), Ok(3));
        ws.move_layer(0, LayerMove::Up).unwrap();
        assert!(!area.current(&ws));
        assert_eq!(
            clipboard.copy_selection(&ws, &area),
            Err(DuplicateError::Stale)
        );
        let dest = at(&ws, 0, 6);
        let preview = clipboard.preview_selection(&ws, Some(dest)).unwrap();
        assert_eq!(preview, [(0, 7), (1, 6), (1, 7)]);
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        assert_eq!(undo.keys(), preview.as_slice());
        assert!(ws.vacant_pad(0, 6));
        ws.move_layer(0, LayerMove::Bottom).unwrap();
        undo.undo(&mut ws).unwrap();
        assert!(preview.iter().all(|&(l, c)| ws.vacant_pad(l, c)));
    }

    #[test]
    fn a_manual_gap_preserves_offsets_and_undo_skips_the_playing_destination() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        for col in [10, 11, 12, 16] {
            ws.assign_slot_shader(1, col, 2, "Visual").unwrap();
        }
        ws.trigger_clip_live(1, 16).unwrap();
        let live = ws.clip_matrix.slot(1, 16).unwrap().clone();
        let mut area = Selection::new(&ws, (1, 12), (1, 10)).unwrap();
        let before = area.clone();
        area.shift(&ws, (1, 11)).unwrap();
        assert_eq!((area.selected_count(), area.count()), (2, 2));
        assert_eq!(area.dimensions(), (3, 1));
        assert!(!area.contains(1, 11));
        assert!(before.contains(1, 11));
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &area), Ok(2));
        area.shift(&ws, (1, 11)).unwrap();
        assert_eq!(area, before);
        let dest = at(&ws, 1, 15);
        let planned = clipboard.preview_selection(&ws, Some(dest)).unwrap();
        assert_eq!(planned, [(1, 15), (1, 17)]);
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        assert_eq!(undo.keys(), planned.as_slice());
        assert_eq!(ws.clip_matrix.slot(1, 16), Some(&live));
        undo.undo(&mut ws).unwrap();
        assert_eq!(ws.clip_matrix.slot(1, 16), Some(&live));
        assert!(ws.vacant_pad(1, 15) && ws.vacant_pad(1, 17));
    }

    #[test]
    fn empty_range_never_clears_the_clipboard_and_blanks_have_a_separate_count() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(1, 10, 2, "A").unwrap();
        let mut area = Selection::new(&ws, (1, 10), (1, 11)).unwrap();
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &area), Ok(1));
        area.shift(&ws, (1, 10)).unwrap();
        assert_eq!((area.selected_count(), area.count()), (1, 0));
        area.shift(&ws, (1, 11)).unwrap();
        assert_eq!((area.selected_count(), area.count()), (0, 0));
        assert_eq!(
            clipboard.copy_selection(&ws, &area),
            Err(DuplicateError::NoSelection)
        );
        assert_eq!(clipboard.group_shape(&ws), Some((2, 1, 1)));
        ws.select_deck(0);
        assert!(!area.current(&ws));
    }

    #[test]
    fn failed_restore_or_extension_does_not_change_the_selection() {
        let mut ws = StudioWorkspace::new();
        let mut area = Selection::new(&ws, (1, 0), (0, 1)).unwrap();
        area.shift(&ws, (1, 0)).unwrap();
        let previous = area.clone();
        ws.clip_matrix.slot_mut(1, 0).unwrap().offline_path = Some("missing.mov".into());
        assert!(area.current(&ws));
        assert_eq!(area.shift(&ws, (1, 0)), Err(DuplicateError::Offline));
        assert_eq!(area.shift(&ws, (0, 10)), Err(DuplicateError::Stale));
        assert_eq!(area, previous);
        area.shift(&ws, (0, 2)).unwrap();
        assert!(!area.contains(1, 0));
        assert_eq!(area.selected_count(), 5);
        ws.clip_matrix.slot_mut(1, 1).unwrap().transport.media_epoch += 1;
        assert_eq!(area.shift(&ws, (0, 1)), Err(DuplicateError::Stale));
        assert!(area.contains(0, 1));
    }

    #[test]
    fn transparent_cells_preserve_spacing_and_never_touch_a_live_pad() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(1, 11, 2, "A").unwrap();
        ws.assign_slot_shader(0, 12, 4, "B").unwrap();
        let selection = Selection::new(&ws, (1, 10), (0, 12)).unwrap();
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &selection), Ok(2));
        ws.assign_slot_shader(1, 15, 3, "Program").unwrap();
        ws.trigger_clip_live(1, 15).unwrap();
        let live = ws.clip_matrix.slot(1, 15).unwrap().clone();
        let dest = at(&ws, 3, 15);
        assert_eq!(clipboard.group_shape(&ws), Some((3, 2, 2)));
        let before = ws.clip_matrix.slots.clone();
        let planned = clipboard.preview_selection(&ws, Some(dest)).unwrap();
        assert_eq!(ws.clip_matrix.slots, before);
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        assert_eq!(undo.keys(), planned.as_slice());
        assert!(clipboard.preview_selection(&ws, Some(dest)).is_err());
        assert_eq!(undo.keys(), &[(3, 16), (1, 17)]);
        assert_eq!(ws.edit_pad(), Some((3, 16)));
        assert_eq!(ws.clip_matrix.slot(3, 16).unwrap().label, "A");
        assert_eq!(ws.clip_matrix.slot(1, 17).unwrap().label, "B");
        assert!(ws.vacant_pad(3, 15));
        undo.undo(&mut ws).unwrap();
        assert_eq!(ws.clip_matrix.slot(1, 15), Some(&live));
    }

    #[test]
    fn target_conflicts_in_the_last_cell_reject_every_row() {
        let mut base = StudioWorkspace::new();
        base.eject_all_arena_layers();
        let clipboard = rectangle(&base);
        let dest = at(&base, 3, 6);
        for conflict in 0..10 {
            let mut ws = base.clone();
            let id = ws.clip_matrix.slot(0, 7).unwrap().id;
            let slot = ws.clip_matrix.slot_mut(0, 7).unwrap();
            match conflict {
                0 => slot.offline_path = Some("missing.mov".into()),
                1 => slot.persistent = true,
                2 => slot.clip_effects.push(crate::fx::new_slot(0).unwrap()),
                3 => slot.active = true,
                4 => ws.clip_matrix.active_slot_per_layer[0] = Some(id),
                5 => ws.select_clip_for_preview(0, 7).unwrap(),
                6 => ws.assign_slot_shader(0, 7, 1, "Reserved").unwrap(),
                7 => ws.set_track_role(0, TrackRole::Audio).unwrap(),
                8 => ws.arena.take_target = Some((1, 2)),
                _ => ws.arena.show_midi_map = true,
            }
            let before = ws.clip_matrix.slots.clone();
            let edit = ws.arena.edit_pad;
            assert!(!clipboard.can_paste_at(&ws, dest), "conflict {conflict}");
            assert!(clipboard.paste_selection(&mut ws, Some(dest)).is_err());
            assert_eq!(ws.clip_matrix.slots, before);
            assert_eq!(ws.arena.edit_pad, edit);
        }
    }

    #[test]
    fn changed_attributes_go_seek_role_and_reassignment_each_block_the_whole_undo() {
        let mut base = StudioWorkspace::new();
        base.eject_all_arena_layers();
        let clipboard = rectangle(&base);
        let dest = at(&base, 3, 6);
        let undo = clipboard.paste_selection(&mut base, Some(dest)).unwrap();
        for conflict in 0..12 {
            let mut ws = base.clone();
            let slot = ws.clip_matrix.slot_mut(0, 7).unwrap();
            match conflict {
                0 => slot.label = "Edited".into(),
                1 => slot.transport.opacity = 0.6,
                2 => slot.clip_effects.push(crate::fx::new_slot(0).unwrap()),
                3 => slot.transport.generation += 1,
                4 => slot.transport.media_epoch += 1,
                5 => ws.select_clip_for_preview(0, 7).unwrap(),
                6 => {
                    ws.trigger_clip_live(0, 7).unwrap();
                }
                7 => ws.set_track_role(0, TrackRole::Overlay).unwrap(),
                8 => ws.arena.take_active = true,
                9 => ws.select_deck(1),
                10 => ws.mode = StudioMode::OnAir,
                _ => ws.arena.project_generation += 1,
            }
            let before = ws.clip_matrix.slots.clone();
            assert!(!undo.can_undo(&ws), "conflict {conflict}");
            assert!(undo.undo(&mut ws).is_err());
            assert_eq!(ws.clip_matrix.slots, before);
        }
    }

    #[test]
    fn a_sparse_copy_survives_expansion_and_stays_within_the_last_deck() {
        let mut ws = StudioWorkspace::new();
        let mut area = Selection::new(&ws, (1, 0), (0, 2)).unwrap();
        area.shift(&ws, (1, 1)).unwrap();
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &area), Ok(5));
        for expected in 2..6 {
            assert_eq!(ws.add_deck().unwrap(), expected);
        }
        ws.select_deck(5);
        assert!(!area.current(&ws));
        let last = ws.stage_columns() - 1;
        assert_eq!(last, 59);
        assert!(!clipboard.can_paste_at(&ws, at(&ws, 1, last - 1)));
        let dest = at(&ws, 1, last - 2);
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        assert_eq!(undo.keys(), &[(1, 57), (1, 59), (0, 57), (0, 58), (0, 59)]);
        assert!(ws.vacant_pad(1, 58));
        undo.undo(&mut ws).unwrap();
        assert!(undo.keys().iter().all(|&(l, c)| ws.vacant_pad(l, c)));
    }

    #[test]
    fn clipboard_is_project_local_cross_deck_and_never_truncates_or_pastes_a_prefix() {
        let mut ws = StudioWorkspace::new();
        let selection = Selection::new(&ws, (4, 0), (0, 1)).unwrap();
        let mut clipboard = PadClipboard::default();
        assert_eq!(clipboard.copy_selection(&ws, &selection), Ok(8));
        ws.select_deck(1);
        assert!(!selection.current(&ws));
        assert!(clipboard.is_group(&ws));
        let dest = at(&ws, 4, 10);
        assert!(clipboard.paste(&mut ws, Some(dest)).is_err());
        assert!(!clipboard.can_paste_at(&ws, at(&ws, 4, 19)));
        assert!(!clipboard.can_paste_at(&ws, at(&ws, 3, 10)));
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        assert_eq!(undo.keys().len(), 8);
        assert_eq!(
            ws.clip_matrix.slot(4, 10).unwrap().effect_clip,
            ws.clip_matrix.slot(4, 0).unwrap().effect_clip
        );
        undo.undo(&mut ws).unwrap();
        let mut other = StudioWorkspace::new();
        assert!(!clipboard.available_in(&other));
        assert!(!clipboard.is_group(&other));
        assert_eq!(clipboard.group_shape(&other), None);
        assert!(clipboard.preview_selection(&other, None).is_err());
        assert!(clipboard.paste_selection(&mut other, None).is_err());
        ws.select_deck(0);
        clipboard.copy(&ws, Some(at(&ws, 0, 1))).unwrap();
        assert!(!clipboard.is_group(&ws));
        assert_eq!(clipboard.group_shape(&ws), None);
        let dest = at(&ws, 0, 8);
        assert!(clipboard.paste_selection(&mut ws, Some(dest)).is_err());
        assert_eq!(clipboard.paste(&mut ws, Some(dest)), Ok((0, 8)));
    }

    #[test]
    fn a_stale_selection_never_replaces_the_previous_clipboard() {
        let mut ws = StudioWorkspace::new();
        let selection = Selection::new(&ws, (1, 0), (0, 1)).unwrap();
        let mut clipboard = PadClipboard::default();
        clipboard.copy(&ws, Some(at(&ws, 0, 2))).unwrap();
        ws.clear_slot(0, 1).unwrap();
        ws.assign_slot_shader(0, 1, 7, "Same").unwrap();
        assert!(!selection.current(&ws));
        assert_eq!(
            clipboard.copy_selection(&ws, &selection),
            Err(DuplicateError::Stale)
        );
        assert!(clipboard.available_in(&ws) && !clipboard.is_group(&ws));
        assert!(Selection::new(&ws, (0, 0), (0, 10)).is_err());
        assert!(Selection::new(&ws, (0, 0), (2, 1)).is_err());
        assert_eq!(
            Selection::new(&ws, (0, 6), (1, 7)),
            Err(DuplicateError::NoSelection)
        );
        ws.clip_matrix.slot_mut(0, 1).unwrap().offline_path = Some("missing.mov".into());
        assert_eq!(
            Selection::new(&ws, (1, 0), (0, 1)),
            Err(DuplicateError::Offline)
        );
    }

    #[test]
    fn manual_inputs_lyrics_protected_and_prearmed_blanks_are_not_holes() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(0, 10, 2, "Picture").unwrap();
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        let lines = LyricVisual::new(parse_lrc("[00:01]Hello").unwrap());
        ws.assign_slot_lyrics(1, 10, lines, "Words").unwrap();
        let select = |ws: &StudioWorkspace| Selection::new(ws, (0, 10), (1, 10));
        assert_eq!(select(&ws), Err(DuplicateError::Incompatible));
        ws.clear_slot(1, 10).unwrap();
        ws.set_track_role(1, TrackRole::Audio).unwrap();
        let slot = ws.clip_matrix.slot_mut(1, 10).unwrap();
        slot.has_media = true;
        slot.audio_input = Some(AudioPad::default());
        assert_eq!(select(&ws), Err(DuplicateError::Incompatible));
        ws.clear_slot(1, 10).unwrap();
        ws.clip_matrix.slot_mut(1, 10).unwrap().persistent = true;
        assert_eq!(select(&ws), Err(DuplicateError::Occupied));
        let slot = ws.clip_matrix.slot_mut(1, 10).unwrap();
        slot.persistent = false;
        slot.clip_effects.push(crate::fx::new_slot(0).unwrap());
        assert_eq!(select(&ws), Err(DuplicateError::Occupied));
    }

    #[test]
    fn file_replacement_updates_each_group_member_or_retires_the_entire_copy() {
        let mut ws = StudioWorkspace::new();
        for layer in [0, 1] {
            ws.assign_slot_media(
                layer,
                6,
                "same.mov".into(),
                "A".into(),
                "MOV".into(),
                (16, 16),
            )
            .unwrap();
            assert!(ws.set_clip_trim(0.25, 0.75));
        }
        let selection = Selection::new(&ws, (0, 6), (1, 6)).unwrap();
        let mut clipboard = PadClipboard::default();
        clipboard.copy_selection(&ws, &selection).unwrap();
        let cut = BakedTrim::new(Some(8.), 2., Some(6.));
        clipboard.remap_file(|p| p == "same.mov", cut, 4., "Hap", (128, 128));
        let dest = at(&ws, 1, 8);
        let undo = clipboard.paste_selection(&mut ws, Some(dest)).unwrap();
        for &key in undo.keys() {
            let t = ws.clip_transport(key).unwrap();
            assert_eq!((t.in_norm, t.out_norm, t.duration), (0., 1., 4.));
        }
        ws.select_clip_for_preview(1, 6).unwrap();
        assert!(ws.set_clip_trim(0., 0.1));
        let selection = Selection::new(&ws, (0, 6), (1, 6)).unwrap();
        clipboard.copy_selection(&ws, &selection).unwrap();
        clipboard.remap_file(|p| p == "same.mov", cut, 4., "Hap", (128, 128));
        assert!(!clipboard.available_in(&ws));
    }
}
