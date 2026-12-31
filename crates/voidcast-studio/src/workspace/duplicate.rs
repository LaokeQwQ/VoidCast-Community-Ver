//! Project-local clip snapshots. Never copy a decoder, an armed device or Program state.
use super::{ClipSlot, StudioMode, StudioWorkspace, DECK_COLUMNS};
use crate::smart_assist::AssetKind;

pub(crate) mod column;
pub(crate) mod selection;

type Key = (u16, u16);
type Anchor = (u16, u16, u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DuplicateError {
    Locked,
    Busy,
    NoSelection,
    Stale,
    Offline,
    Incompatible,
    NeedsTrack(AssetKind),
    Occupied,
    EmptyClipboard,
    Full,
    LyricsTooLarge,
}

struct Snapshot {
    project: u64,
    bounds: Option<selection::Bounds>,
    pads: Vec<(AssetKind, ClipSlot)>,
}

/// Never published to the OS or serialized into the show. A subsequent edit,
/// replacement or deletion of the source must not change an existing copy.
#[derive(Default)]
pub(crate) struct PadClipboard(Option<Box<Snapshot>>);

impl PadClipboard {
    pub(crate) fn can_paste_at(&self, ws: &StudioWorkspace, anchor: Anchor) -> bool {
        self.0.as_deref().is_some_and(|snapshot| {
            if snapshot.bounds.is_some() {
                return snapshot.group_targets(ws, Some(anchor)).is_ok();
            }
            snapshot.project == ws.arena.project_generation
                && snapshot.pads.first().is_some_and(|(kind, slot)| {
                    ws.pad_address(Some(anchor)).is_ok_and(|key| {
                        ws.check_copy_destination(key, *kind, slot).is_ok()
                    })
                })
        })
    }

    /// A snapshot owns its marks, not a copy of the on-disk file. Keep
    /// those marks in sync even when the original pad has since been removed.
    pub(crate) fn remap_file(
        &mut self,
        is_source: impl Fn(&str) -> bool,
        trim: Option<super::replacement::BakedTrim>,
        duration: f32,
        codec: &str,
        dimensions: (u32, u32),
    ) {
        let Some(snapshot) = self.0.as_deref_mut() else {
            return;
        };
        let intact = snapshot.pads.iter_mut().all(|(_, slot)| {
            if !slot.media_path.as_deref().is_some_and(&is_source) {
                return true;
            }
            if let Some(trim) = trim {
                if !trim.compatible(slot.transport) || trim.remap(&mut slot.transport, duration) {
                    return false;
                }
            }
            slot.media_codec = Some(codec.to_owned());
            slot.media_dims = Some(dimensions);
            true
        });
        // Never substitute the wrong interval or silently paste a partial group.
        if !intact {
            self.0 = None;
        }
    }

    pub(crate) fn available_in(&self, ws: &StudioWorkspace) -> bool {
        self.0
            .as_ref()
            .is_some_and(|s| s.project == ws.arena.project_generation)
    }

    pub(crate) fn copy(
        &mut self,
        ws: &StudioWorkspace,
        clicked: Option<Anchor>,
    ) -> Result<(), DuplicateError> {
        let (src, kind) = ws.duplicate_source(clicked)?;
        self.0 = Some(Box::new(Snapshot {
            project: ws.arena.project_generation,
            bounds: None,
            pads: vec![(kind, ws.snapshot_pad(src))],
        }));
        Ok(())
    }

    pub(crate) fn paste(
        &self,
        ws: &mut StudioWorkspace,
        clicked: Option<Anchor>,
    ) -> Result<Key, DuplicateError> {
        let snapshot = self
            .0
            .as_deref()
            .filter(|s| s.project == ws.arena.project_generation && s.bounds.is_none())
            .ok_or(DuplicateError::EmptyClipboard)?;
        let (kind, slot) = snapshot.pads.first().ok_or(DuplicateError::EmptyClipboard)?;
        let (layer, col) = ws.pad_address(clicked)?;
        ws.check_copy_destination((layer, col), *kind, slot)?;
        ws.install_pad((layer, col), slot.clone())?;
        // As with importing files, leave the current preview and Program alone.
        // The operator can preview the new pad or paste again in another slot.
        ws.arena.selected_layer = usize::from(layer);
        ws.arena.edit_pad = Some((layer, col));
        Ok((layer, col))
    }
}

impl StudioWorkspace {
    /// A menu's actual pad can differ from the selection. Resolve it without
    /// temporarily changing the cursor (or borrowing the last Preview).
    pub(crate) fn pad_address(&self, clicked: Option<Anchor>) -> Result<Key, DuplicateError> {
        use DuplicateError::*;
        if self.mode != StudioMode::Authoring {
            return Err(Locked);
        }
        let a = &self.arena;
        if a.take_active
            || a.take_target.is_some()
            || a.show_midi_map
            || a.midi_learn_armed.is_some()
            || a.audition.draft.is_some()
            || a.audition.next_beat
        {
            return Err(Busy);
        }
        let key = if let Some((layer, col, project, epoch)) = clicked {
            if project != a.project_generation
                || self
                    .clip_matrix
                    .slot(layer, col)
                    .is_none_or(|s| s.transport.media_epoch != epoch)
            {
                return Err(Stale);
            }
            (layer, col)
        } else {
            a.edit_pad
                .or(a.selected_clip)
                .filter(|&(l, _)| a.selected_layer == usize::from(l))
                .ok_or(NoSelection)?
        };
        let start = self.deck_start();
        if key.1 >= self.stage_columns()
            || !(start..start + DECK_COLUMNS).contains(&key.1)
            || self.track_role(key.0).is_none()
            || !self.clip_matrix.valid_track_slot(key.0, key.1)
        {
            return Err(Stale);
        }
        Ok(key)
    }

    fn duplicate_source(
        &self,
        clicked: Option<Anchor>,
    ) -> Result<(&ClipSlot, AssetKind), DuplicateError> {
        use DuplicateError::*;
        let (layer, col) = self.pad_address(clicked)?;
        let src = self.clip_matrix.slot(layer, col).ok_or(NoSelection)?;
        if src.offline_path.is_some() {
            return Err(Offline);
        }
        if !src.has_media {
            return Err(NoSelection);
        }
        let kind = self.slot_kind(layer, col).ok_or(Incompatible)?;
        // Unbound audio pads cannot be triggered. They're still valid editable
        // templates, but mixed audio/video or malformed pads aren't.
        let placeholder = src.audio_input.as_ref().is_some_and(|p| p.source.is_none())
            && src.lyrics.is_none()
            && src.shader_kind.is_none()
            && src.effect_clip.is_none()
            && src.media_path.is_none()
            && self.slot_role_compatible(layer, col);
        if !placeholder && !self.can_trigger_clip(layer, col) {
            return Err(Incompatible);
        }
        Ok((src, kind))
    }

    fn snapshot_pad(&self, source: &ClipSlot) -> ClipSlot {
        let mut copy = source.clone();
        copy.deactivate();
        copy.persistent = false;
        if let Some(lyrics) = &mut copy.lyrics {
            lyrics.follow_playback = false;
        }
        if let Some(input) = &mut copy.audio_input {
            input.source = None;
        }
        // The inspector can hold newer edits than the stored transport.
        copy.transport = self
            .clip_transport((source.layer, source.column))
            .unwrap_or(copy.transport);
        copy.transport.wraps = 0;
        copy
    }

    fn free_copy_pad(&self, layer: u16, col: u16) -> bool {
        let matrix = &self.clip_matrix;
        self.vacant_pad(layer, col)
            && matrix.valid_track_slot(layer, col)
            && matrix.slot(layer, col).is_some_and(|s| {
                // v4 can pre-arm a rack on an otherwise blank pad.
                s.clip_effects.is_empty()
                    && matrix.active_slot_per_layer[usize::from(layer)] != Some(s.id)
            })
    }

    /// Cheap enough for the inspector. Equal distances prefer the right.
    pub(crate) fn duplicate_target(&self) -> Result<Key, DuplicateError> {
        self.nearest_empty(self.duplicate_source(None)?.0)
    }

    /// Resolve without moving Preview or replacing the user's clipboard.
    /// Match the column when possible so a scene remains aligned vertically.
    pub(crate) fn copy_target_in(&self, source: Anchor, layer: u16) -> Option<Anchor> {
        let (src, kind) = self.duplicate_source(Some(source)).ok()?;
        if !kind.fits(self.track_role(layer)?) {
            return None;
        }
        let start = self.deck_start();
        let col = (start..start + DECK_COLUMNS)
            .filter(|&c| self.free_copy_pad(layer, c))
            .min_by_key(|&c| (c.abs_diff(src.column), c < src.column))?;
        self.check_copy_destination((layer, col), kind, src).ok()?;
        Some((
            layer,
            col,
            source.2,
            self.clip_matrix.slot(layer, col)?.transport.media_epoch,
        ))
    }

    pub(crate) fn copy_to_exact(
        &mut self,
        source: Anchor,
        target: Anchor,
    ) -> Result<Key, DuplicateError> {
        let key = self.pad_address(Some(target))?;
        let (src, kind) = self.duplicate_source(Some(source))?;
        self.check_copy_destination(key, kind, src)?;
        let copy = self.snapshot_pad(src);
        self.install_pad(key, copy)?;
        self.arena.selected_layer = usize::from(key.0);
        self.arena.edit_pad = Some(key);
        Ok(key)
    }

    fn nearest_empty(&self, src: &ClipSlot) -> Result<Key, DuplicateError> {
        let start = self.deck_start();
        (start..start + DECK_COLUMNS)
            .filter(|&c| self.free_copy_pad(src.layer, c))
            .min_by_key(|&c| (c.abs_diff(src.column), c < src.column))
            .map(|c| (src.layer, c))
            .ok_or(DuplicateError::Full)
    }

    fn check_copy_destination(
        &self,
        (layer, col): Key,
        kind: AssetKind,
        source: &ClipSlot,
    ) -> Result<(), DuplicateError> {
        use DuplicateError::*;
        if !self.free_copy_pad(layer, col) {
            return Err(Occupied);
        }
        if !self.track_role(layer).is_some_and(|role| kind.fits(role)) {
            return Err(NeedsTrack(kind));
        }
        if source
            .lyrics
            .as_ref()
            .is_some_and(|lyrics| !crate::show_limits::lyric_fits(self, lyrics))
        {
            return Err(LyricsTooLarge);
        }
        Ok(())
    }

    fn replace_empty_pad(dest: &mut ClipSlot, mut copy: ClipSlot) {
        dest.transport.reset();
        copy.transport.generation = dest.transport.generation;
        copy.transport.media_epoch = dest.transport.media_epoch;
        copy.id = dest.id;
        copy.layer = dest.layer;
        copy.column = dest.column;
        *dest = copy;
    }

    fn install_pad(&mut self, (layer, col): Key, copy: ClipSlot) -> Result<(), DuplicateError> {
        let dest = self
            .clip_matrix
            .slot_mut(layer, col)
            .ok_or(DuplicateError::Stale)?;
        Self::replace_empty_pad(dest, copy);
        self.invalidate_column_name(col);
        if self.arena.selected_clip == Some((layer, col)) {
            self.arena.selected_clip = None;
            self.arena.preview_shader = None;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn duplicate_selected(&mut self) -> Result<Key, DuplicateError> {
        self.duplicate_at(None)
    }

    pub(crate) fn duplicate_at(&mut self, clicked: Option<Anchor>) -> Result<Key, DuplicateError> {
        let (source, kind) = self.duplicate_source(clicked)?;
        let key = self.nearest_empty(source)?;
        self.check_copy_destination(key, kind, source)?;
        let copy = self.snapshot_pad(source);
        self.install_pad(key, copy)?;
        // Clone retains the inspector's existing "select new copy" behaviour.
        self.select_clip_for_preview(key.0, key.1)
            .map_err(|_| DuplicateError::NoSelection)?;
        Ok(key)
    }
}

#[cfg(test)]
mod clipboard_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{parse_lrc, LyricVisual};
    use crate::smart_assist::TrackRole;
    use crate::workspace::{AudioPad, ModSource, BEAT_DOT_SHADER};

    #[test]
    fn copying_directly_to_a_layer_preserves_program_and_rejects_reused_targets() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(0, 18, 2, "Pulse").unwrap();
        ws.trigger_clip_live(0, 18).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        let source = (
            0,
            18,
            ws.arena.project_generation,
            ws.clip_matrix.slot(0, 18).unwrap().transport.media_epoch,
        );
        let dest = ws.copy_target_in(source, 1).unwrap();
        assert_eq!(dest.1, 18);
        assert!(ws.copy_target_in(source, 4).is_none());
        ws.arena.take_active = true;
        assert!(ws.copy_to_exact(source, dest).is_err());
        ws.arena.take_active = false;
        assert_eq!(ws.copy_to_exact(source, dest), Ok((1, 18)));
        assert_eq!(ws.edit_pad(), Some((1, 18)));
        assert!(!ws.clip_matrix.slot(1, 18).unwrap().active);
        assert_eq!(ws.arena.selected_clip, preview);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        assert!(ws.copy_to_exact(source, dest).is_err());
        let next = ws.copy_target_in(source, 1).unwrap();
        assert_ne!(dest.1, next.1);
        ws.clip_matrix
            .slot_mut(next.0, next.1)
            .unwrap()
            .transport
            .reset();
        assert_eq!(ws.copy_to_exact(source, next), Err(DuplicateError::Stale));
    }

    #[test]
    fn live_file_keeps_its_clock_and_the_copy_gets_a_fresh_binding() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            0,
            6,
            "loop.mov".into(),
            "Loop".into(),
            "MOV".into(),
            (16, 9),
        )
        .unwrap();
        let mut fx = crate::fx::new_slot(0).unwrap();
        fx.trigger = crate::fx::Trigger::Bass;
        fx.mod_source = ModSource::Fft;
        let src = ws.clip_matrix.slot_mut(0, 6).unwrap();
        src.clip_effects.push(fx);
        src.persistent = true;
        ws.trigger_clip_live(0, 6).unwrap();
        ws.arena.clip_speed = 1.5;
        ws.arena.clip_pos_x = 0.3;
        ws.arena.clip_in_norm = 0.2;
        ws.arena.clip_out_norm = 0.85;
        ws.arena.clip_cues[4] = Some(0.55);
        ws.seek_selected_clip(0.6);
        ws.arena.column_names[7] = Some("Look".into());
        let old = ws.clip_matrix.slot(0, 7).unwrap().clone();
        let live = ws.clip_transport((0, 6)).unwrap();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        let key = ws.duplicate_selected().unwrap();
        assert_eq!(key, (0, 7));
        assert_eq!(ws.arena.selected_clip, Some(key));
        assert_eq!(ws.arena.column_names[7], None);
        assert_eq!(program, ws.clip_matrix.active_slot_per_layer);
        assert_eq!(ws.clip_transport((0, 6)), Some(live));
        let src = ws.clip_matrix.slot(0, 6).unwrap();
        let dst = ws.clip_matrix.slot(0, 7).unwrap();
        assert!(src.active && src.persistent && !dst.active && !dst.persistent);
        assert_eq!(dst.id, old.id);
        assert_eq!(dst.media_path, src.media_path);
        assert_eq!(dst.clip_effects, src.clip_effects);
        let mut t = ws.clip_transport(key).unwrap();
        assert_ne!(t.media_epoch, live.media_epoch);
        assert_ne!(t.media_epoch, old.transport.media_epoch);
        assert_ne!(t.generation, old.transport.generation);
        t.media_epoch = live.media_epoch;
        t.generation = live.generation;
        assert_eq!(t, live);
        ws.clip_matrix.slot_mut(0, 7).unwrap().clip_effects.clear();
        ws.seek_selected_clip(0.35);
        assert_eq!(ws.clip_matrix.slot(0, 6).unwrap().clip_effects.len(), 1);
        assert_eq!(ws.clip_transport((0, 6)), Some(live));
    }

    #[test]
    fn nearest_open_slot_skips_reserved_slots_and_stays_in_deck() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.assign_slot_shader(0, 15, BEAT_DOT_SHADER, "Dot")
            .unwrap();
        ws.set_dot_bounce(0, 15, true).unwrap();
        ws.clip_matrix.slot_mut(0, 16).unwrap().persistent = true;
        ws.clip_matrix.slot_mut(0, 17).unwrap().offline_path = Some("lost".into());
        ws.clip_matrix
            .slot_mut(0, 18)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        assert_eq!(ws.duplicate_selected(), Ok((0, 14)));
        assert!(ws.clip_matrix.slot(0, 14).unwrap().transport.dot_bounce);
        assert_eq!(ws.duplicate_target(), Ok((0, 13)));
        ws.clip_matrix.slot_mut(0, 19).unwrap().persistent = true;
        for c in 10..14 {
            ws.clip_matrix.slot_mut(0, c).unwrap().persistent = true;
        }
        assert_eq!(ws.duplicate_selected(), Err(DuplicateError::Full));
        assert_eq!(ws.arena.selected_clip, Some((0, 14)));
        assert!(!ws.vacant_pad(0, 9));
        assert!(!ws.clip_matrix.slot(0, 9).unwrap().has_media);
    }

    #[test]
    fn live_lyrics_keep_their_line_but_the_copy_starts_hidden() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let mut words = LyricVisual::new(parse_lrc("[00:01]One\n[00:02]Two").unwrap());
        words.style.position = [0.4, 0.7];
        ws.assign_slot_lyrics(3, 6, words.clone(), "Rows").unwrap();
        ws.trigger_clip_live(3, 6).unwrap();
        ws.trigger_clip_live(3, 6).unwrap();
        assert_eq!(ws.duplicate_selected(), Ok((3, 7)));
        let live = ws.running_slot(3).unwrap();
        assert_eq!(live.column, 6);
        assert_eq!(live.lyrics.as_ref().unwrap().visible_line, Some(1));
        assert_eq!(
            ws.clip_matrix.slot(3, 7).unwrap().lyrics.as_ref(),
            Some(&words)
        );
    }

    #[test]
    fn a_filed_pad_wins_over_preview_and_a_blank_cursor_never_copies_it() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(4, 1).unwrap();
        assert!(ws.select_empty_pad(4, 6));
        assert_eq!(ws.duplicate_selected(), Err(DuplicateError::NoSelection));
        ws.place_effect_pad(4, 6, crate::workspace::EffectClipKind::BloomSurge)
            .unwrap();
        assert_eq!(ws.duplicate_selected(), Ok((4, 7)));
        assert_eq!(
            ws.clip_matrix.slot(4, 7).unwrap().effect_clip,
            ws.clip_matrix.slot(4, 6).unwrap().effect_clip
        );
        assert_eq!(ws.arena.edit_pad, None);
        assert!(ws.running_slot(4).is_none());
    }

    #[test]
    fn lyric_budget_rejection_does_not_consume_the_free_pad() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let data = format!("[00:01]{}\n", "x".repeat(512)).repeat(512);
        let lines = LyricVisual::new(parse_lrc(&data).unwrap());
        for col in 5..8 {
            ws.assign_slot_lyrics(3, col, lines.clone(), "Rows")
                .unwrap();
        }
        assert_eq!(ws.duplicate_target(), Ok((3, 8)));
        assert_eq!(ws.duplicate_selected(), Err(DuplicateError::LyricsTooLarge));
        let mut board = PadClipboard::default();
        board.copy(&ws, None).unwrap();
        let dest = ws.clip_matrix.slot(3, 8).unwrap();
        let anchor = Some((
            3,
            8,
            ws.arena.project_generation,
            dest.transport.media_epoch,
        ));
        assert_eq!(
            board.paste(&mut ws, anchor),
            Err(DuplicateError::LyricsTooLarge)
        );
        assert!(ws.vacant_pad(3, 8));
        assert_eq!(ws.arena.selected_clip, Some((3, 7)));
    }

    #[test]
    fn locked_pending_offline_and_parked_are_no_ops_but_unbound_audio_is_editable() {
        use DuplicateError::*;
        let mut ws = StudioWorkspace::new();
        ws.mode = StudioMode::OnAir;
        assert_eq!(ws.duplicate_selected(), Err(Locked));
        ws.mode = StudioMode::Authoring;
        ws.start_take_transition();
        assert_eq!(ws.duplicate_selected(), Err(Busy));
        assert!(ws.arena.take_active);
        ws.cancel_take();
        ws.arena.show_midi_map = true;
        assert_eq!(ws.duplicate_selected(), Err(Busy));
        ws.arena.show_midi_map = false;
        assert!(ws.audition_rack(Vec::new()));
        assert_eq!(ws.duplicate_selected(), Err(Busy));
        ws.cancel_rack();
        ws.set_track_role(0, TrackRole::Audio).unwrap();
        assert_eq!(ws.duplicate_selected(), Err(Incompatible));
        ws.select_clip_for_preview(0, 7).unwrap();
        ws.clip_matrix.slot_mut(0, 7).unwrap().offline_path = Some("missing.mov".into());
        assert_eq!(ws.duplicate_selected(), Err(Offline));
        ws.select_clip_for_preview(0, 8).unwrap();
        let pad = ws.clip_matrix.slot_mut(0, 8).unwrap();
        pad.has_media = true;
        pad.audio_input = Some(AudioPad::default());
        let before = pad.clone();
        assert_eq!(ws.duplicate_selected(), Ok((0, 9)));
        assert_eq!(ws.clip_matrix.slot(0, 8), Some(&before));
        assert_eq!(
            ws.clip_matrix.slot(0, 9).unwrap().audio_input,
            Some(AudioPad::default())
        );
    }
}
