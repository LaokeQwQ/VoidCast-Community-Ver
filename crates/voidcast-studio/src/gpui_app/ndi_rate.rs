//! Local throughput, not a tally or a claim about the receiver. Count complete
//! frames at the pipe, before the latest-frame mailbox drops stale previews
//! and after the output writer has actually accepted a whole frame.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_millis(800);
const IDLE: Duration = Duration::from_secs(1);

// The sender exchanges samples through a try-lock. The receiver already
// owns its latest-frame slot when recording and needs no second lock.
#[derive(Default)]
pub(super) struct Meter(Mutex<Counter<()>>);

#[derive(Default)]
pub(super) struct Counter<T>(Option<Sample<T>>);
struct Sample<T> {
    tag: T,
    start: Instant,
    latest: Instant,
    intervals: u32,
    fps: Option<f64>,
}

impl<T: Copy + Eq> Counter<T> {
    /// Return the raw transport gap even on a size change or rate reset:
    /// a new estimate must never erase a loss-of-signal event.
    pub(super) fn record(
        &mut self,
        now: Instant,
        tag: T,
        idle: Duration,
        previous_weight: f64,
    ) -> Duration {
        let gap = self
            .0
            .as_ref()
            .map_or(Duration::ZERO, |s| now.saturating_duration_since(s.latest));
        match self.0.as_mut() {
            Some(s) if s.tag == tag && now >= s.latest && gap < idle => {
                s.intervals = s.intervals.saturating_add(1);
                s.latest = now;
                let elapsed = now.duration_since(s.start);
                if elapsed >= WINDOW {
                    let rate = s.intervals as f64 / elapsed.as_secs_f64();
                    s.fps = Some(
                        s.fps
                            .map_or(rate, |old| rate + previous_weight * (old - rate)),
                    );
                    s.start = now;
                    s.intervals = 0;
                }
            }
            _ => {
                self.0 = Some(Sample {
                    tag,
                    start: now,
                    latest: now,
                    intervals: 0,
                    fps: None,
                })
            }
        }
        gap
    }

    pub(super) fn read(&self, now: Instant, idle: Duration) -> Option<(T, f64)> {
        let s = self.0.as_ref()?;
        if now.checked_duration_since(s.latest)? >= idle {
            return None;
        }
        Some((s.tag, s.fps?))
    }
}

impl Meter {
    pub(super) fn frame(&self) {
        self.record(Instant::now());
    }

    fn record(&self, now: Instant) {
        if let Ok(mut slot) = self.0.try_lock() {
            slot.record(now, (), IDLE, 0.);
        }
    }

    pub(super) fn fps(&self) -> Option<f32> {
        self.read(Instant::now())
    }

    fn read(&self, now: Instant) -> Option<f32> {
        let (_, fps) = self.0.try_lock().ok()?.read(now, IDLE)?;
        Some(fps as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_are_local_and_expire_before_a_reconnect() {
        let at = Instant::now();
        let meter = Meter::default();
        assert_eq!(meter.read(at), None);
        for i in 0..=20 {
            meter.record(at + Duration::from_millis(40 * i));
        }
        assert_eq!(meter.read(at + WINDOW), Some(25.));
        let reconnect = at + WINDOW + IDLE;
        assert_eq!(meter.read(reconnect), None);
        meter.record(reconnect);
        assert_eq!(meter.read(reconnect), None);
        for i in 1..=40 {
            meter.record(reconnect + Duration::from_millis(20 * i));
        }
        assert_eq!(meter.read(reconnect + WINDOW), Some(50.));
    }

    #[test]
    fn format_changes_and_gaps_discard_old_rates_but_preserve_transport_gaps() {
        let start = Instant::now();
        let idle = Duration::from_millis(500);
        let mut count = Counter::default();
        let hd = [1920_u32, 1080];
        let uhd = [3840, 2160];
        for i in 0..=20 {
            count.record(start + Duration::from_millis(40 * i), hd, idle, 0.25);
        }
        let at = start + WINDOW;
        assert_eq!(count.read(at, idle), Some((hd, 25.)));
        for i in 1..=40 {
            count.record(at + Duration::from_millis(20 * i), hd, idle, 0.25);
        }
        let at = at + WINDOW;
        assert_eq!(count.read(at, idle), Some((hd, 43.75)));
        let next = at + Duration::from_millis(20);
        count.record(next, uhd, idle, 0.25);
        assert_eq!(count.read(next, idle), None);
        for i in 1..=40 {
            count.record(next + Duration::from_millis(20 * i), uhd, idle, 0.25);
        }
        let at = next + WINDOW;
        assert_eq!(count.read(at, idle), Some((uhd, 50.)));
        assert_eq!(count.read(at + idle, idle), None);
        assert_eq!(count.record(at + idle, uhd, idle, 0.25), idle);
        assert_eq!(count.read(at + idle, idle), None);
        assert_eq!(count.record(at + idle * 4, hd, idle, 0.25), idle * 3);
    }

    #[test]
    fn sender_keeps_unblended_windows_and_never_waits_for_a_reader() {
        let at = Instant::now();
        let meter = Meter::default();
        for i in 0..=20 {
            meter.record(at + Duration::from_millis(i * 40));
        }
        for i in 1..=40 {
            meter.record(at + WINDOW + Duration::from_millis(i * 20));
        }
        assert_eq!(meter.read(at + WINDOW * 2), Some(50.));
        let _guard = meter.0.lock().unwrap();
        meter.frame();
        assert_eq!(meter.fps(), None);
    }
}
