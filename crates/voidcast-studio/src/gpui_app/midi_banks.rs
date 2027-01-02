//! Manual, local mapping banks. The audio/animation loop never touches the disk.
//! All edits are scoped to Learn. Neither restoring nor undoing opens a port.
mod preset_ui;
mod profiles;
mod reconnect;
mod sharing;
use super::midi_memory::{MemoryError, PhraseSave, SaveStep, Slot};
use super::*;
use crate::msg::desk as mp;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Origin {
    #[default]
    Factory,
    Saved(Slot),
    Edited,
}

enum Pending {
    Profile(Box<profiles::Proposal>),
    Overwrite,
    Phrase(PhraseSave),
    Restore { json: String, count: usize },
    Clear,
    Factory,
}

#[derive(Clone, Copy)]
enum Command {
    Profiles,
    Tune(profiles::Profile),
    Calibrate,
    Preview,
    Merge,
    Import,
    Export,
    Select(Slot),
    Save,
    SaveAs(Slot),
    Load,
    Clear,
    Factory,
    Undo,
    Confirm,
    Cancel,
    Unbind(MidiTarget),
    ReleaseConflict(MidiTarget),
}

enum DiskJob {
    Load,
    Save { json: String, overwrite: bool },
    ConfirmPhrase(PhraseSave),
}

impl DiskJob {
    fn run(self, slot: Slot) -> Result<Option<Pending>, MemoryError> {
        match self {
            Self::Load => {
                let json = slot.load()?;
                let mut router = UserMidiRouter::new();
                router
                    .import_json(&json)
                    .map_err(|_| MemoryError::Invalid)?;
                Ok(Some(Pending::Restore {
                    json,
                    count: router.bindings().len(),
                }))
            }
            Self::Save { json, overwrite } => match slot.save(&json, overwrite) {
                Ok(SaveStep::Saved) => Ok(None),
                Ok(SaveStep::Review(save)) => Ok(Some(Pending::Phrase(save))),
                Err(MemoryError::Occupied) if !overwrite => Ok(Some(Pending::Overwrite)),
                Err(err) => Err(err),
            },
            Self::ConfirmPhrase(save) => save.confirm(slot).map(|()| None),
        }
    }
}

#[derive(Default)]
pub(super) struct Banks {
    profiles_open: bool,
    profile: profiles::Profile,
    recovery: reconnect::Recovery,
    selected: Option<Slot>,
    origin: Origin,
    previous: Option<String>,
    redo: bool,
    before_learn: Option<String>,
    pending: Option<Pending>,
    // A completion for a dismissed prompt or a different learning session
    // cannot replace a newer map, re-arm a target or confirm an overwrite.
    revision: u64,
    busy: bool,
    return_tab: Option<ArenaBrowserTab>,
}

impl Banks {
    fn selected(&self) -> Slot {
        self.selected.unwrap_or(Slot::A)
    }

