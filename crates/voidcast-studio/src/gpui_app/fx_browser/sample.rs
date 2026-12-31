//! FX swatches have no reference to a workspace, clock, device or live renderer.
//! One static comparison per effect. Hover never starts an animation or a trial.
use super::*;
use crate::fx::{sample_caption, sample_value};
use crate::gpu_preview::{bgra_bytes_to_render_image, bgra_frame_to_render_image};
use std::sync::OnceLock;
use voidcast_native::renderer::{render_storyboard, BlendModeGpu, StageCompositeParams};

// Budget both BGRA plates per FX. Keep the 20:9 composition when adding
// effects, without evicting and repainting atlas entries during a show.
const CACHE_BYTES: u32 = 5 * 1024 * 1024 / 2;
const MAX_SCALE: u32 = 8;
const ART_WIDTH: u32 = 20 * MAX_SCALE;
const fn sample_size(count: u32) -> [u32; 2] {
    let mut scale = MAX_SCALE;
    while scale > 1 && count * 2 * 4 * (20 * scale) * (9 * scale) > CACHE_BYTES {
        scale -= 1;
    }
    [20 * scale, 9 * scale]
}
const SIZE: [u32; 2] = sample_size(crate::fx::COUNT as u32);
const WAIT: Duration = Duration::from_secs(1);
pub(super) const FOOTER: f32 = 27.;
type Still = Option<Arc<RenderImage>>;

pub(super) fn thumb_height(width: f32) -> f32 {
    // Account for the tile border, then cap the tallest single-column cards.
    ((width - 2.) * SIZE[1] as f32 / SIZE[0] as f32)
        .round()
        .clamp(62., 112.)
}

// Fixed image IDs prevent atlas churn on every pass of the mouse. Even after
// visiting every card this cache is under 2.5 MiB of BGRA data.
fn still(kind: u8, after: bool) -> Still {
    type Slot = OnceLock<Still>;
    static IMAGES: [[Slot; crate::fx::COUNT]; 2] =
        [const { [const { OnceLock::new() }; crate::fx::COUNT] }; 2];
    let slot = IMAGES[usize::from(after)].get(kind as usize)?;
    slot.get_or_init(|| {
        let source = art(kind);
        if after {
            let frame = postcard(kind, source)?;
            bgra_frame_to_render_image(frame)
        } else {
            bgra_bytes_to_render_image(SIZE[0], SIZE[1], original(source))
        }
    })
    .clone()
}

// Match the native stage's ACES curve with a small lookup for the idle
// plate. Otherwise switching to an FX would change even unaffected tones.
fn original(mut plate: Vec<u8>) -> Vec<u8> {
    static TONES: OnceLock<[u8; 256]> = OnceLock::new();
    let tones = TONES.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f32 / 255.;
            let y = v * (2.51 * v + 0.03) / (v * (2.43 * v + 0.59) + 0.14);
            (255. * y).round() as u8
        })
    });
    for pixel in plate.chunks_exact_mut(4) {
        for channel in &mut pixel[..3] {
            *channel = tones[usize::from(*channel)];
        }
    }
    plate
}

