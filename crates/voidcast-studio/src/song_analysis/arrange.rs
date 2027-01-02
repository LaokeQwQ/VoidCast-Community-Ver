//! Reduce streaming observations to a portable, editable AutoShow song.
use super::{AnalysisError, Anchor, Bin, Report, BIN_MS};
use crate::autoshow::{SectionKind, Segment, SongAnalysis};
use std::collections::BTreeSet;

impl Anchor {
    fn period(self) -> f64 {
        60_000. / f64::from(self.bpm)
    }

    fn agrees(self, other: Self) -> bool {
        let steps = f64::from(self.ms.abs_diff(other.ms)) * 2. / (self.period() + other.period());
        (self.bpm - other.bpm).abs() <= self.bpm * 0.045
            && steps <= 5.2
            && (steps - steps.round()).abs() < 0.19
    }
}

/// Require a local run of compatible sample-clock pulses, not global consensus:
/// a DJ transition can have two equally valid tempi on either side of it.
fn stable(anchors: &[Anchor], duration: u32) -> Vec<Anchor> {
    let mut kept = Vec::new();
    for (i, &pulse) in anchors.iter().enumerate() {
        let nearby = &anchors[i.saturating_sub(3)..(i + 4).min(anchors.len())];
        if pulse.ms < duration && nearby.iter().filter(|&&v| pulse.agrees(v)).count() >= 4 {
            kept.push(pulse);
        }
    }
    kept
}

fn longest_bridge(anchors: &[Anchor], duration: u32) -> Option<(u32, u32)> {
    let first = anchors.first()?;
    let last = anchors.last()?;
    let pairs = anchors.windows(2).map(|p| {
        (p[0].ms, p[1].ms, p[0].period().max(p[1].period()))
    });
    // An advisory marker, not a new confidence gate. Ignore short runs of
    // missed observations and do not label them as lost audio.
    std::iter::once((0, first.ms, first.period()))
        .chain(pairs)
        .chain(std::iter::once((last.ms, duration, last.period())))
        .filter(|&(start, end, period)| {
            f64::from(end.saturating_sub(start)) >= (4. * period).max(2_000.)
        })
        .max_by_key(|&(a, b, _)| b.saturating_sub(a))
        .map(|(a, b, _)| (a, b))
}

fn changes(anchors: &[Anchor]) -> Vec<u32> {
    let mut markers = Vec::new();
    let mut previous = anchors[0].bpm;
    for window in anchors.windows(4) {
        let mean = window.iter().map(|a| a.bpm).sum::<f32>() / 4.;
        // Four mutually consistent pulses beyond the same side of the
        // deadband; a single fill should neither split the song nor count.
        if window.iter().all(|v| {
            (v.bpm - mean).abs() < mean * 0.045 && (v.bpm - previous).abs() > previous * 0.06
        }) && window[3].ms - window[0].ms < 5500
        {
            markers.push(window[0].ms);
            previous = mean;
        }
    }
    markers
}

/// Preserve measured phase, interpolate missed pulses between anchors and
/// extend only the edge tempo at each end. Never integrate one global BPM
/// over the whole song: that would drift through a change of tempo.
fn grid(anchors: &[Anchor], duration: u32) -> Vec<u32> {
    let first = anchors[0];
    let mut beats = Vec::with_capacity(anchors.len());
    let prefix = (f64::from(first.ms) / first.period() + 0.15).floor() as u32;
    for k in (1..=prefix).rev() {
        let at = f64::from(first.ms) - f64::from(k) * first.period();
        beats.push(at.round().max(0.) as u32);
    }
    beats.push(first.ms);
    for pair in anchors.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let span = f64::from(b.ms - a.ms);
        let count = (span * 2. / (a.period() + b.period())).round() as u32;
        for k in 1..count {
            beats.push(a.ms + (span * f64::from(k) / f64::from(count)).round() as u32);
        }
        beats.push(b.ms);
    }
    let last = anchors[anchors.len() - 1];
    for k in 1.. {
        let at = (f64::from(last.ms) + f64::from(k) * last.period()).round() as u32;
        if at >= duration {
            break;
        }
        beats.push(at);
    }
    beats
}

fn normalize(bins: Vec<Bin>) -> Vec<f32> {
    let mut energy: Vec<_> = bins
        .into_iter()
        .map(|bin| (bin.power / f64::from(bin.frames.max(1))).sqrt() as f32)
        .collect();
    // Keep a single hot transient from forcing the entire curve to zero.
    let mut sorted = energy.clone();
    let high = sorted.len() * 95 / 100;
    let reference = sorted
        .select_nth_unstable_by(high, f32::total_cmp)
        .1
        .max(0.005);
    for value in &mut energy {
        // Millilevel resolution keeps the portable JSON curve compact.
        *value = ((*value / reference).min(1.) * 1000.).round() / 1000.;
    }
    energy
}

fn level(energy: &[f32], start: u32, end: u32) -> f32 {
    let lo = (start / BIN_MS) as usize;
    let hi = end.div_ceil(BIN_MS) as usize;
    let interval = &energy[lo..hi.min(energy.len())];
    interval.iter().sum::<f32>() / interval.len().max(1) as f32
}

