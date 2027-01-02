//! Fixed-grid motion checks and bounded frame-time histograms. A black
//! decision is made on the full frame, independently of the motion grid.
use super::{HEIGHT, WIDTH};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) const GAP_US: u64 = 500_000;
pub(super) const FREEZE_US: u64 = 1_000_000;
pub(super) const MIN_PERCENT: u64 = 95;
const BIN_US: u64 = 100;
const DARK_MAX: u8 = 8;

pub(super) fn thresholds() -> Value {
    json!({
        "black": ">=99.9% pixels with all BGR <= 8; any such Program frame fails",
        "continuous_black_min_frames": 2,
        "motion": "64x36 BGR grid on each upload and Program frame",
        "max_gap_exclusive_us": GAP_US,
        "max_unchanged_exclusive_us": FREEZE_US,
        "min_target_percent": MIN_PERCENT,
        "max_work_p99_frame_periods": 2,
        "histogram_upper_bound_bin_us": BIN_US,
    })
}

// At most one bright pixel per thousand. Stop early on normal, lit frames.
// Ignore padding/alpha; the caller validates tightly packed BGRA8 first.
fn black(bgra: &[u8]) -> bool {
    let mut allowance = bgra.len() / 4 / 1000;
    for px in bgra.chunks_exact(4) {
        if px[0].max(px[1]).max(px[2]) > DARK_MAX {
            if allowance == 0 {
                return false;
            }
            allowance -= 1;
        }
    }
    true
}

fn signature(bgra: &[u8]) -> u64 {
    const STRIDE: usize = WIDTH as usize * 4;
    debug_assert_eq!(bgra.len(), STRIDE * HEIGHT as usize);
    let mut acc = 0_u64;
    for row in bgra.chunks_exact(STRIDE).skip(15).step_by(30) {
        for p in row.chunks_exact(4).skip(15).step_by(30) {
            let rgb = u32::from_le_bytes([p[0], p[1], p[2], 0]);
            acc = acc.wrapping_mul(16_777_619) ^ u64::from(rgb);
        }
    }
    acc
}

#[derive(Default)]
struct Motion {
    samples: u64,
    changes: u64,
    last: Option<u64>,
    changed_us: u64,
    longest_us: u64,
}

impl Motion {
    fn update(&mut self, at_us: u64, sig: u64) {
        self.samples += 1;
        if self.last != Some(sig) {
            self.longest_us = self.max_hold(at_us);
            self.changes += u64::from(self.last.is_some());
            self.last = Some(sig);
            self.changed_us = at_us;
        }
    }

    fn max_hold(&self, now_us: u64) -> u64 {
        self.longest_us.max(now_us.saturating_sub(self.changed_us))
    }

    fn stalled(&self, now_us: u64) -> bool {
        self.changes == 0 || self.max_hold(now_us) >= FREEZE_US
    }

    fn report(&self, now_us: u64) -> Value {
        json!({
            "frames": self.samples,
            "motion_changes": self.changes,
            "max_unchanged_us": self.max_hold(now_us),
            "last_change_us": self.changed_us,
        })
    }
}

#[derive(Default)]
struct Black {
    frames: u64,
    isolated: u64,
    continuous: u64,
    current: u64,
    since_us: u64,
    longest_frames: u64,
    longest_us: u64,
}

impl Black {
    fn update(&mut self, now_us: u64, dark: bool) {
        self.longest_us = self.max_span(now_us);
        if !dark {
            self.current = 0;
            return;
        }
        match self.current {
            0 => {
                self.since_us = now_us;
                self.isolated += 1;
            }
            1 => {
                self.isolated -= 1;
                self.continuous += 1;
            }
            _ => {}
        }
        self.frames += 1;
        self.current += 1;
        self.longest_frames = self.longest_frames.max(self.current);
    }

    fn max_span(&self, now_us: u64) -> u64 {
        if self.current == 0 {
            self.longest_us
        } else {
            self.longest_us.max(now_us.saturating_sub(self.since_us))
        }
    }

    fn report(&self, now_us: u64) -> Value {
        json!({
            "frames": self.frames,
            "isolated_frames": self.isolated,
            "continuous_runs": self.continuous,
            "current_frames": self.current,
            "longest_frames": self.longest_frames,
            "longest_us": self.max_span(now_us),
        })
    }
}

#[derive(Default)]
struct Distribution {
    bins: BTreeMap<u64, u64>,
    count: u64,
    sum: u64,
    max: u64,
    peak_at: u64,
}

impl Distribution {
    fn add(&mut self, us: u64, now_us: u64) {
        *self.bins.entry(us.div_ceil(BIN_US)).or_default() += 1;
        self.count += 1;
        self.sum += us;
        if us > self.max {
            self.max = us;
            self.peak_at = now_us;
        }
    }

    fn percentile(&self, pct: u64) -> u64 {
        let mut rank = (self.count * pct).div_ceil(100);
        for (bin, count) in &self.bins {
            if rank <= *count {
                return *bin * BIN_US;
            }
            rank -= *count;
        }
        0
    }

    fn report(&self) -> Value {
        json!({
            "samples":self.count, "mean_us":self.sum.checked_div(self.count),
            "p95_us":self.percentile(95), "p99_us":self.percentile(99),
            "max_us":self.max, "peak_at_us":self.peak_at
        })
    }
}

