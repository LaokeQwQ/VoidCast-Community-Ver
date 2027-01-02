//! Explicit CLI only. Exercise the native playback and hardware Program
//! pipeline in isolation. Never construct the desk or publish any output.
//! Gate the run on the terminal JSONL record *and* the process exit status.
mod memory;
mod metrics;

use crate::resolume::plain_path;
use memory::Memory;
use metrics::Stats;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use voidcast_native::{
    media::LocalMediaPlayer,
    renderer::{
        BlendModeGpu, OffscreenStageRenderer, RenderedFrame, SliceWarpInput, StageCompositeParams,
    },
};

const USAGE:&str = "voidcast-studio --stage-soak SECONDS NEW.jsonl L1 L2 L3 L4 [FPS] (four local 1920x1080 videos, 2..86400 seconds, 24/25/30/50/60 fps; create NEW.jsonl.stop to interrupt)";
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const BYTES: usize = WIDTH as usize * HEIGHT as usize * 4;
const EIGHT_HOURS: u64 = 8 * 3600;
const STOP: &str = "stop_requested";

struct Config<'a> {
    seconds: u64,
    fps: u64,
    log: &'a Path,
    stop: PathBuf,
    inputs: [&'a Path; 4],
}

impl<'a> Config<'a> {
    fn parse(args: &'a [String]) -> Option<Self> {
        let [command, seconds, file, a, b, c, d, rest @ ..] = args else {
            return None;
        };
        let fps = match rest {
            [] => 30,
            [value] => value.parse().ok()?,
            _ => return None,
        };
        let seconds = seconds.parse().ok()?;
        let log = Path::new(file);
        if command != "--stage-soak"
            || !matches!(fps, 24 | 25 | 30 | 50 | 60)
            || !(2..=86400).contains(&seconds)
            || !log.extension()?.eq_ignore_ascii_case("jsonl")
            || [file, a, b, c, d]
                .iter()
                .any(|s| s.trim().is_empty() || s.starts_with('-'))
            || !plain_path(log)
        {
            return None;
        }
        Some(Self {
            seconds,
            fps,
            log,
            stop: PathBuf::from(format!("{file}.stop")),
            inputs: [a, b, c, d].map(Path::new),
        })
    }

    fn check_stop(&self) -> Result<(), String> {
        match fs::symlink_metadata(&self.stop) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("stop_flag_unreadable".into()),
            Ok(_) => Err(STOP.into()),
        }
    }
}

struct Journal(File);

impl Journal {
    fn record(&mut self, mut event: Value) -> Result<(), String> {
        event["unix_ms"] = json!(SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64);
        let mut line = serde_json::to_vec(&event).map_err(|_| "journal_encode_failed")?;
        line.push(b'\n');
        self.0
            .write_all(&line)
            .and_then(|_| self.0.sync_data())
            .map_err(|_| "journal_write_failed".into())
    }
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let Some(config) = Config::parse(args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let Ok(file) = File::create_new(config.log) else {
        eprintln!("Expected a new, writable local .jsonl path");
        return ExitCode::FAILURE;
    };
    let mut log = Journal(file);
    let (code, mut end) = match measure(&config, &mut log) {
        Ok(result) => result,
        Err(error) => (if error == STOP { 4 } else { 1 }, json!({"reason":error})),
    };
    end["event"] = json!("end");
    end["exit_code"] = json!(code);
    end["status"] = json!(match code {
        0 => "passed",
        3 => "failed",
        4 => "interrupted",
        5 => "insufficient_memory_samples",
        _ => "error",
    });
    end["offscreen_8h_pass"] = json!(code == 0 && config.seconds >= EIGHT_HOURS);
    end["external_output_verified"] = json!(false);
    if log.record(end).is_err() {
        eprintln!("Cannot finalize stage-soak journal");
        return ExitCode::FAILURE;
    }
    ExitCode::from(code)
}

struct Stage {
    players: Vec<LocalMediaPlayer>,
    gpu: OffscreenStageRenderer,
    scene: StageCompositeParams,
}

impl Stage {
    fn open(c: &Config<'_>, log: &mut Journal) -> Result<Self, String> {
        let mut paths = Vec::new();
        for (i, path) in c.inputs.iter().enumerate() {
            if !plain_path(path) || !path.is_file() {
                return Err(format!("layer_{}_unavailable", i + 1));
            }
            let path =
                fs::canonicalize(path).map_err(|_| format!("layer_{}_unavailable", i + 1))?;
            if paths.contains(&path) {
                return Err("expected_four_distinct_inputs".into());
            }
            paths.push(path);
        }
        let mut gpu = OffscreenStageRenderer::new();
        log.record(json!({
            "event":"adapter", "gpu":gpu.adapter_name(), "backend":gpu.backend_name(),
            "accelerated":gpu.is_gpu_accelerated(), "supports_hd":gpu.supports_gpu_size(WIDTH,HEIGHT),
        }))?;
        if !gpu.supports_gpu_size(WIDTH, HEIGHT) {
            return Err("no_hardware_1080p_renderer".into());
        }
        let mut players = Vec::with_capacity(4);
        let mut media = Vec::new();
        for (i, path) in c.inputs.iter().enumerate() {
            c.check_stop()?;
            // Explicit HD demand. The standard preview decoder caps at 720p.
            let player = LocalMediaPlayer::open_playback_with_cancel(
                path,
                0.,
                None,
                false,
                true,
                &AtomicBool::new(false),
            )
            .map_err(|_| format!("layer_{}_open_failed", i + 1))?;
            let meta = player.metadata();
            if !meta.is_animated || !meta.fps.is_finite() || meta.fps < 2. {
                return Err(format!("layer_{}_not_video", i + 1));
            }
            // Prepare the exact uploads and warm up the real pipelines before
            // starting the four playback clocks or the measured interval.
            let (w, h, pixels) = player
                .initial_frame()
                .ok_or_else(|| format!("layer_{}_no_frame", i + 1))?;
            if (w, h, pixels.len()) != (WIDTH, HEIGHT, BYTES)
                || !gpu.try_upload_decoded_layer_texture(i, w, h, &pixels)
            {
                return Err(format!("layer_{}_expected_1080p", i + 1));
            }
            media.push(json!({"layer":i+1,"codec":meta.codec,"fps":meta.fps,
                "size":[w,h],"decoder_fallback":player.hardware_fallback().is_some()}));
            players.push(player);
        }
        log.record(json!({"event":"inputs","media":media}))?;
        let mut stage = Self {
            players,
            gpu,
            scene: StageCompositeParams::default(),
        };
        stage.draw(0.)?;
        Ok(stage)
    }

