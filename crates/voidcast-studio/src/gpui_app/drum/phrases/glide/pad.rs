//! Operator-only glass surface. Everything is derived from the supplied
//! samples; idle rendering has no clock, random state or animation requests.
use super::*;
use crate::theme::to_gpui_hsla_alpha as alpha;
use gpui::{Bounds, BoxShadow, PathBuilder, Pixels, Point, linear_color_stop, linear_gradient};

type Sample = (f32, f32, f32);

struct Field {
    bounds: Bounds<Pixels>,
    left: Color,
    right: Color,
    bed: Color,
    daylight: bool,
    unit: f32,
}

impl Field {
    fn new(bounds: Bounds<Pixels>, p: StudioPalette) -> Option<Self> {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if !w.is_finite() || !h.is_finite() || w < 20. || h < 20. {
            return None;
        }
        let daylight = p.background.r >= 0x40;
        let (left, right, bed) = if daylight {
            (0x046c60, 0x6842a9, 0xf9fbfd)
        } else {
            (0x5bf4d0, 0xc69cff, 0x0c121e)
        };
        Some(Self {
            bounds,
            left: Color::hex(left),
            right: Color::hex(right),
            bed: Color::hex(bed),
            daylight,
            unit: (h / 190.).clamp(0.8, 1.45),
        })
    }

    fn blend(&self, x: f32) -> Color {
        pad_tint(self.left, self.right, x)
    }

    // Screen-space fractions, except at the input boundary below.
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.bounds.left() + self.bounds.size.width * x,
            self.bounds.top() + self.bounds.size.height * y,
        )
    }

    fn background(&self, window: &mut Window) {
        let tint = if self.daylight { 0.13 } else { 0.15 };
        let edge = |x| linear_color_stop(to_gpui_rgb(pad_tint(self.bed, self.blend(x), tint)), x);
        window.paint_quad(gpui::fill(
            self.bounds,
            linear_gradient(90., edge(0.), edge(1.)),
        ));
        window.paint_quad(gpui::fill(
            self.bounds,
            linear_gradient(
                180.,
                linear_color_stop(alpha(self.bed, 0.05), 0.),
                linear_color_stop(alpha(self.bed, 0.92), 1.),
            ),
        ));

        let h = f32::from(self.bounds.size.height);
        let small = h < 160.;
        for right in [false, true] {
            let side = if right { 1. } else { 0. };
            let color = self.blend(side);
            let reach = h.min(f32::from(self.bounds.size.width) * 0.5);
            glow(
                window,
                self.at(side, 0.23),
                0.28 * reach,
                0.64 * reach,
                alpha(color, if self.daylight { 0.31 } else { 0.39 }),
            );
            self.filaments(window, right, color, if small { 3 } else { 6 });

            // The two banks grow brighter toward the high-pressure end.
            let x = if right {
                self.bounds.right() - px(10.)
            } else {
                self.bounds.left() + px(10.)
            };
            for n in 1..10 {
                let t = n as f32 * 0.1;
                let radius = if n == 5 { 1.45 } else { 0.95 };
                dot(
                    window,
                    point(x, self.at(side, t).y),
                    radius * self.unit,
                    alpha(color, 0.96 - 0.62 * t),
                );
            }
        }

        // Fixed low-discrepancy points: no sparkling or jumping on repaint.
        for i in 1..=if small { 22 } else { 62 } {
            let n = i as f32;
            let x = 0.045 + 0.91 * (n * 0.618034 + 0.5).fract();
            let y = 0.07 + 0.86 * (n * 0.414214 + n * n * 0.102365).fract();
            let weight = 0.2 + 0.8 * (n * 0.186055).fract();
            dot(
                window,
                self.at(x, y),
                self.unit * (0.38 + weight * 0.56),
                alpha(self.blend(x), 0.22 + weight * 0.42),
            );
        }
    }

    // Two mirrored fans meet at the centre of the mix. Batch the fine lines
    // as subpaths, so the entire field uses four path submissions.
    fn filaments(&self, window: &mut Window, right: bool, color: Color, count: usize) {
        let pos = |x: f32, y| self.at(if right { 1. - x } else { x }, y);
        let strand = |path: &mut PathBuilder, t: f32| {
            let start = 0.63 - 0.20 * t;
            let crest = 0.225 + 0.36 * t;
            let trough = 0.75 - 0.078 * t;
            let end = 0.52 + 0.29 * t;
            path.move_to(pos(0., start));
            path.cubic_bezier_to(pos(0.306, crest), pos(0.11, start), pos(0.153, crest));
            path.cubic_bezier_to(pos(0.724, trough), pos(0.474, crest), pos(0.552, trough));
            path.cubic_bezier_to(pos(1., end), pos(0.853, trough), pos(0.918, end));
        };
        let mut threads = PathBuilder::stroke(px(1.));
        for i in 1..=count {
            strand(&mut threads, i as f32 / count as f32);
        }
        if let Ok(path) = threads.build() {
            window.paint_path(path, alpha(color, 0.13));
        }
        let mut rim = PathBuilder::stroke(px(1.4));
        strand(&mut rim, 0.);
        if let Ok(path) = rim.build() {
            window.paint_path(path, alpha(color, 0.36));
        }
    }

    fn trace(&self, window: &mut Window, samples: &[Sample]) {
        let mut previous: Option<Sample> = None;
        for &(x, y, a) in &samples[samples.len().saturating_sub(32)..] {
            let Some((x, y, a)) = normalized(x, y, a) else {
                previous = None;
                continue;
            };
            let (u, v, last) = previous.replace((x, y, a)).unwrap_or((x, y, a));
            let dx = f32::from(self.bounds.size.width) * (x - u);
            let dy = f32::from(self.bounds.size.height) * (y - v);
            // Interpolate short sweeps but do not mint an unbounded number
            // of marks if the pointer crosses the whole surface in a frame.
            let steps = ((dx * dx + dy * dy).sqrt() / (3. * self.unit))
                .ceil()
                .clamp(1., 5.) as u32;
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                let strength = last + (a - last) * t;
                let x = u + (x - u) * t;
                let y = v + (y - v) * t;
                let r = self.unit * (0.88 + 2.65 * strength * strength);
                dot(
                    window,
                    self.at(x, 1. - y),
                    r,
                    alpha(self.blend(x), 0.88 * strength),
                );
            }
        }
    }

    fn cursor(&self, window: &mut Window, (x, y): (f32, f32), live: bool) {
        let Some((x, y, _)) = normalized(x, y, 1.) else {
            return;
        };
        let center = self.at(x, 1. - y);
        let unit = self.unit * if live { 1.14 } else { 1. };
        let color = self.blend(x);
        let white = Color::hex(0xffffff);
        let halo = if self.daylight { 0.50 } else { 0.86 };
        glow(window, center, 13. * unit, 25. * unit, alpha(color, halo));
        let radius = (14. + 6. * y) * unit;
        window.paint_quad(
            gpui::fill(circle(center, radius), alpha(color, 0.10))
                .corner_radii(px(radius))
                .border_widths(px(1.5))
                .border_color(alpha(color, 0.87)),
        );
        dot(window, center, 9.6 * unit, alpha(self.bed, 0.9));
        dot(window, center, 8.4 * unit, alpha(color, 1.));
        dot(window, center, 5.8 * unit, alpha(white, 1.));
    }
}

