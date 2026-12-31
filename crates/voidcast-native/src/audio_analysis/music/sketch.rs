//! Causal, fixed-size timbre sketch. 32 ms of PCM, 8 ms cadence.
//! A hop always contributes 64 integrated samples, independent of the
//! callback size and native rate. Pack pairs of channels into one complex
//! FFT, then combine their powers, never phases. Even L = -R contributes.
use super::MAX_CHANNELS;
use std::f32::consts::TAU;

const SIZE: usize = 256;
const STEP: u32 = SIZE as u32 / 4;
const HALF: usize = SIZE / 2;
type Complex = [f32; 2];
type Spectrum = [f32; HALF];
const HZ: f32 = 8000. / SIZE as f32;

#[derive(Clone, Debug)]
pub(super) struct Sketch {
    window: [f32; SIZE],
    twiddles: [Complex; HALF],
    history: [[f32; SIZE]; MAX_CHANNELS],
    partial: [f32; MAX_CHANNELS],
    energy: [[f32; 4]; MAX_CHANNELS],
    hop: u32,
    phase: u32,
    pos: usize,
    previous: [Spectrum; 7],
    cursor: usize,
}

// Compress positive spectral flux in four ranges before pooling. Compare
// two hops apart (16 ms); summing stereo power first preserves opposite
// phases. Two additional level envelopes keep quiet bass attacks useful.
fn tempo_attack(power: &Spectrum, prior: &Spectrum) -> [u8; 6] {
    let mut sum = [0f32; 4];
    let mut rms = 0.0;
    let mut bass = 0.0;
    for i in 1..HALF {
        let p = power[i];
        rms += p;
        if i <= 4 {
            bass += p;
        }
        if p <= prior[i] {
            continue;
        }
        let k = match i {
            1..=4 => 0,
            5..=15 => 1,
            16..=47 => 2,
            _ => 3,
        };
        let level = p.sqrt();
        let rise = (level - prior[i].sqrt()) / (level + 0.003);
        sum[k] += rise * rise;
    }
    let encode = |p: f32| (p.sqrt().sqrt() * 255. + 0.5) as u8;
    [
        (sum[0].sqrt() * 127.5 + 0.5) as u8,
        (sum[1].sqrt() * 76.9 + 0.5) as u8,
        (sum[2].sqrt() * 45.0 + 0.5) as u8,
        (sum[3].sqrt() * 28.5 + 0.5) as u8,
        encode(rms),
        encode(bass),
    ]
}

impl Sketch {
    pub(super) fn new(hop: u32) -> Self {
        let angle = |i| i as f32 * TAU / SIZE as f32;
        Self {
            window: std::array::from_fn(|k| 0.5 - 0.5 * angle(k).cos()),
            twiddles: std::array::from_fn(|k| [angle(k).cos(), -angle(k).sin()]),
            history: [[0.; SIZE]; MAX_CHANNELS],
            energy: [[0.; 4]; MAX_CHANNELS],
            partial: [0.; MAX_CHANNELS],
            hop,
            phase: 0,
            pos: 0,
            previous: [[0.; HALF]; 7],
            cursor: 0,
        }
    }

    #[inline]
    pub(super) fn sample(&mut self, ch: usize, x: f32) {
        let remain = self.hop - self.phase;
        if remain > STEP {
            self.partial[ch] += STEP as f32 * x;
        } else {
            let y = (self.partial[ch] + remain as f32 * x) / self.hop as f32;
            self.partial[ch] = (STEP - remain) as f32 * x;
            self.history[ch][self.pos] = y;
            self.energy[ch][self.pos / STEP as usize] += y * y;
        }
    }

    #[inline]
    pub(super) fn advance(&mut self) {
        self.phase += STEP;
        if self.phase >= self.hop {
            self.phase -= self.hop;
            self.pos = (self.pos + 1) % SIZE;
        }
    }

