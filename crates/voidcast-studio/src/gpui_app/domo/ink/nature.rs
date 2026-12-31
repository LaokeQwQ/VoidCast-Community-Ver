//! Small, self-contained nature vignettes. All motion uses portrait time.
use super::{Canvas, Pose};
use std::f32::consts::TAU;

const INK: u32 = 0x0a1929;

pub(super) fn sprout(c: &mut Canvas<'_>, p: Pose) {
    let x = (p.x - 0.306).clamp(0.183, 0.203);
    let y = (p.y + p.ry * 0.60).clamp(0.526, 0.773);
    let at = |u: f32, v: f32| (x + u, y + v);
    let grow = |delay: f32| {
        let t = ((p.progress - delay) * 2.25).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let stem = 0.026 + grow(0.06) * 0.165;
    let sway = 0.009 * (3.0 * p.age).sin();
    c.stroke(at(0., 0.), at(sway, -stem), 0.022, 0x58cd89);
    // Three pointed leaves open in succession, from the stem outwards.
    for (delay, side, up, color) in [
        (0.13, -1., 0.64, 0x42d698),
        (0.24, 1., 0.75, 0xb5ef6a),
        (0.40, -0.47, 1., 0xe3ff87),
    ] {
        let s = grow(delay);
        if s < 0.03 {
            continue;
        }
        let leaf = |u: f32, v: f32| at(sway * up + side * u * s, -stem * up + v * s);
        let edge: [_; 17] = std::array::from_fn(|i| {
            let a = TAU * i as f32 / 16.;
            let t = 0.5 - 0.5 * a.cos();
            leaf(0.102 * t, -0.078 * t + 0.041 * a.sin() * a.sin().abs())
        });
        c.poly(&edge, color);
        c.stroke(leaf(0., 0.), leaf(0.058, -0.045), 0.011 * s, 0x329065);
    }
    c.poly(
        &[
            at(-0.104, 0.),
            at(0.104, 0.),
            at(0.077, 0.137),
            at(-0.077, 0.137),
        ],
        0xe77758,
    );
    c.stroke(at(-0.091, 0.), at(0.091, 0.), 0.055, INK);
    c.stroke(at(-0.092, 0.), at(0.092, 0.), 0.037, 0xffb675);
    c.path(
        &[at(-0.051, 0.052), at(0., 0.088), at(0.051, 0.052)],
        0.018,
        0xffe29e,
    );
    for side in [-1., 1.] {
        let palm = at(side * 0.094, 0.101);
        c.disk(palm, 0.056, INK);
        c.disk(palm, 0.046, 0x61ceb8);
        c.oval(at(side * 0.09, 0.087), 0.038, 0.028, 0xbbfff1);
    }
}

pub(super) fn butterfly(c: &mut Canvas<'_>, p: Pose) {
    let t = p.progress;
    let flying = (1. - t * 1.52).max(0.).powi(2);
    let x = 0.83 + 0.023 * flying * (TAU * 2. * t).sin();
    let y = 0.200 + (1. - flying) * (0.139 + 0.48 * (p.y - 0.32)) + 0.008 * (4.2 * p.age).sin();
    let flap = 0.76 + 0.24 * (18. * p.age / (1. + p.age * 0.48)).cos();
    let at = |u: f32, v: f32| (x + u * flap + v * 0.17, y + v - 0.17 * u * flap);
    for side in [-1., 1.] {
        c.stroke(at(0., -0.027), at(side * 0.036, -0.082), 0.010, 0xffdc86);
        c.disk(at(side * 0.036, -0.082), 0.011, 0xffefb7);
        let wing = |u: f32, v: f32| at(u * side, v);
        // Paired upper and lower lobes with a contrasting eye spot.
        for (w, h, accent) in [(0.122, -0.105, 0xff81be), (0.094, 0.093, 0xa58bff)] {
            let edge: [_; 21] = std::array::from_fn(|i| {
                let a = TAU * i as f32 / 20.;
                let u = 0.5 - 0.5 * a.cos();
                let v = a.sin() * u.sqrt();
                wing(w * (0.86 * u + 0.34 * v), h * (0.84 * u - 0.41 * v))
            });
            c.poly(&edge, accent);
            c.path(&edge, 0.011, INK);
            c.disk(wing(w * 0.62, h * 0.53), 0.019 * flap, 0xffec9c);
        }
    }
    c.stroke(at(0., -0.034), at(0., 0.052), 0.037, INK);
    c.stroke(at(0., -0.033), at(0., 0.048), 0.017, 0xffd275);
}

pub(super) fn boat(c: &mut Canvas<'_>, p: Pose) {
    let x = 0.245 + p.progress * 0.51;
    let wave = |u: f32| 0.889 + 0.016 * (u * 15. - p.age * 3.7).sin();
    let y = wave(x);
    let tilt = (wave(x + 0.084) - wave(x - 0.084)) / 0.19;
    let at = |u: f32, v: f32| (x + u, y + v + tilt * u);
    let bow = at(0.197, -0.113);
    let stern = at(-0.197, -0.113);
    let tip = (x, (y - 0.196).max(p.y + 0.30 * p.ry));
    let fold = at(0., -0.057);
    let left = at(-0.112, 0.);
    let right = at(0.112, 0.);
    c.poly(&[stern, bow, right, left], 0x4c6ea9);
    c.poly(&[at(-0.115, -0.052), tip, at(0.115, -0.052)], 0xffe5aa);
    c.poly(&[at(-0.115, -0.052), tip, fold], 0xffb477);
    c.poly(&[stern, fold, right, left], 0xfff6e9);
    c.poly(&[bow, fold, right], 0x97dfff);
    c.path(&[stern, left, right, bow], 0.012, INK);
    let foam: [_; 33] = std::array::from_fn(|i| {
        let u = 0.06 + i as f32 * 0.0275;
        (u, wave(u))
    });
    c.path(&foam, 0.025, 0x1c7796);
    c.path(&foam[4..29], 0.012, 0x83f4f3);
    c.stroke(at(-0.121, 0.038), at(-0.022, 0.038), 0.013, 0x60bedc);
}
