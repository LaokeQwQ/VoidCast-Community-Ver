//! Decide the *colour* of one accepted onset. No clock, random numbers or
//! timers here: a fill cannot create extra hits in a breakdown or during silence.
use crate::workspace::BeatBand;

// In DRUM_PADS order. Keep Tear and Pixel for intentional manual/fixed hits:
// automatic accompaniment shouldn't repeatedly slice or obscure the picture.
use crate::fx::pads::{EDGE, FLOW, IMPACT, INK, PRISM, TWIST};

#[derive(Default)]
pub(super) struct Phrase {
    step: u8,
    energy: Option<f32>,
    last: Option<usize>,
}

impl Phrase {
    /// If the performer assigned a manual-only effect to this pad, play a
    /// gentler answer. Prefer silence over triggering a strobe or a hard cut.
    pub(super) fn substitute(
        &mut self,
        previous: Option<usize>,
        allowed: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let safe = [FLOW, INK, EDGE]
            .into_iter()
            .find(|&pad| Some(pad) != previous && allowed(pad));
        self.last = safe.or(previous);
        safe
    }

    /// Advance on heard attacks, even under a held key and on divided beats.
    /// A sparse 1:4 take still traverses the whole four-bar arrangement.
    pub(super) fn note(
        &mut self,
        band: BeatBand,
        power: f32,
        level: f32,
        strength: u8,
        play: bool,
    ) -> Option<(usize, u8)> {
        let energy = 0.8 * power + 0.2 * level;
        let mean = self.energy.unwrap_or(energy);
        let lift = energy > mean + 0.18;
        let soft = energy < 0.35 || energy < mean - 0.18;
        self.energy = Some(mean + 0.23 * (energy - mean));
        let step = self.step;
        self.step = (step + 1) % 16;
        if !play {
            return None;
        }

        // Four answers to the same groove: open, colour, return, turn around.
        // Follow actual attacks, not the transport BPM, which may be unrelated.
        let beat = usize::from(step % 4);
        let bar = usize::from(step / 4);
        let (choice, answer) = match band {
            BeatBand::Vocal | BeatBand::Mid => {
                let voice = if lift {
                    EDGE
                } else if soft {
                    INK
                } else {
                    [FLOW, INK, EDGE, FLOW][(beat + bar) % 4]
                };
                (voice, if soft { FLOW } else { INK })
            }
            BeatBand::Bass => {
                let bass = if lift {
                    TWIST
                } else if soft {
                    INK
                } else {
                    [TWIST, FLOW, INK, PRISM][(beat + bar) % 4]
                };
                (bass, FLOW)
            }
            BeatBand::Inst => {
                let part = if soft {
                    FLOW
                } else {
                    [PRISM, FLOW, INK, PRISM][(beat + bar) % 4]
                };
                (part, if soft { INK } else { FLOW })
            }
            BeatBand::Drum | BeatBand::Snare | BeatBand::Hats | BeatBand::High => (EDGE, FLOW),
            _ => {
                let kick = if lift {
                    IMPACT
                } else if soft {
                    FLOW
                } else {
                    match beat {
                        0 => [IMPACT, TWIST, IMPACT, PRISM][bar],
                        1 => {
                            if bar % 2 == 0 {
                                EDGE
                            } else {
                                FLOW
                            }
                        }
                        2 => {
                            if energy > 0.7 {
                                IMPACT
                            } else {
                                TWIST
                            }
                        }
                        _ => {
                            if bar % 2 == 0 {
                                PRISM
                            } else {
                                INK
                            }
                        }
                    }
                };
                (kick, if soft { INK } else { EDGE })
            }
        };
        let pad = if Some(choice) != self.last {
            choice
        } else if answer != choice {
            answer
        } else {
            EDGE
        };
        self.last = Some(pad);
        // Geometry and tiling have more visual weight than a colour accent.
        let balance = match pad {
            TWIST | PRISM => 0.58,
            EDGE | INK => 0.77,
            _ => 1.,
        };
        let accent = if lift || beat == 0 { 0.1 } else { 0. };
        let velocity = (0.36 + 0.54 * energy + accent).min(1.) * balance * f32::from(strength);
        Some((pad, velocity.round().max(1.) as u8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::DRUM_PADS;

    #[test]
    fn steady_kicks_with_any_divider_answer_on_different_pads() {
        for every in [1, 2, 4] {
            let mut phrase = Phrase::default();
            let mut heard = Vec::new();
            for step in 0..16 {
                if let Some((pad, v)) = phrase.note(BeatBand::Kick, 1., 1., 100, step % every == 0)
                {
                    assert!((1..=100).contains(&v));
                    heard.push(DRUM_PADS[pad].key);
                }
            }
            assert_eq!(heard.len(), 16 / every);
            assert_eq!(heard[0], "Q");
            assert!(heard.contains(&"U") && heard.contains(&"I"), "{heard:?}");
            assert!(heard.windows(2).all(|w| w[0] != w[1]));
        }
    }

    #[test]
    fn vocal_bass_and_energy_changes_are_visually_distinct() {
        let first = |band, power| {
            Phrase::default()
                .note(band, power, power, 120, true)
                .unwrap()
        };
        assert_eq!(first(BeatBand::Bass, 0.8).0, TWIST);
        assert_eq!(first(BeatBand::Vocal, 0.8).0, FLOW);
        assert_eq!(first(BeatBand::Drum, 0.8).0, EDGE);
        assert_eq!(first(BeatBand::Inst, 0.8).0, PRISM);
        let soft = first(BeatBand::Kick, 0.15);
        let strong = first(BeatBand::Kick, 0.92);
        assert_ne!(soft.0, strong.0);
        assert!(soft.1 < strong.1);
        let mut phrase = Phrase::default();
        assert_eq!(phrase.note(BeatBand::Vocal, 0.1, 0.2, 90, false), None);
        assert_eq!(
            phrase.note(BeatBand::Kick, 0.9, 1., 90, true).unwrap().0,
            IMPACT
        );
    }
}
