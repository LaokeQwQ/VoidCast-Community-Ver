//! Local four-beat **visual** gestures. Never serialize a transport, an output
//! route or a pad assignment. The cached views are derived from the ticks.
// The bar switch and pending buffers belong to the transport in every
// build. Only the desktop editor and its tests construct shelf phrases.
use super::{DrumLoop, RecordedPad, LOOP_STEPS, PAD_COUNT};
#[cfg(any(feature = "gpui-ui", test))]
use super::{DrumLoopMode, DrumState, LOOP_TICKS, TICKS_PER_BEAT, TICKS_PER_STEP};
#[cfg(any(feature = "gpui-ui", test))]
use serde::{de, Deserialize, Serialize};
#[cfg(any(feature = "gpui-ui", test))]
use std::sync::Arc;

#[cfg(any(feature = "gpui-ui", test))]
mod groove;

type Tick = [RecordedPad; PAD_COUNT];
type Peaks = [u8; LOOP_STEPS];
#[cfg(any(feature = "gpui-ui", test))]
type Timing = [(u32, u32); LOOP_STEPS];

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Debug, Default, PartialEq, Eq)]
struct LaneTiming {
    events: Timing,
    onsets: [u32; LOOP_STEPS],
    // Allocated only for lanes with pressure changes. Zero leaves an
    // ordinary, constant-strength hold on this same lane unstyled.
    glide: Option<Arc<[u8; LOOP_TICKS]>>,
}

#[cfg(any(feature = "gpui-ui", test))]
fn glide_trace(hits: &[Tick], pad: usize) -> Arc<[u8; LOOP_TICKS]> {
    let mut levels: [u8; LOOP_TICKS] = std::array::from_fn(|i| {
        let [a, b] = hits[i][pad].held;
        a.max(b)
    });
    // Split at a release, not tick zero: both halves of a wrapped gesture
    // should get the same treatment even if just one half varies.
    let gap = levels.iter().position(|&v| v == 0).unwrap_or(0);
    levels.rotate_left(gap);
    for run in levels.split_mut(|&v| v == 0) {
        if run.windows(2).all(|pair| pair[0] == pair[1]) {
            run.fill(0);
        }
    }
    levels.rotate_right(gap);
    Arc::new(levels)
}

// Local transport identity only. Public shelf IDs are strictly 1..=4;
// neither this marker nor shelf IDs are stored with the phrase.
pub(super) const REHEARSAL: u64 = 0;

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrumVariation {
    Earlier,
    Later,
    SwapHalves,
    RepeatLastBeat,
    HalfStrength,
}

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Stored")]
pub(crate) struct DrumPhrase {
    hits: Vec<Tick>,
    #[serde(skip)]
    peaks: Peaks,
    #[serde(skip)]
    lanes: [Peaks; PAD_COUNT],
    // History snapshots share the read-only timeline rather than
    // carrying it inline in every draft or copying it on each clone.
    #[serde(skip)]
    timing: Arc<[LaneTiming; PAD_COUNT]>,
}

#[cfg(any(feature = "gpui-ui", test))]
impl Serialize for RecordedPad {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        [self.tap, self.held[0], self.held[1]].serialize(serializer)
    }
}

#[cfg(any(feature = "gpui-ui", test))]
impl<'de> Deserialize<'de> for RecordedPad {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let [tap, keyboard, pointer] = <[u8; 3]>::deserialize(d)?;
        Ok(Self {
            tap,
            held: [keyboard, pointer],
        })
    }
}

#[cfg(any(feature = "gpui-ui", test))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(deserialize_with = "read_ticks")]
    hits: Vec<Tick>,
}

// Bound allocation while decoding, not only after a potentially large Vec
// has been allocated. The nested arrays validate both remaining dimensions.
#[cfg(any(feature = "gpui-ui", test))]
fn read_ticks<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Tick>, D::Error> {
    struct Ticks;
    impl<'de> de::Visitor<'de> for Ticks {
        type Value = Vec<Tick>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "exactly {LOOP_TICKS} ticks")
        }
        fn visit_seq<S: de::SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
            let mut hits = Vec::with_capacity(LOOP_TICKS);
            for i in 0..LOOP_TICKS {
                let tick = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(i, &self))?;
                hits.push(tick);
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(LOOP_TICKS + 1, &self));
            }
            Ok(hits)
        }
    }
    d.deserialize_seq(Ticks)
}

#[cfg(any(feature = "gpui-ui", test))]
impl TryFrom<Stored> for DrumPhrase {
    type Error = &'static str;
    fn try_from(raw: Stored) -> Result<Self, Self::Error> {
        Self::new(raw.hits).ok_or("invalid or empty FX phrase")
    }
}

#[cfg(any(feature = "gpui-ui", test))]
impl DrumPhrase {
    pub(super) fn new(hits: Vec<Tick>) -> Option<Self> {
        if hits.len() != LOOP_TICKS {
            return None;
        }
        let mut peaks = [0u8; LOOP_STEPS];
        let mut lanes = [[0u8; LOOP_STEPS]; PAD_COUNT];
        let mut timing: Arc<[LaneTiming; PAD_COUNT]> = Arc::default();
        let rows = Arc::get_mut(&mut timing)?;
        // Compare across the bar, too. Rotating a sustained hold past
        // tick zero should not add a second attack to the overview.
        let mut previous = hits[LOOP_TICKS - 1].map(|note| note.held);
        let mut continuous = previous;
        for (tick, notes) in hits.iter().enumerate() {
            let step = tick / TICKS_PER_STEP;
            let bit = 1u32 << (tick % TICKS_PER_STEP);
            for (pad, note) in notes.iter().enumerate() {
                let level = note.tap.max(note.held[0]).max(note.held[1]);
                if level > 127 {
                    return None;
                }
                // Keep sustained gates in the piano roll. The compact transport
                // only shows taps, attacks and subsequent changes of velocity.
                lanes[pad][step] = lanes[pad][step].max(level);
                let row = &mut rows[pad];
                let mut onset = note.tap != 0;
                let mut attack = note.tap;
                for (ch, (old, velocity)) in previous[pad].iter_mut().zip(note.held).enumerate() {
                    if *old != velocity {
                        if velocity != 0 {
                            if *old == 0 {
                                onset = true;
                            } else {
                                row.glide.get_or_insert_with(|| glide_trace(&hits, pad));
                            }
                        }
                        continuous[pad][ch] = 0;
                        attack = attack.max(velocity);
                        *old = velocity;
                    }
                }
                if onset {
                    row.onsets[step] |= bit;
                }
                let (attacks, held) = &mut row.events[step];
                if attack != 0 {
                    *attacks |= bit;
                    peaks[step] = peaks[step].max(attack);
                }
                if note.held != [0; 2] {
                    *held |= bit;
                }
            }
        }
        // An unbroken full-bar hold is valid even without an edge. Use
        // the first cell for its mark; playback still receives one gate.
        for level in continuous.into_iter().flatten() {
            peaks[0] = peaks[0].max(level);
        }
        peaks.iter().any(|&p| p > 0).then_some(Self {
            hits,
            peaks,
            lanes,
            timing,
        })
    }

