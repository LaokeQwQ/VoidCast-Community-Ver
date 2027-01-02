//! A single short, native FX ramp for the hovered card only.
//! Only synthetic artwork enters the bounded CPU storyboard cache.
use super::*;
use crate::fx::{ids, sample_caption, sample_value};
use crate::gpu_preview::{bgra_bytes_to_render_image, bgra_frame_to_render_image};
use std::sync::OnceLock;
use voidcast_native::renderer::{render_storyboard, BlendModeGpu, StageCompositeParams};

// Count both static plates and every intermediate image, including all
// four motion cards. Stable image IDs prevent atlas churn on repeat visits.
const MOTION: [u8; 4] = [
    ids::BEAT_REFRACTION,
    ids::ORBIT_TWIST,
    ids::FRAME_ZOOM,
    ids::LENS,
];
const RAMP: [f32; 4] = [0.105, 0.23, 0.40, 0.65];
const FRAME: Duration = Duration::from_millis(120);
const EXTRAS: u32 = (MOTION.len() * RAMP.len()) as u32;
const CACHE_BYTES: u32 = 5 * 1024 * 1024 / 2;
const MAX_SCALE: u32 = 8;
const ART_WIDTH: u32 = 20 * MAX_SCALE;
const fn sample_size(count: u32) -> [u32; 2] {
    let mut scale = MAX_SCALE;
    while scale > 1 && (count * 2 + EXTRAS) * 4 * (20 * scale) * (9 * scale) > CACHE_BYTES {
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

// Strong asymmetric features around the centre help explain local UV
// displacement. The thumbnail is a test subject, not an imitation of an FX.
#[derive(Clone, Copy)]
enum Subject {
    Ribbon,
    Arcade,
    Grid,
    Equalizer,
    Glass,
}

fn subject(kind: u8) -> Option<Subject> {
    use Subject::*;
    match kind {
        ids::ORBIT_TWIST => Some(Ribbon),
        ids::FRAME_ZOOM => Some(Arcade),
        ids::LENS => Some(Grid),
        ids::BEAT_REFRACTION => Some(Equalizer),
        ids::LIGHT_SWEEP | ids::INK_TIDE => Some(Glass),
        ids::STAGE_BLOOM => Some(Arcade),
        ids::MIRROR_X | ids::RADIAL_SPLIT => Some(Ribbon),
        ids::COLOR_EDGES | ids::PIXELATE => Some(Grid),
        _ => match Group::of(kind) {
            Group::Break => Some(Equalizer),
            Group::Color if kind != ids::CHROMA_GRADE => Some(Glass),
            Group::Space => Some(Arcade),
            _ => None, // Preserve the original dusk plate for tonal comparisons.
        },
    }
}

fn studio_art(kind: u8, subject: Subject, a: [f32; 3], b: [f32; 3]) -> Vec<u8> {
    let [w, h] = SIZE;
    let pitch = ART_WIDTH as f32 / w as f32;
    let k = u32::from(kind);
    let slope = if k % 2 == 0 { 0.32 } else { -0.38 };
    let offset = ((k * 19) % 29) as f32 - 14.;
    let stroke = |d: f32, radius: f32| (radius + 0.6 - d.abs()).clamp(0., 1.);
    let mut image = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h {
        let y = (row as f32 + 0.5) * pitch - 36.;
        for col in 0..w {
            let x = (col as f32 + 0.5) * pitch - 80.;
            let u = x - offset;
            let distance = y - slope * x;
            let (key, fill) = match subject {
                Subject::Ribbon => {
                    let radius = ((u + 8.).powi(2) + (y + 3.).powi(2)).sqrt();
                    let band = stroke(distance + 3., 3.8) + stroke(distance - 5., 0.9);
                    let halo = stroke(radius - 20., 1.7) + stroke(radius - 30., 0.8);
                    (
                        band + stroke(radius, 4.),
                        halo + 0.22 * stroke(distance, 17.),
                    )
                }
                Subject::Arcade => {
                    let depth = (u * 0.52).abs().max((y + 1. + offset * 0.32).abs());
                    let portals = stroke(depth - 7., 0.8)
                        + stroke(depth - 14., 1.1)
                        + stroke(depth - 25., 1.5)
                        + stroke(depth - 37., 2.);
                    let rails = stroke(y + 1. + offset * 0.32 - u.abs() * 0.52, 0.9);
                    (
                        portals * (0.55 + x * 0.005),
                        rails + portals * (0.55 - x * 0.005),
                    )
                }
                Subject::Grid => {
                    let line = |n: f32| stroke(n.rem_euclid(12.) - 6., 0.8);
                    let disc = ((u + 3.).powi(2) + (y - 6.).powi(2)).sqrt();
                    (
                        stroke(distance + 2., 1.7) + stroke(disc, 6.),
                        0.64 * (line(x) + line(y)).min(1.) + stroke(disc - 10., 0.8),
                    )
                }
                Subject::Equalizer => {
                    let n = ((x + 80.) / 8.) as u32;
                    let height = 6. + ((n * 13 + k * 11 + n * n) % 23) as f32;
                    let bar = stroke((x + 80.).rem_euclid(8.) - 4., 2.35);
                    let level = bar * stroke(y - 2., height);
                    (
                        level * (0.6 - y * 0.016),
                        level * (0.6 + y * 0.016) + 0.46 * stroke(distance - 1., 0.8),
                    )
                }
                Subject::Glass => {
                    let lens = |dx: f32, dy: f32, size: f32| {
                        (1. - (dx * dx + dy * dy) / (size * size)).max(0.).sqrt()
                    };
                    (
                        lens(u + 18., y + 8., 30.) + 0.35 * stroke(distance + 18., 3.),
                        lens(u - 17., y - 6., 31.) + 0.55 * lens(u + 46., y - 12., 12.),
                    )
                }
            };
            let ground = 0.04 + (36. - y) * 0.0019;
            for i in [2, 1, 0] {
                image.push(([4., 6., 14.][i] + a[i] * key + b[i] * (fill + ground)) as u8);
            }
            image.push(255);
        }
    }
    image
}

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
    if let Some(subject) = subject(kind) {
        return studio_art(kind, subject, a, b);
    }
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

// The source, beat and camera stay fixed. Only the catalog control moves
// from zero to its actual example value, then the original after plate holds.
fn postcard(kind: u8, source: Vec<u8>) -> Option<voidcast_native::renderer::RenderedFrame> {
    exposed(kind, source, 1.)
}

fn exposure(kind: u8, step: usize) -> Still {
    if step == RAMP.len() {
        return still(kind, true);
    }
    type Slot = OnceLock<Still>;
    static STEPS: [[Slot; RAMP.len()]; MOTION.len()] =
        [const { [const { OnceLock::new() }; RAMP.len()] }; MOTION.len()];
    let row = MOTION.iter().position(|&id| id == kind)?;
    let cell = STEPS[row].get(step)?;
    cell.get_or_init(|| {
        let frame = exposed(kind, art(kind), RAMP[step])?;
        bgra_frame_to_render_image(frame)
    })
    .clone()
}

fn exposed(
    kind: u8,
    source: Vec<u8>,
    fraction: f32,
) -> Option<voidcast_native::renderer::RenderedFrame> {
    let value = sample_value(kind)? * fraction;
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

// Read desk permissions only while building the tile. Neither the GPUI
// canvas nor the background request retains an entity, workspace or window.
// surface_hints() is a popup/command guard, not a tooltip preference.
pub(super) fn policy(desk: &VoidCastStudioView, kind: u8) -> (bool, bool) {
    let enabled = desk.surface_hints() && !desk.fx_name_pending();
    let arena = &desk.workspace.arena;
    let motion = enabled
        && MOTION.contains(&kind)
        && desk.prefs.hover_preview
        && desk.motion_allowed()
        && !desk.on_air_hold.in_progress()
        && !desk.board_open()
        && !desk.launch.pending()
        && !desk.auto_live()
        && !desk.auto_previewing()
        && !desk.auto_live_armed()
        && !desk.hover_preview.sampling_or_pressed()
        && !desk.gpu.phrase_auditioning()
        && !desk.gpu.waiting_for_scene()
        && !desk.gpu.holding_for_media_failure()
        && !desk.gpu.program_fault()
        && desk.gpu.last_render_ms <= 20.
        && !arena.take_active
        && arena.take_target.is_none()
        && !arena.freeze_hold
        && !arena.blackout
        && !arena.show_test_card
        && arena.audition.draft.is_none();
    (enabled, motion)
}

// Ask only when starting a step on the foreground window. If the desktop
// cannot confirm animations are enabled, prefer the static comparison.
#[cfg(windows)]
fn system_motion(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return false;
    };
    let mut enabled = 0i32;
    // SAFETY: the borrowed HWND is valid on this UI callback. This GET
    // operation writes one Win32 BOOL to a live, aligned stack slot.
    unsafe {
        !IsIconic(HWND(native.hwnd.get() as *mut _)).as_bool()
            && SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::from_mut(&mut enabled).cast()),
                Default::default(),
            )
            .is_ok()
            && enabled != 0
    }
}

