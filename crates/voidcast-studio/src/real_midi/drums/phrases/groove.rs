//! Move attacks on the 96 PPQN clock, never resample a gate or quantize
//! the sixteen-cell display. Only explicit draft edits call this module.
use super::{DrumPhrase, Tick, LOOP_TICKS, PAD_COUNT, TICKS_PER_STEP};

const PAIR: usize = 2 * TICKS_PER_STEP;

/// Nearest swung sixteenth, with ties going to the earlier point. The final
/// pickup belongs to this bar: don't snap it to tick zero of the next one.
fn destination(tick: usize, strength: usize, offbeat: usize) -> usize {
    let pair = tick / PAIR * PAIR;
    let nearest = [pair, pair + offbeat, pair + PAIR]
        .into_iter()
        .min_by_key(|grid| grid.abs_diff(tick))
        .unwrap();
    if nearest == LOOP_TICKS {
        return tick;
    }
    let shift = (tick.abs_diff(nearest) * strength + 50) / 100;
    if nearest < tick {
        tick - shift
    } else {
        tick + shift
    }
}

struct Gate {
    start: usize,
    len: usize,
    pad: usize,
    channel: usize,
}

struct Spacing {
    from: usize,
    to: usize,
    minimum: usize,
}

/// A correction can conflict with its other neighbour. Recheck until
/// stable: every violation freezes at least one more attack in its original
/// position, and the unmodified bar always satisfies all constraints.
fn protect_attacks(at: &mut [usize; LOOP_TICKS], spacing: &[Spacing]) {
    loop {
        let mut changed = false;
        for &Spacing { from, to, minimum } in spacing {
            let wrap = if to < from { LOOP_TICKS } else { 0 };
            if at[from] + minimum > at[to] + wrap {
                at[from] = from;
                at[to] = to;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

impl DrumPhrase {
    /// Pull each attack 1..=100 percent toward the grid. Swing is the first
    /// sixteenth's share of the pair (50 = straight, 66 = roughly 2:1).
    pub(crate) fn groove(&self, strength: u8, swing: u8) -> Option<Self> {
        if !(1..=100).contains(&strength) || !(50..=75).contains(&swing) {
            return None;
        }
        let offbeat = (PAIR * usize::from(swing) + 50) / 100;
        let mut at = std::array::from_fn(|t| destination(t, usize::from(strength), offbeat));
        let mut spacing = Vec::new();
        let mut gates = Vec::new();
        let mut previous = [None; PAD_COUNT];
        let mut last = None;

        // One destination per original tick keeps a chord together. Distinct
        // pads can land together, but never reverse order. A single pad
        // always keeps at least one distinct tick per attack.
        for (start, tick) in self.hits.iter().enumerate() {
            let mut attack = false;
            for (pad, note) in tick.iter().enumerate() {
                let mut hit = note.tap != 0;
                for channel in 0..2 {
                    let held = |offset: usize| {
                        self.hits[(start + offset) % LOOP_TICKS][pad].held[channel] != 0
                    };
                    if note.held[channel] == 0 || held(LOOP_TICKS - 1) {
                        continue;
                    }
                    hit = true;
                    // A run may straddle tick zero. Velocity changes inside
                    // one continuous press travel with its original contour.
                    let len = (1..LOOP_TICKS).take_while(|&i| held(i)).count() + 1;
                    gates.push(Gate {
                        start,
                        len,
                        pad,
                        channel,
                    });
                    if let Some(next) = (len + 1..LOOP_TICKS).find(|&i| held(i)) {
                        // Leave a real key-up tick before the next press of
                        // this source, even when both velocities are equal.
                        spacing.push(Spacing {
                            from: start,
                            to: (start + next) % LOOP_TICKS,
                            minimum: len + 1,
                        });
                    }
                }
                if hit {
                    attack = true;
                    if let Some(from) = previous[pad].replace(start) {
                        spacing.push(Spacing {
                            from,
                            to: start,
                            minimum: 1,
                        });
                    }
                }
            }
            if attack {
                if let Some(from) = last.replace(start) {
                    spacing.push(Spacing {
                        from,
                        to: start,
                        minimum: 0,
                    });
                }
            } else {
                at[start] = start;
            }
        }

        protect_attacks(&mut at, &spacing);
        if at.iter().enumerate().all(|(tick, &dest)| tick == dest) {
            return None;
        }
        let mut hits = vec![Tick::default(); LOOP_TICKS];
        for (start, tick) in self.hits.iter().enumerate() {
            for (pad, note) in tick.iter().enumerate() {
                if note.tap != 0 {
                    hits[at[start]][pad].tap = note.tap;
                }
            }
        }
        // A channel held through the whole bar has no attack to move.
        for pad in 0..PAD_COUNT {
            for channel in 0..2 {
                if self.hits.iter().all(|tick| tick[pad].held[channel] != 0) {
                    for (dest, src) in hits.iter_mut().zip(&self.hits) {
                        dest[pad].held[channel] = src[pad].held[channel];
                    }
                }
            }
        }
        for Gate {
            start,
            len,
            pad,
            channel,
        } in gates
        {
            for offset in 0..len {
                let src = (start + offset) % LOOP_TICKS;
                let dest = (at[start] + offset) % LOOP_TICKS;
                hits[dest][pad].held[channel] = self.hits[src][pad].held[channel];
            }
        }
        if hits == self.hits {
            return None;
        }
        Self::new(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::super::DrumVariation;
    use super::*;

    fn taps(phrase: &DrumPhrase, pad: usize) -> Vec<(usize, u8)> {
        phrase
            .hits
            .iter()
            .enumerate()
            .filter_map(|(i, tick)| {
                let value = tick[pad].tap;
                (value != 0).then_some((i, value))
            })
            .collect()
    }

    fn gestures(phrase: &DrumPhrase, pad: usize, ch: usize) -> Vec<(usize, Vec<u8>)> {
        let level = |i: usize| phrase.hits[i % LOOP_TICKS][pad].held[ch];
        let mut runs = Vec::new();
        for i in 0..LOOP_TICKS {
            if level(i) != 0 && level(i + LOOP_TICKS - 1) == 0 {
                let body = (i..i + LOOP_TICKS)
                    .map(level)
                    .take_while(|&v| v != 0)
                    .collect();
                runs.push((i, body));
            }
        }
        runs
    }

    #[test]
    fn invalid_parameters_noops_and_terminal_pickups_never_manufacture_a_downbeat() {
        let base = DrumPhrase::single(0, 0, 96).unwrap();
        for (strength, swing) in [(0, 50), (101, 50), (255, 255), (80, 49), (100, 76)] {
            assert!(base.groove(strength, swing).is_none());
        }
        for swing in 50..=75 {
            assert!(base.groove(100, swing).is_none());
        }
        let mut hits = base.hits;
        hits[LOOP_TICKS - 1][0].tap = 127;
        let phrase = DrumPhrase::new(hits).unwrap();
        assert!(phrase.groove(100, 50).is_none());
        assert!(phrase.groove(100, 75).is_none());
        assert_eq!(taps(&phrase, 0), [(0, 96), (383, 127)]);
    }

    #[test]
    fn straight_and_swung_targets_interpolate_on_the_96_ppqn_clock() {
        let mut raw = vec![Tick::default(); LOOP_TICKS];
        for (t, v) in [(6, 1), (24, 47), (44, 99), (72, 120), (360, 127)] {
            raw[t][3].tap = v;
        }
        raw[6][5].tap = 71;
        let original = DrumPhrase::new(raw).unwrap();
        let before = original.clone();
        assert!(original.groove(1, 50).is_none());
        let halfway = original.groove(50, 50).unwrap();
        assert_eq!(
            taps(&halfway, 3),
            [(3, 1), (24, 47), (46, 99), (72, 120), (360, 127)]
        );
        assert_eq!(taps(&halfway, 5), [(3, 71)]);
        for (swing, offset) in [(50, 24), (60, 29), (66, 32), (75, 36)] {
            let edited = original.groove(100, swing).unwrap();
            assert_eq!(
                taps(&edited, 3),
                [
                    (0, 1),
                    (offset, 47),
                    (48, 99),
                    (48 + offset, 120),
                    (336 + offset, 127)
                ]
            );
            assert_eq!(taps(&edited, 5), [(0, 71)]);
            assert_eq!(edited.pattern()[0], 71);
            assert_eq!(edited.lanes()[3][15], 127);
            assert!(edited.groove(100, swing).is_none());
        }
        assert_eq!(original, before);
    }

    #[test]
    fn independent_holds_preserve_duration_pressure_changes_and_full_bar_channels() {
        let mut raw = vec![Tick::default(); LOOP_TICKS];
        for (i, tick) in raw.iter_mut().enumerate() {
            if (5..60).contains(&i) {
                tick[2].held[0] = if i < 30 { 45 } else { 111 };
            }
            if (19..34).contains(&i) {
                tick[2].held[1] = 76;
            }
            tick[5].held[0] = if i < 299 { 63 } else { 64 };
        }
        raw[44][2].tap = 127;
        let original = DrumPhrase::new(raw).unwrap();
        let edited = original.groove(100, 50).unwrap();
        assert_eq!(
            gestures(&edited, 2, 0),
            [(0, [vec![45; 25], vec![111; 30]].concat())]
        );
        assert_eq!(gestures(&edited, 2, 1), [(24, vec![76; 15])]);
        assert_eq!(taps(&edited, 2), [(48, 127)]);
        assert!(original
            .hits
            .iter()
            .zip(&edited.hits)
            .all(|(a, b)| a[5] == b[5]));
    }

    #[test]
    fn dense_rolls_same_pad_chords_and_close_gate_releases_keep_every_attack() {
        let mut raw = vec![Tick::default(); LOOP_TICKS];
        for (i, tick) in raw.iter_mut().enumerate() {
            if (7..32).contains(&i) || (34..40).contains(&i) {
                tick[0].held[0] = 97;
            }
        }
        for (i, v) in [(62, 38), (68, 85), (90, 127)] {
            raw[i][1].tap = v;
        }
        raw[62][2].tap = 71;
        raw[66][3].tap = 87;
        raw[109][4].tap = 77;
        raw[112][4].held[1] = 91;
        let original = DrumPhrase::new(raw).unwrap();
        let edited = original.groove(100, 50).unwrap();
        assert_eq!(
            gestures(&edited, 0, 0),
            [(7, vec![97; 25]), (34, vec![97; 6])]
        );
        assert_eq!(taps(&edited, 1), [(62, 38), (68, 85), (96, 127)]);
        assert_eq!(taps(&edited, 2), [(62, 71)]);
        assert_eq!(taps(&edited, 3), [(66, 87)]);
        assert_eq!(taps(&edited, 4), [(109, 77)]);
        assert_eq!(gestures(&edited, 4, 1), [(112, vec![91])]);
    }

    #[test]
    fn rotated_wrap_is_a_single_gesture_and_still_requires_a_release_before_the_next_one() {
        let mut raw = vec![Tick::default(); LOOP_TICKS];
        for tick in &mut raw[19..64] {
            tick[6].held[1] = 103;
        }
        for tick in &mut raw[70..75] {
            tick[6].held[1] = 103;
        }
        let mut phrase = DrumPhrase::new(raw).unwrap();
        for _ in 0..2 {
            phrase = phrase.variant(DrumVariation::Earlier).unwrap();
        }
        let moved = phrase.groove(100, 50).unwrap();
        assert_eq!(
            gestures(&moved, 6, 1),
            [(24, vec![103; 5]), (360, vec![103; 45])]
        );
        assert_eq!(moved.pattern()[0], 0);
        assert_eq!(moved.pattern()[15], 103);
        // Lengthen the crossing gate by four ticks. Snapping would now
        // swallow the gap; the two attacks must remain as played.
        let mut raw = phrase.hits;
        for tick in &mut raw[16..20] {
            tick[6].held[1] = 103;
        }
        let crowded = DrumPhrase::new(raw).unwrap();
        assert!(crowded.groove(100, 50).is_none());
    }

    #[test]
    fn dense_mixed_input_preserves_every_tap_and_independent_cyclic_gate_contour() {
        let mut seed = 0x8324_1e6bu32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        for (strength, swing) in [(27, 50), (50, 60), (75, 66), (100, 75)] {
            let mut raw = vec![Tick::default(); LOOP_TICKS];
            for tick in &mut raw {
                for pad in tick {
                    if next() < 25 {
                        pad.tap = next() % 127 + 1;
                    }
                    for gate in &mut pad.held {
                        if next() < 72 {
                            *gate = next() % 127 + 1;
                        }
                    }
                }
            }
            let original = DrumPhrase::new(raw).unwrap();
            let edited = original
                .groove(strength, swing)
                .unwrap_or_else(|| original.clone());
            for pad in 0..PAD_COUNT {
                let levels =
                    |p: &DrumPhrase| taps(p, pad).into_iter().map(|(_, v)| v).collect::<Vec<_>>();
                assert_eq!(levels(&original), levels(&edited));
                for ch in 0..2 {
                    let contours = |p: &DrumPhrase| {
                        gestures(p, pad, ch)
                            .into_iter()
                            .map(|(_, v)| v)
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(contours(&original), contours(&edited));
                }
            }
        }
    }
}
