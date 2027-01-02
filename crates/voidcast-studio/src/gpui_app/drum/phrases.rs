//! Operator-only visual FX phrase desk. Three distinct domains:
//! * drafts: freely editable; at most one private preview
//! * saved phrases: explicit writes to the show or the local Studio profile
//! * program: immutable snapshots accepted only by the transport actions
use super::phrase_presets::{Preset, Twist};
use super::phrase_store::PhraseBook;
use super::*;
use crate::real_midi::{DrumPhrase, DrumState, DrumVariation};
use history::Draft;

mod borrow;
mod glide;
mod groove;
mod history;
mod practice;
pub(super) use practice::Hand;
mod matrix;
mod midi;
mod midi_panel;
mod packages;
mod performance;
mod picker;
mod project;
mod surface;
mod transport;

const LETTERS: [&str; 4] = ["A", "B", "C", "D"];
const SOFT: u8 = 46;
const MEDIUM: u8 = 84;
const HARD: u8 = 120;

fn letter(id: Option<u64>) -> &'static str {
    match id {
        Some(i @ 1..=4) => LETTERS[i as usize - 1],
        _ => "·",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Surface {
    #[default]
    Closed,
    Studio,
    Live,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Steps,
    Templates,
    Variations,
    Borrow,
    Glide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Write {
    Save(usize),
    Delete(usize),
}

impl Write {
    fn slot(self) -> usize {
        match self {
            Self::Save(i) | Self::Delete(i) => i,
        }
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Select(usize),
    Back,
    Templates,
    Variations,
    Borrow,
    Glide,
    Preset(Preset),
    Twist(Twist),
    Vary(DrumVariation),
    Velocity(u8),
    Set {
        pad: usize,
        step: usize,
        velocity: u8,
        hold: usize,
    },
    Capture,
    LastTake,
    Recall,
    Groove {
        strength: u8,
        swing: u8,
    },
    Route {
        from: usize,
        to: usize,
        swap: bool,
    },
    Restore,
    Empty,
    Undo,
    Redo,
    Audition,
    Refresh,
    Bank(bool),
    OtherBank,
    ShowHistory(bool),
    Write(Write),
    Dismiss,
}

#[derive(Clone, Copy)]
struct Stroke {
    pad: usize,
    last: usize,
    velocity: u8,
}

#[derive(Default)]
pub(crate) struct PhraseDesk {
    book: PhraseBook,
    other: Box<project::Alternate>,
    source: Option<Box<borrow::Session>>,
    practice: practice::Practice,
    glide: glide::Glide,
    seat: midi::MidiSeat,
    owns_focus: bool,
    work: [Draft; 4],
    surface: Surface,
    page: Page,
    slot: usize,
    ink: u8,
    stroke: Option<Stroke>,
    revision: u64,
    pending: Option<Write>,
    confirm: Option<(Write, Instant)>,
    last_take: Option<DrumPhrase>,
    project: u64,
    note: Option<(&'static str, Instant)>,
    selected_once: bool,
    was_auditioning: bool,
}

impl PhraseDesk {
    fn init(book: PhraseBook, project: u64) -> Self {
        Self {
            work: std::array::from_fn(|i| Draft::from_saved(book.get(i))),
            book,
            project,
            ink: MEDIUM,
            ..Self::default()
        }
    }

    fn selected(&self) -> &Draft {
        &self.work[self.slot]
    }
    fn free_slot(&self) -> Option<usize> {
        (0..4).find(|&i| self.unused(i))
    }
    fn unused(&self, i: usize) -> bool {
        // A cleared draft or removed favorite is still undoable. Auto
        // "save as" must not consume the history of this apparently free slot.
        let draft = &self.work[i];
        self.book.get(i).is_none()
            && draft.phrase().is_none()
            && !draft.can_undo()
            && !draft.can_redo()
    }
    fn save_target(&self) -> Option<usize> {
        let i = self.slot;
        self.selected().phrase()?;
        if self.book.get(i).is_none() {
            Some(i)
        } else {
            self.free_slot()
        }
    }
    fn shortcut_target(&self) -> Option<usize> {
        if self.selected().changed {
            self.save_target()
        } else {
            None
        }
    }
    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.confirm = None;
        self.stroke = None;
        self.note = None;
    }

    fn update_draft(&mut self) {
        self.work[self.slot].compare(self.book.get(self.slot));
        self.page = Page::Steps;
        self.invalidate();
    }

    fn confirm_write(&mut self, write: Write, now: Instant) -> bool {
        // The second mouse-down of a double click, or a fast key
        // repeat, is not approval for a destructive write. Do not
        // extend the window on ignored repeats.
        const WINDOW: Duration = Duration::from_secs(4);
        const SETTLE: Duration = Duration::from_millis(420);
        if self.confirm.is_some_and(|(request, until)| {
            request == write && until.saturating_duration_since(now) > WINDOW - SETTLE
        }) {
            return false;
        }
        if self
            .confirm
            .is_some_and(|(request, until)| request == write && now < until)
        {
            self.confirm = None;
            true
        } else {
            self.confirm = Some((write, now + WINDOW));
            false
        }
    }

    fn notify(&mut self, msg: &'static str) {
        self.note = Some((msg, Instant::now() + Duration::from_millis(3200)));
    }

    fn align_book(&mut self) {
        self.seat = Default::default();
        // A refresh must not overwrite another slot's local edits.
        for (i, w) in self.work.iter_mut().enumerate() {
            let saved = self.book.get(i);
            if w.changed {
                w.compare(saved);
            } else if w.phrase() != saved {
                *w = Draft::from_saved(saved);
            }
        }
        self.invalidate();
    }

    fn committed(&mut self, write: Write) {
        // A button pressed for an empty slot must not launch a new favorite
        // if the disk worker completes before the next hardware poll.
        self.seat = Default::default();
        let i = write.slot();
        let previous = self.slot;
        if i != previous && matches!(write, Write::Save(_)) {
            // "Save as" moves the working copy to the new slot. The old
            // performance and original favorite are left byte-identical.
            self.work.swap(i, previous);
            self.work[previous] = Draft::from_saved(self.book.get(previous));
            self.work[i].compare(self.book.get(i));
        } else if matches!(write, Write::Delete(_)) {
            // The favorite is deleted; keep a recoverable draft until
            // another action explicitly erases it.
            self.work[i].replace(None, false);
            self.work[i].compare(None);
        } else {
            self.work[i].compare(self.book.get(i));
        }
        self.slot = i;
        self.page = Page::Steps;
        self.invalidate();
    }

    fn dirty_slots(&self) -> u8 {
        Self::dirty_mask(&self.work)
    }

    fn dirty_mask(work: &[Draft; 4]) -> u8 {
        // An empty draft would neither be playable nor saveable. It did
        // not delete the favorite; do not block quit for a cleared lane.
        work.iter().enumerate().fold(0, |mask, (i, draft)| {
            mask | (u8::from(draft.changed && draft.phrase().is_some()) << i)
        })
    }
    fn take_source(&self, drum: &DrumState) -> Option<DrumPhrase> {
        if drum.active_phrase().is_some() {
            self.last_take.clone().or_else(|| drum.capture_phrase())
        } else {
            drum.capture_phrase().or_else(|| self.last_take.clone())
        }
    }

    fn apply(&mut self, drum: &DrumState, edit: Edit) -> bool {
        let next = match edit {
            Edit::Preset(p) => p.build(drum),
            Edit::Capture => self.take_source(drum),
            Edit::OtherBank => self.other_phrase(self.slot).cloned(),
            Edit::LastTake => self.last_take.clone(),
            Edit::Recall => self.practice.recall_source(drum).recall_phrase(),
            Edit::Groove { strength, swing } => self
                .selected()
                .phrase()
                .and_then(|p| p.groove(strength, swing)),
            Edit::Route { from, to, swap } => {
                if !matrix::lane_destination_allowed(drum, from, to, swap) {
                    return false;
                }
                self.selected().phrase().and_then(|p| {
                    if swap {
                        p.swap_lanes(from, to)
                    } else {
                        p.move_lane(from, to)
                    }
                })
            }
            Edit::Twist(t) => self.selected().phrase().and_then(|p| t.apply(drum, p)),
            Edit::Vary(v) => self.selected().phrase().and_then(|p| p.variant(v)),
            Edit::Restore => {
                return self.work[self.slot].replace(self.book.get(self.slot).cloned(), false);
            }
            Edit::Empty => return self.work[self.slot].replace(None, false),
            Edit::Undo | Edit::Redo => {
                return self.work[self.slot].travel(matches!(edit, Edit::Redo));
            }
            Edit::Set {
                pad,
                step,
                velocity,
                hold,
            } => {
                if velocity != 0 && !drum.allows_automation(pad) {
                    return false;
                }
                return self.work[self.slot].set_cell(pad, step, velocity, hold);
            }
            _ => return false,
        };
        next.is_some_and(|phrase| self.work[self.slot].replace(Some(phrase), false))
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn load_phrase_desk(&mut self) {
        self.phrases = if self.capture_path.is_none() {
            PhraseDesk::bound(PhraseBook::load(&studio_dir()), &self.workspace)
        } else {
            PhraseDesk::init(PhraseBook::default(), self.workspace.arena.project_generation)
        };
    }

    pub(in crate::gpui_app) fn editing_phrases(&self) -> bool {
        self.phrases.surface == Surface::Studio && self.workspace.mode == StudioMode::Authoring
    }

    pub(in crate::gpui_app) fn phrase_strip_open(&self) -> bool {
        self.phrases.surface == Surface::Live && self.workspace.mode == StudioMode::OnAir
    }

    pub(in crate::gpui_app) fn dismiss_phrases(&mut self) {
        self.reset_glide_surface();
        if self.phrases.surface == Surface::Studio {
            self.midi_router.end_pad_preview(Instant::now());
        }
        self.stop_draft_preview();
        self.workspace.arena.drum.set_loop_break(false);
        self.phrases.practice = Default::default();
        self.phrases.seat = Default::default();
        self.phrases.source = None;
        if matches!(self.phrases.page, Page::Borrow | Page::Glide) {
            self.phrases.page = Page::Steps;
        }
        self.phrases.surface = Surface::Closed;
        self.phrases.invalidate();
    }

    fn refresh_draft_preview(&mut self) {
        if self.gpu.phrase_preview_step().is_none() {
            return;
        }
        if !self.may_try_phrase()
            || !self
                .phrases
                .monitor_phrase()
                .is_some_and(|p| self.gpu.update_phrase_audition(&self.workspace, p))
        {
            self.stop_draft_preview();
        }
    }

    fn exit_borrow(&mut self) {
        if self.phrases.page == Page::Borrow {
            self.stop_draft_preview();
            self.phrases.leave_source();
            self.phrases.page = Page::Steps;
            self.phrases.invalidate();
        }
    }

    pub(in crate::gpui_app) fn rehearsal_title(&self) -> &'static str {
        if self.phrases.page == Page::Glide && self.gpu.phrase_auditioning() {
            self.tr(crate::msg::performance::GLIDE_PREVIEW)
        } else if self.gpu.phrase_preview_step().is_none() && self.gpu.phrase_auditioning() {
            self.tr(crate::msg::performance::PAD_PREVIEW)
        } else if self.phrases.viewing_original() {
            self.tr(crate::msg::performance::ORIGINAL_DRAFT)
        } else if self.phrases.page == Page::Borrow {
            self.tr(crate::msg::performance::BORROWED_RHYTHM)
        } else {
            self.tr(crate::msg::performance::PHRASE_PREVIEW)
        }
    }

    fn stop_draft_preview(&mut self) {
        self.release_glide();
        self.phrases.practice.silence();
        self.gpu.stop_phrase_audition();
        self.phrases.was_auditioning = false;
    }

    pub(in crate::gpui_app) fn phrase_focus_lost(&mut self) {
        self.stop_draft_preview();
        self.phrases.practice = Default::default();
        self.phrases.seat = Default::default();
        self.workspace.arena.drum.set_loop_break(false);
        self.phrases.invalidate();
        if self.phrase_strip_open() {
            self.dismiss_phrases();
        }
    }

    pub(in crate::gpui_app) fn unsaved_phrase_slots(&self) -> u8 {
        self.phrases.dirty_slots() | self.phrases.hidden_drafts()
    }

    pub(in crate::gpui_app) fn phrase_save_pending(&self) -> bool {
        self.phrases.book.busy()
    }

    fn poll_book(&mut self, cx: &mut Context<Self>) {
        let Some(result) = self.phrases.book.poll() else {
            return;
        };
        let request = self.phrases.pending.take();
        let msg = match (request, result) {
            (Some(request), Ok(i)) if request.slot() == i => {
                self.phrases.committed(request);
                self.refresh_draft_preview();
                if matches!(request, Write::Delete(_)) {
                    self.tr(crate::msg::performance::REMOVED_UNDO_RECOVERS_DRAFT)
                } else {
                    self.tr(crate::msg::performance::SAVED_COMPUTER)
                }
            }
            (_, Err(err)) => err.label(self.prefs.english),
            _ => self.tr(crate::msg::performance::REFRESH_FAVORITES),
        };
        if self.editing_phrases() {
            self.phrases.notify(msg);
        } else if result.is_err() {
            self.flash(msg);
        }
        cx.notify();
    }

    fn phrase_surface_allowed(&self) -> bool {
        !self.show_splash
            && !self.emergency_cut_latched
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && self.drawer.is_none()
            && !self.workspace.arena.show_shortcuts
            && !self.workspace.arena.show_midi_map
            && self.pad_properties.is_none()
            && self.column_rename.is_none()
            && self.track_rename_index.is_none()
            && !self.pad_editor_open()
    }

    fn may_try_phrase(&self) -> bool {
        self.editing_phrases()
            && self.phrase_surface_allowed()
            && self.drums_enabled()
            && !self.stage_disconnected
            && self.picture_warning().is_none()
            && !self.on_air_hold.armed()
            && self.desk_active
    }

    pub(in crate::gpui_app) fn sync_phrase_desk(&mut self, dt: f32, cx: &mut Context<Self>) {
        if self.phrases.project != self.workspace.arena.project_generation {
            self.reset_show_phrases();
            return;
        }
        if self.phrases.pending.is_some() {
            self.poll_book(cx);
        }
        if self.phrases.surface == Surface::Closed {
            return;
        }
        self.guard_glide();
        // A temporary overlay pauses practice, but must not change the
        // destination of the player's next hit from Preview to Program.
        if self.editing_phrases()
            && !self.phrase_surface_allowed()
            && (self.drawer.is_some()
                || self.workspace.arena.show_shortcuts
                || self.show_guard.reviewing()
                || self.preflight.is_some())
            && !self.emergency_cut_latched
            && !self.workspace.arena.show_midi_map
        {
            if self.gpu.phrase_auditioning() {
                self.stop_draft_preview();
            }
            self.phrases.practice = Default::default();
            self.phrases.leave_source();
            if self.phrases.page == Page::Borrow && self.phrases.source.is_none() {
                self.phrases.source = Some(Box::default());
            }
            self.phrases.stroke = None;
            self.phrases.confirm = None;
            self.phrases.seat = Default::default();
            self.workspace.arena.drum.set_loop_break(false);
            return;
        }
        if !self.phrase_surface_allowed()
            || (!self.editing_phrases() && !self.phrase_strip_open())
            || (self.phrase_strip_open() && !self.live_drum_bank)
        {
            self.dismiss_phrases();
            return;
        }
        if self.gpu.phrase_auditioning() {
            if self.may_try_phrase() {
                self.gpu.advance_phrase_audition(&self.workspace, dt);
            } else {
                self.stop_draft_preview();
            }
        }
        if self.phrases.source.is_some() {
            self.sync_source();
        }
        self.advance_hands(dt);
        if self.phrases.was_auditioning && !self.gpu.phrase_auditioning() {
            self.phrases.was_auditioning = false;
            self.phrases.notify(self.tr(crate::msg::performance::PREVIEW_STOPPED_CHECK_PICTURE_FX));
        }
    }

    pub(in crate::gpui_app) fn toggle_phrases(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.phrases.surface != Surface::Closed {
            self.dismiss_phrases();
        } else if window.is_window_active() && self.phrase_surface_allowed() {
            if self.workspace.mode == StudioMode::Authoring
                && matches!(
                    self.workspace.arena.drum.loop_mode(),
                    DrumLoopMode::Armed | DrumLoopMode::Recording
                )
            {
                self.flash(self.tr(crate::msg::performance::FINISH_STOP_CURRENT_RECORDING_FIRST));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            self.phrases.invalidate();
            self.pad_desk.confirm = None;
            self.coach.pause();
            self.domo.close();
            if self.workspace.mode == StudioMode::OnAir {
                self.live_drum_bank = true;
                self.phrases.surface = Surface::Live;
            } else {
                self.phrases.surface = Surface::Studio;
                if !self.phrases.selected_once && !self.phrases.book.busy() {
                    let occupied = (0..4).find(|&i| self.phrases.book.get(i).is_some());
                    self.phrases.slot = occupied.unwrap_or(0);
                    self.phrases.page = if occupied.is_none()
                        && self.workspace.arena.drum.loop_mode() == DrumLoopMode::Empty
                    {
                        Page::Templates
                    } else {
                        Page::Steps
                    };
                    self.phrases.selected_once = true;
                }
            }
        }
        self.focus_handle.focus(window);
        cx.stop_propagation();
        cx.notify();
    }

    /// One path for the View menu, right click, and J / Shift+J.
    /// Hesitating over a menu must not recall an expired take.
    fn open_phrase_action(&mut self, recall: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() || !self.phrase_surface_allowed() {
            return;
        }
        if recall && self.workspace.mode != StudioMode::Authoring {
            return;
        }
        if !recall || !self.editing_phrases() {
            self.toggle_phrases(window, cx);
        }
        if recall && self.editing_phrases() {
            if !self.phrase_recall_ready() {
                self.phrases.notify(self.tr(crate::msg::performance::PLAY_FEW_PADS_FIRST_THEN_PRESS));
                cx.notify();
            } else if !self.phrases.book.busy() {
                self.edit_phrase(Edit::Recall, window, cx);
            }
        }
    }

    pub(in crate::gpui_app) fn phrase_shortcut(
        &mut self,
        recall: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus_handle.is_focused(window)
            && self.capture_path.is_none()
            && !self.domo.expanded
            && !self.on_air_hold.armed()
            && !self.beginner_practice
            && !self.coach.active
        {
            self.open_phrase_action(recall, window, cx);
            cx.stop_propagation();
        }
    }

    pub(in crate::gpui_app) fn can_review_phrases(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.drawer.is_none()
            && !self.show_splash
            && !self.emergency_cut_latched
            && !self.on_air_hold.armed()
            && !self.workspace.arena.show_shortcuts
            && !self.workspace.arena.show_midi_map
            && self.preflight.is_none()
            && self.pad_properties.is_none()
            && self.column_rename.is_none()
            && self.track_rename_index.is_none()
            && !self.pad_editor_open()
            && !self.phrase_save_pending()
            && !matches!(
                self.workspace.arena.drum.loop_mode(),
                DrumLoopMode::Armed | DrumLoopMode::Recording
            )
    }

    pub(in crate::gpui_app) fn review_phrase_drafts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_review_phrases() {
            return;
        }
        let slots = self.unsaved_phrase_slots();
        if slots == 0 {
            return;
        }
        if !self.editing_phrases() {
            self.toggle_phrases(window, cx);
        }
        if self.phrases.dirty_slots() == 0 {
            self.select_phrase_bank(!self.phrases.book.in_show());
        }
        let active = self.phrases.dirty_slots();
        if active != 0 {
            self.edit_phrase(Edit::Select(active.trailing_zeros() as usize), window, cx);
        }
    }

    fn store_phrase(&mut self, request: Write) {
        let desk = &mut self.phrases;
        if desk.page == Page::Borrow || desk.project != self.workspace.arena.project_generation {
            return;
        }
        let slot = request.slot();
        if slot >= 4
            || desk.book.busy()
            || self.workspace.arena.drum.phrase_protected(slot as u64 + 1)
        {
            return;
        }
        let saved = desk.book.get(slot).is_some();
        let en = self.prefs.english;
        if let Some(err) = desk.book.error().filter(|_| !desk.book.writable()) {
            desk.notify(err.label(en));
            return;
        }
        if slot != desk.slot && (!desk.unused(slot) || matches!(request, Write::Delete(_))) {
            return;
        }
        let value = match request {
            Write::Delete(_) => {
                if !saved {
                    return;
                }
                None
            }
            Write::Save(_) => {
                if slot == desk.slot && !desk.selected().changed {
                    return;
                }
                let Some(draft) = desk.selected().phrase() else {
                    return;
                };
                if !self.workspace.arena.drum.phrase_safe(draft) {
                    desk.notify(crate::msg::get(en, crate::msg::performance::REMOVE_MANUAL_ONLY_HITS_FIRST));
                    return;
                }
                Some(draft.clone())
            }
        };
        if saved && !desk.confirm_write(request, Instant::now()) {
            return;
        }
        if desk.book.in_show() {
            if desk.book.write_show(&mut self.workspace, slot, value) {
                desk.committed(request);
                self.show_phrases_changed();
            } else {
                desk.notify(crate::msg::get(en, crate::msg::performance::SHOW_SLOT_CHANGED_PICK_AGAIN));
            }
            return;
        }
        match desk.book.submit(slot, value) {
            Ok(()) => desk.pending = Some(request),
            Err(err) => desk.notify(err.label(en)),
        }
    }

    fn edit_phrase(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.notify();
        if !window.is_window_active()
            || !self.editing_phrases()
            || !self.phrase_surface_allowed()
            || self.phrases.project != self.workspace.arena.project_generation
        {
            return;
        }
        self.focus_handle.focus(window);
        if matches!(edit, Edit::Dismiss) {
            self.dismiss_phrases();
            return;
        }
        if self.phrases.book.busy() {
            return;
        }
        if !matches!(edit, Edit::Write(_)) {
            self.phrases.confirm = None;
        }
        self.phrases.stroke = None;
        self.phrases.note = None;
        self.release_glide();
        match edit {
            Edit::Glide => {
                self.exit_borrow();
                self.phrases.page = Page::Glide;
                self.phrases.invalidate();
            }
            Edit::Select(i) if i < 4 => {
                self.stop_draft_preview();
                self.phrases.slot = i;
                self.phrases.page = Page::Steps;
                self.phrases.invalidate();
            }
            Edit::Borrow => {
                self.stop_draft_preview();
                self.phrases.source.get_or_insert_with(Box::default);
                self.phrases.page = Page::Borrow;
                self.phrases.invalidate();
                self.sync_source();
            }
            Edit::Back | Edit::Templates | Edit::Variations => {
                self.exit_borrow();
                self.phrases.page = match edit {
                    Edit::Templates => Page::Templates,
                    Edit::Variations => Page::Variations,
                    _ => Page::Steps,
                };
                self.phrases.invalidate();
            }
            Edit::Velocity(v) if [SOFT, MEDIUM, HARD].contains(&v) => self.phrases.ink = v,
            Edit::Bank(show) => self.select_phrase_bank(show),
            Edit::ShowHistory(redo) => {
                if self.phrases.travel_show(&mut self.workspace, redo) {
                    self.show_phrases_changed();
                } else {
                    self.phrases.notify(self.tr(crate::msg::performance::SHOW_SLOT_CHANGED_PICK_AGAIN));
                }
            }
            Edit::Write(write) => self.store_phrase(write),
            Edit::Refresh => {
                if self.phrases.page == Page::Borrow {
                    return;
                }
                if !matches!(
                    self.workspace.arena.drum.loop_mode(),
                    DrumLoopMode::Empty | DrumLoopMode::Stopped
                ) {
                    self.phrases
                        .notify(self.tr(crate::msg::performance::STOP_LOOP_REFRESH));
                    return;
                }
                self.stop_draft_preview();
                match self.phrases.book.reload() {
                    Ok(()) => self.phrases.align_book(),
                    Err(err) => self.phrases.notify(err.label(self.prefs.english)),
                }
            }
            Edit::Audition => {
                if self.gpu.phrase_preview_step().is_some() {
                    self.stop_draft_preview();
                } else if self.may_try_phrase()
                    && self.phrases.prepare_audition()
                    && self
                        .phrases
                        .monitor_phrase()
                        .is_some_and(|draft| self.gpu.audition_phrase(&self.workspace, draft))
                {
                    self.phrases.was_auditioning = true;
                } else {
                    self.phrases.notify(self.tr(crate::msg::performance::CHECK_PICTURE_TRANSITIONS_STROBE_SETTINGS));
                }
            }
            _ => {
                if self.phrases.apply(&self.workspace.arena.drum, edit) {
                    self.phrases.update_draft();
                    self.refresh_draft_preview();
                    if let Edit::Groove { strength, swing } = edit {
                        self.phrases.notify(if swing > 50 {
                            self.tr(crate::msg::performance::SWING_APPLIED_DYNAMICS_HOLDS_RETAINED)
                        } else if strength < 100 {
                            self.tr(crate::msg::performance::MOVED_HALFWAY_BEAT)
                        } else {
                            self.tr(crate::msg::performance::SNAPPED_BEAT_ROLLS_HOLDS_KEPT)
                        });
                    }
                    if let Edit::Route { swap, .. } = edit {
                        self.phrases.notify(if swap {
                            self.tr(crate::msg::performance::ROWS_SWAPPED_TIMING_PRESSURE_KEPT)
                        } else {
                            self.tr(crate::msg::performance::ROW_MOVED_TIMING_PRESSURE_KEPT)
                        });
                    }
                    if matches!(edit, Edit::OtherBank) {
                        self.phrases.notify(self.tr(crate::msg::performance::ADDED_DRAFT_UNDO_AVAILABLE));
                    }
                    if matches!(edit, Edit::Recall) {
                        self.phrases.notify(self.tr(crate::msg::performance::LAST_PERFORMANCE_DRAFT_UNDO_GO_BACK));
                    }
                } else {
                    let msg = match edit {
                        Edit::Preset(_) => self.tr(crate::msg::performance::NO_CHANGE_THESE_PAD_BINDINGS),
                        Edit::Route { .. } => {
                            self.tr(crate::msg::performance::ROWS_MATCH_TARGET_CHANGED)
                        }
                        Edit::Groove { .. } => self.tr(crate::msg::performance::NO_SAFE_TIMING_CHANGE_NEEDED),
                        Edit::Recall if self.phrase_recall_ready() => self.tr(crate::msg::performance::PERFORMANCE_ALREADY_DRAFT),
                        Edit::Recall => self.tr(crate::msg::performance::PLAY_FEW_PAD_HITS_FIRST),
                        Edit::Capture => self.tr(crate::msg::performance::RECORD_LOOP_FIRST_CHECK_IDENTICAL_DRAFT),
                        _ => self.tr(crate::msg::performance::NO_CHANGE_TRY_ANOTHER_GESTURE),
                    };
                    self.phrases.notify(msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_save_as_never_discards_an_empty_slots_undo_or_redo() {
        let mut desk = PhraseDesk::default();
        for i in 0..2 {
            desk.work[i].replace(DrumPhrase::single(1, 2, 70), false);
        }
        desk.work[0].replace(None, false);
        desk.work[1].travel(false);
        desk.align_book();
        assert_eq!(desk.free_slot(), Some(2));
        assert!(desk.work[0].travel(false));
        assert!(desk.work[1].travel(true));
        assert!(desk.work[0].phrase().is_some());
        assert_eq!(desk.work[0].phrase(), desk.work[1].phrase());
    }

    #[test]
    fn recover_is_explicit_undoable_and_not_a_program_or_shelf_command() {
        let mut desk = PhraseDesk::default();
        let mut drum = DrumState::default();
        assert_eq!(desk.dirty_slots(), 0);
        assert!(!desk.apply(&drum, Edit::Recall));
        desk.slot = 2;
        desk.work[2].replace(DrumPhrase::single(2, 6, 100), false);
        desk.update_draft();
        let original = desk.selected().phrase().cloned().unwrap();
        let program = DrumPhrase::single(3, 0, 96).unwrap();
        assert!(drum.launch_phrase(&program, 1, false));
        assert!(drum.launch_phrase(&original, 4, true));
        drum.keyboard(0, 90);
        drum.advance_with_bpm(0.14, 126.);
        drum.keyboard(0, 0);
        let gesture = drum.recall_phrase().unwrap();
        let step = drum.loop_step();
        assert!(desk.apply(&drum, Edit::Recall));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 0b0100);
        assert_eq!(desk.selected().phrase(), Some(&gesture));
        assert!(!desk.apply(&drum, Edit::Recall));
        assert!(desk.apply(&drum, Edit::Undo));
        desk.update_draft();
        assert_eq!(desk.selected().phrase(), Some(&original));
        assert!(desk.book.get(2).is_none());
        assert!(desk.apply(&drum, Edit::Redo));
        desk.update_draft();
        assert_eq!(desk.selected().phrase(), Some(&gesture));
        desk.slot = 0;
        assert!(desk.apply(&drum, Edit::Recall));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 0b0101);
        assert!(desk.apply(&drum, Edit::Empty));
        desk.update_draft();
        assert_eq!(desk.dirty_slots(), 0b0100);
        assert_eq!(drum.active_phrase(), Some(1));
        assert!(drum.matches_phrase(&program));
        assert_eq!(drum.queued_phrase(), Some(4));
        assert!(drum.queued_fill());
        assert_eq!(drum.loop_step(), step);
    }
}
