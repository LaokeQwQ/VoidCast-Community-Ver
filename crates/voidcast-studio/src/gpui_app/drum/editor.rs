//! Drafts live below the master, not in the show. A right click, restoring
//! settings or dismissing a panel can never start a strike.
use super::auto::{AutoSettings, AutoSource};
use super::profile::{Patch, Profile};
use super::*;
use crate::fx::ids::BEAT_STROBE;

const CONFIRM: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct PadDesk {
    pub(super) profile: Profile,
    pub(super) draft: Option<Patch>,
    pub(super) choosing_effect: bool,
    pub(super) mouse: Option<usize>,
    pub(super) pulse: super::pulse::PadPulse,
    pub(super) confirm: Option<(AutoSettings, Instant)>,
    dirty: bool,
    writing: bool,
    pub(super) save_error: bool,
}

impl PadDesk {
    pub(super) fn confirming(&self, settings: AutoSettings, now: Instant) -> bool {
        self.confirm
            .is_some_and(|(which, until)| which == settings && now < until)
    }
}

fn filename() -> PathBuf {
    studio_dir().join("drum-pads-v1.json")
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn load_pad_desk(&mut self) {
        let profile = if self.capture_path.is_none() {
            Profile::load(&filename())
        } else {
            Profile::default()
        };
        self.auto_drum.settings = profile.patches[profile.selected].auto;
        self.pad_desk.profile = profile;
        self.apply_pad_bank();
    }

    fn apply_pad_bank(&mut self) {
        // New shows replace the entire arena (including its transient drum
        // engine). Do not keep a stale pointer to the old arena or copy its hits.
        let drum = &mut self.workspace.arena.drum;
        for (i, patch) in self.pad_desk.profile.patches.iter().enumerate() {
            if drum.effect(i) != patch.effect {
                drum.set_effect(i, patch.effect);
            }
            if drum.config(i) != patch.manual {
                drum.set_config(i, patch.manual);
            }
        }
    }

    pub(in crate::gpui_app) fn sync_pad_desk(&mut self, cx: &mut Context<Self>) {
        self.apply_pad_bank();
        if self.pad_editor_open() && !self.may_edit_pads() {
            self.close_pad_editor();
        }
        if self.pad_desk.confirm.is_some()
            && (!self.may_start_auto()
                || self.pad_editor_open()
                || if self.workspace.mode == StudioMode::OnAir {
                    !self.live_drum_bank
                } else {
                    !self.has_outputs()
                }
                || !self
                    .pad_desk
                    .confirming(self.auto_drum.settings, Instant::now()))
        {
            self.pad_desk.confirm = None;
            cx.notify();
        }
        if !self.drums_enabled() {
            self.release_mouse_pad();
        }
    }



    // The caller verifies its own operation's locks immediately before
    // committing. Never change the automatic player's selected pad here.
    pub(super) fn save_manual_pad_config(
        &mut self,
        index: usize,
        cfg: DrumPadConfig,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut patch) = self.pad_desk.profile.patches.get(index).copied() else {
            return false;
        };
        patch.manual = cfg;
        if !self.pad_desk.profile.update(index, patch, false) {
            return false;
        }
        self.apply_pad_bank();
        self.queue_pad_save(cx);
        cx.notify();
        true
    }

    fn queue_pad_save(&mut self, cx: &mut Context<Self>) {
        self.pad_desk.dirty = true;
        self.pad_desk.save_error = false;
        self.write_pad_snapshot(cx);
    }

    fn write_pad_snapshot(&mut self, cx: &mut Context<Self>) {
        if !self.pad_desk.dirty || self.pad_desk.writing || self.capture_path.is_some() {
            return;
        }
        let snapshot = self.pad_desk.profile;
        self.pad_desk.writing = true;
        self.pad_desk.dirty = false;
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { snapshot.store(&filename()).is_ok() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.pad_desk.writing = false;
                view.pad_desk.save_error = !saved && !view.pad_desk.dirty;
                if view.pad_desk.save_error {
                    view.flash(view.tr(crate::msg::performance::PAD_SETTINGS_NOT_SAVED_ACTIVE_SESSION));
                }
                view.write_pad_snapshot(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn pad_loop_busy(&self) -> bool {
        !matches!(
            self.workspace.arena.drum.loop_mode(),
            DrumLoopMode::Empty | DrumLoopMode::Stopped
        )
    }

    pub(super) fn may_start_auto(&self) -> bool {
        self.drums_enabled()
            && !self.pad_loop_busy()
            && self.drawer.is_none()
            && !self.workspace.arena.show_test_card
            && !self.workspace.arena.show_shortcuts
            && self.capture_path.is_none()
    }

    pub(in crate::gpui_app) fn bound_drum_effect(&self, index: usize) -> Option<u8> {
        self.pad_desk.profile.patches.get(index)?.effect
    }

    pub(super) fn pad_effect_name(&self, id: u8) -> &'static str {
        let name = self.desk_copy().browser_effects[usize::from(id)].0;
        if self.prefs.english {
            name
        } else {
            name.split_whitespace().next().unwrap_or(name)
        }
    }

    // Binding is a silent edit. In particular, never put an already held
    // key, automatic phrase or four-beat take through a new shader.
    pub(super) fn binding_block(&self, index: usize) -> Option<&'static str> {
        if index >= DRUM_PADS.len() || !self.may_edit_pads() || self.workspace.arena.show_test_card
        {
            Some(self.tr(crate::msg::performance::CHANGE_PAD_EFFECTS_ARRANGE_MODE))
        } else if self.has_outputs() {
            Some(self.tr(crate::msg::performance::STOP_EXTERNAL_OUTPUT_BEFORE_CHANGING_PAD))
        } else if self.auto_drum.enabled() || self.pad_loop_busy() {
            Some(self.tr(crate::msg::performance::STOP_AUTOMATIC_HITS_LOOPS_FIRST))
        } else if self.workspace.arena.drum.pad_busy(index) {
            Some(self.tr(crate::msg::performance::RELEASE_PAD_LET_FADE_FIRST))
        } else {
            None
        }
    }

    pub(in crate::gpui_app) fn bind_drum_effect(
        &mut self,
        index: usize,
        effect: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut patch) = self.pad_desk.profile.patches.get(index).copied() else {
            return;
        };
        if self.pad_editor_open()
            || effect.is_some_and(|kind| usize::from(kind) >= crate::fx::COUNT)
        {
            return;
        }
        if let Some(reason) = self.binding_block(index) {
            self.flash(reason);
            cx.notify();
            return;
        }
        if patch.effect != effect {
            patch.effect = effect;
            if !self.pad_desk.profile.update(index, patch, false) {
                return;
            }
            self.pad_desk.confirm = None;
            self.apply_pad_bank();
            self.queue_pad_save(cx);
        }
        let pad = &DRUM_PADS[index];
        let name = effect.map_or_else(
            || pad.label(self.prefs.english),
            |id| self.pad_effect_name(id),
        );
        let notice = if effect == Some(BEAT_STROBE) {
            self.tr(crate::msg::performance::MANUAL_ONLY)
        } else {
            ""
        };
        self.flash(format!("{} · {name}{notice}", pad.key));
        cx.notify();
    }

    fn may_edit_pads(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && !self.show_splash
            && self.drawer.is_none()
            && !self.workspace.arena.show_midi_map
            && !self.workspace.arena.show_shortcuts
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
            && self.capture_path.is_none()
    }

    pub(super) fn open_pad_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() || !self.may_edit_pads() || self.pad_desk.draft.is_some() {
            return;
        }
        let Some(patch) = self.pad_desk.profile.patches.get(index).copied() else {
            return;
        };
        self.cancel_safety_gesture();
        self.coach.pause();
        self.domo.close();
        self.pad_desk.mouse = None;
        self.workspace.arena.drum.cancel_local();
        self.pad_desk.confirm = None;
        self.pad_desk.choosing_effect = false;
        self.pad_desk.draft = Some(patch);
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(in crate::gpui_app) fn pad_editor_open(&self) -> bool {
        self.pad_desk.draft.is_some()
    }

    pub(in crate::gpui_app) fn close_pad_editor(&mut self) {
        self.pad_desk.choosing_effect = false;
        self.pad_desk.draft = None;
        self.pad_desk.confirm = None;
        self.release_mouse_pad();
    }

    pub(super) fn accept_pad_editor(
        &mut self,
        expected: usize,
        start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !window.is_window_active() || !self.may_edit_pads() || (start && !self.may_start_auto())
        {
            return;
        }
        let Some(patch) = self.pad_desk.draft else {
            return;
        };
        if self.pad_desk.choosing_effect
            || patch.auto.pad != expected
            || (patch.effect != self.bound_drum_effect(expected)
                && self.binding_block(expected).is_some())
            || (start && patch.effect == Some(BEAT_STROBE) && patch.auto.source != AutoSource::Song)
        {
            return;
        }
        let current = self.auto_drum.enabled();
        let same = self.auto_drum.settings.pad == expected;
        // Saving another pad never switches an accompaniment that is playing.
        let select = start || !current || same;
        if !self.pad_desk.profile.update(expected, patch, select) {
            return;
        }
        self.apply_pad_bank();
        if select {
            // A loop or an output guard can have changed since the last paint.
            // Never bring an automatic voice back across a closed gate.
            let play = (start || current)
                && self.may_start_auto()
                && (patch.effect != Some(BEAT_STROBE) || patch.auto.source == AutoSource::Song);
            if current && (!play || self.auto_drum.settings != patch.auto) {
                self.stop_auto_drum();
            }
            self.auto_drum.settings = patch.auto;
            if play && !self.auto_drum.enabled() {
                self.auto_drum.set_enabled(true);
            }
        }
        self.close_pad_editor();
        self.queue_pad_save(cx);
        self.focus_handle.focus(window);
        cx.notify();
    }

    /// Consume the dedicated chord even while idle: it must never fall
    /// through to plain Escape (dismissal, exit confirmation, etc.).
    pub(in crate::gpui_app) fn stop_pad_performance(
        &mut self,
        ev: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if !crate::stage_output::pad_stop_shortcut(ev) {
            return false;
        }
        if !ev.is_held {
            self.stop_pad_performance_now(cx);
        }
        cx.stop_propagation();
        true
    }

    /// Both the desk and Stage use this stop path. No synthetic key event,
    /// focus move, dismissal or change to physical pad ownership.
    pub(in crate::gpui_app) fn stop_pad_performance_now(&mut self, cx: &mut Context<Self>) {
        self.auto_stop();
        let busy = LoopAction::Stop.available(self.workspace.arena.drum.loop_mode(), false);
        self.fence_phrase_control();
        if !busy
            && !self.auto_drum.enabled()
            && self.pad_desk.confirm.is_none()
            && !self.gpu.phrase_auditioning()
            && !self.editing_phrases()
            && !self.phrase_strip_open()
        {
            return;
        }
        self.stop_auto_drum();
        self.pad_desk.confirm = None;
        self.cancel_phrase_actions();
        if busy {
            self.workspace.arena.drum.stop_loop();
        }
        cx.notify();
    }

    pub(in crate::gpui_app) fn pad_editor_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let escape = event.keystroke.key == "escape";
        if self.pad_desk.draft.is_some() {
            if escape && !event.is_held {
                if self.pad_desk.choosing_effect {
                    self.pad_desk.choosing_effect = false;
                } else {
                    self.close_pad_editor();
                    self.focus_handle.focus(window);
                }
            }
        } else if escape && self.pad_desk.confirm.take().is_some() {
            // Escape cancels a pending live-start confirmation, never starts it.
        } else {
            return false;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn release_mouse_pad(&mut self) {
        if let Some(i) = self.pad_desk.mouse.take() {
            self.release_hand(phrases::Hand::Pointer, i);
        }
    }

    // Capture the release even when the user has switched banks or moved out
    // of a pad. Mouse-up on an individual pad covers clicks inside one paint.
    pub(super) fn mouse_pad_guard(&self, cx: &mut Context<Self>) -> AnyElement {
        let release = std::rc::Rc::new(cx.listener(|this, _: &(), _, cx| {
            this.end_phrase_stroke();
            if this.workspace.arena.drum.set_loop_break(false) {
                cx.notify();
            }
            if this.pad_desk.mouse.is_some() {
                this.release_mouse_pad();
                cx.notify();
            }
        }));
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let down = release.clone();
                window.on_mouse_event(move |ev: &gpui::MouseDownEvent, phase, window, cx| {
                    if phase.capture() && ev.button == gpui::MouseButton::Left {
                        down(&(), window, cx);
                    }
                });
                let up = release.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase.capture() && ev.button == gpui::MouseButton::Left {
                        up(&(), window, cx);
                    }
                });
                let lost = release.clone();
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase.capture() && !ev.dragging() {
                        lost(&(), window, cx);
                    }
                });
                window.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, window, cx| {
                    if phase.capture() {
                        release(&(), window, cx);
                    }
                });
            },
        )
        .absolute()
        .size(px(1.))
        .into_any_element()
    }

    pub(super) fn automatic_button(
        &self,
        bank: PadBank,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let live = self.workspace.mode == StudioMode::OnAir;
        let active = self.auto_drum.enabled();
        let settings = self.auto_drum.settings.sanitized();
        let now = Instant::now();
        let outputs = self.has_outputs();
        let confirm = (live || outputs) && !active && self.pad_desk.confirming(settings, now);
        let key = DRUM_PADS[settings.pad].key;
        let wait = active && !self.auto_drum.listening() && settings.source != AutoSource::Bpm;
        let small = bank != PadBank::Live;
        let manual_only = settings.source != AutoSource::Song
            && self.bound_drum_effect(settings.pad) == Some(BEAT_STROBE);
        let available = active
            || (!manual_only
                && self.may_start_auto()
                && !self.pad_editor_open()
                && if live {
                    self.live_drum_bank
                } else {
                    self.may_edit_pads()
                });
        let song = settings.source == AutoSource::Song;
        let caption = if wait && !small {
            self.tr(crate::msg::performance::STOP_AUTO_EDITOR).to_owned()
        } else if wait {
            self.tr(crate::msg::performance::WAIT_STOP).to_owned()
        } else if active && song {
            self.tr(crate::msg::performance::STOP_FX).to_owned()
        } else if active {
            format!("{} {key}", self.tr(crate::msg::performance::STOP_EDITOR))
        } else if confirm {
            self.tr(crate::msg::performance::CONFIRM).to_owned()
        } else {
            strip::trigger(settings.source, key, self.prefs.english)
        };
        let english = self.prefs.english;
        let mapped = (!song).then(|| {
            self.bound_drum_effect(settings.pad)
                .map(|id| self.pad_effect_name(id))
                .unwrap_or_else(|| DRUM_PADS[settings.pad].label(english))
        });
        let tip = if wait && live {
            self.tr(crate::msg::performance::WAITING_AUDIO_CLICK_STOP_AUTO_FX)
        } else if wait {
            self.tr(crate::msg::performance::WAITING_AUDIO_CHECK_F8_CLICK_STOP)
        } else if active && live {
            self.tr(crate::msg::performance::STOP_AUTO_FX_SHIFT_ESC)
        } else if active {
            self.tr(crate::msg::performance::CLICK_STOP_RIGHT_CLICK_CHANGE_PADS)
        } else if manual_only && live {
            self.tr(crate::msg::performance::STROBE_MANUAL_ONLY)
        } else if manual_only {
            self.tr(crate::msg::performance::STROBE_MANUAL_ONLY_RIGHT_CLICK_CHANGE)
        } else if self.pad_loop_busy() {
            self.tr(crate::msg::performance::STOP_FOUR_BEAT_LOOP_FIRST)
        } else if confirm {
            self.tr(crate::msg::performance::CLICK_AGAIN_START_AUTO_FX)
        } else if live || outputs {
            self.tr(crate::msg::performance::CLICK_TWICE_START_AUTO_FX)
        } else if song {
            self.tr(crate::msg::performance::AUTO_SELECT_PADS_DRUMS_THEN_VOCALS)
        } else if settings.source == AutoSource::Bpm {
            self.tr(crate::msg::performance::FOLLOW_DESK_CLOCK_RIGHT_CLICK_SPACING)
        } else if settings.source == AutoSource::Audio {
            self.tr(crate::msg::performance::FOLLOW_BAND_SELECTED_F8_RIGHT_CLICK)
        } else {
            self.tr(crate::msg::performance::TRIGGER_SELECTED_SOUND_RIGHT_CLICK_CHANGE)
        };
        let p = self.theme.palette;
        self.keycap(format!("pads-auto-{bank:?}"), caption, active)
            .flex_shrink_0()
            .h(px(if small { 22. } else { 26. }))
            .w(px(if small { 74. } else { 94. }))
            .px_0()
            .rounded(px(6.))
            .text_size(crate::theme::compact_px(12.))
            .when(!available, |b| b.opacity(0.55).cursor_default())
            .when(confirm, |b| {
                b.text_color(to_gpui_rgb(p.arena_amber_text()))
                    .border_color(to_gpui_rgb(p.arena_amber_text()))
            })
            .when(!active && !confirm && available, |b| {
                b.text_color(to_gpui_rgb(p.arena_teal_bright()))
            })
            .tooltip(move |window, cx| {
                let Some(effect) = mapped else {
                    return gpui_component::tooltip::Tooltip::new(tip).build(window, cx);
                };
                let route = strip::trigger(settings.source, key, english);
                let detail = format!("{route}  ·  {effect}    {tip}");
                gpui_component::tooltip::Tooltip::new(detail).build(window, cx)
            })
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if !live && this.auto_drum.settings == settings {
                        this.open_pad_editor(settings.pad, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if active {
                    this.stop_auto_drum();
                    this.pad_desk.confirm = None;
                } else if !available
                    || !window.is_window_active()
                    || this.auto_drum.enabled()
                    || this.auto_drum.settings != settings
                    || (settings.source != AutoSource::Song
                        && this.bound_drum_effect(settings.pad) == Some(BEAT_STROBE))
                    || this.pad_editor_open()
                    || !this.may_start_auto()
                    || (this.workspace.mode == StudioMode::OnAir) != live
                    || this.has_outputs() != outputs
                    || (live && !this.live_drum_bank)
                    || (!live && !this.may_edit_pads())
                {
                    return;
                } else {
                    // In rehearsal the first tap starts the selected performance.
                    // On a real output, require a second *painted* confirmation.
                    let now = Instant::now();
                    if (!live && !outputs) || (confirm && this.pad_desk.confirming(settings, now)) {
                        this.pad_desk.confirm = None;
                        this.auto_drum.set_enabled(true);
                    } else {
                        this.pad_desk.confirm = Some((settings, now + CONFIRM));
                    }
                }
                this.focus_handle.focus(window);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_confirmation_expires_and_is_bound_to_the_painted_patch() {
        let now = Instant::now();
        let s = AutoSettings::default();
        let desk = PadDesk {
            confirm: Some((s, now + CONFIRM)),
            ..PadDesk::default()
        };
        assert!(desk.confirming(s, now));
        assert!(!desk.confirming(s, now + CONFIRM));
        assert!(!desk.confirming(AutoSettings { pad: 1, ..s }, now));
        assert!(!desk.confirming(
            AutoSettings {
                source: AutoSource::Bass,
                ..s
            },
            now
        ));
    }
}
