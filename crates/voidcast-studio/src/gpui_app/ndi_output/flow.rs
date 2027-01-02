//! Optional helper feedback. A silent, old or uncertain helper must never
//! lower the cadence of a live show. Counts mean SDK connections, not tally.
use std::{
    io::{BufRead, Read},
    sync::Mutex,
    time::{Duration, Instant},
};

const STALE: Duration = Duration::from_secs(1);
const ZERO_GRACE: Duration = Duration::from_millis(750);
const HEARTBEAT: Duration = Duration::from_millis(250);
const WINDOW: Duration = Duration::from_millis(800);

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Feedback {
    pub(super) count: Option<u32>,
    pub(super) standby: bool,
}

#[derive(Clone, Copy)]
struct Report {
    count: u32,
    since: Instant,
    latest: Instant,
}

#[derive(Default)]
pub(super) struct Connections(Mutex<Option<Report>>);

impl Connections {
    pub(super) fn observe(&self, count: Option<u32>, now: Instant) {
        let Ok(mut slot) = self.0.lock() else {
            return;
        };
        *slot = count.map(|count| {
            let since = slot
                .as_ref()
                .filter(|prev| {
                    prev.count == count && now.saturating_duration_since(prev.latest) < STALE
                })
                .map_or(now, |prev| prev.since);
            Report {
                count,
                since,
                latest: now,
            }
        });
    }

    pub(super) fn sample(&self, now: Instant) -> Feedback {
        // Both UI reads and frame offers are nonblocking, including while
        // the optional reader publishes an update.
        let Some(report) = self.0.try_lock().ok().and_then(|slot| *slot) else {
            return Feedback::default();
        };
        if now.saturating_duration_since(report.latest) >= STALE {
            return Feedback::default();
        }
        Feedback {
            count: Some(report.count),
            // A single zero followed by silence is not sustained feedback.
            standby: report.count == 0
                && report.latest.saturating_duration_since(report.since) >= ZERO_GRACE,
        }
    }
}

// Drain even malformed lines without growing memory or closing a live
// helper's stdout. Never parse the tail of a long record as a new count.
pub(super) fn read_reports(mut reader: impl BufRead, mut report: impl FnMut(Option<u32>)) {
    #[derive(serde::Deserialize)]
    struct Status {
        receivers: Option<u32>,
    }
    let mut line = Vec::with_capacity(256);
    let mut skipping = false;
    loop {
        line.clear();
        if !matches!(Read::take(&mut reader,256).read_until(b'\n', &mut line), Ok(n) if n > 0) {
            break;
        }
        let complete = line.ends_with(b"\n");
        let count = if complete && !skipping {
            serde_json::from_slice::<Status>(&line)
                .ok()
                .and_then(|v| v.receivers)
        } else {
            None
        };
        skipping = !complete;
        report(count);
    }
    report(None);
}

struct Sample {
    start: Instant,
    latest: Instant,
    offered: u32,
    missed: u32,
    crowded: bool,
}

// Owned by the UI thread. Deliberate standby suppression and low input
// cadence do not count as mailbox pressure.
#[derive(Default)]
pub(super) struct Pace {
    // Invalidate the previous live rate on the first queued heartbeat,
    // even if a newer live frame replaces it before the worker wakes.
    pub(super) rate_epoch: u64,
    heartbeat: Option<Instant>,
    stats: Option<Sample>,
}

impl Pace {
    pub(super) fn allow(&mut self, now: Instant, standby: bool) -> bool {
        if !standby {
            self.heartbeat = None;
            return true;
        }
        self.stats = None;
        self.heartbeat_due(now)
    }

    pub(super) fn heartbeat_due(&self, now: Instant) -> bool {
        self.heartbeat
            .is_none_or(|last| now.saturating_duration_since(last) >= HEARTBEAT)
    }

    pub(super) fn record(&mut self, now: Instant, standby: bool, skipped: bool) {
        if standby {
            if self.heartbeat.is_none() {
                self.rate_epoch = self.rate_epoch.wrapping_add(1);
            }
            self.heartbeat = Some(now);
            return;
        }
        if self
            .stats
            .as_ref()
            .is_some_and(|s| now.saturating_duration_since(s.latest) >= STALE)
        {
            self.stats = None;
        }
        let s = self.stats.get_or_insert(Sample {
            start: now,
            latest: now,
            offered: 0,
            missed: 0,
            crowded: false,
        });
        s.latest = now;
        s.offered += 1;
        s.missed += u32::from(skipped);
        if now.saturating_duration_since(s.start) >= WINDOW {
            s.crowded = s.offered >= 12 && s.missed * 5 >= s.offered;
            s.start = now;
            s.offered = 0;
            s.missed = 0;
        }
    }

