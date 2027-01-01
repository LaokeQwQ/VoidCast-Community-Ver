//! A live measurement never opens a second sender, receiver or finder.
//! Consume complete counter intervals once, independent of the UI frame rate.
use super::traffic::Sample;
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_secs(10);
const DEADLINE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Totals {
    pub elapsed: Duration,
    pub down: f64,
    pub up: f64,
    pub peak_down: f64,
    pub peak_up: f64,
}

pub(super) struct Window {
    started: Instant,
    last: Option<Instant>,
    totals: Totals,
}

impl Window {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            last: None,
            totals: Totals::default(),
        }
    }

    pub fn seconds(&self) -> u64 {
        self.totals.elapsed.as_secs()
    }

    pub fn read(&mut self, now: Instant, sample: Option<Sample>) -> Option<Result<Totals, ()>> {
        if now.saturating_duration_since(self.started) > DEADLINE {
            return Some(Err(()));
        }
        let sample = sample?;
        if sample.from < self.started || self.last == Some(sample.to) {
            return None;
        }
        // The counters get a new baseline after a route or adapter change,
        // resume or counter reset. Never splice across that missing interval.
        if self.last.is_some_and(|last| last != sample.from)
            || sample.to <= sample.from
            || sample.to > now
        {
            return Some(Err(()));
        }
        let total = &mut self.totals;
        let used = (sample.to - sample.from).min(DURATION - total.elapsed);
        total.elapsed += used;
        let weight = used.as_secs_f64() / total.elapsed.as_secs_f64();
        total.down += (sample.rx_mbps - total.down) * weight;
        total.up += (sample.tx_mbps - total.up) * weight;
        // 10 s rolling UI peaks can predate this test.
        total.peak_down = total.peak_down.max(sample.rx_mbps);
        total.peak_up = total.peak_up.max(sample.tx_mbps);
        self.last = Some(sample.to);
        (total.elapsed == DURATION).then_some(Ok(*total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(start: Instant, from: u64, to: u64, rx: f64, tx: f64) -> Sample {
        Sample {
            from: start + Duration::from_millis(from),
            to: start + Duration::from_millis(to),
            rx_mbps: rx,
            tx_mbps: tx,
            speed_mbps: None,
            adapters: 1,
            peak_rx_mbps: 800.,
            peak_tx_mbps: 700.,
        }
    }

    #[test]
    fn real_intervals_not_ui_polls_and_no_preexisting_peaks() {
        let start = Instant::now();
        let mut win = Window::new(start);
        let first = sample(start, 0, 1500, 10., 20.);
        for _ in 0..250 {
            assert!(win.read(first.to, Some(first)).is_none());
        }
        assert_eq!(win.seconds(), 1);
        for i in 0..8 {
            let r = sample(start, 1500 + i * 1000, 2500 + i * 1000, 20., 40.);
            assert!(win.read(r.to, Some(r)).is_none());
        }
        let last = sample(start, 9500, 10500, 30., 60.);
        let r = win.read(last.to, Some(last)).unwrap().unwrap();
        assert_eq!(r.elapsed, DURATION);
        assert!((r.down - 19.).abs() < 1e-6 && (r.up - 38.).abs() < 1e-6);
        assert_eq!((r.peak_down, r.peak_up), (30., 60.));
    }

    #[test]
    fn no_stitching_two_devices_or_collecting_forever() {
        let start = Instant::now();
        let mut win = Window::new(start);
        let first = sample(start, 0, 1000, 0., 0.);
        assert!(win.read(first.to, Some(first)).is_none());
        let gap = sample(start, 2000, 3000, 0., 0.);
        assert_eq!(win.read(gap.to, Some(gap)), Some(Err(())));
        let mut win = Window::new(start);
        assert_eq!(
            win.read(start + Duration::from_secs(18), None),
            Some(Err(()))
        );
    }
}
