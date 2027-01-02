//! One-shot editor audition. No click, media Plan, live source, program bus,
//! project storage or output selector is started or changed by this session.
use super::super::monitor::{self, Channel, Device, MediaOutput, PrivateRoute};
use super::{decode, mix};
use crate::{
    gpui_app::VoidCastStudioView,
    msg::{desk as m, Text},
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

mod clock;
use clock::{Lease, Pulse, MAX_MS, STARTUP};

const LOADING: u8 = 0;
const READY: u8 = 1;
const FINISHED: u8 = 2;
const ROUTE: u8 = 3;
const FILE: u8 = 4;
const LATE: u8 = 5;
const BUSY: u8 = 6;
const _: () = assert!(mix::SECONDS * 1000 == MAX_MS as usize);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static DEVICE: AtomicBool = AtomicBool::new(false);

struct Slot(&'static AtomicBool);
impl Slot {
    fn take(flag: &'static AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub(in crate::gpui_app) fn device_busy() -> bool {
    DEVICE.load(Ordering::SeqCst)
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::gpui_app) struct Route {
    device: Device,
    channel: Channel,
}

impl Route {
    pub(in crate::gpui_app) fn caption(&self) -> String {
        let side = match self.channel {
            Channel::Stereo => "L+R",
            Channel::Left => "L",
            Channel::Right => "R",
        };
        format!("{} · {side}", self.device.name)
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn song_route(&self) -> Option<Route> {
        let meter = &self.metronome;
        let device = meter.selection.as_ref()?;
        if meter.scanning.is_some() || !meter.devices.contains(device) {
            return None;
        }
        Some(Route {
            device: device.clone(),
            channel: meter.sound.channel,
        })
    }

    pub(in crate::gpui_app) fn song_route_matches(&self, route: &Route) -> bool {
        let meter = &self.metronome;
        meter.scanning.is_none()
            && meter.selection.as_ref() == Some(&route.device)
            && meter.sound.channel == route.channel
            && meter.devices.contains(&route.device)
    }

    pub(in crate::gpui_app) fn song_isolated(&self) -> bool {
        !self.metronome.monitoring()
            && !self.metronome.calibrating
            && self.network_panel.audio.source().is_none()
            && self.monitor_base_blocked().is_none()
    }
}

struct Flags {
    enabled: Arc<AtomicBool>,
    cancelled: AtomicBool,
    phase: AtomicU8,
}
impl Flags {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            enabled: Arc::new(AtomicBool::new(false)),
            cancelled: AtomicBool::new(false),
            phase: AtomicU8::new(LOADING),
        })
    }
    fn revoke(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.enabled.store(false, Ordering::SeqCst);
    }
    fn alive(&self) -> bool {
        !self.cancelled.load(Ordering::SeqCst)
    }

    // A live worker or open device is still silent. Require a fresh picture
    // on the one-shot channel before opening the callback's media gate.
    fn arm(&self, pulse: Pulse, now: Instant) -> Result<(), u8> {
        pulse.packet(now, 48_000, 0, 0).map_err(|_| LATE)?;
        if !self.alive() {
            return Err(LATE);
        }
        self.enabled.store(true, Ordering::SeqCst);
        if !self.alive() {
            self.enabled.store(false, Ordering::SeqCst);
            return Err(LATE);
        }
        Ok(())
    }
}

pub(in crate::gpui_app) struct Player {
    route: Route,
    flags: Arc<Flags>,
    tx: SyncSender<Pulse>,
    started: Instant,
    lease: Lease,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.flags.revoke();
    }
}

impl Player {
    pub(in crate::gpui_app) fn start(
        path: PathBuf,
        route: Route,
        offset: u32,
        remaining: u32,
    ) -> Result<Self, Text> {
        let slot = Slot::take(&ACTIVE).ok_or(m::AUTO_CHECK_BUSY)?;
        let flags = Flags::new();
        let owner = flags.clone();
        let worker_route = route.clone();
        let started = Instant::now();
        let (tx, rx) = mpsc::sync_channel(3);
        thread::Builder::new()
            .name("editor-phones".into())
            .spawn(move || {
                let _slot = slot;
                let result = run(
                    path,
                    worker_route,
                    offset,
                    remaining.min(MAX_MS),
                    started,
                    rx,
                    &owner,
                );
                owner.revoke();
                owner
                    .phase
                    .store(result.err().unwrap_or(FINISHED), Ordering::Release);
            })
            .map_err(|_| m::AUTO_CHECK_BUSY)?;
        Ok(Self {
            route,
            flags,
            tx,
            started,
            lease: Lease::default(),
        })
    }

