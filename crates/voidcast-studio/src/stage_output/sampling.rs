//! Stage and transparent portraits share GPUI's sprite atlas with unrelated
//! images. When enlarged, bilinear filtering can read a neighbouring tile
//! along a picture's outermost scanlines. Clamp just those samples to the
//! first/last source texel, without a CPU copy, overscan or a shifted centre.
use super::{StageOutputChannel, WindowFit};
use gpui::{
    canvas, point, prelude::*, px, size, Bounds, ContentMask, ObjectFit, Pixels, RenderImage,
};
use smallvec::SmallVec;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
struct Span {
    // Device pixels. Draw the *same* image through disjoint scissor rects.
    first: i32,
    length: i32,
    draw: i32,
    extent: i32,
}

fn spans(first: i32, length: i32, source: i32) -> SmallVec<[Span; 5]> {
    let mut parts = SmallVec::new();
    if length <= 0 || source <= 0 {
        return parts;
    }
    // The first safe sample is at (i + .5) * source / length >= .5.
    let rim = ((i64::from(length) + i64::from(source) - 1) / (2 * i64::from(source))) as i32;
    // This view only receives Program frames (>=768x432) and Domo (>=64x64).
    // Bound the number of draws even for a degenerate client size.
    if rim > 10 || length <= rim * 2 {
        // Beyond a 16K wall, enlarge by a guard band rather than dropping
        // the picture. Clip to the original letterboxed destination.
        let extra = if source > 1 {
            (length - source + 2 * (source - 1) - 1) / (2 * (source - 1))
        } else {
            0
        };
        parts.push(Span {
            first,
            length,
            draw: first - extra,
            extent: length + 2 * extra,
        });
        return parts;
    }
    parts.push(Span {
        first: first + rim,
        length: length - 2 * rim,
        draw: first,
        extent: length,
    });
    for k in 0..rim {
        let left = first + k;
        let right = first + length - 1 - k;
        parts.push(Span {
            first: left,
            length: 1,
            draw: left,
            extent: source,
        });
        parts.push(Span {
            first: right,
            length: 1,
            draw: right + 1 - source,
            extent: source,
        });
    }
    parts
}

fn physical_rect(x: Span, y: Span, scale: f32) -> (Bounds<Pixels>, ContentMask<Pixels>) {
    let dip = |v: i32| px(v as f32 / scale);
    let mask = ContentMask {
        bounds: Bounds::new(
            point(dip(x.first), dip(y.first)),
            size(dip(x.length), dip(y.length)),
        ),
    };
    // paint_image floors the origin and ceils the size on both D3D and
    // Metal. Stay inside the rounding cell on fractional-DPI screens.
    let start = |v: i32| px((v as f32 + 0.125) / scale);
    let len = |v: i32| px((v as f32 - 0.125) / scale);
    let sprite = Bounds::new(
        point(start(x.draw), start(y.draw)),
        size(len(x.extent), len(y.extent)),
    );
    (sprite, mask)
}

// Fit in device pixels, not logical points. Pixel mode remains 1:1 on a
// scaled or newly attached monitor. Negative origins implement centered crops.
fn stage_rect(
    area: Bounds<Pixels>,
    scale: f32,
    [sw, sh]: [i32; 2],
    fit: WindowFit,
) -> Option<[i32; 4]> {
    if sw <= 0 || sh <= 0 || !scale.is_finite() || scale <= 0. {
        return None;
    }
    let device = |v: Pixels| (f32::from(v) * scale).round() as i32;
    let w = device(area.size.width);
    let h = device(area.size.height);
    if w <= 0 || h <= 0 {
        return None;
    }
    let sx = f64::from(w) / f64::from(sw);
    let sy = f64::from(h) / f64::from(sh);
    let ratio = match fit {
        WindowFit::Contain => sx.min(sy),
        WindowFit::Cover => sx.max(sy),
        WindowFit::Pixel => 1.,
    };
    let extent = |n| (f64::from(n) * ratio).round().max(1.) as i32;
    let width = extent(sw);
    let height = extent(sh);
    Some([
        device(area.left()) + (w - width).div_euclid(2),
        device(area.top()) + (h - height).div_euclid(2),
        width,
        height,
    ])
}

pub(crate) fn contained_image(frame: Arc<RenderImage>) -> impl IntoElement {
    image(frame, None)
}

pub(super) fn stage_image(
    frame: Arc<RenderImage>,
    fit: Option<WindowFit>,
    channel: StageOutputChannel,
    session: u64,
) -> impl IntoElement {
    image(frame, Some((fit, channel, session)))
}

