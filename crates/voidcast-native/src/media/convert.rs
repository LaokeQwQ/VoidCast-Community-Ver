//! Synchronous FFmpeg conversion for a worker thread. Each job owns a single
//! child, a bounded progress channel and a private file on the output volume.

use super::{
    ERR_LIMIT, MediaMetadata, background_command, capture_tool, check_cancel, drain_tail,
    local_file, local_input, media_tool, new_background_command, probe_local, spawn_tool,
    valid_dimensions,
};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Dxv,
    Hap,
    HapAlpha,
    HapQ,
    ProRes422,
    ProRes4444,
    H264,
}

impl Profile {
    pub const ALL: [Self; 7] = [
        Self::Dxv,
        Self::Hap,
        Self::HapAlpha,
        Self::HapQ,
        Self::ProRes422,
        Self::ProRes4444,
        Self::H264,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dxv => "DXV · DXT1",
            Self::Hap => "Hap",
            Self::HapAlpha => "Hap Alpha",
            Self::HapQ => "Hap Q",
            Self::ProRes422 => "ProRes 422 HQ",
            Self::ProRes4444 => "ProRes 4444",
            Self::H264 => "H.264",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Dxv => "dxv",
            Self::Hap => "hap",
            Self::HapAlpha => "hap-alpha",
            Self::HapQ => "hap-q",
            Self::ProRes422 => "prores422",
            Self::ProRes4444 => "prores4444",
            Self::H264 => "h264",
        }
    }

    pub fn extension(self) -> &'static str {
        if self == Self::H264 { "mp4" } else { "mov" }
    }

    pub fn output_path(self, input: &Path) -> PathBuf {
        input.with_extension(format!("{}.{}", self.slug(), self.extension()))
    }

    pub fn supports_alpha(self) -> bool {
        matches!(self, Self::HapAlpha | Self::ProRes4444)
    }

    fn encoder(self) -> &'static str {
        match self {
            Self::Dxv => "dxv",
            Self::Hap | Self::HapAlpha | Self::HapQ => "hap",
            Self::ProRes422 | Self::ProRes4444 => "prores_ks",
            Self::H264 => "libx264",
        }
    }

    fn codec(self) -> (&'static str, &'static str) {
        match self {
            Self::Dxv => ("dxv", "DXD3"),
            Self::Hap => ("hap", "Hap1"),
            Self::HapAlpha => ("hap", "Hap5"),
            Self::HapQ => ("hap", "HapY"),
            Self::ProRes422 => ("prores", "apch"),
            Self::ProRes4444 => ("prores", "ap4h"),
            Self::H264 => ("h264", "avc1"),
        }
    }

    fn encode_args(self, cmd: &mut Command) {
        cmd.args(["-c:v", self.encoder(), "-threads:v", "4"]);
        match self {
            Self::Dxv => cmd.args(["-pix_fmt", "rgba", "-format", "dxt1"]),
            Self::Hap | Self::HapAlpha | Self::HapQ => {
                let flavor = match self {
                    Self::HapAlpha => "hap_alpha",
                    Self::HapQ => "hap_q",
                    _ => "hap",
                };
                cmd.args([
                    "-pix_fmt",
                    "rgba",
                    "-format",
                    flavor,
                    "-chunks",
                    "4",
                    "-compressor",
                    "snappy",
                ])
            }
            Self::ProRes422 => cmd.args(["-pix_fmt", "yuv422p10le", "-profile:v", "3"]),
            Self::ProRes4444 => cmd.args([
                "-pix_fmt",
                "yuva444p10le",
                "-profile:v",
                "4",
                "-alpha_bits",
                "16",
            ]),
            Self::H264 => cmd.args([
                "-pix_fmt",
                "yuv420p",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-g",
                "30",
                "-movflags",
                "+faststart",
            ]),
        };
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub profile: Profile,
    /// Cap the display height while preserving aspect ratio. Never upscale.
    pub max_height: Option<u32>,
    /// None preserves source cadence. Some(n) requests a constant frame rate.
    pub fps: Option<u32>,
    /// Include the first audio stream, if present.
    pub audio: bool,
    /// Optional source in point in seconds. The value is applied before decoding.
    pub trim_in_sec: Option<f32>,
    /// Optional source out point in seconds. The frame at this position is excluded.
    pub trim_out_sec: Option<f32>,
}

