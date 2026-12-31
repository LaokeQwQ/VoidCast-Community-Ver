//! Props for a short break. Keep the cup, hands and rain separate from
//! the silhouette; none of the props alters the underlying ball.
use super::{Canvas, Pose};
use std::f32::consts::{PI, TAU};

const INK: u32 = 0x091928;
const MINT: u32 = 0x9ef5e5;

fn mitten(c: &mut Canvas<'_>, x: f32, y: f32, side: f32) {
    let at = |u: f32, v: f32| (x + side * u, y + v);
    c.oval(at(0., 0.), 0.074, 0.067, INK);
    c.oval(at(0., 0.), 0.063, 0.055, 0x43b6b1);
    c.oval(at(0., -0.009), 0.061, 0.043, MINT);
    c.stroke(at(0.017, 0.015), at(0.052, 0.011), 0.008, 0x469b9c);
    c.stroke(at(-0.006, -0.008), at(-0.043, -0.035), 0.053, 0x286e77);
    c.stroke(at(-0.001, -0.015), at(-0.042, -0.04), 0.042, 0xcefff6);
}

pub(super) fn cocoa(c: &mut Canvas<'_>, p: Pose) {
    let x = p.x + 0.008 * (2.1 * p.age).sin();
    let lift = (PI * p.progress).sin().powi(4);
    let y = (p.y + 0.55 * p.ry).min(0.753) - 0.050 * lift;
    let at = |u: f32, v: f32| (x + u, y + v);
    // Two little rising curls between the eyes, not attached to the rim.
    let steam_space = (y - p.y - 0.09).clamp(0., 0.098);
    for (i, side) in [-1., 1.].into_iter().enumerate() {
        if steam_space < 0.016 {
            break;
        }
        let wave = TAU * (0.58 * p.age + 0.32 * i as f32);
        let steam: [_; 9] = std::array::from_fn(|j| {
            let t = j as f32 / 8.;
            let curl = (0.034 + 0.014 * t) * side + 0.013 * (TAU * t - wave).sin();
            at(curl, -0.060 - steam_space * (0.86 + 0.14 * wave.cos()) * t)
        });
        c.path(&steam, 0.014, 0xc1e7ef);
        c.path(&steam[0..4], 0.009, 0xfff9e7);
    }
    // Glazed terracotta mug, dark hot chocolate and a tiny foam swirl.
    let handle: [_; 13] = std::array::from_fn(|i| {
        let a = PI * i as f32 / 12.;
        at(0.122 + 0.112 * a.sin(), 0.074 - 0.055 * a.cos())
    });
    c.path(&handle, 0.052, INK);
    c.path(&handle, 0.031, 0xffae69);
    c.stroke(at(-0.055, 0.092), at(0.055, 0.092), 0.187, INK);
    c.stroke(at(-0.055, 0.091), at(0.055, 0.091), 0.165, 0xb9484a);
    c.stroke(at(-0.061, 0.074), at(0.061, 0.074), 0.153, 0xff8058);
    c.oval(at(0., 0.), 0.154, 0.046, INK);
    c.oval(at(0., 0.), 0.144, 0.037, 0xffedce);
    c.oval(at(0., 0.004), 0.119, 0.025, 0x713b37);
    c.stroke(at(-0.062, 0.006), at(-0.015, 0.001), 0.012, 0xffd396);
    c.star(at(0., 0.093), 0.045, 0.024, 5, -0.5 * PI + 0.09, 0xfff4c9);
    for side in [-1., 1.] {
        mitten(c, x + side * 0.134, y + 0.098, side);
    }
}

pub(super) fn umbrella(c: &mut Canvas<'_>, p: Pose) {
    // Rain travels down a few narrow lanes. Neither the eyes nor the
    // centre of the sphere are under a stream of bright particles.
    for (i, lane) in [0.103, 0.204, 0.351, 0.889, 0.153, 0.277, 0.946, 0.096]
        .into_iter()
        .enumerate()
    {
        let t = (p.age * (0.72 + i as f32 * 0.063) + i as f32 * 0.33).fract();
        let run = if lane > 0.25 && lane < 0.5 {
            0.21
        } else {
            0.76
        };
        let size = (6. * t.min(1. - t)).min(1.);
        if size < 0.1 {
            continue;
        }
        let x = lane - 0.039 * t;
        let y = 0.05 + t * run;
        let end = (x - 0.014 * size, y + 0.052 * size);
        c.stroke((x, y), end, 0.025 * size, 0x15345d);
        c.stroke((x, y), end, 0.014 * size, 0x84eaff);
    }
    let sway = (2.07 * p.age).sin();
    let x = (p.x + 0.156 + 0.022 * sway).clamp(0.609, 0.674);
    let top = (p.y - p.ry - 0.108).clamp(0.079, 0.242);
    let width = 0.281;
    // The canopy folds slightly when the jump brings it near the ceiling.
    let h = (p.y - top - 0.106).clamp(0.091, 0.19);
    let canopy = |u: f32, v: f32| (x + u * width, top + h * v - u * 0.027);
    let hand = (
        (p.x + p.rx * 0.89).clamp(0.757, 0.815),
        (p.y + 0.083).clamp(0.412, 0.762),
    );
    let grip = (hand.0 + 0.022, hand.1 + 0.105);
    let post = [canopy(0., 0.), hand, grip];
    c.path(&post, 0.038, INK);
    c.path(&post, 0.019, 0xc1eaff);
    let hook: [_; 11] = std::array::from_fn(|i| {
        let a = PI * i as f32 / 10.;
        (grip.0 - 0.041 * (1. - a.cos()), grip.1 + 0.041 * a.sin())
    });
    c.path(&hook, 0.049, INK);
    c.path(&hook, 0.028, 0xffbf57);
    c.stroke(canopy(0., 0.), (x - 0.005, top - 0.029), 0.027, 0xffc45a);
    // Five fabric panels share the same crown and scalloped lower rim.
    for (i, color) in [0xd95777, 0xff8b62, 0xffce65, 0x48d5c2, 0x547ee4]
        .into_iter()
        .enumerate()
    {
        let a = -1. + i as f32 * 0.4;
        let seam = |u: f32, t: f32| canopy(u * (0.5 * PI * t).sin(), 1. - (0.5 * PI * t).cos());
        let panel: [_; 24] = std::array::from_fn(|j| match j {
            0..=8 => seam(a, j as f32 * 0.125),
            9..=16 => {
                let t = (j - 8) as f32 * 0.125;
                canopy(a + 0.4 * t, 1. - 0.54 * t * (1. - t))
            }
            _ => seam(a + 0.4, (24 - j) as f32 * 0.125),
        });
        c.poly(&panel, color);
        c.path(&panel[8..=16], 0.013, INK);
        if i == 0 {
            c.path(&panel[..=8], 0.009, 0xffc3b4);
        }
    }
    mitten(c, hand.0, hand.1, 1.);
}
