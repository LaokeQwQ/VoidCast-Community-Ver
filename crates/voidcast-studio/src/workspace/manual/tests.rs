use super::*;
use crate::{
    lyrics::{parse_lrc, LyricBinding},
    preferences::AudioInputBackend,
    smart_assist::TrackRole,
};

fn song() -> LyricVisual {
    LyricVisual::new(parse_lrc("[00:00]One\n[00:01]Two").unwrap())
}

fn input(name: &str) -> AudioInputSource {
    AudioInputSource {
        backend: AudioInputBackend::DirectShow,
        host: String::new(),
        device: name.into(),
        sample_rate_hz: 48_000,
        buffer_ms: 100,
        continuous: true,
        channel_pair: 0,
        auto_gain: false,
        buffer_frames: 0,
    }
}

fn line(ws: &StudioWorkspace, layer: u16) -> Option<&str> {
    ws.running_slot(layer)?.lyrics.as_ref()?.current_text()
}

#[test]
fn explicit_presses_step_then_release_and_x_resets_the_song() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Overlay).unwrap();
    let mut lyric = song();
    lyric.trigger_line(1);
    lyric.follow_playback = true;
    ws.assign_slot_lyrics(3, 10, lyric, "Verse").unwrap();
    assert_eq!(ws.arena.selected_clip, Some((3, 10)));
    let stored = ws.clip_matrix.slot(3, 10).unwrap().lyrics.as_ref().unwrap();
    assert!(!stored.follow_playback && stored.visible_line.is_none());
    assert_eq!(stored.selected_line, 1);
    assert_eq!(ws.slot_kind(3, 10), Some(AssetKind::Lyrics));
    assert!(ws.can_trigger_clip(3, 10));
    assert!(!ws.can_trigger_remote_clip(3, 10));
    assert!(ws.clip_matrix.trigger_slot(3, 10).is_err());
    ws.start_take_transition();
    assert!(!ws.arena.take_active && ws.running_slot(3).is_none());
    ws.trigger_clip_live(3, 10).unwrap();
    assert_eq!(line(&ws, 3), Some("Two"));
    ws.trigger_clip_live(3, 10).unwrap();
    assert!(ws.running_slot(3).is_none());
    ws.trigger_clip_live(3, 10).unwrap();
    ws.advance_playback(600.);
    assert_eq!(line(&ws, 3), Some("One"));
    assert!(!ws.use_clip_cue(0));
    assert!(!ws.set_clip_reverse(true));
    assert!(ws.clip_transport((3, 10)).is_none());
    ws.trigger_clip_live(3, 10).unwrap();
    assert_eq!(line(&ws, 3), Some("Two"));
    ws.eject_arena_layer(3);
    ws.trigger_clip_live(3, 10).unwrap();
    assert_eq!(line(&ws, 3), Some("One"));
    ws.trigger_clip_live(3, 2).unwrap();
    let former = ws.clip_matrix.slot(3, 10).unwrap();
    assert!(!former.active && former.lyrics.as_ref().unwrap().visible_line.is_none());
    assert_eq!(ws.running_slot(3).unwrap().column, 2);
}

#[cfg(feature = "gpui-ui")]
#[test]
fn explicit_hide_preserves_progress_and_rejects_stale_events() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Overlay).unwrap();
    ws.assign_slot_lyrics(3, 10, song(), "Words").unwrap();
    ws.trigger_clip_live(3, 10).unwrap();
    let epoch = ws.running_slot(3).unwrap().transport.media_epoch;
    ws.trigger_clip_live(3, 10).unwrap();
    assert!(!ws.hide_lyric_pad(3, 10, epoch, 0));
    assert!(!ws.hide_lyric_pad(3, 10, epoch + 1, 1));
    assert!(!ws.hide_lyric_pad(3, 9, epoch, 1));
    assert_eq!(line(&ws, 3), Some("Two"));
    assert!(ws.hide_lyric_pad(3, 10, epoch, 1));
    assert_eq!(line(&ws, 3), None);
    assert!(!ws.hide_lyric_pad(3, 10, epoch, 1));
    ws.trigger_clip_live(3, 10).unwrap();
    assert_eq!(line(&ws, 3), Some("Two"));
    ws.trigger_clip_live(3, 2).unwrap();
    assert!(!ws.hide_lyric_pad(3, 10, epoch, 1));
    assert_eq!(ws.running_slot(3).unwrap().column, 2);
    ws.trigger_clip_live(3, 10).unwrap();
    assert_eq!(line(&ws, 3), Some("One"));
}

