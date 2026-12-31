//! Four read-only strips. The parent owns the channel controls and lays
//! them out on the same four equal row centres. No timer or playback here.
use super::*;
use gpui::{Bounds, Pixels};

/// Fixed channel identities, independent of the operator's accent colour.
pub(super) fn ink(p: StudioPalette, lane: usize) -> Color {
    let (night, day) = match lane {
        0 => return p.arena_amber_text(), // Drum
        1 => (0x78e1c6, 0x005747),        // Bass
        2 => (0xeaaad6, 0x842762),        // Vocal
        3 => (0x8bc7ff, 0x084878),        // Inst
        _ => return p.arena_muted(),
    };
    Color::hex(if p.background.r < 0x40 { night } else { day })
}

struct Grid {
    row: f32,
    inset: f32,
    beat: f32,
    gap: f32,
    step: f32,
}

impl Grid {
    fn new(w: f32, h: f32) -> Option<Self> {
        if !w.is_finite() || !h.is_finite() || w < 160. || h < 64. {
            return None;
        }
        let row = h * 0.25;
        let gap = (w * 0.011).clamp(4., 8.);
        let beat = (w - 3. * gap) * 0.25;
        let inset = (row * 0.07).clamp(2., 5.).min(beat * 0.06);
        let step = (beat - 2. * inset) * 0.25;
        Some(Self {
            row,
            inset,
            beat,
            gap,
            step,
        })
    }

    fn center(&self, step: usize) -> f32 {
        (step / 4) as f32 * (self.beat + self.gap)
            + self.inset
            + (step % 4) as f32 * self.step
            + self.step * 0.5
    }

    /// Only during the first bar. Once full the data rolls; a fixed line
    /// at the end would be mistaken for a stalled capture.
    fn frontier(&self, heard: usize, frozen: bool) -> Option<f32> {
        (!frozen && (1..16).contains(&heard))
            .then(|| (self.center(heard - 1) + self.center(heard)) * 0.5)
    }
}

fn wash(p: StudioPalette, color: Color, enabled: bool) -> Color {
    let bed = pad_tint(p.arena_well(), p.arena_control(), 0.54);
    pad_tint(bed, color, if enabled { 0.038 } else { 0. })
}

pub(super) fn ribbon(
    p: StudioPalette,
    lanes: [[u8; 16]; 4],
    progress: u8,
    mask: u8,
    frozen: bool,
    cursor: Option<usize>,
) -> gpui::Div {
    let heard = progress.min(16) as usize;
    div().size_full().child(
        gpui::canvas(
            |_, _, _| (),
            move |b: Bounds<Pixels>, _, window, _| {
                let Some(grid) = Grid::new(f32::from(b.size.width), f32::from(b.size.height))
                else {
                    return;
                };
                let mut draw = |x: f32, y: f32, w: f32, h: f32, r: f32, color: Color| {
                    let rect =
                        Bounds::new(point(b.left() + px(x), b.top() + px(y)), size(px(w), px(h)));
                    window.paint_quad(
                        gpui::fill(rect, to_gpui_rgb(color))
                            .corner_radii(px(r.min(w * 0.5).min(h * 0.5))),
                    );
                };
                let frontier = grid.frontier(heard, frozen);
                let width = grid.step * 0.76;
                let span = grid.row - grid.inset * 2.;
                for (lane, cells) in lanes.into_iter().enumerate() {
                    let enabled = mask & (1 << lane) != 0;
                    let tone = ink(p, lane);
                    let bed = wash(p, tone, enabled);
                    let rest = pad_tint(bed, p.arena_muted(), if enabled { 0.38 } else { 0.18 });
                    let waiting = pad_tint(bed, p.arena_muted(), if enabled { 0.28 } else { 0.14 });
                    let top = lane as f32 * grid.row + grid.inset;
                    let bottom = top + span - grid.inset;
                    for beat in 0..4 {
                        draw(
                            beat as f32 * (grid.beat + grid.gap),
                            top,
                            grid.beat,
                            span,
                            4.,
                            bed,
                        );
                    }
                    for (i, value) in cells.into_iter().enumerate() {
                        let center = grid.center(i);
                        if cursor == Some(i) {
                            draw(
                                center - grid.step * 0.48,
                                top,
                                grid.step * 0.96,
                                span,
                                3.,
                                pad_tint(bed, p.arena_text(), if enabled { 0.14 } else { 0.06 }),
                            );
                        }
                        // A future cell is a pin, silence is a dash. Never
                        // paint stale levels in the unfinished part of a bar.
                        if i >= heard {
                            draw(center - 1., bottom - 2., 2., 2., 1., waiting);
                        } else if value == 0 {
                            draw(center - width * 0.5, bottom - 2., width, 2., 1., rest);
                        } else {
                            let level = f32::from(value.min(127)) / 127.;
                            let h = 4. + (span - 2. * grid.inset - 4.) * level;
                            let amount = if enabled { 0.84 + level * 0.16 } else { 0.24 };
                            let bar = pad_tint(bed, tone, amount);
                            draw(center - width * 0.5, bottom - h, width, h, 3., bar);
                        }
                    }
                    if let Some(x) = frontier {
                        let cursor =
                            pad_tint(bed, p.arena_muted(), if enabled { 0.78 } else { 0.4 });
                        draw(x - 0.75, top, 1.5, span, 1., cursor);
                    }
                }
            },
        )
        .size_full(),
    )
}

