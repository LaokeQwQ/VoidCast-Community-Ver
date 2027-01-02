//! Buttons submit immutable snapshots. A highlighted draft is not armed
//! for playback. Only a saved slot has a route to the Program player.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transport {
    Start(usize, bool),
    Stop,
    Cancel,
}

fn can_start(drum: &DrumState, slot: usize, fill: bool) -> bool {
    slot < 4
        && !drum.loop_break_held()
        && !drum.phrase_fill_active()
        && drum.queued_phrase().is_none()
        && drum.active_phrase() != Some(slot as u64 + 1)
        && (drum.loop_mode() == DrumLoopMode::Playing
            || (!fill
                && matches!(
                    drum.loop_mode(),
                    DrumLoopMode::Stopped | DrumLoopMode::Empty
                )))
}

// Domo can be a floating card, not a Drawer. Closing it must not be
// required to keep the private editor private. Share this list with the
// normal editor path, including any newly added pad edit shortcuts.
fn hidden_desk_key(editing: bool, key: &str, command: bool) -> bool {
    editing
        && (matches!(key, "enter" | "space" | "[" | "]" | "m" | "delete" | "backspace")
            || (key.len() == 1 && key.as_bytes()[0].is_ascii_digit())
            || (command
                && (PadAction::shortcut(key).is_some()
                    || matches!(key, "s" | "a" | "x" | "y" | "z"))))
}

impl PhraseDesk {
    fn ready(&self, drum: &DrumState, slot: usize, fill: bool) -> bool {
        can_start(drum, slot, fill)
            && self.book.pending() != Some(slot)
            && self.book.get(slot).is_some_and(|p| drum.phrase_safe(p))
    }

