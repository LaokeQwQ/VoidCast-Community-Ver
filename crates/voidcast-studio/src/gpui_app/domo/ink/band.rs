use super::{Canvas, Pose};
use std::f32::consts::TAU;

const INK: u32 = 0x091525;
const SEA: u32 = 0x9bf4df;
const ICE: u32 = 0xecfffa;
const GOLD: u32 = 0xffd170;

fn grip(c: &mut Canvas<'_>, x: f32, y: f32, side: f32) {
    c.disk((x, y), 0.061, INK);
    c.disk((x, y), 0.049, 0x439a99);
    c.oval((x, y - 0.008), 0.048, 0.038, SEA);
    let thumb = (x + side * 0.035, y - 0.017);
    c.stroke((x, y - 0.001), thumb, 0.041, 0x286b70);
    c.stroke((x, y - 0.009), thumb, 0.032, ICE);
}

pub(super) fn guitar(c: &mut Canvas<'_>, p: Pose) {
    // The body rocks under the strumming wrist; the fretting hand slides
    // independently. Keep the neck below the chin on the way down.
    let strum = (TAU * p.beat).sin();
    let tilt = 0.277 + 0.057 * (p.age * 4.3).sin() - 0.90 * (p.y - 0.50).clamp(0., 0.215);
    let (sn, cs) = tilt.sin_cos();
    let y = (0.795 + 0.24 * (p.y - 0.54)).clamp(0.743, 0.832);
    let at = |u: f32, v: f32| (0.252 + u * cs + v * sn, y + v * cs - u * sn);
    let tuck = ((p.y - 0.56) * 6.6).clamp(0., 1.);
    let body = [
        at(-0.143, -0.021),
        at(-0.125, -0.099),
        at(-0.064, -0.122),
        at(0.015, -0.086 + 0.025 * tuck),
        at(0.085 - 0.024 * tuck, -0.120 + 0.058 * tuck),
        at(0.075, -0.050),
        at(0.088, 0.026),
        at(0.173, 0.065),
        at(0.126, 0.106),
        at(0.025, 0.086),
        at(-0.049, 0.116),
        at(-0.117, 0.096),
        at(-0.147, 0.052),
        at(-0.143, -0.021),
    ];
    c.path(&body, 0.032, INK);
    c.path(&body, 0.013, 0xffbd77);
    c.poly(&body, 0xf24762);
    c.poly(
        &[
            at(-0.116, 0.052),
            at(0.043, -0.077),
            at(0.019, -0.026),
            at(0.122, 0.071),
            at(0.021, 0.045),
            at(-0.047, 0.092),
            at(-0.019, 0.031),
        ],
        0xffeed4,
    );
    c.disk(at(-0.079, 0.073), 0.013, INK);
    c.disk(at(-0.110, 0.048), 0.010, GOLD);
    c.stroke(at(0.069, 0.), at(0.575, 0.), 0.079, INK);
    c.stroke(at(0.072, 0.), at(0.573, 0.), 0.056, 0x905234);
    for i in 0..9 {
        let u = 0.131 + i as f32 * 0.049;
        c.stroke(at(u, -0.025), at(u, 0.025), 0.009, GOLD);
    }
    c.stroke(at(-0.068, -0.038), at(-0.068, 0.038), 0.029, INK);
    c.stroke(at(0.045, -0.044), at(0.045, 0.044), 0.027, INK);
    for v in [-0.011, 0.011] {
        c.stroke(at(-0.067, v), at(0.581, v), 0.006, 0xffedcd);
    }
    c.stroke(at(0.568, 0.), at(0.660, -0.017), 0.085, INK);
    c.stroke(at(0.568, 0.), at(0.660, -0.017), 0.062, 0xff645d);
    for i in 0..3 {
        let u = 0.577 + i as f32 * 0.035;
        c.disk(at(u, -0.038 - i as f32 * 0.007), 0.014, GOLD);
    }
    let (x, y) = at(0.529 + (p.age * 4.8).cos() * 0.035, -0.002);
    grip(c, x, y, -1.);
    let (x, y) = at(-0.043 + strum * 0.013, -0.017 + strum * 0.072);
    c.poly(&[(x, y), (x + 0.063, y), (x + 0.042, y + 0.068)], GOLD);
    grip(c, x, y, 1.);
}

