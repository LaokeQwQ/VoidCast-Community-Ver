//! One monotonic timeline for the footer, performance consumers and monitor.
//! A frame stall skips beats; it never stretches a bar or queues a burst of ticks.

use super::DeskBeat;
use super::follow::Anchor;
use crate::real_net_sync::TransportBeat;
use std::time::{Duration, Instant};

const MAX_OFFSET_MS: i16 = 500;
// Bound the correction of a delay expressed in beats. Even together with
// the steepest allowed source slew the output timeline stays monotonic.
const DELAY_TRIM: f64 = 0.20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Timeline {
    at: Instant,
    base: f64,
    bpm: f64,
    // Small packet timing errors are absorbed over one beat. This keeps the
    // phase monotonic near beat boundaries even when a packet is a bit late.
    slew: f64,
    // Signed beats carried over from the previous tempo, not a change to
    // either the user's millisecond calibration or the source beat counter.
    delay_carry: f64,
    rotation: u8,
    pub(super) delay_ms: i16,
}

fn tempo(value: f32) -> f64 {
    if value.is_finite() && value > 0. {
        f64::from(value.clamp(40., 240.))
    } else {
        120.
    }
}

impl Timeline {
    fn new(now: Instant, bpm: f32, phase: f32) -> Self {
        Self {
            at: now,
            base: if phase.is_finite() {
                f64::from(phase).rem_euclid(1.)
            } else {
                0.
            },
            bpm: tempo(bpm),
            slew: 0.,
            delay_carry: 0.,
            rotation: 0,
            delay_ms: 0,
        }
    }

    fn elapsed(self, now: Instant) -> f64 {
        now.saturating_duration_since(self.at).as_secs_f64() * self.bpm / 60.
    }

    fn raw(self, now: Instant) -> f64 {
        let elapsed = self.elapsed(now);
        self.base + elapsed + self.slew * elapsed.min(1.)
    }

    fn offset(self) -> f64 {
        f64::from(self.rotation) + f64::from(self.delay_ms) * self.bpm / 60_000.
    }

    fn effective_offset(self, now: Instant) -> f64 {
        if self.delay_carry == 0. {
            return self.offset();
        }
        let left = (self.delay_carry.abs() - self.elapsed(now) * DELAY_TRIM).max(0.);
        self.offset() - left.copysign(self.delay_carry)
    }

    fn position(self, now: Instant) -> f64 {
        self.raw(now) - self.effective_offset(now)
    }

    fn reanchor(&mut self, now: Instant, rate: f64) {
        // At a rate change the same number of milliseconds is a different
        // fraction of a beat. Applying that difference instantly could cross
        // a deadline again (or jump over it). Carry only the unapplied part
        // when the next anchor arrives before this adjustment finishes.
        let offset = self.effective_offset(now);
        self.at = now;
        self.bpm = rate;
        self.delay_carry = self.offset() - offset;
    }

    pub(super) fn phase(self, now: Instant) -> f32 {
        // Don't round the last f64 fraction of a beat up to 1.0 in f32.
        (self.position(now).rem_euclid(1.) as f32).min(1. - f32::EPSILON)
    }

    pub(super) fn beat(self, now: Instant) -> u8 {
        self.position(now).floor().rem_euclid(4.) as u8 + 1
    }

    pub(super) fn mark_downbeat(&mut self, now: Instant) {
        // Relabel only. Never retrigger a beat or alter the measured tempo.
        self.rotation = (self.rotation + self.beat(now) - 1) % 4;
    }

    pub(super) fn nudge(&mut self, millis: i16) {
        let next = self
            .delay_ms
            .saturating_add(millis)
            .clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
        if next != self.delay_ms {
            self.delay_ms = next;
            self.delay_carry = 0.;
        }
    }

    pub(super) fn clear(&mut self) {
        self.rotation = 0;
        self.delay_ms = 0;
        self.delay_carry = 0.;
    }

