//! Real local media decoding for VoidCast Studio:
//! 1. Static images (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`) via `image` crate (1280x720 default, up to UHD for selected stills + 256x144 thumb)
//! 2. Pure-Rust HAP1 / HAP5 / HAPQ `.mov` decoder (QuickTime `moov`/`mdat` reader + Snappy + BC1/BC3/YCoCg)
//! 3. Animated `.gif` pure-Rust fallback + universal local video stream player (`ffprobe` + background `ffmpeg` pipe)

pub mod convert;

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView, RgbaImage};

/// Default decoded output limit for moving frames; not the final Program size.
pub const MAX_DECODE_WIDTH: u32 = 1280;
pub const MAX_DECODE_HEIGHT: u32 = 720;
/// Canonical thumbnail dimensions matching `OffscreenStageRenderer` 64px alignment.
pub const THUMB_WIDTH: u32 = 256;
pub const THUMB_HEIGHT: u32 = 144;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Probed or decoded metadata for a local media file.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaMetadata {
    pub path: String,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_sec: f32,
    pub is_animated: bool,
}

/// High-level media category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    HapMov,
    VideoStream,
}

/// Shared latest decoded video frame produced by background decoder threads.
#[derive(Clone, Debug)]
pub struct LatestVideoFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
    pub frame_index: u64,
}

/// Decoded media representation held by [`LocalMediaPlayer`].
pub enum LoadedMediaClip {
    StaticImage {
        width: u32,
        height: u32,
        bgra: Arc<Vec<u8>>,
        thumbnail: Arc<Vec<u8>>,
    },
    HapVideo(VideoStream),
    AnimatedFrames {
        frames: Vec<TimedFrame>,
        thumbnail: Arc<Vec<u8>>,
        cursor_idx: usize,
        one_shot: bool,
        last_advance: Instant,
        delivered_initial: bool,
    },
    StreamVideo(VideoStream),
}

type Frame = (u32, u32, Arc<Vec<u8>>);
type TimedFrame = (u32, u32, Arc<Vec<u8>>, Duration);

/// The producer never queues a backlog. The render thread only takes a short
/// mutex to clone the newest frame, including for native Hap video.
#[derive(Default)]
struct DecodeState {
    latest: Mutex<Option<LatestVideoFrame>>,
    error: Mutex<Option<String>>,
    reading: Mutex<Option<Instant>>,
    presented: AtomicBool,
    paused: AtomicBool,
    speed: AtomicU32,
    stop: AtomicBool,
}

pub struct VideoStream {
    shared: Arc<DecodeState>,
    child: Option<Running>,
    worker: Option<JoinHandle<()>>,
    thumbnail: Arc<Vec<u8>>,
    last_seen: u64,
    fallback: Option<String>,
    restart_on_wrap: bool,
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Kill first, so read_exact and the stderr drain can both complete.
        drop(self.child.take());
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

// A renderer may still own the previous frame when we start reading
// the next one. Give that allocation one more turn, never a queue or a
// wait. Only exclusive, tightly packed storage may be overwritten.
fn take_pipe_pixels(
    deferred: &mut Option<Arc<Vec<u8>>>,
    retired: Option<Arc<Vec<u8>>>,
    bytes: usize,
) -> Vec<u8> {
    let tight = |p: &Arc<Vec<u8>>| p.len() == bytes && p.capacity() == bytes;
    let previous = deferred.take();
    if let Some(frame) = retired.filter(tight) {
        match Arc::try_unwrap(frame) {
            Ok(pixels) => return pixels,
            Err(busy) if bytes <= 1920 * 1080 * 4 => *deferred = Some(busy),
            Err(_) => {}
        }
    }
    previous
        .filter(tight)
        .and_then(Arc::into_inner)
        .unwrap_or_else(|| vec![0; bytes])
}

impl VideoStream {
    fn start(
        poster: bool,
        cancel: &AtomicBool,
        child: Option<Running>,
        thumbnail: Option<Arc<Vec<u8>>>,
        mut next: impl FnMut() -> Result<Option<(Frame, f32)>, String> + Send + 'static,
    ) -> Result<Self, String> {
        Self::start_with_retired(poster, cancel, child, thumbnail, move |old| {
            drop(old);
            next()
        })
    }

    fn start_with_retired(
        poster: bool,
        cancel: &AtomicBool,
        mut child: Option<Running>,
        thumbnail: Option<Arc<Vec<u8>>>,
        mut next: impl FnMut(Option<Arc<Vec<u8>>>) -> Result<Option<(Frame, f32)>, String>
        + Send
        + 'static,
    ) -> Result<Self, String> {
        let shared = Arc::new(DecodeState::default());
        shared.speed.store(1f32.to_bits(), Ordering::Relaxed);
        let state = Arc::clone(&shared);
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let errors = child
            .as_mut()
            .and_then(|p| p.0.stderr.take())
            .map(|pipe| thread::spawn(move || drain_tail(pipe, ERR_LIMIT)));
        let worker = thread::Builder::new()
            .name("voidcast-decode".into())
            .spawn(move || {
                let mut deadline = Instant::now();
                let mut seq = 0;
                let mut retired = None;
                while !state.stop.load(Ordering::Acquire) {
                    *state.reading.lock().unwrap() = Some(Instant::now());
                    let decoded = next(retired.take());
                    *state.reading.lock().unwrap() = None;
                    let ((width, height, bgra), period) = match decoded {
                        Ok(Some(frame)) => frame,
                        Ok(None) if seq > 0 => {
                            // A finite decoder ending on a complete frame is not a
                            // playback failure. Still surface FFmpeg error output.
                            if let Some(errors) = errors {
                                let tail = errors.join().unwrap_or_default();
                                if !tail.is_empty() {
                                    *state.error.lock().unwrap() =
                                        Some(String::from_utf8_lossy(&tail).trim().to_owned());
                                }
                            }
                            return;
                        }
                        Ok(None) => {
                            let _ =
                                ready.send(Err("no video frame at the requested cue".to_owned()));
                            return;
                        }
                        Err(mut message) => {
                            if let Some(errors) = errors {
                                let tail = errors.join().unwrap_or_default();
                                if !tail.is_empty() {
                                    message.push_str(": ");
                                    message.push_str(String::from_utf8_lossy(&tail).trim());
                                }
                            }
                            *state.error.lock().unwrap() = Some(message.clone());
                            if seq == 0 {
                                let _ = ready.send(Err(message));
                            }
                            return;
                        }
                    };
                    // Decode ahead one frame. Advance the presentation deadline
                    // independently of how long the disk read / decode took.
                    if seq > 0 {
                        loop {
                            if state.stop.load(Ordering::Acquire) {
                                return;
                            }
                            if state.paused.load(Ordering::Acquire) {
                                thread::park_timeout(Duration::from_millis(80));
                                deadline = Instant::now();
                            } else if let Some(wait) =
                                deadline.checked_duration_since(Instant::now())
                            {
                                thread::park_timeout(wait.min(Duration::from_millis(50)));
                            } else {
                                break;
                            }
                        }
                    }
                    seq += 1;
                    // Move the displaced handle out of the mailbox. Reclaim or
                    // drop it outside the lock; never borrow the visible frame.
                    let old = state.latest.lock().unwrap().replace(LatestVideoFrame {
                        width,
                        height,
                        bgra: Arc::clone(&bgra),
                        frame_index: seq,
                    });
                    retired = old.map(|frame| frame.bgra);
                    if seq == 1 {
                        if ready.send(Ok((width, height, bgra))).is_err() || poster {
                            return;
                        }
                        // Start the transport at the first poll. Otherwise, thumbnail
                        // generation or a slow UI can skip the cue frame.
                        while !state.presented.load(Ordering::Acquire) {
                            if state.stop.load(Ordering::Acquire) {
                                return;
                            }
                            thread::park_timeout(Duration::from_secs(1));
                        }
                        deadline = Instant::now();
                    }
                    let speed = f32::from_bits(state.speed.load(Ordering::Relaxed));
                    let interval = Duration::from_secs_f32(period.clamp(1. / 240., 30.) / speed);
                    deadline += interval;
                    if deadline.elapsed() > interval {
                        deadline = Instant::now();
                    }
                }
            })
            .map_err(|e| format!("failed to start video decoder: {e}"))?;
        let mut result = Self {
            shared,
            child,
            worker: Some(worker),
            thumbnail: Arc::default(),
            last_seen: 0,
            fallback: None,
            restart_on_wrap: false,
        };
        // Do not return a player with no frames, or a thumbnail from another decoder.
        let start = Instant::now();
        let (width, height, bgra) = loop {
            check_cancel(cancel)?;
            // Bound cancellation latency during rapid retriggers. Reception
            // itself wakes immediately, even while the timeout is shorter.
            match started.recv_timeout(Duration::from_millis(6)) {
                Ok(first) => break first?,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if start.elapsed() < TOOL_TIMEOUT => {}
                Err(e) => return Err(format!("no first video frame: {e}")),
            }
        };
        check_cancel(cancel)?;
        result.thumbnail = match thumbnail {
            Some(saved) => saved,
            None => Arc::new(bgra_thumbnail(width, height, &bgra)?),
        };
        Ok(result)
    }

    fn poll(&mut self) -> Option<Frame> {
        let guard = self.shared.latest.lock().ok()?;
        let frame = guard.as_ref()?;
        if frame.frame_index == self.last_seen {
            return None;
        }
        if self.last_seen == 0 {
            self.shared.presented.store(true, Ordering::Release);
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        self.last_seen = frame.frame_index;
        Some((frame.width, frame.height, Arc::clone(&frame.bgra)))
    }
}

/// Immutable, already decoded GIF frames. No player state, worker or file handle
/// is retained; restarting restores the original cursor and frame durations.
#[derive(Clone)]
pub struct GifReplay {
    metadata: MediaMetadata,
    frames: Arc<[TimedFrame]>,
    thumbnail: Arc<Vec<u8>>,
    cursor_idx: usize,
    bytes: usize,
}

impl GifReplay {
    pub fn retained_pixel_bytes(&self) -> usize {
        self.bytes
    }

    pub fn restart(&self, one_shot: bool) -> LocalMediaPlayer {
        LocalMediaPlayer {
            metadata: self.metadata.clone(),
            kind: MediaKind::VideoStream,
            paused_at: None,
            speed_local: 1.,
            clip: LoadedMediaClip::AnimatedFrames {
                frames: self.frames.to_vec(),
                thumbnail: self.thumbnail.clone(),
                cursor_idx: self.cursor_idx,
                one_shot,
                last_advance: Instant::now(),
                delivered_initial: false,
            },
        }
    }
}

/// Unified local media player supporting static images, native Hap MOV, GIF,
/// and locally available FFmpeg video decoders.
pub struct LocalMediaPlayer {
    metadata: MediaMetadata,
    kind: MediaKind,
    paused_at: Option<Instant>,
    speed_local: f32,
    clip: LoadedMediaClip,
}

#[derive(Clone, Copy)]
struct PlaybackCue {
    // At most 1080p for an active decoder. UHD is reserved for single references.
    decode_size: Option<(u32, u32)>,
    start_norm: f32,
    poster: bool,
    one_shot: bool,
    end_norm: Option<f32>,
}

// A loop caches only the BGRA frames actually decoded for its selected range.
// Reserve globally before opening the pipe so concurrent GO cannot oversubscribe.
const STREAM_CACHE_LIMIT: usize = 64 * 1024 * 1024;
const TOTAL_CACHE_LIMIT: usize = 192 * 1024 * 1024;
static LOOP_BYTES: AtomicUsize = AtomicUsize::new(0);

struct LoopCache {
    reserved: usize,
    frames: Vec<(Frame, f32)>,
    cursor: usize,
}

impl LoopCache {
    fn reserve(count: usize, frame_bytes: usize) -> Option<Self> {
        if !(1..=4096).contains(&count) {
            return None;
        }
        let reserved = frame_bytes.checked_add(128)?.checked_mul(count)?;
        if reserved > STREAM_CACHE_LIMIT {
            return None;
        }
        LOOP_BYTES.try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
            used.checked_add(reserved).filter(|&n| n <= TOTAL_CACHE_LIMIT)
        }).ok()?;
        let mut cache = Self { reserved, frames: Vec::new(), cursor: 0 };
        cache.frames.try_reserve_exact(count).ok()?;
        Some(cache)
    }

    fn next(&mut self) -> Option<(Frame, f32)> {
        let frame = self.frames.get(self.cursor)?.clone();
        self.cursor = (self.cursor + 1) % self.frames.len();
        Some(frame)
    }
}

impl Drop for LoopCache {
    fn drop(&mut self) {
        self.frames.clear();
        LOOP_BYTES.fetch_sub(self.reserved, Ordering::AcqRel);
    }
}

// Intersect the range with real sample times. Retain fractional end frames,
// and leave full source duration/fps in metadata for the inspector.
struct ClipWindow {
    start: f64,
    end: f64,
    cursor: f64,
}

impl ClipWindow {
    fn new(cue: PlaybackCue, duration: f64) -> Option<Self> {
        Some(Self {
            start: f64::from(cue.start_norm) * duration,
            end: f64::from(cue.end_norm?) * duration,
            cursor: 0.,
        })
    }

    fn intersect(&mut self, period: f64) -> Option<f64> {
        let begin = self.cursor.max(self.start);
        self.cursor += period;
        let span = self.cursor.min(self.end) - begin;
        // Ignore sub-microsecond rounding crumbs at exact sample boundaries.
        (span > 0.000_001).then_some(span)
    }
}

// GIF and Hap may use non-uniform frame durations. Select the frame interval
// containing the cue, not a percentage of the frame count.
fn timed_frame_index(
    start_norm: f32,
    durations: impl ExactSizeIterator<Item = f64> + Clone,
) -> Result<usize, String> {
    let last = durations.len().checked_sub(1).ok_or("empty media track")?;
    if start_norm == 0.0 || last == 0 {
        return Ok(0);
    }
    let total: f64 = durations.clone().sum();
    if !total.is_finite() || total <= 0.0 {
        return Err("cannot seek: invalid media timing".into());
    }
    let target = f64::from(start_norm) * total;
    let mut end = 0.;
    for (index, duration) in durations.enumerate() {
        end += duration;
        if target < end {
            return Ok(index);
        }
    }
    Ok(last)
}