#[test]
fn assignment_and_replacement_are_typed_and_protect_live_or_pinned_pads() {
    let mut ws = StudioWorkspace::new();
    assert!(ws.assign_slot_lyrics(1, 10, song(), "Verse").is_err());
    ws.set_track_role(1, TrackRole::Overlay).unwrap();
    assert!(ws.assign_slot_lyrics(1, 0, song(), "Verse").is_err());
    assert!(ws
        .assign_slot_lyrics(1, STAGE_COLUMNS, song(), "Verse")
        .is_err());
    assert!(ws.assign_slot_lyrics(2, 10, song(), "Verse").is_err());
    let mut invalid = song();
    invalid.document.lines.clear();
    assert!(ws.assign_slot_lyrics(1, 10, invalid, "Verse").is_err());
    ws.clip_matrix.slot_mut(1, 10).unwrap().offline_path = Some("lost.mov".into());
    assert!(ws.assign_slot_lyrics(1, 10, song(), "Verse").is_err());
    ws.clear_slot(1, 10).unwrap();
    ws.assign_slot_lyrics(1, 10, song(), "Verse").unwrap();
    ws.assign_slot_lyrics(1, 10, song(), "Edited").unwrap();
    ws.toggle_slot_persistent(1, 10).unwrap();
    assert!(ws.assign_slot_lyrics(1, 10, song(), "No").is_err());
    assert!(ws.assign_slot_shader(1, 10, 1, "No").is_err());
    ws.toggle_slot_persistent(1, 10).unwrap();
    ws.trigger_clip_live(1, 10).unwrap();
    assert!(ws.assign_slot_lyrics(1, 10, song(), "No").is_err());
    assert!(ws.assign_slot_shader(1, 10, 1, "No").is_err());
    assert!(ws.set_track_role(1, TrackRole::Audio).is_err());
    assert_eq!(ws.running_slot(1).unwrap().label, "Edited");
    ws.eject_arena_layer(1);
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    assert!(ws.assign_slot_audio(1, 10, input("Microphone")).is_err());
    assert!(!ws.can_trigger_clip(1, 10));
    ws.set_track_role(1, TrackRole::Overlay).unwrap();
    ws.assign_slot_shader(1, 10, 1, "Picture").unwrap();
    assert!(ws.can_trigger_remote_clip(1, 10));
    assert!(!ws.clip_matrix.slot(1, 10).unwrap().manual_only());
}

#[test]
fn bound_lyrics_clear_only_on_the_right_successful_launch_including_take() {
    for seconds in [0., 0.5] {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Lyrics).unwrap();
        let mut visual = song();
        visual.binding = Some(LyricBinding {
            track_id: 3,
            clip_id: Some(3 * 64),
            clear_on_other_clip_on_track: true,
        });
        ws.assign_slot_lyrics(4, 12, visual, "Verse").unwrap();
        ws.trigger_clip_live(4, 12).unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(3, 0).unwrap();
        assert!(ws.trigger_clip_live(3, 18).is_err());
        assert_eq!(line(&ws, 4), Some("One"));
        ws.arena.layer_strips[3].auto_transition_sec = seconds;
        ws.select_clip_for_preview(3, 1).unwrap();
        assert_eq!(line(&ws, 4), Some("One"));
        ws.start_take_transition();
        if seconds > 0. {
            ws.trigger_clip_live(4, 12).unwrap();
            assert!(ws.arena.take_active);
            assert_eq!(line(&ws, 4), Some("Two"));
            ws.advance_playback(1.);
        }
        assert_eq!(ws.running_slot(3).unwrap().column, 1);
        assert!(ws.running_slot(4).is_none());
        ws.trigger_clip_live(4, 12).unwrap();
        assert_eq!(line(&ws, 4), Some("One"));
        ws.trigger_arena_column(2).unwrap();
        assert!(ws.running_slot(4).is_none());
    }
}

#[test]
fn scene_go_never_fires_manual_pads_or_advances_or_drops_unrelated_ones() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Overlay).unwrap();
    ws.set_track_role(4, TrackRole::Audio).unwrap();
    ws.assign_slot_lyrics(3, 10, song(), "Verse").unwrap();
    ws.assign_slot_audio(4, 10, input("USB")).unwrap();
    assert!(!ws.is_launchable_column(10));
    ws.assign_slot_shader(0, 10, 1, "Picture").unwrap();
    ws.assign_slot_shader(0, 11, 2, "Picture 2").unwrap();
    ws.trigger_clip_live(3, 1).unwrap();
    ws.trigger_arena_column(10).unwrap();
    assert_eq!(ws.running_slot(3).unwrap().column, 1);
    assert!(ws.active_audio_input().is_none());
    ws.trigger_clip_live(3, 10).unwrap();
    ws.trigger_clip_live(4, 10).unwrap();
    for col in [10, 11] {
        ws.trigger_arena_column(col).unwrap();
        assert_eq!(line(&ws, 3), Some("One"));
        assert_eq!(ws.active_audio_input().unwrap().0, 4);
        assert_eq!(ws.current_scene_column(), Some(col));
    }
    ws.trigger_arena_column(0).unwrap();
    assert_eq!(ws.running_slot(3).unwrap().column, 0);
    // The starter FX on the newly typed audio track must not replace its input.
    assert_eq!(ws.active_audio_input().unwrap().0, 4);
    ws.eject_all_arena_layers();
    assert!(ws.active_audio_input().is_none());
}

