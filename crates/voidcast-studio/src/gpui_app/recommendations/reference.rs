//! Filter timing evidence for ranking only; never change the performance clock.
#[cfg(any(windows, target_os = "macos"))]
use voidcast_native::audio_analysis::AudioFeatures;

#[derive(Default)]
pub(super) struct StageClock {
    followed: Option<f32>,
}

impl StageClock {
    /// apply_controls leaves the last linked BPM in the arena after a master
    /// disappears. Don't promote that same value to a manual tempo, or let a
    /// cueing master bypass the coach's on-air test through this fallback.
    pub(super) fn local(&mut self, bpm: f32, linked: bool, master: Option<f32>) -> Option<f32> {
        if !linked || self.followed != Some(bpm) {
            self.followed = None;
        }
        if linked && master.is_some_and(|v| v.clamp(40., 240.) == bpm) {
            self.followed = Some(bpm);
        }
        (self.followed.is_none() && (20.0..=300.0).contains(&bpm)).then_some(bpm)
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) fn from_audio(frame: Option<AudioFeatures>, warm: bool) -> Option<f32> {
    let f = frame?;
    // A fresh buffer may contain only silence. The analyzer retains tempo for
    // four seconds for continuity. For suggestions, require both signal and a
    // recent transient: with the 120 ms pulse decay, this spans ~1.38 s, more
    // than a beat at 55 BPM, without flickering off between ordinary kicks.
    if warm
        || !(0.8..=1.).contains(&f.tempo_confidence)
        || !(0.002..=1.).contains(&f.envelope)
        || !(0.00001..=1.).contains(&f.full_beat_pulse)
    {
        return None;
    }
    f.bpm.filter(|bpm| (20.0..=300.0).contains(bpm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_master_cannot_leak_into_local_tempo_through_preview_or_disconnect() {
        let mut clock = StageClock::default();
        assert_eq!(clock.local(115., true, None), Some(115.));
        assert_eq!(clock.local(128., true, Some(128.)), None);
        assert_eq!(clock.local(128., true, None), None);
        assert_eq!(clock.local(128., true, None), None);
        assert_eq!(clock.local(125., true, None), Some(125.));
        assert_eq!(clock.local(240., true, Some(260.)), None);
        assert_eq!(clock.local(240., false, None), Some(240.));
        assert_eq!(clock.local(115., false, Some(115.)), Some(115.));
        assert_eq!(clock.local(f32::NAN, false, None), None);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn only_active_confident_finite_audio_guides_material_choices() {
        let valid = AudioFeatures {
            bpm: Some(122.),
            tempo_confidence: 0.92,
            envelope: 0.03,
            full_beat_pulse: 0.02,
            ..AudioFeatures::default()
        };
        assert_eq!(from_audio(Some(valid), false), Some(122.));
        assert_eq!(from_audio(Some(valid), true), None);
        assert_eq!(from_audio(None, false), None);
        for invalid in [
            AudioFeatures {
                envelope: 0.,
                ..valid
            },
            AudioFeatures {
                envelope: f32::NAN,
                ..valid
            },
            AudioFeatures {
                full_beat_pulse: 0.,
                beat_pulse: 1.,
                ..valid
            },
            AudioFeatures {
                tempo_confidence: 0.79,
                ..valid
            },
            AudioFeatures {
                tempo_confidence: f32::INFINITY,
                ..valid
            },
            AudioFeatures {
                bpm: Some(f32::NAN),
                ..valid
            },
            AudioFeatures {
                bpm: Some(999.),
                ..valid
            },
            AudioFeatures { bpm: None, ..valid },
        ] {
            assert_eq!(from_audio(Some(invalid), false), None);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn changing_visual_bands_does_not_relabel_the_music_clock() {
        use voidcast_native::audio_analysis::{AudioAnalyzer, BandSelection};
        const RATE: usize = 48_000;
        let mut a = AudioAnalyzer::new(RATE as u32, 1);
        let mut kick = vec![0.; RATE / 2];
        for (i, sample) in kick.iter_mut().take(RATE / 16).enumerate() {
            *sample = 0.9 * (std::f32::consts::TAU * 55. * i as f32 / RATE as f32).sin();
        }
        for _ in 0..8 {
            a.process_mono(&kick);
        }
        let mut unfiltered = a.clone();
        for band in [BandSelection::High, BandSelection::custom(5_000, 7_000)] {
            a.set_selection(band);
            let f = a.process_mono(&kick);
            assert_eq!(f.beat_pulse, 0., "{band:?}");
            assert!(f.full_beat_pulse > 0.01);
            let quiet_fx = f.with_sensitivity(0);
            let bpm = from_audio(Some(quiet_fx), false).unwrap();
            let reference = unfiltered.process_mono(&kick);
            assert_eq!(Some(bpm), from_audio(Some(reference), false), "{band:?}");
            assert_eq!(from_audio(Some(quiet_fx), true), None);
        }
        let silence = a.process_mono(&vec![0.; RATE * 2]);
        assert!(silence.bpm.is_some());
        assert_eq!(from_audio(Some(silence), false), None);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn fresh_silent_pcm_stops_ranking_before_the_analyzer_forgets_tempo() {
        use voidcast_native::audio_analysis::AudioAnalyzer;
        const RATE: usize = 16_000;
        let mut analyzer = AudioAnalyzer::new(RATE as u32, 1);
        let mut period = vec![0.; RATE / 2];
        for (i, sample) in period.iter_mut().take(RATE / 16).enumerate() {
            *sample = 0.9 * (std::f32::consts::TAU * 55. * i as f32 / RATE as f32).sin();
        }
        let mut latest = AudioFeatures::default();
        for _ in 0..7 {
            latest = analyzer.process_mono(&period);
        }
        assert!(from_audio(Some(latest), false).is_some());
        let silent = analyzer.process_mono(&vec![0.; RATE * 2]);
        assert!(silent.bpm.is_some() && silent.tempo_confidence >= 0.8);
        assert_eq!(from_audio(Some(silent), false), None);
    }
}
