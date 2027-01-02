//! v7 compatibility, privacy and manual-source round trips.
use super::*;
use crate::{
    lyrics::{parse_lrc, LyricBinding},
    preferences::{AudioInputBackend, AudioInputSource},
};
use serde_json::{json, Value};
use tempfile::tempdir;

fn workspace() -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    ws.set_track_role(1, TrackRole::Lyrics).unwrap();
    ws.set_track_role(3, TrackRole::Audio).unwrap();
    let mut visual =
        LyricVisual::new(parse_lrc("[ti:T]\n[ar:A]\n[al:B]\n[00:00.01][00:01.2]行1").unwrap());
    visual.style.font_size_px = 77.5;
    visual.style.color = [0.2, 0.5, 0.6, 0.9];
    visual.style.position = [0.6, 0.7];
    visual.style.uppercase = true;
    visual.set_binding(Some(LyricBinding {
        track_id: 0,
        clip_id: None,
        clear_on_other_clip_on_track: true,
    }));
    ws.assign_slot_lyrics(1, 12, visual, "LRC").unwrap();
    ws.assign_slot_audio(
        3,
        13,
        AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            device: "Local mixer private".into(),
            host: String::new(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            continuous: true,
            channel_pair: 0,
            auto_gain: false,
            buffer_frames: 0,
        },
    )
    .unwrap();
    ws
}

#[test]
fn v7_saves_authored_lyrics_and_unbound_audio_but_never_live_state_or_devices() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("manual.voidshow");
    let mut ws = workspace();
    let initial = edit_key(&ws).unwrap();
    let authored = ws.clip_matrix.slot(1, 12).unwrap().lyrics.clone().unwrap();
    ws.trigger_clip_live(1, 12).unwrap();
    ws.trigger_clip_live(1, 12).unwrap();
    let visual = ws
        .clip_matrix
        .slot_mut(1, 12)
        .unwrap()
        .lyrics
        .as_mut()
        .unwrap();
    assert_eq!(visual.visible_line, Some(1));
    visual.follow_playback = true;
    ws.trigger_clip_live(3, 13).unwrap(); // logical only; no capture host in this test
    assert!(ws.active_audio_input().is_some());
    ws.arena.audio_reaction = Some(crate::workspace::AudioReaction {
        layer: 0,
        mode: crate::workspace::AudioReactionMode::Both,
        amount: 0.5,
    });
    // Simulate a stale in-memory label, not just a correctly assigned pad.
    ws.clip_matrix.slot_mut(3, 13).unwrap().label = "Local mixer private".into();
    assert_eq!(edit_key(&ws).unwrap(), initial);
    let loaded = save(&ws, &path, None).unwrap();
    assert_eq!(loaded.version(), 7);
    let data = std::str::from_utf8(&loaded.bytes).unwrap();
    for key in [
        "Local mixer private",
        "sample_rate_hz",
        "audio_reaction",
        "follow_playback",
        "selected_line",
        "visible_line",
    ] {
        assert!(!data.contains(key), "leaked {key}");
    }
    let mut inventory = Vec::new();
    inspect::run(
        &["--inspect-show".into(), path.to_string_lossy().into_owned()],
        &mut inventory,
    )
    .unwrap();
    let public = std::str::from_utf8(&inventory).unwrap();
    assert!(!public.contains("Local mixer private") && !public.contains("行1"));
    assert!(loaded
        .show
        .clip_controls
        .as_ref()
        .unwrap()
        .iter()
        .all(|record| !matches!((record.row, record.col), (1, 12) | (2, 13))));
    loaded.apply(&mut ws, true).unwrap();
    assert_eq!(edit_key(&ws).unwrap(), initial);
    let slot = ws.clip_matrix.slot(1, 12).unwrap();
    assert!(slot.has_media && !slot.active && !slot.transport.playing);
    assert_eq!(slot.lyrics.as_ref(), Some(&authored));
    let input = ws.clip_matrix.slot(3, 13).unwrap();
    assert!(input.has_media && !input.active && !input.transport.playing);
    assert_eq!(input.label, AUDIO_LABEL);
    assert!(input.audio_input.as_ref().unwrap().source.is_none());
    assert!(!ws.can_trigger_clip(3, 13));
    assert!(ws.active_audio_input().is_none() && ws.arena.audio_reaction.is_none());
    ws.clip_matrix
        .slot_mut(1, 12)
        .unwrap()
        .lyrics
        .as_mut()
        .unwrap()
        .style
        .uppercase = false;
    assert_ne!(edit_key(&ws).unwrap(), initial);
}

