use super::*;
use crate::lyrics::{parse_lrc, LyricVisual};
use crate::workspace::{AudioPad, EffectClipKind, StudioMode};

fn scene() -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    ws.select_deck(1);
    ws.assign_slot_shader(0, 15, 2, "Pulse").unwrap();
    ws.assign_slot_shader(3, 15, 1, "Overlay").unwrap();
    assert!(ws.select_empty_pad(4, 15));
    ws.place_effect_pad(4, 15, EffectClipKind::MirrorX).unwrap();
    ws
}

#[test]
fn column_name_edits_only_the_label_and_never_applies_a_stale_dialog() {
    let mut ws = scene();
    ws.trigger_clip_live(0, 15).unwrap();
    ws.select_clip_for_preview(3, 15).unwrap();
    assert!(ws.select_empty_pad(1, 12));
    let slots = ws.clip_matrix.slots.clone();
    let active = ws.clip_matrix.active_slot_per_layer.clone();
    let target = ws.column_at(15).unwrap();
    let before = crate::show_file::edit_key(&ws).unwrap();
    ws.name_column(target, None, Some("  开场 · Drop　"))
        .unwrap();
    assert_eq!(ws.arena.column_names[15].as_deref(), Some("开场 · Drop"));
    assert!(before != crate::show_file::edit_key(&ws).unwrap());
    assert_eq!(ws.name_column(target, None, None), Err(NameError::Changed));
    let target = ws.column_at(15).unwrap();
    assert_eq!(
        ws.name_column(target, Some("old"), None),
        Err(NameError::Changed)
    );
    ws.arena.show_midi_map = true;
    assert_eq!(
        ws.name_column(target, Some("开场 · Drop"), None),
        Err(NameError::Changed)
    );
    ws.arena.show_midi_map = false;
    ws.name_column(target, Some("开场 · Drop"), None).unwrap();
    assert!(!ws.arena.custom_column_names[15]);
    assert_eq!(ws.arena.column_names[15], None);
    assert_eq!(ws.clip_matrix.slots, slots);
    assert_eq!(ws.clip_matrix.active_slot_per_layer, active);
    assert_eq!(ws.arena.selected_clip, Some((3, 15)));
    assert_eq!(ws.edit_pad(), Some((1, 12)));
}