    pub(crate) fn pattern(&self) -> Peaks {
        self.peaks
    }

    pub(crate) fn lanes(&self) -> [Peaks; PAD_COUNT] {
        self.lanes
    }

    /// One (attack, held) pair per sixteenth. Bits 0..23 are chronological;
    /// a release or a continuing gate at the downbeat is not an attack.
    pub(crate) fn timing(&self, pad: usize) -> Timing {
        self.timing
            .get(pad)
            .map(|row| row.events)
            .unwrap_or_default()
    }

    /// Display marks are physical taps and new gates only. A tap or a
    /// second gate can still start while the first gate changes pressure.
    pub(crate) fn stroke_timing(&self, pad: usize) -> Timing {
        let mut cells = self.timing(pad);
        if let Some(row) = self.timing.get(pad).filter(|row| row.glide.is_some()) {
            for (cell, onset) in cells.iter_mut().zip(row.onsets) {
                cell.0 = onset;
            }
        }
        cells
    }

    pub(crate) fn glide_contour(&self, pad: usize) -> Option<Arc<[u8; LOOP_TICKS]>> {
        self.timing.get(pad)?.glide.clone()
    }

    pub(crate) fn single(pad: usize, step: usize, velocity: u8) -> Option<Self> {
        if pad >= PAD_COUNT || step >= LOOP_STEPS || !(1..=127).contains(&velocity) {
            return None;
        }
        let mut hits = vec![Tick::default(); LOOP_TICKS];
        hits[step * TICKS_PER_STEP][pad].tap = velocity;
        Self::new(hits)
    }

    pub(crate) fn single_hold(pad: usize, step: usize, steps: usize, velocity: u8) -> Option<Self> {
        Self::write_hold(None, pad, step, steps, velocity)
    }

    pub(crate) fn with_hold(
        &self,
        pad: usize,
        step: usize,
        steps: usize,
        velocity: u8,
    ) -> Option<Self> {
        Self::write_hold(Some(self), pad, step, steps, velocity)
    }

    /// Paint a half-open range of gates, never a stream of retriggered taps.
    /// Store exactly N * 24 ticks on one pad. Don't synthesize a note-off at
    /// the end: the next original tick owns its own gate(s) and timing.
    fn write_hold(
        source: Option<&Self>,
        pad: usize,
        step: usize,
        steps: usize,
        velocity: u8,
    ) -> Option<Self> {
        let end = step.checked_add(steps)?;
        if pad >= PAD_COUNT || steps == 0 || end > LOOP_STEPS || !(1..=127).contains(&velocity) {
            return None;
        }
        let first = step * TICKS_PER_STEP;
        let end = end * TICKS_PER_STEP;
        let mut hits = match source {
            Some(phrase) => phrase.hits.clone(),
            None => vec![Tick::default(); LOOP_TICKS],
        };
        // Retain the matching voice when editing through a pointer hold.
        // Otherwise converting it to a keyboard gate could invent an attack
        // on both sides of the replacement and a spurious release tail.
        let before = hits[(first + LOOP_TICKS - 1) % LOOP_TICKS][pad].held;
        let after = hits[end % LOOP_TICKS][pad].held;
        let score = |ch: usize| u8::from(before[ch] == velocity) + u8::from(after[ch] == velocity);
        let channel = usize::from(score(1) > score(0));
        let mut held = RecordedPad::default();
        held.held[channel] = velocity;
        for tick in &mut hits[first..end] {
            tick[pad] = held;
        }
        Self::new(hits)
    }

    /// Replace exactly one sixteenth-note cell. Other pads, outside portions
    /// of long holds, and the rest of the player's swing stay byte-for-byte.
    pub(crate) fn with_step(&self, pad: usize, step: usize, velocity: u8) -> Option<Self> {
        if pad >= PAD_COUNT || step >= LOOP_STEPS || velocity > 127 {
            return None;
        }
        let first = step * TICKS_PER_STEP;
        let mut hits = self.hits.clone();
        for tick in &mut hits[first..first + TICKS_PER_STEP] {
            tick[pad] = RecordedPad::default();
        }
        hits[first][pad].tap = velocity;
        Self::new(hits)
    }

    /// Relocate a complete performance to a vacant pad. Never merge lanes
    /// or change the patch currently assigned to either pad.
    pub(crate) fn move_lane(&self, from: usize, to: usize) -> Option<Self> {
        self.exchange_lanes(from, to, false)
    }

    /// Exchange two occupied pads, preserving each independent gate.
    pub(crate) fn swap_lanes(&self, from: usize, to: usize) -> Option<Self> {
        self.exchange_lanes(from, to, true)
    }

    fn exchange_lanes(&self, from: usize, to: usize, swap: bool) -> Option<Self> {
        let occupied = |lane: &Peaks| lane.iter().any(|&level| level != 0);
        if from == to || !occupied(self.lanes.get(from)?) || occupied(self.lanes.get(to)?) != swap {
            return None;
        }
        // Identical grid peaks can hide different timing, overlapping taps
        // or separate keyboard and pointer holds. Compare the raw gesture.
        if self.lanes[from] == self.lanes[to] && self.hits.iter().all(|tick| tick[from] == tick[to])
        {
            return None;
        }
        let mut hits = self.hits.clone();
        for tick in &mut hits {
            tick.swap(from, to);
        }
        Self::new(hits)
    }

    pub(crate) fn variant(&self, variation: DrumVariation) -> Option<Self> {
        let mut hits = self.hits.clone();
        match variation {
            DrumVariation::Earlier => hits.rotate_left(TICKS_PER_STEP),
            DrumVariation::Later => hits.rotate_right(TICKS_PER_STEP),
            DrumVariation::SwapHalves => hits.rotate_left(LOOP_TICKS / 2),
            DrumVariation::RepeatLastBeat => {
                let last = LOOP_TICKS - TICKS_PER_BEAT;
                for beat in (0..last).step_by(TICKS_PER_BEAT) {
                    hits.copy_within(last.., beat);
                }
            }
            DrumVariation::HalfStrength => {
                for note in hits.iter_mut().flatten() {
                    note.tap = note.tap.div_ceil(2);
                    note.held = note.held.map(|v| v.div_ceil(2));
                }
            }
        }
        if hits == self.hits {
            return None;
        }
        Self::new(hits)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    #[cfg(any(feature = "gpui-ui", test))]
    Replace,
    Fill,
    Return,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pending {
    change: Change,
    // A recorded take does not need a shelf slot to receive a one-bar fill.
    id: Option<u64>,
    hits: Vec<Tick>,
    peaks: Peaks,
}

impl DrumLoop {
    /// Move prepared buffers, never clone a pattern or rescan a bar on the
    /// transport clock. No attacks from the outgoing bar survive the swap.
    pub(super) fn switch_bar(&mut self) {
        if let Some(mut next) = self.pending.take() {
            self.voices = Default::default();
            std::mem::swap(&mut next.hits, &mut self.hits);
            std::mem::swap(&mut next.peaks, &mut self.peaks);
            std::mem::swap(&mut next.id, &mut self.active);
            if next.change == Change::Fill {
                next.change = Change::Return;
                self.pending = Some(next);
            }
        }
    }

    pub(super) fn detach_phrase(&mut self) {
        // A fill is temporary: even an emergency stop must not replace
        // an unsaved original take with the fill on the next press of Play.
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.change == Change::Return)
        {
            self.switch_bar();
        }
        self.active = None;
        self.pending = None;
    }
}

#[cfg(any(feature = "gpui-ui", test))]
impl DrumState {
    fn play_snapshot(&mut self, phrase: &DrumPhrase, id: u64) -> bool {
        if id == REHEARSAL {
            self.recall = None;
        }
        self.looper.hits.clone_from(&phrase.hits);
        self.looper.peaks = phrase.peaks;
        self.looper.active = Some(id);
        self.looper.mode = DrumLoopMode::Stopped;
        self.play_loop()
    }