pub(super) fn keys(c: &mut Canvas<'_>, p: Pose) {
    let y = (0.836 + 0.18 * (p.y - 0.50)).clamp(0.781, 0.863);
    let key_x = |i: f32| 0.5 + i * 0.068;
    // A warm red chassis, grouped accidentals and one held key per hand.
    c.stroke((0.167, y), (0.833, y), 0.213, INK);
    c.stroke((0.167, y), (0.833, y), 0.189, 0xda4159);
    c.stroke((0.164, y - 0.068), (0.836, y - 0.068), 0.025, 0xff9772);
    c.poly(
        &[
            (0.119, y - 0.053),
            (0.881, y - 0.053),
            (0.881, y + 0.084),
            (0.119, y + 0.084),
        ],
        INK,
    );
    let hands = [
        (-3.4 + 1.17 * (p.age * 4.9).sin(), p.beat, 0x45d6fa),
        (
            3.4 + 1.17 * (p.age * 4.1).cos(),
            (p.beat + 0.5).fract(),
            GOLD,
        ),
    ];
    for i in -5..=5 {
        let mut fill = 0xe5f4f9;
        for (u, phase, color) in hands {
            if i == u.round() as i32 && phase < 0.39 {
                fill = color;
            }
        }
        let x = key_x(i as f32);
        c.poly(
            &[
                (x - 0.029, y - 0.047),
                (x + 0.029, y - 0.047),
                (x + 0.029, y + 0.07),
                (x - 0.029, y + 0.07),
            ],
            fill,
        );
    }
    for i in [-5, -4, -2, -1, 0, 2, 3] {
        let x = key_x(i as f32 + 0.5);
        c.stroke((x, y - 0.037), (x, y + 0.005), 0.041, INK);
    }
    for (u, phase, _) in hands {
        let x = key_x(u);
        let lift = (0.067 - 0.39 * (p.y - 0.56).max(0.)).max(0.021);
        let w = y - 0.059 - lift * (3.1 * phase).min(1.);
        for (width, color) in [(0.052, INK), (0.032, SEA)] {
            for j in [-1., 0., 1.] {
                c.stroke(
                    (x + j * 0.037, w),
                    (x + j * 0.037, w + 0.057 - 0.018 * j.abs()),
                    width,
                    color,
                );
            }
            c.oval(
                (x, w - 0.011),
                width * 0.5 + 0.041,
                width * 0.5 + 0.028,
                color,
            );
        }
        c.oval((x - 0.011, w - 0.027), 0.025, 0.011, ICE);
    }
}

pub(super) fn conduct(c: &mut Canvas<'_>, p: Pose) {
    let phase = TAU * p.beat;
    let wrist = (
        0.787 + 0.034 * phase.sin(),
        (p.y + 0.111).clamp(0.505, 0.734) + 0.052 * phase.cos(),
    );
    let baton = |angle: f32| {
        let swing = 0.30 * angle.sin() - 0.04;
        let (x, y) = swing.sin_cos();
        (wrist.0 + 0.351 * x, wrist.1 - 0.351 * y)
    };
    let tip = baton(phase);
    c.path(
        &[
            baton(phase - 1.4),
            baton(phase - 1.),
            baton(phase - 0.6),
            tip,
        ],
        0.009,
        0x42637c,
    );
    c.stroke(wrist, tip, 0.044, INK);
    c.stroke(wrist, tip, 0.024, ICE);
    c.stroke(
        wrist,
        (
            wrist.0 + 0.25 * (tip.0 - wrist.0),
            wrist.1 + 0.25 * (tip.1 - wrist.1),
        ),
        0.04,
        GOLD,
    );
    c.glow(tip, 0.047, GOLD, 0.52);
    c.star(tip, 0.032 + p.pulse * 0.008, 0.013, 4, p.age, GOLD);
    grip(c, wrist.0, wrist.1, -1.);
    let x = 0.153 - 0.024 * phase.sin();
    let y = (p.y + 0.078).clamp(0.39, 0.705) - 0.067 * phase.cos();
    for (width, color) in [(0.054, INK), (0.034, SEA)] {
        for j in [-1., 0., 1.] {
            c.stroke(
                (x + j * 0.037, y),
                (x + j * 0.052, y - 0.091 + j.abs() * 0.029),
                width,
                color,
            );
        }
        c.stroke((x, y), (x + 0.073, y - 0.033), width, color);
        c.oval(
            (x, y + 0.006),
            width * 0.5 + 0.045,
            width * 0.5 + 0.036,
            color,
        );
    }
    let y = (p.y + p.ry * 0.82).clamp(0.563, 0.867);
    for s in [-1., 1.] {
        let at = |a: f32, b: f32| (p.x + s * a, y + b);
        let wing = [at(0., 0.), at(0.107, -0.054), at(0.113, 0.049), at(0., 0.)];
        c.path(&wing, 0.026, INK);
        c.poly(&wing, 0xff496b);
        c.stroke(at(0.048, -0.003), at(0.085, -0.021), 0.012, 0xffb0a3);
    }
    c.disk((p.x, y), 0.039, INK);
    c.disk((p.x, y), 0.027, 0xff926c);
}
