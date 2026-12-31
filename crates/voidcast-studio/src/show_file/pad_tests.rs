use super::*;
use crate::workspace::EffectClipKind::{
    BeatStrobe, BloomSurge, Kaleidoscope, MirrorX, Rack, RgbGlitch,
};

#[test]
fn effect_pad_codes_keep_the_original_macros_and_never_wrap() {
    let macros = [Kaleidoscope, MirrorX, RgbGlitch, BeatStrobe, BloomSurge];
    for (code, kind) in macros.into_iter().enumerate() {
        assert_eq!(kind.code(), Some(code as u8));
        assert_eq!(EffectClipKind::from_code(code as u8), Some(kind));
    }
    for id in 0..=u8::MAX {
        if usize::from(id) < crate::fx::COUNT {
            assert_eq!(Rack(id).code(), Some(5 + id));
            assert_eq!(EffectClipKind::from_code(5 + id), Some(Rack(id)));
        } else {
            assert_eq!(Rack(id).code(), None);
        }
        if usize::from(id) >= EffectClipKind::COUNT {
            assert_eq!(EffectClipKind::from_code(id), None);
        }
    }
}

#[test]
fn invalid_effect_pads_never_replace_an_open_show_or_become_generators() {
    let mut ws = StudioWorkspace::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pads.voidshow");
    let original = save(&ws, &path, None).unwrap();
    let index = original
        .show
        .clips
        .iter()
        .position(|p| p.effect == Some(0))
        .unwrap();
    let before = edit_key(&ws).unwrap();
    ws.trigger_clip_live(4, 1).unwrap();
    for (code, shader, version) in [
        (EffectClipKind::COUNT as u8, Some(11), 7),
        (u8::MAX, Some(11), 7),
        (5, None, 7),
        (5, Some(0), 7),
        (5, Some(11), 6),
    ] {
        let mut bad = original.clone();
        bad.show.version = version;
        bad.show.clips[index].effect = Some(code);
        bad.show.clips[index].shader = shader;
        assert!(Show::parse(&serde_json::to_vec(&bad.show).unwrap()).is_err());
        assert!(bad.apply(&mut ws, true).is_err());
        assert_eq!(ws.running_slot(4).unwrap().column, 1);
    }
    let mut mixed = original.show.clone();
    let target = &mut mixed.clips[index];
    target.effect = Some(5);
    target.shader = Some(EffectClipKind::RACK_SHADER);
    mixed.clip_effects.as_mut().unwrap().push(ClipEffectsRecord {
        row: target.row,
        col: target.col,
        effects: vec![Effect::from(&crate::fx::new_slot(0).unwrap())],
    });
    assert!(mixed.validate().is_err());

    let pad = ws.clip_matrix.slot_mut(4, 0).unwrap();
    pad.effect_clip = Some(Rack(u8::MAX));
    pad.shader_kind = Some(EffectClipKind::RACK_SHADER);
    assert!(!ws.can_trigger_clip(4, 0));
    assert!(ws.clip_matrix.trigger_slot(4, 0).is_err());
    assert_eq!(ws.running_slot(4).unwrap().column, 1);
    assert!(edit_key(&ws).is_err());
    assert!(save(&ws, &path, Some(&original)).is_err());
    assert_eq!(fs::read(path).unwrap(), original.bytes);
    original.apply(&mut ws, true).unwrap();
    assert!(before.same_targets(&edit_key(&ws).unwrap()));
    assert!(ws.running_slot(4).is_none());
}

#[cfg(feature = "gpui-ui")]
#[test]
fn all_rack_pads_round_trip_across_decks_without_auto_launch() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Effect).unwrap();
    let coordinates = |id: u8| (if id < 15 { 4 } else { 3 }, 5 + u16::from(id % 15));
    for id in 0..crate::fx::COUNT as u8 {
        let (layer, col) = coordinates(id);
        ws.select_deck(usize::from(col / crate::workspace::DECK_COLUMNS));
        assert!(ws.select_empty_pad(layer, col));
        ws.place_effect_pad(layer, col, Rack(id)).unwrap();
        assert_eq!(ws.slot_kind(layer, col), Some(AssetKind::Effect));
        assert!(ws.running_slot(layer).is_none());
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("all-pads.voidshow");
    save(&ws, &path, None).unwrap();
    let mut restored = StudioWorkspace::new();
    let saved = LoadedShow::open(&path, None).unwrap();
    saved.apply(&mut restored, true).unwrap();
    assert!(edit_key(&ws)
        .unwrap()
        .same_targets(&edit_key(&restored).unwrap()));
    assert!(restored.running_slot(3).is_none() && restored.running_slot(4).is_none());
    for id in 0..crate::fx::COUNT as u8 {
        let (layer, col) = coordinates(id);
        restored.trigger_clip_live(layer, col).unwrap();
        let pad = restored.running_slot(layer).unwrap();
        assert_eq!(pad.effect_clip, Some(Rack(id)));
        assert_eq!(pad.column, col);
    }
    // A different effect at the same address and with the same poster is a new target.
    restored.clip_matrix.slot_mut(4, 5).unwrap().effect_clip = Some(Rack(1));
    assert!(!edit_key(&ws)
        .unwrap()
        .same_targets(&edit_key(&restored).unwrap()));
}

#[cfg(feature = "gpui-ui")]
#[test]
fn rack_pad_placement_checks_the_current_selection_and_never_kicks_program() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(4, 0).unwrap();
    let before = edit_key(&ws).unwrap();
    let preview = ws.arena.selected_clip;
    assert!(ws.select_empty_pad(1, 6));
    assert!(ws.place_effect_pad(1, 6, Rack(0)).is_err());
    assert!(ws.select_empty_pad(4, 6));
    assert!(ws.place_effect_pad(4, 5, Rack(0)).is_err());
    assert!(ws.place_effect_pad(4, 6, Rack(u8::MAX)).is_err());
    ws.arena.take_active = true;
    assert!(ws.place_effect_pad(4, 6, Rack(0)).is_err());
    ws.arena.take_active = false;
    ws.mode = StudioMode::OnAir;
    assert!(ws.place_effect_pad(4, 6, Rack(0)).is_err());
    ws.mode = StudioMode::Authoring;
    assert_eq!(edit_key(&ws).unwrap(), before);
    ws.place_effect_pad(4, 6, Rack(24)).unwrap();
    assert!(ws.place_effect_pad(4, 6, Rack(0)).is_err());
    assert_eq!(ws.arena.selected_clip, preview);
    assert_eq!(ws.duplicate_selected().unwrap(), (4, 7));
    assert_eq!(
        ws.clip_matrix.slot(4, 7).unwrap().effect_clip,
        Some(Rack(24))
    );
    assert_eq!(ws.running_slot(4).unwrap().column, 0);
}
