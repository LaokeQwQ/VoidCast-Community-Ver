use super::*;

fn frame(size: [u32; 2], value: u8) -> Frame {
    Frame {
        size,
        pixels: Arc::new(vec![value; (size[0] * size[1] * 4) as usize]),
        arrived: Instant::now(),
    }
}

#[test]
fn input_accounting_follows_complete_reads_not_draws_or_discovery() {
    let mut panel = Panel::default();
    let (scan, _scanning) = Worker::fixture(false);
    panel.active = Some(scan);
    assert_eq!(panel.input_epoch(), None);
    assert_eq!(panel.measured_input(), None);

    let (run, _running) = Worker::fixture(true);
    let mut sample = frame([64, 64], 12);
    let start = Instant::now() - Duration::from_millis(800);
    for n in 0..=20 {
        sample.arrived = start + Duration::from_millis(n * 40);
        run.publish(sample.clone());
    }
    panel.active = Some(run);
    let epoch = panel.input_epoch().unwrap();
    // Twenty frames were displaced by the producer without any UI polls.
    assert_eq!(panel.measured_input(), Some(([64, 64], 25.)));
    assert!(panel.active.as_ref().unwrap().take().is_some());
    assert!(panel.active.as_ref().unwrap().take().is_none());
    assert_eq!(panel.measured_input(), Some(([64, 64], 25.)));

    panel.terminal_loss = true;
    assert_eq!(panel.measured_input(), None);
    assert_eq!(panel.input_epoch(), None);
    panel.terminal_loss = false;
    panel.active.as_ref().unwrap().publish(frame([128, 64], 4));
    assert_eq!(panel.input_epoch(), Some(epoch));
    assert_eq!(panel.measured_input(), None);

    let (restart, _restarted) = Worker::fixture(true);
    panel.active = Some(restart);
    assert_ne!(panel.input_epoch().unwrap(), epoch);
    assert_eq!(panel.measured_input(), None);
}

#[test]
fn measuring_requires_progress_but_not_a_visible_thumbnail() {
    let mut gpu = GpuPreviewPipeline::new();
    let mut panel = Panel::default();
    let (run, _status) = Worker::fixture(true);
    panel.active = Some(run);
    let epoch = panel.input_epoch().unwrap();
    assert_eq!(panel.signal_since(), None); // waiting for first frame
    let start = Instant::now() - MIN_PREVIEW - Duration::from_millis(10);
    let mut first = frame([64, 64], 1);
    first.arrived = start;
    panel.active.as_ref().unwrap().publish(first);
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert_eq!(panel.signal_since(), None); // one frozen frame
    panel.active.as_ref().unwrap().publish(frame([64, 64], 2));
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert!(panel.ready() && panel.route(&mut gpu, Default::default()));
    assert_eq!(panel.poll(&mut gpu, false), None);
    assert_eq!(panel.signal_since(), Some(start));
    assert!(!panel.ready() && panel.last_thumb.is_none());
    panel.active.as_ref().unwrap().publish(frame([128, 64], 3));
    assert_eq!(panel.poll(&mut gpu, false), None);
    assert_eq!(panel.input_epoch(), Some(epoch));
    assert_eq!(panel.signal_since(), None); // re-lock after resize
    assert!(panel.attached);
    panel.last.as_mut().unwrap().arrived = Instant::now() - FRESH;
    panel.stable_since = Some(Instant::now() - FRESH - MIN_PREVIEW - Duration::from_secs(1));
    assert_eq!(panel.signal_since(), None); // last picture held, no live input
}

