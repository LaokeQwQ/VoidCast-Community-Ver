//! Close, reset and project replacement safety. Compare only on explicit actions
//! or low-rate status sampling (show drawer/opt-in tally), not on every redraw.
use super::on_air::Sessions;
use super::*;
use crate::show_file::{EditKey, edit_key, pending_fx};

/// A new fader edit or clip replacement between clicks revokes consent,
/// even if the replacement would still affect the same number of slots.
pub(super) struct Confirmation<T> {
    action: T,
    key: Option<EditKey>,
    at: Instant,
}

impl<T: PartialEq> Confirmation<T> {
    pub(super) fn armed(&self, action: &T) -> bool {
        &self.action == action && self.at.elapsed() < Duration::from_secs(10)
    }
    pub(super) fn accept(slot: &mut Option<Self>, action: T, ws: &StudioWorkspace) -> bool {
        let key = edit_key(ws).ok();
        if slot
            .take()
            .is_some_and(|prior| prior.armed(&action) && key == prior.key)
        {
            return true;
        }
        *slot = Some(Self {
            action,
            key,
            at: Instant::now(),
        });
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Intent {
    /// Unsaved phrase drafts in either bank (A–D), not part of EditKey.
    Quit(u8),
    Reset,
}

impl Intent {
    fn draft_labels(self) -> Option<String> {
        match self {
            Self::Reset | Self::Quit(0) => None,
            Self::Quit(mask) => Some(
                ["A", "B", "C", "D"]
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, letter)| (mask & (1 << i) != 0).then_some(letter))
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
        }
    }
}

struct Review {
    intent: Intent,
    key: Option<EditKey>,
    sessions: Sessions,
    dirty: bool,
}

impl Review {
    fn accepts_drafts(&self, current: u8) -> bool {
        self.intent == Intent::Reset || self.intent == Intent::Quit(current)
    }

    fn valid_for(&self, ws: &StudioWorkspace, sessions: Sessions) -> bool {
        self.sessions == sessions && self.key == edit_key(ws).ok() && !pending_fx(ws)
    }
}

#[derive(Default)]
pub(super) struct ShowGuard {
    saved: Option<EditKey>,
    review: Option<Review>,
    observed: Option<Instant>,
    dirty: bool,
    #[cfg(windows)]
    pub(super) targets_changed: bool,
}

impl ShowGuard {
    pub(super) fn loaded(&mut self, ws: &StudioWorkspace) {
        *self = Self {
            saved: edit_key(ws).ok(),
            ..Default::default()
        };
        self.dirty = self.saved.is_none() || pending_fx(ws);
    }
    pub(super) fn detached(&mut self) {
        *self = Self {
            dirty: true,
            ..Default::default()
        };
    }
    pub(super) fn saved(&mut self, submitted: EditKey, ws: &StudioWorkspace) {
        self.saved = Some(submitted);
        self.observe(ws, true);
    }
    fn changed(&self, key: &Option<EditKey>) -> bool {
        key.is_none() || *key != self.saved
    }
    pub(super) fn saved_key(&self, key: &EditKey) -> bool {
        self.saved.as_ref() == Some(key)
    }
    pub(super) fn dirty(&self) -> bool {
        self.dirty
    }
    pub(super) fn observe(&mut self, ws: &StudioWorkspace, force: bool) {
        if !force
            && self
                .observed
                .is_some_and(|t| t.elapsed() < Duration::from_millis(750))
        {
            return;
        }
        let key = edit_key(ws).ok();
        self.dirty = pending_fx(ws) || self.changed(&key);
        #[cfg(windows)]
        {
            self.targets_changed = !self
                .saved
                .as_ref()
                .zip(key.as_ref())
                .is_some_and(|(saved, live)| saved.same_targets(live));
        }
        self.observed = Some(Instant::now());
    }
    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn cancel(&mut self) {
        self.review = None;
    }
    fn needs_review(&mut self, intent: Intent, ws: &StudioWorkspace, sessions: Sessions) -> bool {
        let key = edit_key(ws).ok();
        self.dirty = self.changed(&key) || pending_fx(ws);
        // Only a clean quit without outputs or local drafts can skip review.
        self.review = (intent != Intent::Quit(0) || self.dirty || sessions != Sessions::default())
            .then_some(Review {
                intent,
                key,
                sessions,
                dirty: self.dirty,
            });
        self.reviewing()
    }
}

impl VoidCastStudioView {
    /// Guard every committing branch again, including async picker callbacks.
    pub(super) fn show_action_allowed(&mut self, replace: bool, cx: &mut Context<Self>) -> bool {
        let reason = if self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.show_guard.reviewing()
        {
            self.tr(crate::msg::show_guard::RETURN_STUDIO_FINISH_OPEN_CONFIRMATION_FIRST)
        } else if replace && self.show_panel.bundle.active() {
            self.tr(crate::msg::bundle::WAIT)
        } else if self.show_panel.busy() {
            self.tr(crate::msg::show_guard::WAIT_SHOW_OPERATION_FINISH)
        } else if self.conversions.pending_trim_update() {
            self.tr(crate::msg::show_guard::F10_TRIMMING_PLACE_WAITING_PLAYBACK_STOP)
        } else if pending_fx(&self.workspace) {
            self.tr(crate::msg::show_guard::THERE_ARE_UNSAVED_FX_PREVIEW_APPLY)
        } else if replace && self.has_outputs() {
            self.tr(crate::msg::show_guard::STOP_STAGE_NDI_SPOUT_OUTPUTS_BEFORE)
        } else if replace && self.workspace.arena.take_active {
            self.tr(crate::msg::show_guard::WAIT_TAKE_FINISH)
        } else {
            return true;
        };
        self.show_panel.reset_confirmation();
        self.resolume_import.reset_confirmation();
        self.flash(reason);
        cx.notify();
        false
    }