    pub(super) fn dismiss(&mut self) {
        self.pending = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn toggle(&mut self, tab: &mut ArenaBrowserTab, entering: bool, visible: bool) {
        self.dismiss();
        if entering {
            // Pad assignments live in Effects. Never hide the pad the VJ
            // was just about to bind when they press M.
            // A hidden FX tab remembered from a different layout isn't a
            // visible pad. In that case M should bring up the mapping itself.
            let keep_pads = visible && *tab == ArenaBrowserTab::Effects;
            self.return_tab = (*tab != ArenaBrowserTab::MidiMap && !keep_pads).then_some(*tab);
            if self.return_tab.is_some() {
                *tab = ArenaBrowserTab::MidiMap;
            }
        } else if let Some(old) = self.return_tab.take() {
            if *tab == ArenaBrowserTab::MidiMap {
                *tab = old;
            }
        }
    }

    pub(super) fn arm(&mut self, router: &mut UserMidiRouter, target: MidiTarget) {
        // Snapshot once per click, not for every CC message while learning.
        self.dismiss();
        self.before_learn = Some(router.export_json());
        router.arm_learn(target);
    }

    pub(super) fn learned(&mut self, router: &UserMidiRouter) {
        if let Some(previous) = self
            .before_learn
            .take()
            .filter(|old| *old != router.export_json())
        {
            self.edited(previous);
        }
    }

    fn edited(&mut self, previous: String) {
        self.redo = false;
        self.dismiss();
        self.origin = Origin::Edited;
        self.previous = Some(previous);
    }

    fn finish(&mut self, revision: u64, route: MidiRouting) -> bool {
        self.busy = false;
        route == MidiRouting::LearnOnly && self.revision == revision
    }

    fn replace(
        &mut self,
        router: &mut UserMidiRouter,
        json: &str,
        origin: Origin,
    ) -> Result<(), MemoryError> {
        let old = router.export_json();
        router
            .import_json_preserving_edges(json)
            .map_err(|_| MemoryError::Invalid)?;
        self.dismiss();
        if old != json {
            self.previous = Some(old);
        }
        self.origin = origin;
        Ok(())
    }

    fn forget(
        &mut self,
        router: &mut UserMidiRouter,
        target: MidiTarget,
        retry: Option<MidiTarget>,
    ) {
        if router.bindings().iter().any(|b| b.target == target) {
            // The operator experiences "free → strike again" as one move.
            // Keep the original map even across several collisions in a row.
            let before = if retry.is_some() {
                self.before_learn
                    .take()
                    .unwrap_or_else(|| router.export_json())
            } else {
                router.export_json()
            };
            self.edited(before);
            router.remove_binding(&target);
            if let Some(learning) = retry {
                self.before_learn = self.previous.clone();
                router.arm_learn(learning);
            }
        }
    }
}

fn error_hint(err: MemoryError, english: bool) -> &'static str {
    use MemoryError::*;
    match (err, english) {
        (Missing, false) => "空槽位 · 先存一份映射",
        (Missing, true) => "Empty slot · save a map first",
        (Occupied, false) => "此位置已有预设",
        (Occupied, true) => "Slot already used",
        (Changed, false) => "映射已变化，请重新保存",
        (Changed, true) => "Map changed. Review and save again.",
        (Invalid, false) => "映射不完整或有冲突 · 未更改",
        (Invalid, true) => "Invalid or conflicting map · no changes",
        (Io, false) => "无法读写本机映射 · 请检查文件夹",
        (Io, true) => "Cannot access the local MIDI folder",
    }
}

impl VoidCastStudioView {
    // A transport boundary, not a new project. MIDI maps change how
    // controls reach pads, not the effect on each pad. Disarm queued
    // launches and silence voices, but leave the take for explicit replay.
    pub(super) fn pause_midi_transport(&mut self) {
        self.fence_phrase_control();
        self.stop_auto_drum();
        self.workspace.arena.drum.end_rehearsal();
    }

    fn save_midi_map(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        self.midi_disk_job(
            self.midi_banks.selected(),
            DiskJob::Save {
                json: self.midi_router.export_json(),
                overwrite,
            },
            cx,
        );
    }

    fn confirm_phrase_map(&mut self, save: PhraseSave, dest: Slot, cx: &mut Context<Self>) {
        if !save.matches(self.midi_banks.selected(), &self.midi_router) {
            self.flash(error_hint(MemoryError::Changed, self.prefs.english));
            return;
        }
        self.midi_disk_job(dest, DiskJob::ConfirmPhrase(save), cx);
    }

