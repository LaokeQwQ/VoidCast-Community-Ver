use super::*;

fn pulse_train(bpm: usize, seconds: usize) -> Vec<u8> {
    let period = RATE * 60 / bpm;
    (0..seconds * RATE)
        .flat_map(|n| {
            let signal = if n % period < RATE / 24 {
                let t = n as f32 / RATE as f32;
                24000. * (62. * std::f32::consts::TAU * t).sin()
            } else {
                0.
            };
            (signal as i16).to_le_bytes()
        })
        .collect()
}

#[test]
fn labels_require_repeatable_onsets_not_noise_or_a_short_fragment() {
    let cancel = AtomicBool::new(false);
    assert_eq!(classify(&[], &cancel), Some(Analysis::Unreadable));
    assert_eq!(classify(&[1], &cancel), Some(Analysis::Unreadable));
    assert_eq!(
        classify(&vec![0; MAX_BYTES + 2], &cancel),
        Some(Analysis::Unreadable)
    );
    assert_eq!(
        classify(&vec![0; MAX_BYTES], &cancel),
        Some(Analysis::Silent)
    );
    assert_eq!(
        classify(&pulse_train(120, 2), &cancel),
        Some(Analysis::Uncertain)
    );
    assert_eq!(
        classify(&vec![42; MAX_BYTES], &cancel),
        Some(Analysis::Uncertain)
    );
    assert_eq!(classify(&pulse_train(120, 6), &AtomicBool::new(true)), None);
}

#[test]
fn accepts_stable_percussion_but_abstains_on_two_conflicting_tempos() {
    let cancel = AtomicBool::new(false);
    for bpm in [120, 124, 126, 128, 132, 140] {
        assert_eq!(
            classify(&pulse_train(bpm, 8), &cancel),
            Some(Analysis::Tempo(bpm as u16, Some(MoodTag::Driving)))
        );
    }
    let mut unstable = pulse_train(90, 6);
    unstable.extend(pulse_train(133, 6));
    assert_eq!(classify(&unstable, &cancel), Some(Analysis::Uncertain));
}

