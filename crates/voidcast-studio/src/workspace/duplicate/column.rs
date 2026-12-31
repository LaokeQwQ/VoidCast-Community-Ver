//! Column commands are authoring-only. Never route through scene launch or the pad clipboard.
use super::{AssetKind, ClipSlot, DuplicateError, Key, StudioWorkspace, DECK_COLUMNS};
use crate::smart_assist::TrackRole;
use crate::workspace::{SHADER_COUNT, STAGE_LAYERS};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct PadStamp {
    role: TrackRole,
    epoch: u64,
    generation: u64,
    active: bool,
    persistent: bool,
    kind: Option<AssetKind>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) struct Column {
    pub(crate) col: u16,
    project: u64,
    named: bool,
    rows: [PadStamp; STAGE_LAYERS.len()],
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    Changed,
    Invalid,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum ColumnIssue {
    Empty,
    Manual,
    Protected,
    Offline,
    Invalid,
    Full,
    Changed,
}

fn valid_visual(slot: &ClipSlot) -> bool {
    match (&slot.media_path, slot.shader_kind) {
        (Some(path), None) => !path.trim().is_empty() && slot.effect_clip.is_none(),
        (None, Some(shader)) => shader < SHADER_COUNT,
        _ => false,
    }
}

impl StudioWorkspace {
    pub(crate) fn column_at(&self, col: u16) -> Result<Column, DuplicateError> {
        let stamps = STAGE_LAYERS.map(|layer| -> Result<_, DuplicateError> {
            let s = self
                .clip_matrix
                .slot(layer, col)
                .ok_or(DuplicateError::Stale)?;
            let epoch = s.transport.media_epoch;
            self.pad_address(Some((layer, col, self.arena.project_generation, epoch)))?;
            Ok(PadStamp {
                role: self.track_role(layer).ok_or(DuplicateError::Stale)?,
                epoch,
                generation: s.transport.generation,
                active: s.active,
                persistent: s.persistent,
                kind: self.slot_kind(layer, col),
            })
        });
        let [a, b, c, d] = stamps;
        let rows = [a?, b?, c?, d?];
        Ok(Column {
            col,
            project: self.arena.project_generation,
            named: self.arena.custom_column_names[usize::from(col)],
            rows,
        })
    }

    /// None is an explicit clear. Never treat a blank or malformed edit as a clear.
    pub(crate) fn name_column(
        &mut self,
        source: Column,
        before: Option<&str>,
        value: Option<&str>,
    ) -> Result<(), NameError> {
        let index = usize::from(source.col);
        if self.column_at(source.col) != Ok(source)
            || self.arena.column_names[index].as_deref() != before
        {
            return Err(NameError::Changed);
        }
        let name = if let Some(text) = value {
            if text.chars().any(char::is_control)
                || !crate::workspace::valid_column_name(text.trim())
            {
                return Err(NameError::Invalid);
            }
            Some(text.trim().to_owned())
        } else {
            None
        };
        self.arena.custom_column_names[index] = name.is_some();
        self.arena.column_names[index] = name;
        Ok(())
    }

    pub(crate) fn column_picture(&self, layer: u16, col: u16) -> bool {
        self.can_trigger_remote_clip(layer, col)
            && self
                .clip_matrix
                .slot(layer, col)
                .is_some_and(|s| s.effect_clip.is_none() && valid_visual(s))
    }

    fn column_empty(&self, col: u16) -> bool {
        self.arena.column_names[usize::from(col)].is_none()
            && !self.arena.selected_clip.is_some_and(|(_, c)| c == col)
            && STAGE_LAYERS
                .into_iter()
                .all(|layer| self.free_copy_pad(layer, col))
    }

    fn column_sources(&self, source: Column) -> Result<Vec<(&ClipSlot, AssetKind)>, ColumnIssue> {
        use ColumnIssue::*;
        if self.column_at(source.col) != Ok(source) {
            return Err(Changed);
        }
        let mut pads = Vec::with_capacity(STAGE_LAYERS.len());
        for (layer, row) in STAGE_LAYERS.into_iter().zip(source.rows) {
            let s = self.clip_matrix.slot(layer, source.col).ok_or(Changed)?;
            if s.persistent {
                return Err(Protected);
            }
            if s.offline_path.is_some() {
                return Err(Offline);
            }
            // Don't silently strip a device binding, skip a lyric or lose a pre-armed rack.
            if s.manual_only() {
                return Err(Manual);
            }
            if self.free_copy_pad(layer, source.col) {
                continue;
            }
            if !s.has_media {
                return Err(Protected);
            }
            if !valid_visual(s) {
                return Err(Invalid);
            }
            pads.push(
                self.duplicate_source(Some((layer, source.col, source.project, row.epoch)))
                    .map_err(|_| Invalid)?,
            );
        }
        if pads.is_empty() {
            return Err(Empty);
        }
        Ok(pads)
    }

    pub(crate) fn column_copy_target(&self, source: Column) -> Result<Column, ColumnIssue> {
        self.column_sources(source)?;
        let start = self.deck_start();
        let col = (start..start + DECK_COLUMNS)
            .filter(|&c| c != source.col && self.column_empty(c))
            .min_by_key(|&c| (c.abs_diff(source.col), c < source.col))
            .ok_or(ColumnIssue::Full)?;
        self.column_at(col).map_err(|_| ColumnIssue::Changed)
    }

    pub(crate) fn copy_column_exact(
        &mut self,
        source: Column,
        target: Column,
    ) -> Result<Vec<Key>, ColumnIssue> {
        // Recheck the exact destination shown, including rows blank in the source.
        if source.col == target.col
            || self.column_at(target.col) != Ok(target)
            || !self.column_empty(target.col)
        {
            return Err(ColumnIssue::Changed);
        }
        let mut staged = Vec::new();
        let mut keys = Vec::new();
        for (src, kind) in self.column_sources(source)? {
            let key = (src.layer, target.col);
            self.check_copy_destination(key, kind, src)
                .map_err(|_| ColumnIssue::Changed)?;
            let dest = self
                .clip_matrix
                .slot(key.0, key.1)
                .ok_or(ColumnIssue::Changed)?;
            let mut copy = self.snapshot_pad(src);
            copy.transport.playing = false;
            staged.push((dest.id as usize, copy));
            keys.push(key);
        }
        // valid_track_slot checked every flat id. No fallible operation or callback
        // between the first and last assignment; Preview and Program stay put.
        for (id, copy) in staged {
            Self::replace_empty_pad(&mut self.clip_matrix.slots[id], copy);
        }
        self.invalidate_column_name(target.col);
        Ok(keys)
    }
}

#[cfg(test)]
mod tests;
