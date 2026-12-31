//! Explicit bus changes and browsing must not be the same operation.
//! While a dissolve owns Preview, one operator selection waits *off bus*.
//! It is only a preview request, never an additional launch or decoder.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Waiting {
    pad: (u16, u16),
    project: u64,
    epoch: u64,
    generation: u64,
}
impl Waiting {
    fn capture(ws: &StudioWorkspace, pad: (u16, u16)) -> Option<Self> {
        let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
        (slot.has_media && slot.offline_path.is_none()).then_some(Self {
            pad,
            project: ws.arena.project_generation,
            epoch: slot.transport.media_epoch,
            generation: slot.transport.generation,
        })
    }
    fn matches(self, ws: &StudioWorkspace) -> bool {
        Self::capture(ws, self.pad) == Some(self) && ws.slot_role_compatible(self.pad.0, self.pad.1)
    }
}

impl StudioWorkspace {
    /// Selecting the incoming pad again returns to it, without re-triggering
    /// the transport. A second press on the waiting choice unqueues it.
    pub fn browse_preview(&mut self, layer: u16, column: u16) -> bool {
        if !self.arena.take_active {
            return self.select_clip_for_preview(layer, column).is_ok();
        }
        let pad = (layer, column);
        if Some(pad) == self.arena.take_target && self.arena.selected_clip == Some(pad) {
            return self.select_clip_for_preview(layer, column).is_ok();
        }
        if Some(pad) == self.arena.take_target || self.waiting_preview() == Some(pad) {
            self.arena.waiting_preview = None;
            return true;
        }
        let Some(next) = Waiting::capture(self, pad).filter(|next| next.matches(self)) else {
            return false;
        };
        self.arena.waiting_preview = Some(next);
        true
    }

    pub fn waiting_preview(&self) -> Option<(u16, u16)> {
        self.arena
            .waiting_preview
            .filter(|v| self.arena.take_active && v.matches(self))
            .map(|v| v.pad)
    }

