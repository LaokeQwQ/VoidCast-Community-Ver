//! Recent manual pad gestures, not audio, keys, bindings or a transport.
//! Keep the last four beats tied to the last edge while the player opens
//! the editor. The existing clock ages this memory; no recorder thread.
#[cfg(any(feature = "gpui-ui", test))]
use super::DrumPhrase;
use super::{
    phrases::REHEARSAL, DrumState, RecordedPad, LOOP_TICKS, PAD_COUNT, START_TICK, TICKS_PER_BEAT,
};
use std::{collections::VecDeque, fmt, sync::Arc, time::Instant};

const EXPIRY: u64 = 60;
// The extra position is for a release exactly on the next downbeat.
const FRAME_LIMIT: usize = LOOP_TICKS + 1;
type Notes = [RecordedPad; PAD_COUNT];

#[derive(Clone, Copy, Default, PartialEq)]
struct Edge {
    tick: u64,
    notes: Notes,
}

impl Edge {
    fn carry(&self, tick: u64) -> Self {
        let mut notes = self.notes;
        for pad in &mut notes {
            pad.tap = 0;
        }
        Self { tick, notes }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Recent {
    // A snapshot of DrumState can share the fixed-size buffer. Neither the
    // playback clock nor checking the button mutates or copies its contents.
    edges: Arc<VecDeque<Edge>>,
    clock: f64,
    end: u64,
    pressed: u16,
    idle: f64,
    last_input: Instant,
}

// Never dump the transient gestures into debug logs.
impl fmt::Debug for Recent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recent").finish_non_exhaustive()
    }
}

impl Recent {
    fn new() -> Self {
        let mut edges = VecDeque::with_capacity(FRAME_LIMIT);
        edges.push_back(Edge::default());
        Self {
            edges: Arc::new(edges),
            clock: START_TICK,
            end: 0,
            pressed: 0,
            idle: 0.,
            last_input: Instant::now(),
        }
    }

    fn fresh(&self) -> bool {
        self.idle < EXPIRY as f64 && self.last_input.elapsed().as_secs() < EXPIRY
    }

    pub(super) fn age(&mut self, dt: f32) -> bool {
        self.idle += f64::from(dt);
        self.fresh()
    }

    pub(super) fn advance(&mut self, dt: f32, bpm: f32) -> bool {
        self.clock += f64::from(dt) * f64::from(bpm) * TICKS_PER_BEAT as f64 / 60.;
        // An absurd tempo or clock jump must not produce an overflowing
        // tick index. Stay in the range with sub-tick f64 precision.
        self.clock < (1u64 << 52) as f64
    }

    fn gesture(&mut self, pad: usize, velocity: u8, gate: Option<usize>) {
        let tick = self.clock as u64;
        let previous = *self.edges.back().unwrap();
        // Key-up after an expiry or a remap does not revive an old gate.
        let pressure = gate.is_some_and(|ch| previous.notes[pad].held[ch] != 0);
        if velocity == 0 && !pressure {
            return;
        }
        self.idle = 0.;
        self.last_input = Instant::now();
        // Reserve a tick for a new strike, not for pressure updates.
        // Otherwise pressure followed by release in the same tick would
        // displace the first beat of an exactly four-beat take.
        self.end = self.end.max(tick + u64::from(velocity != 0 && !pressure));
        let edges = Arc::make_mut(&mut self.edges);
        if previous.tick != tick {
            self.pressed = 0;
            if edges.len() == FRAME_LIMIT {
                edges.pop_front();
            }
            // A copy-on-write snapshot may have lost the original reserve.
            if edges.capacity() < FRAME_LIMIT {
                edges.reserve_exact(FRAME_LIMIT - edges.len());
            }
            edges.push_back(previous.carry(tick));
        }
        let note = &mut edges.back_mut().unwrap().notes[pad];
        if let Some(ch) = gate {
            let bit = 1u16 << (2 * pad + ch);
            if velocity == 0 {
                if self.pressed & bit != 0 {
                    // Both edges occurred in one visual frame.
                    note.tap = note.tap.max(note.held[ch]);
                }
                self.pressed &= !bit;
            } else if !pressure {
                self.pressed |= bit;
            }
            note.held[ch] = velocity;
        } else {
            note.tap = note.tap.max(velocity);
        }

        // Retain at most one state entering the four-beat window. An old
        // tap cannot follow a held gate across its left boundary.
        let start = self.end.saturating_sub(LOOP_TICKS as u64);
        while edges.get(1).is_some_and(|edge| edge.tick <= start) {
            edges.pop_front();
        }
        if edges[0].tick < start {
            edges[0] = edges[0].carry(start);
        }
    }

