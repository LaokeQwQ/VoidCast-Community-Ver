use super::{Canvas, Pose};

const INK: u32 = 0x071522;
const MINT: u32 = 0x9ff5e5;

pub(super) fn drums(c: &mut Canvas<'_>, p: Pose) {
    let rim = (0.769 + 0.18 * (p.y - 0.32)).clamp(0.764, 0.826);
    let roll = (p.age * 5.5).cos();
    for (side, offset, shell, stripe) in
        [(-1., 0., 0xc4476e, 0xff8d9c), (1., 0.5, 0x2863ac, 0x61c8ff)]
    {
        // The off hand answers on the eighth. Let the stick rebound fast,
        // hang, then snap back to the skin. Alternate the stronger accent.
        let t = (p.beat + offset).fract();
        let lift = (4. * t * (1. - t) * (1.18 - 0.40 * t)).clamp(0., 1.);
        let hit = (1. - 5.5 * t).max(0.);
        let x = 0.5 + side * 0.264;
        let y = rim + hit * 0.009 - side * 0.008;
        let at = |a: f32, b: f32| (x + side * a, y + b);
        c.oval(at(0., 0.084), 0.157, 0.041, INK);
        c.oval(at(0., 0.082), 0.144, 0.032, 0x78aabc);
        c.poly(
            &[
                at(-0.156, 0.),
                at(0.156, 0.),
                at(0.156, 0.083),
                at(-0.156, 0.083),
            ],
            INK,
        );
        c.oval(at(0., 0.071), 0.141, 0.031, shell);
        c.poly(
            &[
                at(-0.141, 0.),
                at(0.141, 0.),
                at(0.141, 0.072),
                at(-0.141, 0.072),
            ],
            shell,
        );
        c.stroke(at(-0.086, 0.066), at(0.086, 0.066), 0.025, stripe);
        for a in [-0.106, 0., 0.106] {
            let b = if a == 0. { 0.093 } else { 0.08 };
            c.stroke(at(a, 0.025), at(a, b), 0.024, INK);
            c.stroke(at(a, 0.025), at(a, b), 0.013, 0xffecb1);
        }
        c.oval(at(0., 0.), 0.164, 0.057, INK);
        c.oval(at(0., 0.), 0.152, 0.045, 0x74b3c3);
        c.oval(at(0., -0.006), 0.139, 0.034, 0xffeed1);
        let wrist = at(0.101 + 0.021 * lift, -0.123 - 0.073 * lift);
        let tip = at(
            -0.026 + lift * 0.045,
            -0.017 - lift * (0.339 + 0.032 * side * roll),
        );
        let butt = (
            wrist.0 + (wrist.0 - tip.0) * 0.23,
            wrist.1 + (wrist.1 - tip.1) * 0.23,
        );
        if hit > 0. {
            c.glow(at(-0.025, -0.015), 0.105, 0xffbf4b, 0.78 * hit);
            for a in [-0.08, 0., 0.08] {
                let ray = |r: f32| at(-0.025 + a * r, -0.023 + (a.abs() - 0.175) * r);
                c.stroke(
                    ray(0.75 - hit * 0.42),
                    ray(1.1 - hit * 0.42),
                    0.018 * hit,
                    0xffcd5b,
                );
            }
        }
        c.stroke(butt, tip, 0.047, INK);
        c.stroke(butt, tip, 0.027, 0xf9bd69);
        c.disk(tip, 0.035, INK);
        c.disk(tip, 0.023, 0xffedb4);
        c.disk(wrist, 0.067, INK);
        c.disk(wrist, 0.054, 0x409f99);
        c.disk((wrist.0, wrist.1 - 0.008), 0.045, MINT);
        let thumb = (wrist.0 - side * 0.042, wrist.1 - 0.018);
        c.stroke(wrist, thumb, 0.048, 0x317c80);
        c.stroke((wrist.0, wrist.1 - 0.012), thumb, 0.034, 0xe5fff9);
    }
}

pub(super) fn scratch(c: &mut Canvas<'_>, p: Pose) {
    let y = (0.81 + 0.12 * (p.y - 0.5)).clamp(0.777, 0.838);
    let swipe = (p.age * 8.1).sin();
    let cross = (p.age * 4.2).sin();
    c.stroke((0.17, y), (0.83, y), 0.25, INK);
    c.stroke((0.17, y), (0.83, y), 0.221, 0x436076);
    c.stroke((0.17, y - 0.012), (0.83, y - 0.012), 0.191, 0x172c3c);
    for (side, label) in [(-1., 0xff609a), (1., 0x48efd0)] {
        let x = 0.5 + side * 0.263;
        let at = |a: f32, b: f32| (x + side * a, y + b);
        // Keep the centre pin visible under the hand. Each disc rocks with
        // its fingers, while the other disc coasts through the mix.
        let weight = 0.5 + 0.5 * side * cross;
        let angle = 1.3 * p.age + weight * swipe * 1.15;
        let (s, k) = angle.sin_cos();
        c.oval(at(0., 0.), 0.164, 0.109, INK);
        c.oval(at(0., -0.007), 0.154, 0.097, 0x97b6c8);
        c.oval(at(0., -0.008), 0.141, 0.089, 0x080d1a);
        c.oval(at(0., -0.008), 0.112, 0.07, 0x304151);
        c.oval(at(0., -0.008), 0.104, 0.062, 0x080d1a);
        c.oval(at(0., -0.008), 0.059, 0.039, label);
        c.disk(at(0., -0.008), 0.012, INK);
        c.stroke(
            at(0.086 * k, 0.053 * s - 0.008),
            at(0.129 * k, 0.081 * s - 0.008),
            0.014,
            0xf1f7ff,
        );
        let u = 0.041 + weight * swipe * 0.072;
        let v = -0.099 - (1. - weight) * 0.049 - u * u * 2.;
        let palm = at(u, v);
        c.oval(palm, 0.072, 0.06, INK);
        for du in [-0.035, 0., 0.035] {
            c.stroke(at(u + du, v), at(u + du - 0.01, v + 0.054), 0.046, INK);
        }
        for du in [-0.035, 0., 0.035] {
            c.stroke(at(u + du, v), at(u + du - 0.01, v + 0.054), 0.031, MINT);
        }
        c.oval(palm, 0.06, 0.046, MINT);
        c.oval(at(u, v - 0.017), 0.034, 0.012, 0xdcfff7);
        c.disk((0.5 + side * 0.045, y - 0.049), 0.026, INK);
        c.disk(
            (0.5 + side * 0.045, y - 0.049),
            0.016 + p.pulse * 0.005,
            label,
        );
    }
    c.stroke((0.434, y + 0.044), (0.566, y + 0.044), 0.032, INK);
    c.stroke((0.434, y + 0.044), (0.566, y + 0.044), 0.009, 0x7da1b6);
    let fader = 0.5 + 0.056 * cross;
    c.stroke((fader, y + 0.026), (fader, y + 0.062), 0.037, 0xffdb78);
}
