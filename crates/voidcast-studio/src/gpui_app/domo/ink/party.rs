use super::{Canvas, Pose};
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) fn sticks(c: &mut Canvas<'_>, p: Pose) {
    const INK: u32 = 0x071927;
    let phase = p.beat * TAU;
    let sway = (p.age * 3.7).sin();
    for (side, neon, core) in [(-1., 0xff58d4, 0xffe7fb), (1., 0x29fccf, 0xdffff8)] {
        // Both wrists lift on the downbeat, with the free arm trailing a little.
        let beat = phase + 0.38 * side;
        let push = 0.35 * (1. + beat.cos()) + 0.30 * p.pulse;
        let reach = (0.051 + p.rx * 0.74 + 0.016 * push).clamp(0.263, 0.352);
        let x = (p.x + side * reach + 0.017 * sway).clamp(0.141, 0.859);
        let y = (0.637 + 0.68 * (p.y - 0.50) - 0.117 * push + 0.035 * side * (phase + 0.23).sin())
            .clamp(0.415, 0.814);
        let length = 0.290 + 0.022 * push;
        // Compute the swing in the available space before rotating the entire
        // prop. The fist follows the grip, even when the head is at the apex.
        let outward = (x.min(1. - x) - 0.107).min(0.105);
        let arc = 0.5 + 0.5 * (beat + side * 0.64 + 0.58 * sway).sin();
        let lean = (arc * (outward + 0.115) - 0.115) / length;
        let up = (1. - lean * lean).sqrt();
        let at = |across: f32, along: f32| {
            (
                x + side * (across * up + along * lean),
                y + across * lean - along * up,
            )
        };
        let tip = at(0., length);
        let base = at(0., 0.078);
        let foot = at(0., -0.097);
        let intensity = 0.24 + push * 0.20;
        c.glow(tip, 0.072, neon, intensity);
        c.glow(at(0., 0.19), 0.084, neon, intensity);
        c.stroke(foot, tip, 0.076, INK);
        c.stroke(foot, base, 0.052, 0x395068);
        c.stroke(at(-0.019, -0.093), at(0.019, -0.093), 0.018, neon);
        c.stroke(base, tip, 0.058, neon);
        c.stroke(at(-0.003, 0.096), at(-0.003, length - 0.004), 0.029, core);
        c.stroke(at(-0.030, 0.081), at(0.030, 0.081), 0.018, INK);
        c.stroke(at(-0.025, 0.072), at(0.025, 0.072), 0.012, core);

        // A dark keyline and one folded thumb stay legible at badge scale.
        c.stroke(at(-0.017, 0.), at(0.015, 0.), 0.139, INK);
        c.stroke(at(-0.017, 0.), at(0.015, 0.), 0.114, 0x42bfb3);
        c.stroke(at(-0.017, 0.008), at(0.015, 0.008), 0.094, 0xa2f6e7);
        c.stroke(at(-0.035, 0.032), at(0.012, 0.032), 0.018, 0xdbfff8);
        c.stroke(at(0.021, 0.002), at(0.058, 0.002), 0.010, 0x409a9a);
        c.stroke(at(-0.032, -0.009), at(0.007, 0.014), 0.054, 0x19696c);
        c.stroke(at(-0.037, -0.004), at(0.005, 0.018), 0.044, 0xc8fff3);
    }
}

pub(super) fn fireworks(c: &mut Canvas<'_>, p: Pose) {
    // Three short launches, not a full-frame flash. The middle bloom stays
    // above the eyes, including during a jump.
    for (start, x, y, radius, tint, light, count) in [
        (0., 0.196, 0.224, 0.141, 0xffb844, 0xfff2bc, 10),
        (0.205, 0.806, 0.194, 0.139, 0x44eec7, 0xcbfff8, 10),
        (0.425, 0.5, 0.138, 0.084, 0xff73bb, 0xffe1f2, 8),
    ] {
        let t = (p.progress - start) / 0.575;
        if !(0.0..1.0).contains(&t) {
            continue;
        }
        let height = if count == 8 {
            ((p.y - p.ry * 0.42 - y - 0.025) / 1.36).clamp(0.018, radius)
        } else {
            radius
        };
        if t < 0.15 {
            let k = 1. - t / 0.15;
            let at = |s: f32| (x + (x - 0.5) * s * 0.18, y + height * 1.55 * s * s);
            c.stroke(at(k), at((k + 0.22).min(1.)), 0.009, tint);
            c.glow(at(k), 0.035, tint, 0.44);
            c.disk(at(k), 0.013, light);
            continue;
        }
        let age = (t - 0.15) / 0.85;
        let fade = (1. - age * age).clamp(0., 1.);
        c.glow((x, y), radius * 0.78, tint, 0.45 * fade * fade);
        if age < 0.36 {
            let flare = 1. - age / 0.36;
            c.star((x, y), 0.031 * flare, 0.008 * flare, 4, -FRAC_PI_2, light);
        }
        for i in 0..count {
            let a = TAU * i as f32 / count as f32 + start * 4. + 0.22;
            let (sin, cos) = a.sin_cos();
            let speed = if i % 2 == 0 { 1. } else { 0.72 };
            let at = |s: f32| {
                let r = (1. - (1. - s).powi(3)) * speed;
                (x + radius * cos * r, y + height * (sin * r + 0.36 * s * s))
            };
            let head = at(age);
            let tail = (age - 0.055 - fade * 0.17).max(0.);
            let mid = at((tail + age) * 0.5);
            c.stroke(at(tail), mid, 0.010 * fade, tint);
            c.stroke(mid, head, 0.016 * fade, tint);
            c.glow(head, 0.029, tint, 0.46 * fade);
            if i % 3 == 0 {
                c.star(head, 0.027 * fade, 0.009 * fade, 4, a + age, light);
            } else {
                c.disk(head, 0.014 * fade, light);
            }
        }
    }
}