    #[cfg(any(feature = "gpui-ui", test))]
    fn phrase(&self) -> Option<DrumPhrase> {
        let last = self.edges.back()?;
        let open = last.notes.iter().any(|note| note.held != [0; 2]);
        // A live hold extends through the current instant. With all hands
        // up, time spent looking for the button must never displace a hit.
        let end = if open {
            // Include the current pressure sample immediately, but not once
            // the finger has already lifted in that same tick.
            let pressure = self.edges.iter().rev().nth(1).is_some_and(|prior| {
                prior
                    .notes
                    .iter()
                    .zip(&last.notes)
                    .any(|(a, b)| b.held[1] != 0 && b.held[1] != a.held[1])
            });
            self.end
                .max(self.clock as u64)
                .max(last.tick + u64::from(pressure))
        } else {
            self.end
        };
        let start = end.saturating_sub(LOOP_TICKS as u64);
        let mut hits = vec![Notes::default(); LOOP_TICKS];
        let mut first = None;
        for (i, edge) in self.edges.iter().enumerate() {
            let from = edge.tick.max(start);
            let until = self.edges.get(i + 1).map_or(end, |next| next.tick);
            if from >= until {
                continue;
            }
            let carry = edge.carry(from).notes;
            let notes = if edge.tick < start { carry } else { edge.notes };
            if notes == Notes::default() {
                continue;
            }
            let origin = *first.get_or_insert(from);
            let offset = (from - origin) as usize;
            hits[offset] = notes;
            hits[offset + 1..(until - origin) as usize].fill(carry);
        }
        DrumPhrase::new(hits)
    }
}

impl DrumState {
    pub(crate) fn recall_ready(&self) -> bool {
        self.recall.as_ref().is_some_and(Recent::fresh)
    }