    fn draw(&mut self, t: f32) -> Result<RenderedFrame, String> {
        let s = &mut self.scene;
        s.time_sec = t;
        s.beat_phase = (2. * t).fract();
        // Preserve a visible contribution from all four layers. Deliberately
        // no strobe, fades to black, synthetic sources or protective stills.
        for (i, mode) in [
            BlendModeGpu::Alpha,
            BlendModeGpu::Screen,
            BlendModeGpu::Add50,
            BlendModeGpu::Alpha,
        ]
        .into_iter()
        .enumerate()
        {
            let layer = &mut s.layers[i];
            layer.active = true;
            layer.blend = mode;
            layer.opacity = if i == 0 {
                1.
            } else {
                0.28 + 0.10 * (t + i as f32).sin()
            };
        }
        s.layers[0].fx.chroma_enabled = true;
        s.layers[0].fx.chroma_sat = 1.17;
        s.fx.rgb_shift_enabled = true;
        s.fx.rgb_shift_px = 2. + t.sin();
        s.fx.vignette_enabled = true;
        s.fx.vignette_radius = 0.85;
        s.fx.vignette_mix = 0.35;
        // This API cannot silently retry on the CPU, unlike render_composite.
        self.gpu
            .try_render_realtime(s, &SliceWarpInput::default(), [WIDTH, HEIGHT], None)
            .filter(|frame| (frame.width, frame.height, frame.bgra.len()) == (WIDTH, HEIGHT, BYTES))
            .ok_or_else(|| "gpu_readback_failed".into())
    }

