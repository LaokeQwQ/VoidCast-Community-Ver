use super::*;
use crate::smart_assist::{AssetKind, AssetProfile, Feedback, MoodTag, Rgb, TrackRole};

fn show(ws: &StudioWorkspace) -> AutoShow {
    AutoShow::generate(ws, SongAnalysis::preset(120., 120_000), Style::Techno).unwrap()
}

#[test]
fn preset_and_variable_beats_are_absolute_and_never_trigger_the_workspace() {
    let ws = StudioWorkspace::new();
    let active = ws.clip_matrix.active_slot_per_layer.clone();
    let mut s = show(&ws);
    assert_eq!(s.sections.len(), 5);
    assert!(s.cues().any(|cue| cue.transition == Transition::Cut));
    assert!(s.cues().any(|cue| cue.transition == Transition::Fade));
    assert!(s
        .cues()
        .any(|cue| cue.fx != AutoFx::Off && cue.intensity > 0.));
    for (i, section) in s.sections.iter().enumerate() {
        assert_eq!(s.section_at(section.segment.start_ms), Some(i));
        assert_eq!(s.section_at(section.segment.end_ms - 1), Some(i));
        assert_eq!(s.cue_at(section.segment.start_ms), section.cues.first());
        for cue in &section.cues {
            assert_eq!(cue.columns[3], None); // default FX track
            assert_ne!(cue.columns[0], Some(5)); // test bars
        }
    }
    assert!(s.cue_at(s.song.duration_ms).is_none());
    let song = SongAnalysis {
        duration_ms: 2400,
        bpm: 120.,
        beats_ms: vec![0, 450, 956, 1509, 2135],
        bar_origin: None,
        energy: vec![0.2, 0.9],
        segments: vec![Segment {
            start_ms: 0,
            end_ms: 2400,
            kind: SectionKind::Drop,
            energy: 0.8,
        }],
    };
    s.replace(AutoShow::generate(&ws, song, Style::Edm).unwrap())
        .unwrap();
    assert_eq!(
        s.cues().map(|c| c.at_ms).collect::<Vec<_>>(),
        [0, 956, 2135]
    );
    s.edit(&ws, Edit::Rate(0, 1)).unwrap();
    assert_eq!(
        s.cues().map(|c| c.at_ms).collect::<Vec<_>>(),
        s.song.beats_ms
    );
    assert_eq!(s.cue_at(1508).unwrap().at_ms, 956);
    assert_eq!(s.cue_at(1509).unwrap().at_ms, 1509);
    assert!(s.undo());
    assert!(s.undo());
    assert_eq!(s, show(&ws));
    assert_eq!(active, ws.clip_matrix.active_slot_per_layer);
}

#[test]
fn six_decks_and_four_sparse_lanes_survive_round_trip_without_private_state() {
    let mut ws = StudioWorkspace::new();
    while ws.deck_count() < 6 {
        ws.add_deck().unwrap();
    }
    ws.set_track_role(4, TrackRole::Overlay).unwrap();
    for &layer in &STAGE_LAYERS {
        ws.assign_slot_shader(layer, 59, 8, "wall").unwrap();
    }
    let mut s = AutoShow::generate_in(
        &ws,
        SongAnalysis::preset(140., 46_000),
        Style::House,
        59..60,
    )
    .unwrap();
    assert!(s.cues().all(|c| c.columns == [Some(59); 4]));
    assert!(s.validate_columns(59).is_err());
    s.edit(&ws, Edit::Assign(0, 0, 0, 1)).unwrap();
    assert_eq!(s.sections[0].cues[0].columns[0], Some(1));
    s.edit(&ws, Edit::Regenerate(0)).unwrap();
    assert!(s.cues().all(|c| c.columns == [Some(59); 4]));
    s.edit(&ws, Edit::LockLayer(0, 2, true)).unwrap();
    let json = serde_json::to_string(&s).unwrap();
    for omitted in ["revision", "history", "past", "feedback", "wall"] {
        assert!(!json.contains(omitted));
    }
    let loaded: AutoShow = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded, s);
    assert!(loaded.sections[0].layer_locks[2]);
    assert_ne!(loaded.revision(), s.revision());
    assert!(!loaded.can_undo() && !loaded.can_redo());
    loaded.validate_workspace(&ws).unwrap();
    ws.clear_slot(4, 59).unwrap();
    assert!(loaded.validate_workspace(&ws).is_err());
    loaded.validate_columns(60).unwrap(); // still recoverable
}

