//! Sample-clocked pulse tracker. All state is per input; no FFT, allocation,
//! timers, device access or queues in the callback. The existing analysis hop
//! supplies bounded spectral attacks. Subdivisions are not reliable BPMs.
// Indices in this module are analysis *hops*, not callbacks or milliseconds.
// 125 hops/s +/- the rounding of the device hop. Four periods at the lower
// limit (55 BPM) fit in LAGS, including the interpolation neighbour.
// HIST is a reverse, power-of-two ring. SCAN re-scores about 4 times/s.
const HIST: usize = 1024;
const LAGS: usize = 576;
const SCAN: usize = 31;
// About 8.7 seconds on an uninterrupted grid. A two-beat transition
// between subdivisions is not itself an established tempo.
const SETTLED_SCANS: usize = 35;
// Compare longer/shorter (not a signed percent). A normal pitch move can
// change the BPM immediately without reopening the half/double-time choice.
const METER_STEP: f32 = 1.14;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pulse {
    pub bpm: f32,
    pub frame: u64,
    pub confidence: f32,
}
#[derive(Debug, Clone, Copy, Default)]
struct Peak {
    step: f32,
    score: f32,
    strength: f32,
}

#[derive(Debug, Clone)]
pub(super) struct Tempo {
    history: [[f32; 4]; HIST],
    // Decays per hop: ~6.7 s and 2 s across bands; ~5.3 s for bass
    // accents; ~0.48 s for the change detector. Normalize by zero lag.
    medium: [f32; LAGS],
    rapid: [f32; LAGS],
    down: [f32; LAGS],
    quick: [f32; LAGS],
    challenger: f32,
    votes: usize,
    drift: f32,
    motion: usize,
    dwell: usize,
    continuity: bool,
    observed: [f32; 7],
    signed: f32,
    trend: f32,
    streak: i32,
    // Stable public reading. The finer internal grid continues to correct
    // phase while the display holds steady.
    released: f32,
    error_run: f32,
    clean: [usize; 9],
    dark: usize,
    average: [f32; 4],
    level: [f32; 4],
    bias: [f32; 4],
    previous: [[u8; 2]; 2],
    count: usize,
    quiet: usize,
    last_sound: usize,
    stable: Peak,
    queued: Peak,
    support: usize,
    stale: usize,
    // Absolute fractional hop, kept close to 'count' to preserve precision.
    phase: f64,
    phase_choice: Option<(f64, u8)>,
    pub result: Pulse,
}

impl Default for Tempo {
    fn default() -> Self {
        Self {
            observed: [0.; 7],
            history: [[0.; 4]; HIST],
            medium: [0.; LAGS],
            rapid: [0.; LAGS],
            down: [0.; LAGS],
            quick: [0.; LAGS],
            challenger: 0.,
            votes: 0,
            drift: 0.,
            motion: 0,
            dwell: 0,
            continuity: false,
            signed: 0.,
            trend: 0.,
            streak: 0,
            released: 0.,
            error_run: 0.,
            clean: [0; 9],
            dark: 0,
            average: [20., 32., 32., 32.],
            level: [4., 1., 3., 1.],
            bias: [0.; 4],
            previous: [[0; 2]; 2],
            count: 0,
            quiet: 0,
            last_sound: 0,
            stable: Peak::default(),
            queued: Peak::default(),
            support: 0,
            stale: 0,
            phase: 0.,
            phase_choice: None,
            result: Pulse::default(),
        }
    }
}

impl Tempo {
    fn measure(&mut self, b: [u8; 6]) -> [f32; 4] {
        let prev = &mut self.previous[self.count & 1];
        let rise = b[4].saturating_sub(prev[0]) as f32;
        let weight = b[5].saturating_sub(prev[1]) as f32;
        *prev = [b[4], b[5]];
        let mut v = [0.; 4];
        for i in 0..4 {
            let x = b[i] as f32;
            let base = &mut self.average[i];
            v[i] = (x - 1.05 * *base - 5.).max(0.) / base.max(16.).sqrt();
            *base += 0.015 * (x - *base);
        }
        let bass = (v[0] * 0.8 + 0.2 * weight).min(26.);
        let high = (v[1] + v[2] + v[3] + 0.15 * rise).min(35.);
        let mut feature = [(bass + high).min(40.), bass, high, v[3]];
        let weights = [0.65, 0.47, 0.52, 0.30];
        for j in 0..4 {
            let x = feature[j];
            self.level[j] += 0.005 * (x * x - self.level[j]);
            let val = (x / (self.level[j] + 0.6).sqrt()).min(5.);
            feature[j] = (val - self.bias[j]) * weights[j];
            self.bias[j] += 0.040 * (val - self.bias[j]);
        }
        feature
    }

