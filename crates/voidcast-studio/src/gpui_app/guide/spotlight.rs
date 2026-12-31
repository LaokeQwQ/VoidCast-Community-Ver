//! Layout-space spotlight. Each control pins its actual, clipped logical bounds
//! during prepaint. Only a pin from this frame is eligible, even just after a
//! deck change, resize, DPI switch or scroll. Never synthesize input events.
use super::*;
use gpui::{AvailableSpace, Bounds, Pixels};
use std::{cell::Cell, rc::Rc};

type Rect = Bounds<Pixels>;

#[derive(Default)]
pub(super) struct Pins {
    pub target: Rc<Cell<Option<Rect>>>,
    pub horizontal: Cell<bool>,
    pub monitors: Rc<Cell<Option<Rect>>>,
    pub ribbon: Rc<Cell<Option<Rect>>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn right(self) -> f32 {
        self.x + self.w
    }
    fn bottom(self) -> f32 {
        self.y + self.h
    }
    fn mid_x(self) -> f32 {
        self.x + self.w * 0.5
    }
    fn mid_y(self) -> f32 {
        self.y + self.h * 0.5
    }
    fn overlap(self, other: Area) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let w = self.right().min(other.right()) - x;
        let h = self.bottom().min(other.bottom()) - y;
        (w > 0. && h > 0.).then_some(Self { x, y, w, h })
    }
    fn layout(self) -> Div {
        div()
            .absolute()
            .left(px(self.x))
            .top(px(self.y))
            .w(px(self.w))
            .h(px(self.h))
    }
}

fn area(rect: Rect, origin: Rect) -> Area {
    Area {
        x: (rect.left() - origin.left()).into(),
        y: (rect.top() - origin.top()).into(),
        w: rect.size.width.into(),
        h: rect.size.height.into(),
    }
}

pub(super) fn pin(anchor: Rc<Cell<Option<Rect>>>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            let rect = bounds.intersect(&window.content_mask().bounds);
            if rect.size.width >= px(10.) && rect.size.height >= px(9.) {
                anchor.set(Some(rect));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

#[derive(Clone, Copy, Debug)]
struct Placement {
    card: Area,
    arrow: Option<[(f32, f32); 2]>,
}

// Pick the roomier side first. The card follows the pad but never sits on
// top of its target, and the arrow goes from the card towards the control.
fn placement(space: Area, focus: Option<Area>, width: f32, height: f32) -> Placement {
    let left = space.x + 12.;
    let top = space.y + 12.;
    // The actual English callout is 396 px wide. At 960×600 the old
    // fixed box could hide the very centre pad it asked the user to press.
    // Trade a little text width for a clear hit area only when above and
    // below cannot fit. Keep the footer controls and the ribbon accessible.
    let width = width.min((space.w - 24.).max(300.));
    let width = if let Some(t) = focus {
        let vertical = (t.y - top).max(space.bottom() - 12. - t.bottom());
        let side = (t.x - left).max(space.right() - 12. - t.right()) - 20.;
        if vertical < height + 20. && side >= 300. {
            width.min(side.floor())
        } else {
            width
        }
    } else {
        width
    };
    let right = (space.right() - width - 12.).max(left);
    let bottom = (space.bottom() - height - 12.).max(top);
    let mut card = Area {
        x: right,
        y: bottom,
        w: width,
        h: height,
    };
    let Some(t) = focus else {
        return Placement { card, arrow: None };
    };
    // Prefer a full-length arrow. On a compact window there may still be
    // room for a card beside a centred control with a shorter arrow.
    let space_x = (right - t.right()).max(t.x - left - width);
    let space_y = (bottom - t.bottom()).max(t.y - top - height);
    let gap = if space_x.max(space_y) >= 49. {
        49.
    } else {
        20.
    };
    let east = t.right() + gap;
    let west = t.x - gap - width;
    let north = t.y - gap - height;
    let south = t.bottom() + gap;
    let side = east <= right || west >= left;
    let arrow = if side && t.mid_y() >= top - 20. {
        let after = east <= right && (west < left || t.mid_x() <= space.mid_x());
        card.x = if after { east } else { west };
        card.y = (t.mid_y() - height * 0.47).clamp(top, bottom);
        let y = t.mid_y().clamp(card.y + 22., card.bottom() - 22.);
        let a = if after {
            card.x - 4.
        } else {
            card.right() + 4.
        };
        let b = if after { t.right() + 9. } else { t.x - 9. };
        [(a, y), (b, t.mid_y())]
    } else if south <= bottom || north >= top {
        let below = south <= bottom && (north < top || t.mid_y() <= space.mid_y());
        card.y = if below { south } else { north };
        card.x = (t.mid_x() - width * 0.48).clamp(left, right);
        let x = t.mid_x().clamp(card.x + 22., card.right() - 22.);
        let a = if below {
            card.y - 4.
        } else {
            card.bottom() + 4.
        };
        let b = if below { t.bottom() + 9. } else { t.y - 9. };
        [(x, a), (t.mid_x(), b)]
    } else {
        card.x = if t.mid_x() > space.mid_x() {
            left
        } else {
            right
        };
        card.y = if t.mid_y() > space.mid_y() {
            top
        } else {
            bottom
        };
        return Placement { card, arrow: None };
    };
    Placement {
        card,
        arrow: Some(arrow),
    }
}

fn tiles(space: Area, hole: Area) -> [Area; 4] {
    [
        Area {
            h: hole.y - space.y,
            ..space
        },
        Area {
            y: hole.bottom(),
            h: space.bottom() - hole.bottom(),
            ..space
        },
        Area {
            x: space.x,
            y: hole.y,
            w: hole.x - space.x,
            h: hole.h,
        },
        Area {
            x: hole.right(),
            y: hole.y,
            w: space.right() - hole.right(),
            h: hole.h,
        },
    ]
}

fn arrow_line(pts: [(f32, f32); 2]) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let [(x0, y0), (x1, y1)] = pts;
            let length = (x0 - x1).hypot(y0 - y1).max(1.);
            let (dx, dy) = ((x1 - x0) / length, (y1 - y0) / length);
            let at = |x, y| point(bounds.left() + px(x), bounds.top() + px(y));
            let mut path = gpui::PathBuilder::stroke(px(2.6));
            path.move_to(at(x0, y0));
            path.line_to(at(x1, y1));
            path.move_to(at(x1 - 10. * dx + 6. * dy, y1 - 10. * dy - 6. * dx));
            path.line_to(at(x1, y1));
            path.line_to(at(x1 - 10. * dx - 6. * dy, y1 - 10. * dy + 6. * dx));
            if let Ok(path) = path.build() {
                window.paint_path(path, gpui::rgb(0x81ffda));
            }
        },
    )
    .absolute()
    .inset_0()
}

