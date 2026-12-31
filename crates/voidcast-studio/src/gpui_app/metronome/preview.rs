//! The monitor owns the endpoint on a worker. The UI renews a short lease;
//! stopping monitoring drops the sender. Never catch up by playing stale clicks.

use super::{DeskBeat, clock::Timeline, monitor};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

const RENEW: Duration = Duration::from_millis(200);
const LEASE: Duration = Duration::from_millis(900);
const LATE: Duration = Duration::from_millis(35);
const GUARD: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sound {
    pub(super) volume: u8,
    pub(super) tone: monitor::Tone,
    pub(super) channel: monitor::Channel,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            volume: 30,
            tone: monitor::Tone::Click,
            channel: monitor::Channel::Stereo,
        }
    }
}

#[derive(Clone, Copy)]
struct Plan {
    line: Timeline,
    sound: Sound,
    at: Instant,
    // Persist across renewals: the worker may drain several updates and
    // only inspect the latest one after checking the device route.
    generation: u64,
}

pub(super) struct Preview {
    tx: SyncSender<Plan>,
    last: Plan,
    ready: Receiver<()>,
    pub(super) connected: bool,
}

impl Preview {
    pub(super) fn start(device: monitor::Device, line: Timeline, sound: Sound) -> Result<Self, ()> {
        let (tx, rx) = mpsc::sync_channel(8);
        let (status, ready) = mpsc::sync_channel(1);
        let last = Plan {
            line,
            sound,
            at: Instant::now(),
            generation: 0,
        };
        std::thread::Builder::new()
            .name("metronome-monitor".into())
            .spawn(move || {
                let _ = run(device, rx, status, last);
            })
            .map_err(|_| ())?;
        Ok(Self {
            tx,
            last,
            ready,
            connected: false,
        })
    }

    pub(super) fn renew(
        &mut self,
        line: Timeline,
        sound: Sound,
        now: Instant,
        beat: DeskBeat,
    ) -> Result<(), ()> {
        match self.ready.try_recv() {
            Ok(()) => self.connected = true,
            Err(TryRecvError::Disconnected) => return Err(()),
            Err(TryRecvError::Empty) => {}
        }
        let recalibrate = beat == DeskBeat::Discontinuity;
        if recalibrate
            || self.last.line != line
            || self.last.sound != sound
            || now.saturating_duration_since(self.last.at) >= RENEW
        {
            self.last = Plan {
                line,
                sound,
                at: now,
                generation: self.last.generation.wrapping_add(u64::from(recalibrate)),
            };
            self.tx.try_send(self.last).map_err(|_| ())?;
        }
        Ok(())
    }
}

fn due(at: Instant, now: Instant, previous: Option<Instant>) -> bool {
    now >= at
        && now.duration_since(at) <= LATE
        && previous.is_none_or(|p| now.saturating_duration_since(p) >= GUARD)
}

struct Schedule {
    generation: u64,
    line: Timeline,
    next: (Instant, bool),
    last_click: Option<Instant>,
}

impl Schedule {
    fn new(plan: Plan, now: Instant) -> Self {
        Self {
            generation: plan.generation,
            line: plan.line,
            next: plan.line.next_tick(now),
            last_click: None,
        }
    }

    fn poll(&mut self, plan: Plan, now: Instant) -> Option<bool> {
        if self.generation != plan.generation {
            // The old deadline is no longer a beat, even if it just fell
            // inside LATE. Preserve the anti-double-tap guard across grids.
            self.generation = plan.generation;
            self.line = plan.line;
            self.next = self.line.next_tick(now + Duration::from_nanos(1));
            return None;
        }
        if self.line != plan.line {
            self.line = plan.line;
            // Continuous audio anchors can arrive exactly on the deadline.
            // The old timeline still owns a crossing that already happened.
            if now < self.next.0 {
                self.next = self.line.next_tick(now);
            }
        }
        let (at, accent) = self.next;
        if now < at {
            return None;
        }
        // Advance exactly once, even for a late or suppressed tick.
        self.next = self.line.next_tick(now + Duration::from_micros(1));
        if !due(at, now, self.last_click) {
            return None;
        }
        self.last_click = Some(now);
        Some(accent)
    }
}

