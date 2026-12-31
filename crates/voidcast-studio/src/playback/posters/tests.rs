use super::*;
use crate::playback::{Playback, StudioWorkspace, STAGE_LAYERS};
use crate::workspace::StudioMode;
use std::fs;

fn desk() -> (tempfile::TempDir, PathBuf, StudioWorkspace, Playback) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let mut ws = StudioWorkspace::new();
    ws.eject_all_arena_layers();
    ws.arena.selected_clip = None;
    let mut p = Playback::default();
    p.posters.test_home = Some(home.clone());
    (temp, home, ws, p)
}

fn place(ws: &mut StudioWorkspace, col: u16, path: &Path) {
    ws.place_slot_media(
        0,
        col,
        path.to_string_lossy().into_owned(),
        "local".into(),
        path.extension().unwrap().to_string_lossy().into_owned(),
        (0, 0),
    )
    .unwrap();
}

fn settle(p: &mut Playback, ws: &StudioWorkspace) -> Vec<(Key, Pixels)> {
    let timeout = Instant::now() + Duration::from_secs(15);
    let mut ready = Vec::new();
    loop {
        let u = p.tick(ws);
        assert!(u.errors.is_empty() && u.frames.is_empty() && u.posters.len() <= 1);
        assert!(p.jobs.is_empty() && p.frames.is_empty() && p.info.is_empty());
        assert!(p.errors.is_empty());
        ready.extend(u.posters);
        if p.posters.pending.is_empty()
            && p.posters.running.is_none()
            && p.posters.publish.is_empty()
        {
            return ready;
        }
        assert!(Instant::now() < timeout, "poster lane did not drain");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn source(path: &Path) {
    image::RgbaImage::from_pixel(48, 27, image::Rgba([240, 80, 20, 255]))
        .save(path)
        .unwrap();
}

#[test]
fn a_reimport_cannot_join_a_completed_job_for_an_older_file() {
    let mut queue = Queue::default();
    let a = (0, 0);
    let b = (0, 1);
    let (send, _req) = mpsc::sync_channel(1);
    let (publish, results) = mpsc::sync_channel(1);
    queue.worker = Some(Worker { send, results });
    queue.running = Some(Running {
        batch: Batch {
            path: "same.png".into(),
            keys: vec![a, b],
            work: Work::Generate,
        },
        stop: Arc::new(AtomicBool::new(false)),
    });
    publish.send(Some((1, 1, Arc::new(vec![77; 4])))).unwrap();
    queue.generate(a, "same.png");
    let mut shown = vec![];
    queue.tick(true, true, &mut shown);
    queue.tick(true, true, &mut shown);
    assert_eq!(shown.iter().map(|(key, _)| *key).collect::<Vec<_>>(), [b]);
    assert!(queue.generating());
    assert_eq!(queue.pending[0].keys, [a]);
}

#[test]
fn only_the_five_bundled_samples_can_seed_without_an_explicit_import() {
    let root = Path::new("Studio");
    for path in [
        "Studio/Lessons/随拍光球/media/cyan.png",
        "Studio/assets/samples/stage_kinetic_loop.gif",
    ] {
        assert!(built_in_image(root, path.as_ref()));
    }
    for path in [
        "Studio/Lessons/随拍光球/media/custom.mov",
        "User/Lessons/随拍光球/media/cyan.png",
        "Studio/SomeShow/assets/samples/stage_kinetic_loop.gif",
        "Studio/Lessons/随拍光球/media/../media/pool.png",
    ] {
        assert!(!built_in_image(root, path.as_ref()));
    }
}

#[test]
fn a_cold_page_is_lookup_only_then_import_deduplicates_and_reopens_without_a_player() {
    let (_dir, home, mut ws, mut p) = desk();
    let path = home.join("屏幕 1.png");
    source(&path);
    let stamp = disk::fingerprint(&path).unwrap();
    for col in 0..10 {
        place(&mut ws, col, &path);
    }
    assert!(ws.arena.selected_clip.is_none());
    assert!(
        settle(&mut p, &ws).is_empty(),
        "an uncached page must not decode a PNG"
    );
    assert!(!home.join("cache").exists());
    for _ in 0..100 {
        assert!(p.tick(&ws).posters.is_empty());
    }
    assert!(p.posters.running.is_none() && p.posters.pending.is_empty());

    for col in 0..10 {
        assert!(p.queue_poster(&ws, (0, col)));
    }
    assert_eq!(p.posters.pending.len(), 1);
    let posters = settle(&mut p, &ws);
    assert_eq!(posters.len(), 10);
    for (key, thumb) in &posters {
        assert!(Arc::ptr_eq(&thumb.2, &posters[0].1 .2));
        assert!(!p.frame_ready(*key, ws.clip_transport(*key).unwrap().generation));
        assert!(p.metadata(*key).is_none());
    }
    assert_eq!(disk::load_at(&home, &stamp).as_ref(), Some(&posters[0].1));
    let mut cold = Playback::default();
    cold.posters.test_home = Some(home);
    let loaded = settle(&mut cold, &ws);
    assert_eq!(loaded.len(), 10);
    assert_eq!(loaded[0].1, posters[0].1);
    fs::write(&path, b"replaced").unwrap();
    cold.reset();
    assert!(
        settle(&mut cold, &ws).is_empty(),
        "a stale thumbnail survived replacement"
    );
}

#[test]
fn background_generation_yields_to_performance_and_keeps_an_existing_preview() {
    let (_dir, home, mut ws, mut p) = desk();
    let path = home.join("still.png");
    source(&path);
    ws.select_clip_for_preview(0, 0).unwrap();
    ws.arena.clip_speed = 1.75;
    place(&mut ws, 7, &path);
    assert_eq!(ws.arena.selected_clip, Some((0, 0)));
    assert_eq!(ws.arena.clip_speed, 1.75);
    assert!(p.queue_poster(&ws, (0, 7)));
    p.posters.next_decode = None;
    for (mode, visible, external, take) in [
        (StudioMode::OnAir, true, false, false),
        (StudioMode::Authoring, false, false, false),
        (StudioMode::Authoring, true, true, false),
        (StudioMode::Authoring, true, false, true),
    ] {
        ws.mode = mode;
        ws.arena.take_active = take;
        p.tick_with_visibility(&ws, visible, external);
        assert!(p.generating_posters() && p.posters.worker.is_none());
    }
    ws.arena.take_active = false;
    p.tick(&ws);
    let stop = p.posters.running.as_ref().unwrap().stop.clone();
    p.tick_with_visibility(&ws, true, true);
    assert!(stop.load(Ordering::Acquire));
    p.cancel_posters();
    assert!(!p.generating_posters());
    assert!(settle(&mut p, &ws).is_empty());
    assert_eq!(ws.arena.selected_clip, Some((0, 0)));
}

#[test]
fn stale_mailboxes_never_survive_reassignment_reset_or_rapid_retrigger() {
    let (_dir, home, mut ws, mut p) = desk();
    let path = home.join("same.png");
    source(&path);
    place(&mut ws, 4, &path);
    assert!(p.queue_poster(&ws, (0, 4)));
    p.posters.next_decode = None;
    p.tick(&ws);
    let stop = p.posters.running.as_ref().unwrap().stop.clone();
    place(&mut ws, 4, &path);
    let update = p.tick(&ws);
    assert_eq!(update.removed, [(0, 4)]);
    assert!(update.posters.is_empty());
    assert!(stop.load(Ordering::Acquire));
    p.reset();
    ws.clear_slot(0, 4).unwrap();
    assert!(settle(&mut p, &ws).is_empty());
    assert!(p.posters.publish.is_empty());
    assert!(p.paths.is_empty() && p.media_epochs.is_empty());
}

#[test]
fn closing_a_preview_releases_only_the_unplayed_clip_and_never_cancels_a_take() {
    let (_dir, home, mut ws, mut p) = desk();
    let a = home.join("live.png");
    let b = home.join("preview.png");
    source(&a);
    source(&b);
    place(&mut ws, 6, &a);
    place(&mut ws, 7, &b);
    ws.trigger_clip_live(0, 6).unwrap();
    ws.select_clip_for_preview(0, 7).unwrap();
    let limit = Instant::now() + Duration::from_secs(8);
    while p.frame((0, 6)).is_none() || p.frame((0, 7)).is_none() {
        assert!(p.tick(&ws).errors.is_empty());
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(4));
    }
    let live = p.frame((0, 6)).unwrap().2.clone();
    ws.arena.take_active = true;
    ws.close_clip_preview();
    assert_eq!(ws.arena.selected_clip, Some((0, 7)));
    assert!(ws.arena.take_active);
    ws.arena.take_active = false;
    ws.close_clip_preview();
    assert!(ws.arena.selected_clip.is_none());
    p.tick(&ws);
    assert!(p.frame((0, 7)).is_none());
    assert!(Arc::ptr_eq(&live, &p.frame((0, 6)).unwrap().2));
    assert!(ws.clip_matrix.slot(0, 6).unwrap().active);
}

#[test]
fn explicit_preview_writes_the_first_frame_but_no_cache_ever_satisfies_go() {
    let (_dir, home, mut ws, mut p) = desk();
    let path = home.join("first.png");
    source(&path);
    let key = (0, 5);
    place(&mut ws, 5, &path);
    ws.select_clip_for_preview(0, 5).unwrap();
    let stamp = disk::fingerprint(&path).unwrap();
    let timeout = Instant::now() + Duration::from_secs(6);
    while !p.frame_ready(key, ws.clip_transport(key).unwrap().generation)
        || disk::load_at(&home, &stamp).is_none()
    {
        assert!(p.tick(&ws).errors.is_empty());
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(p.metadata(key).is_some());
    p.reset();
    ws.arena.selected_clip = None;
    assert_eq!(settle(&mut p, &ws).len(), 1);
    p.streams.store(STAGE_LAYERS.len() + 1, Ordering::Release);
    ws.trigger_clip_live(key.0, key.1).unwrap();
    p.tick(&ws);
    assert!(!p.frame_ready(key, ws.clip_transport(key).unwrap().generation));
    assert!(p.metadata(key).is_none());
}

#[test]
fn offline_and_malformed_posters_do_not_latch_playback_errors() {
    let (_dir, home, mut ws, mut p) = desk();
    let path = home.join("bad.png");
    fs::write(&path, b"not image data").unwrap();
    place(&mut ws, 1, &path);
    place(&mut ws, 2, &home.join("missing.mp4"));
    for key in [(0, 1), (0, 2)] {
        assert!(p.queue_poster(&ws, key));
    }
    assert!(settle(&mut p, &ws).is_empty());
    assert!(!home.join("cache").exists());
    assert!(p.retry_error((0, 1)).is_none());
    assert!(p.retry_error((0, 2)).is_none());
}

#[test]
#[ignore = "requires VOIDCAST_FFMPEG_DIR; silent test video"]
fn cached_video_poster_survives_restart_and_only_an_explicit_preview_produces_video() {
    let (_dir, home, mut ws, mut p) = desk();
    let source = home.join("silent video.mp4");
    let ffmpeg = PathBuf::from(std::env::var_os("VOIDCAST_FFMPEG_DIR").unwrap())
        .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX));
    assert!(std::process::Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=yellow:size=512x288:rate=25:duration=1",
            "-an",
            "-c:v",
            "libx264"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    place(&mut ws, 8, &source);
    assert!(p.queue_poster(&ws, (0, 8)));
    let posters = settle(&mut p, &ws);
    assert_eq!(posters.len(), 1);
    let (_, (w, h, thumb)) = &posters[0];
    assert_eq!((*w, *h, thumb.len()), (256, 144, 256 * 144 * 4));
    assert!(thumb[0] < 30 && thumb[1] > 220 && thumb[2] > 220);
    p.reset();
    assert_eq!(posters, settle(&mut p, &ws));
    ws.select_clip_for_preview(0, 8).unwrap();
    let timeout = Instant::now() + Duration::from_secs(15);
    while p.frame((0, 8)).is_none() {
        assert!(p.tick(&ws).errors.is_empty());
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(5));
    }
    let (w, h, _) = p.frame((0, 8)).unwrap();
    assert_eq!((*w, *h), (512, 288));
    p.reset();
    while p.streams.load(Ordering::Acquire) > 0 {
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(5));
    }
}