    fn transform(&self, channels: &[[f32; SIZE]], p: &mut Spectrum) {
        let mut w = [[0.; 2]; SIZE];
        for i in 0..SIZE {
            let bit_rev = (i as u8).reverse_bits() as usize;
            let k = (self.pos + i) % SIZE;
            w[bit_rev] = [
                self.window[i] * channels[0][k],
                channels.get(1).map_or(0., |b| self.window[i] * b[k]),
            ];
        }
        let mut step = 1;
        while step < SIZE {
            for chunk in w.chunks_exact_mut(step * 2) {
                let (left, right) = chunk.split_at_mut(step);
                for (i, (a, b)) in left.iter_mut().zip(right).enumerate() {
                    let [c, s] = self.twiddles[i * (HALF / step)];
                    let re = b[0] * c - b[1] * s;
                    let im = b[1] * c + b[0] * s;
                    *b = [a[0] - re, a[1] - im];
                    a[0] += re;
                    a[1] += im;
                }
            }
            step *= 2;
        }
        // Positive-frequency power, including Hann window compensation.
        let scale = 16. / (3. * SIZE as f32 * SIZE as f32);
        let power = |[re, im]: Complex| re * re + im * im;
        for k in 1..HALF {
            // |A+iB|² + |conj(A)+i·conj(B)|² = 2 (|A|² + |B|²).
            p[k] += (power(w[k]) + power(w[SIZE - k])) * 0.5 * scale;
        }
    }