// A small, asymmetric dusk landscape supplies both bright edges and smooth
// tonal transitions. Always use exactly the same plate before and after.
fn art(kind: u8) -> Vec<u8> {
    let [width, height] = SIZE;
    let texel = ART_WIDTH as f32 / width as f32;
    let waterline = 2 * height / 3;
    let (a, b) = match Group::of(kind) {
        Group::Light => ([255., 146., 55.], [239., 66., 120.]),
        Group::Motion => ([47., 226., 222.], [116., 62., 205.]),
        Group::Break => ([251., 74., 146.], [52., 132., 235.]),
        Group::Color => ([232., 92., 193.], [239., 112., 53.]),
        Group::Space => ([141., 110., 244.], [54., 188., 206.]),
        _ => ([255., 188., 107.], [80., 151., 184.]),
    };
    let k = f32::from(kind);
    let center = 53. + (kind as u32 * 37 % 55) as f32;
    let radius = 13. + k % 6.;
    // Reflections can shift up to four pixels either way.
    let ridges: [f32; ART_WIDTH as usize + 8] = std::array::from_fn(|i| {
        let u = i as f32 - 4.;
        (43. + (u * 0.091 + k).sin() * 4. + (u * 0.236).sin() * 1.7)
            .min(28. + (u - 18. - k).abs() * 0.43)
            .min(26. + (u - 139. + k * 0.65).abs() * 0.55)
    });
    let mut image = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let v = y as f32 * texel;
        let ripple = if y > waterline {
            ((v * 11.83 + k).sin() * 3.) * (v - 48.) / 20.
        } else {
            0.
        };
        let sky = if y > waterline { 96. - v } else { v };
        let shift = (ripple + 4.).round() as usize;
        let horizon = if y == waterline { 0.65 } else { 0. };
        let shade = if y <= waterline {
            1.
        } else {
            0.33 + 0.24 * (ripple * 8.).cos()
        };
        for x in 0..width {
            let column = x as f32 * texel;
            let u = column + ripple;
            let dx = u - center;
            let dy = sky - 31.;
            let r = (dx * dx + dy * dy).sqrt();
            let glow = (1. - r * 0.016).max(0.);
            let ridge = ridges[column.round() as usize + shift];
            let disc = (radius + 0.45 - r).clamp(0., 1.);
            let arc = (1.1 - (r - radius - 6.).abs()).clamp(0., 1.);
            for i in [2, 1, 0] {
                let ambient = [10., 15., 32.][i];
                let mut value = ambient + b[i] * sky * 0.009 + a[i] * glow * glow * 0.72;
                value = value * (1. - disc) + (a[i] * 0.64 + 120. + dy * 1.65) * disc;
                value += arc * 80.;
                if sky > ridge {
                    value = ambient + b[i] * (sky - ridge) * 0.024;
                }
                value = shade * value + horizon * a[i];
                image.push(value.min(255.) as u8);
            }
            image.push(255);
        }
    }
    image
}

// The CPU storyboard path accepts only in-memory pixels. Freeze the phase;
// the manual-only strobe is specifically excluded, even from this path.
fn postcard(kind: u8, source: Vec<u8>) -> Option<voidcast_native::renderer::RenderedFrame> {
    let value = sample_value(kind)?;
    let mut scene = StageCompositeParams {
        time_sec: 1.75,
        beat_phase: 0.23,
        ..Default::default()
    };
    scene.layers[0].active = true;
    if !scene.fx.rack.push(kind, value, 1., 0., BlendModeGpu::Alpha) {
        return None;
    }
    let media = [Some((SIZE[0], SIZE[1], Arc::new(source))), None, None, None];
    render_storyboard(&scene, &media, SIZE)
}

// This state exists only while the same card is painted under the pointer.
// GPUI retires the element state on leave, clipping, tab change, focus loss,
// drag or popup. Dropping its task cancels a pending delay; a worker already
// sampling at that instant can only populate the fixed, content-free cache.
struct Hover {
    _timer: gpui::Task<()>,
    image: Still,
}
impl Hover {
    fn start(kind: u8, cx: &mut Context<Self>) -> Self {
        Self::load(kind, WAIT, cx)
    }
    fn load(kind: u8, delay: Duration, cx: &mut Context<Self>) -> Self {
        let timer = cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(delay).await;
            if weak.upgrade().is_none() {
                return;
            }
            let image = cx
                .background_executor()
                .spawn(async move { still(kind, true) })
                .await;
            if let Some(image) = image {
                let _ = weak.update(cx, |hover, cx| {
                    hover.image = Some(image);
                    cx.notify();
                });
            }
        });
        Self {
            _timer: timer,
            image: None,
        }
    }
}