    /// Opt in only on a fresh monitor player, never on an existing take.
    /// Stopping clears this distinction; replaying a stopped snapshot does
    /// not enable live editing.
    pub(crate) fn start_rehearsal(&mut self, phrase: &DrumPhrase) -> bool {
        self.loop_mode() == DrumLoopMode::Empty
            && self.looper.pending.is_none()
            && !(0..PAD_COUNT).any(|pad| self.pad_busy(pad))
            && self.phrase_safe(phrase)
            && self.play_snapshot(phrase, REHEARSAL)
    }

    /// The private monitor follows edits in place. Do not call play_loop or
    /// strike: the current tick has already been consumed, including any taps.
    pub(crate) fn update_rehearsal(&mut self, phrase: &DrumPhrase) -> bool {
        if self.looper.active != Some(REHEARSAL)
            || self.loop_mode() != DrumLoopMode::Playing
            || self.looper.pending.is_some()
            || !self.phrase_safe(phrase)
        {
            return false;
        }
        let player = &mut self.looper;
        let now = player.tick as usize;
        for (pad, voices) in player.voices.iter_mut().enumerate() {
            for (index, voice) in voices.iter_mut().enumerate() {
                if voice.remaining <= 0. {
                    continue;
                }
                let velocity = |tick: &Tick| match index {
                    0 => tick[pad].tap,
                    i => tick[pad].held[i - 1],
                };
                if voice.phase == super::Phase::Held {
                    // Keep a continuous gate open, including pressure edits.
                    // A removed gate must close even if the clock is paused.
                    let level = velocity(&phrase.hits[now]);
                    if level == 0 {
                        *voice = Default::default();
                    } else {
                        voice.peak = f32::from(level) / 127.;
                    }
                } else {
                    // A release can cross the downbeat. Discard a changed
                    // source, not tails on unrelated pads or future edits.
                    let source = (0..=now)
                        .rev()
                        .chain((now + 1..LOOP_TICKS).rev())
                        .find(|&t| velocity(&player.hits[t]) != 0);
                    if source
                        .is_some_and(|t| velocity(&player.hits[t]) != velocity(&phrase.hits[t]))
                    {
                        *voice = Default::default();
                    }
                }
            }
        }
        player.hits.copy_from_slice(&phrase.hits);
        player.peaks = phrase.peaks;
        true
    }

    pub(crate) fn capture_phrase(&self) -> Option<DrumPhrase> {
        match self.loop_mode() {
            DrumLoopMode::Playing | DrumLoopMode::Stopped => {
                DrumPhrase::new(self.looper.hits.clone())
            }
            _ => None,
        }
    }

    pub(crate) fn matches_phrase(&self, phrase: &DrumPhrase) -> bool {
        matches!(
            self.loop_mode(),
            DrumLoopMode::Playing | DrumLoopMode::Stopped
        ) && self.looper.hits == phrase.hits
    }

    /// Content only, independent of playback state. Reject the entire phrase
    /// instead of quietly omitting a lane now bound to a manual-only effect.
    pub(crate) fn phrase_safe(&self, phrase: &DrumPhrase) -> bool {
        phrase
            .lanes
            .iter()
            .enumerate()
            .all(|(pad, lane)| self.allows_automation(pad) || lane.iter().all(|&v| v == 0))
    }

    /// Queue against the loop's own downbeat, not the frame clock. A user
    /// can cancel a pending switch, but cannot replace an automatic return.
    pub(crate) fn launch_phrase(&mut self, phrase: &DrumPhrase, id: u64, fill_once: bool) -> bool {
        if !(1..=4).contains(&id)
            || self.looper.active == Some(REHEARSAL)
            || self.looper.pending.is_some()
            || self.active_phrase() == Some(id)
            || !self.phrase_safe(phrase)
        {
            return false;
        }
        match self.loop_mode() {
            DrumLoopMode::Playing => {
                self.looper.pending = Some(Pending {
                    change: if fill_once {
                        Change::Fill
                    } else {
                        Change::Replace
                    },
                    id: Some(id),
                    hits: phrase.hits.clone(),
                    peaks: phrase.peaks,
                });
                true
            }
            DrumLoopMode::Empty | DrumLoopMode::Stopped if !fill_once => {
                self.play_snapshot(phrase, id)
            }
            _ => false,
        }
    }

    /// Stopping detaches the transport from the shelf. Replaying a stopped
    /// take uses a snapshot, so edits to the original slot cannot retarget it.
    pub(crate) fn active_phrase(&self) -> Option<u64> {
        self.looper.active.filter(|&id| id != REHEARSAL)
    }

    pub(crate) fn queued_phrase(&self) -> Option<u64> {
        self.looper.pending.as_ref().and_then(|next| next.id)
    }

    pub(crate) fn phrase_fill_active(&self) -> bool {
        self.looper
            .pending
            .as_ref()
            .is_some_and(|next| next.change == Change::Return)
    }

    pub(crate) fn queued_fill(&self) -> bool {
        self.looper
            .pending
            .as_ref()
            .is_some_and(|next| next.change == Change::Fill)
    }

    pub(crate) fn phrase_protected(&self, id: u64) -> bool {
        self.active_phrase() == Some(id) || self.queued_phrase() == Some(id)
    }

