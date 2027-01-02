//! Read the native sample grid directly. Only event-only inputs need the
//! asynchronous fallback. Neither path retains PCM or owns the transport.

use super::estimate::{Estimate, Tracker};
use crate::preferences::AudioInputSource;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};
use std::time::{Duration, Instant};
use voidcast_native::audio_analysis::AudioFeatures;

// Default validity of event-only inputs and upper bound on scheduling
// jitter. Native PCM snapshots carry their own per-period validity.
const MAX_AGE: Duration = Duration::from_millis(750);

struct Sample {
    epoch: u64,
    raw: AudioFeatures,
    captured: Instant,
    preferred: f32,
}

#[derive(Clone, Copy)]
struct Reading {
    beat: Estimate,
    onset: Instant,
}

fn samples(frames: u64, hz: u32) -> Duration {
    Duration::from_secs_f64(frames as f64 / f64::from(hz))
}

impl Sample {
    fn reading(&self, beat: Estimate) -> Option<Reading> {
        Reading::from_snapshot(&self.raw, self.captured, beat)
    }
}

impl Reading {
    fn from_snapshot(raw: &AudioFeatures, captured: Instant, beat: Estimate) -> Option<Self> {
        let hz = raw.music.sample_rate;
        if !(8_000..=192_000).contains(&hz)
            || !(40.0..=240.0).contains(&beat.bpm)
            || !(0.0..=1.0).contains(&beat.confidence)
            || beat.confidence == 0.0
            || beat.frame == 0
        {
            return None;
        }
        let age = raw.frames_processed.checked_sub(beat.frame)?;
        if age > u64::from(hz) * 4 {
            return None;
        }
        Some(Reading {
            beat,
            onset: captured.checked_sub(samples(age, hz))?,
        })
    }
}

/// Host time of the end of a PCM block. Arrival timestamps include the
/// endpoint's buffering; they are not an independent beat detector.
#[derive(Clone, Copy)]
struct SampleClock {
    frame: u64,
    captured: Instant,
    mapped: Instant,
    ttl: Duration,
}

impl SampleClock {
    fn new(frame: u64, captured: Instant, ttl: Duration) -> Self {
        Self {
            frame,
            captured,
            mapped: captured,
            ttl,
        }
    }

    fn project(self, frame: u64, captured: Instant, hz: u32, ttl: Duration) -> Option<Self> {
        let delta = frame.checked_sub(self.frame)?;
        if delta == 0 {
            // A repaint or a retimestamped copy cannot extend this block's life.
            return Some(self);
        }
        let gap = captured.checked_duration_since(self.captured)?;
        let span = samples(delta, hz);
        // A single JACK period can exceed both ordinary gap limits. Allow
        // that period, but keep the arrival-vs-PCM skew check below strict.
        if gap >= (MAX_AGE * 2).max(ttl) || span > Duration::from_secs(2).max(ttl) {
            return None;
        }
        let predicted = self.mapped.checked_add(span)?;
        let error = if captured >= predicted {
            captured.duration_since(predicted)
        } else {
            predicted.duration_since(captured)
        };
        if error >= MAX_AGE {
            return None;
        }
        // Advance by PCM frames even if several callbacks are delivered
        // together. Correct long-term clock skew slowly (at most 1.5 ms/s).
        // All source latency compensation stays in drive(), exactly once.
        let trim = error
            .mul_f64(span.as_secs_f64().min(1.) * 0.5)
            .min(span.mul_f64(0.0015));
        let mapped = if captured >= predicted {
            predicted.checked_add(trim)?
        } else {
            predicted.checked_sub(trim)?
        };
        Some(Self {
            frame,
            captured,
            mapped,
            ttl,
        })
    }
}

struct NativeGrid {
    clock: SampleClock,
    tracker: Tracker,
    // Only an explicit "no pulse" from an advancing native input is a
    // breakdown. A broken or stalled stream must release the transport.
    no_pulse: bool,
}

struct ResultFrame {
    epoch: u64,
    captured: Instant,
    reading: Option<Reading>,
}

#[derive(Default)]
enum Worker {
    #[default]
    Idle,
    Ready(SyncSender<Sample>, Receiver<ResultFrame>),
    Failed,
}