pub(super) fn picture(kind: u8, enabled: bool, en: bool) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, cx| {
            (enabled
                && bounds.contains(&window.mouse_position())
                && window.is_window_active()
                && window.is_window_hovered()
                && !cx.has_active_drag())
            .then(|| {
                window
                    .insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                    .id
            })
        },
        move |mut bounds, hit, window, cx| {
            bounds.size.height -= px(FOOTER);
            if bounds.size.width <= px(0.)
                || bounds.size.height <= px(0.)
                || !bounds.intersects(&window.content_mask().bounds)
            {
                return;
            }
            let hovered = hit.is_some_and(|id| id.is_hovered(window));
            let manual_only = sample_value(kind).is_none();
            let preview = if hovered && !manual_only {
                let state =
                    window.use_keyed_state(("fx-hover-still", usize::from(kind)), cx, |_, cx| {
                        Hover::start(kind, cx)
                    });
                state.read(cx).image.clone()
            } else {
                None
            };
            let showing = preview.is_some();
            if let Some(image) = preview.or_else(|| still(kind, false)) {
                let fit = gpui::ObjectFit::Cover.get_bounds(bounds, image.size(0));
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let _ = window.paint_image(fit, Default::default(), image, 0, false);
                });
            }
            if !hovered && !manual_only {
                return;
            }
            let text = sample_caption(kind, en, showing);
            let tint = if manual_only {
                Color::hex(0xffda8c)
            } else {
                Color::hex(0xacffed)
            };
            let run = gpui::TextRun {
                len: text.len(),
                font: crate::theme::desk_font(),
                color: crate::theme::to_gpui_hsla(tint),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text.into(), px(11.), &[run], None);
            let origin = bounds.origin + point(px(4.), px(4.));
            window.paint_quad(
                gpui::fill(
                    gpui::Bounds::new(origin, size(line.width + px(10.), px(17.))),
                    to_gpui_hsla_alpha(Color::hex(0x07121b), 0.88),
                )
                .corner_radii(px(4.)),
            );
            let _ = line.paint(origin + point(px(5.), px(0.)), px(17.), window, cx);
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_sizes_are_bounded_and_do_not_distort_the_plate() {
        assert_eq!(thumb_height(125.), 62.);
        assert_eq!(thumb_height(162.), 72.);
        assert_eq!(thumb_height(375.), 112.);

        let input = art(1);
        let reference = original(input.clone());
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let media = [Some((SIZE[0], SIZE[1], Arc::new(input))), None, None, None];
        let plain = render_storyboard(&scene, &media, SIZE).unwrap();
        // The native renderer also softens a narrow rim along the edge.
        let error: usize = reference
            .iter()
            .zip(&plain.bgra)
            .map(|(x, y)| usize::from(x.abs_diff(*y)))
            .sum();
        assert!(error < 2 * reference.len());
    }

    #[test]
    fn extending_the_catalog_preserves_aspect_ratio_and_the_bgra_budget() {
        for count in 1..=u32::from(u8::MAX) {
            let [w, h] = sample_size(count);
            assert!(w > 0 && h > 0 && w * 9 == h * 20);
            assert!(w * h * 8 * count <= CACHE_BYTES);
        }
    }

    #[test]
    fn cards_use_stable_bounded_samples_without_a_live_renderer() {
        assert_eq!(WAIT, Duration::from_millis(1000));
        for id in 0..crate::fx::COUNT as u8 {
            let before = art(id);
            assert_eq!(before, art(id));
            assert_eq!(before.len(), (SIZE[0] * SIZE[1] * 4) as usize);
            let after = postcard(id, before.clone());
            if id == crate::fx::ids::BEAT_STROBE {
                assert!(after.is_none());
            } else {
                let image = after.unwrap();
                assert_eq!(image.bgra.len(), before.len());
                assert!(original(before) != image.bgra, "no visual change: {id}");
            }
        }
        assert!(postcard(255, vec![]).is_none());
    }
}
