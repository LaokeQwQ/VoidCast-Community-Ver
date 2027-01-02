//! Input clocks. No output command is created here. A timestamp is always
//! derived from a received frame; the local counter is never a fallback.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod art;
mod ltc;
mod mtc;
pub(crate) use art::{ArtInput, ArtSenders};
pub(crate) use ltc::{LtcPort, PcmReader};
pub(crate) use mtc::MidiReader;

const TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rate {
    Film,
    Pal,
    NtscDf,
    Thirty,
    FilmPull,
    NtscNdf,
}

impl Rate {
    fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Film),
            1 => Some(Self::Pal),
            2 => Some(Self::NtscDf),
            3 => Some(Self::Thirty),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Film => "24",
            Self::Pal => "25",
            Self::NtscDf => "29.97 DF",
            Self::Thirty => "30",
            Self::FilmPull => "23.976",
            Self::NtscNdf => "29.97 NDF",
        }
    }

    fn nominal(self) -> u32 {
        match self {
            Self::Film | Self::FilmPull => 24,
            Self::Pal => 25,
            Self::Thirty | Self::NtscDf | Self::NtscNdf => 30,
        }
    }

    fn day(self) -> u32 {
        if self == Self::NtscDf {
            17_982 * 144
        } else {
            self.nominal() * 86_400
        }
    }

    // 30000/1001, never rounded to 30 or a decimal frame duration.
    fn millis(self, frames: u64) -> u64 {
        let scale = match self {
            Self::FilmPull | Self::NtscNdf | Self::NtscDf => 1001,
            _ => 1000,
        };
        frames.saturating_mul(scale) / u64::from(self.nominal())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) rate: Rate,
    number: u32,
}

impl Frame {
    fn new(rate: Rate, hh: u8, mm: u8, ss: u8, ff: u8) -> Option<Self> {
        if hh >= 24 || mm >= 60 || ss >= 60 || u32::from(ff) >= rate.nominal() {
            return None;
        }
        let minute = u32::from(hh) * 60 + u32::from(mm);
        let mut number = (minute * 60 + u32::from(ss)) * rate.nominal() + u32::from(ff);
        // SMPTE ST 12-1 §5.2.2 omits labels, not physical frames.
        if rate == Rate::NtscDf {
            if minute % 10 != 0 && ss == 0 && ff < 2 {
                return None;
            }
            number -= 2 * (minute - minute / 10);
        }
        Some(Self { rate, number })
    }

    fn advance(self, frames: u32) -> Self {
        Self {
            number: (self.number + frames) % self.rate.day(),
            ..self
        }
    }

    fn label(self) -> (u32, u32, u32, u32) {
        let mut numbered = self.number;
        if self.rate == Rate::NtscDf {
            let minute = (self.number % 17_982).saturating_sub(2) / 1_798;
            numbered += 18 * (self.number / 17_982) + 2 * minute;
        }
        let seconds = numbered / self.rate.nominal();
        (
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            numbered % self.rate.nominal(),
        )
    }
}

impl std::fmt::Display for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (h, m, s, ff) = self.label();
        let separator = if self.rate == Rate::NtscDf { ';' } else { ':' };
        write!(f, "{h:02}:{m:02}:{s:02}{separator}{ff:02}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Waiting,
    Acquiring,
    Locked,
    Locate,
    Reverse,
    Jump,
    Lost,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sample {
    pub(crate) frame: Frame,
    at: Instant,
    // The last three observations must belong to this input and this run.
    previous: Option<Instant>,
    window: Option<Instant>,
    state: Status,
    epoch: u64,
    unwrapped: u64,
}

fn unique_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Sample {
    fn fresh(self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) < TIMEOUT
    }
}

#[derive(Default, Debug)]
struct Clock {
    last: Option<Sample>,
    interrupted: bool,
}

impl Clock {
    fn restart(&mut self, frame: Frame, at: Instant, state: Status) {
        self.interrupted = false;
        self.last = Some(Sample {
            frame,
            at,
            previous: None,
            window: None,
            state,
            epoch: unique_id(),
            unwrapped: u64::from(frame.number),
        });
    }

    fn interrupt(&mut self, state: Status) {
        if let Some(old) = self.last {
            // Do not refresh a held label on a decode error or a stop byte.
            if old.state != state || old.previous.is_some() {
                self.restart(old.frame, old.at, state);
            }
            self.interrupted = true;
        }
    }

    // Exactly one frame per LTC / ArtTimeCode packet; a complete forward
    // MTC cycle spans two. No skip, seek or reverse run can fire a cue.
    fn observe(&mut self, frame: Frame, at: Instant, step: u32) {
        let Some(old) = self.last else {
            return self.restart(frame, at, Status::Acquiring);
        };
        if at < old.at {
            return self.interrupt(Status::Jump);
        }
        // A held label preceding a corrupt word is not the first valid
        // observation of the next run.
        if self.interrupted {
            return self.restart(frame, at, Status::Acquiring);
        }
        if old.frame == frame && old.state != Status::Locate {
            return; // duplicates do not maintain lock
        }
        if !old.fresh(at) || matches!(old.state, Status::Locate | Status::Lost) {
            return self.restart(frame, at, Status::Acquiring);
        }
        if frame.rate != old.frame.rate {
            return self.restart(frame, at, Status::Jump);
        }
        let day = frame.rate.day();
        let distance = (day + frame.number - old.frame.number) % day;
        if distance != step {
            let state = if distance >= day - 2 {
                Status::Reverse
            } else {
                Status::Jump
            };
            return self.restart(frame, at, state);
        }
        if old.state == Status::Reverse {
            return self.restart(frame, at, Status::Acquiring);
        }
        let mut state = old.state;
        if let Some(first) = old.previous {
            // Reject replayed buffers arriving as a burst, or an apparently
            // advancing but stalled clock. Permit scheduling jitter.
            let observed = at.saturating_duration_since(first).as_millis() as u64;
            let expected = frame.rate.millis(u64::from(step) * 2);
            if observed < expected / 2 || observed > expected * 2 {
                return self.restart(frame, at, Status::Jump);
            }
            state = Status::Locked;
        }
        self.last = Some(Sample {
            frame,
            at,
            previous: Some(old.at),
            window: old.previous,
            state,
            epoch: old.epoch,
            unwrapped: old.unwrapped + u64::from(step),
        });
    }
}