#[test]
fn empty_column_name_is_reserved_and_survives_fill_clear_and_show_reload() {
    use crate::show_file::{save, LoadedShow};
    let mut ws = scene();
    let target = ws.column_at(16).unwrap();
    let name = "场".repeat(32);
    for bad in [
        "  ",
        "",
        "Drop\n",
        "\tDrop",
        "Dr\0op",
        "\u{202e}Drop",
        &"场".repeat(33),
    ] {
        assert_eq!(
            ws.name_column(target, None, Some(bad)),
            Err(NameError::Invalid)
        );
        assert!(ws.arena.column_names[16].is_none());
    }
    ws.name_column(target, None, Some(&name)).unwrap();
    assert_eq!(
        ws.column_copy_target(ws.column_at(15).unwrap())
            .unwrap()
            .col,
        14
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("names.voidshow");
    save(&ws, &path, None).unwrap();
    let mut restored = StudioWorkspace::new();
    LoadedShow::open(&path, None)
        .unwrap()
        .apply(&mut restored, true)
        .unwrap();
    assert_eq!(restored.arena.column_names[16].as_ref(), Some(&name));
    restored.assign_slot_shader(0, 16, 1, "Pulse").unwrap();
    restored.clear_slot(0, 16).unwrap();
    assert_eq!(restored.arena.column_names[16].as_ref(), Some(&name));
    assert!(restored.arena.custom_column_names[16]);
}

#[test]
fn sparse_rows_keep_their_ids_and_program_preview_and_cursor_do_not_move() {
    let mut ws = scene();
    ws.assign_slot_media(
        0,
        15,
        "loop.mov".into(),
        "Loop".into(),
        "MOV".into(),
        (1920, 1080),
    )
    .unwrap();
    ws.trigger_clip_live(0, 15).unwrap();
    ws.select_clip_for_preview(3, 15).unwrap();
    ws.arena.clip_speed = 1.4;
    assert!(ws.select_empty_pad(1, 12));
    let before = ws.clip_matrix.active_slot_per_layer.clone();
    let program = ws.clip_matrix.slot(0, 15).unwrap().clone();
    let source = ws.column_at(15).unwrap();
    assert!(ws.column_picture(3, 15));
    assert!(!ws.column_picture(4, 15));
    let dest = ws.column_copy_target(source).unwrap();
    assert_eq!(dest.col, 16);
    assert_eq!(
        ws.copy_column_exact(source, dest),
        Ok(vec![(0, 16), (3, 16), (4, 16)])
    );
    assert_eq!(ws.clip_matrix.active_slot_per_layer, before);
    assert_eq!(ws.clip_matrix.slot(0, 15), Some(&program));
    assert_eq!(ws.arena.selected_clip, Some((3, 15)));
    assert_eq!(ws.edit_pad(), Some((1, 12)));
    assert!(ws.vacant_pad(1, 16));
    assert!(!ws.clip_matrix.slot(2, 16).unwrap().has_media);
    for l in [0, 3, 4] {
        let src = ws.clip_matrix.slot(l, 15).unwrap();
        let copy = ws.clip_matrix.slot(l, 16).unwrap();
        assert!(ws.clip_matrix.valid_track_slot(l, 16));
        assert!(copy.has_media && !copy.active && !copy.transport.playing);
        assert_eq!(src.media_path, copy.media_path);
        assert_eq!(src.media_dims, copy.media_dims);
        assert_eq!(src.shader_kind, copy.shader_kind);
        assert_eq!(src.effect_clip, copy.effect_clip);
        assert_ne!(src.transport.media_epoch, copy.transport.media_epoch);
    }
    assert_eq!(ws.clip_matrix.slot(3, 16).unwrap().transport.speed, 1.4);
}

#[test]
fn skips_named_pinned_and_prearmed_columns_without_crossing_pages() {
    let mut ws = scene();
    let source = ws.column_at(15).unwrap();
    ws.arena.column_names[16] = Some("Reserved".into());
    assert_eq!(ws.column_copy_target(source).unwrap().col, 14);
    ws.clip_matrix.slot_mut(1, 14).unwrap().persistent = true;
    ws.clip_matrix
        .slot_mut(4, 17)
        .unwrap()
        .clip_effects
        .push(crate::fx::new_slot(0).unwrap());
    assert_eq!(ws.column_copy_target(source).unwrap().col, 13);
    for col in 10..20 {
        if col != 15 {
            ws.clip_matrix.slot_mut(1, col).unwrap().persistent = true;
        }
    }
    assert_eq!(ws.column_copy_target(source), Err(ColumnIssue::Full));
}

#[test]
fn no_partial_write_or_retarget_if_even_a_blank_row_changed() {
    let mut ws = scene();
    let source = ws.column_at(15).unwrap();
    let dest = ws.column_copy_target(source).unwrap();
    ws.assign_slot_shader(1, 16, 1, "New pad").unwrap();
    let before = ws.clip_matrix.slots.clone();
    assert_eq!(
        ws.copy_column_exact(source, dest),
        Err(ColumnIssue::Changed)
    );
    assert_eq!(ws.clip_matrix.slots, before);
    let other = ws.column_copy_target(source).unwrap();
    assert_eq!(other.col, 14);
    ws.clip_matrix.slot_mut(4, 14).unwrap().transport.reset();
    assert_eq!(
        ws.copy_column_exact(source, other),
        Err(ColumnIssue::Changed)
    );
    let other = ws.column_copy_target(source).unwrap();
    ws.assign_slot_shader(3, 15, 1, "Replacement").unwrap();
    assert_eq!(
        ws.copy_column_exact(source, other),
        Err(ColumnIssue::Changed)
    );
    assert!(ws.column_empty(14));
}

#[test]
fn transition_mapping_live_and_stale_project_block_the_same_action() {
    let mut ws = scene();
    let source = ws.column_at(15).unwrap();
    let dest = ws.column_copy_target(source).unwrap();
    ws.arena.take_active = true;
    assert!(ws.copy_column_exact(source, dest).is_err());
    ws.arena.take_active = false;
    ws.arena.show_midi_map = true;
    assert!(ws.copy_column_exact(source, dest).is_err());
    ws.arena.show_midi_map = false;
    ws.mode = StudioMode::OnAir;
    assert!(ws.copy_column_exact(source, dest).is_err());
    ws.mode = StudioMode::Authoring;
    ws.arena.project_generation = ws.arena.project_generation.wrapping_add(1);
    assert!(ws.copy_column_exact(source, dest).is_err());
    assert!(ws.column_empty(dest.col));
}

#[test]
fn unsupported_rows_are_never_omitted_from_a_copy() {
    let mut ws = scene();
    let issue = |ws: &StudioWorkspace| ws.column_copy_target(ws.column_at(15).unwrap());
    ws.clip_matrix.slot_mut(3, 15).unwrap().persistent = true;
    assert_eq!(issue(&ws), Err(ColumnIssue::Protected));
    ws.clip_matrix.slot_mut(3, 15).unwrap().persistent = false;
    ws.clip_matrix.slot_mut(3, 15).unwrap().offline_path = Some("lost.mov".into());
    assert_eq!(issue(&ws), Err(ColumnIssue::Offline));
    let mut ws = scene();
    ws.set_track_role(1, TrackRole::Lyrics).unwrap();
    let lines = LyricVisual::new(parse_lrc("[00:01]Hello").unwrap());
    ws.assign_slot_lyrics(1, 15, lines, "Text").unwrap();
    assert_eq!(issue(&ws), Err(ColumnIssue::Manual));
    let mut ws = scene();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    let pad = ws.clip_matrix.slot_mut(1, 15).unwrap();
    pad.has_media = true;
    pad.audio_input = Some(AudioPad::default());
    assert_eq!(issue(&ws), Err(ColumnIssue::Manual));
}
