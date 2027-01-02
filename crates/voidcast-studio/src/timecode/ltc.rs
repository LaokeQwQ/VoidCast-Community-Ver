//! Worker-side, pre-gain LTC tap. Keep BMC state across arbitrary PCM packet
//! boundaries, never average channels, and never retain a sample buffer.
use super::{Clock, Duration, Frame, Instant, Latest, Ordering, Rate, Sample, Status};
use std::sync::atomic::AtomicU64;

#[derive(Default)]
pub(crate) struct LtcPort {
    // Low two bits: 0 = disabled, 1 = left / mono, 2 = right.
    // A rapid off/on must never reuse an in-flight bridge reply.
    pub(super) ticket: AtomicU64,
    pub(super) latest: Latest<(u64, Sample)>,
}

impl LtcPort {
    pub(crate) fn select(&self, channel: Option<usize>) -> Option<Sample> {
        let code = match channel {
            Some(0) => 1,
            Some(1) => 2,
            _ => 0,
        };
        let ticket = self.ticket.load(Ordering::Acquire);
        if ticket & 3 != code {
            let next = if code == 0 { 0 } else { (super::unique_id() << 2) | code };
            self.ticket.store(next, Ordering::Release);
            return None;
        }
        if code == 0 { None } else { self.read(ticket) }
    }

    pub(super) fn read(&self, ticket: u64) -> Option<Sample> {
        let (tag, sample) = self.latest.read()?;
        (ticket == tag).then_some(sample)
    }
}

#[derive(Default)]
pub(crate) struct PcmReader {
    ticket: u64,
    hz: u32,
    decoder: Biphase,
    clock: Clock,
}

impl PcmReader {
    pub(crate) fn process(&mut self, pcm: &[f32], channels: usize, hz: u32, port: &LtcPort) {
        if port.ticket.load(Ordering::Relaxed) != 0 || self.ticket != 0 {
            self.process_at(pcm, channels, hz, port, Instant::now());
        }
    }

    pub(crate) fn process_at(
        &mut self,
        pcm: &[f32],
        channels: usize,
        hz: u32,
        port: &LtcPort,
        last: Instant,
    ) {
        let ticket = port.ticket.load(Ordering::Acquire);
        let channel = (ticket & 3) as u8;
        if ticket != self.ticket || hz != self.hz {
            // A driver reset creates a fresh reader but reuses the session
            // mailbox. Never expose the previous run while acquiring sync.
            port.latest.send(None);
            *self = Self {
                ticket,
                hz,
                ..Self::default()
            };
        }
        if channel == 0 || usize::from(channel) > channels || !(16_000..=384_000).contains(&hz) {
            return;
        }
        let frames = pcm.len() / channels;
        for (i, values) in pcm.chunks_exact(channels).enumerate() {
            let level = values[usize::from(channel - 1)];
            let Some(decoded) = self.decoder.push(level, hz) else {
                continue;
            };
            match decoded {
                Ok((frame, reverse)) => {
                    let age = Duration::from_secs_f64((frames - i - 1) as f64 / f64::from(hz));
                    let Some(at) = last.checked_sub(age) else {
                        continue;
                    };
                    if reverse {
                        self.clock.restart(frame, at, Status::Reverse);
                    } else {
                        self.clock.observe(frame, at, 1);
                    }
                }
                Err(()) => self.clock.interrupt(Status::Jump),
            }
            if port.ticket.load(Ordering::Acquire) == ticket {
                port.latest.send(self.clock.last.map(|sample| (ticket, sample)));
            }
        }
    }
}

#[derive(Default)]
struct Biphase {
    pos: u64,
    previous_edge: Option<u64>,
    high: Option<bool>,
    peak: f32,
    half: bool,
    bits: u128,
    since_sync: u8,
    sync: Option<(u64, bool)>,
    cadence: Cadence,
}

// A single LTC codeword often differs by less than one sample between
// integer and 1000/1001 rates. Measure a bounded sync-to-sync window in
// samples. JACK scheduling, UI cadence and packet sizes do not enter it.
#[derive(Default)]
struct Cadence {
    base: Option<Rate>,
    periods: [u64; 24],
    next: usize,
    length: usize,
    total: u64,
}

