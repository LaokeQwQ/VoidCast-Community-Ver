//! Local performance pads share the grid and tally, not the file transport.
//! A show can remember an input pad but never grants access to a local device.

#[cfg(test)]
use super::STAGE_COLUMNS;
use super::{ClipSlot, StudioError, StudioMode, StudioWorkspace, STAGE_LAYERS};
use crate::{lyrics::LyricVisual, preferences::AudioInputSource, smart_assist::AssetKind};

/// Musical controls travel with the show. Device identity and permission do not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeatBand {
    #[default]
    Auto,
    Kick,
    Bass,
    Vocal,
    Snare,
    Hats,
    // Kept as separate options so loading a show never retunes a legacy filter.
    Low,
    Mid,
    High,
    Custom,
    // Keep the old per-instrument variants above for saved shows. Drum
    // follows the complete kit; Inst follows melodic accompaniment.
    Drum,
    Inst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeatResponse {
    pub band: BeatBand,
    pub low_hz: u16,
    pub high_hz: u16,
    pub sensitivity: u16,
    // Old shows explicitly calibrated gain before the automatic controls existed.
    #[serde(default)]
    pub auto_sensitivity: bool,
    #[serde(default = "automatic_gate")]
    pub auto_threshold: bool,
    #[serde(default = "default_gate")]
    pub threshold: u16,
}

const fn automatic_gate() -> bool { true }
const fn default_gate() -> u16 { 30 }

impl Default for BeatResponse {
    fn default() -> Self {
        Self {
            band: BeatBand::Auto, low_hz: 45, high_hz: 140, sensitivity: 100,
            auto_sensitivity: true, auto_threshold: true, threshold: default_gate(),
        }
    }
}

impl BeatResponse {
    pub fn valid(self) -> bool {
        self.low_hz >= 20 && self.high_hz <= 16_000
            && self.high_hz.saturating_sub(self.low_hz) >= 20
            && self.sensitivity <= 200 && self.threshold <= 100
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioReactionMode {
    Zoom,
    Glow,
    Both,
}

/// An improvised visual accent on one picture layer. It never writes into
/// the authored transform or the persisted automation rack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioReaction {
    /// Sparse engine index from STAGE_LAYERS, not a display row number.
    pub layer: u16,
    pub mode: AudioReactionMode,
    /// Normalized intensity, 0..=1.
    pub amount: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioPad {
    /// None until the operator explicitly rebinds a pad from a saved show.
    pub source: Option<AudioInputSource>,
}

#[derive(Clone, Copy)]
pub(super) enum SceneLane {
    Preserve,
    Eject,
    Launch(u32),
}

/// Private to a single UI event. Never persist or cache renderer feedback.
/// Match failed/pending files to the *current* generation only: a later
/// command in the same UI tick may already have restarted a decoder.
#[derive(Clone, Copy, Default)]
pub(crate) struct PictureSignals {
    pub(super) capture: Option<(u16, bool)>,
    pub(super) pending: [Option<(u16, u64)>; STAGE_LAYERS.len()],
}

impl PictureSignals {
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn observe(ws: &StudioWorkspace, live: Option<u16>, ready: [bool; 4]) -> Self {
        let capture = live.and_then(|l| super::track_index_for_layer(usize::from(l)).map(|i| (l, ready[i])));
        let pending = std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            if ready[i] || live == Some(layer) { return None; }
            let s = ws.running_slot(layer)?;
            s.media_path.as_ref().map(|_| (s.column, s.transport.generation))
        });
        Self { capture, pending }
    }

    pub(crate) fn route(self, ws: &StudioWorkspace) -> PictureRoute {
        let mut route = ws.picture_route();
        route.capture = self.capture;
        if self.pending == [None; STAGE_LAYERS.len()] { return route; }
        let mut uploaded = route;
        for (i, missing) in self.pending.into_iter().enumerate() {
            if let Some(key) = missing {
                if ws.running_slot(STAGE_LAYERS[i]).is_some_and(|s| (s.column, s.transport.generation) == key) {
                    uploaded.columns[i] = None;
                }
            }
        }
        // When every file is warming or failed, Program may still hold a
        // frame. Keep the logical guard in that case, as for explicit stops.
        if (0..STAGE_LAYERS.len()).any(|i| uploaded.visible(ws, i)) { uploaded } else { route }
    }
}

