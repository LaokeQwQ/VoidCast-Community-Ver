//! Explicit metrical correction for the AutoShow builder. Reinterpret the
//! measured grid, never the audio clock, source duration or confidence.
use super::{AnalysisError, SongAnalysis};
use AnalysisError::InvalidRate;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridRate {
    #[default]
    Original,
    /// Keep pulses 1, 3, 5, ... in the source grid.
    HalfFirst,
    /// Keep pulses 2, 4, 6, ... in the source grid.
    HalfSecond,
    Double,
}

impl GridRate {
    pub const ALL: [Self; 4] = [
        Self::Original,
        Self::HalfFirst,
        Self::HalfSecond,
        Self::Double,
    ];

    pub fn label(self, english: bool) -> &'static str {
        use crate::msg::{desk, get};
        get(
            english,
            match self {
                Self::Original => desk::SONG_GRID_ORIGINAL,
                Self::HalfFirst => desk::SONG_GRID_HALF_FIRST,
                Self::HalfSecond => desk::SONG_GRID_HALF_SECOND,
                Self::Double => desk::SONG_GRID_DOUBLE,
            },
        )
    }

    /// Cheap display value; never clamp an out-of-range interpretation.
    pub fn bpm(self, original_bpm: f32) -> f32 {
        match self {
            Self::Original => original_bpm,
            Self::HalfFirst | Self::HalfSecond => original_bpm * 0.5,
            Self::Double => original_bpm * 2.,
        }
    }

    /// Always pass the unmodified report. Changing phase or returning to
    /// Original must not compound an earlier correction or lose source beats.
    pub fn apply(self, original: &SongAnalysis) -> Result<SongAnalysis, AnalysisError> {
        original.validate().map_err(|_| InvalidRate)?;
        if self == Self::Original {
            return Ok(original.clone());
        }
        let bpm = self.bpm(original.bpm);
        let source = &original.beats_ms;
        if !(20.0..=300.).contains(&bpm) || source.len() < 2 {
            return Err(InvalidRate);
        }
        let beats_ms = if self == Self::Double {
            subdivide(source, original.duration_ms)?
        } else {
            let phase = usize::from(self == Self::HalfSecond);
            source.iter().skip(phase).step_by(2).copied().collect()
        };
        if beats_ms.len() < 2 {
            return Err(InvalidRate);
        }

        let mut segments = original.segments.clone();
        let mut previous = 0;
        for i in 1..segments.len() {
            let part = original.segments[i];
            // A snap may not cross the next source boundary or collapse a
            // section. If a short section has no legal target, fail atomically.
            let lo = beats_ms.partition_point(|&t| t <= previous);
            let hi = beats_ms.partition_point(|&t| t < part.end_ms);
            let candidates = beats_ms.get(lo..hi).ok_or(InvalidRate)?;
            let mid = candidates.partition_point(|&t| t < part.start_ms);
            let left = mid.checked_sub(1).and_then(|j| candidates.get(j));
            let right = candidates.get(mid);
            // Prefer the later pulse on a tie to avoid an early drop.
            let cut = match (left, right) {
                (Some(&a), Some(&b)) if part.start_ms - a < b - part.start_ms => a,
                (_, Some(&b)) => b,
                (Some(&a), None) => a,
                _ => return Err(InvalidRate),
            };
            segments[i - 1].end_ms = cut;
            segments[i].start_ms = cut;
            previous = cut;
        }

        // An explicit downbeat cannot silently move to a different pulse.
        // Reset alignment before choosing a half-grid that excludes it.
        let bar_origin = original.bar_origin.map(|p| {
            beats_ms.binary_search(&source[usize::from(p)])
                .map(|i| (i % 4) as u8).map_err(|_| InvalidRate)
        }).transpose()?;
        let song = SongAnalysis {
            bar_origin,
            bpm,
            beats_ms,
            segments,
            duration_ms: original.duration_ms,
            energy: original.energy.clone(),
        };
        // The project model owns the grid-size limit and coverage invariants.
        song.validate().map_err(|_| InvalidRate)?;
        Ok(song)
    }
}

