//! Ordered HDR software renderer. Matched to ordered_fx.wgsl. Unaffected
//! layers are evaluated directly; an affected source is evaluated just once.
use super::*;
use plan::Plan;
use std::ops::Range;

type Texel = [f32; 4];
type Uv = [f32; 2];
type Rgb = [f32; 3];
const LUMA: Rgb = [0.2126, 0.7152, 0.0722];

#[inline]
fn bilinear(uv: Uv, w: u32, h: u32, fetch: impl Fn(usize) -> Texel) -> Texel {
    let fx = (uv[0] * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (uv[1] * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x, y) = (fx as usize, fy as usize);
    let (tx, ty) = (fx - x as f32, fy - y as f32);
    let w = w as usize;
    let x1 = (x + 1).min(w - 1);
    let y1 = (y + 1).min(h as usize - 1);
    let p00 = fetch(y * w + x);
    let p10 = fetch(y * w + x1);
    let p01 = fetch(y1 * w + x);
    let p11 = fetch(y1 * w + x1);
    std::array::from_fn(|i| {
        let top = p00[i] + (p10[i] - p00[i]) * tx;
        let bot = p01[i] + (p11[i] - p01[i]) * tx;
        top + (bot - top) * ty
    })
}

// Matched to filtered_texture in stage_compositor.wgsl. Precompute the
// footprint once per layer; there is no extra image or scratch pyramid.
#[derive(Clone, Copy, Default)]
struct MediaFilter {
    a: Uv,
    b: Uv,
}

impl MediaFilter {
    fn new(size: [u32; 2], pixel: Uv) -> Self {
        let dims = size.map(|n| n.max(1) as f32);
        let footprint = [dims[0] * pixel[0], dims[1] * pixel[1]];
        if footprint.into_iter().all(|v| v <= 1.125) {
            return Self::default();
        }
        let inner: Uv = footprint.map(|v| (v - 1.).clamp(0., 0.5));
        let outer: Uv = std::array::from_fn(|i| {
            let v = footprint[i];
            inner[i].max(((v - 1.) * 0.5).min(v - 2.)) / dims[i]
        });
        let inner: Uv = std::array::from_fn(|i| inner[i] / dims[i]);
        Self {
            a: [inner[0], outer[1]],
            b: [-outer[0], inner[1]],
        }
    }

    #[inline]
    fn sample(&self, uv: Uv, fetch: impl Fn(Uv) -> Texel) -> Texel {
        if self.a == [0.; 2] {
            return fetch(uv);
        }
        let (x, y) = (uv[0], uv[1]);
        let [a, b] = self.a;
        let [c, d] = self.b;
        let p = fetch([x + a, y + b]);
        let q = fetch([x - a, y - b]);
        let r = fetch([x + c, y + d]);
        let s = fetch([x - c, y - d]);
        let sum = p[3] + q[3] + r[3] + s[3];
        let inv = 1. / sum.max(0.000001);
        let color =
            std::array::from_fn(|i| (p[i] * p[3] + q[i] * q[3] + r[i] * r[3] + s[i] * s[3]) * inv);
        rgba(color, sum * 0.25)
    }
}

#[inline]
fn rgba(c: Rgb, a: f32) -> Texel {
    [c[0], c[1], c[2], a]
}
#[inline]
fn rgb(p: Texel) -> Rgb {
    [p[0], p[1], p[2]]
}
fn mirrored(v: f32) -> f32 {
    1. - (2. * fract(v * 0.5) - 1.).abs()
}
fn length(p: Uv) -> f32 {
    (p[0] * p[0] + p[1] * p[1]).sqrt()
}

// Keep in lockstep with ordered_fx.wgsl case 19. Rotation preserves every
// physical radius, so no texel can be pulled across the frame boundary.
#[inline]
fn twist_uv(uv: Uv, aspect: f32, beat: f32, v: f32) -> Option<(Uv, Uv)> {
    let [x, y] = to_centered(uv, aspect);
    let short_side = aspect.min(1.);
    let r2 = 4. * (x * x + y * y) / (short_side * short_side);
    if r2 >= 1. || v <= 0. {
        return None;
    }
    let b = fract(beat);
    let z = b * (1. - b);
    let pulse = 1. - 32. * z * z;
    let lag = 10.4 * z * (1. - 2. * b);
    let drive = v * (1. + v * (1. - v));
    // The cubic rim reaches the dry image at zero velocity and curvature.
    let rim = 1. - r2;
    let q = drive * rim * rim * rim
        * (0.98 + 0.055 * pulse + r2 * (0.28 * pulse + 0.30 * lag));
    let q2 = q * q;
    let den = 1. + q2;
    let factor = 4. * q / (den * den);
    let dx = (-y * (1. - q2) - x * (2. * q)) * factor;
    let dy = (x * (1. - q2) - y * (2. * q)) * factor;
    let at = [uv[0] + dx / aspect, uv[1] + dy];
    let spread = 6. * r2 * rim * rim * drive - 0.25;
    if spread <= 0. {
        return Some((at, [0.; 2]));
    }
    let footprint = (4. - 2. * r2) * spread / short_side;
    Some((at, [-(y + dy) * footprint, (x + dx) * footprint]))
}

struct Image {
    w: u32,
    h: u32,
    pixels: Vec<Texel>,
}

impl Image {
    fn generate(w: u32, h: u32, mut pixels: Vec<Texel>, sample: impl Fn(Uv) -> Texel) -> Self {
        pixels.clear();
        pixels.reserve(w as usize * h as usize);
        let inv = [1. / w as f32, 1. / h as f32];
        for y in 0..h {
            for x in 0..w {
                pixels.push(sample([
                    (x as f32 + 0.5) * inv[0],
                    (y as f32 + 0.5) * inv[1],
                ]))
            }
        }
        Self { w, h, pixels }
    }

    #[inline]
    fn sample(&self, uv: Uv) -> Texel {
        bilinear(uv, self.w, self.h, |i| self.pixels[i])
    }

    fn apply(
        &mut self,
        plan: &Plan,
        range: Range<usize>,
        scene: &StageCompositeParams,
        scratch: &mut Vec<Texel>,
    ) {
        let inv = [1. / self.w as f32, 1. / self.h as f32];
        let shader = Effects {
            t: scene.time_sec,
            beat: scene.beat_phase,
            inv,
            aspect: self.w as f32 * inv[1],
        };
        scratch.resize(self.pixels.len(), [0.; 4]);
        for pass in plan.passes(range) {
            let ops = &plan.ops[pass];
            for (y, row) in scratch.chunks_exact_mut(self.w as usize).enumerate() {
                for (x, dest) in row.iter_mut().enumerate() {
                    let uv = [(x as f32 + 0.5) * inv[0], (y as f32 + 0.5) * inv[1]];
                    let mut p = self.pixels[y * self.w as usize + x];
                    for op in ops {
                        let wet = shader.perform(self, uv, p, *op);
                        let mut amount = op.mix;
                        if op.blend == BlendModeGpu::LumaKey {
                            amount *= smoothstep(0.08, 0.30, dot3(rgb(wet), LUMA))
                        }
                        let color = apply_blend(rgb(p), rgb(wet), op.mix, op.blend);
                        p = rgba(
                            color.map(|c| c.clamp(0., 256.)),
                            p[3] + (wet[3] - p[3]) * amount,
                        );
                    }
                    *dest = p;
                }
            }
            std::mem::swap(scratch, &mut self.pixels);
        }
    }
}

struct Effects {
    t: f32,
    beat: f32,
    inv: Uv,
    aspect: f32,
}

impl Effects {
    fn perform(&self, input: &Image, uv: Uv, px: Texel, op: FxOp) -> Texel {
        use FxKind::*;
        let [x, y] = uv;
        let c = rgb(px);
        let v = op.value;
        let beat = self.beat;
        let t = self.t;
        let aspect = self.aspect;
        let color = match op.kind {
            Chroma => {
                let luma = dot3(c, LUMA);
                c.map(|a| luma + (a - luma) * v)
            }
            Shift | Radial => {
                let [dx, dy] = if op.kind == Radial {
                    uv.map(|a| (a - 0.5) * (2. * v * self.inv[1]))
                } else {
                    [v * self.inv[0], 0.]
                };
                [
                    input.sample([x + dx, y + dy])[0],
                    c[1],
                    input.sample([x - dx, y - dy])[2],
                ]
            }
            Vignette => {
                let d = length([x - 0.5, y - 0.5]) * std::f32::consts::SQRT_2;
                scale3(c, 1. - smoothstep(v * 0.45, v * 1.15, d))
            }
            Strobe => {
                let duty = fract((if v > 0. { beat } else { t }) * v.abs());
                mix3(c, [1.5; 3], (1. - duty / 0.18).max(0.) * 0.85)
            }
            Bloom => {
                let luma = dot3(c, LUMA).max(0.);
                let knee = smoothstep(0.20, 1.15, luma);
                add3(
                    scale3(c, 1. + knee * v * 1.10),
                    scale3(
                        mix3(COL_STEEL, COL_ICE_BLUE, 0.5),
                        luma.powf(1.45) * v * 0.12,
                    ),
                )
            }
            Kaleido => {
                let p = to_centered(uv, aspect);
                let rx = if p[0].abs() < 1e-6 && p[1].abs() < 1e-6 {
                    1e-6
                } else {
                    p[0]
                };
                let sector = TAU / v;
                let angle =
                    (fract((p[1].atan2(rx) + PI) / sector) * 2. - 1.).abs() * (sector * 0.5);
                let (s, cos) = angle.sin_cos();
                let r = length(p);
                return input.sample([cos / aspect * r + 0.5, s * r + 0.5]);
            }
            Mirror => {
                let axis = 1. - 0.5 * v.min(1.);
                let x = if v > 1. {
                    mirrored((x - 0.5) * v + 0.5)
                } else {
                    x
                };
                return input.sample([axis - (x - axis).abs(), y]);
            }
            Tear => {
                let row = (y * 72.) as u32;
                let tick = (t.max(0.) * 14.) as u32;
                let code = ((row * 15731) ^ tick.wrapping_mul(789221)) & 1023;
                let noise = code as f32 / 511.5 - 1.;
                let p = if noise.abs() > 0.55 {
                    input.sample([fract(x + noise * v * 0.14), y])
                } else {
                    px
                };
                let flash = 1. - fract(t * 7.);
                return rgba(
                    mix3(rgb(p), [p[2], p[0], p[1]], v * flash * flash * flash),
                    p[3],
                );
            }
            Refraction => {
                let phase = beat.clamp(0., 1.);
                let wave = (TAU * (length(to_centered(uv, aspect)) * 5. - phase * 2.)).sin();
                let offset = wave * (1. - phase) * (1. - phase) * v * 0.28;
                return input.sample(uv.map(|a| a + (a - 0.5) * offset));
            }
            Flow => {
                let luma = dot3(c, LUMA).max(0.);
                let phase = TAU * ((luma * 12.).floor() / 12. + t * 0.18);
                let palette = [0., 2.094395, 4.18879].map(|d| 0.6 + 0.5 * (phase + d).cos());
                mix3(c, scale3(palette, 1.5 * luma), v)
            }
            Edge => {
                let d = |at| {
                    let p = input.sample(at);
                    let diff = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
                    dot3(diff, diff)
                };
                let sum = d([x + self.inv[0], y]) + d([x, y + self.inv[1]]);
                let glow = smoothstep(0.025, 0.40, sum.sqrt()) * v;
                let tint = mix3(
                    COL_ICE_BLUE,
                    COL_AMBER,
                    0.5 + 0.5 * (TAU * (x + y + beat)).sin(),
                );
                add3(c, scale3(tint, glow * 1.8))
            }
            Pixelate => {
                let step = v.max(2.) / 432.;
                let grid = |n: f32, cell: f32| {
                    let snapped = (((n - 0.5) / cell + 0.50001).floor() * cell + 0.5).clamp(0., 1.);
                    n + (snapped - n) * (v * 0.5).min(1.)
                };
                return input.sample([grid(x, (1. / aspect) * step), grid(y, step)]);
            }
            Posterize => {
                let steps = ((7. * (1. - v)).exp2() * 2. - 0.5).floor().max(1.);
                c.map(|a| (a * steps + 0.5).floor() / steps)
            }
            Hue => {
                let (s, cos) = (TAU * v).sin_cos();
                let gray = (c[0] + c[1] + c[2]) * (1. - cos) / 3.;
                clamp3(std::array::from_fn(|i| {
                    c[i] * cos + gray + (c[(i + 2) % 3] - c[(i + 1) % 3]) * (s * 0.57735026)
                }))
            }
            Negative => mix3(c, c.map(|a| 1. - a), v),
            Blinds => {
                let slat = y * 16. + 0.00001;
                let wave = (TAU * (beat - slat.floor() * 0.125 - x * 0.22)).cos();
                let aperture = 0.53 + 0.39 * wave;
                let shade = smoothstep(aperture - 0.055, aperture + 0.055, fract(slat));
                scale3(c, 1. - shade * 0.94 * v)
            }
            Ink => {
                let luma = dot3(c, LUMA);
                let ripple = 0.06 * (TAU * (y * 2. + luma * 0.7)).sin()
                    + 0.014 * (TAU * (y * 11. + x * 2.)).sin();
                let tide = (TAU * (x * 0.78 + ripple - beat)).cos();
                let brush = luma + tide * 0.16 + ripple;
                let wash = smoothstep(0.09, 0.80, brush);
                let rim = 1. - smoothstep(0., 0.055, (brush - 0.53).abs());
                let paper = mix3([0.018, 0.055, 0.08], [1., 0.955, 0.82], wash);
                let ink = mix3(paper, [0.69, 0.145, 0.065], rim * 0.78);
                mix3(c, scale3(ink, smoothstep(0., 0.09, luma)), v)
            }
            Tile => return input.sample(uv.map(|a| mirrored((a - 0.5) * (1. + 4. * v) + 0.5))),
            Twist => {
                let Some((at, step)) = twist_uv(uv, aspect, beat, v) else {
                    return px;
                };
                if step == [0.; 2] || input.w.min(input.h) < 32 {
                    return input.sample(at);
                }
                let dx = step[0] * self.inv[0];
                let dy = step[1] * self.inv[1];
                let a = input.sample([at[0] + dx, at[1] + dy]);
                let b = input.sample([at[0] - dx, at[1] - dy]);
                let coverage = a[3] + b[3];
                let scale = 1. / coverage.max(0.000001);
                let color = std::array::from_fn(|i| (a[i] * a[3] + b[i] * b[3]) * scale);
                return rgba(color, coverage * 0.5);
            }
            Zoom => return input.sample(uv.map(|a| (a - 0.5) / (1. + v) + 0.5)),
            LightSweep => {
                // Periodic diagonal beam: the two sides join on a wraparound
                // wall and on the downbeat. Don't light a black cue.
                let skew = (y - 0.5) * (0.23 / aspect).min(0.4);
                let d = fract(x + skew - beat + 0.5) - 0.5;
                let core = 1. - smoothstep(0., 0.077, d.abs());
                let halo = 1. - smoothstep(0.045, 0.235, d.abs());
                let tint = mix3(
                    [1., 0.64, 0.29],
                    [0.55, 0.82, 1.],
                    smoothstep(-0.11, 0.11, d),
                );
                let luma = dot3(c, LUMA).max(0.);
                let light = (0.60 * core + 0.34 * halo) * luma / (0.16 + luma);
                add3(c, scale3(tint, light * v))
            }
            Duotone => {
                // Subtract the cast's own luma to keep the original contrast
                // curve. Leave neutral black, white and overrange values.
                let luma = dot3(c, LUMA).max(0.);
                let tint = mix3(
                    [0.32, -0.28, 1.8],
                    [0.97, -0.2, -0.88],
                    smoothstep(0.13, 0.78, luma),
                );
                let gray = dot3(tint, LUMA);
                let chroma = luma * (1. - luma).max(0.);
                mix3(c, tint.map(|a| luma + (a - gray) * chroma), v)
            }
            Lens => {
                // Compact radial displacement. Its derivative reaches zero
                // at the rim; outside, reuse the existing undistorted texel.
                let [dx, dy] = to_centered(uv, aspect);
                let radius = 0.5 * aspect.min(1.);
                let falloff = 1. - (dx * dx + dy * dy) / (radius * radius);
                if falloff <= 0. {
                    return px;
                }
                let scale = 1. - 0.5 * v * falloff * falloff;
                return input.sample(uv.map(|a| (a - 0.5) * scale + 0.5));
            }
            ScanLines => {
                // Integer rows keep the mean intensity constant through the
                // beat. Average each sinusoid over a one-pixel footprint.
                let rows = (input.h / 8).min(120) as f32;
                if rows == 0. {
                    return px;
                }
                let phase = fract(y * rows) - beat;
                let frequency = rows * self.inv[1];
                let aperture = 1. - (PI * PI / 6.) * frequency * frequency;
                let shade = 0.34 * (1. - aperture * (TAU * phase).cos());
                scale3(c, 1. - shade * v)
            }
            SilverPrint => {
                let level = dot3(c, LUMA).clamp(0., 1.);
                let ix = (x * input.w as f32) as u32;
                let iy = (y * input.h as f32) as u32;
                let seed = ix
                    .wrapping_mul(1973)
                    .wrapping_add(iy.wrapping_mul(9277))
                    .wrapping_add(891);
                let code = (seed ^ (seed >> 8)).wrapping_mul(2246822519);
                let grain = (code >> 24) as f32 / 255. - 0.5;
                let density = level + level * (1. - level) * (0.62 * level - 0.23 + 0.10 * grain);
                let tint = mix3(
                    [-0.14, -0.025, 0.16],
                    [0.12, 0.03, -0.13],
                    smoothstep(0.18, 0.80, level),
                );
                mix3(c, tint.map(|t| density + t * (density * (1. - density))), v)
            }
            HeatMap => {
                let level = dot3(c, LUMA).clamp(0., 1.);
                let d = 2. * (fract(x + 0.22 * y - beat) - 0.5).abs();
                let heat = level + 0.20 * level * (1. - level) * (2. * smoothstep(0., 1., d) - 1.);
                let cold = scale3([0.16, 0.055, 0.60], smoothstep(0., 0.18, heat));
                let flame = mix3(cold, [0.99, 0.16, 0.36], smoothstep(0.18, 0.46, heat));
                let ember = mix3(flame, [1., 0.70, 0.13], smoothstep(0.46, 0.75, heat));
                mix3(c, mix3(ember, [1.; 3], smoothstep(0.75, 1., heat)), v)
            }
            Halftone => {
                let level = dot3(c, LUMA).clamp(0., 1.);
                let pitch = (input.w.min(input.h) as f32 / 72.).max(7.);
                let dx = (x - 0.5) * input.w as f32 / pitch;
                let dy = (y - 0.5) * input.h as f32 / pitch;
                let a = fract(0.8 * dx + 0.6 * dy + 0.5) - 0.5;
                let b = fract(-0.6 * dx + 0.8 * dy + 0.5) - 0.5;
                let r2 = a * a + b * b;
                let area = if r2 > 0.25 {
                    let k = (2. - 4. * r2).clamp(0., 1.);
                    1. - (1. - 0.25 * PI) * k * k * k
                } else {
                    PI * r2
                };
                let aa = 1.32 / pitch;
                let cover = smoothstep(area - aa, area + aa, level);
                let paper = mix3([0.012, 0.04, 0.08], [1., 0.90, 0.69], cover);
                let ink = mix3(paper, [1.; 3], smoothstep(0.88, 1., level));
                mix3(c, ink, v * smoothstep(0., 0.09, level))
            }
            ToneMap => aces_tonemap(c),
        };
        rgba(color, px[3])
    }
}

// Resolve the uniforms once per layer, not once per pixel. Keep the
// arithmetic order in transform() paired with the shader for edge pixels.
struct PreparedLayer {
    shader: ShaderCtx,
    media_uv: Uv,
    media_gain_delta: f32,
    placed_filter: MediaFilter,
    alpha: f32,
    rotation: (f32, f32),
}

impl PreparedLayer {
    #[inline]
    fn transform(&self, uv: Uv, layer: &LayerRenderInput) -> Uv {
        let aspect = self.shader.aspect;
        let scale = layer.scale.max(0.05);
        let px = (uv[0] - 0.5 - layer.offset_x) * aspect;
        let py = uv[1] - 0.5 - layer.offset_y;
        let (s, c) = self.rotation;
        let rx = (px * c - py * s) / scale;
        let ry = (px * s + py * c) / scale;
        [
            rx / aspect * self.media_uv[0] + 0.5,
            ry * self.media_uv[1] + 0.5,
        ]
    }
}

struct Sources<'a> {
    params: &'a StageCompositeParams,
    media: &'a LayerMedia,
    prepared: [PreparedLayer; 4],
    use_texture: [bool; 4],
    base: ShaderCtx,
    processed: Option<(usize, Image)>,
}
impl Sources<'_> {
    fn unprocessed(&self, idx: usize, uv: Uv, filter: MediaFilter) -> Texel {
        if self.use_texture[idx] {
            let Some((w, h, data)) = &self.media[idx] else {
                return [0., 0., 0., 1.];
            };
            if *w == 0 || *h == 0 || data.len() / 4 < *w as usize * *h as usize {
                return [0., 0., 0., 1.];
            }
            let texel = filter.sample(uv, |coord| {
                bilinear(coord, *w, *h, |i| {
                    let i = i * 4;
                    [data[i + 2], data[i + 1], data[i], data[i + 3]].map(|x| x as f32 / 255.)
                })
            });
            let delta = self.prepared[idx].media_gain_delta;
            if delta == 0. {
                return texel;
            }
            // Match correct_media in stage_compositor before any clip FX.
            let [r, g, b, a] = texel;
            let factor = (1. + delta) / (1. + delta * r.max(g).max(b));
            return [r * factor, g * factor, b * factor, a];
        }
        let layer = &self.params.layers[idx];
        if layer.shader == StarterShader::BeatDot {
            return beat_dot(uv, &self.prepared[idx].shader);
        }
        rgba(
            eval_shader(layer.shader, uv, &self.prepared[idx].shader),
            1.,
        )
    }

    fn composite(&self, uv: Uv, mut canvas: Rgb, layers: Range<usize>) -> Rgb {
        let last = layers.end == self.params.layers.len();
        for idx in layers {
            let layer = &self.params.layers[idx];
            let prepared = &self.prepared[idx];
            let alpha = prepared.alpha;
            if alpha <= 0.0001 {
                continue;
            }
            let luv = prepared.transform(uv, layer);
            let edge = |x| smoothstep(0., 0.008, x) * (1. - smoothstep(0.992, 1., x));
            let alpha = alpha * edge(luv[0]) * edge(luv[1]);
            if alpha <= 0.0001 {
                continue;
            }
            let pixel = if let Some((source, image)) = &self.processed
                && *source == idx
            {
                prepared
                    .placed_filter
                    .sample(luv, |coord| image.sample(coord))
            } else {
                self.unprocessed(idx, luv, prepared.placed_filter)
            };
            canvas = apply_blend(canvas, rgb(pixel), alpha * pixel[3], layer.blend);
        }
        if last
            && let Some(shader) = self.params.preview_shader
            && self.params.transition_mix > 0.0001
        {
            let preview = eval_shader(shader, uv, &self.base);
            canvas = mix3(
                canvas,
                preview,
                smoothstep(0., 1., self.params.transition_mix),
            );
        }
        canvas
    }
}

