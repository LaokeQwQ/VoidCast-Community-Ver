//! Session-local frame diagnostics. No timer or GPU work of their own.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Lab {
    pub(super) enabled_for: Option<u64>,
    pub(super) confirm: Option<(Instant, u64)>,
    pub(super) copied: Option<Instant>,
    pub(super) detail_until: Option<Instant>,
    // Only the operator's choice survives a temporary detail preview.
    manual_trace: bool,
    trace: Option<Intervals>,
}

#[derive(Default)]
struct Intervals {
    previous: Option<Instant>,
    ring: [Duration; 32],
    count: usize,
    next: usize,
    p95: Option<Duration>,
}

impl Intervals {
    fn record(&mut self, paint: Instant) {
        let Some(previous) = self.previous.replace(paint) else {
            return;
        };
        let dt = paint.saturating_duration_since(previous);
        // Minimize/suspend is not a representative frame interval.
        if dt > Duration::from_secs(1) {
            *self = Self {
                previous: Some(paint),
                ..Self::default()
            };
            return;
        }
        if dt.is_zero() {
            return;
        }
        self.ring[self.next] = dt;
        self.count = (self.count + 1).min(self.ring.len());
        self.next = (self.next + 1) % self.ring.len();
        // Nearest rank over the last 32 actual intervals; no zero padding
        // while warming up. Select in a fixed-size copy, not the live ring.
        let mut sample = self.ring;
        let rank = (self.count * 95).div_ceil(100) - 1;
        self.p95 = Some(*sample[..self.count].select_nth_unstable(rank).1);
    }
}

fn milliseconds(ms: f32) -> String {
    if !ms.is_finite() || ms <= 0. {
        "—".into()
    } else if ms < 0.1 {
        "<0.1 ms".into()
    } else if ms >= 10_000. {
        format!("{:.1} s", ms / 1000.)
    } else {
        format!("{ms:.1} ms")
    }
}

impl Lab {
    pub(crate) fn disarm(&mut self) {
        self.confirm = None;
        self.copied = None;
    }

    pub(super) fn tracing(&self) -> bool {
        self.trace.is_some()
    }

    pub(super) fn set_trace(&mut self, enabled: bool) {
        self.manual_trace = enabled;
        self.trace = enabled.then(Intervals::default);
    }

    pub(super) fn set_detail(&mut self, until: Option<Instant>) {
        self.detail_until = until;
        // Never mix samples from two different quality settings.
        self.trace = (until.is_some() || self.manual_trace).then(Intervals::default);
    }

    /// The caller restores the preferred monitor quality when this returns true.
    pub(super) fn tick(
        &mut self,
        paint: Instant,
        project: u64,
        allowed: bool,
        active: bool,
    ) -> bool {
        if self.confirm.is_some_and(|(start, origin)| {
            !active
                || origin != project
                || paint.saturating_duration_since(start) >= Duration::from_secs(15)
        }) {
            self.disarm();
        }
        if !allowed || self.enabled_for.is_some_and(|origin| origin != project) {
            let restore = self.detail_until.is_some();
            *self = Self::default();
            return restore;
        }
        let restore = self
            .detail_until
            .is_some_and(|until| !active || paint >= until);
        if restore {
            self.set_detail(None);
        }
        // The operator may have focused a DJ app on a second monitor.
        // Keep measuring real repaints; only the load test requires focus.
        if let Some(trace) = &mut self.trace {
            trace.record(paint);
        }
        restore
    }

    pub(super) fn readout(&self, render_ms: f32) -> Option<[String; 2]> {
        let intervals = self.trace.as_ref()?;
        let draw = intervals.previous.map_or(0., |_| render_ms);
        let ui = intervals.p95.map_or(0., |dt| dt.as_secs_f32() * 1000.);
        Some([milliseconds(draw), milliseconds(ui)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Lab {
        Lab {
            enabled_for: Some(5),
            ..Lab::default()
        }
    }

    #[test]
    fn current_draw_is_visible_immediately_and_never_used_as_ui_time() {
        let mut lab = enabled();
        let now = Instant::now();
        assert_eq!(lab.readout(9.), None);
        lab.set_trace(true);
        lab.tick(now, 5, true, true);
        assert_eq!(lab.readout(9.).unwrap(), ["9.0 ms", "—"]);
        lab.tick(now + Duration::from_millis(17), 5, true, true);
        assert_eq!(lab.readout(4.).unwrap(), ["4.0 ms", "17.0 ms"]);
        assert_eq!(lab.readout(f32::NAN).unwrap(), ["—", "17.0 ms"]);
        assert_eq!(milliseconds(0.), "—");
        assert_eq!(milliseconds(0.01), "<0.1 ms");
    }

    #[test]
    fn rolling_nearest_rank_forgets_old_frames_and_resets_after_idle() {
        let mut lab = enabled();
        lab.set_trace(true);
        let mut t = Instant::now();
        lab.tick(t, 5, true, true);
        for dt in [900, 800].into_iter().chain(1..=32) {
            t += Duration::from_millis(dt);
            lab.tick(t, 5, true, true);
        }
        assert_eq!(lab.readout(1.).unwrap()[1], "31.0 ms");
        t += Duration::from_secs(2);
        lab.tick(t, 5, true, true);
        assert_eq!(lab.readout(1.).unwrap()[1], "—");
        lab.tick(t + Duration::from_millis(10), 5, true, true);
        assert_eq!(lab.readout(1.).unwrap()[1], "10.0 ms");
        lab.set_trace(false);
        assert!(lab.readout(1.).is_none());
        lab.set_trace(true);
        lab.tick(t + Duration::from_millis(22), 5, true, true);
        assert_eq!(lab.readout(1.).unwrap()[1], "—");
    }

    #[test]
    fn detail_preview_borrows_timings_and_respects_the_last_user_choice() {
        let mut lab = enabled();
        let t = Instant::now();
        lab.set_detail(Some(t + Duration::from_secs(30)));
        assert!(lab.tracing());
        assert!(lab.tick(t + Duration::from_secs(30), 5, true, true));
        assert!(!lab.tracing());
        lab.set_trace(true);
        lab.set_detail(Some(t + Duration::from_secs(60)));
        assert!(lab.tick(t + Duration::from_secs(31), 5, true, false));
        assert_eq!(lab.readout(2.).unwrap(), ["2.0 ms", "—"]);
        assert!(!lab.tick(t + Duration::from_millis(31_020), 5, true, false));
        assert_eq!(lab.readout(3.).unwrap(), ["3.0 ms", "20.0 ms"]);
        lab.set_detail(Some(t + Duration::from_secs(62)));
        lab.set_trace(false);
        lab.set_detail(None);
        assert!(!lab.tracing());
    }

    #[test]
    fn project_or_output_change_revokes_diagnostics_without_auto_resume() {
        for (project, allowed) in [(6, true), (5, false)] {
            let mut lab = enabled();
            let t = Instant::now();
            lab.set_trace(true);
            lab.set_detail(Some(t + Duration::from_secs(30)));
            assert!(lab.tick(t, project, allowed, true));
            assert_eq!(lab.enabled_for, None);
            assert!(!lab.tick(t, 5, true, true));
            assert_eq!(lab.readout(5.), None);
        }
    }
}
