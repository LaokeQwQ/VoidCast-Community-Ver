//! Momentary visual break. Duck the recorded voices only; the transport,
//! live players, automatic accents and the authored picture keep running.
use super::{phrases::REHEARSAL, DrumLoopMode, DrumState, Phase, Strike};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct LoopBreak {
    held: bool,
    depth: f32,
}

impl LoopBreak {
    /// Called by DrumState::advance after validating dt. Reverse a partial
    /// fade in place, without jumping to either endpoint on repeated presses.
    pub(super) fn advance(&mut self, dt: f32) {
        // Snap the endpoints across f32 frame splits (e.g. 60 × 1 ms).
        const EPS: f32 = 0.00001;
        if self.held {
            self.depth += dt / 0.060;
            if self.depth >= 1. - EPS {
                self.depth = 1.;
            }
        } else if self.depth > 0. {
            self.depth -= dt / 0.090;
            if self.depth <= EPS {
                self.depth = 0.;
            }
        }
    }
}

impl DrumState {
    /// True on an accepted edge, not on repeat events. Release must always
    /// work even if another transport operation has just become pending.
    pub fn set_loop_break(&mut self, held: bool) -> bool {
        if held == self.loop_break_held() {
            return false;
        }
        let player = &mut self.looper;
        if held
            && (player.mode != DrumLoopMode::Playing
                || player.active == Some(REHEARSAL)
                || player.pending.is_some())
        {
            return false;
        }
        if !held && player.break_fx.depth == 1. {
            // The clock still serviced every gate edge. Resume any gate
            // still open at this tick, never a tail from a muted strike.
            for voice in player.voices.iter_mut().flatten() {
                if voice.phase != Phase::Held {
                    *voice = Strike::default();
                }
            }
        }
        player.break_fx.held = held;
        true
    }

    pub fn loop_break_held(&self) -> bool {
        self.looper.break_fx.held
    }

