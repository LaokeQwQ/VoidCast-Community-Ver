use super::*;

fn files(path: &Path) -> [Option<File>; 4] {
    let slot = || File {
        key: (0, 1),
        path: path.to_string_lossy().into_owned(),
        clip: ClipTransport::default(),
        launch: true,
    };
    [Some(slot()), None, Some(slot()), None]
}

#[test]
fn column_motion_composes_moving_generators_and_fx_without_a_take() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_arena_column(0).unwrap();
    assert!(ws.preview_storyboard());
    let fx = crate::fx::new_slot(4).unwrap();
    ws.arena.layer_effects[0].push(fx.clone());
    ws.clip_matrix
        .slot_mut(0, 1)
        .unwrap()
        .clip_effects
        .push(fx.clone());
    ws.arena.effects_stack.push(fx);
    let check = ws.column_check(1, Default::default());
    let slots = ws.clip_matrix.slots.clone();
    let serial = ws.take_serial();
    let session = Session::new(&ws, Default::default());
    let mut player = None;
    let request = |elapsed: f32| Request {
        ticket: 1,
        plan: Some(session.plan.clone()),
        elapsed,
        scene: program::review_scene(
            &ws,
            &check,
            1. + elapsed,
            elapsed,
            program::AudioSignal::Demo,
            &program::AudioMotion::default(),
        )
        .unwrap(),
        posters: Default::default(),
        size: [96, 54],
    };
    let mut first = request(0.);
    let mut second = request(0.73);
    assert!(first.scene.fx.mirror_x);
    assert!(!first.scene.fx.rack.is_empty());
    assert!(!first.scene.layers[0].clip_fx.is_empty());
    assert!(!first.scene.layers[0].fx.rack.is_empty());
    assert_ne!(
        first.scene.layers[0].playhead,
        second.scene.layers[0].playhead
    );
    let Sample::Frame {
        frame: before,
        fallback: false,
    } = render(&mut player, &mut first).unwrap()
    else {
        panic!("generator did not start");
    };
    let Sample::Frame {
        frame: after,
        fallback: false,
    } = render(&mut player, &mut second).unwrap()
    else {
        panic!("generator did not advance");
    };
    assert_ne!(before.bgra, after.bgra);
    assert_eq!(ws.take_serial(), serial);
    assert_eq!(ws.clip_matrix.slots, slots);
    assert!(ws.arena.selected_clip.is_none());
    drop(session);
    assert!(matches!(
        render(&mut player, &mut second),
        Err(SketchError::Changed)
    ));
}

#[test]
fn column_motion_rejects_a_new_assignment_project_live_mode_or_focus() {
    let mut ws = StudioWorkspace::new();
    let place = |ws: &mut StudioWorkspace| {
        ws.place_slot_media(
            0,
            1,
            "never-open.mp4".into(),
            "clip".into(),
            "MP4".into(),
            (64, 36),
        )
        .unwrap();
    };
    place(&mut ws);
    assert!(ws.preview_storyboard());
    let file = File::capture(&ws, (0, 1), "never-open.mp4", LaneAction::Launch).unwrap();
    let session = Session::new(&ws, [Some(file), None, None, None]);
    assert!(session.current(&ws));
    let mut replacement = ws.clone();
    place(&mut replacement);
    assert!(!session.current(&replacement));
    ws.mode = StudioMode::OnAir;
    assert!(!session.current(&ws));
    ws.mode = StudioMode::Authoring;
    ws.select_clip_for_preview(0, 2).unwrap();
    assert!(!session.current(&ws));
    assert!(ws.preview_storyboard());
    assert!(session.current(&ws));
    ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
    assert!(!session.current(&ws));
    let token = session.plan.clone();
    drop(session);
    assert!(token.stopped());
}

#[test]
fn column_motion_failed_rows_use_only_their_own_posters_without_retrying() {
    let ws = StudioWorkspace::new();
    let dir = tempfile::tempdir().unwrap();
    let session = Session::new(&ws, files(&dir.path().join("missing.png")));
    let mut player = Player::new(session.plan.clone());
    let poster = Arc::new(vec![20, 30, 45, 255]);
    let mut art: Posters = Default::default();
    art[0] = Some((1, 1, poster.clone()));
    assert_eq!(player.fill(&mut art, 0., 0.), Ok(None));
    assert!(player.readers[0].failed);
    assert!(player.readers[2].last.is_none());
    assert_eq!(
        player.fill(&mut art, 0.1, 0.),
        Err(SketchError::MissingPoster)
    );
    art[2] = Some((1, 1, Arc::new(vec![70, 50, 10, 255])));
    assert_eq!(player.fill(&mut art, 0.2, 0.), Ok(Some(true)));
    assert!(Arc::ptr_eq(&art[0].as_ref().unwrap().2, &poster));
    assert!(player.readers.iter().all(|row| row.video.is_none()));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn column_motion_warms_one_new_file_per_frame_without_a_poster() {
    let ws = StudioWorkspace::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cold.png");
    image::RgbaImage::from_pixel(64, 36, image::Rgba([230, 6, 2, 255]))
        .save(&path)
        .unwrap();
    let session = Session::new(&ws, files(&path));
    let mut player = Player::new(session.plan.clone());
    let mut pixels = Default::default();
    assert_eq!(player.fill(&mut pixels, 0., 0.), Ok(None));
    assert!(player.readers[0].video.is_some());
    assert!(player.readers[2].video.is_none());
    assert_eq!(player.fill(&mut pixels, 0.12, 0.), Ok(Some(false)));
    for i in [0, 2] {
        assert_eq!(&pixels[i].as_ref().unwrap().2[..4], &[2, 6, 230, 255]);
    }
    drop(session);
    assert_eq!(
        player.fill(&mut pixels, 0.25, 0.),
        Err(SketchError::Changed)
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
#[ignore = "Requires local FFmpeg; generates a silent two-layer MP4/GIF fixture"]
fn column_motion_both_video_and_gif_move_after_the_first_loop() {
    let ws = StudioWorkspace::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loop.mp4");
    let gif = dir.path().join("loop.gif");
    for output in [&path, &gif] {
        assert!(voidcast_native::media::ffmpeg_command()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=12",
                "-an",
                "-t",
                "1"
            ])
            .arg(output)
            .status()
            .unwrap()
            .success());
    }
    let mut sources = files(&path);
    sources[2].as_mut().unwrap().path = gif.to_string_lossy().into_owned();
    let session = Session::new(&ws, sources);
    let mut player = Player::new(session.plan.clone());
    let mut pixels: Posters = Default::default();
    assert_eq!(player.fill(&mut pixels, 0., 0.), Ok(None));
    assert_eq!(player.fill(&mut pixels, 0., 0.), Ok(Some(false)));
    let start = Instant::now();
    let mut prior: Option<Posters> = None;
    let mut moved = [false; 2];
    while !moved.into_iter().all(|v| v) {
        std::thread::sleep(Duration::from_millis(100));
        let elapsed = start.elapsed().as_secs_f32();
        assert!(elapsed < 6.);
        assert_eq!(player.fill(&mut pixels, elapsed, 0.), Ok(Some(false)));
        if let Some(first) = &prior {
            moved[0] |= first[0] != pixels[0];
            moved[1] |= first[2] != pixels[2];
        } else if elapsed > 1.25 {
            prior = Some(pixels.clone());
        }
    }
}
