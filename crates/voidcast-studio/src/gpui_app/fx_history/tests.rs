use super::*;
use crate::fx::{Trigger, PRESETS};

const ADD: FxEdit = FxEdit::Browse("test", "color");

fn fixture(scope: FxScope) -> (StudioWorkspace, History, Key) {
    let mut ws = StudioWorkspace::new();
    ws.select_clip_for_preview(3, 0).unwrap();
    let target = scope.resolve(&ws).unwrap();
    target.rack_mut(&mut ws).unwrap().clear();
    let key = Key::new(target, &ws);
    (ws, History::default(), key)
}

fn undo(h: &mut History, scope: FxScope, ws: &mut StudioWorkspace) -> bool {
    h.step(scope, ws, false, h.revision)
}
fn redo(h: &mut History, scope: FxScope, ws: &mut StudioWorkspace) -> bool {
    h.step(scope, ws, true, h.revision)
}

#[test]
fn each_scope_round_trips_order_settings_and_removal() {
    for scope in [FxScope::Composition, FxScope::Layer, FxScope::Clip] {
        let (mut ws, mut h, key) = fixture(scope);
        let mut expected = vec![Vec::new()];
        for kind in [2, 9] {
            assert!(h.edit(scope, &mut ws, key, kind, ADD));
            expected.push(key.target.rack(&ws).unwrap().clone());
        }
        assert!(!h.reorder(scope, &mut ws, key, 2, false));
        assert!(h.reorder(scope, &mut ws, key, 2, true));
        assert_eq!(key.target.rack(&ws).unwrap()[0].kind_id, 2);
        expected.push(key.target.rack(&ws).unwrap().clone());
        for edit in [
            FxEdit::Blend,
            FxEdit::Bypass,
            FxEdit::Modulate,
            FxEdit::Listen(Trigger::Bass),
            FxEdit::Opacity(0.25),
            FxEdit::Param(0.12),
            FxEdit::Remove,
        ] {
            assert!(h.edit(scope, &mut ws, key, 2, edit));
            expected.push(key.target.rack(&ws).unwrap().clone());
        }
        for want in expected.iter().rev().skip(1) {
            assert!(undo(&mut h, scope, &mut ws));
            assert_eq!(key.target.rack(&ws), Some(want));
        }
        assert!(!undo(&mut h, scope, &mut ws));
        for want in expected.iter().skip(1) {
            assert!(redo(&mut h, scope, &mut ws));
            assert_eq!(key.target.rack(&ws), Some(want));
        }
        assert!(!redo(&mut h, scope, &mut ws));
    }
}

#[test]
fn drag_boundaries_reset_and_no_op_do_not_pollute_history() {
    let scope = FxScope::Layer;
    let (mut ws, mut h, key) = fixture(scope);
    assert!(h.edit(scope, &mut ws, key, 2, ADD));
    let initial = key.target.rack(&ws).unwrap().clone();
    let click = gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    };
    h.pointer_down(&click);
    for n in 0..=100 {
        assert!(h.edit(scope, &mut ws, key, 2, FxEdit::Opacity(n as f32 / 100.)));
    }
    h.pointer_down(&click);
    assert!(h.edit(scope, &mut ws, key, 2, FxEdit::Opacity(0.7)));
    h.pointer_down(&gpui::MouseDownEvent {
        click_count: 2,
        ..click.clone()
    });
    assert!(h.edit(scope, &mut ws, key, 2, FxEdit::Opacity(0.75)));
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(key.target.rack(&ws).unwrap()[0].opacity, 1.);
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(key.target.rack(&ws), Some(&initial));
    assert!(h.edit(scope, &mut ws, key, 2, FxEdit::Opacity(initial[0].opacity)));
    assert!(redo(&mut h, scope, &mut ws));
    h.pointer_down(&click);
    for value in [0.2, 1.] {
        assert!(h.edit(scope, &mut ws, key, 2, FxEdit::Opacity(value)));
    }
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(key.target.rack(&ws), Some(&initial));
}

#[test]
fn stale_callbacks_selection_external_edits_and_locks_are_rejected() {
    let scope = FxScope::Layer;
    let (mut ws, mut h, key) = fixture(scope);
    assert!(h.edit(scope, &mut ws, key, 8, ADD));
    let ticket = h.revision;
    assert!(h.edit(scope, &mut ws, key, 3, ADD));
    assert!(!h.step(scope, &mut ws, false, ticket));
    ws.select_clip_for_preview(0, 0).unwrap();
    assert!(!h.edit(scope, &mut ws, key, 9, ADD));
    assert!(!undo(&mut h, scope, &mut ws));
    ws.select_clip_for_preview(3, 0).unwrap();
    assert!(!undo(&mut h, FxScope::Composition, &mut ws));
    ws.arena.freeze_hold = true;
    assert!(!undo(&mut h, scope, &mut ws));
    ws.arena.freeze_hold = false;
    ws.arena.take_active = true;
    assert!(!undo(&mut h, scope, &mut ws));
    ws.arena.take_active = false;
    ws.mode = StudioMode::OnAir;
    assert!(!h.reorder(scope, &mut ws, key, 3, false));
    assert!(!undo(&mut h, scope, &mut ws));
    let rev = h.revision;
    assert!(h.edit(scope, &mut ws, key, 3, FxEdit::Bypass));
    assert_eq!(h.revision, rev);
    ws.mode = StudioMode::Authoring;
    assert!(!undo(&mut h, scope, &mut ws));
    let external = key.target.rack(&ws).unwrap().clone();
    assert!(h.edit(scope, &mut ws, key, 8, FxEdit::Remove));
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(key.target.rack(&ws), Some(&external));
    assert!(!undo(&mut h, scope, &mut ws));
}