    pub(in crate::gpui_app) fn route(&self) -> &Route {
        &self.route
    }

    pub(in crate::gpui_app) fn ready(
        &self,
        now: Instant,
        first: Option<Instant>,
    ) -> Result<bool, Text> {
        if first.is_none() && now.saturating_duration_since(self.started) >= STARTUP {
            return Err(m::AUTO_CHECK_LATE);
        }
        match self.flags.phase.load(Ordering::Acquire) {
            LOADING if self.flags.alive() => Ok(false),
            READY if self.flags.alive() => Ok(true),
            FINISHED => Err(m::AUTO_CHECK_END),
            ROUTE => Err(m::AUTO_CHECK_ROUTE),
            FILE => Err(m::AUTO_CHECK_FILE),
            BUSY => Err(m::AUTO_CHECK_BUSY),
            _ => Err(m::AUTO_CHECK_LATE),
        }
    }

    pub(in crate::gpui_app) fn picture(
        &mut self,
        now: Instant,
        first: Instant,
        elapsed: u32,
        shown: Option<u32>,
    ) -> Result<(), Text> {
        if elapsed >= MAX_MS {
            return Err(m::AUTO_CHECK_END);
        }
        let pulse = self
            .lease
            .renew(now, first, elapsed, shown)
            .map_err(|_| m::AUTO_CHECK_LATE)?;
        self.tx.try_send(pulse).map_err(|_| m::AUTO_CHECK_LATE)
    }
}

