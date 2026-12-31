//! Editing is a headphone bus: the local keys, on-screen pads and
//! MIDI DrumPad notes cannot fall through to Program. Mapped transport
//! buttons and explicit Play / Next / Fill still use the live player.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::gpui_app::drum) enum Hand {
    Key,
    Pointer,
    Controller,
}

impl Hand {
    fn strike(self, drum: &mut DrumState, pad: usize, velocity: u8) {
        match self {
            Self::Key => drum.keyboard(pad, velocity),
            Self::Pointer => drum.mouse_hold(pad, velocity),
            Self::Controller => drum.midi(pad, velocity),
        }
    }
}

#[derive(Default)]
pub(super) struct Practice {
    hands: Option<Box<DrumState>>,
    pulse: super::super::pulse::PadPulse,
    rest: f32,
}

impl Practice {
    /// Never replace a real take with an old one just because its
    /// sixty-second recall window expired.
    pub(super) fn recall_source<'a>(&'a self, live: &'a DrumState) -> &'a DrumState {
        self.hands.as_deref().unwrap_or(live)
    }

    pub(super) fn silence(&mut self) {
        if let Some(hands) = self.hands.as_mut() {
            hands.silence_practice();
        }
        self.pulse = Default::default();
        self.rest = 0.;
    }

    fn press(&mut self, drum: &DrumState, source: Hand, pad: usize, velocity: u8) -> bool {
        if velocity == 0 || velocity > 127 || pad >= DRUM_PADS.len() || !drum.allows_automation(pad)
        {
            return false;
        }
        if self.hands.as_deref().is_some_and(|h| !h.same_patch(drum)) {
            *self = Self::default();
        }
        let hands = self
            .hands
            .get_or_insert_with(|| Box::new(drum.blank_patch()));
        source.strike(hands, pad, velocity);
        self.rest = 0.;
        true
    }