impl LocalMediaPlayer {
    /// Opens a local image, HAP `.mov`, animated GIF, or FFmpeg-supported video file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::open_with_cancel(path, false, &AtomicBool::new(false))
    }

    /// An FFmpeg poster job decodes just one frame. The preview size may differ from
    /// playback metadata. Cancellation interrupts probes and startup waits.
    pub fn open_with_cancel(
        path: impl AsRef<Path>,
        poster: bool,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_at_with_cancel(path, poster, 0.0, cancel)
    }

    /// Cue the first presented frame at a normalized media time. 1.0 selects
    /// the last frame; playback subsequently loops to the beginning. Static
    /// images ignore the cue. A poster retains just the selected still.
    pub fn open_at_with_cancel(
        path: impl AsRef<Path>,
        poster: bool,
        start_norm: f32,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_cued(
            path.as_ref(),
            PlaybackCue {
                decode_size: None,
                start_norm,
                poster,
                one_shot: false,
                end_norm: None,
            },
            cancel,
            &mut None,
        )
    }

    /// One small, untimed thumbnail for the disk cache. In particular, the
    /// GIF reader must not walk a long animation just to learn its duration.
    pub fn first_frame_thumbnail(path: impl AsRef<Path>, cancel: &AtomicBool) -> Option<Frame> {
        let path = path.as_ref();
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let player = match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => {
                Self::open_static_image(path, &ext, Some((THUMB_WIDTH, THUMB_HEIGHT)))
            }
            _ => Self::open_with_cancel(path, true, cancel),
        }.ok()?;
        if cancel.load(Ordering::Acquire) { None } else { player.thumbnail() }
    }

    /// One silent, bounded source sample for the operator's hover card. Never
    /// borrow a transport, a hardware decoder, or the live loop cache. Bypass
    /// native Hap and GIF here: they can retain full-size frames or timelines.
    /// As with playback, create, poll and drop on a background worker only.
    pub fn open_hover_at(
        path: &Path,
        range: (f32, f32),
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        check_cancel(cancel)?;
        let (lo, hi) = range;
        if !(0. <= lo && lo < hi && hi <= 1.) {
            return Err("invalid hover range".into());
        }
        let cap = Some((512, 288));
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
            let (w, h) = image::image_dimensions(path).map_err(|_| "unreadable hover image")?;
            if u64::from(w) * u64::from(h) > 4096 * 2160 {
                return Err("hover image over budget".into());
            }
            check_cancel(cancel)?;
            return Self::open_static_image(path, &ext, cap);
        }
        let probe = probe_local(path, cancel)?;
        let mut metadata = probe.meta.clone();
        if (lo > 0. || hi < 1.) && metadata.duration_sec <= 0. {
            return Err("unknown hover range".into());
        }
        let (w, h) = fit_decode(metadata.width, metadata.height, cap);
        metadata.width = (w & !1).max(2);
        metadata.height = (h & !1).max(2);
        metadata.fps = metadata.fps.clamp(1., 12.);
        let cue = PlaybackCue {
            decode_size: cap,
            start_norm: lo,
            end_norm: (hi < 1.).then_some(hi),
            one_shot: true,
            poster: false,
        };
        let stream = Self::launch_decoder(path, cue, cancel, &metadata, None, &probe, true)?;
        Ok(Self {
            metadata,
            kind: MediaKind::VideoStream,
            paused_at: None,
            speed_local: 1.,
            clip: LoadedMediaClip::StreamVideo(stream),
        })
    }

    /// Decode one high-detail reference instead of scaling the 256px browser
    /// poster up to Program. Does not enlarge low-resolution source files.
    /// Native GIFs retain the existing animation memory cap.
    pub fn open_reference_at(
        path: impl AsRef<Path>,
        start_norm: f32,
        width: u32,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        if !matches!(width, 1280 | 1920 | 3840) {
            return Err("unsupported reference width".into());
        }
        Self::open_cued(
            path.as_ref(),
            PlaybackCue {
                decode_size: Some((width, width / 16 * 9)),
                start_norm,
                poster: true,
                one_shot: true,
                end_norm: None,
            },
            cancel,
            &mut None,
        )
    }

    /// As open_at_with_cancel, but retain the final frame rather than looping.
    pub fn open_once_at_with_cancel(
        path: impl AsRef<Path>,
        poster: bool,
        start_norm: f32,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_cued(
            path.as_ref(),
            PlaybackCue {
                decode_size: None,
                start_norm,
                poster,
                one_shot: true,
                end_norm: None,
            },
            cancel,
            &mut None,
        )
    }

    /// Decode only [start_norm, end_norm), while preserving the original timeline.
    /// Callers must check needs_restart_on_wrap for segments over the cache budget.
    pub fn open_segment_with_cancel(
        path: impl AsRef<Path>,
        start_norm: f32,
        end_norm: f32,
        one_shot: bool,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_playback_with_cancel(path, start_norm, Some(end_norm), one_shot, false, cancel)
    }

    /// Open one demanded clip. HD raises the FFmpeg ceiling from 720p to
    /// 1080p, not the source resolution, queue depth, or loop-cache budget.
    /// Native HAP and GIF readers retain their own limits.
    pub fn open_playback_with_cancel(
        path: impl AsRef<Path>,
        start_norm: f32,
        end_norm: Option<f32>,
        one_shot: bool,
        hd: bool,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_playback_reusing_probe(path, start_norm, end_norm, one_shot, hd, cancel, &mut None)
    }

    /// As open_playback_with_cancel, but exchange a verified local source's
    /// probe with the caller. The decoder is always fresh: never substitute
    /// the cached poster, a previous playhead, or an old frame for live video.
    pub fn open_playback_reusing_probe(
        path: impl AsRef<Path>,
        start_norm: f32,
        end_norm: Option<f32>,
        one_shot: bool,
        hd: bool,
        cancel: &AtomicBool,
        reuse: &mut Option<PlaybackProbe>,
    ) -> Result<Self, String> {
        if end_norm.is_some_and(|end| !(0.0..=1.0).contains(&end) || start_norm >= end) {
            return Err("invalid normalized media segment".into());
        }
        Self::open_cued(
            path.as_ref(),
            PlaybackCue {
                decode_size: Some(if hd {
                    (1920, 1080)
                } else {
                    (MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT)
                }),
                start_norm,
                end_norm,
                one_shot,
                poster: false,
            },
            cancel,
            reuse,
        )
    }

    /// Call before presentation, and reuse only for the same source, cue and
    /// range. Pixel buffers are shared; long GIFs streamed by FFmpeg never fit.
    pub fn gif_replay(&self, max_bytes: usize) -> Option<GifReplay> {
        let LoadedMediaClip::AnimatedFrames {
            frames, thumbnail, cursor_idx, delivered_initial: false, ..
        } = &self.clip else { return None };
        let bytes = frames.iter().fold(thumbnail.capacity(), |n, (_, _, pixels, _)| {
            n.saturating_add(pixels.capacity())
        });
        (bytes <= max_bytes).then(|| GifReplay {
            metadata: self.metadata.clone(),
            frames: Arc::from(frames.as_slice()),
            thumbnail: thumbnail.clone(),
            cursor_idx: *cursor_idx,
            bytes,
        })
    }

    /// A large FFmpeg segment is decoded once. Its owner can reopen on wrap,
    /// retaining the previous valid frame until the next first frame arrives.
    pub fn needs_restart_on_wrap(&self) -> bool {
        self.stream().is_some_and(|s| s.restart_on_wrap)
    }

    fn open_cued(
        path_ref: &Path,
        cue: PlaybackCue,
        cancel: &AtomicBool,
        reuse: &mut Option<PlaybackProbe>,
    ) -> Result<Self, String> {
        check_cancel(cancel)?;
        if !(0.0..=1.0).contains(&cue.start_norm) {
            return Err("normalized media cue must be finite and in [0, 1]".into());
        }
        if !path_ref.is_file() {
            return Err(format!("media path does not exist: {}", path_ref.display()));
        }

        let ext = path_ref
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" => Self::open_static_image(path_ref, &ext, cue.decode_size),
            "gif" => Self::open_gif(path_ref, cue, cancel, reuse),
            "mov" => {
                // Check if this `.mov` uses a HAP codec; if so, decode purely in Rust with zero deps!
                if let Ok(track) = parse_mov_hap_file(path_ref) {
                    check_cancel(cancel)?;
                    return Self::open_hap_mov(path_ref, track, cue, cancel).or_else(|native| {
                        check_cancel(cancel)?;
                        Self::open_ffmpeg_stream(path_ref, cue, cancel, reuse).map_err(|fallback| {
                            if fallback == "cancelled" {
                                fallback
                            } else {
                                format!("Hap: {native}. FFmpeg: {fallback}")
                            }
                        })
                    });
                }
                Self::open_ffmpeg_stream(path_ref, cue, cancel, reuse)
            }
            "mp4" | "mkv" | "webm" | "avi" | "m4v" => {
                Self::open_ffmpeg_stream(path_ref, cue, cancel, reuse)
            }
            _ => {
                // Probe as image first, otherwise fall back to FFmpeg stream
                if let Ok(image) = Self::open_static_image(path_ref, &ext, cue.decode_size) {
                    return Ok(image);
                }
                Self::open_ffmpeg_stream(path_ref, cue, cancel, reuse)
            }
        }
    }

    fn open_static_image(
        path: &Path,
        ext: &str,
        bounds: Option<(u32, u32)>,
    ) -> Result<Self, String> {
        let mut reader = image::ImageReader::open(path)
            .and_then(|r| r.with_guessed_format())
            .map_err(|e| format!("failed to open image {}: {e}", path.display()))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let img = reader
            .decode()
            .map_err(|e| format!("failed to decode image {}: {e}", path.display()))?;
        let (orig_w, orig_h) = img.dimensions();
        let (fit_w, fit_h) = fit_decode(orig_w, orig_h, bounds);
        let resized = if fit_w != orig_w || fit_h != orig_h {
            if img.color().has_alpha() {
                DynamicImage::ImageRgba8(resize_straight_alpha(img.into_rgba8(), fit_w, fit_h))
            } else {
                img.resize_exact(fit_w, fit_h, FilterType::CatmullRom)
            }
        } else {
            img
        };
        let thumb_bgra = Arc::new(render_thumbnail_256x144(&resized));
        let bgra = Arc::new(rgba_to_bgra(resized.into_rgba8()));

        let metadata = MediaMetadata {
            path: path.display().to_string(),
            codec: ext.to_ascii_uppercase(),
            width: fit_w,
            height: fit_h,
            fps: 0.0,
            duration_sec: 0.0,
            is_animated: false,
        };

        Ok(Self {
            metadata,
            kind: MediaKind::Image,
            paused_at: None,
            speed_local: 1.0,
            clip: LoadedMediaClip::StaticImage {
                width: fit_w,
                height: fit_h,
                bgra,
                thumbnail: thumb_bgra,
            },
        })
    }

    fn open_gif(
        path: &Path,
        cue: PlaybackCue,
        cancel: &AtomicBool,
        reuse: &mut Option<PlaybackProbe>,
    ) -> Result<Self, String> {
        // Only a successful streaming fallback can yield a probe for a GIF.
        // Do not decode and discard 96 MiB again on every verified retrigger.
        if reuse.as_ref().is_some_and(|saved| Path::new(&saved.meta.path) == path) {
            return Self::open_ffmpeg_stream(path, cue, cancel, reuse);
        }
        let file =
            File::open(path).map_err(|e| format!("failed to open gif {}: {e}", path.display()))?;
        let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
            .map_err(|e| format!("failed to decode gif {}: {e}", path.display()))?;
        let (w, h) = image::ImageDecoder::dimensions(&decoder);
        if !valid_dimensions(w, h) {
            return Err("unsupported GIF dimensions".into());
        }
        // Resize each frame as it arrives. Very long loops are streamed instead of
        // retaining both unscaled and scaled copies for the lifetime of the deck.
        let mut total_dur = Duration::ZERO;
        let mut frames = Vec::new();
        let (out_w, out_h) = fit_within_max(w, h, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
        let mut thumbnail = None;
        let mut bytes = 0;
        let mut frame_count = 0;
        for frame in decoder.into_frames() {
            check_cancel(cancel)?;
            let frame = frame.map_err(|e| format!("GIF error: {e}"))?;
            bytes += out_w as usize * out_h as usize * 4;
            if bytes > 96 * 1024 * 1024 || frame_count >= 4096 {
                drop(frames);
                return Self::open_ffmpeg_stream(path, cue, cancel, reuse);
            }
            let (num, den) = frame.delay().numer_denom_ms();
            let delay_ms = num.checked_div(den).unwrap_or(33).max(16);
            let dur = Duration::from_millis(delay_ms as u64);
            total_dur += dur;
            frame_count += 1;
            // Keep full timing metadata for the matrix, not an entire
            // animation's worth of scaled pixels for a poster-only request.
            if cue.poster && cue.start_norm == 0.0 && frame_count > 1 {
                continue;
            }
            let dyn_img = DynamicImage::ImageRgba8(frame.into_buffer());
            let (ow, oh) = dyn_img.dimensions();
            let (fw, fh) = fit_within_max(ow, oh, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
            let resized = if fw != ow || fh != oh {
                DynamicImage::ImageRgba8(resize_straight_alpha(dyn_img.into_rgba8(), fw, fh))
            } else {
                dyn_img
            };
            if frames.is_empty() {
                thumbnail = Some(Arc::new(render_thumbnail_256x144(&resized)));
            }
            let bgra = Arc::new(rgba_to_bgra(resized.into_rgba8()));
            frames.push((fw, fh, bgra, dur));
        }
        check_cancel(cancel)?;
        let mut thumb = thumbnail.ok_or("GIF contains no frames")?;
        let mut cursor_idx = if let Some(mut window) = ClipWindow::new(cue, total_dur.as_secs_f64()) {
            frames.retain_mut(|frame| {
                let Some(span) = window.intersect(frame.3.as_secs_f64()) else { return false };
                frame.3 = Duration::from_secs_f64(span);
                true
            });
            if frames.is_empty() {
                return Err("no GIF frame inside the segment".into());
            }
            0
        } else {
            timed_frame_index(cue.start_norm, frames.iter().map(|f| f.3.as_secs_f64()))?
        };
        if cursor_idx != 0 || cue.end_norm.is_some() {
            let (w, h, buf, _) = &frames[cursor_idx];
            thumb = Arc::new(bgra_thumbnail(*w, *h, buf)?);
        }
        if cue.poster {
            frames.swap(0, cursor_idx);
            frames.truncate(1);
            cursor_idx = 0;
        }
        if frame_count == 1 {
            let (width, height, bgra, _) = frames.pop().unwrap();
            return Ok(Self {
                metadata: MediaMetadata {
                    path: path.display().to_string(),
                    codec: "GIF".to_owned(),
                    width,
                    height,
                    fps: 0.0,
                    duration_sec: 0.0,
                    is_animated: false,
                },
                kind: MediaKind::Image,
                paused_at: None,
                speed_local: 1.0,
                clip: LoadedMediaClip::StaticImage {
                    width,
                    height,
                    bgra,
                    thumbnail: thumb,
                },
            });
        }
        let fps = if total_dur.as_secs_f32() > 0.0 {
            (frame_count as f32 / total_dur.as_secs_f32()).clamp(1.0, 120.0)
        } else {
            15.0
        };

        Ok(Self {
            metadata: MediaMetadata {
                path: path.display().to_string(),
                codec: "GIF".to_owned(),
                width: out_w,
                height: out_h,
                fps,
                duration_sec: total_dur.as_secs_f32(),
                is_animated: true,
            },
            kind: MediaKind::VideoStream,
            paused_at: None,
            speed_local: 1.0,
            clip: LoadedMediaClip::AnimatedFrames {
                frames,
                thumbnail: thumb,
                cursor_idx,
                one_shot: cue.one_shot,
                last_advance: Instant::now(),
                delivered_initial: false,
            },
        })
    }

    fn open_hap_mov(
        path: &Path,
        mut track: HapMovTrack,
        cue: PlaybackCue,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let mut file = File::open(path)
            .map_err(|e| format!("failed to reopen HAP .mov {}: {e}", path.display()))?;
        let metadata = MediaMetadata {
            path: path.display().to_string(),
            codec: track.codec,
            width: track.width,
            height: track.height,
            fps: track.fps,
            duration_sec: track.duration_sec,
            is_animated: track.samples.len() > 1,
        };
        let mut idx = if let Some(mut window) = ClipWindow::new(cue, f64::from(metadata.duration_sec)) {
            track.samples.retain_mut(|sample| {
                let Some(span) = window.intersect(f64::from(sample.duration_sec)) else { return false };
                sample.duration_sec = span as f32;
                true
            });
            if track.samples.is_empty() {
                return Err("no Hap sample inside the segment".into());
            }
            0
        } else {
            timed_frame_index(cue.start_norm, track.samples.iter().map(|s| f64::from(s.duration_sec)))?
        };
        check_cancel(cancel)?;
        let mut raw = Vec::new();
        let stream = VideoStream::start(cue.poster, cancel, None, None, move || {
            if idx == track.samples.len() {
                if cue.one_shot || track.samples.len() == 1 {
                    return Ok(None);
                }
                idx = 0;
            }
            let sample = track.samples[idx];
            raw.resize(sample.size as usize, 0);
            file.seek(SeekFrom::Start(sample.offset))
                .and_then(|_| file.read_exact(&mut raw))
                .map_err(|e| format!("failed to read Hap sample {idx}: {e}"))?;
            let frame = Arc::new(decode_hap_frame(&raw, track.width, track.height)?);
            idx += 1;
            Ok(Some((
                (track.width, track.height, frame),
                sample.duration_sec,
            )))
        })?;
        Ok(Self {
            metadata,
            kind: MediaKind::HapMov,
            paused_at: None,
            speed_local: 1.0,
            clip: LoadedMediaClip::HapVideo(stream),
        })
    }

    fn open_ffmpeg_stream(
        path: &Path,
        cue: PlaybackCue,
        cancel: &AtomicBool,
        reuse: &mut Option<PlaybackProbe>,
    ) -> Result<Self, String> {
        check_cancel(cancel)?;
        let mut probe = match reuse.take() {
            Some(saved) if Path::new(&saved.meta.path) == path => saved,
            _ => probe_local(path, cancel)?,
        };
        let mut metadata = probe.meta.clone();
        let (w, h) = fit_decode(metadata.width, metadata.height, cue.decode_size);
        let (width, height) = ((w & !1).max(2), (h & !1).max(2));
        metadata.width = width;
        metadata.height = height;
        if (cue.start_norm > 0.0 || cue.end_norm.is_some()) && metadata.duration_sec <= 0.0 {
            return Err("cannot seek: video duration is unknown".into());
        }
        metadata.fps = metadata.fps.clamp(1., 120.);
        let requested = std::env::var("VOIDCAST_HWACCEL")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let hwaccel = match requested.as_str() {
            "" | "none" => None,
            "auto" | "cuda" | "d3d11va" | "dxva2" | "vaapi" | "videotoolbox" => {
                Some(requested.as_str())
            }
            _ => return Err(format!("unsupported VOIDCAST_HWACCEL value '{requested}'")),
        }
        .filter(|_| {
            !cue.poster
                && matches!(
                    metadata.codec.as_str(),
                    "h264" | "hevc" | "av1" | "vp9" | "mpeg2video"
                )
        });
        let stream = match Self::launch_decoder(path, cue, cancel, &metadata, hwaccel, &probe, false) {
            Ok(stream) => stream,
            Err(hardware_error) if hwaccel.is_some() => {
                check_cancel(cancel)?;
                let mut fallback = Self::launch_decoder(path, cue, cancel, &metadata, None, &probe, false)
                    .map_err(|cpu_error| {
                        if cpu_error == "cancelled" {
                            cpu_error
                        } else {
                            format!("Hardware: {hardware_error}. Software: {cpu_error}")
                        }
                    })?;
                fallback.fallback = Some(hardware_error);
                fallback
            }
            Err(e) => return Err(e),
        };
        probe.thumbnail_at_zero = (cue.start_norm == 0. && !cue.poster)
            .then(|| (width, height, stream.thumbnail.clone()));
        *reuse = Some(probe);
        Ok(Self {
            metadata,
            kind: MediaKind::VideoStream,
            paused_at: None,
            speed_local: 1.0,
            clip: LoadedMediaClip::StreamVideo(stream),
        })
    }

    fn launch_decoder(
        path: &Path,
        mut cue: PlaybackCue,
        cancel: &AtomicBool,
        metadata: &MediaMetadata,
        hwaccel: Option<&str>,
        probe: &PlaybackProbe,
        hover: bool,
    ) -> Result<VideoStream, String> {
        check_cancel(cancel)?;
        // At 100% the last displayed frame may precede the end timestamp
        // by a variable duration. Decode the tail to EOF rather than wrapping
        // to frame zero. For a live loop, prepend that frame to a fresh loop.
        let poster = cue.poster;
        let mut initial = None;
        if cue.start_norm == 1.0 && !poster && !cue.one_shot {
            let mut tail = Self::launch_decoder(
                path,
                PlaybackCue {
                    one_shot: true,
                    ..cue
                },
                cancel,
                metadata,
                hwaccel,
                probe,
                hover,
            )?;
            initial = Some(tail.poll().ok_or("cannot read final video frame")?);
            cue.start_norm = 0.0;
        }
        let tail_only = cue.start_norm == 1.0;
        let (width, height) = (metadata.width, metadata.height);
        let period = 1. / metadata.fps;
        let (width, height) = if poster && cue.decode_size.is_none() {
            fit_even_within_max(width, height, THUMB_WIDTH, THUMB_HEIGHT)
        } else {
            (width, height)
        };
        let mut cmd = new_background_command("ffmpeg");
        let thumbnail = poster && cue.decode_size.is_none();
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-threads",
            if thumbnail || hover { "1" } else { "3" },
            "-filter_threads",
            if thumbnail || hover { "1" } else { "2" },
        ]);
        if let Some(mode) = hwaccel {
            cmd.args(["-hwaccel", mode]);
        }
        let duration = f64::from(metadata.duration_sec);
        let fps = f64::from(metadata.fps);
        let frames = duration * fps;
        let start_frame = if hover {
            // The hover rate is not the source rate. Never round a trimmed
            // start backwards to a 12 Hz preview boundary.
            frames * f64::from(cue.start_norm)
        } else {
            (frames * f64::from(cue.start_norm) + 1e-5)
                .floor().min((frames.round() - 1.).max(0.))
        };
        let mut window = ClipWindow::new(cue, duration);
        let limit = window.as_mut().map(|w| {
            w.cursor = start_frame / fps;
            ((w.end * fps - 1e-5).ceil() - start_frame).max(1.) as usize
        });
        let limit = if hover {
            let budget = (fps * 5.).ceil() as usize;
            Some(limit.unwrap_or(budget).min(budget))
        } else {
            limit
        };
        let frame_bytes = (width as usize) * (height as usize) * 4;
        let mut cache = limit.filter(|_| !cue.one_shot).and_then(|n| LoopCache::reserve(n, frame_bytes));
        let restart = limit.is_some() && !cue.one_shot && cache.is_none();
        let full_loop = !poster && !cue.one_shot && limit.is_none();
        if full_loop {
            cmd.args(["-stream_loop", "-1"]);
        }
        if cue.start_norm > 0.0 {
            let seek = if tail_only {
                (duration - (2.0 / fps).max(1.0)).max(0.)
            } else {
                // Quantize down to the containing presentation interval and
                // avoid a rounding error at exact frame boundaries.
                start_frame / fps
            };
            if seek > 0.0 {
                let micros = (seek * 1_000_000.).floor() as u64;
                cmd.args(["-ss", &format!("{micros}us")]);
            }
        }
        local_input(&mut cmd, &local_file(path)?);
        // Area averaging keeps thin lines stable in small browser posters.
        // Use a sharper scaler only for demanded HD frames, not cold jobs.
        let scaler = if thumbnail {
            "area"
        } else if cue.decode_size.is_some_and(|(edge, _)| edge > MAX_DECODE_WIDTH) {
            "bicubic"
        } else {
            "bilinear"
        };
        // Decimate before scaling. Ordinary playback keeps its exact existing
        // filter, rate selection and loop logic.
        let filter = if hover {
            format!("fps={fps}:round=up:eof_action=pass,scale={width}:{height}:flags={scaler}")
        } else {
            format!("scale={width}:{height}:flags={scaler}")
        };
        cmd.args([
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-dn",
            "-f",
            "rawvideo",
            "-threads:v",
            "1",
            "-pix_fmt",
            "bgra",
            "-vf",
            &filter,
        ]);
        // The player already clocks CFR frames. Do not manufacture a held
        // last frame from container padding (e.g. a longer audio stream)
        // when FFmpeg wraps. VFR and trimmed windows keep timed resampling.
        if tail_only || (full_loop && probe.constant_rate) {
            cmd.args(["-fps_mode", "passthrough"]);
        } else if poster {
            cmd.args(["-frames:v", "1"]);
        } else {
            cmd.args(["-r", &metadata.fps.to_string()]);
            if let Some(count) = limit {
                cmd.args(["-frames:v", &count.to_string()]);
            }
        }
        cmd.arg("pipe:1");
        let mut proc = spawn_tool(&mut cmd)?;
        let mut stdout = proc.0.stdout.take().unwrap();
        let mut decoded = 0;
        // Never use a frame-zero poster for a seek, including a 100% cue
        // whose second pass was internally reset to zero.
        let thumbnail = probe.thumbnail_at_zero.as_ref()
            .filter(|(w, h, _)| !poster && initial.is_none() && cue.start_norm == 0.
                && (*w, *h) == (width, height))
            .map(|(_, _, pixels)| pixels.clone());
        let mut deferred = None;
        let mut stream = VideoStream::start_with_retired(
            poster || tail_only,
            cancel,
            Some(proc),
            thumbnail,
            move |retired| {
                // Never retain a poster, a one-shot, or a segment-cache frame.
                let retired = retired.filter(|_| full_loop);
                if limit.is_some_and(|count| decoded >= count) {
                    return Ok(cache.as_mut().and_then(LoopCache::next));
                }
                if let Some(frame) = initial.take() {
                    return Ok(Some((frame, period)));
                }
                let mut buf = take_pipe_pixels(&mut deferred, retired, frame_bytes);
                let mut have_frame = false;
                loop {
                    let n = stdout
                        .read(&mut buf)
                        .map_err(|e| format!("cannot read FFmpeg frame: {e}"))?;
                    if n == 0 {
                        if tail_only && have_frame {
                            break;
                        }
                        if let Some(count) = limit {
                            // Container durations may be rounded by one presentation frame.
                            if decoded != 0 && decoded + 1 == count {
                                decoded = count;
                                return Ok(cache.as_mut().and_then(LoopCache::next));
                            }
                        }
                        if (cue.one_shot || restart) && !poster {
                            return Ok(None);
                        }
                        return Err("ffmpeg stopped decoding frames".into());
                    }
                    stdout
                        .read_exact(&mut buf[n..])
                        .map_err(|e| format!("ffmpeg stopped decoding frames ({e})"))?;
                    if !tail_only {
                        break;
                    }
                    if let Some(count) = limit {
                        // Container durations may be rounded by one presentation frame.
                        if decoded != 0 && decoded + 1 == count {
                            decoded = count;
                            return Ok(cache.as_mut().and_then(LoopCache::next));
                        }
                    }
                    if (cue.one_shot || restart) && !poster {
                        return Ok(None);
                    }
                    return Err("ffmpeg stopped decoding frames".into());
                }
                stdout
                    .read_exact(&mut buf[n..])
                    .map_err(|e| format!("ffmpeg stopped decoding frames ({e})"))?;
                if !tail_only {
                    break;
                }
                have_frame = true;
            }
            let span = window.as_mut().and_then(|w| w.intersect(1. / fps))
                .map_or(period, |span| span as f32);
            let decoded_frame = ((width, height, Arc::new(buf)), span);
            if let Some(cache) = &mut cache {
                cache.frames.push(decoded_frame.clone());
            }
            decoded += 1;
            Ok(Some(decoded_frame))
        })?;
        stream.restart_on_wrap = restart;
        Ok(stream)
    }

    /// A requested hardware path failed on startup, but a software retry succeeded.
    pub fn hardware_fallback(&self) -> Option<&str> {
        self.stream()?.fallback.as_deref()
    }

    fn stream(&self) -> Option<&VideoStream> {
        match &self.clip {
            LoadedMediaClip::HapVideo(s) | LoadedMediaClip::StreamVideo(s) => Some(s),
            _ => None,
        }
    }

    /// An error after a successful startup leaves the last complete frame available.
    pub fn playback_error(&self) -> Option<String> {
        let shared = &self.stream()?.shared;
        if shared
            .reading
            .lock()
            .ok()?
            .is_some_and(|start| start.elapsed() >= TOOL_TIMEOUT)
        {
            return Some("video frame read timed out".to_string());
        }
        shared.error.lock().ok()?.clone()
    }

    /// Returns probed media metadata.
    pub fn metadata(&self) -> &MediaMetadata {
        &self.metadata
    }

    /// Returns media kind (`Image`, `HapMov`, or `VideoStream`).
    pub fn kind(&self) -> MediaKind {
        self.kind
    }

    /// Returns the underlying [`LoadedMediaClip`].
    pub fn clip(&self) -> &LoadedMediaClip {
        &self.clip
    }

    /// Returns a `256x144` BGRA8 thumbnail if available (instant for images, HAP, GIF, and probed streams).
    pub fn thumbnail(&self) -> Option<(u32, u32, Arc<Vec<u8>>)> {
        match &self.clip {
            LoadedMediaClip::StaticImage { thumbnail, .. } => {
                Some((THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(thumbnail)))
            }
            LoadedMediaClip::AnimatedFrames { thumbnail, .. } => {
                Some((THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(thumbnail)))
            }
            LoadedMediaClip::HapVideo(s) | LoadedMediaClip::StreamVideo(s) => {
                Some((THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(&s.thumbnail)))
            }
        }
    }

    pub fn pause(&mut self) {
        self.paused_at.get_or_insert_with(Instant::now);
        if let Some(s) = self.stream() {
            s.shared.paused.store(true, Ordering::Release);
        }
    }

    pub fn resume(&mut self) {
        let Some(paused_at) = self.paused_at.take() else {
            return;
        };
        if let Some(s) = self.stream() {
            s.shared.paused.store(false, Ordering::Release);
            if let Some(w) = &s.worker {
                w.thread().unpark();
            }
        }
        if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = &mut self.clip {
            *last_advance += paused_at.elapsed();
        }
    }

    /// Returns whether playback is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Sets playback speed multiplier (clamped to `0.1..=8.0`).
    pub fn set_speed(&mut self, speed: f32) {
        let speed = if speed.is_finite() {
            speed.clamp(0.1, 8.0)
        } else {
            1.
        };
        if speed == self.speed_local {
            return;
        }
        // Do not retroactively apply the new rate to time already played.
        if let LoadedMediaClip::AnimatedFrames {
            last_advance,
            delivered_initial: true,
            ..
        } = &mut self.clip
        {
            let at = self.paused_at.unwrap_or_else(Instant::now);
            let elapsed = at.saturating_duration_since(*last_advance);
            let scaled = elapsed.mul_f64(f64::from(self.speed_local) / f64::from(speed));
            *last_advance = at.checked_sub(scaled).unwrap_or(at);
        }
        self.speed_local = speed;
        if let Some(s) = self.stream() {
            s.shared
                .speed
                .store(self.speed_local.to_bits(), Ordering::Relaxed);
        }
    }

    /// Returns current playback speed multiplier.
    pub fn speed(&self) -> f32 {
        self.speed_local
    }

    /// Copy a handle to the cued frame without starting its presentation clock.
    /// Call poll_latest_frame once the consumer has accepted this frame.
    pub fn initial_frame(&self) -> Option<(u32, u32, Arc<Vec<u8>>)> {
        match &self.clip {
            LoadedMediaClip::StaticImage { width, height, bgra, .. } =>
                Some((*width, *height, Arc::clone(bgra))),
            LoadedMediaClip::HapVideo(s) | LoadedMediaClip::StreamVideo(s) => {
                if s.last_seen != 0 {
                    return None;
                }
                let latest = s.shared.latest.lock().ok()?;
                let frame = latest.as_ref()?;
                Some((frame.width, frame.height, Arc::clone(&frame.bgra)))
            }
            LoadedMediaClip::AnimatedFrames { frames, cursor_idx, delivered_initial: false, .. } => {
                let (w, h, pixels, _) = frames.get(*cursor_idx)?;
                Some((*w, *h, Arc::clone(pixels)))
            }
            LoadedMediaClip::AnimatedFrames { .. } => None,
        }
    }

    /// Polls the latest BGRA8 frame if a new frame is ready (or returns initial frame on first poll).
    pub fn poll_latest_frame(&mut self) -> Option<(u32, u32, Arc<Vec<u8>>)> {
        let speed = self.speed_local.clamp(0.1, 8.0);
        let paused_at = self.paused_at;

        match &mut self.clip {
            LoadedMediaClip::StaticImage {
                width,
                height,
                bgra,
                ..
            } => Some((*width, *height, Arc::clone(bgra))),
            LoadedMediaClip::HapVideo(s) | LoadedMediaClip::StreamVideo(s) => s.poll(),
            LoadedMediaClip::AnimatedFrames {
                frames,
                cursor_idx,
                one_shot,
                last_advance,
                delivered_initial,
                ..
            } => {
                if frames.is_empty() {
                    return None;
                }
                if !*delivered_initial {
                    *delivered_initial = true;
                    *last_advance = paused_at.unwrap_or_else(Instant::now);
                    let (w, h, ref buf, _) = frames[*cursor_idx];
                    return Some((w, h, Arc::clone(buf)));
                }
                if paused_at.is_some()
                    || frames.len() <= 1
                    || !advance_gif(
                        frames,
                        cursor_idx,
                        last_advance,
                        speed,
                        Instant::now(),
                        *one_shot,
                    )
                {
                    return None;
                }
                let (w, h, ref buf, _) = frames[*cursor_idx];
                Some((w, h, Arc::clone(buf)))
            }
        }
    }
}

