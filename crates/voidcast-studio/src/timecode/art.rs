//! Art-Net 4 ArtTimeCode: the master stream only. It must not touch an
//! ArtDmx universe, its sequence number, or the DMX activity indicator.
use super::{Clock, Frame, Instant, Rate, Sample, Status};
use std::net::IpAddr;

// A lighting desk and a playback server may both send master timecode.
// Track a bounded set of clocks separately, without allocating on each
// datagram. The existing automatic follower still has its own acquisition
// window, and must never inherit the lock of a newly selected sender.
const MAX_ART_SENDERS: usize = 8;
const LIST_FOR: std::time::Duration = std::time::Duration::from_secs(2);
type Peer = (IpAddr, Clock);

#[derive(Clone, Debug, Default)]
pub(crate) struct ArtSenders([Option<(IpAddr, Sample)>; MAX_ART_SENDERS]);

impl ArtSenders {
    pub(crate) fn recent(&self, now: Instant) -> Vec<IpAddr> {
        let mut peers: Vec<_> = self
            .0
            .iter()
            .flatten()
            .filter(|(_, s)| now.saturating_duration_since(s.at) <= LIST_FOR)
            .map(|(ip, _)| *ip)
            .collect();
        peers.sort_unstable();
        peers
    }

    pub(crate) fn sample(&self, ip: IpAddr) -> Option<Sample> {
        self.0
            .iter()
            .flatten()
            .find(|(sender, _)| *sender == ip)
            .map(|(_, s)| *s)
    }
}

#[derive(Default, Debug)]
pub(crate) struct ArtInput {
    sender: Option<IpAddr>,
    clock: Clock,
    peers: [Option<Peer>; MAX_ART_SENDERS],
}

impl ArtInput {
    fn observe_sender(&mut self, ip: IpAddr, frame: Option<Frame>, now: Instant) {
        let known = self
            .peers
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|(sender, _)| *sender == ip));
        let Some(frame) = frame else {
            if let Some((_, clock)) = known.and_then(|i| self.peers[i].as_mut()) {
                clock.interrupt(Status::Jump);
            }
            return;
        };
        let index = if let Some(i) = known {
            i
        } else {
            // Fill empty slots before expiring inactive devices. A delayed
            // peer must never evict a live clock.
            let Some(i) = self.peers.iter().position(Option::is_none).or_else(|| {
                self.peers.iter().position(|entry| {
                    entry
                        .as_ref()
                        .and_then(|(_, c)| c.last)
                        .is_none_or(|s| !s.fresh(now))
                })
            }) else {
                return;
            };
            self.peers[i] = Some((ip, Clock::default()));
            i
        };
        if let Some((_, clock)) = &mut self.peers[index] {
            clock.observe(frame, now, 1);
        }
    }

    pub(crate) fn senders(&self) -> ArtSenders {
        ArtSenders(std::array::from_fn(|i| {
            let (ip, clock) = self.peers[i].as_ref()?;
            Some((*ip, clock.last?))
        }))
    }
    pub(crate) fn receive(&mut self, data: &[u8], ip: IpAddr, now: Instant) {
        if data.len() != 19
            || &data[..8] != b"Art-Net\0"
            || u16::from_le_bytes([data[8], data[9]]) != 0x9700
            || u16::from_be_bytes([data[10], data[11]]) < 14
            || data[13] != 0
        {
            return;
        }
        let frame = Rate::from_id(data[18])
            .and_then(|rate| Frame::new(rate, data[17], data[16], data[15], data[14]));
        self.observe_sender(ip, frame, now);
        let Some(frame) = frame else {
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
