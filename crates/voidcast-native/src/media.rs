//! Real local media decoding for VoidCast Studio:
//! 1. Static images (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`) via `image` crate (max 1280x720 BGRA8 + 256x144 thumb)
//! 2. Pure-Rust HAP1 / HAP5 / HAPQ `.mov` decoder (QuickTime `moov`/`mdat` reader + Snappy + BC1/BC3/YCoCg)
//! 3. Animated `.gif` pure-Rust fallback + universal local video stream player (`ffprobe` + background `ffmpeg` pipe)

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView, RgbaImage};

/// Maximum decoded output width/height for GPU upload efficiency.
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
    HapVideo {
        track: HapMovTrack,
        file_path: PathBuf,
        thumbnail: Arc<Vec<u8>>,
        first_frame: Arc<Vec<u8>>,
        cursor_idx: usize,
        last_advance: Instant,
        delivered_initial: bool,
    },
    AnimatedFrames {
        frames: Vec<(u32, u32, Arc<Vec<u8>>, Duration)>,
        thumbnail: Arc<Vec<u8>>,
        cursor_idx: usize,
        last_advance: Instant,
        delivered_initial: bool,
    },
    StreamVideo {
        latest: Arc<Mutex<Option<LatestVideoFrame>>>,
        thumbnail: Option<Arc<Vec<u8>>>,
        last_seen_seq: u64,
        paused: Arc<AtomicBool>,
        speed_bits: Arc<AtomicU32>,
        stop: Arc<AtomicBool>,
        child: Arc<Mutex<Option<Child>>>,
        reader_thread: Option<JoinHandle<()>>,
    },
}

/// Unified local media player supporting static images, pure-Rust HAP `.mov`, animated GIFs,
/// and hardware/FFmpeg-decoded video streams (`.mp4`, `.mov`, `.mkv`, `.webm`, `.avi`).
pub struct LocalMediaPlayer {
    metadata: MediaMetadata,
    kind: MediaKind,
    paused_local: bool,
    speed_local: f32,
    clip: LoadedMediaClip,
}

impl Drop for LoadedMediaClip {
    fn drop(&mut self) {
        if let LoadedMediaClip::StreamVideo {
            stop,
            child,
            reader_thread,
            ..
        } = self
        {
            stop.store(true, Ordering::SeqCst);
            if let Ok(mut guard) = child.lock()
                && let Some(mut proc) = guard.take()
            {
                let _ = proc.kill();
                let _ = proc.wait();
            }
            if let Some(handle) = reader_thread.take() {
                let _ = handle.join();
            }
        }
    }
}

impl LocalMediaPlayer {
    /// Opens a local image, HAP `.mov`, animated GIF, or FFmpeg-supported video file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path_ref = path.as_ref();
        if !path_ref.exists() {
            return Err(format!("media path does not exist: {}", path_ref.display()));
        }

