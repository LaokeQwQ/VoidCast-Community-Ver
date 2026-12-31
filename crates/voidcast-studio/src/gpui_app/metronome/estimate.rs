//! Prefer the continuous sample-clock grid. For timestamp-only devices,
//! require a repeating pulse on one lane before it can drive the clock.
//! A latched event is a timestamp, not a new hit on each UI or worker tick.
use voidcast_native::audio_analysis::{AudioFeatures, MusicFrame};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Estimate {
    pub(super) bpm: f32,
    pub(super) frame: u64,
    pub(super) confidence: f32,
}

#[derive(Default)]
pub(super) struct Tracker {
    rate: u32,
    frame: u64,
    last_anchor: u64,
    kick: Lane,
    drum: Lane,
}

#[derive(Default)]
struct Lane {
    edges: [u64; 5], // Newest first. Unconfirmed edges can start a new tempo.
    lock: Option<Estimate>,
}

impl Tracker {
    pub(super) fn update(&mut self, raw: &AudioFeatures, preferred_bpm: f32) -> Option<Estimate> {
        let music = &raw.music;
        let rate = music.sample_rate;
        let now = raw.frames_processed;
        if music.routed || !(8_000..=192_000).contains(&rate) || now == 0 {
            *self = Self::default();
            return None;
        }
        if self.rate != rate || now < self.frame {
            *self = Self {
                rate,
                ..Self::default()
            };
        }
        self.frame = now;
        if let Some(frame) = raw.tempo_frame {
            // Event snapshots can skip attacks when the UI thread is busy.
            // Never reconstruct the tempo a second time from those sparse
            // events, or promote stale hints while the stream is reacquiring.
            let bpm = raw.bpm.filter(|bpm| (55.0..=200.0).contains(bpm))?;
            let confidence = raw.tempo_confidence;
            if frame == 0
                || frame < self.last_anchor
                || frame > now
                || now - frame > u64::from(rate) * 2
                || !(0.3..=1.0).contains(&confidence)
            {
                return None;
            }
            self.last_anchor = frame;
            return Some(Estimate { bpm, frame, confidence });
        }
        let kick = self.kick.read(music, MusicFrame::KICK, now);
        let drum = self.drum.read(music, MusicFrame::DRUM, now);
        // A sparse kick on beats 1 and 3 can agree with a faster kit playing
        // every beat. Use the prior only to resolve that ambiguity, never to
        // fold an independently measured slow/fast song towards a default.
        let (primary, secondary) = match (kick, drum) {
            (Some(k), Some(d))
                if k.bpm < 90.
                    && (d.bpm / k.bpm - 2.).abs() < 0.09
                    && (preferred_bpm - d.bpm).abs() < d.bpm * 0.18 =>
            {
                (drum, kick)
            }
            _ => (kick, drum),
        };
        // Switching lanes must not re-anchor to a strike from the past.
        let lead = primary
            .filter(|e| e.frame >= self.last_anchor)
            .or_else(|| secondary.filter(|e| e.frame >= self.last_anchor))?;
        self.last_anchor = lead.frame;
        Some(lead)
    }
}

impl Lane {
    fn read(&mut self, music: &MusicFrame, lane: usize, now: u64) -> Option<Estimate> {
        let rate = music.sample_rate;
        let minute = rate as f32 * 60.;
        let hit = music.events[lane];
        let is_kick = lane == MusicFrame::KICK;
        if hit > self.edges[0]
            && hit <= now
            && now - hit <= u64::from(rate) / 6
            && strong_edge(music, lane)
        {
            self.edges.rotate_right(1);
            self.edges[0] = hit;
            let hint = if is_kick { music.period } else { 0 };
            // A new hit exactly between two good beats is not evidence for
            // double time, even if this happens for a whole bar. Keep following
            // the existing pulse while real edges continue to agree with it.
            self.lock = match self.lock {
                Some(old) if (hit - old.frame) as f32 * old.bpm <= minute * 2.5 => {
                    Some(follow(old, hit, minute, hint).unwrap_or(old))
                }
                _ => self.acquire(minute, hint, is_kick),
            };
        }
        let mut estimate = self.lock?;
        // Bridge a missed beat, but never keep a beat alive from a held note,
        // an old period, or a stream of off-grid hits.
        let age = (now - estimate.frame) as f32 * estimate.bpm / minute;
        if age > 2.5 {
            self.lock = None;
            return None;
        }
        estimate.confidence *= 1. - 0.25 * (age - 1.1).max(0.);
        Some(estimate)
    }

