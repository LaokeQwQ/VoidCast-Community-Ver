//! AutoShow's local-only song analysis. Live capture and decoded files share
//! the native sample clock; no time axis is based on UI ticks or pipe reads.
//! A scan retains only quarter-second energy sums and distinct tempo anchors.

use crate::autoshow::SongAnalysis;
use std::{
    io::Read,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
};
use voidcast_native::audio_analysis::{AudioAnalyzer, AudioFeatures};

mod arrange;
mod rate;
pub use rate::GridRate;

pub(crate) const MAX_MS: u32 = 7_200_000;
const BIN_MS: u32 = 250;
pub(crate) const FILE_RATE: usize = 16_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub song: SongAnalysis,
    /// Native clock certainty discounted for stretches without a stable grid.
    pub confidence: f32,
    pub tempo_changes: usize,
    /// Largest gap without a stable observation (including edge extrapolation).
    /// Source-clock timestamps; independent of any user-selected grid rate.
    pub longest_bridge_ms: Option<(u32, u32)>,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum AnalysisError {
    NotLocal,
    Unavailable,
    Busy,
    Unreadable,
    Timeout,
    Cancelled,
    Silent,
    Uncertain,
    TooLong,
    Discontinuous,
    InvalidRate,
}

impl AnalysisError {
    pub fn label(self, english: bool) -> &'static str {
        use crate::msg::{companion, desk, get, shared};
        get(
            english,
            match self {
                Self::NotLocal => companion::NOT_PLAIN_LOCAL_FILE,
                Self::Unavailable => companion::CHECK_FFMPEG,
                Self::Busy => companion::BUSY_TIMED_OUT_TRY_AGAIN,
                Self::Unreadable => companion::NO_AUDIO_CANNOT_DECODE,
                Self::Timeout => companion::TIMED_OUT,
                Self::Cancelled => shared::CANCELLED,
                Self::Silent => desk::SONG_ANALYSIS_SILENT,
                Self::Uncertain => desk::SONG_ANALYSIS_UNCERTAIN,
                Self::TooLong => desk::SONG_ANALYSIS_TOO_LONG,
                Self::Discontinuous => desk::SONG_ANALYSIS_INTERRUPTED,
                Self::InvalidRate => desk::SONG_GRID_RATE_INVALID,
            },
        )
    }
}

static WORKERS: AtomicUsize = AtomicUsize::new(0);

struct Permit;

impl Permit {
    fn acquire() -> Result<Self, AnalysisError> {
        // Let a new selection replace a cancelling job, without growing a queue
        // if the checked disk is temporarily unresponsive.
        WORKERS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .map(|_| Self)
            .map_err(|_| AnalysisError::Busy)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Each selection owns a private, single-use channel. Dropping the handle
/// cancels work without joining a decoder from the UI thread.
#[derive(Debug)]
pub struct FileAnalysis {
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicU32>,
    rx: Option<Receiver<Result<Report, AnalysisError>>>,
}

impl FileAnalysis {
    pub fn start(path: PathBuf) -> Result<Self, AnalysisError> {
        let permit = Permit::acquire()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicU32::new(0));
        let task = Self {
            cancel: cancel.clone(),
            progress: progress.clone(),
            rx: Some(rx),
        };
        std::thread::Builder::new()
            .name("vj-song-scan".into())
            .spawn(move || {
                let _permit = permit;
                #[cfg(any(windows, target_os = "macos"))]
                let result = crate::gpui_app::stream_song(&path, &cancel, &progress);
                #[cfg(not(any(windows, target_os = "macos")))]
                let result = {
                    let _ = (path, cancel, progress);
                    Err(AnalysisError::Unavailable)
                };
                let _ = tx.send(result);
            })
            .map_err(|_| AnalysisError::Busy)?;
        Ok(task)
    }

    /// Decoded audio duration so far, not guessed progress from file size.
    pub fn duration_ms(&self) -> u32 {
        self.progress.load(Ordering::Acquire)
    }

    pub fn poll(&mut self) -> Option<Result<Report, AnalysisError>> {
        let result = match self.rx.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(AnalysisError::Unreadable),
        };
        self.rx = None;
        Some(if self.cancel.load(Ordering::Acquire) {
            Err(AnalysisError::Cancelled)
        } else {
            result
        })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for FileAnalysis {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, Copy, Debug)]
struct Anchor {
    ms: u32,
    bpm: f32,
    confidence: f32,
}

#[derive(Debug, Default)]
struct Bin {
    power: f64,
    frames: u32,
}

/// Collect *raw* metronome snapshots from one selected PCM input. Capture
/// remains owned by the existing controller. This never opens a device.
#[derive(Default, Debug)]
pub struct LiveAnalysis {
    rate: u32,
    origin: u64,
    last: u64,
    peak: f32,
    bins: Vec<Bin>,
    anchors: Vec<Anchor>,
    failed: Option<AnalysisError>,
}

impl LiveAnalysis {
    /// The first snapshot defines zero, even if the device has run for hours.
    /// Repeated reads of the same mailbox frame are harmless.
    pub fn push(&mut self, frame: AudioFeatures) -> Result<(), AnalysisError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        let result = self.observe(frame);
        self.failed = result.err();
        result
    }