/// Preserve the fractional frame left over after a late poll. Scan at most
/// two passes through the GIF even after a long render stall or system sleep.
fn advance_gif(
    frames: &[TimedFrame],
    cursor: &mut usize,
    started: &mut Instant,
    speed: f32,
    now: Instant,
    one_shot: bool,
) -> bool {
    let mut elapsed = now.saturating_duration_since(*started);
    let initial = *cursor;
    let mut cycle = Duration::ZERO;
    loop {
        // Decoded delays are >= 16 ms; at 8x a frame still lasts >= 2 ms.
        let step = frames[*cursor].3.div_f64(f64::from(speed));
        if elapsed < step || (one_shot && *cursor + 1 == frames.len()) {
            break;
        }
        elapsed -= step;
        *cursor = (*cursor + 1) % frames.len();
        cycle += step;
        if *cursor == initial {
            elapsed = Duration::from_nanos((elapsed.as_nanos() % cycle.as_nanos()) as u64);
        }
    }
    if !cycle.is_zero() {
        *started = now - elapsed;
    }
    *cursor != initial
}

const TOOL_TIMEOUT: Duration = Duration::from_secs(15);
const ERR_LIMIT: usize = 8192;

/// Store app aliases may be audio-only builds. Prefer a normal directory
/// containing both tools, then a standalone tool, then WindowsApps aliases.
/// Preserve PATH order within each tier. Discovery never launches a candidate.
#[cfg(windows)]
fn windows_path_tool(exe: &str, paths: &std::ffi::OsStr) -> Option<PathBuf> {
    let companion = if exe.eq_ignore_ascii_case("ffmpeg.exe") {
        "ffprobe.exe"
    } else {
        "ffmpeg.exe"
    };
    let mut single = None;
    let mut alias_pair = None;
    let mut alias_single = None;
    for dir in std::env::split_paths(paths).filter(|dir| dir.is_absolute()) {
        let tool = dir.join(exe);
        if !tool.is_file() {
            continue;
        }
        let alias = dir
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("WindowsApps"));
        let slot = match (alias, dir.join(companion).is_file()) {
            (false, true) => return Some(tool),
            (false, false) => &mut single,
            (true, true) => &mut alias_pair,
            (true, false) => &mut alias_single,
        };
        slot.get_or_insert(tool);
    }
    single.or(alias_pair).or(alias_single)
}

