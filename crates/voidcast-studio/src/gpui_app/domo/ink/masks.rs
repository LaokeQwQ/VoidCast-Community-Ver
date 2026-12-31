//! Short face-only gags. All points use the same local eye line as the
//! ordinary face, including during a tilted look and the landing squash.
use super::super::motion::{Expression, Expression::*};
use super::{Canvas, Pose};
use std::f32::consts::{PI, TAU};

const ICE: u32 = 0xd7fff8;
const INK: u32 = 0x08192d;
const MINT: u32 = 0x5defd4;
const ROSE: u32 = 0xff87ac;

pub(super) fn heart(c: &mut Canvas<'_>, center: (f32, f32), size: f32) {
    let outline: [_; 32] = std::array::from_fn(|i| {
        let a = TAU * i as f32 / 32.;
        let h = 13. * a.cos() - 5. * (2. * a).cos() - 2. * (3. * a).cos() - (4. * a).cos();
        (
            center.0 + size * a.sin().powi(3),
            center.1 - size * (h + 2.) / 16.,
        )
    });
    c.glow(center, size * 1.68, 0xff5088, 0.35);
    c.poly(&outline, 0xff7ca9);
    c.disk(
        (center.0 - 0.38 * size, center.1 - 0.46 * size),
        0.17 * size,
        0xffedf0,
    );
}

