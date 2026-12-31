//! Anonymous program-bus transitions. No polling, I/O or wall-clock reads here.
use super::super::{bpm_bucket, dwell_bucket, LocalAffinityHistory};

type Active = [Option<String>; 4];

#[derive(Default)]
pub(super) struct Tracker {
    active: Active,
    // A baseline observation is active, but has no launch to close.
    launches: [Option<Launch>; 4],
    last_ms: Option<u64>,
}

struct Launch {
    started: u64,
    checkpoint: u16,
}

impl Tracker {
    /// Forget the mix without inferring a stop. The next frame, including
    /// an empty frame, establishes a new baseline without teaching a launch.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn observe(
        &mut self,
        history: &mut LocalAffinityHistory,
        active: Active,
        at_ms: u64,
        bpm: Option<f32>,
    ) -> bool {
        if !history.enabled
            || active
                .iter()
                .flatten()
                .any(|id| id.len() != 16 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            // A malformed frame must never place a title/path in the log,
            // or pretend a missing row deliberately switched to silence.
            self.reset();
            return false;
        }
        if self.last_ms.is_none_or(|prior| at_ms < prior) {
            self.reset();
            self.active = active;
            self.last_ms = Some(at_ms);
            return false;
        }
        let mut entering = [false; 4];
        for (row, item) in active.iter().enumerate() {
            let Some(id) = item else { continue };
            if *item == self.active[row] {
                continue;
            }
            // Same-frame duplicates belong to the first newly lit row.
            // A later independent launch on another row has its own dwell.
            let duplicate_row = (0..row).any(|i| entering[i] && active[i] == *item);
            let duplicate_tick = self.last_ms == Some(at_ms)
                && history
                    .events
                    .iter()
                    .rev()
                    .take_while(|e| e.at_ms == at_ms)
                    .any(|e| e.asset_id == *id);
            entering[row] = !duplicate_row && !duplicate_tick;
        }
        let mut changed = self.settle(history, &active, at_ms);
        let tempo = bpm_bucket(bpm);
        for (row, item) in active.iter().enumerate() {
            let Some(id) = item else { continue };
            if !entering[row] || !history.record_use(id, None, at_ms) {
                continue;
            }
            let event = history
                .events
                .last_mut()
                .expect("record_use appended an event");
            event.layer = row as u8 + 1;
            event.bpm = tempo;
            event.after = self.active[row]
                .as_ref()
                .filter(|_| !active.contains(&self.active[row]))
                .cloned();
            for (i, other) in active.iter().enumerate() {
                let Some(peer) = other else { continue };
                if id == peer || active[..i].contains(other) {
                    continue;
                }
                // Store a simultaneous pairing only once, on the later row.
                // Merely moving an existing pair between rows is not a new pair.
                if self.active.contains(item) && self.active.contains(other)
                    || (row + 1..4).any(|j| entering[j] && active[j] == *other)
                {
                    continue;
                }
                event.alongside.push(peer.clone());
            }
            self.launches[row] = Some(Launch {
                started: at_ms,
                checkpoint: 0,
            });
            changed = true;
        }
        self.active = active;
        self.last_ms = Some(at_ms);
        changed
    }

    /// Close observed launches, but never count a synthetic transition to
    /// another source. Passing an earlier timestamp cannot extend a session.
    pub(super) fn finish(&mut self, history: &mut LocalAffinityHistory, at_ms: u64) -> bool {
        // A safety cut, an interrupted decoder or closing Studio shortly
        // after a launch is not a deliberate quick skip.
        for launch in &mut self.launches {
            if launch
                .as_ref()
                .is_some_and(|l| at_ms.saturating_sub(l.started) < 2_000)
            {
                *launch = None;
            }
        }
        let changed = history.enabled
            && self.last_ms.is_some_and(|last| at_ms >= last)
            && self.settle(history, &Active::default(), at_ms);
        self.reset();
        changed
    }

    fn settle(&mut self, history: &mut LocalAffinityHistory, next: &Active, at_ms: u64) -> bool {
        let mut changed = false;
        for (row, state) in self.launches.iter_mut().enumerate() {
            let (Some(launch), Some(id)) = (state.as_mut(), self.active[row].as_deref()) else {
                continue;
            };
            let leaving = self.active[row] != next[row];
            let dwell = dwell_bucket(at_ms.saturating_sub(launch.started));
            // A short dwell is only known on a real exit. During playback
            // touch the bounded log only at stable bucket boundaries.
            if dwell > launch.checkpoint && (leaving || dwell >= 8) {
                let found = history.events.iter_mut().rev().find(|event| {
                    event.layer == row as u8 + 1
                        && event.at_ms == launch.started
                        && event.asset_id == id
                });
                let Some(event) = found.filter(|e| e.dwell == launch.checkpoint) else {
                    // Cleared, imported, finalized or evicted. Never recreate it.
                    *state = None;
                    continue;
                };
                event.dwell = dwell;
                launch.checkpoint = dwell;
                changed = true;
            }
            if leaving {
                *state = None;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(rows: [u8; 4]) -> Active {
        rows.map(|i| (i != 0).then(|| format!("{i:016x}")))
    }

    #[test]
    fn first_observation_reset_pause_and_clock_rewind_are_not_plays() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        assert!(!t.observe(&mut h, active([1, 2, 0, 0]), 100, None));
        assert!(!t.observe(&mut h, active([1, 0, 0, 0]), 500, None));
        t.reset();
        assert!(!t.observe(&mut h, active([3, 2, 0, 0]), 600, None));
        h.enabled = false;
        assert!(!t.observe(&mut h, active([4, 2, 0, 0]), 700, None));
        h.enabled = true;
        assert!(!t.observe(&mut h, active([5, 0, 0, 0]), 800, None));
        assert!(!t.observe(&mut h, active([6, 0, 0, 0]), 50, None));
        assert!(!t.finish(&mut h, 20_000));
        assert_eq!(h.event_count(), 0);
    }

    #[test]
    fn simultaneous_duplicates_and_pairs_are_counted_once() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        t.observe(&mut h, Active::default(), 10, None);
        assert!(t.observe(&mut h, active([1, 2, 2, 3]), 50, Some(127.7)));
        assert_eq!(h.event_count(), 3);
        let events = &h.events;
        assert_eq!(
            events.iter().map(|e| e.layer).collect::<Vec<_>>(),
            [1, 2, 4]
        );
        assert!(events
            .iter()
            .all(|e| e.bpm == 128 && e.after.is_none() && e.scene_id.is_none()));
        assert!(events[0].alongside.is_empty());
        assert_eq!(events[1].alongside, [events[0].asset_id.clone()]);
        assert_eq!(
            events[2].alongside,
            [events[0].asset_id.clone(), events[1].asset_id.clone()]
        );
        assert!(!t.observe(&mut h, active([1, 2, 2, 3]), 1_100, Some(90.)));
        assert!(t.observe(&mut h, active([4, 2, 2, 3]), 1_200, None));
        assert_eq!(h.events[0].dwell, 1);
        let switched = &h.events[3];
        assert_eq!(switched.after.as_ref(), Some(&h.events[0].asset_id));
        assert_eq!(
            switched.alongside,
            [h.events[1].asset_id.clone(), h.events[2].asset_id.clone()]
        );
        assert_eq!(switched.bpm, 0);
    }

    #[test]
    fn deliberate_later_launch_of_the_same_asset_closes_each_row_independently() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        t.observe(&mut h, Active::default(), 0, None);
        assert!(t.observe(&mut h, active([1, 0, 0, 0]), 100, Some(125.)));
        assert!(!t.observe(&mut h, active([1, 0, 1, 0]), 100, None));
        assert!(t.observe(&mut h, active([1, 1, 1, 0]), 900, Some(140.)));
        assert!(t.observe(&mut h, active([0, 1, 1, 0]), 1_100, None));
        assert_eq!(h.event_count(), 2);
        let rows = |h: &LocalAffinityHistory| {
            h.events
                .iter()
                .map(|e| (e.layer, e.dwell, e.bpm))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&h), [(1, 1, 125), (2, 0, 140)]);
        assert!(h.events.iter().all(|e| e.alongside.is_empty()));
        assert!(t.finish(&mut h, 19_000));
        assert_eq!(rows(&h), [(1, 1, 125), (2, 15, 140)]);
        assert!(!t.finish(&mut h, 60_000));
        assert!(!t.observe(&mut h, active([1, 1, 1, 0]), 70_000, None));
    }

    #[test]
    fn interrupted_first_second_is_not_negative_feedback() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        t.observe(&mut h, Active::default(), 1, None);
        assert!(t.observe(&mut h, active([1, 0, 0, 0]), 110, None));
        assert!(!t.finish(&mut h, 700));
        assert_eq!(h.events[0].dwell, 0);
    }

    #[test]
    fn held_launch_only_checkpoints_stable_bucket_changes() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        t.observe(&mut h, Active::default(), 0, None);
        t.observe(&mut h, active([0, 0, 0, 1]), 1_000, Some(f32::NAN));
        let mut writes = Vec::new();
        for seconds in 1..=720 {
            if t.observe(
                &mut h,
                active([0, 0, 0, 1]),
                1_000 + seconds * 1_000,
                Some(150.),
            ) {
                writes.push((seconds, h.events[0].dwell));
            }
        }
        assert_eq!(
            writes,
            [
                (8, 8),
                (15, 15),
                (30, 30),
                (60, 60),
                (120, 120),
                (300, 300),
                (600, 600)
            ]
        );
        assert!(!t.finish(&mut h, u64::MAX));
        assert_eq!(h.event_count(), 1);
        assert_eq!(h.events[0].bpm, 0);
    }

    #[test]
    fn invalid_keys_reset_and_eviction_do_not_recreate_private_data() {
        let mut t = Tracker::default();
        let mut h = LocalAffinityHistory::new_enabled();
        t.observe(&mut h, Active::default(), 0, None);
        assert!(!t.observe(
            &mut h,
            [Some("private.mov".into()), None, None, None],
            100,
            None
        ));
        assert!(!t.observe(&mut h, Active::default(), 120, None));
        assert!(t.observe(&mut h, active([1, 0, 0, 0]), 140, None));
        h.clear();
        assert!(!t.finish(&mut h, 60_000));
        assert_eq!(h.event_count(), 0);
        t.observe(&mut h, Active::default(), 61_000, None);
        t.observe(&mut h, active([1, 0, 0, 0]), 62_000, None);
        t.reset();
        assert!(!t.finish(&mut h, 90_000));
        assert_eq!(h.events[0].dwell, 0);
    }
}
