use super::*;

#[test]
fn bracket_navigation_preserves_absolute_keys_and_never_wraps_or_fires_a_column() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 0).unwrap();
    let buses = ws.clip_matrix.active_slot_per_layer.clone();
    let transport = ws.clip_transport((0, 0)).unwrap();
    for _ in 2..MAX_DECKS {
        Append::at(&ws).unwrap().create(&mut ws).unwrap();
    }
    let count = ws.deck_count();
    assert_eq!(deck_key_target("[", true, 0, count), None);
    assert_eq!(deck_key_target("]", true, count - 1, count), None);
    assert_eq!(deck_key_target("]", false, 0, 1), None);
    for key in ["1", "{", "}", "enter", ""] {
        assert_eq!(deck_key_target(key, true, 1, count), None);
        assert_eq!(deck_key_target(key, false, 1, count), None);
    }
    for expected in 1..count {
        let next = deck_key_target("]", true, ws.arena.active_deck, count).unwrap();
        assert_eq!(next, expected);
        ws.select_deck(next);
    }
    assert_eq!(deck_key_target("[", false, count - 1, count), Some(0));
    assert_eq!(deck_key_target("]", false, count - 1, count), Some(1));
    for expected in (0..count - 1).rev() {
        let previous = deck_key_target("[", true, ws.arena.active_deck, count).unwrap();
        assert_eq!(previous, expected);
        ws.select_deck(previous);
    }
    assert_eq!(ws.clip_matrix.active_slot_per_layer, buses);
    assert_eq!(ws.clip_transport((0, 0)).unwrap(), transport);
}

#[test]
fn deck_add_is_append_only_preserves_program_and_ignores_duplicate_clicks() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.seek_selected_clip(0.65);
    let live = ws.clip_transport((0, 0)).unwrap();
    let buses = ws.clip_matrix.active_slot_per_layer.clone();
    let preview = ws.arena.selected_clip;
    let project = ws.arena.project_generation;
    for index in 2..MAX_DECKS {
        let request = Append::at(&ws).unwrap();
        assert_eq!(request.create(&mut ws), Some(index));
        assert_eq!(request.create(&mut ws), None);
        assert_eq!(ws.arena.project_generation, project);
        if index == 2 {
            assert_eq!(ws.arena.selected_clip, preview);
        }
        ws.select_deck(index);
        assert_eq!(ws.deck_start(), index as u16 * DECK_COLUMNS);
        assert_eq!(Tally::read(&ws, index), Tally::default());
        assert_eq!(ws.clip_matrix.active_slot_per_layer, buses);
        assert_eq!(ws.clip_transport((0, 0)).unwrap(), live);
    }
    assert!(Append::at(&ws).is_none());
    assert_eq!(ws.stage_columns(), crate::workspace::MAX_STAGE_COLUMNS);
}

#[test]
fn deck_context_edits_inactive_page_without_stealing_preview_or_playback() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.select_clip_for_preview(1, 1).unwrap();
    let preview = ws.arena.selected_clip;
    let active = ws.clip_matrix.active_slot_per_layer.clone();
    ws.arena.imported_names[1] = Some("Imported".into());
    let before = Page::capture(&ws, 1).unwrap();
    assert!(before.update(&mut ws, Some("Outro"), Some(4)));
    assert_eq!(ws.deck_name(1), Some("Outro"));
    assert_eq!(ws.deck_color(1), Some(4));
    assert!(!before.update(&mut ws, None, None));
    let after = Page::capture(&ws, 1).unwrap();
    assert!(!after.update(&mut ws, Some("bad\nname"), Some(3)));
    assert!(!after.update(&mut ws, Some("Edited"), Some(u8::MAX)));
    assert!(after.update(&mut ws, None, None));
    assert_eq!(ws.deck_name(1), Some("Imported"));
    assert_eq!(ws.deck_color(1), None);
    assert_eq!(ws.arena.selected_clip, preview);
    assert_eq!(ws.arena.active_deck, 0);
    assert_eq!(ws.clip_matrix.active_slot_per_layer, active);
}

#[test]
fn deck_edits_reject_transition_learn_project_and_view_changes() {
    let mut ws = StudioWorkspace::new();
    let action = Page::capture(&ws, 0).unwrap();
    let new = Append::at(&ws).unwrap();
    let reject = |ws: &mut StudioWorkspace| {
        assert!(!action.update(ws, Some("Changed"), Some(0)));
        assert_eq!(new.create(ws), None);
        assert_eq!(ws.deck_count(), 2);
    };
    ws.arena.take_active = true;
    reject(&mut ws);
    ws.arena.take_active = false;
    ws.arena.take_target = Some((1, 1));
    reject(&mut ws);
    ws.arena.take_target = None;
    ws.arena.show_midi_map = true;
    reject(&mut ws);
    ws.arena.show_midi_map = false;
    ws.mode = StudioMode::OnAir;
    reject(&mut ws);
    ws.mode = StudioMode::Authoring;
    ws.select_deck(1);
    reject(&mut ws);
    ws.select_deck(0);
    ws.arena.project_generation += 1;
    reject(&mut ws);
    assert!(Page::capture(&ws, usize::MAX).is_none());
}

#[test]
fn deck_tabs_fit_six_pages_without_resizing_on_selection() {
    for viewport in [960., 1120., 1366., 1920., 3840.] {
        for count in 2..=MAX_DECKS {
            for new in [true, false] {
                let w = tab_width(viewport, count, new);
                assert!(w - TAB_INSETS >= 12.);
                let used = (w + 2.) * count as f32 - 2. + if new { 23. } else { 0. };
                assert!(used <= if viewport <= 1120. { 216. } else { 440. });
                if w < 50. {
                    assert_eq!(
                        short_title("A very long imported name", "Deck", count - 1, w),
                        count.to_string()
                    );
                }
            }
        }
    }
    assert_eq!(short_title("Deck 1 · Main", "Deck 1", 0, 91.), "Main");
    assert_eq!(
        short_title("素材页 1 · 主舞台", "素材页 1", 0, 91.),
        "主舞台"
    );
    assert_eq!(short_title("素材页 6", "素材页 6", 5, 60.), "6");
    assert_eq!(short_title("素材页 6", "素材页 6", 5, 92.), "素材页 6");
    assert_eq!(short_title("主舞台备用", "素材页 1", 0, 50.), "主…");
}

#[test]
fn deck_tints_follow_the_swatch_and_keep_selection_stronger_than_hover() {
    let dark = StudioTheme::dark_studio();
    let light = StudioTheme::warm_light();
    for theme in [dark, light] {
        let fallback = theme.palette.arena_teal_bright();
        assert_eq!(tab_tint(None, theme), fallback);
        assert_eq!(tab_tint(Some(u8::MAX), theme), fallback);
    }
    for (index, &rgb) in TRACK_COLOR_PALETTE.iter().enumerate() {
        let swatch = Some(index as u8);
        assert_eq!(tab_tint(swatch, dark), Color::hex(rgb));
        assert!(tab_tint(swatch, light).contrast_ratio(light.palette.arena_menu_bar()) >= 3.);
    }
    assert!(tab_fill(false, false) < tab_fill(false, true));
    assert!(tab_fill(false, true) < tab_fill(true, false));
    assert!(tab_fill(true, false) < tab_fill(true, true));
}
