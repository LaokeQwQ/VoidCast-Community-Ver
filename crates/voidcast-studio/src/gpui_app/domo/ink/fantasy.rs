//! Two short, silent cameos. Everything here is painted on top of the face.
use super::{Canvas, Pose};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

const NIGHT: u32 = 0x161334;
const GOLD: u32 = 0xffcd57;

pub(super) fn planet(c: &mut Canvas<'_>, p: Pose) {
    // The near arc crosses below the mouth; only the ends of the far arc
    // are visible. Vary the inclination slowly, independently of the beat.
    let width = (1.43 * p.rx).max(0.37).min(p.x.min(1. - p.x) - 0.052);
    let tilt = 0.357 + 0.059 * (p.age * 1.75).sin();
    let orbit = |angle: f32| {
        let (s, u) = angle.sin_cos();
        (p.x + width * u, p.y + p.ry * (0.13 + 0.61 * s - tilt * u))
    };
    let exterior =
        |(x, y): (f32, f32)| ((x - p.x) / p.rx).powi(2) + ((y - p.y) / p.ry).powi(2) > 1.02;
    for end in [0., PI] {
        let mut a = orbit(end);
        let dir = if end == 0. { -1. } else { 1. };
        for i in 1..16 {
            let b = orbit(end + dir * i as f32 * PI / 32.);
            if !exterior(b) {
                break;
            }
            c.stroke(a, b, 0.022, 0x807ace);
            a = b;
        }
    }
    let rim: [_; 33] = std::array::from_fn(|i| orbit(i as f32 * PI / 32.));
    c.path(&rim, 0.046, NIGHT);
    c.path(&rim, 0.031, 0xb69cff);
    c.path(&rim[4..26], 0.015, 0xffe1a5);
    let gleam = orbit(0.08 * PI + 0.84 * PI * (p.age * 0.86).sin().powi(2));
    c.star(gleam, 0.036, 0.011, 4, -0.31, 0xfff9de);

    // Orbit the moon in a different plane. Move out along the normal of
    // the *current* ellipse, not along the radius of the idle ball. This
    // leaves a real gap at peak volume and through a squash or a jump.
    let (v, u) = (-0.87 - TAU * p.progress * 1.61).sin_cos();
    let edge = (p.x + p.rx * u, p.y + p.ry * v);
    let (nx, ny) = (u * p.ry, v * p.rx);
    let norm = nx.hypot(ny);
    let (nx, ny) = (nx / norm, ny / norm);
    let room = edge.0.min(1. - edge.0).min(edge.1).min(1. - edge.1) - 0.028;
    let r = (room / 2.88).min(0.054);
    if r < 0.008 {
        return;
    }
    let moon = (edge.0 + 1.78 * r * nx, edge.1 + 1.78 * r * ny);
    let at = |a: f32, b: f32| (moon.0 + a * r, moon.1 + b * r);
    c.disk(moon, r, NIGHT);
    c.disk(moon, 0.80 * r, 0xff744e);
    c.disk(at(-0.13, -0.15), 0.60 * r, 0xffae58);
    c.stroke(at(-0.31, 0.38), at(0.51, 0.01), 0.22 * r, 0xffdb88);
    c.disk(at(-0.28, -0.37), 0.20 * r, 0xfff3be);
}

pub(super) fn wizard(c: &mut Canvas<'_>, p: Pose) {
    let sway = (p.age * 4.1).sin();
    let nod = (p.beat * TAU).cos();
    let w = (0.84 * p.rx).clamp(0.217, 0.292);
    let h = (p.y - 0.61 * p.ry).max(0.141);
    let rise = (h - 0.043).min(0.94 * w);
    let tilt = 0.128 + 0.043 * sway;
    let hat = |a: f32, b: f32| (p.x - 0.068 + w * (a + tilt * b), h + rise * (b - tilt * a));
    let band = [
        hat(-0.685, -0.848),
        hat(0.685, -0.848),
        hat(0.58, -0.037),
        hat(-0.58, -0.037),
    ];
    c.path(&[band[3], band[0], band[1], band[2]], 0.035, NIGHT);
    c.poly(&band, 0x713dcf);
    c.poly(
        &[
            hat(0.19, -0.83),
            hat(0.64, -0.82),
            hat(0.54, -0.17),
            hat(0.11, -0.17),
        ],
        0x422083,
    );
    let lid: [_; 20] = std::array::from_fn(|i| {
        let (s, u) = (i as f32 * TAU / 20.).sin_cos();
        hat(0.69 * u, -0.834 + 0.073 * s)
    });
    c.poly(&lid, 0xb88aff);
    c.stroke(hat(-0.50, -0.68), hat(-0.46, -0.46), 0.042 * w, 0xc191ff);
    c.poly(
        &[
            hat(-0.62, -0.34),
            hat(0.62, -0.34),
            hat(0.59, -0.06),
            hat(-0.59, -0.06),
        ],
        0xf34089,
    );
    c.stroke(hat(-0.61, -0.34), hat(0.61, -0.34), 0.026 * w, 0xffb2be);
    let brim: [_; 24] = std::array::from_fn(|i| {
        let (s, u) = (i as f32 * TAU / 24.).sin_cos();
        hat(u, -0.053 + 0.10 * s)
    });
    c.poly(&brim, NIGHT);
    c.path(&brim[..13], 0.045 * w, 0x9363f7);
    let clasp = hat(0.035, -0.253);
    c.star(clasp, 0.168 * w, 0.092 * w, 4, 0., GOLD);
    c.disk(clasp, 0.046 * w, 0xfff3ba);

    // A short flourish of the wrist, followed by two offset spark trails.
    let grip = (p.x + (0.84 * p.rx).clamp(0.232, 0.322), p.y + 0.36 * p.ry);
    let tip = (
        (grip.0 + 0.037 + 0.044 * sway).min(0.877),
        (grip.1 - 0.287 + 0.018 * nod).max(0.177),
    );
    let on = |t: f32| (grip.0 + t * (tip.0 - grip.0), grip.1 + t * (tip.1 - grip.1));
    c.stroke(on(-0.24), tip, 0.043, NIGHT);
    c.stroke(on(-0.24), tip, 0.023, 0xcfb2ff);
    c.stroke(on(0.58), on(0.90), 0.024, 0xffedce);
    c.disk(grip, 0.055, NIGHT);
    c.disk(grip, 0.044, 0x66d6d7);
    c.stroke(
        (grip.0 - 0.021, grip.1 - 0.013),
        (grip.0 + 0.006, grip.1 - 0.023),
        0.028,
        0xd5fff5,
    );
    let angle = -FRAC_PI_2 + sway * 0.37;
    c.glow(tip, 0.095, 0xffb535, 0.57);
    c.star(tip, 0.073, 0.036, 5, angle, 0xff932d);
    c.star(tip, 0.061, 0.032, 5, angle, 0xffe977);
    c.disk(tip, 0.016, 0xfffcdd);
    for (i, color) in [0xffb6ec, 0x83ffe6].into_iter().enumerate() {
        let t = (p.age * 1.36 + 0.42 * i as f32).fract();
        let r = (0.024 + p.pulse * 0.012) * (PI * t).sin();
        let dx = if i == 0 { -0.093 } else { 0.064 };
        let point = (tip.0 + dx * t, tip.1 - 0.122 * t);
        c.star(point, r, 0.32 * r, 4, t * 1.8, color);
    }
}