#[test]
fn devices_require_local_binding_are_exclusive_and_can_be_performed_on_air() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(4, TrackRole::Audio).unwrap();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    assert!(ws.assign_slot_audio(4, 10, input("")).is_err());
    ws.assign_slot_audio(4, 10, input("Booth")).unwrap();
    ws.assign_slot_audio(1, 11, input("USB")).unwrap();
    assert_eq!(ws.slot_kind(1, 11), Some(AssetKind::Audio));
    assert_eq!(ws.clip_matrix.slot(1, 11).unwrap().label, "Audio input");
    assert!(!ws.can_trigger_remote_clip(1, 11));
    assert!(ws.active_audio_input().is_none());
    ws.arena.layer_strips[1].auto_transition_sec = 0.;
    ws.start_take_transition();
    assert!(ws.running_slot(1).is_none());
    ws.clip_matrix.slot_mut(1, 11).unwrap().audio_input = Some(AudioPad::default());
    ws.trigger_clip_live(0, 1).unwrap();
    ws.trigger_clip_live(4, 10).unwrap();
    assert!(!ws.can_trigger_clip(1, 11));
    assert!(ws.trigger_clip_live(1, 11).is_err());
    assert_eq!(ws.active_audio_input().unwrap().2.device, "Booth");
    assert!(ws.assign_slot_audio(4, 10, input("Changed")).is_err());
    ws.assign_slot_audio(1, 11, input("Rebound")).unwrap();
    ws.enter_on_air().unwrap();
    assert!(matches!(
        ws.assign_slot_audio(1, 11, input("Locked")),
        Err(StudioError::OnAirLocked { .. })
    ));
    assert!(ws.clear_slot(4, 10).is_err());
    ws.trigger_clip_live(1, 11).unwrap();
    assert_eq!(ws.active_audio_input().unwrap().2.device, "Rebound");
    assert!(ws.running_slot(4).is_none());
    ws.trigger_clip_live(1, 11).unwrap();
    assert!(ws.active_audio_input().is_none());
    assert_eq!(ws.running_slot(0).unwrap().column, 1);
}

#[test]
fn role_changes_and_pending_takes_cannot_drop_or_promote_an_invalid_pad() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.set_track_role(0, TrackRole::Overlay).unwrap();
    assert!(ws.set_track_role(0, TrackRole::Audio).is_err());
    assert_eq!(ws.running_slot(0).unwrap().column, 0);
    ws.select_clip_for_preview(3, 1).unwrap();
    ws.start_take_transition();
    assert!(ws.arena.take_active);
    assert!(ws.set_track_role(3, TrackRole::Lyrics).is_err());
    assert!(ws.assign_slot_lyrics(0, 10, song(), "No").is_err());
    ws.clip_matrix.slot_mut(3, 1).unwrap().offline_path = Some("gone.mov".into());
    ws.advance_playback(2.);
    assert!(!ws.arena.take_active && ws.running_slot(3).is_none());
    ws.clip_matrix.slot_mut(0, 2).unwrap().id = 92;
    assert!(!ws.can_trigger_remote_clip(0, 2));
    assert!(ws.trigger_clip_live(0, 2).is_err());
    assert_eq!(ws.running_slot(0).unwrap().column, 0);
}

fn source(ws: &StudioWorkspace, layer: u16, column: u16) -> Option<&AudioInputSource> {
    ws.clip_matrix
        .slot(layer, column)?
        .audio_input
        .as_ref()?
        .source
        .as_ref()
}

#[test]
fn shelf_changes_follow_idle_pads_including_pins_but_do_not_revive_an_unbound_device() {
    let mut ws = StudioWorkspace::new();
    let mic = input("Booth USB");
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    ws.set_track_role(4, TrackRole::Audio).unwrap();
    for (layer, column) in [(1, 8), (4, 9), (4, 15)] {
        ws.assign_slot_audio(layer, column, mic.clone()).unwrap();
    }
    ws.assign_slot_audio(1, 8, input("BOOTH usb")).unwrap();
    ws.toggle_slot_persistent(1, 8).unwrap();
    ws.trigger_clip_live(4, 9).unwrap();
    ws.arena.layer_strips[4].bypassed = true;
    let mut changed = mic.clone();
    changed.sample_rate_hz = 44_100;
    changed.buffer_ms = 50;
    changed.continuous = false;
    ws.enter_on_air().unwrap();
    ws.update_audio_source(&changed);
    ws.unbind_audio_source(&changed);
    assert_eq!(source(&ws, 4, 15), Some(&mic));
    ws.exit_on_air();
    ws.update_audio_source(&AudioInputSource {
        sample_rate_hz: 0,
        ..changed.clone()
    });
    assert_eq!(source(&ws, 4, 15), Some(&mic));
    ws.update_audio_source(&changed);
    assert_eq!(source(&ws, 1, 8), Some(&changed));
    assert_eq!(source(&ws, 4, 15), Some(&changed));
    assert_eq!(source(&ws, 4, 9), Some(&mic));
    ws.unbind_audio_source(&changed);
    assert_eq!(source(&ws, 4, 9), Some(&mic));
    assert_eq!(ws.active_audio_input(), Some((4, 9, &mic)));
    assert!(ws.routed_audio_input().is_none());
    ws.update_audio_source(&mic);
    assert!(source(&ws, 1, 8).is_none() && source(&ws, 4, 15).is_none());
    assert!(!ws.can_trigger_clip(4, 15));
    let pin = ws.clip_matrix.slot(1, 8).unwrap();
    assert!(pin.persistent && pin.manual_only() && pin.has_media && !pin.active);
    assert!(ws.trigger_clip_live(1, 8).is_err());
    assert_eq!(ws.active_audio_input(), Some((4, 9, &mic)));
}

