use super::*;
use crate::fx::{self, ids};
use tempfile::{tempdir, TempDir};

fn fixture() -> (TempDir, Composition) {
    let dir = tempdir().unwrap();
    let file = dir.path().join("show.avc");
    fs::write(&file, include_str!("fixtures/multi-deck.xml")).unwrap();
    fs::write(dir.path().join("local.mov"), b"placeholder").unwrap();
    let project = Composition::open(&file, None).unwrap();
    (dir, project)
}

#[test]
fn sparse_batch_keeps_holes_resamples_only_wet_lanes_and_never_plays() {
    let (_dir, project) = fixture();
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
        .unwrap();
    // For the selected clip the inspector is authoritative. select_deck
    // flushes that transport to its backing slot just like an ordinary page
    // change. Compare against the same effective state used by Show::snapshot.
    assert_eq!(ws.arena.selected_clip, Some((0, 0)));
    let mut starter = ws.clip_matrix.slot(0, 0).unwrap().clone();
    starter.transport = ws.clip_transport((0, 0)).unwrap();
    assert_eq!(starter.transport.head, ws.arena.clip_playhead);
    let master = ws.arena.effects_stack.clone();
    let layers = ws.arena.layer_effects.clone();
    let plan = BatchPlan::new(&project.tiles(), &ws, 0, true);
    assert_eq!((plan.total, plan.available, plan.pages.len()), (4, 5, 4));
    let report = plan.apply(&project, &mut ws).unwrap();
    assert_eq!(ws.deck_count(), 5);
    assert_eq!(ws.clip_matrix.slot(0, 0), Some(&starter));
    assert_eq!(ws.arena.effects_stack, master);
    assert_eq!(ws.arena.layer_effects, layers);
    assert!(ws
        .clip_matrix
        .active_slot_per_layer
        .iter()
        .all(Option::is_none));
    assert_eq!(ws.arena.selected_clip, None);
    let first = ws.clip_matrix.slot(0, 10).unwrap();
    assert_eq!(first.label, "Beam");
    assert_eq!(first.media_dims, Some((1920, 1080)));
    let rack = &first.clip_effects;
    assert!(fx::validate(rack));
    assert_eq!(
        rack.iter().map(|slot| slot.kind_id).collect::<Vec<_>>(),
        [ids::RGB_SHIFT, ids::INVERT, ids::HUE_ROTATE]
    );
    assert_eq!(rack[0].blend_mode, BlendMode::Add);
    assert_eq!(rack[0].param_value, 1.);
    assert!(rack[0].sequence.valid());
    assert_eq!(rack[0].sequence.sample(0.), 0.);
    assert_eq!(rack[0].sequence.sample(2.), 1.);
    assert_eq!(rack[0].sequence.sample(4.), 0.);
    assert!(rack[1].bypassed);
    assert_eq!(rack[2].param_value, 2.);
    assert_eq!(ws.arena.column_names[20].as_deref(), Some("Drop"));
    assert!(ws.clip_matrix.slot(1, 20).unwrap().offline_path.is_some());
    assert!(ws.clip_matrix.slot(4, 45).unwrap().offline_path.is_some());
    assert!(ws.clip_matrix.slot(0, 30).unwrap().has_media);
    assert_eq!((report.linked, report.offline, report.skipped), (2, 2, 1));
    assert_eq!((report.source_unsupported, report.source_blocked), (1, 1));
    assert_eq!(
        (report.animated_instances, report.source_animations),
        (1, 1)
    );
    assert_eq!(report.source_unmapped_fx, 3);
    assert_eq!(report.pages[3].slots[0].target_column, 46);
    assert_eq!(report.pages[3].slots[0].source_column, 4096);
    assert_eq!(report.pages[3].slots[0].source_layer, 256);
    assert!(serde_json::to_string(&report).unwrap().contains("VendorFX"));
}

#[test]
fn migration_never_overwrites_existing_targets_or_partially_commits() {
    let (_dir, mut project) = fixture();
    let mut ws = StudioWorkspace::new();
    let stale = BatchPlan::new(&project.tiles(), &ws, 0, false);
    ws.set_deck_metadata(1, Some("Keep"), None).unwrap();
    assert!(matches!(
        stale.apply(&project, &mut ws),
        Err(Issue::Selection)
    ));
    assert_eq!(ws.deck_count(), 2);
    let plan = BatchPlan::new(&project.tiles(), &ws, 0, false);
    assert_eq!(plan.pages[0].target, 2);
    ws.arena.take_returning = true;
    assert!(matches!(plan.apply(&project, &mut ws), Err(Issue::Take)));
    ws.arena.take_returning = false;
    ws.tally.on_air = true;
    assert!(matches!(plan.apply(&project, &mut ws), Err(Issue::OnAir)));
    ws.tally.on_air = false;
    // Last page fails while resolving a relative offline reference.
    project.decks[3]
        .clips
        .get_mut(&(4095, 255))
        .unwrap()
        .original = format!("{}.mov", "x".repeat(MAX_PATH_BYTES));
    let before = ws.clip_matrix.slots.clone();
    assert!(matches!(
        plan.apply(&project, &mut ws),
        Err(Issue::Selection)
    ));
    assert_eq!(ws.deck_count(), 2);
    assert_eq!(ws.clip_matrix.slots, before);
    assert_eq!(ws.deck_name(1), Some("Keep"));
}