#[test]
fn a_preview_is_not_a_take_and_live_confirmation_is_bound_to_the_outputs() {
    let mut gpu = GpuPreviewPipeline::new();
    let mut panel = Panel::default();
    let (run, status) = Worker::fixture(true);
    run.publish(frame([64, 64], 22));
    panel.active = Some(run);
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert!(gpu.input_monitor.is_some());
    assert_eq!(gpu.live_input_layer(), None);
    assert!(!panel.ready());
    let a = on_air::Sessions::test_stage(3);
    let b = on_air::Sessions::test_stage(4);
    panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
    assert!(panel.route(&mut gpu, a));
    assert!(panel.confirming(a));
    assert!(!panel.confirming(b));
    assert_eq!(gpu.live_input_layer(), None);
    panel.confirm = Some((Instant::now() - Duration::from_secs(1), a));
    assert!(panel.route(&mut gpu, b));
    assert_eq!(gpu.live_input_layer(), None);
    assert!(panel.route(&mut gpu, b));
    assert_eq!(gpu.live_input_layer(), None);
    panel.confirm = Some((Instant::now() - Duration::from_secs(1), b));
    assert!(panel.route(&mut gpu, b));
    assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[0]));

    panel.active.as_ref().unwrap().publish(frame([128, 64], 42));
    assert_eq!(panel.poll(&mut gpu, false), None);
    assert!(gpu.input_monitor.is_none());
    assert_eq!(panel.last.as_ref().unwrap().size, [128, 64]);
    assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[0]));
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert!(gpu.input_monitor.is_some());
    assert!(panel.route(&mut gpu, b));
    assert_eq!(gpu.live_input_layer(), None);
    assert!(panel.receiving());
    assert_eq!(panel.poll(&mut gpu, false), None);
    assert!(!panel.busy());
    assert!(gpu.input_monitor.is_none());
    drop(status);
}

#[test]
fn discovery_never_overwrites_a_local_monitor_or_a_spout_layer() {
    let mut gpu = GpuPreviewPipeline::new();
    let image =
        crate::gpu_preview::bgra_bytes_to_render_image(64, 64, vec![15; 64 * 64 * 4]).unwrap();
    gpu.set_input_monitor(Some(image.clone()));
    send(&frame([64, 64], 12), 1, &mut gpu);
    let (run, status) = Worker::fixture(false);
    let mut panel = Panel {
        active: Some(run),
        ..Default::default()
    };
    let id = "33".repeat(32);
    let json =
        serde_json::json!({"ndi_available":true,"sources":[{"id":id,"name":"Stage camera"}]});
    status
        .send(Directory::read(json.to_string().as_bytes()))
        .unwrap();
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert!(panel.source().is_none());
    panel.select(&id);
    assert_eq!(panel.source().unwrap().name, "Stage camera");
    panel.forget_sources();
    panel.select(&id); // stale popup after a route change
    assert!(panel.source().is_none());
    assert!(Arc::ptr_eq(gpu.input_monitor.as_ref().unwrap(), &image));
    assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[1]));
}

#[test]
fn stale_input_and_terminal_error_win_over_any_queued_frame() {
    let mut gpu = GpuPreviewPipeline::new();
    let (mut run, status) = Worker::fixture(true);
    run.started = Instant::now() - START_TIMEOUT;
    let mut panel = Panel {
        active: Some(run),
        ..Default::default()
    };
    assert_eq!(panel.poll(&mut gpu, true), Some(Issue::Timeout));
    panel.active.as_ref().unwrap().publish(frame([64, 64], 1));
    assert_eq!(panel.poll(&mut gpu, true), None);
    panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
    panel.last.as_mut().unwrap().arrived = Instant::now() - FRESH;
    assert!(!panel.route(&mut gpu, Default::default()));
    panel.last.as_mut().unwrap().arrived = Instant::now();
    assert!(panel.route(&mut gpu, Default::default()));
    panel.last.as_mut().unwrap().arrived = Instant::now() - STALE;
    assert_eq!(panel.poll(&mut gpu, true), Some(Issue::Lost));
    panel.active.as_ref().unwrap().publish(frame([64, 64], 2));
    drop(status);
    assert_eq!(panel.poll(&mut gpu, true), Some(Issue::Lost));
    assert_eq!(panel.last.as_ref().unwrap().pixels[0], 1);
    panel.stop(&mut gpu);
    assert_eq!(gpu.live_input_layer(), None);
    assert!(gpu.input_monitor.is_none());
    assert!(panel.last.is_none() && !panel.attached);
}

