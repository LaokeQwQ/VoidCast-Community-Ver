//! Shared musical selector and manual overrides for F8, Sources and the inspector.
use super::{AudioFeatures, BandSelection, BeatBand, BeatResponse};

pub(super) const LANES: [BeatBand; 4] = [
    BeatBand::Drum,
    BeatBand::Inst,
    BeatBand::Vocal,
    BeatBand::Bass,
];

/// Group a detector picked by Auto for display only. A saved single-drum
/// route still names and listens to precisely the same part as before.
pub(super) fn display_lane(desk: BeatResponse, detected: BeatBand) -> BeatBand {
    match (desk.band, detected) {
        (BeatBand::Auto, BeatBand::Kick | BeatBand::Snare | BeatBand::Hats) => BeatBand::Drum,
        _ => detected,
    }
}

/// A held note can keep a routed accent high. Only an actual accepted onset
/// lights the hit indicator. Paused and muted routes still show raw input.
pub(super) fn lane_reading(
    desk: BeatResponse,
    band: BeatBand,
    inputs: Option<&(AudioFeatures, Option<AudioFeatures>)>,
) -> (f32, bool) {
    let Some((raw, routed)) = inputs else {
        return (0., false);
    };
    if raw.music.sample_rate == 0 || raw.frames_processed == 0 {
        return (0., false);
    }
    let lane = BeatResponse { band, ..desk };
    let level = unit(lane.measure(raw).level);
    let hit = routed.is_some()
        && desk.sensitivity != 0
        && lane.hit(raw).is_some_and(|h| h.age < 0.100 && h.power > 0.);
    (level, hit)
}

pub(super) fn selection(desk: BeatResponse) -> BandSelection {
    match desk.band {
        // The full kit and accompaniment use the PCM classifiers, not one
        // arbitrary contiguous frequency range.
        BeatBand::Auto | BeatBand::Drum | BeatBand::Inst => BandSelection::Auto,
        BeatBand::Kick => BandSelection::custom(35, 160),
        BeatBand::Bass => BandSelection::custom(30, 250),
        BeatBand::Vocal => BandSelection::custom(260, 3600),
        BeatBand::Snare => BandSelection::custom(150, 4500),
        BeatBand::Hats => BandSelection::custom(5000, 15000),
        BeatBand::Low => BandSelection::Low,
        BeatBand::Mid => BandSelection::Mid,
        BeatBand::High => BandSelection::High,
        BeatBand::Custom => BandSelection::custom(desk.low_hz, desk.high_hz),
    }
}

pub(super) fn unit(signal: f32) -> f32 {
    if signal.is_finite() {
        signal.clamp(0., 1.)
    } else {
        0.
    }
}

