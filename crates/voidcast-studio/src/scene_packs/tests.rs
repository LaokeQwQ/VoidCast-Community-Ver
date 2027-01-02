use super::*;
use crate::{
    autoshow::{AutoFx, Edit, SectionKind, Transition},
    smart_assist::TrackRole,
    workspace::{LayerMove, SHADER_COUNT},
};
use std::collections::HashSet;

#[test]
fn all_packs_are_distinct_playable_multilayer_scores_without_external_files() {
    let mut names = HashSet::new();
    let mut layouts = HashSet::new();
    let mut rhythms = HashSet::new();
    for style in Style::ALL {
        let mut ws = StudioWorkspace::new();
        let show = install_localized(&mut ws, style, None, true).unwrap();
        show.validate_workspace(&ws).unwrap();
        let decoded: AutoShow =
            serde_json::from_slice(&serde_json::to_vec(&show).unwrap()).unwrap();
        assert_eq!(show, decoded);
        assert_eq!(show.style, style);
        assert_eq!(show.song.bpm, style.bpm());
        assert_eq!(show.song.beats_ms.len(), show.song.energy.len());
        assert_eq!(show.sections.len(), 7);
        assert!(show
            .cues()
            .any(|c| c.fx != AutoFx::Off && c.intensity > 0.0));
        assert!(names.insert(style.pack_name(true)));
        assert_eq!(ws.deck_name(1), Some(style.pack_name(true)));
        assert_ne!(style.pack_name(false), style.pack_name(true));
        assert_eq!(ws.deck_count(), 2);

        let mut layout = Vec::new();
        let mut speeds = HashSet::new();
        for col in columns(1) {
            assert!(ws.is_launchable_column(col));
            assert!(ws.arena.custom_column_names[usize::from(col)]);
            for layer in [0, 1, 3] {
                let s = ws.clip_matrix.slot(layer, col).unwrap();
                let shader = s.shader_kind.unwrap();
                assert!(shader < SHADER_COUNT && shader != 4);
                assert!(s.media_path.is_none() && s.offline_path.is_none());
                assert!(s.audio_input.is_none() && s.effect_clip.is_none());
                assert!(s.has_media && !s.active && !s.persistent);
                assert!((0.1..=4.0).contains(&s.transport.speed));
                assert!(s.transport.opacity > 0.0 && s.transport.opacity <= 1.0);
                assert!(fx::validate(&s.clip_effects));
                assert!(s.clip_effects.iter().all(|e| e.sequence.valid()));
                layout.push(shader);
                speeds.insert(s.transport.speed.to_bits());
            }
            assert!(!ws.clip_matrix.slot(4, col).unwrap().has_media);
            let seq = ws.clip_matrix.slot(1, col).unwrap().clip_effects[0].sequence;
            assert!(seq.enabled);
            assert!((1..16).any(|n| seq.sample(n as f32 / 4.) != seq.sample(0.0)));
            if col == DECK_COLUMNS {
                assert!(rhythms.insert(seq.levels));
            }
        }
        assert!(layouts.insert(layout));
        assert!(speeds.len() >= 3);
        for kind in SectionKind::ALL {
            assert!(show.sections.iter().any(|s| s.segment.kind == kind));
        }
        for s in &show.sections {
            assert_eq!(s.cues[0].at_ms, s.segment.start_ms);
            for c in &s.cues {
                assert!(show.song.beats_ms.binary_search(&c.at_ms).is_ok());
                assert_eq!(c.columns[3], None);
                assert_eq!(c.opacity[0], 1.);
                for col in &c.columns[..3] {
                    assert!(columns(1).contains(&col.unwrap()));
                }
                assert_eq!(c.transition == Transition::Cut, c.fade_ms == 0);
                if matches!(style, Style::Corporate | Style::Ambient) {
                    assert_eq!(c.transition, Transition::Fade);
                    assert!(!matches!(c.fx, AutoFx::Glitch | AutoFx::Kaleidoscope));
                }
            }
        }
        // Model-only handoff test: every authored column is also launchable
        // independently of AutoShow, without an output or decoder.
        for col in columns(1) {
            ws.trigger_arena_column(col).unwrap();
            assert_eq!(ws.current_scene_column(), Some(col));
        }
    }
    assert_eq!(layouts.len(), 8);
}

#[test]
fn imported_grid_stays_exact_and_existing_media_can_be_assigned_and_undone() {
    let mut ws = StudioWorkspace::new();
    ws.place_slot_media(
        1,
        7,
        "backdrop.png".into(),
        "Backdrop".into(),
        "PNG".into(),
        (640, 480),
    )
    .unwrap();
    let mut song = SongAnalysis::preset(110., 72_000);
    song.beats_ms[5] += 9;
    // Repeat a section kind with a different starting shot.
    song.segments[1].kind = SectionKind::Intro;
    let mut show = install(&mut ws, Style::House, Some(song.clone())).unwrap();
    assert_eq!(show.song, song);
    assert_eq!(show.sections[0].cues[0].columns[0], Some(10));
    assert_eq!(show.sections[1].cues[0].columns[0], Some(11));
    let old = show.clone();
    show.edit(&ws, Edit::Assign(0, 0, 1, 7)).unwrap();
    assert_eq!(show.cue_at(0).unwrap().columns[1], Some(7));
    assert!(show.undo());
    assert_eq!(show, old);
    assert!(show.redo());
    show.edit(&ws, Edit::Regenerate(2)).unwrap();
    assert!(show.sections[2]
        .cues
        .iter()
        .flat_map(|c| c.columns.into_iter().flatten())
        .all(|col| columns(1).contains(&col)));
    assert_eq!(show.cue_at(0).unwrap().columns[1], Some(7));
    show.validate_workspace(&ws).unwrap();
}

