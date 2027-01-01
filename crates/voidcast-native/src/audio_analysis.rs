//! Allocation-free audio features for VJ visual modulation.
//!
//! This module deliberately only analyzes caller-supplied PCM. It does not open
//! a microphone, a DJ mixer, or a CDJ/Denon device. A capture/loopback adapter
//! can feed its samples here without doing DSP work on the driver's callback.

mod music;
mod tempo;
pub use music::MusicFrame;

const MAX_CHANNELS: usize = 8;
const LOW_CUTOFF_HZ: f32 = 160.0;
const MID_CUTOFF_HZ: f32 = 2_000.0;
const ENERGY_ATTACK_SEC: f32 = 0.025;
const ENERGY_RELEASE_SEC: f32 = 0.20;
const ENVELOPE_ATTACK_SEC: f32 = 0.008;
const ENVELOPE_RELEASE_SEC: f32 = 0.16;
const BASELINE_SEC: f32 = 1.2;
const BEAT_REFRACTORY_SEC: f32 = 0.16;
const PULSE_DECAY_SEC: f32 = 0.12;

/// Auto chooses one of the three fixed bands. Custom is selected explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioBand {
    Low,
    Mid,
    High,
    Custom,
}

/// Select a specific frequency range, or let the analyzer follow the most
/// prominent band with hysteresis to avoid flickering between neighbors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BandSelection {
    Low,
    Mid,
    High,
    Custom {
        low_hz: u16,
        high_hz: u16,
    },
    #[default]
    Auto,
}

impl BandSelection {
    pub const MIN_HZ: u16 = 20;
    pub const MAX_HZ: u16 = 16_000;
    pub const MIN_WIDTH_HZ: u16 = 20;

    /// Keep the bounds ordered and wide enough for live use. A one-hertz
    /// passband can take seconds to settle, even on a high-rate device.
    pub fn custom(low_hz: u16, high_hz: u16) -> Self {
        let lo = low_hz
            .min(high_hz)
            .clamp(Self::MIN_HZ, Self::MAX_HZ - Self::MIN_WIDTH_HZ);
        let hi = low_hz
            .max(high_hz)
            .clamp(lo + Self::MIN_WIDTH_HZ, Self::MAX_HZ);
        Self::Custom {
            low_hz: lo,
            high_hz: hi,
        }
    }

    fn band(self) -> Option<AudioBand> {
        match self {
            Self::Low => Some(AudioBand::Low),
            Self::Mid => Some(AudioBand::Mid),
            Self::High => Some(AudioBand::High),
            Self::Custom { .. } => Some(AudioBand::Custom),
            Self::Auto => None,
        }
    }
}

/// Snapshot returned for one processed PCM block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioFeatures {
    /// Smoothed RMS amplitude for each band, clamped to 0–1.
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// Smoothed full-band envelope, useful for slow breathing/pulsing.
    pub envelope: f32,
    /// A held 0–1 transient pulse, restricted to the chosen range in manual modes.
    pub beat_pulse: f32,
    /// Unscaled, full-mix onset decay. Tempo consumers must not depend on
    /// the range or sensitivity selected for visual effects.
    pub full_beat_pulse: f32,
    /// Consensus tempo of the input, independent of visual band selection.
    /// None until the input supports a repeatable pulse.
    pub bpm: Option<f32>,
    /// Sample position of the latest pulse on the estimated beat grid (not
    /// a physical drum trigger). A continuous stream publishes Some(0) while
    /// acquiring or after losing lock; event-only sources leave this as None.
    pub tempo_frame: Option<u64>,
    /// Confidence of the stable tempo estimate, from 0 to 1.
    pub tempo_confidence: f32,
    /// Strength of the strongest attack in the last block, 0–1.
    pub transient: f32,
    /// True for a block that crossed the full-signal beat detector threshold.
    pub beat: bool,
    /// Effective band selected by explicit choice or Auto.
    pub selected_band: AudioBand,
    /// Identifies the producing filter, including its exact cutoffs. A late
    /// block from an old range must never animate the newly selected range.
    pub selection: BandSelection,
    /// The selected band's RMS value, ready to map to an FX/transform.
    pub selected_level: f32,
    /// Number of complete input frames consumed since reset.
    pub frames_processed: u64,
    /// Independent, time-stamped attack detectors for performance routing.
    pub music: MusicFrame,
}

/// Alias kept for consumers that prefer a generic frame name in a capture API.
pub type AnalysisFrame = AudioFeatures;

impl AudioFeatures {
    /// Apply visual gain once to a raw snapshot. Metering and tempo always
    /// reflect the actual input, even when the performance controls are muted.
    #[must_use]
    pub fn with_sensitivity(mut self, percent: u16) -> Self {
        let gain = f32::from(percent.min(200)) / 100.;
        let adjust = |x: f32| {
            if x.is_finite() {
                (x * gain).clamp(0., 1.)
            } else {
                0.
            }
        };
        self.selected_level = adjust(self.selected_level);
        self.beat_pulse = adjust(self.beat_pulse);
        self
    }
}

impl Default for AudioFeatures {
    fn default() -> Self {
        Self {
            low: 0.0,
            mid: 0.0,
            high: 0.0,
            envelope: 0.0,
            beat_pulse: 0.0,
            full_beat_pulse: 0.0,
            bpm: None,
            tempo_frame: None,
            tempo_confidence: 0.0,
            transient: 0.0,
            beat: false,
            selected_band: AudioBand::Low,
            selection: BandSelection::Auto,
            selected_level: 0.0,
            frames_processed: 0,
            music: MusicFrame::default(),
        }
    }
}

/// Power-complementary ninth-order Butterworth split. Two parallel all-pass
/// paths use alternating pole pairs; their sum and difference give the low
/// and high bands. A single-pole split leaked bass into the mid control even
/// an octave below crossover. Here that steady-state leak is about −54 dB.
/// Coefficients are shared by all channels and computed only at setup/reset.
#[derive(Debug, Clone)]
struct Crossover {
    real: f64,
    pairs: [[f64; 2]; 4],
}