pub(super) fn percent(signal: f32) -> u16 {
    (unit(signal) * 100.).round() as u16
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Adjust {
    Low,
    High,
    Sensitivity,
    Threshold,
}

fn freq_knob(hz: u16) -> f32 {
    let minimum = f32::from(BandSelection::MIN_HZ);
    let ratio = f32::from(BandSelection::MAX_HZ) / minimum;
    (f32::from(hz) / minimum).ln() / ratio.ln()
}

fn knob_freq(norm: f32) -> u16 {
    let minimum = f32::from(BandSelection::MIN_HZ);
    let ratio = f32::from(BandSelection::MAX_HZ) / minimum;
    (minimum * ratio.powf(unit(norm))).round() as u16
}

impl Adjust {
    pub(super) fn read(self, state: BeatResponse) -> u16 {
        match self {
            Self::Low => state.low_hz,
            Self::High => state.high_hz,
            Self::Sensitivity => state.sensitivity,
            Self::Threshold => state.threshold,
        }
    }

    /// Live values are never written to the show during playback. A nudge of
    /// an adaptive threshold takes over at the value on screen, not the backup.
    pub(super) fn shown(self, state: BeatResponse, live: Option<f32>) -> u16 {
        if self == Self::Threshold && state.auto_threshold {
            if let Some(threshold) = live.filter(|t| t.is_finite()) {
                return percent(threshold);
            }
        }
        self.read(state)
    }

    pub(super) fn norm(self, value: u16) -> f32 {
        match self {
            Self::Low | Self::High => freq_knob(value),
            Self::Sensitivity => f32::from(value) / 200.,
            Self::Threshold => f32::from(value) / 100.,
        }
    }

    pub(super) fn value_at(self, norm: f32) -> u16 {
        match self {
            Self::Low | Self::High => knob_freq(norm),
            Self::Sensitivity => (unit(norm) * 200.).round() as u16,
            Self::Threshold => percent(norm),
        }
    }

    pub(super) fn auto(self, state: BeatResponse) -> Option<bool> {
        match self {
            Self::Low | Self::High => None,
            Self::Sensitivity => Some(state.auto_sensitivity),
            Self::Threshold => Some(state.auto_threshold),
        }
    }

    pub(super) fn set_auto(self, state: &mut BeatResponse, enabled: bool) {
        match self {
            Self::Low | Self::High => (),
            Self::Sensitivity => state.auto_sensitivity = enabled,
            Self::Threshold => state.auto_threshold = enabled,
        }
    }

    pub(super) fn nudge(self, state: &mut BeatResponse, forward: bool, live: Option<f32>) {
        let value = self.shown(*state, live);
        let step = if self == Self::Sensitivity { 5 } else { 1 };
        self.set(
            state,
            if forward {
                value.saturating_add(step)
            } else {
                value.saturating_sub(step)
            },
        );
    }

    pub(super) fn set(self, state: &mut BeatResponse, value: u16) {
        let width = BandSelection::MIN_WIDTH_HZ;
        match self {
            Self::Low => {
                state.band = BeatBand::Custom;
                state.low_hz = value.clamp(BandSelection::MIN_HZ, BandSelection::MAX_HZ - width);
                state.high_hz = state.high_hz.max(state.low_hz + width);
            }
            Self::High => {
                state.band = BeatBand::Custom;
                state.high_hz = value.clamp(BandSelection::MIN_HZ + width, BandSelection::MAX_HZ);
                state.low_hz = state.low_hz.min(state.high_hz - width);
            }
            // Gain is a relative trim in auto mode, an absolute setting in manual mode.
            Self::Sensitivity => state.sensitivity = value.min(200),
            Self::Threshold => {
                state.auto_threshold = false;
                state.threshold = value.min(100);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_frequency_scale_is_precise_at_both_ends() {
        for hz in BandSelection::MIN_HZ..=BandSelection::MAX_HZ {
            assert_eq!(knob_freq(freq_knob(hz)), hz);
        }
        assert_eq!(knob_freq(0.), 20);
        assert_eq!(knob_freq(1.), 16_000);
    }

    #[test]
    fn crossing_a_handle_pushes_the_other_edge_and_never_inverts_the_band() {
        let mut state = BeatResponse::default();
        for value in [0, 20, 183, 1_000, 15_999, 16_000, u16::MAX] {
            Adjust::Low.set(&mut state, value);
            assert!(state.valid());
            assert_eq!(state.band, BeatBand::Custom);
            Adjust::High.set(&mut state, value);
            assert!(state.valid());
            Adjust::Sensitivity.set(&mut state, value);
            assert!(state.valid());
            assert_eq!(state.sensitivity, value.min(200));
        }
        Adjust::High.set(&mut state, 1);
        assert_eq!((state.low_hz, state.high_hz), (20, 40));
    }

    #[test]
    fn musical_presets_leave_the_custom_window_and_legacy_filters_intact() {
        let mut desk = BeatResponse {
            low_hz: 152,
            high_hz: 1024,
            ..BeatResponse::default()
        };
        assert_eq!(selection(desk), BandSelection::Auto);
        for (band, (lo, hi)) in [
            (BeatBand::Kick, (35, 160)),
            (BeatBand::Vocal, (260, 3600)),
            (BeatBand::Bass, (30, 250)),
            (BeatBand::Snare, (150, 4500)),
            (BeatBand::Hats, (5000, 15000)),
        ] {
            desk.band = band;
            assert_eq!(selection(desk), BandSelection::custom(lo, hi));
        }
        for (band, filter) in [
            (BeatBand::Drum, BandSelection::Auto),
            (BeatBand::Inst, BandSelection::Auto),
            (BeatBand::Low, BandSelection::Low),
            (BeatBand::Mid, BandSelection::Mid),
            (BeatBand::High, BandSelection::High),
            (BeatBand::Custom, BandSelection::custom(152, 1024)),
        ] {
            desk.band = band;
            assert_eq!(selection(desk), filter);
        }
    }

    #[test]
    fn only_auto_groups_individual_drum_names() {
        let auto = BeatResponse::default();
        for band in [BeatBand::Kick, BeatBand::Snare, BeatBand::Hats] {
            assert_eq!(display_lane(auto, band), BeatBand::Drum);
            assert_eq!(display_lane(BeatResponse { band, ..auto }, band), band);
        }
        for band in LANES {
            assert_eq!(display_lane(auto, band), band);
        }
    }

    #[test]
    fn level_bars_and_per_lane_hit_lights_are_independent() {
        use voidcast_native::audio_analysis::MusicFrame;
        let desk = BeatResponse {
            auto_sensitivity: false,
            auto_threshold: false,
            threshold: 10,
            ..BeatResponse::default()
        };
        for (band, i) in LANES.into_iter().zip([
            MusicFrame::DRUM,
            MusicFrame::INST,
            MusicFrame::VOCAL,
            MusicFrame::BASS,
        ]) {
            let mut raw = AudioFeatures {
                frames_processed: 48_000,
                ..AudioFeatures::default()
            };
            raw.music.sample_rate = 48_000;
            raw.music.levels[i] = 0.25;
            raw.music.peaks[i] = 0.4;
            raw.music.attacks[i] = 0.4;
            raw.music.accents[i] = 0.85;
            raw.music.events[i] = 47_040;
            let live = (raw, Some(desk.route(&raw)));
            assert_eq!(lane_reading(desk, band, None), (0., false));
            assert_eq!(lane_reading(desk, band, Some(&live)), (0.25, true));
            for other in LANES.into_iter().filter(|b| *b != band) {
                assert_eq!(lane_reading(desk, other, Some(&live)), (0., false));
            }
            let warm = (raw, None);
            assert_eq!(lane_reading(desk, band, Some(&warm)), (0.25, false));
            for locked in [
                BeatResponse {
                    sensitivity: 0,
                    ..desk
                },
                BeatResponse {
                    threshold: 80,
                    ..desk
                },
            ] {
                assert_eq!(lane_reading(locked, band, Some(&live)), (0.25, false));
            }
            raw.frames_processed += 5_760;
            let held = (raw, Some(desk.route(&raw)));
            assert_eq!(lane_reading(desk, band, Some(&held)), (0.25, false));
            raw.music.sample_rate = 0;
            assert_eq!(lane_reading(desk, band, Some(&(raw, None))), (0., false));
        }
    }

    #[test]
    fn adaptive_readouts_are_not_edits_and_the_two_auto_switches_are_independent() {
        let mut desk = BeatResponse::default();
        let gate = Adjust::Threshold;
        let gain = Adjust::Sensitivity;
        assert_eq!((gate.auto(desk), gain.auto(desk)), (Some(true), Some(true)));
        assert_eq!(gate.shown(desk, Some(0.777)), 78);
        assert_eq!(gate.shown(desk, Some(f32::NAN)), desk.threshold);
        assert_eq!(desk, BeatResponse::default());
        gain.nudge(&mut desk, false, None);
        assert!(desk.auto_sensitivity && desk.auto_threshold);
        assert_eq!(desk.sensitivity, 95);
        gate.nudge(&mut desk, false, Some(0.777));
        assert_eq!(desk.threshold, 77);
        assert!(desk.auto_sensitivity && !desk.auto_threshold);
        assert_eq!(gate.shown(desk, Some(0.5)), 77);
        gate.set_auto(&mut desk, true);
        gain.set_auto(&mut desk, false);
        assert!(desk.auto_threshold && !desk.auto_sensitivity);
        gate.set_auto(&mut desk, false);
        assert_eq!(desk.threshold, 77);
        assert!(desk.valid());
    }

    #[test]
    fn percentage_controls_round_trip_and_do_not_overflow() {
        for (knob, max) in [(Adjust::Sensitivity, 200), (Adjust::Threshold, 100)] {
            let mut desk = BeatResponse::default();
            for step in 0..=max {
                let n = knob.norm(step);
                assert!((0.0..=1.0).contains(&n));
                assert_eq!(knob.value_at(n), step);
            }
            knob.set(&mut desk, u16::MAX);
            knob.nudge(&mut desk, true, None);
            assert_eq!(knob.read(desk), max);
            knob.set(&mut desk, 0);
            knob.nudge(&mut desk, false, None);
            assert_eq!(knob.read(desk), 0);
            assert!(desk.valid());
        }
    }
}
