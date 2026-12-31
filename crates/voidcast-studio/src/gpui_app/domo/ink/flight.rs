//! Short flights across the margins of the operator portrait. Props are
//! separate silhouettes; none of them displace the ball or track an eye.
use super::{Canvas, Pose};
use std::f32::consts::{PI, TAU};

const INK: u32 = 0x171332;
const MINT: u32 = 0x87ffe6;
const GOLD: u32 = 0xffda65;
const PINK: u32 = 0xf84380;

fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn rocket(c: &mut Canvas<'_>, p: Pose) {
    // A little rumble at ignition, then a quick climb up the right side.
    let lift = ease((p.progress - 0.17) / 0.83);
    let roll = (p.age * 3.9).sin();
    let x = 0.838 + 0.021 * lift + 0.009 * roll;
    let y = 0.736 - 0.573 * lift + 0.007 * (p.age * 22.).sin() * (1. - lift);
    let lean = 0.054 + 0.077 * roll;
    let at = |u: f32, v: f32| (x + u - lean * v, y + v + lean * u);
    let flame = 0.165 + 0.03 * p.pulse + 0.015 * (p.age * 17.).sin();
    c.glow(at(0., 0.121), 0.090, 0xff7827, 0.51);
    c.poly(
        &[
            at(-0.039, 0.073),
            at(-0.037, 0.125),
            at(0., flame),
            at(0.037, 0.125),
            at(0.039, 0.073),
        ],
        0xff7836,
    );
    c.poly(
        &[at(-0.022, 0.086), at(0., flame - 0.034), at(0.022, 0.086)],
        GOLD,
    );
    for side in [-1., 1.] {
        let wing = [
            at(0.044 * side, -0.015),
            at(0.086 * side, 0.053),
            at(0.087 * side, 0.107),
            at(0.023 * side, 0.073),
        ];
        c.path(&wing, 0.022, INK);
        c.poly(&wing, PINK);
    }
    c.stroke(at(-0.036, 0.083), at(0.036, 0.083), 0.035, INK);
    c.stroke(at(-0.033, 0.084), at(0.033, 0.084), 0.015, 0xaf83ff);
    let hull = [
        at(-0.041, 0.070),
        at(-0.058, 0.018),
        at(-0.056, -0.036),
        at(-0.040, -0.075),
        at(0., -0.120),
        at(0.040, -0.075),
        at(0.056, -0.036),
        at(0.058, 0.018),
        at(0.041, 0.070),
    ];
    c.path(&hull, 0.023, INK);
    c.poly(&hull, 0xf1faff);
    c.poly(
        &[
            hull[5],
            hull[6],
            hull[7],
            hull[8],
            at(0.008, 0.070),
            at(0.034, 0.016),
            at(0.034, -0.044),
        ],
        0x9d9dea,
    );
    c.poly(
        &[
            at(-0.05, -0.052),
            hull[3],
            hull[4],
            hull[5],
            at(0.05, -0.052),
        ],
        PINK,
    );
    c.disk(at(0., -0.005), 0.037, INK);
    c.disk(at(0., -0.005), 0.025, 0x30cadd);
    c.disk(at(-0.008, -0.014), 0.010, 0xe9ffff);
}

