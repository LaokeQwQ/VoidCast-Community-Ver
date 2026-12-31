//! A short local selection, never decoded on the render thread. Raw PCM,
//! input names and the file clock do not enter favorites or the show.
use super::{Window4, listen::FileNotes};
use crate::gpui_app::recommendations::audio::{GrooveError, groove_pcm};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};
use voidcast_native::audio_analysis::{AudioAnalyzer, AudioFeatures, MusicFrame};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    NotLocal,
    CouldNotRead,
    Missing,
    Slow,
    Empty,
    NoBeat,
    Short,
}
impl Error {
    pub(super) fn label(self, en: bool) -> &'static str {
        let (zh, eng) = match self {
            Self::NotLocal => crate::msg::performance::CHOOSE_AUDIO_VIDEO_FILE_COMPUTER,
            Self::CouldNotRead => crate::msg::performance::NO_AUDIO_HERE_CHOOSE_ANOTHER_SECTION,
            Self::Missing => crate::msg::performance::AUDIO_DECODER_UNAVAILABLE_CHECK_INSTALLATION,
            Self::Slow => crate::msg::performance::TIMED_OUT_TRY_ANOTHER_LOCAL_FILE,
            Self::Empty => crate::msg::performance::SECTION_SILENT,
            Self::NoBeat => crate::msg::performance::NO_CLEAR_ATTACKS_SECTION,
            Self::Short => crate::msg::performance::LESS_THAN_FOUR_BEATS_AFTER_FIRST,
        };
        if en { eng } else { zh }
    }
}
impl From<GrooveError> for Error {
    fn from(err: GrooveError) -> Self {
        match err {
            GrooveError::NotLocal => Self::NotLocal,
            GrooveError::Unavailable => Self::Missing,
            GrooveError::Timeout => Self::Slow,
            GrooveError::Unreadable | GrooveError::Cancelled => Self::CouldNotRead,
        }
    }
}
const RATE: usize = 16_000;
const BLOCK: usize = RATE / 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Section {
    pub(super) bar: Window4,
    /// Position at the END of the four-beat selection, in 10 ms hops.
    pub(super) end: u16,
}

#[derive(Debug)]
pub(super) struct Reading {
    pub(super) sections: Vec<Section>,
    pub(super) measured: bool,
    pub(super) error: Option<Error>,
    pub(super) more: bool,
}

/// Trust a tempo only when several consecutive onsets support it.
/// When uncertain, the tempo of the desk (not a fixed guess) is used.
fn reference(frames: &[AudioFeatures]) -> Option<f32> {
    let mut votes = Vec::new();
    let mut last = 0;
    for f in frames {
        let Some(bpm) = f.bpm.filter(|b| (50.0..=210.0).contains(b)) else {
            continue;
        };
        // One vote per pulse, not per buffer. Event-only snapshots have no
        // continuous grid, so only independent physical strikes count there.
        let stamp = if let Some(frame) = f.tempo_frame {
            frame
        } else if f.music.period != 0 {
            f.music.events[MusicFrame::KICK]
        } else if f.beat {
            f.frames_processed
        } else {
            continue;
        };
        if (0.80..=1.0).contains(&f.tempo_confidence)
            && stamp <= f.frames_processed
            && stamp >= last + RATE as u64 / 4
            && f.envelope > 0.002
        {
            votes.push(bpm);
            last = stamp;
        }
    }
    if votes.len() < 4 {
        return None;
    }
    votes.sort_unstable_by(f32::total_cmp);
    let median = votes[votes.len() / 2];
    let agree = votes
        .iter()
        .filter(|&&v| (v - median).abs() < median * 0.04)
        .count();
    (agree * 4 >= votes.len() * 3).then_some(median)
}

// An attack stamp is at the end of a detector hop, sometimes several hops
// after the audible rise. Recover the leading edge in 4 ms bins so an exact
// four-beat loop is not considered short. Keep the first hit in cell zero.
fn first_edge(bytes: &[u8], stamp: u64, bpm: f32) -> u64 {
    const BIN: usize = RATE / 250;
    let half_cell = (7.5 * RATE as f64 / f64::from(bpm)).floor() as usize;
    let end = stamp as usize;
    let from = end
        .saturating_sub((half_cell - 1).min(16 * BIN))
        .div_ceil(BIN)
        * BIN;
    let mut edge = end;
    let mut strongest = 0u32;
    let mut previous = (from == 0).then_some(0);
    for (i, block) in bytes[2 * from..2 * end].chunks_exact(BIN * 2).enumerate() {
        let level: u32 = block
            .chunks_exact(2)
            .map(|b| u32::from(i16::from_le_bytes([b[0], b[1]]).unsigned_abs()))
            .sum();
        let rise = level.saturating_sub(previous.unwrap_or(level));
        if rise > strongest && rise * 2 > level {
            strongest = rise;
            edge = from + i * BIN;
        }
        previous = Some(level);
    }
    edge as u64
}