#[cfg(not(windows))]
fn system_motion(_: &Window) -> bool {
    false
}

// One timer / one sample, never a playback loop. Only a new paint over the
// same hitbox can request the next step. GPUI retires this state on leave,
// clipping, a tab change, focus loss, a drag or a popup.
struct Hover {
    _timer: gpui::Task<()>,
    image: Still,
    next: Option<usize>,
    intermediate: bool,
}

impl Hover {
    fn start(kind: u8, motion: bool, cx: &mut Context<Self>) -> Self {
        if !motion {
            return Self::load(kind, WAIT, cx);
        }
        Self::new(kind, 0, WAIT, cx)
    }

    fn load(kind: u8, delay: Duration, cx: &mut Context<Self>) -> Self {
        Self::new(kind, RAMP.len(), delay, cx)
    }

    fn new(kind: u8, step: usize, delay: Duration, cx: &mut Context<Self>) -> Self {
        Self {
            _timer: Self::timer(kind, step, delay, cx),
            image: None,
            next: None,
            intermediate: false,
        }
    }

    fn timer(kind: u8, step: usize, delay: Duration, cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(delay).await;
            if weak.upgrade().is_none() {
                return;
            }
            let image = cx
                .background_executor()
                .spawn(async move { exposure(kind, step) })
                .await;
            let _ = weak.update(cx, |hover, cx| {
                if let Some(image) = image {
                    hover.image = Some(image);
                    hover.intermediate = step < RAMP.len();
                    hover.next = hover.intermediate.then_some(step + 1);
                } else if step < RAMP.len() {
                    hover.next = Some(RAMP.len());
                }
                cx.notify();
            });
        })
    }

    fn painted(kind: u8, motion: bool, window: &mut Window, cx: &mut App) -> Still {
        let state =
            window.use_keyed_state(("fx-hover-still", usize::from(kind)), cx, |window, cx| {
                Self::start(kind, motion && system_motion(window), cx)
            });
        let next = state.read(cx).next;
        if let Some(step) = next {
            let advance = motion && system_motion(window);
            state.update(cx, |hover, cx| {
                hover.next = None;
                hover._timer = if advance {
                    Self::timer(kind, step, FRAME, cx)
                } else {
                    Self::timer(kind, RAMP.len(), Duration::ZERO, cx)
                };
            });
        }
        let hover = state.read(cx);
        if !motion && hover.intermediate {
            None
        } else {
            hover.image.clone()
        }
    }
}

