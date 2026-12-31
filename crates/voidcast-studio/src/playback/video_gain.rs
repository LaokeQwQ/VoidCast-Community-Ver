//! Static picture metering on the existing decoder worker. No additional file
//! reads, decode runs, frame buffers, or automatic writes to a live transport.
use super::{Pixels, poster_cache::Fingerprint};
use crate::workspace::ClipTransport;
use std::time::{Duration, Instant};

const FRAMES: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    Dark,
    Ready(u16),
}

pub(super) struct Entry {
    stamp: Option<Fingerprint>,
    pub(super) epoch: u64,
    pub(super) reading: Reading,
}

impl Entry {
    pub(super) fn reusable(&self, stamp: Option<&Fingerprint>, epoch: u64) -> bool {
        self.epoch == epoch
            && stamp.is_some()
            && self.stamp.as_ref() == stamp
            && matches!(self.reading, Reading::Ready(_))
    }
}

#[derive(Default)]
pub(super) struct Meter {
    stamp: Option<Fingerprint>,
    epoch: u64,
    values: [u16; FRAMES],
    used: usize,
    next: Option<Instant>,
    deadline: Option<Instant>,
    dark_samples: u8,
    dark_sent: bool,
    frame_limit: Option<usize>,
}

impl Meter {
    pub(super) fn start(stamp: Option<&Fingerprint>, epoch: u64) -> Self {
        Self {
            stamp: stamp.cloned(),
            epoch,
            ..Self::default()
        }
    }

    /// A trimmed loop may reopen the decoder before the usual seven samples.
    /// Finish on the current pass, leaving enough time to publish the result.
    pub(super) fn limit_pass(&mut self, seconds: f32) {
        if seconds.is_finite() && seconds > 0. {
            self.frame_limit = Some(((seconds / 0.22) as usize).clamp(1, FRAMES));
        }
    }

    // Only invoked until a result is available. Paused and very short one-shots
    // can finish on fewer frames; a black lead-in never becomes a gain boost.
    pub(super) fn observe(
        &mut self,
        frame: Option<&Pixels>,
        paused: bool,
        now: Instant,
    ) -> Option<Entry> {
        if self.used == FRAMES {
            return None;
        }
        if let Some(pixels) = frame.filter(|_| self.next.is_none_or(|at| now >= at)) {
            if let Some(pct) = measure(pixels) {
                self.values[self.used] = pct;
                self.used += 1;
                self.deadline.get_or_insert(now + Duration::from_secs(2));
            } else if self.used == 0 {
                self.dark_samples = self.dark_samples.saturating_add(1);
            }
            // Spend at most 720 pixel reads per sample. Back off on slates.
            let delay = if self.used == 0 && self.dark_samples >= 4 {
                650
            } else {
                170
            };
            self.next = Some(now + Duration::from_millis(delay));
        }
        let reading = if self.used > 0
            && (self.used >= self.frame_limit.unwrap_or(FRAMES)
                || paused
                || self.deadline.is_some_and(|at| now >= at))
        {
            let values = &mut self.values[..self.used];
            values.sort_unstable();
            let median = (values[(self.used - 1) / 2] + values[self.used / 2]).div_ceil(2);
            self.used = FRAMES;
            Reading::Ready(median)
        } else if self.used == 0
            && !self.dark_sent
            && (self.dark_samples >= 4 || paused && self.dark_samples != 0)
        {
            self.dark_sent = true;
            Reading::Dark
        } else {
            return None;
        };
        Some(Entry {
            stamp: self.stamp.clone(),
            epoch: self.epoch,
            reading,
        })
    }
}