    pub(super) fn read(&mut self, channels: usize) -> Analysis {
        let mut levels = [0.; 4];
        for e in &mut self.energy[..channels] {
            for (a, b) in levels.iter_mut().zip(*e) {
                *a += b;
            }
            e[self.pos / STEP as usize] = 0.;
        }
        let mut p = [0.; HALF];
        if levels.iter().sum::<f32>() > 1e-8 {
            for pair in self.history[..channels].chunks(2) {
                self.transform(pair, &mut p);
            }
            let scale = 1. / channels as f32;
            p.iter_mut().for_each(|v| *v *= scale);
        }
        // A local maximum in the old spectrum tolerates a little tuning
        // drift without interpreting every vibrato excursion as a note.
        let old = std::array::from_fn::<_, HALF, _>(|i| {
            (0..3)
                .map(|n| self.previous[(self.cursor + n) % self.previous.len()][i])
                .fold(0., f32::max)
        });
        let diff: Spectrum = std::array::from_fn(|i| {
            let adjacent = old[i.saturating_sub(1)].max(old[(i + 1).min(HALF - 1)]);
            (p[i].sqrt() - old[i].max(adjacent * 0.58).sqrt())
                .max(0.)
                .powi(2)
        });
        let n = self.previous.len();
        let attack = tempo_attack(&p, &self.previous[(self.cursor + n - 2) % n]);
        let last = &self.previous[(self.cursor + self.previous.len() - 1) % self.previous.len()];
        let accents = Tones::measure(&diff, &p, last, &self.previous[(self.cursor + n - 2) % n]);
        let mut note = Shape::analyze(&p);
        note.voice &= accents.resonant;
        self.previous[self.cursor] = p;
        self.cursor = (self.cursor + 1) % self.previous.len();
        let recent = std::array::from_fn(|i| {
            (levels[(self.pos / STEP as usize + 3 - i) % 4] / (channels as f32 * STEP as f32))
                .sqrt()
        });
        Analysis {
            attack,
            note,
            edge: Shape::analyze(&diff),
            recent,
            accents,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shape {
    pub rms: f32,
    pub hz: f32,
    pub upper: f32,
    pub diffuse: f32,
    pub noise: f32,
    pub low: f32,
    pub dominant: f32,
    pub voice: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Analysis {
    pub(super) attack: [u8; 6],
    pub note: Shape,
    pub edge: Shape,
    pub recent: [f32; 4],
    pub accents: Tones,
}

impl Shape {
    fn analyze(p: &Spectrum) -> Self {
        let total = p[1..].iter().sum::<f32>();
        if total < 1e-7 {
            return Self::default();
        }
        let mut best = 1;
        let mut smear = 0.;
        for j in 2..HALF - 1 {
            if p[j] > p[best] {
                best = j;
            }
            if j >= 13 {
                smear += p[j].min(p[j - 2]);
            }
        }
        let [l, a, r] = [p[best - 1], p[best], p[best + 1]];
        let hz = (best as f32
            + 2. * (r.sqrt() - l.sqrt()) / (r.sqrt() + 2. * a.sqrt() + l.sqrt()).max(1e-10))
            * HZ;
        let sum = |a: usize, b: usize| p[a..b].iter().sum::<f32>();
        let power = |a, b| sum(a, b) / total;
        let upper = power((best + 2).clamp(7, HALF), HALF);
        let low = power(1, 6);
        let diffuse = smear / sum(11, HALF).max(1e-10);
        let noise = (smear / total).sqrt();
        let dominant = ((l + a + r) / total).min(1.);
        // Vocal tract resonances are normally not a downward run of
        // harmonics from the lowest, strongest partial. Look for a second
        // cluster beyond a valley, or several formants above the root.
        let band = |i: usize, j: usize| p[i..j].iter().copied().fold(0., f32::max);
        let a = band(4, 19);
        let b = band(19, 37);
        let c = band(37, 55);
        let v = band(55, 100);
        // A lone high partial above an empty bridge also has a deep
        // "valley". Require a second region relative to the strongest.
        let voice = a.max(b) > v * 0.012
            && ((b > 1.32 * a && v > 0.0072 * b)
                || (v > 1.44 * c && v > 0.0061 * a && (v > 5.76 * c || c < a * 0.038)));
        Self {
            rms: total.sqrt(),
            hz,
            upper,
            diffuse,
            noise,
            low,
            dominant,
            voice,
        }
    }
}

/// Extract independent cues when the loudest peak belongs to a different
/// voice. Compare changes on the upper harmonics, not just the full RMS.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tones {
    /// Vocal evidence under a competing low-frequency onset.
    pub sung: f32,
    /// Vocal evidence after rejecting stationary overtone clusters.
    pub solo: f32,
    pub played: f32,
    resonant: bool,
}

impl Tones {
    fn peak_center(p: &Spectrum, i: usize) -> (f32, f32) {
        let left = p[i - 1].sqrt();
        let right = p[i + 1].sqrt();
        let mass = left + 2. * p[i].sqrt() + right + 1e-9;
        (mass, 2. * (right - left) / mass)
    }

    // Compare the shape of the same resolved peaks in two adjacent windows.
    // Static oscillators can have a very strong upper partial. They do not
    // have a moving resonance; a common gain ramp is not pitch movement.
    fn resonance(p: &Spectrum, earlier: &Spectrum, older: &Spectrum) -> bool {
        let peak = p[4..106].iter().copied().fold(0., f32::max);
        if peak < 1e-6 {
            return false;
        }
        let mut lower = false;
        let mut movement = 0_u8;
        let mut linked = false;
        let mut voiced = [0_u8; 2];
        let mut count = 0_u8;
        let mut high = 0.;
        let mut all = 0.;
        let mut shift = [0.; 2];
        let mut magnitude = [0.; 2];
        let mut total = [0.; 2];
        for k in 4..106 {
            if p[k] <= p[k - 1].max(p[k + 1]) || p[k] < peak * 0.0049 {
                continue;
            }
            if k < 37 {
                lower |= p[k] > peak * 0.012;
            } else if !lower {
                return false;
            }
            let (b, now) = Self::peak_center(p, k);
            let weight = (p[k] / peak).sqrt();
            if k >= 55 {
                high += weight;
            }
            all += weight;
            count += 1;
            for (j, s) in [earlier, older].into_iter().enumerate() {
                let (a, prev) = Self::peak_center(s, k);
                if !(0.30..1.65).contains(&(a / b)) {
                    continue;
                }
                let change = now - prev;
                let direction = if change > 0. { 1 } else { 2 };
                if j == 0
                    && (0.42..1.60).contains(&(a / b))
                    && change.abs() > (k as f32 * 0.00060).max(0.008)
                {
                    if k >= 37 && movement & direction != 0 {
                        linked = true;
                    }
                    movement |= direction;
                    if k >= 8 {
                        voiced[usize::from(direction - 1)] += 1;
                    }
                }
                shift[j] += weight * change;
                magnitude[j] += weight * change.abs();
                total[j] += weight;
            }
        }
        // Independent notes moving in opposite directions cancel here.
        let quality = |j: usize| {
            shift[j].abs() / (magnitude[j] + 0.020)
                + (shift[j].abs() / total[j].max(0.01)).min(0.16)
        };
        // A dense chord can contain coincidentally linked peaks.
        // Check that one pitch direction still dominates over two hops.
        let confidence = 0.46 * quality(0) + 0.54 * quality(1);
        let dense = (count.saturating_sub(6) as f32 / 10.).min(1.);
        let bright = (high / all.max(0.01) - 0.12).clamp(0., 0.40);
        let threshold = 0.24 + 0.25 * dense + 0.30 * bright;
        // A sub competes with the fundamental, but not the upper partials.
        let masked = p[1..4].iter().copied().fold(0., f32::max) > peak * 0.36;
        linked && (confidence > threshold || masked && voiced[0].max(voiced[1]) >= 3 && count <= 11)
    }

    fn measure(fresh: &Spectrum, current: &Spectrum, earlier: &Spectrum, older: &Spectrum) -> Self {
        let peak = |i: usize, j: usize| fresh[i..j].iter().copied().fold(0., f32::max).sqrt();
        let low = peak(4, 19);
        let second = peak(19, 37);
        let bridge = peak(37, 55);
        let high = peak(55, 100);
        let top = low.max(second).max(bridge).max(high);
        // A steady voiced attack can have strong first, second and third
        // formants without a large fundamental in the low register.
        let clear_formants = second > top * 0.78
            && low < second * 0.14
            && bridge > second * 0.28
            && current[4..19].iter().copied().fold(0., f32::max) < second * second * 0.12
            && high > second * 0.16
            && high < bridge * 1.10;
        let resonant = clear_formants || Self::resonance(current, earlier, older);
        if top < 0.001 {
            return Self {
                resonant,
                ..Self::default()
            };
        }
        let width = fresh[5..15].iter().map(|a| a.sqrt()).sum::<f32>() / top;
        // Compare peak locations across two overlapping windows at
        // the same bin. Use the actual spectra for this comparison:
        // subtraction can move a peak when a competing note fades.
        let mut anchored = 0.;
        let mut stationary = 0;
        let mut shifts = 0;
        let mut motion = false;
        for k in 4..106 {
            if fresh[k] <= fresh[k - 1].max(fresh[k + 1]) || fresh[k] < 0.0049 * top * top {
                continue;
            }
            let (a, prev) = Self::peak_center(earlier, k);
            let (b, now) = Self::peak_center(current, k);
            let ratio = a / b;
            let shift = (prev - now).abs();
            let strength = fresh[k].sqrt();
            if (0.25..1.55).contains(&ratio) && strength > 0.095 * top {
                // Slow vowels move less than a bin. Only two genuinely
                // fixed peaks support an independent instrument accent.
                let stable = if resonant {
                    (k as f32 * 0.0005).max(0.005)
                } else {
                    0.037
                };
                if shift < stable {
                    stationary += 1;
                    if (6..30).contains(&k) {
                        anchored = f32::max(anchored, strength);
                    }
                }
                if shift > 0.105 && k >= 8 {
                    shifts += 1;
                }
            }
            if k >= 37 && shift > 0.07 && (0.18..1.15).contains(&ratio) {
                motion = true;
            }
        }
        // Resonances above 1.7 kHz with a valley below, plus modest pitch
        // or amplitude motion, are more characteristic of a vowel than of
        // a string's monotonically fading harmonics.
        let formant = (second > 1.15 * low && high > 0.085 * second)
            || (high > 1.20 * bridge && high > 0.078 * low);
        let drift = motion && width < 3.45;
        let vocal = resonant && (formant || drift && high > 0.05 * top);
        let played = if !vocal || stationary >= 2 {
            anchored
        } else {
            0.
        };
        // Low-frequency masking can obscure a valley, not create one.
        // Keep the same motion check for mixed and unmasked attacks.
        let mixed_voice =
            formant || (drift && high > 0.09 * top && (shifts >= 2 || bridge < 0.32 * top));
        Self {
            resonant,
            sung: if resonant && mixed_voice { top } else { 0. },
            solo: if vocal { top } else { 0. },
            played,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_channels_add_power_even_with_unrelated_pitches() {
        let sketch = Sketch::new(384);
        let wave =
            |cycles: f32| std::array::from_fn(|i| (cycles * TAU * (i as f32) / SIZE as f32).sin());
        let pair = [wave(9.), wave(37.)];
        let mut both = [0.; HALF];
        let mut separate = [0.; HALF];
        sketch.transform(&pair, &mut both);
        for ch in &pair {
            sketch.transform(std::slice::from_ref(ch), &mut separate);
        }
        assert!((both.iter().sum::<f32>() - 1.).abs() < 1e-5);
        assert!(both[9] > 0.3 && both[37] > 0.3);
        assert!(both.iter().zip(separate).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    fn cluster(extra: &[(usize, f32)]) -> Spectrum {
        let mut p = [0.; HALF];
        for &(bin, amplitude) in extra {
            for (k, gain) in [(bin - 1, 0.5), (bin, 1.), (bin + 1, 0.5)] {
                p[k] += (amplitude * gain).powi(2);
            }
        }
        p
    }

    #[test]
    fn an_isolated_high_peak_or_a_static_cluster_is_not_a_vowel() {
        for p in [
            cluster(&[(64, 1.)]),
            cluster(&[(8, 1.), (64, 0.2)]),
            cluster(&[(8, 0.4), (23, 1.), (64, 0.18)]),
            cluster(&[(8, 0.4), (23, 1.), (42, 0.35), (64, 0.18)]),
        ] {
            let cues = Tones::measure(&p, &p, &p, &p);
            assert_eq!(cues.solo, 0.);
            assert_eq!(cues.sung, 0.);
        }
        let carrier = cluster(&[(64, 1.)]);
        assert!(!Shape::analyze(&carrier).voice);
    }

    // Test transient events and meters separately. A false label in either
    // can drive an effect. Count timestamps only once across callback sizes.
    fn detect(
        rate: u32,
        block: usize,
        offset: u32,
        stereo: bool,
        source: impl Fn(f32) -> f32,
    ) -> ([u32; 2], [f32; 2]) {
        use crate::audio_analysis::{AudioAnalyzer, MusicFrame};
        let mut a = AudioAnalyzer::new(rate, if stereo { 2 } else { 1 });
        let mut last = [0; 2];
        let mut count = [0; 2];
        let mut peak = [0.0f32; 2];
        let channels = if stereo { 2 } else { 1 };
        let mut pcm = Vec::new();
        for i in 0..rate * 35 / 100 {
            let t = (i as f32 - ((100 + offset) * rate / 1000) as f32) / rate as f32;
            let x = if (0.0..0.16).contains(&t) {
                let gain = (t * 250.).min(1.) * ((0.16 - t) * 100.).min(1.);
                source(t) * gain
            } else {
                0.
            };
            pcm.push(x);
            if stereo {
                pcm.push(-x);
            }
        }
        for buf in pcm.chunks(block * channels) {
            let m = a.process_interleaved(buf).music;
            for (i, k) in [MusicFrame::INST, MusicFrame::VOCAL]
                .into_iter()
                .enumerate()
            {
                if m.events[k] != last[i] {
                    last[i] = m.events[k];
                    count[i] += 1;
                }
                peak[i] = peak[i].max(m.levels[k]);
            }
        }
        (count, peak)
    }

    #[test]
    fn held_carriers_and_fixed_chords_trigger_instrument_not_voice() {
        for (rate, block, stereo) in [(44_100, 317, true), (48_000, 192, false)] {
            for offset in 0..8 {
                for (i, tones) in [
                    &[(2000., 0.42)][..],
                    &[(2231., 0.42)],
                    &[(250., 0.41), (2000., 0.10)],
                    &[(250., 0.18), (719., 0.32), (2000., 0.09)],
                    &[
                        (236., 0.29),
                        (522., 0.22),
                        (893., 0.12),
                        (1866., 0.12),
                        (1920., 0.12),
                    ],
                    &[(247., 0.16), (704., 0.33), (1268., 0.14), (2162., 0.09)],
                ]
                .into_iter()
                .enumerate()
                {
                    let (events, peaks) = detect(rate, block, offset, stereo, |t| {
                        tones.iter().map(|(hz, a)| a * (TAU * hz * t).sin()).sum()
                    });
                    assert_eq!(
                        events,
                        [1, 0],
                        "rate={rate} hop={offset} tone={i}: {peaks:?}"
                    );
                    assert!(
                        peaks[0] > 0.1 && peaks[1] < 0.002,
                        "rate={rate} hop={offset} tone={i}: {peaks:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_moving_vowel_cluster_survives_with_and_without_a_low_bed() {
        for (rate, block, stereo) in [(44_100, 255, false), (48_000, 311, true)] {
            for offset in 0..8 {
                for (bass, drift) in [(0., 14.), (0., 52.), (0.24, 52.)] {
                    let (events, peaks) = detect(rate, block, offset, stereo, |t| {
                        // A drifting harmonic comb with two resonances and a valley.
                        let phase = TAU * (176. * t + drift * t * t);
                        0.12 * phase.sin()
                            + 0.09 * (2. * phase).sin()
                            + 0.22 * (4. * phase).sin()
                            + 0.105 * (5. * phase).sin()
                            + 0.084 * (12. * phase).sin()
                            + 0.065 * (13. * phase).sin()
                            + bass * (TAU * 86. * t).sin()
                    });
                    assert_eq!(
                        events[1], 1,
                        "rate={rate} hop={offset} bed={bass}: {events:?}, {peaks:?}"
                    );
                    if bass == 0. {
                        assert_eq!(events[0], 0, "rate={rate} hop={offset}: {peaks:?}");
                        assert!(peaks[1] > 0.1);
                    }
                }
            }
        }
    }

    #[test]
    fn a_held_sub_note_does_not_fire_a_kick_at_attack_or_release() {
        use crate::audio_analysis::{AudioAnalyzer, MusicFrame};
        for hz in [55., 65., 73., 98., 116.] {
            for offset in 0..8 {
                let mut a = AudioAnalyzer::new(48_000, 1);
                let mut pcm = vec![0_f32; 48_000 / 2];
                let start = 4_800 + 48 * offset;
                for (i, x) in pcm[start..start + 5760].iter_mut().enumerate() {
                    *x = 0.35 * (TAU * hz * i as f32 / 48000.).sin();
                }
                for block in pcm.chunks(233) {
                    a.process_mono(block);
                }
                let m = a.process_mono(&[]).music;
                assert_ne!(m.events[MusicFrame::BASS], 0, "{hz} {offset}");
                assert_eq!(m.events[MusicFrame::KICK], 0, "{hz} {offset}");
                assert_eq!(m.events[MusicFrame::DRUM], 0, "{hz} {offset}");
            }
        }
    }

    #[test]
    fn an_isolated_short_low_hit_still_triggers_the_drum_lane() {
        use crate::audio_analysis::{AudioAnalyzer, MusicFrame};
        for hz in [55., 65., 73.] {
            for offset in 0..8 {
                let mut a = AudioAnalyzer::new(48_000, 1);
                let mut pcm = vec![0_f32; 16_000];
                let start = 4_800 + 48 * offset;
                for (i, x) in pcm[start..start + 2000].iter_mut().enumerate() {
                    *x = 0.35 * (TAU * hz * i as f32 / 48_000.).sin();
                }
                for block in pcm.chunks(173) {
                    a.process_mono(block);
                }
                let m = a.process_mono(&[]).music;
                let hit = m.events[MusicFrame::KICK];
                assert_ne!(hit, 0, "{hz} {offset}");
                assert!(
                    hit >= start as u64 && hit <= (start + 4_080) as u64,
                    "{hz} {offset} {hit}"
                );
                assert_ne!(m.events[MusicFrame::DRUM], 0);
                assert_eq!(m.events[MusicFrame::BASS], 0);
            }
        }
    }
}