    pub(crate) fn cancel_phrase_change(&mut self) -> bool {
        self.looper
            .pending
            .take_if(|next| next.change != Change::Return)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{DrumVariation, LOOP_TICKS, TICKS_PER_BEAT};
    use crate::real_midi::{DrumLoopMode, DrumPhrase, DrumState, DrumTail};

    fn hit(pad: usize, velocity: u8) -> DrumPhrase {
        DrumPhrase::single(pad, 0, velocity).unwrap()
    }
    fn held(pad: usize, velocity: u8) -> DrumPhrase {
        let mut d = DrumState::default();
        d.arm_loop();
        d.keyboard(pad, velocity);
        d.advance_with_bpm(2., 120.);
        d.capture_phrase().unwrap()
    }

    #[test]
    fn capture_and_serde_keep_swing_two_independent_holds_and_attack_peaks() {
        let mut d = DrumState::default();
        assert!(d.capture_phrase().is_none());
        d.arm_loop();
        assert!(d.capture_phrase().is_none());
        d.keyboard(3, 47);
        d.advance_with_bpm(0.0625, 120.); // tick 12, still in first cell
        d.midi(1, 125);
        d.mouse_hold(3, 108);
        assert!(d.capture_phrase().is_none());
        d.advance_with_bpm(0.1875, 120.);
        d.keyboard(3, 0);
        d.advance_with_bpm(0.125, 120.);
        d.mouse_hold(3, 0);
        d.stop_loop();
        let take = d.capture_phrase().unwrap();
        assert_eq!(take.pattern(), d.loop_pattern());
        assert_eq!(&take.pattern()[..4], &[125, 0, 0, 0]);
        assert_eq!(&take.lanes()[3][..4], &[108, 108, 108, 0]);
        let data = serde_json::to_value(&take).unwrap();
        assert_eq!(data.as_object().unwrap().len(), 1);
        assert_eq!(data["hits"][12][3], serde_json::json!([0, 47, 108]));
        assert_eq!(data["hits"][48][3], serde_json::json!([0, 0, 108]));
        let saved: DrumPhrase = serde_json::from_value(data).unwrap();
        assert_eq!(take, saved);
        assert!(d.matches_phrase(&saved));
        let mut player = DrumState::default();
        assert!(player.launch_phrase(&saved, 2, false));
        assert_eq!(player.level(3), 47. / 127.);
        assert_eq!(player.level(1), 0.);
        // Trigger the swung second note at its original offset, not tick zero.
        player.advance_with_bpm(0.03125, 120.);
        assert_eq!(player.level(1), 0.);
        player.advance_with_bpm(0.03125, 120.);
        assert_eq!(player.level(1), 125. / 127.);
        assert_eq!(player.level(3), 108. / 127.);
    }

    #[test]
    fn malformed_or_empty_storage_cannot_forge_derived_stats() {
        let check = |v| assert!(serde_json::from_value::<DrumPhrase>(v).is_err());
        let mut data = serde_json::to_value(hit(1, 85)).unwrap();
        data["lanes"] = serde_json::json!([]);
        check(data.clone());
        data.as_object_mut().unwrap().remove("lanes");
        for index in 0..3 {
            data["hits"][0][1][index] = 128.into();
            check(data.clone());
            data["hits"][0][1][index] = 0.into();
        }
        check(data.clone());
        data["hits"][0][1][1] = 1.into();
        assert!(serde_json::from_value::<DrumPhrase>(data.clone()).is_ok());
        let last = data["hits"][LOOP_TICKS - 1].clone();
        data["hits"].as_array_mut().unwrap().push(last.clone());
        check(data.clone());
        data["hits"]
            .as_array_mut()
            .unwrap()
            .truncate(LOOP_TICKS - 1);
        check(data.clone());
        data["hits"].as_array_mut().unwrap().push(last);
        data["hits"][1][0] = serde_json::json!([0, 0]);
        check(data.clone());
        data["hits"][1] = serde_json::json!([]);
        check(data);
    }

    #[test]
    fn changing_one_cell_never_quantizes_the_remaining_swing_or_other_pads() {
        let mut old = held(4, 100);
        old.hits[61][1].tap = 67;
        old.hits[62][4].tap = 65;
        let old = DrumPhrase::new(old.hits).unwrap();
        let edited = old.with_step(4, 2, 52).unwrap();
        for i in 0..LOOP_TICKS {
            if (48..72).contains(&i) {
                assert_eq!(edited.hits[i][4].tap, if i == 48 { 52 } else { 0 });
                assert_eq!(edited.hits[i][4].held, [0; 2]);
                assert_eq!(edited.hits[i][1], old.hits[i][1]);
            } else {
                assert_eq!(edited.hits[i], old.hits[i]);
            }
        }
        assert_eq!(edited.pattern()[3], 100);
        let clear = old.with_step(4, 2, 0).unwrap();
        assert_eq!(clear.lanes()[4][2], 0);
        assert_eq!(clear.lanes()[1][2], 67);
        assert!(hit(0, 1).with_step(0, 0, 0).is_none());
        assert!(DrumPhrase::single(2, 5, 0).is_none());
        for (pad, step, velocity) in [
            (8, 1, 1),
            (3, 16, 1),
            (1, 1, 128),
            (usize::MAX, usize::MAX, 4),
        ] {
            assert!(DrumPhrase::single(pad, step, velocity).is_none());
            assert!(old.with_step(pad, step, velocity).is_none());
        }
    }

    #[test]
    fn variations_keep_tick_offsets_holds_and_nonzero_weak_hits() {
        use DrumVariation::*;
        let mut take = held(3, 51);
        take.hits[353][0].tap = 1;
        take.hits[355][1].held = [125, 108];
        let a = DrumPhrase::new(take.hits).unwrap();
        let later = a.variant(Later).unwrap();
        assert_eq!(later.hits[377][0].tap, 1);
        assert_eq!(later.variant(Earlier), Some(a.clone()));
        let swapped = a.variant(SwapHalves).unwrap();
        assert_eq!(swapped.hits[161][0].tap, 1);
        assert_eq!(swapped.variant(SwapHalves), Some(a.clone()));
        let half = a.variant(HalfStrength).unwrap();
        assert_eq!(half.hits[353][0].tap, 1);
        assert_eq!(half.hits[355][1].held, [63, 54]);
        let repeat = a.variant(RepeatLastBeat).unwrap();
        for beat in repeat.hits.as_chunks::<TICKS_PER_BEAT>().0 {
            assert_eq!(beat, &a.hits[288..]);
        }
        assert!(repeat.variant(RepeatLastBeat).is_none());
        assert!(held(2, 40).variant(Earlier).is_none());
        assert!(hit(0, 1).variant(RepeatLastBeat).is_none());
        assert!(hit(0, 1).variant(HalfStrength).is_none());
    }

    #[test]
    fn regular_switch_preserves_phase_and_drops_previous_gates_not_live_inputs() {
        let mut d = DrumState {
            tail: DrumTail::Long,
            ..Default::default()
        };
        assert!(d.launch_phrase(&held(2, 90), 1, false));
        let second = hit(7, 55);
        d.advance_with_bpm(1.96875, 120.); // six ticks before the downbeat
        assert!(d.launch_phrase(&second, 4, false));
        let next = d.looper.pending.as_ref().unwrap().hits.as_ptr();
        assert!(d.phrase_protected(4) && d.phrase_protected(1));
        assert_eq!(d.active_phrase(), Some(1));
        assert_eq!(d.queued_phrase(), Some(4));
        assert!(!d.queued_fill() && !d.phrase_fill_active());
        assert_eq!(d.level(2), 90. / 127.);
        d.keyboard(3, 69);
        d.advance_with_bpm(0.03125, 240.); // +12 ticks
        assert_eq!(d.active_phrase(), Some(4));
        assert!(d.matches_phrase(&second));
        assert!(!d.phrase_protected(1) && !d.cancel_phrase_change());
        assert_eq!(d.looper.hits.as_ptr(), next);
        assert!((d.looper.tick - 6.).abs() < 0.001);
        assert_eq!(d.level(7), 55. / 127.);
        assert_eq!(d.level(2), 0.);
        assert_eq!(d.level(3), 69. / 127.);
        d.advance_with_bpm(0.01, 120.);
        assert!(d.level(7) < 55. / 127.);
    }

    #[test]
    fn temporary_bar_returns_exact_named_or_unsaved_take_once() {
        for saved in [false, true] {
            let mut d = DrumState::default();
            if saved {
                assert!(d.launch_phrase(&hit(2, 96), 2, false));
            } else {
                d.arm_loop();
                d.midi(2, 96);
                d.advance_with_bpm(2., 120.);
            }
            let before = d.capture_phrase().unwrap();
            let old_ptr = d.looper.hits.as_ptr();
            let fill = held(5, 125);
            assert!(d.launch_phrase(&fill, 3, true));
            assert_eq!(d.active_phrase(), saved.then_some(2));
            assert!(d.queued_fill() && !d.phrase_fill_active());
            assert!(d.phrase_protected(3));
            assert_eq!(d.queued_phrase(), Some(3));
            d.advance_with_bpm(2., 120.);
            assert!(d.phrase_fill_active() && !d.queued_fill());
            assert!(d.matches_phrase(&fill));
            assert_eq!(d.active_phrase(), Some(3));
            assert_eq!(d.queued_phrase(), saved.then_some(2));
            assert_eq!(d.phrase_protected(2), saved);
            assert_eq!(d.level(5), 125. / 127.);
            let snapshot = d.clone();
            assert!(!d.cancel_phrase_change());
            assert!(!d.launch_phrase(&hit(1, 44), 4, false));
            assert!(!d.launch_phrase(&hit(1, 44), 4, true));
            assert_eq!(d, snapshot);
            d.advance_with_bpm(1., 240.);
            assert!(d.matches_phrase(&before));
            assert_eq!(d.looper.hits.as_ptr(), old_ptr);
            assert_eq!(d.active_phrase(), saved.then_some(2));
            assert_eq!(d.queued_phrase(), None);
            assert!(!d.phrase_fill_active() && !d.phrase_protected(3));
            assert_eq!(d.level(5), 0.);
            assert_eq!(d.level(2), 96. / 127.);
            d.advance_with_bpm(2., 120.);
            assert!(d.matches_phrase(&before));
        }
    }

    #[test]
    fn stopping_during_fill_retains_original_without_late_return_or_shelf_lock() {
        let mut d = DrumState::default();
        let base = hit(4, 108);
        assert!(d.launch_phrase(&base, 2, false));
        assert!(d.launch_phrase(&held(3, 90), 1, true));
        d.advance_with_bpm(2., 120.);
        assert!(d.phrase_fill_active());
        d.stop_loop();
        assert_eq!(d.loop_mode(), DrumLoopMode::Stopped);
        assert_eq!(d.level(3), 0.);
        assert!(d.matches_phrase(&base));
        assert!(!d.phrase_protected(1) && !d.phrase_protected(2));
        assert!(!d.queued_fill() && !d.phrase_fill_active());
        assert!(d.play_loop());
        assert_eq!(d.active_phrase(), None);
        assert_eq!(d.level(4), 108. / 127.);
        d.stop_loop();
        assert!(d.launch_phrase(&hit(6, 120), 4, false));
        assert_eq!(d.level(4), 0.);
        assert_eq!(d.level(6), 120. / 127.);
    }

    #[test]
    fn rejects_invalid_ids_manual_only_rebinding_and_nested_requests_without_mutation() {
        let mut d = DrumState::default();
        let a = hit(2, 112);
        let b = hit(3, 100);
        for id in [0, 5, u64::MAX] {
            assert!(!d.launch_phrase(&a, id, false));
        }
        assert!(!d.launch_phrase(&a, 1, true));
        assert_eq!(d, DrumState::default());
        assert!(d.set_effect(3, Some(3)));
        assert!(!d.phrase_safe(&b));
        assert!(d.phrase_safe(&a));
        assert!(!d.launch_phrase(&b, 2, false));
        d.arm_loop();
        for mode in [DrumLoopMode::Armed, DrumLoopMode::Recording] {
            assert_eq!(d.loop_mode(), mode);
            let snapshot = d.clone();
            assert!(!d.launch_phrase(&a, 1, false));
            assert!(!d.launch_phrase(&a, 1, true));
            assert_eq!(d, snapshot);
            d.midi(1, 55);
        }
        d.stop_loop();
        assert!(!d.launch_phrase(&a, 1, true));
        assert!(d.launch_phrase(&a, 1, false));
        assert!(!d.launch_phrase(&a, 1, false));
        assert!(!d.launch_phrase(&a, 1, true));
        assert!(!d.launch_phrase(&b, 2, true));
        assert!(d.launch_phrase(&hit(7, 102), 2, true));
        let snapshot = d.clone();
        assert!(!d.set_effect(7, Some(3)));
        assert!(!d.launch_phrase(&a, 4, false));
        assert_eq!(d, snapshot);
        assert!(d.cancel_phrase_change());
        assert!(!d.cancel_phrase_change());
        assert_eq!(d.active_phrase(), Some(1));
        d.advance_with_bpm(2., 120.);
        assert!(d.matches_phrase(&a));
    }

    #[test]
    fn stalls_settle_pending_bars_without_a_burst_or_stuck_gate() {
        let mut d = DrumState::default();
        let a = hit(2, 98);
        assert!(d.launch_phrase(&a, 1, false));
        assert!(d.launch_phrase(&held(1, 119), 2, true));
        d.advance_with_bpm(4.875, 120.);
        assert!(d.matches_phrase(&a));
        assert_eq!(d.active_phrase(), Some(1));
        assert_eq!(d.loop_step(), Some(7));
        assert!(!d.phrase_fill_active());
        assert_eq!(d.level(1), 0.);
        assert_eq!(d.level(2), 0.);
        assert!(d.launch_phrase(&hit(0, 127), 3, false));
        d.advance_with_bpm(1.3, 120.); // downbeat missed during stall
        assert_eq!(d.active_phrase(), Some(3));
        assert_eq!(d.level(0), 0.);
        d.advance_with_bpm(0.01, 120.);
        assert_eq!(d.level(0), 0.);
    }

    #[test]
    fn all_stop_paths_forget_appointments_before_the_next_frame() {
        for in_fill in [false, true] {
            let mut d = DrumState::default();
            assert!(d.launch_phrase(&hit(3, 66), 1, false));
            assert!(d.launch_phrase(&held(5, 115), 4, true));
            if in_fill {
                d.advance_with_bpm(2., 120.);
            }
            for stop in 0..5 {
                let mut take = d.clone();
                match stop {
                    0 => take.clear(),
                    1 => take.arm_loop(),
                    2 => take.clear_loop(),
                    3 => take.end_rehearsal(),
                    _ => take.advance_with_bpm(0.01, f32::NAN),
                }
                assert!(!take.phrase_protected(1) && !take.phrase_protected(4));
                assert!(!take.phrase_fill_active() && !take.queued_fill());
                take.advance_with_bpm(2., 120.);
                assert_eq!(take.level(5), 0.);
                assert_eq!(take.level(3), 0.);
            }
        }
    }

    #[test]
    fn first_hit_fires_once_at_the_boundary_across_frame_rates() {
        for fps in [24, 30, 60, 120, 144] {
            let mut d = DrumState::default();
            let dt = 1.0 / fps as f32;
            assert!(d.launch_phrase(&held(5, 120), 1, false));
            assert!(d.launch_phrase(&hit(2, 112), 2, true));
            for _ in 1..2 * fps {
                d.advance_with_bpm(dt, 120.);
                assert_eq!(d.active_phrase(), Some(1));
                assert_eq!(d.level(2), 0.);
            }
            d.advance_with_bpm(dt, 120.);
            assert_eq!(d.loop_step(), Some(0));
            assert_eq!(d.active_phrase(), Some(2));
            assert_eq!(d.level(2), 112. / 127.);
            assert_eq!(d.level(5), 0.);
            for _ in 1..2 * fps {
                d.advance_with_bpm(dt, 120.);
                assert!(d.level(2) < 112. / 127.);
                assert_eq!(d.active_phrase(), Some(2));
                assert_eq!(d.level(5), 0.);
            }
            d.advance_with_bpm(dt, 120.);
            assert_eq!(d.loop_step(), Some(0));
            assert_eq!(d.level(5), 120. / 127.);
            assert_eq!(d.active_phrase(), Some(1));
            assert_eq!(d.queued_phrase(), None);
        }
    }

    #[test]
    fn held_steps_require_a_positive_in_bar_range_and_real_velocity() {
        let base = hit(3, 88);
        for (pad, step, length, amount) in [
            (8, 0, 1, 64),
            (usize::MAX, 1, 2, 64),
            (0, 0, 0, 64),
            (0, 1, 1, 0),
            (0, 1, 1, 128),
            (0, 1, 1, 255),
            (1, 16, 1, 100),
            (1, 15, 2, 100),
            (1, 0, 17, 100),
            (1, 4, usize::MAX, 100),
            (1, usize::MAX, 2, 100),
        ] {
            assert!(DrumPhrase::single_hold(pad, step, length, amount).is_none());
            assert!(base.with_hold(pad, step, length, amount).is_none());
        }
        assert_eq!(base, hit(3, 88));
        let all = DrumPhrase::single_hold(7, 0, 16, 127).unwrap();
        assert_eq!(all.lanes()[7], [127; 16]);
        assert_eq!(all.pattern(), hit(7, 127).pattern());
        let end = DrumPhrase::single_hold(7, 15, 1, 1).unwrap();
        assert_eq!(end.pattern()[15], 1);
        assert_eq!(end.lanes()[7][0], 0);
        assert_eq!(end.lanes()[7][15], 1);
    }

    #[test]
    fn hold_edits_overwrite_only_requested_ticks_and_preserve_pointer_gate_edges() {
        let mut d = DrumState::default();
        d.arm_loop();
        d.mouse_hold(3, 74);
        d.advance_with_bpm(0.1875, 120.); // tick 36, inside the edited range
        d.midi(3, 120);
        d.midi(1, 68);
        d.keyboard(7, 127);
        d.advance_with_bpm(0.25, 120.); // tick 84, outside the edited range
        d.midi(3, 109);
        d.keyboard(7, 0);
        d.advance_with_bpm(0.125, 120.);
        d.mouse_hold(3, 0);
        d.stop_loop();
        let before = d.capture_phrase().unwrap();
        let after = before.with_hold(3, 1, 2, 74).unwrap();
        for i in 0..LOOP_TICKS {
            let mut expected = before.hits[i];
            if (24..72).contains(&i) {
                expected[3].tap = 0;
            }
            assert_eq!(after.hits[i], expected);
        }
        assert_eq!(after.pattern()[2], 0);
        assert_eq!(after.pattern()[3], 109);
        assert_eq!(after.lanes()[3][1], 74);
        assert_eq!(after.lanes()[3][2], 74);
        let restored: DrumPhrase =
            serde_json::from_slice(&serde_json::to_vec(&after).unwrap()).unwrap();
        assert_eq!(restored, after);
    }

    #[test]
    fn a_rotated_hold_crossing_the_bar_has_one_onset_not_two() {
        let last = DrumPhrase::single_hold(2, 13, 3, 91).unwrap();
        let wrapped = last.variant(DrumVariation::Later).unwrap();
        let mut expected = [0; 16];
        expected[14] = 91;
        assert_eq!(wrapped.pattern(), expected);
        expected[0] = 91;
        expected[15] = 91;
        assert_eq!(wrapped.lanes()[2], expected);
        let same = wrapped.with_hold(2, 15, 1, 91).unwrap();
        assert_eq!(same, wrapped);
        assert_eq!(wrapped.variant(DrumVariation::Earlier), Some(last));
    }

    #[test]
    fn rendered_holds_end_on_the_exact_tick_after_tempo_changes() {
        for (first, count) in [(0, 1), (2, 4), (14, 2), (15, 1)] {
            let mut d = DrumState::default();
            let mut config = d.config(6);
            config.tail = 0;
            d.set_config(6, config);
            let phrase = DrumPhrase::single_hold(6, first, count, 84).unwrap();
            assert!(d.launch_phrase(&phrase, 4, false));
            for tick in 0..=LOOP_TICKS {
                let expected = if (first * 24..(first + count) * 24).contains(&(tick % LOOP_TICKS))
                {
                    84. / 127.
                } else {
                    0.
                };
                assert_eq!(
                    d.level(6),
                    expected,
                    "tick {tick}, step {first}, length {count}"
                );
                let bpm = if tick % 3 == 0 { 90. } else { 180. };
                d.advance_with_bpm(60. / (bpm * 96.), bpm);
            }
        }
    }

    #[test]
    fn live_playback_cannot_be_replaced_by_a_rehearsal_edit() {
        let mut d = DrumState::default();
        let a = hit(1, 95);
        let b = hit(2, 105);
        assert!(!d.update_rehearsal(&a));
        assert_eq!(d, DrumState::default());
        let protected = |d: &mut DrumState| {
            let snapshot = d.clone();
            assert!(!d.start_rehearsal(&b));
            assert!(!d.update_rehearsal(&b));
            assert_eq!(*d, snapshot);
        };
        d.keyboard(4, 72);
        protected(&mut d);
        d.arm_loop();
        protected(&mut d);
        d.keyboard(5, 100);
        protected(&mut d);
        d.advance_with_bpm(2., 120.);
        protected(&mut d);
        d.stop_loop();
        protected(&mut d);
        assert!(d.launch_phrase(&a, 1, false));
        protected(&mut d);
        assert!(d.launch_phrase(&b, 2, false));
        protected(&mut d);
        assert!(d.cancel_phrase_change());
        assert!(d.launch_phrase(&b, 2, true));
        protected(&mut d);
        d.advance_with_bpm(2., 120.);
        assert!(d.phrase_fill_active());
        protected(&mut d);
        d.advance_with_bpm(2., 120.);
        assert_eq!(d.active_phrase(), Some(1));
        assert!(d.matches_phrase(&a));
    }

    #[test]
    fn rehearsal_cannot_mix_with_shelf_or_manual_only_effects_or_survive_stop() {
        let mut d = DrumState::default();
        let a = hit(0, 96);
        let b = hit(1, 119);
        let unsafe_mix = b.with_step(3, 15, 101).unwrap();
        assert!(d.set_effect(3, Some(3)));
        assert!(!d.start_rehearsal(&unsafe_mix));
        assert!(d.start_rehearsal(&a));
        assert_eq!(d.active_phrase(), None);
        assert_eq!(d.queued_phrase(), None);
        let before = d.clone();
        for id in 1..=4 {
            assert!(!d.phrase_protected(id));
            assert!(!d.launch_phrase(&b, id, false));
            assert!(!d.launch_phrase(&b, id, true));
        }
        assert!(!d.start_rehearsal(&b));
        assert!(!d.update_rehearsal(&unsafe_mix));
        assert!(d.update_rehearsal(&a));
        assert_eq!(d, before);
        d.stop_loop();
        assert!(!d.update_rehearsal(&b));
        assert!(d.play_loop());
        assert!(!d.update_rehearsal(&b));
        assert!(d.matches_phrase(&a));
        d.clear_loop();
        assert!(!d.update_rehearsal(&b));
        assert!(d.start_rehearsal(&b));
        d.arm_loop();
        assert!(!d.update_rehearsal(&a));
    }

    #[test]
    fn rehearsal_reuses_ticks_preserves_hand_and_other_voices_and_never_refires_a_tap() {
        let mut d = DrumState {
            tail: DrumTail::Long,
            ..Default::default()
        };
        let a = DrumPhrase::single_hold(1, 0, 3, 108)
            .unwrap()
            .with_step(2, 0, 73)
            .unwrap();
        assert!(d.start_rehearsal(&a));
        d.keyboard(4, 61);
        d.advance_with_bpm(0.03125, 120.); // six ticks, partway into cell zero
        let buffer = d.looper.hits.as_ptr();
        let now = d.looper.tick;
        let manual = d.pads;
        let voices = d.looper.voices;
        assert!(d.level(2) > 0.);
        let future = a.with_step(1, 2, 98).unwrap().with_step(2, 1, 121).unwrap();
        assert!(d.update_rehearsal(&future));
        assert_eq!(d.looper.voices, voices);
        let pressure = future.with_hold(1, 0, 1, 57).unwrap();
        assert!(d.update_rehearsal(&pressure));
        assert_eq!(d.level(1), 57. / 127.);
        let past = pressure
            .with_step(1, 0, 123)
            .unwrap()
            .with_step(5, 0, 109)
            .unwrap();
        assert!(d.update_rehearsal(&past));
        assert_eq!(d.looper.tick, now);
        assert_eq!(d.looper.hits.as_ptr(), buffer);
        assert_eq!(d.pads, manual);
        assert_eq!(d.looper.voices[2], voices[2]);
        assert_eq!(d.level(1), 0.);
        assert_eq!(d.level(5), 0.);
        assert_eq!(d.loop_pattern(), past.pattern());
        assert!(d.matches_phrase(&past));
        d.advance_with_bpm(0.125, 60.); // tick 18, no catch-up or restart
        assert_eq!(d.level(1), 0.);
        assert_eq!(d.level(5), 0.);
        d.advance_with_bpm(0.03125, 120.); // tick 24
        assert_eq!(d.level(1), 108. / 127.);
        assert_eq!(d.level(2), 121. / 127.);
        assert_eq!(d.level(4), 61. / 127.);
        assert_eq!(d.level(5), 0.);
    }

    #[test]
    fn editing_across_downbeat_removes_only_the_changed_tail() {
        let mut d = DrumState {
            tail: DrumTail::Long,
            ..Default::default()
        };
        let phrase = DrumPhrase::single(6, 15, 102)
            .unwrap()
            .with_step(3, 0, 88)
            .unwrap();
        assert!(d.start_rehearsal(&phrase));
        d.advance_with_bpm(1.875, 120.);
        d.advance_with_bpm(0.125, 120.);
        assert!(d.level(6) > 0.);
        assert_eq!(d.level(3), 88. / 127.);
        let edited = phrase.with_step(6, 15, 0).unwrap();
        assert!(d.update_rehearsal(&edited));
        assert_eq!(d.level(6), 0.);
        assert_eq!(d.level(3), 88. / 127.);
        assert!(d.update_rehearsal(&phrase));
        assert_eq!(d.level(6), 0.);
    }

    #[test]
    fn moving_to_an_empty_lane_keeps_swing_independent_holds_and_unrelated_pads() {
        let mut d = DrumState::default();
        d.arm_loop();
        d.keyboard(7, 61);
        d.advance_with_bpm(0.0625, 120.);
        d.mouse_hold(7, 104);
        d.midi(7, 127);
        d.midi(3, 112);
        d.advance_with_bpm(0.125, 120.);
        d.keyboard(7, 0);
        d.advance_with_bpm(0.1875, 120.);
        d.mouse_hold(7, 0);
        d.stop_loop();

        let original = d.capture_phrase().unwrap();
        let moved = original.move_lane(7, 0).unwrap();
        assert_eq!(moved.pattern(), original.pattern());
        let mut lanes = original.lanes();
        lanes.swap(7, 0);
        assert_eq!(moved.lanes(), lanes);
        for (tick, before) in original.hits.iter().enumerate() {
            let mut expected = *before;
            expected.swap(7, 0);
            assert_eq!(moved.hits[tick], expected);
        }
        assert_eq!(moved.hits[12][0].held, [61, 104]);
        assert_eq!(moved.hits[12][0].tap, 127);
        assert_eq!(moved.hits[36][0].held, [0, 104]);
        assert_eq!(moved.hits[72][0].held, [0; 2]);
        assert_eq!(moved.move_lane(0, 7), Some(original));
    }

    #[test]
    fn swapping_lanes_is_reversible_even_for_a_hold_across_the_bar() {
        let original = DrumPhrase::single_hold(1, 0, 3, 106)
            .unwrap()
            .with_step(6, 7, 73)
            .unwrap()
            .with_step(3, 11, 98)
            .unwrap()
            .variant(DrumVariation::Earlier)
            .unwrap();
        let swapped = original.swap_lanes(1, 6).unwrap();
        assert_eq!(swapped.pattern(), original.pattern());
        assert_eq!(swapped.lanes()[1], original.lanes()[6]);
        assert_eq!(swapped.lanes()[6], original.lanes()[1]);
        assert_eq!(swapped.hits[0][6].held, [106, 0]);
        assert_eq!(swapped.hits[LOOP_TICKS - 1][6].held, [106, 0]);
        assert_eq!(swapped.pattern()[0], 0);
        assert_eq!(swapped.pattern()[15], 106);
        assert_eq!(swapped.swap_lanes(1, 6), Some(original));
    }

    #[test]
    fn lane_exchange_checks_occupancy_bounds_and_exact_noops_not_display_peaks() {
        let a = hit(0, 114).with_step(2, 0, 114).unwrap();
        let snapshot = a.clone();
        for (from, to) in [
            (0, 0),
            (1, 0),
            (1, 7),
            (8, 0),
            (0, 8),
            (usize::MAX, 0),
            (0, usize::MAX),
        ] {
            assert!(a.move_lane(from, to).is_none());
            assert!(a.swap_lanes(from, to).is_none());
        }
        assert!(a.move_lane(0, 2).is_none());
        assert!(a.swap_lanes(0, 2).is_none());
        assert!(a.swap_lanes(0, 1).is_none());
        assert_eq!(a, snapshot);

        let mut raw = a.hits;
        raw[0][2].tap = 0;
        raw[13][2].tap = 114;
        let swung = DrumPhrase::new(raw).unwrap();
        assert_eq!(swung.lanes()[0], swung.lanes()[2]);
        let swapped = swung.swap_lanes(0, 2).unwrap();
        assert_eq!(swapped.hits[13][0].tap, 114);
        assert_eq!(swapped.hits[0][2].tap, 114);
        assert_eq!(swapped.swap_lanes(2, 0), Some(swung));
    }

    #[test]
    fn timing_uses_low_bits_and_counts_gate_starts_pressure_and_taps_not_releases() {
        let mut raw = vec![super::Tick::default(); LOOP_TICKS];
        for (i, tick) in raw.iter_mut().enumerate() {
            let pad = &mut tick[6];
            if (2..29).contains(&i) {
                pad.held[0] = if i < 7 { 90 } else { 35 };
            }
            if (5..13).contains(&i) {
                pad.held[1] = if i < 10 { 112 } else { 84 };
            }
            if [0, 1, 7, 23, 24, 30, 383].contains(&i) {
                pad.tap = 105;
            }
        }
        let phrase = DrumPhrase::new(raw).unwrap();
        let timing = phrase.timing(6);
        // Keyboard pressure changes at 7 even under a louder pointer; a tap
        // on the same tick still sets one bit. Pointer up at 13 isn't a hit.
        assert_eq!(
            timing[0],
            (1 | 2 | 4 | 1 << 5 | 1 << 7 | 1 << 10 | 1 << 23, 0x00ff_fffc)
        );
        assert_eq!(timing[1], (1 | 1 << 6, 0x1f));
        assert_eq!(timing[15], (1 << 23, 0));
        assert_eq!(timing[2..15], [(0, 0); 13]);
        for pad in [0, 5, 7, 8, usize::MAX] {
            assert_eq!(phrase.timing(pad), [(0, 0); 16]);
        }
    }

    #[test]
    fn timing_distinguishes_cross_bar_continuations_and_real_downbeat_pressure() {
        let phrase = DrumPhrase::single_hold(4, 0, 3, 95)
            .unwrap()
            .variant(DrumVariation::Earlier)
            .unwrap();
        let full = (1 << 24) - 1;
        let mask = phrase.timing(4);
        assert_eq!(mask[15], (1, full));
        assert_eq!(mask[0], (0, full));
        assert_eq!(mask[1], (0, full));
        assert_eq!(mask[2], (0, 0));
        let pressured = phrase.with_hold(4, 0, 1, 75).unwrap();
        assert_eq!(pressured.timing(4)[0], (1, full));
        assert_eq!(pressured.timing(4)[1], (1, full));
        let continuous = DrumPhrase::single_hold(7, 0, 16, 73).unwrap();
        assert_eq!(continuous.timing(7), [(0, full); 16]);
        assert_eq!(continuous.pattern()[0], 73);
    }

    #[test]
    fn timing_cache_is_shared_on_clone_and_rebuilt_after_edits_and_deserialization() {
        let phrase = DrumPhrase::single_hold(2, 6, 2, 97)
            .unwrap()
            .with_step(2, 1, 87)
            .unwrap();
        let copy = phrase.clone();
        assert!(std::sync::Arc::ptr_eq(&phrase.timing, &copy.timing));
        let edited = copy.groove(100, 66).unwrap().move_lane(2, 5).unwrap();
        assert_eq!(phrase.timing(2)[1], (1, 0));
        assert_eq!(edited.timing(5)[1], (1 << 8, 0));
        assert_eq!(edited.timing(2), [(0, 0); 16]);
        let mut value = serde_json::to_value(&edited).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 1);
        assert!(value.get("timing").is_none());
        let restored: DrumPhrase = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(restored.timing(5), edited.timing(5));
        value["timing"] = serde_json::json!([]);
        assert!(serde_json::from_value::<DrumPhrase>(value).is_err());
    }