#[test]
fn shelf_keeps_native_manual_and_legacy_audio_formats_distinct() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    let legacy = input("Mixer");
    let native = AudioInputSource {
        sample_rate_hz: 0,
        buffer_ms: 0,
        ..legacy.clone()
    };
    ws.assign_slot_audio(1, 8, native.clone()).unwrap();
    let mut manual = native.clone();
    manual.set_input_rate(44_100);
    manual.set_buffer_samples(512);
    ws.update_audio_source(&manual);
    assert_eq!(source(&ws, 1, 8), Some(&manual));
    for bad in [
        AudioInputSource {
            sample_rate_hz: 0,
            ..legacy.clone()
        },
        AudioInputSource {
            sample_rate_hz: 0,
            ..manual.clone()
        },
    ] {
        assert!(!bad.valid());
        ws.update_audio_source(&bad);
        assert_eq!(source(&ws, 1, 8), Some(&manual));
    }
    ws.update_audio_source(&legacy);
    assert_eq!(source(&ws, 1, 8), Some(&legacy));
    ws.update_audio_source(&native);
    assert_eq!(source(&ws, 1, 8), Some(&native));
    assert!(ws.active_audio_input().is_none());
}

#[test]
fn different_asio_pairs_are_independent_and_same_lane_switches_do_not_leave_multiple_armed() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Audio).unwrap();
    let pair_a = AudioInputSource {
        backend: AudioInputBackend::Asio,
        host: "ASIO".into(),
        ..input("Mixer")
    };
    let pair_b = AudioInputSource {
        channel_pair: 1,
        ..pair_a.clone()
    };
    ws.assign_slot_audio(3, 7, pair_a.clone()).unwrap();
    ws.assign_slot_audio(3, 8, pair_b.clone()).unwrap();
    let changed = AudioInputSource {
        buffer_frames: 256,
        ..pair_b.clone()
    };
    ws.update_audio_source(&changed);
    assert_eq!(source(&ws, 3, 7), Some(&pair_a));
    assert_eq!(source(&ws, 3, 8), Some(&changed));
    ws.trigger_clip_live(3, 7).unwrap();
    assert_eq!(ws.routed_audio_input(), Some((3, 7, &pair_a)));
    ws.trigger_clip_live(3, 8).unwrap();
    assert_eq!(ws.routed_audio_input(), Some((3, 8, &changed)));
    assert!(!ws.clip_matrix.slot(3, 7).unwrap().active);
    ws.arena.layer_strips[3].bypassed = true;
    assert_eq!(ws.active_audio_input(), Some((3, 8, &changed)));
    assert!(ws.routed_audio_input().is_none());
    ws.arena.layer_strips[3].bypassed = false;
    assert_eq!(ws.routed_audio_input(), Some((3, 8, &changed)));
    ws.unbind_audio_source(&pair_a);
    assert!(ws.trigger_clip_live(3, 7).is_err());
    assert_eq!(ws.routed_audio_input(), Some((3, 8, &changed)));
    ws.trigger_clip_live(3, 8).unwrap();
    assert!(ws.active_audio_input().is_none());
}

#[test]
fn audition_undo_redo_preview_and_deck_changes_cannot_start_an_input() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    ws.assign_slot_audio(1, 8, input("Mixer")).unwrap();
    assert!(ws.audition_rack(crate::fx::PRESETS[1].rack()));
    assert!(ws.apply_rack());
    ws.trigger_clip_live(1, 8).unwrap();
    ws.eject_arena_layer(1);
    for _ in 0..2 {
        assert!(ws.swap_rack());
        ws.select_deck(1);
        ws.select_deck(0);
        ws.select_clip_for_preview(1, 8).unwrap();
        ws.start_take_transition();
        ws.advance_playback(5.);
        assert!(!ws.arena.take_active);
        assert!(ws.active_audio_input().is_none());
    }
}

