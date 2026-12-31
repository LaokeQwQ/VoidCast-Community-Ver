//! Quiet moments and cueing a beat. Normalized, transparent portrait overlays.
use super::{Canvas, Pose};
use std::f32::consts::{PI, TAU};

pub(super) fn asleep(c: &mut Canvas<'_>, p: Pose) {
    let drift = (1.65 * p.age).sin();
    let horizon = (0.28 * (p.y - 0.5)).max(-0.014);
    let moon = (0.177, 0.166 + horizon + 0.011 * drift);
    c.glow(moon, 0.13, 0xffbe57, 0.28);
    // A real cutout, not a dark disc over the face: the crescent also
    // reads correctly when it is composited onto a light toolbar.
    let outline: [_; 33] = std::array::from_fn(|i| {
        let (cx, cy, r, angle) = if i <= 20 {
            (0., 0., 1., 0.547 + 3.98 * i as f32 / 20.)
        } else {
            (0.55, -0.38, 0.95, -2.455 - 2.584 * (i - 20) as f32 / 13.)
        };
        let (s, co) = angle.sin_cos();
        (moon.0 + 0.09 * (cx + r * co), moon.1 + 0.09 * (cy + r * s))
    });
    c.poly(&outline, 0xffd284);
    c.path(&outline[5..15], 0.009, 0xfff2bd);
    for (x, y, size, offset) in [
        (0.27, 0.093, 0.032, 0.),
        (0.089, 0.306, 0.019, 2.1),
        (0.721, 0.108, 0.022, 3.6),
    ] {
        let light = 0.87 + 0.13 * (2.2 * p.age + offset).sin();
        let r = size * light;
        c.star((x, y + horizon), r, 0.33 * r, 4, 0., 0xffeca1);
    }
    // Keep both glyphs well clear of the silhouette. They rise in turn,
    // shrinking to zero at the loop boundary rather than teleporting.
    for delay in [0., 0.5] {
        let t = (p.age * 0.254 + delay).fract();
        let fade = (t.min(1. - t) * 7.).min(1.);
        if fade < 0.12 {
            continue;
        }
        let x = 0.812 + 0.084 * t + 0.007 * (TAU * t).sin();
        let y = 0.262 - 0.17 * t + horizon;
        let s = (0.029 + 0.014 * t) * fade;
        let z = [
            (x - s, y - s * 0.91),
            (x + s * 0.84, y - s * 1.11),
            (x - s * 0.84, y + s * 1.11),
            (x + s, y + s * 0.91),
        ];
        c.path(&z, 0.89 * s, 0x193651);
        c.path(&z, 0.55 * s, 0xaefff0);
    }
}

pub(super) fn cans(c: &mut Canvas<'_>, p: Pose) {
    let y = p.y + p.ry * 0.08;
    let left = (p.x - p.rx - 0.007).max(0.103);
    let right = (p.x + p.rx + 0.007).min(0.897);
    let top = (p.y - p.ry - 0.04).max(0.064);
    // Fit the band to the current head, including a squashed landing.
    let band: [_; 25] = std::array::from_fn(|i| {
        let (s, co) = (PI * i as f32 / 24.).sin_cos();
        (left + (right - left) * (0.5 - 0.5 * co), y - (y - top) * s)
    });
    c.path(&band, 0.066, 0x0d183e);
    c.path(&band, 0.047, 0x6d5be3);
    let trim = band.map(|(x, y)| (x, y - 0.011));
    c.path(&trim[3..22], 0.014, 0xb4caff);
    for (x, dir) in [(left, -1.), (right, 1.)] {
        let pad = |dy| (x, y + dy);
        c.stroke(pad(-0.059), pad(0.059), 0.147, 0x0a1331);
        c.stroke(pad(-0.055), pad(0.055), 0.124, 0x7762e5);
        c.stroke(pad(-0.054), pad(0.053), 0.101, 0x182c53);
        c.stroke(
            (x + dir * 0.06, y - 0.036),
            (x + dir * 0.06, y + 0.036),
            0.011,
            0x7edcfc,
        );
        for (i, color) in [0x6cfce4, 0xbafaff, 0xc4a0ff].into_iter().enumerate() {
            let u = x + (i as f32 - 1.) * 0.028 * dir;
            let swing = 0.5 + 0.5 * (TAU * p.beat - 1.15 * i as f32).cos();
            let bar = 0.008 + (0.012 + 0.026 * p.pulse) * swing + if i == 1 { 0.015 } else { 0. };
            c.stroke((u, y - bar), (u, y + bar), 0.017, color);
        }
    }
}