    /// Invert the same piecewise-linear clock the UI reads. Recompute deadlines
    /// from the anchor rather than adding rounded intervals or frame deltas.
    pub(super) fn next_tick(self, now: Instant) -> (Instant, bool) {
        let next = self.position(now).floor() + 1.;
        let distance = next + self.offset() - self.base;
        // Invert the source's one-beat slew first. If that crossing falls
        // before the delay correction expires, invert the same two segments
        // with their shared temporary slope. No iterative deadline search.
        let inverse = |distance: f64, slope: f64| {
            if distance < slope + self.slew {
                distance / (slope + self.slew)
            } else {
                (distance - self.slew) / slope
            }
        };
        let mut elapsed = inverse(distance, 1.);
        if self.delay_carry != 0. && elapsed * DELAY_TRIM < self.delay_carry.abs() {
            elapsed = inverse(
                distance - self.delay_carry,
                1. - DELAY_TRIM.copysign(self.delay_carry),
            );
        }
        let at = self.at + Duration::from_secs_f64(elapsed.max(0.) * 60. / self.bpm);
        (at, next.rem_euclid(4.) == 0.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grid {
    Local,
    TempoOnly,
    Link,
    Stage,
    Audio,
}

struct Sample {
    at: Instant,
    grid: Grid,
    delay_ms: i16,
    index: f64,
    next: Instant,
}

pub(super) struct Clock {
    sample: Option<Sample>,
    jumped: bool,
    pub(super) line: Timeline,
    pub(super) source: Option<TransportBeat>,
    initialized: bool,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            line: Timeline::new(Instant::now(), 120., 0.),
            source: None,
            initialized: false,
            sample: None,
            jumped: false,
        }
    }
}

impl Clock {
    /// Read once after updating the clock. The previous inverse deadline
    /// covers this interval: even a continuous rate change can re-anchor the
    /// timeline at "now", so the new line cannot date a beat in the past.
    pub(super) fn desk_beat(&mut self, now: Instant, grid: Grid) -> DeskBeat {
        let line = self.line;
        let mut next = line.next_tick(now).0;
        // At a fractional tempo the inverse deadline can round down to the
        // same nanosecond, while position still rounds just below the edge.
        let probe = if next <= now {
            let after = now + Duration::from_nanos(1);
            next = line.next_tick(after).0;
            after
        } else {
            now
        };
        // Relabelling a downbeat must not emit an edge or cancel a reservation.
        let index = line.position(probe).floor() + f64::from(line.rotation);
        let jumped = std::mem::take(&mut self.jumped);
        let Some(last) = self.sample.replace(Sample {
            at: now,
            grid,
            delay_ms: line.delay_ms,
            index,
            next,
        }) else {
            // No old timeline to invalidate on the very first sample.
            return DeskBeat::Waiting;
        };
        if jumped
            || grid != last.grid
            || line.delay_ms != last.delay_ms
            || now < last.at
            || now.duration_since(last.at) > Duration::from_millis(300)
        {
            return DeskBeat::Discontinuity;
        }
        if index == last.index {
            DeskBeat::Waiting
        } else if index == last.index + 1. && last.next <= now {
            DeskBeat::Crossed(last.next)
        } else {
            // Never synthesize a catch-up beat on a skip or a correction.
            DeskBeat::Discontinuity
        }
    }

    pub(super) fn restart(&mut self, now: Instant, bpm: f32) {
        self.jumped = true;
        self.line = Timeline {
            delay_ms: self.line.delay_ms,
            rotation: self.line.rotation,
            ..Timeline::new(now, bpm, 0.)
        };
        self.source = None;
        self.initialized = true;
    }

    /// Audio identifies beats, not bar numbers. Lock to the nearest beat,
    /// preserving the operator's downbeat and signed output calibration.
    pub(super) fn audio_beat(&mut self, now: Instant, bpm: f32, anchor: Anchor) {
        let Anchor {
            onset,
            continuous,
            lead_change,
        } = anchor;
        self.update(now, bpm, 0., None);
        // Apply the full input correction before wrapping phase; otherwise
        // a 500 ms adjustment at 120 BPM would have no effect on the accent.
        let current = self.line.raw(now) + lead_change * self.line.bpm / 60.;
        let elapsed = now.saturating_duration_since(onset).as_secs_f64() * self.line.bpm / 60.;
        let error = (elapsed - current + 0.5).rem_euclid(1.) - 0.5;
        self.line.reanchor(now, self.line.bpm);
        if continuous {
            // A late input buffer must not rewind a beat or fire two clicks.
            self.line.base = current;
            self.line.slew = (error * 0.55).clamp(-0.14, 0.14);
        } else {
            self.jumped = true;
            self.line.base = current + error;
            self.line.slew = 0.;
            self.line.delay_carry = 0.;
        }
    }

