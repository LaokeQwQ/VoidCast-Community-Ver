//! Drafts for visual FX only. Resolving a draft neither changes a binding nor
//! arms, launches or replaces the performer’s current loop.
use crate::real_midi::{DrumPhrase, DrumState, DRUM_PADS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Preset {
    Tide,
    Prism,
    Push,
    Break,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Twist {
    Echo,
    Lift,
}

// Closest rack effect to each unpatched visual voice in DrumState::apply_fx.
// Impact has no rack equivalent: its zoom and colour shift can both be zero.
pub(super) const IMPACT: u8 = u8::MAX;
use crate::fx::pads::NATIVE;

pub(super) fn voice(drum: &DrumState, pad: usize) -> Option<u8> {
    let patch = drum.config(pad);
    if !drum.allows_automation(pad) || patch.strength == 0 {
        return None;
    }
    let id = drum.effect(pad).unwrap_or(NATIVE[pad]);
    match id {
        // Avoid full-frame negative and shutter even in an all-custom bank.
        3 | 15 | 16 => None,
        IMPACT if patch.zoom == 0 && patch.rgb == 0 => None,
        _ => Some(id),
    }
}

// Same-key ties are deterministic. A missing voice falls back to an available
// gentle patch, never to a hard-coded pad which might now be a strobe.
pub(super) fn choose(bank: &[Option<u8>; DRUM_PADS.len()], preference: &[u8]) -> Option<usize> {
    preference
        .iter()
        .chain(&[9, 17, 10, 4, 8, 2, 14])
        .find_map(|id| bank.iter().position(|v| *v == Some(*id)))
        .or_else(|| bank.iter().position(Option::is_some))
}

pub(super) fn level(drum: &DrumState, pad: usize, amount: u8) -> u8 {
    // Patch gain can reach 200%. Keep the gesture restrained without
    // changing any of the performer's settings.
    (u16::from(amount) * 100 / drum.config(pad).strength.max(100)) as u8
}

impl Preset {
    pub(super) const ALL: [Self; 4] = [Self::Tide, Self::Prism, Self::Push, Self::Break];

    pub(super) fn label(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Tide => crate::msg::performance::TIDE,
            Self::Prism => crate::msg::performance::PRISM,
            Self::Push => crate::msg::performance::PUSH,
            Self::Break => crate::msg::performance::BREAK,
        };
        if english {
            en
        } else {
            zh
        }
    }

    pub(super) fn hint(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Tide => crate::msg::performance::SOFT_WASH_LIGHTER_ANSWER_TWO_BEATS,
            Self::Prism => crate::msg::performance::STRONG_MIDDLE_ACCENT_THEN_ROOM_ORIGINAL,
            Self::Push => crate::msg::performance::THREE_GROWING_PUSHES_THEN_GENTLE_RELEASE,
            Self::Break => crate::msg::performance::ONE_OPENING_HIT_PAUSE_THEN_THREE,
        };
        if english {
            en
        } else {
            zh
        }
    }

    pub(super) fn build(self, drum: &DrumState) -> Option<DrumPhrase> {
        // (visual step, intensity, preferred FX IDs). One gesture at a time;
        // even across the loop boundary leave at least two empty cells.
        let strokes: &[(usize, u8, &[u8])] = match self {
            Self::Tide => &[(0, 42, &[9, 14, 22]), (8, 28, &[17, 4, 2])],
            Self::Prism => &[(0, 45, &[10, 11]), (6, 78, &[18, 5, 6]), (10, 36, &[9, 8])],
            Self::Push => &[
                (0, 36, &[20, IMPACT, 23]),
                (4, 60, &[20, IMPACT, 23]),
                (8, 90, &[20, IMPACT, 23]),
                (12, 30, &[19, 8, 10]),
            ],
            Self::Break => &[
                (0, 66, &[IMPACT, 20, 11]),
                (7, 40, &[12, 13, 24]),
                (10, 58, &[7, 1, 8]),
                (13, 76, &[10, 11, 18]),
            ],
        };
        let bank = std::array::from_fn(|pad| voice(drum, pad));
        let mut draft: Option<DrumPhrase> = None;
        for &(step, amount, preference) in strokes {
            let pad = choose(&bank, preference)?;
            let level = level(drum, pad, amount);
            draft = Some(match draft {
                Some(phrase) => phrase.with_step(pad, step, level)?,
                None => DrumPhrase::single(pad, step, level)?,
            });
        }
        draft.filter(|phrase| drum.phrase_safe(phrase))
    }
}

impl Twist {
    pub(super) const ALL: [Self; 2] = [Self::Echo, Self::Lift];

