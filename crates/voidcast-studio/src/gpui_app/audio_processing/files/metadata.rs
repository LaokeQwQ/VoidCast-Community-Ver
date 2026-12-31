use super::{Job, Path, tools::local_input};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, PartialEq)]
struct Video {
    codec: String,
    width: u64,
    height: u64,
    frames: Option<u64>,
}

pub(super) struct Info {
    pub audio: u32,
    pub video: Option<u32>,
    pub duration: f64,
    pub offset: f64,
    pub audio_duration: Option<f64>,
    pub channels: u64,
    pub estimated: bool,
    picture: Option<Video>,
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|x| x.is_finite())
}

impl Info {
    pub(super) fn parse(data: &[u8], job: &Job<'_>) -> Result<Self, String> {
        let body: Value = serde_json::from_slice(data).map_err(|_| job.invalid())?;
        let streams = body["streams"].as_array().ok_or_else(|| job.invalid())?;
        let mut audio = None;
        let mut video = None;
        let mut picture = None;
        let multiple = || {
            job.text(crate::msg::audio::SELECT_SINGLE_AUDIO_VIDEO_TRACK_BEFORE.0, crate::msg::audio::SELECT_SINGLE_AUDIO_VIDEO_TRACK_BEFORE.1)
            .to_owned()
        };
        for item in streams {
            let index = item["index"]
                .as_u64()
                .and_then(|i| u32::try_from(i).ok())
                .ok_or_else(|| job.invalid())?;
            match item["codec_type"].as_str() {
                Some("audio") => {
                    if audio.replace((index, item)).is_some() {
                        return Err(multiple());
                    }
                }
                Some("video") if item["disposition"]["attached_pic"] != 1 => {
                    if video.replace(index).is_some() {
                        return Err(multiple());
                    }
                    let codec = item["codec_name"].as_str().ok_or_else(|| job.invalid())?;
                    let width = item["width"].as_u64().unwrap_or(0);
                    let height = item["height"].as_u64().unwrap_or(0);
                    if width == 0 || height == 0 {
                        return Err(job.invalid());
                    }
                    picture = Some(Video {
                        codec: codec.to_owned(),
                        width,
                        height,
                        frames: item["nb_frames"].as_str().and_then(|v| v.parse().ok()),
                    });
                }
                _ => {}
            }
        }
        let (index, track) =
            audio.ok_or_else(|| job.text(crate::msg::audio::NO_AUDIO_TRACK_FILE.0, crate::msg::audio::NO_AUDIO_TRACK_FILE.1))?;
        let channels = track["channels"].as_u64().unwrap_or_default();
        if !(1..=2).contains(&channels) {
            return Err(job
                .text(crate::msg::audio::EXPORT_MONO_STEREO_TRACK_FIRST.0, crate::msg::audio::EXPORT_MONO_STEREO_TRACK_FIRST.1)
                .into());
        }
        let audio_duration = number(&track["duration"]);
        let duration = number(&body["format"]["duration"])
            .or(audio_duration)
            .ok_or_else(|| job.invalid())?;
        let offset = number(&track["start_time"]).unwrap_or_default()
            - number(&body["format"]["start_time"]).unwrap_or_default();
        if duration <= 0. || offset.abs() > duration + 1. || audio_duration.is_some_and(|x| x <= 0.)
        {
            return Err(job.invalid());
        }
        if duration > 3600.1 || audio_duration.is_some_and(|x| x > 3600.1) {
            return Err(job
                .text(crate::msg::audio::SPLIT_CLIPS_LONGER_THAN_ONE_HOUR.0, crate::msg::audio::SPLIT_CLIPS_LONGER_THAN_ONE_HOUR.1)
                .into());
        }
        let estimated = video.is_none()
            && matches!(body["format"]["format_name"].as_str(), Some("aac" | "mp3"));
        Ok(Self {
            audio: index,
            video,
            duration,
            offset,
            audio_duration,
            channels,
            picture,
            estimated,
        })
    }

    pub(super) fn probe(path: &Path, job: &Job<'_>) -> Result<Self, String> {
        let mut cmd = job.command(true, false)?;
        cmd.args(["-show_entries","stream=index,codec_type,codec_name,channels,start_time,duration,width,height,nb_frames:stream_disposition=attached_pic:format=format_name,duration,start_time","-of","json"]);
        local_input(&mut cmd, path);
        let data = job.run(&mut cmd, true, Duration::from_secs(35))?;
        Self::parse(&data, job)
    }