#[test]
fn preserves_mix_and_protected_pages_and_reaches_column_sixty() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.select_clip_for_preview(1, 3).unwrap();
    ws.arena.bpm = 102.;
    ws.arena.clip_speed = 1.75;
    ws.arena.crossfader = 0.31;
    ws.clip_matrix
        .slot_mut(1, 19)
        .unwrap()
        .clip_effects
        .push(fx::new_slot(1).unwrap());
    ws.add_deck().unwrap();
    ws.clip_matrix.slot_mut(3, 20).unwrap().offline_path = Some("offline.mov".into());
    ws.add_deck().unwrap();
    ws.set_deck_metadata(3, Some("Reserved"), None).unwrap();
    ws.add_deck().unwrap();
    ws.clip_matrix.slot_mut(0, 49).unwrap().persistent = true;
    let before = ws.clone();
    let show = install(&mut ws, Style::Techno, None).unwrap();
    assert_eq!(ws.deck_count(), MAX_DECKS);
    assert_eq!(ws.deck_name(5), Some(Style::Techno.pack_name(false)));
    assert!(show.cues().any(|c| c.columns.contains(&Some(59))));
    assert_eq!(
        ws.clip_matrix.active_slot_per_layer,
        before.clip_matrix.active_slot_per_layer
    );
    assert_eq!(ws.arena.active_deck, before.arena.active_deck);
    assert_eq!(ws.arena.selected_clip, before.arena.selected_clip);
    assert_eq!(ws.arena.preview_shader, before.arena.preview_shader);
    assert_eq!(ws.arena.bpm, 102.);
    assert_eq!(ws.arena.clip_speed, 1.75);
    assert_eq!(ws.arena.crossfader, 0.31);
    for layer in STAGE_LAYERS {
        for col in 0..50 {
            assert_eq!(
                ws.clip_matrix.slot(layer, col),
                before.clip_matrix.slot(layer, col)
            );
        }
    }
    let full = ws.clip_matrix.slots.clone();
    assert!(install(&mut ws, Style::Trap, None).is_err());
    assert_eq!(full, ws.clip_matrix.slots);
}

#[test]
fn uses_paint_order_without_repurposing_manual_tracks() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(0, TrackRole::Lyrics).unwrap();
    ws.move_layer(3, LayerMove::Bottom).unwrap();
    let tracks = ws.arena.track_metadata.clone();
    let show = install(&mut ws, Style::Guofeng, None).unwrap();
    assert_eq!(tracks, ws.arena.track_metadata);
    let cue = show.cue_at(0).unwrap();
    assert_eq!(cue.columns, [None, Some(10), Some(10), None]);
    assert_eq!(cue.opacity[2], 1.);
    assert!(
        ws.clip_matrix.slot(1, 10).unwrap().clip_effects[0]
            .sequence
            .enabled
    );
    assert!(!ws.clip_matrix.slot(0, 10).unwrap().has_media);
    let mut four = StudioWorkspace::new();
    four.set_track_role(4, TrackRole::Overlay).unwrap();
    let show = install(&mut four, Style::Edm, None).unwrap();
    assert!(show
        .cues()
        .all(|cue| cue.columns.iter().all(Option::is_some)));
    show.validate_workspace(&four).unwrap();
}

#[test]
fn blocked_or_invalid_work_does_not_publish_a_partial_template() {
    let mut ws = StudioWorkspace::new();
    let old = ws.clone();
    ws.arena.take_active = true;
    assert!(install(&mut ws, Style::Techno, None).is_err());
    ws.arena.take_active = false;
    ws.mode = StudioMode::OnAir;
    assert!(install(&mut ws, Style::Techno, None).is_err());
    ws.mode = StudioMode::Authoring;
    let mut song = SongAnalysis::preset(120., 40_000);
    song.bpm = f32::NAN;
    assert!(install(&mut ws, Style::Techno, Some(song)).is_err());
    ws.set_track_role(0, TrackRole::Lyrics).unwrap();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    assert!(install(&mut ws, Style::Techno, None).is_err());
    assert_eq!(old.clip_matrix.slots, ws.clip_matrix.slots);
    assert_eq!(old.arena.decks, ws.arena.decks);
    assert_eq!(old.arena.column_names, ws.arena.column_names);
}

#[test]
fn changing_packs_keeps_old_decks_playable_across_undo_and_redo() {
    let mut ws = StudioWorkspace::new();
    let mut show = install(&mut ws, Style::House, None).unwrap();
    let old = show.clone();
    let first = ws.clip_matrix.slot(0, 10).unwrap().clone();
    let second = install(&mut ws, Style::Ambient, None).unwrap();
    assert_eq!(ws.deck_count(), 3);
    assert_eq!(ws.clip_matrix.slot(0, 10), Some(&first));
    show.replace(second.clone()).unwrap();
    assert_eq!(show.cue_at(0).unwrap().columns[0], Some(20));
    assert!(show.undo());
    assert_eq!(show, old);
    show.validate_workspace(&ws).unwrap();
    assert!(show.redo());
    assert_eq!(show, second);
    show.validate_workspace(&ws).unwrap();
}