/// Snap significant level changes to actual beats, keeping the strongest
/// nearby cut. Sustained tempo changes outrank energy-only suggestions.
/// Subdivide long, steady passages into editable eight-bar phrases.
fn sections(duration: u32, beats: &[u32], energy: &[f32], changes: &[u32]) -> Vec<Segment> {
    let n = beats.len();
    let edge = |i: usize| {
        if i == 0 {
            0
        } else if i == n {
            duration
        } else {
            beats[i]
        }
    };
    // Leave room for editable cues when a long set is saved as a project.
    let gap = n.div_ceil(256).max(8);
    let mut candidates = Vec::new();
    for i in gap..n.saturating_sub(gap).saturating_add(1) {
        let left = level(energy, edge(i - 8), edge(i));
        let right = level(energy, edge(i), edge(i + 8));
        let contrast = (right - left).abs();
        if contrast >= 0.14 {
            candidates.push((i, contrast));
        }
    }
    for &at in changes {
        candidates.push((beats.partition_point(|&ms| ms < at), 2.));
    }
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut cuts = BTreeSet::from([0, n]);
    let mut insert = |i: usize, spacing: usize| {
        if cuts
            .range(i.saturating_sub(spacing - 1)..i + spacing)
            .next()
            .is_none()
        {
            cuts.insert(i);
        }
    };
    for (i, _) in candidates {
        insert(i, gap);
    }
    if n >= 3 * gap {
        insert(gap, gap);
        insert(n - gap, gap);
    }
    for i in (32..n).step_by(32) {
        insert(i, gap.max(16));
    }
    let boundaries: Vec<_> = cuts.into_iter().map(edge).collect();
    let mut result: Vec<_> = boundaries
        .windows(2)
        .map(|pair| Segment {
            start_ms: pair[0],
            end_ms: pair[1],
            energy: level(energy, pair[0], pair[1]),
            kind: SectionKind::Intro,
        })
        .collect();
    let loudest = result.iter().map(|s| s.energy).fold(0f32, f32::max);
    for i in 0..result.len() {
        let part = result[i];
        let quarter = (part.end_ms - part.start_ms) / 4;
        let rise = level(energy, part.end_ms - quarter, part.end_ms)
            - level(energy, part.start_ms, part.start_ms + quarter);
        let next = result.get(i + 1).map_or(part.energy, |s| s.energy);
        result[i].kind = if i == 0 {
            SectionKind::Intro
        } else if i + 1 == result.len() && result.len() >= 3 {
            SectionKind::Outro
        } else if rise > 0.11
            || (next > part.energy + 0.16 && result[i - 1].energy <= part.energy + 0.04)
        {
            SectionKind::BuildUp
        } else if part.energy >= loudest * 0.79 {
            SectionKind::Drop
        } else {
            SectionKind::Breakdown
        };
    }
    result
}

pub(super) fn summarize(
    duration: u32,
    bins: Vec<Bin>,
    anchors: Vec<Anchor>,
) -> Result<Report, AnalysisError> {
    let mut pulses = stable(&anchors, duration);
    let observed = pulses.iter().map(|a| a.period()).sum::<f64>();
    let coverage = (observed / f64::from(duration)).min(1.) as f32;
    if duration < 3000 || pulses.len() < 4 || coverage < 0.25 {
        return Err(AnalysisError::Uncertain);
    }
    let longest_bridge_ms = longest_bridge(&pulses, duration);
    let changes = changes(&pulses);
    let beats_ms = grid(&pulses, duration);
    let energy = normalize(bins);
    let segments = sections(duration, &beats_ms, &energy, &changes);
    let certainty = pulses.iter().map(|a| a.confidence).sum::<f32>() / pulses.len() as f32;
    let confidence = (certainty * coverage.sqrt()).clamp(0., 1.);
    // The duration-weighted median is a real local reading, not an invented
    // mean tempo halfway between two tracks.
    pulses.sort_unstable_by(|a, b| a.bpm.total_cmp(&b.bpm));
    let mut weight = 0.;
    let mut bpm = pulses[0].bpm;
    for anchor in pulses {
        weight += anchor.period();
        if weight >= observed / 2. {
            bpm = (anchor.bpm * 10.).round() / 10.;
            break;
        }
    }
    let song = SongAnalysis {
        duration_ms: duration,
        bpm,
        beats_ms,
        bar_origin: None,
        energy,
        segments,
    };
    song.validate().map_err(|_| AnalysisError::Uncertain)?;
    Ok(Report {
        song,
        confidence,
        tempo_changes: changes.len(),
        longest_bridge_ms,
    })
}

#[cfg(test)]
#[test]
fn gap_marker_uses_stable_source_anchors_and_both_edges() {
    let at = |ms| Anchor { ms, bpm: 120., confidence: 0.99 };
    assert_eq!(longest_bridge(&[], 4_000), None);
    assert_eq!(longest_bridge(&[at(500), at(1_000)], 1_999), None);
    assert_eq!(longest_bridge(&[at(500), at(2_500)], 3_000), Some((500, 2_500)));
    assert_eq!(longest_bridge(&[at(4_000), at(4_500)], 5_000), Some((0, 4_000)));
    assert_eq!(longest_bridge(&[at(100), at(500)], 6_000), Some((500, 6_000)));
    let slow = Anchor { bpm: 60., ..at(100) };
    assert_eq!(longest_bridge(&[slow, at(2_500)], 3_000), None);
}
