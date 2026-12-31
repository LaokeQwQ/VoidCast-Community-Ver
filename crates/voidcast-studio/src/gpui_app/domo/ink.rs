//! Tiny BGRA portrait for the operator UI; no studio texture, input device or shader.
//! Only the jump can squash and stretch. The pulse is one circular silhouette;
//! light, expression and the two independent lids are shaded inside its edge.
use super::motion::Face;
#[path = "ink/band.rs"]
mod band;
#[path = "ink/booth.rs"]
mod booth;
#[path = "ink/breaks.rs"]
mod breaks;
#[path = "ink/calm.rs"]
mod calm;
#[path = "ink/canvas.rs"]
mod canvas;
#[path = "ink/express.rs"]
mod express;
#[path = "ink/fantasy.rs"]
mod fantasy;
#[path = "ink/flight.rs"]
mod flight;
#[path = "ink/masks.rs"]
mod masks;
#[path = "ink/nature.rs"]
mod nature;
#[path = "ink/party.rs"]
mod party;
#[path = "ink/western.rs"]
mod western;
use canvas::Canvas;

#[derive(Clone, Copy)]
struct Pose {
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
    beat: f32,
    pulse: f32,
    age: f32,
    progress: f32,
}

fn sq(v: f32) -> f32 {
    v * v
}
fn sat(v: f32) -> f32 {
    v.clamp(0., 1.)
}
fn glow(v: f32) -> f32 {
    1. / sq(1. + sq(v))
}

fn ease_smile(v: f32) -> f32 {
    let v = sat((v - 0.39) * 2.4);
    v * v * (3. - 2. * v)
}

fn eyes(x: f32, y: f32, f: Face, pixel: f32) -> (f32, f32) {
    let dir = if x < 0. { -1. } else { 1. };
    let eye = x.abs() - 0.328;
    let shut = f.blink[usize::from(x >= 0.)];
    let happy = ease_smile(f.smile) * (1. - shut);
    let lid = sat(shut + f.resting * 0.87 + happy);
    let width = 0.096 + 0.024 * f.surprise - 0.011 * lid;
    let half = (0.129 + 0.035 * f.surprise - f.focus * 0.049) * (1. - lid);
    let bend = y - f.focus * 0.27 * eye + dir * f.surprise * 0.012;
    let dx = eye.abs();
    let pill = (sq(dx) + sq((bend.abs() - half).max(0.))).sqrt() - width;
    // Rounded ends on the smiling and sleeping eye strokes. Blend signed
    // distances instead of switching sprites at a particular energy level.
    let curl = sat(happy * 1.23);
    let p = 0.181 - 0.095 * curl - bend * (2. * curl - 1.);
    let cap = 0.146 - 0.125 * curl;
    let arc = if p * 0.127 > cap * eye.abs() {
        ((sq(eye) + sq(p)).sqrt() - (sq(0.127) + sq(cap)).sqrt()).abs()
    } else {
        (sq(eye.abs() - 0.127) + sq(p - cap)).sqrt()
    };
    let closed = (2. * curl - 1.).abs() * sat((lid - 0.3) / 0.7);
    let dist = pill + (arc - 0.052 - pill) * closed;
    // A greeting gets a short smile or a surprised "o"; otherwise just the eyes.
    let mouth = if f.surprise > 0.52 {
        (sq(x) + sq(y - 0.204)).sqrt() - 0.062 * f.surprise
    } else {
        let bend = 0.248 - 3.2 * sq(x.clamp(-0.115, 0.115));
        (sq((x.abs() - 0.115).max(0.)) + sq(y - bend)).sqrt() - 0.032
    };
    let accent = sat(0.5 - mouth / pixel) * sat((f.smile.max(f.surprise) - 0.52) * 3.);
    let light = sat(0.5 - dist / pixel).max(accent);
    let bloom = glow(dist.max(0.) * 8.4);
    (light, bloom)
}