pub(super) fn paint(
    c: &mut Canvas<'_>,
    p: Pose,
    kind: Expression,
    at: impl Fn(f32, f32) -> (f32, f32),
) {
    let r = p.rx.min(p.ry);
    let t = p.progress;
    let beat = (p.beat * TAU).cos();
    let bob = (p.age * 3.9).sin();
    let smile = |c: &mut Canvas<'_>, y: f32, happiness: f32| {
        let lip: [_; 9] = std::array::from_fn(|i| {
            let s = i as f32 / 4. - 1.;
            at(0.125 * s, y + happiness * (1. - s * s))
        });
        c.path(&lip, 0.052 * r, ICE);
    };
    let eyes = [-0.311, 0.311];
    match kind {
        Spectacles => {
            // Slide the gold rims up the nose with a fingertip.
            let drift = 0.11 * (1. - ((t - 0.33) * 6.).clamp(0., 1.)) + 0.012 * bob;
            c.stroke(
                at(-0.1, drift - 0.04),
                at(0.1, drift - 0.04),
                0.043 * r,
                0xffbc53,
            );
            for x in eyes {
                let a = at(x, drift - 0.04);
                c.disk(a, 0.237 * r, 0xffce71);
                c.disk(a, 0.194 * r, 0x163148);
                c.stroke(at(x, -0.101), at(x, 0.045), 0.105 * r, ICE);
                c.stroke(
                    at(x - 0.135, drift - 0.09),
                    at(x - 0.07, drift - 0.17),
                    0.026 * r,
                    ICE,
                );
            }
            smile(c, 0.306, 0.024);
            let touch = ((t - 0.12) * 6.).clamp(0., 1.) * ((0.73 - t) * 7.).clamp(0., 1.);
            let y = 0.54 - 0.395 * touch;
            c.stroke(at(0.5, y + 0.075), at(0.435, y), 0.119 * r, MINT);
            c.disk(at(0.49, y + 0.19), 0.133 * r, MINT);
            c.disk(at(0.49, y + 0.16), 0.112 * r, ICE);
        }
        Flower => {
            for x in eyes {
                let radius = 0.14 + 0.015 * beat;
                for i in 0..6 {
                    let a = i as f32 * TAU / 6. + 0.9 * p.age * x;
                    let (sin, cos) = a.sin_cos();
                    c.disk(
                        at(x + cos * radius, -0.055 + sin * radius),
                        0.086 * r,
                        if x < 0. { 0xff93b2 } else { 0xffc855 },
                    );
                }
                c.disk(
                    at(x, -0.055),
                    0.085 * r,
                    if x < 0. { 0xffef91 } else { 0xff9461 },
                );
            }
            smile(c, 0.221, 0.069);
        }
        Vinyl => {
            for x in eyes {
                let a = at(x, -0.037);
                for (size, color) in [
                    (0.252, 0x80b8d2),
                    (0.218, INK),
                    (0.169, 0x376280),
                    (0.141, INK),
                    (0.09, if x < 0. { ROSE } else { MINT }),
                    (0.03, INK),
                ] {
                    c.disk(a, size * r, color);
                }
                let (sn, cs) = (p.age * 4.2 * x.signum()).sin_cos();
                c.stroke(
                    at(x + cs * 0.127, -0.037 + sn * 0.127),
                    at(x + cs * 0.212, -0.037 + sn * 0.212),
                    r * 0.046,
                    ICE,
                );
            }
            smile(c, 0.246, 0.047 + 0.013 * beat);
        }
        Kiss => {
            for x in eyes {
                c.path(
                    &[at(x - 0.142, -0.041), at(x, 0.02), at(x + 0.142, -0.041)],
                    0.075 * r,
                    ICE,
                );
            }
            let x = 0.026 + 0.034 * bob;
            let lip: [_; 19] = std::array::from_fn(|i| {
                let v = i as f32 / 18.;
                at(x + 0.089 * (v * TAU).sin().abs(), 0.104 + v * 0.272)
            });
            c.path(&lip, 0.054 * r, ROSE);
            let a = ((t - 0.12) * 1.28).clamp(0., 1.);
            let s = (PI * a).sin().max(0.).sqrt();
            if s > 0.01 {
                heart(c, at(0.208 + 0.56 * a, 0.332 - 0.29 * a), r * 0.159 * s);
            }
        }
        Panda => {
            for x in eyes {
                let a = at(x, -0.02);
                c.oval(a, 0.225 * r, 0.253 * r, ICE);
                c.oval(a, 0.159 * r, 0.199 * r, INK);
                c.disk(at(x - 0.047, -0.061 + 0.041 * bob), 0.064 * r, ICE);
            }
            c.oval(at(0., 0.225), 0.236 * r, 0.164 * r, ICE);
            c.oval(at(0., 0.186), 0.074 * r, 0.047 * r, INK);
            c.path(
                &[at(-0.093, 0.242), at(0., 0.288), at(0.093, 0.242)],
                0.029 * r,
                INK,
            );
        }
        Rainbow => {
            let colors = [0xff7294, 0xffad63, 0xffe174, 0x50edbc, 0x55bcfb, 0xb488ff];
            let points: [_; 31] = std::array::from_fn(|i| {
                let x = i as f32 / 25. - 0.6;
                at(x, -0.072 + 0.05 * (x * 5.2 + p.age * 4.).sin())
            });
            c.path(&points, r * 0.319, 0x1a3656);
            for (i, pair) in points.windows(2).enumerate() {
                let idx = (i + (p.age * 9.) as usize) % 30;
                c.stroke(pair[0], pair[1], 0.207 * r, colors[idx / 5]);
            }
            for x in eyes {
                c.stroke(at(x - 0.04, 0.013), at(x + 0.037, -0.126), 0.045 * r, ICE);
            }
            smile(c, 0.226, 0.058);
        }
        Peek => {
            let surprise = (1. - ((t - 0.53) * 3.8).abs()).max(0.);
            let slide = surprise * surprise * (3. - 2. * surprise);
            for x in eyes {
                c.stroke(at(x, -0.142), at(x, 0.102), 0.14 * r, ICE);
                let dir = x.signum();
                let x = x + dir * 0.18 * slide;
                let y = 0.034 + 0.335 * slide;
                c.oval(at(x, y), r * 0.21, r * 0.202, 0x278389);
                c.oval(at(x, y - 0.027), r * 0.186, r * 0.175, 0x99f4de);
                c.stroke(
                    at(x - dir * 0.108, y + 0.033),
                    at(x - dir * 0.213, y - 0.004),
                    0.112 * r,
                    0xaaf4dc,
                );
                for j in -1..=1 {
                    let v = j as f32;
                    let u = x + v * 0.121;
                    c.stroke(
                        at(u, y - 0.073),
                        at(u, y - 0.235 + v.abs() * 0.022),
                        0.106 * r,
                        ICE,
                    );
                }
            }
            c.oval(at(0., 0.265), r * 0.065, r * (0.035 + 0.052 * slide), ROSE);
        }
        Moustache => {
            for x in eyes {
                c.oval(at(x, -0.135), 0.085 * r, (0.144 + 0.042 * bob) * r, ICE);
                let dir = x.signum();
                let curl: [_; 20] = std::array::from_fn(|i| {
                    let t = i as f32 / 19.;
                    at(
                        dir * (0.02 + 0.53 * t),
                        0.156 - 0.028 * beat + 0.076 * (t * PI).sin()
                            - t.powi(4) * (0.107 + 0.053 * bob),
                    )
                });
                for (i, seg) in curl.windows(2).enumerate() {
                    let t = i as f32 / 18.;
                    c.stroke(seg[0], seg[1], (0.031 + 0.136 * (1. - t * t)) * r, 0xffc478);
                }
            }
        }
        Teary => {
            for x in eyes {
                let a = at(x, -0.054);
                c.oval(a, 0.207 * r, 0.246 * r, 0x82e6ff);
                c.oval(a, 0.178 * r, 0.215 * r, 0x105477);
                c.oval(at(x, -0.105), 0.152 * r, 0.159 * r, INK);
                c.disk(at(x - 0.066, -0.161), 0.073 * r, ICE);
                c.disk(at(x + 0.077, -0.058), 0.04 * r, ICE);
                c.oval(at(x, 0.102), 0.11 * r, 0.032 * r, 0xbaf9ff);
            }
            let s = (PI * t).sin().max(0.);
            let a = at(0.47, 0.156 + 0.334 * t * t);
            c.oval(a, r * 0.067 * s, r * 0.089 * s, 0x71dbff);
            smile(c, 0.248, 0.02 + 0.025 * bob);
        }
        _ => {}
    }
}