    pub(super) fn crowded(&self, now: Instant) -> bool {
        self.stats
            .as_ref()
            .is_some_and(|s| s.crowded && now.saturating_duration_since(s.latest) < STALE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_reports_do_not_masquerade_as_no_receivers() {
        let zero = b"{\"receivers\":0}\n";
        let mut bytes = zero.to_vec();
        bytes.extend_from_slice(b"{\"receivers\":-1}\n{\"receivers\":null}\n{}\n");
        bytes.extend([b'!'; 256]);
        bytes.extend_from_slice(zero);
        bytes.extend_from_slice(b"{\"receivers\":3}\n{\"receivers\":0}");
        let mut seen = Vec::new();
        read_reports(&bytes[..], |n| seen.push(n));
        assert_eq!(
            seen,
            [Some(0), None, None, None, None, None, Some(3), None, None]
        );
    }

    #[test]
    fn uhd_standby_is_conditional_and_recovers_on_the_first_positive_or_stale_sample() {
        let t = Instant::now();
        let feedback = Connections::default();
        let mut pace = Pace::default();
        assert_eq!(feedback.sample(t), Feedback::default());
        for i in 0..3 {
            feedback.observe(Some(0), t + HEARTBEAT * i);
            assert!(!feedback.sample(t + HEARTBEAT * i).standby);
        }
        let start = t + ZERO_GRACE;
        let mut offers = 0;
        for frame in 0..60 {
            let now = start + Duration::from_nanos(frame * 1_000_000_000 / 60);
            if frame % 15 == 0 {
                feedback.observe(Some(0), now);
            }
            assert!(feedback.sample(now).standby);
            if pace.allow(now, feedback.sample(now).standby) {
                offers += 1;
                pace.record(now, true, false);
            }
        }
        assert_eq!(offers, 4);
        assert_eq!(
            offers * super::super::frame_bytes([3840, 2160]).unwrap(),
            132_710_400
        );
        let now = start + Duration::from_millis(990);
        assert!(!pace.allow(now, true));
        feedback.observe(Some(2), now);
        assert!(pace.allow(now, feedback.sample(now).standby));
        feedback.observe(Some(0), now);
        assert!(!feedback.sample(now).standby);
        feedback.observe(Some(0), now + ZERO_GRACE);
        assert!(feedback.sample(now + ZERO_GRACE).standby);
        assert_eq!(
            feedback.sample(now + ZERO_GRACE + STALE),
            Feedback::default()
        );
        feedback.observe(Some(0), now + ZERO_GRACE + STALE);
        assert!(!feedback.sample(now + ZERO_GRACE + STALE).standby);
        feedback.observe(None, now + ZERO_GRACE + STALE);
        assert_eq!(
            feedback.sample(now + ZERO_GRACE + STALE),
            Feedback::default()
        );
    }

    #[test]
    fn one_zero_or_a_busy_reader_cannot_throttle_the_program() {
        let feedback = Connections::default();
        let t = Instant::now();
        feedback.observe(Some(0), t);
        assert!(!feedback.sample(t + ZERO_GRACE).standby);
        feedback.observe(Some(0), t + ZERO_GRACE);
        assert!(feedback.sample(t + ZERO_GRACE).standby);
        let _held = feedback.0.lock().unwrap();
        assert_eq!(feedback.sample(t + ZERO_GRACE), Feedback::default());
    }

    #[test]
    fn pressure_requires_sustained_replacement_and_recovers_without_stopping() {
        let t = Instant::now();
        let mut pace = Pace::default();
        for i in 0..=40 {
            pace.record(t + Duration::from_millis(20 * i), false, i % 3 == 0);
        }
        assert!(pace.crowded(t + WINDOW));
        assert!(!pace.crowded(t + WINDOW + STALE));
        for i in 1..=40 {
            pace.record(t + WINDOW + Duration::from_millis(20 * i), false, i == 1);
        }
        assert!(!pace.crowded(t + 2 * WINDOW));
        for i in 1..=4 {
            pace.record(t + 2 * WINDOW + Duration::from_millis(250 * i), false, true);
        }
        assert!(!pace.crowded(t + 2 * WINDOW + Duration::from_secs(1)));
    }
}
