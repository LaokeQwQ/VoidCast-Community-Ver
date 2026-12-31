//! Offline, non-destructive media gain. No stage, playback or mixer state.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

mod metadata;
#[cfg(test)]
mod tests;
mod tools;

use metadata::{Info, Meter};

const MIB: u64 = 1024 * 1024;
const MEDIA_CAP: u64 = 16 * 1024 * MIB;
type Processor<'a> = dyn FnMut(&Path, &Path) -> Result<(), String> + 'a;

fn extension(p: &Path) -> String {
    p.extension()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Extension only. Never touch removable storage from the picker thread.
pub(super) fn supported(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "wav"
            | "wave"
            | "mp3"
            | "m4a"
            | "aac"
            | "flac"
            | "aif"
            | "aiff"
            | "ogg"
            | "oga"
            | "opus"
            | "wma"
            | "mp4"
            | "m4v"
            | "mov"
            | "mkv"
            | "webm"
            | "avi"
            | "flv"
            | "wmv"
            | "mxf"
            | "mpg"
            | "mpeg"
            | "ts"
            | "m2ts"
    )
}

struct Job<'a> {
    cancel: &'a AtomicBool,
    en: bool,
    progress: &'a dyn Fn(&str),
}

impl Job<'_> {
    fn text<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.en { en } else { zh }
    }
    fn invalid(&self) -> String {
        self.text(crate::msg::audio::UNREADABLE_AUDIO_INCOMPATIBLE_CONTAINER_TRY_EXPORTING.0, crate::msg::audio::UNREADABLE_AUDIO_INCOMPATIBLE_CONTAINER_TRY_EXPORTING.1)
        .into()
    }
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            Err(self.text(crate::msg::shared::CANCELLED_FILES.0, crate::msg::shared::CANCELLED_FILES.1).into())
        } else {
            Ok(())
        }
    }
    fn step(&self, zh: &str, en: &str) -> Result<(), String> {
        self.check()?;
        (self.progress)(self.text(zh, en));
        self.check()
    }
    fn valid_file(&self, p: &Path, cap: u64) -> Result<fs::Metadata, String> {
        let meta = fs::symlink_metadata(p).map_err(|_| {
            self.text(crate::msg::audio::FILE_MISSING_UNREADABLE.0, crate::msg::audio::FILE_MISSING_UNREADABLE.1)
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(self.invalid());
        }
        if meta.len() > cap {
            return Err(self
                .text(crate::msg::audio::FILE_TOO_LARGE_STREAM_LENGTH_DOESNT.0, crate::msg::audio::FILE_TOO_LARGE_STREAM_LENGTH_DOESNT.1)
                .into());
        }
        Ok(meta)
    }
}

fn raw_input(cmd: &mut Command, pcm: &Path) {
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-f",
        "f32le",
        "-ar",
        "48000",
        "-ac",
        "2",
        "-i",
    ])
    .arg(pcm);
}

fn measure(
    src: &Path,
    info: &Info,
    processed: Option<&Path>,
    job: &Job<'_>,
) -> Result<Meter, String> {
    let mut cmd = job.command(false, true)?;
    if let Some(pcm) = processed {
        raw_input(&mut cmd, pcm);
        cmd.args(["-map", "0:a:0"]);
    } else {
        tools::local_input(&mut cmd, src);
        cmd.arg("-map").arg(format!("0:{}", info.audio));
    }
    // Analysis-only padding gives a short one-shot sound a full EBU window.
    // The loudnorm output goes to null; the exported sound is never padded.
    cmd.args(["-vn","-sn","-dn","-stats_period","30","-progress","pipe:2","-t","3602","-af","aresample=48000:osf=flt,asetpts=N/SR/TB,apad=whole_dur=0.5,loudnorm=I=-16:LRA=11:TP=-1.5:print_format=json","-f","null","-"]);
    let data = job.run(&mut cmd, false, info.budget())?;
    Meter::parse(&data, job)
}

