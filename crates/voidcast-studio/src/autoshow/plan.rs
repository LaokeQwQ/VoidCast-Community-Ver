//! Beat scheduling and arrangement. Only a song fingerprint (beat times,
//! section energy) and stable slot coordinates are needed for playback.
use super::{catalog::Catalog, *};

fn quantize(value: f32) -> f32 {
    (value.clamp(0., 1.) * 1000.).round() / 1000.
}

fn beat_ms(bpm: f32, beat: u32) -> u32 {
    (60_000. * f64::from(beat) / f64::from(bpm)).round() as u32
}

impl SongAnalysis {
    /// No-file workflow: a provisional five-part arrangement on the local
    /// clock. This is a tempo preset, not a claim of analysing live audio.
    pub fn preset(bpm: f32, duration_ms: u32) -> Self {
        let bpm = if bpm.is_finite() {
            bpm.clamp(20., 300.)
        } else {
            120.
        };
        let duration_ms = duration_ms.clamp(1, MAX_DURATION_MS);
        let beats_ms: Vec<_> = (0..MAX_BEATS as u32)
            .map(|n| beat_ms(bpm, n))
            .take_while(|&ms| ms < duration_ms)
            .collect();
        let count = beats_ms.len();
        let stride = if count >= 24 { 4 } else { 1 };
        let mut segments = Vec::new();
        let mut start_ms = 0;
        for (i, (boundary, energy)) in [(16, 0.25), (36, 0.63), (64, 0.95), (84, 0.44), (100, 0.21)]
            .into_iter()
            .enumerate()
        {
            // Interior changes prefer downbeats; the last partial bar
            // still belongs to the outro, even for non-integral BPM.
            let end_ms = if boundary == 100 {
                duration_ms
            } else {
                let index = (count * boundary / 100 / stride).max(1) * stride;
                beats_ms.get(index).copied().unwrap_or(duration_ms)
            };
            if end_ms > start_ms {
                segments.push(Segment {
                    start_ms,
                    end_ms,
                    kind: SectionKind::ALL[i],
                    energy,
                });
                start_ms = end_ms;
            }
        }
        let mut song = Self {
            duration_ms,
            bpm,
            beats_ms,
            bar_origin: None,
            segments,
            energy: Vec::new(),
        };
        let bins = count.clamp(1, 512);
        for i in 0..bins {
            let at = (i as u64 * u64::from(duration_ms) / bins as u64) as u32;
            let seg = song.segments[song.segments.partition_point(|x| x.end_ms <= at)];
            let fraction = (at - seg.start_ms) as f32 / (seg.end_ms - seg.start_ms) as f32;
            let value = match seg.kind {
                SectionKind::Intro => 0.15 + 0.26 * fraction,
                SectionKind::BuildUp => 0.41 + 0.53 * fraction,
                SectionKind::Outro => 0.37 - 0.29 * fraction,
                _ => seg.energy,
            };
            song.energy.push(quantize(value));
        }
        song
    }

    // Keep fine-grained analysis available to the caller, but reduce long
    // waveforms uniformly before embedding. Beat and cue times stay exact.
    fn compress_curve(&mut self) {
        const BINS: usize = 4096;
        let len = self.energy.len();
        if len > BINS {
            self.energy = (0..BINS)
                .map(|i| {
                    let part = &self.energy[i * len / BINS..(i + 1) * len / BINS];
                    quantize(part.iter().sum::<f32>() / part.len() as f32)
                })
                .collect();
        }
    }

    pub(crate) fn energy_at(&self, section: &Section, at: u32) -> f32 {
        let index =
            (u64::from(at) * self.energy.len() as u64 / u64::from(self.duration_ms)) as usize;
        let sample = self
            .energy
            .get(index)
            .copied()
            .unwrap_or(section.segment.energy);
        quantize(sample * 0.36 + section.segment.energy * 0.14 + section.strength * 0.5)
    }

    fn times(&self, section: &Section) -> Vec<u32> {
        let seg = section.segment;
        let step = section.beats_per_cue;
        let mut times = vec![seg.start_ms];
        if self.beats_ms.is_empty() {
            // Round cumulative offsets, not successive beat durations.
            times.extend(
                (1..=MAX_BEATS as u32)
                    .map(|n| {
                        seg.start_ms
                            .saturating_add(beat_ms(self.bpm, n * u32::from(step)))
                    })
                    .take_while(|&ms| ms < seg.end_ms),
            );
        } else {
            let start = self.beats_ms.partition_point(|&ms| ms <= seg.start_ms);
            let end = self.beats_ms.partition_point(|&ms| ms < seg.end_ms);
            // Preserve every section's mandatory opening cue. For explicit
            // calibration, align subsequent periodic cuts only; keep the
            // requested spacing and never insert a pickup before the cut.
            let mut skip = usize::from(step) - 1;
            if let Some(origin) = self.bar_origin {
                let stride = usize::from(step);
                let cycle = if stride % 4 == 0 { 4 } else if stride % 2 == 0 { 2 } else { 1 };
                let delta = (usize::from(origin) + cycle - (start + skip) % cycle) % cycle;
                // Nearest aligned beat, prefer later on a tie. For any
                // nonzero adjustment stride >= cycle, so skip cannot wrap.
                if delta * 2 > cycle {
                    skip -= cycle - delta;
                } else {
                    skip += delta;
                }
            }
            times.extend(
                self.beats_ms[start..end]
                    .iter()
                    .skip(skip)
                    .step_by(usize::from(step))
                    .copied(),
            );
        }
        times
    }
}