    fn tick(&mut self, start: Instant, stats: &mut Stats) -> Result<(), String> {
        let begin = Instant::now();
        for (i, player) in self.players.iter_mut().enumerate() {
            if player.playback_error().is_some() {
                return Err(format!("layer_{}_decoder_failed", i + 1));
            }
            if let Some((w, h, pixels)) = player.poll_latest_frame() {
                if (w, h, pixels.len()) != (WIDTH, HEIGHT, BYTES)
                    || !self.gpu.try_upload_decoded_layer_texture(i, w, h, &pixels)
                {
                    return Err(format!("layer_{}_upload_failed", i + 1));
                }
                stats.upload(i, micros(start.elapsed()), &pixels);
            }
        }
        let render_start = Instant::now();
        let frame = self.draw(start.elapsed().as_secs_f32())?;
        let done = Instant::now();
        stats.frame(
            micros(done - start),
            micros(done - render_start),
            &frame.bgra,
        );
        drop(frame);
        stats.work(micros(begin.elapsed()));
        Ok(())
    }
}

fn micros(t: Duration) -> u64 {
    t.as_micros() as u64
}

fn measure(c: &Config<'_>, log: &mut Journal) -> Result<(u8, Value), String> {
    log.record(json!({
        "event":"start","schema":1,"pid":std::process::id(),"version":env!("CARGO_PKG_VERSION"),
        "target_s":c.seconds,"target_fps":c.fps,"size":[WIDTH,HEIGHT],"layers":4,
        "path":"local_video_hd -> GPU blend + FX -> Program BGRA readback",
        "fx":["L1 Chroma","Master RGB shift","Master Vignette"],
        "not_tested":["desktop","external_display","NDI","Spout","MIDI","audio","network"],
        "thresholds":metrics::thresholds(),"memory":memory::thresholds(),
    }))?;
    c.check_stop()?;
    let warmup = Instant::now();
    let mut stage = Stage::open(c, log)?;
    let mut stats = Stats::default();
    let mut memory = Memory::new(stage.gpu.adapter_name());
    memory.sample(0);
    c.check_stop()?;
    log.record(
        json!({"event":"ready","warmup_us":micros(warmup.elapsed()),"memory":memory.report()}),
    )?;

    let start = Instant::now();
    let limit = Duration::from_secs(c.seconds);
    let mut slot = 0_u64;
    let mut last_check = 0;
    let mut last_sample = 0;
    let mut alerted = false;
    let result = loop {
        let next = Duration::from_secs_f64(slot as f64 / c.fps as f64).min(limit);
        if let Some(wait) = next.checked_sub(start.elapsed()) {
            thread::sleep(wait);
        }
        let elapsed = start.elapsed();
        if elapsed.as_secs() > last_check {
            last_check = elapsed.as_secs();
            if let Err(reason) = c.check_stop() {
                break Err(reason);
            }
        }
        if elapsed >= limit {
            break Ok(());
        }
        if let Err(reason) = stage.tick(start, &mut stats) {
            break Err(reason);
        }
        let elapsed = start.elapsed();
        if elapsed.as_secs() / memory::PERIOD_S > last_sample / memory::PERIOD_S {
            last_sample = elapsed.as_secs();
            memory.sample(last_sample);
            log.record(json!({"event":"progress","stats":stats.report(micros(elapsed)),"memory":memory.report()}))?;
        }
        if !alerted && stats.alert(micros(elapsed)) {
            alerted = true;
            log.record(json!({"event":"alert","stats":stats.report(micros(elapsed))}))?;
        }
        // Skip overdue slots after a stall; never replay a backlog of ticks.
        slot += 1;
        let due = (start.elapsed().as_nanos() * u128::from(c.fps) / 1_000_000_000) as u64;
        if due > slot {
            stats.skipped_slots += due - slot;
            slot = due;
        }
    };
    let elapsed = start.elapsed();
    if elapsed.as_secs() > last_sample {
        memory.sample(elapsed.as_secs());
    }
    let mut failures = stats.failures(micros(elapsed), c.fps);
    memory.failures(&mut failures);
    let enough = memory.sufficient(elapsed.as_secs());
    let code = match &result {
        Err(reason) if reason == STOP => 4,
        Err(_) => 1,
        _ if elapsed < limit => 1,
        _ if !failures.is_empty() => 3,
        _ if c.seconds >= EIGHT_HOURS && !enough => 5,
        _ => 0,
    };
    // A crash/stall in decoder shutdown also leaves no passing end record.
    drop(stage);
    Ok((
        code,
        json!({
            "reason":result.err(),"failures":failures,"memory_coverage_sufficient":enough,
            "stats":stats.report(micros(elapsed)),"memory":memory.report(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(out: &Path) -> Vec<String> {
        [
            "--stage-soak",
            "28800",
            out.to_str().unwrap(),
            "1.mp4",
            "2.mp4",
            "3.mp4",
            "4.mp4",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn isolated_cli_is_strict_about_shape_duration_and_fps() {
        let mut a = args(Path::new("run.jsonl"));
        let c = Config::parse(&a).unwrap();
        assert_eq!((c.fps, c.seconds), (30, EIGHT_HOURS));
        assert_eq!(c.stop, Path::new("run.jsonl.stop"));
        a.push("60".into());
        assert_eq!(Config::parse(&a).unwrap().fps, 60);
        a.push("--demo-on-air".into());
        assert!(Config::parse(&a).is_none());
        a.truncate(7);
        a[1] = "86401".into();
        assert!(Config::parse(&a).is_none());
        a[1] = "2".into();
        a[6] = "--demo-on-air".into();
        assert!(Config::parse(&a).is_none());
    }

    #[test]
    fn interruption_is_durable_no_clobber_and_never_starts_a_device() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.jsonl");
        let a = args(&path);
        fs::write(path.with_extension("jsonl.stop"), b"").unwrap();
        assert_eq!(run(&a), ExitCode::from(4));
        let original = fs::read_to_string(&path).unwrap();
        let end: Value = serde_json::from_str(original.lines().last().unwrap()).unwrap();
        assert_eq!(end["status"], "interrupted");
        assert_eq!(end["offscreen_8h_pass"], false);
        assert_eq!(run(&a), ExitCode::FAILURE);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn missing_input_fails_before_renderer_initialization() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.jsonl");
        let mut a = args(&path);
        a[3] = dir.path().join("absent.mp4").display().to_string();
        assert_eq!(run(&a), ExitCode::FAILURE);
        let journal = fs::read_to_string(path).unwrap();
        assert!(journal.contains("layer_1_unavailable"));
        assert!(!journal.contains("absent.mp4"));
    }
}