/// Insert local midpoints instead of rebuilding a fixed grid from median BPM.
/// Fill at most one partial interval on each edge, never past the source.
fn subdivide(source: &[u32], duration: u32) -> Result<Vec<u32>, AnalysisError> {
    let mut beats = Vec::with_capacity(source.len() * 2 + 1);
    let first_step = source[1] - source[0];
    if source[0] < first_step {
        if let Some(early) = source[0].checked_sub(first_step.div_ceil(2)) {
            beats.push(early);
        }
    }
    for pair in source.windows(2) {
        let gap = pair[1] - pair[0];
        if gap < 2 {
            return Err(InvalidRate);
        }
        beats.extend([pair[0], pair[0] + gap.div_ceil(2)]);
    }
    let last = source.len() - 1;
    beats.push(source[last]);
    let step = source[last] - source[last - 1];
    let tail = source[last] + step.div_ceil(2);
    if duration - source[last] <= step && tail < duration {
        beats.push(tail);
    }
    Ok(beats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autoshow::{SectionKind, Segment};

    #[test]
    fn rate_preserves_the_physical_marker_or_refuses_to_move_it() {
        let mut s = song();
        s.bar_origin = Some(1);
        assert_eq!(GridRate::HalfFirst.apply(&s), Err(InvalidRate));
        let half = GridRate::HalfSecond.apply(&s).unwrap();
        assert_eq!(half.bar_origin, Some(0));
        assert_eq!(half.beats_ms[0], s.beats_ms[1]);
        let fast = GridRate::Double.apply(&s).unwrap();
        assert_eq!(fast.beats_ms[usize::from(fast.bar_origin.unwrap())], s.beats_ms[1]);
    }

    fn song() -> SongAnalysis {
        SongAnalysis {
            duration_ms: 3900,
            bpm: 120.,
            beats_ms: vec![100, 600, 1100, 1600, 2100, 2500, 2900, 3300, 3700],
            bar_origin: None,
            energy: vec![0.1, 0.24, 0.78, 0.98, 0.72],
            segments: vec![
                Segment {
                    start_ms: 0,
                    end_ms: 1600,
                    kind: SectionKind::Intro,
                    energy: 0.2,
                },
                Segment {
                    start_ms: 1600,
                    end_ms: 2900,
                    kind: SectionKind::Drop,
                    energy: 0.9,
                },
                Segment {
                    start_ms: 2900,
                    end_ms: 3900,
                    kind: SectionKind::Outro,
                    energy: 0.4,
                },
            ],
        }
    }

    #[test]
    fn both_half_time_phases_follow_measured_changes_and_snap_shared_boundaries() {
        let original = song();
        let first = GridRate::HalfFirst.apply(&original).unwrap();
        let second = GridRate::HalfSecond.apply(&original).unwrap();
        assert_eq!(first.beats_ms, [100, 1100, 2100, 2900, 3700]);
        assert_eq!(second.beats_ms, [600, 1600, 2500, 3300]);
        assert_eq!(first.bpm, 60.);
        assert_eq!(second.bpm, 60.);
        assert_eq!(
            [first.segments[1].start_ms, first.segments[1].end_ms],
            [2100, 2900]
        );
        assert_eq!(
            [second.segments[1].start_ms, second.segments[1].end_ms],
            [1600, 3300]
        );
        for value in [first, second] {
            value.validate().unwrap();
            assert_eq!(value.duration_ms, original.duration_ms);
            assert_eq!(value.energy, original.energy);
            for (a, b) in original.segments.iter().zip(value.segments.iter()) {
                assert_eq!((a.kind, a.energy), (b.kind, b.energy));
            }
        }
        assert_eq!(GridRate::Original.apply(&original).unwrap(), song());
        assert_eq!(original, song());
    }

    #[test]
    fn double_grid_preserves_anchors_inserts_local_midpoints_and_clips_the_tail() {
        let mut input = song();
        let fast = GridRate::Double.apply(&input).unwrap();
        assert_eq!(fast.bpm, 240.);
        assert_eq!(
            fast.beats_ms,
            [
                100, 350, 600, 850, 1100, 1350, 1600, 1850, 2100, 2300, 2500, 2700, 2900, 3100,
                3300, 3500, 3700
            ]
        );
        assert_eq!(fast.segments, input.segments);
        assert_eq!(fast.energy, input.energy);
        input.beats_ms = vec![400, 901, 1402, 1903, 2404, 2905, 3406];
        let clipped = GridRate::Double.apply(&input).unwrap();
        assert_eq!(&clipped.beats_ms[..4], &[149, 400, 651, 901]);
        assert_eq!(clipped.beats_ms.last(), Some(&3657));
        assert!(input.beats_ms.iter().all(|t| clipped.beats_ms.contains(t)));
        assert!(clipped
            .segments
            .iter()
            .skip(1)
            .all(|s| clipped.beats_ms.contains(&s.start_ms)));
    }

    #[test]
    fn impossible_rates_or_missing_targets_return_no_partial_timeline() {
        let mut s = song();
        s.bpm = 151.;
        assert_eq!(GridRate::Double.apply(&s), Err(InvalidRate));
        s.bpm = 39.;
        assert_eq!(GridRate::HalfFirst.apply(&s), Err(InvalidRate));
        s.bpm = 120.;
        s.beats_ms = vec![0, 1, 1000, 2000];
        assert_eq!(GridRate::Double.apply(&s), Err(InvalidRate));
        assert_eq!(GridRate::HalfFirst.apply(&s), Err(InvalidRate));
        s.beats_ms.clear();
        assert_eq!(GridRate::HalfSecond.apply(&s), Err(InvalidRate));
        s.energy[0] = f32::NAN;
        assert_eq!(GridRate::Original.apply(&s), Err(InvalidRate));
    }

    #[test]
    fn doubling_a_dense_grid_respects_the_project_beat_limit() {
        let mut s = song();
        s.duration_ms = 7_200_000;
        s.segments.last_mut().unwrap().end_ms = s.duration_ms;
        s.beats_ms = (0..20_000).map(|i| i * 360).collect();
        s.validate().unwrap();
        assert_eq!(GridRate::Double.apply(&s), Err(InvalidRate));
    }
}