    #[test]
    fn strokes_separate_real_edges_from_pressure_even_when_they_coincide() {
        let mut raw = vec![super::Tick::default(); LOOP_TICKS];
        for (i, tick) in raw.iter_mut().enumerate().take(48) {
            tick[2].held[1] = 20 + i as u8;
        }
        raw[10][2].tap = 127;
        raw[24][2].held[0] = 100;
        raw[25][2].held[0] = 90;
        for tick in &mut raw[50..76] {
            tick[2].held[1] = 80;
        }
        let phrase = DrumPhrase::new(raw).unwrap();
        let full = (1 << 24) - 1;
        assert_eq!(phrase.timing(2)[..2], [(full, full); 2]);
        let strokes = phrase.stroke_timing(2);
        assert_eq!(strokes[..2], [(1 | (1 << 10), full), (1, full)]);
        assert_eq!(strokes[2], (4, full & !3));
        let trace = phrase.glide_contour(2).unwrap();
        assert_eq!(trace[10], 30); // tap has its own stem, not a pressure spike
        assert_eq!(trace[23..27], [43, 100, 90, 46]);
        assert!(trace[48..].iter().all(|&v| v == 0));
        assert_eq!(phrase.stroke_timing(usize::MAX), [(0, 0); 16]);
        assert!(phrase.glide_contour(usize::MAX).is_none());
        let plain = DrumPhrase::single_hold(1, 0, 3, 120).unwrap();
        assert!(plain.glide_contour(1).is_none());
        assert_eq!(plain.stroke_timing(1), plain.timing(1));
    }

