//! Domo's guided local rehearsal. A lesson may switch a browser tab, but it
//! cannot load a clip, change a fader or send a TAKE. Completions come from
//! accepted desk actions; drawing the right state alone never counts.
use super::*;
mod spotlight;
use spotlight::Pins;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Spot {
    #[default]
    None,
    Thumb(u16, u16),
    Name(u16, u16),
    Empty(u16, u16),
    Generator,
    Take,
    Drum,
    Fader(u16),
    Pulse,
    Scene(u16),
    ImportLyrics,
    Files,
    Shows,
}

pub(super) const FIRST_MIX: usize = 4;
pub(super) const FINISH: usize = 8;
pub(super) const LYRICS: usize = 9;
pub(super) const FILES: usize = 10;
pub(super) const SAVE: usize = 11;

// Progress belongs to this rehearsal, not the show or saved preferences.
// A step is credited by an accepted gesture, never by visiting a page.
#[derive(Default)]
pub(super) struct Course {
    short: bool,
    played: u8,
}

impl Course {
    pub fn restart(&mut self) {
        self.played = 0;
    }

    pub fn first_mix(&mut self) {
        self.short = true;
    }

    pub fn extend(&mut self) {
        self.short = false;
    }

    pub fn len(&self) -> usize {
        if self.short { FIRST_MIX } else { FINISH }
    }

    pub fn next(&self, step: usize) -> usize {
        if step + 1 < self.len() {
            step + 1
        } else {
            FINISH
        }
    }

    fn record(&mut self, step: usize) {
        if step < self.len() {
            self.played |= 1 << step;
        }
    }

    pub fn passed(&self, step: usize) -> bool {
        step < self.len() && self.played & (1 << step) != 0
    }

    pub fn count(&self) -> usize {
        (0..self.len()).filter(|&step| self.passed(step)).count()
    }

    pub fn first_gap(&self) -> Option<usize> {
        (0..self.len()).find(|&step| !self.passed(step))
    }
}

#[derive(Default)]
pub(super) struct Coach {
    pub course: Course,
    pub chapter: Option<usize>,
    drum_pad: Option<usize>,
    waiting_for_release: bool,
    pub active: bool,
    pins: Pins,
    spot: Spot,
    finished: Option<Instant>,
    pending_take: Option<(u16, u16)>,
    generation: u64,
    file_request: u64,
    initial_opacity: f32,
    manual: bool,
    hint: bool,
    pin_missing_since: Option<Instant>,
}

impl Coach {
    pub fn pause(&mut self) -> bool {
        // A cancelled lesson can be opened again at exactly the same pad.
        self.file_request = self.file_request.wrapping_add(1);
        self.hint = false;
        self.chapter = None;
        self.drum_pad = None;
        self.waiting_for_release = false;
        self.pin_missing_since = None;
        self.finished = None;
        self.pending_take = None;
        self.spot = Spot::None;
        std::mem::take(&mut self.active)
    }

    pub fn start(&mut self, ws: &StudioWorkspace) {
        self.pause();
        self.active = true;
        if self.generation != ws.arena.project_generation {
            self.course.restart();
            self.generation = ws.arena.project_generation;
        }
        self.initial_opacity = ws.clip_matrix.layer_opacity.get(1).copied().unwrap_or(0.);
    }

    pub fn manual(&self) -> bool {
        self.manual
    }

    pub fn set_manual(&mut self, manual: bool) {
        self.manual = manual;
    }

    pub fn show_hint(&mut self) {
        self.hint = !self.hint;
        // Someone asking for more time shouldn't lose the next instruction.
        if self.hint {
            self.manual = true;
        }
    }

    pub fn hint(&self) -> bool {
        self.hint
    }

    pub fn hidden_target(&self) -> bool {
        self.pin_missing_since
            .is_some_and(|since| since.elapsed() > Duration::from_millis(700))
    }

    fn watch_pin(&mut self, seen: bool, previous: Spot, now: Instant) {
        if self.spot != previous || previous == Spot::None || seen {
            self.pin_missing_since = None;
        } else {
            self.pin_missing_since.get_or_insert(now);
        }
    }