    pub(super) fn reset_show_transients(&mut self) {
        self.auto_reset();
        self.recovery.retire();
        self.auto_editor = Default::default();
        self.lyric_editor.cancel_import();
        self.recommendations.reset_show();
        self.picture_guard.reset();
        self.stop_auto_drum();
        self.close_pad_editor();
        self.workspace.arena.drum.clear();
        self.reset_show_phrases();
        self.workspace.arena.audio_reaction = None;
        // A partial import can keep unrelated layers. Eject their old audio
        // request too, otherwise unbypassing one would reopen a stale device.
        #[cfg(any(windows, target_os = "macos"))]
        self.stop_audio_input();
        self.network_panel.stop_all_inputs(&mut self.gpu);
        self.cancel_safety_gesture();
        self.output_delay.clear();
        self.workspace.arena.blackout |= self.emergency_cut_latched;
        self.track_rename_index = None;
        self.column_rename = None;
        self.fx_scope = FxScope::Composition;
        self.stop_click_monitor();
        self.disconnect_dj_link();
        self.reset_audio_follow();
        self.tap_times.clear();
        self.pad_clipboard = Default::default();
        self.pad_properties = None;
        self.fx_browser = Default::default();
        self.midi_router.cancel_learn();
        self.last_media_error = None;
    }

    fn request_review(&mut self, intent: Intent, cx: &mut Context<Self>) -> bool {
        if self.show_guard.reviewing() {
            return true;
        }
        self.cancel_safety_gesture();
        self.preflight = None;
        self.show_panel.reset_confirmation();
        self.resolume_import.reset_confirmation();
        if self.workspace.mode == StudioMode::OnAir {
            self.flash(self.tr(crate::msg::show_guard::AIR_LOCKED_HOLD_BACK_STUDIO_THEN));
            cx.notify();
            return true;
        }
        if matches!(intent, Intent::Quit(_)) && self.conversions.running() {
            self.flash(self.tr(crate::msg::show_guard::STOP_CONVERSION_F10_WAIT_FINISH_BEFORE));
            cx.notify();
            return true;
        }
        if !self.show_action_allowed(intent == Intent::Reset, cx)
            || (intent == Intent::Reset && !self.can_replace_phrase_desk(cx))
        {
            return true;
        }
        // Don't ask to discard a draft while it is still being saved.
        if matches!(intent, Intent::Quit(_)) && self.save_blocks_quit(cx) {
            return true;
        }
        let sessions = self.output_sessions();
        let review = self
            .show_guard
            .needs_review(intent, &self.workspace, sessions);
        cx.notify();
        review
    }

    fn save_blocks_quit(&mut self, cx: &mut Context<Self>) -> bool {
        let message = if self.show_panel.bundle.active() {
            self.tr(crate::msg::bundle::WAIT)
        } else if self.phrase_save_pending() {
            self.tr(crate::msg::show_guard::SAVING_PHRASE_TRY_AGAIN_MOMENT)
        } else if self.exchange.writing() {
            self.tr(crate::msg::show_guard::LIBRARY_SAVE_PROGRESS_QUIT_AFTER_FINISHES)
        } else if self.fx_shelf.writing() {
            self.tr(crate::msg::show_guard::PRESET_SAVE_PROGRESS_QUIT_AFTER_FINISHES)
        } else {
            return false;
        };
        self.flash(message);
        cx.notify();
        true
    }