    fn acquire(&self, minute: f32, hint: u32, is_kick: bool) -> Option<Estimate> {
        if self.edges[4] == 0 {
            return None;
        }
        let steps: [f32; 4] = std::array::from_fn(|i| (self.edges[i] - self.edges[i + 1]) as f32);
        let mean = steps.iter().sum::<f32>() / 4.;
        // Agree on a pulse or a smooth ramp. One stray fill, even if very
        // loud, cannot halve the tempo or change the phase of an existing lock.
        let spread = steps
            .iter()
            .map(|step| (step - mean).abs())
            .fold(0., f32::max)
            / mean;
        let rising = steps.windows(2).all(|w| w[0] > w[1]);
        let falling = steps.windows(2).all(|w| w[0] < w[1]);
        let ramp =
            (rising || falling) && steps.windows(2).all(|w| (w[0] - w[1]).abs() < mean * 0.07);
        if spread > 0.055 && !ramp {
            return None;
        }
        let period = if ramp {
            0.75 * steps[0] + 0.25 * steps[1]
        } else {
            mean
        };
        let bpm = minute / period;
        if !(40.0..=220.0).contains(&bpm) {
            return None;
        }
        let confirmed = (hint as f32 - mean).abs() < mean * 0.06;
        let quality = if confirmed {
            0.97
        } else if is_kick {
            0.88
        } else {
            0.80
        };
        Some(Estimate {
            bpm,
            frame: self.edges[0],
            confidence: quality - spread.min(0.06) * 1.8,
        })
    }
}

fn strong_edge(music: &MusicFrame, lane: usize) -> bool {
    let accent = music.accents[lane];
    let level = music.attacks[lane];
    let gate = if lane == MusicFrame::KICK { 0.52 } else { 0.60 };
    (gate..=1.).contains(&accent)
        && (0.0025..=1.).contains(&level)
        && level >= 0.10 * music.peaks[lane]
        && level >= 0.95 * music.floors[lane]
}