    fn advance_due(&mut self, now: Instant, held: bool) -> bool {
        let Some(done) = self.finished else {
            return false;
        };
        if held {
            // Leave the pad and its pointer-up target on screen until release.
            self.finished = Some(now);
            return false;
        }
        !self.manual && now.saturating_duration_since(done) >= Duration::from_millis(1160)
    }

    pub fn spot(&self) -> Spot {
        self.spot
    }
    pub fn acknowledged(&self) -> bool {
        self.finished.is_some()
    }
    pub fn screens(&self, horizontal: bool) -> impl IntoElement {
        self.pins.horizontal.set(horizontal);
        spotlight::pin(self.pins.monitors.clone())
    }
    pub fn ribbon(&self) -> impl IntoElement {
        spotlight::pin(self.pins.ribbon.clone())
    }
    pub fn ready(&self, spot: Spot) -> bool {
        self.active && self.spot == spot
    }

    pub fn waiting_for_release(&self) -> bool {
        self.waiting_for_release
    }

    pub fn drum_pad(&self) -> Option<usize> {
        self.drum_pad.filter(|_| self.ready(Spot::Drum))
    }

    fn sync_drum_pad(&mut self, drum: &crate::real_midi::DrumState) {
        let next = drum::guided_pad(drum);
        if self.drum_pad != next {
            // A patch change must not count as letting go of a key.
            self.waiting_for_release = false;
            self.pin_missing_since = None;
            self.drum_pad = next;
        }
    }

    fn drum_held(&self, drum: &crate::real_midi::DrumState) -> bool {
        self.drum_pad().is_some_and(|pad| drum.local_held(pad))
    }

    // The keyboard and pointer share one pad. A re-strike or a partial release
    // leaves the same step in progress. MIDI or a loop cannot start it.
    fn wait_for_release(&mut self, spot: Spot, held: bool) -> bool {
        if spot == Spot::Drum && self.ready(spot) && !self.acknowledged() && held {
            self.waiting_for_release = true;
            return true;
        }
        false
    }

    fn accept(&mut self, spot: Spot, now: Instant) -> bool {
        if !self.ready(spot) || spot == Spot::None || self.finished.is_some() {
            return false;
        }
        self.waiting_for_release = false;
        self.finished = Some(now);
        true
    }
}

fn obscured(ws: &StudioWorkspace, step: usize) -> bool {
    let a = &ws.arena;
    step < FINISH && (a.blackout || a.freeze_hold || a.show_test_card || a.master_opacity <= 0.001)
}

fn pick_picture(
    ws: &StudioWorkspace,
    layer: u16,
    preview: bool,
    unreadable: impl Fn((u16, u16)) -> bool,
) -> Spot {
    if !matches!(
        ws.track_role(layer),
        Some(TrackRole::Material | TrackRole::Overlay)
    ) || !ws.solo_allows(layer)
        || ws
            .clip_matrix
            .layer_opacity
            .get(usize::from(layer))
            .is_none_or(|&opacity| opacity <= 0.)
        || ws
            .arena
            .layer_strips
            .get(usize::from(layer))
            .is_none_or(|s| s.bypassed)
    {
        return Spot::None;
    }
    let mut playing = None;
    let mut free = None;
    for col in ws.deck_start()..ws.deck_start() + DECK_COLUMNS {
        let Some(slot) = ws.clip_matrix.slot(layer, col) else {
            continue;
        };
        if ws.vacant_pad(layer, col) {
            free.get_or_insert(col);
        }
        if !slot.has_media
            || slot.offline_path.is_some()
            || slot.manual_only()
            || slot.effect_clip.is_some()
            || !ws.slot_role_compatible(layer, col)
            || slot.shader_kind == Some(crate::workspace::BEAT_DOT_SHADER)
            || unreadable((layer, col))
        {
            continue;
        }
        if slot.active {
            playing = Some(col);
            continue;
        }
        return if preview {
            Spot::Name(layer, col)
        } else {
            Spot::Thumb(layer, col)
        };
    }
    if let Some(col) = playing.filter(|_| !preview) {
        return Spot::Thumb(layer, col);
    }
    if let Some(col) = free {
        return if ws.edit_pad() == Some((layer, col)) {
            Spot::Generator
        } else {
            Spot::Empty(layer, col)
        };
    }
    Spot::None
}