#[derive(Debug, Clone, Copy, Default)]
struct SplitState {
    real: f64,
    pairs: [[f64; 2]; 4],
}

impl Crossover {
    fn new(rate: u32, cutoff: f32) -> Self {
        // Prewarp before the bilinear transform. Use double precision for
        // the 160 Hz section even with a 192 kHz input clock.
        let g = (core::f64::consts::PI * f64::from(cutoff) / f64::from(rate)).tan();
        Self {
            real: (g - 1.) / (g + 1.),
            pairs: core::array::from_fn(|i| {
                let damping = 2. * ((i as f64 + 0.5) * core::f64::consts::PI / 9.).sin();
                let inv = 1. / (1. + damping * g + g * g);
                [2. * (g * g - 1.) * inv, (1. - damping * g + g * g) * inv]
            }),
        }
    }

    #[inline]
    fn split(&self, state: &mut SplitState, x: f64) -> (f64, f64) {
        let mut path = [x, x];
        for (i, &[a, b]) in self.pairs.iter().enumerate() {
            // All-pass numerator is the reversed denominator [b, a, 1].
            let input = path[i % 2];
            let z = &mut state.pairs[i];
            let out = b * input + z[0];
            z[0] = a * (input - out) + z[1];
            z[1] = input - b * out;
            path[i % 2] = out;
        }
        let odd = self.real * path[0] + state.real;
        state.real = path[0] - self.real * odd;
        (0.5 * (path[1] + odd), 0.5 * (path[1] - odd))
    }
}

// The fixed crossovers are not a good fit for a narrow user range. For
// example, slicing 900–1100 Hz with two independent 9th-order crossovers
// would leave the neighbouring 800 Hz tone very audible to a visual layer.
// Transform one Butterworth prototype into a band-pass instead. Each pair
// of prototype poles yields two real biquads, both with zeros at DC and
// Nyquist. Coefficients are shared; opposite-phase channels never mix.
const BAND_SECTIONS: usize = 8;

#[derive(Debug, Clone)]
struct BandPass {
    coeff: [[f64; 3]; BAND_SECTIONS],
    delay: [[[f64; 2]; BAND_SECTIONS]; MAX_CHANNELS],
    fade: f64,
    fade_step: f64,
}

impl BandPass {
    fn new(rate: u32, low_hz: u16, high_hz: u16) -> Option<Self> {
        // A narrow source (e.g. an 8 kHz clip scan) may not contain the
        // requested band at all. Do not fold it onto a different frequency.
        let hi = f64::from(high_hz).min(0.499 * f64::from(rate));
        if f64::from(low_hz) >= hi {
            return None;
        }
        let scale = core::f64::consts::PI / f64::from(rate);
        let lo = (scale * f64::from(low_hz)).tan();
        let hi = (scale * hi).tan();
        let width = hi - lo;
        let center_sq = hi * lo;
        let mut coeff = [[0.; 3]; BAND_SECTIONS];
        for (i, pair) in coeff.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            // For pole p, solve s² - width*p*s + center² = 0. Use the
            // product of the roots to avoid cancellation for wide bands.
            let angle = (i as f64 + 0.5) * core::f64::consts::PI / BAND_SECTIONS as f64;
            let x = width * 0.5 * angle.cos();
            let y = width * 0.5 * angle.sin();
            let re = x * x - y * y - center_sq;
            let mag = re.hypot(2. * x * y);
            let real = x + ((mag + re) * 0.5).sqrt();
            let imag = y + ((mag - re) * 0.5).sqrt();
            let norm = real * real + imag * imag;
            for (biquad, ratio) in pair.iter_mut().zip([1., center_sq / norm]) {
                let a = 2. * real * ratio;
                let b = norm * ratio * ratio;
                let inv = 1. / (1. + a + b);
                *biquad = [width * inv, 2. * (b - 1.) * inv, (1. - a + b) * inv];
            }
        }
        Some(Self {
            coeff,
            delay: [[[0.; 2]; BAND_SECTIONS]; MAX_CHANNELS],
            fade: 0.,
            fade_step: (f64::from(high_hz - low_hz) * 0.8).min(62.5) / f64::from(rate),
        })
    }

    #[inline]
    fn sample(&mut self, channel: usize, mut x: f64) -> f32 {
        // Starting at an arbitrary point of a waveform creates a broadband
        // edge. Ease the new filter in over 16 ms, slower for narrow slices.
        if self.fade < 1. {
            if channel == 0 {
                self.fade = (self.fade + self.fade_step).min(1.);
            }
            x *= self.fade * self.fade * (3. - 2. * self.fade);
        }
        for (&[g, a, b], z) in self.coeff.iter().zip(&mut self.delay[channel]) {
            let input = g * x;
            x = input + z[0];
            z[0] = z[1] - a * x;
            z[1] = -input - b * x;
        }
        x as f32
    }
}

/// Small streaming analyzer with three fixed meters and an optional custom band.
///
/// Feed mono samples with [`process_mono`](Self::process_mono), or interleaved
/// channel samples with [`process_interleaved`](Self::process_interleaved).
/// The hot path uses fixed-size state and never allocates or waits. Input values
/// are made finite and clamped to `[-1, 1]`; an incomplete interleaved frame is
/// ignored. The recommended call cadence is 5–30 ms per block.
#[derive(Debug, Clone)]
pub struct AudioAnalyzer {
    sample_rate_hz: u32,
    channels: usize,
    bass: Crossover,
    treble: Crossover,
    filters: [[SplitState; 2]; MAX_CHANNELS],
    custom: Option<BandPass>,
    band_energy: [f32; 4],
    manual_baseline: f32,
    manual_previous: f32,
    manual_refractory: u32,
    manual_pulse: f32,
    envelope: f32,
    baseline: f32,
    low_baseline: f32,
    previous_envelope: f32,
    previous_low: f32,
    pulse: f32,
    energy_attack_alpha: f32,
    energy_release_alpha: f32,
    envelope_attack_alpha: f32,
    envelope_release_alpha: f32,
    baseline_alpha: f32,
    pulse_decay: f32,
    refractory_left: u32,
    selection: BandSelection,
    auto_band: AudioBand,
    frames_processed: u64,
    music: music::Tracker,
    features: AudioFeatures,
}