impl Cadence {
    fn resolve(&mut self, base: Rate, samples: u64, hz: u32) -> Result<Option<Rate>, ()> {
        if self.base != Some(base) {
            let changed = self.base.is_some();
            *self = Self { base: Some(base), ..Self::default() };
            if changed {
                return Err(());
            }
        }
        if !matches!(base, Rate::Film | Rate::Thirty) {
            return Ok(Some(base));
        }

        self.total = self.total + samples - self.periods[self.next];
        self.periods[self.next] = samples;
        self.next = (self.next + 1) % self.periods.len();
        self.length = (self.length + 1).min(self.periods.len());
        if self.length < 5 {
            return Ok(None);
        }

        let reference = u64::from(hz) * self.length as u64;
        let measured = self.total * u64::from(base.nominal());
        let pulled = measured * 2000 > reference * 2001;
        let expected = reference * if pulled { 1001 } else { 1000 };
        // One sample of quantization plus 250 ppm; don't publish a
        // nominally locked rate for an unsupported varispeed signal.
        let tolerance = 1000 * u64::from(base.nominal()) + expected / 4000;
        if (measured * 1000).abs_diff(expected) > tolerance {
            return Err(());
        }
        Ok(Some(match (base, pulled) {
            (Rate::Film, true) => Rate::FilmPull,
            (Rate::Thirty, true) => Rate::NtscNdf,
            _ => base,
        }))
    }
}

impl Biphase {
    // None: partial input. Err: lost framing or a bad code after sync.
    fn push(&mut self, sample: f32, hz: u32) -> Option<Result<(Frame, bool), ()>> {
        self.pos += 1;
        let v = if sample.is_finite() {
            sample.clamp(-1., 1.)
        } else {
            0.
        };
        self.peak = (self.peak * 0.9995).max(v.abs());
        let threshold = (self.peak * 0.15).max(0.008);
        if v.abs() < threshold || self.high == Some(v > 0.) {
            return None;
        }
        self.high = Some(v > 0.);
        let prev = self.previous_edge.replace(self.pos)?;
        let us = (self.pos - prev) * 1_000_000 / u64::from(hz);
        // ST 12-1 §9: 80 data bits per frame. A 1 has two half cells;
        // a 0 has one full cell. Allow edge quantization down to 16 kHz.
        let one = match us {
            135..=334 => {
                self.half = !self.half;
                if self.half {
                    return None;
                }
                true
            }
            335..=625 if !self.half => false,
            _ => {
                self.half = false;
                self.bits = 0;
                self.since_sync = 0;
                return self.sync.take().map(|_| Err(()));
            }
        };
        self.bits = (self.bits << 1) | u128::from(one);
        self.since_sync = self.since_sync.saturating_add(1);
        let reverse = match self.bits as u16 {
            0x3ffd => false,
            0xbffc => true,
            _ if self.since_sync >= 80 && self.sync.is_some() => {
                self.sync = None;
                return Some(Err(()));
            }
            _ => return None,
        };
        let count = std::mem::take(&mut self.since_sync);
        let Some((previous, old_reverse)) = self.sync.replace((self.pos, reverse)) else {
            self.cadence = Cadence::default();
            return None;
        };
        if count != 80 || reverse != old_reverse {
            self.cadence = Cadence::default();
            return Some(Err(()));
        }
        // Forward: payload then sync. Reverse: payload between the two
        // reverse markers belongs to the frame immediately before this one.
        let data = (self.bits >> 16) as u64;
        let data = if reverse { data } else { data.reverse_bits() };
        let fps = f64::from(hz) / (self.pos - previous) as f64;
        let Some(mut frame) = decode(data, fps) else {
            self.cadence = Cadence::default();
            return Some(Err(()));
        };
        match self.cadence.resolve(frame.rate, self.pos - previous, hz) {
            Ok(Some(rate)) => frame.rate = rate,
            Ok(None) => return None,
            Err(()) => return Some(Err(())),
        }
        Some(Ok((frame, reverse)))
    }
}

fn decode(data: u64, fps: f64) -> Option<Frame> {
    // LTC has no explicit rate field. Infer nominal rate from sync-to-sync
    // sample distance, not UI cadence, and use bit 10 only at nominal 30.
    let rate = match fps {
        23.6..=24.4 => Rate::Film,
        24.6..=25.4 => Rate::Pal,
        29.5..=30.5 if data & (1 << 10) != 0 => Rate::NtscDf,
        29.5..=30.5 => Rate::Thirty,
        _ => return None,
    };
    let bcd = |start: u32, mask: u64| {
        let unit = ((data >> start) & 15) as u8;
        let ten = ((data >> (start + 8)) & mask) as u8;
        (unit < 10).then_some(ten * 10 + unit)
    };
    Frame::new(rate, bcd(48, 3)?, bcd(32, 7)?, bcd(16, 7)?, bcd(0, 3)?)
}