fn inspect(bytes: &[u8], desk_bpm: f32, cancel: &AtomicBool) -> Result<Reading, Error> {
    if bytes.len() < BLOCK * 2
        || bytes.len() > 12 * RATE * 2
        || !bytes.len().is_multiple_of(2)
        || !(30.0..=300.0).contains(&desk_bpm)
    {
        return Err(Error::CouldNotRead);
    }
    let mut analyzer = AudioAnalyzer::new(RATE as u32, 1);
    let mut frames = Vec::with_capacity(bytes.len().div_ceil(BLOCK * 2));
    let mut notes = FileNotes::default();
    let mut peak = 0.0f32;
    let mut pcm = [0f32; BLOCK];
    for block in bytes.chunks(BLOCK * 2) {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::CouldNotRead);
        }
        for (value, b) in pcm.iter_mut().zip(block.chunks_exact(2)) {
            *value = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.;
            peak = peak.max(value.abs());
        }
        let frame = analyzer.process_mono(&pcm[..block.len() / 2]);
        notes.push(&frame);
        frames.push(frame);
    }
    let measured = reference(&frames);
    let bpm = measured.unwrap_or(desk_bpm);
    let mut sections = Vec::with_capacity(6);
    if let Some(first) = notes.first_frame() {
        let origin = first_edge(bytes, first, bpm);
        let period = 240. * RATE as f64 / f64::from(bpm);
        let samples = (bytes.len() / 2) as u64;
        let mut start = origin;
        // Compute each edge from the same anchor, not by repeatedly adding
        // rounded 10 ms hops. Allow just one analysis hop of end uncertainty.
        for n in 1.. {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::CouldNotRead);
            }
            let end = origin + (f64::from(n) * period).round() as u64;
            if end > samples + BLOCK as u64 || sections.len() == 8 {
                break;
            }
            if let Some(bar) = notes.window(start..end, RATE as u32, bpm) {
                sections.push(Section {
                    bar,
                    end: end.min(samples).div_ceil(BLOCK as u64) as u16,
                });
            }
            start = end;
        }
    }
    let error = if sections.is_empty() {
        Some(if peak < 0.001 {
            Error::Empty
        } else if notes.first_frame().is_some() {
            Error::Short
        } else {
            Error::NoBeat
        })
    } else {
        None
    };
    Ok(Reading {
        sections,
        measured: measured.is_some(),
        error,
        more: bytes.len() == 12 * RATE * 2,
    })
}