#[test]
fn v7_manual_fields_are_exclusive_strict_and_not_allowed_in_older_shows() {
    let dir = tempdir().unwrap();
    let ws = workspace();
    let mut show = Show::capture(&ws, dir.path()).unwrap();
    show.clips
        .retain(|p| p.lyrics.is_some() || p.audio_input.is_some());
    show.clip_controls.as_mut().unwrap().clear();
    let valid = serde_json::to_value(show).unwrap();
    assert!(Show::parse(&serde_json::to_vec(&valid).unwrap()).is_ok());
    let rejects =
        |value: &Value| assert!(Show::parse(&serde_json::to_vec(value).unwrap()).is_err());
    let lyric = &valid["clips"][0];
    let input = &valid["clips"][1];
    let mut old = valid.clone();
    old["version"] = json!(6);
    for clip in [lyric, input] {
        old["clips"] = json!([clip]);
        rejects(&old);
    }
    for field in ["lyrics", "audio_input"] {
        old["clips"] = json!([{"row":0,"col":0,"label":"OK","pinned":false,"shader":1}]);
        old["clips"][0][field] = Value::Null;
        rejects(&old);
    }
    for (index, key, value) in [
        (0, "audio_input", json!(true)),
        (0, "file", json!("media.mov")),
        (0, "shader", json!(1)),
        (0, "effect", json!(1)),
        (1, "lyrics", lyric["lyrics"].clone()),
        (1, "file", json!("media.mov")),
        (1, "audio_input", json!(false)),
        (1, "audio_input", json!({"device":"private"})),
        (1, "label", json!("private")),
    ] {
        let mut bad = valid.clone();
        bad["clips"][index][key] = value;
        rejects(&bad);
    }
    for (key, value) in [
        ("selected_line", json!(0)),
        ("visible_line", Value::Null),
        ("follow_playback", json!(false)),
        ("path", json!("private.lrc")),
    ] {
        let mut bad = valid.clone();
        bad["clips"][0]["lyrics"][key] = value;
        rejects(&bad);
    }
    for (pointer, value) in [
        ("/style/font_size_px", json!(513)),
        ("/style/color/2", json!(-0.1)),
        ("/document/lines", json!([])),
        ("/document/lines/1/at_ms", json!(0)),
        (
            "/document/lines/0/text",
            json!("x".repeat(crate::lyrics::MAX_LYRIC_CHARS + 1)),
        ),
        ("/binding/track_id", json!(2)),
        ("/binding/clip_id", json!(64)),
    ] {
        let mut bad = valid.clone();
        *bad["clips"][0]["lyrics"].pointer_mut(pointer).unwrap() = value;
        rejects(&bad);
    }
    let mut controls = ClipTransport::default();
    controls.speed = 2.0;
    for (row, col) in [(1, 12), (2, 13)] {
        let mut bad = valid.clone();
        bad["clip_controls"] = json!([ClipControls::capture(row, col, controls).unwrap()]);
        rejects(&bad);
    }
}

#[test]
fn inspect_distinguishes_manual_and_parked_pads_without_private_details() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("inventory.voidshow");
    let mut ws = workspace();
    ws.assign_slot_shader(0, 15, 2, "visual").unwrap();
    ws.set_track_role(0, TrackRole::Effect).unwrap();
    let saved = save(&ws, &path, None).unwrap();
    let mut args = vec!["--inspect-show".into(), path.to_string_lossy().into_owned()];
    let mut out = vec![];
    inspect::run(&args, &mut out).unwrap();
    let report: Value = serde_json::from_slice(&out).unwrap();
    let clips = report["clips"].as_array().unwrap();
    for (layer, column, kind, online) in [
        (1, 16, "parked", false),
        (2, 13, "lyrics", true),
        (3, 14, "audio_input", false),
    ] {
        assert!(clips.iter().any(|clip| clip["layer"] == layer
            && clip["column"] == column
            && clip["kind"] == kind
            && clip["online"] == online));
    }
    let summary = std::str::from_utf8(&out).unwrap();
    assert!(!summary.contains("Local mixer private") && !summary.contains("行1"));
    args.push("--collect-plan".into());
    out.clear();
    inspect::run(&args, &mut out).unwrap();
    let plan: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(plan["files"], json!([]));
    let project = plan["project"].as_str().unwrap();
    assert!(!project.contains("Local mixer private"));
    assert_eq!(Show::parse(project.as_bytes()).unwrap(), saved.show);
}

