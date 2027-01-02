use super::library::Pack;
use crate::autoshow::{AutoFx, AutoShow, SectionKind, Segment, SongAnalysis, Transition};

pub(super) const PARTS: [SectionKind; 5] = SectionKind::ALL;

// Visual energy ramps only. No audio, device, MIDI or sample is embedded.
// The two returns start from shot B, rather than replaying the first lift.
const ARC: [(SectionKind, f32, f32); 7] = [
    (SectionKind::Intro, 0.19, 0.42),
    (SectionKind::BuildUp, 0.42, 0.84),
    (SectionKind::Drop, 0.94, 0.78),
    (SectionKind::Breakdown, 0.41, 0.26),
    (SectionKind::BuildUp, 0.3, 0.97),
    (SectionKind::Drop, 1.0, 0.88),
    (SectionKind::Outro, 0.59, 0.12),
];

fn level(v: f32) -> f32 {
    (v.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
}

impl Pack {
    pub(super) fn score(&self) -> SongAnalysis {
        let bpm = u32::from(self.bpm);
        // Absolute rounding prevents phase drift over the course of the set.
        let ms = |beat: u32| (beat * 60_000 + bpm / 2) / bpm;
        let mut beat = 0;
        let mut energy = Vec::new();
        let mut segments = Vec::new();
        for (bars, (kind, from, to)) in self.bars.into_iter().zip(ARC) {
            let length = u32::from(bars) * 4;
            segments.push(Segment {
                start_ms: ms(beat),
                end_ms: ms(beat + length),
                energy: level((from + to) * 0.5),
                kind,
            });
            energy.extend((0..length).map(|n| {
                let t = n as f32 / (length - 1) as f32;
                level(from + (to - from) * t)
            }));
            beat += length;
        }
        SongAnalysis {
            bpm: f32::from(self.bpm),
            duration_ms: ms(beat),
            beats_ms: (0..beat).map(ms).collect(),
            bar_origin: None,
            energy,
            segments,
        }
    }

    /// Retain AutoShow's beat grid and long-set cue limits. Re-orchestrate
    /// the generated snapshots, not the source analysis or its timestamps.
    pub(super) fn arrange(&self, show: &mut AutoShow, first: u16, tracks: &[usize]) {
        let song = &show.song;
        let mut returns = [0usize; PARTS.len()];
        for section in &mut show.sections {
            // SectionKind and ALL are defined together in the AutoShow schema.
            let part = section.segment.kind as usize;
            let shift = returns[part] % 2;
            returns[part] += 1;
            let pair = part * 2;
            let fade = (self.fade_beats[part] * 60_000.0 / song.bpm).round() as u32;
            for i in 0..section.cues.len() {
                let at = section.cues[i].at_ms;
                let end = section
                    .cues
                    .get(i + 1)
                    .map_or(section.segment.end_ms, |c| c.at_ms);
                let energy = song.energy_at(section, at);
                let cue = &mut section.cues[i];
                // Hold the foundation for two cues while the detail answers
                // the motion; the optional fourth texture holds a longer arc.
                let variants = [i / 2, i, i.div_ceil(2), i / 4];
                let gains = [
                    1.0,
                    level(0.21 + energy * 0.79),
                    level(0.08 + energy * energy * 0.88),
                    level(0.15 + energy * 0.63),
                ];
                cue.columns = [None; 4];
                cue.opacity = [0.0; 4];
                for (lane, &track) in tracks.iter().enumerate() {
                    let index = pair + (variants[lane] + shift) % 2;
                    cue.columns[track] = Some(first + index as u16);
                    cue.opacity[track] = gains[lane];
                }
                cue.fx = self.shots[pair + (i + shift) % 2].fx;
                cue.intensity = if cue.fx == AutoFx::Off {
                    0.0
                } else {
                    level(self.wet * (0.24 + 0.76 * energy))
                };
                // Headroom for the next cue even on a very short imported
                // segment. A hard cut is always represented as exactly 0 ms.
                cue.fade_ms = fade.min((end - at) / 2).min(5000);
                cue.transition = if cue.fade_ms == 0 {
                    Transition::Cut
                } else {
                    Transition::Fade
                };
            }
        }
    }
}