fn validate_pcm(
    path: &Path,
    expected: Option<u64>,
    cap: u64,
    job: &Job<'_>,
) -> Result<u64, String> {
    let n = job.valid_file(path, cap)?.len();
    if n % 8 != 0 || expected.is_some_and(|len| len != n) {
        return Err(job
            .text(crate::msg::audio::PLUG_CHANGED_AUDIO_LENGTH_NO_COPY.0, crate::msg::audio::PLUG_CHANGED_AUDIO_LENGTH_NO_COPY.1)
            .into());
    }
    let bad = || {
        job.text(crate::msg::audio::UNREADABLE_PCM_INVALID_SAMPLES.0, crate::msg::audio::UNREADABLE_PCM_INVALID_SAMPLES.1)
        .to_owned()
    };
    let mut file = fs::File::open(path).map_err(|_| bad())?;
    let mut buf = vec![0; 128 * 1024];
    let mut left = n;
    while left != 0 {
        job.check()?;
        let count = left.min(buf.len() as u64) as usize;
        let chunk = &mut buf[..count];
        file.read_exact(chunk).map_err(|_| bad())?;
        if chunk
            .chunks_exact(4)
            .any(|s| !f32::from_le_bytes([s[0], s[1], s[2], s[3]]).is_finite())
        {
            return Err(bad());
        }
        left -= count as u64;
    }
    Ok(n)
}

fn process_pcm(
    src: &Path,
    info: &Info,
    job: &Job<'_>,
    callback: &mut Processor<'_>,
) -> Result<tempfile::TempDir, String> {
    let dir = tempfile::Builder::new()
        .prefix("VoidCast-")
        .tempdir()
        .map_err(|_| {
            job.text(crate::msg::audio::CANT_CREATE_PLUG_WORK_FOLDER.0, crate::msg::audio::CANT_CREATE_PLUG_WORK_FOLDER.1)
        })?;
    let source = dir.path().join("input.f32le");
    let output = dir.path().join("output.f32le");
    let cap = info.raw_cap();
    job.space(dir.path(), cap * 2)?;
    job.step(crate::msg::audio::PREPARING_48_KHZ_STEREO_AUDIO.0, crate::msg::audio::PREPARING_48_KHZ_STEREO_AUDIO.1)?;
    let mut cmd = job.command(false, false)?;
    tools::local_input(&mut cmd, src);
    cmd.arg("-map")
        .arg(format!("0:{}", info.audio))
        .args([
            "-vn",
            "-sn",
            "-dn",
            "-af",
            "aresample=48000:osf=flt:ochl=stereo",
            "-c:a",
            "pcm_f32le",
            "-f",
            "f32le",
            "-fs",
        ])
        .arg((cap + 1).to_string())
        .arg(&source);
    job.run(&mut cmd, false, info.budget())?;
    let length = validate_pcm(&source, None, cap, job)?;
    if !info.estimated
        && info
            .audio_duration
            .is_some_and(|seconds| (seconds - length as f64 / 384000.).abs() > 0.15)
    {
        return Err(job.invalid());
    }
    job.step(crate::msg::audio::RENDERING_PLUG.0, crate::msg::audio::RENDERING_PLUG.1)?;
    callback(&source, &output)?;
    job.check()?;
    validate_pcm(&output, Some(length), cap, job)?;
    fs::remove_file(source).map_err(|_| job.invalid())?;
    Ok(dir)
}

struct Mix<'a> {
    source: &'a Path,
    info: &'a Info,
    pcm: Option<&'a Path>,
    ext: &'static str,
    max_bytes: u64,
}