/// Four physical stage rows in UI order (model layers 0, 1, 3, 4). Small
/// enough to rehearse a whole OSC group without copying media or transports.
#[derive(Clone, Copy)]
pub(crate) struct PictureRoute {
    capture: Option<(u16, bool)>,
    pub(crate) columns: [Option<u16>; STAGE_LAYERS.len()],
    pub(crate) opacity: [f32; STAGE_LAYERS.len()],
    // A capture uses the strip fader but never a held pad opacity.
    pad_gain: [f32; STAGE_LAYERS.len()],
    pub(crate) master: f32,
    pub(crate) crossfader: f32,
}

impl PictureRoute {
    pub(crate) fn project_pad(&mut self, index: usize, col: Option<u16>, gain: f32) {
        self.columns[index] = col;
        self.pad_gain[index] = gain;
    }

    pub(crate) fn project_fader(&mut self, index: usize, value: f32) {
        self.opacity[index] = value.clamp(0., 1.);
        self.pad_gain[index] = 1.;
    }

    // A capture owns its row even on upload failure. Never reveal a pad
    // behind it. A caption, FX or audio pad is not a backing picture.
    pub(super) fn visible(&self, ws: &StudioWorkspace, index: usize) -> bool {
        if let Some((_, ready)) = self.capture.filter(|&(l, _)| l == STAGE_LAYERS[index]) {
            return ready && self.visible_if(ws, index, None, true);
        }
        self.visible_if(ws, index, None, false)
    }

    pub(crate) fn visible_if(
        &self, ws: &StudioWorkspace, index: usize, solo_toggle: Option<u16>, live: bool,
    ) -> bool {
        use super::CrossfaderBus;
        let layer = STAGE_LAYERS[index];
        let strip = &ws.arena.layer_strips[usize::from(layer)];
        if strip.bypassed
            || !ws.solo_allows_after(layer, solo_toggle)
            || self.opacity[index] <= 0.
            || (strip.bus == CrossfaderBus::A && self.crossfader >= 1.)
            || (strip.bus == CrossfaderBus::B && self.crossfader <= 0.)
        {
            return false;
        }
        if live {
            return true;
        }
        let Some(col) = self.columns[index] else {
            return false;
        };
        self.pad_gain[index] > 0.
            && ws
                .clip_matrix
                .slot(layer, col)
                .is_some_and(|s| s.has_media && s.offline_path.is_none())
            && ws.picture_pad(layer, col)
            && ws.slot_role_compatible(layer, col)
            && ws.clip_transport((layer, col)).is_some_and(|t| t.opacity > 0.)
    }

    pub(crate) fn loses_picture(&self, ws: &StudioWorkspace, after: &Self) -> bool {
        let visible = |route: &Self| (0..STAGE_LAYERS.len()).any(|i| route.visible(ws, i));
        !ws.arena.blackout
            && !ws.arena.show_test_card
            && self.master > 0.
            && after.master > 0.
            && ((visible(self) && !visible(after)) || self.loses_capture_fallback(ws, after))
    }

    // Disconnecting a temporary input exposes the pad behind it. If this GO
    // replaces or ejects that backing picture, rehearse the final mix without
    // the input, too. An independent input may still carry a different fade.
    fn loses_capture_fallback(&self, ws: &StudioWorkspace, after: &Self) -> bool {
        let Some((layer, _)) = self.capture else { return false };
        let Some(i) = super::track_index_for_layer(usize::from(layer)) else { return false };
        self.columns[i] != after.columns[i]
            && self.visible_if(ws, i, None, false)
            && !(0..STAGE_LAYERS.len()).any(|j| after.visible_if(ws, j, None, false))
    }

    /// A packet can restore the picture in a later command. Still reject
    /// structurally invalid scenes even if a later pad would cover them.
    pub(crate) fn project_column(&mut self, ws: &StudioWorkspace, col: u16) -> bool {
        ws.project_scene(col, self).is_some()
    }
}

impl ClipSlot {
    pub fn manual_only(&self) -> bool {
        self.lyrics.is_some() || self.audio_input.is_some()
    }

    pub(super) fn deactivate(&mut self) {
        self.active = false;
        if let Some(visual) = &mut self.lyrics {
            visual.hide();
            visual.selected_line = 0;
        }
    }
}