#[test]
fn audio_reaction_is_session_only_and_reset_uses_the_sparse_model_id() {
    let mut ws = StudioWorkspace::new();
    let accent = AudioReaction {
        layer: 3,
        mode: AudioReactionMode::Both,
        amount: 0.4,
    };
    assert_eq!(ws.arena.audio_reaction, None);
    ws.arena.audio_reaction = Some(accent);
    ws.reset_layer_transform(2);
    ws.select_deck(1);
    ws.trigger_clip_live(3, 0).unwrap();
    assert!(ws.set_track_role(3, TrackRole::Audio).is_err());
    assert_eq!(ws.arena.audio_reaction, Some(accent));
    ws.reset_layer_transform(3);
    assert_eq!(ws.arena.audio_reaction, None);
    ws.arena.audio_reaction = Some(accent);
    ws.eject_all_arena_layers();
    assert_eq!(ws.arena.audio_reaction, None);
    ws.arena.audio_reaction = Some(accent);
    ws.set_track_role(3, TrackRole::Audio).unwrap();
    assert_eq!(ws.arena.audio_reaction, None);
}

#[test]
fn parked_offline_file_preserves_running_lane_until_compatible_again() {
    let mut ws = StudioWorkspace::new();
    ws.assign_slot_shader(0, 12, 1, "Background").unwrap();
    // A missing file imported from a show has a path but has_media == false.
    ws.clip_matrix.slot_mut(4, 12).unwrap().offline_path = Some("lost.PNG".into());
    assert_eq!(ws.slot_kind(4, 12), Some(AssetKind::Image));
    ws.trigger_clip_live(4, 1).unwrap();
    ws.trigger_arena_column(12).unwrap();
    assert_eq!(ws.running_slot(4).unwrap().column, 1);
    assert_eq!(ws.current_scene_column(), Some(12));
    ws.eject_arena_layer(4);
    ws.set_track_role(4, TrackRole::Overlay).unwrap();
    assert_eq!(ws.current_scene_column(), None);
    ws.trigger_clip_live(0, 0).unwrap();
    assert!(!ws.is_launchable_column(12));
    assert!(ws.trigger_arena_column(12).is_err());
    assert_eq!(ws.running_slot(0).unwrap().column, 0);
    ws.set_track_role(4, TrackRole::Lyrics).unwrap();
    ws.assign_slot_lyrics(4, 10, song(), "Words").unwrap();
    ws.trigger_clip_live(4, 10).unwrap();
    ws.trigger_arena_column(12).unwrap();
    assert_eq!(line(&ws, 4), Some("One"));
}

#[test]
fn switching_between_lyric_pads_resets_previous_lines_and_preserves_other_lanes() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(3, TrackRole::Lyrics).unwrap();
    ws.assign_slot_lyrics(3, 8, song(), "First").unwrap();
    ws.assign_slot_lyrics(3, 9, song(), "Second").unwrap();
    ws.trigger_clip_live(0, 0).unwrap();
    ws.trigger_clip_live(3, 8).unwrap();
    ws.trigger_clip_live(3, 8).unwrap();
    assert_eq!(line(&ws, 3), Some("Two"));
    ws.trigger_clip_live(3, 9).unwrap();
    assert_eq!(line(&ws, 3), Some("One"));
    let first = ws.clip_matrix.slot(3, 8).unwrap();
    assert!(!first.active && first.lyrics.as_ref().unwrap().visible_line.is_none());
    ws.trigger_clip_live(3, 8).unwrap();
    assert_eq!(line(&ws, 3), Some("One"));
    assert_eq!(ws.running_slot(0).unwrap().column, 0);
}

#[test]
fn a_stale_audio_coordinate_cannot_masquerade_as_another_device() {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    ws.assign_slot_audio(1, 8, input("Mixer")).unwrap();
    ws.assign_slot_audio(1, 9, input("Mic")).unwrap();
    ws.trigger_clip_live(1, 8).unwrap();
    ws.clip_matrix.slot_mut(1, 8).unwrap().column = 9;
    assert!(ws.active_audio_input().is_none());
    assert!(ws.routed_audio_input().is_none());
    assert!(ws.trigger_clip_live(1, 8).is_err());
    ws.trigger_clip_live(1, 9).unwrap();
    assert_eq!(ws.routed_audio_input().unwrap().2.device, "Mic");
}

#[test]
fn a_bad_late_lane_rejects_the_whole_scene_not_just_that_pad() {
    let mut ws = StudioWorkspace::new();
    ws.trigger_arena_column(0).unwrap();
    ws.assign_slot_shader(0, 14, 2, "Valid").unwrap();
    let previous = ws.clip_matrix.active_slot_per_layer.clone();
    // Not a deliberate parked clip: this record has no source of any kind.
    ws.clip_matrix.slot_mut(4, 14).unwrap().has_media = true;
    assert!(!ws.is_launchable_column(14));
    assert!(ws.trigger_arena_column(14).is_err());
    assert_eq!(ws.current_scene_column(), Some(0));
    assert_eq!(ws.clip_matrix.active_slot_per_layer, previous);
}

fn visible_pair() -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    ws.eject_all_arena_layers();
    ws.assign_slot_shader(0, 18, 1, "Base").unwrap();
    ws.assign_slot_shader(3, 19, 2, "Next").unwrap();
    ws.arena.layer_strips[0].bus = crate::workspace::CrossfaderBus::None;
    ws.arena.layer_strips[3].bus = crate::workspace::CrossfaderBus::None;
    ws.trigger_arena_column(18).unwrap();
    ws.enter_on_air().unwrap();
    ws
}