impl Mix<'_> {
    fn write(&self, staged: &Path, gain: f64, job: &Job<'_>) -> Result<(), String> {
        let mut cmd = job.command(false, false)?;
        let video = self.info.video;
        if video.is_some() || self.pcm.is_none() {
            tools::local_input(&mut cmd, self.source);
        }
        let audio = if let Some(pcm) = self.pcm {
            raw_input(&mut cmd, pcm);
            if video.is_some() {
                "1:a:0".to_owned()
            } else {
                "0:a:0".to_owned()
            }
        } else {
            format!("0:{}", self.info.audio)
        };
        if let Some(index) = video {
            cmd.arg("-map")
                .arg(format!("0:{index}"))
                .args(["-c:v", "copy"]);
        }
        let mut filter = format!("aresample=48000:osf=flt,volume={gain:.6}dB:precision=double");
        if video.is_some() && self.pcm.is_some() {
            // A raw PCM demuxer has no timestamps. Restore the source A/V
            // offset in the filter graph, not via an input seek/offset.
            filter.push_str(&format!(
                ",asetpts=PTS-STARTPTS+({:.9})/TB",
                self.info.offset
            ));
        }
        cmd.arg("-map")
            .arg(audio)
            .args([
                "-sn",
                "-dn",
                "-map_metadata",
                "-1",
                "-map_metadata:s:a",
                "-1",
                "-map_chapters",
                "-1",
                "-af",
            ])
            .arg(filter);
        if self.ext == "mp4" {
            cmd.args(["-c:a", "aac", "-b:a", "256k"]);
        } else {
            cmd.args(["-c:a", "pcm_s24le"]);
        }
        cmd.arg("-fs")
            .arg((self.max_bytes + 1).to_string())
            .arg(staged);
        job.run(&mut cmd, false, self.info.budget())?;
        job.valid_file(staged, self.max_bytes)?;
        Ok(())
    }
}