#[test]
fn no_unknown_drives_shares_urls_or_manifests() {
    let cancel = AtomicBool::new(false);
    for raw in [
        "https://example.invalid/song.mov",
        r"\\host\share\music.mp4",
        r"\\?\UNC\host\music.avi",
        "relative.mov",
        "C:/media/file.mp4:extra.mov",
        "C:/media/../file.mov",
        "C:/media/CON.mov",
        "C:/media/list.m3u8",
    ] {
        assert!(local_file(Path::new(raw), &cancel, Purpose::Deck).is_none());
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("check & mix.mkv");
    std::fs::write(&path, b"data").unwrap();
    assert!(local_file(&path, &AtomicBool::new(true), Purpose::Deck).is_none());
    let input = local_file(&path, &cancel, Purpose::Deck).unwrap();
    let cmd = command(&path, &input, Purpose::Deck).unwrap();
    #[cfg(windows)]
    let name = path.to_str().unwrap().trim_start_matches(r"\\?\");
    #[cfg(target_os = "macos")]
    let name = "/dev/fd/0";
    let args = cmd
        .get_args()
        .map(|arg| arg.to_str().unwrap())
        .collect::<Vec<_>>();
    assert!(args
        .windows(2)
        .any(|v| v == ["-protocol_whitelist", "file"]));
    assert!(!args.contains(&"-ss"));
    assert!(args.windows(2).any(|v| v
        == [
            "-format_whitelist",
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,ogg"
        ]));
    assert!(args.windows(2).any(|v| v == ["-i", name]));
    assert!(args.windows(2).any(|v| v == ["-map", "0:a:0"]));
    assert!(args.windows(2).any(|v| v == ["-t", "12"]));
    assert_eq!(args.last(), Some(&"pipe:1"));
}

#[test]
fn partial_empty_and_redirected_inputs_never_reach_the_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cancel = AtomicBool::new(false);
    for name in [
        "draft.partial.mp4",
        "movie.PARTIAL.mov",
        ".clip.voidcast-render-123.mov",
    ] {
        let path = root.join(name);
        std::fs::write(&path, b"work in progress").unwrap();
        assert!(local_file(&path, &cancel, Purpose::Deck).is_none());
    }
    let empty = root.join("empty.mp4");
    std::fs::write(&empty, []).unwrap();
    assert!(local_file(&empty, &cancel, Purpose::Deck).is_none());
    #[cfg(target_os = "macos")]
    {
        let file = root.join("source.mp4");
        std::fs::write(&file, b"test").unwrap();
        let alias = root.join("link.mp4");
        std::os::unix::fs::symlink(&file, &alias).unwrap();
        assert!(local_file(&alias, &cancel, Purpose::Deck).is_none());
        let parent = root.join("alias");
        std::os::unix::fs::symlink(&root, &parent).unwrap();
        assert!(local_file(&parent.join("source.mp4"), &cancel, Purpose::Deck).is_none());
    }
    let dummy = Path::new("relative.mov");
    assert_eq!(
        decode(dummy, &cancel, Instant::now()),
        Some(Analysis::Timeout)
    );
    assert_eq!(
        decode(dummy, &cancel, Instant::now() + DECODE_LIMIT),
        Some(Analysis::NotLocal)
    );
    cancel.store(true, Ordering::Release);
    assert_eq!(decode(dummy, &cancel, Instant::now() + DECODE_LIMIT), None);
}

#[test]
fn groove_pcm_is_explicit_local_and_bounded() {
    let cancel = AtomicBool::new(false);
    for raw in [
        "relative.wav",
        "file:///media/track.mp3",
        "https://example.invalid/song.flac",
        r"\\host\share\live.m4a",
        r"\\?\UNC\host\audio.ogg",
        "C:/media/../track.mp3",
        "C:/media/CON.aiff",
        "C:/media/sound.wav:extra.aac",
    ] {
        assert_eq!(
            groove_pcm(Path::new(raw), 0, &cancel),
            Err(GrooveError::NotLocal)
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in [
        "part.PARTIAL.wav",
        ".clip.voidcast-render-123.m4a",
        "playlist.m3u8",
        "still.png",
        "drawing.webp",
    ] {
        let path = root.join(name);
        std::fs::write(&path, b"ineligible").unwrap();
        assert_eq!(groove_pcm(&path, 5, &cancel), Err(GrooveError::NotLocal));
    }
    let path = root.join("check & mix.WAV");
    std::fs::write(&path, []).unwrap();
    assert_eq!(groove_pcm(&path, 0, &cancel), Err(GrooveError::Unreadable));
    std::fs::write(&path, b"test").unwrap();
    assert_eq!(
        decode(&path, &cancel, Instant::now() + DECODE_LIMIT),
        Some(Analysis::NotLocal)
    );
    let pick = Purpose::Groove { start_seconds: 123 };
    assert_eq!(
        with_pcm(&path, &cancel, Instant::now(), pick, Some),
        Err(GrooveError::Timeout)
    );
    #[cfg(target_os = "macos")]
    {
        let link = root.join("shortcut.wav");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(groove_pcm(&link, 0, &cancel), Err(GrooveError::NotLocal));
    }
    let file = local_file(&path, &cancel, pick).unwrap();
    let cmd = command(&path, &file, pick).unwrap();
    let args = cmd
        .get_args()
        .map(|s| s.to_str().unwrap())
        .collect::<Vec<_>>();
    assert!(args.windows(3).any(|v| v == ["-ss", "123", "-i"]));
    for pair in [
        ["-protocol_whitelist", "file"],
        ["-threads", "1"],
        ["-filter_threads", "1"],
        ["-map", "0:a:0"],
        ["-t", "12"],
        ["-ac", "1"],
        ["-ar", "16000"],
        ["-f", "s16le"],
    ] {
        assert!(args.windows(2).any(|v| v == pair));
    }
    assert_eq!(args.last(), Some(&"pipe:1"));
    #[cfg(target_os = "macos")]
    assert!(args.windows(2).any(|v| v == ["-i", "/dev/fd/0"]));
    let formats = args
        .windows(2)
        .find(|v| v[0] == "-format_whitelist")
        .unwrap()[1];
    for format in [
        "wav", "mp3", "flac", "aac", "aiff", "ogg", "mov", "matroska",
    ] {
        assert!(formats.split(',').any(|s| s == format));
    }
    cancel.store(true, Ordering::Release);
    assert_eq!(groove_pcm(&path, 0, &cancel), Err(GrooveError::Cancelled));
}

#[test]
#[ignore = "Requires FFmpeg with WAV/PCM; uses only generated silence and a short test pulse"]
fn groove_pcm_seeks_without_reading_past_twelve_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("借拍 & offset.wav");
    let cancel = AtomicBool::new(false);
    let second = 2 * RATE;
    let mut pcm = vec![0; 13 * second + second / 2];
    // One 5-ms rectangular pulse, at 1.100 s.
    let at = second + second / 10;
    for pair in pcm[at..at + second / 200].chunks_exact_mut(2) {
        pair.copy_from_slice(&12_345_i16.to_le_bytes());
    }
    let size = pcm.len() as u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((size + 36).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes()); // PCM
    wav.extend(1_u16.to_le_bytes()); // mono
    wav.extend((RATE as u32).to_le_bytes());
    wav.extend((second as u32).to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(&pcm);
    std::fs::write(&path, wav).unwrap();
    for start in [0, 1, 2, 13] {
        let result = groove_pcm(&path, start, &cancel).unwrap();
        let offset = start as usize * second;
        let end = pcm.len().min(offset + MAX_BYTES);
        assert_eq!(result.len(), end - offset);
        assert!(result == pcm[offset..end]);
    }
    assert_eq!(groove_pcm(&path, 99, &cancel), Err(GrooveError::Unreadable));
    let picked = Purpose::Groove { start_seconds: 0 };
    let late_cancel = with_pcm(
        &path,
        &cancel,
        Instant::now() + DECODE_LIMIT,
        picked,
        |_| {
            cancel.store(true, Ordering::Release);
            Some(())
        },
    );
    assert_eq!(late_cancel, Err(GrooveError::Cancelled));
    cancel.store(false, Ordering::Release);
    // Windows holds a no-write/no-delete handle. macOS pins the descriptor
    // instead, so even a successful decoder result must be discarded on change.
    #[cfg(target_os = "macos")]
    {
        let changed = with_pcm(
            &path,
            &cancel,
            Instant::now() + DECODE_LIMIT,
            picked,
            |_| {
                std::fs::write(&path, b"changed").unwrap();
                Some(())
            },
        );
        assert_eq!(changed, Err(GrooveError::Unreadable));
    }
    std::fs::write(&path, b"not a waveform").unwrap();
    assert_eq!(groove_pcm(&path, 0, &cancel), Err(GrooveError::Unreadable));
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}

fn pending() -> (
    Scan,
    mpsc::SyncSender<(Pad, u64, Analysis)>,
    Arc<AtomicBool>,
) {
    let (tx, rx) = mpsc::sync_channel(1);
    let stop = Arc::new(AtomicBool::new(false));
    let task = Task {
        rx,
        page: 0,
        total: 1,
        stop: stop.clone(),
    };
    (
        Scan {
            task: Some(task),
            ..Default::default()
        },
        tx,
        stop,
    )
}

#[test]
fn cancelled_jobs_cannot_repopulate_results_or_change_a_replaced_pad() {
    let done = ((0, 1), 7, Analysis::Tempo(120, None));
    for (page, allowed) in [(10, true), (0, false)] {
        let (mut scan, tx, flag) = pending();
        tx.send(done).unwrap();
        drop(tx);
        assert!(scan.poll(page, allowed));
        assert!(flag.load(Ordering::Acquire));
        assert!(!scan.has_results());
    }
    let (mut scan, tx, _) = pending();
    tx.send(done).unwrap();
    drop(tx);
    assert!(scan.poll(0, true));
    assert_eq!(scan.measured(done.0, 7), Some(done.2));
    assert!(scan.measured(done.0, 8).is_none());
    scan.clear();
    assert!(!scan.has_results());
    assert!(!scan.start(0, vec![]));
}

#[test]
#[ignore = "Requires FFmpeg with Matroska and PCM; generates only a synthetic test pulse"]
fn supervised_ffmpeg_probe_on_local_unicode_path() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("节拍 测试 & PCM.mkv");
    let mut cmd = ffmpeg_command();
    cmd.args([
        "-loglevel",
        "error",
        "-f",
        "s16le",
        "-ar",
        "16000",
        "-ac",
        "1",
        "-i",
        "pipe:0",
        "-c:a",
        "pcm_s16le",
        "-f",
        "matroska",
    ])
    .arg(&path)
    .stdin(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&pulse_train(120, 8))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut scan = Scan::default();
    assert!(scan.start(
        0,
        vec![Source {
            pad: (0, 1),
            epoch: 5,
            path: path.to_str().unwrap().into()
        }]
    ));
    let end = Instant::now() + Duration::from_secs(10);
    while !scan.poll(0, true) {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        scan.measured((0, 1), 5),
        Some(Analysis::Tempo(120, Some(MoodTag::Driving)))
    );
    let borrowed = groove_pcm(&path, 0, &AtomicBool::new(false)).unwrap();
    assert!(borrowed == pulse_train(120, 8));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