impl Style {
    pub(super) fn rate(self, segment: Segment) -> u16 {
        use SectionKind::*;
        let base = match self {
            Self::Techno | Self::Edm => 4,
            Self::House | Self::Trap | Self::Livehouse => 8,
            Self::Guofeng | Self::Corporate => 16,
            Self::Ambient => 32,
        };
        match segment.kind {
            Intro | Outro => base * 4,
            Breakdown => base * 2,
            Drop if segment.energy >= 0.8 && matches!(self, Self::Techno | Self::Edm) => base / 2,
            Drop | BuildUp => base,
        }
    }

    pub(super) fn strength(self, segment: Segment) -> f32 {
        let bias = match self {
            Self::Edm | Self::Techno | Self::Trap => 0.12,
            Self::House | Self::Livehouse => 0.04,
            Self::Guofeng => -0.04,
            Self::Corporate | Self::Ambient => -0.18,
        };
        quantize((segment.energy + bias).clamp(0.12, 1.))
    }

    fn effect(self, part: SectionKind, n: u32, energy: f32) -> AutoFx {
        use AutoFx::*;
        if energy < 0.30 || matches!(part, SectionKind::Intro | SectionKind::Outro) {
            return Off;
        }
        let accents = match self {
            Self::Techno => [Mirror, Glitch, Off, Kaleidoscope],
            Self::Edm => [Bloom, Kaleidoscope, Mirror, Bloom],
            Self::House => [Bloom, Mirror, Off, Kaleidoscope],
            Self::Trap => [Glitch, Mirror, Glitch, Off],
            Self::Guofeng => [Bloom, Off, Mirror, Off],
            Self::Livehouse => [Bloom, Mirror, Off, Bloom],
            Self::Corporate | Self::Ambient => [Bloom, Off, Off, Off],
        };
        accents[n as usize % accents.len()]
    }

    fn transition(self, segment: Segment, n: u32, energy: f32) -> Transition {
        if !matches!(self, Self::Ambient | Self::Corporate | Self::Guofeng)
            && (segment.kind == SectionKind::Drop || energy >= 0.72)
            && n % 4 != 3
        {
            Transition::Cut
        } else {
            Transition::Fade
        }
    }
}

pub(super) fn fade_duration(bpm: f32, window_ms: u32) -> u32 {
    beat_ms(bpm, 1).min(window_ms / 2).clamp(1, 5000)
}

#[derive(PartialEq)]
pub(super) enum Render {
    New,
    Regenerate,
    Rate,
    Layer(usize),
}

pub(super) struct Composer<'a> {
    pub song: &'a SongAnalysis,
    pub catalog: &'a Catalog,
    pub style: Style,
    pub variation: u32,
}

impl Composer<'_> {
    fn arrange(&self, section: &Section, times: &[u32], reroll: bool) -> Vec<Cue> {
        let mut result = Vec::with_capacity(times.len());
        let anchor = section.segment.start_ms.wrapping_add(self.variation);
        for (i, &at_ms) in times.iter().enumerate() {
            let next = times.get(i + 1).copied().unwrap_or(section.segment.end_ms);
            let energy = self.song.energy_at(section, at_ms);
            let n = (i as u32).wrapping_add(self.variation);
            let prior = result
                .last()
                .or_else(|| if reroll { section.cues.first() } else { None });
            let columns = self
                .catalog
                .choose(energy, anchor.wrapping_add(i as u32), prior);
            let opacity = std::array::from_fn(|lane| {
                if columns[lane].is_none() {
                    return 0.;
                }
                if lane == self.catalog.base {
                    return 1.;
                }
                let distance = (4 + lane - self.catalog.base) % 4;
                quantize(0.07 + energy * [0., 0.75, 0.58, 0.43][distance])
            });
            let fx = self.style.effect(section.segment.kind, n, energy);
            let transition = self.style.transition(section.segment, n, energy);
            result.push(Cue {
                at_ms,
                columns,
                opacity,
                transition,
                fade_ms: if transition == Transition::Cut {
                    0
                } else {
                    fade_duration(self.song.bpm, next - at_ms)
                },
                fx,
                intensity: if fx == AutoFx::Off {
                    0.
                } else {
                    quantize(energy * 0.8)
                },
            });
        }
        result
    }

    pub fn render(&self, section: &mut Section, mode: Render) -> Result<(), String> {
        if let Render::Layer(lane) = mode {
            if !self.catalog.has_layer(lane) {
                return Err(EMPTY_LAYER.into());
            }
            let times: Vec<_> = section.cues.iter().map(|c| c.at_ms).collect();
            let rendered = self.arrange(section, &times, true);
            for (cue, fresh) in section.cues.iter_mut().zip(rendered) {
                cue.columns[lane] = fresh.columns[lane];
                cue.opacity[lane] = fresh.opacity[lane];
            }
            return Ok(());
        }
        let times = self.song.times(section);
        if times.len() > MAX_CUES {
            return Err(OVERSIZE.into());
        }
        let mut rendered = self.arrange(section, &times, mode == Render::Regenerate);
        if mode == Render::Rate {
            // Preserve hand-picked snapshots that still lie on the new grid.
            for cue in &mut rendered {
                if let Some(old) = section.cue_at(cue.at_ms).filter(|c| c.at_ms == cue.at_ms) {
                    *cue = *old;
                }
            }
        }
        if section.layer_locks.contains(&true) {
            rendered = protect_layers(section, rendered);
        }
        section.cues = rendered;
        Ok(())
    }
}

