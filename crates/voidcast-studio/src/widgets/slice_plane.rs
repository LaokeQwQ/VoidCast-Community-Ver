//! The warp mesh is letterboxed, never stretched. For a very thin LED
//! banner the controls can spread outside the image; leaders point back
//! to the real mesh. Hit testing and dragging use the same handle plane.
#[derive(Clone, Copy, Debug)]
pub(super) struct Plane {
    pub(super) origin: [f32; 2],
    pub(super) size: [f32; 2],
    controls: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Grab {
    pub(super) index: usize,
    offset: [f32; 2],
}

impl Grab {
    /// A folded or singular quadrilateral can turn the projector black.
    /// Keep the last good position instead of submitting such an edit.
    pub(super) fn permits(self, mut corners: [[f32; 2]; 4], position: [f32; 2]) -> bool {
        corners[self.index] = position;
        (0..4).all(|i| {
            let [ax, ay] = corners[i];
            let [bx, by] = corners[(i + 1) % 4];
            let [cx, cy] = corners[(i + 2) % 4];
            (bx - ax) * (cy - ay) - (by - ay) * (cx - ax) > 0.0001
        })
    }
}

impl Plane {
    pub(super) fn fit([x, y, w, h]: [f32; 4], [pw, ph]: [u32; 2]) -> Option<Self> {
        let area = [w - 12., h - 12.];
        if area[0] <= 0. || area[1] <= 0. || pw == 0 || ph == 0 {
            return None;
        }
        let scale = (area[0] / pw as f32).min(area[1] / ph as f32);
        let size = [pw as f32 * scale, ph as f32 * scale];
        Some(Self {
            origin: [x + (w - size[0]) / 2., y + (h - size[1]) / 2.],
            size,
            controls: std::array::from_fn(|i| size[i].max(44.).min(area[i])),
        })
    }

    pub(super) fn point(self, uv: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| self.origin[i] + uv[i] * self.size[i])
    }

    pub(super) fn handle(self, uv: [f32; 2]) -> [f32; 2] {
        let center = self.point([0.5; 2]);
        std::array::from_fn(|i| center[i] + (uv[i] - 0.5) * self.controls[i])
    }

    pub(super) fn grab(self, corners: [[f32; 2]; 4], pointer: [f32; 2]) -> Option<Grab> {
        let mut best = None;
        let mut distance = 12.;
        for (index, corner) in corners.into_iter().enumerate() {
            let handle = self.handle(corner);
            let offset = [pointer[0] - handle[0], pointer[1] - handle[1]];
            let d = offset[0].hypot(offset[1]);
            if d < distance {
                distance = d;
                best = Some(Grab { index, offset });
            }
        }
        best
    }

    pub(super) fn drag(self, grab: Grab, pointer: [f32; 2]) -> [f32; 2] {
        let origin = self.handle([0.; 2]);
        std::array::from_fn(|i| {
            ((pointer[i] - grab.offset[i] - origin[i]) / self.controls[i]).clamp(0., 1.)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warp_and_drag_share_program_coordinates_without_letterbox_hits() {
        let corners = [[0.09, 0.11], [0.92, 0.04], [0.96, 0.93], [0.04, 0.89]];
        let bounds = [25., 41., 356., 138.];
        for [w, h] in [
            [1365, 767],
            [1080, 1920],
            [8192, 64],
            [64, 8192],
            [720, 720],
        ] {
            let plane = Plane::fit(bounds, [w, h]).unwrap();
            let [a, b] = plane.size;
            assert!((a / b - w as f32 / h as f32).abs() < 0.0001);
            assert!(a <= 344.01 && b <= 126.01);
            let [x, y] = plane.point([0.5, 0.5]);
            assert!((x - 203.).abs() < 0.001 && (y - 110.).abs() < 0.001);
            assert!(plane.grab(corners, [25., y]).is_none());
            for (i, corner) in corners.into_iter().enumerate() {
                let pointer = |p| {
                    let [x, y] = plane.handle(p);
                    [x - 2., y + 3.]
                };
                let grab = plane.grab(corners, pointer(corner)).unwrap();
                assert_eq!(grab.index, i);
                assert!(grab.permits(corners, corner));
                assert!(!grab.permits(corners, corners[(i + 1) % 4]));
                assert!(!grab.permits(corners, corners[(i + 2) % 4]));
                for uv in [corner, [0.35, 0.72], [0., 1.]] {
                    let [u, v] = plane.drag(grab, pointer(uv));
                    assert!((u - uv[0]).abs() < 0.0001 && (v - uv[1]).abs() < 0.0001);
                }
                assert_eq!(plane.drag(grab, [-200., 500.]), [0., 1.]);
            }
        }
        assert!(Plane::fit([1.; 4], [1920, 1080]).is_none());
    }
}