    pub(super) fn label(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Echo => crate::msg::performance::ECHO,
            Self::Lift => crate::msg::performance::LIFT,
        };
        if english {
            en
        } else {
            zh
        }
    }

    pub(super) fn hint(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Echo => crate::msg::performance::REPEAT_LAST_ACCENT_ONE_BEAT_LATER,
            Self::Lift => crate::msg::performance::ADD_SINGLE_ACCENT_SECOND_HALF_USING,
        };
        if english {
            en
        } else {
            zh
        }
    }

    pub(super) fn apply(self, drum: &DrumState, phrase: &DrumPhrase) -> Option<DrumPhrase> {
        if !drum.phrase_safe(phrase) {
            return None;
        }
        let lanes = phrase.lanes();
        let peaks = phrase.pattern();
        let last = peaks.iter().rposition(|&peak| peak > 0)?;
        // Include held cells, not just fresh strikes. Keep two cells of
        // breathing space either side, including across the loop seam.
        let space = |step: usize| {
            step < 16 && (step + 14..=step + 18).all(|i| lanes.iter().all(|lane| lane[i % 16] == 0))
        };
        let (pad, step, amount) = match self {
            Self::Echo => {
                let step = last + 4;
                let amount = peaks[last] / 2;
                if amount == 0 || !space(step) {
                    return None;
                }
                let pad = lanes.iter().enumerate().position(|(pad, lane)| {
                    lane[last] == peaks[last]
                        && (last == 0 || lane[last - 1] == 0)
                        && voice(drum, pad).is_some()
                })?;
                (pad, step, amount)
            }
            Self::Lift => {
                let step = [12, 8, 10, 14, 11, 9, 13, 15]
                    .into_iter()
                    .find(|&s| space(s))?;
                let bank = std::array::from_fn(|pad| voice(drum, pad));
                let pad = choose(&bank, &[10, 9, 4, 14, 22])?;
                (pad, step, level(drum, pad, 58))
            }
        };
        let result = phrase.with_step(pad, step, amount)?;
        drum.phrase_safe(&result).then_some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patched(ids: [u8; 8]) -> DrumState {
        let mut drum = DrumState::default();
        for (pad, id) in ids.into_iter().enumerate() {
            assert!(drum.set_effect(pad, Some(id)));
        }
        drum
    }

    #[test]
    fn four_different_static_drafts_leave_the_live_bank_untouched() {
        let drum = DrumState::default();
        let before = drum.clone();
        let drafts = Preset::ALL.map(|preset| {
            let draft = preset.build(&drum).unwrap();
            assert_eq!(preset.build(&drum).as_ref(), Some(&draft));
            assert!(drum.phrase_safe(&draft));
            let peaks = draft.pattern();
            let mut count = 0;
            for (i, &peak) in peaks.iter().enumerate() {
                if peak > 0 {
                    count += 1;
                    assert_eq!(peaks[(i + 1) % 16], 0);
                    assert_eq!(peaks[(i + 2) % 16], 0);
                    assert!(peak <= 90);
                }
            }
            assert!((2..=4).contains(&count));
            draft
        });
        for (index, draft) in drafts.iter().enumerate() {
            assert!(!drafts[..index].contains(draft));
        }
        assert_eq!(drafts[0].lanes()[6][0], 42);
        assert_eq!(drafts[1].lanes()[5][6], 78);
        assert_eq!(drafts[2].lanes()[0][8], 90);
        assert_eq!(drafts[3].lanes()[1][10], 58);
        assert_eq!(drum, before);
    }

    #[test]
    fn actual_mappings_win_over_native_names_and_gain_is_bounded() {
        let mut drum = patched([3, 9, 20, 18, 17, 3, 10, 3]);
        let mut config = drum.config(1);
        config.strength = 200;
        drum.set_config(1, config);
        let wash = Preset::Tide.build(&drum).unwrap().lanes();
        assert_eq!(wash[1][0], 21);
        assert_eq!(wash[4][8], 28);
        assert_eq!(Preset::Push.build(&drum).unwrap().lanes()[2][8], 90);
        assert_eq!(Preset::Prism.build(&drum).unwrap().lanes()[3][6], 78);
        config.strength = 0;
        drum.set_config(1, config);
        assert_eq!(Preset::Tide.build(&drum).unwrap().lanes()[1], [0; 16]);
    }

    #[test]
    fn one_usable_pad_is_enough_but_a_manual_only_bank_stays_silent() {
        let bank = patched([3, 15, 3, 16, 3, 3, 8, 3]);
        let blocked = patched([3; 8]);
        for preset in Preset::ALL {
            let draft = preset.build(&bank).unwrap();
            assert_eq!(draft.lanes()[6], draft.pattern());
            assert!(draft
                .lanes()
                .iter()
                .enumerate()
                .all(|(i, lane)| i == 6 || *lane == [0; 16]));
            assert!(preset.build(&blocked).is_none());
            for twist in Twist::ALL {
                assert!(twist.apply(&blocked, &draft).is_none());
            }
        }
    }

    #[test]
    fn echo_reuses_the_last_peak_and_lift_prefers_the_mapped_edge() {
        let drum = patched([3, 10, 3, 9, 3, 3, 3, 3]);
        let draft = DrumPhrase::single(1, 0, 80)
            .unwrap()
            .with_step(3, 5, 65)
            .unwrap();
        let initial = draft.clone();
        let echo = Twist::Echo.apply(&drum, &draft).unwrap();
        assert_eq!(echo, draft.with_step(3, 9, 32).unwrap());
        let lift = Twist::Lift.apply(&drum, &draft).unwrap();
        assert_eq!(lift, draft.with_step(1, 12, 58).unwrap());
        assert_eq!(draft, initial);
        let packed = Preset::Push.build(&drum).unwrap();
        assert!(Twist::ALL
            .into_iter()
            .all(|t| t.apply(&drum, &packed).is_none()));
        let seam = DrumPhrase::single(3, 0, 64)
            .unwrap()
            .with_step(1, 10, 54)
            .unwrap();
        assert!(Twist::Echo.apply(&drum, &seam).is_none());
    }
}