#[derive(Default)]
pub(super) struct Stats {
    inputs: [Motion; 4],
    program: Motion,
    black: Black,
    // Work includes polling, uploads, GPU/readback and pixel checks, not
    // pacing. The interval between completed readbacks also catches delays
    // outside the render call, including pauses for logging.
    work: Distribution,
    render: Distribution,
    interval: Distribution,
    last_us: u64,
    long_gaps: u64,
    pub(super) skipped_slots: u64,
}

impl Stats {
    pub(super) fn upload(&mut self, i: usize, at_us: u64, pixels: &[u8]) {
        self.inputs[i].update(at_us, signature(pixels));
    }

    pub(super) fn frame(&mut self, at_us: u64, render_us: u64, pixels: &[u8]) {
        let gap = at_us - self.last_us;
        self.interval.add(gap, at_us);
        self.long_gaps += u64::from(gap >= GAP_US);
        self.last_us = at_us;
        self.render.add(render_us, at_us);
        self.program.update(at_us, signature(pixels));
        self.black.update(at_us, black(pixels));
    }

    pub(super) fn work(&mut self, us: u64) {
        self.work.add(us, self.last_us);
    }

    fn max_gap(&self, now_us: u64) -> u64 {
        self.interval.max.max(now_us.saturating_sub(self.last_us))
    }

    pub(super) fn alert(&self, now_us: u64) -> bool {
        self.black.frames > 0
            || self.max_gap(now_us) >= GAP_US
            || self.program.max_hold(now_us) >= FREEZE_US
            || self.inputs.iter().any(|m| m.max_hold(now_us) >= FREEZE_US)
    }

    pub(super) fn failures(&self, now_us: u64, fps: u64) -> Vec<&'static str> {
        let mut failures = Vec::new();
        if self.black.isolated != 0 {
            failures.push("isolated_black");
        }
        if self.black.continuous != 0 {
            failures.push("continuous_black");
        }
        if self.max_gap(now_us) >= GAP_US {
            failures.push("readback_gap");
        }
        if self.program.stalled(now_us) {
            failures.push("program_no_motion");
        }
        for (i, src) in self.inputs.iter().enumerate() {
            if src.stalled(now_us) {
                failures.push(
                    [
                        "layer_1_no_motion",
                        "layer_2_no_motion",
                        "layer_3_no_motion",
                        "layer_4_no_motion",
                    ][i],
                );
            }
        }
        if self.program.samples * 100_000_000 < now_us * fps * MIN_PERCENT {
            failures.push("below_target_fps");
        }
        if self.work.percentile(99) * fps > 2_000_000 {
            failures.push("slow_p99");
        }
        failures
    }

    pub(super) fn report(&self, now_us: u64) -> Value {
        json!({
            "elapsed_us":now_us, "frames": self.program.samples,
            "fps": self.program.samples as f64 * 1e6 / now_us.max(1) as f64,
            "work":self.work.report(), "gpu_submit_readback":self.render.report(),
            "interval":self.interval.report(), "max_gap_including_tail_us":self.max_gap(now_us),
            "long_readback_gaps":self.long_gaps,
            "skipped_pacing_slots": self.skipped_slots,
            "program":self.program.report(now_us), "black":self.black.report(now_us),
            "layers":self.inputs.each_ref().map(|m|m.report(now_us))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_uses_all_rgb_not_alpha_and_promotes_consecutive_runs_once() {
        let mut pixels = [0_u8; 4000];
        pixels[3] = 255;
        pixels[0] = 255;
        pixels[3998] = 8;
        assert!(black(&pixels));
        pixels[3998] = 9;
        assert!(!black(&pixels));
        let mut b = Black::default();
        for (n, dark) in [true, false, true, true, true, false, true, true]
            .into_iter()
            .enumerate()
        {
            b.update(n as u64 * 20, dark);
        }
        assert_eq!((b.isolated, b.continuous, b.frames), (1, 2, 6));
        assert_eq!((b.longest_frames, b.longest_us), (3, 60));
        assert_eq!(b.max_span(230), 110);
    }

    #[test]
    fn percentiles_are_nearest_rank_and_the_peak_stays_exact() {
        let mut h = Distribution::default();
        for us in 1..=100 {
            h.add(us * 1000 + 1, us);
        }
        assert_eq!(h.percentile(95), 95100);
        assert_eq!(h.percentile(99), 99100);
        assert_eq!((h.max, h.peak_at), (100001, 100));
    }

    #[test]
    fn gate_distinguishes_black_runs_from_pacing_and_work_overruns() {
        let mut stats = Stats::default();
        stats.black.update(40_000, true);
        stats.black.update(80_000, false);
        stats.black.update(120_000, true);
        stats.black.update(160_000, true);
        stats.work(70_000);
        let failed = stats.failures(200_000, 30);
        assert!(failed.contains(&"isolated_black"));
        assert!(failed.contains(&"continuous_black"));
        assert!(failed.contains(&"slow_p99"));
        assert!(failed.contains(&"below_target_fps"));
        assert!(!failed.contains(&"readback_gap"));
    }

    #[test]
    fn source_freeze_is_checked_even_with_animated_fx_and_no_new_upload() {
        let mut stats = Stats::default();
        for n in 0..60 {
            let t = n * 33333;
            stats.program.update(t, n);
            stats.interval.add(33333, t);
            stats.last_us = t;
            for m in &mut stats.inputs {
                m.update(t, n);
            }
        }
        assert!(stats.failures(2_000_000, 30).is_empty());
        stats.inputs[1].changed_us = 1_000_000;
        assert_eq!(stats.failures(2_000_000, 30), ["layer_2_no_motion"]);
        assert!(stats.failures(3_000_000, 30).contains(&"readback_gap"));
    }
}