fn normalized(x: f32, y: f32, a: f32) -> Option<Sample> {
    (x.is_finite() && y.is_finite() && a.is_finite() && a > 0.)
        .then(|| (x.clamp(0., 1.), y.clamp(0., 1.), a.min(1.)))
}

fn circle(center: Point<Pixels>, r: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(center.x - px(r), center.y - px(r)),
        size(px(2. * r), px(2. * r)),
    )
}

fn dot(window: &mut Window, center: Point<Pixels>, r: f32, color: gpui::Hsla) {
    window.paint_quad(gpui::fill(circle(center, r), color).corner_radii(px(r)));
}

fn glow(window: &mut Window, center: Point<Pixels>, r: f32, blur: f32, color: gpui::Hsla) {
    window.paint_shadows(
        circle(center, r),
        px(r).into(),
        &[BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(0.),
        }],
    );
}

pub(super) fn pad(
    p: StudioPalette,
    trail: Vec<(f32, f32, f32)>,
    cursor: Option<(f32, f32)>,
    live: bool,
) -> Div {
    div().size_full().overflow_hidden().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let Some(field) = Field::new(bounds, p) else {
                    return;
                };
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    field.background(window);
                    field.trace(window, &trail);
                    if let Some(cursor) = cursor {
                        field.cursor(window, cursor, live);
                    }
                });
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{StudioTheme, ThemeMode};

    #[test]
    fn invalid_samples_break_the_trail_but_edge_positions_are_exact() {
        assert_eq!(normalized(f32::NAN, 0., 1.), None);
        assert_eq!(normalized(0., f32::INFINITY, 1.), None);
        assert_eq!(normalized(0., 0., 0.), None);
        assert_eq!(normalized(-0.2, 1.2, 2.), Some((0., 1., 1.)));
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            let p = StudioTheme::new(mode).palette;
            for (w, h) in [(510., 100.), (560., 161.), (900.5, 360.25)] {
                let origin = point(px(10.5), px(20.));
                let bounds = Bounds::new(origin, size(px(w), px(h)));
                let field = Field::new(bounds, p).unwrap();
                assert_eq!(field.at(0., 0.), origin);
                assert_eq!(field.at(1., 1.), point(bounds.right(), bounds.bottom()));
                assert_eq!(field.blend(0.), field.left);
                assert_eq!(field.blend(1.), field.right);
                assert_ne!(field.left, field.right);
            }
        }
    }
}