#[test]
fn migration_limit_is_visible_and_batch_cursor_can_resume_without_wrapping() {
    let (_dir, project) = fixture();
    let mut ws = StudioWorkspace::new();
    for i in 2..6 {
        ws.add_deck().unwrap();
        ws.clip_matrix.slot_mut(4, i * 10).unwrap().persistent = true;
    }
    let tiles = project.tiles();
    let plan = BatchPlan::new(&tiles, &ws, 2, false);
    assert_eq!(plan.pages.len(), 1);
    assert_eq!(plan.pages[0].deck, 1);
    let report = plan.apply(&project, &mut ws).unwrap();
    assert_eq!(report.other_tiles, 3);
    assert_eq!(report.fx_instances, 0);
    assert!(ws.clip_matrix.slot(0, 10).unwrap().clip_effects.is_empty());
    let full = BatchPlan::new(&tiles, &ws, 3, false);
    assert!(matches!(full.apply(&project, &mut ws), Err(Issue::NoSpace)));
}

#[test]
fn migration_relinks_multiple_folders_skips_conflicts_and_keeps_verified_proxies() {
    let (dir, mut project) = fixture();
    let folder = dir.path().join("a");
    let another = dir.path().join("b");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&another).unwrap();
    fs::write(folder.join("lost.mov"), b"one").unwrap();
    fs::write(another.join("lost.mov"), b"two").unwrap();
    fs::write(another.join("last.mov"), b"three").unwrap();
    let found =
        Composition::find_files(&project.path, dir.path(), project.pending_files()).unwrap();
    assert_eq!(project.relink(&found), 1);
    assert_eq!(project.decks[0].clips[&(10, 5)].source, Source::Ambiguous);
    let found = Composition::find_files(&project.path, &folder, project.pending_files()).unwrap();
    assert_eq!(project.relink(&found), 1);
    assert!(project.pending_files().is_empty());
    assert_eq!(
        project.decks[3].clips[&(4095, 255)].usable_path(),
        Some(another.join("last.mov").as_path())
    );
    let proxy = dir.path().join("proxy.mp4");
    let sample = project.decks[0].clips.get_mut(&(0, 0)).unwrap();
    sample.check = Some(Err("source error".into()));
    sample.proxy = Some(Ok(Proxy {
        path: proxy.clone(),
        size: (1280, 720),
    }));
    let other = project.decks[1].clips.get_mut(&(0, 0)).unwrap();
    other.proxy = Some(Err("no encoder".into()));
    let mut ws = StudioWorkspace::new();
    let plan = BatchPlan::new(&project.tiles(), &ws, 0, false);
    let report = plan.apply(&project, &mut ws).unwrap();
    assert_eq!((report.linked, report.relinked, report.proxies), (4, 2, 1));
    let slot = ws.clip_matrix.slot(0, 10).unwrap();
    assert_eq!(slot.media_path.as_deref(), proxy.to_str());
    assert_eq!(slot.media_dims, Some((1280, 720)));
    assert_eq!(slot.media_codec.as_deref(), Some("h264"));
    assert!(report.pages[2].slots[0].proxy_failed);
    assert!(ws
        .clip_matrix
        .slot(0, 30)
        .unwrap()
        .media_path
        .as_ref()
        .unwrap()
        .ends_with("local.mov"));
}

#[test]
fn malformed_envelopes_fall_back_to_static_wet_without_fabricated_animation() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("malformed.avc");
    for variant in ["x=\"0\"", "x=\"NaN\"", "x=\"1.5\""] {
        fs::write(
            &path,
            include_str!("fixtures/multi-deck.xml").replace("x=\"0.5\"", variant),
        )
        .unwrap();
        let project = Composition::open(&path, None).unwrap();
        let slot = &project.decks[0].clips[&(0, 0)].fx.mapped[0].1;
        assert!(!slot.sequence.enabled);
        assert_eq!(slot.opacity, 0.);
    }
}

#[test]
fn batch_uses_visual_tracks_without_changing_custom_effect_or_audio_routes() {
    use crate::smart_assist::TrackRole;
    let (_dir, project) = fixture();
    let mut ws = StudioWorkspace::new();
    let index = project.tiles();
    assert_eq!(BatchPlan::new(&index, &ws, 0, false).rows, 3);
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    let plan = BatchPlan::new(&index, &ws, 0, false);
    assert_eq!(plan.rows, 2);
    let report = plan.apply(&project, &mut ws).unwrap();
    assert_eq!(ws.track_role(4), Some(TrackRole::Effect));
    assert_eq!(ws.track_role(1), Some(TrackRole::Audio));
    assert_eq!(report.pages[1].target_layers, vec![1, 3]);
    assert_eq!(report.pages[1].slots[0].target_layer, 3);
    assert!(ws.clip_matrix.slot(3, 20).unwrap().offline_path.is_some());
    assert!(ws.clip_matrix.slot(1, 20).unwrap().offline_path.is_none());
    assert!(ws.clip_matrix.slot(4, 20).unwrap().offline_path.is_none());
}

