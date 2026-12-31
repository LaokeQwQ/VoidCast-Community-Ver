//! One shared portrait per operator window. The badge, chat and tutorial
//! declare their actual sizes while the view builds. GPUI's RenderOnce runs
//! at layout, when all requests for this frame have already been collected.
use super::{ink, motion::Face};
use gpui::{div, prelude::*, App, RenderImage, Window};
use std::{cell::RefCell, rc::Rc, sync::Arc};

type Shared = Rc<RefCell<Raster>>;

#[derive(Default)]
pub(super) struct Portraits {
    normal: Shared,
    touch: Option<Shared>,
}

impl Portraits {
    pub(super) fn begin(
        &mut self,
        window: &mut Window,
        face: Face,
        touch: Option<Face>,
        jump: bool,
        due: bool,
        forced: bool,
    ) {
        let mut base = self.normal.borrow_mut();
        // A mouse move can redraw the UI before the next motion tick.
        let changed = forced || (due && face.time != base.face.time);
        base.prepare(face, jump, changed);
        if let Some(tap) = touch {
            // Tap progress has its own clock; never fold it into the badge.
            self.touch
                .get_or_insert_with(Default::default)
                .borrow_mut()
                .prepare(tap, jump, due);
        } else if let Some(old) = self.touch.take() {
            let previous = old.borrow_mut().image.take();
            if let Some(image) = previous {
                let _ = window.drop_image(image);
            }
        }
    }

    pub(super) fn request(&self, extent: f32, interactive: bool) -> impl IntoElement {
        let raster = self
            .touch
            .as_ref()
            .filter(|_| interactive)
            .unwrap_or(&self.normal);
        raster.borrow_mut().request(extent);
        Portrait(raster.clone())
    }
}

// Preserve the existing 64 px minimum and 160 px ceiling. On a 1x panel
// leave at least 4/3 sampling for card-sized details. Keep high-DPI badges
// at native resolution or better up to the existing maximum.
fn side(extent: f32, scale: f32) -> usize {
    let coverage = if extent <= 52. {
        64.
    } else {
        extent * (4. / 3.)
    };
    let need = (extent * scale).max(coverage);
    [64, 80, 96, 128]
        .into_iter()
        .find(|&size| size as f32 >= need)
        .unwrap_or(160)
}

#[derive(Default)]
struct Raster {
    requested: f32,
    face: Face,
    jump: bool,
    dirty: bool,
    size: usize,
    image: Option<Arc<RenderImage>>,
}

impl Raster {
    fn prepare(&mut self, face: Face, jump: bool, changed: bool) {
        self.requested = 0.;
        if changed || self.image.is_none() {
            self.face = face;
            self.jump = jump;
            self.dirty = true;
        }
    }

    fn request(&mut self, extent: f32) {
        self.requested = self.requested.max(extent);
    }

    // Returns only an atlas entry that the current frame no longer uses.
    fn refresh(&mut self, scale: f32) -> Option<Arc<RenderImage>> {
        if self.requested == 0. {
            return None;
        }
        let size = side(self.requested, scale);
        if !self.dirty && size == self.size {
            return None;
        }
        let bytes = ink::pixels(self.face, size, self.jump);
        self.dirty = false;
        // Preserve the existing GPUI id if a forced redraw is pixel-identical.
        if self.image.as_ref().and_then(|image| image.as_bytes(0)) == Some(bytes.as_slice()) {
            return None;
        }
        let image =
            crate::gpu_preview::bgra_bytes_to_render_image(size as u32, size as u32, bytes)?;
        self.size = size;
        self.image.replace(image)
    }
}

#[derive(gpui::IntoElement)]
struct Portrait(Shared);

impl gpui::RenderOnce for Portrait {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let mut raster = self.0.borrow_mut();
        if let Some(old) = raster.refresh(window.scale_factor()) {
            let _ = window.drop_image(old);
        }
        if let Some(image) = raster.image.clone() {
            crate::stage_output::contained_image(image).into_any_element()
        } else {
            div().size_full().into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_tracks_badge_card_and_monitor_density() {
        for (dip, scale, expected) in [
            (44., 1., 64),
            (52., 1., 64),
            (44., 1.5, 80),
            (44., 2., 96),
            (64., 1., 96),
            (72., 1., 96),
            (96., 1., 128),
            (96., 1.5, 160),
            (150., 1., 160),
            (150., 2., 160),
        ] {
            assert_eq!(side(dip, scale), expected);
        }
    }

    #[test]
    fn only_requested_poses_paint_and_each_pose_uses_one_atlas_entry() {
        let mut r = Raster::default();
        let face = Face::default();
        r.prepare(face, false, true);
        assert!(r.refresh(1.).is_none() && r.image.is_none());
        r.request(44.);
        r.request(96.);
        assert!(r.refresh(1.).is_none());
        assert_eq!(r.size, 128);
        let original = r.image.clone().unwrap();
        assert!(r.refresh(1.).is_none());
        assert!(Arc::ptr_eq(&original, r.image.as_ref().unwrap()));
        // No texture churn after a forced repaint that didn't change the pixels.
        r.prepare(face, false, true);
        r.request(96.);
        assert!(r.refresh(1.).is_none());
        assert!(Arc::ptr_eq(&original, r.image.as_ref().unwrap()));
        let accent = Face { pulse: 1., ..face };
        r.prepare(accent, false, true);
        r.request(96.);
        assert!(Arc::ptr_eq(&original, &r.refresh(1.).unwrap()));
        assert!(!Arc::ptr_eq(&original, r.image.as_ref().unwrap()));
        // A layout or DPI change also applies while motion is paused.
        r.prepare(accent, false, false);
        r.request(44.);
        assert!(r.refresh(1.).is_some());
        assert_eq!(r.size, 64);
        assert!(r.refresh(2.).is_some());
        assert_eq!(r.size, 96);
    }

    #[test]
    fn a_tap_splits_only_the_interactive_portrait_from_the_badge() {
        let mut portraits = Portraits::default();
        let _ = portraits.request(44., false);
        let _ = portraits.request(96., true);
        assert_eq!(portraits.normal.borrow().requested, 96.);
        assert!(portraits.touch.is_none());
        portraits
            .normal
            .borrow_mut()
            .prepare(Face::default(), false, true);
        portraits.touch = Some(Shared::default());
        let _ = portraits.request(96., true);
        let _ = portraits.request(44., false);
        assert_eq!(portraits.normal.borrow().requested, 44.);
        assert_eq!(portraits.touch.as_ref().unwrap().borrow().requested, 96.);
    }
}