    fn observe(&mut self, frame: AudioFeatures) -> Result<(), AnalysisError> {
        use AnalysisError::{Discontinuous, TooLong};
        let rate = frame.music.sample_rate;
        let now = frame.frames_processed;
        if !(8_000..=192_000).contains(&rate) || frame.tempo_frame.is_none() {
            return Err(Discontinuous);
        }
        if self.rate == 0 {
            self.rate = rate;
            self.origin = now;
            self.last = now;
        }
        let hz = u64::from(rate);
        if rate != self.rate || now < self.last || now - self.last > hz * 2 {
            return Err(Discontinuous);
        }
        if now == self.last {
            return Ok(());
        }
        let end = now - self.origin;
        if end > hz * u64::from(MAX_MS / 1000) {
            return Err(TooLong);
        }

        let level = frame.envelope;
        if !(0.0..=1.).contains(&level) {
            return Err(Discontinuous);
        }
        self.peak = self.peak.max(level);
        // Weight by elapsed samples, splitting spans at exact bin boundaries.
        // Neither driver buffer size nor repeated reads get extra votes.
        let mut at = self.last - self.origin;
        self.last = now;
        let width = hz * u64::from(BIN_MS);
        while at < end {
            let index = at * 1000 / width;
            let next = end.min(((index + 1) * width).div_ceil(1000));
            if index as usize == self.bins.len() {
                self.bins.push(Bin::default());
            }
            let bin = &mut self.bins[index as usize];
            bin.power += f64::from(level * level) * (next - at) as f64;
            bin.frames += (next - at) as u32;
            at = next;
        }

        if let (Some(sample), Some(bpm)) = (frame.tempo_frame, frame.bpm) {
            if sample > self.origin
                && sample <= now
                && now - sample <= hz * 2
                && level > 0.002
                && (55.0..=200.0).contains(&bpm)
                && (0.70..=1.).contains(&frame.tempo_confidence)
            {
                let ms = ((sample - self.origin) * 1000 / hz) as u32;
                // Native lock publishes a held frame. Keep only one observation
                // per pulse and cap the number of entries on malformed input.
                if self.anchors.last().is_none_or(|prev| ms >= prev.ms + 200) {
                    self.anchors.push(Anchor {
                        ms,
                        bpm,
                        confidence: frame.tempo_confidence,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn duration_ms(&self) -> u32 {
        ((self.last - self.origin) * 1000).div_ceil(u64::from(self.rate.max(1))) as u32
    }

    pub fn finish(self) -> Result<Report, AnalysisError> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        let duration = self.duration_ms();
        if duration == 0 {
            return Err(AnalysisError::Unreadable);
        }
        if self.peak < 0.005 {
            return Err(AnalysisError::Silent);
        }
        arrange::summarize(duration, self.bins, self.anchors)
    }
}

/// Streaming s16le, matching the local rhythm picker. Assemble complete
/// ten-millisecond hops even if stdout splits a single sample across reads.
pub(crate) fn measure_reader(
    input: impl Read,
    cancel: &AtomicBool,
    progress: &AtomicU32,
) -> Result<Report, AnalysisError> {
    use AnalysisError::{Cancelled, Unreadable};
    const HOP: usize = FILE_RATE / 100;
    let mut input = std::io::BufReader::new(input);
    let mut bytes = [0u8; HOP * 2];
    let mut pcm = [0f32; HOP];
    let mut analyzer = AudioAnalyzer::new(FILE_RATE as u32, 1);
    let mut capture = LiveAnalysis {
        rate: FILE_RATE as u32,
        ..Default::default()
    };
    loop {
        let mut len = 0;
        while len < bytes.len() {
            if cancel.load(Ordering::Acquire) {
                return Err(Cancelled);
            }
            match input.read(&mut bytes[len..]) {
                Ok(0) => break,
                Ok(n) => len += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Unreadable),
            }
        }
        if len == 0 {
            break;
        }
        if !len.is_multiple_of(2) {
            return Err(Unreadable);
        }
        for (sample, pair) in pcm.iter_mut().zip(bytes[..len].chunks_exact(2)) {
            *sample = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.;
        }
        capture.push(analyzer.process_mono(&pcm[..len / 2]))?;
        progress.store(capture.duration_ms(), Ordering::Release);
    }
    if cancel.load(Ordering::Acquire) {
        return Err(Cancelled);
    }
    capture.finish()
}

#[cfg(test)]
mod tests;