pub(super) fn practice_picture(ws: &StudioWorkspace) -> bool {
    STAGE_LAYERS.into_iter().any(|layer| {
        ws.solo_allows(layer)
            && ws
                .arena
                .layer_strips
                .get(usize::from(layer))
                .is_some_and(|s| !s.bypassed)
            && ws
                .clip_matrix
                .layer_opacity
                .get(usize::from(layer))
                .is_some_and(|&a| a > 0.)
            && ws.running_slot(layer).is_some_and(|s| {
                s.has_media
                    && s.effect_clip.is_none()
                    && s.audio_input.is_none()
                    && s.offline_path.is_none()
            })
    })
}

// A cheap paint-time identity. Only a deliberate click snapshots the FX rack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FilePad {
    layer: u16,
    column: u16,
    project: u64,
    epoch: u64,
}

impl FilePad {
    fn selected(ws: &StudioWorkspace, live: Option<u16>) -> Option<Self> {
        let (layer, column) = ws.edit_pad()?;
        if live == Some(layer) {
            return None;
        }
        Some(Self {
            layer,
            column,
            project: ws.arena.project_generation,
            epoch: ws.visual_pad_epoch(layer, column)?,
        })
    }

    fn destination(self, ws: &StudioWorkspace, live: Option<u16>) -> Option<MediaDestination> {
        if Self::selected(ws, live) != Some(self) {
            return None;
        }
        let dest = MediaDestination::new(ws, live, self.layer, false)?;
        (dest.slots.as_slice() == [(self.column, self.epoch)]).then_some(dest)
    }
}

fn pick_file_pad(ws: &StudioWorkspace, live_input: Option<u16>) -> Spot {
    if FilePad::selected(ws, live_input).is_some() {
        return Spot::Files;
    }
    // Prefer the operator's current material or overlay layer. Do not steer
    // them to a reserved rack; only a deliberate selection may fill one.
    let selected = ws.arena.selected_layer as u16;
    let layers = std::iter::once(selected).chain(STAGE_LAYERS.into_iter().filter(|&l| l != selected));
    for layer in layers.filter(|&l| Some(l) != live_input) {
        for col in ws.deck_start()..ws.deck_start() + DECK_COLUMNS {
            if MediaTarget::writable_epoch(ws, layer, col).is_some() {
                return Spot::Empty(layer, col);
            }
        }
    }
    Spot::None
}

impl VoidCastStudioView {
    fn lesson_file_pad(&self) -> Option<FilePad> {
        if self.beginner_step != FILES
            || !self.coach.ready(Spot::Files)
            || self.coach.acknowledged()
            || self.coach.generation != self.workspace.arena.project_generation
            || self.workspace.arena.browser_tab != ArenaBrowserTab::Files
            || !self.coaching_allowed()
            || !self.media_grid_ready()
        {
            return None;
        }
        FilePad::selected(&self.workspace, self.gpu.live_input_layer())
    }

    pub(super) fn file_import_button(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let lesson = self.coach.active && self.beginner_step == FILES;
        let pad = self.lesson_file_pad();
        let label = if lesson {
            self.tr(crate::msg::practice::PICK_FILE)
        } else {
            self.tr(if compact {
                crate::msg::clips::FILES_COMPACT
            } else {
                crate::msg::clips::IMPORT_MEDIA
            })
        };
        flat_btn(
            "fb-import-files",
            label,
            p.arena_teal(),
            p.arena_active_clip_text(),
            p.arena_seam(),
        )
        .relative()
        .children(self.guide_pin(Spot::Files))
        .h(px(19.))
        .text_size(crate::theme::ui_px(10.))
        .when(lesson && pad.is_none(), |b| b.opacity(0.55).cursor_default())
        .on_click(cx.listener(move |this, _, _, cx| {
            // Never degrade a stale one-pad click into a batch import.
            if lesson != (this.coach.active && this.beginner_step == FILES) {
                return;
            }
            if lesson {
                if let Some(pad) = pad {
                    this.pick_lesson_file(pad, cx);
                }
            } else {
                this.coach.pause();
                this.prompt_import_media(false, cx);
            }
        }))
    }