impl AudioAnalyzer {
    /// Construct with a fixed sample format. Rate is clamped to 8–192 kHz and
    /// channel count to 1–8 so accidentally invalid device metadata cannot
    /// make the realtime path divide by zero or index outside fixed storage.
    pub fn new(sample_rate_hz: u32, channels: u16) -> Self {
        let sample_rate_hz = sample_rate_hz.clamp(8_000, 192_000);
        let channels = usize::from(channels.clamp(1, MAX_CHANNELS as u16));
        Self {
            sample_rate_hz,
            channels,
            bass: Crossover::new(sample_rate_hz, LOW_CUTOFF_HZ),
            treble: Crossover::new(sample_rate_hz, MID_CUTOFF_HZ),
            filters: [[SplitState::default(); 2]; MAX_CHANNELS],
            custom: None,
            band_energy: [0.0; 4],
            manual_baseline: 0.,
            manual_previous: 0.,
            manual_refractory: 0,
            manual_pulse: 0.,
            envelope: 0.0,
            baseline: 0.0,
            low_baseline: 0.0,
            previous_envelope: 0.0,
            previous_low: 0.0,
            pulse: 0.0,
            energy_attack_alpha: time_alpha(sample_rate_hz, ENERGY_ATTACK_SEC),
            energy_release_alpha: time_alpha(sample_rate_hz, ENERGY_RELEASE_SEC),
            envelope_attack_alpha: time_alpha(sample_rate_hz, ENVELOPE_ATTACK_SEC),
            envelope_release_alpha: time_alpha(sample_rate_hz, ENVELOPE_RELEASE_SEC),
            baseline_alpha: time_alpha(sample_rate_hz, BASELINE_SEC),
            pulse_decay: (-1.0 / (sample_rate_hz as f32 * PULSE_DECAY_SEC)).exp(),
            refractory_left: 0,
            selection: BandSelection::Auto,
            auto_band: AudioBand::Low,
            frames_processed: 0,
            music: music::Tracker::new(sample_rate_hz),
            features: AudioFeatures::default(),
        }
    }

    pub fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn set_selection(&mut self, selection: BandSelection) {
        let selection = match selection {
            BandSelection::Custom { low_hz, high_hz } => BandSelection::custom(low_hz, high_hz),
            other => other,
        };
        if self.selection == selection {
            return;
        }
        self.custom = match selection {
            BandSelection::Custom { low_hz, high_hz } => {
                BandPass::new(self.sample_rate_hz, low_hz, high_hz)
            }
            _ => None,
        };
        self.band_energy[3] = 0.;
        self.music.reset_custom();
        self.features.music = self.music.result;
        self.selection = selection;
        self.refresh_selection();
        self.features.selection = self.selection;
        self.features.selected_band = self.selected_band();
        self.features.selected_level = self.selected_level().clamp(0.0, 1.0);
        self.manual_baseline = self.features.selected_level;
        self.manual_previous = self.features.selected_level;
        self.manual_refractory = 0;
        self.manual_pulse = 0.;
        self.features.beat_pulse = self.selected_pulse();
    }

    pub fn selection(&self) -> BandSelection {
        self.selection
    }

    #[inline]
    fn bands(&mut self, channel: usize, sample: f32) -> [f32; 4] {
        let x = if sample.is_finite() {
            sample.clamp(-1., 1.)
        } else {
            0.
        };
        let [bass, treble] = &mut self.filters[channel];
        let (low, rest) = self.bass.split(bass, f64::from(x));
        let (mid, high) = self.treble.split(treble, rest);
        // A device can start halfway through a loud bass wave. An abrupt
        // edge excites the upper crossover even though no treble is present.
        // Ease in only its output at stream start/reset; the low-frequency
        // kick detector and live changes between bands stay responsive.
        let frames = self.sample_rate_hz * 36 / 1000;
        let (mid, high) = if self.frames_processed < u64::from(frames) {
            let t = (2. * self.frames_processed as f64 / f64::from(frames) - 1.).max(0.);
            let fade = t * t * (3. - 2. * t);
            (mid * fade, high * fade)
        } else {
            (mid, high)
        };
        let custom = self
            .custom
            .as_mut()
            .map_or(0., |filter| filter.sample(channel, f64::from(x)));
        let bands = [low as f32, mid as f32, high as f32, custom];
        self.music.channel(channel, x, bands);
        bands
    }

    /// Analyze interleaved PCM. Samples beyond the final complete frame are
    /// ignored. Returns the latest snapshot; an empty block preserves the
    /// last values and reports no new beat event.
    pub fn process_interleaved(&mut self, samples: &[f32]) -> AudioFeatures {
        let frame_count = samples.len() / self.channels;
        if frame_count == 0 {
            return self.finish_block(false, 0.0);
        }

        let mut beat = false;
        let mut max_transient = 0.0f32;
        for frame in samples[..frame_count * self.channels].chunks_exact(self.channels) {
            let inv_channels = 1.0 / self.channels as f32;
            let mut low_sq = 0.0;
            let mut mid_sq = 0.0;
            let mut high_sq = 0.0;
            let mut custom_sq = 0.0;
            for (channel, sample) in frame.iter().copied().enumerate() {
                let [lo, mid, hi, custom] = self.bands(channel, sample);
                low_sq += lo * lo;
                mid_sq += mid * mid;
                high_sq += hi * hi;
                custom_sq += custom * custom;
            }

            // Average power, not samples: opposite-phase inputs must not cancel.
            let power = [
                low_sq * inv_channels,
                mid_sq * inv_channels,
                high_sq * inv_channels,
                custom_sq * inv_channels,
            ];
            self.update_frame(power, &mut beat, &mut max_transient);
            self.music.advance(self.frames_processed, self.channels);
        }
        self.finish_block(beat, max_transient)
    }

