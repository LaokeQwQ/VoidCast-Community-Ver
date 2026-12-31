//! Offline conversion and decode preflight for live sets.
use std::{
    env,
    io::{self, BufRead},
    path::PathBuf,
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use voidcast_native::media::{
    LocalMediaPlayer,
    convert::{Options, Profile, available_profiles, transcode},
    probe_media_metadata,
};

const USAGE: &str = "voidcast-convert --list
voidcast-convert --probe INPUT
voidcast-convert --check INPUT [INPUT ...]
voidcast-convert --soak SECONDS INPUT [INPUT ...] (up to four concurrent streams)
voidcast-convert PROFILE INPUT OUTPUT [--height N] [--fps N] [--mute]
Profiles: dxv, hap, hap-alpha, hap-q, prores422, prores4444, h264.
H.264 uses MP4. All other profiles use MOV. Existing outputs are never overwritten.
Type q and press Enter to cancel. Set VOIDCAST_FFMPEG_DIR for a specific toolchain.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let action = args.next().ok_or(USAGE)?;
    match action.to_str().ok_or(USAGE)? {
        "-h" | "--help" => println!("{USAGE}"),
        "--list" if args.len() == 0 => {
            for p in available_profiles()? {
                println!("{}\t{}\t.{}", p.slug(), p.label(), p.extension());
            }
        }
        "--probe" if args.len() == 1 => {
            let m = probe_media_metadata(PathBuf::from(args.next().unwrap()))?;
            println!(
                "{}\t{}x{}\t{:.3} fps\t{:.3} s\t{}",
                m.codec, m.width, m.height, m.fps, m.duration_sec, m.path
            );
        }
        "--soak" if (2..=5).contains(&args.len()) => {
            let seconds = args
                .next()
                .and_then(|s| s.to_str()?.parse::<u64>().ok())
                .filter(|s| (1..=86400).contains(s))
                .ok_or(USAGE)?;
            let mut streams = Vec::new();
            for arg in args {
                let path = PathBuf::from(arg);
                let player = LocalMediaPlayer::open(&path)?;
                if !player.metadata().is_animated {
                    return Err(format!("expected an animated clip: {}", path.display()));
                }
                if let Some(reason) = player.hardware_fallback() {
                    eprintln!("Software fallback for {}: {reason}", path.display());
                }
                streams.push((player, 0u64, Duration::ZERO, Duration::ZERO));
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(seconds) {
                for (p, count, last, gap) in &mut streams {
                    if let Some(error) = p.playback_error() {
                        return Err(format!("{}: {error}", p.metadata().path));
                    }
                    if p.poll_latest_frame().is_some() {
                        let now = start.elapsed();
                        *gap = (*gap).max(now - *last);
                        *last = now;
                        *count += 1;
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
            let elapsed = start.elapsed();
            let mut failed = false;
            for (p, count, last, gap) in streams {
                let m = p.metadata();
                let worst = gap.max(elapsed - last);
                println!(
                    "{}\t{count} frames\t{:.2}/{:.2} fps\t{} ms max gap\t{}",
                    m.codec,
                    count as f32 / elapsed.as_secs_f32(),
                    m.fps,
                    worst.as_millis(),
                    m.path
                );
                failed |= count < 2 && elapsed.as_secs_f32() * m.fps >= 2.;
            }
            if failed {
                return Err("a clip did not advance".into());
            }
        }
        "--check" if args.len() > 0 => {
            let mut failed = 0;
            for arg in args {
                let path = PathBuf::from(arg);
                let start = Instant::now();
                match LocalMediaPlayer::open(&path) {
                    Ok(mut p) if p.playback_error().is_none() => {
                        if let Some(reason) = p.hardware_fallback() {
                            eprintln!("Software fallback for {}: {reason}", path.display());
                        }
                        let Some((width, height, _)) = p.poll_latest_frame() else {
                            eprintln!("no first frame\t{}", path.display());
                            failed += 1;
                            continue;
                        };
                        println!(
                            "{}\t{width}x{height}\t{} ms\t{}",
                            p.metadata().codec,
                            start.elapsed().as_millis(),
                            path.display()
                        );
                    }
                    Ok(p) => {
                        eprintln!(
                            "{}\t{}",
                            p.playback_error().unwrap_or_default(),
                            path.display()
                        );
                        failed += 1;
                    }
                    Err(e) => {
                        eprintln!("{e}\t{}", path.display());
                        failed += 1;
                    }
                }
            }
            if failed != 0 {
                return Err(format!("Failed to open {failed} clip(s)"));
            }
        }
        name => {
            let profile = Profile::ALL
                .into_iter()
                .find(|p| p.slug() == name)
                .ok_or(USAGE)?;
            let input = PathBuf::from(args.next().ok_or(USAGE)?);
            let output = PathBuf::from(args.next().ok_or(USAGE)?);
            let mut options = Options {
                profile,
                max_height: None,
                fps: None,
                audio: true,
                trim_in_sec: None,
                trim_out_sec: None,
            };
            while let Some(flag) = args.next() {
                let mut number = || {
                    args.next()
                        .and_then(|s| s.to_str()?.parse::<u32>().ok())
                        .ok_or(USAGE)
                };
                match flag.to_str() {
                    Some("--height") => options.max_height = Some(number()?),
                    Some("--fps") => options.fps = Some(number()?),
                    Some("--mute") => options.audio = false,
                    _ => return Err(USAGE.into()),
                }
            }
            static CANCEL: AtomicBool = AtomicBool::new(false);
            thread::spawn(|| {
                for line in io::stdin().lock().lines().map_while(Result::ok) {
                    if line.trim().eq_ignore_ascii_case("q") {
                        CANCEL.store(true, Ordering::Release);
                        break;
                    }
                }
            });
            let result = transcode(&input, &output, options, &CANCEL, |p| {
                let percent = p
                    .fraction
                    .map_or("--".to_owned(), |f| format!("{}", (f * 100.) as u32));
                eprintln!("{percent}%\t{} frames\t{:.2}s", p.frame, p.seconds);
            })?;
            println!(
                "{}\t{}x{}\t{}",
                result.codec, result.width, result.height, result.path
            );
        }
    }
    Ok(())
}