        let ext = path_ref
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" => Self::open_static_image(path_ref, &ext),
            "gif" => Self::open_gif(path_ref),
            "mov" => {
                // Check if this `.mov` uses a HAP codec; if so, decode purely in Rust with zero deps!
                if let Ok(track) = parse_mov_hap_file(path_ref) {
                    return Self::open_hap_mov(path_ref, track);
                }
                Self::open_ffmpeg_stream(path_ref)
            }
            "mp4" | "mkv" | "webm" | "avi" | "m4v" => Self::open_ffmpeg_stream(path_ref),
            _ => {
                // Probe as image first, otherwise fall back to FFmpeg stream
                if Self::open_static_image(path_ref, &ext).is_ok() {
                    return Self::open_static_image(path_ref, &ext);
                }
                Self::open_ffmpeg_stream(path_ref)
            }
        }
    }

    fn open_static_image(path: &Path, ext: &str) -> Result<Self, String> {
        let img = image::open(path)
            .map_err(|e| format!("failed to decode image {}: {e}", path.display()))?;
        let (orig_w, orig_h) = img.dimensions();
        let (fit_w, fit_h) = fit_within_max(orig_w, orig_h, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
        let resized = if fit_w != orig_w || fit_h != orig_h {
            img.resize_exact(fit_w, fit_h, FilterType::Triangle)
        } else {
            img
        };
        let rgba = resized.to_rgba8();
        let bgra = Arc::new(rgba_to_bgra(&rgba));
        let thumb_bgra = Arc::new(render_thumbnail_256x144(&resized));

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
            paused_local: false,
            speed_local: 1.0,
            clip: LoadedMediaClip::StaticImage {
                width: fit_w,
                height: fit_h,
                bgra,
                thumbnail: thumb_bgra,
            },
        })
    }

    fn open_gif(path: &Path) -> Result<Self, String> {
        let file = File::open(path)
            .map_err(|e| format!("failed to open gif {}: {e}", path.display()))?;
        let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
            .map_err(|e| format!("failed to decode gif {}: {e}", path.display()))?;
        let raw_frames = decoder
            .into_frames()
            .collect_frames()
            .map_err(|e| format!("failed to collect gif frames {}: {e}", path.display()))?;

        if raw_frames.is_empty() {
            return Err(format!("gif contains zero frames: {}", path.display()));
        }

        if raw_frames.len() == 1 {
            let dyn_img = DynamicImage::ImageRgba8(raw_frames.into_iter().next().unwrap().into_buffer());
            let (orig_w, orig_h) = dyn_img.dimensions();
            let (fit_w, fit_h) = fit_within_max(orig_w, orig_h, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
            let resized = if fit_w != orig_w || fit_h != orig_h {
                dyn_img.resize_exact(fit_w, fit_h, FilterType::Triangle)
            } else {
                dyn_img
            };
            let bgra = Arc::new(rgba_to_bgra(&resized.to_rgba8()));
            let thumb = Arc::new(render_thumbnail_256x144(&resized));
            return Ok(Self {
                metadata: MediaMetadata {
                    path: path.display().to_string(),
                    codec: "GIF".to_owned(),
                    width: fit_w,
                    height: fit_h,
                    fps: 0.0,
                    duration_sec: 0.0,
                    is_animated: false,
                },
                kind: MediaKind::Image,
                paused_local: false,
                speed_local: 1.0,
                clip: LoadedMediaClip::StaticImage {
                    width: fit_w,
                    height: fit_h,
                    bgra,
                    thumbnail: thumb,
                },
            });
        }

        let mut total_dur = Duration::ZERO;
        let mut first_dyn: Option<DynamicImage> = None;
        let mut frames = Vec::with_capacity(raw_frames.len());
        let mut out_w = 1u32;
        let mut out_h = 1u32;

        for (i, frame) in raw_frames.into_iter().enumerate() {
            let (num, den) = frame.delay().numer_denom_ms();
            let delay_ms = num.checked_div(den).unwrap_or(33).max(16);
            let dur = Duration::from_millis(delay_ms as u64);
            total_dur += dur;
            let dyn_img = DynamicImage::ImageRgba8(frame.into_buffer());
            let (ow, oh) = dyn_img.dimensions();
            let (fw, fh) = fit_within_max(ow, oh, MAX_DECODE_WIDTH, MAX_DECODE_HEIGHT);
            let resized = if fw != ow || fh != oh {
                dyn_img.resize_exact(fw, fh, FilterType::Triangle)
            } else {
                dyn_img
            };
            if i == 0 {
                out_w = fw;
                out_h = fh;
                first_dyn = Some(resized.clone());
            }
            let bgra = Arc::new(rgba_to_bgra(&resized.to_rgba8()));
            frames.push((fw, fh, bgra, dur));
        }

        let thumb = Arc::new(render_thumbnail_256x144(
            first_dyn.as_ref().expect("non-empty gif"),
        ));
        let fps = if total_dur.as_secs_f32() > 0.0 {
            (frames.len() as f32 / total_dur.as_secs_f32()).clamp(1.0, 120.0)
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
            paused_local: false,
            speed_local: 1.0,
            clip: LoadedMediaClip::AnimatedFrames {
                frames,
                thumbnail: thumb,
                cursor_idx: 0,
                last_advance: Instant::now(),
                delivered_initial: false,
            },
        })
    }

    fn open_hap_mov(path: &Path, track: HapMovTrack) -> Result<Self, String> {
        if track.samples.is_empty() {
            return Err("HAP .mov track contains zero video samples".to_owned());
        }
        let mut file = File::open(path)
            .map_err(|e| format!("failed to reopen HAP .mov {}: {e}", path.display()))?;
        let first_sample = &track.samples[0];
        let mut raw = vec![0u8; first_sample.size as usize];
        file.seek(SeekFrom::Start(first_sample.offset))
            .map_err(|e| format!("failed to seek HAP sample 0: {e}"))?;
        file.read_exact(&mut raw)
            .map_err(|e| format!("failed to read HAP sample 0: {e}"))?;

        let first_bgra = decode_hap_frame(&raw, track.width, track.height)?;
        let rgba_first = bgra_to_rgba(&first_bgra);
        let dyn_first = DynamicImage::ImageRgba8(
            RgbaImage::from_raw(track.width, track.height, rgba_first)
                .ok_or_else(|| "invalid HAP decoded frame dimensions".to_owned())?,
        );
        let thumb = Arc::new(render_thumbnail_256x144(&dyn_first));

        let metadata = MediaMetadata {
            path: path.display().to_string(),
            codec: track.codec.clone(),
            width: track.width,
            height: track.height,
            fps: track.fps,
            duration_sec: track.duration_sec,
            is_animated: track.samples.len() > 1,
        };

        Ok(Self {
            metadata,
            kind: MediaKind::HapMov,
            paused_local: false,
            speed_local: 1.0,
            clip: LoadedMediaClip::HapVideo {
                track,
                file_path: path.to_path_buf(),
                thumbnail: thumb,
                first_frame: Arc::new(first_bgra),
                cursor_idx: 0,
                last_advance: Instant::now(),
                delivered_initial: false,
            },
        })
    }

    fn open_ffmpeg_stream(path: &Path) -> Result<Self, String> {
        let probed = probe_media_metadata(path).unwrap_or_else(|_| MediaMetadata {
            path: path.display().to_string(),
            codec: "video".to_owned(),
            width: 640,
            height: 360,
            fps: 30.0,
            duration_sec: 0.0,
            is_animated: true,
        });

        let (out_w, out_h) = fit_even_within_max(
            probed.width.max(2),
            probed.height.max(2),
            MAX_DECODE_WIDTH,
            MAX_DECODE_HEIGHT,
        );

        let thumb = extract_ffmpeg_thumbnail(path).ok().map(Arc::new);

        let mut cmd = new_background_command("ffmpeg");
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-stream_loop",
            "-1",
            "-i",
        ])
        .arg(path)
        .args([
            "-an",
            "-sn",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-vf",
            &format!("scale={out_w}:{out_h}:flags=bilinear"),
            "-r",
            "30",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        let mut child_proc = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn ffmpeg for {}: {e}", path.display()))?;

        let stdout = child_proc
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg stdout pipe unavailable".to_owned())?;

        let latest = Arc::new(Mutex::new(None));
        let paused = Arc::new(AtomicBool::new(false));
        let speed_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let stop = Arc::new(AtomicBool::new(false));
        let child_arc = Arc::new(Mutex::new(Some(child_proc)));

        let latest_bg = Arc::clone(&latest);
        let paused_bg = Arc::clone(&paused);
        let speed_bg = Arc::clone(&speed_bits);
        let stop_bg = Arc::clone(&stop);

        let frame_bytes = (out_w as usize) * (out_h as usize) * 4;
        let base_fps = 30.0f32;

        let reader_thread = thread::spawn(move || {
            let mut reader = BufReader::with_capacity(frame_bytes.min(1024 * 1024) * 2, stdout);
            let mut seq = 0u64;
            let mut last_frame_time = Instant::now();
            loop {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                while paused_bg.load(Ordering::Relaxed) && !stop_bg.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(12));
                    last_frame_time = Instant::now();
                }
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }

                let mut buf = vec![0u8; frame_bytes];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }

                seq = seq.wrapping_add(1);
                if let Ok(mut guard) = latest_bg.lock() {
                    *guard = Some(LatestVideoFrame {
                        width: out_w,
                        height: out_h,
                        bgra: Arc::new(buf),
                        frame_index: seq,
                    });
                }

                let speed = f32::from_bits(speed_bg.load(Ordering::Relaxed)).clamp(0.1, 8.0);
                let target_dt = Duration::from_secs_f32(1.0 / (base_fps * speed));
                let elapsed = last_frame_time.elapsed();
                if elapsed < target_dt {
                    thread::sleep(target_dt - elapsed);
                }
                last_frame_time = Instant::now();
            }
        });

        let metadata = MediaMetadata {
            path: path.display().to_string(),
            codec: probed.codec,
            width: out_w,
            height: out_h,
            fps: if probed.fps > 0.0 { probed.fps } else { 30.0 },
            duration_sec: probed.duration_sec,
            is_animated: true,
        };

        Ok(Self {
            metadata,
            kind: MediaKind::VideoStream,
            paused_local: false,
            speed_local: 1.0,
            clip: LoadedMediaClip::StreamVideo {
                latest,
                thumbnail: thumb,
                last_seen_seq: 0,
                paused,
                speed_bits,
                stop,
                child: child_arc,
                reader_thread: Some(reader_thread),
            },
        })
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
            LoadedMediaClip::HapVideo { thumbnail, .. } => {
                Some((THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(thumbnail)))
            }
            LoadedMediaClip::AnimatedFrames { thumbnail, .. } => {
                Some((THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(thumbnail)))
            }
            LoadedMediaClip::StreamVideo { thumbnail, .. } => thumbnail
                .as_ref()
                .map(|t| (THUMB_WIDTH, THUMB_HEIGHT, Arc::clone(t))),
        }
    }

    /// Pauses playback (for animated/video clips).
    pub fn pause(&mut self) {
        self.paused_local = true;
        if let LoadedMediaClip::StreamVideo { paused, .. } = &self.clip {
            paused.store(true, Ordering::SeqCst);
        }
    }

    /// Resumes playback (for animated/video clips).
    pub fn resume(&mut self) {
        self.paused_local = false;
        match &mut self.clip {
            LoadedMediaClip::StreamVideo { paused, .. } => {
                paused.store(false, Ordering::SeqCst);
            }
            LoadedMediaClip::HapVideo { last_advance, .. }
            | LoadedMediaClip::AnimatedFrames { last_advance, .. } => {
                *last_advance = Instant::now();
            }
            LoadedMediaClip::StaticImage { .. } => {}
        }
    }

    /// Returns whether playback is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused_local
    }

    /// Sets playback speed multiplier (clamped to `0.1..=8.0`).
    pub fn set_speed(&mut self, speed: f32) {
        let s = speed.clamp(0.1, 8.0);
        self.speed_local = s;
        if let LoadedMediaClip::StreamVideo { speed_bits, .. } = &self.clip {
            speed_bits.store(s.to_bits(), Ordering::SeqCst);
        }
    }

    /// Returns current playback speed multiplier.
    pub fn speed(&self) -> f32 {
        self.speed_local
    }

    /// Polls the latest BGRA8 frame if a new frame is ready (or returns initial frame on first poll).
    pub fn poll_latest_frame(&mut self) -> Option<(u32, u32, Arc<Vec<u8>>)> {
        let speed = self.speed_local.clamp(0.1, 8.0);
        let paused = self.paused_local;

        match &mut self.clip {
            LoadedMediaClip::StaticImage {
                width,
                height,
                bgra,
                ..
            } => Some((*width, *height, Arc::clone(bgra))),
            LoadedMediaClip::HapVideo {
                track,
                file_path,
                first_frame,
                cursor_idx,
                last_advance,
                delivered_initial,
                ..
            } => {
                if !*delivered_initial {
                    *delivered_initial = true;
                    *last_advance = Instant::now();
                    return Some((track.width, track.height, Arc::clone(first_frame)));
                }
                if paused || track.samples.len() <= 1 {
                    return None;
                }
                let sample_dur = track.samples[*cursor_idx].duration_sec.max(1.0 / 120.0);
                let step_dur = Duration::from_secs_f32(sample_dur / speed);
                if last_advance.elapsed() < step_dur {
                    return None;
                }
                *last_advance = Instant::now();
                *cursor_idx = (*cursor_idx + 1) % track.samples.len();
                let sample = &track.samples[*cursor_idx];
                let mut file = File::open(file_path).ok()?;
                file.seek(SeekFrom::Start(sample.offset)).ok()?;
                let mut raw = vec![0u8; sample.size as usize];
                file.read_exact(&mut raw).ok()?;
                let bgra = decode_hap_frame(&raw, track.width, track.height).ok()?;
                Some((track.width, track.height, Arc::new(bgra)))
            }
            LoadedMediaClip::AnimatedFrames {
                frames,
                cursor_idx,
                last_advance,
                delivered_initial,
                ..
            } => {
                if frames.is_empty() {
                    return None;
                }
                if !*delivered_initial {
                    *delivered_initial = true;
                    *last_advance = Instant::now();
                    let (w, h, ref buf, _) = frames[0];
                    return Some((w, h, Arc::clone(buf)));
                }
                if paused || frames.len() <= 1 {
                    return None;
                }
                let frame_dur = frames[*cursor_idx].3;
                let step_dur = Duration::from_secs_f32((frame_dur.as_secs_f32() / speed).max(0.004));
                if last_advance.elapsed() < step_dur {
                    return None;
                }
                *last_advance = Instant::now();
                *cursor_idx = (*cursor_idx + 1) % frames.len();
                let (w, h, ref buf, _) = frames[*cursor_idx];
                Some((w, h, Arc::clone(buf)))
            }
            LoadedMediaClip::StreamVideo {
                latest,
                last_seen_seq,
                ..
            } => {
                let guard = latest.lock().ok()?;
                let frame = guard.as_ref()?;
                if frame.frame_index == *last_seen_seq {
                    return None;
                }
                *last_seen_seq = frame.frame_index;
                Some((frame.width, frame.height, Arc::clone(&frame.bgra)))
            }
        }
    }
}