fn image(
    frame: Arc<RenderImage>,
    stage: Option<(Option<WindowFit>, StageOutputChannel, u64)>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            if area.size.width <= px(0.) || area.size.height <= px(0.) {
                return;
            }
            let scale = window.scale_factor();
            let source = frame.size(0);
            let sw = u32::from(source.width) as i32;
            let sh = u32::from(source.height) as i32;
            let [left, top, width, height] = if let Some((Some(fit), _, _)) = &stage {
                let Some(rect) = stage_rect(area, scale, [sw, sh], *fit) else {
                    return;
                };
                rect
            } else {
                // Keep projection, portraits and non-Stage callers unchanged.
                let rect = ObjectFit::Contain.get_bounds(area, source);
                let device = |v: Pixels| (f32::from(v) * scale).round() as i32;
                [
                    device(rect.left()),
                    device(rect.top()),
                    device(rect.size.width),
                    device(rect.size.height),
                ]
            };
            let cols = spans(left, width, sw);
            let rows = spans(top, height, sh);
            for &y in &rows {
                for &x in &cols {
                    let (sprite, mask) = physical_rect(x, y, scale);
                    let result = window.with_content_mask(Some(mask), |window| {
                        window.paint_image(sprite, Default::default(), frame.clone(), 0, false)
                    });
                    if let (Err(error), Some((_, channel, session))) = (result, &stage) {
                        channel.paint_result(*session, Some(error.to_string()));
                        return;
                    }
                }
            }
            if let Some((_, channel, session)) = &stage {
                channel.paint_result(*session, None);
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fit_uses_centered_device_pixels_after_drag_or_dpi_change() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let rect = |dpi, fit| stage_rect(area, dpi, [1920, 1080], fit);
        assert_eq!(rect(1., WindowFit::Contain), Some([0, 75, 800, 450]));
        assert_eq!(rect(1.5, WindowFit::Contain), Some([0, 112, 1200, 675]));
        assert_eq!(rect(1.5, WindowFit::Cover), Some([-200, 0, 1600, 900]));
        assert_eq!(rect(1., WindowFit::Pixel), Some([-560, -240, 1920, 1080]));
        assert_eq!(rect(1.5, WindowFit::Pixel), Some([-360, -90, 1920, 1080]));
        assert_eq!(rect(3., WindowFit::Pixel), Some([240, 360, 1920, 1080]));
        assert_eq!(rect(0., WindowFit::Cover), None);
        assert_eq!(rect(f32::NAN, WindowFit::Contain), None);
    }

    #[test]
    fn rotated_and_ribbon_frames_remain_visible_in_narrow_windows() {
        let area = Bounds::new(point(px(6.), px(4.)), size(px(96.), px(96.)));
        assert_eq!(
            stage_rect(area, 1., [64, 16384], WindowFit::Contain),
            Some([53, 4, 1, 96])
        );
        assert_eq!(
            stage_rect(area, 1.5, [1080, 1920], WindowFit::Cover),
            Some([9, -50, 144, 256])
        );
        assert_eq!(stage_rect(area, 1., [0, 720], WindowFit::Pixel), None);
    }

    #[test]
    fn native_and_smaller_are_one_draw_and_scaled_edges_are_exactly_clamped() {
        for (src, dest) in [
            (64, 70),
            (160, 150),
            (768, 1280),
            (432, 720),
            (768, 1920),
            (768, 3840),
            (768, 7680),
            (2160, 2160),
            (1920, 1375),
            (432, 2971),
            (64, 193),
        ] {
            let origin = 17;
            let parts = spans(origin, dest, src);
            assert_eq!(parts.len() == 1, dest <= src);
            let mut painted = vec![0; dest as usize];
            for p in parts {
                for x in p.first..p.first + p.length {
                    painted[(x - origin) as usize] += 1;
                    let actual =
                        (f64::from(x - p.draw) + 0.5) * f64::from(src) / f64::from(p.extent);
                    let nominal = (f64::from(x - origin) + 0.5) * f64::from(src) / f64::from(dest);
                    assert_eq!(actual, nominal.clamp(0.5, f64::from(src) - 0.5));
                }
            }
            assert!(painted.iter().all(|n| *n == 1));
        }
    }

    #[test]
    fn fractional_dpi_keeps_every_scissor_and_texel_in_place() {
        for dpi in [1., 1.25, 1.5, 1.75, 2., 2.4, 3.] {
            for p in spans(7, 1733, 432) {
                let (sprite, clip) = physical_rect(p, p, dpi);
                assert_eq!((f32::from(sprite.left()) * dpi).floor() as i32, p.draw);
                assert_eq!((f32::from(sprite.size.width) * dpi).ceil() as i32, p.extent);
                assert_eq!(
                    (f32::from(clip.bounds.left()) * dpi).round() as i32,
                    p.first
                );
                assert_eq!(
                    (f32::from(clip.bounds.size.width) * dpi).round() as i32,
                    p.length
                );
            }
        }
    }
}