#[test]
fn batch_preserves_running_and_pinned_file_identity_and_pending_inspector_edits() {
    let (dir, project) = fixture();
    let mut ws = StudioWorkspace::new();
    // In-memory model only: no player, device, or hardware output is opened.
    ws.assign_slot_media(
        0,
        0,
        dir.path().join("local.mov").display().to_string(),
        "Protected file".into(),
        "MOV".into(),
        (1920, 1080),
    )
    .unwrap();
    let live = ws.trigger_clip_live(0, 0).unwrap();
    assert!(ws.toggle_slot_persistent(0, 0).unwrap());
    ws.seek_selected_clip(0.625);
    ws.arena.clip_speed = 1.5;
    ws.arena.clip_opacity = 0.75;
    let transport = ws.clip_transport((0, 0)).unwrap();
    let mut original = ws.clip_matrix.slots.clone();
    assert!(original[0].active && original[0].persistent);
    assert_eq!(transport.head, 0.625);
    assert_eq!(transport.speed, 1.5);
    assert_eq!(transport.opacity, 0.75);
    assert_eq!(transport.media_epoch, original[0].transport.media_epoch);
    assert_eq!(transport.generation, original[0].transport.generation);
    original[0].transport = transport;
    let running = ws.clip_matrix.active_slot_per_layer.clone();
    let plan = BatchPlan::new(&project.tiles(), &ws, 0, true);
    assert!(plan.pages.iter().all(|page| page.target != 0));
    plan.apply(&project, &mut ws).unwrap();
    assert_eq!(ws.clip_matrix.active_slot_per_layer, running);
    assert_eq!(ws.clip_matrix.active_slot_per_layer[0], Some(live));
    assert_eq!(ws.clip_transport((0, 0)), Some(transport));
    for before in original
        .iter()
        .filter(|slot| slot.column < DECK_COLUMNS || !STAGE_LAYERS.contains(&slot.layer))
    {
        assert_eq!(
            ws.clip_matrix.slot(before.layer, before.column),
            Some(before)
        );
    }
    assert!(ws
        .clip_matrix
        .slots
        .iter()
        .filter(|slot| slot.column >= DECK_COLUMNS)
        .all(|slot| !slot.active));
}

#[test]
fn one_hit_for_different_originals_requires_per_slot_review_across_decks() {
    let directory = tempdir().unwrap();
    let root = directory.path().join("backup");
    fs::create_dir(&root).unwrap();
    let media = root.join("intro.mov");
    fs::write(&media, b"one backup").unwrap();
    let path = directory.path().join("show.avc");
    fs::write(&path, r#"<Composition>
      <Deck><Clip layerIndex="0" columnIndex="0"><PreloadData><VideoFile value="left/intro.mov"/></PreloadData></Clip></Deck>
      <Deck><Clip layerIndex="0" columnIndex="0"><PreloadData><VideoFile value="right/intro.mov"/></PreloadData></Clip></Deck>
    </Composition>"#).unwrap();
    let direct = Composition::open(&path, Some(&root)).unwrap();
    assert_eq!(direct.pending_files().len(), 2);
    assert!(direct
        .decks
        .iter()
        .all(|deck| deck.clips[&(0, 0)].usable_path().is_none()));

    let mut project = Composition::open(&path, None).unwrap();
    let updates = Composition::find_files(&path, &root, project.pending_files()).unwrap();
    assert_eq!(project.relink(&updates), 0);
    let mut ws = StudioWorkspace::new();
    let plan = BatchPlan::new(&project.tiles(), &ws, 0, false);
    let pending = project.report(&plan.pages).unwrap();
    assert_eq!((pending.offline, pending.source_ambiguous), (2, 2));
    let first = project.decks[0].clips.get_mut(&(0, 0)).unwrap();
    assert!(!first.source.accept_shared(&path));
    assert!(first.source.accept_shared(&media));
    assert!(!first.source.accept_shared(&media));
    let updates = Composition::find_files(&path, &root, project.pending_files()).unwrap();
    assert_eq!(project.relink(&updates), 0); // A second scan must not release the other slot.
    let report = plan.apply(&project, &mut ws).unwrap();
    assert_eq!((report.relinked, report.offline), (1, 1));
    let first = ws
        .clip_matrix
        .slot(0, plan.pages[0].target as u16 * DECK_COLUMNS)
        .unwrap();
    let second = ws
        .clip_matrix
        .slot(0, plan.pages[1].target as u16 * DECK_COLUMNS)
        .unwrap();
    assert_eq!(first.media_path.as_deref(), media.to_str());
    assert!(second.media_path.is_none() && second.offline_path.is_some());
    assert!(!first.active && !second.active);
}
