//! Bounded local decoding for deck recommendations and the rhythm picker.
//! The deck receives tempo and a coarse energy tag. Only the explicitly
//! selected file can return raw samples; neither path saves PCM to disk.
use super::{MoodTag, Pad};
#[cfg(windows)]
use crate::gpui_app::capture_input::audio::Process;
use crate::smart_assist::portable;
use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use voidcast_native::{audio_analysis::AudioAnalyzer, media::ffmpeg_command};

#[path = "../../song_analysis/stream.rs"]
mod song_stream;
pub(crate) use song_stream::stream_song;

const RATE: usize = 16_000;
const SECONDS: usize = 12;
const MAX_BYTES: usize = RATE * SECONDS * 2;
const DECODE_LIMIT: Duration = Duration::from_secs(4);
const BATCH_LIMIT: Duration = Duration::from_secs(24);
const LIMIT: usize = crate::workspace::DECK_COLUMNS as usize * crate::workspace::STAGE_LAYERS.len();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) enum GrooveError {
    NotLocal,
    Unreadable,
    Unavailable,
    Timeout,
    Cancelled,
}

#[derive(Clone, Copy)]
enum Purpose {
    Deck,
    Groove { start_seconds: u32 },
}

fn valid_pcm(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.len() <= MAX_BYTES && bytes.len().is_multiple_of(2)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) enum Analysis {
    Tempo(u16, Option<MoodTag>),
    Silent,
    Uncertain,
    Unreadable,
    NotLocal,
    Timeout,
    Unavailable,
}

impl Analysis {
    pub(in crate::gpui_app) fn bpm(self) -> Option<f32> {
        match self {
            Self::Tempo(v, _) => Some(f32::from(v)),
            _ => None,
        }
    }
}

// Vote at most once per observed grid pulse. Syncopated snares, offbeat
// hats and quiet tails are not additional tempo votes. A conflicting pair
// of clocks leaves the clip unlabelled rather than inventing an average.
fn classify(bytes: &[u8], cancel: &AtomicBool) -> Option<Analysis> {
    classify_with_pulses(bytes, cancel, |_| {})
}

/// Share the same accepted pulse positions with the file waveform. A pulse
/// is evidence for one tempo vote, not a guarantee of a stable overall BPM.
pub(in crate::gpui_app) fn classify_with_pulses(
    bytes: &[u8],
    cancel: &AtomicBool,
    mut pulse: impl FnMut(u64),
) -> Option<Analysis> {
    if !valid_pcm(bytes) {
        return Some(Analysis::Unreadable);
    }
    const BLOCK: usize = RATE / 100;
    let mut pcm = [0.0; BLOCK];
    let mut analyzer = AudioAnalyzer::new(RATE as u32, 1);
    let mut votes = Vec::new();
    let mut peak = 0.0f32;
    let mut low = 0.;
    let mut total = 0.;
    let mut last_pulse = 0;
    for block in bytes.chunks(BLOCK * 2) {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        for (dst, pair) in pcm.iter_mut().zip(block.chunks_exact(2)) {
            *dst = i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.;
        }
        let frame = analyzer.process_mono(&pcm[..block.len() / 2]);
        peak = peak.max(frame.envelope);
        low += frame.low;
        total += frame.low + frame.mid + frame.high;
        if let (Some(frame_at), Some(bpm)) = (frame.tempo_frame, frame.bpm) {
            if frame_at > last_pulse
                && frame_at <= frame.frames_processed
                && frame.envelope > 0.002
                && (0.8..=1.).contains(&frame.tempo_confidence)
            {
                votes.push(bpm);
                last_pulse = frame_at;
                pulse(frame_at);
            }
        }
    }
    if peak < 0.005 {
        return Some(Analysis::Silent);
    }
    if bytes.len() < 3 * RATE * 2 || votes.len() < 4 {
        return Some(Analysis::Uncertain);
    }
    votes.sort_unstable_by(f32::total_cmp);
    let bpm = votes[votes.len() / 2];
    let agreeing = votes
        .iter()
        .filter(|&&v| (v - bpm).abs() < bpm * 0.025)
        .count();
    if agreeing * 5 < votes.len() * 4 {
        return Some(Analysis::Uncertain);
    }
    // Descriptive hints, not an emotion classifier. Keep ambiguous profiles
    // untagged instead of assigning every song a mood from tempo alone.
    let character = if bpm >= 110. && low >= 0.38 * total {
        Some(MoodTag::Driving)
    } else if bpm <= 98. && peak < 0.2 {
        Some(MoodTag::Calm)
    } else {
        None
    };
    Some(Analysis::Tempo(bpm.round() as u16, character))
}

#[cfg(target_os = "macos")]
struct Process {
    child: std::process::Child,
    reaped: bool,
}

#[cfg(target_os = "macos")]
impl Process {
    fn supervised(cmd: &mut Command) -> Option<Self> {
        use std::os::unix::process::CommandExt;
        Some(Self {
            child: cmd.process_group(0).spawn().ok()?,
            reaped: false,
        })
    }
}