fn new_background_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Probes video stream metadata via `ffprobe` (gracefully returning an error if unavailable).
pub fn probe_media_metadata(path: impl AsRef<Path>) -> Result<MediaMetadata, String> {
    let path_ref = path.as_ref();
    let output = new_background_command("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,r_frame_rate,duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path_ref)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to invoke ffprobe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffprobe failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut codec = String::new();
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 30.0f32;
    let mut duration_sec = 0.0f32;

    for line in stdout.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let val = v.trim();
        match k.trim() {
            "codec_name" => codec = val.to_owned(),
            "width" => width = val.parse::<u32>().unwrap_or(0),
            "height" => height = val.parse::<u32>().unwrap_or(0),
            "r_frame_rate" => {
                if let Some((n, d)) = val.split_once('/') {
                    let num = n.parse::<f32>().unwrap_or(30.0);
                    let den = d.parse::<f32>().unwrap_or(1.0);
                    if den > 0.0 && num > 0.0 {
                        fps = num / den;
                    }
                } else if let Ok(v) = val.parse::<f32>()
                    && v > 0.0
                {
                    fps = v;
                }
            }
            "duration" => {
                if let Ok(d) = val.parse::<f32>()
                    && d.is_finite()
                    && d >= 0.0
                {
                    duration_sec = d;
                }
            }
            _ => {}
        }
    }

    if width == 0 || height == 0 {
        return Err("ffprobe returned no valid video stream dimensions".to_owned());
    }

    Ok(MediaMetadata {
        path: path_ref.display().to_string(),
        codec: if codec.is_empty() {
            "unknown".to_owned()
        } else {
            codec
        },
        width,
        height,
        fps,
        duration_sec,
        is_animated: true,
    })
}