fn dual_use_overlay() -> StudioWorkspace {
    let mut ws = visible_pair();
    ws.exit_on_air();
    ws.set_track_role(0, TrackRole::Overlay).unwrap();
    ws.assign_slot_lyrics(0, 10, song(), "Verse").unwrap();
    ws.enter_on_air().unwrap();
    ws
}

#[test]
fn lyric_hit_cannot_replace_the_last_picture_or_steal_a_pending_take() {
    let mut ws = dual_use_overlay();
    assert!(ws.can_trigger_clip(0, 10));
    assert!(!ws.can_trigger_remote_clip(0, 10));
    ws.select_clip_for_preview(3, 19).unwrap();
    ws.arena.layer_strips[3].auto_transition_sec = 1.;
    ws.start_take_transition();
    assert!(ws.arena.take_active);
    assert!(ws.trigger_clip_live(0, 10).is_err());
    assert_eq!(ws.running_slot(0).unwrap().column, 18);
    assert_eq!(ws.arena.take_target, Some((3, 19)));
    assert_eq!(ws.arena.selected_clip, Some((3, 19)));
    assert_eq!(ws.clip_matrix.slot(0, 10).unwrap().lyrics.as_ref().unwrap().visible_line, None);

    ws.advance_playback(1.1);
    assert_eq!(ws.running_slot(3).unwrap().column, 19);
    ws.arena.layer_strips[0].solo = true;
    assert!(ws.trigger_clip_live(0, 10).is_err());
    ws.arena.layer_strips[0].solo = false;
    ws.arena.layer_strips[3].bypassed = true;
    assert!(ws.trigger_clip_live(0, 10).is_err());
    ws.arena.layer_strips[3].bypassed = false;
    ws.trigger_clip_live(0, 10).unwrap();
    assert_eq!(line(&ws, 0), Some("One"));
    ws.eject_arena_layer(3);
    ws.trigger_clip_live(0, 10).unwrap();
    assert_eq!(line(&ws, 0), Some("Two"));
    ws.trigger_clip_live(0, 10).unwrap();
    assert!(ws.running_slot(0).is_none());
}

#[test]
fn lyric_hit_respects_live_signal_readiness_and_explicit_dark_scenes() {
    let mut ws = dual_use_overlay();
    let ready = PictureSignals::observe(&ws, Some(3), [true, false, true, false]);
    let lost = PictureSignals::observe(&ws, Some(3), [true, false, false, false]);
    assert!(!ws.would_blank_clip(0, 10, ready));
    assert!(ws.would_blank_clip(0, 10, lost));
    assert!(ws.would_blank_clip(0, 10, PictureSignals::default()));
    for case in 0..4 {
        let mut trial = ws.clone();
        match case {
            0 => trial.arena.blackout = true,
            1 => trial.arena.master_opacity = 0.,
            2 => trial.arena.show_test_card = true,
            _ => trial.exit_on_air(),
        }
        trial.trigger_clip_live(0, 10).unwrap();
        assert_eq!(line(&trial, 0), Some("One"));
    }
    ws.exit_on_air();
    ws.assign_slot_media(3, 17, "fixture.mov".into(), "Pending".into(), "AVC".into(), (1, 1)).unwrap();
    ws.trigger_clip_live(3, 17).unwrap();
    let pending = PictureSignals::observe(&ws, None, [true, false, false, false]);
    assert!(ws.would_blank_clip(0, 10, pending));
    let uploaded = PictureSignals::observe(&ws, None, [true, false, true, false]);
    assert!(!ws.would_blank_clip(0, 10, uploaded));
}

#[test]
fn opacity_live_capture_owns_its_lane_and_take_rechecks_on_loss() {
    let mut ws = visible_pair();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_opacity = 0.;
    ws.arena.layer_strips[0].auto_transition_sec = 1.;
    let live = PictureSignals::observe(&ws, Some(3), [true, false, true, false]);
    assert!(!ws.take_would_blank(false, live));
    ws.start_take_with(live);
    assert!(ws.arena.take_active);
    ws.advance_with_signals(0.5, live);
    assert!(ws.arena.take_active);
    ws.advance_with_signals(1., PictureSignals::default());
    assert!(!ws.arena.take_active);
    assert_eq!(ws.running_slot(0).unwrap().column, 18);
    ws.trigger_clip_live(3, 19).unwrap();
    ws.select_clip_for_preview(0, 1).unwrap();
    // Even a generator cannot appear behind a failed live upload.
    let failed = PictureSignals::observe(&ws, Some(3), [true, false, false, false]);
    assert!(ws.take_would_blank(false, failed));
    assert!(!ws.is_launchable_with(19, failed));
    assert!(ws.is_launchable_with(19, live));
    ws.arena.layer_strips[3].bypassed = true;
    assert!(ws.take_would_blank(false, live));
}