#[test]
fn a_recovered_preview_needs_a_new_confirmation_and_moving_video() {
    for poll_during_gap in [false, true] {
        let mut gpu = GpuPreviewPipeline::new();
        let (run, _hold) = Worker::fixture(true);
        let mut panel = Panel {
            active: Some(run),
            ..Default::default()
        };
        let sessions = on_air::Sessions::test_stage(9);
        panel.active.as_ref().unwrap().publish(frame([64, 64], 1));
        assert_eq!(panel.poll(&mut gpu, true), None);
        panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
        assert!(panel.route(&mut gpu, sessions));
        assert!(panel.confirming(sessions));
        panel.last.as_mut().unwrap().arrived = Instant::now() - FRESH;
        panel.confirm = Some((Instant::now() - FRESH, sessions));
        if poll_during_gap {
            assert_eq!(panel.poll(&mut gpu, true), None);
            assert!(!panel.confirming(sessions));
        }
        panel.active.as_ref().unwrap().publish(frame([64, 64], 2));
        assert_eq!(panel.poll(&mut gpu, true), None);
        assert!(!panel.confirming(sessions));
        assert!(!panel.ready());
        assert!(!panel.route(&mut gpu, sessions));
        assert_eq!(gpu.live_input_layer(), None);
        let stream_start = Instant::now() - MIN_PREVIEW;
        panel.stable_since = Some(stream_start);
        panel.last.as_mut().unwrap().arrived = stream_start;
        assert!(!panel.ready()); // elapsed wall time alone isn't motion
        panel.active.as_ref().unwrap().publish(frame([64, 64], 3));
        assert_eq!(panel.poll(&mut gpu, true), None);
        assert!(panel.ready());
        assert!(panel.route(&mut gpu, sessions));
        assert!(panel.confirming(sessions));
        assert_eq!(gpu.live_input_layer(), None);
        panel.confirm = Some((Instant::now() - FRESH, sessions));
        assert!(panel.route(&mut gpu, sessions));
        panel.last.as_mut().unwrap().arrived = Instant::now() - FRESH;
        assert_eq!(panel.poll(&mut gpu, true), None);
        assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[0]));
    }
}

fn directory(rows: &[(u8, &str)]) -> Directory {
    let sources = rows
        .iter()
        .map(|(key, name)| {
            serde_json::json!({
                "id": format!("{key:02x}").repeat(32), "name": name
            })
        })
        .collect::<Vec<_>>();
    let json = serde_json::json!({"ndi_available":true, "sources":sources});
    Directory::read(json.to_string().as_bytes()).unwrap()
}

fn refresh(panel: &mut Panel, gpu: &mut GpuPreviewPipeline, list: Directory) {
    panel.begin_refresh();
    assert!(panel.source().is_none());
    let (worker, done) = Worker::fixture(false);
    panel.active = Some(worker);
    done.send(Ok(list)).unwrap();
    assert_eq!(panel.poll(gpu, true), None);
    assert!(!panel.busy() && !panel.receiving());
    assert!(gpu.live_input_layer().is_none());
}