// Domo greets with a small wave and acknowledges a completed action with
// a thumbs-up. Draw the hand in local space, never as a platform emoji.
fn hand_at(u: f32, v: f32, f: Face, side: usize) -> Option<[u8; 4]> {
    if !(0.52..1.).contains(&u) || !(0.21..0.91).contains(&v) {
        return None;
    }
    let size = 0.29 * f.hand;
    let wave = f.wave.max(0.);
    let x = (u - 0.79 - wave * 0.033) / size;
    let y = (v - 0.541 - (1. - f.hand) * 0.157 + 0.025 * f.nod) / size;
    let angle = if f.wave >= 0. {
        (wave - 0.5) * 0.68
    } else {
        0.13 + 0.094 * f.nod
    };
    let (x, y) = (x + y * angle, y - x * angle);
    let pill = |cx: f32, cy: f32, w: f32, h: f32, r: f32| {
        (sq(((x - cx).abs() - w).max(0.)) + sq(((y - cy).abs() - h).max(0.))).sqrt() - r
    };
    let (d, crease) = if f.wave >= 0. {
        let palm = pill(0., 0.11, 0.072, 0.058, 0.244);
        let fingers = pill(-0.212, -0.157, 0., 0.163, 0.095)
            .min(pill(-0.006, -0.227, 0., 0.21, 0.096))
            .min(pill(0.207, -0.173, 0., 0.17, 0.099));
        let thumb = (sq(x + 0.324 - y * 0.445) + sq((y.abs() - 0.102).max(0.))).sqrt() - 0.106;
        (palm.min(fingers).min(thumb), 0.)
    } else {
        let palm = pill(-0.098, 0.16, 0.097, 0.089, 0.176);
        let thumb = pill(-0.157, -0.167, 0., 0.196, 0.145);
        let fingers = pill(0.174, -0.019, 0.107, 0., 0.117)
            .min(pill(0.191, 0.165, 0.107, 0., 0.108))
            .min(pill(0.141, 0.328, 0.086, 0., 0.103));
        let crease = sat(1. - 44. * (y - 0.079).abs()).max(sat(1. - 44. * (y - 0.249).abs()))
            * sat((x - 0.158) * 8.);
        (palm.min(thumb).min(fingers), crease)
    };
    let aa = size * side as f32;
    if d > 0.053 + 0.5 / aa {
        return None;
    }
    let alpha = sat(0.5 + (0.053 - d) * aa);
    let inside = sat(0.5 - d * aa);
    let light = sat(0.48 - y * 0.8 - x * 0.35 - 0.7 * crease);
    Some([
        (28. + inside * (160. + 63. * light)) as u8,
        (16. + inside * (182. + 57. * light)) as u8,
        (6. + inside * (38. + 182. * light)) as u8,
        (255. * alpha) as u8,
    ])
}

// The colour math, antialiasing and sample centres are shared with the
// original full-frame walk. Only discard rows/columns known to be clear.
// The floor shadow is intentionally full width, including its faint tails.
fn visit<const FULL: bool>(
    bytes: &mut [u8],
    side: usize,
    x: std::ops::Range<f32>,
    y: std::ops::Range<f32>,
    floor: bool,
    mut paint: impl FnMut(&mut [u8], f32, f32),
) {
    #[cfg(test)]
    if FULL {
        for (i, bgra) in bytes.chunks_exact_mut(4).enumerate() {
            let u = ((i % side) as f32 + 0.5) / side as f32;
            let v = ((i / side) as f32 + 0.5) / side as f32;
            paint(bgra, u, v);
        }
        return;
    }
    let size = side as f32;
    let start = ((x.start * size - 1.) as usize).min(side);
    let end = ((x.end * size + 2.) as usize).min(side);
    let pad = 1. / size;
    for (row, data) in bytes.chunks_exact_mut(side * 4).enumerate() {
        let v = (row as f32 + 0.5) / size;
        let (first, last) = if floor && v > 0.818 {
            (0, side)
        } else if v < y.start - pad || v > y.end + pad || start >= end {
            continue;
        } else {
            (start, end)
        };
        for (col, bgra) in data[first * 4..last * 4].chunks_exact_mut(4).enumerate() {
            let u = ((first + col) as f32 + 0.5) / size;
            paint(bgra, u, v);
        }
    }
}

pub(super) fn pixels(f: Face, side: usize, bounce: bool) -> Vec<u8> {
    raster::<false>(f, side, bounce)
}