    fn start(&mut self, drum: &mut DrumState, slot: usize, fill: bool) -> bool {
        if !self.ready(drum, slot, fill) {
            return false;
        }
        let Some(saved) = self.book.get(slot) else {
            return false;
        };
        let backup = if !fill
            && drum.active_phrase().is_none()
            && !(0..4).any(|i| self.book.get(i).is_some_and(|p| drum.matches_phrase(p)))
        {
            drum.capture_phrase()
        } else {
            None
        };
        if !drum.launch_phrase(saved, slot as u64 + 1, fill) {
            return false;
        }
        if let Some(backup) = backup {
            self.last_take = Some(backup);
        }
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn transport_ready(&self, action: Transport) -> bool {
        let drum = &self.workspace.arena.drum;
        match action {
            Transport::Stop => {
                self.auto_drum.enabled() || LoopAction::Stop.available(drum.loop_mode(), false)
            }
            Transport::Cancel => drum.queued_phrase().is_some() && !drum.phrase_fill_active(),
            Transport::Start(slot, fill) => {
                self.drums_enabled()
                    && self.phrases.project == self.workspace.arena.project_generation
                    && self.phrase_surface_allowed()
                    && !self.workspace.arena.show_test_card
                    && !self.auto_drum.enabled()
                    && !self.on_air_hold.armed()
                    && !self.stage_disconnected
                    && self.picture_warning().is_none()
                    && self.phrases.ready(drum, slot, fill)
            }
        }
    }

    pub(super) fn submit_transport(
        &mut self,
        action: Transport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if matches!(action, Transport::Start(_, _))
            && (!window.is_window_active()
                || (!self.editing_phrases() && !self.phrase_strip_open())
                || self.phrases.project != self.workspace.arena.project_generation)
        {
            return;
        }
        if self.fire_phrase_transport(action) {
            self.focus_handle.focus(window);
            cx.notify();
        }
    }

    // Mouse and hardware share all real playback checks. No slot may
    // use the current draft as a fallback while a write is pending.
    pub(super) fn fire_phrase_transport(&mut self, action: Transport) -> bool {
        if !self.transport_ready(action) {
            return false;
        }
        match action {
            Transport::Stop => {
                self.release_glide();
                self.fence_phrase_control();
                self.stop_auto_drum();
                self.workspace.arena.drum.stop_loop();
            }
            Transport::Cancel => {
                self.fence_phrase_control();
                if !self.workspace.arena.drum.cancel_phrase_change() {
                    return false;
                }
            }
            Transport::Start(slot, fill) => {
                if !self
                    .phrases
                    .start(&mut self.workspace.arena.drum, slot, fill)
                {
                    return false;
                }
                self.pad_desk.confirm = None;
                self.stop_draft_preview();
            }
        }
        self.phrases.confirm = None;
        self.phrases.note = None;
        true
    }

    pub(in crate::gpui_app::drum) fn cancel_phrase_actions(&mut self) {
        self.fence_phrase_control();
        self.stop_draft_preview();
        self.phrases.invalidate();
    }

    pub(in crate::gpui_app) fn phrase_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;
        if self.drawer.is_some()
            || self.show_splash
            || self.pad_editor_open()
            || self.workspace.arena.show_shortcuts
        {
            return false;
        }
        if self.phrases.surface == Surface::Closed {
            return false;
        }
        let command = if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        };
        // Esc still belongs to the popup, and On-Air keeps its normal
        // number keys. Never submit a hidden Studio edit, launch or save.
        if self.domo.expanded || self.coach.active || self.command_surface.is_some() {
            let masked = hidden_desk_key(self.editing_phrases(), key, command && !mods.alt);
            if masked && self.focus_handle.is_focused(window) {
                cx.stop_propagation();
            }
            return masked;
        }
        if !self.focus_handle.is_focused(window) {
            return true;
        }
        if key == "escape" {
            if !ev.is_held {
                if self.phrases.confirm.take().is_none() {
                    self.release_glide();
                    if self.cancel_glide_choice() {
                        // Escape closes only the inline selector first.
                    } else if self.glide_is_live() {
                        self.reset_glide_surface();
                        self.phrases.invalidate();
                    } else if self.editing_phrases() && self.phrases.page != Page::Steps {
                        self.exit_borrow();
                        self.phrases.page = Page::Steps;
                        self.phrases.invalidate();
                    } else {
                        self.dismiss_phrases();
                    }
                }
                self.focus_handle.focus(window);
                cx.notify();
            }
            cx.stop_propagation();
            return true;
        }
        if !self.editing_phrases() {
            return false;
        }
        if matches!(
            key,
            "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11"
        ) {
            // A drawer or F1 is temporary. Only an explicit change of desk
            // leaves the private pad surface.
            return false;
        }
        if command && !mods.alt {
            if self.phrases.page == Page::Borrow && matches!(key, "s" | "z" | "y") {
                if !ev.is_held {
                    self.phrases.notify(self.tr(crate::msg::performance::USE_DRAFT_FIRST_PRESS_ESC_RETURN));
                    cx.notify();
                }
                cx.stop_propagation();
                return true;
            }
            let edit = match key {
                "z" if !mods.shift => Some(Edit::Undo),
                "y" | "z" => Some(Edit::Redo),
                "s" if !mods.shift => self
                    .phrases
                    .shortcut_target()
                    .map(|i| Edit::Write(Write::Save(i))),
                _ => None,
            };
            if let Some(edit) = edit {
                if !ev.is_held {
                    self.edit_phrase(edit, window, cx);
                }
                cx.stop_propagation();
                return true;
            }
            // No hidden clipboard, show writes or track changes while editing.
            if hidden_desk_key(true, key, true) {
                if key == "s" && !ev.is_held {
                    let label = if self.phrases.selected().phrase().is_none() {
                        self.tr(crate::msg::performance::DRAW_HIT_PICK_PRESET_FIRST)
                    } else if !self.phrases.selected().changed {
                        self.tr(if self.phrases.book.in_show() {
                            crate::msg::performance::SHOW_BANK_HINT
                        } else {
                            crate::msg::performance::ALREADY_SAVED_COMPUTER
                        })
                    } else {
                        self.tr(if self.phrases.book.in_show() {
                            crate::msg::performance::CHOOSE_EMPTY_SHOW_SLOT
                        } else {
                            crate::msg::performance::CHOOSE_EMPTY_SLOT_REPLACE_FAVORITE
                        })
                    };
                    self.phrases.notify(label);
                    cx.notify();
                }
                cx.stop_propagation();
                return true;
            }
        }
        // Space/Enter can activate a focused picker item, never an
        // invisible clip. Keep B/F, tap tempo and the pad letters live.
        if hidden_desk_key(true, key, false) {
            if self.focus_handle.is_focused(window) {
                cx.stop_propagation();
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_help_keeps_studio_shortcuts_private_without_stealing_live_controls() {
        for key in ["0", "1", "2", "9", "space", "enter", "[", "]", "m", "delete", "backspace"] {
            assert!(hidden_desk_key(true, key, false));
            assert!(!hidden_desk_key(false, key, false));
        }
        for key in ["s", "i", "c", "v", "d", "x", "z", "y"] {
            assert!(hidden_desk_key(true, key, true));
            assert!(!hidden_desk_key(true, key, false));
            assert!(!hidden_desk_key(false, key, true));
        }
        for key in ["escape", "f12", "f1", "b", "f", "q", "j"] {
            assert!(!hidden_desk_key(true, key, false));
            assert!(!hidden_desk_key(true, key, true));
        }
    }

    #[test]
    fn transport_never_substitutes_a_draft_and_preserves_the_unsaved_take() {
        let temp = tempfile::tempdir().unwrap();
        let mut desk = PhraseDesk::init(PhraseBook::load(temp.path()), 0);
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.keyboard(2, 99);
        drum.advance_with_bpm(0.06, 122.);
        drum.keyboard(2, 0);
        drum.stop_loop();
        let take = drum.capture_phrase().unwrap();
        let saved = DrumPhrase::single(1, 0, 92).unwrap();
        let dirty = DrumPhrase::single(7, 9, 90).unwrap();
        desk.work[0].replace(Some(dirty.clone()), false);
        assert!(!desk.start(&mut drum, 0, false));
        desk.book.submit(0, Some(saved.clone())).unwrap();
        assert!(!desk.start(&mut drum, 0, false));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(done) = desk.book.poll() {
                assert_eq!(done, Ok(0));
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!desk.start(&mut drum, 0, true));
        assert!(desk.start(&mut drum, 0, false));
        assert!(drum.matches_phrase(&saved));
        assert_ne!(drum.capture_phrase(), Some(dirty));
        assert_eq!(desk.last_take, Some(take));
        assert!(!desk.start(&mut drum, 0, false));
    }

    #[test]
    fn shortcut_saves_edits_once_but_does_not_copy_favorites() {
        let mut desk = PhraseDesk::default();
        assert_eq!(desk.shortcut_target(), None);
        let phrase = DrumPhrase::single(0, 1, 90).unwrap();
        desk.work[0].replace(Some(phrase.clone()), false);
        desk.update_draft();
        assert_eq!(desk.shortcut_target(), Some(0));
        desk.work[0].compare(Some(&phrase));
        assert_eq!(desk.shortcut_target(), None);
    }

    #[test]
    fn destructive_confirmation_has_a_target_and_deadline() {
        let mut desk = PhraseDesk::default();
        let start = Instant::now();
        assert!(!desk.confirm_write(Write::Delete(0), start));
        assert!(!desk.confirm_write(Write::Save(0), start));
        assert!(!desk.confirm_write(Write::Save(1), start));
        assert!(!desk.confirm_write(Write::Save(1), start + Duration::from_millis(180)));
        assert!(!desk.confirm_write(Write::Save(1), start + Duration::from_secs(5)));
        assert!(desk.confirm_write(Write::Save(1), start + Duration::from_secs(6)));
        assert!(!desk.confirm_write(Write::Delete(1), start));
        desk.invalidate();
        assert!(!desk.confirm_write(Write::Delete(1), start));
    }
}
