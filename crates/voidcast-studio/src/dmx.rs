//! Receive-only console routing for Studio. The listener timestamps a bounded
//! queue of complete ArtDmx datagrams. This state belongs to the desk, so no
//! network thread can edit a show, persist a live arm, or trigger a cue itself.
#![cfg_attr(not(feature = "gpui-ui"), allow(dead_code, unused_imports))]

mod clock;
mod patch;
use crate::real_net_sync::{ArtNetSample, NetSyncCommand};
pub(crate) use patch::{DmxBinding, DmxPatch, DmxPreset, DmxTarget};
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Match the existing DMX activity indicator. On loss, hold Program, never
// manufacture a zero frame. An old UI backlog must not replay a late GO.
const HOLD: Duration = Duration::from_secs(2);
const MAX_LATENCY: Duration = Duration::from_millis(300);
const MAX_STREAMS: usize = 384;
const MAX_PEERS: usize = 32;
const LEARN_DELTA: u8 = 4;

fn usable(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if !v.is_unspecified() && !v.is_broadcast() && !v.is_multicast())
}

// Art-Net 4 ArtDmx sequence runs 1..=255 (0 disables sequencing).
// Accept only the forward half of that ring; after loss a new clock starts.
fn follows(previous: u8, next: u8) -> bool {
    previous == 0
        || next == 0
        || (1..=127).contains(&((u16::from(next) + 255 - u16::from(previous)) % 255))
}

fn fresh(sample: &ArtNetSample, now: Instant) -> bool {
    now.checked_duration_since(sample.received)
        .is_some_and(|age| age <= HOLD)
}

struct Learn {
    // An isolated byte cannot identify the high/low end of a 16-bit
    // attribute. Verify the selected pair instead of guessing from jitter.
    pair: Option<DmxPatch>,
    universe: u16,
    target: DmxTarget,
    started: Instant,
    // Compare to a fixed baseline so even slow one-count fader moves learn.
    base: Option<Arc<ArtNetSample>>,
}

impl Learn {
    fn observe(&mut self, next: &Arc<ArtNetSample>, continuous: bool) -> Option<DmxBinding> {
        if self.universe != next.frame.universe {
            return None;
        }
        let Some(base) = self.base.as_ref().filter(|base| {
            continuous
                && next.received >= self.started
                && base.frame.channels_len == next.frame.channels_len
        }) else {
            self.base = Some(Arc::clone(next));
            return None;
        };
        let before = base.channels();
        let after = next.channels();
        if let Some(pair) = self.pair {
            let change = pair.read(before)?.abs_diff(pair.read(after)?);
            return (change >= u16::from(LEARN_DELTA)).then_some(DmxBinding {
                channel: pair.coarse(),
                ..pair.binding
            });
        }
        let mut largest = LEARN_DELTA - 1;
        let mut found = None;
        for (index, (&a, &b)) in before.iter().zip(after).enumerate() {
            let change = a.abs_diff(b);
            if change > largest {
                largest = change;
                found = Some(DmxBinding {
                    universe: self.universe,
                    channel: index as u16 + 1,
                    target: self.target,
                });
            }
        }
        found
    }
}

#[derive(Default)]
pub(crate) struct DmxRouter {
    patches: Vec<DmxPatch>,
    preferred: Option<IpAddr>,
    peers: BTreeMap<IpAddr, Instant>,
    streams: BTreeMap<u16, Arc<ArtNetSample>>,
    stats: BTreeMap<u16, clock::Stats>,
    clock: clock::Clock,
    // Only a low crossing in this live epoch arms a trigger.
    ready: BTreeSet<DmxTarget>,
    enabled_since: Option<Instant>,
    learn: Option<Learn>,
    candidate: Option<DmxBinding>,
    session: Option<(u64, u64)>,
    consumed: u64,
}

impl DmxRouter {
    pub(crate) fn manual(&self) -> bool {
        self.enabled_since.is_none()
    }

    pub(crate) fn set_manual(&mut self, manual: bool) {
        self.cancel_learn();
        self.ready.clear();
        self.clock.pending.clear();
        self.enabled_since = (!manual && !self.patches.is_empty()).then(Instant::now);
    }

    pub(crate) fn learn(&mut self, target: DmxTarget, universe: u16) {
        self.set_manual(true);
        if universe > patch::MAX_UNIVERSE || !target.valid() {
            return;
        }
        self.learn = Some(Learn {
            pair: None,
            universe,
            target,
            started: Instant::now(),
            base: self.current(universe).cloned(),
        });
    }