/// A second, read-only timeline for the actual FX hits. Leave the source
/// intact even when an offbeat crossed the end of the four-beat loop.
pub(super) fn result(
    p: StudioPalette,
    color: Color,
    pattern: [u8; 16],
    cursor: Option<usize>,
) -> Div {
    div().size_full().child(
        gpui::canvas(
            |_, _, _| (),
            move |b: Bounds<Pixels>, _, w, _| {
                // Use identical beat gaps to the source ribbon.
                let Some(grid) = Grid::new(f32::from(b.size.width), 128.) else {
                    return;
                };
                let h = f32::from(b.size.height);
                let width = grid.step * 0.76;
                for (step, value) in pattern.into_iter().enumerate() {
                    let on = cursor == Some(step);
                    let height = if value > 0 {
                        4. + (h - 4.) * f32::from(value.min(127)) / 127.
                    } else if on {
                        6.
                    } else {
                        2.
                    };
                    let ink = if on {
                        p.arena_text()
                    } else if value > 0 {
                        color
                    } else {
                        pad_tint(
                            p.arena_well(),
                            p.arena_muted(),
                            if step % 4 == 0 { 0.48 } else { 0.23 },
                        )
                    };
                    let rect = Bounds::new(
                        point(
                            b.left() + px(grid.center(step) - width * 0.5),
                            b.top() + px(h - height),
                        ),
                        size(px(width), px(height)),
                    );
                    w.paint_quad(
                        gpui::fill(rect, to_gpui_rgb(ink))
                            .corner_radii(px((height * 0.5).min(2.5))),
                    );
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, StudioTheme, ThemeMode};

    #[test]
    fn four_equal_rows_and_padded_beats_even_at_fractional_density() {
        for (w, h) in [(386., 96.), (386., 112.), (551.75, 185.25), (1100., 680.)] {
            let grid = Grid::new(w, h).unwrap();
            assert_eq!(grid.row * 4., h);
            let half = grid.step * 0.38;
            for i in 0..16 {
                let start = (i / 4) as f32 * (grid.beat + grid.gap);
                assert!(grid.center(i) - half > start);
                assert!(grid.center(i) + half < start + grid.beat);
                if i != 0 {
                    let x = grid.frontier(i, false).unwrap();
                    assert!(grid.center(i - 1) + half < x - 0.75);
                    assert!(grid.center(i) - half > x + 0.75);
                    assert_eq!(grid.frontier(i, true), None);
                }
            }
            assert_eq!(grid.frontier(0, false), None);
            assert_eq!(grid.frontier(16, false), None);
        }
    }

    #[test]
    fn active_lane_colours_stay_distinct_and_legible_at_minimum_strength() {
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            for accent in Accent::ALL {
                let mut p = StudioTheme::new(mode).palette;
                p.accent = accent;
                for lane in 0..4 {
                    let mark = ink(p, lane);
                    let base = wash(p, mark, true);
                    assert!(pad_tint(base, mark, 0.84).contrast_ratio(base) >= 4.5);
                    assert!((0..lane).all(|other| ink(p, other) != mark));
                }
            }
        }
    }
}
