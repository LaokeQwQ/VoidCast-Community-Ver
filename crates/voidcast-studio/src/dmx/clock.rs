//! Art-Net 4 §ArtSync. A clock never controls another sender's frames.
//! Until the first matching pulse we keep the normal, immediate DMX path.
use super::*;

const SYNC_LOSS: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct Clock {
    // Each sender clocks only the Port-Addresses it actually owns.
    pub(super) pulses: BTreeMap<IpAddr, Instant>,
    // Before the first frame of each universe in this interval. The latest
    // raw frame remains in streams, available to the monitor and Learn.
    pub(super) pending: BTreeMap<u16, (IpAddr, Option<Arc<ArtNetSample>>)>,
}

#[derive(Default)]
pub(super) struct Stats {
    pub(super) force_baseline: bool,
    pub(super) rate: Option<f32>,
    pub(super) conflict: Option<Instant>,
}

impl Stats {
    pub(super) fn update(&mut self, at: Instant, previous: Option<&Arc<ArtNetSample>>) {
        let Some(old) = previous else {
            *self = Self::default();
            return;
        };
        let delta = at.saturating_duration_since(old.received).as_secs_f32();
        if delta >= 0.001 {
            let instant = delta.recip();
            self.rate = Some(self.rate.map_or(instant, |v| v + (instant - v) * 0.2));
        }
    }
}

impl DmxRouter {
    pub(crate) fn last_seen(&self, universe: u16) -> Option<Instant> {
        self.streams.get(&universe).map(|s| s.received)
    }

    pub(crate) fn physical(&self, universe: u16) -> Option<u8> {
        Some(self.current(universe)?.frame.physical)
    }

    pub(crate) fn rate(&self, universe: u16) -> Option<f32> {
        self.current(universe)?;
        self.stats.get(&universe)?.rate
    }

    pub(crate) fn source_conflict(&self, universe: u16) -> bool {
        self.online(universe)
            && self
                .stats
                .get(&universe)
                .and_then(|s| s.conflict)
                .is_some_and(|at| at.elapsed() <= HOLD)
    }

    pub(crate) fn sync_active(&self, universe: u16) -> bool {
        self.source(universe)
            .and_then(|ip| self.clock.pulses.get(&ip))
            .is_some_and(|at| at.elapsed() < SYNC_LOSS)
    }

    fn reset_sender(&mut self, source: IpAddr) {
        self.clock
            .pending
            .retain(|_, (sender, _)| *sender != source);
        // Preserve the meter, sequence cursor and source lock. A missing
        // baseline disarms triggers before evaluating this source's next GO.
        for (&u, frame) in &self.streams {
            if frame.source == source {
                self.stats.entry(u).or_default().force_baseline = true;
            }
        }
    }

    pub(super) fn expire_clock(&mut self, source: IpAddr, at: Instant) {
        if self
            .clock
            .pulses
            .get(&source)
            .is_some_and(|pulse| at.saturating_duration_since(*pulse) >= SYNC_LOSS)
        {
            self.clock.pulses.remove(&source);
            self.reset_sender(source);
        }
    }

    pub(crate) fn receive_sync(
        &mut self,
        source: IpAddr,
        at: Instant,
        now: Instant,
        out: &mut Vec<NetSyncCommand>,
    ) {
        if now
            .checked_duration_since(at)
            .is_none_or(|age| age > MAX_LATENCY)
        {
            return;
        }
        self.expire_clock(source, at);
        let pulse = self.clock.pulses.get(&source);
        // Compare with the last accepted DMX source on each universe.
        // Interleaved traffic from another console is not a clock change.
        if pulse.is_some_and(|p| *p > at)
            || !self.streams.values().any(|s| {
                s.source == source
                    && s.received <= at
                    && (pulse.is_some() || at.duration_since(s.received) < SYNC_LOSS)
            })
        {
            return;
        }
        if pulse.is_none() && self.clock.pulses.len() >= MAX_STREAMS {
            // A new source with an accepted stream must have displaced at
            // least one previous owner. Bound clocks exactly like streams.
            self.clock
                .pulses
                .retain(|ip, _| self.streams.values().any(|s| s.source == *ip));
        }
        self.clock.pulses.insert(source, at);
        let mut pending = Vec::new();
        self.clock.pending.retain(|u, (sender, previous)| {
            if *sender != source {
                return true;
            }
            pending.push((*u, previous.take()));
            false
        });
        // Commit or reject one sender's transaction, leaving the rest intact.
        if pending.iter().any(|(u, _)| {
            self.streams.get(u).is_none_or(|s| {
                s.source != source
                    || s.received > at
                    || now
                        .checked_duration_since(s.received)
                        .is_none_or(|age| age > MAX_LATENCY)
            })
        }) {
            self.reset_sender(source);
            return;
        }
        for (u, previous) in pending {
            let frame = Arc::clone(&self.streams[&u]);
            self.map_frame(&frame, previous, out);
        }
    }

    pub(crate) fn wire_command(
        &mut self,
        command: &NetSyncCommand,
        now: Instant,
        out: &mut Vec<NetSyncCommand>,
    ) {
        match command {
            NetSyncCommand::ArtNetDmx { sample, .. } => self.receive(sample, now, out),
            NetSyncCommand::ArtSync { source, received } => {
                self.receive_sync(*source, *received, now, out)
            }
            _ => {}
        }
    }
}