pub(super) fn balloon(c: &mut Canvas<'_>, p: Pose) {
    let drift = (p.age * 2.43).sin();
    let x = 0.151 + 0.015 * drift;
    let y = 0.726 - 0.571 * ease(p.progress) + 0.009 * (p.age * 4.).cos();
    let at = |u: f32, v: f32| (x + u, y + v);
    // The basket lags the envelope as the wind changes direction.
    let basket = at(-0.018 * (p.age * 2.43).cos(), 0.187);
    for side in [-1., 1.] {
        let anchor = (basket.0 + 0.025 * side, basket.1 - 0.016);
        c.stroke(at(0.038 * side, 0.095), anchor, 0.018, INK);
        c.stroke(at(0.038 * side, 0.095), anchor, 0.009, GOLD);
    }
    let shell = [
        at(-0.036, 0.111),
        at(-0.087, 0.042),
        at(-0.097, 0.005),
        at(-0.092, -0.037),
        at(-0.070, -0.070),
        at(-0.038, -0.089),
        at(0., -0.096),
        at(0.038, -0.089),
        at(0.070, -0.070),
        at(0.092, -0.037),
        at(0.097, 0.005),
        at(0.087, 0.042),
        at(0.036, 0.111),
        at(-0.036, 0.111),
    ];
    c.path(&shell, 0.021, INK);
    c.poly(&shell, 0xdb357c);
    for side in [-1., 1.] {
        c.poly(
            &[
                at(0., -0.096),
                at(side * 0.039, -0.083),
                at(side * 0.062, -0.033),
                at(side * 0.063, 0.025),
                at(side * 0.026, 0.11),
                at(0., 0.11),
            ],
            GOLD,
        );
    }
    c.poly(
        &[
            at(0., -0.096),
            at(-0.028, -0.039),
            at(-0.029, 0.015),
            at(0., 0.112),
            at(0.029, 0.015),
            at(0.028, -0.039),
        ],
        0xff6a40,
    );
    c.stroke(at(-0.074, -0.026), at(-0.065, -0.048), 0.014, 0xffdfde);
    c.stroke(at(-0.029, 0.111), at(0.029, 0.111), 0.024, INK);
    c.stroke(at(-0.024, 0.111), at(0.024, 0.111), 0.013, 0xc28bff);
    let box_at = |a: f32, b: f32| (basket.0 + a, basket.1 + b);
    c.stroke(box_at(-0.014, 0.), box_at(0.014, 0.), 0.066, INK);
    c.stroke(box_at(-0.014, 0.), box_at(0.014, 0.), 0.047, 0xce6840);
    c.stroke(box_at(-0.031, -0.012), box_at(0.031, -0.012), 0.018, GOLD);
    c.glow(at(0., 0.14), 0.053, 0xffac3b, 0.66 * p.pulse);
}

pub(super) fn saucer(c: &mut Canvas<'_>, p: Pose) {
    // The beam folds away before crossing the forehead. This also clears
    // the eye line when a jump reaches its apex in the middle of a pass.
    let t = ease((p.progress - 0.17) / 0.66);
    let edge = ease(((t - 0.5).abs() - 0.42) / 0.08);
    let x = 0.167 + t * 0.666;
    let y = 0.117 + edge * (0.070 + 0.021 * (p.age * 7.).sin());
    let at = |u: f32, v: f32| (x + u, y + v);
    if edge > 0.02 {
        let length = (0.181 + p.pulse * 0.037) * edge;
        let base = 0.032 + length;
        let width = 0.029 + length * 0.197;
        c.poly(
            &[
                at(-0.018, 0.032),
                at(-width, base),
                at(0., base - 0.022 * edge),
                at(width, base),
                at(0.018, 0.032),
            ],
            0x157286,
        );
        c.glow(at(0., 0.032 + 0.57 * length), width, 0x45f9ff, 0.5 * edge);
        let phase = (p.age * 1.93).fract();
        let r = 0.031 * edge * (PI * phase).sin();
        c.star(at(0., base - phase * length), r, 0.37 * r, 4, 0., 0xeaffde);
    }
    c.oval(at(0., 0.026), 0.086, 0.032, INK);
    c.oval(at(0., 0.031), 0.061, 0.019, MINT);
    c.oval(at(0., -0.010), 0.078, 0.071, INK);
    c.oval(at(0., -0.010), 0.067, 0.060, 0x36b9d8);
    c.oval(at(-0.014, -0.022), 0.046, 0.042, MINT);
    c.stroke(at(-0.041, -0.034), at(-0.025, -0.048), 0.013, 0xf8ffff);
    c.oval(at(0., 0.007), 0.137, 0.041, INK);
    c.oval(at(0., 0.007), 0.125, 0.030, 0x9254e4);
    c.oval(at(0., -0.003), 0.116, 0.016, 0xcaa6ff);
    for i in -1..=1 {
        let angle = TAU * (p.age * 1.65 - i as f32 / 3.);
        let lamp = at(0.077 * i as f32, 0.011);
        c.disk(lamp, 0.018, INK);
        c.disk(lamp, 0.011 + 0.004 * angle.cos(), GOLD);
    }
}