#[cfg(target_os = "macos")]
impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            // A wrapper can leave a second writer on stdout. Close the whole
            // group before the scoped reader joins, while we still own the PID.
            let pid = self.child.id() as libc::pid_t;
            if pid > 1 {
                // SAFETY: process_group(0) made this unreaped child its own leader.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn local_file(path: &Path, cancel: &AtomicBool, purpose: Purpose) -> Option<File> {
    let name = path.file_name()?.to_str()?;
    if crate::file_browser::conversion_artifact(path)
        || name
            .split('.')
            .any(|part| part.eq_ignore_ascii_case("partial"))
    {
        return None;
    }
    let stopped = || cancel.load(Ordering::Acquire);
    match purpose {
        Purpose::Groove { .. } => portable::open_local_groove(path, &stopped),
        Purpose::Deck => {
            let file = portable::open_local_media(path, &stopped)?;
            let meta = file.metadata().ok()?;
            (meta.is_file() && meta.len() > 0).then_some(file)
        }
    }
}

fn command(path: &Path, file: &File, purpose: Purpose) -> Option<Command> {
    command_with_limit(path, file, purpose, SECONDS)
}

fn command_with_limit(
    _path: &Path,
    _file: &File,
    purpose: Purpose,
    seconds: usize,
) -> Option<Command> {
    #[cfg(windows)]
    let (path, input) = {
        let raw = _path.to_str()?;
        (
            Path::new(raw.strip_prefix(r"\\?\").unwrap_or(raw)),
            Stdio::null(),
        )
    };
    // Keep the checked file seekable for MOV/MP4 indexes at the end. FFmpeg
    // inherits this file as descriptor zero; it never opens a second path.
    #[cfg(target_os = "macos")]
    let (path, input) = (Path::new("/dev/fd/0"), Stdio::from(_file.try_clone().ok()?));
    let mut cmd = ffmpeg_command();
    if seconds > SECONDS {
        // A partial decode is not a complete song.
        cmd.arg("-xerror");
    }
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-max_alloc",
        "67108864",
        "-filter_threads",
        "1",
        "-probesize",
        "5000000",
        "-analyzeduration",
        "2000000",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
    ]);
    const VIDEO_FORMATS: &str =
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,ogg";
    match purpose {
        Purpose::Deck => {
            cmd.arg(VIDEO_FORMATS);
        }
        Purpose::Groove { start_seconds } => {
            cmd.arg(format!("{VIDEO_FORMATS},wav,mp3,flac,aac,aiff"));
            // Seek on the checked input, not by decoding the whole prefix.
            if start_seconds != 0 {
                cmd.arg("-ss").arg(start_seconds.to_string());
            }
        }
    }
    cmd.arg("-i")
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-dn",
            "-t",
            &seconds.to_string(),
            "-ac",
            "1",
            "-ar",
            &RATE.to_string(),
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .env_remove("FFREPORT")
        .stdin(input)
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    Some(cmd)
}

