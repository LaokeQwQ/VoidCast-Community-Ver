//! Facial accents share the eye line and gaze; the accessories are an overlay,
//! never a change to the ball's edge. No emoji font or platform artwork.
use super::super::motion::Expression::*;
use super::{
    band, booth, breaks, calm, fantasy, flight, masks, nature, party, western, Canvas, Face, Pose,
};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

const ICE: u32 = 0xccfff5;
const GOLD: u32 = 0xffdb76;
const MINT: u32 = 0x73f7d8;
const NIGHT: u32 = 0x08162b;

pub(super) fn pose(f: &mut Face) -> f32 {
    let e = f.reaction;
    let a = e.blend;
    let beat = (e.beat * TAU).cos();
    let slide = (e.age * 3.2).sin();
    match e.kind {
        Plain => return 1.,
        Sleep => {
            f.tilt += a * 0.13;
            f.look[1] += a * (0.065 + 0.028 * (e.age * 2.66).cos());
        }
        Yawn => {
            f.tilt -= a * 0.16;
            f.look[1] -= 0.09 * a;
        }
        Wake => {
            let look = (e.age * 5.6).sin();
            f.look[0] += 0.095 * look * a;
            f.tilt -= a * 0.095 * look;
        }
        Curious => {
            f.tilt += a * 0.25;
            f.look[0] += 0.09 * a;
            f.look[1] -= 0.077 * a;
        }
        Wink => {
            f.tilt -= 0.18 * a;
            f.smile = f.smile.max(a * 0.78);
        }
        Sway => {
            f.tilt += 0.22 * a * slide;
            f.look[0] += 0.12 * a * slide;
            f.look[1] += 0.053 * a * beat;
            f.smile = f.smile.max(0.96 * a);
            return 1.;
        }
        Guitar | Keys | Conduct => {
            f.tilt += (if e.kind == Guitar { 0.178 } else { 0.073 }) * a * slide;
            f.look[1] += a * (if e.kind == Keys { 0.016 } else { -0.082 } + beat * 0.036);
            f.smile = f.smile.max(a * (if e.kind == Keys { 0.33 } else { 0.92 }));
            return 1.;
        }
        Sprout | Butterfly | Boat | Rocket | Balloon | Saucer => {
            let t = e.progress;
            let (x, y) = match e.kind {
                Sprout => (-0.108, 0.125 - 0.142 * t),
                Butterfly => (0.10, -0.121 + 0.085 * t),
                Boat => ((t - 0.5) * 0.35, 0.113),
                Rocket => (0.127, 0.11 - 0.293 * t),
                Balloon => (-0.131, 0.10 - 0.23 * t),
                _ => ((t - 0.5) * 0.32, -0.138),
            };
            f.look[0] += a * x;
            f.look[1] += a * y;
            f.tilt += a * (0.037 * slide + x);
            let surprise = matches!(e.kind, Rocket | Saucer);
            f.surprise = f.surprise.max(a * if surprise { 0.79 } else { 0.3 });
            f.smile = f.smile * (1. - a) + a * if surprise { 0. } else { 0.25 + 0.54 * t * t };
            return 1.;
        }
        Spectacles | Flower | Vinyl | Kiss | Panda | Rainbow | Peek | Moustache | Teary => {
            f.tilt += a * 0.091 * slide;
            if matches!(e.kind, Kiss | Peek | Teary | Flower) {
                f.smile = f.smile.max(a * 0.83);
            }
        }
        Headphones | Scratch | Drums => {
            f.tilt += 0.105 * a * slide;
            f.look[1] += a * 0.08 * beat;
            f.smile = f.smile.max(0.87 * a);
            return 1.;
        }
        Cowboy | Whistle => {
            f.tilt += a * slide * 0.085;
            f.look[1] += 0.042 * a * beat;
            f.look[0] += a * 0.025;
        }
        Cocoa => {
            f.look[1] -= 0.082 * a;
            f.tilt *= 1. - a;
        }
        Fireworks | Sticks | Wizard | Umbrella | Planet => {
            f.smile = f.smile.max(a);
            f.look[1] += a * if e.kind == Fireworks {
                -0.08
            } else {
                0.055 * beat
            };
            f.tilt += 0.081 * a * slide;
            return 1.;
        }
        Laugh | Kitten | Stars | Hearts | Blush | Pixel => {
            f.smile = f.smile.max(a);
            f.tilt += 0.09 * a * slide;
        }
        Grit => {
            f.tilt -= 0.055 * a * beat;
        }
        Shades | Orbit | Meter | Bubbles | Lightning => {
            f.look[1] += 0.033 * a * beat;
        }
    }
    1. - a
}

