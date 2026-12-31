//! Operator-only previews. Never put a reduced image in the output channel.
//! Cache by GPUI image ID, not frame number: a freeze can outlive many resizes.
use super::monitor_filter::downsample_bgra;
use crate::gpu_preview::bgra_bytes_to_render_image;
use gpui::{canvas, prelude::*, px, ImageId, ObjectFit, RenderImage};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, OnceLock,
};
use std::time::{Duration, Instant};

fn dimensions(image: &RenderImage) -> [u32; 2] {
    let size = image.size(0);
    [size.width.into(), size.height.into()]
}

// A reduced Preview has an integer pixel budget, not necessarily the exact
// pixel aspect of the show (e.g. 8192×70 becomes 512×4). Fit the original
// canvas in the desk. Program always uses the frame it actually received,
// including during a resize before the next independent output tick.
fn display_size(
    frame: &RenderImage,
    program: bool,
    [w, h]: [u32; 2],
) -> gpui::Size<gpui::DevicePixels> {
    if program || w == 0 || h == 0 {
        frame.size(0)
    } else {
        gpui::size(w.into(), h.into())
    }
}

fn reduced([w, h]: [u32; 2], factor: u8) -> Option<[u32; 2]> {
    let n = u32::from(factor);
    // Small ordinary Previews don't justify another pass or allocation.
    (matches!(n, 2 | 4)
        && u64::from(w) * u64::from(h) >= 1920 * 1080
        && w.is_multiple_of(n)
        && h.is_multiple_of(n))
    .then(|| [w / n, h / n])
}

fn scale_for(source: [u32; 2], [width, height]: [f32; 2], previous: u8) -> u8 {
    // Check both physical axes after letterboxing. Keep spare sampling
    // resolution for fractional DPI; never upscale a previously reduced frame.
    if width > 0. && height > 0. {
        for n in [4, 2] {
            // Don't churn GPU targets as a splitter jitters across a boundary.
            let margin = if previous == n { 1.20 } else { 1.25 };
            if reduced(source, n)
                .is_some_and(|[w, h]| w as f32 >= width * margin && h as f32 >= height * margin)
            {
                return n;
            }
        }
    }
    1
}

struct Entry {
    id: ImageId,
    gpu: Option<Arc<RenderImage>>,
    quarter: OnceLock<Arc<RenderImage>>,
}

impl Entry {
    fn image(&self, source: &Arc<RenderImage>, factor: u8) -> Arc<RenderImage> {
        let [w, h] = dimensions(source);
        if let Some([rw, rh]) = reduced([w, h], factor) {
            if let Some(proxy) = &self.gpu {
                let [pw, ph] = dimensions(proxy);
                if pw >= rw && ph >= rh {
                    return proxy.clone();
                }
            }
            // The fallback TAKE path mixes on the CPU. Only the native
            // post-blend proxy can be used on that frame. This also covers
            // first paint and GPU proxy failures. At 2x a direct upload is
            // cheaper than CPU filtering, so keep the original instead.
            if factor == 4 {
                if let Some(cached) = self.quarter.get() {
                    return cached.clone();
                }
                if let Some(image) = source
                    .as_bytes(0)
                    .and_then(|p| downsample_bgra(p, w, h, 4))
                    .and_then(|p| bgra_bytes_to_render_image(rw, rh, p))
                {
                    return self.quarter.get_or_init(|| image).clone();
                }
            }
        }
        source.clone()
    }
}

#[derive(Default)]
pub(crate) struct Monitors {
    // The most recent real paint hints the next submit. Always recompute
    // scale at paint time, including while the window crosses displays.
    program_factor: Arc<AtomicU8>,
    previous_factor: u8,
    retry: Option<([u32; 2], Instant)>,
    pending: Option<(ImageId, Arc<RenderImage>)>,
    displayed: Vec<Arc<Entry>>,
}

impl Monitors {
    pub(in crate::gpu_preview) fn request(&self, program: [u32; 2]) -> Option<[u32; 2]> {
        let size = reduced(program, self.program_factor.load(Ordering::Relaxed))?;
        if self
            .retry
            .is_some_and(|(failed, until)| size == failed && Instant::now() < until)
        {
            return None;
        }
        Some(size)
    }