    /// Space must never act through a different inspector selection.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn toggle_transport_from_keyboard(&mut self) -> bool {
        if self.mode == StudioMode::Authoring && self.arena.edit_pad.is_some() {
            return false;
        }
        self.play_selected(!self.arena.clip_playing);
        true
    }

    pub fn take_serial(&self) -> u64 {
        self.arena.take_serial
    }

    /// Change direction at the current mix. Returning takes only the time
    /// already spent fading in, and never activates the incoming slot.
    pub fn return_take(&mut self, serial: u64) -> bool {
        if !self.arena.take_active
            || self.arena.take_returning
            || self.arena.take_serial != serial
            || self.arena.freeze_hold
            || self.arena.show_test_card
            || self.arena.take_target.is_none()
        {
            return false;
        }
        self.arena.take_returning = true;
        true
    }

    pub(super) fn advance_take_mix(&mut self, dt: f32) {
        let delta = dt / self.arena.take_duration.max(f32::EPSILON);
        let mix = self.arena.take_mix;
        let back = self.arena.take_returning;
        self.arena.take_mix = if back {
            (mix - delta).max(0.)
        } else {
            (mix + delta).min(1.)
        };
        if !(if back {
            self.arena.take_mix <= 0.
        } else {
            self.arena.take_mix >= 1.
        }) {
            return;
        }
        let incoming = self.arena.take_target;
        let waiting = self.arena.waiting_preview;
        self.reset_take();
        if !back {
            if let Some((l, c)) = incoming {
                self.promote_preview(l, c);
            }
        }
        if let Some(next) = waiting.filter(|next| next.matches(self)) {
            let _ = self.select_clip_for_preview(next.pad.0, next.pad.1);
        } else if incoming.is_some_and(|(_, c)| c / DECK_COLUMNS != self.arena.active_deck as u16) {
            // The user paged away during the dissolve. Do not leave an unseen
            // destination under TAKE after the old deck has left the display.
            self.save_selected_transport();
            self.arena.selected_clip = None;
            self.arena.preview_shader = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.start_take_transition();
        assert!(ws.arena.take_active);
        ws.advance_playback(ws.arena.take_seconds() * 0.4);
        ws
    }

    #[test]
    fn browse_during_dissolve_is_last_choice_only_not_another_launch() {
        let mut ws = started();
        let mix = ws.arena.take_mix;
        assert!(ws.browse_preview(0, 2));
        assert!(ws.browse_preview(0, 3));
        assert_eq!(ws.waiting_preview(), Some((0, 3)));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert_eq!(ws.arena.take_mix, mix);
        ws.advance_playback(2.);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
        assert_eq!(ws.arena.selected_clip, Some((0, 3)));
        assert!(ws.waiting_preview().is_none());
        assert!(!ws.arena.take_active);
        ws.advance_playback(4.);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
    }

    #[test]
    #[cfg(feature = "gpui-ui")]
    fn reselecting_the_incoming_pad_drops_only_the_edit_cursor_and_standby_pick() {
        let mut ws = started();
        let serial = ws.take_serial();
        let mix = ws.arena.take_mix;
        assert!(ws.browse_preview(0, 3));
        assert!(ws.select_empty_pad(1, 8));
        assert!(ws.browse_preview(0, 1));
        assert!(ws.edit_pad().is_none() && ws.arena.edit_pad.is_none());
        assert_eq!(ws.arena.selected_layer, 0);
        assert!(ws.waiting_preview().is_none());
        assert!(ws.arena.take_active);
        assert_eq!(ws.take_serial(), serial);
        assert_eq!(ws.arena.take_mix, mix);
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
        ws.advance_playback(2.);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
    }

    #[test]
    fn take_back_keeps_position_pauses_with_freeze_and_keeps_previous_program() {
        let mut ws = started();
        let serial = ws.take_serial();
        let t = ws.arena.take_seconds();
        let mix = ws.arena.take_mix;
        assert!(!ws.return_take(serial.wrapping_add(1)));
        assert!(ws.return_take(serial));
        assert!(!ws.return_take(serial));
        ws.arena.freeze_hold = true;
        ws.advance_playback(t);
        assert_eq!(ws.arena.take_mix, mix);
        ws.arena.freeze_hold = false;
        ws.advance_playback(t * 0.25);
        assert!((ws.arena.take_mix - 0.15).abs() < 0.00001);
        ws.advance_playback(t * 0.2);
        assert!(!ws.arena.take_returning && !ws.arena.take_active);
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        ws.start_take_transition();
        assert!(!ws.return_take(serial));
    }

    #[test]
    fn browsing_new_deck_does_not_kill_a_fade_or_leave_an_invisible_take() {
        let mut ws = started();
        ws.browse_preview(0, 2);
        ws.select_deck(1);
        assert!(ws.arena.take_active && ws.waiting_preview().is_none());
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        ws.advance_playback(2.);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
        assert!(ws.arena.selected_clip.is_none());
        assert_eq!(ws.arena.active_deck, 1);
    }

    #[test]
    fn newer_go_replacement_and_same_pad_cannot_leave_a_waiting_choice() {
        let mut ws = started();
        ws.browse_preview(0, 2);
        ws.browse_preview(0, 2);
        assert!(ws.waiting_preview().is_none());
        assert!(ws.browse_preview(0, 3));
        ws.clip_matrix.slot_mut(0, 3).unwrap().transport.media_epoch += 1;
        assert!(ws.waiting_preview().is_none());
        ws.advance_playback(1.);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        let mut ws = started();
        ws.browse_preview(0, 2);
        ws.trigger_clip_live(1, 1).unwrap();
        ws.advance_playback(3.);
        assert!(ws.waiting_preview().is_none() && !ws.arena.take_active);
        assert_eq!(ws.arena.selected_clip, Some((1, 1)));
    }

    #[test]
    fn external_click_does_not_apply_a_rack_on_the_free_running_beat() {
        let mut ws = StudioWorkspace::new();
        assert!(ws.audition_rack(ws.arena.effects_stack.clone()));
        assert!(ws.arm_rack());
        ws.arena.beat_phase = 0.98;
        ws.advance_transports(0.04, PictureSignals::default(), false);
        assert!(ws.arena.audition.next_beat && ws.arena.audition.draft.is_some());
        ws.advance_playback(1.);
        assert!(!ws.arena.audition.next_beat && ws.arena.audition.draft.is_none());
    }

    #[test]
    fn interrupting_a_dissolve_on_another_deck_cannot_leave_a_hidden_take() {
        for by_eject in [true, false] {
            let mut ws = started();
            ws.select_deck(1);
            if by_eject {
                ws.eject_arena_layer(0);
            } else {
                ws.cancel_take();
            }
            assert_eq!(ws.arena.selected_clip, None);
            assert!(ws.arena.preview_shader.is_none());
            let serial = ws.take_serial();
            ws.start_take_transition();
            assert_eq!(serial, ws.take_serial());
        }
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn space_on_an_edit_target_cannot_pause_the_live_clip_behind_it() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let playing = ws.arena.clip_playing;
        assert!(ws.select_empty_pad(1, 9));
        assert!(!ws.toggle_transport_from_keyboard());
        assert_eq!(ws.arena.clip_playing, playing);
        ws.arena.edit_pad = Some((1, 1));
        assert!(!ws.toggle_transport_from_keyboard());
        assert_eq!(ws.arena.clip_playing, playing);
        ws.arena.edit_pad = None;
        assert!(ws.toggle_transport_from_keyboard());
        assert_ne!(ws.arena.clip_playing, playing);
        ws.mode = StudioMode::OnAir;
        ws.arena.edit_pad = Some((1, 9));
        assert!(ws.toggle_transport_from_keyboard());
        assert_eq!(ws.arena.clip_playing, playing);
    }
}