/// One explicit user selection. Return only the first audio stream as
/// little-endian signed PCM; no path, decoder diagnostics or temporary files.
pub(in crate::gpui_app) fn groove_pcm(
    path: &Path,
    start_seconds: u32,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, GrooveError> {
    with_pcm(
        path,
        cancel,
        Instant::now() + DECODE_LIMIT,
        Purpose::Groove { start_seconds },
        Some,
    )
}

fn decode(path: &Path, cancel: &AtomicBool, deadline: Instant) -> Option<Analysis> {
    let until = deadline.min(Instant::now() + DECODE_LIMIT);
    let result = with_pcm(path, cancel, until, Purpose::Deck, |data| {
        classify(&data, cancel)
    });
    match result {
        Ok(analysis) => Some(analysis),
        Err(GrooveError::Cancelled) => None,
        Err(GrooveError::NotLocal) => Some(Analysis::NotLocal),
        Err(GrooveError::Unavailable) => Some(Analysis::Unavailable),
        Err(GrooveError::Timeout) => Some(Analysis::Timeout),
        Err(GrooveError::Unreadable) => Some(Analysis::Unreadable),
    }
}

// Keep the checked descriptor open through the consumer and identity check.
// In particular a deck clip must still match *after* tempo classification.
fn with_pcm<T>(
    path: &Path,
    cancel: &AtomicBool,
    until: Instant,
    purpose: Purpose,
    consume: impl FnOnce(Vec<u8>) -> Option<T>,
) -> Result<T, GrooveError> {
    use GrooveError::{Cancelled, NotLocal, Timeout, Unavailable, Unreadable};

    let check = || {
        if cancel.load(Ordering::Acquire) {
            Err(Cancelled)
        } else if Instant::now() >= until {
            Err(Timeout)
        } else {
            Ok(())
        }
    };
    check()?;
    let input = local_file(path, cancel, purpose);
    check()?;
    let input = input.ok_or(NotLocal)?;
    let before = input.metadata().map_err(|_| Unreadable)?;
    if !before.is_file() || before.len() == 0 {
        return Err(Unreadable);
    }
    let mut cmd = command(path, &input, purpose).ok_or(Unavailable)?;
    check()?;
    let mut child = Process::supervised(&mut cmd).ok_or(Unavailable)?;
    let output = child.child.stdout.take().ok_or(Unreadable)?;
    let result = thread::scope(|scope| {
        // Drop the process inside this scope before joining a blocked reader.
        let mut child = child;
        let reader = thread::Builder::new()
            .name("vj-inspect-pcm".into())
            .spawn_scoped(scope, move || {
                let mut data = Vec::with_capacity(MAX_BYTES + 1);
                output
                    .take((MAX_BYTES + 1) as u64)
                    .read_to_end(&mut data)
                    .map(|_| data)
            })
            .map_err(|_| Unavailable)?;
        loop {
            check()?;
            // Don't reap a macOS process group leader until all pipe writers
            // are gone. On timeout Drop must still be able to stop the group.
            #[cfg(target_os = "macos")]
            if !reader.is_finished() {
                thread::sleep(Duration::from_millis(15));
                continue;
            }
            let status = child.child.try_wait();
            #[cfg(target_os = "macos")]
            if matches!(status, Ok(Some(_))) {
                child.reaped = true;
            }
            match status {
                Ok(Some(status)) if !status.success() => return Err(Unreadable),
                Ok(Some(_)) if reader.is_finished() => {
                    let Ok(Ok(data)) = reader.join() else {
                        return Err(Unreadable);
                    };
                    if !valid_pcm(&data) {
                        return Err(Unreadable);
                    }
                    return Ok(data);
                }
                Err(_) => return Err(Unreadable),
                _ => thread::sleep(Duration::from_millis(15)),
            }
        }
    });
    if cancel.load(Ordering::Acquire) {
        return Err(Cancelled);
    }
    let value = consume(result?).ok_or(Cancelled)?;
    let unchanged = local_file(path, cancel, purpose)
        .and_then(|f| f.metadata().ok())
        .is_some_and(|after| portable::same(&before, &after));
    if cancel.load(Ordering::Acquire) {
        return Err(Cancelled);
    }
    if !unchanged {
        return Err(Unreadable);
    }
    Ok(value)
}

pub(super) struct Source {
    pub pad: Pad,
    pub epoch: u64,
    pub path: String,
}

struct Task {
    stop: Arc<AtomicBool>,
    rx: Receiver<(Pad, u64, Analysis)>,
    page: u16,
    total: usize,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Scan {
    results: HashMap<Pad, (u64, Analysis)>,
    task: Option<Task>,
}

impl Scan {
    pub(super) fn start(&mut self, page: u16, inputs: Vec<Source>) -> bool {
        if self.task.is_some() || inputs.is_empty() || inputs.len() > LIMIT {
            return false;
        }
        let total = inputs.len();
        let (tx, rx) = mpsc::sync_channel(total);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        if thread::Builder::new()
            .name("vj-page-audio".into())
            .spawn(move || {
                let deadline = Instant::now() + BATCH_LIMIT;
                let mut memo = HashMap::new();
                let mut unavailable = false;
                for source in inputs {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let item = if let Some(known) = memo.get(&source.path) {
                        *known
                    } else if unavailable {
                        Analysis::Unavailable
                    } else if Instant::now() >= deadline {
                        Analysis::Timeout
                    } else {
                        let Some(result) = decode(Path::new(&source.path), &cancel, deadline)
                        else {
                            break;
                        };
                        unavailable = result == Analysis::Unavailable;
                        result
                    };
                    memo.insert(source.path, item);
                    if tx.send((source.pad, source.epoch, item)).is_err() {
                        break;
                    }
                }
            })
            .is_err()
        {
            return false;
        }
        self.results.clear();
        self.task = Some(Task {
            stop,
            rx,
            page,
            total,
        });
        true
    }

    pub(super) fn progress(&self) -> Option<(usize, usize)> {
        self.task
            .as_ref()
            .map(|job| (self.results.len(), job.total))
    }

    pub(super) fn has_results(&self) -> bool {
        !self.results.is_empty()
    }

    pub(super) fn clear(&mut self) {
        if let Some(job) = &self.task {
            job.stop.store(true, Ordering::Release);
        }
        self.results.clear();
    }

    pub(super) fn measured(&self, pad: Pad, epoch: u64) -> Option<Analysis> {
        // Don't let a partial batch reorder visible suggestions on each clip.
        if self.task.is_some() {
            return None;
        }
        self.results
            .get(&pad)
            .and_then(|&(saved, result)| (saved == epoch).then_some(result))
    }

    pub(super) fn poll(&mut self, page: u16, allowed: bool) -> bool {
        let Some(job) = &self.task else {
            return false;
        };
        if job.page != page || !allowed {
            self.clear();
        }
        let Some(job) = &self.task else {
            return false;
        };
        let cancelled = job.stop.load(Ordering::Acquire);
        loop {
            match job.rx.try_recv() {
                Ok((pad, epoch, outcome)) if !cancelled => {
                    self.results.insert(pad, (epoch, outcome));
                }
                Ok(_) => {}
                Err(TryRecvError::Disconnected) => {
                    self.task = None;
                    return true;
                }
                Err(TryRecvError::Empty) => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests;
