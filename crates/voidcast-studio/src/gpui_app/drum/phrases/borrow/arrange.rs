//! Arrange detected transients into **visual** gestures. One attack per
//! moment. Suppress filter bleed and leave air on both sides of the wrap.
use super::*;
use crate::gpui_app::drum::phrase_presets::{IMPACT, choose, level, voice};

const PREFERENCE: [&[u8]; 4] = [
    &[IMPACT, 20, 10, 7],
    &[19, 9, 20, 23],
    &[9, 4, 14, 17],
    &[18, 10, 12, 8],
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Style {
    #[default]
    Follow,
    Answer,
    Space,
}

impl Style {
    pub(super) fn name(self, en: bool) -> &'static str {
        let (zh, en_label) = match self {
            Self::Follow => crate::msg::shared::FOLLOW,
            Self::Answer => crate::msg::performance::OFFBEAT,
            Self::Space => crate::msg::performance::SPARSE,
        };
        if en { en_label } else { zh }
    }
}

pub(super) fn routes(drum: &DrumState) -> [Option<usize>; 4] {
    let mut bank = std::array::from_fn(|pad| voice(drum, pad));
    let all = bank;
    std::array::from_fn(|lane| {
        // Prefer a different voice on each instrument. A sparse rack can
        // still follow four instruments without activating a disabled pad.
        let pad = choose(&bank, PREFERENCE[lane]).or_else(|| choose(&all, PREFERENCE[lane]))?;
        bank[pad] = None;
        Some(pad)
    })
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    hits: [Option<(usize, u8)>; 16],
}
impl Plan {
    pub(super) fn count(&self) -> usize {
        self.hits.iter().flatten().count()
    }

    /// Small, fixed arrays allow caching the last visible proposal.
    /// No allocation in the live readout or UI paint path.
    pub(super) fn from_window(bar: Window4, mask: u8, style: Style) -> Self {
        let mut plan = Self::default();
        if bar.progress != 16 || !(300..=3000).contains(&bar.bpm10) {
            return plan;
        }
        // Stronger attacks win. Prefer a clean kick to its bass spill and
        // prefer the start of a beat when resolving similar attacks.
        let mut rank = [(0u16, 0usize, 0usize); 16];
        for (step, entry) in rank.iter_mut().enumerate() {
            for lane in 0..4 {
                let v = bar.lanes[lane][step];
                if (mask & (1 << lane)) == 0 || !(1..=127).contains(&v) {
                    continue;
                }
                let weight =
                    u16::from(v) * [12, 10, 10, 9][lane] + if step % 4 == 0 { 96 } else { 0 };
                if weight > entry.0 {
                    *entry = (weight, step, lane);
                }
            }
        }
        rank.sort_unstable_by_key(|&(priority, step, _)| (std::cmp::Reverse(priority), step));
        let gap = if style == Style::Space {
            4
        } else if bar.bpm10 > 1850 {
            3
        } else {
            2
        };
        for (priority, step, lane) in rank {
            if priority == 0 {
                break;
            }
            let at = if style == Style::Answer {
                (step + 2) % 16
            } else {
                step
            };
            if plan.hits.iter().enumerate().any(|(s, value)| {
                let d = s.abs_diff(at);
                value.is_some() && d.min(16 - d) < gap
            }) {
                continue;
            }
            let bias = if style == Style::Space { 53 } else { 67 };
            let amount = 23 + (u16::from(bar.lanes[lane][step]) * bias / 127) as u8;
            plan.hits[at] = Some((lane, amount));
        }
        plan
    }

    pub(super) fn build(&self, drum: &DrumState) -> Option<DrumPhrase> {
        let pads = routes(drum);
        let mut output: Option<DrumPhrase> = None;
        for (step, hit) in self.hits.iter().enumerate() {
            let Some((lane, v)) = *hit else { continue };
            let pad = pads[lane]?;
            let amount = level(drum, pad, v);
            output = Some(match output {
                None => DrumPhrase::single(pad, step, amount)?,
                Some(current) => current.with_step(pad, step, amount)?,
            });
        }
        output.filter(|p| drum.phrase_safe(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> Window4 {
        let mut bar = Window4 {
            bpm10: 1240,
            progress: 16,
            ..Default::default()
        };
        for (lane, step, v) in [(0, 0, 92), (1, 0, 94), (2, 15, 99), (1, 3, 76), (3, 9, 77)] {
            bar.lanes[lane][step] = v;
        }
        bar
    }

    #[test]
    fn stronger_drum_first_and_a_breath_even_across_the_loop_edge() {
        let drums = DrumState::default();
        let plan = Plan::from_window(window(), 15, Style::Follow);
        assert_eq!(plan.count(), 3);
        assert_eq!(plan.hits[0].unwrap().0, 0);
        assert!(plan.hits[15].is_none());
        assert_eq!(plan.hits[3].unwrap().0, 1);
        assert_eq!(plan.hits[9].unwrap().0, 3);
        let phrase = plan.build(&drums).unwrap();
        assert!(phrase.pattern()[0] > phrase.pattern()[3]);
        assert_eq!(drums.loop_mode(), DrumLoopMode::Empty);
        assert!(!drums.manual_active());
    }

    #[test]
    fn masked_vocal_can_answer_across_the_downbeat_and_empty_never_makes_a_preset() {
        let drums = DrumState::default();
        let plan = Plan::from_window(window(), 4, Style::Answer);
        assert_eq!(plan.hits[1].unwrap().0, 2);
        assert_eq!(plan.count(), 1);
        for invalid in [
            Window4 {
                progress: 15,
                ..window()
            },
            Window4 {
                bpm10: 0,
                ..window()
            },
            Window4::default(),
        ] {
            assert!(
                Plan::from_window(invalid, 15, Style::Follow)
                    .build(&drums)
                    .is_none()
            );
        }
        assert!(
            Plan::from_window(window(), 0, Style::Follow)
                .build(&drums)
                .is_none()
        );
    }

    #[test]
    fn dense_input_is_bounded_and_never_stacks_gains() {
        for style in [Style::Follow, Style::Answer, Style::Space] {
            for bpm10 in [300, 1200, 3000] {
                let full = Window4 {
                    lanes: [[127; 16]; 4],
                    progress: 16,
                    bpm10,
                };
                let plan = Plan::from_window(full, 15, style);
                let expected = if style == Style::Space {
                    4
                } else if bpm10 > 1850 {
                    5
                } else {
                    8
                };
                assert!((1..=expected).contains(&plan.count()));
                let points = plan
                    .hits
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| p.map(|_| i))
                    .collect::<Vec<_>>();
                for (i, a) in points.iter().enumerate() {
                    let b = points[(i + 1) % points.len()];
                    assert!((b + 16 - *a) % 16 >= if style == Style::Space { 4 } else { 2 });
                }
            }
        }
    }
}