#[test]
fn capture_fallback_guards_a_column_only_when_the_input_would_hide_the_last_stop() {
    let mut ws = visible_pair();
    let input = PictureSignals::observe(&ws, Some(0), [true; 4]);
    // GO 19 ejects the pad under the input, but L3 can replace it.
    assert!(ws.is_launchable_with(19, input));
    ws.arena.layer_strips[3].bypassed = true;
    assert!(ws.would_blank_column_with(19, input));
    assert!(!ws.is_launchable_with(19, input));
    assert_eq!(ws.running_slot(0).unwrap().column, 18);
    assert!(ws.running_slot(3).is_none());

    // An explicit cover or master cut must still let the operator prepare a scene.
    for case in 0..3 {
        let mut covered = ws.clone();
        match case {
            0 => covered.arena.blackout = true,
            1 => covered.arena.show_test_card = true,
            _ => covered.arena.master_opacity = 0.,
        }
        assert!(covered.is_launchable_with(19, input));
    }
    ws.exit_on_air();
    let check = ws.column_check(19, input);
    assert!(check.can_launch(false));
    assert!(!check.can_launch(true));
    assert!(ws.is_launchable_with(19, input));
}

#[test]
fn capture_fallback_does_not_count_a_pending_file_or_invent_a_pad_under_an_input() {
    let mut ws = visible_pair();
    ws.exit_on_air();
    ws.assign_slot_media(3, 17, "pending.mov".into(), "Backup".into(), "MOV".into(), (1, 1)).unwrap();
    ws.trigger_clip_live(3, 17).unwrap();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_opacity = 0.;
    let pending = PictureSignals::observe(&ws, Some(0), [true, false, false, false]);
    let ready = PictureSignals::observe(&ws, Some(0), [true, false, true, false]);
    assert!(ws.would_blank_clip(0, 1, pending));
    assert!(ws.take_would_blank(true, pending));
    assert!(!ws.take_would_blank(false, pending));
    assert!(!ws.would_blank_clip(0, 1, ready));
    // A deliberate stop removes the backing pad. This guard is not a ban on
    // working with a capture-only layer.
    ws.eject_arena_layer(0);
    assert!(!ws.would_blank_clip(0, 1, pending));
}

#[test]
fn opacity_unready_file_is_not_a_spare_but_new_launches_can_still_start() {
    let mut ws = visible_pair();
    ws.exit_on_air();
    ws.assign_slot_media(3, 17, "fixture.mov".into(), "Pending".into(), "AVC".into(), (1, 1)).unwrap();
    ws.trigger_clip_live(3, 17).unwrap();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_opacity = 0.;
    ws.enter_on_air().unwrap();
    let observed = PictureSignals::observe(&ws, None, [true, false, false, false]);
    assert!(ws.would_blank_clip(0, 1, observed));
    assert!(ws.is_launchable_with(17, observed));
    let ready = PictureSignals::observe(&ws, None, [true, false, true, false]);
    assert!(!ws.would_blank_clip(0, 1, ready));
    ws.trigger_clip_live(3, 17).unwrap();
    assert!(!ws.would_blank_clip(0, 1, observed)); // no stale match across generation
}

#[test]
fn opacity_zero_direct_hit_holds_preview_and_running_slot_only_when_needed() {
    let mut ws = visible_pair();
    ws.select_clip_for_preview(0, 1).unwrap();
    ws.arena.clip_opacity = 0.;
    ws.select_clip_for_preview(3, 19).unwrap(); // save the destination's opacity
    ws.start_take_transition();
    assert!(ws.arena.take_active && ws.would_blank_clip(0, 1, PictureSignals::default()));
    assert!(ws.trigger_clip_live(0, 1).is_err());
    assert_eq!(ws.running_slot(0).unwrap().column, 18);
    assert_eq!(ws.arena.selected_clip, Some((3, 19)));
    assert_eq!(ws.arena.take_target, Some((3, 19)));
    for case in 0..6 {
        let mut copy = ws.clone();
        match case {
            0 => copy.arena.blackout = true,
            1 => copy.arena.master_opacity = 0.,
            2 => copy.arena.show_test_card = true,
            3 => copy.eject_all_arena_layers(),
            4 => { copy.trigger_clip_live(3, 19).unwrap(); }
            _ => copy.exit_on_air(),
        }
        copy.trigger_clip_live(0, 1).unwrap();
        assert_eq!(copy.running_slot(0).unwrap().column, 1);
    }
    ws.trigger_clip_live(3, 19).unwrap();
    ws.arena.layer_strips[3].bypassed = true;
    assert!(ws.trigger_clip_live(0, 1).is_err());
    ws.trigger_clip_live(0, 0).unwrap();
}

