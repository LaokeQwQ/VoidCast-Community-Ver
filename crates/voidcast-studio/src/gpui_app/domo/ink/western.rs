//! A stitched, pinched felt hat and two silent, drifting quavers.
use super::{Canvas, Pose};
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) fn paint(c: &mut Canvas<'_>, p: Pose) {
    let beat = (p.beat * TAU).cos();
    let w = (p.rx * 1.13).clamp(0.285, 0.392);
    let x = (p.x - 0.033).clamp(w + 0.039, 0.951 - w);
    let brim = (p.y - p.ry * 0.56).max(0.133);
    // At the apex of a jump, shorten the crown rather than covering the eyes.
    let h = (w * 0.76).min(brim - 0.032);
    let tilt = -0.063 + 0.033 * (p.age * 3.4).sin() - 0.013 * beat;
    let pt = |u: f32, v: f32| (x + u * w, brim + (v + u * tilt) * h);
    let outline = 0x281624;

    // Rear folds show through between the crown and the upturned tips.
    c.poly(
        &[
            pt(-0.98, -0.44),
            pt(-0.63, -0.32),
            pt(0.57, -0.31),
            pt(0.98, -0.48),
            pt(0.69, -0.05),
            pt(-0.67, -0.05),
        ],
        0x73351f,
    );
    let crown = [
        pt(-0.65, -0.09),
        pt(-0.50, -0.78),
        pt(-0.43, -0.90),
        pt(-0.32, -0.93),
        pt(-0.09, -0.82),
        pt(0.04, -0.83),
        pt(0.27, -0.92),
        pt(0.39, -0.89),
        pt(0.46, -0.79),
        pt(0.62, -0.11),
    ];
    c.path(&crown, 0.039 * w, outline);
    c.poly(&crown, 0xba6035);
    c.poly(
        &[
            pt(-0.47, -0.79),
            pt(-0.35, -0.885),
            pt(-0.09, -0.79),
            pt(0.04, -0.80),
            pt(0.28, -0.885),
            pt(0.40, -0.81),
            pt(0.25, -0.72),
            pt(-0.14, -0.68),
        ],
        0x773523,
    );
    c.poly(
        &[
            pt(0.35, -0.86),
            pt(0.46, -0.79),
            pt(0.59, -0.23),
            pt(0.19, -0.21),
            pt(0.27, -0.53),
        ],
        0x883c27,
    );
    c.path(&crown[1..9], 0.027 * w, 0xffbb67);
    c.stroke(pt(-0.44, -0.53), pt(-0.40, -0.68), 0.046 * w, 0xe68c49);
    c.poly(
        &[
            pt(-0.56, -0.43),
            pt(-0.22, -0.37),
            pt(0.23, -0.37),
            pt(0.54, -0.43),
            pt(0.62, -0.12),
            pt(-0.62, -0.12),
        ],
        0x431e23,
    );
    c.path(
        &[
            pt(-0.54, -0.37),
            pt(-0.22, -0.31),
            pt(0.25, -0.31),
            pt(0.54, -0.37),
        ],
        0.022 * w,
        0xf79848,
    );

    let lip = [
        pt(-0.98, -0.44),
        pt(-0.85, -0.32),
        pt(-0.64, -0.22),
        pt(-0.22, -0.15),
        pt(0.20, -0.15),
        pt(0.59, -0.23),
        pt(0.83, -0.35),
        pt(0.98, -0.48),
    ];
    let under = [
        lip[7],
        pt(0.91, -0.22),
        pt(0.77, -0.069),
        pt(0.51, 0.021),
        pt(0.16, 0.056),
        pt(-0.23, 0.05),
        pt(-0.58, 0.016),
        pt(-0.82, -0.084),
        pt(-0.94, -0.24),
        lip[0],
    ];
    c.path(&under, w * 0.052, outline);
    c.poly(
        &[
            lip[0], lip[1], lip[2], lip[3], lip[4], lip[5], lip[6], lip[7], under[1], under[2],
            under[3], under[4], under[5], under[6], under[7], under[8],
        ],
        0x994022,
    );
    c.path(&lip, w * 0.058, 0xe77c32);
    c.path(&lip, w * 0.028, 0xffc879);

    let badge = pt(-0.037, -0.257);
    let r = (0.152 * w).min(h * 0.285);
    c.disk(badge, r * 1.16, outline);
    c.star(badge, r, 0.52 * r, 5, -FRAC_PI_2, 0xffca49);
    c.disk(badge, r * 0.26, 0xfff7b6);

    // A note forms at the cheek, glides past the brim, then shrinks away.
    for shift in [0., 0.5] {
        let t = (p.age * 0.62 + shift).fract();
        let scale = (t * 6.).min(1.).min((1. - t) * 5.) * (0.94 + 0.06 * p.pulse);
        if scale < 0.04 {
            continue;
        }
        let start = p.x + p.rx * 0.66;
        let nx = start + (0.875 - start) * (1. - (1. - t).powi(3)) + 0.012 * (TAU * t).sin();
        let ny = p.y + 0.23 * p.ry - t * (1.22 * p.ry + 0.078) + 0.008 * beat;
        let head = (nx.min(0.879), ny.max(0.145));
        let at = |a: f32, b: f32| (head.0 + a * scale, head.1 + b * scale);
        let stem = [at(0.020, -0.002), at(0.033, -0.092), at(0.064, -0.060)];
        c.glow(head, 0.087 * scale, 0xffbb38, 0.24);
        c.path(&stem, 0.036 * scale, outline);
        c.oval(head, 0.046 * scale, 0.035 * scale, outline);
        c.path(&stem, 0.021 * scale, 0xffcf50);
        c.oval(head, 0.035 * scale, 0.023 * scale, 0xffdf64);
        c.disk(at(-0.011, -0.005), 0.009 * scale, 0xfff8c0);
    }
}
