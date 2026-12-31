//! Instrument-weighted transient lanes. These are controls, not isolated stems.
//! All timing here is PCM time: changing the driver packet size or the UI FPS
//! must not move accents, change the gate, or eat a hit in a later packet.

use super::MAX_CHANNELS;

mod sketch;

const N: usize = 8;
const TAPS: usize = 8;
const SUB: usize = 6;
const BODY: usize = 7;
const CLICK: usize = 8;
const LO: usize = 9;
const BIN_COUNT: usize = 10;
const MIN_SIGNAL: f32 = 0.0016;

// Transport keeps only the last event in each lane, never a queue of late cues.
// attacks and accents are latched so a short transient can outlive its tail.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct MusicFrame {
    pub sample_rate: u32,
    /// True only in a presentation copy with accents mapped to live gates.
    pub routed: bool,
    pub levels: [f32; N],
    pub peaks: [f32; N],
    pub floors: [f32; N],
    pub attacks: [f32; N],
    pub accents: [f32; N],
    pub events: [u64; N],
    /// A reliable kick interval in samples, or zero while learning.
    pub period: u32,
}

impl MusicFrame {
    pub const KICK: usize = 0;
    pub const BASS: usize = 1;
    pub const VOCAL: usize = 2;
    pub const SNARE: usize = 3;
    pub const HATS: usize = 4;
    pub const CUSTOM: usize = 5;
    pub const INST: usize = 6;
    pub const DRUM: usize = 7;
    pub const COUNT: usize = N;
}

const KICK: usize = MusicFrame::KICK;
const BASS: usize = MusicFrame::BASS;
const VOCAL: usize = MusicFrame::VOCAL;
const SNARE: usize = MusicFrame::SNARE;
const HATS: usize = MusicFrame::HATS;
const CUSTOM: usize = MusicFrame::CUSTOM;
const INST: usize = MusicFrame::INST;
const DRUM: usize = MusicFrame::DRUM;

// Small TPT state-variable sections subdivide the existing steep crossover.
// No coefficients, logarithms, allocations or mutexes in the sample loop.
#[derive(Debug, Clone, Copy)]
struct Split {
    a: f32,
    b: f32,
    c: f32,
}

impl Split {
    fn new(rate: u32, hz: f32) -> Self {
        let g = (std::f32::consts::PI * (hz / rate as f32).min(0.485)).tan();
        let a = 1. / (1. + g * (g + std::f32::consts::SQRT_2));
        Self {
            a,
            b: g * a,
            c: g * g * a,
        }
    }

    #[inline]
    fn run(self, z: &mut [f32; 2], input: f32) -> (f32, f32) {
        let dx = input - z[1];
        let band = self.a * z[0] + self.b * dx;
        let low = z[1] + self.b * z[0] + self.c * dx;
        z[0] = 2. * band - z[0];
        z[1] = 2. * low - z[1];
        (low, input - low - std::f32::consts::SQRT_2 * band)
    }
}

#[derive(Debug, Clone, Default)]
struct Grid {
    last: u64,
    steps: [u32; 6],
    filled: usize,
}

impl Grid {
    fn press(&mut self, frame: u64, rate: u32) {
        let delta = frame.saturating_sub(self.last);
        if self.last != 0 && delta < u64::from(rate) * 29 / 100 {
            return;
        }
        if self.last == 0 || delta > u64::from(rate) * 111 / 100 {
            self.filled = 0;
        } else {
            self.steps.rotate_right(1);
            self.steps[0] = delta as u32;
            self.filled = (self.filled + 1).min(self.steps.len());
        }
        self.last = frame;
    }

    /// Keep the true pulse interval for very slow and fast material, rather
    /// than folding all tempos towards 110. Prefer no estimate to random fills.
    fn period(&self, frame: u64, rate: u32) -> u32 {
        if self.filled < 4 || frame.saturating_sub(self.last) > u64::from(rate) * 2 {
            return 0;
        }
        let mut sorted = self.steps;
        sorted[..self.filled].sort_unstable();
        let center = sorted[self.filled / 2];
        let mut sum = 0;
        let mut count = 0;
        for &delta in &self.steps[..self.filled] {
            if delta.abs_diff(center) <= center / 14 {
                count += 1;
                sum += delta;
            }
        }
        if count >= 4
            && count * 4 >= self.filled as u32 * 3
            && self.steps[0].abs_diff(center) <= center / 14
        {
            sum / count
        } else {
            0
        }
    }
}