    pub(crate) fn learn_patch(&mut self, patch: DmxPatch) {
        self.learn(patch.binding.target, patch.binding.universe);
        if let Some(learn) = &mut self.learn {
            learn.pair = patch.fine.then_some(patch);
        }
    }

    pub(crate) fn learning(&self) -> Option<DmxTarget> {
        self.learn.as_ref().map(|l| l.target)
    }

    pub(crate) fn learned(&self) -> Option<DmxBinding> {
        self.candidate
    }

    pub(crate) fn cancel_learn(&mut self) {
        self.learn = None;
        self.candidate = None;
    }

    pub(crate) fn preferred_source(&self) -> Option<IpAddr> {
        self.preferred
    }

    pub(crate) fn set_source(&mut self, source: Option<IpAddr>) {
        if source != self.preferred && source.is_none_or(usable) {
            self.set_manual(true);
            self.preferred = source;
            self.clear_streams();
        }
    }

    pub(crate) fn sources(&self) -> Vec<IpAddr> {
        let now = Instant::now();
        self.peers
            .iter()
            .filter_map(|(&ip, &at)| (now.saturating_duration_since(at) <= HOLD).then_some(ip))
            .collect()
    }

    fn current(&self, universe: u16) -> Option<&Arc<ArtNetSample>> {
        self.streams
            .get(&universe)
            .filter(|s| fresh(s, Instant::now()))
    }

    pub(crate) fn source(&self, universe: u16) -> Option<IpAddr> {
        Some(self.current(universe)?.source)
    }

    pub(crate) fn online(&self, universe: u16) -> bool {
        self.current(universe).is_some()
    }

    pub(crate) fn value(&self, universe: u16, channel: u16) -> Option<u8> {
        let index = usize::from(channel.checked_sub(1)?);
        self.current(universe)?.channels().get(index).copied()
    }

    pub(crate) fn raw_value(&self, patch: DmxPatch) -> Option<u16> {
        patch.read(self.current(patch.binding.universe)?.channels())
    }

    pub(crate) fn disconnect(&mut self) {
        self.set_manual(true);
        self.session = None;
        self.consumed = 0;
        self.peers.clear();
        self.clear_streams();
    }

    fn clear_streams(&mut self) {
        self.stats.clear();
        self.clock = Default::default();
        self.streams.clear();
    }

    pub(crate) fn begin_batch(&mut self, project: u64, listener: u64, perform: bool, now: Instant) {
        let key = (project, listener);
        if self.session.is_some_and(|old| old != key) {
            self.disconnect();
        }
        self.session = Some(key);
        if !perform {
            self.cancel_learn();
            self.rebase(now);
        }
    }

    /// A cloned UI snapshot is not another burst, even when a desk sends
    /// ArtDmx with sequence disabled. The listener stamps every accepted packet.
    pub(crate) fn claim_batch(&mut self, packets: u64) -> bool {
        if packets <= self.consumed {
            return false;
        }
        self.consumed = packets;
        true
    }

    fn priority(&self, universe: u16) -> bool {
        self.learn
            .as_ref()
            .is_some_and(|learn| learn.universe == universe)
            || self
                .patches
                .binary_search_by_key(&universe, |p| p.binding.universe)
                .is_ok()
    }

    pub(crate) fn rebase(&mut self, now: Instant) {
        self.ready.clear();
        self.clock.pending.clear();
        self.enabled_since = self.enabled_since.map(|_| now);
        if let Some(learn) = &mut self.learn {
            learn.base = None;
        }
    }