impl Options {
    fn validate(self, output: &Path) -> Result<(), String> {
        if output
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case(self.profile.extension()))
        {
            return Err(format!(
                "{} requires a .{} destination",
                self.profile.label(),
                self.profile.extension()
            ));
        }
        if self.fps.is_some_and(|fps| !(1..=240).contains(&fps)) {
            return Err("frame rate must be 1..240".into());
        }
        if self.max_height.is_some_and(|h| !(4..=8192).contains(&h)) {
            return Err("maximum height must be 4..8192".into());
        }
        Ok(())
    }

    fn dimensions(self, input: &MediaMetadata) -> Result<(u32, u32), String> {
        let unit = match self.profile {
            Profile::Dxv | Profile::Hap | Profile::HapAlpha | Profile::HapQ => 4,
            _ => 2,
        };
        let h = input.height.min(self.max_height.unwrap_or(input.height));
        let w = (f64::from(input.width) * f64::from(h) / f64::from(input.height)).round() as u32;
        let align = |x: u32| x - x % unit;
        let dims = (align(w), align(h));
        if !valid_dimensions(dims.0, dims.1) {
            return Err(format!(
                "output is too small to align to {unit}-pixel blocks"
            ));
        }
        Ok(dims)
    }

    fn trim_range(self, duration_sec: f32) -> Result<(f32, Option<f32>, f32), String> {
        let start = self.trim_in_sec.unwrap_or(0.0);
        let end = self.trim_out_sec;
        if !start.is_finite() || start < 0.0 {
            return Err("in point must be a finite value >= 0".into());
        }
        if end.is_some_and(|value| !value.is_finite() || value <= start) {
            return Err("out point must be greater than the in point".into());
        }
        if duration_sec > 0.0 && start >= duration_sec {
            return Err("in point is past the end of the source".into());
        }
        let end = end.map(|value| {
            if duration_sec > 0.0 { value.min(duration_sec) } else { value }
        });
        let length = end.map_or_else(
            || (duration_sec - start).max(0.0),
            |value| (value - start).max(0.001),
        );
        Ok((start, end, length))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    /// A value of 1.0 is emitted only after verification and publication.
    pub fraction: Option<f32>,
    pub frame: u64,
    pub seconds: f32,
}

fn read_progress(pipe: impl Read, duration: f32, tx: mpsc::SyncSender<Progress>) {
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    let mut progress = Progress::default();
    loop {
        line.clear();
        // FFmpeg emits small key=value records. Never buffer an unbounded line.
        match reader.by_ref().take(1024).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(s) = std::str::from_utf8(&line) else {
            continue;
        };
        let Some((k, v)) = s.trim().split_once('=') else {
            continue;
        };
        match k {
            "frame" => progress.frame = v.trim().parse().unwrap_or(progress.frame),
            "out_time_us" => {
                if let Ok(us) = v.parse::<u64>() {
                    progress.seconds = us as f32 / 1_000_000.;
                    progress.fraction =
                        (duration > 0.).then(|| (progress.seconds / duration).min(0.999));
                }
            }
            "progress"
                if matches!(
                    tx.try_send(progress),
                    Err(mpsc::TrySendError::Disconnected(_))
                ) =>
            {
                break;
            }
            _ => {}
        }
    }
}

/// The primary encoder always wins ties. Optional secondary tools are
/// selected explicitly, never from directories referenced by an imported show.
fn profiles(cancel: &AtomicBool) -> Result<Vec<(Profile, PathBuf)>, String> {
    let primary = media_tool("ffmpeg");
    let fallback = std::env::var_os("VOIDCAST_FFMPEG_FALLBACK")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p != &primary && p.is_absolute() && p.is_file());
    let mut result = Vec::new();
    for path in std::iter::once(primary).chain(fallback) {
        let encoders = capture_tool(
            background_command(&path).args(["-hide_banner", "-encoders"]),
            cancel,
        )?;
        for p in Profile::ALL {
            if !result.iter().any(|(known, _)| *known == p)
                && encoders.lines().any(|line| {
                    let mut words = line.split_ascii_whitespace();
                    words.next().is_some_and(|flags| flags.starts_with('V'))
                        && words.next() == Some(p.encoder())
                })
            {
                result.push((p, path.clone()));
            }
        }
    }
    if result.is_empty() {
        return Err("FFmpeg cannot encode the requested video formats. Set VOIDCAST_FFMPEG_DIR to a video-enabled build".into());
    }
    Ok(result)
}

