use super::*;
use crate::autoshow::SectionKind;
use voidcast_native::audio_analysis::MusicFrame;

fn percussion(bpm: usize, seconds: usize) -> Vec<u8> {
    let period = FILE_RATE * 60 / bpm;
    (0..FILE_RATE * seconds)
        .flat_map(|n| {
            let hit = if n % period < FILE_RATE / 24 {
                let t = (n % period) as f32 / FILE_RATE as f32;
                24_000. * (62. * std::f32::consts::TAU * t).sin()
            } else {
                0.
            };
            (hit as i16).to_le_bytes()
        })
        .collect()
}

// A short read can straddle both a sample and a native analysis hop.
struct Chunks<'a>(&'a [u8]);

impl Read for Chunks<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = out.len().min(127);
        self.0.read(&mut out[..n])
    }
}

#[test]
fn synthetic_pulses_stream_across_odd_reads_and_keep_the_tail() {
    let mut pcm = percussion(120, 12);
    pcm.extend(0i16.to_le_bytes());
    let progress = AtomicU32::new(0);
    let report = measure_reader(Chunks(&pcm), &AtomicBool::new(false), &progress).unwrap();
    let song = &report.song;
    song.validate().unwrap();
    assert_eq!(song.duration_ms, 12_001);
    assert_eq!(song.duration_ms, progress.load(Ordering::Acquire));
    assert_eq!(song.energy.len(), 49);
    assert!((song.bpm - 120.).abs() < 0.6, "{report:?}");
    assert_eq!(report.tempo_changes, 0);
    assert!(report.confidence > 0.5 && report.confidence <= 1.);
    assert!(song.beats_ms[0] < 550);
    assert!(song.beats_ms.last().unwrap() > &11_400);
    assert!(
        song.beats_ms
            .windows(2)
            .filter(|w| (460..=540).contains(&(w[1] - w[0])))
            .count()
            >= 19
    );
}

#[test]
fn empty_silent_invalid_and_unstable_audio_never_get_a_fallback_grid() {
    use AnalysisError::*;
    let measure = |pcm: &[u8]| measure_reader(pcm, &AtomicBool::new(false), &AtomicU32::new(0));
    assert_eq!(measure(&[]), Err(Unreadable));
    assert_eq!(measure(&[0]), Err(Unreadable));
    assert_eq!(measure(&vec![0; FILE_RATE * 2]), Err(Silent));
    assert_eq!(measure(&percussion(120, 2)), Err(Uncertain));
    assert_eq!(measure(&vec![42; FILE_RATE * 8]), Err(Uncertain));
    assert_eq!(
        measure_reader(&[][..], &AtomicBool::new(true), &AtomicU32::new(0)),
        Err(Cancelled)
    );
}

// Simulate starting analysis on a capture stream that was already running
// for three hours. All output locations must be relative to the new take.
const BASE: u64 = 3 * 60 * 60 * 48_000;

fn snapshot(ms: u32, pulse: Option<(u32, f32)>, level: f32) -> AudioFeatures {
    AudioFeatures {
        music: MusicFrame {
            sample_rate: 48_000,
            ..Default::default()
        },
        frames_processed: BASE + u64::from(ms) * 48,
        bpm: pulse.map(|(_, rate)| rate),
        tempo_confidence: 0.95,
        tempo_frame: Some(pulse.map_or(0, |(at, _)| BASE + u64::from(at) * 48)),
        envelope: level,
        ..Default::default()
    }
}

#[test]
fn live_grid_obeys_phase_source_time_and_sustained_tempo_changes() {
    let mut live = LiveAnalysis::default();
    for ms in (0..=24_000u32).step_by(25) {
        let pulse = if ms < 125 {
            None
        } else if ms < 12_125 {
            Some((125 + (ms - 125) / 500 * 500, 120.))
        } else {
            Some((12_125 + (ms - 12_125) / 400 * 400, 150.))
        };
        let frame = snapshot(ms, pulse, 0.5);
        live.push(frame).unwrap();
        live.push(frame).unwrap();
    }
    assert_eq!(live.duration_ms(), 24_000);
    assert_eq!(live.anchors.len(), 54);
    let report = live.finish().unwrap();
    assert_eq!(report.tempo_changes, 1);
    assert!(report.confidence > 0.9);
    let beats = &report.song.beats_ms;
    assert_eq!(beats[0], 125);
    assert!(beats[..24].windows(2).all(|b| b[1] - b[0] == 500));
    assert!(beats[24..].windows(2).all(|b| b[1] - b[0] == 400));
    assert!(report
        .song
        .segments
        .iter()
        .any(|section| section.start_ms == 12_125));
}

#[test]
fn energy_transitions_generate_contiguous_beat_aligned_suggestions() {
    use SectionKind::*;
    let mut live = LiveAnalysis::default();
    for ms in (0..=40_000u32).step_by(50) {
        let level = match ms {
            0..=8000 => 0.12,
            8001..=16_000 => 0.24 + (ms - 8000) as f32 / 20_000.,
            16_001..=24_000 => 0.99,
            24_001..=32_000 => 0.33,
            _ => 0.08,
        };
        live.push(snapshot(ms, Some((ms / 500 * 500, 120.)), level))
            .unwrap();
    }
    let report = live.finish().unwrap();
    let song = report.song;
    song.validate().unwrap();
    assert_eq!(report.tempo_changes, 0);
    assert!(song.energy[70] > song.energy[120]);
    assert!(song
        .segments
        .iter()
        .skip(1)
        .all(|s| song.beats_ms.contains(&s.start_ms)));
    for kind in [Intro, BuildUp, Drop, Breakdown, Outro] {
        assert!(
            song.segments.iter().any(|section| section.kind == kind),
            "{:?}",
            song.segments
        );
    }
}

#[test]
fn live_clock_abstains_on_weak_evidence_and_rejects_stale_or_gapped_sources() {
    let mut live = LiveAnalysis::default();
    for ms in (0..=10_000).step_by(100) {
        let mut frame = snapshot(ms, Some((ms / 500 * 500, 120.)), 0.6);
        frame.tempo_confidence = 0.35;
        live.push(frame).unwrap();
    }
    assert_eq!(live.finish(), Err(AnalysisError::Uncertain));
    for next in [
        snapshot(500, None, 0.3),
        snapshot(4000, None, 0.3),
        AudioFeatures::default(),
    ] {
        let mut live = LiveAnalysis::default();
        live.push(snapshot(1000, None, 0.3)).unwrap();
        assert_eq!(live.push(next), Err(AnalysisError::Discontinuous));
        assert_eq!(live.finish(), Err(AnalysisError::Discontinuous));
    }
}

#[test]
fn overlong_capture_is_rejected_instead_of_truncated() {
    let mut live = LiveAnalysis {
        rate: 48_000,
        origin: BASE,
        last: BASE + u64::from(MAX_MS) * 48,
        ..Default::default()
    };
    assert_eq!(
        live.push(snapshot(MAX_MS + 1, None, 0.2)),
        Err(AnalysisError::TooLong)
    );
    assert_eq!(live.finish(), Err(AnalysisError::TooLong));
}

#[test]
fn cancel_retires_even_an_already_queued_response() {
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut task = FileAnalysis {
        cancel: cancel.clone(),
        progress: Arc::new(AtomicU32::new(0)),
        rx: Some(rx),
    };
    tx.send(Err(AnalysisError::Unreadable)).unwrap();
    task.cancel();
    assert_eq!(task.poll(), Some(Err(AnalysisError::Cancelled)));
    assert_eq!(task.poll(), None);
    assert!(cancel.load(Ordering::Acquire));
}