struct Projection {
    inverse: [[f32; 3]; 3],
    feather: [f32; 4],
    gamma: f32,
}
impl Projection {
    fn sample_uv(&self, [x, y]: Uv) -> Option<Uv> {
        let p = [x, y, 1.];
        let w = dot3(self.inverse[2], p);
        if w <= 1e-5 {
            return None;
        }
        let u = dot3(self.inverse[0], p) / w;
        let v = dot3(self.inverse[1], p) / w;
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        Some([u, v])
    }

    fn transform(&self, position: Uv) -> Option<(Uv, f32)> {
        let [u, v] = self.sample_uv(position)?;
        let mut mask = 1.;
        for (limit, distance) in self.feather.into_iter().zip([u, 1. - u, v, 1. - v]) {
            if limit > 0.0001 {
                mask *= smoothstep(0., limit, distance).powf(self.gamma);
            }
        }
        Some(([u, v], mask))
    }
}

#[cfg(test)]
pub(crate) fn render_composite(
    params: &StageCompositeParams,
    width: u32,
    height: u32,
) -> RenderedFrame {
    render_composite_full(
        params,
        &SliceWarpInput::default(),
        &[None, None, None, None],
        [false; 4],
        width,
        height,
    )
}

// Up to three float images (accumulator, current layer, scratch) and the
// BGRA output. Keep 4K supported, but don't attempt multi-GiB CPU fallbacks
// when a very large GPU render fails. Direct draws need only the output.
const WORKING_LIMIT: u64 = 512 * 1024 * 1024;

