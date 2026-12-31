//! Move authored controls from the original timeline to an in-place export.
use super::ClipTransport;

#[derive(Debug, Clone, Copy)]
pub(crate) struct BakedTrim {
    source_duration: f32,
    start: f32,
    end: f32,
}

impl BakedTrim {
    pub(crate) fn new(duration: Option<f32>, start: f32, end: Option<f32>) -> Option<Self> {
        let source_duration = duration?;
        let end = end.unwrap_or(source_duration);
        (source_duration.is_finite()
            && 0. <= start
            && start < end
            && end <= source_duration
            && (start > 0. || end < source_duration))
            .then_some(Self {
                source_duration,
                start,
                end,
            })
    }

    // Exports may be rounded to a whole frame. Anchor the two cut boundaries
    // to the exact ends of the new file, but keep interior marks in seconds.
    fn position(self, seconds: f32, duration: f32) -> f32 {
        if seconds >= self.end {
            1.
        } else {
            ((seconds - self.start) / duration).clamp(0., 1.)
        }
    }

    fn range(self, t: ClipTransport, duration: f32) -> (f32, f32) {
        (
            self.position(t.in_norm * self.source_duration, duration),
            self.position(t.out_norm * self.source_duration, duration),
        )
    }

    pub(crate) fn compatible(self, t: ClipTransport) -> bool {
        let (lo, hi) = self.range(t, self.end - self.start);
        hi - lo >= 0.05 - f32::EPSILON / 2.
    }

    /// Returns true if a concurrent edit or frame rounding forced a minimum range.
    pub(crate) fn remap(self, t: &mut ClipTransport, duration: f32) -> bool {
        let duration = if duration.is_finite() && duration > 0. {
            duration
        } else {
            self.end - self.start
        };
        let (lo, hi) = self.range(*t, duration);
        let adjusted = hi - lo < 0.05 - f32::EPSILON / 2.;
        t.in_norm = lo.min(0.95);
        t.out_norm = hi.max(t.in_norm + 0.05).min(1.);
        t.duration = duration;
        for cue in &mut t.cues {
            *cue = cue.and_then(|value| {
                let seconds = value * self.source_duration;
                (self.start..=self.end)
                    .contains(&seconds)
                    .then(|| self.position(seconds, duration))
            });
        }
        if !matches!(t.cues.get(usize::from(t.active_cue)), Some(Some(_))) {
            t.active_cue = t.cues.iter().position(Option::is_some).unwrap_or_default() as u8;
        }
        let (lo, hi) = t.range();
        let head = self.position(t.head * self.source_duration, duration);
        // Match a manual trim: a moving head at OUT resumes at IN, while
        // a parked one may stay on the final frame.
        t.seek(if t.playing && head >= hi {
            lo
        } else {
            head.clamp(lo, hi)
        });
        adjusted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_marks_keep_interior_seconds_when_encoder_rounds_the_last_frame() {
        let cut = BakedTrim::new(Some(10.), 2., Some(8.)).unwrap();
        let mut t = ClipTransport {
            in_norm: 0.2,
            out_norm: 0.8,
            head: 0.5,
            cues: [Some(0.1), Some(0.2), Some(0.5), Some(0.8), Some(0.9), None],
            ..Default::default()
        };
        assert!(!cut.remap(&mut t, 6.04));
        assert_eq!((t.in_norm, t.out_norm), (0., 1.));
        assert_eq!(
            t.cues,
            [None, Some(0.), Some(3. / 6.04), Some(1.), None, None]
        );
        assert_eq!(t.active_cue, 1);
        assert!((t.position_seconds() - 3.).abs() < 1e-5);
    }

    #[test]
    fn invalid_and_full_length_exports_do_not_change_marks() {
        for duration in [None, Some(f32::NAN), Some(f32::INFINITY), Some(0.)] {
            assert!(BakedTrim::new(duration, 1., None).is_none());
        }
        for (start, end) in [(0., None), (0., Some(10.)), (3., Some(3.)), (11., None)] {
            assert!(BakedTrim::new(Some(10.), start, end).is_none());
        }
        let cut = BakedTrim::new(Some(10.), 2., None).unwrap();
        let mut t = ClipTransport {
            in_norm: 0.5,
            out_norm: 0.8,
            ..Default::default()
        };
        assert!(!cut.remap(&mut t, f32::NAN));
        assert_eq!((t.duration, t.in_norm, t.out_norm), (8., 0.375, 0.75));
        t.in_norm = 0.05;
        t.out_norm = 0.1;
        assert!(!cut.compatible(t));
        assert!(cut.remap(&mut t, 8.));
        assert_eq!((t.in_norm, t.out_norm), (0., 0.05));
    }
}
