//! Borrow a rhythm without routing sound, changing the desk tempo or
//! launching a pad. All measurements are transient; only an explicit
//! "Use draft" crosses from the source panel into the editor's undo stack.
use super::*;
use crate::preferences::AudioInputSource;
use arrange::{Plan, Style};
use listen::{Listener, Window4};
use std::sync::Arc;

mod arrange;
mod listen;
#[cfg(any(windows, target_os = "macos"))]
mod local;
mod panel;
mod ribbon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Audio,
    Pick,
    Live,
    Hold,
    Lane(usize),
    Solo(usize),
    Style(Style),
    Print,
    Compare(bool),
    #[cfg(any(windows, target_os = "macos"))]
    Page(bool),
    #[cfg(any(windows, target_os = "macos"))]
    Bar(usize),
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Signal {
    #[default]
    Missing,
    Muted,
    Listening,
    Waiting,
}

pub(super) struct Session {
    live: Listener,
    input: Option<AudioInputSource>,
    signal: Signal,
    pinned: Option<Window4>,
    mask: u8,
    style: Style,
    audition: Candidate,
    original: bool,
    picker: Option<Arc<()>>,
    #[cfg(any(windows, target_os = "macos"))]
    file: Option<local::File>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            live: Listener::default(),
            input: None,
            signal: Signal::Missing,
            pinned: None,
            mask: 15,
            style: Style::Follow,
            audition: Candidate::default(),
            original: false,
            picker: None,
            #[cfg(any(windows, target_os = "macos"))]
            file: None,
        }
    }
}
// Never build a fresh player, snapshot or tick vector on a repaint.
// A patch can change independently of the song, including pad gain.
#[derive(Default)]
struct Candidate {
    seen: Option<(Window4, u8, Style)>,
    bank: [(Option<u8>, u16); DRUM_PADS.len()],
    plan: Plan,
    phrase: Option<DrumPhrase>,
}

impl Session {
    fn arrange(&mut self, drum: &DrumState) {
        let Some(bar) = self.bar().filter(|bar| bar.progress == 16) else {
            self.audition = Candidate::default();
            self.original = false;
            return;
        };
        let key = Some((bar, self.mask, self.style));
        let bank = std::array::from_fn(|i| {
            (
                super::super::phrase_presets::voice(drum, i),
                drum.config(i).strength,
            )
        });
        if self.audition.seen == key && self.audition.bank == bank {
            return;
        }
        let plan = Plan::from_window(bar, self.mask, self.style);
        if self.audition.plan != plan || self.audition.bank != bank {
            self.audition.phrase = plan.build(drum);
        }
        self.audition.seen = key;
        self.audition.plan = plan;
        self.audition.bank = bank;
        if self.audition.phrase.is_none() {
            self.original = false;
        }
    }
    fn freeze_view(&mut self) -> bool {
        if self.audition.phrase.is_none() || self.is_waiting() {
            return false;
        }
        if !self.file_mode() && self.pinned.is_none() {
            let Some((bar, _, _)) = self.audition.seen else {
                return false;
            };
            self.pinned = Some(bar);
            self.reset_live();
        }
        true
    }
    pub(super) fn hint(&self, en: bool) -> &'static str {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(file) = self.file.as_ref() {
            if file.busy() {
                return crate::msg::get(en, crate::msg::performance::ONLY_SELECTION_ANALYZED);
            }
            if file.error.is_some() {
                return crate::msg::get(en, crate::msg::performance::SWITCH_SECTIONS_CHOOSE_DIFFERENT_FILE_DRAFT);
            }
        }
        if self.original {
            return crate::msg::get(en, crate::msg::performance::ORIGINAL_DRAFT_SWITCH_BORROW_USE_NEW);
        }
        if self.audition.plan.count() > 0 && self.audition.phrase.is_none() {
            return crate::msg::get(en, crate::msg::performance::NO_AUTOMATIC_FX_AVAILABLE_CHECK_PAD);
        }
        let (zh, eng) = if !self.file_mode()
            && self.pinned.is_none()
            && self.signal != Signal::Listening
        {
            crate::msg::performance::ONLY_ACCENTS_STRENGTH_TURN_FOUR_BEATS
        } else if self.file_mode() {
            crate::msg::performance::PICK_BAR_RIGHT_CLICK_SOLO_PREVIEW
        } else {
            crate::msg::performance::CLICK_MUTE_RIGHT_CLICK_SOLO_PREVIEW
        };
        if en { eng } else { zh }
    }

    fn reset_live(&mut self) {
        self.live = Listener::default();
        self.input = None;
        self.signal = Signal::Missing;
    }

    fn bar(&self) -> Option<Window4> {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(file) = &self.file {
            return Some(file.current()?.bar);
        }
        self.pinned.or_else(|| self.live.snapshot())
    }

    fn file_mode(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.file.is_some() {
            return true;
        }
        false
    }

    fn is_waiting(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.file.as_ref().is_some_and(local::File::busy) {
            return true;
        }
        self.picker.is_some()
    }

    fn set_lane(&mut self, lane: usize) {
        if lane < 4 {
            let next = self.mask ^ (1 << lane);
            // Another click on the last isolated lane restores the full mix.
            self.mask = if next == 0 { 15 } else { next };
        }
    }

    fn start_live(&mut self) {
        self.original = false;
        self.audition = Candidate::default();
        self.reset_live();
        self.pinned = None;
        self.picker = None;
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.file = None;
        }
    }
}