    fn preferences_block_quit(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some((zh, en)) = self.recommendations.exit_notice(Instant::now()) {
            self.flash(self.t(zh, en));
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn allow_studio_close(&mut self, cx: &mut Context<Self>) -> bool {
        let intent = Intent::Quit(self.unsaved_phrase_slots());
        if self.request_review(intent, cx) || self.preferences_block_quit(cx) {
            return false;
        }
        self.stage_output.close();
        self.network_panel.stop_all_inputs(&mut self.gpu);
        self.recovery.retire();
        true
    }
    pub(super) fn request_show_reset(&mut self, cx: &mut Context<Self>) {
        self.request_review(Intent::Reset, cx);
    }

    fn confirm_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.show_guard.review.take() else {
            return;
        };
        cx.notify();
        if !self.show_action_allowed(review.intent == Intent::Reset, cx)
            || (review.intent == Intent::Reset && !self.can_replace_phrase_desk(cx))
        {
            return;
        }
        if !review.valid_for(&self.workspace, self.output_sessions())
            || (matches!(review.intent, Intent::Quit(_)) && self.conversions.running())
        {
            self.flash(self.tr(crate::msg::show_guard::SHOW_CONVERSION_OUTPUTS_CHANGED_ACTION_CANCELLED));
            return;
        }
        match review.intent {
            Intent::Quit(_) => {
                if self.save_blocks_quit(cx) {
                    return;
                }
                if !review.accepts_drafts(self.unsaved_phrase_slots()) {
                    self.flash(self.tr(crate::msg::show_guard::PHRASE_DRAFTS_CHANGED_REVIEW_THEM_BEFORE));
                    return;
                }
                if self.preferences_block_quit(cx) {
                    return;
                }
                self.network_panel.emergency_stop_outputs();
                self.stage_output.close();
                self.network_panel.stop_all_inputs(&mut self.gpu);
                self.recovery.retire();
                window.remove_window();
            }
            Intent::Reset => {
                let resolution = self.workspace.arena.program_size();
                let blackout = self.workspace.arena.blackout;
                if let Err(error) = self.workspace.reset_composition() {
                    self.flash(error.to_string());
                    return;
                }
                self.workspace.set_program_size(resolution);
                self.workspace.arena.blackout = blackout;
                self.workspace.arena.show_dj_booth = self.prefs.arrangement().booth;
                self.show_panel = Default::default();
                self.reset_show_transients();
                self.gpu.reset_media();
                self.gpu.sync_workspace_media(&self.workspace);
                self.show_guard.loaded(&self.workspace);
                self.show_drawer(None, window, cx);
                self.flash(self.tr(crate::msg::show_guard::STARTER_COMPOSITION_RESTORED_PREVIOUS_SHOW_FILE));
            }
        }
    }

    pub(super) fn render_show_review(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let Some(review) = self.show_guard.review.as_ref() else {
            return div().id("no-show-review");
        };
        let p = self.theme.palette;
        let quitting = matches!(review.intent, Intent::Quit(_));
        let drafts = review.intent.draft_labels();
        let outputs = review.sessions != Sessions::default();
        let title = if quitting {
            self.tr(crate::msg::show_guard::QUIT_STUDIO)
        } else {
            self.tr(crate::msg::show_guard::RESET_COMPOSITION_2)
        };
        let commit = if !quitting {
            self.tr(crate::msg::show_guard::RESET_COMPOSITION)
        } else if drafts.is_some() && outputs {
            self.tr(crate::msg::show_guard::STOP_OUTPUTS_DISCARD_QUIT)
        } else if drafts.is_some() && review.dirty {
            self.tr(crate::msg::show_guard::DISCARD_CHANGES_QUIT)
        } else if drafts.is_some() {
            self.tr(crate::msg::show_guard::DISCARD_DRAFTS_QUIT)
        } else if outputs {
            self.tr(crate::msg::show_guard::STOP_OUTPUTS_QUIT)
        } else {
            self.tr(crate::msg::show_guard::DISCARD_QUIT)
        };
        let mut card = v_flex()
            .w(px(520.))
            .max_w(px((self.window_size.0 - 42.).max(280.)))
            .p(px(22.))
            .gap(px(14.))
            .rounded(px(12.))
            .shadow_lg()
            .border_1()
            .border_color(to_gpui_rgb(p.arena_control_hover()))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            );
        if review.dirty {
            card = card.child(
                self.body_text(self.tr(crate::msg::show_guard::CONTINUING_WILL_DISCARD_UNSAVED_CHANGES_SHOW))
                .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if let Some(slots) = &drafts {
            card = card.child(
                v_flex()
                    .w_full()
                    .gap(px(5.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(to_gpui_hsla_alpha(p.arena_amber(), 0.09))
                    .child(
                        self.heading(format!(
                            "{}  {slots}",
                            self.tr(crate::msg::show_guard::UNSAVED_PHRASE_DRAFTS)
                        ))
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                    )
                    .child(
                        self.body_text(self.tr(crate::msg::show_guard::DRAFTS_ARENT_SAVED_SHOW_SAVE_THEM))
                        .text_color(to_gpui_rgb(p.arena_text())),
                    ),
            );
        }
        if outputs {
            card = card.child(self.body_text(self.output_tally())).child(
                self.body_text(self.tr(crate::msg::show_guard::QUITTING_IMMEDIATELY_STOPS_ALL_EXTERNAL_VIDEO))
                .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if !quitting {
            card=card.child(self.body_text(self.tr(crate::msg::show_guard::STOPS_PLAYBACK_CLEARS_ALL_DECKS_RESTORES)));
        }
        let mut buttons = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .child(
                self.keycap(
                    "cancel-show-review",
                    self.tr(crate::msg::shared::CANCEL_ESC),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_guard.cancel();
                    this.focus_handle.focus(window);
                    cx.notify();
                })),
            );
        if drafts.is_some() && self.can_review_phrases() {
            buttons = buttons.child(
                self.keycap(
                    "review-phrase-drafts",
                    self.tr(crate::msg::show_guard::VIEW_DRAFTS),
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_guard.cancel();
                    this.focus_handle.focus(window);
                    this.review_phrase_drafts(window, cx);
                    cx.notify();
                })),
            );
        }
        if review.dirty {
            buttons = buttons.child(
                self.keycap(
                    "save-before-leaving",
                    if drafts.is_some() {
                        self.tr(crate::msg::show_guard::SAVE_SHOW)
                    } else {
                        self.tr(crate::msg::show_guard::REVIEW_SAVE)
                    },
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.show_guard.cancel();
                    this.show_drawer(Some(Drawer::Shows), window, cx);
                })),
            );
        }
        buttons = buttons.child(div().flex_1()).child(
            self.keycap("commit-show-review", commit, false)
                .text_color(to_gpui_rgb(p.destructive_foreground))
                .bg(to_gpui_rgb(p.arena_red()))
                .on_click(cx.listener(|this, _, window, cx| this.confirm_review(window, cx))),
        );
        h_flex()
            .id("show-review")
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(to_gpui_hsla_alpha(Color::hex(0x050708), 0.74))
            .child(card.child(buttons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dirty_close_and_reset_require_explicit_consent_even_if_not_yet_named() {
        let mut ws = StudioWorkspace::new();
        ws.apply_default_scene();
        let mut state = ShowGuard::default();
        state.loaded(&ws);
        assert!(!state.needs_review(Intent::Quit(0), &ws, Sessions::default()));
        assert!(state.needs_review(Intent::Reset, &ws, Sessions::default()));
        state.cancel();
        ws.arena.master_opacity = 0.41;
        assert!(state.needs_review(Intent::Quit(0), &ws, Sessions::default()));
        assert!(
            state
                .review
                .as_ref()
                .unwrap()
                .valid_for(&ws, Sessions::default())
        );
        ws.arena.master_opacity = 0.42;
        assert!(
            !state
                .review
                .as_ref()
                .unwrap()
                .valid_for(&ws, Sessions::default())
        );
        state.detached();
        assert!(state.needs_review(Intent::Quit(0), &ws, Sessions::default()));
    }
    #[cfg(windows)]
    #[test]
    fn target_guard_tracks_slot_identity_not_live_mixer_or_titles() {
        let mut state = ShowGuard::default();
        let mut ws = StudioWorkspace::new();
        ws.apply_default_scene();
        state.loaded(&ws);
        ws.arena.master_opacity = 0.6;
        ws.clip_matrix.slot_mut(0, 0).unwrap().label = "Renamed".into();
        state.observe(&ws, true);
        assert!(state.dirty() && !state.targets_changed);
        let original = ws.clip_matrix.slot(0, 0).unwrap().shader_kind.unwrap();
        let submitted = edit_key(&ws).unwrap();
        ws.clip_matrix.slot_mut(0, 0).unwrap().shader_kind = Some((original + 1) % 12);
        state.saved(submitted, &ws);
        assert!(state.targets_changed);
        ws.clip_matrix.slot_mut(0, 0).unwrap().shader_kind = Some(original);
        state.observe(&ws, true);
        assert!(!state.targets_changed);
        ws.clear_slot(0, 0).unwrap();
        state.observe(&ws, true);
        assert!(state.targets_changed);
        state.detached();
        state.observe(&ws, true);
        assert!(state.targets_changed);
    }

    #[test]
    fn save_uses_submitted_snapshot_not_the_later_visible_one() {
        let mut state = ShowGuard::default();
        let mut ws = StudioWorkspace::new();
        let submitted = edit_key(&ws).unwrap();
        let before = ws.arena.master_opacity;
        ws.arena.master_opacity = 0.31;
        state.saved(submitted, &ws);
        assert!(state.dirty());
        ws.arena.master_opacity = before;
        state.observe(&ws, true);
        assert!(!state.dirty());
        ws.arena.master_opacity = f32::NAN;
        state.loaded(&ws);
        assert!(state.dirty());
        assert!(state.needs_review(Intent::Quit(0), &ws, Sessions::default()));
    }
    #[test]
    fn replacement_approval_requires_same_edit_same_target_and_fresh_click() {
        let mut ws = StudioWorkspace::new();
        let mut slot = None;
        assert!(!Confirmation::accept(&mut slot, 1, &ws));
        assert!(!Confirmation::accept(&mut slot, 2, &ws));
        ws.arena.bpm = 135.;
        assert!(!Confirmation::accept(&mut slot, 2, &ws));
        slot.as_mut().unwrap().at = Instant::now() - Duration::from_secs(11);
        assert!(!Confirmation::accept(&mut slot, 2, &ws));
        assert!(Confirmation::accept(&mut slot, 2, &ws));
        assert!(slot.is_none());
    }

    #[test]
    fn local_phrase_drafts_need_quit_consent_but_never_dirty_the_show() {
        let mut guard = ShowGuard::default();
        let ws = StudioWorkspace::new();
        guard.loaded(&ws);
        let sessions = Sessions::default();
        assert!(guard.needs_review(Intent::Quit(0b1010), &ws, sessions));
        assert!(!guard.dirty());
        let review = guard.review.as_ref().unwrap();
        assert_eq!(review.intent.draft_labels().as_deref(), Some("B · D"));
        assert!(!review.dirty);
        assert!(review.accepts_drafts(0b1010));
        assert!(!review.accepts_drafts(0b0101));
        assert!(!review.accepts_drafts(0));
        guard.cancel();
        assert!(!guard.reviewing());
        assert!(guard.needs_review(Intent::Quit(0b1010), &ws, sessions));
        guard.cancel();
        assert!(!guard.needs_review(Intent::Quit(0), &ws, sessions));
        assert!(guard.needs_review(Intent::Reset, &ws, sessions));
        let reset = guard.review.as_ref().unwrap();
        assert_eq!(reset.intent.draft_labels(), None);
        assert!(reset.accepts_drafts(0b1010));
    }

    #[test]
    fn saving_show_does_not_clear_draft_or_output_review() {
        let mut guard = ShowGuard::default();
        let mut ws = StudioWorkspace::new();
        guard.loaded(&ws);
        ws.arena.master_opacity = 0.37;
        let sessions = Sessions::test_stage(1);
        let quit = Intent::Quit(0b1111);
        assert!(guard.needs_review(quit, &ws, sessions));
        let review = guard.review.as_ref().unwrap();
        assert!(review.dirty);
        assert_eq!(
            review.intent.draft_labels().as_deref(),
            Some("A · B · C · D")
        );
        assert!(!review.valid_for(&ws, Sessions::test_stage(2)));
        ws.arena.master_opacity = 0.38;
        assert!(!review.valid_for(&ws, sessions));
        guard.cancel();
        guard.saved(edit_key(&ws).unwrap(), &ws);
        assert!(!guard.dirty());
        assert!(guard.needs_review(quit, &ws, Sessions::default()));
        guard.cancel();
        assert!(guard.needs_review(Intent::Quit(0), &ws, sessions));
        assert!(!guard.review.as_ref().unwrap().accepts_drafts(1));
    }

    #[test]
    fn review_is_bound_to_output_instance_not_just_output_count() {
        let mut guard = ShowGuard::default();
        let ws = StudioWorkspace::new();
        guard.loaded(&ws);
        let sessions = Sessions::test_stage(1);
        assert!(guard.needs_review(Intent::Quit(0), &ws, sessions));
        let review = guard.review.as_ref().unwrap();
        assert!(!review.dirty);
        assert!(!review.valid_for(&ws, Sessions::default()));
        assert!(!review.valid_for(&ws, Sessions::test_stage(2)));
        assert!(review.valid_for(&ws, sessions));
    }
}