    #[test]
    fn wrapped_pressure_stays_one_stroke_on_move_clone_and_reload() {
        let phrase = DrumPhrase::single_hold(4, 0, 2, 105)
            .unwrap()
            .variant(DrumVariation::Earlier)
            .unwrap()
            .with_hold(4, 0, 1, 40)
            .unwrap();
        assert_eq!(phrase.timing(4)[0].0, 1);
        assert_eq!(phrase.stroke_timing(4)[0].0, 0);
        assert_eq!(phrase.stroke_timing(4)[15].0, 1);
        let trace = phrase.glide_contour(4).unwrap();
        assert_eq!((trace[383], trace[0], trace[24]), (105, 40, 0));
        assert!(std::sync::Arc::ptr_eq(
            &trace,
            &phrase.clone().glide_contour(4).unwrap()
        ));
        let moved = phrase.move_lane(4, 6).unwrap();
        let data = serde_json::to_value(&moved).unwrap();
        assert_eq!(data.as_object().unwrap().len(), 1);
        let restored: DrumPhrase = serde_json::from_value(data).unwrap();
        assert!(restored.glide_contour(4).is_none());
        assert_eq!(restored.glide_contour(6).unwrap(), trace);
        assert_eq!(restored.stroke_timing(6), phrase.stroke_timing(4));
    }
}