    /// Smoothstep gives the FX a soft landing and a soft return at any BPM.
    pub fn loop_gain(&self) -> f32 {
        let x = 1. - self.looper.break_fx.depth;
        x * x * (3. - 2. * x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::DrumPhrase;

    fn gate() -> DrumPhrase {
        DrumPhrase::single_hold(0, 0, 16, 127).unwrap()
    }

    fn playing() -> DrumState {
        let mut d = DrumState::default();
        assert!(d.launch_phrase(&gate(), 1, false));
        d
    }

    fn full(d: &DrumState) {
        assert!(!d.loop_break_held());
        assert_eq!(d.loop_gain(), 1.);
    }

    #[test]
    fn only_a_stable_program_loop_accepts_break() {
        let mut d = DrumState::default();
        full(&d);
        assert!(!d.set_loop_break(true));
        d.arm_loop();
        assert!(!d.set_loop_break(true));
        d.mouse(0, 127);
        assert!(!d.set_loop_break(true));
        d.advance_with_bpm(2., 120.);
        assert!(d.set_loop_break(true));
        d.stop_loop();
        full(&d);
        assert!(!d.set_loop_break(true));
        d.clear_loop();
        assert!(d.start_rehearsal(&gate()));
        assert!(!d.set_loop_break(true));

        let mut d = playing();
        assert!(d.launch_phrase(&gate(), 2, false));
        assert!(!d.set_loop_break(true));
        assert!(d.cancel_phrase_change());
        assert!(d.launch_phrase(&gate(), 3, true));
        assert!(!d.set_loop_break(true));
        d.advance_with_bpm(2., 120.);
        assert!(d.phrase_fill_active());
        assert!(!d.set_loop_break(true));
        d.advance_with_bpm(2., 120.);
        assert!(d.set_loop_break(true));
    }

    #[test]
    fn fade_timing_is_in_seconds_and_repeated_edges_are_continuous() {
        let mut d = playing();
        assert!(!d.set_loop_break(false));
        assert_eq!(d.level(0), 1.);
        assert!(d.set_loop_break(true));
        assert_eq!(d.loop_gain(), 1.);
        d.advance_with_bpm(0.030, 73.);
        assert!((d.level(0) - 0.5).abs() < 0.00001);
        assert!(!d.set_loop_break(true));
        d.advance_with_bpm(0.030, 192.);
        assert_eq!(d.loop_gain(), 0.);
        assert_eq!(d.level(0), 0.);
        assert!(d.set_loop_break(false));
        assert_eq!(d.level(0), 0.);
        d.advance_with_bpm(0.045, 192.);
        let mid = d.level(0);
        assert!((mid - 0.5).abs() < 0.00001);
        assert!(d.set_loop_break(true));
        assert_eq!(d.level(0), mid);
        d.advance_with_bpm(0.015, 192.);
        let partial = d.level(0);
        assert!(partial > 0. && partial < mid);
        assert!(d.set_loop_break(false));
        assert_eq!(d.level(0), partial);
        d.advance_with_bpm(0.090, 60.);
        full(&d);
        assert_eq!(d.level(0), 1.);
    }

    #[test]
    fn tempo_change_across_downbeat_keeps_phase_without_catching_up_hidden_hits() {
        let phrase = gate()
            .with_step(1, 0, 127)
            .unwrap()
            .with_step(2, 1, 104)
            .unwrap();
        let mut d = DrumState::default();
        assert!(d.launch_phrase(&phrase, 1, false));
        let mut reference = d.clone();
        assert!(d.set_loop_break(true));
        // Three beats at 120, one at 60. The hidden downbeat is a fresh
        // full-level tap on the unmuted transport when the hold is lifted.
        for (dt, bpm) in [(1.5, 120.), (1., 60.)] {
            d.advance_with_bpm(dt, bpm);
            reference.advance_with_bpm(dt, bpm);
            assert_eq!(d.looper.tick, reference.looper.tick);
            assert_eq!(d.level(0), 0.);
        }
        assert_eq!(d.loop_step(), Some(0));
        assert_eq!(reference.level(1), 1.);
        assert!(d.set_loop_break(false));
        d.advance_with_bpm(0.090, 120.);
        reference.advance_with_bpm(0.090, 120.);
        assert_eq!(d.level(0), 1.);
        assert_eq!(d.level(1), 0.);
        assert!(reference.level(1) > 0.);
        d.advance_with_bpm(0.035, 120.);
        reference.advance_with_bpm(0.035, 120.);
        assert_eq!(d.loop_step(), Some(1));
        assert_eq!(d.looper.tick, reference.looper.tick);
        assert_eq!(d.level(2), 104. / 127.);
        assert_eq!(d.level(2), reference.level(2));
        assert!(d.matches_phrase(&phrase));
        assert_eq!(d.active_phrase(), Some(1));
    }

    #[test]
    fn frame_splits_reach_exact_silence_and_a_gate_ending_there_stays_off() {
        let phrase = DrumPhrase::single_hold(0, 0, 1, 127).unwrap();
        let mut d = DrumState::default();
        assert!(d.launch_phrase(&phrase, 1, false));
        d.set_loop_break(true);
        for _ in 0..60 {
            d.advance_with_bpm(0.001, 120.);
        }
        assert_eq!(d.loop_gain(), 0.);
        d.advance_with_bpm(0.065, 120.);
        assert_eq!(d.loop_step(), Some(1));
        d.set_loop_break(false);
        for _ in 0..90 {
            d.advance_with_bpm(0.001, 120.);
            assert_eq!(d.level(0), 0.);
        }
        full(&d);
    }

    #[test]
    fn live_sources_on_the_same_pad_are_not_ducked() {
        for source in [
            DrumState::keyboard,
            DrumState::mouse_hold,
            DrumState::midi,
            DrumState::automatic,
        ] {
            let mut d = playing();
            let mut dry = DrumState::default();
            assert!(d.set_loop_break(true));
            d.advance_with_bpm(0.06, 120.);
            source(&mut d, 0, 90);
            source(&mut dry, 0, 90);
            assert_eq!(d.level(0), 90. / 127.);
            d.advance_with_bpm(0.02, 120.);
            dry.advance_with_bpm(0.02, 120.);
            assert_eq!(d.level(0), dry.level(0));
            assert_eq!(d.loop_gain(), 0.);
        }
    }

    #[test]
    fn invalid_frames_focus_loss_stop_and_rearm_never_latch_break() {
        let mut d = playing();
        d.set_loop_break(true);
        d.advance_with_bpm(0.03, 120.);
        let snapshot = d.clone();
        for dt in [0., -1., f32::NAN, f32::INFINITY] {
            d.advance_with_bpm(dt, 120.);
            d.advance(dt);
            assert_eq!(d, snapshot);
        }
        d.cancel_local();
        full(&d);
        assert_eq!(d.level(0), 1.);
        assert_eq!(d.loop_step(), snapshot.loop_step());
        for stop in [DrumState::stop_loop, DrumState::end_rehearsal] {
            let mut d = snapshot.clone();
            stop(&mut d);
            full(&d);
            assert!(d.play_loop());
            assert_eq!(d.level(0), 1.);
        }
        for reset in [DrumState::clear_loop, DrumState::clear, DrumState::arm_loop] {
            let mut d = snapshot.clone();
            reset(&mut d);
            full(&d);
        }
        let mut d = snapshot;
        d.advance_with_bpm(f32::MAX, 120.);
        assert_eq!(d.loop_gain(), 0.);
        d.advance_with_bpm(0.01, f32::NAN);
        full(&d);
        assert_eq!(d.loop_mode(), DrumLoopMode::Stopped);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn break_does_not_change_the_authored_picture_or_live_pad_fx() {
        use voidcast_native::renderer::FxChainInput;
        let mut d = playing();
        d.set_loop_break(true);
        d.advance_with_bpm(0.06, 120.);
        let original = FxChainInput {
            glitch_tear: 0.21,
            strobe_enabled: true,
            ..Default::default()
        };
        let mut fx = original;
        d.apply_fx(&mut fx);
        assert_eq!(fx, original);
        d.keyboard(0, 127);
        d.apply_fx(&mut fx);
        assert_eq!(
            fx,
            FxChainInput {
                radial_shift_px: 32. * 0.88,
                punch_zoom: 0.16,
                ..original
            }
        );
    }
}
