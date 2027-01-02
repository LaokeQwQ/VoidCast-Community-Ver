use super::{AutoShow, DrumPhrase};
use crate::{
    autoshow::{Edit, SongAnalysis, Style},
    show_file::{edit_key, inspect, save, write_version, LoadedShow, Show},
    workspace::StudioWorkspace,
};
use serde_json::{json, Value};
use tempfile::tempdir;

fn authored() -> StudioWorkspace {
    let mut ws = StudioWorkspace::new();
    let song = SongAnalysis::preset(128., 64_000);
    let mut timeline = AutoShow::generate(&ws, song, Style::Techno).unwrap();
    timeline.edit(&ws, Edit::Lock(0, true)).unwrap();
    assert!(timeline.can_undo());
    ws.auto_show = Some(timeline);
    ws.drum_phrases = Some([
        DrumPhrase::single(0, 0, 110),
        None,
        DrumPhrase::single_hold(7, 13, 3, 88),
        None,
    ]);
    ws
}

#[test]
fn save_edit_reopen_and_restore_legacy_without_carrying_playback() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("arranged.voidshow");
    let legacy_path = dir.path().join("legacy.voidshow");
    let mut ws = StudioWorkspace::new();
    let legacy = save(&ws, &legacy_path, None).unwrap();
    let initial = edit_key(&ws).unwrap();
    let arranged = authored();
    super::check_project_budget(&arranged).unwrap();
    let key = edit_key(&arranged).unwrap();
    assert_ne!(initial, key);
    assert!(initial.same_targets(&key));
    let saved = save(&arranged, &path, None).unwrap();
    assert_eq!(saved.version(), 8);
    assert_eq!(saved.deck_count(), 2);
    assert!(legacy.adds_arrangement(&arranged));
    assert!(!saved.adds_arrangement(&arranged));
    assert!(arranged.auto_show.as_ref().unwrap().can_undo());
    let raw: Value = serde_json::from_slice(&saved.bytes).unwrap();
    assert_eq!(raw["auto_show"]["sections"][0]["locked"], true);
    for field in ["history", "revision", "playhead"] {
        assert!(raw["auto_show"].get(field).is_none());
    }
    assert_eq!(raw["drum_phrases"][0]["hits"][0][0][0], 110);
    assert!(raw["drum_phrases"][1].is_null());
    assert!(raw["drum_phrases"][0].get("timing").is_none());

    ws.trigger_arena_column(0).unwrap();
    let previous = ws.arena.project_generation;
    LoadedShow::open(&path, None)
        .unwrap()
        .apply(&mut ws, true)
        .unwrap();
    assert_ne!(previous, ws.arena.project_generation);
    assert_eq!(ws.current_scene_column(), None);
    assert_eq!(edit_key(&ws).unwrap(), key);
    assert_eq!(ws.drum_phrases, arranged.drum_phrases);
    assert_eq!(ws.auto_show, arranged.auto_show);
    let mut loaded = ws.auto_show.take().unwrap();
    assert!(!loaded.can_undo() && !loaded.can_redo());
    loaded.edit(&ws, Edit::Lock(0, false)).unwrap();
    assert!(!loaded.sections[0].locked);
    assert!(loaded.undo());
    assert!(loaded.sections[0].locked);
    ws.auto_show = Some(loaded);
    assert_eq!(edit_key(&ws).unwrap(), key);
    let phrase = ws.drum_phrases.as_mut().unwrap()[0].take().unwrap();
    ws.drum_phrases.as_mut().unwrap()[0] = phrase.with_step(2, 4, 95);
    assert_ne!(edit_key(&ws).unwrap(), key);
    let edited = save(&ws, &path, Some(&saved)).unwrap();
    let mut copy = StudioWorkspace::new();
    edited.apply(&mut copy, true).unwrap();
    assert_eq!(copy.drum_phrases, ws.drum_phrases);
    assert!(!copy.auto_show.as_ref().unwrap().can_redo());

    // Denying replacement is atomic. A confirmed v7 load clears both.
    assert!(legacy.apply(&mut ws, false).is_err());
    assert!(ws.auto_show.is_some() && ws.drum_phrases.is_some());
    legacy.apply(&mut ws, true).unwrap();
    assert!(ws.auto_show.is_none() && ws.drum_phrases.is_none());
    assert_eq!(write_version(&ws), 7);
    assert_eq!(edit_key(&ws).unwrap(), initial);
}