// A stationary sub note can be louder than the kick, even cancelling it
// in a short RMS window. Sample the low-pass at ~500 Hz. A sinusoid obeys
// x[n] + x[n-2] = 2*cos(w)*x[n-1]; fit the middle coefficient on prior
// hops, then compare the current prediction error to its moving floor.
// Two samples per channel prevent phase cancellation on stereo sources.
#[derive(Debug, Clone, Default)]
struct Tone {
    history: [[f32; 2]; MAX_CHANNELS],
    step: u32,
    left: u32,
    weight: f32,
    cross: f32,
    energy: f32,
    error: f32,
    rms: f32,
    fit: f32,
}

impl Tone {
    #[inline]
    fn sample(&mut self, channel: usize, v: f32) {
        let [x, y] = self.history[channel];
        self.history[channel] = [y, v];
        self.cross += y * (v + x);
        self.energy += y * y;
        let residual = (v + x) - self.weight * y;
        self.error += residual * residual;
    }

    fn update(&mut self, inv: f32) -> (f32, f32) {
        let rms = (self.error * inv * self.step as f32).sqrt();
        let old = self.rms;
        self.rms = (old + 0.18 * (rms - old)).max(1e-12);
        if self.energy > 1e-10 {
            self.fit = self.cross / self.energy;
            self.weight += 0.28 * (self.fit.clamp(-1.35, 1.98) - self.weight);
        }
        self.cross = 0.;
        self.energy = 0.;
        self.error = 0.;
        (rms, old)
    }
}