    fn midi_disk_job(&mut self, slot: Slot, job: DiskJob, cx: &mut Context<Self>) {
        let name = slot.label();
        self.midi_banks.dismiss();
        self.midi_banks.busy = true;
        let revision = self.midi_banks.revision;
        let project = self.workspace.arena.project_generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job.run(slot) })
                .await;
            let _ = this.update(cx, |view, cx| {
                cx.notify();
                if !view.midi_banks.finish(revision, view.midi_routing())
                    || view.workspace.arena.project_generation != project
                    || view.workspace.arena.browser_tab != ArenaBrowserTab::MidiMap
                {
                    return;
                }
                match result {
                    Ok(None) => {
                        // Move to an offered spare only after it was actually
                        // created. Failure or cancellation keeps the old bank.
                        view.midi_banks.selected = Some(slot);
                        view.midi_banks.origin = Origin::Saved(slot);
                        view.flash(format!(
                            "{} {name}",
                            view.tr(crate::msg::midi::MIDI_MAP_SAVED)
                        ));
                    }
                    Ok(Some(prompt)) => view.midi_banks.pending = Some(prompt),
                    Err(err) => {
                        view.flash(format!("{name} · {}", error_hint(err, view.prefs.english)))
                    }
                }
            });
        })
        .detach();
    }

    fn midi_command(&mut self, cmd: Command, revision: u64, cx: &mut Context<Self>) {
        if self.midi_routing() != MidiRouting::LearnOnly
            || self.drawer.is_some()
            || self.workspace.arena.browser_tab != ArenaBrowserTab::MidiMap
            || self.midi_banks.busy
            || self.midi_banks.revision != revision
        {
            return;
        }
        let slot = self.midi_banks.selected();
        if let Command::ReleaseConflict(owner) = cmd {
            if self.midi_router.learn_conflict() != Some(owner) {
                return;
            }
        }
        if let Command::Unbind(owner) | Command::ReleaseConflict(owner) = cmd {
            let retry = self
                .midi_router
                .armed_target()
                .filter(|_| self.midi_router.learn_conflict() == Some(owner));
            self.drain_midi_before_mapping_change();
            self.midi_banks.forget(&mut self.midi_router, owner, retry);
            self.flash(if retry.is_some() {
                self.tr(crate::msg::midi::FREED_USE_CONTROL_AGAIN_LEARN)
            } else {
                self.tr(crate::msg::midi::UNBOUND_UNDO_AVAILABLE)
            });
            cx.notify();
            return;
        }
        let prompt = self.midi_banks.pending.take();
        self.drain_midi_before_mapping_change();
        self.midi_banks.dismiss();
        let mut replacement = None;
        match cmd {
            Command::Unbind(_) | Command::ReleaseConflict(_) => return,
            Command::Cancel => {}
            Command::Select(s) => self.midi_banks.selected = Some(s),
            Command::Profiles => self.midi_banks.profiles_open = !self.midi_banks.profiles_open,
            Command::Tune(profile) => self.midi_banks.profile = profile,
            Command::Calibrate => self.read_first_controller(),
            Command::Preview => self.make_controller_map(),
            Command::Import | Command::Export => {
                self.share_controller_map(matches!(cmd, Command::Export), cx);
            }
            Command::Merge => {
                if let Some(Pending::Profile(plan)) = prompt {
                    if plan.current(&self.workspace, &self.midi_router) {
                        replacement = plan.merged.map(|json| (json, Origin::Edited));
                    } else {
                        self.flash(self.tr(mp::MP_STALE));
                    }
                }
            }
            Command::Save => self.save_midi_map(false, cx),
            Command::SaveAs(dest) => {
                if let Some(Pending::Phrase(save)) = prompt {
                    if save.spare == Some(dest) {
                        self.confirm_phrase_map(save, dest, cx);
                    }
                }
            }
            Command::Load => self.midi_disk_job(slot, DiskJob::Load, cx),
            Command::Clear => self.midi_banks.pending = Some(Pending::Clear),
            Command::Factory => self.midi_banks.pending = Some(Pending::Factory),
            Command::Undo => {
                replacement = self.midi_banks.previous.take().map(|s| (s, Origin::Edited))
            }
            Command::Confirm => match prompt {
                Some(Pending::Profile(plan)) => {
                    if plan.current(&self.workspace, &self.midi_router) {
                        replacement = Some((plan.json, Origin::Edited));
                    } else {
                        self.flash(self.tr(mp::MP_STALE));
                    }
                }
                Some(Pending::Overwrite) => self.save_midi_map(true, cx),
                Some(Pending::Phrase(save)) => self.confirm_phrase_map(save, slot, cx),
                Some(Pending::Restore { json, .. }) => {
                    replacement = Some((json, Origin::Saved(slot)))
                }
                Some(Pending::Clear) => {
                    replacement = Some((UserMidiRouter::new().export_json(), Origin::Edited))
                }
                Some(Pending::Factory) => {
                    replacement = Some((default_user_midi_router().export_json(), Origin::Factory))
                }
                None => {}
            },
        }
        if let Some((json, origin)) = replacement {
            match self
                .midi_banks
                .replace(&mut self.midi_router, &json, origin)
            {
                Ok(()) => {
                    self.midi_banks.redo = matches!(cmd, Command::Undo) && !self.midi_banks.redo;
                    self.close_pad_editor();
                    self.pause_midi_transport();
                    self.flash(self.tr(crate::msg::midi::MAP_UPDATED_M_PLAY));
                }
                Err(err) => self.flash(error_hint(err, self.prefs.english)),
            }
        }
        cx.notify();
    }

    fn map_key(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        active: bool,
        cmd: Command,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let revision = self.midi_banks.revision;
        let project = self.workspace.arena.project_generation;
        self.keycap(id, text, active)
            .h(px(25.))
            .px(px(6.))
            .text_size(crate::theme::ui_px(11.))
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.workspace.arena.project_generation == project {
                    view.midi_command(cmd, revision, cx);
                }
            }))
    }

    pub(super) fn unbind_key(
        &self,
        b: &MidiBinding,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.map_key(
            format!("midi-unbind-{:?}", b.target),
            self.tr(crate::msg::midi::FREE),
            false,
            Command::Unbind(b.target),
            cx,
        )
        .h(px(18.))
        .text_size(crate::theme::compact_px(9.5))
        .px(px(4.))
        .when(self.midi_banks.busy, |k| k.opacity(0.45))
    }

    pub(super) fn render_midi_memory(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let state = &self.midi_banks;
        let selected = state.selected();
        let slot = selected.label();
        let label = match state.origin {
            Origin::Factory => self.tr(crate::msg::midi::LOCAL_DEFAULT).to_owned(),
            Origin::Saved(s) => format!(
                "{} · {}",
                self.tr(crate::msg::shared::LOCAL_BROWSE),
                s.label()
            ),
            Origin::Edited => self.tr(crate::msg::midi::LOCAL_UNSAVED).to_owned(),
        };
        let mut head = h_flex().w_full().gap(px(4.)).items_center().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::theme::compact_px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(to_gpui_rgb(if state.origin == Origin::Edited {
                    p.arena_teal_bright()
                } else {
                    p.arena_text()
                }))
                .child(label),
        );
        for s in [Slot::A, Slot::B, Slot::C] {
            head = head.child(
                self.map_key(
                    format!("midi-slot-{}", s.label()),
                    s.label(),
                    s == selected,
                    Command::Select(s),
                    cx,
                )
                .w(px(30.))
                .when(state.busy, |key| key.opacity(0.45)),
            );
        }
        let card = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(5.))
            .p(px(6.))
            .rounded(px(4.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(head);
        if state.busy {
            return card.child(
                self.body_text(self.tr(crate::msg::midi::WORKING_LOCAL_MAP))
                    .text_size(crate::theme::compact_px(11.)),
            );
        }
        let row = h_flex().w_full().items_center().gap(px(4.));
        if let Some(ref question) = state.pending {
            let prompt = match question {
                Pending::Profile(proposal) => return card.child(self.midi_proposal(proposal, cx)),
                Pending::Overwrite => format!("{} {slot}?", self.tr(crate::msg::midi::OVERWRITE)),
                Pending::Phrase(save) => {
                    let warning = if save.legacy {
                        self.tr(crate::msg::midi::REPLACING_MAP_ADDS_PHRASE_CONTROLS_OLDER)
                    } else {
                        self.tr(crate::msg::midi::OLDER_VERSIONS_CANT_LOAD_MAPS_PHRASE)
                    };
                    let mut actions = row
                        .flex_wrap()
                        .child(self.map_key(
                            "map-cancel",
                            self.tr(crate::msg::shared::CANCEL),
                            false,
                            Command::Cancel,
                            cx,
                        ))
                        .child(div().flex_1());
                    if let Some(spare) = save.spare {
                        actions = actions.child(self.map_key(
                            "map-spare",
                            format!("{} {}", self.tr(crate::msg::shared::SAVE_AS), spare.label()),
                            true,
                            Command::SaveAs(spare),
                            cx,
                        ));
                    }
                    let verb = if save.occupied() {
                        self.tr(crate::msg::midi::REPLACE)
                    } else {
                        self.tr(crate::msg::shared::SAVE_SURFACE)
                    };
                    return card
                        .child(
                            self.body_text(format!("{slot} · {warning}"))
                                .w_full()
                                .text_size(crate::theme::compact_px(11.))
                                .text_color(to_gpui_rgb(p.arena_amber_text())),
                        )
                        .child(actions.child(self.map_key(
                            "map-ok",
                            format!("{verb} {slot}"),
                            !save.occupied(),
                            Command::Confirm,
                            cx,
                        )));
                }
                Pending::Restore { count, .. } => format!(
                    "{} {slot} · {count} {}",
                    self.tr(crate::msg::midi::LOAD),
                    self.tr(crate::msg::midi::MAPS)
                ),
                Pending::Factory => self.tr(crate::msg::midi::RESTORE_DEFAULTS).to_owned(),
                Pending::Clear => self.tr(crate::msg::midi::CLEAR_MAP).to_owned(),
            };
            // Put the confirmation away from the initiating button: a double
            // tap on Reset, Blank, Save or Load must never confirm the action.
            let ok = self.map_key(
                "map-ok",
                self.tr(crate::msg::midi::YES),
                true,
                Command::Confirm,
                cx,
            );
            let cancel = self.map_key(
                "map-cancel",
                self.tr(crate::msg::shared::CANCEL),
                false,
                Command::Cancel,
                cx,
            );
            let text = self
                .body_text(prompt)
                .min_w_0()
                .flex_1()
                .text_size(crate::theme::compact_px(10.5));
            return card.child(if matches!(question, Pending::Factory | Pending::Clear) {
                row.child(ok).child(text).child(cancel)
            } else {
                row.child(text).child(cancel).child(ok)
            });
        }
        if let Some(owner) = self.midi_router.learn_conflict() {
            return card.child(
                row.child(
                    self.map_key(
                        "map-release",
                        self.tr(crate::msg::midi::FREE_CONTROL_RETRY),
                        true,
                        Command::ReleaseConflict(owner),
                        cx,
                    )
                    .flex_1(),
                ),
            );
        }
        let mut row = row
            .flex_wrap()
            .child(
                self.map_key(
                    "map-save",
                    self.tr(crate::msg::shared::SAVE),
                    false,
                    Command::Save,
                    cx,
                )
                .flex_1(),
            )
            .child(
                self.map_key(
                    "map-load",
                    self.tr(crate::msg::midi::LOAD),
                    false,
                    Command::Load,
                    cx,
                )
                .flex_1(),
            )
            .child(
                self.map_key(
                    "map-clear",
                    self.tr(crate::msg::midi::BLANK),
                    false,
                    Command::Clear,
                    cx,
                )
                .flex_1(),
            )
            .child(
                self.map_key(
                    "map-default",
                    self.tr(crate::msg::midi::RESET),
                    false,
                    Command::Factory,
                    cx,
                )
                .flex_1(),
            );
        if state.previous.is_some() {
            row = row.child(
                self.map_key(
                    "map-undo",
                    if state.redo {
                        self.tr(crate::msg::shared::REDO)
                    } else {
                        self.tr(crate::msg::shared::UNDO)
                    },
                    false,
                    Command::Undo,
                    cx,
                )
                .flex_1(),
            );
        }
        card.child(row).child(self.midi_layout_card(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_map_change_never_replays_a_queued_fill_or_erases_a_take() {
        use crate::real_midi::{DrumLoopMode, DrumPhrase, DrumState};
        for stage in 0..5 {
            let mut drum = DrumState::default();
            drum.arm_loop();
            drum.midi(2, 96);
            let recorded = DrumPhrase::single(2, 0, 96).unwrap();
            if stage != 0 {
                drum.advance_with_bpm(2., 120.);
                assert!(drum.matches_phrase(&recorded));
                if stage == 1 {
                    drum.stop_loop();
                } else if stage >= 3 {
                    assert!(drum.launch_phrase(&DrumPhrase::single(5, 0, 120).unwrap(), 3, true));
                    if stage == 4 {
                        drum.advance_with_bpm(2., 120.);
                        assert!(drum.phrase_fill_active());
                    }
                }
            }
            let mut router = default_user_midi_router();
            let mut banks = Banks::default();
            banks
                .replace(
                    &mut router,
                    &UserMidiRouter::new().export_json(),
                    Origin::Edited,
                )
                .unwrap();
            drum.end_rehearsal();
            drum.end_rehearsal(); // switching ports can also enter Learn
            drum.advance_with_bpm(3., 120.);
            assert_eq!(drum.loop_mode(), DrumLoopMode::Stopped);
            assert!(drum.matches_phrase(&recorded));
            assert!(drum.active_phrase().is_none() && drum.queued_phrase().is_none());
            assert!(!drum.phrase_fill_active() && !drum.manual_active());
            assert!(!drum.recall_ready());
            assert_eq!(drum.level(2), 0.);
            assert_eq!(drum.level(5), 0.);
            assert!(drum.play_loop());
            assert_eq!(drum.level(2), 96. / 127.);
        }
    }

    #[test]
    fn relearning_the_same_button_does_not_dirty_the_map() {
        let mut banks = Banks::default();
        let mut router = default_user_midi_router();
        let initial = router.export_json();
        let target = MidiTarget::Freeze;
        for (note, origin) in [(83, Origin::Factory), (94, Origin::Edited)] {
            banks.arm(&mut router, target);
            assert!(router
                .ingest_routed([0x90, note, 120], MidiRouting::LearnOnly)
                .is_empty());
            assert!(router.armed_target().is_none());
            banks.learned(&router);
            assert_eq!(banks.origin, origin);
        }
        assert_eq!(banks.previous.as_deref(), Some(initial.as_str()));
    }

    #[test]
    fn phrase_learning_is_a_local_edit_until_save_and_unbinding_removes_it() {
        let mut banks = Banks::default();
        let mut router = default_user_midi_router();
        let before = router.export_json();
        let target = MidiTarget::PhrasePlay(3);
        banks.arm(&mut router, target);
        assert!(router
            .ingest_routed([0x9f, 127, 100], MidiRouting::LearnOnly)
            .is_empty());
        banks.learned(&router);
        assert_eq!(banks.origin, Origin::Edited);
        assert!(banks.pending.is_none() && !banks.busy);
        let with_phrase = router.export_json();
        assert_ne!(with_phrase, before);
        banks.forget(&mut router, target, None);
        assert_eq!(router.export_json(), before);
        assert_eq!(banks.previous.as_deref(), Some(with_phrase.as_str()));
        assert!(banks.pending.is_none() && !banks.busy);
    }

    #[test]
    fn stale_load_cannot_follow_a_slot_change_or_exit_from_learn() {
        let mut banks = Banks::default();
        assert_eq!(banks.selected(), Slot::A);
        let old = banks.revision;
        banks.busy = true;
        banks.dismiss();
        banks.selected = Some(Slot::B);
        assert!(!banks.finish(old, MidiRouting::LearnOnly));
        assert!(!banks.busy);
        assert!(!banks.finish(banks.revision, MidiRouting::Perform));
        assert!(!banks.finish(banks.revision, MidiRouting::Suspended));
        assert!(banks.finish(banks.revision, MidiRouting::LearnOnly));
    }

    #[test]
    fn map_changes_revert_only_mappings_and_cancel_pending_input() {
        let mut banks = Banks::default();
        let mut router = default_user_midi_router();
        let original = router.export_json();
        router.arm_learn(MidiTarget::Freeze);
        let empty = UserMidiRouter::new().export_json();
        banks.replace(&mut router, &empty, Origin::Edited).unwrap();
        assert!(router.bindings().is_empty());
        assert!(router.armed_target().is_none());
        assert_eq!(banks.previous.as_deref(), Some(original.as_str()));
        let back = banks.previous.take().unwrap();
        banks.replace(&mut router, &back, Origin::Edited).unwrap();
        assert_eq!(router.export_json(), original);
        assert_eq!(banks.previous.as_deref(), Some(empty.as_str()));
        assert_eq!(
            banks.replace(&mut router, "{}", Origin::Factory),
            Err(MemoryError::Invalid)
        );
        assert_eq!(router.export_json(), original);
        assert_eq!(banks.origin, Origin::Edited);
    }

    #[test]
    fn freeing_an_occupied_note_needs_a_second_hit_and_does_not_black_out() {
        let mut banks = Banks::default();
        let mut router = default_user_midi_router();
        let before = router.export_json();
        let trigger = [0x90, 82, 89];
        let pad = MidiTarget::DrumPad(0);
        banks.arm(&mut router, pad);
        assert!(router
            .ingest_routed(trigger, MidiRouting::LearnOnly)
            .is_empty());
        assert_eq!(router.learn_conflict(), Some(MidiTarget::Blackout));
        router.cancel_learn();
        banks.forget(&mut router, MidiTarget::Blackout, Some(pad));
        assert_eq!(router.armed_target(), Some(pad));
        assert_eq!(banks.previous.as_deref(), Some(before.as_str()));
        assert!(router
            .ingest_routed([0x80, 82, 0], MidiRouting::LearnOnly)
            .is_empty());
        assert!(router
            .ingest_routed(trigger, MidiRouting::LearnOnly)
            .is_empty());
        assert_eq!(router.armed_target(), None);
        banks.learned(&router);
        assert_eq!(banks.previous.as_deref(), Some(before.as_str()));
        let reassigned = router.export_json();
        assert!(!router
            .bindings()
            .iter()
            .any(|b| b.target == MidiTarget::Blackout));
        router.ingest_routed([0x80, 82, 0], MidiRouting::LearnOnly);
        let actions = router.ingest_routed(trigger, MidiRouting::Perform);
        assert!(actions.iter().any(|a| matches!(
            a,
            MidiAction::Drum {
                pad: 0,
                velocity: 89
            }
        )));
        assert!(!actions.iter().any(|a| matches!(
            a,
            MidiAction::Trigger {
                target: MidiTarget::Blackout,
                ..
            } | MidiAction::Toggle {
                target: MidiTarget::Blackout
            }
        )));
        for expected in [&before, &reassigned, &before] {
            let back = banks.previous.take().unwrap();
            banks.replace(&mut router, &back, Origin::Edited).unwrap();
            assert_eq!(&router.export_json(), expected);
        }
    }

    #[test]
    fn loaded_blackout_requires_a_real_release_before_the_next_cc_strike() {
        let mut banks = Banks::default();
        let mut router = UserMidiRouter::new();
        let mut replacement = UserMidiRouter::new();
        replacement.arm_learn(MidiTarget::Blackout);
        replacement.ingest_routed([0xb0, 75, 100], MidiRouting::LearnOnly);
        router.ingest_routed([0xb0, 75, 90], MidiRouting::LearnOnly);
        banks
            .replace(
                &mut router,
                &replacement.export_json(),
                Origin::Saved(Slot::C),
            )
            .unwrap();
        assert!(router
            .ingest_routed([0xb0, 75, 101], MidiRouting::Perform)
            .is_empty());
        assert!(router
            .ingest_routed([0xb0, 75, 0], MidiRouting::Perform)
            .is_empty());
        assert!(router
            .ingest_routed([0xb0, 75, 80], MidiRouting::Perform)
            .iter()
            .any(|a| matches!(
                a,
                MidiAction::Toggle {
                    target: MidiTarget::Blackout
                }
            )));
    }

    #[test]
    fn entering_learn_never_hides_fx_pads_and_restores_the_previous_tab() {
        let mut banks = Banks::default();
        for mut tab in [
            ArenaBrowserTab::Files,
            ArenaBrowserTab::MidiMap,
            ArenaBrowserTab::Sources,
            ArenaBrowserTab::Effects,
        ] {
            let original = tab;
            banks.toggle(&mut tab, true, true);
            assert_eq!(
                tab,
                if original == ArenaBrowserTab::Effects {
                    original
                } else {
                    ArenaBrowserTab::MidiMap
                }
            );
            banks.toggle(&mut tab, false, true);
            assert_eq!(tab, original);
        }
        let mut tab = ArenaBrowserTab::Files;
        banks.toggle(&mut tab, true, true);
        tab = ArenaBrowserTab::Effects;
        banks.toggle(&mut tab, false, true);
        assert_eq!(tab, ArenaBrowserTab::Effects);
        banks.toggle(&mut tab, true, false);
        assert_eq!(tab, ArenaBrowserTab::MidiMap);
        banks.toggle(&mut tab, false, true);
        assert_eq!(tab, ArenaBrowserTab::Effects);
    }
}
