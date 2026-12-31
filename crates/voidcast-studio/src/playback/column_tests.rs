//! Controlled mailboxes, no decoder threads, disk access or real sleeps.
use super::*;

pub(crate) struct Mailbox(Arc<Control>);

impl Mailbox {
    pub(crate) fn open(p: &mut Playback, ws: &StudioWorkspace, key: Key) -> Self {
        // Do not open a file even when testing a rapid re-hit before a
        // retired decoder has given back its permit.
        p.streams.store(STAGE_LAYERS.len() + 1, Ordering::Relaxed);
        let t = ws.clip_transport(key).unwrap();
        let path = ws.clip_matrix.slot(key.0, key.1).unwrap().media_path.clone().unwrap();
        let control = Arc::new(Control::new(t));
        p.paths.insert(key, path.clone());
        p.media_epochs.insert(key, t.media_epoch);
        p.info.insert(key, MediaMetadata {
            path: path.clone(),
            codec: "fixture".into(),
            width: 1,
            height: 1,
            fps: 25.,
            duration_sec: 0.4,
            is_animated: true,
        });
        assert!(p.jobs.insert(key, Job {
            path,
            generation: t.generation,
            one_shot: t.mode == ClipPlayMode::OneShot,
            range: t.range(),
            wraps: t.wraps,
            clock: Clock::Opening,
            control: control.clone(),
        }).is_none());
        Self(control)
    }

    pub(crate) fn deliver(&self) {
        self.0.latest.lock().unwrap().frame = Some((1, 1, Arc::new(vec![54, 61, 253, 255])));
    }

    pub(crate) fn started(&self) -> bool {
        self.0.first_consumed.load(Ordering::Acquire)
    }

    pub(crate) fn stopped(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }
}

fn launch(ws: &mut StudioWorkspace, col: u16) {
    for layer in [0, 1] {
        let path = format!("layer-{layer}-{col}.mov");
        ws.place_slot_media(layer, col, path, "Hit".into(), "video".into(), (1, 1)).unwrap();
        ws.clip_matrix.slot_mut(layer, col).unwrap().transport.mode = ClipPlayMode::OneShot;
    }
    ws.trigger_arena_column(col).unwrap();
}

#[test]
fn column_first_frames_start_at_one_instant_without_stalling_preview() {
    let mut ws = StudioWorkspace::new();
    let mut p = Playback::default();
    ws.eject_all_arena_layers();
    ws.assign_slot_media(0, 9, "preview.mov".into(), "Preview".into(), "video".into(), (1, 1)).unwrap();
    let preview = Mailbox::open(&mut p, &ws, (0, 9));
    launch(&mut ws, 8);
    let fast = Mailbox::open(&mut p, &ws, (0, 8));
    let slow = Mailbox::open(&mut p, &ws, (1, 8));
    fast.deliver();
    preview.deliver();
    p.tick_with_visibility(&ws, false, true);
    let now = Instant::now();
    p.release_column_frames(&ws, true, now);
    assert!(preview.started());
    assert!(!fast.started() && !slow.started());
    let release = now + Duration::from_millis(800);
    p.sync_transport_clocks_at(&mut ws, release);
    let first = ws.clip_transport((0, 8)).unwrap();
    assert_eq!(first.head, 0.);
    assert!(first.playing);
    slow.deliver();
    p.tick_with_visibility(&ws, false, true);
    p.release_column_frames(&ws, false, release);
    assert!(fast.started() && slow.started());
    for key in [(0, 8), (1, 8)] {
        assert_eq!(p.jobs[&key].clock, Clock::Running(release));
    }
    // Later holds must not rewind or pause an already running column.
    p.release_column_frames(&ws, true, release + Duration::from_millis(60));
    p.sync_transport_clocks_at(&mut ws, release + Duration::from_millis(100));
    for key in [(0, 8), (1, 8)] {
        let t = ws.clip_transport(key).unwrap();
        assert!(t.playing && (t.head - 0.25).abs() < 0.0001);
    }
}

#[test]
fn column_supersession_releases_retained_preview_and_retires_cancelled_mailboxes() {
    let mut ws = StudioWorkspace::new();
    let mut p = Playback::default();
    ws.eject_all_arena_layers();
    launch(&mut ws, 8);
    ws.select_clip_for_preview(0, 8).unwrap();
    let preview = Mailbox::open(&mut p, &ws, (0, 8));
    let stale = Mailbox::open(&mut p, &ws, (1, 8));
    preview.deliver();
    let now = Instant::now();
    p.tick_with_visibility(&ws, false, true);
    p.release_column_frames(&ws, true, now);
    assert!(!preview.started());
    launch(&mut ws, 9);
    let current = Mailbox::open(&mut p, &ws, (0, 9));
    current.deliver();
    stale.deliver();
    p.tick_with_visibility(&ws, false, true);
    p.release_column_frames(&ws, true, now);
    assert!(preview.started() && !preview.stopped());
    assert!(stale.stopped() && !stale.started());
    assert!(p.frame((1, 8)).is_none());
    assert!(!current.started());
    ws.trigger_arena_column(9).unwrap();
    p.tick_with_visibility(&ws, false, true);
    p.release_column_frames(&ws, false, now);
    assert!(current.stopped() && !current.started());
    assert!(p.frame((0, 9)).is_none());
    assert!(ws.is_column_file_launch((0, 9)));
    ws.trigger_clip_live(0, 9).unwrap();
    assert!(!ws.is_column_file_launch((0, 9)));
    let hit = Mailbox::open(&mut p, &ws, (0, 9));
    hit.deliver();
    p.tick_with_visibility(&ws, false, true);
    p.release_column_frames(&ws, true, now);
    assert!(hit.started());
}