#[test]
fn locked_sections_and_layer_change_times_survive_full_and_partial_edits() {
    let ws = StudioWorkspace::new();
    let mut s = show(&ws);
    s.edit(&ws, Edit::Lock(1, true)).unwrap();
    s.edit(&ws, Edit::LockLayer(2, 1, true)).unwrap();
    let before = s.snapshot();
    let rev = s.revision();
    for denied in [
        Edit::Regenerate(1),
        Edit::LockLayer(1, 1, true),
        Edit::Rate(1, 2),
        Edit::RegenerateLayer(2, 1),
        Edit::Assign(2, 0, 1, 1),
        Edit::Opacity(2, 0, 1, 0.25),
        Edit::MoveCue(2, 1, s.sections[2].segment.start_ms + 200),
    ] {
        assert_eq!(s.edit(&ws, denied).unwrap_err(), LOCKED);
    }
    assert_eq!(rev, s.revision());
    s.edit(&ws, Edit::RegenerateLayer(2, 0)).unwrap();
    let other = &before.sections[2];
    assert_ne!(s.sections[2].cues[0].columns[0], other.cues[0].columns[0]);
    for (new, old) in s.sections[2].cues.iter().zip(&other.cues) {
        assert_eq!(new.columns[1..], old.columns[1..]);
        assert_eq!(new.opacity[1..], old.opacity[1..]);
        assert_eq!(
            (new.at_ms, new.fx, new.fade_ms),
            (old.at_ms, old.fx, old.fade_ms)
        );
    }
    for edit in [
        Edit::Rate(2, 8),
        Edit::Regenerate(2),
        Edit::Strength(2, 0.2),
        Edit::Kind(2, SectionKind::BuildUp),
        Edit::Style(Style::Ambient),
    ] {
        s.edit(&ws, edit).unwrap();
        assert_eq!(s.sections[1], before.sections[1]);
        for cue in other.cues.iter().chain(&s.sections[2].cues) {
            let old = before.cue_at(cue.at_ms).unwrap();
            let new = s.cue_at(cue.at_ms).unwrap();
            assert_eq!(
                (new.columns[1], new.opacity[1]),
                (old.columns[1], old.opacity[1])
            );
        }
    }
}