pub(super) fn picture(kind: u8, policy: (bool, bool), en: bool, side: Option<f32>) -> impl IntoElement {
    let (enabled, motion) = policy;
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
            if let Some(width) = side {
                bounds.size.width = px(width).min(bounds.size.width);
            } else {
                bounds.size.height -= px(FOOTER);
            }
            if bounds.size.width <= px(0.)
                || bounds.size.height <= px(0.)
                || !bounds.intersects(&window.content_mask().bounds)
            {
                return;
            }
            let hovered = hit.is_some_and(|id| id.is_hovered(window));
            let manual_only = sample_value(kind).is_none();
            let preview = if hovered && !manual_only {
                Hover::painted(kind, motion, window, cx)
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
            if side.is_some() || (!hovered && !manual_only) {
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
    fn swatches_only_move_whitelisted_native_controls_and_stop_on_the_after_plate() {
        assert!(RAMP.windows(2).all(|v| v[0] < v[1]));
        for id in 0..crate::fx::COUNT as u8 {
            if !MOTION.contains(&id) {
                assert!(exposure(id, 0).is_none());
                continue;
            }
            assert!(matches!(Group::of(id), Group::Motion));
            let mut prior = original(art(id));
            for step in 0..=RAMP.len() {
                let image = exposure(id, step).unwrap();
                let pixels = image.as_bytes(0).unwrap();
                assert_ne!(&prior[..], pixels, "no change on {id} at {step}");
                assert!(Arc::ptr_eq(&image, &exposure(id, step).unwrap()));
                prior = pixels.to_vec();
            }
            assert!(Arc::ptr_eq(
                &exposure(id, RAMP.len()).unwrap(),
                &still(id, true).unwrap()
            ));
            assert!(exposure(id, RAMP.len() + 1).is_none());
        }
        assert!(exposure(ids::BEAT_STROBE, RAMP.len()).is_none());
        assert!(exposure(u8::MAX, 0).is_none());
    }

    #[test]
    fn swatches_use_different_motion_subjects_and_have_a_fixed_budget() {
        let [w, h] = SIZE;
        assert!((2 * crate::fx::COUNT as u32 + EXTRAS) * 4 * w * h <= CACHE_BYTES);
        for (i, &id) in MOTION.iter().enumerate() {
            let a = art(id);
            assert!(a.chunks_exact(4).all(|p| p[3] == 255));
            for &other in &MOTION[..i] {
                let b = art(other);
                let changed = a
                    .iter()
                    .zip(&b)
                    .filter(|(x, y)| x.abs_diff(**y) > 24)
                    .count();
                assert!(changed > a.len() / 12);
            }
        }
    }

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
            assert!(w * h * 4 * (2 * count + EXTRAS) <= CACHE_BYTES);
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
