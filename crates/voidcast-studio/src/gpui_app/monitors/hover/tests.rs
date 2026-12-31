use super::*;

fn desk() -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    ws.trigger_arena_column(0).unwrap();
    ws.assign_slot_shader(0, 8, 1, "First").unwrap();
    ws.assign_slot_shader(0, 9, 2, "Second").unwrap();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws
}
fn enabled() -> HoverPreview {
    HoverPreview {
        enabled: true,
        ..Default::default()
    }
}

#[test]
fn dwell_is_continuous_once_per_visit_and_never_owns_selection_or_program() {
    let ws = desk();
    let live = ws.clip_matrix.active_slot_per_layer.clone();
    let edit = ws.edit_pad();
    let shown = ws.arena.selected_clip;
    let a = Target::capture(&ws, (0, 8), 1).unwrap();
    let b = Target::capture(&ws, (0, 9), 1).unwrap();
    let t = Instant::now();
    let mut hover = enabled();
    hover.enter(a, t);
    hover.enter(a, t + Duration::from_millis(900));
    assert!(!hover.advance(Some(a), t + Duration::from_millis(999)));
    assert!(!hover.showing());
    hover.painted.set(true);
    assert!(hover.advance(Some(a), t + DWELL));
    assert!(hover.showing());
    hover.painted.set(true);
    assert!(!hover.advance(Some(a), t + DWELL * 3));
    assert!(hover.showing());
    hover.enter(b, t + DWELL * 3);
    hover.leave(a.pad);
    assert!(!hover.showing());
    assert!(!hover.advance(Some(b), t + Duration::from_millis(3999)));
    hover.painted.set(true);
    assert!(hover.advance(Some(b), t + DWELL * 4));
    hover.leave(b.pad);
    assert!(!hover.showing());
    assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
    assert_eq!(ws.edit_pad(), edit);
    assert_eq!(ws.arena.selected_clip, shown);
    assert!(!ws.arena.take_active);
}

#[test]
fn hovering_a_held_button_a_hidden_cell_or_a_changed_assignment_never_resumes() {
    let mut ws = desk();
    let a = Target::capture(&ws, (0, 8), 1).unwrap();
    let t = Instant::now();
    let mut hover = enabled();
    hover.enter(a, t);
    hover.pointer_down();
    hover.enter(a, t);
    hover.pointer_up();
    assert!(!hover.advance(Some(a), t + DWELL));
    hover.enter(a, t);
    hover.painted.set(false);
    assert!(!hover.advance(Some(a), t + DWELL));
    hover.enter(a, t);
    assert!(hover.advance(Some(a), t + DWELL));
    let original = ws.arena.selected_clip.unwrap();
    ws.assign_slot_shader(0, 8, 2, "New").unwrap();
    // Assignment also puts the new shader on Preview. A hover must never
    // cover that explicit selection. Restore the original preview before
    // testing an identity change that happens entirely between two frames.
    assert_eq!(ws.arena.selected_clip, Some(a.pad));
    assert!(Target::capture(&ws, a.pad, 1).is_none());
    ws.select_clip_for_preview(original.0, original.1).unwrap();
    let replacement = Target::capture(&ws, (0, 8), 1);
    assert_ne!(replacement, Some(a));
    let new = replacement.expect("replacement is idle and not selected");
    assert_eq!(new.selection, a.selection);
    assert_ne!(new.epoch, a.epoch);
    hover.painted.set(true);
    assert!(!hover.advance(replacement, t + DWELL * 2));
    assert!(!hover.showing());
    let reentry = t + DWELL * 2;
    hover.enter(new, reentry);
    assert!(hover.visit.is_some());
    hover.enabled = false;
    assert!(!hover.advance(replacement, reentry + DWELL));
    assert!(hover.visit.is_none());
    hover.enabled = true;
    hover.painted.set(true);
    assert!(!hover.advance(replacement, reentry + DWELL * 2));
}

#[test]
fn reject_manual_empty_parked_live_and_protected_destinations() {
    let mut ws = desk();
    let key = |ws: &StudioWorkspace| Target::capture(ws, (0, 8), 1);
    let valid = key(&ws);
    assert!(valid.is_some());
    assert!(Target::capture(&ws, (0, 1), 1).is_none());
    assert!(Target::capture(&ws, (0, 0), 1).is_none());
    assert!(Target::capture(&ws, (4, 1), 1).is_none());
    assert_ne!(valid, Target::capture(&ws, (0, 8), 2));
    ws.arena.take_active = true;
    assert!(key(&ws).is_none());
    ws.arena.take_active = false;
    ws.arena.show_midi_map = true;
    assert!(key(&ws).is_none());
    ws.arena.show_midi_map = false;
    ws.arena.active_deck = 1;
    assert!(key(&ws).is_none());
    ws.arena.active_deck = 0;
    ws.mode = StudioMode::OnAir;
    assert!(key(&ws).is_none());
    ws.mode = StudioMode::Authoring;
    ws.arena.show_test_card = true;
    assert!(key(&ws).is_none());
    ws.arena.show_test_card = false;
    ws.arena.blackout = true;
    assert!(key(&ws).is_none());
    ws.arena.blackout = false;
    ws.arena.freeze_hold = true;
    assert!(key(&ws).is_none());
    ws.arena.freeze_hold = false;
    assert_eq!(key(&ws), valid);
    ws.clip_matrix.slot_mut(0, 8).unwrap().offline_path = Some("gone.mov".into());
    assert!(key(&ws).is_none());
    let slot = ws.clip_matrix.slot_mut(0, 8).unwrap();
    slot.offline_path = None;
    slot.audio_input = Some(Default::default());
    assert!(key(&ws).is_none());
    let slot = ws.clip_matrix.slot_mut(0, 8).unwrap();
    slot.audio_input = None;
    slot.has_media = false;
    assert!(key(&ws).is_none());
}
