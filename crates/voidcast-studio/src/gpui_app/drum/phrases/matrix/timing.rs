//! Ink inside a velocity bar. All x coordinates are relative to the bar's
//! left edge; y is measured *up* from its bottom so held lines stay aligned
//! even across a change in pressure.
const TICKS: u32 = 24;
const MASK: u32 = (1 << TICKS) - 1;

/// Emit individual attacks, or uninterrupted spans of held ticks. Both
/// endpoints are inclusive. In a crowded cell keep the first two and last
/// marks rather than joining unrelated hits into a fictitious hold.
fn spans(mask: u32, sustain: bool, mut emit: impl FnMut(u32, u32)) {
    let bits = mask & MASK;
    let mut starts = if sustain { bits & !(bits << 1) } else { bits };
    for n in 0..3 {
        if starts == 0 {
            return;
        }
        let first = if n == 2 {
            31 - starts.leading_zeros()
        } else {
            starts.trailing_zeros()
        };
        let last = if sustain {
            first + (bits >> first).trailing_ones() - 1
        } else {
            first
        };
        emit(first, last);
        starts &= starts - 1;
    }
}

pub(super) struct Bar {
    pub(super) height: f32,
    width: f32,
    stem: f32,
    inset: f32,
}

impl Bar {
    pub(super) fn new(width: f32, row_height: f32, level: f32) -> Self {
        let legacy = 2. + level * (row_height - 10.).max(0.);
        let stem = if row_height >= 18. && width >= 10. {
            (row_height * 0.18).clamp(4., 7.)
        } else {
            0.
        };
        let inset = (stem * 0.32).max(1.25);
        // Keep the original height for normal hits. Very soft MIDI taps
        // need enough ink for a mark; still distinguish their velocities.
        let height = if stem > 0. {
            legacy.max(1.25 + stem + inset + 2. * level)
        } else {
            legacy
        };
        Self {
            height: height.min(row_height - 5.),
            width,
            stem,
            inset,
        }
    }

    pub(super) fn marks(
        &self,
        (attacks, held): (u32, u32),
        mut paint: impl FnMut(f32, f32, f32, f32),
    ) {
        if self.stem == 0. {
            return;
        }
        let edge = (self.stem * 0.38).max(1.5);
        let pen = (self.width * 0.08).clamp(2., 2.6);
        let pitch = (self.width - edge * 2. - pen) / (TICKS - 1) as f32;
        let x = |tick: u32| edge + tick as f32 * pitch;
        let center = self.inset + self.stem * 0.5;
        let thickness = (self.stem * 0.26).max(1.5);
        spans(held, true, |a, b| {
            paint(x(a), center + thickness * 0.5, x(b) - x(a) + pen, thickness);
        });
        spans(attacks, false, |a, _| {
            paint(x(a), self.inset + self.stem, pen, self.stem);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, StudioTheme, ThemeMode};

    #[test]
    fn a_gate_is_not_a_row_of_repeated_hits() {
        let mut marks = Vec::new();
        let bar = Bar::new(20., 22., 0.8);
        for step in 0..4 {
            bar.marks((u32::from(step == 0), MASK), |_, _, w, h| marks.push(w > h));
        }
        assert_eq!(marks, [true, false, true, true, true]);
        marks.clear();
        for _ in 0..4 {
            bar.marks((1, 0), |_, _, w, h| marks.push(w > h));
        }
        assert_eq!(marks, [false; 4]);
    }

    #[test]
    fn gaps_survive_and_dense_input_keeps_both_extremes_without_a_tick_scan() {
        let mut seen = Vec::new();
        spans(0b111_00_11_00_1 | (0xff << 24), true, |a, b| {
            seen.push((a, b))
        });
        assert_eq!(seen, [(0, 0), (3, 4), (7, 9)]);
        seen.clear();
        spans(u32::MAX, false, |a, b| seen.push((a, b)));
        assert_eq!(seen, [(0, 0), (1, 1), (23, 23)]);
        seen.clear();
        spans(0x555555, true, |a, b| seen.push((a, b)));
        assert_eq!(seen, [(0, 0), (2, 2), (22, 22)]);
    }

    #[test]
    fn early_and_late_hits_stay_inside_even_the_softest_velocity_bar() {
        for (width, h) in [(10., 18.), (18.25, 21.5), (39.5, 57.75)] {
            let mut previous = 0.;
            for velocity in 1..=127 {
                let bar = Bar::new(width, h, velocity as f32 / 127.);
                assert!(bar.height > previous && bar.height <= h - 5.);
                previous = bar.height;
                let mut last = 0.;
                for tick in 0..TICKS {
                    bar.marks((1 << tick, MASK), |x, y, w, height| {
                        assert!(x >= 1. && x + w <= width - 1.);
                        assert!(y - height >= 1. && y <= bar.height - 1.);
                        if height > w {
                            assert!(x > last);
                            last = x;
                        }
                    });
                }
                assert!(last > width * 0.5);
            }
        }
    }

    #[test]
    fn both_manual_and_automatic_marks_contrast_with_their_fill() {
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            for accent in Accent::ALL {
                let mut p = StudioTheme::new(mode).palette;
                p.accent = accent;
                for fill in [p.arena_red_text(), p.arena_teal_bright()] {
                    assert!(p.arena_well().contrast_ratio(fill) >= 4.5);
                }
            }
        }
    }
}
