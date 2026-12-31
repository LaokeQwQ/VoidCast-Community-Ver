//! Time without work or sound is independent of the animation clock. A
//! minimized window may get no frames for minutes. Never add up paint dt.
use super::Expression;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Idle {
    since: Option<Instant>,
    nap: Option<Instant>,
    woke: Option<Instant>,
}

impl Idle {
    const QUIET: Duration = Duration::from_secs(180);
    const COOLDOWN: Duration = Duration::from_secs(600);

    pub fn napping(&self) -> bool {
        self.nap.is_some()
    }

    pub fn activity(&mut self) {
        self.since = None;
    }

    pub fn sample(&mut self, now: Instant, busy: bool) -> Option<Expression> {
        if busy {
            self.activity();
        }
        if let Some(start) = self.nap {
            let age = now.saturating_duration_since(start);
            if self.since.is_none() || age >= Duration::from_secs(10) {
                self.nap = None;
                self.woke = Some(now);
                self.since = None;
                return Some(Expression::Wake);
            }
            return Some(if age < Duration::from_secs(2) {
                Expression::Yawn
            } else {
                Expression::Sleep
            });
        }
        if busy {
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_duration_since(since) < Self::QUIET
            || self
                .woke
                .is_some_and(|wake| now.saturating_duration_since(wake) < Self::COOLDOWN)
        {
            return None;
        }
        self.nap = Some(now);
        Some(Expression::Yawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Expression::*;

    #[test]
    fn real_elapsed_time_controls_short_naps_and_long_cooldowns() {
        let origin = Instant::now();
        let at = |s| origin + Duration::from_secs(s);
        let mut idle = Idle::default();
        assert_eq!(idle.sample(origin, false), None);
        assert_eq!(idle.sample(at(179), false), None);
        idle.activity(); // keyboard focus returned
        assert_eq!(idle.sample(at(180), false), None);
        assert_eq!(idle.sample(at(359), false), None);
        assert_eq!(idle.sample(at(360), false), Some(Yawn));
        assert_eq!(idle.sample(at(362), false), Some(Sleep));
        assert_eq!(idle.sample(at(369), false), Some(Sleep));
        assert_eq!(idle.sample(at(370), false), Some(Wake));
        assert_eq!(idle.sample(at(371), false), None);
        assert_eq!(idle.sample(at(969), false), None);
        assert_eq!(idle.sample(at(970), false), Some(Yawn));
        assert_eq!(idle.sample(at(972), false), Some(Sleep));
        idle.activity();
        assert_eq!(idle.sample(at(973), false), Some(Wake));
        for t in 974..2000 {
            assert_eq!(idle.sample(at(t), true), None);
        }
    }
}