pub(super) fn paint(c: &mut Canvas<'_>, p: Pose, f: Face) {
    let e = f.reaction;
    let (sn, cs) = f.tilt.sin_cos();
    let at = |x: f32, y: f32| {
        let (x, y) = (x + f.look[0], y + f.look[1] - 0.018);
        (
            p.x + p.rx * (x * cs - y * sn),
            p.y + p.ry * (x * sn + y * cs),
        )
    };
    let r = p.rx.min(p.ry);
    let bounce = (p.beat * TAU).cos();
    let bob = (p.age * 4.3).sin();
    let line = |c: &mut Canvas<'_>, x: f32, y: f32, w: f32, h: f32, thick: f32, col: u32| {
        let pts: [_; 9] = std::array::from_fn(|i| {
            let t = i as f32 * 0.25 - 1.;
            at(x + t * w, y + h * (1. - t * t))
        });
        c.path(&pts, r * thick, col);
    };
    let mouth = |c: &mut Canvas<'_>| line(c, 0., 0.21, 0.13, 0.065, 0.06, ICE);
    let eyes = [-0.325, 0.325];

    match e.kind {
        Plain | Sway => {}
        Sleep | Yawn => {
            for x in eyes {
                line(c, x, -0.014, 0.15, 0.064, 0.078, ICE);
            }
            if e.kind == Yawn {
                let h = 0.037 + 0.11 * (e.progress * PI).sin().powi(2);
                c.oval(at(0., 0.29), 0.10 * r, h * r, ICE);
                c.oval(at(0., 0.29), 0.047 * r, (h - 0.052).max(0.) * r, NIGHT);
            } else {
                let h = 0.021 + 0.015 * (p.age * 2.66).sin();
                c.oval(at(0., 0.225), 0.052 * r, h * r, MINT);
                calm::asleep(c, p);
            }
        }
        Wake | Curious => {
            let surprise = e.kind == Wake;
            for x in eyes {
                let h = if surprise {
                    0.185 * (1. - 0.91 * (1. - ((p.age - 0.57) * 10.).abs()).max(0.))
                } else if x > 0. {
                    0.12
                } else {
                    0.21
                };
                c.oval(at(x, 0.), r * 0.108, r * h, ICE);
            }
            if surprise {
                c.oval(at(0., 0.24), r * 0.073, r * 0.086, ICE);
                c.oval(at(0., 0.24), r * 0.03, r * 0.039, NIGHT);
            } else {
                line(c, -0.34, -0.36, 0.115, -0.042, 0.054, MINT);
                c.stroke(at(-0.065, 0.23), at(0.072, 0.19), r * 0.05, ICE);
            }
        }
        Wink => {
            c.stroke(at(-0.322, -0.104), at(-0.322, 0.104), 0.185 * r, ICE);
            c.path(
                &[at(0.446, -0.116), at(0.205, -0.018), at(0.446, 0.052)],
                0.084 * r,
                ICE,
            );
            mouth(c);
        }
        Grit => {
            for dir in [-1., 1.] {
                c.stroke(
                    at(dir * 0.474, -0.089),
                    at(dir * 0.211, 0.015),
                    r * 0.106,
                    ICE,
                );
            }
            line(c, 0., 0.243, 0.115, -0.046, 0.054, MINT);
        }
        Laugh | Kitten => {
            for dir in [-1., 1.] {
                c.path(
                    &[
                        at(dir * 0.47, -0.14),
                        at(dir * 0.207, -0.012),
                        at(dir * 0.47, 0.075),
                    ],
                    0.085 * r,
                    ICE,
                );
            }
            if e.kind == Laugh {
                let h = 0.14 + 0.025 * bob;
                c.oval(at(0., 0.24), r * 0.15, r * h, ICE);
                c.oval(at(0., 0.24), r * 0.105, r * (h - 0.036), NIGHT);
                c.oval(at(0., 0.29), r * 0.068, r * 0.036, 0xff99ac);
            } else {
                for dir in [-1., 1.] {
                    line(c, dir * 0.092, 0.17, 0.092, 0.075, 0.056, ICE);
                    for y in [0.125, 0.236] {
                        c.stroke(
                            at(dir * 0.467, y),
                            at(dir * 0.684, y + (y - 0.19) * 0.72),
                            0.038 * r,
                            0xffb6cf,
                        );
                    }
                }
            }
        }
        Cowboy | Whistle => {
            for x in eyes {
                if e.kind == Cowboy {
                    line(c, x, 0.012, 0.126, -0.062, 0.078, ICE);
                } else {
                    line(c, x, -0.04, 0.13, 0.056, 0.069, ICE);
                }
            }
            let open = 0.07 + 0.018 * bob + 0.01 * bounce;
            let lip = at(0.04, 0.23);
            c.oval(lip, r * 0.087, r * open, ICE);
            c.oval(lip, r * 0.046, r * (open - 0.034), NIGHT);
            if e.kind == Cowboy {
                western::paint(c, p);
            } else {
                for delay in [0., 0.5] {
                    let t = (p.age * 0.76 + delay).fract();
                    let s = 0.095 * (PI * t).sin().sqrt();
                    let note = at(0.35 + 0.50 * t, 0.37 - 0.33 * t);
                    let tip = at(0.38 + 0.50 * t, 0.37 - 0.33 * t - 2.2 * s);
                    c.stroke(note, tip, 0.56 * r * s, GOLD);
                    c.stroke(
                        tip,
                        (tip.0 + 1.1 * s * r, tip.1 + 0.73 * s * r),
                        s * r * 0.64,
                        GOLD,
                    );
                    c.oval((note.0 - 0.52 * s * r, note.1), s * r, s * r * 0.8, GOLD);
                }
            }
        }
        Stars | Hearts => {
            let size = r * (0.213 + 0.047 * p.pulse);
            for x in eyes {
                let center = at(x, 0.);
                if e.kind == Stars {
                    c.glow(center, 1.8 * size, GOLD, 0.4);
                    c.star(center, size, size * 0.51, 5, -FRAC_PI_2 + 0.21 * bob, GOLD);
                    c.star(center, size * 0.46, size * 0.19, 4, 0., 0xfff9db);
                } else {
                    masks::heart(c, center, size);
                }
            }
            mouth(c);
        }
        Shades => {
            c.stroke(at(-0.664, -0.142), at(0.664, -0.142), 0.071 * r, MINT);
            for s in [-1., 1.] {
                let lens = [
                    at(s * 0.059, -0.122),
                    at(s * 0.599, -0.122),
                    at(s * 0.53, 0.123),
                    at(s * 0.429, 0.170),
                    at(s * 0.184, 0.14),
                    at(s * 0.092, 0.03),
                ];
                c.poly(&lens, 0x17354e);
                c.path(&lens, 0.043 * r, MINT);
                c.stroke(at(s * 0.21, -0.04), at(s * 0.299, 0.053), 0.053 * r, ICE);
                c.stroke(at(s * 0.332, -0.073), at(s * 0.43, 0.021), 0.033 * r, ICE);
            }
            line(c, 0.048, 0.258, 0.128, 0.055, 0.055, ICE);
        }
        Meter => {
            for x in eyes {
                for i in -1..=1 {
                    let v = i as f32;
                    let h = 0.053
                        + 0.122 * (0.55 + 0.45 * (p.beat * TAU + 1.87 * v).cos())
                        + 0.031 * p.pulse;
                    let color = [0x58efcd, ICE, 0x69ceff][(i + 1) as usize];
                    c.stroke(
                        at(x + v * 0.142, -0.062 - h),
                        at(x + v * 0.142, -0.062 + h),
                        0.076 * r,
                        color,
                    );
                }
            }
            mouth(c);
        }
        Orbit => {
            for x in eyes {
                let pts: [_; 25] = std::array::from_fn(|i| {
                    let t = i as f32 / 24.;
                    let angle = t * TAU * 1.48 + p.age * 4.85;
                    let rad = 0.019 + t * 0.2;
                    at(x + angle.cos() * rad, angle.sin() * rad)
                });
                c.path(&pts, 0.055 * r, ICE);
            }
            line(c, 0., 0.257, 0.12, 0.05 * bob, 0.064, MINT);
        }
        Pixel => {
            let cell = |c: &mut Canvas<'_>, x: f32, y: f32, ink| {
                c.poly(
                    &[
                        at(x - 0.057, y - 0.057),
                        at(x + 0.057, y - 0.057),
                        at(x + 0.057, y + 0.057),
                        at(x - 0.057, y + 0.057),
                    ],
                    ink,
                );
            };
            for s in [-1., 1.] {
                for j in -1..=1 {
                    cell(c, s * 0.354, j as f32 * 0.108 - 0.103, ICE);
                }
                cell(c, s * 0.214, 0.20, MINT);
                cell(c, s * 0.107, 0.304, MINT);
            }
            cell(c, 0., 0.304, MINT);
        }
        Lightning => {
            for (x, tint) in [(-0.314, 0xffcd59), (0.314, 0x6df3fd)] {
                let k = 1. + 0.084 * bounce;
                let pt = |u: f32, v: f32| at(x + u * k, v * k - 0.04);
                c.glow(at(x, 0.), 0.305 * r, tint, 0.24);
                c.poly(
                    &[
                        pt(0.025, -0.222),
                        pt(0.163, -0.222),
                        pt(0.038, -0.046),
                        pt(0.183, -0.046),
                        pt(-0.12, 0.255),
                        pt(-0.044, 0.042),
                        pt(-0.164, 0.042),
                    ],
                    tint,
                );
            }
            mouth(c);
        }
        Blush => {
            for s in [-1., 1.] {
                line(c, 0.31 * s, -0.012, 0.119, 0.043, 0.082, ICE);
                for i in 0..3 {
                    let x = s * (0.42 + i as f32 * 0.08);
                    c.stroke(at(x, 0.119), at(x - 0.054, 0.204), r * 0.032, 0xff9eb6);
                }
            }
            line(c, 0., 0.227, 0.088, 0.029, 0.042, MINT);
        }
        Bubbles => {
            for x in eyes {
                c.disk(at(x, -0.018), 0.162 * r, 0x91ecec);
                c.disk(at(x, -0.018), 0.128 * r, NIGHT);
                c.disk(at(x - 0.041, -0.079), 0.051 * r, ICE);
            }
            let k = 0.05 + 0.104 * (p.age * 3.65).sin().abs();
            c.disk(at(0., 0.293), k * r, 0xff8fc5);
            c.disk(at(-k * 0.28, 0.293 - k * 0.41), k * 0.24 * r, 0xffedfb);
        }
        Guitar => band::guitar(c, p),
        Keys => band::keys(c, p),
        Conduct => band::conduct(c, p),
        Sprout => nature::sprout(c, p),
        Butterfly => nature::butterfly(c, p),
        Boat => nature::boat(c, p),
        Rocket => flight::rocket(c, p),
        Balloon => flight::balloon(c, p),
        Saucer => flight::saucer(c, p),
        Spectacles | Flower | Vinyl | Kiss | Panda | Rainbow | Peek | Moustache | Teary => {
            masks::paint(c, p, e.kind, at)
        }
        Planet => fantasy::planet(c, p),
        Wizard => fantasy::wizard(c, p),
        Drums => booth::drums(c, p),
        Scratch => {
            calm::cans(c, p);
            booth::scratch(c, p);
        }
        Cocoa => {
            for x in eyes {
                line(c, x, -0.022, 0.125, 0.067, 0.084, ICE);
            }
            breaks::cocoa(c, p);
        }
        Umbrella => breaks::umbrella(c, p),
        Headphones => calm::cans(c, p),
        Sticks => party::sticks(c, p),
        Fireworks => party::fireworks(c, p),
    }
}