/// Query the selected FFmpeg builds, rather than assuming optional encoders.
pub fn available_profiles() -> Result<Vec<Profile>, String> {
    let cancel = AtomicBool::new(false);
    capture_tool(new_background_command("ffprobe").arg("-version"), &cancel)?;
    Ok(profiles(&cancel)?
        .into_iter()
        .map(|(profile, _)| profile)
        .collect())
}

fn run(
    cmd: &mut Command,
    duration: f32,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(Progress),
) -> Result<Progress, String> {
    check_cancel(cancel)?;
    let mut proc = spawn_tool(cmd)?;
    let stdout = proc.0.stdout.take().unwrap();
    let stderr = proc.0.stderr.take().unwrap();
    let err = thread::spawn(move || drain_tail(stderr, ERR_LIMIT));
    let (tx, rx) = mpsc::sync_channel(4);
    let stats = thread::spawn(move || read_progress(stdout, duration, tx));
    let mut last_progress = Instant::now();
    let mut progress = Progress::default();
    loop {
        check_cancel(cancel)?;
        for event in rx.try_iter() {
            if progress != event {
                last_progress = Instant::now();
            }
            progress = event;
            on_progress(progress);
        }
        if let Some(status) = proc.0.try_wait().map_err(|e| e.to_string())? {
            stats.join().map_err(|_| "FFmpeg progress reader stopped")?;
            let stderr = err.join().map_err(|_| "FFmpeg error reader stopped")?;
            if !status.success() {
                return Err(format!(
                    "FFmpeg ({status}): {}",
                    String::from_utf8_lossy(&stderr).trim()
                ));
            }
            // A short conversion can exit before the first poll.
            for event in rx.try_iter() {
                progress = event;
                on_progress(progress);
            }
            return Ok(progress);
        }
        if last_progress.elapsed() >= Duration::from_secs(180) {
            return Err("FFmpeg made no progress for three minutes".into());
        }
        thread::sleep(Duration::from_millis(30));
    }
}

/// Convert one local source. The callback runs on the calling thread.
/// The destination is never replaced, even if another writer wins the race.
pub fn transcode(
    input: &Path,
    output: &Path,
    options: Options,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(Progress),
) -> Result<MediaMetadata, String> {
    check_cancel(cancel)?;
    options.validate(output)?;
    let input = local_file(input)?;
    let output = std::path::absolute(output).map_err(|e| e.to_string())?;
    if output.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("destination already exists: {}", output.display()));
    }
    let parent = output.parent().ok_or("invalid destination directory")?;
    let (temp, mut meta, progress) =
        render_verified(&input, parent, options, cancel, &mut on_progress)?;
    check_cancel(cancel)?;
    temp.persist_noclobber(&output)
        .map_err(|e| format!("cannot publish {}: {e}", output.display()))?;
    meta.path = output.display().to_string();
    on_progress(Progress {
        fraction: Some(1.),
        ..progress
    });
    Ok(meta)
}

