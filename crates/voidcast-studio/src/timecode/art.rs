//! Art-Net 4 ArtTimeCode: the master stream only. It must not touch an
//! ArtDmx universe, its sequence number, or the DMX activity indicator.
use super::{Clock, Frame, Instant, Rate, Sample, Status};
use std::net::IpAddr;

#[derive(Default, Debug)]
pub(crate) struct ArtInput {
    sender: Option<IpAddr>,
    clock: Clock,
}

impl ArtInput {
    pub(crate) fn receive(&mut self, data: &[u8], ip: IpAddr, now: Instant) {
        if data.len() != 19
            || &data[..8] != b"Art-Net\0"
            || u16::from_le_bytes([data[8], data[9]]) != 0x9700
            || u16::from_be_bytes([data[10], data[11]]) < 14
            || data[13] != 0
        {
            return;
        }
        let Some(frame) = Rate::from_id(data[18])
            .and_then(|rate| Frame::new(rate, data[17], data[16], data[15], data[14]))
        else {
            if self.sender == Some(ip) {
                self.clock.interrupt(Status::Jump);
            }
            return;
        };

        // A second console cannot stitch its frames into the first one's
        // lock. After timeout it must establish a new continuous run.
        if self.sender != Some(ip) {
            if self.clock.last.is_some_and(|old| old.fresh(now)) {
                return;
            }
            self.sender = Some(ip);
            self.clock = Clock::default();
        }
        self.clock.observe(frame, now, 1);
    }

    pub(crate) fn snapshot(&self) -> Option<(IpAddr, Sample)> {
        Some((self.sender?, self.clock.last?))
    }
}