#[test]
fn targeted_edits_are_atomic_and_redo_is_invalidated_only_on_success() {
    let ws = StudioWorkspace::new();
    let mut s = show(&ws);
    let baseline = s.snapshot();
    let rev = s.revision();
    s.edit(&ws, Edit::Rate(2, 4)).unwrap();
    assert!(s.sections[2].cues.len() < baseline.sections[2].cues.len());
    assert_eq!(&s.sections[..2], &baseline.sections[..2]);
    assert_eq!(&s.sections[3..], &baseline.sections[3..]);
    assert!(s.undo());
    assert_ne!(rev, s.revision());
    assert_eq!(s, baseline);
    for invalid in [
        Edit::Rate(0, 0),
        Edit::Rate(0, 129),
        Edit::MoveCue(0, 0, 5),
        Edit::MoveCue(2, 1, u32::MAX),
        Edit::Intensity(0, 0, f32::NAN),
        Edit::Opacity(2, 1, 9, 0.2),
        Edit::RegenerateLayer(3, 3),
        Edit::Assign(0, 0, 0, 5),
        Edit::Assign(0, 0, 3, 2),
        Edit::Transition(0, usize::MAX, Transition::Fade),
    ] {
        assert!(s.edit(&ws, invalid).is_err());
        assert_eq!(s, baseline);
        assert!(s.can_redo());
    }
    assert!(s.redo());
    assert!(s.undo());
    let at = s.sections[2].cues[1].at_ms + 85;
    s.edit(&ws, Edit::MoveCue(2, 1, at)).unwrap();
    s.edit(&ws, Edit::Transition(2, 1, Transition::Fade))
        .unwrap();
    s.edit(&ws, Edit::Fx(2, 1, AutoFx::Mirror)).unwrap();
    s.edit(&ws, Edit::Intensity(2, 1, 0.32)).unwrap();
    s.edit(&ws, Edit::Opacity(2, 1, 2, 0.28)).unwrap();
    let c = s.cue_at(at).unwrap();
    assert_eq!(
        (c.at_ms, c.fx, c.intensity, c.opacity[2]),
        (at, AutoFx::Mirror, 0.32, 0.28)
    );
    assert!(c.fade_ms > 0);
    assert!(!s.can_redo());
    for _ in 0..5 {
        assert!(s.undo());
    }
    assert_eq!(s, baseline);
    assert!(!s.can_undo());
}

#[test]
fn local_affinity_and_colour_are_temporary_and_bad_slots_are_excluded() {
    let mut ws = StudioWorkspace::new();
    let mut prefs = Preferences::default();
    prefs.columns = Some(10..13);
    for col in 10..13 {
        let path = format!("local-private/{col}.mov");
        ws.assign_slot_media(0, col, path.clone(), path, "HAP".into(), (1920, 1080))
            .unwrap();
    }
    let mut preferred = AssetProfile {
        id: "private-feedback".into(),
        label: "private-label".into(),
        kind: AssetKind::Video,
        bpm: Some(120.),
        moods: vec![MoodTag::Dark, MoodTag::Driving],
        dominant_color: Some(Rgb {
            r: 0.14,
            g: 0.17,
            b: 0.24,
        }),
        duration_seconds: None,
    };
    prefs.include(0, 11, &preferred, None, 0.);
    preferred.bpm = Some(155.);
    preferred.moods = vec![MoodTag::Calm];
    prefs.include(0, 10, &preferred, None, 0.);
    let generate = |prefs: &Preferences| {
        AutoShow::generate_with(
            &ws,
            SongAnalysis::preset(120., 12_000),
            Style::Techno,
            prefs,
        )
    };
    let s = generate(&prefs).unwrap();
    assert_eq!(s.cue_at(0).unwrap().columns[0], Some(11));
    assert!(!serde_json::to_string(&s).unwrap().contains("private"));
    prefs.include(0, 11, &preferred, Some(Feedback::Less), 0.);
    prefs.include(0, 10, &preferred, Some(Feedback::Favourite), 0.96);
    assert_eq!(
        generate(&prefs).unwrap().cue_at(0).unwrap().columns[0],
        Some(10)
    );
    prefs.exclude(0, 10);
    prefs.exclude(0, 11);
    let mut single = generate(&prefs).unwrap();
    assert!(single
        .cues()
        .all(|c| c.columns == [Some(12), None, None, None]));
    assert_eq!(
        single.edit(&ws, Edit::Opacity(0, 0, 0, 0.)).unwrap_err(),
        BLACK
    );
    prefs.exclude(0, 12);
    assert_eq!(generate(&prefs).unwrap_err(), NO_MEDIA);
}

