//! Per-band camera envelope, updated once per presented frame. This does not
//! change the PCM meters, estimated tempo or sensitivity saved by the VJ.
use super::Trigger;
use voidcast_native::audio_analysis::{AudioBand, AudioFeatures, BandSelection, MusicFrame};

pub(crate) const ZOOM_DEPTH: f32 = 0.70;
const FLOOR: f32 = 0.008;
const MIN_RISE: f32 = 0.0048;
const REARM: f32 = 0.155;

fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Peak on the downbeat, not a quarter-beat late as with a sine LFO.
/// Slight anticipation is only used with an explicit, predictable clock.
pub(crate) fn clock(phase: f32) -> f32 {
    if !phase.is_finite() {
        return 0.;
    }
    let t = phase.rem_euclid(1.);
    1. - ease((t - 0.055) / 0.57) + ease((t - 0.91) / 0.09)
}

fn unit(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(0., 1.)
    } else {
        0.
    }
}

pub(crate) fn cross_floor(f: &AudioFeatures) -> f32 {
    (0.05 * unit(f.low).max(unit(f.mid)).max(unit(f.high))).max(FLOOR)
}

/// Softly return a bipolar modulation to its authored centre at the noise
/// floor. No made-up FFT or envelope while waiting for the first PCM block.
pub(crate) fn fft(f: &AudioFeatures) -> Option<f32> {
    let level = unit(f.selected_level);
    (level > FLOOR).then(|| 0.5 + (level - 0.5) * ease((level - FLOOR) / (0.040 - FLOOR)))
}

pub(crate) fn env(f: &AudioFeatures) -> Option<f32> {
    let full = unit(f.envelope);
    let level = unit(f.low)
        .max(unit(f.mid))
        .max(unit(f.high))
        .max(unit(f.selected_level));
    (level > FLOOR).then(|| {
        (full * 0.55 + unit(f.beat_pulse) * 0.45) * ease((level - FLOOR) / (0.040 - FLOOR))
    })
}

// Prefer a short attack over the meter's slow RMS tail. Hold long enough
// that headless output and 24/30 Hz monitors can show the same accent.
fn envelope(age: f32) -> f32 {
    1. - ease((age - 0.043) / 0.192)
}

fn levels(f: &AudioFeatures) -> [f32; 4] {
    [f.selected_level, f.low, f.mid, f.high].map(|x| (unit(x) - FLOOR).max(0.))
}

// The bleed gate can fall when a kick ends. Only apply it to the
// output, never to the onset history: the treble did not get louder.
fn gated(f: &AudioFeatures, mut values: [f32; 4]) -> [f32; 4] {
    let extra = cross_floor(f) - FLOOR;
    for x in &mut values[1..] {
        *x = (*x - extra).max(0.);
    }
    values
}

