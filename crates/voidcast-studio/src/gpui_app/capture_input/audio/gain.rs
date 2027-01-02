//! Linked, sample-clocked trim on the analysis worker's private PCM.
//! Neither the callback buffers nor a hardware volume control are touched.
use super::{AudioFeatures, BandSelection, Mailbox, Ordering};
use voidcast_native::audio_analysis::AudioAnalyzer;

const MAX_GAIN: f32 = 6.;
const CEILING: f32 = 0.97;
const TARGET_RMS: f32 = 0.11;
const OPEN_RMS: f32 = 0.005;
const CLOSE_RMS: f32 = 0.003;
const CHANNELS: usize = 8;

// Ten 20 ms buckets, including the current partial bucket. A sample-clocked
// window retains transients across GUI refreshes, regardless of block size.
// Accumulate channels separately so phase opposition never cancels a meter
// and unconnected surround channels do not attenuate a mono source.
#[derive(Clone, Copy, Default)]
struct Bucket {
    power: [f32; CHANNELS],
    peak: f32,
    frames: usize,
}

struct PcmMeter {
    history: [Bucket; 10],
    index: usize,
    span: usize,
}

impl PcmMeter {
    fn new(rate: u32) -> Self {
        Self {
            history: [Bucket::default(); 10],
            index: 0,
            span: (rate / 50).max(1) as usize,
        }
    }

    fn push(&mut self, pcm: &[f32], channels: usize) -> u64 {
        debug_assert!((1..=CHANNELS).contains(&channels));
        for frame in pcm.chunks_exact(channels) {
            if self.history[self.index].frames == self.span {
                self.index = (self.index + 1) % self.history.len();
                self.history[self.index] = Bucket::default();
            }
            let bucket = &mut self.history[self.index];
            bucket.frames += 1;
            for (dst, sample) in bucket.power.iter_mut().zip(frame) {
                if sample.is_finite() {
                    let v = sample.abs().min(1.);
                    *dst += v * v;
                    bucket.peak = bucket.peak.max(v);
                }
            }
        }
        let mut power = [0f32; CHANNELS];
        let mut peak = 0f32;
        let mut count = 0usize;
        for bucket in &self.history {
            peak = peak.max(bucket.peak);
            count += bucket.frames;
            for (sum, p) in power[..channels].iter_mut().zip(bucket.power) {
                *sum += p;
            }
        }
        let strongest = power.into_iter().fold(0f32, f32::max);
        let rms = (strongest / count.max(1) as f32).sqrt().min(peak);
        (u64::from(rms.to_bits()) << 32) | u64::from(peak.to_bits())
    }
}

pub(super) fn unpack_levels(value: u64) -> (f32, f32) {
    (f32::from_bits((value >> 32) as u32), f32::from_bits(value as u32))
}

pub(super) struct InputAnalyzer {
    ltc: crate::timecode::PcmReader,
    analyzer: AudioAnalyzer,
    meter: PcmMeter,
    trim: Trim,
}