    /// Analyze mono PCM without creating an interleaved temporary buffer.
    /// When constructed for a multi-channel format this treats each supplied
    /// sample as the mono mix input and does not change the configured format.
    pub fn process_mono(&mut self, samples: &[f32]) -> AudioFeatures {
        let mut beat = false;
        let mut max_transient = 0.0f32;
        for &sample in samples {
            let power = self.bands(0, sample).map(|s| s * s);
            self.update_frame(power, &mut beat, &mut max_transient);
            self.music.advance(self.frames_processed, 1);
        }
        self.finish_block(beat, max_transient)
    }

    /// Clear filter/transient state while preserving the configured band mode.
    pub fn reset(&mut self) {
        let selection = self.selection;
        *self = Self::new(self.sample_rate_hz, self.channels as u16);
        self.set_selection(selection);
    }

    fn update_frame(&mut self, power: [f32; 4], beat: &mut bool, max_transient: &mut f32) {
        for (index, square) in power.into_iter().enumerate() {
            let old = self.band_energy[index];
            let alpha = if square > old {
                self.energy_attack_alpha
            } else {
                self.energy_release_alpha
            };
            self.band_energy[index] = (old + alpha * (square - old)).max(0.0);
        }
        let env = ((self.band_energy[0] + self.band_energy[1] + self.band_energy[2]) / 3.0).sqrt();
        let env_alpha = if env > self.envelope {
            self.envelope_attack_alpha
        } else {
            self.envelope_release_alpha
        };
        self.envelope += env_alpha * (env - self.envelope);
        let low = self.band_energy[0].sqrt();
        self.baseline += self.baseline_alpha * (self.envelope - self.baseline);
        self.low_baseline += self.baseline_alpha * (low - self.low_baseline);
        let slope = self.envelope - self.previous_envelope;
        // Compare attack rates in level/second. Per-sample thresholds
        // silently lose the same kick as the device clock rises.
        // Scale the low threshold with the signal as well: the normal
        // ripple of a sustained bass note is not a second attack.
        let low_rise = (low - self.previous_low) * self.sample_rate_hz as f32;
        let rise = slope * self.sample_rate_hz as f32;
        *max_transient =
            (*max_transient).max((slope.max(0.0) / (self.baseline * 0.9 + 0.015)).clamp(0.0, 1.0));
        if self.refractory_left > 0 {
            self.refractory_left -= 1;
        }
        if self.refractory_left == 0
            && (low > self.low_baseline * 1.35 + 0.025 && low_rise > (low * 7.).max(1.6)
                || self.envelope > self.baseline * 1.7 + 0.045 && rise > 8.)
        {
            *beat = true;
            self.pulse = 1.0;
            self.refractory_left = (self.sample_rate_hz as f32 * BEAT_REFRACTORY_SEC) as u32;
        } else {
            self.pulse *= self.pulse_decay;
        }
        self.previous_envelope = self.envelope;
        self.previous_low = low;
        if self.selection != BandSelection::Auto {
            // An ongoing note in one band must not accent kicks in another.
            // Keep the independent full-band BPM estimator running unchanged.
            let level = self.selected_level();
            let rise = (level - self.manual_previous) * self.sample_rate_hz as f32;
            // A narrow-band onset can ring longer than the refractory time.
            // Track sustained notes faster than the global tempo detector.
            self.manual_baseline += self.energy_attack_alpha * (level - self.manual_baseline);
            self.manual_previous = level;
            self.manual_refractory = self.manual_refractory.saturating_sub(1);
            if self.manual_refractory == 0
                && level > self.manual_baseline * 1.12 + 0.025
                && rise > (level * 7.).max(1.6)
            {
                self.manual_pulse = 1.;
                self.manual_refractory = (self.sample_rate_hz as f32 * BEAT_REFRACTORY_SEC) as u32;
            } else {
                self.manual_pulse *= self.pulse_decay;
            }
        }
        self.frames_processed = self.frames_processed.saturating_add(1);
    }

    fn finish_block(&mut self, beat: bool, transient: f32) -> AudioFeatures {
        self.refresh_selection();
        let music = self.music.result;
        // A drum onset is an event; the pulse persists through syncopation
        // and fills. Use the same sample clock for the meter, DJ assist and FX.
        let tempo = self.music.tempo.result;
        self.features = AudioFeatures {
            music,
            low: self.band_energy[0].sqrt().clamp(0.0, 1.0),
            mid: self.band_energy[1].sqrt().clamp(0.0, 1.0),
            high: self.band_energy[2].sqrt().clamp(0.0, 1.0),
            envelope: self.envelope.clamp(0.0, 1.0),
            beat_pulse: self.selected_pulse(),
            full_beat_pulse: self.pulse,
            bpm: (tempo.frame > 0).then_some(tempo.bpm),
            tempo_frame: Some(tempo.frame),
            tempo_confidence: tempo.confidence,
            transient,
            beat,
            selected_band: self.selected_band(),
            selection: self.selection,
            selected_level: self.selected_level().clamp(0.0, 1.0),
            frames_processed: self.frames_processed,
        };
        self.features
    }

    fn selected_band(&self) -> AudioBand {
        self.selection.band().unwrap_or(self.auto_band)
    }

    fn selected_pulse(&self) -> f32 {
        if self.selection == BandSelection::Auto {
            self.pulse
        } else {
            self.manual_pulse
        }
    }

    fn selected_level(&self) -> f32 {
        let index = match self.selected_band() {
            AudioBand::Low => 0,
            AudioBand::Mid => 1,
            AudioBand::High => 2,
            AudioBand::Custom => 3,
        };
        self.band_energy[index].sqrt()
    }

    fn refresh_selection(&mut self) {
        if self.selection != BandSelection::Auto {
            return;
        }
        let levels = [
            self.band_energy[0],
            self.band_energy[1],
            self.band_energy[2],
        ];
        let current = match self.auto_band {
            AudioBand::Low => 0,
            AudioBand::Mid => 1,
            AudioBand::High => 2,
            AudioBand::Custom => unreachable!("Auto only follows the three fixed meters"),
        };
        let mut best = current;
        for index in 0..3 {
            if levels[index] > levels[best] {
                best = index;
            }
        }
        // Use a noise floor, not a fixed offset against the current band:
        // a quiet but clearly dominant input must be selectable in Auto too.
        if best != current && levels[best] > (levels[current] * 1.35).max(0.008 * 0.008) {
            self.auto_band = match best {
                0 => AudioBand::Low,
                1 => AudioBand::Mid,
                _ => AudioBand::High,
            };
        }
    }
}