    pub(crate) fn receive(
        &mut self,
        sample: &Arc<ArtNetSample>,
        now: Instant,
        commands: &mut Vec<NetSyncCommand>,
    ) {
        let at = sample.received;
        let ip = sample.source;
        let frame = &sample.frame;
        let u = frame.universe;
        if !usable(ip)
            || u > patch::MAX_UNIVERSE
            || !(2..=512).contains(&frame.channels_len)
            || !frame.channels_len.is_multiple_of(2)
            || at > now
        {
            return;
        }
        if !self.peers.contains_key(&ip) && self.peers.len() >= MAX_PEERS {
            self.peers
                .retain(|_, seen| now.saturating_duration_since(*seen) <= HOLD);
        }
        if self.peers.len() < MAX_PEERS || self.peers.contains_key(&ip) {
            self.peers.insert(ip, at);
        }
        if self.preferred.is_some_and(|chosen| ip != chosen) {
            return;
        }

        // Source lock is per Port-Address, including Physical. No HTP/LTP
        // merge: mixing two consoles can invent a rising edge or a 16-bit value.
        let last = self.streams.get(&u);
        if last.is_some_and(|old| old.received > at) {
            return;
        }
        let previous = last.filter(|s| fresh(s, at));
        if let Some(old) = previous {
            if old.source != ip || old.frame.physical != frame.physical {
                self.stats.entry(u).or_default().conflict = Some(at);
                return;
            }
            if !follows(old.frame.sequence, frame.sequence) {
                return;
            }
        }
        if now.duration_since(at) > MAX_LATENCY {
            self.streams.remove(&u);
            self.stats.remove(&u);
            return;
        }
        if previous.is_none() && self.streams.len() >= MAX_STREAMS {
            self.streams.retain(|_, s| fresh(s, at));
            self.stats.retain(|key, _| self.streams.contains_key(key));
            if self.streams.len() >= MAX_STREAMS {
                // Monitoring a busy house LAN must not starve a patched
                // universe or the one the operator is actively learning.
                if !self.priority(u) {
                    return;
                }
                let Some(key) = self.streams.keys().copied().find(|&k| !self.priority(k)) else {
                    return;
                };
                self.streams.remove(&key);
                self.stats.remove(&key);
            }
        }
        let previous = self
            .streams
            .insert(u, Arc::clone(sample))
            .filter(|old| fresh(old, at));

        self.stats
            .entry(u)
            .or_default()
            .update(at, previous.as_ref());
        self.expire_clock(ip, at);
        if previous.is_none() {
            self.clock.pending.remove(&u);
        }
        if let Some(learn) = &mut self.learn {
            if let Some(found) = learn.observe(sample, previous.is_some()) {
                // No silent overwrites: only the confirmation button patches.
                self.candidate = Some(found);
                self.learn = None;
            }
            return;
        }
        let Some(start) = self.enabled_since.filter(|&start| at >= start) else {
            return;
        };
        let reset = self
            .stats
            .get_mut(&u)
            .is_some_and(|stats| std::mem::take(&mut stats.force_baseline));
        let last = previous.filter(|old| !reset && old.received >= start);
        if self.clock.pulses.contains_key(&ip) {
            if self.priority(u) {
                let (_, before) = self.clock.pending.entry(u).or_insert((ip, last));
                // A shorter packet invalidates the missing tail even if the
                // next packet restores it before Sync. Keep unaffected slots.
                if let Some(base) = before.as_mut() {
                    if frame.channels_len < base.frame.channels_len {
                        Arc::make_mut(base).frame.channels_len = frame.channels_len;
                    }
                }
            }
            return;
        }
        self.map_frame(sample, last, commands);
    }

    fn map_frame(
        &mut self,
        sample: &Arc<ArtNetSample>,
        last: Option<Arc<ArtNetSample>>,
        commands: &mut Vec<NetSyncCommand>,
    ) {
        let u = sample.frame.universe;
        let first = self.patches.partition_point(|p| p.binding.universe < u);
        for &patch in self.patches[first..]
            .iter()
            .take_while(|p| p.binding.universe == u)
        {
            let target = patch.binding.target;
            let Some(value) = patch.read(sample.channels()) else {
                self.ready.remove(&target);
                continue;
            };
            let old = last.as_ref().and_then(|s| patch.read(s.channels()));
            if matches!(
                target,
                DmxTarget::ClipTrigger(..) | DmxTarget::ColumnTrigger(_)
            ) {
                let high = sample.channels()[usize::from(patch.coarse() - 1)];
                if old.is_none() {
                    self.ready.remove(&target);
                }
                if high <= 96 {
                    self.ready.insert(target);
                } else if high >= 128 && self.ready.remove(&target) {
                    commands.push(target.command(1.));
                }
            } else if old.is_some_and(|v| v != value) {
                let scale = if patch.fine { 65535. } else { 255. };
                commands.push(target.command(f32::from(value) / scale));
            }
        }
    }
}

impl DmxTarget {
    fn command(self, value: f32) -> NetSyncCommand {
        use NetSyncCommand::*;
        match self {
            Self::MasterOpacity => SetMasterOpacity(value),
            Self::Crossfader => SetCrossfader(value),
            Self::LayerOpacity(row) => SetLayerOpacity {
                layer: usize::from(row),
                value,
            },
            Self::ClipTrigger(row, col) => TriggerClip {
                layer: usize::from(row),
                col: usize::from(col),
                active: true,
            },
            Self::ColumnTrigger(col) => TriggerColumn(usize::from(col)),
            Self::FxOpacity(slot) => SetFxOpacity {
                slot: usize::from(slot),
                value,
            },
            Self::FxParameter(slot) => SetFxParameter {
                slot: usize::from(slot),
                value,
            },
            Self::ClipSpeed => SetClipSpeed(0.1 + 3.9 * value),
        }
    }
}

#[cfg(test)]
mod tests;