/// The client installs the two media programs together. Ignore a partial
/// Runtime directory rather than mixing its encoder with a different probe.
/// Standalone builds keep supporting the legacy layout beside the Studio.
fn bundled_media_tool(app: &Path, exe: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let plain = |path: &Path, dir: bool| {
            path.symlink_metadata().is_ok_and(|meta| {
                meta.file_attributes() & 0x400 == 0
                    && if dir { meta.is_dir() } else { meta.is_file() }
            })
        };
        let runtime = app.with_file_name("Runtime");
        if plain(&runtime, true)
            && plain(&runtime.join("ffmpeg.exe"), false)
            && plain(&runtime.join("ffprobe.exe"), false)
        {
            return Some(runtime.join(exe));
        }
    }
    let sibling = app.with_file_name(exe);
    sibling.is_file().then_some(sibling)
}

/// Explicit overrides take priority. Never look beside a media file or in a project folder.
fn media_tool(name: &str) -> PathBuf {
    let override_var = format!("VOIDCAST_{}", name.to_uppercase());
    if let Some(path) = std::env::var_os(override_var).filter(|p| !p.is_empty()) {
        return path.into();
    }
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    if let Some(dir) = std::env::var_os("VOIDCAST_FFMPEG_DIR").filter(|p| !p.is_empty()) {
        return PathBuf::from(dir).join(exe);
    }
    if name == "ffprobe"
        && let Some(ffmpeg) = std::env::var_os("VOIDCAST_FFMPEG").filter(|p| !p.is_empty())
    {
        let probe = PathBuf::from(ffmpeg).with_file_name(&exe);
        if probe.is_absolute() && probe.is_file() {
            return probe;
        }
    }
    if let Ok(app) = std::env::current_exe()
        && let Some(tool) = bundled_media_tool(&app, &exe)
    {
        return tool;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        #[cfg(windows)]
        let candidate = windows_path_tool(&exe, &paths);
        #[cfg(not(windows))]
        let candidate = std::env::split_paths(&paths)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&exe))
            .find(|p| p.is_file());
        if let Some(path) = candidate {
            return path;
        }
    }
    // Give callers an actionable error even if PATH does not exist. Avoid implicit
    // executable lookup in the current directory (which may be an imported project).
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(exe)
}

/// Studio capture and offline audio analysis use the file decoder's tool path.
#[cfg(any(windows, target_os = "macos"))]
pub fn ffmpeg_command() -> Command {
    new_background_command("ffmpeg")
}

fn new_background_command(program: &str) -> Command {
    background_command(&media_tool(program))
}

fn background_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn local_file(path: &Path) -> Result<PathBuf, String> {
    if !path.is_file() {
        return Err(format!("expected a local media file: {}", path.display()));
    }
    std::path::absolute(path).map_err(|e| format!("invalid media path: {e}"))
}

// Local, self-contained formats only. Avoid following manifests, URLs and
// embedded playlists via FFmpeg's generic format autodetection.
fn local_input(cmd: &mut Command, path: &Path) {
    cmd.args(["-protocol_whitelist", "file", "-format_whitelist",
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,mpegvideo,m4v,h264,hevc,ogg,gif,png_pipe,jpeg_pipe,webp_pipe,tiff_pipe,bmp_pipe,apng,exr_pipe,webp_anim",
        "-i"]).arg(path);
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // wait even if kill fails or the child has already exited.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_tool(cmd: &mut Command) -> Result<Running, String> {
    cmd.spawn().map(Running).map_err(|e| {
        format!(
            "cannot start {}: {e}. Set VOIDCAST_FFMPEG_DIR to the directory containing ffmpeg and ffprobe",
            Path::new(cmd.get_program()).display()
        )
    })
}

