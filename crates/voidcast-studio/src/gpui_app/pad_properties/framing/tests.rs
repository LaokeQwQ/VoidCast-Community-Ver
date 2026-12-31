use super::*;

fn at(ws: &StudioWorkspace, layer: u16, col: u16) -> Target {
    Target::at(ws, layer, col).unwrap()
}

#[test]
fn match_and_compare_transfer_only_geometry_and_restore_the_edit_key() {
    use crate::show_file::edit_key;
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 1).unwrap();
    ws.arena.clip_scale = 1.8;
    ws.arena.clip_rot_deg = -71.;
    ws.arena.clip_pos_x = 0.35;
    ws.arena.clip_pos_y = -0.03;
    ws.arena.clip_opacity = 0.2;
    ws.place_slot_media(
        0,
        8,
        "intro.mp4".into(),
        "夜".repeat(300),
        "MP4".into(),
        (1920, 1080),
    )
    .unwrap();
    ws.select_clip_for_preview(0, 8).unwrap();
    ws.arena.clip_fit_mode = 0;
    ws.arena.clip_speed = 2.;
    ws.arena.clip_playhead = 0.51;
    ws.arena.clip_cues[4] = Some(0.61);
    ws.arena.clip_opacity = 0.73;
    ws.arena.clip_pos_y = 0.22;
    let live = ws.clip_matrix.active_slot_per_layer.clone();
    let source = at(&ws, 0, 1);
    let first = at(&ws, 0, 8);
    let mut session = Session::open(&ws, first.pad).unwrap();
    let before = edit_key(&ws).unwrap();
    let original = ws.clip_transport((0, 8)).unwrap();
    // A different pad in the same layer can be on an external output.
    assert!(session.apply(&mut ws, first, Action::CopyFrom(source), true));
    let copied = at(&ws, 0, 8);
    assert_eq!(copied.value, source.value);
    assert_eq!(at(&ws, 0, 1), source);
    assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
    let t = ws.clip_transport((0, 8)).unwrap();
    assert_eq!(
        (t.speed, t.head, t.cues, t.generation),
        (
            original.speed,
            original.head,
            original.cues,
            original.generation
        )
    );
    assert_eq!((t.opacity, t.fit_mode), (0.73, 0));
    let changed = edit_key(&ws).unwrap();
    assert_ne!(changed, before);
    assert!(changed.same_targets(&before));
    assert!(session.apply(&mut ws, copied, Action::Compare, true));
    assert_eq!(before, edit_key(&ws).unwrap());
    assert!(session.apply(&mut ws, first, Action::Compare, true));
    assert_eq!(changed, edit_key(&ws).unwrap());
    assert!(session.apply(&mut ws, copied, Action::Center, true));
    assert_eq!((ws.arena.clip_pos_x, ws.arena.clip_pos_y), (0., 0.));
    assert_eq!((ws.arena.clip_scale, ws.arena.clip_rot_deg), (1.8, -71.));
    let centered = at(&ws, 0, 8);
    assert!(session.apply(&mut ws, centered, Action::Reset, true));
    assert_eq!(at(&ws, 0, 8).value, Value::Picture(Frame::RESET));
    assert_eq!(ws.arena.clip_opacity, 0.73);
}

#[test]
fn stale_menu_rejects_live_promotion_retrigger_and_editor_locks() {
    let mut ws = StudioWorkspace::new();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_scale = 1.4;
    let old = at(&ws, 0, 1);
    let mut session = Session::open(&ws, old.pad).unwrap();
    ws.arena.take_target = Some((0, 2));
    assert!(!session.apply(&mut ws, old, Action::Reset, false));
    ws.arena.take_target = None;
    ws.mode = StudioMode::OnAir;
    assert!(!session.apply(&mut ws, old, Action::Reset, false));
    ws.mode = StudioMode::Authoring;
    ws.arena.show_midi_map = true;
    assert!(!session.apply(&mut ws, old, Action::Reset, false));
    ws.arena.show_midi_map = false;
    ws.arena.clip_scale = 1.3;
    assert!(!session.apply(&mut ws, old, Action::Reset, false));
    ws.arena.clip_scale = 1.4;
    ws.trigger_clip_live(0, 1).unwrap();
    let live = at(&ws, 0, 1);
    assert!(!session.apply(&mut ws, old, Action::Reset, false));
    assert!(!session.apply(&mut ws, live, Action::Reset, true));
    ws.trigger_clip_live(0, 1).unwrap();
    assert!(!session.apply(&mut ws, live, Action::Reset, false));
    let again = at(&ws, 0, 1);
    ws.arena.project_generation += 1;
    assert!(!session.apply(&mut ws, again, Action::Reset, false));
    assert_eq!(ws.arena.clip_scale, 1.4);
}

#[test]
fn only_valid_same_layer_pictures_can_be_used_as_sources() {
    let mut ws = StudioWorkspace::new();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_pos_x = 0.15;
    let first = at(&ws, 0, 1);
    let mut session = Session::open(&ws, first.pad).unwrap();
    for source in [at(&ws, 1, 0), at(&ws, 4, 0)] {
        assert!(!session.apply(&mut ws, first, Action::CopyFrom(source), false));
    }
    let source = at(&ws, 0, 2);
    ws.place_slot_media(
        0,
        2,
        "new.mp4".into(),
        "new".into(),
        "MP4".into(),
        (1280, 720),
    )
    .unwrap();
    assert!(!session.apply(&mut ws, first, Action::CopyFrom(source), false));
    assert!(Target::at(&ws, 0, 9).is_none());
    ws.clip_matrix.slot_mut(0, 2).unwrap().transport.scale = f32::NAN;
    assert!(Target::at(&ws, 0, 2).is_none());
    ws.set_track_role(0, TrackRole::Audio).unwrap();
    assert!(Target::at(&ws, 0, 1).is_none());
    assert_eq!(ws.arena.clip_pos_x, 0.15);
}

#[test]
fn fx_mix_uses_the_running_pad_even_while_editing_another_fx_pad() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(4, 0).unwrap();
    ws.select_clip_for_preview(4, 1).unwrap();
    ws.clip_matrix.set_layer_opacity(4, 0.9234).unwrap();
    let first = at(&ws, 4, 1);
    let mut session = Session::open(&ws, first.pad).unwrap();
    assert!(first.locked(true));
    assert!(!session.apply(&mut ws, first, Action::Step(1), true));
    assert!(session.apply(&mut ws, first, Action::Step(1), false));
    assert_eq!(ws.clip_matrix.layer_opacity[4], 0.93);
    let now = at(&ws, 4, 1);
    assert!(session.apply(&mut ws, now, Action::Step(10), false));
    assert_eq!(ws.clip_matrix.layer_opacity[4], 1.);
    let full = at(&ws, 4, 1);
    assert!(session.apply(&mut ws, full, Action::Compare, false));
    assert_eq!(ws.clip_matrix.layer_opacity[4], 0.9234);
    assert_eq!(ws.running_slot(4).unwrap().column, 0);
    ws.trigger_clip_live(4, 2).unwrap();
    ws.select_clip_for_preview(4, 1).unwrap();
    assert!(!session.apply(&mut ws, first, Action::Step(1), false));
    assert_eq!(ws.clip_matrix.layer_opacity[4], 0.9234);
}