#[test]
fn opacity_zero_take_checks_the_editor_at_arm_and_again_during_the_fade() {
    for seconds in [0., 1.] {
        let mut ws = visible_pair();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = seconds;
        ws.arena.clip_opacity = 0.;
        assert!(ws.can_trigger_remote_clip(0, 1)); // still editable in Preview
        assert!(ws.take_would_blank(false, PictureSignals::default()));
        ws.start_take_transition();
        assert!(!ws.arena.take_active);
        assert_eq!(ws.running_slot(0).unwrap().column, 18);
        ws.arena.clip_opacity = 0.1;
        ws.start_take_transition();
        if seconds == 0. {
            assert_eq!(ws.running_slot(0).unwrap().column, 1);
        } else {
            assert!(ws.arena.take_active);
            ws.advance_playback(0.2);
            ws.arena.clip_opacity = 0.;
            ws.advance_playback(1.);
            assert!(!ws.arena.take_active);
            assert_eq!(ws.running_slot(0).unwrap().column, 18);
            ws.exit_on_air();
            assert!(ws.take_would_blank(true, PictureSignals::default()));
            assert!(!ws.take_would_blank(false, PictureSignals::default()));
        }
    }
}

#[test]
fn visible_column_rejects_fully_hidden_destination_without_touching_take() {
    use crate::workspace::CrossfaderBus;
    for case in 0..6 {
        let mut ws = visible_pair();
        ws.select_clip_for_preview(3, 19).unwrap();
        ws.start_take_transition();
        assert!(ws.arena.take_active);
        match case {
            0 => ws.arena.layer_strips[3].bypassed = true,
            1 => ws.arena.layer_strips[0].solo = true,
            2 => ws.clip_matrix.set_layer_opacity(3, 0.).unwrap(),
            3 => ws.arena.clip_opacity = 0., // active editor value, not the saved transport
            4 => {
                ws.arena.crossfader = 1.;
                ws.arena.layer_strips[3].bus = CrossfaderBus::A;
            }
            _ => {
                ws.arena.crossfader = 0.;
                ws.arena.layer_strips[3].bus = CrossfaderBus::B;
            }
        }
        let current = ws.clip_matrix.active_slot_per_layer.clone();
        let target = ws.arena.take_target;
        assert!(ws.would_blank_column(19), "case {case}");
        assert!(!ws.is_launchable_column(19));
        assert!(ws.trigger_arena_column(19).is_err());
        assert_eq!(ws.clip_matrix.active_slot_per_layer, current);
        assert_eq!(ws.current_scene_column(), Some(18));
        assert!(ws.arena.take_active);
        assert_eq!(ws.arena.take_target, target);
        assert_eq!(ws.arena.selected_clip, Some((3, 19)));
    }
}

#[test]
fn visible_column_allows_another_picture_or_explicit_dark_but_not_empty_go() {
    let mut ws = visible_pair();
    assert!(ws.would_remove_last_picture(0));
    assert!(!ws.would_remove_last_picture(2));
    assert!(!ws.would_remove_last_picture(3));
    ws.trigger_clip_live(3, 19).unwrap();
    assert!(!ws.would_remove_last_picture(0));
    ws.arena.layer_strips[3].bypassed = true;
    assert!(ws.would_remove_last_picture(0));
    assert!(ws.would_blank_column(19));
    for case in 0..4 {
        let mut copy = ws.clone();
        match case {
            0 => copy.arena.blackout = true,
            1 => copy.arena.show_test_card = true,
            2 => copy.arena.master_opacity = 0.,
            _ => copy.eject_all_arena_layers(),
        }
        assert!(!copy.would_blank_column(19));
        assert!(!copy.is_launchable_column(17));
        copy.trigger_arena_column(19).unwrap();
    }
    ws.exit_on_air();
    assert!(ws.would_blank_column(19)); // available for a live but unlocked desk
    assert!(ws.is_launchable_column(19)); // otherwise freely prepare media offline
    ws.assign_slot_shader(1, 19, 3, "Visible").unwrap();
    ws.enter_on_air().unwrap();
    assert!(!ws.would_blank_column(19));
    ws.trigger_arena_column(19).unwrap();
    assert!(ws.would_remove_last_picture(1));
}

#[test]
fn visible_column_does_not_count_lyrics_audio_or_fx_as_a_replacement() {
    let mut ws = visible_pair();
    ws.exit_on_air();
    ws.set_track_role(1, TrackRole::Overlay).unwrap();
    ws.assign_slot_lyrics(1, 15, song(), "Line").unwrap();
    ws.trigger_clip_live(1, 15).unwrap();
    ws.trigger_clip_live(4, 0).unwrap();
    assert!(ws.would_remove_last_picture(0));
    ws.eject_arena_layer(1);
    ws.set_track_role(1, TrackRole::Audio).unwrap();
    ws.assign_slot_audio(1, 16, input("Fixture")).unwrap();
    ws.trigger_clip_live(1, 16).unwrap();
    ws.arena.layer_strips[3].bypassed = true;
    ws.enter_on_air().unwrap();
    assert!(ws.would_remove_last_picture(0));
    assert!(ws.trigger_arena_column(19).is_err());
    assert!(ws.active_audio_input().is_some());
}