fn extract_ffmpeg_thumbnail(path: &Path) -> Result<Vec<u8>, String> {
    let output = new_background_command("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-vf",
            "scale=256:144:force_original_aspect_ratio=decrease,pad=256:144:(ow-iw)/2:(oh-ih)/2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("ffmpeg thumbnail invoke failed: {e}"))?;

    let expected = (THUMB_WIDTH as usize) * (THUMB_HEIGHT as usize) * 4;
    if !output.status.success() || output.stdout.len() < expected {
        return Err("ffmpeg thumbnail decode produced insufficient bytes".to_owned());
    }
    Ok(output.stdout[..expected].to_vec())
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

fn rgba_to_bgra(rgba: &RgbaImage) -> Vec<u8> {
    let raw = rgba.as_raw();
    let mut bgra = Vec::with_capacity(raw.len());
    for px in raw.as_chunks::<4>().0 {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    bgra
}

fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.as_chunks::<4>().0 {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(px[3]);
    }
    rgba
}

fn render_thumbnail_256x144(img: &DynamicImage) -> Vec<u8> {
    let (ow, oh) = img.dimensions();
    let (fw, fh) = fit_within_max(ow, oh, THUMB_WIDTH, THUMB_HEIGHT);
    let fitted = if fw != ow || fh != oh {
        img.resize_exact(fw, fh, FilterType::Triangle)
    } else {
        img.clone()
    };
    let fitted_rgba = fitted.to_rgba8();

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
    if width == 0 || height == 0 {
        return Err("HAP frame dimensions must be non-zero".to_owned());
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
            let decompressed = snappy_decompress(payload)?;
            decode_dxt_blocks(format, &decompressed, width, height)
        }
        // Complex / multi-chunk HAP v2 container (0xC0..0xCF)
        0xC0 => decode_complex_hap_section(format, payload, width, height),
        _ => Err(format!("unsupported HAP section type: 0x{section_type:02X}")),
    }
}

fn decode_complex_hap_section(
    format: u8,
    payload: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    // Parse sub-sections inside the decode-instructions / chunked container:
    // 0x01 = chunk second-stage compressor table, 0x02 = chunk sizes, 0x03 = chunk offsets,
    // remaining bytes after decode instructions (0x01) = concatenated compressed/raw chunks.
    let mut cursor = 0usize;
    let mut compressors: Vec<u8> = Vec::new();
    let mut chunk_sizes: Vec<usize> = Vec::new();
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
                            compressors.extend_from_slice(ipayload);
                        }
                        0x03 => {
                            for c in ipayload.as_chunks::<4>().0 {
                                chunk_sizes.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize);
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
    let mut combined = Vec::new();

    if chunk_sizes.len() == compressors.len() {
        let mut off = 0usize;
        for (&comp, &sz) in compressors.iter().zip(chunk_sizes.iter()) {
            let end = off
                .checked_add(sz)
                .ok_or_else(|| "HAP chunk size overflow".to_owned())?;
            if end > chunk_data.len() {
                return Err("HAP chunked data truncated".to_owned());
            }
            let slice = &chunk_data[off..end];
            match comp {
                0x0A => combined.extend_from_slice(slice),
                0x0B => combined.extend_from_slice(&snappy_decompress(slice)?),
                _ => return Err(format!("unsupported HAP chunk compressor 0x{comp:02X}")),
            }
            off = end;
        }
    } else if compressors.len() == 1 {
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
            Ok(decode_bc1_to_bgra(blocks, width, height, bx_count, by_count))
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
                blocks,
                width,
                height,
                bx_count,
                by_count,
                is_ycocg,
            ))
        }
        _ => Err(format!("unsupported HAP pixel format nibble: 0x{format_nibble:02X}")),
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
                    alphas[i + 1] = (((7 - i as u16) * (a0 as u16) + (i as u16) * (a1 as u16)) / 7) as u8;
                }
            } else {
                for i in 1..=4 {
                    alphas[i + 1] = (((5 - i as u16) * (a0 as u16) + (i as u16) * (a1 as u16)) / 5) as u8;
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

    if uncompressed_len > 64 * 1024 * 1024 {
        return Err("snappy uncompressed length exceeds 64 MiB limit".to_owned());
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
                    v + 1
                };
                if pos + lit_len > input.len() {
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
                snappy_copy_back(&mut out, offset, copy_len)?;
            }
            2 => {
                // Copy with 2-byte LE offset
                if pos + 2 > input.len() {
                    return Err("snappy 2-byte copy offset truncated".to_owned());
                }
                let copy_len = ((tag >> 2) + 1) as usize;
                let offset = u16::from_le_bytes([input[pos], input[pos + 1]]) as usize;
                pos += 2;
                snappy_copy_back(&mut out, offset, copy_len)?;
            }
            _ => {
                // Copy with 4-byte LE offset
                if pos + 4 > input.len() {
                    return Err("snappy 4-byte copy offset truncated".to_owned());
                }
                let copy_len = ((tag >> 2) + 1) as usize;
                let offset =
                    u32::from_le_bytes([input[pos], input[pos + 1], input[pos + 2], input[pos + 3]])
                        as usize;
                pos += 4;
                snappy_copy_back(&mut out, offset, copy_len)?;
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

fn snappy_copy_back(out: &mut Vec<u8>, offset: usize, copy_len: usize) -> Result<(), String> {
    if offset == 0 || offset > out.len() {
        return Err(format!(
            "snappy invalid back-reference offset {offset} at output len {}",
            out.len()
        ));
    }
    let start = out.len() - offset;
    for i in 0..copy_len {
        let b = out[start + i];
        out.push(b);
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
        if atom_size < hdr_size || offset + atom_size > file_len {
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
            return parse_moov_hap_payload(&moov);
        }
        offset += atom_size;
    }

    Err("QuickTime moov atom not found".to_owned())
}

/// Parses an in-memory QuickTime `.mov` byte slice for a HAP video track (`moov` + sample table).
pub fn parse_mov_hap_track(data: &[u8]) -> Result<HapMovTrack, String> {
    for (ty, payload) in iter_atoms(data) {
        if &ty == b"moov" {
            return parse_moov_hap_payload(payload);
        }
    }
    Err("QuickTime moov atom not found".to_owned())
}

fn iter_atoms(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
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
        if atom_size < hdr_size || pos + atom_size > data.len() {
            break;
        }
        out.push((ty, &data[pos + hdr_size..pos + atom_size]));
        pos += atom_size;
    }
    out
}

fn parse_moov_hap_payload(moov: &[u8]) -> Result<HapMovTrack, String> {
    for (ty, trak) in iter_atoms(moov) {
        if &ty != b"trak" {
            continue;
        }
        if let Ok(track) = parse_trak_hap(trak) {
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

    for (ty, p) in iter_atoms(stbl) {
        match &ty {
            b"stsd" if p.len() >= 16 => {
                // FullBox: 4B version/flags + 4B entry_count + sample entry
                let entry_size = u32::from_be_bytes([p[8], p[9], p[10], p[11]]) as usize;
                let fourcc = [p[12], p[13], p[14], p[15]];
                if matches!(&fourcc, b"Hap1" | b"Hap5" | b"HapY" | b"HapM" | b"HapA")
                    && p.len() >= 8 + entry_size.min(44)
                    && p.len() >= 44
                {
                    codec_fourcc = Some(fourcc);
                    width = u16::from_be_bytes([p[40], p[41]]) as u32;
                    height = u16::from_be_bytes([p[42], p[43]]) as u32;
                }
            }
            b"stts" if p.len() >= 8 => {
                let count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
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
                for i in 0..count {
                    let off = 8 + i * 12;
                    if off + 12 > p.len() {
                        break;
                    }
                    let first_chunk = u32::from_be_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]);
                    let spc = u32::from_be_bytes([p[off + 4], p[off + 5], p[off + 6], p[off + 7]]);
                    stsc_runs.push((first_chunk, spc));
                }
            }
            b"stsz" if p.len() >= 12 => {
                let uniform_sample_size = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                let count = u32::from_be_bytes([p[8], p[9], p[10], p[11]]) as usize;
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
    if width == 0 || height == 0 || sample_sizes.is_empty() || chunk_offsets.is_empty() {
        return Err("HAP track has incomplete sample table".to_owned());
    }

    // Expand sample durations from stts
    let mut durations = Vec::with_capacity(sample_sizes.len());
    for (sc, sd) in &stts_runs {
        for _ in 0..*sc {
            durations.push((*sd as f32) / (timescale as f32));
        }
    }
    let default_dur = durations.first().copied().unwrap_or(1.0 / 30.0);

    // Map samples to file offsets using stsc + stco/co64
    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut sample_idx = 0usize;
    let total_chunks = chunk_offsets.len();

    for (chunk_idx, &chunk_base) in chunk_offsets.iter().enumerate() {
        let chunk_num = (chunk_idx + 1) as u32;
        let spc = stsc_runs
            .iter()
            .rev()
            .find(|(first_c, _)| *first_c <= chunk_num)
            .map(|(_, s)| *s)
            .unwrap_or(1);

        let mut cursor = chunk_base;
        for _ in 0..spc {
            if sample_idx >= sample_sizes.len() {
                break;
            }
            let sz = sample_sizes[sample_idx];
            let dur = durations.get(sample_idx).copied().unwrap_or(default_dur);
            samples.push(MovSampleEntry {
                offset: cursor,
                size: sz,
                duration_sec: dur,
            });
            cursor += sz as u64;
            sample_idx += 1;
        }
        if chunk_idx + 1 == total_chunks && sample_idx < sample_sizes.len() {
            // If stsc omitted trailing entries, continue reading remaining samples sequentially
            while sample_idx < sample_sizes.len() {
                let sz = sample_sizes[sample_idx];
                let dur = durations.get(sample_idx).copied().unwrap_or(default_dur);
                samples.push(MovSampleEntry {
                    offset: cursor,
                    size: sz,
                    duration_sec: dur,
                });
                cursor += sz as u64;
                sample_idx += 1;
            }
        }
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
            mdhd[16..20].copy_from_slice(&20u32.to_be_bytes());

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

            let mut stts = vec![0u8; 16];
            stts[4..8].copy_from_slice(&1u32.to_be_bytes());
            stts[8..12].copy_from_slice(&1u32.to_be_bytes());
            stts[12..16].copy_from_slice(&20u32.to_be_bytes());

            let mut stsc = vec![0u8; 20];
            stsc[4..8].copy_from_slice(&1u32.to_be_bytes());
            stsc[8..12].copy_from_slice(&1u32.to_be_bytes());
            stsc[12..16].copy_from_slice(&1u32.to_be_bytes());
            stsc[16..20].copy_from_slice(&1u32.to_be_bytes());

            let mut stsz = vec![0u8; 16];
            stsz[8..12].copy_from_slice(&1u32.to_be_bytes());
            stsz[12..16].copy_from_slice(&(hap_chunk.len() as u32).to_be_bytes());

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
        let mdat = atom(b"mdat", hap_chunk);
        let sample_offset = (ftyp.len() + 8) as u32;
        let moov = make_moov(sample_offset);

        let mut file = Vec::new();
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&mdat);
        file.extend_from_slice(&moov);
        file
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
    fn mov_hap_reader_opens_and_decodes_synthetic_mov_file() {
        let mut blocks = Vec::new();
        // 8x8 = 4 blocks of 4x4 pure blue DXT1 (0x001F)
        for _ in 0..4 {
            blocks.extend_from_slice(&[0x1F, 0x00, 0x00, 0x00, 0, 0, 0, 0]);
        }
        let chunk = make_hap_section(0xBB, &encode_snappy_literal(&blocks));
        let mov_bytes = build_synthetic_hap_mov(8, 8, &chunk);

        let dir = std::env::temp_dir().join("voidcast_hap_test");
        let _ = fs::create_dir_all(&dir);
        let mov_path = dir.join("test_hap1.mov");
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

        let _ = fs::remove_file(&mov_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn static_png_decodes_resizes_and_produces_thumbnail() {
        let dir = std::env::temp_dir().join("voidcast_png_test");
        let _ = fs::create_dir_all(&dir);
        let png_path = dir.join("test_frame.png");

        let mut img = RgbaImage::new(64, 32);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([240, 80, 32, 255]); // orange-red RGBA
        }
        img.save(&png_path).unwrap();

        let mut player = LocalMediaPlayer::open(&png_path).unwrap();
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

        let _ = fs::remove_file(&png_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn animated_gif_decodes_and_steps_multiple_frames() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame};

        let dir = std::env::temp_dir().join("voidcast_gif_test");
        let _ = fs::create_dir_all(&dir);
        let gif_path = dir.join("test_anim.gif");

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
            enc.encode_frame(Frame::from_parts(img1, 0, 0, Delay::from_numer_denom_ms(20, 1)))
                .unwrap();
            enc.encode_frame(Frame::from_parts(img2, 0, 0, Delay::from_numer_denom_ms(20, 1)))
                .unwrap();
        }

        let mut player = LocalMediaPlayer::open(&gif_path).unwrap();
        assert_eq!(player.kind(), MediaKind::VideoStream);
        assert!(player.metadata().is_animated);
        assert_eq!(player.metadata().codec, "GIF");

        let (w1, h1, f1) = player.poll_latest_frame().unwrap();
        assert_eq!((w1, h1), (32, 32));
        thread::sleep(Duration::from_millis(30));
        let (w2, h2, f2) = player.poll_latest_frame().unwrap();
        assert_eq!((w2, h2), (32, 32));
        assert_ne!(f1, f2, "animated GIF must advance to second distinct frame");

        let _ = fs::remove_file(&gif_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn ffmpeg_end_to_end_video_decode_when_video_ffmpeg_available() {
        // Probe if `ffmpeg` on PATH actually supports `testsrc2` + an H.264/MPEG4/MJPEG encoder
        let filters_ok = new_background_command("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("testsrc2"));
        if !filters_ok {
            eprintln!("[media::tests] skipping live ffmpeg testsrc2 mp4 test (full video ffmpeg not on PATH)");
            return;
        }

        let dir = std::env::temp_dir().join("voidcast_ffmpeg_test");
        let _ = fs::create_dir_all(&dir);
        let mp4_path = dir.join("testsrc.mp4");

        let gen_out = new_background_command("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=256x144:rate=30",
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
            let _ = fs::remove_file(&mp4_path);
            let _ = fs::remove_dir(&dir);
            return;
        }

        let mut player = LocalMediaPlayer::open(&mp4_path).unwrap();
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
        assert!(bgra.as_chunks::<4>().0.iter().any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0));

        player.pause();
        assert!(player.is_paused());
        player.resume();
        player.set_speed(2.0);
        drop(player);

        let _ = fs::remove_file(&mp4_path);
        let _ = fs::remove_dir(&dir);
    }
}
