//! Finite, sampled transitions. No frame requests, queues, timers or wall clock.
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Phase {
    pub travel: f32,
    pub opacity: f32,
}

pub(super) fn sample(start: Instant, now: Instant, ms: u16) -> Option<Phase> {
    let elapsed = now.checked_duration_since(start)?;
    if ms == 0 || elapsed.as_millis() >= u128::from(ms) {
        return None;
    }
    let t = elapsed.as_secs_f32() * 1000. / f32::from(ms);
    Some(Phase {
        travel: t * (2. - t),
        opacity: 1. - t * t,
    })
}

// One entry per rail, not per clip or project. Hidden/locked desks consume
// changes without replaying them on focus or when external output closes.
pub(super) struct Track<T: Copy>(Cell<Option<(T, Option<Instant>)>>);

impl<T: Copy> Default for Track<T> {
    fn default() -> Self {
        Self(Cell::new(None))
    }
}

impl<T: Copy + Eq> Track<T> {
    pub fn select(&self, target: T, now: Instant, allowed: bool) -> Option<Phase> {
        let last = self.0.get();
        let start = match last {
            _ if !allowed => None,
            Some((key, time)) if key == target => time,
            Some(_) => Some(now),
            None => None, // don't animate the initial workspace
        };
        self.0.set(Some((target, start)));
        sample(start?, now, 165)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_quick_change_replaces_the_previous_target_and_stops() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let row = Track::default();
        assert_eq!(row.select("素材", t, true), None);
        let start = row.select("FX", at(10), true).unwrap();
        assert_eq!(
            start,
            Phase {
                travel: 0.,
                opacity: 1.
            }
        );
        let middle = row.select("FX", at(90), true).unwrap();
        assert!(middle.travel > 0.5 && middle.opacity > 0.5);
        assert_eq!(row.select("声音", at(95), true), Some(start));
        assert_eq!(row.select("声音", at(260), true), None);
        assert_eq!(row.select("声音", at(30000), true), None);
    }

    #[test]
    fn cancelling_or_replacing_a_locked_target_never_replays_on_return() {
        let t = Instant::now();
        let row = Track::default();
        row.select(1, t, true);
        assert!(row.select(2, t, true).is_some());
        assert_eq!(row.select(2, t, false), None);
        assert_eq!(row.select(2, t, true), None);
        assert_eq!(row.select(3, t, false), None);
        assert_eq!(row.select(3, t, true), None);
        assert!(row.select(1, t, true).is_some());
    }

    #[test]
    fn short_motion_neither_overshoots_nor_depends_on_paint_rate() {
        let t = Instant::now();
        for ms in [95u16, 165] {
            let mut previous = Phase {
                travel: 0.,
                opacity: 1.,
            };
            for frame in 0..ms {
                let at = t + Duration::from_millis(u64::from(frame));
                let phase = sample(t, at, ms).unwrap();
                assert!((previous.travel..=1.).contains(&phase.travel));
                assert!((0.0..=previous.opacity).contains(&phase.opacity));
                previous = phase;
            }
            assert!(sample(t, t + Duration::from_millis(u64::from(ms)), ms).is_none());
        }
        assert!(sample(t, t, 0).is_none());
        assert!(sample(t + Duration::from_secs(1), t, 95).is_none());
    }
}