impl PhraseDesk {
    pub(super) fn monitor_phrase(&self) -> Option<&DrumPhrase> {
        if self.page == Page::Borrow {
            let s = self.source.as_deref()?;
            if s.is_waiting() {
                return None;
            }
            let proposal = s.audition.phrase.as_ref()?;
            if !s.original {
                return Some(proposal);
            }
        }
        self.selected().phrase()
    }
    pub(super) fn prepare_audition(&mut self) -> bool {
        self.page != Page::Borrow || self.source.as_deref_mut().is_some_and(Session::freeze_view)
    }
    pub(super) fn viewing_original(&self) -> bool {
        self.page == Page::Borrow && self.source.as_ref().is_some_and(|s| s.original)
    }
    pub(super) fn leave_source(&mut self) {
        let Some(b) = &mut self.source else {
            return;
        };
        if b.is_waiting() || (b.pinned.is_none() && !b.file_mode()) {
            self.source = None;
        } else {
            b.original = false;
            if b.input.is_some() || b.signal != Signal::Missing {
                b.reset_live();
            }
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn sync_source(&mut self) {
        self.sample_source();
        if self.phrases.page == Page::Borrow {
            if let Some(s) = self.phrases.source.as_deref_mut() {
                s.arrange(&self.workspace.arena.drum);
            }
        }
    }
    fn sample_source(&mut self) {
        let desk = &mut self.phrases;
        if desk.page != Page::Borrow {
            desk.leave_source();
            return;
        }
        let Some(s) = desk.source.as_deref_mut() else {
            return;
        };
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(file) = s.file.as_mut() {
            file.poll();
            return;
        }
        if s.pinned.is_some() {
            return;
        }
        if !self.desk_active
            || s.picker.is_some()
            || self.domo.expanded
            || self.command_surface.is_some()
            || self.capture_path.is_some()
        {
            s.reset_live();
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            let host = &self.network_panel.audio;
            if host.warm() || host.source().is_none() {
                s.reset_live();
                return;
            }
            if s.input.as_ref() != host.source() {
                s.reset_live();
                s.input = host.source().cloned();
            }
            let response = self.workspace.arena.beat_response;
            if response.sensitivity == 0 {
                s.live = Listener::default();
                s.signal = Signal::Muted;
            } else if let Some((raw, at)) = host.phrase_sample() {
                // Use the same tempo as the player, including a deliberate
                // half/double setting or a calibrated external clock.
                s.signal = Signal::Listening;
                s.live.sample(&raw, at, response, self.workspace.arena.bpm);
            } else {
                s.live = Listener::default();
                s.signal = Signal::Waiting;
            }
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn pick_rhythm(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.phrases.source.as_mut() else {
            return;
        };
        if s.is_waiting() {
            return;
        }
        // The native dialog can temporarily deactivate the window. A late
        // reply may return only to this exact session in this same show.
        let token = Arc::new(());
        let project = self.workspace.arena.project_generation;
        s.picker = Some(token.clone());
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.tr(crate::msg::performance::CHOOSE_AUDIO_VIDEO).into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut v| v.pop());
            let _ = this.update(cx, |view, cx| {
                if !view.editing_phrases()
                    || view.phrases.page != Page::Borrow
                    || view.workspace.arena.project_generation != project
                {
                    return;
                }
                let allowed = view.phrase_surface_allowed();
                let Some(s) = view.phrases.source.as_mut() else {
                    return;
                };
                if !s
                    .picker
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(&token, active))
                {
                    return;
                }
                s.picker = None;
                if let Some(path) = picked.filter(|_| allowed) {
                    s.start_live();
                    s.file = Some(local::File::open(path, view.workspace.arena.bpm));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn use_rhythm(
        &mut self,
        action: Control,
        seen: Option<Window4>,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if !window.is_window_active()
            || !self.editing_phrases()
            || !self.phrase_surface_allowed()
            || self.phrases.book.busy()
            || self.phrases.page != Page::Borrow
            || self.phrases.revision != revision
            || self.phrases.project != self.workspace.arena.project_generation
        {
            return;
        }
        let Some(s) = self.phrases.source.as_mut() else {
            return;
        };
        if s.picker.is_some() {
            return;
        }
        let busy = s.is_waiting();
        if busy && action != Control::Live {
            return;
        }
        self.focus_handle.focus(window);
        self.phrases.note = None;
        cx.notify();
        if !matches!(action, Control::Compare(_) | Control::Print) {
            s.original = false;
        }
        match action {
            Control::Compare(original) => {
                if (original && self.phrases.work[self.phrases.slot].phrase().is_none())
                    || !s.freeze_view()
                {
                    return;
                }
                s.original = original;
            }
            Control::Live => s.start_live(),
            Control::Lane(i) => s.set_lane(i),
            Control::Solo(i) if i < 4 => s.mask = if s.mask == 1 << i { 15 } else { 1 << i },
            Control::Style(style) => s.style = style,
            Control::Hold if !s.file_mode() => {
                if s.pinned.is_some() {
                    s.start_live();
                } else if let Some(ready) = seen.filter(|v| v.progress == 16 && s.bar().is_some()) {
                    s.pinned = Some(ready);
                    s.reset_live();
                }
            }
            Control::Audio => {
                self.stop_draft_preview();
                self.show_drawer(Some(Drawer::Network), window, cx);
                return;
            }
            #[cfg(any(windows, target_os = "macos"))]
            Control::Pick => {
                self.stop_draft_preview();
                self.pick_rhythm(cx);
                return;
            }
            #[cfg(any(windows, target_os = "macos"))]
            Control::Page(forward) => {
                if let Some(f) = s.file.as_mut() {
                    f.step(forward, self.workspace.arena.bpm);
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            Control::Bar(i) => {
                if let Some(f) = s.file.as_mut() {
                    if f.reading.as_ref().is_some_and(|v| i < v.sections.len()) {
                        f.selection = i;
                    }
                }
            }
            Control::Print => {
                // Accept the picture of the rhythm the operator saw, not
                // whichever attack arrived during the click itself.
                let Some(bar) = seen.filter(|v| v.progress == 16 && s.bar().is_some()) else {
                    return;
                };
                if s.original
                    || !s
                        .audition
                        .seen
                        .is_some_and(|(_, mask, style)| mask == s.mask && style == s.style)
                {
                    return;
                }
                let Some(draft) =
                    Plan::from_window(bar, s.mask, s.style).build(&self.workspace.arena.drum)
                else {
                    self.phrases
                        .notify(self.tr(crate::msg::performance::NO_AVAILABLE_FX_ACCENTS));
                    return;
                };
                if !s.file_mode() {
                    s.pinned = Some(bar);
                    s.reset_live();
                }
                let slot = self.phrases.slot;
                let changed = self.phrases.work[slot].replace(Some(draft), false);
                self.phrases.update_draft();
                self.refresh_draft_preview();
                self.phrases.notify(if changed {
                    self.tr(crate::msg::performance::DRAFT_UPDATED_UNDO_RESTORES_ORIGINAL)
                } else {
                    self.tr(crate::msg::performance::DRAFT_ALREADY_MATCHES_RHYTHM)
                });
                return;
            }
            _ => return,
        }
        if let Some(s) = self.phrases.source.as_mut() {
            s.arrange(&self.workspace.arena.drum);
        }
        self.refresh_draft_preview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_does_not_replace_draft_and_an_empty_proposal_cannot_preview_the_old_take() {
        let mut desk = PhraseDesk {
            page: Page::Borrow,
            source: Some(Box::default()),
            ..Default::default()
        };
        let drum = DrumState::default();
        let original = DrumPhrase::single(3, 7, 61).unwrap();
        desk.work[0] = Draft::from_saved(Some(&original));
        assert!(desk.monitor_phrase().is_none());
        assert!(!desk.prepare_audition());
        let mut bar = Window4 {
            progress: 16,
            bpm10: 1200,
            ..Default::default()
        };
        bar.lanes[0][1] = 117;
        let s = desk.source.as_mut().unwrap();
        s.pinned = Some(bar);
        s.arrange(&drum);
        let proposed = desk.monitor_phrase().unwrap().clone();
        assert_ne!(proposed, original);
        assert!(desk.prepare_audition());
        desk.source.as_mut().unwrap().original = true;
        assert_eq!(desk.monitor_phrase(), Some(&original));
        desk.source.as_mut().unwrap().original = false;
        assert_eq!(desk.monitor_phrase(), Some(&proposed));
        let s = desk.source.as_mut().unwrap();
        s.style = Style::Answer;
        s.arrange(&drum);
        assert_ne!(desk.monitor_phrase(), Some(&proposed));
        let s = desk.source.as_mut().unwrap();
        s.mask = 2;
        s.arrange(&drum);
        assert!(desk.monitor_phrase().is_none());
        assert_eq!(desk.selected().phrase(), Some(&original));
        assert!(!desk.selected().can_undo());
        desk.page = Page::Steps;
        assert_eq!(desk.monitor_phrase(), Some(&original));
    }
    #[test]
    fn one_lane_can_solo_and_another_tap_restores_all_without_an_empty_source() {
        let mut s = Session::default();
        for i in [1, 2, 3] {
            s.set_lane(i);
        }
        assert_eq!(s.mask, 1);
        s.set_lane(7);
        assert_eq!(s.mask, 1);
        s.set_lane(0);
        assert_eq!(s.mask, 15);
    }
    #[test]
    fn exiting_source_keeps_only_an_explicit_choice_inside_the_editor() {
        let mut desk = PhraseDesk {
            source: Some(Box::default()),
            ..Default::default()
        };
        desk.leave_source();
        assert!(desk.source.is_none());
        let bar = Window4 {
            lanes: [[65; 16]; 4],
            progress: 16,
            bpm10: 960,
        };
        desk.source = Some(Box::new(Session {
            pinned: Some(bar),
            ..Default::default()
        }));
        desk.leave_source();
        assert_eq!(desk.source.as_ref().unwrap().bar(), Some(bar));
        desk.source.as_mut().unwrap().start_live();
        assert_eq!(desk.source.as_ref().unwrap().bar(), None);
    }
}