    /// Explicit, read-only extraction. No change to gates, playback, the
    /// active take, shelf slots or scheduled transitions.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn recall_phrase(&self) -> Option<DrumPhrase> {
        self.recall
            .as_ref()
            .filter(|memory| memory.fresh())?
            .phrase()
            .filter(|phrase| self.phrase_safe(phrase))
    }

    /// Remove an older deck take after a new private performance. Leave
    /// held notes, Program, the looping transport and timing untouched.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn forget_recall(&mut self) {
        self.recall = None;
    }

    pub(super) fn remember(&mut self, pad: usize, velocity: u8, gate: Option<usize>) {
        if self.looper.active == Some(REHEARSAL) || !self.allows_automation(pad) {
            return;
        }
        if !self.recall_ready() {
            self.recall = None;
            if velocity == 0 {
                return;
            }
        }
        self.recall
            .get_or_insert_with(Recent::new)
            .gesture(pad, velocity, gate);
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, DrumPhrase, DrumState, FRAME_LIMIT, LOOP_TICKS};
    use crate::real_midi::DrumLoopMode;
    use std::time::Duration;

    #[test]
    fn empty_automatic_manual_only_and_stray_releases_never_allocate() {
        let mut d = DrumState::default();
        assert!(d.set_effect(2, Some(3)));
        for _ in 0..200 {
            d.automatic(1, 96);
            d.advance_with_bpm(1. / 60., 128.);
            d.keyboard(0, 0);
            d.mouse_hold(3, 0);
            d.midi(4, 0);
        }
        d.midi(8, 127);
        d.mouse(0, 128);
        d.keyboard(2, 123);
        assert!(d.level(2) > 0.);
        d.keyboard(2, 0);
        d.midi(2, 103);
        assert!(d.recall.is_none());
        assert!(!d.recall_ready());
        assert!(d.recall_phrase().is_none());
        d.mouse(5, 47);
        let snapshot = d.clone();
        assert_eq!(d.recall_phrase(), DrumPhrase::single(5, 0, 47));
        assert_eq!(d, snapshot);
        d.advance_with_bpm(1., 120.);
        d.mouse_hold(2, 79);
        d.mouse_hold(2, 0);
        assert_eq!(d.recall_phrase(), DrumPhrase::single(5, 0, 47));
    }

    #[test]
    fn matches_an_explicit_take_down_to_swung_taps_pressure_and_overlapping_gates() {
        let mut d = DrumState::default();
        d.arm_loop();
        d.advance_with_bpm(7., 97.);
        d.keyboard(1, 72);
        d.advance_with_bpm(0.0625, 120.); // 12 ticks
        d.mouse_hold(1, 109);
        d.midi(0, 88);
        d.midi(0, 101);
        d.midi(0, 0);
        d.keyboard(1, 127); // key repeat, not a new attack
        d.advance_with_bpm(0.375, 60.); // 48 ticks
        d.keyboard(1, 0);
        d.mouse(2, 43);
        d.advance_with_bpm(0.125, 240.); // 96 ticks
        d.mouse_hold(1, 0);
        d.keyboard(6, 121);
        d.keyboard(6, 0);
        assert_eq!(d.loop_mode(), DrumLoopMode::Recording);
        let during = d.clone();
        let recalled = d.recall_phrase().unwrap();
        assert_eq!(d, during);
        d.stop_loop();
        assert_eq!(d.capture_phrase().as_ref(), Some(&recalled));
        assert_eq!(recalled.lanes()[1][..5], [109, 109, 109, 109, 0]);
        assert_eq!(recalled.pattern()[4], 121);
        assert_eq!(d.recall_phrase(), Some(recalled));
    }

    #[test]
    fn leading_gap_is_removed_but_late_retrieval_does_not_shift_the_take() {
        let mut d = DrumState::default();
        d.midi(0, 100);
        d.advance_with_bpm(2.5, 120.);
        d.mouse(1, 76);
        d.advance_with_bpm(0.5, 120.);
        d.midi(3, 91);
        let expected = DrumPhrase::single(1, 0, 76).unwrap().with_step(3, 4, 91);
        d.advance_with_bpm(40., 180.);
        assert!(d.recall_ready());
        assert_eq!(d.recall_phrase(), expected);
        d.advance_with_bpm(19.5, 60.);
        d.automatic(0, 99);
        d.keyboard(0, 0);
        d.midi(3, 0);
        assert_eq!(d.recall_phrase(), expected);
        d.advance_with_bpm(0.5, 90.);
        assert!(!d.recall_ready());
        assert!(d.recall.is_none());
    }

    #[test]
    fn exact_release_keeps_four_beats_but_attack_on_next_downbeat_starts_a_new_window() {
        let mut d = DrumState::default();
        d.midi(2, 100);
        d.keyboard(1, 68);
        d.advance_with_bpm(2., 120.);
        d.keyboard(1, 0);
        let held = DrumPhrase::single_hold(1, 0, 16, 68).unwrap();
        assert_eq!(d.recall_phrase(), held.with_step(2, 0, 100));
        d.midi(7, 87);
        let result = d.recall_phrase().unwrap();
        assert_eq!(result.lanes()[2], [0; 16]);
        assert_eq!(result.lanes()[1], [68; 16]);
        assert_eq!(result.lanes()[7][15], 87);
        let mut player = DrumState::default();
        assert!(player.launch_phrase(&result, 1, false));
        assert_eq!(player.level(1), 68. / 127.);
        assert_eq!(player.level(2), 0.);
        player.advance_with_bpm(383. / 192., 120.);
        assert_eq!(player.level(7), 87. / 127.);
    }

    #[test]
    fn forgetting_a_take_preserves_a_held_pad_and_the_playing_loop() {
        let mut d = DrumState::default();
        let phrase = DrumPhrase::single(1, 0, 110).unwrap();
        assert!(d.launch_phrase(&phrase, 1, false));
        d.keyboard(0, 95);
        d.advance_with_bpm(0.125, 120.);
        let step = d.loop_step();
        assert!(step.is_some() && d.recall_phrase().is_some());
        d.forget_recall();
        assert_eq!(d.recall_phrase(), None);
        assert!(d.local_held(0));
        assert_eq!(d.level(0), 95. / 127.);
        assert_eq!(d.loop_step(), step);
    }

    #[test]
    fn held_time_extends_only_while_down_and_stale_taps_never_follow_crossing_gates() {
        let mut d = DrumState::default();
        d.keyboard(0, 95);
        d.mouse(2, 122);
        d.advance_with_bpm(0.5, 120.);
        let held = DrumPhrase::single_hold(0, 0, 4, 95).unwrap();
        assert_eq!(d.recall_phrase(), held.with_step(2, 0, 122));
        d.advance_with_bpm(3., 120.);
        assert_eq!(d.recall_phrase(), DrumPhrase::single_hold(0, 0, 16, 95));
        d.mouse_hold(3, 84);
        d.advance_with_bpm(0.5, 120.);
        d.keyboard(0, 0);
        d.mouse_hold(3, 0);
        d.advance_with_bpm(35., 120.);
        // Compare both gate channels, not just the displayed velocity.
        let mut take = DrumState::default();
        take.arm_loop();
        take.keyboard(0, 95);
        take.advance_with_bpm(1.5, 120.);
        take.mouse_hold(3, 84);
        take.advance_with_bpm(0.5, 120.);
        assert_eq!(d.recall_phrase(), take.capture_phrase());
    }

    #[test]
    fn loop_fill_and_private_monitor_do_not_feed_or_move_the_recent_take() {
        let mut d = DrumState::default();
        let a = DrumPhrase::single_hold(1, 0, 8, 110).unwrap();
        let b = DrumPhrase::single(4, 0, 90).unwrap();
        assert!(d.launch_phrase(&a, 1, false));
        d.advance_with_bpm(0.5, 120.);
        assert!(d.launch_phrase(&b, 2, true));
        assert!(!d.recall_ready());
        d.keyboard(5, 84);
        d.advance_with_bpm(0.5, 120.);
        d.keyboard(5, 0);
        let expected = DrumPhrase::single_hold(5, 0, 4, 84);
        let before = d.clone();
        assert_eq!(d.recall_phrase(), expected);
        assert_eq!(d, before);
        d.advance_with_bpm(1., 120.);
        assert!(d.phrase_fill_active());
        assert_eq!(d.recall_phrase(), expected);
        d.advance_with_bpm(2., 120.);
        assert_eq!(d.active_phrase(), Some(1));
        d.stop_loop();
        assert_eq!(d.recall_phrase(), expected);
        let mut monitor = DrumState::default();
        assert!(monitor.start_rehearsal(&a));
        monitor.advance_with_bpm(0.25, 120.);
        monitor.keyboard(4, 111);
        monitor.keyboard(4, 0);
        assert!(monitor.update_rehearsal(&b));
        assert!(!monitor.recall_ready());
        assert!(monitor.recall_phrase().is_none());
    }

    #[test]
    fn focus_safety_and_mapping_changes_forget_all_edges_without_resurrecting_held_keys() {
        for reset in [
            DrumState::cancel_local,
            DrumState::end_rehearsal,
            DrumState::clear,
        ] {
            let mut d = DrumState::default();
            d.keyboard(1, 82);
            d.mouse_hold(2, 90);
            d.midi(3, 120);
            reset(&mut d);
            d.keyboard(1, 0);
            d.mouse_hold(2, 0);
            assert!(d.recall.is_none());
            assert!(d.recall_phrase().is_none());
        }
        let mut d = DrumState::default();
        d.keyboard(1, 82);
        assert!(!d.set_effect(1, Some(3)));
        assert!(d.set_effect(1, None));
        assert!(d.recall_ready());
        assert!(d.set_effect(5, Some(7)));
        d.midi(2, 72);
        d.advance_with_bpm(0.5, 120.);
        d.keyboard(1, 0);
        assert_eq!(d.recall_phrase(), DrumPhrase::single(2, 0, 72));
        assert!(d.set_effect(2, Some(3)));
        assert!(d.recall_phrase().is_none());
    }

    #[test]
    fn stale_clock_bad_tempo_and_no_note_off_never_create_a_fresh_memory() {
        let mut d = DrumState::default();
        d.mouse_hold(0, 127);
        d.recall.as_mut().unwrap().last_input -= Duration::from_secs(61);
        assert!(!d.recall_ready());
        assert!(d.recall_phrase().is_none());
        d.mouse_hold(0, 0);
        assert!(d.recall.is_none());
        d.keyboard(1, 127);
        d.advance_with_bpm(60., 120.);
        d.keyboard(1, 0);
        assert!(!d.recall_ready());
        for bpm in [0., f32::INFINITY, -1., f32::NAN, f32::MAX] {
            d.midi(0, 61);
            d.advance_with_bpm(1., bpm);
            assert!(d.recall.is_none());
        }
    }

    #[test]
    fn dense_input_is_bounded_and_clock_and_readers_never_copy_or_mutate_the_buffer() {
        let mut d = DrumState::default();
        d.midi(0, 1);
        let storage = d.recall.as_ref().unwrap();
        let capacity = storage.edges.capacity();
        let address = Arc::as_ptr(&storage.edges);
        for _ in 1..=(LOOP_TICKS * 5) {
            d.advance_with_bpm(1. / 192., 120.);
            for pad in 0..8 {
                d.midi(pad, 127);
                d.midi(pad, 42);
            }
            let current = d.recall.as_ref().unwrap();
            assert_eq!(Arc::as_ptr(&current.edges), address);
            assert_eq!(current.edges.capacity(), capacity);
            assert!(current.edges.len() <= FRAME_LIMIT);
        }
        let snapshot = d.clone();
        d.advance_with_bpm(30., 128.);
        assert_eq!(d.recall_phrase().unwrap().lanes(), [[127; 16]; 8]);
        assert_eq!(Arc::as_ptr(&d.recall.as_ref().unwrap().edges), address);
        d.midi(3, 71);
        assert_eq!(d.recall_phrase(), DrumPhrase::single(3, 0, 71));
        assert_eq!(snapshot.recall_phrase().unwrap().lanes(), [[127; 16]; 8]);
    }
}