    fn pick_lesson_file(&mut self, pad: FilePad, cx: &mut Context<Self>) {
        if self.lesson_file_pad() != Some(pad) || !self.show_action_allowed(false, cx) {
            return;
        }
        let Some(dest) = pad.destination(&self.workspace, self.gpu.live_input_layer()) else {
            return;
        };
        self.coach.file_request = self.coach.file_request.wrapping_add(1);
        let request = self.coach.file_request;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.tr(crate::msg::practice::CHOOSE_ONE_IMAGE_VIDEO).into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            // Use only the media reader, not the general project/LRC opener.
            let batch = cx
                .background_executor()
                .spawn(async move { MediaBatch::prepare(paths, false) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.coach.file_request != request || !view.show_action_allowed(false, cx) {
                    return;
                }
                if batch.total != 1 {
                    view.flash(view.tr(crate::msg::practice::CHOOSE_ONE_LOCAL_IMAGE_VIDEO));
                } else if view.lesson_file_pad() == Some(pad)
                    && view.import_media_paths(&batch, &dest) == Some((1, 0))
                {
                    view.guide_action(Spot::Files);
                    view.flash(format!(
                        "{} · {}",
                        dest.label(),
                        view.tr(crate::msg::practice::ADDED_CLICK_NAME_PREVIEW)
                    ));
                } else {
                    view.flash(view.tr(crate::msg::practice::PAD_CHANGED_NOTHING_IMPORTED_CHOOSE_PAD));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn guide_pin(&self, spot: Spot) -> Option<impl IntoElement> {
        self.coach
            .ready(spot)
            .then(|| spotlight::pin(self.coach.pins.target.clone()))
    }

    pub(super) fn guide_action(&mut self, spot: Spot) {
        let held = self.coach.drum_held(&self.workspace.arena.drum);
        if self.coaching_allowed()
            && self.coach.generation == self.workspace.arena.project_generation
            && !obscured(&self.workspace, self.beginner_step)
            && (spot != Spot::Drum || self.coach.drum_pad().is_some())
            && !self.coach.wait_for_release(spot, held)
            && self.coach.accept(spot, Instant::now())
        {
            self.coach.course.record(self.beginner_step);
            if self.beginner_step + 1 == self.coach.course.len()
                && self.coach.course.first_gap().is_none()
            {
                self.domo.celebrate();
            } else {
                self.domo.thanks();
            }
        }
    }

    /// Only a gesture on the highlighted control counts. Automation, MIDI or
    /// a remote console may legitimately move the same fader in the background.
    pub(super) fn guide_fader(&mut self, layer: u16, value: f32) {
        if (value - self.coach.initial_opacity).abs() > 0.025 {
            self.guide_action(Spot::Fader(layer));
        }
    }

    pub(super) fn guide_take(&mut self, key: Option<(u16, u16)>) {
        if self.coach.ready(Spot::Take) && self.coaching_allowed() {
            self.coach.pending_take = key;
        }
    }

    pub(super) fn coaching_allowed(&self) -> bool {
        self.beginner_practice
            && self.workspace.mode == StudioMode::Authoring
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.has_outputs()
            && !self.workspace.arena.show_shortcuts
            && !self.workspace.arena.show_midi_map
            && !self.emergency_cut_latched
            && self.drawer.is_none()
            && self.prefs.layout == Layout::Beginner
    }

    fn guide_goal(&self) -> Spot {
        let ws = &self.workspace;
        match self.beginner_step {
            0 | 1 | 4 => {
                let layer = u16::from(self.beginner_step == 4);
                if self.gpu.live_input_layer() == Some(layer) {
                    return Spot::None;
                }
                pick_picture(ws, layer, self.beginner_step == 1, |key| {
                    self.gpu.media_retry_error(key).is_some()
                })
            }
            2 if ws.arena.selected_clip.is_some_and(|(l, c)| {
                ws.clip_matrix.slot(l, c).is_some_and(|slot| {
                    slot.has_media
                        && slot.offline_path.is_none()
                        && !slot.manual_only()
                        && !slot.active
                        && slot.effect_clip.is_none()
                        && ws.slot_role_compatible(l, c)
                })
            }) =>
            {
                Spot::Take
            }
            3 if !ws.arena.freeze_hold
                && !ws.arena.global_bypass
                && !ws.arena.blackout
                && !ws.arena.show_test_card
                && self.coach.drum_pad.is_some()
                && practice_picture(ws) =>
            {
                Spot::Drum
            }
            5 if matches!(
                ws.track_role(1),
                Some(TrackRole::Material | TrackRole::Overlay)
            ) && ws
                .clip_matrix
                .active_slot_per_layer
                .get(1)
                .is_some_and(Option::is_some) =>
            {
                Spot::Fader(1)
            }
            6 if self.practice_pulse_hint().is_some() || self.gpu.practice_pulse().is_some() => {
                Spot::Pulse
            }
            7 => (ws.deck_start()..ws.deck_start() + DECK_COLUMNS)
                .find(|&col| ws.current_scene_column() != Some(col) && ws.is_launchable_column(col))
                .map_or(Spot::None, Spot::Scene),
            LYRICS if !self.lyric_editor.pending() => {
                lyric_editor::lesson_target(ws, self.gpu.live_input_layer())
            }
            FILES => pick_file_pad(ws, self.gpu.live_input_layer()),
            SAVE => Spot::Shows,
            _ => Spot::None,
        }
    }

    pub(super) fn prepare_guide(&mut self) {
        let pin_seen = self.coach.pins.target.take().is_some();
        self.coach.pins.ribbon.set(None);
        self.coach.pins.monitors.set(None);
        if !self.coach.active {
            return;
        }
        if !self.coaching_allowed()
            || self.coach.generation != self.workspace.arena.project_generation
        {
            self.coach.pause();
            return;
        }
        if !self.coach.acknowledged() && obscured(&self.workspace, self.beginner_step) {
            self.coach.pending_take = None;
            self.coach.waiting_for_release = false;
            self.coach.pin_missing_since = None;
            self.coach.spot = Spot::None;
            return;
        }
        if self.beginner_step == 3 {
            self.coach.sync_drum_pad(&self.workspace.arena.drum);
        }
        if self.coach.waiting_for_release() {
            if !self.desk_active || !self.drums_enabled() || !practice_picture(&self.workspace) {
                // Cancellation on focus loss is not the player's release.
                self.coach.waiting_for_release = false;
            } else {
                if !self.coach.drum_held(&self.workspace.arena.drum) {
                    self.guide_action(Spot::Drum);
                }
                return;
            }
        }
        if self.coach.acknowledged() {
            let held = self.coach.drum_held(&self.workspace.arena.drum);
            if self.coach.advance_due(Instant::now(), held) {
                self.select_practice_step(self.coach.course.next(self.beginner_step));
                self.coach.start(&self.workspace);
            } else {
                return;
            }
        }
        // A transition can mark its destination active before its last
        // frame. Keep the same TAKE target until the mixer settles.
        if self.workspace.arena.take_active && self.coach.pending_take.is_some() {
            return;
        }
        if !self.workspace.arena.take_active {
            if let Some((l, c)) = self.coach.pending_take.take() {
                if self
                    .workspace
                    .clip_matrix
                    .slot(l, c)
                    .is_some_and(|s| s.active)
                {
                    self.guide_action(Spot::Take);
                    return;
                }
            }
        }
        let previous = self.coach.spot;
        self.coach.spot = self.guide_goal();
        self.coach.watch_pin(pin_seen, previous, Instant::now());
    }

    pub(super) fn render_guide_mask(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.coach.active || !self.coaching_allowed() {
            return None;
        }
        let card = self.practice_callout(cx).into_any_element();
        let width = if self.prefs.english { 396. } else { 372. };
        let labels = (self.beginner_step < FIRST_MIX).then(|| {
            let switched = self.beginner_step == 2 && self.coach.acknowledged();
            let pgm = if self.coach.waiting_for_release() {
                self.tr(crate::msg::practice::FX_HELD)
            } else if switched {
                self.tr(crate::msg::practice::SWITCHED)
            } else {
                self.tr(crate::msg::practice::AUDIENCE_VIEW)
            };
            let preview = if self.coach.pending_take.is_some() {
                self.tr(crate::msg::shared::SWITCHING)
            } else if (self.beginner_step == 1 && self.coach.acknowledged()
                || self.coach.ready(Spot::Take) && !switched)
                && self.workspace.arena.selected_clip.is_some()
            {
                self.tr(crate::msg::practice::PREVIEW_SET)
            } else {
                self.tr(crate::msg::practice::ONLY_YOU)
            };
            [pgm, preview]
        });
        Some(spotlight::mask(
            &self.coach.pins,
            card,
            width,
            202.,
            self.coach.acknowledged(),
            labels,
            self.beginner_step < FINISH,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_lesson_places_one_on_the_selected_overlay_without_touching_preview_or_program() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.arena.selected_layer = 3;
        ws.clip_matrix
            .slot_mut(3, 10)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(0).unwrap());
        // Don't suggest a rack automatically. Explicitly selecting one is allowed.
        assert_eq!(pick_file_pad(&ws, None), Spot::Empty(3, 11));
        assert!(ws.select_empty_pad(3, 10));
        assert_eq!(pick_file_pad(&ws, None), Spot::Files);
        let pad = FilePad::selected(&ws, None).unwrap();
        let dest = pad.destination(&ws, None).unwrap();
        let preview = ws.arena.selected_clip;
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        assert_eq!(dest.label(), "L3 · 01");
        assert_eq!(dest.commit(&mut ws, None, &["show.voidshow".into()]), None);
        assert_eq!(dest.commit(&mut ws, None, &["lyrics.lrc".into()]), None);
        assert_eq!(dest.commit(&mut ws, None, &["one.mov".into()]), Some(1));
        assert_eq!(ws.edit_pad(), Some((3, 10)));
        assert_eq!(ws.clip_matrix.slot(3, 10).unwrap().clip_effects, dest.preset);
        assert!(ws.vacant_pad(3, 11));
        assert_eq!(ws.arena.selected_clip, preview);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        assert_eq!(ws.track_role(3), Some(TrackRole::Overlay));
    }

    #[test]
    fn file_lesson_does_not_redirect_when_the_highlight_becomes_stale() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        assert!(ws.select_empty_pad(0, 14));
        let pad = FilePad::selected(&ws, None).unwrap();
        assert_eq!(pick_file_pad(&ws, None), Spot::Files);
        assert_ne!(pick_file_pad(&ws, Some(0)), Spot::Files);
        assert!(pad.destination(&ws, Some(0)).is_none());
        let old = pad.destination(&ws, None).unwrap();
        assert!(ws.select_empty_pad(0, 15));
        assert!(pad.destination(&ws, None).is_none());
        assert_eq!(old.commit(&mut ws, None, &["wrong.mov".into()]), None);
        assert!(ws.vacant_pad(0, 14) && ws.vacant_pad(0, 15));
        ws.place_slot_media(0, 14, "a.mov".into(), "A".into(), "MOV".into(), (0, 0))
            .unwrap();
        ws.clear_slot(0, 14).unwrap();
        assert!(ws.select_empty_pad(0, 14));
        assert!(pad.destination(&ws, None).is_none());
        assert_eq!(old.commit(&mut ws, None, &["wrong.mov".into()]), None);
        assert!(ws.vacant_pad(0, 14));
        ws.mode = StudioMode::OnAir;
        assert_eq!(pick_file_pad(&ws, None), Spot::None);
    }

    #[test]
    fn resuming_a_lesson_does_not_revive_a_previous_picker() {
        let ws = StudioWorkspace::new();
        let mut coach = Coach::default();
        coach.start(&ws);
        let request = coach.file_request;
        coach.pause();
        coach.start(&ws);
        assert_ne!(request, coach.file_request);
    }

    #[test]
    fn practice_credit_needs_the_right_action_and_only_counts_once() {
        let mut g = Coach::default();
        let now = Instant::now();
        assert!(!g.accept(Spot::None, now));
        g.active = true;
        g.spot = Spot::Name(0, 1);
        for other in [
            Spot::Thumb(0, 1),
            Spot::Name(1, 1),
            Spot::Name(0, 2),
            Spot::Take,
        ] {
            assert!(!g.accept(other, now));
        }
        assert!(g.accept(Spot::Name(0, 1), now));
        assert!(!g.accept(Spot::Name(0, 1), now));
        assert!(g.pause());
        assert!(!g.active && !g.acknowledged());
        assert!(!g.accept(Spot::Name(0, 1), now));
    }

    #[test]
    fn hint_slows_the_lesson_and_retry_never_replays_an_action() {
        let mut g = Coach::default();
        let ws = StudioWorkspace::new();
        g.start(&ws);
        g.spot = Spot::Drum;
        let now = Instant::now();
        g.show_hint();
        assert!(g.manual() && g.hint());
        assert!(g.accept(Spot::Drum, now));
        assert!(!g.advance_due(now + Duration::from_secs(8), false));
        g.start(&ws);
        assert!(!g.acknowledged() && !g.hint() && g.manual());
        assert!(!g.accept(Spot::Drum, now));
        g.spot = Spot::Drum;
        g.set_manual(false);
        assert!(g.accept(Spot::Drum, now));
        assert!(!g.advance_due(now + Duration::from_secs(7), true));
        assert!(!g.advance_due(now + Duration::from_secs(8), false));
        assert!(g.advance_due(now + Duration::from_secs(9), false));
    }

    #[test]
    fn first_mix_checks_only_real_actions_and_preserves_them_when_extended() {
        let mut route = Course::default();
        route.first_mix();
        assert_eq!(route.len(), 4);
        assert_eq!(route.next(2), 3);
        assert_eq!(route.next(3), FINISH);
        for i in [0, 0, 2, 3, 4, FINISH, FILES] {
            route.record(i);
        }
        assert_eq!(route.count(), 3);
        assert_eq!(route.first_gap(), Some(1));
        route.record(1);
        assert_eq!(route.first_gap(), None);
        route.extend();
        assert_eq!(route.next(3), FIRST_MIX);
        assert_eq!(route.first_gap(), Some(FIRST_MIX));
        assert_eq!(route.count(), 4);
        assert_eq!(route.next(SAVE), FINISH);
    }

    #[test]
    fn drum_guide_uses_a_visible_voice_without_rebinding_the_bank() {
        use crate::fx::ids::{BEAT_SHUTTER, BEAT_STROBE, INVERT};
        use crate::real_midi::{DRUM_PADS, DrumState};

        let mut drum = DrumState::default();
        assert_eq!(drum::guided_pad(&drum), Some(0));
        let mut impact = drum.config(0);
        impact.zoom = 0;
        impact.rgb = 0;
        drum.set_config(0, impact);
        assert_eq!(drum::guided_pad(&drum), Some(1));
        for (pad, effect) in [BEAT_STROBE, BEAT_SHUTTER, INVERT].into_iter().enumerate() {
            assert!(drum.set_effect(pad, Some(effect)));
        }
        let mut quiet = drum.config(3);
        quiet.strength = 0;
        drum.set_config(3, quiet);
        let mut short = drum.config(4);
        short.tail = 0;
        drum.set_config(4, short);
        let original = drum.blank_patch();
        assert_eq!(drum::guided_pad(&drum), Some(5));
        assert!(drum.same_patch(&original));
        for pad in 5..DRUM_PADS.len() {
            assert!(drum.set_effect(pad, Some(BEAT_STROBE)));
        }
        assert_eq!(drum::guided_pad(&drum), None);
    }

    #[test]
    fn release_tracks_the_highlighted_pad_not_an_unrelated_key_or_midi() {
        let mut drum = crate::real_midi::DrumState::default();
        assert!(drum.set_effect(0, Some(crate::fx::ids::BEAT_STROBE)));
        let mut coach = Coach {
            active: true,
            spot: Spot::Drum,
            ..Default::default()
        };
        coach.sync_drum_pad(&drum);
        assert_eq!(coach.drum_pad(), Some(1));
        drum.keyboard(2, 100);
        drum.midi(1, 100);
        assert!(!coach.drum_held(&drum));
        drum.keyboard(1, 100);
        drum.mouse_hold(1, 90);
        assert!(coach.wait_for_release(Spot::Drum, coach.drum_held(&drum)));
        drum.keyboard(1, 0);
        assert!(coach.drum_held(&drum));
        drum.mouse_hold(1, 0);
        assert!(!coach.drum_held(&drum));
        drum.arm_loop();
        coach.sync_drum_pad(&drum);
        assert!(coach.drum_pad().is_none());
        assert!(!coach.waiting_for_release() && !coach.acknowledged());
    }

    #[test]
    fn held_fx_is_not_completion_and_pause_drops_the_pending_release() {
        let mut g = Coach::default();
        let ws = StudioWorkspace::new();
        g.start(&ws);
        g.spot = Spot::Drum;
        let now = Instant::now();
        assert!(g.wait_for_release(Spot::Drum, true));
        assert!(g.wait_for_release(Spot::Drum, true));
        assert!(g.waiting_for_release() && !g.acknowledged());
        assert!(!g.advance_due(now + Duration::from_secs(5), true));
        g.pause();
        assert!(!g.waiting_for_release());
        assert!(!g.accept(Spot::Drum, now));
        g.start(&ws);
        g.spot = Spot::Drum;
        assert!(g.wait_for_release(Spot::Drum, true));
        assert!(!g.wait_for_release(Spot::Drum, false));
        assert!(g.accept(Spot::Drum, now));
        assert!(g.acknowledged() && !g.waiting_for_release());
    }

    #[test]
    fn closing_chapter_picker_keeps_score_but_a_different_show_does_not() {
        let mut g = Coach::default();
        let mut ws = StudioWorkspace::new();
        g.start(&ws);
        g.course.first_mix();
        g.course.record(0);
        g.chapter = Some(6);
        g.pause();
        assert_eq!(g.chapter, None);
        g.start(&ws);
        assert!(g.course.passed(0));
        assert_eq!(g.course.len(), FIRST_MIX);
        ws.arena.project_generation += 1;
        g.start(&ws);
        assert_eq!(g.course.count(), 0);
    }

    #[test]
    fn missing_pin_resets_on_layout_changes_and_never_grants_credit() {
        let mut g = Coach {
            active: true,
            spot: Spot::Pulse,
            ..Default::default()
        };
        let now = Instant::now();
        g.watch_pin(false, Spot::Pulse, now);
        assert_eq!(g.pin_missing_since, Some(now));
        g.watch_pin(true, Spot::Pulse, now);
        assert!(!g.hidden_target() && g.pin_missing_since.is_none());
        g.watch_pin(false, Spot::Drum, now);
        assert!(!g.acknowledged() && g.pin_missing_since.is_none());
    }

    #[test]
    fn blocked_program_never_requests_a_blind_launch_or_changes_the_show() {
        let mut ws = StudioWorkspace::new();
        ws.arena.master_opacity = 0.;
        assert!(obscured(&ws, 0));
        assert!(!obscured(&ws, FILES));
        ws.arena.master_opacity = 1.;
        ws.arena.show_test_card = true;
        assert!(obscured(&ws, 3));
        ws.arena.show_test_card = false;
        assert!(!obscured(&ws, 3));
        ws.clip_matrix.layer_opacity[0] = 0.;
        assert_eq!(pick_picture(&ws, 0, false, |_| false), Spot::None);
        assert_eq!(ws.clip_matrix.layer_opacity[0], 0.);
    }

    #[test]
    fn lesson_skips_broken_footage_and_does_not_teach_a_blank_drum_hit() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        assert!(!practice_picture(&ws));
        let target = pick_picture(&ws, 0, false, |_| false);
        let Spot::Thumb(layer, col) = target else {
            panic!("Need a practice picture")
        };
        assert_ne!(
            pick_picture(&ws, 0, false, |key| key == (layer, col)),
            target
        );
        ws.trigger_clip_live(layer, col).unwrap();
        assert!(practice_picture(&ws));
        ws.arena.layer_strips[usize::from(layer)].bypassed = true;
        assert!(!practice_picture(&ws));
    }
}