fn fits_cpu_budget(width: u32, height: u32, affected: usize, master: bool) -> bool {
    let surfaces = match (affected, master) {
        (0, false) => 0,
        (0, true) | (1, false) => 2,
        _ => 3,
    };
    let bytes_per_pixel = 4 + surfaces * std::mem::size_of::<Texel>() as u64;
    u64::from(width) * u64::from(height) <= WORKING_LIMIT / bytes_per_pixel
}

pub(crate) fn render_composite_full(
    params: &StageCompositeParams,
    warp: &SliceWarpInput,
    media: &LayerMedia,
    use_texture: [bool; 4],
    width: u32,
    height: u32,
) -> RenderedFrame {
    // The accumulator fuses consecutive layers around processed sources.
    // Permute their descriptors together before planning, never inside the
    // pixel loop. Only Arc handles are copied, not the underlying frames.
    let order = params.draw_order();
    let ordered;
    let inputs;
    let (params, media, use_texture) = if order == [0, 1, 2, 3] {
        (params, media, use_texture)
    } else {
        ordered = StageCompositeParams {
            layers: order.map(|i| params.layers[i]),
            layer_order: [0, 1, 2, 3],
            ..*params
        };
        inputs = order.map(|i| media[i].clone());
        (&ordered, &inputs, order.map(|i| use_texture[i]))
    };
    let plan = Plan::new(params);
    let mut affected = plan
        .sources
        .iter()
        .enumerate()
        .filter(|(_, range)| !range.is_empty())
        .peekable();
    let has_master = !plan.master.is_empty();
    if !fits_cpu_budget(width, height, affected.clone().count(), has_master) {
        return RenderedFrame {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 0, 255],
        };
    }
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    let master = params.master_opacity.clamp(0., 1.);
    if params.blackout || master <= 0. || width == 0 || height == 0 {
        for p in bgra.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        return RenderedFrame {
            width,
            height,
            bgra,
        };
    }
    let (wf, hf) = (width as f32, height as f32);
    let projection = warp.enabled.then(|| Projection {
        inverse: compute_inverse_homography(&warp.corners),
        feather: warp.edge_blend.map(|v| v.clamp(0., 0.5)),
        gamma: warp.gamma.max(0.1),
    });
    let sizes = texture_sizes(media, use_texture);
    let base = ShaderCtx {
        aspect: wf / hf,
        res_y: hf,
        t: params.time_sec,
        beat: params.beat_phase,
        low: params.fft_low,
        mid: params.fft_mid,
        high: params.fft_high,
        seed: 0.,
    };
    let crossfader = params.crossfader.clamp(0., 1.);
    let mut sources = Sources {
        params,
        media,
        use_texture,
        base,
        prepared: std::array::from_fn(|i| {
            let layer = &params.layers[i];
            let [beat, low, mid, high] = layer.shader_signal(params);
            let bus = match layer.bus {
                CrossfaderBusGpu::Thru => 1.,
                CrossfaderBusGpu::BusA => 1. - crossfader,
                CrossfaderBusGpu::BusB => crossfader,
            };
            let media_uv = layer.media_uv_scale(sizes[i], [width, height]);
            // A processed layer contains stage-sized pixels, but placement
            // is still derived from the original source aspect.
            let size = if plan.sources[i].is_empty() {
                sizes[i].unwrap_or([1, 1])
            } else {
                [width, height]
            };
            let scale = layer.scale.max(0.05);
            let pixel = [
                (1. / wf) * media_uv[0] / scale,
                (1. / hf) * media_uv[1] / scale,
            ];
            PreparedLayer {
                shader: ShaderCtx {
                    t: layer.shader_time(base.t),
                    beat,
                    low,
                    mid,
                    high,
                    seed: layer.variant_seed,
                    ..base
                },
                media_uv,
                media_gain_delta: layer.media_gain_delta(),
                placed_filter: MediaFilter::new(size, pixel),
                alpha: if layer.active && !layer.bypassed {
                    layer.opacity.clamp(0., 1.) * bus
                } else {
                    0.
                },
                rotation: (-layer.rotation_rad).sin_cos(),
            }
        }),
        processed: Default::default(),
    };
    let mut scratch = Vec::new();
    let mut reusable = Vec::new();
    let mut canvas: Option<Image> = None;
    let mut first = 0;
    // Blend contiguous groups ending at each processed source before the
    // next source can reuse its pixels. Direct layers need no scratch image.
    // A master rack needs unwarped stage UVs; otherwise accumulate at the
    // exact output sample (including warp), avoiding an extra resampling.
    let inv = [1. / wf, 1. / hf];
    while let Some((idx, range)) = affected.next() {
        let filter = MediaFilter::new(sizes[idx].unwrap_or([1, 1]), inv);
        let mut image = Image::generate(width, height, std::mem::take(&mut reusable), |uv| {
            sources.unprocessed(idx, uv, filter)
        });
        image.apply(&plan, range.clone(), params, &mut scratch);
        sources.processed = Some((idx, image));
        let last = affected.peek().is_none();
        if last && (!has_master || canvas.is_none()) {
            // Fuse the last source with the direct output or first stage draw.
            break;
        }
        let end = if last { 4 } else { idx + 1 };
        let accum = canvas.get_or_insert_with(|| Image {
            w: width,
            h: height,
            pixels: vec![[0.; 4]; width as usize * height as usize],
        });
        for (y, row) in accum.pixels.chunks_exact_mut(width as usize).enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                let uv = if has_master {
                    [(x as f32 + 0.5) * inv[0], (y as f32 + 0.5) * inv[1]]
                } else {
                    let pos = [(x as f32 + 0.5) / wf, (y as f32 + 0.5) / hf];
                    if let Some(warp) = &projection {
                        let Some(sample) = warp.sample_uv(pos) else {
                            continue;
                        };
                        sample
                    } else {
                        pos
                    }
                };
                *pixel = rgba(sources.composite(uv, rgb(*pixel), first..end), 1.);
            }
        }
        first = end;
        reusable = sources.processed.take().expect("just processed").1.pixels;
    }
    drop(reusable);
    if has_master {
        let mut image = canvas.take().unwrap_or_else(|| {
            Image::generate(width, height, Vec::new(), |uv| {
                rgba(sources.composite(uv, [0.; 3], 0..4), 1.)
            })
        });
        sources.processed = None;
        image.apply(&plan, plan.master.clone(), params, &mut scratch);
        canvas = Some(image);
    }
    drop(scratch);
    for (y, row) in bgra.chunks_exact_mut(width as usize * 4).enumerate() {
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[3] = 255;
            let uv = [(x as f32 + 0.5) / wf, (y as f32 + 0.5) / hf];
            let (uv, mask) = if let Some(warp) = &projection {
                let Some(sample) = warp.transform(uv) else {
                    continue;
                };
                sample
            } else {
                (uv, 1.)
            };
            let index = y * width as usize + x;
            let color = match &canvas {
                Some(image) if has_master && projection.is_none() => {
                    clamp3(rgb(image.pixels[index]))
                }
                Some(image) if has_master => clamp3(rgb(image.sample(uv))),
                partial => {
                    let base = partial
                        .as_ref()
                        .map_or([0.; 3], |image| rgb(image.pixels[index]));
                    aces_tonemap(sources.composite(uv, base, first..4))
                }
            };
            let [r, g, b] = scale3(color, master * mask).map(|v| (v * 255. + 0.5) as u8);
            p[..3].copy_from_slice(&[b, g, r]);
        }
    }
    RenderedFrame {
        width,
        height,
        bgra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twist_preserves_radii_centre_and_rim_across_aspects_and_velocities() {
        for aspect in [1. / 3., 9. / 16., 1., 16. / 9., 3.] {
            let center = [0.5; 2];
            assert_eq!(twist_uv(center, aspect, 0., 1.), Some((center, [0.; 2])));
            for edge in [[0., 0.5], [1., 0.5], [0.5, 0.], [0.5, 1.]] {
                assert!(twist_uv(edge, aspect, 0., 1.).is_none());
            }
            for r in [0.05, 0.33, 0.6, 0.96, 0.999] {
                let radius = r * 0.5 * aspect.min(1.);
                let uv = [0.5 + radius / aspect, 0.5];
                assert!(twist_uv(uv, aspect, 0., 0.).is_none());
                for beat in [0., 0.13, 0.4, 0.75, 0.9999] {
                    let mut last = 0.;
                    for velocity in 1..=127 {
                        let (at, step) = twist_uv(uv, aspect, beat, velocity as f32 / 127.).unwrap();
                        assert!(length(step) < 0.8);
                        assert!(at.iter().all(|v| (0.0..=1.0).contains(v)));
                        let p = to_centered(at, aspect);
                        assert!((length(p) - radius).abs() < 1e-6);
                        let angle = p[1].atan2(p[0]).rem_euclid(TAU);
                        assert!(angle + 1e-5 >= last && angle - last < 0.055);
                        last = angle;
                    }
                    if r == 0.999 {
                        assert!(last < 1e-5);
                    }
                }
                let at = |beat| twist_uv(uv, aspect, beat, 0.9).unwrap().0;
                assert_eq!(at(0.), at(1.));
                for i in 0..2 {
                    assert!((at(0.999)[i] + at(0.001)[i] - 2. * at(0.)[i]).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn local_accents_keep_black_and_alpha_and_duotone_preserves_luma() {
        let image = Image::generate(8, 8, Vec::new(), |_| [0.; 4]);
        let shader = Effects {
            t: 0.,
            beat: 0.5,
            inv: [0.125; 2],
            aspect: 1.,
        };
        let paint = |kind, pixel| {
            shader.perform(
                &image,
                [0.5; 2],
                pixel,
                FxOp {
                    kind,
                    value: 1.,
                    mix: 1.,
                    blend: BlendModeGpu::Alpha,
                },
            )
        };
        for kind in [
            FxKind::LightSweep,
            FxKind::Duotone,
            FxKind::ScanLines,
            FxKind::SilverPrint,
            FxKind::HeatMap,
            FxKind::Halftone,
        ] {
            let black = [0., 0., 0., 0.27];
            assert_eq!(paint(kind, black), black);
            assert_eq!(paint(kind, [0.3, 0.5, 0.8, 0.37])[3], 0.37);
        }
        for i in 0..=255 {
            let gray = i as f32 / 255.;
            let result = rgb(paint(FxKind::Duotone, [gray; 4]));
            assert!(result.iter().all(|v| (0.0..=1.0).contains(v)));
            assert!((dot3(result, LUMA) - gray).abs() < 1e-6);
        }
    }

    #[test]
    fn scan_lines_do_not_pulse_as_a_whole_even_on_odd_sized_walls() {
        let op = FxOp {
            kind: FxKind::ScanLines,
            value: 1.,
            mix: 1.,
            blend: BlendModeGpu::Alpha,
        };
        for h in [1, 7, 8, 33, 275, 1079, 2160, 4097] {
            let image = Image::generate(1, h, Vec::new(), |_| [1.; 4]);
            let step = 1. / h as f32;
            for beat in [0., 0.13, 0.5, 0.99] {
                let shader = Effects {
                    t: 0.,
                    beat,
                    inv: [1., step],
                    aspect: step,
                };
                let mean = (0..h)
                    .map(|y| {
                        let uv = [0.5, (y as f32 + 0.5) * step];
                        shader.perform(&image, uv, [1.; 4], op)[0] as f64
                    })
                    .sum::<f64>()
                    / h as f64;
                let expected = if h < 8 { 1. } else { 0.66 };
                assert!(
                    (mean - expected).abs() < 1e-5,
                    "height={h} phase={beat} mean={mean}"
                );
            }
        }
    }

    #[test]
    fn downsampling_suppresses_shimmer_without_blurring_native_or_zoomed_texels() {
        let stripes = |uv| {
            bilinear(uv, 64, 64, |i| {
                let value = (i & 1) as f32;
                [value, value, value, 1.]
            })
        };
        for zoom in [1., 0.5] {
            let filter = MediaFilter::new([64, 64], [zoom / 64.; 2]);
            let uv = [33.5 / 64., 0.5];
            assert_eq!(filter.sample(uv, stripes), [1.; 4]);
        }
        for ratio in [1.5, 2., 2.5, 4., 8.] {
            let filter = MediaFilter::new([64, 64], [ratio / 64.; 2]);
            for phase in 0..16 {
                let uv = [(31. + phase as f32 / 16.) / 64., 0.5];
                assert_eq!(filter.sample(uv, stripes), [0.5, 0.5, 0.5, 1.]);
            }
        }
        // Never blend invisible blue into a partially covered red title.
        let filter = MediaFilter::new([64, 64], [2. / 64.; 2]);
        let p = filter.sample([0.5; 2], |uv| {
            if uv[0] < 0.5 {
                [1., 0., 0., 1.]
            } else {
                [0., 0., 1., 0.]
            }
        });
        assert_eq!(p, [1., 0., 0., 0.5]);
    }

    #[test]
    fn fine_stripes_average_to_gray_before_and_after_layer_fx() {
        // A half-source-pixel offset would sample only white or black columns
        // under a single bilinear lookup. Exercise the real draw, not only math.
        crate::renderer::tests::with_renderer(|renderer| {
            let texture: Vec<u8> = (0..256 * 144)
                .flat_map(|x| if x % 2 == 0 { [0, 0, 0, 255] } else { [255; 4] })
                .collect();
            let warp = SliceWarpInput::default();
            let mut scene = StageCompositeParams::default();
            scene.layers[0].active = true;
            scene.layers[0].offset_x = 0.5 / 256.;
            assert!(renderer.try_upload_layer_texture(0, 256, 144, &texture));
            let mut media = LayerMedia::default();
            media[0] = Some((256, 144, Arc::new(texture)));
            let check = |frame: RenderedFrame| {
                assert_eq!((frame.width, frame.height), (64, 36));
                let center = (18 * 64 + 32) * 4;
                let gray = (aces_tonemap([0.5; 3])[0] * 255.).round() as u8;
                for &value in &frame.bgra[center..center + 3] {
                    assert!(gray.abs_diff(value) <= 2, "aliased stripe: {value}");
                }
            };
            for invert in [0., 1.] {
                scene.layers[0].fx.invert_mix = invert;
                check(render_composite_full(
                    &scene,
                    &warp,
                    &media,
                    [true, false, false, false],
                    64,
                    36,
                ));
                if renderer.supports_gpu_size(64, 36) {
                    check(
                        renderer
                            .try_render_realtime(&scene, &warp, [64, 36], None)
                            .unwrap(),
                    );
                }
            }
            renderer.clear_layer_texture(0);
        });
    }

    #[test]
    fn procedural_hash_matches_the_shader_even_without_a_gpu() {
        // f32 samples from stage_compositor.wgsl including a negative cell.
        assert!((hash21(3., -7.) - 0.7228985).abs() < 1e-5);
        assert!((hash21(1., 1.) - 0.13228512).abs() < 1e-5);
    }

    #[test]
    fn cpu_working_limit_keeps_4k_racks_and_8k_direct_but_rejects_oversized_scratch() {
        assert!(fits_cpu_budget(4096, 2160, 4, true));
        assert!(fits_cpu_budget(8192, 4320, 0, false));
        assert!(!fits_cpu_budget(8192, 4320, 1, false));
        let mut scene = StageCompositeParams::default();
        scene.fx.invert_mix = 1.;
        let frame = render_composite(&scene, 8192, 4320);
        assert_eq!((frame.width, frame.height), (1, 1));
        assert_eq!(frame.bgra, [0, 0, 0, 255]);
    }

    #[test]
    fn streamed_layers_keep_dry_pixels_transitions_and_projection_exact() {
        let mut scene = StageCompositeParams {
            preview_shader: Some(StarterShader::TestBars),
            transition_mix: 0.24,
            ..Default::default()
        };
        let media = std::array::from_fn(|idx| {
            let bytes = (0..32 * 18)
                .flat_map(|i| {
                    [
                        (i * 13 + idx * 41) as u8,
                        (i * 3) as u8,
                        (i * 5) as u8,
                        (i * 7) as u8,
                    ]
                })
                .collect();
            Some((32, 18, Arc::new(bytes)))
        });
        for (i, layer) in scene.layers.iter_mut().enumerate() {
            layer.active = true;
            layer.opacity = 0.5 + 0.1 * i as f32;
            layer.offset_y = 0.03 * i as f32;
            layer.blend = [
                BlendModeGpu::Alpha,
                BlendModeGpu::Add,
                BlendModeGpu::LumaKey,
                BlendModeGpu::Screen,
            ][i];
        }
        for master in [0., 0.67] {
            scene.fx.invert_mix = master;
            for enabled in [false, true] {
                let warp = SliceWarpInput {
                    enabled,
                    edge_blend: [0.05; 4],
                    corners: [[0.05, 0.1], [0.94, 0.], [1., 0.89], [0., 1.]],
                    ..Default::default()
                };
                let render = |scene: &StageCompositeParams| {
                    render_composite_full(scene, &warp, &media, [true; 4], 32, 18)
                };
                // Two full negatives cancel. Compare streamed groups
                // against the unprocessed result with spatially varying alpha.
                let expected = render(&scene);
                for mask in [0b0101, 0b1010, 0b1111] {
                    let mut wet = scene;
                    for (i, layer) in wet.layers.iter_mut().enumerate() {
                        if mask & (1 << i) != 0 {
                            for rack in [&mut layer.clip_fx, &mut layer.fx.rack] {
                                assert!(rack.push(15, 4., 1., 0., BlendModeGpu::Alpha));
                            }
                        }
                    }
                    let actual = render(&wet);
                    assert!(
                        actual
                            .bgra
                            .iter()
                            .zip(&expected.bgra)
                            .all(|(a, b)| a.abs_diff(*b) <= 1)
                    );
                }
            }
        }
    }
}