struct Task {
    cancel: Arc<AtomicBool>,
    replies: Receiver<Result<Reading, Error>>,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub(super) struct File {
    path: PathBuf,
    pub(super) start: u32,
    pub(super) selection: usize,
    pub(super) reading: Option<Reading>,
    pub(super) error: Option<Error>,
    job: Option<Task>,
}
impl File {
    pub(super) fn open(path: PathBuf, bpm: f32) -> Self {
        let mut state = Self {
            path,
            start: 0,
            selection: 0,
            reading: None,
            error: None,
            job: None,
        };
        state.analyze(bpm);
        state
    }
    pub(super) fn name(&self) -> String {
        self.path
            .file_name()
            .and_then(|p| p.to_str())
            .unwrap_or("…")
            .chars()
            .filter(|c| !c.is_control())
            .take(112)
            .collect()
    }
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn current(&self) -> Option<Section> {
        self.reading.as_ref()?.sections.get(self.selection).copied()
    }
    pub(super) fn can_advance(&self) -> bool {
        !self.busy() && self.start + 12 <= 86_400 && self.reading.as_ref().is_some_and(|v| v.more)
    }
    pub(super) fn step(&mut self, forward: bool, bpm: f32) {
        if self.busy() {
            return;
        }
        if forward && self.can_advance() {
            self.start += 12
        } else if !forward && self.start >= 12 {
            self.start -= 12
        } else {
            return;
        }
        self.analyze(bpm);
    }
    fn analyze(&mut self, bpm: f32) {
        self.reading = None;
        self.selection = 0;
        self.error = None;
        let (tx, replies) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let path = self.path.clone();
        let start = self.start;
        if std::thread::Builder::new()
            .name("vj-groove-file".into())
            .spawn(move || {
                let result = groove_pcm(&path, start, &stop)
                    .map_err(Error::from)
                    .and_then(|bytes| inspect(&bytes, bpm, &stop));
                if !stop.load(Ordering::Acquire) {
                    let _ = tx.try_send(result);
                }
            })
            .is_ok()
        {
            self.job = Some(Task { cancel, replies });
        } else {
            self.error = Some(Error::Missing);
        }
    }
    pub(super) fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let outcome = match job.replies.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Error::CouldNotRead),
        };
        self.job = None;
        match outcome {
            Ok(reading) => {
                self.error = reading.error;
                self.reading = Some(reading);
            }
            Err(e) => self.error = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_fake_gesture_on_silence_invalid_truncation_or_cancel() {
        let cancel = AtomicBool::new(false);
        let silence = vec![0; 2 * RATE * 12];
        let read = inspect(&silence, 128., &cancel).unwrap();
        assert_eq!(read.error, Some(Error::Empty));
        assert!(read.sections.is_empty() && read.more);
        assert!(inspect(&silence[1..], 128., &cancel).is_err());
        assert!(inspect(&silence, f32::NAN, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(inspect(&silence, 128., &cancel).is_err());
    }
    #[test]
    fn exact_four_beat_file_is_usable_with_or_without_leading_silence() {
        let cancel = AtomicBool::new(false);
        let mut pcm = vec![0u8; 2 * RATE * 2];
        for beat in pcm.chunks_exact_mut(RATE) {
            // Short 62 Hz test pulses, one every 500 ms, starting at sample zero.
            for (i, pair) in beat.chunks_exact_mut(2).take(RATE / 24).enumerate() {
                let phase = std::f32::consts::TAU * 62. * i as f32 / RATE as f32;
                pair.copy_from_slice(&((phase.sin() * 26_000.) as i16).to_le_bytes());
            }
        }
        for lead in [0, RATE / 4] {
            let mut input = vec![0; 2 * lead];
            input.extend_from_slice(&pcm);
            let read = inspect(&input, 120., &cancel).unwrap();
            assert_eq!(read.error, None, "{read:?}");
            assert_eq!(read.sections.len(), 1);
            let section = read.sections[0];
            assert_eq!(section.bar.progress, 16);
            assert!(section.bar.lanes[0][0] > 0);
            assert!(section.end.abs_diff((200 + lead / BLOCK) as u16) <= 1);
            input.truncate(input.len() - 2 * RATE / 4);
            assert_eq!(
                inspect(&input, 120., &cancel).unwrap().error,
                Some(Error::Short)
            );
        }
    }

    #[test]
    fn local_transients_produce_separate_four_beat_ideas_only_at_full_length() {
        let mut pcm = vec![0u8; RATE * 8 * 2];
        for i in 0..RATE * 8 {
            let j = i % (RATE / 2);
            if j < 2400 && i > RATE / 4 {
                let t = j as f32 / RATE as f32;
                let v =
                    ((t * std::f32::consts::TAU * 72.).sin() * (-26. * t).exp() * 24000.) as i16;
                pcm[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
            }
        }
        let cancel = AtomicBool::new(false);
        let read = inspect(&pcm, 120., &cancel).unwrap();
        assert_eq!(read.error, None, "{read:?}");
        assert!((2..=4).contains(&read.sections.len()));
        assert!(read.sections.iter().all(|s| s.bar.progress == 16));
        assert!(
            read.sections
                .windows(2)
                .all(|s| s[1].end.abs_diff(s[0].end) > 180)
        );
        assert_eq!(
            inspect(&pcm[..RATE * 2], 120., &cancel).unwrap().error,
            Some(Error::Short)
        );
    }
    #[test]
    fn source_estimate_rejects_large_tempo_splits_and_stale_silence() {
        let mut frames = Vec::new();
        for i in 1..=12 {
            frames.push(AudioFeatures {
                frames_processed: 4000 * i,
                beat: true,
                envelope: 0.25,
                bpm: Some(126.),
                tempo_confidence: 0.97,
                ..Default::default()
            });
        }
        assert_eq!(reference(&frames), Some(126.));
        let mut bed = frames.clone();
        for f in &mut bed {
            f.beat = false;
        }
        assert_eq!(reference(&bed), None);
        for f in &mut bed {
            f.music.period = 7619;
            f.music.events[MusicFrame::KICK] = 4000;
        }
        assert_eq!(reference(&bed), None);
        for f in &mut bed {
            f.music.events[MusicFrame::KICK] = f.frames_processed;
        }
        assert_eq!(reference(&bed), Some(126.));
        for f in &mut frames[5..] {
            f.bpm = Some(64.);
        }
        assert_eq!(reference(&frames), None);
        for f in &mut frames {
            f.envelope = 0.;
        }
        assert_eq!(reference(&frames), None);
    }
}
