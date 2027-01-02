//! A one-shot picture lease, not a playable transport. No implicit time
//! zero; only a frame accepted by this preview may unlock the audio clock.
use std::time::{Duration, Instant};

pub(super) const MAX_MS: u32 = 12_000;
pub(super) const STARTUP: Duration = Duration::from_secs(4);
const TICK_LIMIT: Duration = Duration::from_millis(96);
const REPLY_LIMIT: u32 = 90;
// Preview requests are spaced 84 ms apart (170 ms under load). A timely
// reply is required even though UI heartbeats run more often than that.
const PICTURE_LIMIT: u32 = 245;
const PACKET_LIMIT: Duration = Duration::from_millis(35);
const QUEUE_MS: usize = 28;

#[derive(Clone, Copy, Debug)]
pub(super) struct Pulse {
    at: Instant,
    first: Instant,
    shown: u32,
}

#[derive(Default)]
pub(super) struct Lease(Option<Pulse>);

impl Lease {
    pub(super) fn renew(
        &mut self,
        at: Instant,
        first: Instant,
        elapsed_ms: u32,
        shown: Option<u32>,
    ) -> Result<Pulse, ()> {
        let elapsed = at.checked_duration_since(first).ok_or(())?.as_millis();
        let elapsed = u32::try_from(elapsed).map_err(|_| ())?;
        if elapsed != elapsed_ms || elapsed >= MAX_MS {
            return Err(());
        }
        if let Some(prev) = self.0 {
            if prev.first != first || at.checked_duration_since(prev.at).ok_or(())? >= TICK_LIMIT {
                return Err(());
            }
        } else if at != first || shown != Some(0) {
            return Err(());
        }
        let picture = match shown {
            Some(ms) => {
                if elapsed.checked_sub(ms).ok_or(())? > REPLY_LIMIT
                    || self.0.is_some_and(|p| ms < p.shown)
                {
                    return Err(());
                }
                ms
            }
            None => self.0.ok_or(())?.shown,
        };
        if elapsed.saturating_sub(picture) >= PICTURE_LIMIT {
            return Err(());
        }
        let pulse = Pulse {
            at,
            first,
            shown: picture,
        };
        self.0 = Some(pulse);
        Ok(pulse)
    }
}

impl Pulse {
    // Include the portion of audio already queued at the device when
    // calculating the next sample. Never stretch a stale picture lease.
    pub(super) fn packet(
        self,
        now: Instant,
        rate: u32,
        room: usize,
        queued: usize,
    ) -> Result<(Duration, usize), ()> {
        if !(8_000..=192_000).contains(&rate)
            || now.checked_duration_since(self.at).ok_or(())? >= TICK_LIMIT
        {
            return Err(());
        }
        let max = rate as usize * QUEUE_MS / 1000;
        let frames = room.min(max.checked_sub(queued).ok_or(())?);
        let lead = Duration::from_secs_f64(queued as f64 / f64::from(rate));
        let pos = now.checked_duration_since(self.first).ok_or(())? + lead;
        if pos.as_millis() >= u128::from(MAX_MS)
            || pos.as_millis().saturating_sub(u128::from(self.shown)) >= u128::from(PICTURE_LIMIT)
        {
            return Err(());
        }
        Ok((pos, frames))
    }
}

pub(super) fn in_time(now: Instant, since: Instant) -> bool {
    now.checked_duration_since(since)
        .is_some_and(|gap| gap < PACKET_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    #[test]
    fn silent_until_own_first_picture_and_no_catch_up() {
        let now = Instant::now();
        let mut l = Lease::default();
        assert!(l.renew(now, now, 0, None).is_err());
        assert!(l.renew(now, now, 0, Some(1)).is_err());
        let pulse = l.renew(now, now, 0, Some(0)).unwrap();
        assert!(pulse.packet(now + ms(96), 48_000, 512, 0).is_err());
        assert!(l.renew(now + ms(96), now, 96, Some(96)).is_err());
        assert!(l.renew(now + ms(1), now + ms(1), 0, Some(0)).is_err());
    }
    #[test]
    fn a_stalled_or_late_picture_expires_even_with_fresh_ui_ticks() {
        let now = Instant::now();
        let mut l = Lease::default();
        l.renew(now, now, 0, Some(0)).unwrap();
        for n in [80, 160, 240] {
            l.renew(now + ms(n), now, n as u32, None).unwrap();
        }
        assert!(l.renew(now + ms(245), now, 245, None).is_err());
        assert!(l.renew(now + ms(245), now, 245, Some(154)).is_err());
        assert!(l.renew(now + ms(245), now, 245, Some(221)).is_ok());
        assert!(l.renew(now + ms(246), now, 246, Some(220)).is_err());
    }
    #[test]
    fn output_queue_and_transport_are_bounded() {
        let now = Instant::now();
        let p = Lease::default().renew(now, now, 0, Some(0)).unwrap();
        assert_eq!(p.packet(now + ms(5), 48_000, 8192, 480), Ok((ms(15), 864)));
        assert_eq!(p.packet(now, 192_000, usize::MAX, 0), Ok((ms(0), 5376)));
        assert!(p.packet(now, 48_000, 200, 1345).is_err());
        assert!(p.packet(now, 0, 0, 0).is_err());
        assert!(!in_time(now + ms(35), now));
        let mut l = Lease::default();
        for n in (0..12_000u32).step_by(50) {
            assert!(l.renew(now + ms(n.into()), now, n, Some(n)).is_ok());
        }
        assert!(l
            .renew(now + ms(12_000), now, 12_000, Some(12_000))
            .is_err());
    }
}