fn time_alpha(sample_rate_hz: u32, seconds: f32) -> f32 {
    1.0 - (-1.0 / (sample_rate_hz as f32 * seconds)).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                let phase = core::f32::consts::TAU * freq_hz * i as f32 / sample_rate as f32;
                amp * phase.sin()
            })
            .collect()
    }

    #[test]
    fn opening_on_a_bass_peak_never_hits_the_upper_pads() {
        for rate in [44_100, 48_000, 96_000] {
            let tone: Vec<_> = (0..rate / 4)
                .map(|i| 0.8 * (core::f32::consts::TAU * 80. * i as f32 / rate as f32).cos())
                .collect();
            for mode in [BandSelection::Mid, BandSelection::High] {
                let mut a = AudioAnalyzer::new(rate, 1);
                a.set_selection(mode);
                for block in tone.chunks(256) {
                    let f = a.process_mono(block).with_sensitivity(200);
                    assert_eq!(f.beat_pulse, 0., "{rate} Hz: {f:?}");
                    assert!(f.selected_level < 0.008, "{rate} Hz: {f:?}");
                }
                let next = if mode == BandSelection::Mid {
                    800.
                } else {
                    6_000.
                };
                let in_band = a.process_mono(&sine(next, rate, rate as usize / 25, 0.8));
                assert!(in_band.selected_level > 0.4 && in_band.beat_pulse > 0.5);
            }
        }
    }

    #[test]
    fn custom_passband_tracks_one_range_without_leaking_into_the_fx_floor() {
        for rate in [44_100, 48_000, 96_000] {
            for (lo, hi, wanted, rejected) in [
                (45, 110, 80., 220.),
                (900, 1_100, 1_000., 800.),
                (990, 1_010, 1_000., 950.),
                (4_500, 8_800, 6_000., 80.),
                (15_980, 16_000, 15_990., 15_900.),
            ] {
                let mut analyzer = AudioAnalyzer::new(rate, 1);
                analyzer.set_selection(BandSelection::custom(lo, hi));
                let frames = rate as usize / 2;
                for block in sine(rejected, rate, frames, 0.8).chunks(256) {
                    let f = analyzer.process_mono(block).with_sensitivity(200);
                    assert_eq!(f.selected_band, AudioBand::Custom);
                    assert_eq!(f.beat_pulse, 0., "{rate} Hz, {rejected} Hz: {f:?}");
                    assert!(f.selected_level < 0.008, "{rate} Hz, {rejected} Hz: {f:?}");
                }
                analyzer.reset();
                let mut previous = AudioFeatures::default();
                let mut accents = 0;
                for block in sine(wanted, rate, frames, 0.8).chunks(256) {
                    let f = analyzer.process_mono(block);
                    accents += usize::from(f.beat_pulse > previous.beat_pulse);
                    previous = f;
                }
                assert_eq!(accents, 1, "{rate} Hz, {wanted} Hz: {previous:?}");
                assert!(
                    previous.selected_level > 0.5,
                    "{rate} Hz, {wanted} Hz: {previous:?}"
                );
            }
        }
    }

    #[test]
    fn changing_cutoffs_drops_the_last_hit_but_keeps_the_clock_and_meters() {
        let mut a = AudioAnalyzer::new(48_000, 2);
        let first = BandSelection::custom(40, 120);
        a.set_selection(first);
        let stereo: Vec<_> = sine(72., 48_000, 3_840, 0.75)
            .into_iter()
            .flat_map(|s| [s, -s])
            .collect();
        let hit = a.process_interleaved(&stereo);
        assert!(hit.selected_level > 0.35 && hit.beat_pulse > 0.5, "{hit:?}");
        a.set_selection(first);
        let same = a.process_interleaved(&[]);
        assert_eq!(same.selected_level, hit.selected_level);
        assert_eq!(same.beat_pulse, hit.beat_pulse);
        a.set_selection(BandSelection::custom(2_000, 7_000));
        let new = a.process_interleaved(&[]);
        assert_eq!(new.frames_processed, hit.frames_processed);
        assert_eq!(new.low, hit.low);
        assert_eq!((new.selected_level, new.beat_pulse), (0., 0.));
        a.reset();
        let fresh = a.process_interleaved(&[f32::INFINITY, f32::NAN, 0.7]);
        assert_eq!(fresh.selected_band, AudioBand::Custom);
        assert_eq!(
            (
                fresh.frames_processed,
                fresh.selected_level,
                fresh.beat_pulse
            ),
            (1, 0., 0.)
        );
    }

    #[test]
    fn manual_selection_does_not_accent_kicks_on_a_sustained_treble_note() {
        for band in [BandSelection::High, BandSelection::custom(4_500, 8_800)] {
            let mut a = AudioAnalyzer::new(48_000, 1);
            a.set_selection(band);
            let mut period = sine(6_000., 48_000, 24_000, 0.08);
            a.process_mono(&period);
            for (s, kick) in period.iter_mut().zip(sine(60., 48_000, 3_200, 0.75)) {
                *s += kick;
            }
            for _ in 0..6 {
                for block in period.chunks(480) {
                    let f = a.process_mono(block);
                    assert!(f.beat_pulse < 0.025 && f.selected_level > 0.05, "{f:?}");
                }
            }
            let f = a.process_mono(&[]);
            assert!(f.bpm.is_some_and(|bpm| (bpm - 120.).abs() < 1.), "{f:?}");
        }
    }

    #[test]
    fn manual_kick_band_follows_repeated_percussion_at_live_rates() {
        for rate in [44_100, 48_000, 96_000] {
            let mut a = AudioAnalyzer::new(rate, 1);
            a.set_selection(BandSelection::custom(40, 120));
            let mut period = sine(60., rate, rate as usize / 15, 0.8);
            period.resize(rate as usize / 2, 0.);
            for _ in 0..5 {
                let mut peak = 0.0f32;
                for block in period.chunks(256) {
                    peak = peak.max(a.process_mono(block).beat_pulse);
                }
                assert!(peak > 0.9, "{rate} Hz: {peak}");
            }
        }
    }

    #[test]
    fn invalid_or_unavailable_custom_ranges_do_not_alias() {
        assert_eq!(BandSelection::custom(60, 40), BandSelection::custom(40, 60));
        assert_eq!(BandSelection::custom(0, 1), BandSelection::custom(20, 40));
        let mut a = AudioAnalyzer::new(8_000, 1);
        a.set_selection(BandSelection::Custom {
            low_hz: u16::MAX,
            high_hz: u16::MAX,
        });
        assert_eq!(a.selection(), BandSelection::custom(15_980, 16_000));
        let f = a.process_mono(&sine(900., 8_000, 2_000, 0.7));
        assert!(f.mid > 0.55);
        assert_eq!((f.selected_level, f.beat_pulse), (0., 0.));
    }

    #[test]
    fn sensitivity_only_scales_the_visual_controls() {
        let raw = AudioFeatures {
            selected_level: 0.25,
            beat_pulse: 0.75,
            full_beat_pulse: 0.63,
            beat: true,
            low: 0.5,
            bpm: Some(123.),
            frames_processed: 864,
            ..Default::default()
        };
        assert_eq!(raw.with_sensitivity(100), raw);
        for (percent, selected_level, beat_pulse) in [
            (0, 0., 0.),
            (50, 0.125, 0.375),
            (200, 0.5, 1.),
            (u16::MAX, 0.5, 1.),
        ] {
            assert_eq!(
                raw.with_sensitivity(percent),
                AudioFeatures {
                    selected_level,
                    beat_pulse,
                    ..raw
                }
            );
        }
        let silent = AudioFeatures::default();
        assert_eq!(silent.with_sensitivity(200), silent);
        let invalid = AudioFeatures {
            selected_level: f32::NAN,
            beat_pulse: f32::INFINITY,
            ..silent
        };
        assert_eq!(invalid.with_sensitivity(200), silent);
    }

    #[test]
    fn frequency_bands_separate_low_mid_and_high_tones() {
        let sample_rate = 48_000;
        let frames = sample_rate as usize / 4;
        let mut low = AudioAnalyzer::new(sample_rate, 1);
        let f = low.process_mono(&sine(60.0, sample_rate, frames, 0.7));
        assert!(f.low > f.mid * 2.0 && f.low > f.high * 5.0, "{f:?}");

        let mut mid = AudioAnalyzer::new(sample_rate, 1);
        let f = mid.process_mono(&sine(700.0, sample_rate, frames, 0.7));
        assert!(f.mid > f.low * 3.0 && f.mid > f.high * 1.5, "{f:?}");

        let mut high = AudioAnalyzer::new(sample_rate, 1);
        let f = high.process_mono(&sine(6_000.0, sample_rate, frames, 0.7));
        assert!(f.high > f.low * 5.0 && f.high > f.mid * 2.0, "{f:?}");
    }

    #[test]
    fn real_pcm_keeps_unrelated_pads_quiet_at_capture_and_clip_scan_rates() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000, 192_000] {
            for (freq, expected) in [
                (80., AudioBand::Low),
                (800., AudioBand::Mid),
                (if rate == 8_000 { 3_400. } else { 6_000. }, AudioBand::High),
            ] {
                let mut analyzer = AudioAnalyzer::new(rate, 1);
                let signal = sine(freq, rate, rate as usize, 0.8);
                // A hard start really does contain a short broadband edge.
                // Bound it early, then verify the settled signal is below
                // the visual reaction's 0.008 floor on both other bands.
                let onset = rate as usize * 80 / 1000;
                for (pcm, limit) in [(&signal[..onset], 0.03), (&signal[onset..], 0.006)] {
                    analyzer.set_selection(BandSelection::Auto);
                    let f = analyzer.process_mono(pcm);
                    assert_eq!(f.selected_band, expected, "{rate} Hz: {f:?}");
                    assert!(f.selected_level > 0.5, "{rate} Hz: {f:?}");
                    for mode in [BandSelection::Low, BandSelection::Mid, BandSelection::High] {
                        analyzer.set_selection(mode);
                        let picked = analyzer.process_mono(&[]);
                        assert_eq!(Some(picked.selected_band), mode.band());
                        if picked.selected_band != expected {
                            assert!(
                                picked.selected_level < limit,
                                "{rate} Hz, {freq} Hz tone: {picked:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn auto_finds_a_quiet_tone_and_manual_selection_keeps_quiet_parts_of_a_mix() {
        let rate = 48_000;
        let quiet = sine(800., rate, 12_000, 0.015);
        let mut analyzer = AudioAnalyzer::new(rate, 1);
        let f = analyzer.process_mono(&quiet);
        assert_eq!(f.selected_band, AudioBand::Mid);
        assert!(f.selected_level > 0.01 && f.selected_level < 0.02);

        // A quieter but genuine high part must not disappear just because
        // the bass is dominant. Do not solve leakage by soloing the loudest band.
        analyzer.reset();
        let mut mix = sine(80., rate, 24_000, 0.7);
        for (sample, treble) in mix.iter_mut().zip(sine(6_000., rate, 24_000, 0.035)) {
            *sample += treble;
        }
        let f = analyzer.process_mono(&mix);
        assert_eq!(f.selected_band, AudioBand::Low);
        assert!(f.selected_level > 0.55);
        analyzer.set_selection(BandSelection::High);
        let high = analyzer.process_mono(&[]);
        assert_eq!(high.selected_level, f.high);
        assert!((0.02..0.04).contains(&high.selected_level), "{high:?}");
    }

    #[test]
    fn crossover_tones_have_no_dead_zone_and_opposite_stereo_phases_do_not_cancel() {
        for freq in [LOW_CUTOFF_HZ, MID_CUTOFF_HZ] {
            let tone = sine(freq, 48_000, 24_000, 0.5);
            let mut mono = AudioAnalyzer::new(48_000, 1);
            let m = mono.process_mono(&tone);
            let stereo: Vec<_> = tone.iter().flat_map(|&s| [s, -s]).collect();
            let mut pair = AudioAnalyzer::new(48_000, 2);
            for block in stereo.chunks(128) {
                pair.process_interleaved(block);
            }
            let f = pair.process_interleaved(&[]);
            let adjacent = if freq == LOW_CUTOFF_HZ {
                [f.low, f.mid]
            } else {
                [f.mid, f.high]
            };
            assert!(
                adjacent[0] > 0.25 && (adjacent[0] - adjacent[1]).abs() < 0.02,
                "{f:?}"
            );
            for (a, b) in [(m.low, f.low), (m.mid, f.mid), (m.high, f.high)] {
                assert!((a - b).abs() < 1e-5);
            }
            pair.reset();
            assert_eq!(pair.process_interleaved(&[0.; 512]).envelope, 0.);
        }
    }

    #[test]
    fn sustained_notes_do_not_manufacture_repeated_hits_or_a_tempo() {
        for freq in [80., 800., 6_000.] {
            let mut analyzer = AudioAnalyzer::new(48_000, 1);
            let mut count = 0;
            for block in sine(freq, 48_000, 96_000, 0.9).chunks(480) {
                let f = analyzer.process_mono(block);
                count += usize::from(f.beat);
                assert!(f.bpm.is_none(), "{freq} Hz: {f:?}");
            }
            assert_eq!(count, 1, "{freq} Hz");
        }
    }

    #[test]
    fn the_same_kick_train_keeps_its_tempo_on_high_rate_devices() {
        for rate in [16_000, 44_100, 48_000, 96_000, 192_000] {
            let mut analyzer = AudioAnalyzer::new(rate, 1);
            let mut period = sine(55., rate, rate as usize / 16, 0.3);
            period.resize(rate as usize / 2, 0.);
            for _ in 0..12 {
                for block in period.chunks(512) {
                    analyzer.process_mono(block);
                }
            }
            let f = analyzer.process_mono(&[]);
            assert!(
                f.bpm.is_some_and(|v| (v - 120.).abs() < 1.),
                "{rate} Hz: {f:?}"
            );
            assert!(f.tempo_confidence > 0.8, "{rate} Hz: {f:?}");
        }
    }

    #[test]
    fn automatic_and_explicit_band_selection_are_stable_and_reported() {
        let sample_rate = 48_000;
        let input = sine(900.0, sample_rate, sample_rate as usize / 5, 0.5);
        let mut auto = AudioAnalyzer::new(sample_rate, 1);
        let result = auto.process_mono(&input);
        assert_eq!(result.selected_band, AudioBand::Mid);
        assert_eq!(result.selected_level, result.mid);

        auto.set_selection(BandSelection::High);
        let result = auto.process_mono(&[]);
        assert_eq!(result.selected_band, AudioBand::High);
    }

    #[test]
    fn interleaved_input_ignores_partial_frames_and_rejects_non_finite_values() {
        let mut analyzer = AudioAnalyzer::new(48_000, 2);
        let result = analyzer.process_interleaved(&[0.25, 0.25, f32::NAN, f32::INFINITY, 9.0]);
        assert_eq!(result.frames_processed, 2);
        assert!(result.low.is_finite() && result.mid.is_finite() && result.high.is_finite());
        assert!(result.envelope <= 1.0);
        let empty = analyzer.process_interleaved(&[0.1]);
        assert_eq!(empty.frames_processed, 2);
        assert!(!empty.beat);
    }

    #[test]
    fn transient_sets_short_beat_pulse_with_refractory_protection() {
        let rate = 48_000;
        let mut analyzer = AudioAnalyzer::new(rate, 1);
        let silence = vec![0.0; rate as usize / 2];
        analyzer.process_mono(&silence);
        let burst = sine(55.0, rate, rate as usize / 25, 0.95);
        let hit = analyzer.process_mono(&burst);
        assert!(hit.beat, "expected a bass transient, got {hit:?}");
        assert!(hit.beat_pulse > 0.5);
        assert!(hit.transient > 0.0);

        let dense_burst = sine(55.0, rate, rate as usize / 20, 0.95);
        let later = analyzer.process_mono(&dense_burst);
        assert!(later.beat_pulse > 0.0 && later.beat_pulse <= 1.0);
    }

    #[test]
    fn constructor_clamps_invalid_device_format_and_reset_keeps_selection() {
        let mut analyzer = AudioAnalyzer::new(0, 0);
        assert_eq!(analyzer.sample_rate_hz(), 8_000);
        assert_eq!(analyzer.channels(), 1);
        analyzer.set_selection(BandSelection::Mid);
        analyzer.process_mono(&[0.2; 128]);
        analyzer.reset();
        assert_eq!(analyzer.selection(), BandSelection::Mid);
        assert_eq!(analyzer.process_mono(&[]).frames_processed, 0);
    }

    fn pulse_period(rate: u32, bpm: f32) -> Vec<f32> {
        let mut pcm = sine(55., rate, rate as usize / 16, 0.55);
        pcm.resize((60. * rate as f32 / bpm).round() as usize, 0.);
        pcm
    }

    #[test]
    fn tempo_waits_for_four_consistent_intervals_and_reports_confidence() {
        let mut analyzer = AudioAnalyzer::new(16_000, 1);
        let pulse = pulse_period(16_000, 120.);
        for _ in 0..4 {
            let raw = analyzer.process_mono(&pulse);
            assert_eq!(raw.bpm, None);
            assert_eq!(raw.tempo_frame, Some(0));
            assert_eq!(raw.tempo_confidence, 0.);
        }
        for _ in 0..3 {
            analyzer.process_mono(&pulse);
        }
        let raw = analyzer.process_mono(&[]);
        assert!((raw.bpm.unwrap() - 120.).abs() < 0.3);
        assert!(raw.tempo_confidence > 0.9);
        assert!(raw.tempo_frame.is_some_and(|v| v > 0 && v <= raw.frames_processed));
    }

    #[test]
    fn sparse_clicks_preserve_their_fundamental_and_irregular_hits_do_not_start_a_grid() {
        for bpm in [55., 60., 64., 82., 100., 126., 139., 174., 190., 200.] {
            let mut analyzer = AudioAnalyzer::new(16_000, 1);
            let pulse = pulse_period(16_000, bpm);
            for _ in 0..14 {
                analyzer.process_mono(&pulse);
            }
            let raw = analyzer.process_mono(&[]);
            assert!(raw.bpm.is_some_and(|v| (v - bpm).abs() < 1.), "{bpm}: {raw:?}");
            assert!(raw.tempo_confidence > 0.85);
        }
        let mut analyzer = AudioAnalyzer::new(48_000, 1);
        for interval in [24_000u64, 30_000, 36_000, 25_000, 33_000, 22_000] {
            let mut hit = sine(55., 48_000, 2600, 0.7);
            hit.resize(interval as usize, 0.);
            let raw = analyzer.process_mono(&hit);
            assert_eq!(raw.bpm, None);
            assert_eq!(raw.tempo_confidence, 0.);
        }
    }

    #[test]
    fn tempo_changes_relearn_and_dropout_expires_the_old_estimate() {
        let mut analyzer = AudioAnalyzer::new(48_000, 1);
        let old = pulse_period(48_000, 120.);
        for _ in 0..18 {
            analyzer.process_mono(&old);
        }
        assert_eq!(analyzer.process_mono(&[]).bpm, Some(120.));
        let new = pulse_period(48_000, 88.);
        for _ in 0..5 {
            analyzer.process_mono(&new);
        }
        let measured = analyzer.process_mono(&[]);
        assert!((measured.bpm.unwrap() - 88.).abs() < 0.4, "{measured:?}");
        assert!(measured.tempo_confidence > 0.9);
        let raw = analyzer.process_mono(&vec![0.; 48_000 * 4 + 1]);
        assert_eq!(raw.bpm, None);
        assert_eq!(raw.tempo_confidence, 0.);
        assert_eq!(raw.tempo_frame, Some(0));
    }

    #[test]
    fn a_fill_and_a_missing_kick_do_not_retime_the_song() {
        let mut analyzer = AudioAnalyzer::new(16_000, 1);
        let pulse = pulse_period(16_000, 128.);
        let mut anchors = Vec::new();
        let mut max_drift = 0.0_f32;
        for beat in 0..52 {
            let mut pcm = pulse.clone();
            if beat == 15 || beat == 31 {
                pcm.fill(0.);
            }
            if (20..=23).contains(&beat) {
                let at = pcm.len() / 2;
                pcm[at..at + 800].copy_from_slice(&sine(801., 16_000, 800, 0.4));
            }
            for block in pcm.chunks(193) {
                let frame = analyzer.process_mono(block);
                if beat > 10 {
                    max_drift = max_drift.max((frame.bpm.unwrap() - 128.).abs());
                    let anchor = frame.tempo_frame.unwrap();
                    if anchors.last() != Some(&anchor) {
                        anchors.push(anchor);
                    }
                }
            }
        }
        assert!(max_drift < 0.6, "drift {max_drift}");
        assert!(anchors.windows(2).all(|v| v[1] > v[0]));
        assert!((39..=43).contains(&anchors.len()));
    }

    #[test]
    fn the_clock_does_not_depend_on_packet_size_stereo_polarity_or_visual_gain() {
        let mono = pulse_period(44_100, 134.);
        let pcm = mono.repeat(18);
        let stereo: Vec<_> = pcm.iter().flat_map(|s| [*s, -*s]).collect();
        let mut a = AudioAnalyzer::new(44_100, 1);
        let mut b = AudioAnalyzer::new(44_100, 2);
        b.set_selection(BandSelection::High);
        for block in pcm.chunks(127) {
            a.process_mono(block);
        }
        for block in stereo.chunks(1022) {
            b.process_interleaved(block);
        }
        let (x, y) = (a.process_mono(&[]), b.process_interleaved(&[]));
        assert_eq!(x.tempo_frame, y.tempo_frame);
        assert!((x.bpm.unwrap() - 134.).abs() < 0.5);
        assert!((x.bpm.unwrap() - y.bpm.unwrap()).abs() < 0.1);
    }

    #[test]
    fn analyzer_learns_tempo_from_repeated_low_frequency_kick_onsets() {
        let rate = 48_000usize;
        let mut analyzer = AudioAnalyzer::new(rate as u32, 1);
        let mut audio = vec![0.0f32; rate * 3];
        let period = rate / 2; // 120 BPM
        for hit in 0..6 {
            let start = hit * period;
            for offset in 0..(rate / 16) {
                let phase = core::f32::consts::TAU * 55.0 * offset as f32 / rate as f32;
                audio[start + offset] = phase.sin() * 0.9;
            }
        }
        let mut last = AudioFeatures::default();
        for block in audio.chunks(480) {
            last = analyzer.process_mono(block);
        }
        assert!((last.bpm.unwrap() - 120.0).abs() < 1.0, "{last:?}");
        assert!(last.tempo_confidence > 0.8, "{last:?}");
    }

    #[test]
    fn analyzer_reset_clears_tempo_and_default_remains_unestimated() {
        assert_eq!(AudioFeatures::default().bpm, None);
        assert_eq!(AudioFeatures::default().tempo_confidence, 0.0);
        let mut analyzer = AudioAnalyzer::new(48_000, 2);
        let mut beat = sine(55., 48_000, 2000, 0.5);
        beat.resize(24_000, 0.);
        for _ in 0..7 {
            analyzer.process_mono(&beat);
        }
        assert!(analyzer.process_mono(&[]).bpm.is_some());
        analyzer.reset();
        let frame = analyzer.process_interleaved(&[]);
        assert_eq!(frame.bpm, None);
        assert_eq!(frame.tempo_confidence, 0.0);
    }
}