impl InputAnalyzer {
    pub(super) fn new(rate: u32, channels: u16) -> Self {
        let analyzer = AudioAnalyzer::new(rate, channels);
        let trim = Trim::new(analyzer.sample_rate_hz());
        let meter = PcmMeter::new(analyzer.sample_rate_hz());
        Self {
            analyzer, meter, trim, ltc: Default::default(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.analyzer.reset();
        self.ltc = Default::default();
        self.meter = PcmMeter::new(self.analyzer.sample_rate_hz());
        self.trim = Trim::new(self.analyzer.sample_rate_hz());
    }

    pub(super) fn set_selection(&mut self, selection: BandSelection) {
        self.analyzer.set_selection(selection);
    }

    pub(super) fn selection(&self) -> BandSelection {
        self.analyzer.selection()
    }

    pub(super) fn process(&mut self, pcm: &mut [f32], mailbox: &Mailbox) -> AudioFeatures {
        self.ltc.process(pcm, self.analyzer.channels(), self.analyzer.sample_rate_hz(), &mailbox.ltc);
        self.analyze(pcm, mailbox)
    }

    fn analyze(&mut self, pcm: &mut [f32], mailbox: &Mailbox) -> AudioFeatures {
        let enabled = mailbox.auto_gain.load(Ordering::Acquire);
        let channels = self.analyzer.channels();
        mailbox.pcm_levels.store(self.meter.push(pcm, channels), Ordering::Relaxed);
        self.trim.apply(pcm, channels, enabled);
        if channels == 1 {
            self.analyzer.process_mono(pcm)
        } else {
            self.analyzer.process_interleaved(pcm)
        }
    }
}

struct Trim {
    window: usize,
    frames: usize,
    sum: [f32; CHANNELS],
    squares: [f32; CHANNELS],
    level: f32,
    open: u8,
    quiet: u8,
    gain: f32,
    target: f32,
    cut: f32,
    boost: f32,
    bypass: f32,
}

impl Trim {
    fn new(rate: u32) -> Self {
        let coefficient = |seconds: f32| 1. - (-1. / (rate as f32 * seconds)).exp();
        Self {
            window: ((rate + 25) / 50) as usize,
            frames: 0,
            sum: [0.; CHANNELS],
            squares: [0.; CHANNELS],
            level: 0.,
            open: 0,
            quiet: 0,
            gain: 1.,
            target: 1.,
            cut: coefficient(0.045),
            boost: coefficient(0.60),
            bypass: coefficient(0.015),
        }
    }

    // Use the strongest active channel, not a downmix. Opposite polarities
    // cannot cancel and empty surround channels cannot inflate the gain.
    fn update(&mut self, channels: usize) {
        let inv = 1. / self.window as f32;
        let mut power = 0f32;
        for i in 0..channels {
            let mean = self.sum[i] * inv;
            power = power.max(self.squares[i] * inv - mean * mean);
        }
        self.sum.fill(0.);
        self.squares.fill(0.);
        self.frames = 0;
        let rms = power.sqrt();
        let gate = if self.open >= 2 { CLOSE_RMS } else { OPEN_RMS };
        if rms < gate {
            self.open = 0;
            self.quiet = self.quiet.saturating_add(1);
            // Sparse drum loops can have >700 ms of empty space between
            // attacks. Freeze trim through that gap instead of restarting
            // each hit at unity. Retire the old level after 900 ms.
            self.target = self.gain;
            self.level *= 0.98;
            if self.quiet >= 45 {
                self.level = 0.;
                self.target = 1.;
            }
            return;
        }
        self.quiet = 0;
        self.open = self.open.saturating_add(1);
        // A short break between transients is not a request for more gain.
        // Retain the loudest recent body, decaying by ~2% every 20 ms.
        self.level = rms.max(self.level * 0.98);
        let desired = (TARGET_RMS / self.level).clamp(0.25, MAX_GAIN);
        self.target = if self.open >= 2 {
            desired
        } else {
            desired.min(self.gain)
        };
    }

    fn apply(&mut self, pcm: &mut [f32], channels: usize, enabled: bool) {
        debug_assert!((1..=CHANNELS).contains(&channels));
        if !enabled {
            // A new or persistently bypassed profile follows the exact old
            // analyzer path, including its own finite/overrange sanitization.
            if self.frames != 0 || self.open != 0 || self.quiet != 0 {
                self.frames = 0;
                self.open = 0;
                self.quiet = 0;
                self.sum.fill(0.);
                self.squares.fill(0.);
                self.level = 0.;
                self.target = 1.;
            }
            if self.gain == 1. {
                return;
            }
        }
        for frame in pcm.chunks_exact_mut(channels) {
            if !enabled && (self.gain - 1.).abs() < 0.0005 {
                self.gain = 1.;
                return;
            }
            let mut peak = 0f32;
            for (i, x) in frame.iter_mut().enumerate() {
                *x = if x.is_finite() { x.clamp(-1., 1.) } else { 0. };
                peak = peak.max(x.abs());
                if enabled {
                    self.sum[i] += *x;
                    self.squares[i] += *x * *x;
                }
            }
            let speed = if !enabled {
                self.bypass
            } else if self.target < self.gain {
                self.cut
            } else {
                self.boost
            };
            self.gain += (self.target - self.gain) * speed;
            // Zero look-ahead. Limit the whole frame, so a clipped attack
            // cannot change the balance or flatten the next transient.
            let ceiling = if enabled { CEILING } else { 1. };
            if peak * self.gain > ceiling {
                self.gain = ceiling / peak;
            }
            for x in frame {
                *x = (*x * self.gain).clamp(-ceiling, ceiling);
            }
            if enabled {
                self.frames += 1;
                if self.frames == self.window {
                    self.update(channels);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(rate: u32, seconds: f32, amplitude: f32) -> Vec<f32> {
        let step = 2. * std::f32::consts::PI * 100. / rate as f32;
        (0..(rate as f32 * seconds) as usize)
            .map(|i| amplitude * (step * i as f32).sin())
            .collect()
    }

    #[test]
    fn meter_is_pre_trim_and_uses_the_loudest_channel_not_a_mono_sum() {
        let mailbox = Mailbox::default();
        mailbox.auto_gain.store(true, Ordering::Release);
        let mut input = InputAnalyzer::new(48_000, 2);
        let mut tone: Vec<_> = mono(48_000, 1., 0.02).into_iter().flat_map(|x| [x, -x]).collect();
        for packet in tone.chunks_mut(254) {
            input.process(packet, &mailbox);
        }
        let (rms, peak) = unpack_levels(mailbox.pcm_levels.load(Ordering::Relaxed));
        assert!((rms - 0.02 * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.0001);
        assert!((peak - 0.02).abs() < 0.0001);
        assert!(tone.iter().any(|&s| s > peak * 2.));
        input.reset();
        input.process(&mut [0.; 16], &mailbox);
        assert_eq!(mailbox.pcm_levels.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn meter_keeps_short_peaks_and_releases_by_sample_count() {
        let mut meter = PcmMeter::new(8_000);
        let (rms, peak) = unpack_levels(meter.push(&[f32::NAN, -2., f32::INFINITY, 0.], 2));
        assert_eq!(peak, 1.);
        assert!((rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.0001);
        assert_eq!(unpack_levels(meter.push(&[0.; 2 * 1598], 2)).1, 1.);
        assert_eq!(meter.push(&[0.; 2], 2), 0);
        let mut surround = PcmMeter::new(48_000);
        assert_eq!(unpack_levels(surround.push(&[0., 0., 0.5, 0.], 4)), (0.5, 0.5));
    }

    #[test]
    fn bypass_is_exact_and_reset_starts_a_new_input_at_unity() {
        let mailbox = Mailbox::default();
        let mut input = InputAnalyzer::new(48_000, 1);
        let mut reference = AudioAnalyzer::new(48_000, 1);
        let mut samples = mono(48_000, 1., 0.014);
        let raw = samples.clone();
        let plain = input.process(&mut samples, &mailbox);
        assert_eq!(plain, reference.process_mono(&raw));
        assert_eq!(samples, raw);
        mailbox.auto_gain.store(true, Ordering::Release);
        let boosted = input.process(&mut samples, &mailbox);
        assert!(boosted.envelope > 3. * plain.envelope);
        assert_eq!(boosted.frames_processed, 96_000);
        input.set_selection(BandSelection::Low);
        input.reset();
        assert_eq!(input.selection(), BandSelection::Low);
        assert_eq!(input.trim.gain, 1.);
        let mut next = raw[..512].to_vec();
        assert_eq!(input.process(&mut next, &mailbox).frames_processed, 512);
        assert_eq!(next, raw[..512]);
    }

    #[test]
    fn linked_trim_obeys_pcm_time_preserves_polarity_and_stops_chasing_noise() {
        for rate in [8_000, 44_100, 48_000, 192_000] {
            let mut pcm: Vec<_> = mono(rate, 1., 0.022)
                .into_iter()
                .flat_map(|v| [v, -v])
                .collect();
            let mut split = pcm.clone();
            let mut trim = Trim::new(rate);
            trim.apply(&mut pcm, 2, true);
            let mut other = Trim::new(rate);
            for block in split.chunks_mut(2 * 317) {
                other.apply(block, 2, true);
            }
            assert_eq!(split, pcm);
            assert!(pcm.chunks_exact(2).all(|f| f[0] == -f[1]));
            assert!((4.5..=MAX_GAIN).contains(&trim.gain));
            let mut bad = [f32::NAN, f32::INFINITY, -1e20, 0.5, -0.8, 0.8];
            trim.apply(&mut bad, 2, true);
            assert!(bad.iter().all(|x| x.is_finite() && x.abs() <= CEILING));
            assert_eq!(bad[0..2], [0., 0.]);
            assert_eq!(bad[2], -2. * bad[3]);
            let mut silent = vec![0.; rate as usize * 2];
            other.apply(&mut silent, 1, true);
            assert!(silent.iter().all(|&x| x == 0.));
            assert!((other.gain - 1.).abs() < 0.01);
            let mut noise = mono(rate, 1., 0.003);
            other.apply(&mut noise, 1, true);
            assert!((other.gain - 1.).abs() < 0.01);
        }
    }

    #[test]
    fn gain_holds_between_sparse_hits_without_rising_into_the_floor() {
        let mut trim = Trim::new(8_000);
        let floor = mono(8_000, 0.72, 0.001);
        let mut peak = 0f32;
        for _ in 0..12 {
            let mut hit = mono(8_000, 0.08, 0.016);
            trim.apply(&mut hit, 1, true);
            peak = hit.iter().fold(0f32, |p, x| p.max(x.abs()));
            // The first window closes the gate. From then on, boost must
            // hold even for a 75 BPM loop with only short attacks.
            let mut floor = floor.clone();
            let (first, rest) = floor.split_at_mut(160);
            trim.apply(first, 1, true);
            let held = trim.gain;
            trim.apply(rest, 1, true);
            assert_eq!(held, trim.gain);
        }
        assert!(peak > 0.045);
        trim.apply(&mut [0.; 12_000], 1, true);
        assert!((trim.gain - 1.).abs() < 0.01);
    }

    #[test]
    fn quiet_dc_or_a_click_cannot_prime_boost_and_live_bypass_glides_home() {
        let mut trim = Trim::new(48_000);
        let mut floor = [0.02; 4800];
        trim.apply(&mut floor, 1, true);
        assert_eq!(trim.gain, 1.);
        let mut click = [0.; 4800];
        click[5] = 0.7;
        trim.apply(&mut click, 1, true);
        assert_eq!(trim.gain, 1.);
        trim.apply(&mut mono(48_000, 1., 0.016), 1, true);
        let boosted = trim.gain;
        trim.apply(&mut [0.02], 1, false);
        assert!(boosted > 3. && (trim.gain - boosted).abs() < 0.02);
        trim.apply(&mut [0.; 12_000], 1, false);
        assert_eq!(trim.gain, 1.);
        let mut loud = mono(48_000, 1., 0.88);
        trim.apply(&mut loud, 1, true);
        assert!((0.24..0.4).contains(&trim.gain));
        assert!(loud.iter().all(|x| x.abs() <= CEILING));
    }
}