    pub(super) fn release(&mut self, source: Hand, pad: usize) {
        if let Some(hands) = &mut self.hands {
            source.strike(hands, pad, 0);
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn phrase_recall_ready(&self) -> bool {
        self.phrases
            .practice
            .recall_source(&self.workspace.arena.drum)
            .recall_ready()
    }

    pub(in crate::gpui_app::drum) fn pad_face(
        &self,
        index: usize,
        now: Instant,
    ) -> super::super::pulse::Face {
        let project = self.workspace.arena.project_generation;
        if self.editing_phrases() {
            let Some(private) = self.gpu.phrase_preview_drum() else {
                return Default::default();
            };
            self.phrases
                .practice
                .pulse
                .read(private, index, project, now)
        } else {
            self.pad_desk
                .pulse
                .read(&self.workspace.arena.drum, index, project, now)
        }
    }

    /// Always send releases to the original player as well. A pad already
    /// held on Program when the editor opened must not stick there.
    pub(in crate::gpui_app::drum) fn release_hand(&mut self, source: Hand, pad: usize) {
        source.strike(&mut self.workspace.arena.drum, pad, 0);
        self.phrases.practice.release(source, pad);
    }

    pub(in crate::gpui_app::drum) fn attack_hand(
        &mut self,
        source: Hand,
        pad: usize,
        velocity: u8,
    ) -> bool {
        if !self.drums_enabled() || pad >= DRUM_PADS.len() || !(1..=127).contains(&velocity) {
            return false;
        }
        if !self.editing_phrases() {
            source.strike(&mut self.workspace.arena.drum, pad, velocity);
            self.register_pad_hit(pad);
            self.domo.strike();
            return true;
        }
        if self.phrases.project != self.workspace.arena.project_generation
            || !self.may_try_phrase()
            || self.command_surface.is_some()
        {
            return false;
        }
        if !self
            .phrases
            .practice
            .press(&self.workspace.arena.drum, source, pad, velocity)
        {
            self.phrases.notify(self.tr(crate::msg::performance::PAD_MANUAL_USE_DECK));
            return false;
        }
        let Some(hands) = self.phrases.practice.hands.as_deref() else {
            return false;
        };
        if !self.gpu.sync_phrase_hands(&self.workspace, hands) {
            self.reject_practice();
            return false;
        }
        self.workspace.arena.drum.forget_recall();
        self.phrases
            .practice
            .pulse
            .hit(hands, pad, self.phrases.project, Instant::now());
        self.domo.strike();
        true
    }

    pub(super) fn preview_glide(&mut self, pads: [usize; 2], old: [u8; 2], next: [u8; 2]) -> bool {
        if !self.may_try_phrase() {
            return false;
        }
        let live = &self.workspace.arena.drum;
        let practice = &mut self.phrases.practice;
        if practice
            .hands
            .as_deref()
            .is_some_and(|hands| !hands.same_patch(live))
        {
            self.reject_practice();
            return false;
        }
        let hands = practice
            .hands
            .get_or_insert_with(|| Box::new(live.blank_patch()));
        for i in 0..2 {
            if old[i] == next[i] {
                continue;
            }
            if !hands.glide_pressure(pads[i], next[i]) {
                self.reject_practice();
                return false;
            }
        }
        practice.rest = 0.;
        if !self.gpu.sync_phrase_voices(&self.workspace, hands, true) {
            self.reject_practice();
            return false;
        }
        self.workspace.arena.drum.forget_recall();
        for i in 0..2 {
            if old[i] == 0 && next[i] > 0 {
                practice
                    .pulse
                    .hit(hands, pads[i], self.phrases.project, Instant::now());
            }
        }
        true
    }

    fn reject_practice(&mut self) {
        self.stop_draft_preview();
        self.phrases.practice = Practice::default();
        self.phrases.notify(self.tr(crate::msg::performance::PREVIEW_STOPPED_CHECK_PICTURE_TRANSITIONS_STROBE));
    }

    pub(super) fn advance_hands(&mut self, dt: f32) {
        let Some(hands) = self.phrases.practice.hands.as_deref() else {
            return;
        };
        if !self.may_try_phrase()
            || !hands.same_patch(&self.workspace.arena.drum)
            || !dt.is_finite()
            || dt < 0.
        {
            self.stop_draft_preview();
            self.phrases.practice = Practice::default();
            return;
        }
        // A GPU veto between two UI ticks is final. Do not silently
        // reopen the monitor with an old, possibly held, gesture.
        let active = hands.manual_active();
        if active && !self.gpu.phrase_auditioning() {
            self.reject_practice();
            return;
        }
        let Some(hands) = self.phrases.practice.hands.as_deref_mut() else {
            return;
        };
        hands.advance_with_bpm(dt, self.workspace.arena.bpm);
        // Let the dry picture breathe in short gaps. Replacing it with
        // the idle card between every strike makes the monitor flicker.
        let rest = &mut self.phrases.practice.rest;
        *rest = if active || hands.manual_active() {
            0.
        } else {
            (*rest + dt).min(2.)
        };
        if self.gpu.phrase_auditioning()
            && !self
                .gpu
                .sync_phrase_voices(&self.workspace, hands, *rest < 1.65)
        {
            self.reject_practice();
        }
    }

    pub(in crate::gpui_app) fn phrase_hands_strip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let playing = self.workspace.arena.drum.loop_mode() == DrumLoopMode::Playing;
        let title = if !self.may_try_phrase() {
            self.tr(crate::msg::performance::PAD_PREVIEW_PAUSED)
        } else {
            self.tr(crate::msg::performance::PREVIEW_ONLY_PADS_KEYS_MIDI_DRUM)
        };
        let help = if self.auto_drum.enabled() || playing {
            self.tr(crate::msg::performance::SHIFT_ESC_STOP_LOOP_AUTO_FX)
        } else {
            self.tr(crate::msg::performance::HOLD_SUSTAIN_SHIFT_SOFT_HITS_RECALL)
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px(px(10.))
            .h(px(22.))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                div()
                    .text_size(crate::theme::compact_px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_amber_text()))
                    .child(title),
            )
            .child(
                self.body_text(help)
                    .text_size(crate::theme::compact_px(11.)),
            );
        let controls = v_flex()
            .gap(px(4.))
            .w(px(84.))
            .flex_shrink_0()
            .child(self.phrase_recall_key(29., cx))
            .child(self.phrase_groove_key(29., cx));
        let body = h_flex()
            .w_full()
            .h(px(76.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .bg(to_gpui_rgb(p.arena_panel()))
            .items_center()
            .gap(px(7.))
            .px(px(8.))
            .child(controls)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.drum_grid(62., PadBank::Live, false, cx)),
            );
        v_flex().w_full().flex_shrink_0().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_hands_can_recall_a_take_without_moving_program_even_on_the_same_pad() {
        let mut live = DrumState::default();
        live.keyboard(0, 77);
        let original = live.clone();
        let mut private = Practice::default();
        assert_eq!(private.recall_source(&live), &original);
        assert!(private.press(&live, Hand::Controller, 3, 96));
        assert!(private.press(&live, Hand::Key, 0, 74));
        private.hands.as_mut().unwrap().advance_with_bpm(0.14, 120.);
        assert!(private.press(&live, Hand::Pointer, 0, 105));
        private.release(Hand::Key, 0);
        assert!(private.hands.as_ref().unwrap().local_held(0));
        private.hands.as_mut().unwrap().advance_with_bpm(0.11, 120.);
        private.release(Hand::Pointer, 0);
        private.silence();
        assert!(!private.hands.as_ref().unwrap().manual_active());
        let take = private.recall_source(&live).recall_phrase().unwrap();
        assert_eq!(take.lanes()[3][0], 96);
        assert_eq!(take.lanes()[0][0], 74);
        assert!(take.lanes()[0].contains(&105));
        assert_eq!(live, original);
    }

    #[test]
    fn private_strobe_and_bad_gestures_are_never_sent_to_program_or_memory() {
        let mut live = DrumState::default();
        assert!(live.set_effect(7, Some(3)));
        let before = live.clone();
        let mut private = Practice::default();
        for (pad, velocity) in [(7, 120), (8, 120), (0, 128), (4, 0)] {
            assert!(!private.press(&live, Hand::Pointer, pad, velocity));
        }
        assert!(private.hands.is_none());
        assert_eq!(live, before);
    }
}