// The two equal monitor panels are side by side in Beginner layout when
// their combined width reaches 436px. Never paint over their title / TAKE
// buttons. These are captions in the local coach mask, not video overlays.
fn labels_for(screen: Area, horizontal: bool) -> Option<[Area; 2]> {
    let w = if horizontal {
        (screen.w - 2.) * 0.5
    } else {
        screen.w
    };
    let h = if horizontal {
        screen.h
    } else {
        (screen.h - 2.) * 0.5
    };
    if w < 167. || h < 110. {
        return None;
    }
    let first = Area {
        x: screen.x + 8.,
        y: screen.y + 32.,
        w: 106.,
        h: 23.,
    };
    Some([
        first,
        Area {
            x: first.x + if horizontal { w + 2. } else { 0. },
            y: first.y + if horizontal { 0. } else { h + 2. },
            ..first
        },
    ])
}

pub(super) fn mask(
    pins: &Pins,
    card: AnyElement,
    width: f32,
    height: f32,
    complete: bool,
    labels: Option<[&'static str; 2]>,
    guided: bool,
) -> AnyElement {
    let pin = pins.target.clone();
    let monitors = pins.monitors.clone();
    let horizontal = pins.horizontal.get();
    let ribbon = pins.ribbon.clone();
    gpui::canvas(
        move |bounds, window, cx| {
            let full = area(bounds, bounds);
            let ribbon = ribbon.take().map(|r| area(r, bounds));
            let origin = ribbon.map_or(0., Area::bottom);
            let stage = Area {
                y: origin,
                h: full.h - origin,
                ..full
            };
            // Keep this frame's visibility bit for the next call to prepare_guide.
            // That function clears it before the next prepaint.
            let target = pin.get().map(|r| area(r, bounds)).filter(|t| {
                t.w >= 10.
                    && t.h >= 9.
                    && t.right() > 0.
                    && t.bottom() > 0.
                    && t.x < full.w
                    && t.y < full.h
            });
            let monitors = monitors.take().map(|r| area(r, bounds));
            let mut place = placement(stage, target, width, height);
            let width = place.card.w;
            if let (Some(t), Some(screen)) = (target, monitors) {
                if place.card.overlap(screen).is_some() {
                    // Preserve a clear view of Program and Preview, even on a
                    // 600px-tall laptop. Point down to targets in the lower dock.
                    let y = (screen.y - height - 18.).max(stage.y + 12.);
                    let candidate = Area { y, ..place.card };
                    if candidate.bottom() < t.y - 32. && candidate.overlap(screen).is_none() {
                        let x = (t.mid_x() - width * 0.5).clamp(
                            stage.x + 12.,
                            (stage.right() - width - 12.).max(stage.x + 12.),
                        );
                        place.card = Area { x, ..candidate };
                        let tail = t.mid_x().clamp(x + 22., place.card.right() - 22.);
                        place.arrow =
                            Some([(tail, place.card.bottom() + 4.), (t.mid_x(), t.y - 8.)]);
                    } else if candidate.overlap(t).is_none()
                        && place.arrow.is_some()
                        && candidate.overlap(screen).is_none()
                    {
                        place.card = candidate;
                        if let Some(arrow) = place.arrow.as_mut() {
                            arrow[0].1 = arrow[0].1.clamp(y + 18., candidate.bottom() - 10.);
                        }
                    }
                }
            }
            let mut layer = div().relative().size_full().font(crate::theme::desk_font());
            if let Some(t) = target {
                let dim = if complete { 0.31 } else { 0.60 };
                let shade = to_gpui_hsla_alpha(Color::hex(0x030810), dim);
                // The ribbon including "End practice" stays usable. Only the
                // shaded deck is hit-tested; no accidental launch behind the card.
                let masks = if t.y >= stage.y {
                    tiles(stage, t)
                } else {
                    [stage, Area::default(), Area::default(), Area::default()]
                };
                for rect in masks {
                    if rect.w > 0. && rect.h > 0. {
                        if let Some(clear) = monitors.and_then(|s| s.overlap(rect)) {
                            // Read-only window onto both monitors. Occlude their
                            // controls too, except the explicit Take target.
                            layer = layer.child(clear.layout().occlude());
                            for part in tiles(rect, clear) {
                                if part.w > 0. && part.h > 0. {
                                    layer = layer.child(part.layout().occlude().bg(shade));
                                }
                            }
                        } else {
                            layer = layer.child(rect.layout().occlude().bg(shade));
                        }
                    }
                }
                if let Some(r) = ribbon {
                    if t.bottom() > r.y {
                        layer = layer.child(Area { h: r.y, ..full }.layout().bg(shade));
                    }
                }
                let halo = Area {
                    x: t.x - 3.,
                    y: t.y - 3.,
                    w: t.w + 6.,
                    h: t.h + 6.,
                };
                layer = layer.child(
                    halo.layout()
                        .border_2()
                        .rounded(px(7.))
                        .border_color(gpui::rgb(0x81ffda))
                        .shadow(vec![BoxShadow {
                            color: gpui::rgba(0x54ffe54a).into(),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(14.),
                            spread_radius: px(3.),
                        }]),
                );
                if let Some(arrow) = place.arrow {
                    layer = layer.child(arrow_line(arrow));
                }
            } else if guided {
                // A missing target (scroll, a loaded project without a layer)
                // must not make a click on another pad fall through by accident.
                layer = layer.child(
                    stage
                        .layout()
                        .occlude()
                        .bg(to_gpui_hsla_alpha(Color::hex(0x030810), 0.32)),
                );
            }
            if let (Some(labels), Some(areas)) =
                (labels, monitors.and_then(|s| labels_for(s, horizontal)))
            {
                for (i, rect) in areas.into_iter().enumerate() {
                    if place.card.overlap(rect).is_some()
                        || target.is_some_and(|t| t.overlap(rect).is_some())
                    {
                        continue;
                    }
                    let ink = if i == 0 { 0x8cf2e6 } else { 0xffce84 };
                    layer = layer.child(
                        rect.layout()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(gpui::rgba(0x07111dea))
                            .text_color(gpui::rgb(ink))
                            .text_size(crate::theme::ui_px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(labels[i]),
                    );
                }
            }
            let mut layer = layer
                .child(place.card.layout().child(card))
                .into_any_element();
            let space = bounds.size.map(AvailableSpace::Definite);
            layer.prepaint_as_root(bounds.origin, space, window, cx);
            layer
        },
        |_, mut layer, window, cx| layer.paint(window, cx),
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_islands_do_not_shade_or_reenable_take() {
        let screen = Area {
            x: 0.,
            y: 442.,
            w: 440.,
            h: 158.,
        };
        let target = Area {
            x: 395.,
            y: 448.,
            w: 40.,
            h: 21.,
        };
        let field = Area {
            x: 0.,
            y: 124.,
            w: 960.,
            h: 476.,
        };
        let mut exposed = 0.;
        for tile in tiles(field, target) {
            if let Some(clear) = tile.overlap(screen) {
                exposed += clear.w * clear.h;
                assert!(clear.overlap(target).is_none());
                for piece in tiles(tile, clear) {
                    assert!(piece.overlap(screen).is_none());
                }
            }
        }
        assert_eq!(exposed + target.w * target.h, screen.w * screen.h);
    }

    #[test]
    fn real_bilingual_callouts_clear_the_centre_pad_on_a_small_laptop() {
        let stage = Area {
            x: 0.,
            y: 130.,
            w: 960.,
            h: 470.,
        };
        for width in [372., 396.] {
            for x in [368., 388.5, 410.] {
                let pad = Area {
                    x,
                    y: 319.,
                    w: 183.,
                    h: 92.,
                };
                let p = placement(stage, Some(pad), width, 202.);
                assert!(p.arrow.is_some());
                assert!(p.card.w >= 300. && p.card.w <= width);
                assert!(p.card.overlap(pad).is_none());
                assert!(p.card.y >= stage.y && p.card.bottom() <= stage.bottom());
            }
        }
    }

    #[test]
    fn holes_are_exact_and_callouts_do_not_cover_controls() {
        for (w, h) in [
            (960., 600.),
            (1280., 720.),
            (1600., 960.),
            (1920., 1080.),
            (2560., 1440.),
        ] {
            let stage = Area {
                x: 0.,
                y: 130.,
                w,
                h: h - 130.,
            };
            for col in 0..=10 {
                for row in 0..=6 {
                    for (tw, th) in [(35., 18.), (115., 92.), (183., 17.)] {
                        let pad = Area {
                            x: (w - tw) * col as f32 / 10.,
                            y: 130. + (h - 130. - th) * row as f32 / 6.,
                            w: tw,
                            h: th,
                        };
                        let guided = placement(stage, Some(pad), 344., 156.);
                        let card = guided.card;
                        assert!(
                            card.x >= 0.
                                && card.y >= stage.y
                                && card.right() <= w
                                && card.bottom() <= h
                        );
                        assert!(
                            pad.right() < card.x
                                || pad.x > card.right()
                                || pad.bottom() < card.y
                                || pad.y > card.bottom()
                        );
                        assert!(guided.arrow.is_some());
                        let masked: f32 = tiles(stage, pad).iter().map(|t| t.w * t.h).sum();
                        assert!((masked + tw * th - stage.w * stage.h).abs() < 1.);
                    }
                }
            }
        }
    }

    #[test]
    fn captions_stay_inside_the_correct_view_under_its_controls() {
        for (w, h) in [(260., 380.), (436., 150.), (456., 155.), (768., 440.)] {
            let screen = Area {
                x: 9.,
                y: 430.,
                w,
                h,
            };
            let [program, preview] = labels_for(screen, w >= 436.).unwrap();
            assert!(program.y >= screen.y + 30.);
            assert!(program.overlap(preview).is_none());
            assert!(program.x >= screen.x && preview.right() < screen.right());
            assert!(preview.bottom() < screen.bottom());
            if w >= 436. {
                assert!(program.right() < screen.mid_x() && preview.x > screen.mid_x());
            } else {
                assert!(program.bottom() < screen.mid_y() && preview.y > screen.mid_y() + 30.);
            }
        }
        assert!(labels_for(
            Area {
                x: 0.,
                y: 0.,
                w: 350.,
                h: 140.
            },
            false
        )
        .is_none());
    }

    #[test]
    fn eight_lesson_targets_remain_clear_at_laptop_size() {
        // Includes the practice bar above the deck and TAKE in the monitor header.
        let space = Area {
            x: 0.,
            y: 130.,
            w: 960.,
            h: 470.,
        };
        for (x, y, w, h) in [
            (336., 354., 70., 49.),
            (267., 399., 70., 22.),
            (410., 448., 40., 23.),
            (708., 505., 60., 39.),
            (267., 286., 70., 50.),
            (13., 311., 152., 20.),
            (612., 94., 104., 31.),
            (265., 127., 73., 26.),
        ] {
            let target = Area { x, y, w, h };
            for width in [372., 396.] {
                let p = placement(space, Some(target), width, 202.);
                assert!(p.card.overlap(target).is_none());
                assert!(p.arrow.is_some());
                assert!(
                    p.card.x >= 0.
                        && p.card.y >= space.y
                        && p.card.right() <= 960.
                        && p.card.bottom() <= 600.
                );
            }
        }
    }
}
