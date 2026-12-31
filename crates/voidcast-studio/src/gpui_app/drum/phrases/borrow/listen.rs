//! Four lanes of visual gestures, sampled from the already running analyzer.
//! The sample cursor owns time. UI repaints and message delivery times do not.
use crate::workspace::{BeatBand, BeatResponse};
use std::time::{Duration, Instant};
use voidcast_native::audio_analysis::{AudioFeatures, BandSelection, MusicFrame};

const STEPS: usize = 16;
const LANES: usize = 4;
const GAP: Duration = Duration::from_millis(750);
const SOURCES: [(BeatBand, usize, usize); 5] = [
    (BeatBand::Kick, MusicFrame::KICK, 0),
    (BeatBand::Drum, MusicFrame::DRUM, 0),
    (BeatBand::Bass, MusicFrame::BASS, 1),
    (BeatBand::Vocal, MusicFrame::VOCAL, 2),
    (BeatBand::Inst, MusicFrame::INST, 3),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Window4 {
    /// Drum, bass, vocal, instruments. Zero is a rest.
    pub(super) lanes: [[u8; STEPS]; LANES],
    pub(super) bpm10: u16,
    pub(super) progress: u8,
}

#[derive(Default)]
pub(super) struct Listener {
    source: Option<Clock>,
    grid: Option<Grid>,
}

struct Clock {
    captured: Instant,
    frame: u64,
    rate: u32,
    selection: BandSelection,
    response: BeatResponse,
    bpm: f32,
}

impl Clock {
    fn continuous(&self, next: &Self) -> bool {
        self.rate == next.rate
            && self.selection == next.selection
            && self.response == next.response
            && next
                .captured
                .checked_duration_since(self.captured)
                .is_some_and(|gap| gap < GAP)
            && next
                .frame
                .checked_sub(self.frame)
                .is_some_and(|delta| delta < u64::from(self.rate) * 3 / 4)
    }
}

#[derive(Clone, Copy, Default)]
struct Strike {
    frame: u64,
    lane: usize,
    velocity: u8,
    amplitude: f32,
    kick: bool,
}

#[derive(Clone, Copy, Default)]
struct Cell {
    step: u64,
    voices: [u8; LANES],
}

#[derive(Default)]
struct Grid {
    // Absolute sixteenths from the first accepted attack, not from page open.
    // Each block contributes only its own tempo; a tempo change never re-times
    // earlier cells. Never slide the entire display left on each paint.
    phase: f64,
    cells: [Cell; STEPS],
    last: [Option<(Strike, u64)>; LANES],
}

impl Grid {
    fn advance(&mut self, cells: f64) {
        self.phase += cells;
        // At exactly four beats a sparse first bar must still be available.
        // Retire a cell only after its replacement has been heard in full.
        let complete = (self.phase + 1e-8).floor() as u64;
        for cell in &mut self.cells {
            if complete.saturating_sub(cell.step) > STEPS as u64 {
                cell.voices = [0; LANES];
            }
        }
    }

    fn empty(&self) -> bool {
        self.cells.iter().all(|cell| cell.voices == [0; LANES])
    }

    fn window(&self, bpm: f32, progress: u8) -> Window4 {
        let mut window = Window4 {
            bpm10: (bpm * 10.).round() as u16,
            progress,
            ..Default::default()
        };
        for (step, cell) in self.cells.iter().enumerate() {
            for (lane, velocity) in cell.voices.iter().enumerate() {
                window.lanes[lane][step] = *velocity;
            }
        }
        window
    }

    fn put(&mut self, hit: Strike, rate: u32) {
        // Native Drum already groups the kit. Use the individual kick if
        // both detectors saw the same gesture, even across two UI packets.
        // A faint crossover residual is not an independent instrument. Compare
        // *before* automatic trim so it can't normalize bleed into a full hit.
        let mut remove = [false; LANES];
        for (lane, previous) in self.last.iter().enumerate() {
            let Some((other, _)) = previous else { continue };
            let gap = hit.frame.saturating_sub(other.frame) * 1000;
            let rate = u64::from(rate);
            if lane == hit.lane {
                if gap <= rate * 48 {
                    if other.kick && !hit.kick
                        || other.kick == hit.kick && other.velocity >= hit.velocity
                    {
                        return;
                    }
                    remove[lane] = true;
                }
            } else if gap <= rate * 36 {
                if !hit.kick && hit.amplitude < other.amplitude * 0.20 {
                    return;
                }
                if !other.kick && other.amplitude < hit.amplitude * 0.20 {
                    remove[lane] = true;
                }
            }
        }
        for (lane, discard) in remove.into_iter().enumerate() {
            if discard {
                if let Some((_, old)) = self.last[lane].take() {
                    let cell = &mut self.cells[old as usize % STEPS];
                    if cell.step == old {
                        cell.voices[lane] = 0;
                    }
                }
            }
        }

        let step = self.phase.round() as u64;
        let cell = &mut self.cells[step as usize % STEPS];
        if cell.step != step {
            *cell = Cell {
                step,
                ..Default::default()
            };
        }
        let slot = &mut cell.voices[hit.lane];
        if self.last[hit.lane].is_some_and(|(prev, t)| {
            t == step && (prev.kick && !hit.kick || prev.kick == hit.kick && *slot >= hit.velocity)
        }) {
            return;
        }
        *slot = hit.velocity;
        self.last[hit.lane] = Some((hit, step));
    }
}

fn visit_hits(
    raw: &AudioFeatures,
    cursor: u64,
    response: BeatResponse,
    mut emit: impl FnMut(Strike),
) {
    let music = &raw.music;
    let mut events = [Strike::default(); SOURCES.len()];
    let mut count = 0;
    for (band, index, lane) in SOURCES {
        // The native detector latches the last attack in each lane.
        // Read its PCM timestamp once; never infer an onset from a level,
        // a beat pulse, an estimated BPM or a change of visual gain.
        if music.events[index] <= cursor {
            continue;
        }
        let Some(hit) = (BeatResponse { band, ..response }).hit(raw) else {
            continue;
        };
        if !(0.0..=0.14).contains(&hit.age) || !(hit.power > 0. && hit.power <= 1.) {
            continue;
        }
        events[count] = Strike {
            frame: hit.frame,
            lane,
            velocity: (hit.power * 127.).round().max(1.) as u8,
            amplitude: music.attacks[index],
            kick: band == BeatBand::Kick,
        };
        count += 1;
    }
    // Multiple different attacks can arrive in one slow display frame.
    // The kit wins ties, but an earlier valid event anchors the first bar.
    events[..count].sort_unstable_by_key(|hit| (hit.frame, !hit.kick, hit.lane));
    for &hit in &events[..count] {
        emit(hit);
    }
}

// A file starts at a known PCM boundary, not in the middle of a running
// capture. Keep its sparse attacks until the tempo estimate is available.
// Each half-open window gets a fresh grid: rounding the last attack must
// never wrap over the first cell, or borrow a hit from the next bar.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Default)]
pub(super) struct FileNotes {
    cursor: u64,
    hits: Vec<Strike>,
}

#[cfg(any(windows, target_os = "macos"))]
impl FileNotes {
    pub(super) fn push(&mut self, raw: &AudioFeatures) {
        visit_hits(raw, self.cursor, BeatResponse::default(), |hit| {
            self.hits.push(hit)
        });
        self.cursor = raw.frames_processed;
    }

    pub(super) fn first_frame(&self) -> Option<u64> {
        self.hits.first().map(|hit| hit.frame)
    }

    pub(super) fn window(
        &self,
        range: std::ops::Range<u64>,
        rate: u32,
        bpm: f32,
    ) -> Option<Window4> {
        let first = self.hits.partition_point(|hit| hit.frame < range.start);
        let mut grid = Grid::default();
        for &hit in &self.hits[first..] {
            if hit.frame >= range.end {
                break;
            }
            grid.phase = ((hit.frame - range.start) as f64 * STEPS as f64
                / (range.end - range.start) as f64)
                .min((STEPS - 1) as f64);
            grid.put(hit, rate);
        }
        (!grid.empty()).then(|| grid.window(bpm, STEPS as u8))
    }
}

impl Listener {
    pub(super) fn sample(
        &mut self,
        raw: &AudioFeatures,
        captured: Instant,
        response: BeatResponse,
        bpm: f32,
    ) {
        let music = &raw.music;
        let frame = raw.frames_processed;
        let rate = music.sample_rate;
        if music.routed
            || frame == 0
            || !(8_000..=192_000).contains(&rate)
            || !(30.0..=300.0).contains(&bpm)
            || !response.valid()
            || response.sensitivity == 0
            || SOURCES.iter().any(|&(_, i, _)| {
                music.events[i] > frame
                    || [
                        music.levels[i],
                        music.peaks[i],
                        music.floors[i],
                        music.attacks[i],
                        music.accents[i],
                    ]
                    .into_iter()
                    .any(|x| !(0.0..=1.0).contains(&x))
            })
        {
            *self = Self::default();
            return;
        }

        let next = Clock {
            captured,
            frame,
            rate,
            selection: raw.selection,
            response,
            bpm,
        };
        let Some(previous) = self.source.as_ref().filter(|old| old.continuous(&next)) else {
            // Entering mid-note, reconnecting, or changing filters should
            // never borrow a strike from before the current listening session.
            self.source = Some(next);
            self.grid = None;
            return;
        };
        let mut cursor = previous.frame;
        if cursor == frame {
            return;
        }
        self.source = Some(next);
        let cells_per_frame = f64::from(bpm) / (15. * f64::from(rate));
        visit_hits(raw, cursor, response, |hit| {
            self.advance((hit.frame - cursor) as f64 * cells_per_frame);
            self.grid.get_or_insert_with(Grid::default).put(hit, rate);
            cursor = hit.frame;
        });
        self.advance((frame - cursor) as f64 * cells_per_frame);
    }

    fn advance(&mut self, cells: f64) {
        if let Some(grid) = &mut self.grid {
            grid.advance(cells);
            if grid.empty() {
                self.grid = None;
            }
        }
    }

    pub(super) fn snapshot(&self) -> Option<Window4> {
        let grid = self.grid.as_ref()?;
        Some(grid.window(
            self.source.as_ref()?.bpm,
            (grid.phase + 1e-8).min(STEPS as f64) as u8,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_native::audio_analysis::{AudioAnalyzer, MusicFrame as M};

    const RATE: u32 = 48_000;
    const STEP: u64 = 6_000; // 120 BPM
    const START: u64 = 48_000;
    fn frame(at: u64) -> AudioFeatures {
        let mut raw = AudioFeatures {
            frames_processed: at,
            ..Default::default()
        };
        raw.music.sample_rate = RATE;
        raw
    }
    fn strike(raw: &mut AudioFeatures, index: usize, at: u64, amplitude: f32, accent: f32) {
        let music = &mut raw.music;
        music.events[index] = at;
        music.peaks[index] = amplitude;
        music.levels[index] = amplitude;
        music.attacks[index] = amplitude;
        music.accents[index] = accent;
    }

    struct Feed {
        listener: Listener,
        epoch: Instant,
    }
    impl Feed {
        fn new() -> Self {
            let mut feed = Self {
                listener: Listener::default(),
                epoch: Instant::now(),
            };
            feed.push(&frame(START - STEP), 120.);
            feed
        }
        fn when(&self, t: u64) -> Instant {
            self.epoch + Duration::from_secs_f64(t as f64 / f64::from(RATE))
        }
        fn push(&mut self, raw: &AudioFeatures, bpm: f32) {
            self.listener.sample(
                raw,
                self.when(raw.frames_processed),
                BeatResponse::default(),
                bpm,
            );
        }
        fn hit(&mut self, at: u64, lane: usize, bpm: f32) {
            let mut raw = frame(at);
            strike(&mut raw, lane, at, 0.4, 0.85);
            self.push(&raw, bpm);
        }
        fn bar(&self) -> Window4 {
            self.listener.snapshot().unwrap()
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn file_windows_include_the_first_block_without_wrapping_or_crossing_the_bar() {
        let mut notes = FileNotes::default();
        let mut first = frame(480);
        strike(&mut first, M::KICK, 384, 0.4, 0.72);
        strike(&mut first, M::BASS, 384, 0.42, 0.81);
        notes.push(&first);
        assert_eq!(notes.first_frame(), Some(384));
        let end = 16 * STEP;
        let mut pickup = frame(end - 1);
        strike(&mut pickup, M::INST, end - 1, 0.3, 0.8);
        notes.push(&pickup);
        let a = notes.window(0..end, RATE, 120.).unwrap();
        assert!(a.lanes[0][0] > 0 && a.lanes[1][0] > 0);
        assert_eq!(a.lanes[3][0], 0);
        assert!(a.lanes[3][15] > 0);
        let mut downbeat = frame(end + 480);
        strike(&mut downbeat, M::VOCAL, end, 0.8, 1.);
        notes.push(&downbeat);
        assert_eq!(notes.window(0..end, RATE, 120.), Some(a));
        let b = notes.window(end..2 * end, RATE, 120.).unwrap();
        assert!(b.lanes[2][0] > 0);
        for lane in [0, 1, 3] {
            assert_eq!(b.lanes[lane], [0; STEPS]);
        }
        assert!(notes.window(2 * end..3 * end, RATE, 120.).is_none());
    }

    #[test]
    fn no_hits_from_silence_clock_stale_latches_or_repainting() {
        let mut f = Feed::new();
        for i in 0..24 {
            let mut raw = frame(START + i * STEP);
            raw.beat = true;
            raw.beat_pulse = 1.;
            raw.music.levels[M::DRUM] = 0.78;
            raw.bpm = Some(120.);
            f.push(&raw, 120.);
            assert_eq!(f.listener.snapshot(), None);
        }
        let t = START + 24 * STEP;
        let mut raw = frame(t);
        strike(&mut raw, M::BASS, t - STEP - 1, 0.4, 0.91);
        f.push(&raw, 120.);
        assert_eq!(f.listener.snapshot(), None);
        raw.frames_processed += 100;
        strike(&mut raw, M::BASS, t + 1, 0.4, 0.91);
        f.push(&raw, 120.);
        let first = f.bar();
        assert!(first.lanes[1][0] > 0);
        assert_eq!(first.progress, 0);
        for _ in 0..10 {
            f.push(&raw, 120.);
            assert_eq!(f.bar(), first);
        }
        raw.frames_processed += STEP;
        raw.music.accents[M::BASS] = 1.;
        f.push(&raw, 120.);
        assert_eq!(f.bar().lanes, first.lanes);
        assert_eq!(f.bar().progress, 1);
        for step in 2..=17 {
            raw.frames_processed = t + step * STEP + 100;
            f.push(&raw, 120.);
        }
        assert!(f.listener.snapshot().is_none());
        f.hit(raw.frames_processed + 200, M::VOCAL, 120.);
        assert_eq!(f.bar().progress, 0);
        assert!(f.bar().lanes[2][0] > 0);
    }

    #[test]
    fn stable_phase_does_not_scroll_and_rests_replace_only_complete_cells() {
        let mut f = Feed::new();
        for i in 0..=16 {
            let mut raw = frame(START + i * STEP);
            if i < 16 && i % 4 == 0 {
                strike(&mut raw, M::DRUM, START + i * STEP, 0.7, 0.65);
            }
            if i == 6 {
                strike(&mut raw, M::INST, START + i * STEP - 1200, 0.25, 0.75);
            }
            f.push(&raw, 120.);
            assert_eq!(f.bar().progress, i as u8);
        }
        let complete = f.bar();
        assert_eq!(complete.bpm10, 1200);
        for i in 0..16 {
            assert_eq!(complete.lanes[0][i] != 0, i % 4 == 0);
            assert_eq!(complete.lanes[3][i] != 0, i == 6);
        }
        f.push(&frame(START + 17 * STEP - 1), 120.);
        assert_eq!(f.bar(), complete);
        f.push(&frame(START + 17 * STEP), 120.);
        let rolled = f.bar();
        assert_eq!(rolled.progress, 16);
        assert_eq!(rolled.lanes[0][0], 0);
        assert_eq!(rolled.lanes[0][1..], complete.lanes[0][1..]);
        assert_eq!(rolled.lanes[3], complete.lanes[3]);
        f.hit(START + 18 * STEP, M::BASS, 120.);
        assert!(f.bar().lanes[1][2] > 0);
    }

    #[test]
    fn relative_power_real_chords_and_kick_precedence_survive_separate_packets() {
        let mut f = Feed::new();
        let mut raw = frame(START + 300);
        strike(&mut raw, M::DRUM, START, 0.6, 0.96);
        strike(&mut raw, M::VOCAL, START + 150, 0.02, 0.9);
        f.push(&raw, 120.);
        let before = f.bar().lanes[0][0];
        assert!(before > 0);
        assert_eq!(f.bar().lanes[2], [0; 16]);
        let mut second = frame(START + 1500);
        strike(&mut second, M::KICK, START + 1300, 0.6, 0.55);
        strike(&mut second, M::BASS, START + 1400, 0.55, 0.88);
        f.push(&second, 120.);
        let locked = f.bar().lanes[0][0];
        assert!(locked > 0 && locked < before);
        assert!(f.bar().lanes[1][0] > 0);
        let mut late = frame(START + 3100);
        strike(&mut late, M::DRUM, START + 3090, 0.8, 1.);
        f.push(&late, 120.);
        assert_eq!(f.bar().lanes[0][0], locked);
        assert_eq!(f.bar().lanes[0][1], 0);
        f.hit(START + STEP, M::DRUM, 120.);
        assert!(f.bar().lanes[0][1] > locked);
        // A weak residual a packet before the real strike must not survive.
        let mut weak = frame(START + 2 * STEP);
        let at = weak.frames_processed;
        strike(&mut weak, M::INST, at, 0.04, 1.);
        f.push(&weak, 120.);
        assert!(f.bar().lanes[3][2] > 0);
        f.hit(at + 750, M::VOCAL, 120.);
        assert_eq!(f.bar().lanes[3][2], 0);
        assert!(f.bar().lanes[2][2] > 0);
    }

    #[test]
    fn tempo_changes_integrate_forward_and_sample_stamps_win_over_packet_order() {
        let mut f = Feed::new();
        let mut both = frame(START + STEP);
        strike(&mut both, M::VOCAL, START, 0.3, 0.89);
        strike(&mut both, M::KICK, START + STEP - 120, 0.5, 0.95);
        f.push(&both, 120.);
        assert!(f.bar().lanes[2][0] > 0 && f.bar().lanes[0][1] > 0);
        f.hit(START + 4 * STEP, M::BASS, 120.);
        assert_eq!(f.bar().progress, 4);
        let first = f.bar().lanes;
        let mut at = START + 4 * STEP;
        for (bpm, frames, step) in [
            (90., 8000, 5),
            (90., 8000, 6),
            (180., 4000, 7),
            (180., 4000, 8),
        ] {
            at += frames;
            f.hit(at, M::INST, bpm);
            assert_eq!(f.bar().progress, step);
            assert!(f.bar().lanes[3][step as usize] > 0);
            assert_eq!(f.bar().lanes[..3], first[..3]);
        }
        for bpm in [119.8, 120.2, 119.8, 120.2, 119.8, 120.2, 119.8, 120.2] {
            at += STEP;
            f.push(&frame(at), bpm);
        }
        assert_eq!(f.bar().progress, 16);
        assert_eq!(f.bar().bpm10, 1202);
        assert_eq!(f.bar().lanes[..3], first[..3]);
    }

    #[test]
    fn baseline_and_discontinuities_clear_the_window_without_replaying_a_latch() {
        for reason in 0..7 {
            let mut f = Feed::new();
            f.hit(START, M::DRUM, 120.);
            let mut raw = frame(START + STEP);
            let mut when = f.when(raw.frames_processed);
            let mut response = BeatResponse::default();
            match reason {
                0 => raw.frames_processed = START - 1,
                1 => raw.frames_processed = START + u64::from(RATE),
                2 => raw.music.sample_rate = 44_100,
                3 => raw.selection = BandSelection::Low,
                4 => when = f.when(START - 1),
                5 => when += GAP,
                _ => response.sensitivity = 82,
            }
            let t = raw.frames_processed;
            strike(&mut raw, M::BASS, t - 1, 0.85, 0.9);
            f.listener.sample(&raw, when, response, 120.);
            assert!(f.listener.snapshot().is_none());
            raw.frames_processed += 160;
            f.listener
                .sample(&raw, when + Duration::from_millis(5), response, 120.);
            assert!(f.listener.snapshot().is_none());
        }
        let mut f = Feed::new();
        f.hit(START, M::INST, 120.);
        f.listener.sample(
            &frame(START),
            f.when(START) + GAP,
            BeatResponse::default(),
            120.,
        );
        assert!(f.listener.snapshot().is_none());
    }

    #[test]
    fn routed_out_of_range_future_or_nonfinite_features_are_not_an_audio_clock() {
        for bpm in [f32::NAN, f32::INFINITY, 0., 29.99, 300.01] {
            let mut f = Feed::new();
            f.hit(START, M::BASS, 120.);
            f.hit(START + STEP, M::INST, bpm);
            assert!(f.listener.snapshot().is_none());
        }
        for reason in 0..6 {
            let mut f = Feed::new();
            f.hit(START, M::BASS, 120.);
            let mut raw = frame(START + STEP);
            strike(&mut raw, M::DRUM, START + STEP, 0.74, 0.91);
            match reason {
                0 => raw.music.routed = true,
                1 => raw.music.events[M::DRUM] += 1,
                2 => raw.music.attacks[M::DRUM] = f32::NAN,
                3 => raw.music.sample_rate = 0,
                4 => raw.music.peaks[M::DRUM] = f32::INFINITY,
                _ => raw.music.floors[M::DRUM] = -0.1,
            }
            f.push(&raw, 120.);
            assert!(f.listener.snapshot().is_none());
        }
    }

    #[test]
    fn rejected_edges_cannot_be_opened_later_by_gain_changes_or_rising_envelopes() {
        let mut f = Feed::new();
        let mut settings = BeatResponse {
            auto_threshold: false,
            auto_sensitivity: false,
            threshold: 60,
            ..BeatResponse::default()
        };
        let mut raw = frame(START);
        f.listener.sample(&raw, f.when(START), settings, 120.);
        raw.frames_processed += STEP;
        strike(&mut raw, M::VOCAL, START + STEP, 0.55, 0.94);
        f.listener
            .sample(&raw, f.when(raw.frames_processed), settings, 120.);
        assert!(f.listener.snapshot().is_none());
        raw.frames_processed += 200;
        raw.music.attacks[M::VOCAL] = 0.92;
        f.listener
            .sample(&raw, f.when(raw.frames_processed), settings, 120.);
        assert!(f.listener.snapshot().is_none());
        settings.threshold = 30;
        raw.frames_processed += 200;
        f.listener
            .sample(&raw, f.when(raw.frames_processed), settings, 120.);
        assert!(f.listener.snapshot().is_none());
        raw.frames_processed += 2 * STEP;
        raw.music.events[M::VOCAL] = raw.frames_processed;
        f.listener
            .sample(&raw, f.when(raw.frames_processed), settings, 120.);
        assert!(f.bar().lanes[2][0] > 0);
        settings.sensitivity = 0;
        f.listener
            .sample(&raw, f.when(raw.frames_processed), settings, 120.);
        assert!(f.listener.snapshot().is_none());
    }

    #[test]
    fn real_analyzer_detects_test_impulses_at_different_capture_block_sizes() {
        for size in [256, 1024, 2048] {
            let mut analyzer = AudioAnalyzer::new(RATE, 1);
            let mut listener = Listener::default();
            let epoch = Instant::now();
            let mut block = vec![0f32; size];
            let mut seen = false;
            for offset in (0..125_000).step_by(size) {
                // Decaying filter test transients, no capture device or files.
                for (i, x) in block.iter_mut().enumerate() {
                    let frame = offset + i;
                    *x = if (24_000..120_000).contains(&frame) {
                        let t = ((frame - 24_000) % 24_000) as f32 / RATE as f32;
                        let phase = 53. * t + 1.9 * (1. - (-45. * t).exp());
                        0.4 * (std::f32::consts::TAU * phase).sin() * (-23. * t).exp()
                    } else {
                        0.
                    };
                }
                let raw = analyzer.process_mono(&block);
                listener.sample(
                    &raw,
                    epoch + Duration::from_secs_f64(raw.frames_processed as f64 / f64::from(RATE)),
                    BeatResponse::default(),
                    120.,
                );
                if let Some(bar) = listener.snapshot().filter(|bar| bar.progress == 16) {
                    assert!(
                        [0, 4, 8, 12]
                            .into_iter()
                            .all(|step| bar.lanes[0][step] != 0),
                        "{size}: {bar:?}"
                    );
                    seen = true;
                    break;
                }
            }
            assert!(seen, "no four-beat snapshot at block size {size}");
        }
    }
}