fn raster<const FULL: bool>(mut f: Face, side: usize, bounce: bool) -> Vec<u8> {
    if side == 0 {
        return vec![];
    }
    let ordinary = express::pose(&mut f);
    let mut bytes = vec![0; side * side * 4];
    let (sn, cs) = f.tilt.sin_cos();
    let breath = 0.006 * (f.time * 2.66).sin();
    let t = f.time;
    let bob = (1.44 * t).sin();
    let nod = f.nod;
    let hand = f.hand;
    // A jumping droplet conserves its footprint at contact. Compression
    // moves the centre DOWN, rather than lifting the bottom off the ground.
    let (cx, cy, rx, ry) = if bounce {
        // The pulse expands the contact, not the apex. Even a full-level
        // sustained bass note leaves clearance above the airborne head.
        let body = 0.255 + breath + f.pulse * 0.023 * (1. - sq(f.lift));
        let ry = body * (1. - 0.248 * f.squash + 0.127 * f.launch);
        let rx = body * (1. + 0.257 * f.squash - 0.061 * f.launch);
        let cy = 0.897 - ry - f.lift * 0.337;
        (
            0.5 + 0.027 * f.lift * bob - 0.040 * hand,
            cy + 0.023 * nod * f.lift,
            rx,
            ry,
        )
    } else {
        // One scalar for both axes: even a hard attack expands the entire
        // ball. Only an explicit gesture may move its centre.
        let radius = 0.321 + breath + f.pulse * 0.105 - 0.028 * hand;
        (0.5 - 0.069 * hand, 0.5 + 0.025 * nod, radius, radius)
    };
    // The wrist follows the centre of mass, with a little give at contact.
    // Otherwise the hand appears suspended while the face drops past it.
    let wrist_y = if bounce {
        (cy - 0.5) * 0.79 - 0.025 * f.squash
    } else {
        0.
    };
    let wrist_x = if bounce {
        0.02 * f.lift * bob - 0.013
    } else {
        0.
    };
    let pixel = 1. / (rx * side as f32);
    let pixel_y = 1. / (ry * side as f32);
    let rim_width = 0.5 * pixel.max(pixel_y);
    let light = 0.835 + f.pulse * 0.368;
    let dx = rx * (1. + rim_width);
    let dy = ry * (1. + rim_width);
    visit::<FULL>(
        &mut bytes,
        side,
        cx - dx..cx + dx,
        cy - dy..cy + dy,
        bounce,
        |bgra, u, v| {
            let x = (u - cx) / rx;
            let y = (v - cy) / ry;
            let d = (x * x + y * y).sqrt();
            let depth = 1. - d;
            // On landing the two radii differ. Project one screen pixel onto
            // the local normal so the compressed rim stays smooth at the toes.
            let edge = if bounce && depth.abs() < rim_width && d > 0. {
                (sq(x * pixel) + sq(y * pixel)).sqrt() / d
            } else {
                pixel
            };
            let alpha = sat(0.5 + depth / edge);
            if bounce && alpha < 1. && v > 0.818 {
                let length = 0.233 - f.lift * 0.09 + 0.055 * f.squash;
                let along = (u - 0.5) / length;
                let shadow = glow(along) * glow((v - 0.905) * 44.);
                let density = shadow * (1. - f.lift * 0.52);
                let contact = glow(along * 0.86) * glow((v - 0.909) * 109.) * (1. - f.lift * 0.39);
                let ink = (0.58 + 0.35 * f.squash) * contact;
                bgra.copy_from_slice(&[
                    (24. + 196. * ink) as u8,
                    (10. + 245. * ink) as u8,
                    (4. + 78. * ink) as u8,
                    (density * 255.) as u8,
                ]);
            }
            if alpha == 0. {
                return;
            }
            let h = depth.max(0.);
            let crest = sat(-0.74 * x - 0.86 * y);
            let base = sat(x * 0.27 + y * 0.89);
            let sheen = glow((h - 0.027) * 13.) * (0.25 + 0.68 * crest + base * 0.65);
            let rim = glow(h * 3.5);
            let strip =
                glow((h - 0.119) * 39.) * glow((x + 0.452 - 0.04 * bob) * 3.1) * sat(-y * 2.);
            let lens = sat((-0.42 * x - y - 0.3) * 1.74);
            let mut glint = 1.19 * strip + sq(lens) * 0.105;
            if bounce {
                glint += 0.38 * glow((x - 0.69) * 17.) * glow((y + 0.46) * 29.);
            }
            let mut r = 6. + light * (rim * 13. + sheen * (37. + 78. * crest) + 204. * glint);
            let mut g = 13. + light * (rim * 50. + sheen * (146. + base * 42.) + 220. * glint);
            let mut b = 25. + light * (rim * 86. + sheen * (104. + crest * 38.) + 217. * glint);
            if d < 0.87 {
                let u = cs * x + sn * y - f.look[0];
                let v = cs * y - sn * x - f.look[1] + 0.018;
                let (lit, aura) = if ordinary > 0. {
                    let (lit, aura) = eyes(u, v, f, pixel);
                    (lit * ordinary, aura * ordinary)
                } else {
                    (0., 0.)
                };
                let cheek = f.smile * glow((u.abs() - 0.498) * 8.) * glow((v - 0.19) * 13.);
                r += cheek * 170. + aura * 5.;
                g += cheek * 50. + aura * 64.;
                b += cheek * 49. + aura * 60.;
                r += (206. - r) * lit;
                g += (255. - g) * lit;
                b += (244. - b) * lit;
            }
            canvas::over(bgra, [b as u8, g as u8, r as u8], alpha);
        },
    );
    if hand > 0.1 {
        visit::<FULL>(
            &mut bytes,
            side,
            0.52 + wrist_x..1. + wrist_x,
            0.21 + wrist_y..0.91 + wrist_y,
            false,
            |bgra, u, v| {
                if let Some([b, g, r, alpha]) = hand_at(u - wrist_x, v - wrist_y, f, side) {
                    canvas::over(bgra, [b, g, r], alpha as f32 / 255.);
                }
            },
        );
    }
    let e = f.reaction;
    if e.blend > 0. {
        let pose = Pose {
            x: cx,
            y: cy,
            rx,
            ry,
            beat: e.beat,
            pulse: f.pulse,
            age: e.age,
            progress: e.progress,
        };
        if e.blend >= 1. {
            express::paint(&mut Canvas::new(&mut bytes, side), pose, f);
        } else {
            // Fade the complete prop as one layer. Individually faded strokes
            // would leave dark seams at every overlap during transitions.
            let mut layer = vec![0; bytes.len()];
            express::paint(&mut Canvas::new(&mut layer, side), pose, f);
            Canvas::new(&mut bytes, side).overlay(&layer, e.blend);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    fn poses() -> impl Iterator<Item = (Face, bool)> {
        use super::super::motion::{Expression, Reaction};
        (0..16).map(|i| {
            let t = i as f32 / 15.;
            (
                Face {
                    time: t * 26.,
                    pulse: t,
                    hand: if i % 3 == 0 { 0. } else { 1. - t * 0.8 },
                    wave: if i % 4 < 2 { t } else { -1. },
                    nod: 1. - t,
                    lift: if i % 4 == 1 { t } else { 0. },
                    squash: if i % 4 == 3 { t } else { 0. },
                    launch: if i == 5 { 1. } else { 0. },
                    reaction: Reaction {
                        kind: Expression::Sticks,
                        age: t * 1.7,
                        progress: t,
                        beat: t,
                        blend: if i == 10 { 0.75 } else { 0. },
                    },
                    ..Default::default()
                },
                i % 2 != 0,
            )
        })
    }

    #[test]
    fn bounded_walk_matches_full_portrait_including_antialiasing_and_shadow_tails() {
        for side in [30, 64, 80, 96, 128, 160, 257] {
            for (f, bounce) in poses() {
                let expected = raster::<true>(f, side, bounce);
                let actual = pixels(f, side, bounce);
                assert!(expected == actual, "size={side} bounce={bounce} {f:?}");
            }
        }
    }

    #[test]
    #[ignore = "opt-in CPU raster comparison, run with --release --nocapture"]
    fn portrait_walk_benchmark() {
        use std::{hint::black_box, time::Instant};
        for side in [64, 96, 160] {
            let run = |full: bool| {
                let start = Instant::now();
                for _ in 0..10 {
                    for (f, bounce) in poses() {
                        black_box(if full {
                            raster::<true>(f, black_box(side), bounce)
                        } else {
                            pixels(f, black_box(side), bounce)
                        });
                    }
                }
                start.elapsed()
            };
            for (f, bounce) in poses() {
                assert!(raster::<true>(f, side, bounce) == pixels(f, side, bounce));
            }
            let baseline = run(true);
            let bounded = run(false);
            eprintln!("Domo {side}px, 160 frames: full={baseline:?}, bounded={bounded:?}");
        }
    }

    #[test]
    fn every_pulse_is_a_concentric_circle_at_all_portrait_sizes() {
        for side in [64, 96, 160, 257] {
            for t in [0., 0.47, 1.74, 3.05, 7.29, 41.03] {
                let mut previous = 0;
                for level in [0., 0.25, 0.5, 0.75, 1.] {
                    let face = Face {
                        time: t,
                        pulse: level,
                        ..Face::default()
                    };
                    let frame = pixels(face, side, false);
                    let mut area = 0;
                    let mut inner = f32::INFINITY;
                    let mut outer = 0_f32;
                    for (i, px) in frame.chunks_exact(4).enumerate() {
                        let x = (i % side) as f32 + 0.5 - side as f32 * 0.5;
                        let y = (i / side) as f32 + 0.5 - side as f32 * 0.5;
                        let d2 = x * x + y * y;
                        if px[3] > 127 {
                            area += 1;
                            outer = outer.max(d2);
                        } else {
                            inner = inner.min(d2);
                        }
                    }
                    // An ellipse, an offset circle or a single outlying bead
                    // would leave empty pixels closer than the outermost ink.
                    assert!(outer <= inner, "side={side} t={t} level={level}");
                    assert!(area > previous);
                    previous = area;
                }
            }
        }
    }

    #[test]
    fn reactions_stay_inside_the_operator_badge_at_contact_and_apex() {
        use super::super::motion::{Expression::*, Reaction};
        let mut portraits = std::collections::HashSet::new();
        for kind in [
            Plain, Yawn, Sleep, Wake, Curious, Wink, Sway, Whistle, Kitten, Stars, Hearts, Shades,
            Meter, Orbit, Headphones, Cowboy, Sticks, Fireworks, Laugh, Grit, Drums, Scratch,
            Cocoa, Umbrella, Planet, Wizard, Pixel, Bubbles, Lightning, Blush, Guitar, Keys,
            Conduct, Sprout, Butterfly, Boat, Rocket, Balloon, Saucer, Spectacles, Flower, Vinyl,
            Kiss, Panda, Rainbow, Peek, Moustache, Teary,
        ] {
            let mut stamp = 0_u64;
            for i in 0..15 {
                let progress = (i as f32 + 0.5) / 15.;
                let face = Face {
                    time: 24.61 + progress * 3.,
                    pulse: 1.,
                    reaction: Reaction {
                        kind,
                        age: progress * 2.7,
                        progress,
                        beat: (progress * 5.5).fract(),
                        blend: 1.,
                    },
                    ..Face::default()
                };
                for (bounce, lift, squash) in [(false, 0., 0.), (true, 1., 0.), (true, 0., 1.)] {
                    let pixels = pixels(
                        Face {
                            lift,
                            squash,
                            ..face
                        },
                        64,
                        bounce,
                    );
                    for (at, b) in pixels.chunks_exact(4).enumerate() {
                        let (x, y) = (at % 64, at / 64);
                        if x == 0 || x == 63 || y == 0 || y == 63 {
                            assert!(
                                b[3] < 20,
                                "clipping {kind:?} at {x}x{y} age {progress} bounce {bounce}"
                            );
                        }
                        stamp =
                            stamp.rotate_left(5) ^ u32::from_le_bytes(b.try_into().unwrap()) as u64;
                    }
                }
            }
            assert!(
                portraits.insert(stamp),
                "indistinguishable reaction {kind:?}"
            );
        }
    }

    #[test]
    fn loud_beats_keep_both_gestures_and_the_apex_inside_the_frame() {
        let side = 64;
        for bounce in [false, true] {
            for i in 0..72 {
                for (wave, hand) in [(-1., 0.), (-1., 1.), (0., 1.), (1., 1.)] {
                    let f = Face {
                        time: i as f32 * 0.44,
                        pulse: 1.,
                        lift: 1.,
                        hand,
                        wave,
                        ..Face::default()
                    };
                    let frame = pixels(f, side, bounce);
                    for p in 0..side {
                        for at in [p, p * side, (p + 1) * side - 1, (side - 1) * side + p] {
                            // Allow only the soft falloff of the contact shadow.
                            assert!(
                                frame[at * 4 + 3] < 20,
                                "clipped at {at} {f:?} bounce={bounce}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn landing_widens_and_compresses_without_losing_the_floor() {
        for side in [44, 64, 96, 160] {
            let shape = |lift, squash| {
                let frame = pixels(
                    Face {
                        lift,
                        squash,
                        ..Face::default()
                    },
                    side,
                    true,
                );
                let center = |y: usize| frame[4 * (side * y + side / 2) + 3];
                // Exclude the shadow when measuring the width of the actual ball.
                let width = frame
                    .chunks_exact(4 * side)
                    .take(side * 4 / 5)
                    .map(|row| row.chunks_exact(4).filter(|p| p[3] > 127).count())
                    .max()
                    .unwrap();
                let top = (0..side).find(|&y| center(y) > 127).unwrap();
                let ground = center((0.897 * side as f32) as usize);
                (width, top, ground)
            };
            let (width, top, standing) = shape(0., 0.);
            let (compressed, tucked, contact) = shape(0., 1.);
            let (_, apex, airborne) = shape(1., 0.);
            assert!(compressed > width * 11 / 10 && tucked > top + side / 12);
            assert!(top > apex + side / 4);
            assert!(standing > 155 && contact > 155, "lost floor at {side}px");
            assert!(airborne < 130);
        }
    }

    #[test]
    fn greeting_never_erases_the_glass_behind_the_fingers() {
        for wave in [-1., 0.5, 1.] {
            let face = Face {
                hand: 1.,
                wave,
                pulse: 1.,
                ..Face::default()
            };
            let side = 64;
            let frame = pixels(face, side, false);
            let mut edges = 0;
            for (i, px) in frame.chunks_exact(4).enumerate() {
                let u = ((i % side) as f32 + 0.5) / side as f32;
                let v = ((i / side) as f32 + 0.5) / side as f32;
                if sq(u - 0.431) + sq(v - 0.5) < sq(0.38)
                    && hand_at(u, v, face, side).is_some_and(|p| p[3] > 0 && p[3] < 255)
                {
                    edges += 1;
                    assert_eq!(px[3], 255);
                }
            }
            assert!(edges > 0);
        }
    }

    #[test]
    fn hand_silhouettes_are_distinct_even_on_a_small_badge() {
        let count_fingers = |wave| {
            let f = Face {
                hand: 1.,
                wave,
                ..Face::default()
            };
            let mut pixels = 0;
            for y in 0..64 {
                for x in 0..64 {
                    let u = (x as f32 + 0.5) / 64.;
                    let v = (y as f32 + 0.5) / 64.;
                    if v < 0.50 && hand_at(u, v, f, 64).is_some_and(|p| p[1] > 150 && p[3] > 180) {
                        pixels += 1;
                    }
                }
            }
            pixels
        };
        let thumb = count_fingers(-1.);
        assert!(thumb > 12);
        assert!(count_fingers(0.5) > thumb * 3 / 2);
    }

    #[test]
    fn portrait_is_alpha_bounded_at_badge_and_panel_size() {
        for side in [64, 192] {
            for f in [
                Face::default(),
                Face {
                    time: 2.,
                    pulse: 1.,
                    smile: 1.,
                    ..Face::default()
                },
            ] {
                let frame = pixels(f, side, false);
                assert_eq!(frame.len(), side * side * 4);
                assert_eq!(frame[3], 0);
                assert_eq!(frame[(side * (side / 2) + side / 2) * 4 + 3], 255);
                let area = frame.chunks_exact(4).filter(|v| v[3] > 127).count();
                assert!((side * side / 4..side * side * 3 / 5).contains(&area));
            }
        }
    }
}
