//! Local throughput, not a tally or a claim about the receiver. Count complete
//! frames at the pipe, before the latest-frame mailbox drops stale previews
//! and after the output writer has actually accepted a whole frame.
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_millis(800);
const IDLE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Meter(Mutex<Option<Sample>>);
struct Sample {
    start: Instant,
    latest: Instant,
    intervals: u32,
    fps: Option<f32>,
}

impl Meter {
    pub(super) fn frame(&self) {
        self.record(Instant::now());
    }

    fn record(&self, now: Instant) {
        // The producer never waits for GPUI (or vice versa). The lock
        // protects only a few counters and is never held across any I/O.
        let Ok(mut slot) = self.0.try_lock() else {
            return;
        };
        match slot.as_mut() {
            Some(s) if now.saturating_duration_since(s.latest) < IDLE => {
                s.intervals = s.intervals.saturating_add(1);
                s.latest = now;
                let elapsed = now.saturating_duration_since(s.start);
                if elapsed >= WINDOW {
                    s.fps = Some(s.intervals as f32 / elapsed.as_secs_f32());
                    s.start = now;
                    s.intervals = 0;
                }
            }
            _ => {
                *slot = Some(Sample {
                    start: now,
                    latest: now,
                    intervals: 0,
                    fps: None,
                })
            }
        }
    }

    pub(super) fn fps(&self) -> Option<f32> {
        self.read(Instant::now())
    }

    fn read(&self, now: Instant) -> Option<f32> {
        let slot = self.0.try_lock().ok()?;
        let s = slot.as_ref()?;
        if now.saturating_duration_since(s.latest) >= IDLE {
            return None;
        }
        s.fps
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
}