fn drain_tail(mut pipe: impl Read, limit: usize) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut block = [0u8; 4096];
    loop {
        match pipe.read(&mut block) {
            Ok(0) => break,
            Ok(n) => {
                tail.extend_from_slice(&block[..n]);
                tail.drain(..tail.len().saturating_sub(limit));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    tail
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    Ok(())
}

fn capture_tool(cmd: &mut Command, cancel: &AtomicBool) -> Result<String, String> {
    check_cancel(cancel)?;
    let mut proc = spawn_tool(cmd)?;
    let stdout = proc.0.stdout.take().unwrap();
    let stderr = proc.0.stderr.take().unwrap();
    let out = thread::spawn(move || drain_tail(stdout, 256 * 1024));
    let err = thread::spawn(move || drain_tail(stderr, ERR_LIMIT));
    let start = Instant::now();
    loop {
        check_cancel(cancel)?;
        if let Some(status) = proc.0.try_wait().map_err(|e| e.to_string())? {
            let stderr = err.join().map_err(|_| "error reader stopped")?;
            let stdout = out.join().map_err(|_| "output reader stopped")?;
            if !status.success() {
                return Err(format!(
                    "{} ({status}): {}",
                    Path::new(cmd.get_program()).display(),
                    String::from_utf8_lossy(&stderr).trim()
                ));
            }
            return Ok(String::from_utf8_lossy(&stdout).into_owned());
        }
        if start.elapsed() >= TOOL_TIMEOUT {
            return Err(format!(
                "{} timed out",
                Path::new(cmd.get_program()).display()
            ));
        }
        // Probe completion used to round up to an extra 12ms on every cold
        // launch. Poll briefly during startup, back off for slow media.
        let interval = if start.elapsed() < Duration::from_millis(300) { 4 } else { 12 };
        thread::sleep(Duration::from_millis(interval));
    }
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= 16384
        && height <= 16384
        && u64::from(width) * u64::from(height) <= 4096 * 8192
}

fn positive_rate(rate: &str) -> Option<f32> {
    let (n, d) = rate.split_once('/').unwrap_or((rate, "1"));
    let fps = n.parse::<f32>().ok()? / d.parse::<f32>().ok()?;
    (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps)
}

/// A successful playback probe, before output scaling. The owning scheduler
/// must revalidate the source identity before supplying it on another launch.
/// Never used implicitly by imports, preflight, poster refresh or inspection.
#[derive(Clone)]
pub struct PlaybackProbe {
    meta: MediaMetadata,
    fourcc: String,
    constant_rate: bool,
    // Decoded frame dimensions, not the dimensions of the 256px poster.
    thumbnail_at_zero: Option<(u32, u32, Arc<Vec<u8>>)>,
}

impl PlaybackProbe {
    /// A previously delivered poster need not be uploaded or written again.
    pub fn shares_thumbnail(&self, pixels: &Arc<Vec<u8>>) -> bool {
        self.thumbnail_at_zero.as_ref().is_some_and(|(_, _, old)| Arc::ptr_eq(old, pixels))
    }

    pub fn retained_pixel_bytes(&self) -> usize {
        self.thumbnail_at_zero.as_ref().map_or(0, |(_, _, p)| p.capacity())
    }
}

fn parse_probe(path: &Path, data: &str) -> Result<PlaybackProbe, String> {
    let mut codec = String::new();
    let mut fourcc = String::new();
    let (mut width, mut height) = (0u32, 0u32);
    let (mut avg_rate, mut base_rate) = (None, None);
    let mut duration_sec = 0.0;
    let mut rotation = 0;
    for line in data.lines() {
        let Some((k, val)) = line.trim().split_once('=') else {
            continue;
        };
        match k {
            "codec_name" => codec = val.to_owned(),
            "codec_tag_string" => fourcc = val.to_owned(),
            "width" => width = val.parse().unwrap_or(0),
            "height" => height = val.parse().unwrap_or(0),
            "avg_frame_rate" => avg_rate = positive_rate(val),
            "r_frame_rate" => base_rate = positive_rate(val),
            "duration" if duration_sec == 0.0 => {
                if let Ok(d) = val.parse::<f32>()
                    && d.is_finite()
                    && d > 0.0
                {
                    duration_sec = d;
                }
            }
            "rotation" => rotation = val.parse::<i32>().unwrap_or(0),
            _ => {}
        }
    }
    if !valid_dimensions(width, height) || codec.is_empty() || codec == "unknown" {
        return Err(format!(
            "ffprobe: missing video stream or unsupported dimensions ({width}x{height}) in {}. Check VOIDCAST_FFMPEG_DIR for video support",
            path.display()
        ));
    }
    if rotation.rem_euclid(180) == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    Ok(PlaybackProbe {
        thumbnail_at_zero: None,
        meta: MediaMetadata {
            path: path.display().to_string(),
            codec,
            width,
            height,
            fps: avg_rate.or(base_rate).unwrap_or(30.0),
            duration_sec,
            is_animated: true,
        },
        fourcc,
        // Only bypass FFmpeg's timeline resampling when the nominal and
        // average cadences agree and the player can preserve that cadence.
        constant_rate: avg_rate.zip(base_rate).is_some_and(|(avg, nominal)| {
            (1.0..=120.0).contains(&avg) && (avg - nominal).abs() < 0.0001
        }),
    })
}

fn probe_local(path: &Path, cancel: &AtomicBool) -> Result<PlaybackProbe, String> {
    let mut cmd = new_background_command("ffprobe");
    cmd.args(["-v", "error", "-select_streams", "V:0",
        "-show_entries", "stream=codec_name,codec_tag_string,width,height,r_frame_rate,avg_frame_rate,duration:stream_side_data=rotation:format=duration",
        "-of", "default=noprint_wrappers=1"]);
    local_input(&mut cmd, &local_file(path)?);
    parse_probe(path, &capture_tool(&mut cmd, cancel)?)
}

/// Returns dimensions after display rotation and source cadence, before preview scaling.
pub fn probe_media_metadata(path: impl AsRef<Path>) -> Result<MediaMetadata, String> {
    probe_media_metadata_with_cancel(path, &AtomicBool::new(false))
}

/// Like [`probe_media_metadata`], but an import queue can stop an in-flight probe.
pub fn probe_media_metadata_with_cancel(
    path: impl AsRef<Path>,
    cancel: &AtomicBool,
) -> Result<MediaMetadata, String> {
    check_cancel(cancel)?;
    Ok(probe_local(path.as_ref(), cancel)?.meta)
}

// For demanded media, 1920x1080 is a pixel budget, not a landscape canvas.
// The same allocation can preserve 1080x1920 portraits or 1440x1440 titles.
// Legacy opens and browser thumbnails retain their fixed bounding boxes.
fn fit_decode(w: u32, h: u32, bounds: Option<(u32, u32)>) -> (u32, u32) {
    let Some((edge, short)) = bounds else {
        return fit_within_max(w, h, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
    };
    if edge == THUMB_WIDTH {
        return fit_within_max(w, h, edge, short);
    }
    let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let area = f64::from(edge) * f64::from(short);
    let scale = (area / (w * h)).sqrt().min(f64::from(edge) / w.max(h)).min(1.);
    let fit = |axis: f64| ((axis * scale + 1e-8) as u32).clamp(1, edge);
    (fit(w), fit(h))
}

fn fit_within_max(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let w = w.max(1);
    let h = h.max(1);
    if w <= max_w && h <= max_h {
        return (w, h);
    }
    let scale = (max_w as f32 / w as f32).min(max_h as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as u32).clamp(1, max_w);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, max_h);
    (nw, nh)
}

fn fit_even_within_max(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (nw, nh) = fit_within_max(w, h, max_w, max_h);
    let ew = (nw & !1).max(2);
    let eh = (nh & !1).max(2);
    (ew, eh)
}

/// Filter in associated alpha so invisible RGB cannot fringe the edge
/// of a title. Restore the straight-alpha contract of the stage shader.
/// Symmetric in the three color channels: callers can also pass BGRA.
pub fn resize_straight_alpha(mut image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.dimensions() == (width, height) {
        return image;
    }
    let mut has_alpha = false;
    for px in image.pixels_mut() {
        let alpha = u16::from(px[3]);
        if alpha < 255 {
            has_alpha = true;
            for c in &mut px.0[..3] {
                *c = ((u16::from(*c) * alpha + 127) / 255) as u8;
            }
        }
    }
    let mut result = image::imageops::resize(&image, width, height, FilterType::CatmullRom);
    if has_alpha {
        for px in result.pixels_mut() {
            let alpha = u16::from(px[3]);
            if alpha == 0 {
                px.0[..3].fill(0);
            } else if alpha < 255 {
                for c in &mut px.0[..3] {
                    *c = ((u16::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }
    result
}

fn rgba_to_bgra(rgba: RgbaImage) -> Vec<u8> {
    let mut pixels = rgba.into_raw();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    pixels
}

fn bgra_thumbnail(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>, String> {
    // Resize channels in place order. No full-resolution red/blue swap or
    // intermediate RGBA allocation is needed just to display a poster.
    let frame = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, bgra)
        .ok_or("invalid decoded frame length")?;
    let (w, h) = fit_within_max(width, height, THUMB_WIDTH, THUMB_HEIGHT);
    let thumb = image::imageops::resize(&frame, w, h, FilterType::CatmullRom);
    if (w, h) == (THUMB_WIDTH, THUMB_HEIGHT) {
        return Ok(thumb.into_raw());
    }
    let mut out = RgbaImage::from_pixel(THUMB_WIDTH, THUMB_HEIGHT, image::Rgba([0, 0, 0, 255]));
    image::imageops::replace(
        &mut out,
        &thumb,
        ((THUMB_WIDTH - w) / 2).into(),
        ((THUMB_HEIGHT - h) / 2).into(),
    );
    Ok(out.into_raw())
}

fn render_thumbnail_256x144(img: &DynamicImage) -> Vec<u8> {
    let (ow, oh) = img.dimensions();
    let (fw, fh) = fit_within_max(ow, oh, THUMB_WIDTH, THUMB_HEIGHT);
    let fitted = if fw != ow || fh != oh {
        img.resize_exact(fw, fh, FilterType::CatmullRom)
    } else {
        img.clone()
    };
    let fitted_rgba = fitted.into_rgba8();

    let mut out = vec![0u8; (THUMB_WIDTH as usize) * (THUMB_HEIGHT as usize) * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }

    let ox = (THUMB_WIDTH - fw) / 2;
    let oy = (THUMB_HEIGHT - fh) / 2;
    for y in 0..fh {
        for x in 0..fw {
            let p = fitted_rgba.get_pixel(x, y).0;
            let dst = (((oy + y) as usize) * (THUMB_WIDTH as usize) + ((ox + x) as usize)) * 4;
            out[dst] = p[2];
            out[dst + 1] = p[1];
            out[dst + 2] = p[0];
            out[dst + 3] = p[3];
        }
    }
    out
}

// ============================================================================
// Pure-Rust HAP1 / HAP5 / HAPQ Decoder + Snappy + QuickTime `moov`/`mdat` Reader
// ============================================================================

/// Sample location and timing entry extracted from a QuickTime `.mov` `moov` table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovSampleEntry {
    pub offset: u64,
    pub size: u32,
    pub duration_sec: f32,
}

/// Parsed HAP video track metadata and sample table from a QuickTime `.mov` container.
#[derive(Clone, Debug, PartialEq)]
pub struct HapMovTrack {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_sec: f32,
    pub samples: Vec<MovSampleEntry>,
}

/// Decodes a single HAP frame chunk (HAP1 `BC1/DXT1`, HAP5 `BC3/DXT5`, or HAPQ `YCoCg-DXT5`,
/// uncompressed or Snappy-compressed, including complex/chunked HAP headers) into tightly-packed
/// `width * height * 4` BGRA8 pixels.
pub fn decode_hap_frame(chunk: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    if !valid_dimensions(width, height) || chunk.len() > 64 * 1024 * 1024 {
        return Err("HAP frame exceeds size limits or has invalid dimensions".to_owned());
    }
    let (section_type, payload, _) = parse_hap_section(chunk)?;
    decode_hap_section(section_type, payload, width, height)
}

fn parse_hap_section(data: &[u8]) -> Result<(u8, &[u8], usize), String> {
    if data.len() < 4 {
        return Err("HAP section header truncated (< 4 bytes)".to_owned());
    }
    let len24 = (data[0] as usize) | ((data[1] as usize) << 8) | ((data[2] as usize) << 16);
    let section_type = data[3];
    if len24 == 0 {
        if data.len() < 8 {
            return Err("HAP extended 8-byte section header truncated".to_owned());
        }
        let len32 = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
        let end = 8usize
            .checked_add(len32)
            .ok_or_else(|| "HAP section length overflow".to_owned())?;
        if data.len() < end {
            return Err(format!(
                "HAP section truncated: need {} bytes, got {}",
                end,
                data.len()
            ));
        }
        Ok((section_type, &data[8..end], end))
    } else {
        let end = 4usize
            .checked_add(len24)
            .ok_or_else(|| "HAP section length overflow".to_owned())?;
        if data.len() < end {
            return Err(format!(
                "HAP section truncated: need {} bytes, got {}",
                end,
                data.len()
            ));
        }
        Ok((section_type, &data[4..end], end))
    }
}

fn decode_hap_section(
    section_type: u8,
    payload: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let compressor = section_type & 0xF0;
    let format = section_type & 0x0F;

    match compressor {
        // Uncompressed raw DXT blocks
        0xA0 => decode_dxt_blocks(format, payload, width, height),
        // Snappy-compressed DXT blocks
        0xB0 => {
            let limit = width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16;
            let decompressed = snappy_bounded(payload, limit)?;
            decode_dxt_blocks(format, &decompressed, width, height)
        }
        // Complex / multi-chunk HAP v2 container (0xC0..0xCF)
        0xC0 => decode_complex_hap_section(format, payload, width, height),
        _ => Err(format!(
            "unsupported HAP section type: 0x{section_type:02X}"
        )),
    }
}

fn decode_complex_hap_section(
    format: u8,
    payload: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    // Parse sub-sections inside the decode-instructions / chunked container:
    // Decode instructions (0x01) hold compressors (0x02), lengths (0x03),
    // and optional relative offsets (0x04). Frame bytes follow this section.
    let mut cursor = 0usize;
    let mut compressors: Vec<u8> = Vec::new();
    let mut chunk_sizes: Vec<usize> = Vec::new();
    let mut offsets = Vec::new();
    let mut found_instr = false;

    while cursor < payload.len() {
        let (sub_ty, sub_payload, consumed) = parse_hap_section(&payload[cursor..])?;
        match sub_ty {
            0x01 => {
                // Decode Instructions Container
                found_instr = true;
                let mut ic = 0usize;
                while ic < sub_payload.len() {
                    let (ity, ipayload, iconsumed) = parse_hap_section(&sub_payload[ic..])?;
                    match ity {
                        0x02 => {
                            if !compressors.is_empty() || ipayload.len() > 4096 {
                                return Err("invalid Hap compressor table".into());
                            }
                            compressors.extend_from_slice(ipayload);
                        }
                        0x03 | 0x04 => {
                            let table = if ity == 3 {
                                &mut chunk_sizes
                            } else {
                                &mut offsets
                            };
                            if !table.is_empty()
                                || !ipayload.len().is_multiple_of(4)
                                || ipayload.len() > 4096 * 4
                            {
                                return Err("invalid Hap size/offset table".into());
                            }
                            for c in ipayload.as_chunks::<4>().0 {
                                table.push(u32::from_le_bytes(*c) as usize);
                            }
                        }
                        _ => {}
                    }
                    ic += iconsumed;
                }
                cursor += consumed;
                break;
            }
            // Some writers emit nested 0xAB/0xBB/0xAC/0xBC/0xAE/0xBE/0xAF/0xBF sub-sections directly
            _ if (sub_ty & 0xF0) == 0xA0 || (sub_ty & 0xF0) == 0xB0 => {
                return decode_hap_section(sub_ty, sub_payload, width, height);
            }
            _ => {
                cursor += consumed;
            }
        }
    }

    if !found_instr || compressors.is_empty() {
        return Err("unsupported complex HAP section without decode instructions".to_owned());
    }

    let chunk_data = &payload[cursor..];
    let limit = width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16;
    let mut combined = Vec::new();
    if !offsets.is_empty() && offsets.len() != compressors.len() {
        return Err("mismatched Hap offset table".into());
    }
    if chunk_sizes.len() == compressors.len() {
        let mut off = 0usize;
        for (i, (&comp, &sz)) in compressors.iter().zip(chunk_sizes.iter()).enumerate() {
            off = offsets.get(i).copied().unwrap_or(off);
            let end = off
                .checked_add(sz)
                .ok_or_else(|| "HAP chunk size overflow".to_owned())?;
            if end > chunk_data.len() {
                return Err("HAP chunked data truncated".to_owned());
            }
            let slice = &chunk_data[off..end];
            match comp {
                0x0A if slice.len() <= limit - combined.len() => combined.extend_from_slice(slice),
                0x0A => return Err("oversized raw Hap chunk".into()),
                0x0B => combined.extend_from_slice(&snappy_bounded(slice, limit - combined.len())?),
                _ => return Err(format!("unsupported HAP chunk compressor 0x{comp:02X}")),
            }
            off = end;
        }
    } else if compressors.len() == 1 && chunk_sizes.is_empty() && offsets.is_empty() {
        match compressors[0] {
            0x0A => combined.extend_from_slice(chunk_data),
            0x0B => combined.extend_from_slice(&snappy_decompress(chunk_data)?),
            c => return Err(format!("unsupported HAP chunk compressor 0x{c:02X}")),
        }
    } else {
        return Err("mismatched HAP chunk table count".to_owned());
    }

    decode_dxt_blocks(format, &combined, width, height)
}

fn decode_dxt_blocks(
    format_nibble: u8,
    blocks: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let bx_count = width.div_ceil(4) as usize;
    let by_count = height.div_ceil(4) as usize;
    let total_blocks = bx_count * by_count;

    match format_nibble {
        // 0x0B -> BC1 / DXT1 (HAP1 RGB)
        0x0B => {
            let needed = total_blocks * 8;
            if blocks.len() < needed {
                return Err(format!(
                    "HAP BC1/DXT1 buffer too small: need {needed} bytes, got {}",
                    blocks.len()
                ));
            }
            Ok(decode_bc1_to_bgra(
                blocks, width, height, bx_count, by_count,
            ))
        }
        // 0x0C (prompt BC3 alias), 0x0E (HAP5 RGBA DXT5), 0x0F (HAPQ YCoCg DXT5)
        0x0C | 0x0E | 0x0F => {
            let needed = total_blocks * 16;
            if blocks.len() < needed {
                return Err(format!(
                    "HAP BC3/DXT5 buffer too small: need {needed} bytes, got {}",
                    blocks.len()
                ));
            }
            let is_ycocg = format_nibble == 0x0F;
            Ok(decode_bc3_to_bgra(
                blocks, width, height, bx_count, by_count, is_ycocg,
            ))
        }
        _ => Err(format!(
            "unsupported HAP pixel format nibble: 0x{format_nibble:02X}"
        )),
    }
}

#[inline]
fn rgb565_to_rgb8(c: u16) -> [u8; 3] {
    let r5 = ((c >> 11) & 0x1F) as u8;
    let g6 = ((c >> 5) & 0x3F) as u8;
    let b5 = (c & 0x1F) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

fn decode_bc1_to_bgra(
    blocks: &[u8],
    width: u32,
    height: u32,
    bx_count: usize,
    by_count: usize,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];

    for by in 0..by_count {
        for bx in 0..bx_count {
            let b_idx = (by * bx_count + bx) * 8;
            let blk = &blocks[b_idx..b_idx + 8];
            let c0_raw = u16::from_le_bytes([blk[0], blk[1]]);
            let c1_raw = u16::from_le_bytes([blk[2], blk[3]]);
            let c0 = rgb565_to_rgb8(c0_raw);
            let c1 = rgb565_to_rgb8(c1_raw);

            let mut pal = [[0u8; 4]; 4];
            pal[0] = [c0[0], c0[1], c0[2], 255];
            pal[1] = [c1[0], c1[1], c1[2], 255];
            if c0_raw > c1_raw {
                pal[2] = [
                    ((2 * c0[0] as u16 + c1[0] as u16) / 3) as u8,
                    ((2 * c0[1] as u16 + c1[1] as u16) / 3) as u8,
                    ((2 * c0[2] as u16 + c1[2] as u16) / 3) as u8,
                    255,
                ];
                pal[3] = [
                    ((c0[0] as u16 + 2 * c1[0] as u16) / 3) as u8,
                    ((c0[1] as u16 + 2 * c1[1] as u16) / 3) as u8,
                    ((c0[2] as u16 + 2 * c1[2] as u16) / 3) as u8,
                    255,
                ];
            } else {
                pal[2] = [
                    ((c0[0] as u16 + c1[0] as u16) / 2) as u8,
                    ((c0[1] as u16 + c1[1] as u16) / 2) as u8,
                    ((c0[2] as u16 + c1[2] as u16) / 2) as u8,
                    255,
                ];
                pal[3] = [0, 0, 0, 0];
            }

            let indices = u32::from_le_bytes([blk[4], blk[5], blk[6], blk[7]]);
            for py in 0..4 {
                let y = by * 4 + py;
                if y >= h {
                    continue;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= w {
                        continue;
                    }
                    let code = ((indices >> (2 * (py * 4 + px))) & 0x3) as usize;
                    let rgba = pal[code];
                    let dst = (y * w + x) * 4;
                    out[dst] = rgba[2];
                    out[dst + 1] = rgba[1];
                    out[dst + 2] = rgba[0];
                    out[dst + 3] = rgba[3];
                }
            }
        }
    }
    out
}

fn decode_bc3_to_bgra(
    blocks: &[u8],
    width: u32,
    height: u32,
    bx_count: usize,
    by_count: usize,
    is_ycocg: bool,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];

    for by in 0..by_count {
        for bx in 0..bx_count {
            let b_idx = (by * bx_count + bx) * 16;
            let blk = &blocks[b_idx..b_idx + 16];

            // Alpha block (bytes 0..8)
            let a0 = blk[0];
            let a1 = blk[1];
            let mut alphas = [0u8; 8];
            alphas[0] = a0;
            alphas[1] = a1;
            if a0 > a1 {
                for i in 1..=6 {
                    alphas[i + 1] =
                        (((7 - i as u16) * (a0 as u16) + (i as u16) * (a1 as u16)) / 7) as u8;
                }
            } else {
                for i in 1..=4 {
                    alphas[i + 1] =
                        (((5 - i as u16) * (a0 as u16) + (i as u16) * (a1 as u16)) / 5) as u8;
                }
                alphas[6] = 0;
                alphas[7] = 255;
            }
            let a_bits = (blk[2] as u64)
                | ((blk[3] as u64) << 8)
                | ((blk[4] as u64) << 16)
                | ((blk[5] as u64) << 24)
                | ((blk[6] as u64) << 32)
                | ((blk[7] as u64) << 40);

            // Color block (bytes 8..16)
            let c0_raw = u16::from_le_bytes([blk[8], blk[9]]);
            let c1_raw = u16::from_le_bytes([blk[10], blk[11]]);
            let c0 = rgb565_to_rgb8(c0_raw);
            let c1 = rgb565_to_rgb8(c1_raw);

            let pal = [
                c0,
                c1,
                [
                    ((2 * c0[0] as u16 + c1[0] as u16) / 3) as u8,
                    ((2 * c0[1] as u16 + c1[1] as u16) / 3) as u8,
                    ((2 * c0[2] as u16 + c1[2] as u16) / 3) as u8,
                ],
                [
                    ((c0[0] as u16 + 2 * c1[0] as u16) / 3) as u8,
                    ((c0[1] as u16 + 2 * c1[1] as u16) / 3) as u8,
                    ((c0[2] as u16 + 2 * c1[2] as u16) / 3) as u8,
                ],
            ];
            let indices = u32::from_le_bytes([blk[12], blk[13], blk[14], blk[15]]);

            for py in 0..4 {
                let y = by * 4 + py;
                if y >= h {
                    continue;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= w {
                        continue;
                    }
                    let p_idx = py * 4 + px;
                    let c_code = ((indices >> (2 * p_idx)) & 0x3) as usize;
                    let a_code = ((a_bits >> (3 * p_idx)) & 0x7) as usize;
                    let rgb = pal[c_code];
                    let alpha = alphas[a_code];

                    let (r, g, b, a) = if is_ycocg {
                        let co = (rgb[0] as f32 / 255.0) - (128.0 / 255.0);
                        let cg = (rgb[1] as f32 / 255.0) - (128.0 / 255.0);
                        let scale = ((rgb[2] >> 3) as f32) + 1.0;
                        let co_s = co / scale;
                        let cg_s = cg / scale;
                        let luma = alpha as f32 / 255.0;
                        let rr = ((luma + co_s - cg_s).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        let gg = ((luma + cg_s).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        let bb = ((luma - co_s - cg_s).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        (rr, gg, bb, 255u8)
                    } else {
                        (rgb[0], rgb[1], rgb[2], alpha)
                    };

                    let dst = (y * w + x) * 4;
                    out[dst] = b;
                    out[dst + 1] = g;
                    out[dst + 2] = r;
                    out[dst + 3] = a;
                }
            }
        }
    }
    out
}

/// Pure-Rust Snappy decompressor used by HAP Snappy chunks (`0xBB`, `0xBC`, `0xBE`, `0xBF`).
pub fn snappy_decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    snappy_bounded(input, 64 * 1024 * 1024)
}

fn snappy_bounded(input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut pos = 0usize;
    let mut uncompressed_len = 0usize;
    let mut shift = 0u32;
    loop {
        if pos >= input.len() {
            return Err("snappy varint header truncated".to_owned());
        }
        let b = input[pos];
        pos += 1;
        uncompressed_len |= ((b & 0x7F) as usize) << shift;
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
        if shift >= 35 {
            return Err("snappy varint length overflow".to_owned());
        }
    }

    if uncompressed_len > limit {
        return Err("snappy uncompressed length exceeds frame capacity".to_owned());
    }

    let mut out = Vec::with_capacity(uncompressed_len);
    while pos < input.len() {
        let tag = input[pos];
        pos += 1;
        match tag & 0x03 {
            0 => {
                // Literal
                let len_code = (tag >> 2) as usize;
                let lit_len = if len_code < 60 {
                    len_code + 1
                } else {
                    let extra_bytes = len_code - 59;
                    if pos + extra_bytes > input.len() {
                        return Err("snappy literal length truncated".to_owned());
                    }
                    let mut v = 0usize;
                    for i in 0..extra_bytes {
                        v |= (input[pos + i] as usize) << (i * 8);
                    }
                    pos += extra_bytes;
                    v.checked_add(1).ok_or("snappy literal length overflow")?
                };
                if lit_len > input.len() - pos || lit_len > uncompressed_len - out.len() {
                    return Err("snappy literal payload truncated".to_owned());
                }
                out.extend_from_slice(&input[pos..pos + lit_len]);
                pos += lit_len;
            }
            1 => {
                // Copy with 1-byte offset
                if pos >= input.len() {
                    return Err("snappy 1-byte copy offset truncated".to_owned());
                }
                let copy_len = (((tag >> 2) & 0x07) + 4) as usize;
                let offset = (((tag >> 5) as usize) << 8) | (input[pos] as usize);
                pos += 1;
                snappy_copy_back(&mut out, offset, copy_len, uncompressed_len)?;
            }
            2 => {
                // Copy with 2-byte LE offset
                if pos + 2 > input.len() {
                    return Err("snappy 2-byte copy offset truncated".to_owned());
                }
                let copy_len = ((tag >> 2) + 1) as usize;
                let offset = u16::from_le_bytes([input[pos], input[pos + 1]]) as usize;
                pos += 2;
                snappy_copy_back(&mut out, offset, copy_len, uncompressed_len)?;
            }
            _ => {
                // Copy with 4-byte LE offset
                if pos + 4 > input.len() {
                    return Err("snappy 4-byte copy offset truncated".to_owned());
                }
                let copy_len = ((tag >> 2) + 1) as usize;
                let offset = u32::from_le_bytes([
                    input[pos],
                    input[pos + 1],
                    input[pos + 2],
                    input[pos + 3],
                ]) as usize;
                pos += 4;
                snappy_copy_back(&mut out, offset, copy_len, uncompressed_len)?;
            }
        }
    }

    if out.len() != uncompressed_len {
        return Err(format!(
            "snappy length mismatch: expected {}, got {}",
            uncompressed_len,
            out.len()
        ));
    }
    Ok(out)
}

fn snappy_copy_back(
    out: &mut Vec<u8>,
    offset: usize,
    copy_len: usize,
    limit: usize,
) -> Result<(), String> {
    if offset == 0 || offset > out.len() || copy_len > limit - out.len() {
        return Err(format!(
            "snappy invalid back-reference offset {offset} at output len {}",
            out.len()
        ));
    }
    let start = out.len() - offset;
    let mut remaining = copy_len;
    while remaining > 0 {
        let n = remaining.min(out.len() - start);
        out.extend_from_within(start..start + n);
        remaining -= n;
    }
    Ok(())
}

/// Parses a QuickTime `.mov` file from disk for a HAP video track (`moov`/`mdat` sample table).
pub fn parse_mov_hap_file(path: impl AsRef<Path>) -> Result<HapMovTrack, String> {
    let mut file = File::open(path.as_ref())
        .map_err(|e| format!("failed to open {}: {e}", path.as_ref().display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("failed to stat {}: {e}", path.as_ref().display()))?
        .len();

    // Scan top-level atoms until `moov` is found so huge `mdat` chunks never get read into RAM.
    let mut offset = 0u64;
    while offset + 8 <= file_len {
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek error: {e}"))?;
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let ty = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (atom_size, hdr_size) = if size32 == 1 {
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext)
                .map_err(|e| format!("read ext atom size: {e}"))?;
            (u64::from_be_bytes(ext), 16u64)
        } else if size32 == 0 {
            (file_len - offset, 8u64)
        } else {
            (size32, 8u64)
        };
        if atom_size < hdr_size || atom_size > file_len - offset {
            break;
        }
        if &ty == b"moov" {
            if atom_size > 64 * 1024 * 1024 {
                return Err("moov atom exceeds 64 MiB limit".to_owned());
            }
            let payload_len = (atom_size - hdr_size) as usize;
            let mut moov = vec![0u8; payload_len];
            file.read_exact(&mut moov)
                .map_err(|e| format!("failed to read moov atom: {e}"))?;
            return parse_moov_hap_payload(&moov, file_len);
        }
        offset += atom_size;
    }

    Err("QuickTime moov atom not found".to_owned())
}

/// Parses an in-memory QuickTime `.mov` byte slice for a HAP video track (`moov` + sample table).
pub fn parse_mov_hap_track(data: &[u8]) -> Result<HapMovTrack, String> {
    for (ty, payload) in iter_atoms(data) {
        if &ty == b"moov" {
            return parse_moov_hap_payload(payload, data.len() as u64);
        }
    }
    Err("QuickTime moov atom not found".to_owned())
}

fn iter_atoms(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size32 =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let ty = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (atom_size, hdr_size) = if size32 == 1 {
            if pos + 16 > data.len() {
                break;
            }
            let s64 = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]) as usize;
            (s64, 16usize)
        } else if size32 == 0 {
            (data.len() - pos, 8usize)
        } else {
            (size32, 8usize)
        };
        if atom_size < hdr_size || atom_size > data.len() - pos || out.len() >= 16384 {
            break;
        }
        out.push((ty, &data[pos + hdr_size..pos + atom_size]));
        pos += atom_size;
    }
    out
}

fn parse_moov_hap_payload(moov: &[u8], file_len: u64) -> Result<HapMovTrack, String> {
    for (ty, trak) in iter_atoms(moov) {
        if &ty != b"trak" {
            continue;
        }
        if let Ok(track) = parse_trak_hap(trak) {
            if track
                .samples
                .iter()
                .any(|s| s.offset + u64::from(s.size) > file_len)
            {
                return Err("Hap sample outside movie file".to_owned());
            }
            return Ok(track);
        }
    }
    Err("no HAP video track found inside QuickTime moov".to_owned())
}

fn parse_trak_hap(trak: &[u8]) -> Result<HapMovTrack, String> {
    let mdia = iter_atoms(trak)
        .into_iter()
        .find(|(ty, _)| ty == b"mdia")
        .map(|(_, p)| p)
        .ok_or_else(|| "missing mdia".to_owned())?;

    let mut timescale = 600u32;
    let mut mdhd_duration = 0u64;
    let mut is_video = false;
    let mut minf_opt = None;

    for (ty, p) in iter_atoms(mdia) {
        match &ty {
            b"mdhd" if p.len() >= 24 => {
                let version = p[0];
                if version == 0 {
                    timescale = u32::from_be_bytes([p[12], p[13], p[14], p[15]]).max(1);
                    mdhd_duration = u32::from_be_bytes([p[16], p[17], p[18], p[19]]) as u64;
                } else if version == 1 && p.len() >= 32 {
                    timescale = u32::from_be_bytes([p[20], p[21], p[22], p[23]]).max(1);
                    mdhd_duration = u64::from_be_bytes([
                        p[24], p[25], p[26], p[27], p[28], p[29], p[30], p[31],
                    ]);
                }
            }
            b"hdlr" if p.len() >= 12 && &p[8..12] == b"vide" => {
                is_video = true;
            }
            b"minf" => minf_opt = Some(p),
            _ => {}
        }
    }

    if !is_video {
        return Err("track is not video".to_owned());
    }
    let minf = minf_opt.ok_or_else(|| "missing minf".to_owned())?;
    let stbl = iter_atoms(minf)
        .into_iter()
        .find(|(ty, _)| ty == b"stbl")
        .map(|(_, p)| p)
        .ok_or_else(|| "missing stbl".to_owned())?;

    let mut codec_fourcc: Option<[u8; 4]> = None;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut stts_runs: Vec<(u32, u32)> = Vec::new();
    let mut stsc_runs: Vec<(u32, u32)> = Vec::new();
    let mut sample_sizes: Vec<u32> = Vec::new();
    let mut chunk_offsets: Vec<u64> = Vec::new();

    const MAX_SAMPLES: usize = 2_000_000;
    for (ty, p) in iter_atoms(stbl) {
        match &ty {
            b"stsd" if p.len() >= 16 => {
                // FullBox: 4B version/flags + 4B entry_count + sample entry
                let entry_size = u32::from_be_bytes([p[8], p[9], p[10], p[11]]) as usize;
                let fourcc = [p[12], p[13], p[14], p[15]];
                if matches!(&fourcc, b"Hap1" | b"Hap5" | b"HapY")
                    && entry_size >= 36
                    && entry_size <= p.len() - 8
                {
                    codec_fourcc = Some(fourcc);
                    width = u16::from_be_bytes([p[40], p[41]]) as u32;
                    height = u16::from_be_bytes([p[42], p[43]]) as u32;
                }
            }
            b"stts" if p.len() >= 8 => {
                let count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                if count > MAX_SAMPLES || !stts_runs.is_empty() {
                    return Err("oversized or duplicate QuickTime table".into());
                }
                for i in 0..count {
                    let off = 8 + i * 8;
                    if off + 8 > p.len() {
                        break;
                    }
                    let sc = u32::from_be_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]);
                    let sd = u32::from_be_bytes([p[off + 4], p[off + 5], p[off + 6], p[off + 7]]);
                    stts_runs.push((sc, sd));
                }
            }
            b"stsc" if p.len() >= 8 => {
                let count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                if count > MAX_SAMPLES || !stsc_runs.is_empty() {
                    return Err("oversized or duplicate QuickTime table".into());
                }
                for i in 0..count {
                    let off = 8 + i * 12;
                    if off + 12 > p.len() {
                        break;
                    }
                    let first_chunk =
                        u32::from_be_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]);
                    let spc = u32::from_be_bytes([p[off + 4], p[off + 5], p[off + 6], p[off + 7]]);
                    stsc_runs.push((first_chunk, spc));
                }
            }
            b"stsz" if p.len() >= 12 => {
                let uniform_sample_size = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                let count = u32::from_be_bytes([p[8], p[9], p[10], p[11]]) as usize;
                if count > MAX_SAMPLES || !sample_sizes.is_empty() {
                    return Err("oversized or duplicate QuickTime table".into());
                }
                if uniform_sample_size == 0 {
                    for i in 0..count {
                        let off = 12 + i * 4;
                        if off + 4 > p.len() {
                            break;
                        }
                        sample_sizes.push(u32::from_be_bytes([
                            p[off],
                            p[off + 1],
                            p[off + 2],
                            p[off + 3],
                        ]));
                    }
                } else {
                    sample_sizes.resize(count, uniform_sample_size);
                }
            }
            b"stco" if p.len() >= 8 => {
                let count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                if count > MAX_SAMPLES || !chunk_offsets.is_empty() {
                    return Err("oversized or duplicate QuickTime table".into());
                }
                for i in 0..count {
                    let off = 8 + i * 4;
                    if off + 4 > p.len() {
                        break;
                    }
                    chunk_offsets.push(u32::from_be_bytes([
                        p[off],
                        p[off + 1],
                        p[off + 2],
                        p[off + 3],
                    ]) as u64);
                }
            }
            b"co64" if p.len() >= 8 => {
                let count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                if count > MAX_SAMPLES || !chunk_offsets.is_empty() {
                    return Err("oversized or duplicate QuickTime table".into());
                }
                for i in 0..count {
                    let off = 8 + i * 8;
                    if off + 8 > p.len() {
                        break;
                    }
                    chunk_offsets.push(u64::from_be_bytes([
                        p[off],
                        p[off + 1],
                        p[off + 2],
                        p[off + 3],
                        p[off + 4],
                        p[off + 5],
                        p[off + 6],
                        p[off + 7],
                    ]));
                }
            }
            _ => {}
        }
    }

    let fourcc = codec_fourcc.ok_or_else(|| "video track is not HAP".to_owned())?;
    if !valid_dimensions(width, height) || sample_sizes.is_empty() || chunk_offsets.is_empty() {
        return Err("HAP track has incomplete sample table".to_owned());
    }

    // Expand sample durations from stts
    let mut durations = Vec::with_capacity(sample_sizes.len());
    for (sc, sd) in &stts_runs {
        if *sc as usize > sample_sizes.len() - durations.len() {
            return Err("Hap timing table exceeds sample count".to_owned());
        }
        for _ in 0..*sc {
            durations.push((*sd as f32) / (timescale as f32));
        }
    }
    let default_dur = durations.first().copied().unwrap_or(1.0 / 30.0);

    // Map samples to file offsets using stsc + stco/co64
    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut sample_idx = 0usize;
    if stsc_runs.windows(2).any(|r| r[0].0 >= r[1].0)
        || stsc_runs.first().is_none_or(|r| r.0 != 1)
        || sample_sizes.iter().any(|&s| s == 0 || s > 64 * 1024 * 1024)
    {
        return Err("invalid Hap chunk/sample table".into());
    }
    let mut run = 0;
    for (chunk_idx, &chunk_base) in chunk_offsets.iter().enumerate() {
        let chunk_num = (chunk_idx + 1) as u32;
        while run + 1 < stsc_runs.len() && stsc_runs[run + 1].0 <= chunk_num {
            run += 1;
        }
        let spc = stsc_runs[run].1;
        if spc == 0 || spc as usize > sample_sizes.len() - sample_idx {
            return Err("Hap chunk exceeds sample count".into());
        }
        let mut cursor = chunk_base;
        for _ in 0..spc {
            let sz = sample_sizes[sample_idx];
            let dur = durations.get(sample_idx).copied().unwrap_or(default_dur);
            samples.push(MovSampleEntry {
                offset: cursor,
                size: sz,
                duration_sec: dur,
            });
            cursor = cursor.checked_add(sz as u64).ok_or("Hap offset overflow")?;
            sample_idx += 1;
        }
    }
    if sample_idx != sample_sizes.len() {
        return Err("incomplete Hap sample table".into());
    }

    let total_dur = if mdhd_duration > 0 {
        (mdhd_duration as f32) / (timescale as f32)
    } else {
        samples.iter().map(|s| s.duration_sec).sum()
    };
    let fps = if total_dur > 0.0 && !samples.is_empty() {
        (samples.len() as f32 / total_dur).clamp(1.0, 240.0)
    } else {
        30.0
    };

    Ok(HapMovTrack {
        codec: String::from_utf8_lossy(&fourcc).into_owned(),
        width,
        height,
        fps,
        duration_sec: total_dur,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn installed_client_keeps_both_media_tools_together() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("现场 VJ");
        let app = dir.join("VoidCast Community.exe");
        let runtime = dir.join("Runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("ffmpeg.exe"), []).unwrap();
        assert_eq!(bundled_media_tool(&app, "ffmpeg.exe"), None);
        fs::write(dir.join("ffmpeg.exe"), []).unwrap();
        assert_eq!(
            bundled_media_tool(&app, "ffmpeg.exe"),
            Some(dir.join("ffmpeg.exe"))
        );
        fs::write(runtime.join("ffprobe.exe"), []).unwrap();
        for exe in ["ffmpeg.exe", "ffprobe.exe"] {
            assert_eq!(bundled_media_tool(&app, exe), Some(runtime.join(exe)));
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_prefers_a_complete_pair_over_aliases_and_split_tools() {
        let root = tempfile::tempdir().unwrap();
        let alias = root.path().join("wINDOWSaPPS").join("Vendor");
        let encoder = root.path().join("encoder");
        let probe = root.path().join("probe");
        let first = root.path().join("WindowsApps-backup");
        let last = root.path().join("last");
        for dir in [&alias, &first, &last, &encoder, &probe] {
            fs::create_dir_all(dir).unwrap();
            if dir != &probe {
                fs::write(dir.join("ffmpeg.exe"), []).unwrap();
            }
            if dir != &encoder {
                fs::write(dir.join("ffprobe.exe"), []).unwrap();
            }
        }
        let paths = std::env::join_paths([&alias, &encoder, &probe, &first, &last]).unwrap();
        for exe in ["ffmpeg.exe", "ffprobe.exe"] {
            assert_eq!(windows_path_tool(exe, &paths), Some(first.join(exe)));
        }
        let split = std::env::join_paths([&alias, &encoder, &probe]).unwrap();
        assert_eq!(
            windows_path_tool("ffmpeg.exe", &split),
            Some(encoder.join("ffmpeg.exe"))
        );
        assert_eq!(
            windows_path_tool("ffprobe.exe", &split),
            Some(probe.join("ffprobe.exe"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_keeps_alias_fallback_and_rejects_directories_and_relative_entries() {
        let root = tempfile::tempdir().unwrap();
        let alias = root.path().join("WindowsApps");
        fs::create_dir(&alias).unwrap();
        fs::write(alias.join("ffmpeg.exe"), []).unwrap();
        fs::create_dir(root.path().join("ffmpeg.exe")).unwrap();
        let paths = std::env::join_paths([Path::new("."), root.path(), alias.as_path()]).unwrap();
        assert_eq!(
            windows_path_tool("ffmpeg.exe", &paths),
            Some(alias.join("ffmpeg.exe"))
        );
        assert!(windows_path_tool("ffprobe.exe", &paths).is_none());
    }

    fn encode_snappy_literal(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        // Write varint length
        let mut n = raw.len();
        loop {
            let mut b = (n & 0x7F) as u8;
            n >>= 7;
            if n > 0 {
                b |= 0x80;
            }
            out.push(b);
            if n == 0 {
                break;
            }
        }
        // Emit literal chunks (up to 60 bytes per short literal tag)
        for chunk in raw.chunks(60) {
            let tag = ((chunk.len() - 1) as u8) << 2;
            out.push(tag);
            out.extend_from_slice(chunk);
        }
        out
    }

    fn make_hap_section(section_type: u8, payload: &[u8]) -> Vec<u8> {
        let len = payload.len();
        let mut out = Vec::with_capacity(4 + len);
        out.push((len & 0xFF) as u8);
        out.push(((len >> 8) & 0xFF) as u8);
        out.push(((len >> 16) & 0xFF) as u8);
        out.push(section_type);
        out.extend_from_slice(payload);
        out
    }

    fn build_synthetic_hap_mov(width: u16, height: u16, hap_chunk: &[u8]) -> Vec<u8> {
        synthetic_hap_frames(width, height, &[(20, hap_chunk)])
    }

    fn synthetic_hap_frames(width: u16, height: u16, frames: &[(u32, &[u8])]) -> Vec<u8> {
        let count = frames.len() as u32;
        let ticks = frames.iter().map(|(delay, _)| *delay).sum::<u32>();
        fn atom(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let sz = (8 + payload.len()) as u32;
            let mut out = Vec::with_capacity(sz as usize);
            out.extend_from_slice(&sz.to_be_bytes());
            out.extend_from_slice(ty);
            out.extend_from_slice(payload);
            out
        }

        // First compute moov size to know exact mdat sample offset!
        let make_moov = |mdat_sample_offset: u32| -> Vec<u8> {
            let mut mdhd = vec![0u8; 24];
            mdhd[12..16].copy_from_slice(&600u32.to_be_bytes());
            mdhd[16..20].copy_from_slice(&ticks.to_be_bytes());

            let mut hdlr = vec![0u8; 24];
            hdlr[8..12].copy_from_slice(b"vide");

            // Visual sample entry (86 bytes)
            let mut entry = vec![0u8; 86];
            entry[0..4].copy_from_slice(&86u32.to_be_bytes());
            entry[4..8].copy_from_slice(b"Hap1");
            entry[32..34].copy_from_slice(&width.to_be_bytes());
            entry[34..36].copy_from_slice(&height.to_be_bytes());

            let mut stsd = vec![0u8; 8];
            stsd[4..8].copy_from_slice(&1u32.to_be_bytes());
            stsd.extend_from_slice(&entry);

            let mut stts = vec![0u8; 8];
            stts[4..8].copy_from_slice(&count.to_be_bytes());
            for (delay, _) in frames {
                stts.extend_from_slice(&1u32.to_be_bytes());
                stts.extend_from_slice(&delay.to_be_bytes());
            }

            let mut stsc = vec![0u8; 20];
            stsc[4..8].copy_from_slice(&1u32.to_be_bytes());
            stsc[8..12].copy_from_slice(&1u32.to_be_bytes());
            stsc[12..16].copy_from_slice(&count.to_be_bytes());
            stsc[16..20].copy_from_slice(&1u32.to_be_bytes());

            let mut stsz = vec![0u8; 12];
            stsz[8..12].copy_from_slice(&count.to_be_bytes());
            for (_, frame) in frames {
                stsz.extend_from_slice(&(frame.len() as u32).to_be_bytes());
            }

            let mut stco = vec![0u8; 12];
            stco[4..8].copy_from_slice(&1u32.to_be_bytes());
            stco[8..12].copy_from_slice(&mdat_sample_offset.to_be_bytes());

            let mut stbl_payload = Vec::new();
            stbl_payload.extend_from_slice(&atom(b"stsd", &stsd));
            stbl_payload.extend_from_slice(&atom(b"stts", &stts));
            stbl_payload.extend_from_slice(&atom(b"stsc", &stsc));
            stbl_payload.extend_from_slice(&atom(b"stsz", &stsz));
            stbl_payload.extend_from_slice(&atom(b"stco", &stco));

            let minf = atom(b"minf", &atom(b"stbl", &stbl_payload));
            let mut mdia_payload = Vec::new();
            mdia_payload.extend_from_slice(&atom(b"mdhd", &mdhd));
            mdia_payload.extend_from_slice(&atom(b"hdlr", &hdlr));
            mdia_payload.extend_from_slice(&minf);
            let trak = atom(b"trak", &atom(b"mdia", &mdia_payload));
            atom(b"moov", &trak)
        };

        let ftyp = atom(b"ftyp", b"qt  \x00\x00\x02\x00qt  ");
        let data: Vec<_> = frames
            .iter()
            .flat_map(|(_, frame)| frame.iter().copied())
            .collect();
        let mdat = atom(b"mdat", &data);
        let sample_offset = (ftyp.len() + 8) as u32;
        let moov = make_moov(sample_offset);

        let mut file = Vec::new();
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&mdat);
        file.extend_from_slice(&moov);
        file
    }

    #[test]
    fn probe_reports_rotated_video_average_rate_and_format_duration() {
        let text = "codec_name=h264\nwidth=1280\nheight=720\nr_frame_rate=60/1\navg_frame_rate=24000/1001\nduration=N/A\nrotation=-90\nduration=12.3";
        let path = Path::new("rotate.mov");
        let probe = parse_probe(path, text).unwrap();
        assert!(!probe.constant_rate);
        for (rate, constant) in [("24000/1001", true), ("180/1", false), ("0/0", false)] {
            let data = text.replace("60/1", rate).replace("24000/1001", rate);
            assert_eq!(parse_probe(path, &data).unwrap().constant_rate, constant);
        }
        let metadata = probe.meta;
        assert_eq!((metadata.width, metadata.height), (720, 1280));
        assert!((metadata.fps - 23.976).abs() < 0.001);
        assert_eq!(metadata.duration_sec, 12.3);
        assert!(parse_probe(path, "duration=10.0").is_err());
        assert!(parse_probe(path, &text.replace("1280", "65535")).is_err());
        for invalid in ["NaN", "0/0", "1/0", "-20", "1e40", "inf", "0"] {
            assert_eq!(positive_rate(invalid), None);
        }
    }

    #[test]
    fn oversized_or_invalid_hap_inputs_fail_without_allocating_the_declared_sizes() {
        let raw = make_hap_section(0xab, &[0; 8]);
        assert!(decode_hap_frame(&raw, u32::MAX, u32::MAX).is_err());
        assert!(snappy_decompress(&[1, 4, 0, 1]).is_err());
        assert!(snappy_decompress(&[1, 0, 0, 2, 1, 0]).is_err());
        let mov = build_synthetic_hap_mov(4, 4, &raw);
        for (signature, offset) in [(b"stsz", 12), (b"stts", 12), (b"stco", 12)] {
            let mut data = mov.clone();
            let start = data.windows(4).position(|s| s == signature).unwrap() + offset;
            data[start..start + 4].copy_from_slice(&u32::MAX.to_be_bytes());
            assert!(parse_mov_hap_track(&data).is_err());
        }
        let mut bytes = vec![0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        bytes.extend(u64::MAX.to_be_bytes());
        assert!(parse_mov_hap_track(&bytes).is_err());
    }

    #[test]
    fn hap_multichunk_offsets_and_bounds() {
        let mut instructions = make_hap_section(2, &[10, 10]);
        instructions.extend(make_hap_section(3, &[8, 0, 0, 0, 8, 0, 0, 0]));
        instructions.extend(make_hap_section(4, &[8, 0, 0, 0, 0, 0, 0, 0]));
        let mut payload = make_hap_section(1, &instructions);
        payload.extend_from_slice(&[0x1f, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0, 0, 0, 0, 0, 0]);
        let data = make_hap_section(0xcb, &payload);
        let frame = decode_hap_frame(&data, 8, 4).unwrap();
        assert_eq!(&frame[..4], &[0, 0, 255, 255]);
        assert_eq!(&frame[16..20], &[255, 0, 0, 255]);
        payload.pop();
        assert!(decode_hap_frame(&make_hap_section(0xcb, &payload), 8, 4).is_err());
    }

    #[test]
    fn pipe_pixels_wait_one_turn_for_renderer_without_touching_held_frames() {
        let mut deferred = None;
        let shown = Arc::new(vec![7; 8]);
        let old = shown.as_ptr();
        let weak = Arc::downgrade(&shown);
        let mut next = take_pipe_pixels(&mut deferred, Some(shown.clone()), 8);
        next.fill(11);
        assert_eq!(shown.as_slice(), &[7; 8]);
        assert_eq!(Arc::strong_count(&shown), 2);
        drop(shown);

        let visible = Arc::new(next);
        let mut reused = take_pipe_pixels(&mut deferred, Some(visible.clone()), 8);
        assert_eq!(reused.as_ptr(), old);
        assert!(weak.upgrade().is_none());
        reused.fill(19);
        assert_eq!(visible.as_slice(), &[11; 8]);

        // A free immediately retired frame needs no third allocation.
        let ptr = reused.as_ptr();
        let direct = take_pipe_pixels(&mut deferred, Some(Arc::new(reused)), 8);
        assert_eq!(direct.as_ptr(), ptr);
        assert!(deferred.is_none());
        assert_eq!(Arc::strong_count(&visible), 1);
    }

    #[test]
    fn pipe_pixels_evict_slow_readers_and_reject_mismatched_storage() {
        let mut deferred = None;
        let first = Arc::new(vec![5; 8]);
        let second = Arc::new(vec![6; 8]);
        drop(take_pipe_pixels(&mut deferred, Some(first.clone()), 8));
        let mut third = take_pipe_pixels(&mut deferred, Some(second.clone()), 8);
        third.fill(99);
        assert_eq!(Arc::strong_count(&first), 1);
        assert_eq!(first.as_slice(), &[5; 8]);
        assert_eq!(second.as_slice(), &[6; 8]);
        assert_eq!(
            take_pipe_pixels(&mut deferred, Some(Arc::new(vec![1; 4])), 8),
            vec![0; 8]
        );
        assert!(deferred.is_none());
        let mut oversized = Vec::with_capacity(32);
        oversized.resize(8, 7);
        assert_eq!(
            take_pipe_pixels(&mut deferred, Some(Arc::new(oversized)), 8),
            vec![0; 8]
        );
    }

    #[test]
    fn transport_preserves_first_cue_and_paused_frame() {
        let cancel = AtomicBool::new(false);
        let mut frame = 0u8;
        let mut stream = VideoStream::start(false, &cancel, None, None, move || {
            frame = frame.wrapping_add(1);
            Ok(Some(((1, 1, Arc::new(vec![frame, 2, 3, 255])), 1. / 60.)))
        })
        .unwrap();
        thread::sleep(Duration::from_millis(50));
        stream.shared.paused.store(true, Ordering::Release);
        assert_eq!(stream.poll().unwrap().2[0], 1);
        thread::sleep(Duration::from_millis(50));
        assert!(stream.poll().is_none());
        stream.shared.paused.store(false, Ordering::Release);
        let start = Instant::now();
        while stream.poll().is_none() {
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(stream.last_seen >= 2);
    }

    #[test]
    fn failure_and_cancel_before_first_frame_and_after_playback() {
        let cancelled = AtomicBool::new(true);
        assert!(
            matches!(LocalMediaPlayer::open_with_cancel("missing",false,&cancelled),Err(e) if e=="cancelled")
        );
        let cancel = AtomicBool::new(false);
        assert!(
            matches!(VideoStream::start(false,&cancel,None,None,||Err("no data".to_string())),Err(e) if e=="no data")
        );
        let mut first = true;
        let mut stream = VideoStream::start(false, &cancel, None, None, move || {
            if !first {
                return Err("lost source".into());
            }
            first = false;
            Ok(Some(((1, 1, Arc::new(vec![1, 2, 3, 255])), 0.04)))
        })
        .unwrap();
        assert_eq!(&*stream.poll().unwrap().2, &[1, 2, 3, 255]);
        stream.worker.take().unwrap().join().unwrap();
        assert_eq!(
            stream.shared.error.lock().unwrap().as_deref(),
            Some("lost source")
        );
        assert!(stream.poll().is_none());
        assert_eq!(drain_tail(&[1, 2, 3, 4, 5][..], 2), vec![4, 5]);
    }

    #[test]
    fn hap_dxt1_raw_and_snappy_and_dxt5_decode_to_expected_bgra() {
        // 4x4 bright red DXT1 block: c0 = 0xF800 (red RGB565), c1 = 0x0000, all indices = 0
        let dxt1_block = [0x00u8, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
        let raw_chunk = make_hap_section(0xAB, &dxt1_block);
        let bgra_raw = decode_hap_frame(&raw_chunk, 4, 4).unwrap();
        assert_eq!(bgra_raw.len(), 4 * 4 * 4);
        for px in bgra_raw.as_chunks::<4>().0 {
            assert_eq!(*px, [0, 0, 255, 255]); // BGRA pure red
        }

        // Same block Snappy-compressed (0xBB)
        let snappy_payload = encode_snappy_literal(&dxt1_block);
        let snappy_chunk = make_hap_section(0xBB, &snappy_payload);
        let bgra_snappy = decode_hap_frame(&snappy_chunk, 4, 4).unwrap();
        assert_eq!(bgra_raw, bgra_snappy);

        // 4x4 DXT5/BC3 block with alpha=128, green RGB565 (0x07E0) via 0xBC Snappy
        let mut dxt5_block = [0u8; 16];
        dxt5_block[0] = 128; // a0
        dxt5_block[1] = 128; // a1
        dxt5_block[8] = 0xE0; // c0 = 0x07E0
        dxt5_block[9] = 0x07;
        let snappy_bc3 = make_hap_section(0xBC, &encode_snappy_literal(&dxt5_block));
        let bgra_bc3 = decode_hap_frame(&snappy_bc3, 4, 4).unwrap();
        for px in bgra_bc3.as_chunks::<4>().0 {
            assert_eq!(*px, [0, 255, 0, 128]);
        }
    }

    #[test]
    fn still_detail_preserves_alpha_boundaries_and_does_not_enlarge() {
        let image = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 0]) }
        });
        let pixel = resize_straight_alpha(image, 1, 1).get_pixel(0, 0).0;
        assert_eq!(&pixel[..3], &[255, 0, 0]);
        assert!((127..=128).contains(&pixel[3]));
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("title.png");
        RgbaImage::from_pixel(1600, 900, image::Rgba([7, 9, 13, 124])).save(&file).unwrap();
        let cancel = AtomicBool::new(false);
        let reference = LocalMediaPlayer::open_reference_at(&file, 0., 1920, &cancel).unwrap();
        let (w, h, pixels) = reference.initial_frame().unwrap();
        assert_eq!((w, h), (1600, 900));
        assert_eq!(&pixels[..4], &[13, 9, 7, 124]);
        assert!(LocalMediaPlayer::open_reference_at(&file, 0., 8000, &cancel).is_err());
        let normal = LocalMediaPlayer::open(&file).unwrap();
        assert_eq!((normal.metadata().width, normal.metadata().height), (1280, 720));
    }

    #[test]
    fn mov_hap_reader_opens_and_decodes_synthetic_mov_file() {
        let mut blocks = Vec::new();
        // 8x8 = 4 blocks of 4x4 pure blue DXT1 (0x001F)
        for _ in 0..4 {
            blocks.extend_from_slice(&[0x1F, 0x00, 0x00, 0x00, 0, 0, 0, 0]);
        }
        let chunk = make_hap_section(0xBB, &encode_snappy_literal(&blocks));
        let mov_bytes = build_synthetic_hap_mov(8, 8, &chunk);

        let dir = tempfile::tempdir().unwrap();
        let mov_path = dir.path().join("test_hap1.mov");
        fs::write(&mov_path, &mov_bytes).unwrap();

        let mut player = LocalMediaPlayer::open(&mov_path).unwrap();
        assert_eq!(player.kind(), MediaKind::HapMov);
        assert_eq!(player.metadata().codec, "Hap1");
        assert_eq!(player.metadata().width, 8);
        assert_eq!(player.metadata().height, 8);

        let (w, h, frame) = player.poll_latest_frame().unwrap();
        assert_eq!((w, h), (8, 8));
        assert_eq!(frame.len(), 8 * 8 * 4);
        assert_eq!(&frame[0..4], &[255, 0, 0, 255]); // pure blue in BGRA

        let (tw, th, thumb) = player.thumbnail().unwrap();
        assert_eq!((tw, th), (THUMB_WIDTH, THUMB_HEIGHT));
        assert_eq!(thumb.len(), (THUMB_WIDTH * THUMB_HEIGHT * 4) as usize);
    }

    #[test]
    fn segment_ranges_and_cache_are_bounded_before_decode() {
        for (lo, hi) in [(0., 0.), (0.5, 0.4), (-0.1, 1.), (0., f32::NAN), (0., 1.1)] {
            let player = LocalMediaPlayer::open_segment_with_cancel(
                "unused.mp4", lo, hi, false, &AtomicBool::new(false)
            );
            assert!(player.err().unwrap().contains("normalized"));
        }
        assert!(LoopCache::reserve(4097, 1).is_none());
        assert!(LoopCache::reserve(2, STREAM_CACHE_LIMIT).is_none());
        assert!(LoopCache::reserve(1, usize::MAX).is_none());
        let mut cache = LoopCache::reserve(2, 4).unwrap();
        for id in [1, 2] {
            cache.frames.push(((1, 1, Arc::new(vec![id; 4])), 0.04));
        }
        for expected in [1, 2, 1, 2, 1] {
            let ((_, _, pixels), period) = cache.next().unwrap();
            assert_eq!(pixels[0], expected);
            assert_eq!(period, 0.04);
        }
    }

    #[test]
    fn cue_hap_uses_sample_time_and_repeated_go_starts_fresh() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("cue.mov");
        let red = make_hap_section(0xab, &[0, 0xf8, 0, 0, 0, 0, 0, 0]);
        let blue = make_hap_section(0xab, &[0x1f, 0, 0, 0, 0, 0, 0, 0]);
        fs::write(
            &input,
            synthetic_hap_frames(4, 4, &[(30, &red), (570, &blue)]),
        )
        .unwrap();
        let cancel = AtomicBool::new(false);
        for (position, expected) in [(0.25, 255), (0., 0), (1., 255), (0.25, 255)] {
            let mut player =
                LocalMediaPlayer::open_once_at_with_cancel(&input, false, position, &cancel)
                    .unwrap();
            assert_eq!(player.kind(), MediaKind::HapMov);
            player.pause();
            assert_eq!(player.poll_latest_frame().unwrap().2[0], expected);
            assert!(player.poll_latest_frame().is_none());
            assert_eq!(player.playback_error(), None);
        }
        let mut red_only = LocalMediaPlayer::open_segment_with_cancel(
            &input, 0., 0.04, false, &cancel,
        ).unwrap();
        assert!(!red_only.needs_restart_on_wrap());
        assert_eq!(red_only.initial_frame().unwrap().2[2], 255);
        assert!(!red_only.stream().unwrap().shared.presented.load(Ordering::Acquire));
        assert_eq!(red_only.poll_latest_frame().unwrap().2[2], 255);
        assert!(red_only.initial_frame().is_none());
        let until = Instant::now() + Duration::from_secs(4);
        while !red_only.stream().unwrap().worker.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(red_only.poll_latest_frame().is_none());
        assert_eq!(red_only.playback_error(), None);
        let mut player =
            LocalMediaPlayer::open_once_at_with_cancel(&input, false, 0., &cancel).unwrap();
        assert_eq!(player.poll_latest_frame().unwrap().2[0], 0);
        assert_finished_on_blue(&mut player);
    }

    fn assert_finished_on_blue(player: &mut LocalMediaPlayer) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !player
            .stream()
            .unwrap()
            .worker
            .as_ref()
            .unwrap()
            .is_finished()
        {
            assert!(Instant::now() < deadline, "finite transport did not stop");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(player.playback_error(), None);
        let frame = player.poll_latest_frame().unwrap().2;
        assert!(
            frame[0] > 200 && frame[2] < 30,
            "last frame {:?}",
            &frame[..4]
        );
        assert!(player.poll_latest_frame().is_none());
    }

    #[test]
    fn static_png_decodes_resizes_and_produces_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("test_frame.png");

        let mut img = RgbaImage::new(64, 32);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([240, 80, 32, 255]); // orange-red RGBA
        }
        img.save(&png_path).unwrap();

        let cancel = AtomicBool::new(false);
        for invalid in [f32::NAN, f32::INFINITY, -0.01, 1.01] {
            assert!(
                LocalMediaPlayer::open_at_with_cancel(&png_path, false, invalid, &cancel).is_err()
            );
        }
        assert!(matches!(
            LocalMediaPlayer::open_once_at_with_cancel(&png_path, false, 0.9, &AtomicBool::new(true)),
            Err(e) if e == "cancelled"
        ));
        let mut player =
            LocalMediaPlayer::open_at_with_cancel(&png_path, false, 1., &cancel).unwrap();
        assert_eq!(player.kind(), MediaKind::Image);
        assert_eq!(player.metadata().width, 64);
        assert_eq!(player.metadata().height, 32);

        let (w, h, bgra) = player.poll_latest_frame().unwrap();
        assert_eq!((w, h), (64, 32));
        // BGRA order: B=32, G=80, R=240, A=255
        assert_eq!(&bgra[0..4], &[32, 80, 240, 255]);

        let (tw, th, thumb) = player.thumbnail().unwrap();
        assert_eq!((tw, th), (256, 144));
        assert_eq!(thumb.len(), 256 * 144 * 4);
    }

    #[test]
    fn gif_follows_variable_delays_without_polling_drift_or_replaying_backlogs() {
        let frames = [16, 24, 40].map(|ms| (1, 1, Arc::new(vec![0; 4]), Duration::from_millis(ms)));
        let start = Instant::now();
        let mut anchor = start;
        let mut cursor = 0;
        for (ms, expected) in [
            (15, 0), (29, 1), (40, 2), (79, 2), (80, 0), (88, 0), (96, 1),
            (159, 2), (160, 0), (239, 2), (240, 0), (80_000_042, 2),
        ] {
            let before = cursor;
            let now = start + Duration::from_millis(ms);
            assert_eq!(
                advance_gif(&frames, &mut cursor, &mut anchor, 1., now, false),
                expected != before
            );
            assert_eq!(cursor, expected);
        }
        assert_eq!(anchor, start + Duration::from_millis(80_000_040));
        let mut cursor = 0;
        let mut anchor = start;
        let now = start + Duration::from_millis(2);
        assert!(advance_gif(
            &frames,
            &mut cursor,
            &mut anchor,
            8.,
            now,
            false
        ));
        assert_eq!(cursor, 1);
    }

    #[test]
    fn animated_gif_decodes_and_steps_multiple_frames() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame};

        let dir = tempfile::tempdir().unwrap();
        let gif_path = dir.path().join("test_anim.gif");

        {
            let f = File::create(&gif_path).unwrap();
            let mut enc = GifEncoder::new(f);
            let mut img1 = RgbaImage::new(32, 32);
            for p in img1.pixels_mut() {
                *p = image::Rgba([255, 0, 0, 255]);
            }
            let mut img2 = RgbaImage::new(32, 32);
            for p in img2.pixels_mut() {
                *p = image::Rgba([0, 0, 255, 255]);
            }
            enc.encode_frame(Frame::from_parts(
                img1,
                0,
                0,
                Delay::from_numer_denom_ms(20, 1),
            ))
            .unwrap();
            enc.encode_frame(Frame::from_parts(
                img2,
                0,
                0,
                Delay::from_numer_denom_ms(500, 1),
            ))
            .unwrap();
        }

        let cancel = AtomicBool::new(false);
        let (w, h, thumb) = LocalMediaPlayer::first_frame_thumbnail(&gif_path, &cancel).unwrap();
        assert_eq!((w, h), (THUMB_WIDTH, THUMB_HEIGHT));
        let middle = ((h / 2 * w + w / 2) * 4) as usize;
        assert_eq!(&thumb[middle..middle + 4], &[0, 0, 255, 255]);
        assert!(LocalMediaPlayer::first_frame_thumbnail(&gif_path, &AtomicBool::new(true)).is_none());
        for (position, poster) in [(0.25, false), (0.25, true), (1., false)] {
            let mut cued =
                LocalMediaPlayer::open_once_at_with_cancel(&gif_path, poster, position, &cancel)
                    .unwrap();
            assert_eq!(cued.poll_latest_frame().unwrap().2[0], 255);
            let thumb = cued.thumbnail().unwrap().2;
            assert_eq!(
                thumb[(THUMB_HEIGHT / 2 * THUMB_WIDTH + THUMB_WIDTH / 2) as usize * 4],
                255
            );
            if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = &mut cued.clip {
                *last_advance = Instant::now() - Duration::from_secs(2);
            }
            assert!(cued.poll_latest_frame().is_none());
        }
        let mut section = LocalMediaPlayer::open_segment_with_cancel(
            &gif_path, 0.25, 0.75, false, &cancel,
        ).unwrap();
        assert_eq!(section.initial_frame().unwrap().2[0], 255);
        assert_eq!(section.metadata().duration_sec, 0.52);
        if let LoadedMediaClip::AnimatedFrames { frames, delivered_initial, .. } = section.clip() {
            assert!(!delivered_initial);
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].3, Duration::from_millis(260));
        } else {
            panic!("expected a clipped GIF timeline");
        }
        assert_eq!(section.poll_latest_frame().unwrap().2[0], 255);
        assert!(section.initial_frame().is_none());
        let mut player = LocalMediaPlayer::open(&gif_path).unwrap();
        assert_eq!(player.kind(), MediaKind::VideoStream);
        assert!(player.metadata().is_animated);
        assert_eq!(player.metadata().codec, "GIF");

        let poster =
            LocalMediaPlayer::open_with_cancel(&gif_path, true, &AtomicBool::new(false)).unwrap();
        assert_eq!(poster.metadata(), player.metadata());
        assert_eq!(poster.thumbnail(), player.thumbnail());
        assert!(
            matches!(poster.clip(), LoadedMediaClip::AnimatedFrames { frames, .. } if frames.len() == 1)
        );

        assert!(player.gif_replay(32 * 32 * 4).is_none(), "respect the byte budget");
        let replay = player.gif_replay(1024 * 1024).unwrap();
        assert!(replay.retained_pixel_bytes() >= (32 * 32 * 2 + 256 * 144) * 4);
        let (w1, h1, f1) = player.poll_latest_frame().unwrap();
        assert!(player.gif_replay(1024 * 1024).is_none(), "never capture a live cursor");
        assert_eq!((w1, h1), (32, 32));
        player.pause();
        let paused_at = player.paused_at.unwrap();
        if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = &mut player.clip {
            *last_advance = paused_at - Duration::from_millis(12);
        }
        player.pause();
        assert_eq!(player.paused_at, Some(paused_at));
        player.set_speed(2.0);
        assert!(player.poll_latest_frame().is_none());
        if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = player.clip() {
            assert_eq!(paused_at - *last_advance, Duration::from_millis(6));
        }
        player.resume();
        player.set_speed(1.0);

        // Simulate 30 ms without depending on scheduler latency under load.
        if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = &mut player.clip {
            *last_advance = Instant::now() - Duration::from_millis(30);
        }
        let (w2, h2, f2) = player.poll_latest_frame().unwrap();
        assert_eq!((w2, h2), (32, 32));
        assert_ne!(f1, f2, "animated GIF must advance to second distinct frame");
        let mut retrigger = replay.restart(true);
        assert!(Arc::ptr_eq(&retrigger.poll_latest_frame().unwrap().2, &f1));
        if let LoadedMediaClip::AnimatedFrames { last_advance, .. } = &mut retrigger.clip {
            *last_advance = Instant::now() - Duration::from_secs(2);
        }
        assert!(Arc::ptr_eq(&retrigger.poll_latest_frame().unwrap().2, &f2));
        assert!(retrigger.poll_latest_frame().is_none());
        assert!(Arc::ptr_eq(&replay.restart(false).initial_frame().unwrap().2, &f1));
    }

    #[test]
    fn cancelled_probe_does_not_open_the_input() {
        let cancel = AtomicBool::new(true);
        let err = probe_media_metadata_with_cancel("not-created.mp4", &cancel).unwrap_err();
        assert_eq!(err, "cancelled");
    }

    #[test]
    fn cue_ffmpeg_decodes_selected_color_and_one_shot_holds_last_frame() {
        if !new_background_command("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("concat"))
        {
            eprintln!("skipping cue fixture: video FFmpeg unavailable");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("cue.mp4");
        let colors = concat!(
            "color=red:s=64x48:r=5:d=1[r];",
            "color=lime:s=64x48:r=5:d=1[g];",
            "color=blue:s=64x48:r=5:d=0.2[b];",
            "[r][g][b]concat=n=3:v=1:a=0"
        );
        let fixture = new_background_command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", colors])
            .args(["-an", "-c:v", "mpeg4", "-bf", "0"])
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            fixture.status.success(),
            "{}",
            String::from_utf8_lossy(&fixture.stderr)
        );
        let cancel = AtomicBool::new(false);
        // The final blue frame lasts only 200ms. A cue at exactly 1 must
        // not fall through to the red start of the following loop.
        for (position, poster, channel) in [
            (0.6, false, 1),
            (1., true, 0),
            (1., false, 0),
            (0., false, 2),
            (0.6, true, 1),
        ] {
            let mut player =
                LocalMediaPlayer::open_at_with_cancel(&input, poster, position, &cancel).unwrap();
            player.pause();
            let frame = player.poll_latest_frame().unwrap().2;
            assert!(frame[channel] > 200, "cue {position}: {:?}", &frame[..4]);
            assert!(player.poll_latest_frame().is_none());
        }
        // Reusing a probe saves the matching poster, never the previous frame
        // or transport. A cue at EOF must request a new blue poster as well.
        let mut reuse = None;
        let mut replay = |start| LocalMediaPlayer::open_playback_reusing_probe(
            &input, start, None, false, true, &cancel, &mut reuse,
        ).unwrap();
        let first = replay(0.);
        let old_frame = first.initial_frame().unwrap();
        let old_thumb = first.thumbnail().unwrap();
        drop(first);
        let next = replay(0.);
        assert!(!Arc::ptr_eq(&old_frame.2, &next.initial_frame().unwrap().2));
        assert!(Arc::ptr_eq(&old_thumb.2, &next.thumbnail().unwrap().2));
        drop(next);
        let tail = replay(1.);
        assert!(tail.initial_frame().unwrap().2[0] > 200);
        let (tw, th, thumb) = tail.thumbnail().unwrap();
        assert!(thumb[((th / 2 * tw + tw / 2) * 4) as usize] > 200);
        drop(tail);

        // Five red, five green, one blue: verify three full wraps using
        // presentation sequence numbers, not assumptions about poll timing.
        let mut looping = LocalMediaPlayer::open_playback_with_cancel(
            &input, 0., None, false, true, &cancel,
        ).unwrap();
        looping.set_speed(8.);
        assert!(looping.poll_latest_frame().unwrap().2[2] > 200);
        let until = Instant::now() + Duration::from_secs(6);
        loop {
            assert!(Instant::now() < until, "full video did not wrap");
            assert_eq!(looping.playback_error(), None);
            let sample = looping.stream().unwrap().shared.latest.lock().unwrap().clone().unwrap();
            let channel = match (sample.frame_index - 1) % 11 {
                0..=4 => 2,
                5..=9 => 1,
                _ => 0,
            };
            assert!(sample.bgra[channel] > 200, "loop drift at frame {}", sample.frame_index);
            if sample.frame_index >= 34 {
                break;
            }
            thread::sleep(Duration::from_millis(3));
        }
        drop(looping);
        // A trimmed section crosses red -> green then loops back to red.
        // The terminal blue sample must never escape, even after several wraps.
        let mut section = LocalMediaPlayer::open_segment_with_cancel(
            &input, 0.2, 0.8, false, &cancel,
        ).unwrap();
        assert!(!section.needs_restart_on_wrap());
        section.set_speed(4.);
        assert!(section.initial_frame().unwrap().2[2] > 200);
        assert!(section.poll_latest_frame().unwrap().2[2] > 200);
        let until = Instant::now() + Duration::from_secs(6);
        let mut observed = 0;
        while observed < 4 {
            assert!(Instant::now() < until, "segment did not repeat");
            assert_eq!(section.playback_error(), None);
            if let Some((_, _, p)) = section.poll_latest_frame() {
                assert!(p[0] < 40, "blue frame leaked beyond out");
                if p[1 + observed % 2] > 200 {
                    observed += 1;
                }
            }
            thread::sleep(Duration::from_millis(4));
        }
        drop(section);
        let mut player =
            LocalMediaPlayer::open_once_at_with_cancel(&input, false, 0.6, &cancel).unwrap();
        player.set_speed(8.);
        assert!(player.poll_latest_frame().unwrap().2[1] > 200);
        assert_finished_on_blue(&mut player);
    }

    #[test]
    fn stage_budgets_follow_portrait_and_square_sources_without_upscaling() {
        let hd = Some((1920, 1080));
        assert_eq!(fit_decode(2160, 3840, hd), (1080, 1920));
        assert_eq!(fit_decode(4096, 4096, hd), (1440, 1440));
        assert_eq!(fit_decode(540, 960, hd), (540, 960));
        assert_eq!(fit_decode(8192, 2048, hd), (1920, 480));
        assert_eq!(fit_decode(1080, 1920, Some((256, 144))), (81, 144));
        for edge in [1280, 1920, 3840] {
            for w in (1..=16384).step_by(137) {
                for h in (1..=16384).step_by(211) {
                    let short = edge / 16 * 9;
                    let (x, y) = fit_decode(w, h, Some((edge, short)));
                    assert!(x <= w && y <= h && x.max(y) <= edge && x * y <= edge * short);
                }
            }
        }
    }

    #[test]
    fn demanded_hd_video_keeps_detail_but_never_uses_the_poster_as_a_frame() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("detail.mp4");
        let cancel = AtomicBool::new(false);
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            LocalMediaPlayer::open_playback_with_cancel(&input, 0., None, false, true, &cancelled)
                .err().unwrap(),
            "cancelled"
        );
        if !new_background_command("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("color"))
        {
            eprintln!("skipping HD fixture: video FFmpeg unavailable");
            return;
        }
        let fixture = new_background_command("ffmpeg")
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
            .arg("color=c=red:size=2048x1152:rate=4")
            .args(["-an", "-c:v", "mpeg4", "-frames:v", "2"])
            .arg(&input)
            .output().unwrap();
        assert!(fixture.status.success(), "{}", String::from_utf8_lossy(&fixture.stderr));
        for (hd, expected) in [(false, (1280, 720)), (true, (1920, 1080))] {
            let player = LocalMediaPlayer::open_playback_with_cancel(
                &input, 0., None, false, hd, &cancel,
            ).unwrap();
            let (w, h, pixels) = player.initial_frame().unwrap();
            assert_eq!((w, h), expected);
            assert_eq!(pixels.len(), (w * h * 4) as usize);
            assert!(pixels[2] > 200);
            let (tw, th, thumb) = player.thumbnail().unwrap();
            assert_eq!((tw, th), (THUMB_WIDTH, THUMB_HEIGHT));
            assert!(!Arc::ptr_eq(&pixels, &thumb));
        }
        let (tw, th, poster) = LocalMediaPlayer::first_frame_thumbnail(&input, &cancel).unwrap();
        assert_eq!((tw, th), (THUMB_WIDTH, THUMB_HEIGHT));
        assert!(poster[2] > 200);
    }

    #[test]
    fn ffmpeg_end_to_end_video_decode_when_video_ffmpeg_available() {
        // Probe if `ffmpeg` on PATH actually supports `color` + an H.264/MPEG4/MJPEG encoder
        let filters_ok = new_background_command("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("color"));
        if !filters_ok {
            eprintln!(
                "[media::tests] skipping live ffmpeg color mp4 test (full video ffmpeg not on PATH)"
            );
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let mp4_path = dir.path().join("testsrc.mp4");

        let gen_out = new_background_command("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x335577:size=256x144:rate=30",
                "-an",
                "-t",
                "0.5",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&mp4_path)
            .output()
            .expect("ffmpeg spawn");
        if !gen_out.status.success() {
            eprintln!(
                "[media::tests] skipping live mp4 encode test: {}",
                String::from_utf8_lossy(&gen_out.stderr)
            );
            return;
        }

        {
            let cancelled = AtomicBool::new(true);
            assert!(LocalMediaPlayer::open_hover_at(&mp4_path, (0., 1.), &cancelled).is_err());
            let mut sample = LocalMediaPlayer::open_hover_at(
                &mp4_path, (0.1, 0.9), &AtomicBool::new(false),
            ).unwrap();
            assert_eq!(sample.metadata().fps, 12.);
            assert!(!sample.needs_restart_on_wrap());
            assert_eq!(sample.poll_latest_frame().unwrap().0, 256);
            let until = Instant::now() + Duration::from_secs(2);
            while sample.poll_latest_frame().is_none() {
                assert!(Instant::now() < until, "hover video did not advance");
                thread::sleep(Duration::from_millis(10));
            }
        }
        let mut player = LocalMediaPlayer::open_playback_with_cancel(
            &mp4_path, 0., None, false, true, &AtomicBool::new(false),
        ).unwrap();
        assert_eq!(player.kind(), MediaKind::VideoStream);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got = None;
        while Instant::now() < deadline {
            if let Some(f) = player.poll_latest_frame() {
                got = Some(f);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let (w, h, bgra) = got.expect("expected live BGRA frame from ffmpeg stream");
        assert_eq!((w, h), (256, 144));
        assert_eq!(bgra.len(), 256 * 144 * 4);
        assert!(
            bgra.as_chunks::<4>().0.iter()
                .any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
        );

        player.pause();
        assert!(player.is_paused());
        player.resume();
        player.set_speed(2.0);
        drop(player);
    }
}