fn run(
    device: monitor::Device,
    rx: Receiver<Plan>,
    status: SyncSender<()>,
    mut plan: Plan,
) -> Result<(), ()> {
    let mut output = monitor::Output::open(&device)?;
    status.send(()).map_err(|_| ())?;
    let mut check_at = Instant::now() + RENEW;
    let mut schedule = Schedule::new(plan, Instant::now());
    loop {
        // Drain at most a bounded queue and notice closure before any playback.
        loop {
            match rx.try_recv() {
                Ok(update) => plan = update,
                Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        let now = Instant::now();
        let expires = plan.at + LEASE;
        if now >= expires {
            return Err(());
        }
        if now >= check_at {
            output.check_route()?;
            check_at = Instant::now() + RENEW;
            // The endpoint query could have blocked; first recheck cancellation.
            continue;
        }
        if let Some(accent) = schedule.poll(plan, now) {
            let Sound {
                volume,
                tone,
                channel,
            } = plan.sound;
            output.click(accent, volume, tone, channel)?;
        }
        let wait = expires
            .min(schedule.next.0)
            .min(check_at)
            .saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(update) => plan = update,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{clock::Clock, follow::Anchor};
    use super::*;

    fn plan(t: Instant, line: Timeline) -> Plan {
        Plan {
            at: t,
            line,
            sound: Sound::default(),
            generation: 0,
        }
    }

    #[test]
    fn coalesced_renewals_do_not_resurrect_a_cancelled_deadline() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        clock.restart(t, 120.);
        let first = plan(t, clock.line);
        let mut schedule = Schedule::new(first, t);
        assert_eq!(schedule.next.0, t + ms(500));

        // A device check stalls the reader while calibration and another
        // ordinary update queue. It will only see the last plan.
        let (tx, rx) = mpsc::sync_channel(8);
        let (_status, ready) = mpsc::sync_channel(1);
        let mut preview = Preview {
            tx,
            last: first,
            ready,
            connected: true,
        };
        clock.line.nudge(100);
        preview
            .renew(
                clock.line,
                first.sound,
                t + ms(490),
                DeskBeat::Discontinuity,
            )
            .unwrap();
        clock.audio_beat(
            t + ms(500),
            120.,
            Anchor {
                onset: t + ms(500),
                continuous: true,
                lead_change: 0.,
            },
        );
        preview
            .renew(clock.line, first.sound, t + ms(500), DeskBeat::Waiting)
            .unwrap();
        let reset = rx.try_recv().unwrap();
        let latest = rx.try_recv().unwrap();
        assert_eq!((reset.generation, latest.generation), (1, 1));
        assert_eq!(schedule.poll(latest, t + ms(505)), None);
        assert_eq!(schedule.next.0, t + ms(600));
        assert!(schedule.poll(latest, t + ms(600)).is_some());
        assert_eq!(schedule.poll(latest, t + ms(601)), None);
    }

    #[test]
    fn continuous_audio_reanchoring_at_the_deadline_never_skips_or_reenters() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        clock.restart(t, 120.);
        let first = plan(t, clock.line);
        let mut schedule = Schedule::new(first, t);
        let (tx, rx) = mpsc::sync_channel(8);
        let (_status, ready) = mpsc::sync_channel(1);
        let mut preview = Preview {
            tx,
            last: first,
            ready,
            connected: true,
        };
        for n in 1..=32 {
            let at = t + ms(500 * n);
            let now = at + ms(if n % 2 == 0 { 0 } else { 8 });
            clock.audio_beat(
                now,
                120.,
                Anchor {
                    onset: at,
                    continuous: true,
                    lead_change: 0.,
                },
            );
            preview
                .renew(clock.line, first.sound, now, DeskBeat::Crossed(at))
                .unwrap();
            let update = rx.try_recv().unwrap();
            assert_eq!(update.generation, 0);
            assert_eq!(schedule.poll(update, now), Some(n % 4 == 0));
            assert_eq!(schedule.poll(update, now), None);
            assert_eq!(schedule.poll(update, now + ms(1)), None);
        }
    }

    #[test]
    fn a_jump_with_an_identical_line_still_resets_and_keeps_the_click_guard() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        clock.restart(t, 120.);
        let first = plan(t, clock.line);
        let mut schedule = Schedule::new(first, t);
        assert!(schedule.poll(first, t + ms(500)).is_some());
        let (tx, rx) = mpsc::sync_channel(8);
        let (_status, ready) = mpsc::sync_channel(1);
        let last = Plan {
            at: t + ms(500),
            ..first
        };
        let mut preview = Preview {
            tx,
            last,
            ready,
            connected: true,
        };
        preview
            .renew(
                first.line,
                first.sound,
                t + ms(501),
                DeskBeat::Discontinuity,
            )
            .unwrap();
        let jump = rx.try_recv().unwrap();
        assert_eq!(jump.generation, 1);
        clock.line.nudge(90);
        let moved = Plan {
            line: clock.line,
            ..jump
        };
        assert_eq!(schedule.poll(moved, t + ms(510)), None);
        assert_eq!(schedule.poll(moved, t + ms(590)), None);
        assert!(schedule.poll(moved, t + ms(1_090)).is_some());
    }

    #[test]
    fn drop_late_or_duplicate_ticks_instead_of_bursting() {
        let t = Instant::now();
        assert!(!due(t + GUARD, t, None));
        assert!(due(t, t + LATE, None));
        assert!(!due(t, t + LEASE, None));
        assert!(!due(t + LATE, t + LATE, Some(t)));
        assert!(due(t + GUARD, t + GUARD, Some(t)));
    }
}