// Merge the old protected change points into the new grid. Copying by cue
// index would silently retime a locked layer when the operator halves cuts.
fn protect_layers(old: &Section, generated: Vec<Cue>) -> Vec<Cue> {
    let mut grid = generated.iter().map(|c| c.at_ms).collect::<Vec<_>>();
    for pair in old.cues.windows(2) {
        if (0..4).any(|i| {
            old.layer_locks[i]
                && (pair[0].columns[i] != pair[1].columns[i]
                    || pair[0].opacity[i] != pair[1].opacity[i])
        }) {
            grid.push(pair[1].at_ms);
        }
    }
    grid.sort_unstable();
    grid.dedup();
    grid.into_iter()
        .map(|at_ms| {
            let index = generated.partition_point(|c| c.at_ms <= at_ms) - 1;
            let mut cue = Cue {
                at_ms,
                ..generated[index]
            };
            if let Some(previous) = old.cue_at(at_ms) {
                for (i, &locked) in old.layer_locks.iter().enumerate() {
                    if locked {
                        cue.columns[i] = previous.columns[i];
                        cue.opacity[i] = previous.opacity[i];
                    }
                }
            }
            cue
        })
        .collect()
}

impl AutoShow {
    pub fn generate(
        ws: &StudioWorkspace,
        song: SongAnalysis,
        style: Style,
    ) -> Result<Self, String> {
        Self::generate_with(ws, song, style, &Preferences::default())
    }

    pub fn generate_in(
        ws: &StudioWorkspace,
        song: SongAnalysis,
        style: Style,
        columns: Range<u16>,
    ) -> Result<Self, String> {
        let mut prefs = Preferences::default();
        prefs.columns = Some(columns);
        Self::generate_with(ws, song, style, &prefs)
    }

    pub fn generate_with(
        ws: &StudioWorkspace,
        mut song: SongAnalysis,
        style: Style,
        prefs: &Preferences,
    ) -> Result<Self, String> {
        song.validate()?;
        song.compress_curve();
        let columns = prefs.columns.clone();
        let catalog = Catalog::new(ws, prefs, &columns, style, song.bpm)?;
        let sections = song
            .segments
            .iter()
            .map(|&segment| Section {
                segment,
                locked: false,
                layer_locks: [false; 4],
                beats_per_cue: style.rate(segment),
                strength: style.strength(segment),
                cues: Vec::new(),
            })
            .collect();
        let mut show = Self {
            schema: SCHEMA,
            style,
            song,
            sections,
            columns,
            variation: 0,
            revision: next_revision(),
            history: History::default(),
        };
        // Bound the worst case before generating a long set. Double rates
        // only when necessary. Never trim the end or lose a downbeat.
        loop {
            let mut remaining = MAX_CUES;
            let composer = Composer {
                song: &show.song,
                catalog: &catalog,
                style,
                variation: 0,
            };
            let mut fits = true;
            for section in &mut show.sections {
                let count = show.song.times(section).len();
                if count > remaining {
                    fits = false;
                    break;
                }
                remaining -= count;
                composer.render(section, Render::New)?;
            }
            if fits && show.check_size().is_ok() {
                show.validate_workspace(ws)?;
                return Ok(show);
            }
            if show.sections.iter().all(|s| s.beats_per_cue >= 128) {
                return Err(OVERSIZE.into());
            }
            for s in &mut show.sections {
                s.beats_per_cue = (s.beats_per_cue * 2).min(128);
            }
        }
    }
}