// Publish one fixed-size copy without blocking an audio/MIDI callback behind
// the UI. The epoch still records a discontinuity if a publication is skipped.
pub(crate) struct Latest<T = Sample> {
    value: Mutex<Option<T>>,
    missed: AtomicBool,
}

impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self { value: Mutex::new(None), missed: AtomicBool::new(false) }
    }
}

impl<T: Copy> Latest<T> {
    fn send(&self, value: Option<T>) {
        if let Ok(mut slot) = self.value.try_lock() {
            *slot = value;
            self.missed.store(false, Ordering::Release);
        } else {
            // A missed STOP / locate must not leave a stale lock readable.
            self.missed.store(true, Ordering::Release);
        }
    }

    pub(crate) fn read(&self) -> Option<T> {
        let value = *self.value.lock().ok()?;
        if self.missed.load(Ordering::Acquire) {
            None
        } else {
            value
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    Local,
    LtcLeft,
    LtcRight,
    Mtc,
    ArtNet,
}

impl Source {
    pub(crate) fn pcm_channel(self) -> Option<usize> {
        match self {
            Self::LtcLeft => Some(0),
            Self::LtcRight => Some(1),
            _ => None,
        }
    }
}

/// Per desk and deliberately not serialized. A recalled show cannot
/// implicitly subscribe to an external transport or resume a stopped cue.
#[derive(Default)]
pub(crate) struct Follower {
    art_sender: Option<std::net::IpAddr>,
    pub(crate) source: Source,
    delay_ms: i32,
    after: Option<Instant>,
    last: Option<Sample>,
    epoch: u64,
}

impl Follower {
    pub(crate) fn art_sender(&self) -> Option<std::net::IpAddr> {
        self.art_sender
    }

    pub(crate) fn choose_art_sender(&mut self, sender: Option<std::net::IpAddr>, now: Instant) {
        if self.source == Source::ArtNet && self.art_sender != sender {
            self.art_sender = sender;
            self.select(Source::ArtNet, now);
        }
    }

    pub(crate) fn art_sample(
        &self,
        automatic: Option<(std::net::IpAddr, Sample)>,
        senders: &ArtSenders,
    ) -> Option<Sample> {
        match self.art_sender {
            None => automatic.map(|(_, s)| s),
            Some(ip) => senders.sample(ip),
        }
    }

    pub(crate) fn select(&mut self, source: Source, now: Instant) {
        if self.source != source {
            self.delay_ms = 0;
        }
        self.source = source;
        self.after = Some(now);
        self.last = None;
        self.epoch = unique_id();
    }

    pub(crate) fn delay_ms(&self) -> i32 {
        self.delay_ms
    }

    pub(crate) fn set_delay_ms(&mut self, delay: i32) {
        let delay = delay.clamp(-2000, 2000);
        if delay != self.delay_ms {
            self.epoch = unique_id();
            self.delay_ms = delay;
        }
    }

    pub(crate) fn apply_delay(&self, elapsed_ms: u64) -> u64 {
        elapsed_ms.saturating_add_signed(-i64::from(self.delay_ms))
    }

    pub(crate) fn update(&mut self, sample: Option<Sample>, now: Instant) {
        if self.source == Source::Local {
            return;
        }
        let Some(sample) = sample.filter(|v| self.after.is_none_or(|cut| v.at > cut)) else {
            if let Some(old) = self.last.as_mut() {
                if old.state != Status::Lost {
                    old.state = Status::Lost;
                    self.after = Some(now);
                    self.epoch = unique_id();
                }
            }
            return;
        };
        if self.last.is_none_or(|v| v.epoch != sample.epoch) {
            self.epoch = unique_id();
        }
        self.last = Some(sample);
    }

    pub(crate) fn frame(&self) -> Option<Frame> {
        self.last.map(|v| v.frame)
    }

    pub(crate) fn status(&self, now: Instant) -> Status {
        let Some(sample) = self.last else {
            return Status::Waiting;
        };
        if !sample.fresh(now) {
            return Status::Lost;
        }
        if sample.state == Status::Locked
            && self
                .after
                .is_some_and(|cut| sample.window.is_none_or(|first| first <= cut))
        {
            return Status::Acquiring;
        }
        sample.state
    }

    // Raw unwrapped time, not an extrapolation. Apply latency to elapsed
    // time only after subtracting the operator's chosen show origin.
    pub(crate) fn position(&self, now: Instant) -> Option<(u64, u64)> {
        if self.status(now) != Status::Locked {
            return None;
        }
        let current = self.last?;
        Some((current.frame.rate.millis(current.unwrapped), self.epoch))
    }
}

#[cfg(test)]
mod tests;