fn follow(old: Estimate, frame: u64, minute: f32, hint: u32) -> Option<Estimate> {
    let period = minute / old.bpm;
    let gap = (frame - old.frame) as f32;
    let beats = (gap / period).round();
    let error = gap - period * beats;
    if !(1.0..=2.0).contains(&beats) || error.abs() > period * 0.12 {
        return None;
    }
    // The native multi-hit kick period suppresses analysis-hop jitter on a
    // steady track. Discard it during a ramp; it lags the instantaneous beat.
    let target = hint as f32;
    let next = if (target - period).abs() < period * 0.016 && error.abs() < period * 0.018 {
        (period + target) * 0.5
    } else {
        period + error * 0.55 / beats
    };
    let weight = if beats == 1. { 0.98 } else { 0.82 };
    Some(Estimate {
        bpm: (minute / next).clamp(40., 220.),
        frame,
        confidence: 0.65 * old.confidence + 0.35 * (weight - error.abs() / period),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_native::audio_analysis::AudioAnalyzer;

    fn hit(rate: u32, frame: u64, lane: usize) -> AudioFeatures {
        let mut raw = AudioFeatures {
            frames_processed: frame + u64::from(rate) / 100,
            ..Default::default()
        };
        raw.music.sample_rate = rate;
        raw.music.events[lane] = frame;
        raw.music.attacks[lane] = 0.4;
        raw.music.accents[lane] = 0.9;
        raw
    }

    fn kick(frame: u64) -> AudioFeatures {
        hit(48_000, frame, MusicFrame::KICK)
    }

    #[test]
    fn skipped_ui_frames_do_not_reestimate_the_input_grid() {
        let mut tracker = Tracker::default();
        let mut sample = kick(48_000);
        sample.bpm = Some(128.);
        sample.tempo_confidence = 0.95;
        sample.tempo_frame = Some(45_000);
        let first = tracker.update(&sample, 100.).unwrap();
        assert_eq!(first.frame, 45_000);
        assert_eq!(first.bpm, 128.);
        sample.frames_processed += 1000;
        assert_eq!(tracker.update(&sample, 140.), Some(first));
        sample.frames_processed = 95_000;
        sample.tempo_frame = Some(90_000);
        assert_eq!(tracker.update(&sample, 160.).unwrap().bpm, 128.);
        for frame in [0, 61_000, 96_000] {
            sample.tempo_frame = Some(frame);
            assert!(tracker.update(&sample, 120.).is_none());
        }
        sample.tempo_frame = Some(90_000);
        sample.frames_processed += 4 * 48_000;
        assert_eq!(tracker.update(&sample, 120.), None);
        sample.tempo_frame = Some(sample.frames_processed);
        sample.bpm = Some(f32::NAN);
        assert!(tracker.update(&sample, 120.).is_none());
    }

    #[test]
    fn detects_a_real_pcm_kick_train_across_packet_boundaries() {
        let period = 24_000;
        let mut pcm = vec![0.; 8 * period];
        for beat in pcm.chunks_exact_mut(period) {
            for (sample, x) in beat[..3000].iter_mut().enumerate() {
                *x = 0.8 * (std::f32::consts::TAU * 55. * sample as f32 / 48_000.).sin();
            }
        }
        let mut analyzer = AudioAnalyzer::new(48_000, 1);
        let mut tracker = Tracker::default();
        let mut last = None;
        for packet in pcm.chunks(511) {
            last = tracker.update(&analyzer.process_mono(packet), 128.);
        }
        let last = last.unwrap();
        assert!((last.bpm - 120.).abs() < 1., "{last:?}");
        assert!(last.confidence > 0.8 && last.frame > 7 * period as u64);
    }

    #[test]
    fn slow_and_fast_kicks_survive_the_prior_but_not_a_format_change() {
        let mut tracker = Tracker::default();
        for (rate, bpm) in [(44_100, 64.), (48_000, 174.), (96_000, 200.)] {
            let step = (rate as f32 * 60. / bpm).round() as u64;
            for i in 1..=8 {
                let raw = hit(rate, i * step, MusicFrame::KICK);
                let result = tracker.update(&raw, 128.);
                if i <= 4 {
                    assert!(result.is_none());
                } else {
                    assert!((result.unwrap().bpm - bpm).abs() < 0.1);
                }
            }
        }
        assert_eq!(tracker.update(&Default::default(), 128.), None);
    }

    #[test]
    fn follows_ramps_and_recovers_from_an_abrupt_change() {
        let mut tracker = Tracker::default();
        let mut frame = 0;
        for (i, bpm) in (105..=150).chain((115..150).rev()).step_by(3).enumerate() {
            frame += (2_880_000. / bpm as f32).round() as u64;
            let result = tracker.update(&kick(frame), 128.);
            if i >= 4 {
                let est = result.unwrap();
                assert!((est.bpm - bpm as f32).abs() < 3., "{bpm} {est:?}");
                assert_eq!(est.frame, frame);
            }
        }
        for _ in 0..6 {
            frame += 18_000;
            tracker.update(&kick(frame), 128.);
        }
        assert_eq!(tracker.update(&kick(frame), 128.).unwrap().bpm, 160.);
    }

    #[test]
    fn ignores_fill_hits_and_one_missing_beat_then_expires_latched_edges() {
        let mut tracker = Tracker::default();
        let mut raw = kick(1);
        for i in 1..=10 {
            if i == 7 {
                continue;
            }
            let frame = i * 24_000;
            raw = kick(frame);
            let result = tracker.update(&raw, 120.);
            if i >= 5 {
                assert_eq!(result.unwrap().frame, frame);
                assert_eq!(result.unwrap().bpm, 120.);
                assert_eq!(tracker.update(&raw, 120.), result);
                if i < 10 {
                    let fill = tracker.update(&kick(frame + 12_000), 120.).unwrap();
                    assert_eq!(fill.frame, frame);
                }
            }
        }
        raw.music.period = 24_000;
        raw.bpm = Some(120.);
        raw.tempo_confidence = 1.;
        raw.frames_processed += 3 * 24_000;
        assert_eq!(tracker.update(&raw, 120.), None);
    }

    #[test]
    fn sustained_subdivisions_do_not_double_the_pulse_or_reanchor_to_an_offbeat() {
        let mut tracker = Tracker::default();
        for i in 1..=6 {
            tracker.update(&kick(32_000 * i), 90.);
        }
        for i in 13..=36 {
            let result = tracker.update(&kick(i * 16_000), 90.).unwrap();
            assert_eq!(result.bpm, 90.);
            assert_eq!(result.frame, (i / 2) * 32_000);
        }
        assert_eq!(tracker.update(&kick(24_000), 90.), None);
    }

    #[test]
    fn drum_can_lead_without_kicks_or_fill_a_half_time_kick() {
        let mut tracker = Tracker::default();
        for i in 1..=16 {
            let frame = i * 24_000;
            let mut raw = hit(48_000, frame, MusicFrame::DRUM);
            if i == 12 {
                // A single missed kit event should not select half-time.
                raw.music.events[MusicFrame::DRUM] = 0;
            }
            if i % 2 == 0 {
                raw.music.events[MusicFrame::KICK] = frame;
                raw.music.attacks[MusicFrame::KICK] = 0.5;
                raw.music.accents[MusicFrame::KICK] = 0.9;
            }
            let result = tracker.update(&raw, 128.);
            if i >= 5 {
                assert_eq!(result.unwrap().bpm, 120.);
                let expected = if i == 12 { frame - 24_000 } else { frame };
                assert_eq!(result.unwrap().frame, expected);
                if i == 15 {
                    // A different prior cannot put the clock back on beat 14.
                    assert_eq!(tracker.update(&raw, 60.).unwrap().frame, frame);
                }
            }
        }
    }

    #[test]
    fn noise_stale_latches_and_presentation_copies_never_start_a_clock() {
        for (accent, level, routed, lag) in [
            (0.41, 0.1, false, 0),
            (0.88, 0.0002, false, 0),
            (f32::NAN, 1., false, 0),
            (0.9, 0.5, true, 0),
            (0.9, 0.5, false, 24_000),
        ] {
            let mut tracker = Tracker::default();
            for i in 1..=16 {
                let mut raw = kick(i * 24_000);
                raw.music.accents[MusicFrame::KICK] = accent;
                raw.music.attacks[MusicFrame::KICK] = level;
                raw.music.routed = routed;
                raw.frames_processed += lag;
                raw.music.period = 24_000;
                assert_eq!(tracker.update(&raw, 128.), None);
            }
        }
    }
}
