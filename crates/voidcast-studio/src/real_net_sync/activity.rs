//! A listening socket is not proof of traffic. These stamps describe data
//! accepted by the listener, not when the UI last polled or drained commands.
use super::*;

// Keep a single OSC tap visible, and tolerate slower static lighting updates.
const OSC_HOLD: Duration = Duration::from_secs(1);
const DMX_HOLD: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiveState {
    Off,
    Listening,
    Receiving,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stamp {
    at: Option<Instant>,
    sequence: u64,
}

impl Stamp {
    pub(super) fn mark(&mut self, sequence: u64) {
        self.at = Some(Instant::now());
        self.sequence = sequence;
    }

    fn status(self, now: Instant, hold: Duration, listening: bool, count: u64) -> ReceiveState {
        if !listening {
            return ReceiveState::Off;
        }
        if self.sequence != 0
            && count >= self.sequence
            && self
                .at
                .and_then(|t| now.checked_duration_since(t))
                .is_some_and(|age| age <= hold)
        {
            ReceiveState::Receiving
        } else {
            ReceiveState::Listening
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Traffic {
    pub(super) dj_epoch: u64,
    pub(super) prolink: Stamp,
    pub(super) stage: Stamp,
    pub(super) osc: Stamp,
    pub(super) dmx: Stamp,
}

impl HubState {
    pub(super) fn stage_presence(&mut self, exit: bool, now: Instant) {
        // An EXIT is not a new activity pulse. Keep only the most recent
        // remaining peer or numbered deck, retaining its original timestamp.
        let at = if exit {
            self.stage_devices
                .iter()
                .flatten()
                .filter(|peer| !peer.closed)
                .map(|peer| peer.seen)
                .chain(
                    self.decks
                        .iter()
                        .zip(self.deck_seen)
                        .filter_map(|(deck, seen)| {
                            (deck.online && deck.protocol == NetDeckProtocol::StageLinQ)
                                .then_some(seen)
                                .flatten()
                        }),
                )
                .max()
        } else {
            Some(now)
        };
        self.traffic.stage = Stamp {
            at,
            sequence: self.stagelinq_packets,
        };
    }
}

impl RealNetSyncHub {
    /// Pro DJ Link, StageLinQ, OSC, Art-Net. No lock, I/O or new snapshot
    /// (which would incorrectly drain commands) on the title-bar render path.
    pub(crate) fn indicators(&self, snap: &LiveNetSyncSnapshot, now: Instant) -> [ReceiveState; 4] {
        if !self.running.load(Ordering::Relaxed)
            || self.thread.as_ref().is_some_and(|t| t.is_finished())
        {
            return [ReceiveState::Off; 4];
        }
        let mut rx = if snap.tempo_sink.as_ptr() == Arc::as_ptr(&self.state) {
            snap.traffic
        } else {
            Traffic::default()
        };
        if rx.dj_epoch != self.dj_epoch {
            rx.prolink = Stamp::default();
            rx.stage = Stamp::default();
        }
        let p = &self.ports;
        let pioneer = p.prolink_50000.is_listening()
            || p.prolink_50001.is_listening()
            || p.prolink_50002.is_listening();
        [
            rx.prolink
                .status(now, DECK_TTL, pioneer, snap.prolink_packets),
            rx.stage.status(
                now,
                DECK_TTL,
                p.stagelinq_51337.is_listening(),
                snap.stagelinq_packets,
            ),
            rx.osc
                .status(now, OSC_HOLD, p.osc_7000.is_listening(), snap.osc_packets),
            rx.dmx.status(
                now,
                DMX_HOLD,
                p.artnet_6454.is_listening(),
                snap.artnet_packets,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_boundaries_use_the_last_accepted_frame_not_the_total_packet_count() {
        let start = Instant::now();
        let at = start + Duration::from_secs(1);
        let stamp = Stamp {
            at: Some(at),
            sequence: 12,
        };
        for hold in [OSC_HOLD, DMX_HOLD, DECK_TTL] {
            let end = at + hold;
            assert_eq!(stamp.status(start, hold, true, 12), ReceiveState::Listening);
            assert_eq!(stamp.status(end, hold, true, 12), ReceiveState::Receiving);
            assert_eq!(stamp.status(at, hold, false, 12), ReceiveState::Off);
            assert_eq!(stamp.status(at, hold, true, 11), ReceiveState::Listening);
            // More rejected datagrams must not refresh this stamp.
            assert_eq!(
                stamp.status(end + Duration::from_nanos(1), hold, true, 13),
                ReceiveState::Listening
            );
        }
    }
}