fn run(
    path: PathBuf,
    route: Route,
    offset: u32,
    span: u32,
    start: Instant,
    rx: Receiver<Pulse>,
    flags: &Flags,
) -> Result<(), u8> {
    if !flags.alive() || span == 0 {
        return Err(LATE);
    }
    // Validate the dedicated destination before asking for even a short decode.
    // The same worker owns COM/CoreAudio handles for the entire session.
    let private = PrivateRoute::new(&route.device).map_err(|_| ROUTE)?;
    if !monitor::devices()
        .map_err(|_| ROUTE)?
        .contains(&route.device)
    {
        return Err(ROUTE);
    }
    if !flags.alive() || start.elapsed() >= STARTUP {
        return Err(LATE);
    }
    let bytes = Zeroizing::new(decode::excerpt(&path, offset, &flags.cancelled).ok_or(FILE)?);
    drop(path);
    let frames = (bytes.len() / 4).min(span as usize * (mix::RATE / 1000));
    if frames == 0 {
        return Err(FILE);
    }
    // This interlock is released after the actual stream, not after a UI
    // request to close it. Do not block Program behind a slow file read.
    let _device = Slot::take(&DEVICE).ok_or(BUSY)?;
    if !flags.alive() || start.elapsed() >= STARTUP {
        return Err(LATE);
    }
    private.check().map_err(|_| ROUTE)?;
    let mut output = MediaOutput::open(&route.device, flags.enabled.clone()).map_err(|_| ROUTE)?;
    output.check().map_err(|_| ROUTE)?;
    private.check().map_err(|_| ROUTE)?;
    if !flags.alive() || start.elapsed() >= STARTUP {
        return Err(LATE);
    }
    flags.phase.store(READY, Ordering::Release);
    // There is no call to write before an actual displayed preview frame.
    let mut pulse = loop {
        if !flags.alive() || start.elapsed() >= STARTUP {
            return Err(LATE);
        }
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(pulse) => break pulse,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Err(LATE),
        }
    };
    flags.arm(pulse, Instant::now())?;
    let line = mix::Transport {
        generation: 1,
        head: 0.,
        start: 0.,
        end: frames as f64,
        speed: 1.,
        looping: false,
        level: 0.35,
    };
    let mut cursor = mix::Cursor::default();
    let mut pcm = Zeroizing::new(vec![0.0f32; 2 * 5376]); // 28 ms at 192 kHz
    let mut last_write = Instant::now();
    let mut previous_rate = None;
    while flags.alive() {
        loop {
            match rx.try_recv() {
                Ok(new) => pulse = new,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(LATE),
            }
        }
        output.check().map_err(|_| ROUTE)?;
        let (rate, room, queued) = output.room().map_err(|_| ROUTE)?;
        if previous_rate.replace(rate).is_some_and(|old| rate != old) {
            return Err(ROUTE);
        }
        let now = Instant::now();
        if !clock::in_time(now, last_write) {
            return Err(LATE);
        }
        let (at, n) = pulse.packet(now, rate, room, queued).map_err(|_| LATE)?;
        if line.position(at) >= line.end {
            return Ok(());
        }
        if n > 0 {
            let out = pcm.get_mut(..2 * n).ok_or(LATE)?;
            out.fill(0.);
            let has = cursor.add(out, rate, line, at, |i| {
                let mut pair = mix::stereo(&bytes, i)?;
                let fade = (frames.saturating_sub(i) as f32 / 480.).min(1.);
                pair.iter_mut().for_each(|v| *v *= fade);
                Some(pair)
            });
            if !has {
                return Ok(());
            }
            isolate(out, route.channel);
            private.check().map_err(|_| ROUTE)?;
            let before_write = Instant::now();
            pulse
                .packet(before_write, rate, room, queued)
                .map_err(|_| LATE)?;
            if !flags.alive()
                || !clock::in_time(before_write, last_write)
                || before_write.saturating_duration_since(now) > Duration::from_millis(12)
            {
                return Err(LATE);
            }
            output.write(out).map_err(|_| ROUTE)?;
            last_write = before_write;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn isolate(out: &mut [f32], channel: Channel) {
    if channel != Channel::Stereo {
        for frame in out.chunks_exact_mut(2) {
            let sample = (frame[0] + frame[1]) * 0.5;
            frame.fill(0.);
            frame[usize::from(channel == Channel::Right)] = sample;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_or_decoding_never_enables_audio_and_a_late_reply_stays_silent() {
        let flags = Flags::new();
        assert!(!flags.enabled.load(Ordering::Acquire));
        flags.phase.store(READY, Ordering::Release);
        assert!(!flags.enabled.load(Ordering::Acquire));
        let now = Instant::now();
        let picture = Lease::default().renew(now, now, 0, Some(0)).unwrap();
        assert_eq!(
            flags.arm(picture, now + Duration::from_millis(120)),
            Err(LATE)
        );
        assert!(!flags.enabled.load(Ordering::Acquire));
        let other = Flags::new();
        assert_eq!(other.arm(picture, now), Ok(()));
        assert!(other.enabled.load(Ordering::Acquire));
        other.revoke();
        assert_eq!(other.arm(picture, now), Err(LATE));
        assert!(!other.enabled.load(Ordering::Acquire));
    }

    #[test]
    fn cancellation_clears_the_stream_before_the_worker_can_reenter() {
        let flags = Flags::new();
        assert_eq!(flags.phase.load(Ordering::Acquire), LOADING);
        flags.revoke();
        flags.phase.store(READY, Ordering::Release); // late decoder result
        assert!(!flags.alive());
        assert!(!flags.enabled.load(Ordering::Acquire));
    }

    #[test]
    fn only_one_decoder_and_never_two_routes() {
        static F: AtomicBool = AtomicBool::new(false);
        let lease = Slot::take(&F).unwrap();
        assert!(Slot::take(&F).is_none());
        drop(lease);
        assert!(Slot::take(&F).is_some());
    }

    #[test]
    fn headphone_side_never_leaks_to_the_opposite_channel() {
        for (ch, expected) in [
            (Channel::Left, [0.5, 0., -0.5, 0.]),
            (Channel::Right, [0., 0.5, 0., -0.5]),
            (Channel::Stereo, [1., 0., -1., 0.]),
        ] {
            let mut samples = [1., 0., -1., 0.];
            isolate(&mut samples, ch);
            assert_eq!(samples, expected);
        }
    }
}