// Sample a bounded centre-of-cell grid on the decoded BGRA image. Ignore
// black bars, transparent margins, and almost-empty or blown-out frames.
fn measure((w, h, bytes): &Pixels) -> Option<u16> {
    let (w, h) = (*w as usize, *h as usize);
    if w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(4)? > bytes.len() {
        return None;
    }
    let (cols, rows) = (w.min(36), h.min(20));
    let mut luma = [0u16; 256];
    let mut peaks = [0u16; 256];
    let mut n = 0usize;
    for y in 0..rows {
        let row = ((2 * y + 1) * h / (2 * rows)) * w;
        for x in 0..cols {
            let i = (row + (2 * x + 1) * w / (2 * cols)) * 4;
            if bytes[i + 3] < 128 {
                continue;
            }
            let b = usize::from(bytes[i]);
            let g = usize::from(bytes[i + 1]);
            let r = usize::from(bytes[i + 2]);
            let y = (54 * r + 183 * g + 19 * b + 128) >> 8;
            if y < 10 {
                continue;
            }
            luma[y] += 1;
            peaks[r.max(g).max(b)] += 1;
            n += 1;
        }
    }
    if n * 8 < rows * cols {
        return None;
    }
    let quantile = |hist: &[u16; 256], p: usize| {
        let mut count = 0usize;
        hist.iter()
            .position(|&v| {
                count += usize::from(v);
                count * 100 >= n * p
            })
            .unwrap_or(255)
    };
    let mid = quantile(&luma, 60);
    if !(17..=237).contains(&mid) {
        return None;
    }
    // Match the native shoulder y = g*x / (1 + (g-1)*x). Aim for an
    // ungraded midtone while leaving already-balanced clips untouched.
    let target = 104.;
    let mut gain = if (94..=114).contains(&mid) {
        100.
    } else {
        let x = mid as f32;
        100. * target * (255. - x) / (x * (255. - target))
    };
    if gain > 100. {
        // Use peak channel, not luma: saturated neon still needs headroom.
        let cap = match (quantile(&peaks, 90), quantile(&peaks, 98)) {
            (240.., _) => 110.,
            (_, 235..) => 125.,
            (_, 210..) => 148.,
            _ => 180.,
        };
        gain = gain.min(cap);
    }
    let range = ClipTransport::VIDEO_GAIN_RANGE;
    Some((gain.round() as u16).clamp(*range.start(), *range.end()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn solid(v: u8) -> Pixels {
        (36, 20, Arc::new([v, v, v, 255].repeat(720)))
    }

    #[test]
    fn picture_meter_rejects_slates_mattes_flashes_and_damaged_buffers() {
        for v in [0, 8, 14, 255] {
            assert_eq!(measure(&solid(v)), None);
        }
        for frame in [
            (0, 1, Arc::new(vec![])),
            (u32::MAX, u32::MAX, Arc::new(vec![])),
            (10, 10, Arc::new(vec![255; 397])),
            (1, 1, Arc::new(vec![40, 40, 40, 0])),
        ] {
            assert_eq!(measure(&frame), None);
        }
        let mut title = solid(0);
        Arc::make_mut(&mut title.2)[0..4 * 60].copy_from_slice(&[55, 55, 55, 255].repeat(60));
        assert_eq!(measure(&title), None);
    }

    #[test]
    fn picture_meter_is_resolution_independent_and_protects_neon() {
        assert_eq!(measure(&solid(43)), Some(180));
        assert_eq!(measure(&solid(108)), Some(100));
        assert_eq!(measure(&solid(199)), Some(70));
        let mut frame = solid(43);
        Arc::make_mut(&mut frame.2)[0..4 * 30].copy_from_slice(&[250, 18, 29, 255].repeat(30));
        assert_eq!(measure(&frame), Some(125));
        Arc::make_mut(&mut frame.2)[0..4 * 110].copy_from_slice(&[250, 18, 29, 255].repeat(110));
        assert_eq!(measure(&frame), Some(110));
        assert_eq!(measure(&(1, 1, Arc::new(vec![43, 43, 43, 255]))), Some(180));
    }

    #[test]
    fn picture_meter_skips_lead_in_throttles_samples_and_locks_the_median() {
        let mut meter = Meter::start(None, 55);
        let start = Instant::now();
        let mut feed = |second, value| {
            meter.observe(
                Some(&solid(value)),
                false,
                start + Duration::from_secs(second),
            )
        };
        for i in 0..3 {
            assert!(feed(i, 0).is_none());
        }
        assert_eq!(feed(3, 0).unwrap().reading, Reading::Dark);
        assert!(feed(4, 50).is_none());
        for _ in 0..80 {
            assert!(feed(4, 190).is_none());
        }
        assert!(feed(5, 180).is_none());
        let result = feed(6, 45).unwrap();
        assert_eq!(result.reading, Reading::Ready(180));
        assert_eq!(result.epoch, 55);
        assert!(!result.reusable(None, 55));
        assert!(feed(7, 175).is_none());
    }

    #[test]
    fn picture_meter_finishes_a_short_trim_and_can_wait_through_paused_black() {
        let mut meter = Meter::default();
        meter.limit_pass(0.19);
        let now = Instant::now();
        assert!(meter.observe(Some(&solid(0)), false, now).is_none());
        assert_eq!(
            meter.observe(None, true, now).unwrap().reading,
            Reading::Dark
        );
        assert!(meter.observe(None, true, now).is_none());
        assert_eq!(
            meter
                .observe(Some(&solid(55)), false, now + Duration::from_secs(1))
                .unwrap()
                .reading,
            Reading::Ready(180)
        );
    }

    #[test]
    fn picture_meter_finalizes_on_seven_frames_or_a_pause_not_every_beat() {
        let start = Instant::now();
        let mut meter = Meter::default();
        for i in 0..7 {
            let at = start + Duration::from_millis(180 * i);
            let frame = solid(if i % 2 == 0 { 108 } else { 196 });
            let value = meter.observe(Some(&frame), false, at);
            assert_eq!(
                value.map(|v| v.reading),
                (i == 6).then_some(Reading::Ready(100))
            );
        }
        let mut meter = Meter::default();
        assert!(meter.observe(Some(&solid(191)), false, start).is_none());
        assert_eq!(
            meter.observe(None, true, start).unwrap().reading,
            Reading::Ready(70)
        );
    }
}