// A new analysis window on a plucked low note can move its peak down
// as the window fills, just like the start of a kick. Confirm the rest
// of the sweep instead of irrevocably firing both pads on this onset.
#[derive(Debug, Clone, Copy)]
struct LowAttack {
    age: u8,
    hz: f32,
    strength: f32,
    kit: f32,
    dry: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Tracker {
    filters: [Split; 4],
    z: [[[f32; 2]; 5]; MAX_CHANNELS],
    hop: u32,
    pending: u32,
    energy: [f32; BIN_COUNT],
    past: [[f32; BIN_COUNT]; TAPS],
    pos: usize,
    grid: Grid,
    pub(super) tempo: super::tempo::Tempo,
    tone: Tone,
    sketch: sketch::Sketch,
    pitch_run: u8,
    voice_run: u8,
    poly_run: u8,
    thumps: u32,
    low_attack: Option<LowAttack>,
    sub_peaks: [(f32, f32); 3],
    tone_run: [u8; N],
    attack_hz: f32,
    attack_rms: f32,
    upper_gate: Option<(usize, u64)>,
    pub(super) result: MusicFrame,
}

impl Tracker {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            filters: [24., 81., 310., 4600.].map(|hz| Split::new(rate, hz)),
            z: [[[0.; 2]; 5]; MAX_CHANNELS],
            hop: (rate + 62) / 125,
            pending: 0,
            energy: [0.; BIN_COUNT],
            past: [[0.; BIN_COUNT]; TAPS],
            pos: 0,
            grid: Grid::default(),
            tempo: super::tempo::Tempo::default(),
            sketch: sketch::Sketch::new((rate + 62) / 125),
            pitch_run: 0,
            voice_run: 0,
            poly_run: 0,
            thumps: 0,
            low_attack: None,
            sub_peaks: [(0., 0.); 3],
            tone_run: [0; N],
            attack_hz: 0.,
            attack_rms: 0.,
            upper_gate: None,
            tone: Tone {
                step: (rate + 250) / 500,
                ..Default::default()
            },
            result: MusicFrame {
                sample_rate: rate,
                ..Default::default()
            },
        }
    }

    pub(super) fn reset_custom(&mut self) {
        self.energy[CUSTOM] = 0.;
        for entry in &mut self.past {
            entry[CUSTOM] = 0.;
        }
        let m = &mut self.result;
        m.levels[CUSTOM] = 0.;
        m.peaks[CUSTOM] = 0.;
        m.floors[CUSTOM] = 0.;
        m.events[CUSTOM] = 0;
        m.attacks[CUSTOM] = 0.;
        m.accents[CUSTOM] = 0.;
    }

    #[inline]
    pub(super) fn channel(&mut self, channel: usize, sample: f32, bands: [f32; 4]) {
        self.sketch.sample(channel, sample);
        let [low, mid, high, custom] = bands;
        let z = &mut self.z[channel];
        let (_, bass) = self.filters[0].run(&mut z[0], low);
        if self.tone.left == 0 {
            self.tone.sample(channel, bass);
        }
        let (sub, body) = self.filters[1].run(&mut z[1], bass);
        let (upper, voice) = self.filters[2].run(&mut z[2], mid);
        let (presence, air) = self.filters[3].run(&mut z[3], high);
        let (wood, _) = self.filters[2].run(&mut z[4], upper);
        let power = &mut self.energy;
        power[KICK] += bass * bass;
        power[BASS] += bass * bass + wood * wood;
        power[VOCAL] += voice * voice + presence * presence * 0.75;
        power[SNARE] += mid * mid + presence * presence;
        power[HATS] += air * air;
        power[CUSTOM] += custom * custom;
        power[SUB] += sub * sub;
        power[BODY] += body * body;
        power[CLICK] += presence * presence;
        power[LO] += wood * wood;
    }

    #[inline]
    pub(super) fn advance(&mut self, frame: u64, channels: usize) {
        if self.tone.left == 0 {
            self.tone.left = self.tone.step;
        }
        self.tone.left -= 1;
        self.sketch.advance();
        self.pending += 1;
        if self.pending < self.hop {
            return;
        }
        self.pending = 0;
        let inv = 1. / (self.hop as f32 * channels as f32);
        let power = self.energy.map(|p| p * inv);
        self.energy = [0.; BIN_COUNT];
        let motion = self.tone.update(inv);
        self.analyze(frame, channels, power, motion);
    }

    #[inline(never)]
    fn analyze(
        &mut self,
        frame: u64,
        channels: usize,
        now: [f32; BIN_COUNT],
        (error, prior): (f32, f32),
    ) {
        // Compare a short attack to a disjoint window. The low detector spans
        // 24 ms to avoid rectifying every bass half-cycle into a fresh onset.
        let prev = |k: usize| &self.past[(self.pos + TAPS - k) % TAPS];
        let mut here = [0.; BIN_COUNT];
        let mut before = [0.; BIN_COUNT];
        let mut rise = [0.; BIN_COUNT];
        for j in 0..BIN_COUNT {
            let short = matches!(j, VOCAL | SNARE | HATS | CLICK);
            here[j] = if short {
                (0.65 * now[j] + 0.35 * prev(1)[j]).sqrt()
            } else {
                ((now[j] + prev(1)[j] + prev(2)[j]) / 3.).sqrt()
            };
            before[j] = ((prev(4)[j] + prev(5)[j] + prev(6)[j] + prev(7)[j]) / 4.).sqrt();
            rise[j] = ((here[j] - before[j]) / (here[j] + MIN_SIGNAL)).max(0.);
        }
        self.past[self.pos] = now;
        self.pos = (self.pos + 1) % TAPS;
        // Avoid denormal slowdowns after the input closes or is muted.
        for states in &mut self.z {
            for value in states.iter_mut().flatten() {
                if value.abs() < 1e-18 {
                    *value = 0.;
                }
            }
        }
        let spec = self.sketch.read(channels);
        self.tempo
            .push(spec.attack, frame, self.result.sample_rate, self.hop);
        let m = &mut self.result;
        let rate = m.sample_rate;
        let kit = here[KICK];
        let vocal_edge = (here[VOCAL] - before[VOCAL]).max(0.);
        let hat_edge = (here[HATS] - before[HATS]).max(0.);
        let snare_edge = (here[SNARE] - before[SNARE]).max(0.);
        let sub_attack = error > (kit * 0.063 + 0.0005).max(prior * 3.1)
            && kit > 0.002
            && before[KICK] > kit * 0.37
            && prior < before[KICK] * 0.16
            && kit > (vocal_edge + hat_edge) * 0.15
            && kit > here[LO] * 0.96;
        let total = (now[KICK] + now[SNARE] + now[HATS]).sqrt();
        let old = (before[KICK].powi(2) + before[SNARE].powi(2) + before[HATS].powi(2)).sqrt();
        let tick = u64::from(rate);
        let start = frame >= tick * 74 / 1000 || spec.note.rms > 0.023;
        let mut level = [0.; N];
        let mut edge = [0.; N];
        let now_s = spec.note;
        let d = spec.edge;
        let novel = d.rms > MIN_SIGNAL.max(0.09 * now_s.rms);
        // A loud held partial around 250–450 Hz can mask an isolated low
        // onset in the coarse crossover. Check the *changed* spectrum:
        // a broad transient or a bend of that partial cannot qualify.
        let masked_low = now_s.hz > 220.
            && d.hz < 155.
            && d.low > 0.76
            && d.dominant > 0.87
            && now_s.low < 0.59
            && d.rms < now_s.rms * 0.81;
        let low_novel =
            rise[KICK] > 0.22 && kit > MIN_SIGNAL && (kit > 0.37 * here[LO] || masked_low);
        let noisy = d.diffuse > 0.295
            && d.noise > 0.16
            && here[HATS] > here[SNARE] * 0.348
            && here[HATS] > 0.105 * d.rms;
        let burst = hat_edge > 0.95 * snare_edge.max(0.13 * here[SNARE]);
        let bright = here[HATS] > (here[SNARE] * 1.55).max(0.018 * kit)
            || burst && here[HATS] > 0.18 * here[SNARE];
        let impact = (here[HATS] + here[CLICK]).max(MIN_SIGNAL);
        let bright_hit =
            bright && hat_edge > (0.32 * here[HATS]).max(MIN_SIGNAL) && here[HATS] > 0.03 * total;
        let fresh_noise = here[HATS] > 2.6 * before[HATS] || here[SNARE] > 2.6 * before[SNARE];
        if start
            && fresh_noise
            && (bright_hit || (noisy && novel && (rise[SNARE] > 0.21 || rise[HATS] > 0.26)))
        {
            let k = if bright { HATS } else { SNARE };
            let drum_level = if k == HATS {
                here[HATS]
            } else {
                snare_edge.max(d.rms)
            };
            edge[k] = drum_level;
            self.upper_gate = Some((k, frame));
        }
        if let Some((k, onset)) = self.upper_gate
            && frame.saturating_sub(onset) < tick * 80 / 1000
        {
            level[k] = if k == HATS {
                here[HATS]
            } else {
                here[SNARE].min(impact * 3.5)
            };
        }

        // The first 8–12 ms of a bass pluck and a kick often have the
        // same broad energy. Wait until a descending, focused partial is
        // visible, but allow prediction error on a held sub through early.
        let thump = (31.0..203.).contains(&d.hz)
            && ((d.upper < 0.165 && d.dominant > 0.56)
                || (d.low > 0.39 && d.dominant > 0.38 && d.hz < 154.));
        if low_novel && novel && thump {
            self.thumps = self.thumps.saturating_add(1);
            // Do not measure the pitch of a partial analysis window as
            // the start of a sweep. A bass note fading in often starts
            // with a very weak, broad peak high above its actual pitch.
            if d.rms > self.attack_rms * 4.0 {
                self.attack_hz = d.hz;
            } else {
                self.attack_hz = self.attack_hz.max(d.hz);
            }
            self.attack_rms = self.attack_rms.max(d.rms);
        } else {
            self.thumps = 0;
            self.attack_hz = 0.;
            self.attack_rms = 0.;
        }
        let [fresh, last, prev, early] = spec.recent;
        let snappy = prev.max(early) > fresh.max(last) * 0.86;
        // A dry sub hit aligned with the hop starts accumulating thumps
        // immediately, but the oldest of the four energy bins is still
        // silent on hop three. Require a firm attack and negligible upper
        // partials on hop four to avoid stealing plucked bass notes.
        let aligned = self.thumps == 4 && early > 0.80 * fresh && d.upper < 0.0005;
        let pure = (self.thumps <= 3 || aligned)
            && before[KICK] < 0.02 * kit
            && d.hz < 130.
            && d.upper < 0.007
            && now_s.upper < 0.012
            && early > 0.45 * fresh
            && prev > 0.83 * fresh
            && last > 0.84 * fresh;
        let since_kick = frame.saturating_sub(m.events[KICK]);
        let ringing = m.events[KICK] != 0 && since_kick < tick * 245 / 1000;
        let drop_hz = self.attack_hz - d.hz;
        // A simultaneous chord or snare can dominate the upper bins. Only
        // relax the spectral purity test for a pronounced falling low peak.
        let layered = d.low > 0.47 && drop_hz > 25. && now_s.upper > 0.22;
        let falling =
            drop_hz > 10. && self.attack_hz > 83. && (d.upper < 0.084 || d.hz > 90. || layered);
        let sweep = (2..=5).contains(&self.thumps)
            && d.hz < 157.
            && snappy
            && (falling || pure)
            && (now_s.upper < 0.155 || (d.upper < 0.055 && d.low > 0.70) || layered)
            && (d.rms > 0.62 * now_s.rms || d.dominant > 0.87);
        // A new bass note over the *tail* of a recent kick is also
        // unpredictable, but not a second kick. Fast rolls still get
        // through the independent sweep test.
        let broken_note = sub_attack
            && !ringing
            && d.rms > 0.012 * now_s.rms
            && (error > vocal_edge + hat_edge || d.low > 0.47)
            && !(hat_edge > error * 0.30 && hat_edge > kit * 0.065 && d.low < 0.56);
        let instantaneous = now[KICK].sqrt();
        let attack = kit.max(d.rms * 0.50);
        let mut pluck = 0.;
        if let Some(mut pending) = self.low_attack.take() {
            pending.age += 1;
            let fall = pending.hz - now_s.hz;
            let confirmed = fall > if pending.age == 1 { 12. } else { 7. }
                && now_s.hz >= 26.
                && now_s.low > 0.31;
            if confirmed || (pending.dry && pending.age >= 3 && instantaneous < pending.kit * 0.55)
            {
                edge[KICK] = pending.strength;
            } else if pending.age < if pending.dry { 4 } else { 3 } {
                self.low_attack = Some(pending);
            } else if (27.0..=150.).contains(&now_s.hz)
                && now_s.dominant > 0.50
                && now_s.low > 0.5
                && kit > pending.kit * 0.55
            {
                pluck = kit;
            }
        } else if start && (broken_note || (sweep && (!ringing || drop_hz > 25.))) {
            if broken_note && !sweep {
                // Phase prediction is also upset by the *end* of a note.
                if instantaneous > kit * 0.58 && fresh > 0.5 * prev && fresh > 0.6 * early {
                    edge[KICK] = attack;
                }
            } else if layered || (now_s.low < 0.47 && now_s.upper > 0.20) || masked_low {
                // A new low hit under a steady, louder partial is already
                // isolated by subtraction. Waiting for the combined peak
                // to fall to the sub would lose it entirely.
                edge[KICK] = attack;
            } else {
                self.low_attack = Some(LowAttack {
                    age: 0,
                    hz: d.hz,
                    strength: attack,
                    kit,
                    dry: pure,
                });
            }
        }
        // Some attacks start above the bass lane. Once a clear slide
        // reaches the sub, it can be a kick even with no initial thump.
        let [(p1, _), (p2, _), (p3, old_kit)] = self.sub_peaks;
        let low_peak = if now_s.low > 0.25 && now_s.dominant > 0.34 {
            now_s.hz
        } else {
            0.
        };
        self.sub_peaks = [(low_peak, kit), self.sub_peaks[0], self.sub_peaks[1]];
        let slide = (30.0..102.).contains(&low_peak)
            && p3 > p2
            && p2 > p1
            && p1 > low_peak
            && p3 > low_peak + 24.
            && p3 < 197.
            && old_kit > kit * 0.16
            && kit > MIN_SIGNAL
            && before[KICK] < kit * 0.48
            && now_s.low > 0.7
            && now_s.upper < 0.115
            && d.rms > now_s.rms * 0.3;
        if !ringing && start && slide {
            self.low_attack = None;
            edge[KICK] = edge[KICK].max(attack);
            pluck = 0.;
        }
        if edge[KICK] > 0.
            || (m.events[KICK] > 0 && frame.saturating_sub(m.events[KICK]) < tick * 178 / 1000)
        {
            level[KICK] = kit;
        }
        let kick_body = level[KICK] > 0.
            && now_s.hz < 170.
            && now_s.upper < 0.19
            && !((d.hz > 240. || d.upper > 0.4) && d.rms > now_s.rms * 0.45);
        let bass = now_s.hz < 124. || (now_s.hz < 216. && now_s.upper < 0.012);
        let snare_body = self
            .upper_gate
            .is_some_and(|(i, t)| i == SNARE && frame.saturating_sub(t) < tick * 64 / 1000);
        let tone = if bass {
            BASS
        } else if now_s.voice {
            VOCAL
        } else {
            INST
        };
        for (k, n) in self.tone_run.iter_mut().enumerate() {
            *n = if k == tone && now_s.rms > MIN_SIGNAL {
                n.saturating_add(1)
            } else {
                0
            };
        }
        // Band-limited fan / room noise need not have much energy
        // above the cymbal crossover. Require a localized pitch to
        // emerge from a diffuse bed before counting any tonal attack.
        // Leave the independent kit, sub and custom paths alone.
        let diffuse_bed = now_s.noise > 0.47 && now_s.diffuse > 0.39 && now_s.dominant < 0.24;
        let diffuse_air =
            now_s.noise > 0.18 && now_s.diffuse > 0.34 && here[HATS] > here[SNARE] * 0.30;
        if self.tone_run[tone] >= 4 && !kick_body && !snare_body && !diffuse_air && !diffuse_bed {
            level[tone] = now_s.rms;
        }
        let rising = start
            && !diffuse_bed
            && novel
            && !noisy
            && (d.rms > 0.185 * now_s.rms || total > old * 1.30)
            && !(bright && here[HATS] > 0.33 * now_s.rms);
        if rising {
            self.pitch_run = self.pitch_run.saturating_add(1);
        } else {
            self.pitch_run = 0;
        }
        let phrase = spec.accents;
        // A dominant low note can mask an onset. Require the stricter
        // pitch-stability check when there is no such masking.
        let mixed = d.low > 0.34 || (d.rms < 0.80 * now_s.rms && (now_s.low > 0.22 || ringing));
        let sung = if mixed { phrase.sung } else { phrase.solo };
        if self.pitch_run == 5 && d.dominant > 0.11 {
            let pitched_low = d.hz < 126. || (d.hz < 216. && d.upper < 0.018);
            // A separate bass pluck need not wait for the full visual
            // decay of a kick. It must still be a *new* low onset.
            let renewed =
                edge[KICK] == 0. && since_kick > tick * 84 / 1000 && d.low > 0.50 && low_novel;
            if pitched_low && (!kick_body || renewed) && (!snare_body || d.hz < 132.) {
                edge[BASS] = d.rms;
            }
            if !kick_body
                && !snare_body
                && !pitched_low
                && (d.rms > 0.215 * now_s.rms || total > 1.2 * old || mixed)
            {
                let lead_voice =
                    sung > 0. && (d.voice || d.rms > now_s.rms * 0.85 || phrase.played == 0.);
                let k = if lead_voice { VOCAL } else { INST };
                edge[k] = d.rms;
            }
        }
        // A bright pitched attack can coincide with a descending kick.
        // Look for independent, steady partials above its moving body.
        let played = phrase.played > MIN_SIGNAL.max(now_s.rms * 0.094)
            && !noisy
            && !snare_body
            && d.diffuse < 0.33;
        if start && played && !diffuse_bed {
            self.poly_run = self.poly_run.saturating_add(1);
        } else {
            self.poly_run = 0;
        }
        let under_kick = ringing && since_kick < tick * 99 / 1000 && d.low < 0.7 && !now_s.voice;
        let over_voice = edge[VOCAL] > 0.
            && phrase.played > d.rms * 0.28
            && (d.rms < 0.90 * now_s.rms || d.dominant < 0.55);
        if self.poly_run >= 2 && (under_kick || over_voice) {
            edge[INST] = edge[INST].max(phrase.played);
        }
        let voice =
            sung > MIN_SIGNAL.max(now_s.rms * 0.112) && d.diffuse < 0.29 && !snare_body && !noisy;
        if start && voice && !diffuse_bed {
            self.voice_run = self.voice_run.saturating_add(1);
        } else {
            self.voice_run = 0;
        }
        if self.voice_run == 4 && self.pitch_run >= 5 && (d.low < 0.63 || sung > now_s.rms * 0.22) {
            edge[VOCAL] = edge[VOCAL].max(sung);
        }
        if self.low_attack.is_some() || edge[KICK] > 0. {
            edge[BASS] = 0.;
        } else if pluck > 0. && !kick_body && !snare_body {
            edge[BASS] = edge[BASS].max(pluck);
        }
        level[CUSTOM] = here[CUSTOM];
        if rise[CUSTOM] > 0.17 {
            edge[CUSTOM] = here[CUSTOM];
        }

        let last_tone = m.events[INST].max(m.events[VOCAL]);
        let last_upper = m.events[HATS].max(m.events[SNARE]);
        for k in [KICK, HATS, SNARE, BASS, INST, VOCAL, CUSTOM] {
            // Do not count ordinary syllabic vibrato as repeated notes.
            // Hi-hat rolls have a deliberately shorter refractory period.
            let gap = match k {
                KICK => 135,
                HATS => 83,
                SNARE => 110,
                VOCAL => 215,
                INST => 155,
                BASS => 154,
                _ => 120,
            };
            let previous = m.events[k];
            let since = frame.saturating_sub(previous);
            let last = match k {
                VOCAL | INST => last_tone,
                HATS | SNARE => last_upper,
                _ => previous,
            };
            let allow = (last == 0
                || (k == VOCAL && ringing && self.voice_run >= 3)
                || frame.saturating_sub(last) >= tick * 80 / 1000)
                && (previous == 0 || since >= tick * gap / 1000);
            let y = level[k].min(1.);
            let attack = edge[k].min(1.);
            let peak = m.peaks[k].max(y);
            let floor = m.floors[k];
            m.peaks[k] = (peak * 0.995).max(y);
            m.floors[k] = (floor + if y < floor { 0.054 } else { 0.020 } * (y - floor)).max(0.);
            m.levels[k] = (m.levels[k] * 0.88).max(y);
            if previous != 0 && since < tick * 38 / 1000 {
                m.attacks[k] = m.attacks[k].max(y);
            }
            if !allow || attack < MIN_SIGNAL.max(peak * 0.047) || attack < floor * 0.55 {
                continue;
            }
            m.events[k] = frame;
            m.attacks[k] = attack;
            m.accents[k] = (0.47 + 0.53 * attack / peak.max(attack)).min(1.);
            if k == KICK {
                self.grid.press(frame, rate);
            }
        }
        let i = [KICK, SNARE, HATS]
            .into_iter()
            .max_by_key(|&i| m.events[i])
            .unwrap_or(KICK);
        m.levels[DRUM] = m.levels[KICK].max(m.levels[SNARE]).max(m.levels[HATS]);
        m.peaks[DRUM] = m.peaks[KICK].max(m.peaks[SNARE]).max(m.peaks[HATS]);
        m.floors[DRUM] = m.floors[KICK].max(m.floors[SNARE]).max(m.floors[HATS]);
        if m.events[i] != 0
            && (m.events[DRUM] == 0
                || m.events[i].saturating_sub(m.events[DRUM]) > tick * 48 / 1000)
        {
            m.events[DRUM] = m.events[i];
            m.attacks[DRUM] = m.attacks[i];
            m.accents[DRUM] = m.accents[i];
        } else if m.events[DRUM] != 0 && frame.saturating_sub(m.events[DRUM]) < tick * 38 / 1000 {
            m.attacks[DRUM] = m.attacks[DRUM].max(m.levels[DRUM]);
        }
        m.period = self.grid.period(frame, rate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_analysis::AudioAnalyzer;
    use std::f32::consts::TAU;

    #[test]
    fn band_limited_room_noise_is_not_a_tonal_phrase() {
        let mut a = AudioAnalyzer::new(48_000, 1);
        let mut rng = 7_u32;
        let mut window = [0_f32; 15];
        let mut pos = 0;
        let mut sum = 0.;
        let mut last = [0; 2];
        for i in 0..300 {
            let mut packet = [0.; 480];
            for x in &mut packet {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (rng as i32 as f32) * 2e-12;
                sum += noise - window[pos];
                window[pos] = noise;
                pos = (pos + 1) % window.len();
                *x = sum;
            }
            let m = a.process_mono(&packet).music;
            if i == 49 {
                last = [m.events[VOCAL], m.events[INST]];
            }
            if i >= 50 {
                assert_eq!(last, [m.events[VOCAL], m.events[INST]]);
            }
        }
    }

    #[test]
    fn grid_preserves_low_and_high_tempos_then_expires() {
        let rate = 48_000;
        for bpm in [60, 87, 128, 174, 200] {
            let period = rate * 60 / bpm;
            let mut grid = Grid::default();
            for beat in 1..=5 {
                let frame = u64::from(beat * period);
                grid.press(frame, rate);
                assert_eq!(grid.period(frame, rate), if beat == 5 { period } else { 0 });
            }
            // The period is evidence, not a generator: do not free-run
            // on the last known beat after a source disappears.
            assert_eq!(grid.period(grid.last + 2 * u64::from(rate) + 1, rate), 0);
        }
    }

    #[test]
    fn a_steady_partial_above_the_bass_does_not_hide_a_quiet_hit() {
        use crate::audio_analysis::AudioAnalyzer;
        for (rate, carrier) in [(16_000, 311.), (44_100, 650.), (48_000, 1230.)] {
            let mut a = AudioAnalyzer::new(rate, 1);
            let start = u64::from(rate) / 2;
            let period = (f64::from(rate) * 60. / 128.).round() as u64;
            let (mut offset, mut n, mut last) = (0, 0_u64, 0);
            let tau = std::f64::consts::TAU / f64::from(rate);
            while offset < start + period * 8 {
                let block: [f32; 243] = std::array::from_fn(|i| {
                    let frame = offset + i as u64;
                    let bed = 0.20 * (carrier * tau * frame as f64).sin();
                    let pos = frame.saturating_sub(start) % period;
                    let kick = if pos * 100 < u64::from(rate) * 8 {
                        0.04 * (75. * tau * pos as f64).sin()
                    } else {
                        0.
                    };
                    (bed + kick) as f32
                });
                let event = a.process_mono(&block).music.events[KICK];
                if event != last {
                    let at = start + n * period;
                    assert!(
                        (at..at + u64::from(rate) / 14).contains(&event),
                        "{rate} Hz: {event} vs {at}"
                    );
                    last = event;
                    n += 1;
                }
                offset += block.len() as u64;
            }
            assert_eq!(n, 8, "{rate} Hz");
        }
    }

    #[test]
    fn dry_kicks_keep_their_tempo_at_every_analysis_hop_phase() {
        // Step by 501 ms so eight consecutive attacks land at all eight
        // integer-ms offsets within a hop, independent of callback size.
        for (rate, hz, block) in [
            (16_000, 62., 160),
            (44_100, 58., 256),
            (48_000, 55., 511),
            (96_000, 55., 251),
            (192_000, 66., 1024),
        ] {
            let period = rate * 501 / 1000;
            let mut pcm = vec![0.; 8 * period];
            for beat in pcm.chunks_exact_mut(period) {
                for (i, x) in beat[..rate / 24].iter_mut().enumerate() {
                    *x = 0.8 * (TAU * hz * i as f32 / rate as f32).sin();
                }
            }
            let mut a = AudioAnalyzer::new(rate as u32, 1);
            let mut stamp = 0;
            let mut hits = 0;
            for samples in pcm.chunks(block) {
                let m = a.process_mono(samples).music;
                if m.events[KICK] != stamp {
                    stamp = m.events[KICK];
                    hits += 1;
                }
            }
            let m = a.process_mono(&[]).music;
            assert_eq!(hits, 8, "rate {rate}");
            assert_eq!(m.events[BASS], 0, "rate {rate}");
            assert!(
                m.period.abs_diff(period as u32) < rate as u32 / 100,
                "rate {rate}"
            );
        }
    }

    #[test]
    fn callback_size_and_stereo_polarity_preserve_the_kick_grid() {
        for rate in [44_100, 48_000, 96_000] {
            let rate_f = rate as f32;
            let mut a = AudioAnalyzer::new(rate, 2);
            let mut b = AudioAnalyzer::new(rate, 2);
            let mut stamp = 0;
            let mut beats = 0;
            let mut x = [0.; 2 * 317];
            let mut inv = [0.; 2 * 317];
            for block in 0..(rate as usize * 3 / 317) {
                for j in 0..317 {
                    let t = (block * 317 + j) as f32 / rate_f;
                    let age = (t + 0.25) % 0.5;
                    let phi = 50. * age + 2.2 * (1. - (-age / 0.019).exp());
                    let v = 0.36 * (TAU * phi).sin() * (-age / 0.070).exp();
                    x[2 * j] = v;
                    x[2 * j + 1] = v;
                    inv[2 * j] = v;
                    inv[2 * j + 1] = -v;
                }
                let a_frame = a.process_interleaved(&x).music;
                b.process_interleaved(&inv[..202]);
                let b_frame = b.process_interleaved(&inv[202..]).music;
                assert_eq!(a_frame.events[KICK], b_frame.events[KICK]);
                assert_eq!(a_frame.events[DRUM], a_frame.events[KICK]);
                if a_frame.events[KICK] != stamp {
                    beats += 1;
                    stamp = a_frame.events[KICK];
                }
            }
            assert_eq!(beats, 6, "rate {rate}");
            assert!(a.process_interleaved(&[]).music.period.abs_diff(rate / 2) < rate / 100);
        }
    }
}