    pub(super) fn push(&mut self, x: [u8; 6], frame: u64, rate: u32, hop: u32) {
        let feature = self.measure(x);
        self.count = self.count.saturating_add(1);
        if x[4] < 10 {
            self.dark = self.dark.saturating_add(1);
        } else {
            if self.dark >= 12 || self.count < 5 && self.clean[0] == 0 {
                self.clean.rotate_right(1);
                self.clean[0] = self.count;
            }
            self.dark = 0;
        }
        if x[4] > 7 {
            self.quiet = 0;
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        if self.quiet == 321 {
            self.reset();
            return;
        }
        if self.quiet > 321 {
            self.count = 0;
            return;
        }
        if feature[0] > 0.40 {
            self.last_sound = self.count;
        }
        let index = (0usize.wrapping_sub(self.count)) & (HIST - 1);
        self.history[index] = feature;
        // Streaming autocorrelation: time per hop does not grow with show
        // duration. Short memory picks up a tempo change, long memory carries
        // syncopations through a fill or breakdown.
        let n = LAGS.min(HIST - index);
        accumulate(
            feature,
            &self.history[index..index + n],
            &mut self.medium[..n],
            &mut self.rapid[..n],
        );
        if n < LAGS {
            accumulate(
                feature,
                &self.history[..LAGS - n],
                &mut self.medium[n..],
                &mut self.rapid[n..],
            );
        }
        let value = feature[1];
        for (k, a) in self.down.iter_mut().enumerate() {
            let v = self.history[(index + k) & (HIST - 1)];
            *a = *a * 0.9985 + value * v[1];
            let prod =
                (feature[0] * v[0] + feature[1] * v[1]) + (feature[2] * v[2] + feature[3] * v[3]);
            self.quick[k] = self.quick[k] * 0.9835 + prod;
        }
        let minute = 60. * rate as f32 / hop as f32;
        if self.count >= 279 && self.count.is_multiple_of(SCAN) {
            self.scan(minute);
            let lock = self.stable.step;
            if lock > 0. {
                let detected = (minute / lock).clamp(55., 200.);
                let detected = if (detected - detected.round()).abs() < 0.16 && self.motion == 0 {
                    detected.round()
                } else {
                    detected
                };
                let diff = detected - self.released;
                // Once locked, the clock can correct phase without publishing
                // a different rounded rate for an isolated early or late hit.
                let gate = (detected * 0.0041).clamp(0.28, 0.65);
                let isolated = self.clean[4] != 0 && self.count - self.clean[0] < 210;
                let gain = if self.dwell > 17 && !isolated {
                    0.215
                } else {
                    0.30
                };
                self.error_run += gain * (diff - self.error_run);
                if self.released == 0. || diff.abs() > 3.2 {
                    self.released = detected;
                    self.error_run = 0.;
                } else if self.motion > 0 {
                    self.released += diff * 0.77;
                    self.error_run = 0.;
                } else if self.error_run.abs() > gate
                    || self.dwell < 10 && self.error_run.abs() > gate * 0.40
                {
                    self.released += self.error_run;
                    self.error_run = 0.;
                }
            } else {
                self.released = 0.;
                self.error_run = 0.;
            }
        }
        let step = self.stable.step;
        if step > 1. {
            self.result.bpm = self.released;
            // Publish at most one monotonically increasing frame per pulse.
            let now = self.count as f64;
            let k = ((now - self.phase) / f64::from(step)).floor();
            let sample = frame.saturating_sub(
                ((now - self.phase - k * f64::from(step)) * f64::from(hop)).round() as u64,
            );
            let hold = (0.53 * step * hop as f32) as u64;
            if self.result.frame == 0 || sample > self.result.frame.saturating_add(hold) {
                self.result.frame = sample;
            }
        }
    }
    // Clear the rings in place, not via a large temporary on the audio stack.
    // Keep the quiet counter latched so digital silence cannot retrigger reset.
    fn reset(&mut self) {
        self.count = 0;
        self.phase = 0.;
        self.phase_choice = None;
        self.continuity = false;
        self.observed.fill(0.);
        self.bias = [0.; 4];
        self.level = [4., 1., 3., 1.];
        self.average = [20., 32., 32., 32.];
        self.medium.fill(0.);
        self.down.fill(0.);
        self.quick.fill(0.);
        self.motion = 0;
        self.drift = 0.;
        self.challenger = 0.;
        self.trend = 0.;
        self.streak = 0;
        self.released = 0.;
        self.error_run = 0.;
        self.clean = [0; 9];
        self.dark = 0;
        self.votes = 0;
        self.dwell = 0;
        self.signed = 0.;
        self.rapid.fill(0.);
        self.history.fill([0.; 4]);
        self.previous = [[0; 2]; 2];
        self.stable = Peak::default();
        self.queued = Peak::default();
        self.support = 0;
        self.stale = 0;
        self.last_sound = 0;
        self.result = Pulse::default();
    }

    // A triplet or double-time fill can suggest a faster pulse for an
    // entire bar. Allow five more scans (~1.24 s) before accepting it.
    // Below 100 BPM the old grid may itself be a half-time interpretation;
    // do not penalize the correction. Nor should a short transitional grid
    // inherit the hold time of the track before it.
    fn confirmation_delay(&self, next: f32, minute: f32) -> usize {
        if !self.continuity || self.dwell < SETTLED_SCANS {
            return 0;
        }
        let old = self.stable.step;
        let ratio = old.max(next) / old.min(next);
        if related_subdivision(ratio) {
            return if minute / old >= 100. && next < old {
                5
            } else {
                0
            };
        }
        // For other large changes, give the next bass attack two scans to
        // disambiguate a rate with a plausible half- or double-time peer.
        if ratio > METER_STEP && !(101.0..=146.0).contains(&(minute / next)) {
            2
        } else {
            0
        }
    }

    // This runs only after a challenger has won several consecutive scans.
    // Keep a pitch bend on the same metrical level, but do not give a new
    // track the previous track's preference for half or double time.
    fn meter_after_step(&mut self, base: Peak, minute: f32) -> Peak {
        let old = self.stable.step;
        let t = base.step;
        if self.motion != 0 || !self.continuity || old <= 0. || t <= 0. || base.strength <= 0.55 {
            return base;
        }
        let change = old.max(t) / old.min(t);
        if change <= METER_STEP || change >= 1.92 || related_subdivision(change) {
            return base;
        }
        self.continuity = false;
        let peer = if minute / t >= 110. { t * 2. } else { t * 0.5 };
        if !(55.0..=200.).contains(&(minute / peer)) {
            return base;
        }
        // The long correlation still contains the previous track. Search the
        // immediate and two-second windows, only around these two periods.
        let mut recent = [0.; LAGS];
        let rapid = 1. / self.rapid[0].max(9.);
        let quick = 1. / self.quick[0].max(9.);
        for (k, c) in recent.iter_mut().enumerate() {
            *c = self.rapid[k] * rapid * 0.74 + self.quick[k] * quick * 0.26;
        }
        let find = |step: f32| {
            // Same 1/5-hop grid as scan(), within 1.2% of this period.
            let mut best = Peak::default();
            let start = (step * 4.94).floor() as usize;
            // score() and refine() also read the neighbour of harmonic 4.
            let end = ((step * 5.06).ceil() as usize).min((LAGS - 2) * 5 / 4);
            for i in start..=end {
                let peak = score(&recent, &self.down, i as f32 * 0.2, minute);
                if peak.score > best.score {
                    best = peak;
                }
            }
            best
        };
        let same = find(t);
        let other = find(peer);
        if other.strength <= 0.675 {
            return base;
        }

        // Repeating hats can win on the shorter period. Compare positive bass
        // attacks one and two short periods apart, over the same recent hits.
        // The energy floor and clamp keep weak bass from casting a deciding vote.
        let short = peer.min(t);
        let lag = short.round() as usize;
        let twice = (short * 2.).round() as usize;
        let at = 0usize.wrapping_sub(self.count) & (HIST - 1);
        let bass = |j: usize| self.history[(at + j) & (HIST - 1)][1].max(0.);
        let mut energy = 0.;
        let mut even = 0.;
        let mut odd = 0.;
        for i in 0..(short * 2.9) as usize {
            let v = bass(i);
            energy += v * v;
            odd += v * bass(i + lag);
            even += v * bass(i + twice);
        }
        let bias = ((even - odd) / energy.max(6.)).clamp(-0.5, 0.5);
        let margin = if peer > t {
            1.11 - 0.61 * bias
        } else {
            1.11 + 0.61 * bias
        };
        if other.score > same.score * margin + 0.025 {
            refine(other, &recent)
        } else {
            base
        }
    }

    fn scan(&mut self, minute: f32) {
        let inv = 1. / self.medium[0].max(15.);
        let fast = 1. / self.rapid[0].max(9.);
        let mut corr = [0.; LAGS];
        for (i, a) in corr.iter_mut().enumerate() {
            *a = self.medium[i] * inv * 0.57 + self.rapid[i] * fast * 0.43;
        }
        let mut winner = Peak::default();
        let mut current = Peak::default();
        let from = (minute / 204. * 5.).floor() as usize;
        let to = (minute / 55. * 5.).ceil() as usize;
        for i in from..=to {
            let t = i as f32 * 0.2;
            if t * 4.0 > self.count as f32 + 2. {
                continue;
            }
            let s = score(&corr, &self.down, t, minute);
            if s.score > winner.score {
                winner = s;
            }
            if (t - self.stable.step).abs() < self.stable.step * 0.035 && s.score > current.score {
                current = s;
            }
        }
        if self.clean[0] != 0
            && self.clean[4] == 0
            && self.dark > 5
            && self.stable.step == 0.
            && self.count < 550
        {
            return;
        }
        if self.clean[4] > 0 {
            let beat = (self.clean[0] - self.clean[4]) as f32 / 4.;
            let intervals = [0, 1, 2, 3].map(|i| (self.clean[i] - self.clean[i + 1]) as f32);
            let slope = (3. * (intervals[0] - intervals[3]) + intervals[1] - intervals[2]) * 0.1;
            if (54.7..=201.).contains(&(minute / beat))
                && ((self.count - self.clean[0]) as f32) < beat * 1.45
                && slope.abs() < beat * 0.025
                && intervals
                    .iter()
                    .enumerate()
                    .all(|(i, &span)| (beat + (1.5 - i as f32) * slope - span).abs() < 1.22)
            {
                // Repeated isolated attacks have a reliable fundamental. Estimate
                // a real ramp from the slope of the last four intervals.
                let estimate = if slope.abs() > 0.38 && slope * (intervals[0] - intervals[3]) > 0. {
                    beat + slope * 1.8
                } else {
                    beat
                };
                let curve = isolated_curve(&self.clean);
                let beat = curve.unwrap_or(estimate).clamp(minute / 200., minute / 55.);
                if curve.is_some()
                    && self.dwell < 20
                    && (minute / beat - self.released).abs() > 0.21
                {
                    self.released = 0.;
                }
                let same = (self.stable.step - beat).abs() < beat * 0.024;
                self.stable = Peak {
                    step: beat,
                    score: 3.,
                    strength: 1.,
                };
                self.phase = self.clean[0] as f64 - 0.5;
                self.phase_choice = None;
                self.result.confidence = 0.98;
                self.stale = 0;
                self.support = 0;
                self.votes = 0;
                self.motion = 0;
                self.observed.fill(0.);
                self.trend = 0.;
                self.streak = 0;
                self.signed = 0.;
                self.drift = 0.;
                if !same {
                    self.released = 0.;
                    self.dwell = 0;
                } else {
                    self.dwell += 1;
                }
                return;
            }
        }
        // When a nearby tempo is genuinely supported, preserve the
        // metrical level through a pitch fader move. Do not prefer half time
        // just because the global tempo prior would favour it on a cold start.
        let old = self.stable.step;
        if self.continuity && old > 0. && winner.step > 0. {
            let ratio = winner.step / old;
            let near = if ratio > 1.54 {
                winner.step * 0.5
            } else if ratio < 0.64 {
                winner.step * 2.
            } else {
                0.
            };
            if near > 0.
                && (near - old).abs() < old * 0.24
                && (55.0..=200.0).contains(&(minute / near))
            {
                let local = score(&corr, &self.down, near, minute);
                if local.strength > 0.39 && local.strength > 0.63 * winner.strength {
                    winner = Peak {
                        score: winner.score,
                        ..local
                    };
                }
            }
        }
        winner = refine(winner, &corr);
        current = refine(current, &corr);
        if self.stable.step > 0. {
            let old = self.stable.step;
            self.dwell += 1;
            if self.dwell >= SETTLED_SCANS {
                self.continuity = true;
            }
            if self.agile(minute, current, winner) {
                self.stable.step = self.stable.step.clamp(minute / 200., minute / 55.);
                self.support = 0;
                self.stale = 0;
                self.align(old, (old - self.stable.step).abs() > old * 0.03);
                self.result.confidence = (0.55 + 0.41 * self.stable.strength).clamp(0.65, 0.99);
                return;
            }
        }
        // Do not double or halve the tempo on a single changing accent.
        let good = winner.strength > 0.44 && self.count.saturating_sub(self.last_sound) < 151;
        let close = (winner.step - self.stable.step).abs() < self.stable.step * 0.035;
        let margin = if self.stable.step > 0. {
            let ratio = winner.step / self.stable.step;
            if (ratio - 2.).abs() < 0.07 || (2. * ratio - 1.).abs() < 0.04 {
                if self.continuity && current.strength > 0.30 {
                    1.76
                } else {
                    1.12
                }
            } else if self.dwell > 40 {
                1.35
            } else {
                1.13
            }
        } else {
            1.
        };
        let mut new_lock = false;
        if good && !close && winner.score > current.score * margin + 0.03 {
            if (self.queued.step - winner.step).abs() < 0.031 * winner.step {
                self.support += 1;
            } else {
                self.support = 1;
            }
            self.queued = winner;
            let needed = if self.stable.step == 0. {
                if winner.strength > 1.0 { 2 } else { 4 }
            } else {
                7
            };
            if self.support >= needed {
                self.stable = self.meter_after_step(winner, minute);
                self.support = 0;
                self.signed = 0.;
                self.dwell = 0;
                self.trend = 0.;
                self.streak = 0;
                self.votes = 0;
                self.drift = 0.;
                self.motion = 0;
                self.observed.fill(0.);
                new_lock = true;
            }
        } else {
            self.support = 0;
        }
        if self.stable.step == 0. {
            return;
        }
        if new_lock || current.strength > 0.28 && self.count.saturating_sub(self.last_sound) < 180 {
            self.stale = 0;
        } else {
            self.stale += 1;
            if self.stale >= 13 {
                self.stable = Peak::default();
                self.result = Pulse::default();
                self.support = 0;
                self.continuity = false;
                return;
            }
        }
        let old = self.stable.step;
        if !new_lock && current.strength > 0.30 {
            let delta = current.step - old;
            self.signed += 0.24 * (delta - self.signed);
            if self.dwell < 11 || (self.signed.abs() > old * 0.0031 && self.signed * delta > 0.) {
                self.stable.step += (0.20 * delta).clamp(-old * 0.004, old * 0.004);
            }
            self.stable.strength = current.strength;
        }
        self.stable.step = self.stable.step.clamp(minute / 200., minute / 55.);
        self.align(old, new_lock);
        self.result.confidence =
            (0.53 + 0.48 * self.stable.strength.min(1.) - 0.02 * self.stale as f32).clamp(0.3, 1.);
    }
    // A strong challenger must win several scans. A smaller, gradual
    // change must also agree across multiple inter-beat distances. Neither
    // a new phase nor a short fill alone should move the tempo fader.
    fn agile(&mut self, minute: f32, prev: Peak, winner: Peak) -> bool {
        self.motion = self.motion.saturating_sub(1);
        let old = self.stable.step;
        let mut fast = [0.; LAGS];
        let inv = 1. / self.quick[0].max(12.);
        for (c, x) in fast.iter_mut().zip(&self.quick) {
            *c = *x * inv;
        }
        let mut fresh = Peak::default();
        let mut keep = Peak::default();
        for i in (minute / 201. * 5.).ceil() as usize..=(minute / 55. * 5.).floor() as usize {
            let t = i as f32 * 0.2;
            let d = (t / old - 1.).abs();
            if d > 0.45 {
                continue;
            }
            let val = |x: f32| {
                let j = x as usize;
                fast[j] + (fast[j + 1] - fast[j]) * (x - j as f32)
            };
            let s = val(t)
                + 0.74 * val(t * 2.)
                + 0.43 * val(3. * t)
                + 0.32 * val(4. * t)
                + 0.38 * val(t * 0.5)
                + 0.24 * val(t * 1.5);
            let p = Peak {
                step: t,
                strength: s,
                score: s / (1. + d * d * 2.),
            };
            if p.score > fresh.score {
                fresh = p;
            }
            if d < 0.004 && p.score > keep.score {
                keep = p;
            }
        }
        let fresh = refine(fresh, &fast);
        let delta = fresh.step - old;
        self.observed.rotate_right(1);
        self.observed[0] = if fresh.strength > 0.56 && delta.abs() < old * 0.054 {
            fresh.step
        } else {
            0.
        };
        let speed = slope(&self.observed, old);
        // Adjacent scans overlap. A receding peak can still win several
        // scans after a short pitch nudge has already ended.
        let returning_from = |previous: f32| {
            previous > 0. && (fresh.step - previous) * delta.signum() < -0.0007 * old
        };
        let falling_back = returning_from(self.observed[1]);
        if fresh.strength < 0.58 || self.count.saturating_sub(self.last_sound) > 155 {
            self.votes = 0;
            self.streak -= self.streak.signum();
            return false;
        }
        let wide = delta.abs() > old * 0.035;
        if wide {
            let returning = returning_from(self.challenger);
            if fresh.score > keep.score * 1.44 + 0.22
                && fresh.strength > 0.83
                && (self.dwell > 6 || fresh.strength > 1.2)
            {
                if (self.challenger - fresh.step).abs() < 0.019 * fresh.step {
                    self.votes += 1;
                } else {
                    self.votes = 1;
                }
                self.challenger = fresh.step;
            } else {
                self.votes = 0;
            }
            // A small jump is especially easy to fake with two displaced hits.
            let nearby = delta.abs() < old * 0.065;
            let required = if fresh.strength > 1.13 { 3 } else { 5 };
            let extra = self.confirmation_delay(fresh.step, minute);
            let stable = self.dwell >= SETTLED_SCANS;
            let ratio = old.max(fresh.step) / old.min(fresh.step);
            let prior = stable
                && prev.strength > 0.42
                && (winner.step - fresh.step).abs() > fresh.step * 0.035;
            let triplet = related_subdivision(ratio);
            let disputed = keep.score > fresh.score * 0.1 || returning;
            // Use the longer window as independent evidence. Delay a
            // disputed pulse, not every real switch. The meter guard and
            // this hold run concurrently rather than adding their latency.
            let delay = if prior && triplet {
                4
            } else if prior && (returning || (ratio > METER_STEP && disputed)) {
                2
            } else {
                usize::from(prior && disputed)
            };
            if self.votes >= required + usize::from(nearby) + extra.max(delay) {
                self.votes = 0;
                self.stable = self.meter_after_step(fresh, minute);
                self.dwell = 0;
                self.observed.fill(0.);
                self.motion = 3;
                self.trend = 0.;
                self.streak = 0;
                self.signed = 0.;
                self.drift = 0.;
                self.medium.fill(0.);
                self.rapid.fill(0.);
                self.down.fill(0.);
                return true;
            }
        } else {
            self.votes = 0;
            // Intervals that span several beats distinguish genuine drift
            // from individual early or late hits on an otherwise steady grid.
            let support = span_shift(&fast, old, delta);
            let out = delta.abs() > old * 0.004 && fresh.score > keep.score + 0.009;
            self.drift = 0.60 * self.drift + 0.40 * delta.clamp(-old * 0.025, old * 0.025);
            let sign = if delta > 0. { 1 } else { -1 };
            if out && fresh.strength > 0.63 {
                self.streak = if sign * self.streak > 0 {
                    (self.streak + sign).clamp(-6, 6)
                } else {
                    sign
                };
            } else {
                self.streak -= self.streak.signum();
            }
            let shift = prev.step - old;
            let confirmed = support.is_some_and(|v| {
                v * delta > 0.
                    && v.abs() > old * 0.006
                    && v.abs() > delta.abs() * 0.4
                    && (shift * delta > 0. || self.motion > 0 || prev.strength < 0.42)
            }) || (self.streak.abs() >= 5
                && shift * delta > 0.
                && self.signed * delta > 0.
                && self.signed.abs() > old * 0.005
                && shift.abs() > old * 0.010
                && support.is_none());
            // Prefer a constant tempo on a noisy record. Adjacent short scans
            // share hits; require a longer-window shift as well, or a smooth
            // slope spanning several independent intervals.
            let bending = speed * self.drift > 0. && speed.abs() > old * 0.0014;
            let agreed = (shift * self.drift > 0.
                && shift.abs() > old * 0.005
                && self.signed * self.drift > 0.
                && self.signed.abs() > old * 0.0025)
                || bending
                || self.motion != 0;
            let early = self.motion != 0
                || bending
                    && (speed.abs() < old * 0.0024
                        || !falling_back
                            && (self.signed + 0.20 * shift) * delta.signum() > 0.125 * delta.abs());
            if self.streak.abs() >= (if early { 4 } else { 6 })
                && self.drift.abs() > old * 0.0064
                && confirmed
                && agreed
                && delta * self.drift > 0.
                && self.streak * sign > 0
            {
                self.motion = 6;
            }
            let delta = if let Some(v) = support {
                if delta * v < 0. {
                    delta * 0.12
                } else {
                    delta * 0.75 + v * 0.25
                }
            } else {
                delta
            };
            if self.motion > 0 {
                // A recent pulse measurement is centred in the past. Only
                // lead it while a continuous, one-way bend is still observed.
                let delta = delta
                    + (if speed * self.drift > 0. {
                        3.8 * speed
                    } else {
                        0.
                    })
                    .clamp(-old * 0.018, old * 0.018);
                if self.trend * delta < 0. && delta.abs() > old * 0.003 {
                    self.motion = self.motion.saturating_sub(3);
                }
                let advance = if delta * self.trend < 0. { 0.08 } else { 0.37 };
                self.trend = 0.65 * self.trend + 0.35 * (delta * advance);
                self.stable.step +=
                    delta * advance + (self.trend * 1.46).clamp(-old * 0.006, old * 0.006);
                self.stable.strength = fresh.strength;
                self.signed = 0.;
                for n in &mut self.medium {
                    *n *= 0.88;
                }
                for n in &mut self.rapid {
                    *n *= 0.90;
                }
                return true;
            } else {
                self.trend = 0.;
            }
        }
        false
    }

    // A 12-beat histogram deliberately remembers the previous grid. When
    // the speed is unchanged, five consistent hits that replace (rather
    // than alternate with) the old accents are sufficient to realign it.
    // All ages, including the existing onset compensation, are in hops.
    fn recent_phase(&self, start: usize, period: f32, phase: f32) -> Option<f32> {
        if self.dwell < SETTLED_SCANS
            || self.motion != 0
            || self.stale != 0
            || !(8.0..=(HIST - 4) as f32 / 6.0).contains(&period)
            || self.count < (period * 7.) as usize
        {
            return None;
        }
        let w = |k: usize| {
            let x = self.history[(start + k) & (HIST - 1)];
            (x[0] * 0.48 + x[1] * 1.30).clamp(0., 3.6)
        };
        let peak = |lo: usize, hi: usize| {
            let mut power = 0.;
            let mut age = 0.;
            for i in lo.max(1)..=hi {
                let score = w(i - 1) + 2. * w(i) + w(i + 1);
                if score > power {
                    power = score;
                    age = i as f32;
                }
            }
            (age, power)
        };
        let wrap = |err: f32| (err + period * 0.5).rem_euclid(period) - period * 0.5;
        let (first, score) = peak(1, period.round() as usize);
        let offset = wrap(first + 2.25 - phase);
        let mut residual = 0.;
        if score < 6. || offset.abs() < period * 0.048 {
            return None;
        }
        for n in 1..5 {
            let expected = first + (n as f32) * period;
            let (age, s) = peak(
                (expected - 2.).round() as usize,
                (expected + 2.).round() as usize,
            );
            if s < 6. || (age - expected).abs() > 1.65 {
                return None;
            }
            let old = expected - offset;
            let (_, before) = peak((old - 2.).round() as usize, (old + 2.).round() as usize);
            if before > s * 0.75 {
                return None;
            }
            residual += age - expected;
        }
        Some(wrap(offset + residual / 5.))
    }

    fn align(&mut self, old: f32, initial: bool) {
        let t = self.stable.step;
        let now = self.count as f64;
        let mut bins = [0f32; 144];
        let start = 0usize.wrapping_sub(self.count) & (HIST - 1);
        let len = self
            .count
            .min((t * if self.motion > 0 { 4.5 } else { 12. }) as usize)
            .min(HIST - 1);
        for i in 0..len {
            let samples = self.history[(i + start) & (HIST - 1)];
            let a = (samples[0] * 0.48 + samples[1] * 1.30).max(0.);
            if a < 0.20 {
                continue;
            }
            let age = i as f32;
            let bin = (age % t).round() as usize;
            bins[bin] += a.min(3.6) * (1. - 0.65 * age / len as f32);
        }
        let old_phase = ((now - self.phase).rem_euclid(old as f64)) as f32;
        if !initial && let Some(offset) = self.recent_phase(start, t, old_phase) {
            self.phase = now - f64::from(old_phase + offset);
            self.phase_choice = None;
            return;
        }
        let mut phase = 0.;
        let mut best = 0.;
        let mut alternate = 0.;
        let mut strength = 0.;
        let mut local = 0.;
        for i in 0..t.ceil() as usize {
            let mut score = 0.;
            for j in -4..=4i32 {
                let b = (i as f32 + j as f32).rem_euclid(t).round() as usize;
                score += bins[b] * (5 - j.abs()) as f32;
            }
            let age = i as f32 + 2.25;
            if score > strength {
                alternate = age;
                strength = score;
            }
            if !initial {
                let d = ((age - old_phase + t * 0.5).rem_euclid(t) - t * 0.5).abs();
                if d < t * 0.12 {
                    local = f32::max(local, score);
                }
                score *= 1. + 1.35 * (1. - d / (t * 0.23)).max(0.);
            }
            if score > best {
                phase = age;
                best = score;
            }
        }
        // A new tune can have the same BPM and a different downbeat.
        // Follow repeated, phase-coherent accents after the old phase loses
        // support, but never chase a single syncopation or a short fill.
        let old_choice = self.phase_choice.take();
        if !initial
            && self.motion == 0
            && self.stale == 0
            && strength > 23.
            && strength > local * 1.65
        {
            let err = ((alternate - old_phase + t * 0.5).rem_euclid(t) - t * 0.5).abs();
            if err > t * 0.135 {
                let anchor = now - f64::from(alternate);
                let n = old_choice.map_or(1, |(previous, votes)| {
                    let delta = (anchor - previous) as f32;
                    if ((delta + t * 0.5).rem_euclid(t) - t * 0.5).abs() < t * 0.057 {
                        votes + 1
                    } else {
                        1
                    }
                });
                if n >= 6 {
                    self.phase = anchor;
                    return;
                }
                self.phase_choice = Some((anchor, n));
            }
        }
        if initial {
            self.phase = now - f64::from(phase);
        } else {
            let error = (phase - old_phase + t * 0.5).rem_euclid(t) - t * 0.5;
            let slip = if best > 3. && error.abs() < t * 0.21 {
                (error * 0.20).clamp(-1.5, 1.5)
            } else {
                0.
            };
            self.phase = now - f64::from(old_phase + slip);
        }
    }
}

// An isolated train provides exact beat indices. Fit a constant period
// first. Only extrapolate a slope when the last eight intervals agree
// with a smooth bend; a missed beat or fill invalidates this history.
fn isolated_curve(times: &[usize; 9]) -> Option<f32> {
    if times[8] == 0 {
        return None;
    }
    let ages = std::array::from_fn::<_, 9, _>(|i| (times[0] - times[i]) as f32);
    let mut period = 0.;
    let mut curve = 0.;
    let mean = ages.iter().sum::<f32>() / 9.;
    for (i, &y) in ages.iter().enumerate() {
        let t = i as f32 - 4.;
        period += t * y;
        curve += (t * t - 20. / 3.) * (y - mean);
    }
    period /= 60.;
    curve /= 308.;
    if curve.abs() > period * 0.015
        || ages.iter().enumerate().any(|(i, &y)| {
            let t = i as f32 - 4.;
            ((y - mean) - period * t - curve * (t * t - 20. / 3.)).abs() > 0.82
        })
    {
        return None;
    }
    // All isolated times are quantized to one analysis hop. If a
    // straight line can explain the quantization, prefer constant BPM.
    let mut lo = 0.0_f32;
    let mut hi = f32::INFINITY;
    for i in 1..ages.len() {
        for j in 0..i {
            let span = ages[i] - ages[j];
            let d = (i - j) as f32;
            lo = lo.max((span - 1.05) / d);
            hi = hi.min((span + 1.05) / d);
        }
    }
    if lo <= hi {
        Some(period.clamp(lo, hi))
    } else if curve.abs() > 0.030 {
        Some(period - 8.5 * curve)
    } else {
        Some(period)
    }
}

// Least-squares slope over the last seven short-window observations.
fn slope(y: &[f32; 7], step: f32) -> f32 {
    if y.contains(&0.) {
        return 0.;
    }
    let s = (3. * (y[0] - y[6]) + 2. * (y[1] - y[5]) + y[2] - y[4]) / 28.;
    let mean = y.iter().sum::<f32>() / 7.;
    let var = y
        .iter()
        .enumerate()
        .map(|(i, x)| (x - mean + (i as f32 - 3.) * s).powi(2))
        .sum::<f32>()
        / 7.;
    if var < (s.abs() * 0.90 + step * 0.0014).powi(2)
        && s.abs() > step * 0.0012
        && s.abs() < step * 0.009
    {
        s
    } else {
        0.
    }
}
fn span_shift(ac: &[f32; LAGS], old: f32, delta: f32) -> Option<f32> {
    let mut sum = 0.;
    let mut sq = 0.;
    let mut weight = 0.;
    let mut count = 0;
    for m in 4..=9 {
        let mult = m as f32;
        let center = (old + 0.5 * delta) * mult;
        let radius = (0.023 * old * mult + 1.).min(old * 0.19);
        let low = (center - radius).round() as usize;
        let high = (center + radius).round() as usize;
        if high >= ac.len() - 1 {
            break;
        }
        let mut i = low;
        for j in low + 1..=high {
            if ac[j] > ac[i] {
                i = j;
            }
        }
        let y = ac[i];
        if y < 0.111 || y <= ac[i - 1] || y < ac[i + 1] {
            continue;
        }
        let peak =
            i as f32 + 0.5 * (ac[i + 1] - ac[i - 1]) / (2. * y - ac[i - 1] - ac[i + 1]).max(0.001);
        let k = peak / mult - old;
        let w = y * mult * mult;
        sum += k * w;
        sq += k * k * w;
        weight += w;
        count += 1;
    }
    if count < 2 || weight < 6. {
        return None;
    }
    let center = sum / weight;
    let variance = sq / weight - center * center;
    (variance < (old * 0.0085).powi(2)).then_some(center)
}

// Compare longer/shorter so that a fill has the same tolerance on return.
fn related_subdivision(ratio: f32) -> bool {
    (ratio - 4. / 3.).abs() <= 0.018 || (ratio - 1.5).abs() <= 0.018
}

fn accumulate(x: [f32; 4], history: &[[f32; 4]], med: &mut [f32], fast: &mut [f32]) {
    for ((m, f), v) in med.iter_mut().zip(fast).zip(history) {
        let prod = (x[0] * v[0] + x[1] * v[1]) + (x[2] * v[2] + x[3] * v[3]);
        *m = *m * 0.9988 + prod;
        *f = *f * 0.996 + prod;
    }
}

// Comb across a candidate period, its multiples and its subdivision.
// The soft tempo preference is only a tie-breaker; no mandatory folding.
fn score(c: &[f32; LAGS], bass: &[f32], t: f32, minute: f32) -> Peak {
    let val = |x: f32| {
        let i = x as usize;
        c[i] + (c[i + 1] - c[i]) * (x - i as f32)
    };
    let scale = 117.2 * t / minute;
    let prior = 1. / (1. + ((scale - 1. / scale) / 0.81).powi(4));
    let s = val(t) + 0.8 * val(2. * t) + 0.55 * val(3. * t) + 0.65 * val(4. * t);
    let sub = val(t * 0.5);
    let strong = |x: f32| {
        let lag = x.round() as usize;
        bass[lag] / bass[0].max(6.)
    };
    let pace = (0.81 * strong(t) + 0.55 * strong(3. * t)
        - 0.32 * strong(2. * t)
        - 0.23 * strong(4. * t)
        - 0.16)
        .clamp(-0.06, 0.4);
    let strength = s + 0.4 * sub;
    let clean =
        (val(t).min(val(2. * t)) * 1.5 + 0.3 * val(3. * t) - 0.9 * sub.max(0.) - 1.08).max(0.);
    let fast = ((minute / t - 142.) / 20.).clamp(0., 1.);
    let score =
        s * (0.57 + 0.43 * prior) + 0.095 * prior + 0.49 * sub + pace * fast * 1.45 + clean * 0.18;
    Peak {
        step: t,
        score,
        strength,
    }
}

fn refine(mut p: Peak, ac: &[f32; LAGS]) -> Peak {
    if p.step < 35. {
        return p;
    }
    let mut sum = 0.;
    let mut total = 0.;
    for n in 1..=4 {
        let mult = n as f32;
        let i = (p.step * mult).round() as usize;
        let l = ac[i - 1];
        let m = ac[i];
        let r = ac[i + 1];
        let curve = 2. * m - l - r;
        if curve > 0.002 && m > 0.06 {
            let peak = i as f32 + ((r - l) / (2. * curve)).clamp(-0.85, 0.85);
            let w = curve * m * mult;
            sum += peak / mult * w;
            total += w;
        }
    }
    if total > 0. {
        p.step = (sum / total).clamp(p.step - 0.25, p.step + 0.25);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::super::AudioAnalyzer;
    use std::f32::consts::TAU;

    // Attack statistics, not PCM. A nonzero level keeps the isolated-click
    // shortcut out of these tests. Eighth-note hats compete with the bass.
    fn subdivisions(hop: usize, bpm: usize) -> [u8; 6] {
        let nearest = |period: usize| {
            let k = (hop * bpm + period / 2) / period;
            let at = (k * period + bpm / 2) / bpm;
            (k, hop.checked_sub(at))
        };
        let (part, delta) = nearest(3750);
        if matches!(nearest(7500).1, Some(0..=2)) {
            [215, 110, 58, 52, 174, 175]
        } else if part % 2 == 1 && matches!(delta, Some(0..=1)) {
            [15, 48, 68, 117, 130, 32]
        } else {
            [9, 8, 8, 12, 80, 30]
        }
    }

    // Simulate moving a pitch fader for two beats, then releasing it. Keep
    // the resulting phase displacement: the song does not rewind on release.
    #[test]
    fn a_two_beat_pitch_nudge_does_not_replace_an_established_tempo() {
        for (start, percent) in [(2_000_usize, 104), (2_014, 96)] {
            let mut tracker = super::Tempo::default();
            let mut frame = 0;
            for tick in 0_usize..3_600 {
                let span = tick.saturating_sub(start).min(120);
                let scaled = (tick - span) * 100 + span * percent;
                let frac = scaled % 100;
                let left = subdivisions(scaled / 100, 125);
                let right = subdivisions(scaled / 100 + 1, 125);
                let input = std::array::from_fn(|i| {
                    ((usize::from(left[i]) * (100 - frac) + usize::from(right[i]) * frac + 50)
                        / 100) as u8
                });
                tracker.push(input, (tick + 1) as u64 * 128, 16_000, 128);
                if tick >= 1500 {
                    let tempo = tracker.result.bpm;
                    assert!(
                        (tempo - 125.).abs() < 1.0,
                        "nudge {percent} at {tick}: {tempo}"
                    );
                    assert!(tracker.result.frame >= frame);
                    frame = tracker.result.frame;
                }
            }
            assert!(frame > 3400 * 128);
        }
    }

    #[test]
    fn returning_from_a_fill_does_not_schedule_a_delayed_pitch_change() {
        let mut tracker = super::Tempo::default();
        for tick in 0..3600 {
            let x = match tick {
                0..1990 => subdivisions(tick, 98),
                1990..2134 => subdivisions(tick - 1990, 104),
                _ => subdivisions(tick - 2134, 98),
            };
            tracker.push(x, (tick + 1) as u64 * 128, 16_000, 128);
            if tick >= 1500 {
                let tempo = tracker.result.bpm;
                assert!((tempo - 98.).abs() < 1., "tick {tick}: {tempo}");
            }
        }
    }

    #[test]
    fn same_speed_cut_relocks_the_phase_but_a_short_fill_keeps_the_grid() {
        for span in [60, 120, 180, 240, 2000] {
            let mut tracker = super::Tempo::default();
            let mut prev = 0;
            for tick in 0..3600 {
                let moved = (1960..1960 + span).contains(&tick);
                let x = subdivisions(if moved { tick - 20 } else { tick }, 125);
                let now = (tick + 1) as u64 * 128;
                tracker.push(x, now, 16_000, 128);
                let pulse = tracker.result;
                if tick >= 1550 {
                    assert!((pulse.bpm - 125.).abs() < 1.);
                    assert!(pulse.frame >= prev && pulse.frame <= now);
                    prev = pulse.frame;
                    if tick >= 2750 {
                        let shifted = if span == 2000 { 20 } else { 0 };
                        let offset = (pulse.frame - shifted * 128) % (60 * 128);
                        assert!(
                            offset.min(60 * 128 - offset) < 4 * 128,
                            "span {span} at {tick}: {offset}"
                        );
                    }
                }
            }
            assert!(prev > 3400 * 128);
        }
    }

    #[test]
    fn a_confirmed_change_selects_the_new_pulse_only_once() {
        // Switching tracks must not force 80 to become 160. But a normal
        // pitch move from 174 to 195 must not put the song at 97.5 either.
        for (from, to) in [(112, 80), (150, 87), (128, 84), (174, 195), (86, 77)] {
            let mut tracker = super::Tempo::default();
            let mut changes = 0;
            let mut previous = 0_f32;
            for tick in 0..38 * 125 {
                let onset = if tick < 2000 {
                    subdivisions(tick, from)
                } else {
                    subdivisions(tick - 2000, to)
                };
                tracker.push(onset, (tick + 1) as u64 * 128, 16_000, 128);
                let tempo = tracker.result.bpm;
                if (1500..2000).contains(&tick) {
                    assert!((tempo - from as f32).abs() < 1.0);
                }
                if tick >= 2000 {
                    changes += usize::from((tempo - previous).abs() >= 3.);
                }
                if tick >= 2750 {
                    assert!((tempo - to as f32).abs() < 1.25, "{from} to {to}: {tempo}");
                }
                previous = tempo;
            }
            assert_eq!(changes, 1, "{from} to {to}");
        }
    }

    #[test]
    fn protection_belongs_to_the_established_grid_only() {
        let minute = 7500.;
        let mut tracker = super::Tempo {
            continuity: true,
            dwell: super::SETTLED_SCANS,
            ..Default::default()
        };
        tracker.stable.step = minute / 120.;
        assert_eq!(tracker.confirmation_delay(minute / 160., minute), 5);
        assert_eq!(tracker.confirmation_delay(minute / 128., minute), 0);
        // A steady 85 BPM can be the half-time view of a faster track.
        tracker.stable.step = minute / 85.;
        assert_eq!(
            tracker.confirmation_delay(minute / (85. * 4. / 3.), minute),
            0
        );
        // A short intermediate grid may have inherited continuity, but
        // must not block the return to the original fast beat.
        tracker.dwell = 8;
        tracker.stable.step = minute / 116.;
        assert_eq!(tracker.confirmation_delay(minute / 174., minute), 0);
    }

    #[test]
    fn a_one_bar_fill_is_not_a_sustained_step() {
        for length in [250, 2000] {
            let mut tracker = super::Tempo::default();
            for tick in 0..4000 {
                let fill = (2000..2000 + length).contains(&tick);
                let onset = if fill {
                    subdivisions(tick - 2000, 160)
                } else {
                    subdivisions(tick, 120)
                };
                tracker.push(onset, (tick + 1) as u64 * 128, 16_000, 128);
                let tempo = tracker.result.bpm;
                if tick < 1500 {
                    continue;
                }
                if length == 250 || tick < 2000 {
                    assert!(
                        (tempo - 120.).abs() < 1.,
                        "{length} hops at {tick}: {tempo}"
                    );
                } else if tick >= 3000 {
                    assert!((tempo - 160.).abs() < 1., "{tick}: {tempo}");
                }
            }
        }
    }

    fn click(rate: u32, bpm: f32) -> Vec<f32> {
        let n = (rate as f32 * 60. / bpm).round() as usize;
        (0..n)
            .map(|i| {
                if i < (rate / 16) as usize {
                    0.6 * (TAU * 55. * i as f32 / rate as f32).sin()
                } else {
                    0.
                }
            })
            .collect()
    }

    #[test]
    fn a_quantized_fast_grid_holds_after_a_large_tempo_step() {
        for rate in [8_000, 11_025, 16_000, 44_100] {
            let mut a = AudioAnalyzer::new(rate, 1);
            let head = click(rate, 100.);
            let fast = click(rate, 160.);
            for _ in 0..16 {
                a.process_mono(&head);
            }
            let mut range = (f32::MAX, 0_f32);
            for beat in 0..38 {
                for block in fast.chunks(211) {
                    let f = a.process_mono(block);
                    if beat >= 14 {
                        let bpm = f.bpm.expect("grid lost");
                        assert!((bpm - 160.).abs() < 0.85, "{rate}: {bpm}");
                        range = (range.0.min(bpm), range.1.max(bpm));
                    }
                }
            }
            assert!(range.1 - range.0 < 0.95, "{rate}: {range:?}");
        }
    }

    #[test]
    fn a_sustained_pitch_fader_move_is_not_a_fill() {
        for (start, end) in [(110_f32, 134_f32), (146., 118.)] {
            let mut a = AudioAnalyzer::new(16_000, 1);
            let mut worst = 0_f32;
            for beat in 0..72 {
                let expected = start + (end - start) * ((beat as f32 - 16.) / 44.).clamp(0., 1.);
                let raw = a.process_mono(&click(16_000, expected));
                if beat >= 12 {
                    worst = worst.max((raw.bpm.unwrap() - expected).abs());
                }
                if beat > 68 {
                    assert!(
                        (raw.bpm.unwrap() - end).abs() < 1.0,
                        "{start}->{end}: {:?}",
                        raw.bpm
                    );
                }
            }
            assert!(worst < 4.2, "{start}->{end}: {worst}");
        }
    }

    #[test]
    fn a_phase_only_cut_resyncs_without_retiming_the_track() {
        const RATE: usize = 16_000;
        const PERIOD: usize = 7_500; // 128 BPM
        let mut a = AudioAnalyzer::new(RATE as u32, 1);
        let mut pcm = (0..RATE * 32)
            .map(|i| 0.025 * (TAU * 155. * i as f32 / RATE as f32).sin())
            .collect::<Vec<_>>();
        for beat in 0..67 {
            let start = RATE / 5 + beat * PERIOD + if beat >= 30 { PERIOD / 3 } else { 0 };
            for i in 0..RATE * 9 / 100 {
                let t = i as f32 / RATE as f32;
                let phase = 47. * t + 102. * 0.021 * (1. - (-t / 0.021).exp());
                pcm[start + i] += 0.4 * (TAU * phase).sin() * (-t / 0.061).exp();
            }
        }
        let mut last = 0;
        for block in pcm.chunks(191) {
            let f = a.process_mono(block);
            if f.frames_processed < (RATE * 9) as u64 {
                continue;
            }
            assert!(
                (f.bpm.unwrap() - 128.).abs() < 0.95,
                "{}: {:?}",
                f.frames_processed,
                f.bpm
            );
            let pulse = f.tempo_frame.unwrap() as usize;
            assert!(pulse >= last && pulse <= f.frames_processed as usize);
            if pulse > RATE * 24 {
                let off = (pulse - RATE / 5 - PERIOD / 3) % PERIOD;
                assert!(off.min(PERIOD - off) < RATE / 50, "pulse {pulse}: {off}");
            }
            last = pulse;
        }
        assert!(last > RATE * 31);
    }
}