#[test]
fn same_shader_same_cell_new_assignment_and_new_project_are_not_the_old_rack() {
    let scope = FxScope::Clip;
    let (mut ws, mut h, key) = fixture(scope);
    assert!(h.edit(scope, &mut ws, key, 8, ADD));
    let after = key.target.rack(&ws).unwrap().clone();
    let shader = ws.clip_matrix.slot(3, 0).unwrap().shader_kind.unwrap();
    ws.clip_matrix.slot_mut(3, 0).unwrap().transport.generation += 1;
    assert!(undo(&mut h, scope, &mut ws));
    assert!(redo(&mut h, scope, &mut ws));
    ws.assign_slot_shader(3, 0, shader, "Same source").unwrap();
    let target = scope.resolve(&ws).unwrap();
    *target.rack_mut(&mut ws).unwrap() = after;
    assert!(!undo(&mut h, scope, &mut ws));
    assert!(!h.edit(scope, &mut ws, key, 8, FxEdit::Remove));

    let scope = FxScope::Composition;
    let (mut ws, mut h, old) = fixture(scope);
    assert!(h.edit(scope, &mut ws, old, 2, ADD));
    let mut other = StudioWorkspace::new();
    other.arena.effects_stack = ws.arena.effects_stack.clone();
    assert!(!h.edit(scope, &mut other, old, 2, FxEdit::Remove));
    assert!(!undo(&mut h, scope, &mut other));
}

#[test]
fn live_presets_replace_only_the_selected_rack_and_a_new_edit_cuts_redo() {
    for scope in [FxScope::Layer, FxScope::Clip] {
        let (mut ws, mut h, key) = fixture(scope);
        let original = ws.arena.effects_stack.clone();
        assert!(h.preset(scope, &mut ws, key, PRESETS[0].rack()));
        assert!(undo(&mut h, scope, &mut ws));
        assert!(key.target.rack(&ws).unwrap().is_empty());
        assert!(redo(&mut h, scope, &mut ws));
        assert_eq!(key.target.rack(&ws).unwrap(), &PRESETS[0].rack());
        assert!(undo(&mut h, scope, &mut ws));
        assert!(h.edit(scope, &mut ws, key, 4, ADD));
        assert!(!redo(&mut h, scope, &mut ws));
        assert_eq!(ws.arena.effects_stack, original);
    }
}

#[test]
fn draft_cancel_does_not_record_and_commits_are_single_steps() {
    let scope = FxScope::Composition;
    let (mut ws, mut h, key) = fixture(scope);
    let preview = Key::new(FxTarget::Preview, &ws);
    assert!(h.edit(scope, &mut ws, key, 8, ADD));
    let first = ws.arena.effects_stack.clone();
    let revision = h.revision;
    assert!(h.preset(scope, &mut ws, key, PRESETS[0].rack()));
    assert!(h.edit(scope, &mut ws, preview, 9, ADD));
    assert!(!undo(&mut h, scope, &mut ws));
    ws.cancel_rack();
    assert_eq!(h.revision, revision);
    assert!(h.preset(scope, &mut ws, key, PRESETS[0].rack()));
    assert!(ws.apply_rack());
    h.committed(&ws);
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(ws.arena.effects_stack, first);
    assert!(h.preset(scope, &mut ws, key, PRESETS[1].rack()));
    assert!(ws.arm_rack());
    ws.arena.bpm = 120.;
    ws.advance_playback(0.6);
    h.committed(&ws);
    assert_eq!(ws.arena.effects_stack, PRESETS[1].rack());
    let beat = ws.arena.beat_phase;
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(ws.arena.effects_stack, first);
    assert_eq!(ws.arena.beat_phase, beat);
    assert!(redo(&mut h, scope, &mut ws));
    assert!(ws.swap_rack());
    h.committed(&ws);
    assert!(undo(&mut h, scope, &mut ws));
    assert_eq!(ws.arena.effects_stack, PRESETS[1].rack());
    assert!(ws.arena.audition.draft.is_none());
}

#[test]
fn history_is_bounded_and_rejects_invalid_destinations() {
    let scope = FxScope::Composition;
    let (mut ws, mut h, key) = fixture(scope);
    for _ in 0..(STEPS * 2) {
        assert!(h.edit(scope, &mut ws, key, 2, ADD));
    }
    assert_eq!(h.frames.len(), STEPS + 1);
    h.frames[STEPS - 1][0].opacity = f32::NAN;
    let after = ws.arena.effects_stack.clone();
    assert!(!undo(&mut h, scope, &mut ws));
    assert_eq!(ws.arena.effects_stack, after);
}