    pub(super) fn tap(&mut self, now: Instant, bpm: f32, first: bool) {
        let beat = if first {
            0.
        } else {
            self.line.raw(now).round()
        };
        self.restart(now, bpm);
        self.line.base = beat;
    }

    pub(super) fn update(
        &mut self,
        now: Instant,
        bpm: f32,
        phase: f32,
        reference: Option<TransportBeat>,
    ) {
        if !self.initialized {
            self.line = Timeline::new(now, bpm, phase);
            self.initialized = true;
        }
        let current = self.line.raw(now);
        let rate = tempo(bpm);
        if rate != self.line.bpm {
            self.line.base = current;
            self.line.reanchor(now, rate);
            self.line.slew = 0.;
        }
        let previous = self.source;
        self.source = reference;
        let Some(beat) = reference.filter(|b| Some(*b) != previous) else {
            return;
        };
        let predicted = f64::from(beat.beat_in_bar - 1)
            + f64::from(beat.phase)
            + now.saturating_duration_since(beat.at).as_secs_f64() * rate / 60.;
        let error = (predicted - current + 2.).rem_euclid(4.) - 2.;
        let continuous = previous.is_some_and(|b| {
            b.player == beat.player
                && b.source_epoch == beat.source_epoch
                && b.track_id == beat.track_id
        });
        self.line.reanchor(now, rate);
        if continuous && error.abs() * 60. / rate < 0.075 {
            self.line.base = current;
            self.line.slew = error;
        } else {
            // Source changes and seeks are genuine position changes.
            self.jumped = true;
            self.line.base = current + error;
            self.line.slew = 0.;
            self.line.delay_carry = 0.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn stamp(at: Instant, beat_in_bar: u8) -> TransportBeat {
        TransportBeat {
            at,
            player: 1,
            source_epoch: 8,
            track_id: 9,
            beat_in_bar,
            phase: 0.,
        }
    }

    #[test]
    fn desk_beat_follows_monitor_delay_not_frame_or_bar_labels() {
        let t = Instant::now();
        for delay in [-90_i16, 0, 120] {
            let mut c = Clock::default();
            c.restart(t, 120.);
            c.line.nudge(delay);
            // A delayed first paint must neither fire nor cancel a new request.
            assert_eq!(c.desk_beat(t + ms(850), Grid::Local), DeskBeat::Waiting);
            c.line.mark_downbeat(t + ms(860));
            let edge = t + ms((1000 + i64::from(delay)) as u64);
            assert_eq!(c.desk_beat(edge - ms(1), Grid::Local), DeskBeat::Waiting);
            assert_eq!(
                c.desk_beat(edge + ms(8), Grid::Local),
                DeskBeat::Crossed(edge)
            );
            assert_eq!(c.desk_beat(edge + ms(9), Grid::Local), DeskBeat::Waiting);
            c.line.nudge(10);
            assert_eq!(
                c.desk_beat(edge + ms(10), Grid::Local),
                DeskBeat::Discontinuity
            );
            c.tap(edge + ms(20), 120., true);
            assert_eq!(
                c.desk_beat(edge + ms(21), Grid::Local),
                DeskBeat::Discontinuity
            );
        }
    }

    #[test]
    fn desk_beat_dates_slewed_packet_edges_and_rejects_seeks() {
        let t = Instant::now();
        for grid in [Grid::Stage, Grid::Link] {
            let mut c = Clock::default();
            c.update(t, 120., 0., Some(stamp(t, 1)));
            assert_eq!(c.desk_beat(t + ms(400), grid), DeskBeat::Waiting);
            c.update(t + ms(515), 120., 0., Some(stamp(t + ms(510), 2)));
            assert_eq!(
                c.desk_beat(t + ms(515), grid),
                DeskBeat::Crossed(t + ms(500))
            );
            let edge = c.line.next_tick(t + ms(515)).0;
            assert!(edge > t + ms(1000));
            assert_eq!(c.desk_beat(t + ms(750), grid), DeskBeat::Waiting);
            assert_eq!(c.desk_beat(edge + ms(1), grid), DeskBeat::Crossed(edge));
            let seek = t + ms(1060);
            c.update(seek, 120., 0., Some(stamp(seek, 4)));
            assert_eq!(c.desk_beat(seek, grid), DeskBeat::Discontinuity);
            let mut packet = stamp(seek + ms(1), 4);
            packet.track_id += 1;
            c.update(packet.at, 120., 0., Some(packet));
            assert_eq!(c.desk_beat(packet.at, grid), DeskBeat::Discontinuity);
            c.update(seek + ms(2), 120., 0., None);
            assert_eq!(
                c.desk_beat(seek + ms(2), Grid::TempoOnly),
                DeskBeat::Discontinuity
            );
        }
    }

    #[test]
    fn desk_beat_holds_audio_grid_between_onsets_and_never_catches_up() {
        let t = Instant::now();
        let mut c = Clock::default();
        c.update(t, 120., 0., None);
        assert_eq!(c.desk_beat(t, Grid::Local), DeskBeat::Waiting);
        let first = Anchor {
            onset: t + ms(50),
            continuous: false,
            lead_change: 0.,
        };
        c.audio_beat(t + ms(70), 120., first);
        assert_eq!(
            c.desk_beat(t + ms(70), Grid::Audio),
            DeskBeat::Discontinuity
        );
        c.update(t + ms(300), 120., 0., None);
        assert_eq!(c.desk_beat(t + ms(300), Grid::Audio), DeskBeat::Waiting);
        c.audio_beat(
            t + ms(570),
            130.,
            Anchor {
                onset: t + ms(555),
                continuous: true,
                lead_change: 0.,
            },
        );
        assert_eq!(
            c.desk_beat(t + ms(570), Grid::Audio),
            DeskBeat::Crossed(t + ms(550))
        );
        c.audio_beat(
            t + ms(580),
            130.,
            Anchor {
                lead_change: 0.01,
                ..first
            },
        );
        assert_eq!(
            c.desk_beat(t + ms(580), Grid::Audio),
            DeskBeat::Discontinuity
        );
        assert_eq!(
            c.desk_beat(t + ms(881), Grid::Audio),
            DeskBeat::Discontinuity
        );
        assert_eq!(c.desk_beat(t + ms(882), Grid::Audio), DeskBeat::Waiting);
        assert_eq!(
            c.desk_beat(t + ms(883), Grid::Local),
            DeskBeat::Discontinuity
        );
        c.restart(t + ms(900), 240.);
        assert_eq!(
            c.desk_beat(t + ms(1120), Grid::Local),
            DeskBeat::Discontinuity
        );
        // Even less than 300 ms can span two edges at the top of the tempo range.
        assert_eq!(
            c.desk_beat(t + ms(1405), Grid::Local),
            DeskBeat::Discontinuity
        );
    }

    #[test]
    fn long_frame_stalls_do_not_change_the_grid_or_replay_missed_beats() {
        let start = Instant::now();
        let mut clock = Clock::default();
        clock.update(start, 120., 0., None);
        clock.update(start + ms(7_125), 120., 0.1, None);
        assert_eq!(clock.line.beat(start + ms(7_125)), 3);
        assert_eq!(clock.line.phase(start + ms(7_125)), 0.25);
        assert_eq!(
            clock.line.next_tick(start + ms(7_125)),
            (start + ms(7_500), false)
        );
        assert_eq!(
            clock.line.next_tick(start + ms(7_500)),
            (start + ms(8_000), true)
        );
        clock.update(start + ms(7_125), 60., 0., None);
        assert_eq!(
            clock.line.next_tick(start + ms(7_125)),
            (start + ms(7_875), false)
        );
        clock.restart(start + ms(7_700), 120.);
        assert_eq!(clock.line.beat(start + ms(7_700)), 1);
        assert_eq!(clock.line.phase(start + ms(7_700)), 0.);
    }

    #[test]
    fn first_beat_relabels_without_retiming_and_signed_delay_wraps_bars() {
        let t = Instant::now();
        let mut line = Timeline::new(t, 120., 0.);
        line.mark_downbeat(t + ms(1_125));
        assert_eq!(line.beat(t + ms(1_125)), 1);
        assert_eq!(line.phase(t + ms(1_125)), 0.25);
        line.nudge(100);
        assert_eq!(line.beat(t + ms(1_000)), 4);
        assert_eq!(line.next_tick(t + ms(1_000)), (t + ms(1_100), true));
        line.nudge(-200);
        assert_eq!(line.next_tick(t + ms(800)), (t + ms(900), true));
        assert_eq!(line.beat(t + ms(910)), 1);
        line.nudge(i16::MAX);
        assert_eq!(line.delay_ms, 500);
        line.nudge(i16::MIN);
        assert_eq!(line.delay_ms, -500);
        line.clear();
        assert_eq!(line, Timeline::new(t, 120., 0.));
    }

    #[test]
    fn audio_deadlines_and_visual_beats_agree_for_fractional_tempos_and_signed_offsets() {
        let start = Instant::now();
        for bpm in [40., 73.25, 127.6, 174., 239.9, 240.] {
            for delay in [-500, -87, 0, 159, 500] {
                let mut line = Timeline::new(start, bpm, 0.6);
                line.nudge(delay);
                line.mark_downbeat(start + ms(145));
                let mut now = start + ms(145);
                for n in 0..128 {
                    let (at, accent) = line.next_tick(now);
                    assert!(at >= now);
                    let heard = at + Duration::from_micros(1);
                    assert!(line.phase(heard) < 0.00001);
                    assert_eq!(line.beat(heard), (n + 1) % 4 + 1);
                    assert_eq!(accent, line.beat(heard) == 1);
                    now = heard;
                }
            }
        }
    }

    #[test]
    fn packet_timestamp_not_frame_time_and_jitter_never_reverses_phase() {
        let t = Instant::now();
        let mut clock = Clock::default();
        let first = stamp(t, 4);
        clock.update(t + ms(125), 120., 0., Some(first));
        assert_eq!(clock.line.beat(t + ms(125)), 4);
        assert_eq!(clock.line.phase(t + ms(125)), 0.25);
        assert_eq!(clock.line.next_tick(t + ms(125)), (t + ms(500), true));
        let late = stamp(t + ms(510), 1);
        clock.update(t + ms(510), 120., 0., Some(late));
        assert_eq!(clock.line.beat(t + ms(510)), 1);
        assert!(clock.line.phase(t + ms(510)) > 0.01);
        let expected = clock.line.next_tick(t + ms(510));
        assert!(expected.0 > t + ms(1005) && expected.0 <= t + ms(1010));
        assert!(!expected.1);
        clock.update(t + ms(700), 120., 0., Some(late));
        assert_eq!(clock.line.next_tick(t + ms(700)), expected);
        clock.update(t + ms(750), 120., 0., None);
        assert_eq!(clock.line.next_tick(t + ms(750)), expected);
        let seek = stamp(t + ms(815), 2);
        clock.update(t + ms(815), 120., 0., Some(seek));
        assert_eq!(clock.line.beat(t + ms(815)), 2);
        assert_eq!(clock.line.phase(t + ms(815)), 0.);
    }

    #[test]
    fn a_rate_change_cannot_repeat_the_beat_just_heard_with_signed_delay() {
        let t = Instant::now();
        for (delay, bpm) in [(500, 144.), (-500, 96.)] {
            let mut c = Clock::default();
            c.restart(t, 120.);
            c.line.nudge(delay);
            assert_eq!(c.desk_beat(t + ms(300), Grid::Audio), DeskBeat::Waiting);
            assert_eq!(
                c.desk_beat(t + ms(505), Grid::Audio),
                DeskBeat::Crossed(t + ms(500))
            );
            let now = t + ms(520);
            let before = c.line.position(now);
            c.audio_beat(
                now,
                bpm,
                Anchor {
                    onset: t + ms(500),
                    continuous: true,
                    lead_change: 0.,
                },
            );
            assert!((c.line.position(now) - before).abs() < 1e-10);
            assert_eq!(c.desk_beat(now, Grid::Audio), DeskBeat::Waiting);
            assert_eq!(c.desk_beat(t + ms(600), Grid::Audio), DeskBeat::Waiting);
            let deadline = c.line.next_tick(now).0;
            assert!(deadline > t + ms(825));
            for n in (700..1500).step_by(100) {
                if t + ms(n) >= deadline {
                    break;
                }
                assert_eq!(c.desk_beat(t + ms(n), Grid::Audio), DeskBeat::Waiting);
            }
            assert_eq!(
                c.desk_beat(deadline + ms(1), Grid::Audio),
                DeskBeat::Crossed(deadline)
            );
        }
    }

    #[test]
    fn a_ramp_preserves_output_position_and_the_inverse_deadline_through_both_slews() {
        let t = Instant::now();
        for delay in [-500, -21, 0, 37, 500] {
            let mut c = Clock::default();
            c.restart(t, 120.);
            c.line.nudge(delay);
            for (i, bpm) in [144., 136.3, 85., 86.25, 181.3, 240., 40., 131.]
                .into_iter()
                .enumerate()
            {
                let now = t + ms(480 + i as u64 * 167);
                let position = c.line.position(now);
                let raw = c.line.raw(now);
                c.audio_beat(
                    now,
                    bpm,
                    Anchor {
                        onset: now - ms(41),
                        continuous: true,
                        lead_change: 0.,
                    },
                );
                assert!((c.line.position(now) - position).abs() < 1e-10);
                assert_eq!(c.line.raw(now), raw);
                for n in [0, 50, 200, 450, 1100, 3600, 11000] {
                    let probe = now + ms(n);
                    let (at, accent) = c.line.next_tick(probe);
                    let target = c.line.position(probe).floor() + 1.;
                    assert!(at > probe);
                    assert!((c.line.position(at) - target).abs() < 1e-7);
                    assert_eq!(accent, target.rem_euclid(4.) == 0.);
                    assert!(c.line.position(at - Duration::from_micros(1)) < target);
                    assert!(c.line.position(at + Duration::from_micros(1)) > target);
                }
            }
            assert_eq!(c.line.effective_offset(t + ms(20000)), c.line.offset());
        }
    }

    #[test]
    fn a_manual_calibration_or_transport_jump_cancels_outstanding_delay_trim() {
        let t = Instant::now();
        for kind in 0..4 {
            let mut c = Clock::default();
            c.restart(t, 120.);
            c.line.nudge(250);
            let now = t + ms(480);
            let old = c.line.position(now);
            c.update(now, 144., 0., None);
            assert!((c.line.position(now) - old).abs() < 1e-10);
            assert!(c.line.delay_carry.abs() > 0.);
            match kind {
                0 => c.line.nudge(-5),
                1 => c.line.clear(),
                2 => c.tap(now, 144., true),
                _ => c.audio_beat(
                    now,
                    112.,
                    Anchor {
                        onset: now,
                        continuous: false,
                        lead_change: 0.,
                    },
                ),
            }
            assert_eq!(c.line.delay_carry, 0.);
        }
    }

    #[test]
    fn audio_uses_onset_time_without_losing_downbeat_or_delay() {
        let t = Instant::now();
        let mut c = Clock::default();
        c.restart(t, 120.);
        c.line.mark_downbeat(t + ms(1125));
        c.line.nudge(10);
        c.audio_beat(
            t + ms(1140),
            120.,
            Anchor {
                onset: t + ms(1050),
                continuous: false,
                lead_change: 0.,
            },
        );
        assert_eq!(c.line.beat(t + ms(1140)), 1);
        assert!((c.line.phase(t + ms(1140)) - 0.16).abs() < 0.0001);
        assert_eq!(c.line.next_tick(t + ms(1140)), (t + ms(1560), false));
        let before = c.line.raw(t + ms(1630));
        c.audio_beat(
            t + ms(1630),
            130.,
            Anchor {
                onset: t + ms(1520),
                continuous: true,
                lead_change: 0.,
            },
        );
        assert_eq!(c.line.raw(t + ms(1630)), before);
        assert!(c.line.raw(t + ms(1631)) > before);
        let deadline = c.line.next_tick(t + ms(1630)).0;
        assert!(deadline > t + ms(1900) && deadline < t + ms(2100));
    }

    #[test]
    fn tapping_advances_the_bar_instead_of_repeating_the_accent() {
        let t = Instant::now();
        let mut c = Clock::default();
        c.update(t, 120., 0., Some(stamp(t, 3)));
        for i in 0..=8 {
            let at = t + ms(500 * i);
            c.tap(at, 120., i == 0);
            assert_eq!(c.line.beat(at), (i % 4 + 1) as u8);
            assert!(c.source.is_none());
        }
    }

    #[test]
    fn input_latency_moves_the_accent_by_a_whole_beat_without_changing_output_offset() {
        let t = Instant::now();
        let mut c = Clock::default();
        c.restart(t, 120.);
        c.line.nudge(10);
        c.audio_beat(
            t + ms(1050),
            120.,
            Anchor {
                onset: t + ms(500),
                continuous: false,
                lead_change: 0.5,
            },
        );
        assert_eq!(c.line.beat(t + ms(1050)), 4);
        assert_eq!(c.line.next_tick(t + ms(1050)), (t + ms(1510), true));
        assert_eq!(c.line.delay_ms, 10);
    }
}