impl Worker {
    fn start() -> Self {
        let (tx, input) = sync_channel::<Sample>(1);
        let (output, rx) = sync_channel(1);
        let spawn = std::thread::Builder::new()
            .name("metronome-tempo".into())
            .spawn(move || {
                let mut epoch = 0;
                let mut tracker = Tracker::default();
                while let Ok(sample) = input.recv() {
                    if sample.epoch != epoch {
                        epoch = sample.epoch;
                        tracker = Tracker::default();
                    }
                    let reading = tracker
                        .update(&sample.raw, sample.preferred)
                        .and_then(|beat| sample.reading(beat));
                    let message = ResultFrame {
                        epoch,
                        captured: sample.captured,
                        reading,
                    };
                    if let Err(TrySendError::Disconnected(_)) = output.try_send(message) {
                        break;
                    }
                }
            });
        if spawn.is_ok() {
            Self::Ready(tx, rx)
        } else {
            Self::Failed
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    pub(super) onset: Instant,
    pub(super) continuous: bool,
    pub(super) lead_change: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Rate {
    Half,
    #[default]
    Normal,
    Double,
}

impl Rate {
    pub(super) fn apply(self, detected: f32) -> Option<f32> {
        let bpm = match self {
            Self::Half => detected * 0.5,
            Self::Normal => detected,
            Self::Double => detected * 2.,
        };
        ((40.0..=240.0).contains(&detected) && (40.0..=240.0).contains(&bpm)).then_some(bpm)
    }
}

// A control rendered before a device switch must not affect the new input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    epoch: u64,
    enabled: bool,
    rate: Rate,
}

struct Lock {
    local: f32,
    applied: f32,
    target: Target,
    // None while coasting. Keep the speed and the user's original tempo,
    // never the phase or half-time parity of a pulse before a breakdown.
    anchor: Option<Reading>,
}

impl Lock {
    fn select(&self, reading: Reading, hz: u32) -> Reading {
        let Some(previous) = self.anchor else {
            return reading;
        };
        if reading.beat.frame <= previous.beat.frame {
            return previous;
        }
        if self.target.rate == Rate::Half {
            // Measure in PCM frames, not paints or worker replies. An update
            // may repeat a beat or skip one entirely. Keep the same parity
            // through both, including when calibrating on a skipped pulse.
            let delta = reading.beat.frame - previous.beat.frame;
            let mean = (f64::from(previous.beat.bpm) + f64::from(reading.beat.bpm)) * 0.5;
            let pulses = (delta as f64 * mean / (60. * f64::from(hz))).round() as u64;
            if pulses == 0 || !pulses.is_multiple_of(2) {
                return previous;
            }
        }
        // The double-time midpoint belongs to the monotonic timeline, not
        // to a second synthetic onset in the input stream.
        reading
    }
}

#[derive(Default)]
pub(super) struct Follow {
    pub(super) enabled: bool,
    pub(super) rate: Rate,
    pub(super) sample_rate: Option<u32>,
    pub(super) input_delay_samples: u32,
    source: Option<AudioInputSource>,
    worker: Worker,
    native: Option<NativeGrid>,
    epoch: u64,
    submitted: u64,
    received: Option<Instant>,
    reading: Option<Reading>,
    lock: Option<Lock>,
    // The timeline retains its calibrated phase across a breakdown. Applying
    // the entire offset again on reacquisition would rotate the accent.
    applied_delay: u32,
    // BPM while armed but not yet locked. An explicit desk edit in this
    // interval also cancels following; a late analysis result must not win.
    waiting_bpm: Option<f32>,
}

impl Follow {
    pub(super) fn locked(&self) -> bool {
        self.enabled
            && self.reading.is_some()
            && self
                .lock
                .as_ref()
                .is_some_and(|lock| lock.target == self.target() && lock.anchor.is_some())
    }

    pub(super) fn holding(&self) -> bool {
        self.enabled
            && self.reading.is_none()
            && self.native.as_ref().is_some_and(|grid| grid.no_pulse)
            && self
                .lock
                .as_ref()
                .is_some_and(|lock| lock.target == self.target() && lock.anchor.is_none())
    }

    pub(super) fn drives_clock(&self) -> bool {
        self.locked() || self.holding()
    }

    pub(super) fn target(&self) -> Target {
        Target {
            epoch: self.epoch,
            enabled: self.enabled,
            rate: self.rate,
        }
    }

    pub(super) fn toggle(&mut self, target: Target) -> bool {
        if target != self.target()
            || (!self.enabled && (self.sample_rate.is_none() || self.unavailable()))
        {
            return false;
        }
        self.enabled = !self.enabled;
        self.rate = Rate::Normal;
        // drive() retains ownership of the saved local tempo until it has
        // checked for a simultaneous manual edit or external clock takeover.
        true
    }

    pub(super) fn local_target(
        &self,
        source: Option<&AudioInputSource>,
        bpm: f32,
    ) -> Option<Target> {
        (self.enabled
            && source.is_some()
            && self.source.as_ref() == source
            && self.sample_rate.is_some()
            && !self.unavailable()
            && self.owned_bpm() == Some(bpm))
        .then(|| self.target())
    }

    pub(super) fn supports(&self, rate: Rate) -> bool {
        // There is no measured value to multiply while the grid free-runs.
        // Leaving follow remains available, including from a held ½ or 2×.
        if self.holding() {
            return rate == self.rate;
        }
        rate == Rate::Normal
            || self
                .available_bpm()
                .and_then(|bpm| rate.apply(bpm))
                .is_some()
    }

    pub(super) fn select_rate(&mut self, target: Target, rate: Rate) -> bool {
        if !self.enabled || target != self.target() || self.rate == rate || !self.supports(rate) {
            return false;
        }
        self.rate = rate;
        true
    }

    fn owned_bpm(&self) -> Option<f32> {
        self.lock
            .as_ref()
            .map(|lock| lock.applied)
            .or(self.waiting_bpm)
    }

    pub(super) fn available_bpm(&self) -> Option<f32> {
        self.reading.map(|r| r.beat.bpm)
    }

    pub(super) fn unavailable(&self) -> bool {
        self.native.is_none() && matches!(self.worker, Worker::Failed)
    }

    pub(super) fn adjust_samples(&mut self, amount: i32) {
        // Never assume the requested rate equals the driver's actual rate.
        if let Some(hz) = self.sample_rate {
            self.input_delay_samples = self
                .input_delay_samples
                .saturating_add_signed(amount)
                .min(hz);
        }
    }

    #[cfg(test)]
    pub(super) fn delay_ms(&self) -> Option<f64> {
        self.sample_rate
            .map(|hz| samples(u64::from(self.input_delay_samples), hz).as_secs_f64() * 1000.)
    }

    pub(super) fn manual(&mut self) {
        self.enabled = false;
        self.rate = Rate::Normal;
        self.lock = None;
        self.applied_delay = 0;
        self.waiting_bpm = None;
    }

    fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.submitted = 0;
        self.received = None;
        self.reading = None;
        self.native = None;
        self.sample_rate = None;
    }

    fn publish(current: &mut Option<Reading>, reading: Option<Reading>) {
        *current = reading.map(|mut result| {
            // Repeated snapshots hold one timestamped event. Do not move it
            // to a later delivery time, even during an input delay edit.
            if let Some(previous) = current.filter(|r| r.beat.frame == result.beat.frame) {
                result.onset = previous.onset;
            }
            result
        });
    }

    fn observe_grid(
        &mut self,
        now: Instant,
        raw: &AudioFeatures,
        captured: Instant,
        ttl: Duration,
        preferred: f32,
    ) {
        let frame = raw.frames_processed;
        let hz = raw.music.sample_rate;
        let clock = self
            .native
            .as_ref()
            .and_then(|grid| grid.clock.project(frame, captured, hz, ttl));
        if self.native.is_some() && clock.is_none() {
            // A gap changes the time base, not the physical input or the
            // operator's delay setting. Force a non-continuous reacquisition.
            self.invalidate();
            self.sample_rate = Some(hz);
        }
        let clock = clock.unwrap_or_else(|| SampleClock::new(frame, captured, ttl));
        if now.saturating_duration_since(clock.captured) >= clock.ttl {
            // Retain the last counter so a repeated packet with a fresh UI
            // timestamp cannot become a new stream on the next poll.
            if let Some(grid) = &mut self.native {
                grid.no_pulse = false;
            }
            self.reading = None;
            return;
        }
        let grid = self.native.get_or_insert_with(|| NativeGrid {
            clock,
            tracker: Tracker::default(),
            no_pulse: false,
        });
        grid.no_pulse = raw.tempo_frame == Some(0)
            && raw.bpm.is_none()
            && raw.tempo_confidence == 0.
            && (frame > grid.clock.frame || grid.no_pulse);
        grid.clock = clock;
        self.submitted = frame;
        // The native analyzer has already done the DSP. Tracker's Some(_)
        // branch is a constant-time validity check, including immediate loss
        // of lock on Some(0); never wait for or merge a legacy worker reply.
        let reading = grid
            .tracker
            .update(raw, preferred)
            .and_then(|beat| Reading::from_snapshot(raw, clock.mapped, beat));
        Self::publish(&mut self.reading, reading);
    }

    pub(super) fn observe(
        &mut self,
        now: Instant,
        source: Option<&AudioInputSource>,
        sample: Option<(AudioFeatures, Instant, Duration)>,
        preferred: f32,
    ) {
        if self.source.as_ref() != source {
            self.source = source.cloned();
            self.enabled = false;
            self.rate = Rate::Normal;
            self.input_delay_samples = 0;
            self.applied_delay = 0;
            self.invalidate();
            if self.unavailable() {
                self.worker = Worker::Idle;
            }
        }
        let Some((raw, captured, ttl)) = sample.filter(|(raw, captured, ttl)| {
            source.is_some()
                && raw.frames_processed > 0
                && !raw.music.routed
                && (8_000..=192_000).contains(&raw.music.sample_rate)
                && *captured <= now
                && now.duration_since(*captured) < *ttl
                && (raw.tempo_frame.is_some() || now.duration_since(*captured) < MAX_AGE)
        }) else {
            if self.sample_rate.is_some() {
                self.invalidate();
            }
            return;
        };

        let hz = raw.music.sample_rate;
        if self.sample_rate.is_some_and(|rate| rate != hz) || raw.frames_processed < self.submitted
        {
            self.invalidate();
            self.input_delay_samples = 0;
            self.applied_delay = 0;
        }
        if self.sample_rate.is_some() && self.native.is_some() != raw.tempo_frame.is_some() {
            // A queued event estimate cannot cross a grid/legacy boundary.
            self.invalidate();
        }
        self.sample_rate = Some(hz);
        if raw.tempo_frame.is_some() {
            self.observe_grid(now, &raw, captured, ttl, preferred);
            return;
        }
        if self
            .received
            .is_some_and(|at| now.saturating_duration_since(at) >= MAX_AGE)
        {
            self.reading = None;
            self.received = None;
        }
        if matches!(self.worker, Worker::Idle) {
            self.worker = Worker::start();
        }
        let Worker::Ready(tx, rx) = &self.worker else {
            return;
        };
        match rx.try_recv() {
            Ok(frame) if frame.epoch == self.epoch => {
                self.received = Some(frame.captured);
                if now.saturating_duration_since(frame.captured) >= MAX_AGE {
                    self.reading = None;
                } else {
                    Self::publish(&mut self.reading, frame.reading);
                }
            }
            Err(TryRecvError::Disconnected) => {
                self.worker = Worker::Failed;
                self.reading = None;
                return;
            }
            _ => {}
        }
        if raw.frames_processed > self.submitted {
            // Never feed the operator's half/double correction back into
            // the detector as a preference for a different octave.
            let preferred = self
                .lock
                .as_ref()
                .filter(|lock| lock.applied == preferred && lock.target.rate != Rate::Normal)
                .map_or(preferred, |lock| {
                    if self.enabled && lock.target.epoch == self.epoch {
                        lock.anchor.map_or(lock.local, |a| a.beat.bpm)
                    } else {
                        lock.local
                    }
                });
            let message = Sample {
                epoch: self.epoch,
                raw,
                captured,
                preferred,
            };
            // Retry only the latest published capture snapshot on the next UI
            // frame. A slow estimator cannot create an unbounded work backlog.
            if tx.try_send(message).is_ok() {
                self.submitted = raw.frames_processed;
            }
        }
    }

    /// Returns a fresh anchor only on a new onset or calibration change.
    /// Keep a local fallback, and never restore over a DJ or a manual edit.
    pub(super) fn drive(&mut self, bpm: &mut f32, dj: bool) -> Option<Anchor> {
        if dj {
            self.rate = Rate::Normal;
            self.lock = None;
            self.applied_delay = 0;
            self.waiting_bpm = None;
            return None;
        }
        if self.owned_bpm().is_some_and(|old| *bpm != old) {
            self.manual();
            return None;
        }
        // Preserve only a tempo the transport actually used. Never invent
        // a new beat, feed the held BPM to the analyzer or set reading here.
        // A device/epoch, rate, DJ, manual or follow change breaks ownership.
        let target = self.target();
        if self.enabled
            && self.reading.is_none()
            && self.native.as_ref().is_some_and(|grid| grid.no_pulse)
        {
            if let Some(lock) = self.lock.as_mut().filter(|lock| lock.target == target) {
                lock.anchor = None;
                return None;
            }
        }
        let usable = self
            .reading
            .zip(self.sample_rate)
            .filter(|(reading, _)| self.enabled && self.rate.apply(reading.beat.bpm).is_some());
        let Some((reading, hz)) = usable else {
            // A song can drift outside the chosen multiplier's range.
            // Release to the local clock rather than clipping or silently
            // choosing another rate. Reacquisition will recalibrate.
            if let Some(lock) = self.lock.take() {
                *bpm = lock.local;
            }
            self.waiting_bpm = self.enabled.then_some(*bpm);
            return None;
        };
        self.waiting_bpm = None;
        let previous = self.lock.as_ref().filter(|lock| lock.target == target);
        // On return, the next genuine pulse is a new phase observation on
        // the same monotonic timeline. Slew it in instead of skipping a beat.
        let selected = previous.map_or(reading, |lock| lock.select(reading, hz));
        let delay = self.input_delay_samples;
        let continuous = previous.is_some() && self.applied_delay == delay;
        if continuous
            && previous
                .and_then(|lock| lock.anchor)
                .is_some_and(|last| last.beat.frame == selected.beat.frame)
        {
            return None;
        }
        let onset = selected.onset.checked_sub(samples(u64::from(delay), hz))?;
        let applied = self.rate.apply(selected.beat.bpm)?;
        let lead_change = (f64::from(delay) - f64::from(self.applied_delay)) / f64::from(hz);
        self.applied_delay = delay;
        self.lock = Some(Lock {
            local: self.lock.as_ref().map_or(*bpm, |lock| lock.local),
            applied,
            target,
            anchor: Some(selected),
        });
        *bpm = applied;
        Some(Anchor {
            onset,
            continuous,
            lead_change,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::AudioInputBackend;
    use voidcast_native::audio_analysis::MusicFrame;

    fn source() -> AudioInputSource {
        AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "test".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 20,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        }
    }

    fn pulse(frame: u64, captured: Instant, epoch: u64) -> Sample {
        let mut raw = AudioFeatures {
            frames_processed: frame + 441,
            ..Default::default()
        };
        raw.music.sample_rate = 44_100;
        raw.music.events[MusicFrame::KICK] = frame;
        raw.music.attacks[MusicFrame::KICK] = 0.4;
        raw.music.accents[MusicFrame::KICK] = 0.9;
        Sample {
            raw,
            captured,
            epoch,
            preferred: 128.,
        }
    }

    fn locked(now: Instant) -> Follow {
        let beat = Estimate {
            bpm: 120.,
            frame: 22_050,
            confidence: 0.91,
        };
        Follow {
            enabled: true,
            sample_rate: Some(44_100),
            source: Some(source()),
            reading: pulse(beat.frame, now, 1).reading(beat),
            ..Default::default()
        }
    }

    fn detected(f: &mut Follow, frame: u64, bpm: f32, onset: Instant) {
        f.sample_rate = Some(48_000);
        f.reading = Some(Reading {
            beat: Estimate {
                frame,
                bpm,
                confidence: 0.94,
            },
            onset,
        });
    }

    #[test]
    fn half_time_keeps_pcm_parity_across_repaints_lost_replies_and_latency_edits() {
        let start = Instant::now() + Duration::from_secs(1);
        let mut f = locked(start);
        let mut bpm = 125.;
        detected(&mut f, 18_000, 160., start);
        assert_eq!(f.rate, Rate::Normal);
        assert!(f.drive(&mut bpm, false).is_some());
        assert_eq!(bpm, 160.);
        assert!(f.select_rate(f.target(), Rate::Half));
        let first = f.drive(&mut bpm, false).unwrap();
        assert_eq!((bpm, first.onset, first.continuous), (80., start, false));
        assert_eq!(f.available_bpm(), Some(160.));
        assert_eq!(f.drive(&mut bpm, false), None);

        detected(&mut f, 36_000, 160., start + Duration::from_millis(375));
        assert!(f.drive(&mut bpm, false).is_none());
        f.adjust_samples(480);
        let adjusted = f.drive(&mut bpm, false).unwrap();
        assert_eq!(adjusted.onset, start - Duration::from_millis(10));
        assert!(!adjusted.continuous);
        // Lose the next valid reply. Do not flip to the opposite half.
        detected(&mut f, 72_000, 160., start + Duration::from_millis(1125));
        assert!(f.drive(&mut bpm, false).is_none());
        detected(&mut f, 90_048, 159.5, start + Duration::from_millis(1501));
        let next = f.drive(&mut bpm, false).unwrap();
        assert_eq!(next.onset, start + Duration::from_millis(1491));
        assert!(next.continuous);
        assert_eq!(bpm, 79.75);
        assert!(f.toggle(f.target()));
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!((bpm, f.rate), (125., Rate::Normal));
    }

    #[test]
    fn double_time_has_one_clock_midpoint_and_no_retrigger_on_a_rate_switch() {
        use super::super::{
            DeskBeat,
            clock::{Clock, Grid},
        };

        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut f = locked(start);
        let mut clock = Clock::default();
        let mut bpm = 127.;
        detected(&mut f, 36_000, 80., start);
        let first = f.drive(&mut bpm, false).unwrap();
        clock.audio_beat(start, bpm, first);
        assert_eq!(clock.desk_beat(start, Grid::Audio), DeskBeat::Waiting);
        assert!(f.select_rate(f.target(), Rate::Double));
        let change = f.drive(&mut bpm, false).unwrap();
        assert_eq!(bpm, 160.);
        assert!(!change.continuous);
        clock.audio_beat(start + ms(10), bpm, change);
        let poll = |clock: &mut Clock, n| clock.desk_beat(start + ms(n), Grid::Audio);
        assert_eq!(poll(&mut clock, 10), DeskBeat::Discontinuity);
        assert_eq!(poll(&mut clock, 200), DeskBeat::Waiting);
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(poll(&mut clock, 376), DeskBeat::Crossed(start + ms(375)));
        assert_eq!(poll(&mut clock, 576), DeskBeat::Waiting);
        detected(&mut f, 72_000, 80., start + ms(750));
        let second = f.drive(&mut bpm, false).unwrap();
        assert!(second.continuous);
        clock.audio_beat(start + ms(760), bpm, second);
        assert_eq!(poll(&mut clock, 760), DeskBeat::Crossed(start + ms(750)));
        assert_eq!(poll(&mut clock, 761), DeskBeat::Waiting);
        assert_eq!(poll(&mut clock, 1500), DeskBeat::Discontinuity);
    }

    #[test]
    fn rates_never_clip_or_fall_back_to_an_unselected_octave() {
        assert_eq!(Rate::Half.apply(80.), Some(40.));
        assert_eq!(Rate::Double.apply(120.), Some(240.));
        assert_eq!(Rate::Half.apply(79.9), None);
        assert_eq!(Rate::Double.apply(120.1), None);
        assert_eq!(Rate::Normal.apply(f32::NAN), None);
        assert_eq!(Rate::Half.apply(260.), None);
        let t = Instant::now();
        let mut f = locked(t);
        let mut bpm = 133.;
        assert!(f.drive(&mut bpm, false).is_some());
        assert!(f.select_rate(f.target(), Rate::Double));
        assert!(f.drive(&mut bpm, false).is_some());
        assert_eq!(bpm, 240.);
        detected(&mut f, 48_000, 121., t + Duration::from_millis(500));
        assert!(f.drive(&mut bpm, false).is_none());
        assert!(!f.locked());
        assert_eq!((bpm, f.rate), (133., Rate::Double));
        assert!(!f.supports(Rate::Double));
        detected(&mut f, 72_000, 119., t + Duration::from_secs(1));
        assert!(!f.drive(&mut bpm, false).unwrap().continuous);
        assert_eq!(bpm, 238.);
        assert!(f.select_rate(f.target(), Rate::Normal));
        assert!(!f.drive(&mut bpm, false).unwrap().continuous);
        assert_eq!(bpm, 119.);
    }

    #[test]
    fn a_rate_belongs_to_one_local_input_not_a_dj_or_manual_tempo() {
        let t = Instant::now();
        for external in [None, Some(true), Some(false)] {
            let mut f = locked(t);
            let mut bpm = 127.;
            assert!(f.drive(&mut bpm, false).is_some());
            let target = f.local_target(Some(&source()), bpm).unwrap();
            assert!(f.select_rate(target, Rate::Half));
            assert!(f.drive(&mut bpm, false).is_some());
            assert_eq!(bpm, 60.);
            assert!(!f.select_rate(target, Rate::Double));
            let old = f.target();
            if let Some(dj) = external {
                bpm = 111.;
                assert!(f.local_target(Some(&source()), bpm).is_none());
                assert!(f.drive(&mut bpm, dj).is_none());
                assert_eq!(bpm, 111.);
            } else {
                f.observe(t, None, None, bpm);
                assert!(f.drive(&mut bpm, false).is_none());
                assert_eq!(bpm, 127.);
            }
            assert_eq!(f.rate, Rate::Normal);
            assert!(!f.locked());
            assert!(!f.select_rate(old, Rate::Half));
        }
    }

    #[test]
    fn corrected_bpm_does_not_feed_back_into_the_analysis_worker() {
        let now = Instant::now();
        let mut f = locked(now);
        let mut bpm = 127.;
        assert!(f.select_rate(f.target(), Rate::Half));
        assert!(f.drive(&mut bpm, false).is_some());
        let (tx, rx) = sync_channel(1);
        let (_output, results) = sync_channel(1);
        f.worker = Worker::Ready(tx, results);
        f.observe(
            now,
            Some(&source()),
            Some((pulse(44_100, now, 1).raw, now, MAX_AGE)),
            bpm,
        );
        assert_eq!(bpm, 60.);
        assert_eq!(rx.try_recv().unwrap().preferred, 120.);
    }

    fn grid(frame: u64, bpm: f32) -> AudioFeatures {
        let mut raw = AudioFeatures {
            frames_processed: frame + 480,
            tempo_frame: Some(frame),
            tempo_confidence: 0.95,
            bpm: Some(bpm),
            ..Default::default()
        };
        raw.music.sample_rate = 48_000;
        raw
    }

    fn listening() -> Follow {
        Follow {
            enabled: true,
            source: Some(source()),
            ..Default::default()
        }
    }

    // A silent PCM block has a new end counter and an explicit no-pulse
    // marker. It is not a late hardware snapshot or an absent input.
    fn no_pulse(frame: u64) -> AudioFeatures {
        let mut raw = grid(frame, 0.);
        raw.tempo_frame = Some(0);
        raw.tempo_confidence = 0.;
        raw.bpm = None;
        raw
    }

    fn advance(f: &mut Follow, bpm: &mut f32, t: Instant, raw: AudioFeatures) -> Option<Anchor> {
        f.observe(t, Some(&source()), Some((raw, t, MAX_AGE)), *bpm);
        f.drive(bpm, false)
    }

    #[test]
    fn a_breakdown_keeps_tempo_and_crossings_but_never_claims_a_detection() {
        use super::super::{
            DeskBeat,
            clock::{Clock, Grid},
        };

        let t = Instant::now() + Duration::from_secs(1);
        let ms = Duration::from_millis;
        let mut f = listening();
        let mut clock = Clock::default();
        let mut bpm = 128.;
        let first = advance(&mut f, &mut bpm, t, grid(24_000, 120.)).unwrap();
        clock.audio_beat(t, bpm, first);
        assert_eq!(clock.desk_beat(t, Grid::Audio), DeskBeat::Waiting);
        let mut ticks = 0;
        for n in 1..=120 {
            let at = t + ms(n * 100);
            let raw = no_pulse(24_000 + n * 4_800);
            assert_eq!(advance(&mut f, &mut bpm, at, raw), None);
            assert_eq!(f.available_bpm(), None);
            assert!(!f.locked() && f.holding() && f.drives_clock());
            assert_eq!(bpm, 120.);
            // A fast repaint sees the same PCM block twice.
            assert_eq!(advance(&mut f, &mut bpm, at, raw), None);
            assert!(f.holding());
            clock.update(at, bpm, 0., None);
            match clock.desk_beat(at, Grid::Audio) {
                DeskBeat::Crossed(edge) => {
                    ticks += 1;
                    assert_eq!(edge, t + ms(500 * ticks - 10));
                }
                DeskBeat::Waiting => {}
                DeskBeat::Discontinuity => panic!("break cancelled the next beat"),
            }
        }
        assert_eq!(ticks, 24);
        // Rejoin a new tempo off the old grid; the first pulse does not
        // rewind the timeline or generate a late trigger.
        let at = t + ms(12_100);
        let next = advance(&mut f, &mut bpm, at, grid(604_800, 144.)).unwrap();
        assert!(next.continuous);
        assert!(f.locked() && !f.holding() && f.drives_clock());
        assert_eq!(bpm, 144.);
        clock.audio_beat(at, bpm, next);
        assert_eq!(clock.desk_beat(at, Grid::Audio), DeskBeat::Waiting);
        assert_eq!(clock.desk_beat(at, Grid::Audio), DeskBeat::Waiting);
        assert!(f.toggle(f.target()));
        assert_eq!(f.drive(&mut bpm, false), None);
        assert_eq!(bpm, 128.);
    }

    #[test]
    fn a_held_half_time_grid_rejoins_a_new_first_pulse_without_double_delay() {
        let mut f = listening();
        let mut bpm = 128.;
        let t = Instant::now() + Duration::from_secs(1);
        let ms = Duration::from_millis;
        advance(&mut f, &mut bpm, t, grid(18_000, 160.)).unwrap();
        f.adjust_samples(480);
        assert!(f.select_rate(f.target(), Rate::Half));
        assert_eq!(f.drive(&mut bpm, false).unwrap().lead_change, 0.01);
        for n in 1..=8 {
            let raw = no_pulse(18_000 + n * 18_000);
            assert_eq!(advance(&mut f, &mut bpm, t + ms(375 * n), raw), None);
            assert_eq!(bpm, 80.);
            assert_eq!(f.available_bpm(), None);
            assert!(f.holding());
            assert!(!f.select_rate(f.target(), Rate::Normal));
        }
        // Nine old pulses: stale ½ parity would reject this new downbeat.
        let at = t + ms(3375);
        let next = advance(&mut f, &mut bpm, at, grid(180_000, 156.)).unwrap();
        assert_eq!(next.onset, at - ms(20));
        assert!(next.continuous);
        assert_eq!(next.lead_change, 0.);
        assert_eq!(bpm, 78.);
        assert_eq!(f.rate, Rate::Half);
        assert!(f.locked());
        assert_eq!(
            advance(&mut f, &mut bpm, at + ms(200), no_pulse(189_600)),
            None
        );
        f.adjust_samples(480);
        let adjusted = advance(&mut f, &mut bpm, at + ms(400), grid(199_200, 158.)).unwrap();
        assert_eq!(adjusted.lead_change, 0.01);
        assert!(!adjusted.continuous);
        assert_eq!(bpm, 79.);
    }

    #[test]
    fn an_unlocked_stream_cannot_acquire_or_keep_tempo_from_a_stalled_frame() {
        let mut f = listening();
        let mut bpm = 128.;
        let t = Instant::now();
        let ms = Duration::from_millis;
        for n in 1..=4 {
            let raw = no_pulse(4_800 * n);
            assert_eq!(advance(&mut f, &mut bpm, t + ms(n * 100), raw), None);
            assert!(!f.drives_clock() && !f.holding());
            assert_eq!(bpm, 128.);
        }
        advance(&mut f, &mut bpm, t + ms(500), grid(24_000, 112.)).unwrap();
        let at = t + ms(600);
        let paused = no_pulse(28_800);
        assert_eq!(advance(&mut f, &mut bpm, at, paused), None);
        assert!(f.holding());
        assert_eq!(advance(&mut f, &mut bpm, at + ms(749), paused), None);
        assert_eq!(bpm, 112.);
        for age in [750, 800, 1400, 3000] {
            assert_eq!(advance(&mut f, &mut bpm, at + ms(age), paused), None);
            assert!(!f.holding() && !f.drives_clock());
            assert_eq!(bpm, 128.);
        }
    }

    #[test]
    fn no_tempo_hold_over_a_user_override_source_change_or_invalid_signal() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        for cause in 0..12 {
            let mut bpm = 135.;
            let mut f = listening();
            advance(&mut f, &mut bpm, t, grid(24_000, 110.)).unwrap();
            assert!(f.select_rate(f.target(), Rate::Double));
            f.drive(&mut bpm, false).unwrap();
            assert_eq!(bpm, 220.);
            assert_eq!(
                advance(&mut f, &mut bpm, t + ms(100), no_pulse(28_800)),
                None
            );
            assert!(f.holding());
            let next = t + ms(200);
            let mut raw = no_pulse(33_600);
            match cause {
                0 => assert!(f.toggle(f.target())),
                1 => f.observe(next, None, None, bpm),
                2 => f.observe(next, Some(&source()), None, bpm),
                3 => {
                    let mut other = source();
                    other.device = "other".into();
                    f.observe(next, Some(&other), Some((raw, next, MAX_AGE)), bpm);
                }
                4 => f.observe(
                    next,
                    Some(&source()),
                    Some((no_pulse(1), next, MAX_AGE)),
                    bpm,
                ),
                5 => {
                    raw.music.sample_rate = 44_100;
                    f.observe(next, Some(&source()), Some((raw, next, MAX_AGE)), bpm);
                }
                6 => {
                    raw.bpm = Some(110.);
                    f.observe(next, Some(&source()), Some((raw, next, MAX_AGE)), bpm);
                }
                7 => {
                    raw.music.routed = true;
                    f.observe(next, Some(&source()), Some((raw, next, MAX_AGE)), bpm);
                }
                8 => f.observe(
                    next,
                    Some(&source()),
                    Some((grid(33_600, 133.), next, MAX_AGE)),
                    bpm,
                ),
                9 | 10 => bpm = 94.,
                11 => {
                    f.manual();
                    bpm = 111.;
                }
                _ => unreachable!(),
            }
            assert_eq!(f.drive(&mut bpm, cause == 10), None);
            assert!(!f.drives_clock() && !f.holding(), "{cause}");
            let expected = match cause {
                9 | 10 => 94.,
                11 => 111.,
                _ => 135.,
            };
            assert_eq!(bpm, expected, "{cause}");
        }
    }

    #[test]
    fn pcm_breakdown_is_silent_in_the_meter_not_a_jump_back_to_project_speed() {
        use voidcast_native::audio_analysis::AudioAnalyzer;

        let t = Instant::now();
        let mut f = listening();
        let mut bpm = 128.;
        let mut analyzer = AudioAnalyzer::new(16_000, 1);
        // Dense UI sampling of the actual analyzer, not injected estimates.
        let mut n = 0;
        for (period, seconds) in [(8_000, 10), (0, 12), (6_400, 10)] {
            for i in 0..seconds * 40 {
                let mut pcm = [0f32; 400];
                if period > 0 {
                    for (j, v) in pcm.iter_mut().enumerate() {
                        let age = (i * 400 + j) % period;
                        if age < 1000 {
                            *v = (std::f32::consts::TAU * age as f32 * 55. / 16_000.).sin() * 0.55;
                        }
                    }
                }
                let raw = analyzer.process_mono(&pcm);
                n += 1;
                let at = t + Duration::from_millis(n * 25);
                let event = advance(&mut f, &mut bpm, at, raw);
                if period == 0 {
                    assert!((bpm - 120.).abs() < 1., "{i}: {bpm}");
                    if i > 160 {
                        assert!(f.holding() && !f.locked());
                        assert!(event.is_none() && f.available_bpm().is_none());
                    }
                } else if i > 280 {
                    assert!(f.locked() && !f.holding());
                    let target = 960_000. / period as f32;
                    assert!((bpm - target).abs() < 1., "{i}: {bpm}");
                }
            }
        }
    }

    #[test]
    fn native_unlock_wins_over_a_queued_legacy_result_in_the_same_poll() {
        let t = Instant::now();
        let mut f = locked(t);
        let mut bpm = 128.;
        assert!(f.drive(&mut bpm, false).is_some());
        let (input, _rx) = sync_channel(1);
        let (tx, output) = sync_channel(1);
        f.worker = Worker::Ready(input, output);
        tx.try_send(ResultFrame {
            epoch: f.epoch,
            captured: t,
            reading: f.reading,
        })
        .ok()
        .unwrap();
        let mut lost = pulse(44_100, t, 1).raw;
        // Deliberately retain a plausible but obsolete hint on the snapshot.
        lost.tempo_frame = Some(0);
        lost.tempo_confidence = 0.95;
        lost.bpm = Some(120.);
        f.observe(t, Some(&source()), Some((lost, t, MAX_AGE)), bpm);
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(f.available_bpm(), None);
        assert!(!f.locked());
        assert_eq!(bpm, 128.);
        lost.tempo_frame = None;
        f.observe(t, Some(&source()), Some((lost, t, MAX_AGE)), bpm);
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(bpm, 128.);
    }

    #[test]
    fn a_steady_native_grid_keeps_click_spacing_through_alternating_delivery_jitter() {
        use super::super::clock::Clock;

        let mut clock = Clock::default();
        let mut f = listening();
        let mut bpm = 128.;
        let ms = Duration::from_millis;
        let start = Instant::now() + ms(1_000);
        let mut last = start;
        for n in 0..64 {
            let at = start + ms(500 * n);
            // Packet ends 10 ms after the beat; device adds 40 ms. The
            // additional intermittent 50 ms is delivery jitter, not tempo.
            let captured = at + ms(50 + 50 * (n % 2));
            let raw = grid(24_000 * (n + 1), 120.);
            f.observe(
                captured,
                Some(&source()),
                Some((raw, captured, MAX_AGE)),
                bpm,
            );
            if n == 0 {
                f.adjust_samples(1_920);
            }
            let beat = f.drive(&mut bpm, false).unwrap();
            assert_eq!(bpm, 120.);
            assert_eq!(beat.continuous, n > 0);
            assert_eq!(beat.lead_change, if n == 0 { 0.04 } else { 0. });
            if n == 0 {
                assert_eq!(beat.onset, start);
            }
            clock.audio_beat(captured, bpm, beat);
            let next = clock.line.next_tick(captured).0;
            assert!(next.duration_since(last).abs_diff(ms(500)) <= ms(1));
            assert!(next.duration_since(at).abs_diff(ms(500)) <= ms(4));
            last = next;
            f.observe(
                captured + ms(5),
                Some(&source()),
                Some((raw, captured, MAX_AGE)),
                bpm,
            );
            assert!(f.drive(&mut bpm, false).is_none());
        }
        assert!(matches!(f.worker, Worker::Idle));
    }

    #[test]
    fn the_pcm_timebase_preserves_real_tempo_changes_and_yields_to_manual_controls() {
        let mut f = listening();
        let mut bpm = 129.;
        let t = Instant::now() + Duration::from_secs(1);
        let mut frame = 0;
        for delta in [24_000, 23_040, 22_500, 21_600, 20_000] {
            frame += delta;
            let speed = 2_880_000. / delta as f32;
            let at = t + samples(frame, 48_000);
            let captured = at + Duration::from_millis(10);
            f.observe(
                captured,
                Some(&source()),
                Some((grid(frame, speed), captured, MAX_AGE)),
                bpm,
            );
            let beat = f.drive(&mut bpm, false).unwrap();
            assert_eq!(bpm, speed);
            assert!(
                beat.onset.duration_since(t).abs_diff(at.duration_since(t))
                    < Duration::from_micros(1)
            );
        }
        f.manual();
        bpm = 92.;
        let next = t + Duration::from_secs(3);
        f.observe(
            next,
            Some(&source()),
            Some((grid(frame + 20_000, 144.), next, MAX_AGE)),
            bpm,
        );
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(bpm, 92.);
    }

    #[test]
    fn a_discontinuous_sample_clock_reanchors_without_a_backlog_or_double_delay() {
        let mut f = listening();
        let mut bpm = 128.;
        let ms = Duration::from_millis;
        let t = Instant::now() + ms(1_000);
        f.observe(
            t,
            Some(&source()),
            Some((grid(24_000, 120.), t, MAX_AGE)),
            bpm,
        );
        f.adjust_samples(480);
        assert_eq!(f.drive(&mut bpm, false).unwrap().lead_change, 0.01);
        let current = t + ms(3_000);
        let raw = grid(48_000, 120.);
        f.observe(current, Some(&source()), Some((raw, current, MAX_AGE)), bpm);
        let first = f.drive(&mut bpm, false).unwrap();
        assert!(!first.continuous);
        assert_eq!(first.onset, current - ms(20));
        assert_eq!(first.lead_change, 0.);
        // Repeated frame counters are not evidence of a live input.
        let old = current + MAX_AGE;
        f.observe(old, Some(&source()), Some((raw, old, MAX_AGE)), bpm);
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(bpm, 128.);
        assert!(!f.locked());
    }

    fn jack_source() -> AudioInputSource {
        AudioInputSource {
            backend: AudioInputBackend::Jack,
            host: "JACK".into(),
            device: "system:capture_1".into(),
            sample_rate_hz: 0,
            buffer_ms: 0,
            ..source()
        }
    }

    #[test]
    fn long_jack_periods_do_not_drop_to_local_tempo_or_reset_phase_between_callbacks() {
        let start = Instant::now() + Duration::from_secs(2);
        let source = jack_source();
        // One 32768-frame callback lasts 1.024 or 4.096 seconds. Both
        // exceed MAX_AGE, and the second also spans the normal gap limits.
        for hz in [32_000, 8_000] {
            let period = samples(32_768, hz);
            let ttl = period + Duration::from_millis(100);
            let mut f = Follow {
                source: Some(source.clone()),
                ..listening()
            };
            let mut bpm = 128.;
            for n in 0..3u32 {
                let frame = 32_768 * u64::from(n + 1);
                let beat = frame - frame % u64::from(hz / 2);
                let mut raw = grid(beat, 120.);
                raw.frames_processed = frame;
                raw.music.sample_rate = hz;
                let at = start + period * n;
                let snapshot = Some((raw, at, ttl));
                f.observe(at, Some(&source), snapshot, bpm);
                let anchor = f.drive(&mut bpm, false).unwrap();
                assert_eq!(anchor.continuous, n > 0);
                assert_eq!(anchor.onset, at - samples(frame - beat, hz));
                for age in [MAX_AGE, period - Duration::from_millis(1)] {
                    f.observe(at + age, Some(&source), snapshot, bpm);
                    assert!(f.drive(&mut bpm, false).is_none());
                    assert!(f.locked());
                    assert_eq!(bpm, 120.);
                }
            }
        }
    }

    #[test]
    fn long_jack_snapshot_expires_once_even_if_the_same_counter_is_retimestamped() {
        let t = Instant::now();
        let source = jack_source();
        let ttl = Duration::from_millis(1124);
        for retimestamped in [false, true] {
            let mut f = Follow {
                source: Some(source.clone()),
                ..listening()
            };
            let mut bpm = 128.;
            let mut raw = grid(32_000, 120.);
            raw.music.sample_rate = 32_000;
            raw.frames_processed = 32_768;
            f.observe(t, Some(&source), Some((raw, t, ttl)), bpm);
            assert!(f.drive(&mut bpm, false).is_some());
            let almost = t + ttl - Duration::from_millis(1);
            f.observe(almost, Some(&source), Some((raw, t, ttl)), bpm);
            assert!(f.drive(&mut bpm, false).is_none() && f.locked());
            assert_eq!(bpm, 120.);
            let expired = t + ttl;
            let block = if retimestamped {
                (raw, expired, Duration::from_millis(4196))
            } else {
                (raw, t, ttl)
            };
            f.observe(expired, Some(&source), Some(block), bpm);
            assert!(f.drive(&mut bpm, false).is_none());
            assert!(!f.drives_clock());
            assert_eq!(bpm, 128.);
        }
    }

    #[test]
    fn worker_requires_a_new_pulse_train_after_session_change() {
        let Worker::Ready(tx, rx) = Worker::start() else {
            panic!("worker");
        };
        let t = Instant::now();
        for i in 1..=6 {
            let epoch = if i == 6 { 99 } else { 1 };
            let sample = pulse(i * 22_050, t + Duration::from_millis(i * 500), epoch);
            tx.try_send(sample).ok().unwrap();
            let reading = rx.recv_timeout(Duration::from_secs(2)).unwrap().reading;
            if i == 5 {
                let result = reading.unwrap();
                assert_eq!(result.beat.bpm, 120.);
                assert_eq!(result.onset, t + Duration::from_millis(2490));
            } else {
                assert!(reading.is_none());
            }
        }
    }

    #[test]
    fn sample_delay_tracks_the_pcm_rate_not_the_requested_rate() {
        let t = Instant::now() + Duration::from_secs(1);
        let mut f = locked(t);
        let mut bpm = 128.;
        assert_eq!(
            f.drive(&mut bpm, false),
            Some(Anchor {
                onset: t - Duration::from_millis(10),
                continuous: false,
                lead_change: 0.
            })
        );
        assert_eq!(bpm, 120.);
        assert_eq!(f.drive(&mut bpm, false), None);
        f.adjust_samples(441);
        assert_eq!(f.delay_ms(), Some(10.));
        assert_eq!(
            f.drive(&mut bpm, false),
            Some(Anchor {
                onset: t - Duration::from_millis(20),
                continuous: false,
                lead_change: 0.01
            })
        );
        f.adjust_samples(-999);
        assert_eq!(f.delay_ms(), Some(0.));
        f.sample_rate = Some(48_000);
        f.adjust_samples(512);
        assert!((f.delay_ms().unwrap() - 10.666667).abs() < 0.00001);
        f.sample_rate = None;
        assert_eq!(f.delay_ms(), None);
    }

    #[test]
    fn stale_or_missing_input_releases_without_overwriting_manual_or_dj_tempo() {
        let t = Instant::now();
        let mut f = locked(t);
        let mut bpm = 128.;
        assert!(f.drive(&mut bpm, false).is_some());
        f.observe(
            t + MAX_AGE,
            Some(&source()),
            Some((pulse(44_100, t, 1).raw, t, MAX_AGE)),
            bpm,
        );
        assert_eq!(f.drive(&mut bpm, false), None);
        assert!(!f.locked());
        assert_eq!(bpm, 128.);
        for dj in [true, false] {
            let mut f = locked(t);
            assert!(f.drive(&mut bpm, false).is_some());
            bpm = 95.;
            assert!(f.drive(&mut bpm, dj).is_none());
            assert_eq!(bpm, 95.);
            assert!(!f.locked());
            assert_eq!(f.enabled, dj);
            f.observe(t, None, None, bpm);
            assert!(f.drive(&mut bpm, false).is_none());
            assert_eq!(bpm, 95.);
            assert!(!f.enabled);
        }
    }

    #[test]
    fn queued_snapshot_from_an_old_device_cannot_reacquire() {
        let t = Instant::now();
        let mut f = locked(t);
        let (tx, _input) = sync_channel(1);
        let (output, rx) = sync_channel(1);
        f.worker = Worker::Ready(tx, rx);
        output
            .try_send(ResultFrame {
                epoch: f.epoch,
                captured: t,
                reading: f.reading,
            })
            .ok()
            .unwrap();
        let mut other = source();
        other.device = "second".into();
        f.observe(
            t,
            Some(&other),
            Some((pulse(22_050, t, 1).raw, t, MAX_AGE)),
            128.,
        );
        assert!(!f.enabled);
        assert_eq!(f.available_bpm(), None);
        assert_eq!(f.sample_rate, Some(44_100));
    }

    #[test]
    fn a_manual_edit_while_listening_cancels_a_late_audio_lock() {
        let mut f = Follow {
            enabled: true,
            ..Default::default()
        };
        let mut bpm = 125.;
        assert!(f.drive(&mut bpm, false).is_none());
        bpm = 110.;
        f.reading = locked(Instant::now()).reading;
        f.sample_rate = Some(44_100);
        assert!(f.drive(&mut bpm, false).is_none());
        assert_eq!(bpm, 110.);
        assert!(!f.enabled);
    }

    #[test]
    fn reacquiring_after_a_break_does_not_apply_the_same_latency_twice() {
        let now = Instant::now() + Duration::from_secs(1);
        let mut f = locked(now);
        f.adjust_samples(22_050);
        let mut bpm = 128.;
        assert_eq!(f.drive(&mut bpm, false).unwrap().lead_change, 0.5);
        f.reading = None;
        assert_eq!(f.drive(&mut bpm, false), None);
        assert_eq!(bpm, 128.);
        f.reading = locked(now + Duration::from_secs(3)).reading;
        let reacquired = f.drive(&mut bpm, false).unwrap();
        assert!(!reacquired.continuous);
        assert_eq!(reacquired.lead_change, 0.);
    }
}