#[test]
fn invalid_documents_and_time_bounds_are_rejected_before_playback() {
    let ws = StudioWorkspace::new();
    let s = show(&ws);
    let mut malformed = s.snapshot();
    malformed.song.segments[1].start_ms += 1;
    assert!(malformed.validate().is_err());
    malformed = s.snapshot();
    malformed.song.energy[0] = f32::INFINITY;
    assert!(malformed.validate().is_err());
    malformed = s.snapshot();
    malformed.song.beats_ms[1] = malformed.song.beats_ms[0];
    assert!(malformed.validate().is_err());
    malformed = s.snapshot();
    malformed.sections[2].cues[1].at_ms = malformed.sections[2].cues[0].at_ms;
    assert!(malformed.validate().is_err());
    malformed = s.snapshot();
    malformed.sections[1].cues[0].columns[0] = Some(60);
    assert!(malformed.validate().is_err());
    malformed = s.snapshot();
    malformed.sections[0].cues[0].transition = Transition::Cut;
    malformed.sections[0].cues[0].fade_ms = 12;
    assert!(malformed.validate().is_err());
    let mut tiny = SongAnalysis::preset(f32::NAN, 1);
    tiny.beats_ms.clear();
    assert!(AutoShow::generate(&ws, tiny, Style::Edm).is_ok());
}

#[test]
fn long_sets_adapt_density_but_preserve_beats_and_late_sections() {
    let ws = StudioWorkspace::new();
    let mut song = SongAnalysis::preset(300., MAX_DURATION_MS);
    song.energy = vec![0.5257; 65_536];
    let s = AutoShow::generate(&ws, song, Style::Techno).unwrap();
    assert_eq!(s.song.beats_ms.len(), MAX_BEATS);
    assert_eq!(s.song.energy.len(), 4096);
    assert!(s.cue_at(MAX_DURATION_MS - 1).is_some());
    assert!(serde_json::to_vec(&s).unwrap().len() <= PLAN_BYTES);
    assert!(s.sections[2].beats_per_cue > 2);
}

#[test]
fn preset_covers_partial_final_bars_instead_of_dropping_song_tail() {
    for bpm in [20., 64., 119.97, 128., 177., 300.] {
        for duration in [1, 999, 6298, 29_995, 30_000, 78_513, 128_000] {
            let song = SongAnalysis::preset(bpm, duration);
            song.validate().unwrap();
            assert_eq!(song.segments.last().unwrap().end_ms, duration);
        }
    }
}


#[test]
fn manual_bar_origin_round_trips_and_never_retimes_the_analyzed_song() {
    let ws = StudioWorkspace::new();
    let mut original = show(&ws);
    let saved = serde_json::to_string(&original).unwrap();
    assert!(!saved.contains("bar_origin"));
    let old: AutoShow = serde_json::from_str(&saved).unwrap();
    assert!(old.song.bar_origin.is_none());
    let base = old.song;
    for offset in 0..4_u8 {
        let mut calibrated = base.clone();
        calibrated.bar_origin = Some(offset);
        let rebuilt = AutoShow::generate(&ws, calibrated, Style::Techno).unwrap();
        assert_eq!(rebuilt.song.beats_ms, base.beats_ms);
        assert_eq!(rebuilt.song.segments, base.segments);
        assert_eq!(rebuilt.song.energy, base.energy);
        assert_eq!(rebuilt.song.duration_ms, base.duration_ms);
        let loaded: AutoShow = serde_json::from_str(&serde_json::to_string(&rebuilt).unwrap()).unwrap();
        assert_eq!(loaded.song.bar_origin, Some(offset));
        loaded.validate().unwrap();
        let mut seen = false;
        for section in &loaded.sections {
            assert_eq!(section.cues[0].at_ms, section.segment.start_ms);
            for cue in section.cues.iter().skip(1) {
                let i = loaded.song.beats_ms.binary_search(&cue.at_ms).unwrap();
                let cycle = if section.beats_per_cue % 4 == 0 { 4 } else { 2 };
                assert_eq!(i % cycle, usize::from(offset) % cycle);
                seen = true;
            }
        }
        assert!(seen);
    }
    original.song.bar_origin = Some(4);
    assert!(original.validate().is_err());
    original.song.bar_origin = Some(0);
    original.song.beats_ms.truncate(3);
    assert!(original.song.validate().is_err());
}
