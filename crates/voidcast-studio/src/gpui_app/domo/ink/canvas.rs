//! A tiny, allocation-free path painter for the operator's portrait.
//! Coordinates are relative to its square. Draw only a primitive's bounds,
//! not a full frame per particle. Studio images use straight-alpha BGRA.
type Point = (f32, f32);

/// Shared by prop strokes and the antialiased body, its shadow and hand.
/// Subpixel coverage must retain the surface behind it, not punch a hole.
pub(super) fn over(b: &mut [u8], rgb: [u8; 3], alpha: f32) {
    if alpha <= 0. {
        return;
    }
    if alpha >= 1. {
        b.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        return;
    }
    let retained = (1. - alpha) * b[3] as f32 / 255.;
    let sum = alpha + retained;
    for j in 0..3 {
        b[j] = ((rgb[j] as f32 * alpha + b[j] as f32 * retained) / sum + 0.5) as u8;
    }
    b[3] = (sum * 255. + 0.5) as u8;
}

pub(super) struct Canvas<'a> {
    data: &'a mut [u8],
    side: usize,
}

impl<'a> Canvas<'a> {
    pub(super) fn new(data: &'a mut [u8], side: usize) -> Self {
        Self { data, side }
    }

    fn put(&mut self, x: usize, y: usize, color: u32, alpha: f32) {
        let i = (x + y * self.side) * 4;
        let [blue, green, red, _] = color.to_le_bytes();
        over(&mut self.data[i..i + 4], [blue, green, red], alpha);
    }

    pub(super) fn overlay(&mut self, layer: &[u8], opacity: f32) {
        for (i, px) in layer.chunks_exact(4).enumerate() {
            if px[3] != 0 {
                self.put(
                    i % self.side,
                    i / self.side,
                    u32::from_le_bytes([px[0], px[1], px[2], 0]),
                    opacity * px[3] as f32 / 255.,
                );
            }
        }
    }

    fn field(
        &mut self,
        center: Point,
        half: Point,
        ink: u32,
        coverage: impl Fn(f32, f32, f32) -> f32,
    ) {
        let n = self.side as f32;
        let limit = |v: f32| v.clamp(0., n) as usize;
        let x0 = limit((center.0 - half.0) * n - 1.);
        let x1 = limit((center.0 + half.0) * n + 1.5);
        let y0 = limit((center.1 - half.1) * n - 1.);
        let y1 = limit((center.1 + half.1) * n + 1.5);
        for row in y0..y1 {
            let y = (row as f32 + 0.5) / n - center.1;
            for col in x0..x1 {
                let x = (col as f32 + 0.5) / n - center.0;
                self.put(col, row, ink, coverage(x, y, n));
            }
        }
    }

    pub(super) fn disk(&mut self, p: Point, r: f32, ink: u32) {
        self.field(p, (r, r), ink, |x, y, n| {
            0.5 + n * (r - (x * x + y * y).sqrt())
        });
    }

    pub(super) fn oval(&mut self, p: Point, rx: f32, ry: f32, ink: u32) {
        if rx <= 0. || ry <= 0. {
            return;
        }
        self.field(p, (rx, ry), ink, |x, y, n| {
            let (a, b) = (x / rx, y / ry);
            0.5 + n * rx.min(ry) * (1. - (a * a + b * b).sqrt())
        });
    }

    pub(super) fn stroke(&mut self, a: Point, b: Point, width: f32, ink: u32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let r = 0.5 * width;
        if len2 < 1e-9 {
            self.disk(a, r, ink);
            return;
        }
        let center = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let half = (dx.abs() * 0.5 + r, dy.abs() * 0.5 + r);
        self.field(center, half, ink, |x, y, n| {
            let t = ((dx * x + dy * y) / len2).clamp(-0.5, 0.5);
            let (u, v) = (x - t * dx, y - t * dy);
            0.5 + n * (r - (u * u + v * v).sqrt())
        });
    }

    pub(super) fn path(&mut self, points: &[Point], width: f32, ink: u32) {
        for pair in points.windows(2) {
            self.stroke(pair[0], pair[1], width, ink);
        }
    }

    pub(super) fn glow(&mut self, p: Point, r: f32, color: u32, opacity: f32) {
        if r <= 0. {
            return;
        }
        self.field(p, (r, r), color, |x, y, _| {
            let f = (1. - (x * x + y * y) / (r * r)).max(0.);
            opacity * f * f * f
        });
    }

    // Even/odd scan conversion. Four vertical substeps with exact horizontal
    // spans keep thin brims and stars legible in the 44 px title bar.
    pub(super) fn poly(&mut self, points: &[Point], ink: u32) {
        if points.len() < 3 {
            return;
        }
        let n = self.side as f32;
        let lo = points.iter().map(|p| p.1).fold(1., f32::min);
        let hi = points.iter().map(|p| p.1).fold(0., f32::max);
        let mut crosses = [0f32; 64];
        let mut row = [0f32; 64];
        for y in (lo.max(0.) * n) as usize..(hi.min(1.) * n).ceil() as usize {
            let mut left = self.side;
            let mut right = 0;
            let mut spans = [(0., 0.); 128];
            let mut len = 0;
            for sample in 0..4 {
                let v = (y as f32 + 0.125 + 0.25 * sample as f32) / n;
                let mut prev = points[points.len() - 1];
                let mut count = 0;
                for &pt in points {
                    if (prev.1 > v) != (pt.1 > v) && count < crosses.len() {
                        let k = (v - prev.1) / (pt.1 - prev.1);
                        crosses[count] = ((prev.0 + (pt.0 - prev.0) * k) * n).clamp(0., n);
                        count += 1;
                    }
                    prev = pt;
                }
                crosses[..count].sort_unstable_by(f32::total_cmp);
                for part in crosses[..count].chunks_exact(2) {
                    left = left.min(part[0] as usize);
                    right = right.max(part[1].ceil() as usize);
                    spans[len] = (part[0], part[1]);
                    len += 1;
                }
            }
            for start in (left..right).step_by(row.len()) {
                let end = (start + row.len()).min(right);
                let slice = &mut row[..end - start];
                slice.fill(0.);
                for &(l, r) in &spans[..len] {
                    for x in (l as usize).max(start)..(r.ceil() as usize).min(end) {
                        let s = x as f32;
                        slice[x - start] += (r.min(s + 1.) - l.max(s)) * 0.25;
                    }
                }
                for (i, &a) in slice.iter().enumerate() {
                    self.put(start + i, y, ink, a);
                }
            }
        }
    }

    pub(super) fn star(
        &mut self,
        p: Point,
        outer: f32,
        inner: f32,
        count: usize,
        angle: f32,
        ink: u32,
    ) {
        let mut tips = [(0., 0.); 32];
        let count = count.clamp(3, 16);
        for (i, t) in tips[..2 * count].iter_mut().enumerate() {
            let (s, c) = (angle + std::f32::consts::PI * i as f32 / count as f32).sin_cos();
            let r = if i % 2 == 0 { outer } else { inner };
            *t = (p.0 + c * r, p.1 + s * r);
        }
        self.poly(&tips[..2 * count], ink);
    }
}