/// Synchronous background worker entry. The host callback owns cancellation
/// and timeout while audio processing is running.
pub(super) fn render(
    src: &Path,
    target_lufs: Option<i16>,
    cancel: &AtomicBool,
    en: bool,
    process: Option<&mut Processor<'_>>,
    progress: &dyn Fn(&str),
) -> Result<PathBuf, String> {
    let job = Job {
        cancel,
        en,
        progress,
    };
    job.check()?;
    if !cfg!(any(windows, target_os = "macos")) {
        return Err(job
            .text(crate::msg::audio::MEDIA_AUDIO_PROCESSING_UNAVAILABLE_PLATFORM.0, crate::msg::audio::MEDIA_AUDIO_PROCESSING_UNAVAILABLE_PLATFORM.1)
            .into());
    }
    if !supported(src) {
        return Err(job
            .text(crate::msg::audio::UNSUPPORTED_MEDIA_FORMAT.0, crate::msg::audio::UNSUPPORTED_MEDIA_FORMAT.1)
            .into());
    }
    if target_lufs.is_some_and(|x| !(-36..=-8).contains(&x))
        || (target_lufs.is_none() && process.is_none())
    {
        return Err(job
            .text(crate::msg::audio::SELECT_PLUG_TARGET_FROM_36_8.0, crate::msg::audio::SELECT_PLUG_TARGET_FROM_36_8.1)
            .into());
    }
    let src = std::path::absolute(src).map_err(|_| job.invalid())?;
    let parent = src.parent().ok_or_else(|| job.invalid())?;
    let original = job.valid_file(&src, MEDIA_CAP)?;
    job.step(crate::msg::audio::CHECKING_AUDIO_TRACK.0, crate::msg::audio::CHECKING_AUDIO_TRACK.1)?;
    let mut info = Info::probe(&src, &job)?;
    let ext = info.ext(&src);
    let max_bytes = if info.video.is_some() {
        original.len() + original.len() / 20
    } else {
        0
    } + info.raw_cap() * 3 / 4
        + 8 * MIB;
    job.space(parent, max_bytes)?;
    let folder = tempfile::Builder::new()
        .prefix(".VoidCast-")
        .tempdir_in(parent)
        .map_err(|_| {
            job.text(crate::msg::audio::SOURCE_FOLDER_READ_ONLY_COPY_FILE.0, crate::msg::audio::SOURCE_FOLDER_READ_ONLY_COPY_FILE.1)
        })?;
    let work = process
        .map(|f| process_pcm(&src, &info, &job, f))
        .transpose()?;
    let output = work.as_ref().map(|dir| dir.path().join("output.f32le"));

    job.step(crate::msg::audio::MEASURING_LOUDNESS_TRUE_PEAK.0, crate::msg::audio::MEASURING_LOUDNESS_TRUE_PEAK.1)?;
    let before = measure(&src, &info, output.as_deref(), &job)?;
    if info.estimated {
        info.duration = before.seconds;
        info.audio_duration = None;
    }
    let max_bytes = max_bytes.max(info.raw_cap() * 3 / 4 + 8 * MIB);
    let mix = Mix {
        source: &src,
        info: &info,
        pcm: output.as_deref(),
        ext,
        max_bytes,
    };
    let mut gain = before.gain(target_lufs, ext == "mp4");
    let staged = folder.path().join(format!("render.{ext}"));
    for attempt in 0..2 {
        job.space(parent, max_bytes)?;
        job.step(
            &format!("生成副本 · {:.1} LUFS · {gain:+.1} dB", before.lufs),
            &format!("Rendering copy · {:.1} LUFS · {gain:+.1} dB", before.lufs),
        )?;
        mix.write(&staged, gain, &job)?;
        job.step(crate::msg::audio::VERIFYING_TIMING_TRUE_PEAK.0, crate::msg::audio::VERIFYING_TIMING_TRUE_PEAK.1)?;
        let rendered = Info::probe(&staged, &job)?;
        if !info.matches(&rendered, if mix.pcm.is_some() { 2 } else { info.channels }) {
            return Err(job
                .text(crate::msg::audio::DURATION_PICTURE_V_TIMING_CHANGED_NO.0, crate::msg::audio::DURATION_PICTURE_V_TIMING_CHANGED_NO.1)
                .into());
        }
        let after = measure(&staged, &rendered, None, &job)?;
        if after.peak > -1. {
            if attempt == 0 {
                // Compressed codecs can overshoot. Re-render from the input
                // with more headroom, never transcode an existing copy.
                fs::remove_file(&staged).map_err(|_| job.invalid())?;
                gain -= after.peak + 1.75;
                continue;
            }
            return Err(job
                .text(crate::msg::audio::TRUE_PEAK_EXCEEDS_1_DBTP_NO.0, crate::msg::audio::TRUE_PEAK_EXCEEDS_1_DBTP_NO.1)
                .into());
        }
        if (before.seconds - after.seconds).abs() > 0.1 {
            return Err(job
                .text(crate::msg::audio::AUDIO_DURATION_CHANGED_NO_COPY_WAS.0, crate::msg::audio::AUDIO_DURATION_CHANGED_NO_COPY_WAS.1)
                .into());
        }
        let current = job.valid_file(&src, MEDIA_CAP)?;
        if current.len() != original.len() || current.modified().ok() != original.modified().ok() {
            return Err(job
                .text(crate::msg::audio::SOURCE_CHANGED_PROCESS_AGAIN.0, crate::msg::audio::SOURCE_CHANGED_PROCESS_AGAIN.1)
                .into());
        }
        let suffix = match (mix.pcm.is_some(), target_lufs.is_some()) {
            (true, true) => " - Processed + Gain",
            (true, false) => " - Processed",
            (false, _) => " - Gain",
        };
        let dest = tools::commit(&src, &staged, suffix, &job)?;
        (progress)(&format!(
            "{gain:+.1} dB · {:.1} LUFS · {:.1} dBTP",
            after.lufs, after.peak
        ));
        return Ok(dest);
    }
    Err(job.invalid())
}