#[test]
fn discovery_reorders_by_identity_never_by_row_or_display_name() {
    let mut panel = Panel::default();
    let mut gpu = GpuPreviewPipeline::new();
    let id = "02".repeat(32);
    refresh(&mut panel, &mut gpu, directory(&[(1, "A"), (2, "B")]));
    assert!(panel.source().is_none());
    panel.select(&id);
    let revision = panel.revision;
    refresh(&mut panel, &mut gpu, directory(&[(2, "B"), (1, "A")]));
    assert_ne!(panel.revision, revision);
    assert_eq!(panel.selected, Some(0));
    panel.select(&"ab".repeat(32)); // late choice from an old menu
    assert_eq!(panel.source().unwrap().id, id);
    refresh(&mut panel, &mut gpu, directory(&[(3, "B"), (1, "A")]));
    assert!(panel.missing && panel.source().is_none());
    // A later scan finding the original does not silently reselect it.
    refresh(&mut panel, &mut gpu, directory(&[(2, "B")]));
    assert!(panel.source().is_none());
    panel.select(&id);
    refresh(&mut panel, &mut gpu, directory(&[(2, "Changed")]));
    assert!(panel.missing && panel.source().is_none());
    panel.forget_sources();
    assert!(!panel.missing && panel.previous.is_none());
}

#[test]
fn source_filter_uses_display_names_only_and_matches_all_terms() {
    let dir = directory(&[(1, "DJ 右屏 2"), (2, "DJ 左屏 1"), (3, "Camera 左屏")]);
    assert_eq!(filter_sources(&dir, "  左屏  dJ "), [1]);
    assert_eq!(filter_sources(&dir, "左屏"), [1, 2]);
    assert_eq!(filter_sources(&dir, " "), [0, 1, 2]);
    assert!(filter_sources(&dir, "01010101").is_empty());
}

#[test]
fn hold_is_bounded_and_terminal_loss_never_consumes_an_unseen_picture() {
    assert_eq!(Panel::default().hold.duration(), STALE);
    for mode in [
        LossHold::Brief,
        LossHold::Normal,
        LossHold::Three,
        LossHold::Five,
    ] {
        let mut gpu = GpuPreviewPipeline::new();
        let (worker, status) = Worker::fixture(true);
        worker.publish(frame([64, 64], 5));
        let mut panel = Panel {
            active: Some(worker),
            hold: mode,
            ..Default::default()
        };
        assert_eq!(panel.poll(&mut gpu, true), None);
        panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
        assert!(panel.route(&mut gpu, Default::default()));
        panel.active.as_ref().unwrap().publish(frame([64, 64], 9));
        status.send(Err(Issue::Lost)).unwrap();
        assert_eq!(panel.poll(&mut gpu, false), None);
        assert!(panel.hold_left().is_some() && !panel.ready());
        assert_eq!(panel.last.as_ref().unwrap().pixels[0], 5);
        assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[0]));
        panel.last.as_mut().unwrap().arrived = Instant::now() - mode.duration();
        assert_eq!(panel.poll(&mut gpu, false), Some(Issue::Lost));
        assert_eq!(panel.hold_left(), Some(Duration::ZERO));
        panel.stop(&mut gpu);
        assert!(gpu.live_input_layer().is_none());
        assert!(panel.last.is_none() && !panel.terminal_loss);
    }
}

#[test]
fn short_gap_can_recover_but_explicit_fallback_ends_the_subscription() {
    let mut gpu = GpuPreviewPipeline::new();
    let (worker, _status) = Worker::fixture(true);
    worker.publish(frame([64, 64], 11));
    let mut panel = Panel {
        active: Some(worker),
        hold: LossHold::Three,
        ..Default::default()
    };
    assert_eq!(panel.poll(&mut gpu, true), None);
    panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
    assert!(panel.route(&mut gpu, Default::default()));
    panel.last.as_mut().unwrap().arrived = Instant::now() - STALE;
    assert_eq!(panel.poll(&mut gpu, false), None);
    assert!(panel.hold_left().is_some());
    panel.active.as_ref().unwrap().publish(frame([64, 64], 22));
    assert_eq!(panel.poll(&mut gpu, true), None);
    assert!(panel.hold_left().is_none() && panel.attached);
    assert_eq!(panel.last.as_ref().unwrap().pixels[0], 22);
    panel.last.as_mut().unwrap().arrived = Instant::now() - FRESH;
    assert!(panel.route(&mut gpu, Default::default()));
    assert!(panel.active.is_none() && gpu.live_input_layer().is_none());
}

