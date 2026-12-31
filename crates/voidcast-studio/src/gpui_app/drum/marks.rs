//! Distinguishable at a glance; no animation clock, assets, texture reads or
//! path tessellation. Paint only in the expanded pad deck. Morph with the
//! real strike level so retrigger, pressure, release and auto stay in sync.
use super::*;
use crate::theme::to_gpui_hsla_alpha;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Pulse,
    Tear,
    Pixel,
    Outline,
    Swirl,
    Prism,
    Colour,
    Ink,
}

impl Mark {
    fn for_pad(index: usize, effect: Option<u8>) -> Self {
        use Mark::*;
        match effect {
            Some(2 | 3 | 4 | 20 | 21) => Pulse,
            Some(7 | 16 | 24) => Tear,
            Some(12 | 13 | 18 | 27) => Pixel,
            Some(10 | 15) => Outline,
            Some(8 | 19 | 23) => Swirl,
            Some(5 | 6 | 11) => Prism,
            Some(0 | 1 | 9 | 14 | 22 | 26) => Colour,
            Some(17 | 25) => Ink,
            _ => [Pulse, Tear, Pixel, Outline, Swirl, Prism, Colour, Ink][index % 8],
        }
    }
}

pub(super) fn glyph(
    index: usize,
    bound: Option<u8>,
    ink: Color,
    energy: f32,
    extent: f32,
) -> impl IntoElement {
    let mark = Mark::for_pad(index, bound);
    let amount = energy.clamp(0., 1.);
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let unit = f32::from(bounds.size.width.min(bounds.size.height)) / 60.;
            let scale = unit * (0.88 + 0.12 * amount);
            let mut draw =
                |x: f32, y: f32, w: f32, h: f32, radius: f32, alpha: f32, stroke: f32| {
                    let area = gpui::Bounds::new(
                        point(
                            center.x + px((x - w / 2.) * scale),
                            center.y + px((y - h / 2.) * scale),
                        ),
                        size(px(w * scale), px(h * scale)),
                    );
                    let color = to_gpui_hsla_alpha(ink, (alpha + amount * 0.14).min(1.));
                    let shape = if stroke > 0. {
                        gpui::outline(area, color, gpui::BorderStyle::Solid)
                            .border_widths(px((stroke * unit).max(1.)))
                    } else {
                        gpui::fill(area, color)
                    };
                    window.paint_quad(shape.corner_radii(px(radius.min(w.min(h) / 2.) * scale)));
                };
            match mark {
                Mark::Pulse => {
                    for (diameter, ink, stroke) in
                        [(52., 0.32, 1.5), (35., 0.73, 2.7), (16., 1., 0.)]
                    {
                        draw(0., 0., diameter, diameter, 26., ink, stroke);
                    }
                }
                Mark::Tear => {
                    for (i, offset) in [-3., 5., -7., 2., -1.].into_iter().enumerate() {
                        let y = (i as f32 - 2.) * 8.;
                        draw(
                            offset * (1. + amount * 0.6),
                            y,
                            if i == 2 { 34. } else { 30. },
                            5.,
                            1.6,
                            [0.4, 0.76, 1., 0.84, 0.5][i],
                            0.,
                        );
                    }
                }
                Mark::Pixel => {
                    for (i, alpha) in [0.44, 0.73, 0.32, 0.85, 1., 0.56, 0.36, 0.64, 0.94]
                        .into_iter()
                        .enumerate()
                    {
                        let step = 14. + amount * 3.;
                        draw(
                            ((i % 3) as f32 - 1.) * step,
                            ((i / 3) as f32 - 1.) * step,
                            11.,
                            11.,
                            2.,
                            alpha,
                            0.,
                        );
                    }
                }
                Mark::Outline => {
                    for (d, x, y, a) in [
                        (42., -2., -2., 0.42),
                        (33., 2., 2., 0.9),
                        (16., -1., -1., 0.82),
                    ] {
                        draw(x, y, d, d, 4., a, 2.);
                    }
                }
                Mark::Swirl => {
                    for i in 0..11 {
                        let t = i as f32 / 10.;
                        let r = 3. + 19. * t;
                        let d = 9. - 4. * t;
                        let (y, x) = (t * 7.3 + amount * 1.45).sin_cos();
                        draw(x * r, y * r, d, d, 5., 1. - t * 0.6, 0.);
                    }
                }
                Mark::Prism => {
                    let r = 9. + amount * 3.;
                    for (x, y, a) in [(0., -1., 1.), (-0.95, 0.65, 0.66), (0.95, 0.65, 0.84)] {
                        draw(x * r, y * r, 30., 30., 15., a, 2.);
                    }
                }
                Mark::Colour => {
                    for (i, h) in [14., 26., 42., 36., 24., 12.].into_iter().enumerate() {
                        let x = (i as f32 - 2.5) * 7.;
                        draw(
                            x,
                            0.,
                            4.5,
                            h + amount * (i % 2) as f32 * 8.,
                            2.25,
                            0.35 + 0.125 * i as f32,
                            0.,
                        );
                    }
                }
                Mark::Ink => {
                    for (x, y, d, a) in [
                        (-4., 5., 29., 0.92),
                        (10., -9., 15., 0.76),
                        (-13., -15., 7., 0.59),
                        (16., 11., 5., 0.45),
                    ] {
                        draw(x, y, d, d, d / 2., a, 0.);
                    }
                }
            }
        },
    )
    .size(px(extent))
    .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_effect_keeps_its_mark_when_moved_between_keys() {
        for id in 0..crate::fx::COUNT as u8 {
            assert_eq!(Mark::for_pad(0, Some(id)), Mark::for_pad(7, Some(id)));
        }
        for i in 0..8 {
            for j in 0..i {
                assert_ne!(Mark::for_pad(i, None), Mark::for_pad(j, None));
            }
        }
    }
}