// Keep ownership of the sibling temporary file until the caller commits it.
// Dropping the TempPath cleans up failed or cancelled renders.
fn render_verified(
    input: &Path,
    parent: &Path,
    options: Options,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(Progress),
) -> Result<(tempfile::TempPath, MediaMetadata, Progress), String> {
    let profile = options.profile;
    let Some((_, encoder)) = profiles(cancel)?.into_iter().find(|(p, _)| *p == profile) else {
        return Err(format!(
            "{} requires FFmpeg encoder '{}'. Check VOIDCAST_FFMPEG_DIR",
            profile.label(),
            profile.encoder()
        ));
    };
    let source = probe_local(input, cancel)?.meta;
    let (trim_start, trim_end, trim_duration) = options.trim_range(source.duration_sec)?;
    let (width, height) = options.dimensions(&source)?;
    let temp = tempfile::Builder::new()
        .prefix(".voidcast-render-")
        .suffix(&format!(".partial.{}", profile.extension()))
        .tempfile_in(parent)
        .map_err(|e| format!("cannot create temporary output: {e}"))?
        .into_temp_path();
    let mut cmd = background_command(&encoder);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-xerror",
        "-progress",
        "pipe:1",
        "-threads",
        "3",
        "-filter_threads",
        "2",
    ]);
    if trim_start > 0.0 {
        cmd.args(["-ss", &format!("{trim_start:.3}")]);
    }
    local_input(&mut cmd, input);
    if trim_end.is_some() {
        cmd.args(["-t", &format!("{trim_duration:.3}")]);
    }
    cmd.args([
        "-map",
        "0:V:0",
        "-sn",
        "-dn",
        "-map_chapters",
        "-1",
        "-map_metadata",
        "-1",
    ]);
    if options.audio {
        cmd.args(["-map", "0:a:0?"]);
        if profile == Profile::H264 {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        } else {
            cmd.args(["-c:a", "pcm_s16le"]);
        }
    } else {
        cmd.arg("-an");
    }
    if (width, height) != (source.width, source.height) {
        cmd.args(["-vf", &format!("scale={width}:{height}:flags=lanczos")]);
    }
    if let Some(fps) = options.fps {
        cmd.args(["-r", &fps.to_string(), "-fps_mode", "cfr"]);
    } else {
        cmd.args(["-fps_mode", "passthrough"]);
    }
    profile.encode_args(&mut cmd);
    // Only the private staging file can be overwritten by FFmpeg.
    cmd.arg("-y").arg(&temp);
    let progress = run(&mut cmd, trim_duration, cancel, on_progress)?;
    let encoded = probe_local(&temp, cancel)?;
    let (codec, tag) = profile.codec();
    let meta = encoded.meta;
    if meta.codec != codec || encoded.fourcc != tag || (meta.width, meta.height) != (width, height)
    {
        return Err(format!(
            "output verification failed: {} {} {}x{} (expected {codec} {tag} {width}x{height})",
            meta.codec, encoded.fourcc, meta.width, meta.height
        ));
    }
    // A valid stream header need not imply valid frames. Read a complete BGRA
    // poster with the same player used by the deck before publishing the file.
    super::LocalMediaPlayer::open_with_cancel(&temp, true, cancel).map_err(|e| {
        if e == "cancelled" {
            e
        } else {
            format!("cannot decode converted first frame: {e}")
        }
    })?;
    Ok((temp, meta, progress))
}

/// Compatibility entry point for callers that do not need the rollback path.
pub fn transcode_in_place(
    input: &Path,
    options: Options,
    cancel: &AtomicBool,
    on_progress: impl FnMut(Progress),
) -> Result<MediaMetadata, String> {
    transcode_in_place_with_backup(input, options, cancel, on_progress).map(|(meta, _)| meta)
}

/// Render to a verified sibling file. Publish the original bytes as a unique
/// .voidcast.bak[.N] before replacing the input in a single rename. Returns
/// the actual absolute backup path, including any suffix claimed at commit.
pub fn transcode_in_place_with_backup(
    input: &Path,
    options: Options,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(Progress),
) -> Result<(MediaMetadata, PathBuf), String> {
    check_cancel(cancel)?;
    let input = local_file(input)?;
    if input.is_symlink() {
        return Err("原位渲染不支持符号链接，请直接选择源文件".into());
    }
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if !extension.eq_ignore_ascii_case(options.profile.extension()) {
        return Err(format!(
            "原位渲染要求输出格式与源文件扩展名一致（源文件 .{extension}，当前为 .{}）",
            options.profile.extension()
        ));
    }
    let parent = input
        .parent()
        .ok_or_else(|| "源文件没有可写入的目录".to_owned())?;
    options.validate(&input)?;
    let before = fs::metadata(&input).map_err(|e| e.to_string())?;
    let (staged, mut metadata, progress) =
        render_verified(&input, parent, options, cancel, &mut on_progress)?;
    check_cancel(cancel)?;
    fs::OpenOptions::new()
        .write(true)
        .open(&staged)
        .and_then(|file| file.sync_all())
        .map_err(|e| format!("无法写入暂存文件: {e}"))?;
    on_progress(Progress {
        fraction: Some(0.999),
        ..progress
    });
    check_cancel(cancel)?;
    let backup = publish_replacement(&input, &before, staged, cancel)?;
    metadata.path = input.display().to_string();
    on_progress(Progress {
        fraction: Some(1.0),
        ..progress
    });
    Ok((metadata, backup))
}