#[test]
fn deleting_the_last_phrase_is_not_the_same_as_never_having_a_bank() {
    let dir = tempdir().unwrap();
    let mut ws = StudioWorkspace::new();
    ws.set_deck_metadata(0, Some("First"), None).unwrap();
    let original = save(&ws, &dir.path().join("before.voidshow"), None).unwrap();
    assert_eq!(original.version(), 8);
    assert!(!original.adds_arrangement(&ws));
    ws.drum_phrases = Some(Default::default());
    assert!(original.adds_arrangement(&ws));
    let saved = save(&ws, &dir.path().join("empty.voidshow"), None).unwrap();
    assert_eq!(saved.version(), 8);
    let mut destination = authored();
    saved.apply(&mut destination, true).unwrap();
    assert_eq!(destination.drum_phrases, Some(Default::default()));
    assert_eq!(destination.auto_show, None);
    assert_eq!(edit_key(&destination).unwrap(), edit_key(&ws).unwrap());
}

#[test]
fn collection_keeps_editable_records_but_public_inventory_does_not_publish_them() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("show.voidshow");
    let saved = save(&authored(), &path, None).unwrap();
    let mut args = vec!["--inspect-show".into(), path.to_str().unwrap().to_owned()];
    let mut out = vec![];
    inspect::run(&args, &mut out).unwrap();
    let report: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(report["deck_count"], 2);
    assert!(report.get("auto_show").is_none() && report.get("drum_phrases").is_none());
    out.clear();
    args.push("--collect-plan".into());
    inspect::run(&args, &mut out).unwrap();
    let handoff: Value = serde_json::from_slice(&out).unwrap();
    let packed = handoff["project"].as_str().unwrap();
    assert_eq!(Show::parse(packed.as_bytes()).unwrap(), saved.show);
}

#[test]
fn invalid_arrangements_fail_before_replacement_and_are_not_downgraded() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("valid.voidshow");
    let mut ws = authored();
    let saved = save(&ws, &path, None).unwrap();
    let valid: Value = serde_json::from_slice(&saved.bytes).unwrap();
    let reject = |value: &Value| {
        assert!(Show::parse(&serde_json::to_vec(value).unwrap()).is_err());
    };
    for (pointer, replacement) in [
        ("/auto_show", Value::Null),
        ("/auto_show/schema", json!(99)),
        ("/auto_show/song/duration_ms", json!(0)),
        ("/auto_show/sections/0/cues/0/at_ms", json!(1)),
        ("/auto_show/sections/0/cues/0/columns/0", json!(20)),
        ("/drum_phrases", Value::Null),
        ("/drum_phrases", json!([null, null, null])),
        ("/drum_phrases", json!([null, null, null, null, null])),
        ("/drum_phrases/0/hits", json!([])),
        ("/drum_phrases/0/hits/0/0/0", json!(128)),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(pointer).unwrap() = replacement;
        reject(&bad);
    }
    let mut old = valid.clone();
    old["version"] = json!(7);
    old.as_object_mut().unwrap().remove("decks");
    for field in ["auto_show", "drum_phrases"] {
        let mut legacy = old.clone();
        legacy.as_object_mut().unwrap().remove(field);
        reject(&legacy);
    }
    let mut unknown = valid.clone();
    unknown["auto_show"]["on_air"] = json!(true);
    reject(&unknown);
    let mut unknown = valid;
    unknown["drum_phrases"][0]["device"] = json!("unbound");
    reject(&unknown);

    ws.auto_show.as_mut().unwrap().sections[0].cues[0].columns[0] = Some(20);
    assert!(save(&ws, &path, Some(&saved)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), saved.bytes);
}

#[test]
fn timeline_extent_and_readiness_are_checked_separately() {
    let dir = tempdir().unwrap();
    let mut ws = authored();
    ws.drum_phrases = None;
    assert_eq!(write_version(&ws), 8);
    let initial = edit_key(&ws).unwrap();
    while ws.deck_count() < 6 {
        ws.add_deck().unwrap();
    }
    assert!(!initial.same_targets(&edit_key(&ws).unwrap()));
    let timeline = ws.auto_show.as_mut().unwrap();
    timeline.sections[0].cues[0].columns[0] = Some(59);
    timeline.sections[0].cues[0].opacity[0] = 1.;
    // The missing pad is editable, not launchable.
    let saved = save(&ws, &dir.path().join("unlinked.voidshow"), None).unwrap();
    let mut restored = StudioWorkspace::new();
    saved.apply(&mut restored, true).unwrap();
    let show = restored.auto_show.as_ref().unwrap();
    assert_eq!(show.sections[0].cues[0].columns[0], Some(59));
    assert!(show.validate_workspace(&restored).is_err());
    restored.assign_slot_shader(0, 59, 2, "Last").unwrap();
    restored
        .auto_show
        .as_ref()
        .unwrap()
        .validate_workspace(&restored)
        .unwrap();
    restored.auto_show.as_mut().unwrap().sections[0].cues[0].columns[0] = Some(60);
    assert!(edit_key(&restored).is_err());
}