#[test]
fn many_lyrics_fall_back_to_compact_encoding_without_exceeding_the_project_limit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("large.voidshow");
    let mut ws = workspace();
    let doc = parse_lrc(&"[00:00]sample-test\n".repeat(crate::lyrics::MAX_LYRIC_LINES)).unwrap();
    for col in 10..14 {
        ws.assign_slot_lyrics(1, col, LyricVisual::new(doc.clone()), "LRC")
            .unwrap();
    }
    assert!(lyric_fits(&ws, &LyricVisual::new(doc.clone())));
    check_project_budget(&ws).unwrap();
    let show = Show::capture(&ws, dir.path()).unwrap();
    assert!(serde_json::to_vec_pretty(&show).unwrap().len() as u64 > MAX_BYTES);
    let saved = save(&ws, &path, None).unwrap();
    assert_eq!(saved.show, show);
    assert!(saved.bytes.len() as u64 <= MAX_BYTES);
    for col in 14..20 {
        ws.assign_slot_lyrics(1, col, LyricVisual::new(doc.clone()), "LRC")
            .unwrap();
    }
    assert!(!lyric_fits(&ws, &LyricVisual::new(doc)));
    assert_eq!(check_project_budget(&ws).unwrap_err(), SHOW_TOO_LARGE);
    let too_large = Show::capture(&ws, dir.path()).unwrap();
    assert!(serde_json::to_vec(&too_large).unwrap().len() as u64 > MAX_BYTES);
    assert!(save(&ws, &path, Some(&saved))
        .unwrap_err()
        .contains("1 MiB"));
    assert_eq!(fs::read(path).unwrap(), saved.bytes);
}

#[test]
fn target_key_notices_parked_changes_but_not_artist_edits_or_playback() {
    let mut ws = workspace();
    let saved = edit_key(&ws).unwrap();
    ws.trigger_clip_live(1, 12).unwrap();
    assert!(saved.same_targets(&edit_key(&ws).unwrap()));
    ws.eject_arena_layer(1);
    let lyrics = ws
        .clip_matrix
        .slot_mut(1, 12)
        .unwrap()
        .lyrics
        .as_mut()
        .unwrap();
    lyrics.document.artist = Some("Artist".into());
    assert!(saved.same_targets(&edit_key(&ws).unwrap()));
    assert_ne!(saved, edit_key(&ws).unwrap());
    ws.set_track_role(0, TrackRole::Effect).unwrap();
    assert!(!saved.same_targets(&edit_key(&ws).unwrap()));
    ws.set_track_role(0, TrackRole::Overlay).unwrap();
    assert!(saved.same_targets(&edit_key(&ws).unwrap()));
}

#[test]
fn inspect_v6_and_v7_parked_status_takes_priority_over_offline_media_and_manual_pads() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("typed.voidshow");
    let mut ws = workspace();
    ws.set_track_role(1, TrackRole::Material).unwrap();
    ws.set_track_role(3, TrackRole::Overlay).unwrap();
    let mut show = Show::capture(&ws, dir.path()).unwrap();
    let slot = show.clips.iter_mut().find(|pad| pad.row == 3).unwrap();
    slot.file = Some("absent.mov".into());
    slot.effect = None;
    slot.shader = None;
    for version in [7, 6] {
        show.version = version;
        if version == 6 {
            show.clips
                .retain(|pad| pad.lyrics.is_none() && pad.audio_input.is_none());
        }
        fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
        let mut out = vec![];
        inspect::run(
            &["--inspect-show".into(), path.to_string_lossy().into_owned()],
            &mut out,
        )
        .unwrap();
        let report: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(report["version"], 1);
        assert_eq!(report["show_version"], version);
        let clips = report["clips"].as_array().unwrap();
        let parked = |layer, column| {
            clips.iter().any(|clip| {
                clip["layer"] == layer
                    && clip["column"] == column
                    && clip["kind"] == "parked"
                    && clip["online"] == false
            })
        };
        assert!(parked(4, 1));
        if version == 7 {
            assert!(parked(2, 13));
            assert!(parked(3, 14));
        }
    }
}

#[test]
fn import_budget_counts_escaped_rows_not_just_expanded_lyric_text() {
    let mut ws = workspace();
    let pattern = "\\".repeat(510);
    let doc = parse_lrc(&format!("[00:00]{pattern}\n").repeat(512)).unwrap();
    let pad = LyricVisual::new(doc);
    assert!(lyric_fits(&ws, &pad));
    ws.assign_slot_lyrics(1, 15, pad.clone(), "A").unwrap();
    // Two copies of raw text are below 512 KiB; in JSON each backslash
    // takes two bytes, plus each row's timing record.
    assert!(!lyric_fits(&ws, &pad));
    ws.clear_slot(1, 15).unwrap();
    assert!(lyric_fits(&ws, &pad));
}