impl StudioWorkspace {
    /// Authoring only. Selecting a row in the editor does not put it on Program.
    pub fn assign_slot_lyrics(
        &mut self,
        layer: u16,
        column: u16,
        mut visual: LyricVisual,
        label: &str,
    ) -> Result<(), StudioError> {
        self.require_authoring("assign_slot_lyrics")?;
        let label = label.trim();
        visual.follow_playback = false;
        visual.hide();
        if !visual.valid_for_columns(self.stage_columns())
            || label.is_empty()
            || label.chars().count() > 320
            || label.chars().any(char::is_control)
        {
            return Err(StudioError::OutOfBounds("lyrics"));
        }
        if visual.selected_line >= visual.document.lines.len() {
            visual.selected_line = 0;
        }
        let slot = self.prepare_manual_pad(layer, column, AssetKind::Lyrics)?;
        slot.lyrics = Some(visual);
        slot.label = label.to_owned();
        self.select_clip_for_preview(layer, column)
    }

    /// A deliberate Hide is a pause, unlike X, a competing pad, or reaching
    /// the last line. A queued release may not dismiss a newer lyric.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn hide_lyric_pad(
        &mut self,
        layer: u16,
        column: u16,
        epoch: u64,
        line: usize,
    ) -> bool {
        if !self.running_slot(layer).is_some_and(|slot| {
            slot.column == column
                && slot.transport.media_epoch == epoch
                && slot.lyrics.as_ref().is_some_and(|visual| {
                    visual.visible_line == Some(line) && line < visual.document.lines.len()
                })
        }) {
            return false;
        }
        self.eject_arena_layer(layer);
        if let Some(visual) = self
            .clip_matrix
            .slot_mut(layer, column)
            .and_then(|s| s.lyrics.as_mut())
        {
            visual.selected_line = line;
        }
        true
    }

    /// Binding never activates the source, even for a continuous input.
    pub fn assign_slot_audio(
        &mut self,
        layer: u16,
        column: u16,
        source: AudioInputSource,
    ) -> Result<(), StudioError> {
        self.require_authoring("assign_slot_audio")?;
        if !source.valid() {
            return Err(StudioError::OutOfBounds("audio_input"));
        }
        let slot = self.prepare_manual_pad(layer, column, AssetKind::Audio)?;
        slot.audio_input = Some(AudioPad {
            source: Some(source),
        });
        slot.label = "Audio input".into();
        self.select_clip_for_preview(layer, column)
    }

    /// Synchronize inactive local bindings only after the shelf edit succeeds.
    /// Pinning protects a pad's placement, not a snapshot of a removed device.
    pub fn update_audio_source(&mut self, source: &AudioInputSource) {
        if source.valid() {
            self.edit_audio_bindings(source, Some(source));
        }
    }

    /// Keep placement, pin and label. A subsequent add of the same endpoint
    /// must not silently bind this placeholder again.
    pub fn unbind_audio_source(&mut self, source: &AudioInputSource) {
        self.edit_audio_bindings(source, None);
    }

    fn edit_audio_bindings(
        &mut self,
        source: &AudioInputSource,
        replacement: Option<&AudioInputSource>,
    ) {
        if self.mode != StudioMode::Authoring {
            return;
        }
        for slot in &mut self.clip_matrix.slots {
            if slot.active
                || self
                    .clip_matrix
                    .active_slot_per_layer
                    .get(usize::from(slot.layer))
                    == Some(&Some(slot.id))
            {
                continue;
            }
            let Some(pad) = &mut slot.audio_input else {
                continue;
            };
            if pad
                .source
                .as_ref()
                .is_some_and(|bound| bound.same_endpoint(source))
            {
                pad.source = replacement.cloned();
            }
        }
    }

    fn prepare_manual_pad(
        &mut self,
        layer: u16,
        column: u16,
        kind: AssetKind,
    ) -> Result<&mut ClipSlot, StudioError> {
        if !STAGE_LAYERS.contains(&layer)
            || column >= self.stage_columns()
            || !self.clip_matrix.valid_track_slot(layer, column)
        {
            return Err(StudioError::OutOfBounds("stage_clip"));
        }
        if !self.track_role(layer).is_some_and(|role| kind.fits(role)) {
            return Err(StudioError::OutOfBounds("track_role_incompatible"));
        }
        let slot = self
            .clip_matrix
            .slot(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        // A missing file is not blank. Retain it for relinking, and never
        // overwrite a pinned/playing pad or a pending preview transition.
        if self.arena.take_active
            || slot.active
            || self.clip_matrix.active_slot_per_layer[usize::from(layer)] == Some(slot.id)
            || slot.persistent
            || slot.offline_path.is_some()
            || (slot.has_media && self.slot_kind(layer, column) != Some(kind))
        {
            return Err(StudioError::OutOfBounds("protected_pad"));
        }
        self.invalidate_column_name(column);
        if self.arena.selected_clip == Some((layer, column)) {
            self.arena.selected_clip = None;
        }
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        slot.prepare_replacement();
        slot.shader_kind = None;
        slot.media_path = None;
        slot.media_codec = None;
        slot.media_dims = None;
        slot.transport.playing = false;
        Ok(slot)
    }

    /// Same gate for a local pointer, keyboard and mapped controller.
    pub fn can_trigger_clip(&self, layer: u16, column: u16) -> bool {
        self.check_clip_trigger(layer, column).is_ok()
    }

    /// OSC and TAKE can launch pictures and FX, never step lyrics or open a device.
    pub fn can_trigger_remote_clip(&self, layer: u16, column: u16) -> bool {
        self.check_clip_trigger(layer, column)
            .is_ok_and(|slot| !slot.manual_only())
    }

    pub(super) fn check_clip_trigger(
        &self,
        layer: u16,
        column: u16,
    ) -> Result<&ClipSlot, StudioError> {
        let invalid = StudioError::OutOfBounds("stage_clip");
        if !STAGE_LAYERS.contains(&layer)
            || column >= self.stage_columns()
            || !self.clip_matrix.valid_track_slot(layer, column)
        {
            return Err(invalid);
        }
        let Some(slot) = self.clip_matrix.slot(layer, column) else {
            return Err(invalid);
        };
        // The full document was validated on assignment/import. Don't scan
        // thousands of lines each frame to enable a pad or show its tally.
        if !slot.has_media
            || slot.offline_path.is_some()
            || slot
                .lyrics
                .as_ref()
                .is_some_and(|v| v.document.lines.is_empty())
            || slot
                .audio_input
                .as_ref()
                .is_some_and(|p| !p.source.as_ref().is_some_and(AudioInputSource::valid))
            || (slot.manual_only()
                && (slot.media_path.is_some()
                    || slot.effect_clip.is_some()
                    || slot.shader_kind.is_some()
                    || (slot.lyrics.is_some() && slot.audio_input.is_some())))
        {
            return Err(invalid);
        }
        if !self.slot_role_compatible(layer, column) {
            return Err(StudioError::OutOfBounds("track_role_incompatible"));
        }
        Ok(slot)
    }

    pub(super) fn manual_selected(&self) -> bool {
        self.arena
            .selected_clip
            .and_then(|(l, c)| self.clip_matrix.slot(l, c))
            .is_some_and(ClipSlot::manual_only)
    }

    pub(crate) fn running_slot(&self, layer: u16) -> Option<&ClipSlot> {
        let id = (*self
            .clip_matrix
            .active_slot_per_layer
            .get(usize::from(layer))?)?;
        let slot = self.clip_matrix.slots.get(id as usize)?;
        // A stale coordinate must not be validated against another pad in the
        // same row. In particular we must never return the wrong local device.
        let columns = self.clip_matrix.columns;
        (slot.active
            && slot.id == id
            && slot.layer == layer
            && slot.column < columns
            && id == u32::from(layer) * u32::from(columns) + u32::from(slot.column))
        .then_some(slot)
    }

    /// Logical activation only. Bypass and stream lifecycle belong to the audio host.
    pub fn active_audio_input(&self) -> Option<(u16, u16, &AudioInputSource)> {
        STAGE_LAYERS.into_iter().find_map(|layer| {
            let slot = self.running_slot(layer)?;
            let source = slot.audio_input.as_ref()?.source.as_ref()?;
            self.can_trigger_clip(layer, slot.column)
                .then_some((layer, slot.column, source))
        })
    }

    /// A bypassed lane keeps its logical selection so the operator can
    /// deselect it. Only a routed pad may drive live modulation or request PCM.
    pub fn routed_audio_input(&self) -> Option<(u16, u16, &AudioInputSource)> {
        self.active_audio_input()
            .filter(|(layer, _, _)| !self.arena.layer_strips[usize::from(*layer)].bypassed)
    }

    pub(super) fn trigger_manual_pad(
        &mut self,
        layer: u16,
        column: u16,
    ) -> Result<u32, StudioError> {
        let slot = self
            .clip_matrix
            .slot_mut(layer, column)
            .ok_or(StudioError::OutOfBounds("clip_slot"))?;
        let id = slot.id;
        let audio = slot.audio_input.is_some();
        let show = if let Some(visual) = &mut slot.lyrics {
            visual.trigger_manual().is_some()
        } else {
            !slot.active
        };
        if !show {
            self.eject_arena_layer(layer);
        } else {
            if audio {
                if let Some((previous, _, _)) = self.active_audio_input() {
                    self.eject_arena_layer(previous);
                }
            }
            self.clip_matrix.activate_slot(layer, column)?;
            self.clear_bound_lyrics(layer, id);
        }
        // A tap on another lane must not steal an in-flight preview/TAKE.
        if !self.arena.take_active || self.arena.take_target.is_some_and(|(l, _)| l == layer) {
            self.select_clip_for_preview(layer, column)?;
        }
        Ok(id)
    }

    pub(crate) fn picture_route(&self) -> PictureRoute {
        PictureRoute {
            capture: None,
            columns: STAGE_LAYERS.map(|l| self.running_slot(l).map(|s| s.column)),
            pad_gain: STAGE_LAYERS.map(|l| self.auto_layer_gain(l)),
            opacity: STAGE_LAYERS.map(|l| {
                self.clip_matrix.layer_opacity.get(usize::from(l)).copied().unwrap_or(1.)
            }),
            master: self.arena.master_opacity,
            crossfader: self.arena.crossfader,
        }
    }

    /// A stop/bypass of this lane would remove the only routed picture.
    /// The caller decides whether to guard (live outputs, deliberate cuts).
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn would_remove_last_picture(&self, layer: u16) -> bool {
        let route = self.picture_route();
        let mut visible = (0..STAGE_LAYERS.len()).filter(|&i| route.visible(self, i));
        visible.next().is_some_and(|i| STAGE_LAYERS[i] == layer) && visible.next().is_none()
    }

    pub(crate) fn picture_pad(&self, layer: u16, col: u16) -> bool {
        matches!(self.slot_kind(layer, col), Some(AssetKind::Generator | AssetKind::Image | AssetKind::Video))
    }

    /// Consult the decoder only for a new file launch. A preview is not a
    /// running clip; re-hitting the actual Program pad must still allow retry.
    pub(crate) fn failed_launch(
        &self,
        layer: u16,
        col: u16,
        failed: impl Fn((u16, u16)) -> bool,
    ) -> bool {
        self.can_trigger_remote_clip(layer, col)
            && matches!(self.slot_kind(layer, col), Some(AssetKind::Image | AssetKind::Video))
            && self.running_slot(layer).is_none_or(|s| s.column != col)
            && failed((layer, col))
    }

    /// Use the same plan as GO: parked files and manual lanes are not targets.
    /// Structural failures remain the responsibility of the normal preflight.
    pub(crate) fn failed_column(&self, col: u16, failed: impl Fn((u16, u16)) -> bool) -> bool {
        self.project_scene(col, &mut self.picture_route()).is_some_and(|plan| {
            STAGE_LAYERS.into_iter().zip(plan).any(|(layer, action)| {
                matches!(action, SceneLane::Launch(_)) && self.failed_launch(layer, col, &failed)
            })
        })
    }

    /// Direct hits (pointer/MIDI) and TAKE replace just one physical row.
    /// Preview remains available for fixing a fully transparent destination.
    pub(crate) fn would_blank_clip(&self, layer: u16, col: u16, signals: PictureSignals) -> bool {
        let Some(i) = super::track_index_for_layer(usize::from(layer)) else { return false };
        let Some(slot) = self.clip_matrix.slot(layer, col) else { return false };
        // An Overlay can contain both pictures and manual lyrics. Starting
        // lyrics replaces the whole row, not just text above its old picture.
        // Stepping or hiding existing lyrics never removes a backing picture.
        if slot.lyrics.is_some() {
            if slot.active || !self.can_trigger_clip(layer, col) {
                return false;
            }
        } else if !self.clip_transport((layer, col)).is_some_and(|t| t.opacity <= 0.)
            || !self.picture_pad(layer, col)
            || !self.can_trigger_remote_clip(layer, col)
        {
            return false;
        }
        let before = signals.route(self);
        let mut after = before;
        after.project_pad(i, Some(col), 1.);
        before.loses_picture(self, &after)
    }

    pub(crate) fn take_would_blank(&self, outputs_active: bool, signals: PictureSignals) -> bool {
        (self.mode == StudioMode::OnAir || outputs_active)
            && self.arena.selected_clip.is_some_and(|(l, c)| self.would_blank_clip(l, c, signals))
    }

    /// An invalid or empty scene is already rejected independently.
    pub(crate) fn would_blank_column(&self, col: u16) -> bool {
        self.would_blank_column_with(col, PictureSignals::default())
    }

    pub(crate) fn would_blank_column_with(&self, col: u16, signals: PictureSignals) -> bool {
        let before = signals.route(self);
        let mut after = before;
        self.project_scene(col, &mut after).is_some() && before.loses_picture(self, &after)
    }

    pub(super) fn scene_plan(&self, col: u16) -> Option<[SceneLane; STAGE_LAYERS.len()]> {
        self.scene_plan_with(col, PictureSignals::default())
    }

    pub(super) fn scene_plan_with(&self, col: u16, signals: PictureSignals) -> Option<[SceneLane; STAGE_LAYERS.len()]> {
        let before = signals.route(self);
        let mut after = before;
        let plan = self.project_scene(col, &mut after)?;
        (self.mode != StudioMode::OnAir || !before.loses_picture(self, &after)).then_some(plan)
    }

    /// Preflight, tally and GO must agree, including for OSC. Classify every
    /// lane before touching Program: a launch can clear a bound lyric on a later
    /// lane, but must not change that lane's planned action mid-transaction.
    pub(super) fn project_scene(&self, col: u16, route: &mut PictureRoute) -> Option<[SceneLane; STAGE_LAYERS.len()]> {
        if col >= self.stage_columns() {
            return None;
        }
        let mut plan = [SceneLane::Preserve; STAGE_LAYERS.len()];
        let mut picture = false;
        for (i, (action, layer)) in plan.iter_mut().zip(STAGE_LAYERS).enumerate() {
            if !self.clip_matrix.valid_track_slot(layer, col) {
                return None;
            }
            let slot = self.clip_matrix.slot(layer, col)?;
            if slot.manual_only() {
                continue;
            }
            if !slot.has_media && slot.offline_path.is_none() {
                let previous = route.columns[i].and_then(|c| self.clip_matrix.slot(layer, c));
                if !previous.is_some_and(ClipSlot::manual_only) {
                    *action = SceneLane::Eject;
                    route.columns[i] = None;
                }
                continue;
            }
            let kind = self.slot_kind(layer, col)?;
            if !kind.fits(self.track_role(layer)?) {
                // Parked clips are not routed, even if their file is missing.
                continue;
            }
            if slot.offline_path.is_some() {
                return None;
            }
            picture |= kind != AssetKind::Effect;
            *action = SceneLane::Launch(slot.id);
            route.project_pad(i, Some(col), 1.);
        }
        picture.then_some(plan)
    }

    pub(super) fn promote_preview(&mut self, layer: u16, column: u16) {
        if let Ok(id) = self.clip_matrix.activate_slot(layer, column) {
            self.clear_bound_lyrics(layer, id);
        }
    }

    pub(super) fn clear_bound_lyrics(&mut self, layer: u16, id: u32) {
        // Same-lane replacement is already handled by activate_slot. Skipping
        // that lane is also essential for repeated presses on the lyric itself.
        for other in STAGE_LAYERS {
            if other == layer {
                continue;
            }
            let Some(current) = self.running_slot(other).map(|s| s.id) else {
                continue;
            };
            if self.clip_matrix.slots[current as usize]
                .lyrics
                .as_mut()
                .is_some_and(|v| v.on_clip_triggered(layer, id))
            {
                self.eject_arena_layer(other);
            }
        }
    }
}

#[cfg(test)]
mod tests;