fn publish_replacement(
    input: &Path,
    before: &fs::Metadata,
    staged: tempfile::TempPath,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    // Make an independent copy: a hard link could be changed after publication
    // by an editor that still has the previous file open.
    let mut source = fs::File::open(input)
        .map_err(|e| e.to_string())?
        .take(before.len());
    let mut copy = tempfile::Builder::new()
        .prefix(".voidcast-backup-")
        .tempfile_in(input.parent().ok_or("invalid source directory")?)
        .map_err(|e| format!("无法创建备份暂存文件: {e}"))?;
    let mut buf = vec![0; 1024 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = source.read(&mut buf).map_err(|e| format!("无法读取原文件: {e}"))?;
        if n == 0 {
            break;
        }
        copy.write_all(&buf[..n])
            .map_err(|e| format!("无法写入备份: {e}"))?;
    }
    if source.limit() != 0 {
        return Err("原文件在备份时被截短，未发布原位渲染结果".into());
    }
    drop(source);
    copy.as_file()
        .sync_all()
        .map_err(|e| format!("无法同步备份: {e}"))?;

    // Serialize only the final check and renames, never the encode or file
    // copy. A second local job must not commit stale media over the first.
    static COMMIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _commit = COMMIT.lock().unwrap_or_else(|e| e.into_inner());
    let current = fs::symlink_metadata(input).map_err(|e| e.to_string())?;
    if !current.is_file()
        || current.len() != before.len()
        || current.modified().ok() != before.modified().ok()
        || current.created().ok() != before.created().ok()
    {
        return Err("原文件已更改，未发布原位渲染结果".into());
    }
    let backup = claim_backup(input, copy.into_temp_path(), cancel)?;
    // No gap in which the original is missing. If the final rename fails,
    // the source is still in place; only this job's new backup needs removal.
    if let Err(error) = check_cancel(cancel).and_then(|()| {
        staged
            .persist(input)
            .map_err(|e| format!("无法发布原位渲染结果，原文件未替换: {e}"))
    }) {
        if let Err(cleanup) = fs::remove_file(&backup) {
            return Err(format!(
                "{error}；无法清理备份 {}: {cleanup}",
                backup.display()
            ));
        }
        return Err(error);
    }
    Ok(backup)
}