#[test]
fn local_program_change_invalidates_a_reviewed_ndi_route_without_dropping_preview() {
    let mut gpu = GpuPreviewPipeline::new();
    let (worker, _status) = Worker::fixture(true);
    worker.publish(frame([64, 64], 1));
    let mut panel = Panel { active: Some(worker), ..Default::default() };
    let mut ws = StudioWorkspace::new();
    let sessions = on_air::Sessions::test_stage(2);
    ws.trigger_arena_column(0).unwrap();
    assert_eq!(panel.poll(&mut gpu, true), None);
    panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
    assert!(panel.route(&mut gpu, sessions));
    panel.reviewed = Some((ws.arena.project_generation, super::super::output_settings::OutputLayers::capture(&ws)));
    let approved = panel.intent(sessions);
    panel.check_review(&ws, sessions);
    assert_eq!(panel.intent(sessions), approved);
    assert!(panel.confirming(sessions));
    ws.trigger_arena_column(1).unwrap();
    panel.check_review(&ws, sessions);
    assert_ne!(panel.intent(sessions), approved);
    assert!(panel.receiving());
    assert!(!panel.confirming(sessions) && !panel.attached && gpu.live_input_layer().is_none());
}

#[test]
fn a_long_hold_does_not_extend_preview_or_preserve_a_stale_take() {
    let mut gpu = GpuPreviewPipeline::new();
    let (worker, _status) = Worker::fixture(true);
    worker.publish(frame([64, 64], 1));
    let mut panel = Panel {
        active: Some(worker),
        hold: LossHold::Five,
        ..Default::default()
    };
    assert_eq!(panel.poll(&mut gpu, true), None);
    let session = on_air::Sessions::test_stage(2);
    let before = panel.intent(session);
    panel.stable_since = Some(panel.last.as_ref().unwrap().arrived - MIN_PREVIEW);
    assert!(panel.route(&mut gpu, session));
    let intent = panel.intent(session);
    assert_ne!(intent, before);
    assert_ne!(intent, panel.intent(Default::default()));
    panel.cancel_take();
    assert_ne!(intent, panel.intent(session));
    panel.last.as_mut().unwrap().arrived = Instant::now() - STALE;
    assert_eq!(panel.poll(&mut gpu, true), Some(Issue::Lost));
    assert!(panel.hold_left().is_none());
    assert!(!panel.ready() && gpu.live_input_layer().is_none());
}

#[test]
fn missed_paints_are_not_missing_video_and_a_late_recovery_cannot_air() {
    for gap in [true, false] {
        let mut gpu = GpuPreviewPipeline::new();
        let (worker, _status) = Worker::fixture(true);
        let mut original = frame([64, 64], 1);
        let now = Instant::now();
        original.arrived = now - STALE - Duration::from_millis(100);
        worker.publish(original);
        let first = worker.take().unwrap();
        send(&first, 0, &mut gpu);
        if !gap {
            // Same time away from GPUI, but the transport kept delivering.
            for steps in (2..=15).rev() {
                let mut next = frame([64, 64], 7);
                next.arrived = now - Duration::from_millis(steps * 100);
                worker.publish(next);
            }
        }
        let mut before_latest = frame([64, 64], 8);
        before_latest.arrived = now - Duration::from_millis(100);
        worker.publish(before_latest);
        worker.publish(frame([64, 64], 9));
        let mut panel = Panel {
            active: Some(worker),
            attached: true,
            last: Some(first),
            ..Default::default()
        };
        assert_eq!(panel.poll(&mut gpu, false), gap.then_some(Issue::Lost));
        assert_eq!(
            panel.last.as_ref().unwrap().pixels[0],
            if gap { 1 } else { 9 }
        );
        if !gap {
            panel.active.as_ref().unwrap().publish(frame([64, 64], 11));
            assert_eq!(panel.poll(&mut gpu, false), None);
        }
        panel.stop(&mut gpu);
    }
}