/// Keep a small contribution from the held note, then normalize the
/// accent against recent peaks. A finite knee avoids amplifying silence.
fn strength(level: f32, peak: f32, accent: f32) -> f32 {
    let held = 0.14 * level / (0.12 + level);
    let hit = (level / (0.036 + 0.48 * peak)).min(1.).sqrt();
    held + (hit - held) * unit(accent)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Levels {
    lanes: [f32; 4],
    instruments: [f32; MusicFrame::COUNT],
    hit: f32,
}

impl Levels {
    /// A stateless scene build (or the first preview before the render
    /// loop has ticked) can still use the last real detector pulse.
    pub(crate) fn initial(f: &AudioFeatures) -> Self {
        let values = gated(f, levels(f));
        let pulse = (unit(f.beat_pulse) * 1.40).min(1.).powi(2);
        let mut lanes = values.map(|x| strength(x, x, 0.));
        lanes[0] = strength(values[0], values[0], pulse);
        let mut result = Self {
            lanes,
            instruments: [0.; MusicFrame::COUNT],
            hit: strength(values[0], values[0], 1.) * pulse,
        };
        result.music(f);
        result
    }

    fn music(&mut self, f:&AudioFeatures) {
        if !f.music.routed {
            self.instruments = [0.; MusicFrame::COUNT];
            return;
        }
        // In routed PCM the sample clock has already latched and released
        // each accent. Never discover a second beat from a gain/route change.
        self.instruments = std::array::from_fn(|i| unit(f.music.accents[i]));
        self.hit = unit(f.beat_pulse);
        self.lanes[0] = self.hit.max(0.12 * unit(f.selected_level));
    }

    pub(crate) fn zoom(self, source: Trigger) -> f32 {
        match source {
            Trigger::Off => 1.,
            Trigger::Band => self.lanes[0],
            Trigger::Bass => self.lanes[1],
            Trigger::Mids => self.lanes[2],
            Trigger::Treble => self.lanes[3],
            Trigger::Hit => self.hit,
            Trigger::Drum => self.instruments[MusicFrame::DRUM],
            Trigger::Inst => self.instruments[MusicFrame::INST],
            Trigger::Kick => self.instruments[MusicFrame::KICK],
            Trigger::Vocal => self.instruments[MusicFrame::VOCAL],
            Trigger::BassLine => self.instruments[MusicFrame::BASS],
            Trigger::Snare => self.instruments[MusicFrame::SNARE],
            Trigger::Hats => self.instruments[MusicFrame::HATS],
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Lane {
    floor: f32,
    peak: f32,
    previous: f32,
    age: f32,
    armed: bool,
}

impl Lane {
    fn seed(level: f32) -> Self {
        Self {
            floor: level,
            peak: level,
            previous: level,
            age: 1.,
            armed: true,
        }
    }

    fn advance(&mut self, x: f32, dt: f32, audible: bool, detector: bool) {
        self.peak = x.max(self.peak * (-dt / 1.5).exp());
        let rise = x - self.floor;
        let threshold = MIN_RISE + self.floor * 0.08 + self.peak * 0.022;
        // Integrate small increases across successive meter blocks. A
        // sustained note must settle or fall before it can strike again.
        if rise < threshold * 0.4 {
            self.armed = true;
        }
        let attack = self.armed && x > self.previous && rise >= threshold;
        if audible && self.age >= REARM && (attack || detector) {
            self.age = 0.;
            self.armed = false;
            self.floor = x;
        } else {
            self.floor = x.min(self.floor + rise * (1. - (-dt / 0.063).exp()));
        }
        self.previous = x;
    }
}

/// History is local to this composer, not the project. No allocation, no
/// capture lock and no clocks or callbacks on the audio thread.
#[derive(Default)]
pub(crate) struct PulseBank {
    lanes: [Lane; 4],
    source: Option<(BandSelection, AudioBand, u64)>,
    gain: u16,
    last_update: f32,
    last_block: f32,
    detector: f32,
    current: Levels,
}

impl PulseBank {
    pub(crate) fn advance(&mut self, f: &AudioFeatures, now: f32, gain: u16) {
        if !now.is_finite() {
            *self = Self::default();
            return;
        }
        let key = (f.selection, f.selected_band, f.frames_processed);
        if gain == 0 {
            // Filtered snapshots can still be in flight when the operator
            // turns sensitivity all the way down. Mute immediately.
            self.source = Some(key);
            self.gain = 0;
            self.current = Levels::default();
            return;
        }
        let raw = levels(f);
        let values = gated(f, raw);
        let pulse = unit(f.beat_pulse);
        let dt = now - self.last_update;
        let block_dt = now - self.last_block;
        let edited = self.source.is_some() && self.gain != gain;
        self.gain = gain;
        let reset = edited
            || self.source.is_none_or(|(selection, _, frame)| {
                selection != f.selection || f.frames_processed < frame
            })
            || !(0.0..=0.5).contains(&dt)
            || block_dt > 0.5;
        if reset {
            self.lanes = raw.map(Lane::seed);
            self.last_block = now;
        } else if self
            .source
            .is_some_and(|(_, band, _)| band != f.selected_band)
        {
            // Follow the new band's own history. Seeding it with the current
            // value here would eat the first quiet onset after an Auto switch.
            // Do not inherit an old accent from a previously unselected band.
            let next = match f.selected_band {
                AudioBand::Low => self.lanes[1],
                AudioBand::Mid => self.lanes[2],
                AudioBand::High => self.lanes[3],
                AudioBand::Custom => Lane::seed(raw[0]),
            };
            self.lanes[0] = Lane {
                age: self.lanes[0].age,
                ..next
            };
        }
        self.last_update = now;
        if !reset {
            for lane in &mut self.lanes {
                lane.age = (lane.age + dt).min(1.);
            }
        }
        if reset || self.source != Some(key) {
            // An edit or a stale/repeated frame is not a new kick.
            let selected_hit =
                pulse > 0.14 && (self.source.is_none() || (!reset && pulse > self.detector + 0.08));
            for (i, lane) in self.lanes.iter_mut().enumerate() {
                // A tiny crossover residual can exceed the raw rise test.
                // Require the same minimum above the bleed gate before
                // amplifying it as a separate kick on a fixed band.
                let audible = if i == 0 {
                    values[i] > 0.
                } else {
                    values[i] >= MIN_RISE
                };
                lane.advance(
                    raw[i],
                    block_dt.clamp(0., 0.5),
                    audible,
                    i == 0 && selected_hit,
                );
            }
            self.detector = pulse;
            self.last_block = now;
            self.source = Some(key);
        }
        self.current.lanes = std::array::from_fn(|i| {
            let lane = self.lanes[i];
            strength(values[i], lane.peak, envelope(lane.age))
        });
        let lane = self.lanes[0];
        self.current.hit = strength(values[0], lane.peak, 1.) * envelope(lane.age);
        self.current.music(f);
    }

    pub(crate) fn read(&self, f: &AudioFeatures) -> Levels {
        if self.source == Some((f.selection, f.selected_band, f.frames_processed)) {
            self.current
        } else {
            Levels::initial(f)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_native::audio_analysis::AudioAnalyzer;

    #[test]
    fn explicit_clock_peaks_at_zero_not_a_quarter_beat_late() {
        assert_eq!(clock(0.), 1.);
        assert_eq!(clock(1.), clock(0.));
        assert!(clock(0.25) < 0.8);
        assert_eq!(clock(0.8), 0.);
        assert!(clock(0.99) > 0.95);
        assert_eq!(clock(f32::NAN), 0.);
    }

    #[test]
    fn meters_silence_noise_and_corruption_never_drive_controls() {
        for level in [f32::NEG_INFINITY, f32::INFINITY, f32::NAN, -1., 0., 0.007] {
            let f = AudioFeatures {
                low: level,
                mid: level,
                high: level,
                selected_level: level,
                envelope: level,
                beat_pulse: 1.,
                ..Default::default()
            };
            assert_eq!(fft(&f), None);
            assert_eq!(env(&f), None);
            let mut bank = PulseBank::default();
            bank.advance(&f, 0., 100);
            for z in [Levels::initial(&f), bank.read(&f)] {
                for trigger in [
                    Trigger::Band,
                    Trigger::Hit,
                    Trigger::Bass,
                    Trigger::Mids,
                    Trigger::Treble,
                ] {
                    assert_eq!(z.zoom(trigger), 0.);
                }
                assert_eq!(z.zoom(Trigger::Off), 1.);
            }
        }
    }

    #[test]
    fn replayed_blocks_and_gain_or_filter_edits_do_not_forge_an_attack() {
        let mut bank = PulseBank::default();
        let mut f = AudioFeatures {
            selected_level: 0.18,
            beat_pulse: 1.,
            frames_processed: 700,
            ..Default::default()
        };
        bank.advance(&f, 0., 100);
        assert!(bank.read(&f).zoom(Trigger::Hit) > 0.95);
        for now in [0.3, 0.52, 1.30, 0.] {
            bank.advance(&f, now, 100);
            assert_eq!(bank.read(&f).zoom(Trigger::Hit), 0.);
        }
        bank.advance(&f, 0.001, 0);
        assert_eq!(bank.read(&f).zoom(Trigger::Band), 0.);
        f.frames_processed += 512;
        f.selected_level = 0.36;
        bank.advance(&f, 0.016, 200);
        assert_eq!(bank.read(&f).zoom(Trigger::Hit), 0.);
        f.frames_processed += 512;
        f.beat_pulse = 0.;
        f.selected_level = 0.97;
        f.selection = BandSelection::High;
        bank.advance(&f, 0.032, 200);
        assert_eq!(bank.read(&f).zoom(Trigger::Hit), 0.);
        f.frames_processed = 0;
        f.selected_level = 0.1;
        f.beat_pulse = 0.95;
        bank.advance(&f, 0.048, 200);
        assert_eq!(bank.read(&f).zoom(Trigger::Hit), 0.);
    }

    #[test]
    fn first_auto_mid_attack_keeps_crossover_tail_out_of_the_bass_rack() {
        let mut bank = PulseBank::default();
        bank.advance(&AudioFeatures::default(), 0., 100);
        let f = AudioFeatures {
            selected_band: AudioBand::Mid,
            selected_level: 0.257,
            mid: 0.257,
            low: 0.0136,
            high: 0.006,
            frames_processed: 400,
            ..Default::default()
        };
        bank.advance(&f, 1. / 120., 100);
        let out = bank.read(&f);
        assert!(out.zoom(Trigger::Bass) < 0.01);
        assert!(out.zoom(Trigger::Mids) > 0.9);
        assert!(out.zoom(Trigger::Hit) > 0.9);
    }

    #[test]
    fn held_treble_is_not_retriggered_by_a_bass_drum() {
        let mut bank = PulseBank::default();
        for tick in 0..180 {
            let low = if tick % 24 < 4 { 0.87 } else { 0. };
            let f = AudioFeatures {
                selection: BandSelection::High,
                selected_band: AudioBand::High,
                low,
                selected_level: 0.08,
                high: 0.08,
                beat: low > 0.,
                full_beat_pulse: low,
                frames_processed: tick,
                ..Default::default()
            };
            bank.advance(&f, tick as f32 / 60., 100);
            let v = bank.read(&f);
            assert_eq!(v.zoom(Trigger::Hit), 0.);
            assert!(v.zoom(Trigger::Treble) < 0.10);
            assert!(v.zoom(Trigger::Band) < 0.10);
            if tick >= 24 && tick % 24 == 0 {
                assert!(v.zoom(Trigger::Bass) > 0.90);
            }
        }
    }

    #[test]
    fn quiet_pcm_hits_land_once_per_kick_without_a_bpm_lock_or_cross_bleed() {
        // No beat metadata: fixed sine bursts in a block-fed local analyzer.
        // A 3% source is under the detector's fixed manual accent threshold.
        for (band, hz, wrong) in [
            (BandSelection::Low, 80., Trigger::Treble),
            (BandSelection::High, 5600., Trigger::Bass),
            (BandSelection::custom(60, 110), 80., Trigger::Treble),
            (BandSelection::Auto, 80., Trigger::Treble),
            (BandSelection::Auto, 5600., Trigger::Bass),
            (BandSelection::Auto, 850., Trigger::Bass),
        ] {
            for n in [400, 1600] {
                let mut audio = AudioAnalyzer::new(48_000, 1);
                let mut bank = PulseBank::default();
                audio.set_selection(band);
                let quiet = audio.process_mono(&[0.; 2048]);
                bank.advance(&quiet, 0., 100);
                let mut chunk = vec![0.; n];
                for kick in 0..6 {
                    let mut count = 0;
                    let mut prev = 0.;
                    let mut peak = 0_f32;
                    // 150 BPM. The camera should land below the next hit,
                    // even at the low display rate and a narrow passband.
                    for block in 0..19_200 / n {
                        for (i, sample) in chunk.iter_mut().enumerate() {
                            let t = (block * n + i) as f32 / 48_000.;
                            *sample = if t < 0.065 {
                                (std::f32::consts::TAU * t * hz).sin() * 0.03
                            } else {
                                0.
                            };
                        }
                        let f = audio.process_mono(&chunk);
                        let elapsed = (block + 1) as f32 * n as f32 / 48_000.;
                        bank.advance(&f, kick as f32 * 0.4 + elapsed, 100);
                        let frame = bank.read(&f);
                        let hit = frame.zoom(Trigger::Hit);
                        assert!(frame.zoom(wrong) < 0.01);
                        if hit > 0.2 && prev <= 0.2 {
                            assert!(elapsed <= 0.1, "{band:?} latency={elapsed}");
                            count += 1;
                        }
                        peak = peak.max(hit);
                        prev = hit;
                    }
                    assert_eq!(count, 1, "{band:?} kick {kick}");
                    assert!(peak > 0.45 && prev == 0.);
                }
            }
        }
    }
}