    pub(in crate::gpu_preview) fn stage(
        &mut self,
        full: Option<&Arc<RenderImage>>,
        requested: Option<[u32; 2]>,
        proxy: Option<Arc<RenderImage>>,
    ) {
        // A device under pressure can decline the optional pass. Avoid
        // repeatedly waiting for it, without delaying a different size.
        if let Some(size) = requested {
            self.retry = proxy
                .is_none()
                .then(|| (size, Instant::now() + Duration::from_secs(2)));
        }
        // Output can tick faster than Studio paints. No atlas entry exists
        // for an unpresented proxy, so the latest one simply replaces it.
        self.pending = full.zip(proxy).map(|(image, proxy)| (image.id, proxy));
    }

    pub(in crate::gpu_preview) fn prepare(
        &mut self,
        frames: [Option<&Arc<RenderImage>>; 2],
        retired: &mut Vec<Arc<RenderImage>>,
    ) {
        self.previous_factor = self.program_factor.swap(0, Ordering::Relaxed);
        self.displayed.retain(|entry| {
            if frames.iter().flatten().any(|frame| frame.id == entry.id) {
                return true;
            }
            retired.extend(entry.gpu.iter().chain(entry.quarter.get()).cloned());
            false
        });
        let pending = self.pending.take();
        for frame in frames.into_iter().flatten() {
            if reduced(dimensions(frame), 2).is_none()
                || self.displayed.iter().any(|entry| entry.id == frame.id)
            {
                continue;
            }
            self.displayed.push(Arc::new(Entry {
                id: frame.id,
                gpu: pending
                    .as_ref()
                    .filter(|(id, _)| *id == frame.id)
                    .map(|(_, p)| p.clone()),
                quarter: OnceLock::new(),
            }));
        }
    }