    pub(super) fn matches(&self, after: &Self, channels: u64) -> bool {
        let same_video = match (&self.picture, &after.picture) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.codec == b.codec
                    && a.width == b.width
                    && a.height == b.height
                    && !a.frames.zip(b.frames).is_some_and(|(n, m)| n != m)
            }
            _ => false,
        };
        same_video
            && channels == after.channels
            && if self.estimated {
                (self.duration - after.duration.max(0.5)).abs() <= 0.05
            } else {
                (self.duration - after.duration).abs() <= 0.25
            }
            && (self.video.is_none() || (self.offset - after.offset).abs() <= 0.10)
            && !self
                .audio_duration
                .zip(after.audio_duration)
                .is_some_and(|(a, b)| (a - b).abs() > 0.15)
    }

    pub(super) fn ext(&self, source: &Path) -> &'static str {
        if self.video.is_none() {
            return "wav";
        }
        match super::extension(source).as_str() {
            "mp4" | "m4v" => "mp4",
            "mov" => "mov",
            _ => "mkv",
        }
    }

    pub(super) fn budget(&self) -> Duration {
        Duration::from_secs_f64(60. + self.duration * 1.25)
    }

    pub(super) fn raw_cap(&self) -> u64 {
        let estimate = if self.estimated {
            self.duration * 1.5
        } else {
            self.duration
        };
        ((estimate.ceil() as u64 + 2).min(3601)) * 48_000 * 8
    }
}

#[derive(Debug)]
pub(super) struct Meter {
    pub lufs: f64,
    pub peak: f64,
    pub seconds: f64,
}

impl Meter {
    pub(super) fn parse(log: &[u8], job: &Job<'_>) -> Result<Self, String> {
        // FFmpeg also prints a mux summary after loudnorm's JSON. Read the
        // final report only, never a similarly named tag in the input.
        let marker = b"[Parsed_loudnorm_";
        let pos = log
            .windows(marker.len())
            .rposition(|w| w == marker)
            .ok_or_else(|| job.invalid())?;
        let tail = &log[pos..];
        let start = tail
            .iter()
            .position(|b| *b == b'{')
            .ok_or_else(|| job.invalid())?;
        let mut stream = serde_json::Deserializer::from_slice(&tail[start..]).into_iter::<Value>();
        let row = stream
            .next()
            .and_then(Result::ok)
            .ok_or_else(|| job.invalid())?;
        let quiet = || {
            job.text(crate::msg::audio::SILENT_TOO_QUIET_MEASURE_NO_COPY.0, crate::msg::audio::SILENT_TOO_QUIET_MEASURE_NO_COPY.1)
            .to_owned()
        };
        let lufs = number(&row["input_i"]).ok_or_else(quiet)?;
        let peak = number(&row["input_tp"]).ok_or_else(quiet)?;
        if lufs < -64. || peak < -70. {
            return Err(quiet());
        }
        if lufs > 24. || peak > 24. {
            return Err(job.invalid());
        }
        // Raw ADTS and MP3 duration can be estimated from a small bitrate
        // sample. Use the number of samples decoded on this pass instead.
        let secs = tail
            .split(|&b| b == b'\n')
            .rev()
            .find_map(|line| {
                std::str::from_utf8(line.strip_prefix(b"out_time_us=")?)
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .ok_or_else(|| job.invalid())? as f64
            / 1_000_000.;
        if !(0.0..=3600.1).contains(&secs) {
            return Err(job.invalid());
        }
        Ok(Self {
            lufs,
            peak,
            seconds: secs,
        })
    }

    // Gain is fixed across the entire clip: never ride between sections.
    // Allow a little extra peak headroom before lossy AAC encoding.
    pub(super) fn gain(&self, target: Option<i16>, aac: bool) -> f64 {
        let requested = target.map_or(0., |value| f64::from(value) - self.lufs);
        let ceiling = if aac { -2. } else { -1.25 };
        requested.clamp(-36., 12.).min(ceiling - self.peak)
    }
}