fn claim_backup(
    input: &Path,
    mut copy: tempfile::TempPath,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    let mut base = input.as_os_str().to_owned();
    base.push(".voidcast.bak");
    for suffix in 0..=u32::MAX {
        check_cancel(cancel)?;
        let mut path = base.clone();
        if suffix > 0 {
            path.push(format!(".{suffix}"));
        }
        let path = PathBuf::from(path);
        match copy.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => copy = e.path,
            Err(e) => return Err(format!("无法保留原文件备份 {}: {e}", path.display())),
        }
    }
    Err("无法分配唯一备份文件名".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{LocalMediaPlayer, MediaKind};
    use std::{fs, sync::atomic::Ordering};

    const OPTIONS: Options = Options {
        profile: Profile::H264,
        max_height: None,
        fps: None,
        audio: false,
        trim_in_sec: None,
        trim_out_sec: None,
    };

    #[test]
    fn validate_before_spawn_and_never_replace_source() {
        assert_eq!(
            Profile::HapQ.output_path(Path::new("夜场.v3.mp4")),
            Path::new("夜场.v3.hap-q.mov")
        );
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("source.mp4");
        let output = tmp.path().join("result.mp4");
        fs::write(&input, b"original").unwrap();
        let cancel = AtomicBool::new(false);
        assert!(OPTIONS.validate(Path::new("shot.mov")).is_err());
        assert!(
            transcode(&input, &input, OPTIONS, &cancel, |_| panic!())
                .unwrap_err()
                .contains("exists")
        );
        for options in [
            Options {
                max_height: Some(0),
                ..OPTIONS
            },
            Options {
                fps: Some(241),
                ..OPTIONS
            },
        ] {
            assert!(transcode(&input, &output, options, &cancel, |_| panic!()).is_err());
        }
        cancel.store(true, Ordering::Release);
        assert_eq!(
            transcode(&input, &output, OPTIONS, &cancel, |_| panic!()).unwrap_err(),
            "cancelled"
        );
        assert_eq!(fs::read(&input).unwrap(), b"original");
        assert!(!output.exists());
    }

    #[test]
    fn parse_progress_tracks_frames_and_excludes_published_state() {
        let (tx, rx) = mpsc::sync_channel(4);
        read_progress(&b"frame=15\r\nout_time_us=500000\r\nprogress=continue\r\nframe=30\nout_time_us=1000000\nprogress=end\n"[..],1.,tx);
        let values: Vec<_> = rx.iter().collect();
        assert_eq!(
            values[0],
            Progress {
                frame: 15,
                seconds: 0.5,
                fraction: Some(0.5)
            }
        );
        assert_eq!(values[1].frame, 30);
        assert!(values[1].fraction.unwrap() < 1.);
        let (tx, rx) = mpsc::sync_channel(4);
        read_progress(&b"out_time_us=N/A\nprogress=end\n"[..], 0., tx);
        assert_eq!(rx.recv().unwrap().fraction, None);
        let (tx, rx) = mpsc::sync_channel(4);
        let (_, _, unknown_duration) = OPTIONS.trim_range(0.).unwrap();
        read_progress(
            &b"out_time_us=500000\nprogress=end\n"[..],
            unknown_duration,
            tx,
        );
        assert_eq!(rx.recv().unwrap().fraction, None);
    }

    #[test]
    fn competing_backups_claim_distinct_paths_without_overwriting_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clip.mp4");
        let existing = dir.path().join("clip.mp4.voidcast.bak");
        fs::write(&existing, b"existing").unwrap();
        let barrier = std::sync::Barrier::new(2);
        let job = |bytes: &[u8]| {
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            file.write_all(bytes).unwrap();
            let path = file.into_temp_path();
            barrier.wait();
            claim_backup(&input, path, &AtomicBool::new(false)).unwrap()
        };
        let (a, b) = thread::scope(|scope| {
            let a = scope.spawn(|| job(b"one"));
            let b = scope.spawn(|| job(b"two"));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_ne!(a, b);
        assert_eq!(fs::read(a).unwrap(), b"one");
        assert_eq!(fs::read(b).unwrap(), b"two");
        assert_eq!(fs::read(existing).unwrap(), b"existing");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn failed_publication_and_stale_source_leave_no_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clip.mp4");
        let backup = dir.path().join("clip.mp4.voidcast.bak");
        fs::write(&input, b"original").unwrap();
        fs::write(&backup, b"previous").unwrap();
        let before = fs::metadata(&input).unwrap();
        let cancel = AtomicBool::new(false);
        let stage = || {
            tempfile::NamedTempFile::new_in(dir.path())
                .unwrap()
                .into_temp_path()
        };

        // Force the final rename to fail after the new backup was published.
        let gone = stage();
        fs::remove_file(&gone).unwrap();
        let err = publish_replacement(&input, &before, gone, &cancel).unwrap_err();
        assert!(err.contains("原文件未替换"), "{err}");
        assert_eq!(fs::read(&input).unwrap(), b"original");
        assert_eq!(fs::read(&backup).unwrap(), b"previous");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);

        fs::write(&input, b"newer version").unwrap();
        assert!(publish_replacement(&input, &before, stage(), &cancel).is_err());
        assert_eq!(fs::read(&input).unwrap(), b"newer version");
        assert_eq!(fs::read(&backup).unwrap(), b"previous");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn in_place_completion_follows_publication_and_preserves_counters() {
        if !available_profiles().is_ok_and(|profiles| profiles.contains(&Profile::H264)) {
            eprintln!("skipping in-place test: H.264 encoder unavailable");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("source.mp4");
        let backup = tmp.path().join("source.mp4.voidcast.bak");
        let source = new_background_command("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x335577:size=64x48:rate=25:duration=1",
                "-an",
                "-c:v",
                "libx264",
            ])
            .arg(&input)
            .output()
            .unwrap();
        // The selected H.264 encoder may be a fallback build while the
        // primary FFmpeg lacks the optional lavfi video fixture generator.
        if !source.status.success() {
            eprintln!(
                "skipping in-place test: cannot generate the silent fixture: {}",
                String::from_utf8_lossy(&source.stderr)
            );
            return;
        }
        let original = fs::read(&input).unwrap();
        let trim = Options {
            trim_in_sec: Some(0.2),
            trim_out_sec: Some(0.6),
            ..OPTIONS
        };
        let cancel = AtomicBool::new(false);
        let staged = || {
            fs::read_dir(tmp.path()).unwrap().flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains(".voidcast-render-")
            })
        };
        let err = transcode_in_place(&input, trim, &cancel, |event| {
            assert_ne!(event.fraction, Some(1.0));
            if staged() && event.fraction == Some(0.999) {
                assert_eq!(fs::read(&input).unwrap(), original);
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap_err();
        assert_eq!(err, "cancelled");
        assert_eq!(fs::read(&input).unwrap(), original);
        assert!(!backup.exists() && !staged());

        fs::write(&backup, b"older backup").unwrap();
        let previous = tmp.path().join("source.mp4.voidcast.bak.1");
        fs::write(&previous, b"another backup").unwrap();
        let expected = tmp.path().join("source.mp4.voidcast.bak.2");
        cancel.store(false, Ordering::Release);
        let mut events = Vec::new();
        let (meta, actual) = transcode_in_place_with_backup(&input, trim, &cancel, |event| {
            if event.fraction == Some(1.0) {
                assert_eq!(fs::read(&expected).unwrap(), original);
                assert_ne!(fs::read(&input).unwrap(), original);
                assert!(!staged());
            }
            events.push(event);
        })
        .unwrap();
        assert_eq!(meta.path, input.display().to_string());
        assert!(actual.is_absolute());
        assert_eq!(actual, expected);
        assert_eq!(fs::read(&backup).unwrap(), b"older backup");
        assert_eq!(fs::read(&previous).unwrap(), b"another backup");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
        let done = events.pop().unwrap();
        assert_eq!(done.fraction, Some(1.0));
        assert!(events.iter().all(|e| e.fraction != Some(1.0)));
        let last = events.last().unwrap();
        assert!(done.frame > 0);
        assert_eq!((done.frame, done.seconds), (last.frame, last.seconds));
    }

    // Explicit opt-in so CI without video-enabled tools does not claim codec coverage.
    // Run with each FFmpeg toolchain described in docs/media.md.
    #[test]
    #[ignore = "requires full FFmpeg and ffprobe with lavfi and FFV1"]
    fn real_profiles_preserve_alpha_and_support_cancel_and_atomic_publication() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("test 闪烁.mkv");
        let out = new_background_command("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "color=c=red@0.4:s=194x108:r=24000/1001:d=0.45,format=rgba",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=900:sample_rate=48000:duration=0.45",
                "-c:v",
                "ffv1",
                "-pix_fmt",
                "bgra",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let profiles = available_profiles().unwrap();
        assert_profiles(&input, &profiles, true);
        assert_resize_cancel_and_publication(&input, profiles[0]);
        assert_in_place_rollback(&input, Profile::H264);
    }

    #[test]
    fn silent_video_profiles_alpha_cancel_and_rollback() {
        // An explicit toolchain is a request for real codec coverage, not a
        // pass-by-skip. Some development hosts only have an audio-only build.
        let explicit = std::env::var_os("VOIDCAST_FFMPEG_DIR").is_some_and(|p| !p.is_empty());
        let profiles = match available_profiles() {
            Ok(profiles) => profiles,
            Err(e) if !explicit => {
                eprintln!("skipping silent video test: {e}");
                return;
            }
            Err(e) => panic!("configured video tools unavailable: {e}"),
        };
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("silent source.mkv");
        let out = new_background_command("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "color=c=red@0.4:s=194x108:r=24000/1001:d=0.45,format=rgba",
                "-an",
                "-c:v",
                "ffv1",
                "-pix_fmt",
                "bgra",
            ])
            .arg(&input)
            .output()
            .unwrap();
        if !out.status.success() && !explicit {
            eprintln!(
                "skipping silent FFV1 fixture: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let cancel = AtomicBool::new(false);
        assert_eq!(probe_local(&input, &cancel).unwrap().meta.codec, "ffv1");
        assert!(audio_stream(&input, &cancel).is_empty());
        assert_profiles(&input, &profiles, false);
        assert_resize_cancel_and_publication(&input, profiles[0]);
        let trim_profile = profiles
            .iter()
            .copied()
            .find(|p| *p == Profile::H264)
            .unwrap_or(profiles[0]);
        assert_in_place_rollback(&input, trim_profile);
        eprintln!("verified {} silent output profiles", profiles.len());
    }

    fn audio_stream(path: &Path, cancel: &AtomicBool) -> String {
        capture_tool(
            new_background_command("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "stream=codec_name",
                    "-of",
                    "csv=p=0",
                ])
                .arg(path),
            cancel,
        )
        .unwrap()
    }

    fn assert_profiles(input: &Path, profiles: &[Profile], audio: bool) {
        let cancel = AtomicBool::new(false);
        for &profile in profiles {
            let dest = profile.output_path(input);
            let mut progress = vec![];
            let options = Options {
                profile,
                audio,
                ..OPTIONS
            };
            let m = transcode(input, &dest, options, &cancel, |e| {
                assert_eq!(dest.exists(), e.fraction == Some(1.0));
                progress.push(e);
            })
            .unwrap();
            assert!(progress.len() >= 2);
            assert_eq!(progress.last().unwrap().fraction, Some(1.));
            assert!((m.fps - 23.976).abs() < 0.01);
            let mut p = LocalMediaPlayer::open(&dest).unwrap();
            if profile.encoder() == "hap" {
                assert_eq!(p.kind(), MediaKind::HapMov);
            }
            let (w, h, frame) = p.poll_latest_frame().unwrap();
            assert_eq!(frame.len(), (w * h * 4) as usize);
            assert!(
                frame[2] > 220 && frame[0] < 40 && frame[1] < 40,
                "{} {:?}",
                profile.label(),
                &frame[..4]
            );
            let alpha = if profile.supports_alpha() { 102 } else { 255 };
            assert!(
                frame[3].abs_diff(alpha) < 4,
                "{}: {:?} expected alpha {alpha}",
                profile.label(),
                &frame[..4]
            );
            let data = audio_stream(&dest, &cancel);
            let expected = match (audio, profile) {
                (false, _) => "",
                (true, Profile::H264) => "aac",
                (true, _) => "pcm_s16le",
            };
            assert_eq!(data.trim(), expected);
            eprintln!(
                "verified {profile:?} encoder={} tag={} {w}x{h} {:?} audio={audio}",
                profile.encoder(),
                profile.codec().1,
                &frame[..4]
            );
        }
    }

    fn assert_resize_cancel_and_publication(input: &Path, profile: Profile) {
        let dir = input.parent().unwrap();
        let cancel = AtomicBool::new(false);
        let options = Options {
            profile,
            fps: Some(30),
            max_height: Some(72),
            ..OPTIONS
        };
        let output = dir.join(format!("out.{}", options.profile.extension()));
        let muted = dir.join(format!("muted.{}", options.profile.extension()));
        let metadata = transcode(input, &muted, options, &cancel, |_| {}).unwrap();
        assert_eq!(metadata.height, 72);
        assert_eq!(metadata.fps, 30.);
        assert!(audio_stream(&muted, &cancel).is_empty());
        let err = transcode(input, &output, options, &cancel, |_| {
            cancel.store(true, Ordering::Release)
        })
        .unwrap_err();
        assert_eq!(err, "cancelled");
        assert!(!output.exists());
        cancel.store(false, Ordering::Release);
        let err = transcode(input, &output, options, &cancel, |_| {
            if !output.exists() {
                fs::write(&output, b"other writer").unwrap();
            }
        })
        .unwrap_err();
        assert!(err.contains("publish"));
        assert_eq!(fs::read(&output).unwrap(), b"other writer");
        assert!(
            !fs::read_dir(dir)
                .unwrap()
                .flatten()
                .any(|f| f.file_name().to_string_lossy().contains(".partial."))
        );
    }

    fn assert_in_place_rollback(input: &Path, profile: Profile) {
        let dir = input.parent().unwrap();
        let cancel = AtomicBool::new(false);
        let in_place = dir.join(format!("trim-source.{}", profile.extension()));
        let in_place_options = Options { profile, ..OPTIONS };
        transcode(input, &in_place, in_place_options, &cancel, |_| {}).unwrap();
        let original_bytes = fs::read(&in_place).unwrap();
        let trim = Options {
            trim_in_sec: Some(0.1),
            trim_out_sec: Some(0.3),
            ..in_place_options
        };
        let err = transcode_in_place(&in_place, trim, &cancel, |progress| {
            if progress.fraction == Some(0.999) {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap_err();
        assert_eq!(err, "cancelled");
        assert_eq!(fs::read(&in_place).unwrap(), original_bytes);
        assert!(!fs::read_dir(dir).unwrap().flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .contains(".voidcast-render-")
        }));

        cancel.store(false, Ordering::Release);
        let trimmed = transcode_in_place(&in_place, trim, &cancel, |_| {}).unwrap();
        assert!((trimmed.duration_sec - 0.2).abs() < 0.08);
        assert_ne!(fs::read(&in_place).unwrap(), original_bytes);
        assert_eq!(
            fs::read(format!("{}.voidcast.bak", in_place.display())).unwrap(),
            original_bytes
        );
        assert!(audio_stream(&in_place, &cancel).is_empty());
    }
}
