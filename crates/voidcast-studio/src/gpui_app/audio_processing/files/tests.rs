use super::*;
use std::sync::atomic::AtomicBool;

fn job(cancel: &AtomicBool) -> Job<'_> {
    Job {
        cancel,
        en: true,
        progress: &|_| {},
    }
}

#[test]
fn file_filter_is_case_insensitive_without_io() {
    for path in ["not-here/Starter.WaV", "A.MOV", "a.OPUS", "F.avi"] {
        assert!(supported(Path::new(path)));
    }
    for path in ["test.m3u8", "A.mp3.exe", "file", "test.wav.bak"] {
        assert!(!supported(Path::new(path)));
    }
}

#[test]
fn meter_is_finite_and_gain_is_fixed_and_capped() {
    let cancel = AtomicBool::new(false);
    let j = job(&cancel);
    let normal=Meter::parse(b"[Parsed_loudnorm_0 @ a]\r\n{\r\n\"input_i\":\"-24.52\",\"input_tp\":\"-7.0\"}\nsize=N/A\nout_time_us=2043375\nprogress=end",&j).unwrap();
    assert_eq!(normal.gain(Some(-10), false), 5.75);
    assert_eq!(normal.gain(Some(-10), true), 5.);
    assert_eq!(normal.gain(None, false), 0.);
    assert!((normal.gain(Some(-30), false) + 5.48).abs() < 0.001);
    assert!((normal.seconds - 2.043375).abs() < 0.0001);
    let quiet = Meter {
        lufs: -57.,
        peak: -45.,
        seconds: 4.,
    };
    assert_eq!(quiet.gain(Some(-14), false), 12.);
    for bad in ["-inf", "NaN", "1e20", "-69.1"] {
        let log = format!("[Parsed_loudnorm_1] {{\"input_i\":\"{bad}\",\"input_tp\":\"-10\"}}");
        assert!(Meter::parse(log.as_bytes(), &j).is_err());
    }
}

#[test]
fn probe_skips_cover_art_and_blocks_missing_or_ambiguous_audio() {
    let cancel = AtomicBool::new(false);
    let j = job(&cancel);
    let audio = r#"{"index":1,"codec_type":"audio","channels":2,"duration":"4.0"}"#;
    let cover = r#"{"index":0,"codec_type":"video","disposition":{"attached_pic":1}}"#;
    let video = r#"{"index":0,"codec_type":"video","width":160,"height":90,"codec_name":"h264"}"#;
    let parse = |s: &str, secs: u16| {
        Info::parse(
            format!(r#"{{"streams":[{s}],"format":{{"duration":"{secs}.0"}}}}"#).as_bytes(),
            &j,
        )
    };
    let original = parse(&format!("{cover},{audio}"), 4).unwrap();
    assert_eq!(original.ext(Path::new("song.m4a")), "wav");
    assert_eq!(original.audio, 1);
    assert!(parse(&format!("{audio},{audio}"), 4).is_err());
    assert!(parse(audio, 3601).is_err());
    assert!(parse(video, 4).is_err());
    let clip = parse(&format!("{video},{audio}"), 4).unwrap();
    assert!(!clip.matches(&original, 2));
    assert!(clip.matches(&clip, 2));
    assert_eq!(clip.ext(Path::new("clip.mp4")), "mp4");
}

#[test]
fn raw_audio_must_be_finite_stereo_and_keep_length() {
    let cancel = AtomicBool::new(false);
    let j = job(&cancel);
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("test.f32le");
    for bytes in [
        vec![],
        vec![0; 4],
        vec![0; 16],
        f32::NAN.to_le_bytes().repeat(2),
    ] {
        fs::write(&f, bytes).unwrap();
        assert!(validate_pcm(&f, Some(8), 16, &j).is_err());
    }
    fs::write(&f, [0; 8]).unwrap();
    assert_eq!(validate_pcm(&f, Some(8), 8, &j).unwrap(), 8);
    cancel.store(true, Ordering::Release);
    assert!(validate_pcm(&f, Some(8), 8, &j).is_err());
}

#[test]
fn publishing_is_exclusive_and_respects_cancellation() {
    let cancel = AtomicBool::new(false);
    let j = job(&cancel);
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("clip.wav");
    fs::write(&src, b"original").unwrap();
    let copy = d.path().join("clip - Gain.wav");
    fs::write(&copy, b"old").unwrap();
    let staging = d.path().join("staged.wav");
    fs::write(&staging, b"new").unwrap();
    let dest = tools::commit(&src, &staging, " - Gain", &j).unwrap();
    assert_eq!(dest, d.path().join("clip - Gain (2).wav"));
    assert_eq!(fs::read(&dest).unwrap(), b"new");
    assert_eq!(fs::read(&src).unwrap(), b"original");
    assert_eq!(fs::read(&copy).unwrap(), b"old");
    fs::write(&staging, b"cancelled").unwrap();
    cancel.store(true, Ordering::Release);
    assert!(tools::commit(&src, &staging, " - Gain", &j).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 3);
}

#[test]
fn hung_media_tool_cancels_and_times_out_without_waiting_for_output() {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    const ENV: &str = "VOIDCAST_TEST_SLOW_GAIN_TOOL";
    if std::env::var_os(ENV).is_some() {
        thread::sleep(Duration::from_secs(30));
        return;
    }
    let tool = || {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.arg("hung_media_tool_cancels_and_times_out_without_waiting_for_output")
            .env(ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        cmd
    };
    let cancel = AtomicBool::new(false);
    let j = job(&cancel);
    let start = Instant::now();
    assert!(
        j.run(&mut tool(), false, Duration::from_millis(110))
            .unwrap_err()
            .contains("timed out")
    );
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::Release);
        });
        assert_eq!(
            j.run(&mut tool(), false, Duration::from_secs(5))
                .unwrap_err(),
            "Cancelled."
        );
    });
    assert!(start.elapsed() < Duration::from_secs(8));
}
