//! Scale Preview to the operator display, never resize Program or TAKE.
mod monitor;
mod monitor_filter;
pub(super) use monitor::Monitors;

pub(super) const SIZES: [[u32; 2]; 4] = [[512, 288], [768, 432], [960, 540], [1280, 720]];

#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Auto,
    Economy,
    Detail,
}

#[derive(Default)]
pub(super) struct Quality {
    mode: Mode,
    viewport_width: u32,
    fullscreen: bool,
    slow: u8,
    fast: u8,
    backed_off: bool,
}

impl Quality {
    pub(super) fn select(&mut self, level: u8) {
        let mode = match level {
            1 => Mode::Economy,
            2 => Mode::Detail,
            _ => Mode::Auto,
        };
        if mode != self.mode {
            self.mode = mode;
            self.slow = 0;
            self.fast = 0;
            self.backed_off = false;
        }
    }

    pub(super) fn viewport(&mut self, physical_width: f32, fullscreen: bool) {
        // Ignore minimized and intermediate zero-sized layouts. A finite set
        // of targets keeps live resize from allocating one staging buffer per pixel.
        if physical_width.is_finite() && physical_width > 0. {
            self.viewport_width = physical_width.round() as u32;
            self.fullscreen = fullscreen;
        }
    }

    pub(super) fn size(&self, gpu: bool) -> [u32; 2] {
        if !gpu || self.mode == Mode::Economy || self.backed_off {
            return SIZES[0];
        }
        if self.mode == Mode::Detail {
            return SIZES[3];
        }
        let tier = match self.viewport_width {
            0..=1279 => 0,
            1280..=1919 => 1,
            1920..=2559 => 2,
            _ => 3,
        };
        SIZES[(tier + usize::from(self.fullscreen)).min(SIZES.len() - 1)]
    }

    // Even Detail must not retry a rejected allocation every repaint.
    // Retry only after sustained successful small readbacks or a mode change.
    pub(super) fn reject_target(&mut self) {
        self.fast = 0;
        self.slow = 0;
        self.backed_off = true;
    }

    // Read when opening a decoder, not when resizing a window. A running
    // layer and its Preview must never split into two FFmpeg workers.
    pub(super) fn video_hd(&self, program_width: u32, gpu: bool) -> bool {
        gpu && match self.mode {
            Mode::Auto => program_width >= 1920,
            Mode::Economy => false,
            Mode::Detail => true,
        }
    }

    // Short readback spikes during warmup are common. Require sustained
    // pressure before reducing Preview and ample headroom to recover.
    pub(super) fn observe(&mut self, elapsed_ms: f32) {
        if self.backed_off {
            self.fast = if self.mode == Mode::Detail || elapsed_ms < 11. {
                self.fast.saturating_add(1)
            } else {
                0
            };
            if self.fast >= 120 {
                self.fast = 0;
                self.backed_off = false;
            }
        } else if self.mode == Mode::Auto {
            self.slow = if elapsed_ms > 20. {
                self.slow.saturating_add(2)
            } else {
                self.slow.saturating_sub(1)
            };
            if self.slow >= 12 {
                self.slow = 0;
                self.backed_off = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_tracks_display_pixels_and_fullscreen_but_preserves_software_budget() {
        let mut q = Quality::default();
        for (width, normal, full) in [
            (960, 512, 768),
            (1600, 768, 960),
            (1920, 960, 1280),
            (3840, 1280, 1280),
        ] {
            q.viewport(width as f32, false);
            assert_eq!(q.size(true)[0], normal);
            q.viewport(width as f32, true);
            assert_eq!(q.size(true)[0], full);
            q.viewport(f32::NAN, false);
            q.viewport(0., false);
            assert_eq!(q.size(true)[0], full);
            assert_eq!(q.size(false), SIZES[0]);
        }
        assert!(q.video_hd(1920, true));
        assert!(!q.video_hd(768, true));
        assert!(!q.video_hd(3840, false));
        q.select(1);
        assert_eq!(q.size(true), SIZES[0]);
        assert!(!q.video_hd(3840, true));
        q.select(2);
        assert_eq!(q.size(true), SIZES[3]);
        assert_eq!(q.size(false), SIZES[0]);
        assert!(q.video_hd(768, true));
        q.select(255);
        assert!(!q.video_hd(768, true));
    }

    #[test]
    fn a_rejected_detail_target_cools_down_but_does_not_change_the_decode_budget() {
        let mut q = Quality::default();
        q.select(2);
        q.reject_target();
        for _ in 0..120 {
            assert_eq!(q.size(true), SIZES[0]);
            assert!(q.video_hd(768, true));
            q.select(2);
            q.observe(14.);
        }
        assert_eq!(q.size(true), SIZES[3]);
        q.reject_target();
        q.select(0);
        q.viewport(1920., false);
        assert_eq!(q.size(true), SIZES[2]);
    }

    #[test]
    fn sustained_pressure_is_not_a_per_frame_quality_switch() {
        let mut q = Quality::default();
        q.viewport(2560., false);
        for _ in 0..5 {
            q.observe(60.);
            assert_eq!(q.size(true), SIZES[3]);
        }
        q.observe(21.);
        assert_eq!(q.size(true), SIZES[0]);
        assert!(q.video_hd(1920, true));
        for _ in 0..119 {
            q.observe(7.);
            q.select(0);
            assert_eq!(q.size(true), SIZES[0]);
        }
        q.observe(7.);
        assert_eq!(q.size(true), SIZES[3]);
        q.select(2);
        for _ in 0..200 {
            q.observe(100.)
        }
        assert_eq!(q.size(true), SIZES[3]);
    }
}
