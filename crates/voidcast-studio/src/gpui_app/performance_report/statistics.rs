//! Bounded session statistics. Timings are not a rolling window: an early
//! hitch still counts after eight hours, and an idle gap is never discarded.
use super::hardware_meter::Snapshot;
use serde::Serialize;
use std::collections::VecDeque;
use std::time::Instant;

/// 100 µs buckets for normal frames; after 25.6 ms double the width
/// every 128 buckets. At most 0.1 ms or 1/128 relative rounding upwards.
/// The maximum always uses the original measurement.
const STRIDE: usize = 128;
const BINS: usize = STRIDE * (u64::BITS as usize - 6);

pub(super) struct Timings {
    bins: Box<[u64]>,
    count: u64,
    max_ms: f64,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(super) struct Summary {
    pub count: u64,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: Option<f64>,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            bins: vec![0; BINS].into_boxed_slice(),
            count: 0,
            max_ms: 0.,
        }
    }
}

impl Timings {
    pub fn add(&mut self, ms: f64) {
        if !ms.is_finite() || ms <= 0. {
            return;
        }
        let n = ((ms * 10.).ceil() as u64).saturating_sub(1);
        let shift = (u64::BITS - n.leading_zeros()).saturating_sub(8) as usize;
        let bin = (n >> shift) as usize + shift * STRIDE;
        self.bins[bin] += 1;
        self.count += 1;
        self.max_ms = self.max_ms.max(ms);
    }

    pub fn summary(&self) -> Summary {
        if self.count == 0 {
            return Summary::default();
        }
        let mut result = Summary {
            count: self.count,
            max_ms: Some(self.max_ms),
            ..Default::default()
        };
        // Nearest rank on the full distribution; scan only when the
        // operator requests the report, never on the output clock.
        let mut total = 0;
        let p95 = self.count - self.count / 20;
        let p99 = self.count - self.count / 100;
        for (bin, count) in self.bins.iter().enumerate() {
            total += count;
            if total < p95 {
                continue;
            }
            let shift = (bin / STRIDE).saturating_sub(1);
            let upper = ((bin + 1 - shift * STRIDE) as u128) << shift;
            let ms = (upper as f64 / 10.).min(self.max_ms);
            result.p95_ms.get_or_insert(ms);
            if total >= p99 {
                result.p99_ms = Some(ms);
                break;
            }
        }
        result
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(super) struct Gauge {
    pub samples: u64,
    pub first: Option<f64>,
    pub latest: Option<f64>,
    pub peak: Option<f64>,
    pub mean: Option<f64>,
}

impl Gauge {
    fn add(&mut self, value: f64) {
        self.samples += 1;
        self.first.get_or_insert(value);
        self.latest = Some(value);
        self.peak = Some(value.max(self.peak.unwrap_or(value)));
        let avg = self.mean.unwrap_or(value);
        self.mean = Some(avg + (value - avg) / self.samples as f64);
    }
}

#[derive(Default, Clone, Serialize)]
pub(super) struct Loads {
    pub cpu_pct: Gauge,
    pub gpu_pct: Gauge,
    pub ram_used_mib: Gauge,
    pub vram_used_mib: Gauge,
    pub ram_total_mib: Option<f64>,
    pub vram_total_mib: Option<f64>,
}

/// Last valid reading in each minute, not a synthetic zero for missing data.
#[derive(Default, Clone, Copy, Serialize)]
pub(super) struct Minute {
    pub minute: u64,
    pub cpu_pct: Option<f64>,
    pub gpu_pct: Option<f64>,
    pub ram_used_mib: Option<f64>,
    pub vram_used_mib: Option<f64>,
}

const HISTORY: usize = 600;

pub(super) struct Telemetry {
    pub loads: Loads,
    pub history: VecDeque<Minute>,
    pub truncated: bool,
    newest: [Option<Instant>; 2],
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            loads: Loads::default(),
            history: VecDeque::with_capacity(HISTORY),
            truncated: false,
            newest: [None; 2],
        }
    }
}

fn memory(value: Option<(u64, u64)>) -> Option<(f64, f64)> {
    let (used, total) = value?;
    (total != 0 && used <= total).then_some((used as f64 / 1048576., total as f64 / 1048576.))
}

