use super::*;
use crate::lyrics::{parse_lrc, LyricVisual};
use crate::smart_assist::TrackRole;
use crate::workspace::{AudioPad, BEAT_DOT_SHADER};

fn at(ws: &StudioWorkspace, layer: u16, col: u16) -> Option<Anchor> {
    Some((
        layer,
        col,
        ws.arena.project_generation,
        ws.clip_matrix.slot(layer, col)?.transport.media_epoch,
    ))
}

#[test]
fn file_snapshot_survives_source_removal_and_repeated_cross_deck_pastes() {
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    ws.assign_slot_media(
        0,
        6,
        "show.mov".into(),
        "Show".into(),
        "MOV".into(),
        (1920, 1080),
    )
    .unwrap();
    let fx = crate::fx::new_slot(0).unwrap();
    let source = ws.clip_matrix.slot_mut(0, 6).unwrap();
    source.persistent = true;
    source.clip_effects.push(fx.clone());
    ws.arena.clip_scale = 1.6;
    ws.arena.clip_in_norm = 0.15;
    ws.arena.clip_cues[1] = Some(0.66);
    let file = ws.clip_transport((0, 6)).unwrap();
    board.copy(&ws, None).unwrap();
    ws.clear_slot(0, 6).unwrap();
    ws.set_track_role(1, TrackRole::Overlay).unwrap();
    ws.select_deck(1);
    assert!(ws.select_empty_pad(1, 12));
    let old = ws.clip_matrix.slot(1, 12).unwrap().clone();
    let key = board.paste(&mut ws, None).unwrap();
    assert_eq!(key, (1, 12));
    assert_eq!(ws.edit_pad(), Some(key));
    assert!(ws.arena.selected_clip.is_none());
    let pad = ws.clip_matrix.slot(1, 12).unwrap();
    assert_eq!((pad.layer, pad.column, pad.id), (1, 12, old.id));
    assert!(!pad.active && !pad.persistent);
    assert_eq!(pad.label, "Show");
    assert_eq!(pad.media_dims, Some((1920, 1080)));
    assert_eq!(pad.media_path.as_deref(), Some("show.mov"));
    assert_eq!(pad.clip_effects, std::slice::from_ref(&fx));
    assert_ne!(pad.transport.media_epoch, file.media_epoch);
    let first_epoch = pad.transport.media_epoch;
    assert_eq!(pad.transport.scale, file.scale);
    assert_eq!(pad.transport.cues, file.cues);
    assert_eq!(pad.transport.in_norm, file.in_norm);
    ws.clip_matrix.slot_mut(1, 12).unwrap().clip_effects.clear();
    let dest = at(&ws, 3, 19);
    assert_eq!(board.paste(&mut ws, dest), Ok((3, 19)));
    let pad = ws.clip_matrix.slot(3, 19).unwrap();
    assert_eq!(pad.clip_effects, [fx]);
    assert_ne!(pad.transport.media_epoch, first_epoch);
    assert!(ws.can_trigger_clip(3, 19));
}

#[test]
fn menu_copy_is_independent_of_selection_and_preserves_live_preview() {
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_speed = 0.75;
    let preview = ws.clip_transport((0, 1));
    assert!(ws.select_empty_pad(1, 9));
    let program = ws.clip_matrix.active_slot_per_layer.clone();
    let before = ws.clip_matrix.slots.clone();
    board.copy(&ws, at(&ws, 0, 0)).unwrap();
    assert_eq!(ws.clip_matrix.slots, before);
    assert_eq!(ws.edit_pad(), Some((1, 9)));
    let dest = at(&ws, 1, 7);
    assert_eq!(board.paste(&mut ws, dest), Ok((1, 7)));
    assert_eq!(
        ws.clip_matrix.slot(1, 7).unwrap().shader_kind,
        before[0].shader_kind
    );
    assert_eq!(ws.arena.selected_clip, Some((0, 1)));
    assert_eq!(ws.clip_transport((0, 1)), preview);
    assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
    assert_eq!(ws.edit_pad(), Some((1, 7)));
    assert_eq!(board.paste(&mut ws, None), Err(DuplicateError::Occupied));
}

#[test]
fn stale_menu_wrong_deck_or_new_show_cannot_consume_a_copy() {
    use DuplicateError::*;
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    let target = at(&ws, 0, 6);
    assert_eq!(board.paste(&mut ws, target), Err(EmptyClipboard));
    board.copy(&ws, None).unwrap();
    assert!(board.available_in(&ws));
    ws.select_deck(1);
    assert_eq!(board.paste(&mut ws, target), Err(Stale));
    ws.select_deck(0);
    ws.assign_slot_shader(0, 6, BEAT_DOT_SHADER, "Orb").unwrap();
    assert_eq!(ws.duplicate_at(target), Err(Stale));
    assert_eq!(board.copy(&ws, target), Err(Stale));
    ws.clear_slot(0, 6).unwrap();
    assert_eq!(board.paste(&mut ws, target), Err(Stale));
    let mut fresh = StudioWorkspace::new();
    assert!(!board.available_in(&fresh));
    assert_eq!(board.paste(&mut fresh, target), Err(EmptyClipboard));
    assert_eq!(board.copy(&fresh, target), Err(Stale));
    assert!(fresh.vacant_pad(0, 6) && ws.vacant_pad(0, 6));
}

