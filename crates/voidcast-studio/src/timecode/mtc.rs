//! MTC travels separately from MIDI Learn. A complete SysEx address is
//! a locate, never a running clock. Only uninterrupted quarter frames count.
use super::{Clock, Duration, Frame, Instant, Latest, Rate, Status};

#[derive(Default)]
pub(crate) struct MidiReader {
    clock: Clock,
    parts: [u8; 8],
    next: Option<(u8, Instant)>,
    reverse: bool,
}

impl MidiReader {
    pub(crate) fn receive(&mut self, data: &[u8], now: Instant, output: &Latest) {
        match *data {
            [0xf1, value] if value < 128 => {
                if !self.quarter(value, now) {
                    return;
                }
            }
            [0xf0, 0x7f, device, 1, 1, hours, minutes, seconds, frames, 0xf7]
                if device < 128 && hours < 128 =>
            {
                self.next = None;
                if let Some(frame) = Rate::from_id(hours >> 5)
                    .and_then(|rate| Frame::new(rate, hours & 31, minutes, seconds, frames))
                {
                    self.clock.restart(frame, now, Status::Locate);
                } else {
                    self.clock.interrupt(Status::Jump);
                }
            }
            [0xfc] | [0xff] => {
                self.next = None;
                self.clock.interrupt(Status::Lost);
            }
            [0xf1, ..] => {
                self.next = None;
                self.clock.interrupt(Status::Jump);
            }
            _ => return,
        }
        output.send(self.clock.last);
    }

    // Return true only when a value or a discontinuity needs publishing.
    fn quarter(&mut self, data: u8, now: Instant) -> bool {
        let index = data >> 4;
        let nibble = data & 15;
        let mut interrupted = false;
        if let Some((wanted, previous)) = self.next {
            if index != wanted
                || now < previous
                || now.saturating_duration_since(previous) > Duration::from_millis(55)
            {
                self.next = None;
                self.clock.interrupt(Status::Jump);
                interrupted = true;
            }
        }
        if self.next.is_none() {
            if index != 0 && index != 7 {
                self.clock.interrupt(Status::Jump);
                return true;
            }
            self.reverse = index == 7;
            if self.reverse {
                self.clock.interrupt(Status::Reverse);
                interrupted = true;
            }
        }

        self.parts[index as usize] = nibble;
        if (self.reverse && index != 0) || (!self.reverse && index != 7) {
            self.next = Some((if self.reverse { index - 1 } else { index + 1 }, now));
            return interrupted;
        }
        self.next = None;
        let [f, ff, s, ss, m, mm, h, hh] = self.parts;
        let Some(frame) = Rate::from_id(hh >> 1).and_then(|rate| {
            Frame::new(
                rate,
                h | ((hh & 1) << 4),
                m | (mm << 4),
                s | (ss << 4),
                f | (ff << 4),
            )
        }) else {
            self.clock.interrupt(Status::Jump);
            return true;
        };
        if self.reverse {
            self.clock.restart(frame, now, Status::Reverse);
        } else {
            // MTC / RFC 4695 App. B: the first forward nibble is two
            // frames old by the time the complete address is known.
            self.clock.observe(frame.advance(2), now, 2);
        }
        true
    }
}