    pub(crate) fn image(
        &self,
        frame: Arc<RenderImage>,
        program: bool,
    ) -> impl IntoElement + 'static {
        let native = dimensions(&frame);
        self.image_aspect(frame, program, native)
    }

    pub(crate) fn image_aspect(
        &self,
        frame: Arc<RenderImage>,
        program: bool,
        canvas_size: [u32; 2],
    ) -> impl IntoElement + 'static {
        let aspect = display_size(&frame, program, canvas_size);
        let cached = self.displayed.iter().find(|e| e.id == frame.id).cloned();
        let request = program.then(|| self.program_factor.clone());
        let previous = if program { self.previous_factor } else { 0 };
        canvas(
            |_, _, _| (),
            move |area, _, window, _| {
                if area.size.width <= px(0.) || area.size.height <= px(0.) {
                    return;
                }
                let bounds = ObjectFit::Contain.get_bounds(area, aspect);
                let image = if let Some(entry) = cached {
                    let scale = window.scale_factor();
                    let factor = scale_for(
                        dimensions(&frame),
                        [
                            f32::from(bounds.size.width) * scale,
                            f32::from(bounds.size.height) * scale,
                        ],
                        previous,
                    );
                    if let Some(request) = request {
                        request.store(factor, Ordering::Relaxed);
                    }
                    entry.image(&frame, factor)
                } else {
                    frame
                };
                let _ = window.paint_image(bounds, Default::default(), image, 0, false);
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounded_preview_grid_does_not_stretch_led_banners_or_portraits() {
        let area = gpui::Bounds::new(
            gpui::point(px(10.), px(25.)),
            gpui::size(px(1024.), px(1024.)),
        );
        for canvas in [[8192, 70], [70, 8192], [1351, 911], [911, 1351]] {
            let [w, h] = crate::workspace::monitor_size(canvas, [512, 288]);
            let frame = bgra_bytes_to_render_image(w, h, vec![47; (w * h * 4) as usize]).unwrap();
            let aspect = display_size(&frame, false, canvas);
            assert_ne!(aspect, frame.size(0));
            let bounds = ObjectFit::Contain.get_bounds(area, aspect);
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let ratio = canvas[0] as f32 / canvas[1] as f32;
            assert!((width / height / ratio - 1.).abs() < 0.0001);
            assert_eq!(width.max(height), 1024.);
            assert!((f32::from(bounds.origin.x) + width * 0.5 - 522.).abs() < 0.01);
            assert!((f32::from(bounds.origin.y) + height * 0.5 - 537.).abs() < 0.01);
            assert_eq!(display_size(&frame, true, canvas), frame.size(0));
            assert_eq!(display_size(&frame, false, [0, 0]), frame.size(0));
        }
    }

    #[test]
    fn physical_bounds_protect_fullscreen_hidpi_portrait_and_odd_canvases() {
        let source = [3840, 2160];
        let edge = [780., 438.75];
        assert_eq!(scale_for(source, edge, 4), 4);
        assert_eq!(scale_for(source, edge, 2), 2);
        assert_eq!(scale_for(source, [815., 458.4375], 4), 2);
        let scale_for = |source, display| scale_for(source, display, 0);
        assert_eq!(scale_for(source, [360., 202.5]), 4);
        assert_eq!(scale_for(source, [1080., 607.5]), 2);
        assert_eq!(scale_for(source, [1920., 1080.]), 1);
        assert_eq!(scale_for(source, [3840., 2160.]), 1);
        assert_eq!(scale_for([2160, 3840], [607.5, 1080.]), 2);
        for invalid in [0., -1., f32::INFINITY, f32::NAN] {
            assert_eq!(scale_for(source, [invalid, 202.5]), 1);
        }
        assert_eq!(scale_for([3839, 2160], [250., 140.]), 1);
        assert_eq!(scale_for([3840, 2158], [250., 140.]), 2);
        assert_eq!(scale_for([1280, 720], [250., 140.]), 1);
    }

    #[test]
    fn a_missed_optional_readback_cools_down_without_blocking_other_sizes() {
        let mut pool = Monitors::default();
        pool.program_factor.store(4, Ordering::Relaxed);
        let frame = bgra_bytes_to_render_image(1920, 1080, vec![47; 1920 * 1080 * 4]).unwrap();
        pool.stage(Some(&frame), Some([480, 270]), None);
        assert_eq!(pool.request([1920, 1080]), None);
        assert_eq!(pool.request([3840, 2160]), Some([960, 540]));
        pool.retry = Some(([480, 270], Instant::now()));
        assert_eq!(pool.request([1920, 1080]), Some([480, 270]));
    }

    #[test]
    fn compare_and_resize_share_one_proxy_and_retire_it_once() {
        let mut pool = Monitors::default();
        let mut retired = Vec::new();
        let frame = bgra_bytes_to_render_image(1920, 1080, vec![47; 1920 * 1080 * 4]).unwrap();
        let proxy = bgra_bytes_to_render_image(480, 270, vec![47; 480 * 270 * 4]).unwrap();
        pool.program_factor.store(4, Ordering::Relaxed);
        assert_eq!(pool.request([1920, 1080]), Some([480, 270]));
        pool.stage(Some(&frame), Some([480, 270]), Some(proxy.clone()));
        pool.prepare([Some(&frame), Some(&frame)], &mut retired);
        assert_eq!(pool.request([1920, 1080]), None);
        assert_eq!(pool.displayed.len(), 1);
        let entry = &pool.displayed[0];
        assert!(Arc::ptr_eq(&entry.image(&frame, 4), &proxy));
        assert!(Arc::ptr_eq(&entry.image(&frame, 2), &frame));
        assert!(Arc::ptr_eq(&entry.image(&frame, 1), &frame));
        assert!(entry.quarter.get().is_none());
        pool.prepare([Some(&frame), None], &mut retired);
        assert!(retired.is_empty());
        pool.prepare([None, None], &mut retired);
        assert_eq!(retired.len(), 1);
        assert!(Arc::ptr_eq(&retired[0], &proxy));
        assert_eq!(Arc::strong_count(&frame), 1);
    }

    #[test]
    fn skipped_program_cannot_leak_its_proxy_into_a_take_or_a_new_project() {
        let mut pool = Monitors::default();
        let mut retired = Vec::new();
        let old = bgra_bytes_to_render_image(1920, 1080, vec![11; 1920 * 1080 * 4]).unwrap();
        let stale = bgra_bytes_to_render_image(480, 270, vec![11; 480 * 270 * 4]).unwrap();
        let mixed = bgra_bytes_to_render_image(1920, 1080, vec![91; 1920 * 1080 * 4]).unwrap();
        pool.stage(Some(&old), Some([480, 270]), Some(stale.clone()));
        pool.prepare([Some(&mixed), None], &mut retired);
        assert_eq!(Arc::strong_count(&stale), 1);
        let image = pool.displayed[0].image(&mixed, 4);
        assert!(image.as_bytes(0).unwrap().iter().all(|&v| v == 91));
        assert!(Arc::ptr_eq(&image, &pool.displayed[0].image(&mixed, 4)));
        assert!(Arc::ptr_eq(&mixed, &pool.displayed[0].image(&mixed, 1)));
        pool.prepare([None, None], &mut retired);
        assert_eq!(retired.len(), 1);
        assert!(Arc::ptr_eq(&image, &retired[0]));
    }
}