#[test]
fn paste_revalidates_the_lane_occupancy_and_all_edit_locks() {
    use DuplicateError::*;
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    board.copy(&ws, None).unwrap();
    let target = at(&ws, 1, 6);
    ws.set_track_role(1, TrackRole::Effect).unwrap();
    assert_eq!(
        board.paste(&mut ws, target),
        Err(NeedsTrack(AssetKind::Generator))
    );
    ws.set_track_role(1, TrackRole::Material).unwrap();
    ws.clip_matrix.slot_mut(1, 6).unwrap().persistent = true;
    ws.clip_matrix.slot_mut(1, 7).unwrap().offline_path = Some("lost".into());
    ws.clip_matrix
        .slot_mut(1, 8)
        .unwrap()
        .clip_effects
        .push(crate::fx::new_slot(0).unwrap());
    ws.clip_matrix.active_slot_per_layer[1] = Some(ws.clip_matrix.slot(1, 9).unwrap().id);
    let before = ws.clip_matrix.slots.clone();
    for col in [0, 6, 7, 8, 9] {
        let anchor = at(&ws, 1, col);
        assert_eq!(board.paste(&mut ws, anchor), Err(Occupied));
    }
    let dest = at(&ws, 0, 9);
    ws.mode = StudioMode::OnAir;
    assert_eq!(board.paste(&mut ws, dest), Err(Locked));
    ws.mode = StudioMode::Authoring;
    ws.arena.take_target = Some((0, 0));
    assert_eq!(board.paste(&mut ws, dest), Err(Busy));
    ws.arena.take_target = None;
    ws.arena.show_midi_map = true;
    assert_eq!(board.paste(&mut ws, dest), Err(Busy));
    ws.arena.show_midi_map = false;
    ws.arena.audition.next_beat = true;
    assert_eq!(board.paste(&mut ws, dest), Err(Busy));
    assert_eq!(ws.clip_matrix.slots, before);
}

#[test]
fn copying_an_active_audio_source_never_propagates_its_local_device_binding() {
    use crate::preferences::{AudioInputBackend, AudioInputSource};
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    ws.set_track_role(3, TrackRole::Audio).unwrap();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    let source = AudioInputSource {
        backend: AudioInputBackend::DirectShow,
        host: String::new(),
        device: "Booth".into(),
        sample_rate_hz: 48_000,
        buffer_ms: 100,
        continuous: true,
        channel_pair: 0,
        auto_gain: false,
        buffer_frames: 0,
    };
    ws.assign_slot_audio(3, 6, source.clone()).unwrap();
    ws.trigger_clip_live(3, 6).unwrap();
    let src = at(&ws, 3, 6);
    board.copy(&ws, src).unwrap();
    let dest = at(&ws, 1, 8);
    assert_eq!(board.paste(&mut ws, dest), Ok((1, 8)));
    assert_eq!(ws.duplicate_at(src), Ok((3, 7)));
    for (l, c) in [(1, 8), (3, 7)] {
        let pad = ws.clip_matrix.slot(l, c).unwrap();
        assert_eq!(pad.audio_input, Some(AudioPad::default()));
        assert!(!pad.active && !ws.can_trigger_clip(l, c));
    }
    assert_eq!(ws.active_audio_input(), Some((3, 6, &source)));
}

#[test]
fn custom_fx_and_lyrics_copy_across_compatible_tracks_without_going_live() {
    use crate::workspace::EffectClipKind::Rack;
    let mut ws = StudioWorkspace::new();
    let mut board = PadClipboard::default();
    ws.set_track_role(1, TrackRole::Effect).unwrap();
    assert!(ws.select_empty_pad(4, 8));
    ws.place_effect_pad(4, 8, Rack(24)).unwrap();
    board.copy(&ws, None).unwrap();
    let dest = at(&ws, 1, 9);
    assert_eq!(board.paste(&mut ws, dest), Ok((1, 9)));
    assert_eq!(
        ws.clip_matrix.slot(1, 9).unwrap().effect_clip,
        Some(Rack(24))
    );
    assert!(ws.can_trigger_clip(1, 9));
    assert!(ws.running_slot(1).is_none());
    ws.set_track_role(3, TrackRole::Lyrics).unwrap();
    ws.set_track_role(0, TrackRole::Overlay).unwrap();
    let mut words = LyricVisual::new(parse_lrc("[00:01]Verse\n[00:02]Chorus").unwrap());
    words.style.position = [0.2, 0.6];
    ws.assign_slot_lyrics(3, 7, words.clone(), "Song").unwrap();
    ws.trigger_clip_live(3, 7).unwrap();
    board.copy(&ws, at(&ws, 3, 7)).unwrap();
    let dest = at(&ws, 0, 8);
    assert_eq!(board.paste(&mut ws, dest), Ok((0, 8)));
    assert_eq!(
        ws.clip_matrix.slot(0, 8).unwrap().lyrics.as_ref(),
        Some(&words)
    );
    assert_eq!(
        ws.running_slot(3)
            .unwrap()
            .lyrics
            .as_ref()
            .unwrap()
            .visible_line,
        Some(0)
    );
    assert!(ws.running_slot(0).is_none());
}