impl Telemetry {
    /// Resources and adapter have different clocks. Do not count a cached
    /// value twice or inherit the previous show's warm-up samples.
    pub fn sample(&mut self, start: Instant, system: bool, reading: Option<(Instant, Snapshot)>) {
        let Some((at, value)) = reading else { return };
        let last = &mut self.newest[usize::from(system)];
        if at < start || last.is_some_and(|prev| at <= prev) {
            return;
        }
        *last = Some(at);
        let minute = at.saturating_duration_since(start).as_secs() / 60;
        let (load, bytes) = if system {
            (value.cpu_pct, value.ram)
        } else {
            (value.gpu_pct, value.vram)
        };
        let pct = load.filter(|p| (0.0..=100.0).contains(p)).map(f64::from);
        let mem = memory(bytes);
        if pct.is_none() && mem.is_none() {
            return;
        }
        // A slower sampler can be a few seconds behind the other source.
        let row = match self.history.iter().rposition(|r| r.minute == minute) {
            Some(index) => &mut self.history[index],
            None => {
                if self.history.len() == HISTORY {
                    self.history.pop_front();
                    self.truncated = true;
                }
                let index = self.history.partition_point(|r| r.minute < minute);
                self.history.insert(
                    index,
                    Minute {
                        minute,
                        ..Default::default()
                    },
                );
                &mut self.history[index]
            }
        };
        let loads = &mut self.loads;
        let (load, used, total, pct_cell, used_cell) = if system {
            (
                &mut loads.cpu_pct,
                &mut loads.ram_used_mib,
                &mut loads.ram_total_mib,
                &mut row.cpu_pct,
                &mut row.ram_used_mib,
            )
        } else {
            (
                &mut loads.gpu_pct,
                &mut loads.vram_used_mib,
                &mut loads.vram_total_mib,
                &mut row.gpu_pct,
                &mut row.vram_used_mib,
            )
        };
        if let Some(pct) = pct {
            load.add(pct);
            *pct_cell = Some(pct);
        }
        if let Some((mib, capacity)) = mem {
            used.add(mib);
            *total = Some(capacity);
            *used_cell = Some(mib);
        }
    }
}

#[derive(Default)]
pub(super) struct FrameTimes {
    pub compose: Timings,
    pub cadence: Timings,
    previous: Option<Instant>,
}

impl FrameTimes {
    pub fn frame(&mut self, now: Instant, compose_ms: f32) {
        self.compose.add(f64::from(compose_ms));
        if let Some(previous) = self.previous.replace(now) {
            self.cadence
                .add(now.saturating_duration_since(previous).as_secs_f64() * 1000.);
        }
    }

    pub fn idle(&mut self) {
        // The transport may explicitly skip work for a minimized desk
        // with no NDI receivers. This is not a missed deadline.
        self.previous = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn full_run_ranks_exclude_invalid_draws_and_keep_max_without_rounding() {
        let mut t = Timings::default();
        for invalid in [f64::INFINITY, f64::NAN, -1., 0.] {
            t.add(invalid);
        }
        assert_eq!(t.summary().max_ms, None);
        t.add(4316.125);
        for i in 1..=99 {
            t.add(i as f64 / 10.);
        }
        let report = t.summary();
        assert_eq!(report.count, 100);
        assert_eq!(report.p95_ms, Some(9.5));
        assert_eq!(report.p99_ms, Some(9.9));
        assert_eq!(report.max_ms, Some(4316.125));
    }

    #[test]
    fn timing_bins_are_bounded_across_precision_changes() {
        for ms in [0.0001, 0.1, 25.6, 25.61, 51.2, 51.22, 9876.45, 1e11] {
            let mut t = Timings::default();
            for _ in 0..99 {
                t.add(ms);
            }
            t.add(f64::MAX);
            let q = t.summary().p99_ms.unwrap();
            assert!(q >= ms && q <= ms + 0.1_f64.max(ms / 128.));
        }
    }

    #[test]
    fn idle_skips_only_the_explicit_rest_not_a_real_stall() {
        let mut t = FrameTimes::default();
        let now = Instant::now();
        t.frame(now, 9.);
        t.frame(now + Duration::from_millis(1830), 8.);
        t.idle();
        t.frame(now + Duration::from_secs(20), 1.);
        assert_eq!(t.compose.summary().count, 3);
        assert_eq!(t.cadence.summary().count, 1);
        assert_eq!(t.cadence.summary().max_ms, Some(1830.));
    }

    #[test]
    fn missing_stale_and_out_of_order_loads_are_never_counted_as_zero() {
        let mut t = Telemetry::default();
        let start = Instant::now();
        let cpu = Snapshot {
            cpu_pct: Some(0.),
            ram: Some((1048576, 2097152)),
            ..Default::default()
        };
        let gpu = Snapshot {
            gpu_pct: Some(90.),
            vram: Some((20, 1)),
            ..Default::default()
        };
        t.sample(start, true, Some((start - Duration::from_secs(1), cpu)));
        t.sample(start, true, None);
        t.sample(start, true, Some((start, cpu)));
        t.sample(start, true, Some((start, cpu)));
        t.sample(
            start,
            true,
            Some((
                start + Duration::from_secs(120),
                Snapshot {
                    cpu_pct: Some(60.),
                    ..Default::default()
                },
            )),
        );
        t.sample(start, false, Some((start + Duration::from_secs(119), gpu)));
        assert_eq!(t.loads.cpu_pct.samples, 2);
        assert_eq!(t.loads.cpu_pct.mean, Some(30.));
        assert_eq!(t.loads.ram_used_mib.peak, Some(1.));
        assert_eq!(t.loads.gpu_pct.peak, Some(90.));
        assert_eq!(t.loads.vram_used_mib.peak, None);
        assert_eq!(t.history[1].minute, 1);
        assert_eq!(t.history[1].gpu_pct, Some(90.));
        assert_eq!(t.history[2].gpu_pct, None);
    }
}
