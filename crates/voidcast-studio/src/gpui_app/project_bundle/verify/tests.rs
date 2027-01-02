use super::super::export::collect;
use super::{
    check::{candidate, safe_reference, verify},
    copy, preview, Progress, State,
};
use crate::{show_file::LoadedShow, workspace::StudioWorkspace};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

fn package(root: &Path) -> PathBuf {
    let mut ws = StudioWorkspace::new();
    for _ in 0..4 {
        ws.add_deck().unwrap();
    }
    let file = root.join("同名 片段.mov");
    fs::write(&file, b"1234").unwrap();
    for col in [0, 59] {
        ws.assign_slot_media(
            0,
            col,
            file.display().to_string(),
            format!("Clip {col}"),
            "MOV".into(),
            (32, 32),
        )
        .unwrap();
    }
    let slot = ws.clip_matrix.slot_mut(1, 10).unwrap();
    slot.offline_path = Some("lost.png".to_owned());
    slot.label = "offline".to_owned();
    let collected = collect(ws, root, &Progress::default()).unwrap();
    let moved = root.join("演出 副本");
    fs::rename(collected.path.parent().unwrap(), &moved).unwrap();
    moved.join("Show.voidshow")
}

fn load(path: &Path) -> LoadedShow {
    let (show, packed) = preview(path, None, false).unwrap();
    assert!(packed);
    show
}

#[test]
fn pack_with_all_files_can_still_have_a_missing_autoshow_target() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = StudioWorkspace::new();
    let mut score =
        crate::scene_packs::install(&mut ws, crate::autoshow::Style::House, None).unwrap();
    while ws.deck_count() < 6 {
        ws.add_deck().unwrap();
    }
    score.sections[0].cues[0].columns[0] = Some(59);
    score.sections[0].cues[0].opacity[0] = 1.;
    ws.auto_show = Some(score);
    let receipt = collect(ws.clone(), dir.path(), &Progress::default()).unwrap();
    assert_eq!(receipt.offline, 0);
    assert!(receipt
        .cue_gap
        .as_deref()
        .unwrap()
        .ends_with("D6 / L1 / C60"));
    let report = verify(&load(&receipt.path), &Progress::default()).unwrap();
    assert_eq!(report.cue_gap, receipt.cue_gap);
    assert!(report.errors.is_empty());
    ws.assign_slot_shader(0, 59, 2, "Test").unwrap();
    let fixed = collect(ws, dir.path(), &Progress::default()).unwrap();
    assert_eq!(fixed.cue_gap, None);
    assert_eq!(
        verify(&load(&fixed.path), &Progress::default())
            .unwrap()
            .cue_gap,
        None
    );
}

#[test]
fn real_pack_moves_and_original_inventory_without_absolute_columns_still_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let manifest = path.with_file_name("Media.json");
    let mut json: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let last = &json["references"][1];
    assert_eq!(last["deck"], 6);
    assert_eq!(last["column"], 10);
    assert_eq!(last["absolute_column"], 60);
    for row in json["references"].as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("absolute_column");
    }
    fs::write(&manifest, serde_json::to_vec(&json).unwrap()).unwrap();
    let task = Progress::default();
    let pack = load(&path);
    let report = verify(&pack, &task).unwrap();
    assert_eq!(
        (report.refs, report.passed, report.files, report.offline),
        (3, 1, 1, 1)
    );
    assert_eq!(task.counts(), (1, 1, 4)); // one file, two references, one read
    assert!(report.errors.is_empty());
    fs::remove_file(manifest).unwrap();
    assert!(!candidate(&path));
    assert!(!preview(&path, None, false).unwrap().1);
}

#[test]
fn same_name_and_size_wrong_bytes_are_isolated_and_repaired_only_in_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let media = path.parent().unwrap().join("Media/001.mov");
    let mut preview = load(&path);
    let original = fs::read(&path).unwrap();
    for (bytes, expected) in [
        (Some(&b"abcd"[..]), copy::HASH),
        (Some(&b"A"[..]), copy::SIZE),
        (Some(&b""[..]), copy::EMPTY),
        (None, copy::MISSING),
    ] {
        if let Some(bytes) = bytes {
            fs::write(&media, bytes).unwrap();
        } else {
            fs::remove_file(&media).unwrap();
        }
        let report = verify(&preview, &Progress::default()).unwrap();
        assert_eq!(report.errors.len(), 2);
        assert_eq!(report.errors[1].col, 59);
        assert_eq!(report.errors[1].reason, expected);
        report.isolate(&mut preview);
        assert_eq!(preview.missing(), 3);
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    fs::write(&media, b"1234").unwrap();
    let repaired = verify(&preview, &Progress::default()).unwrap();
    repaired.isolate(&mut preview);
    assert_eq!(preview.missing(), 1);
    let first = Arc::new(Progress::default());
    let current = Arc::new(Progress::default());
    let mut state = State {
        task: Some(current.clone()),
        report: None,
        offset: 0,
    };
    state.finish(&first, Ok(repaired), Some(&mut preview));
    assert!(!state.ready());
    assert!(state.owns(&current));
    current.cancel();
    state.finish(&current, Err(copy::MANIFEST), None);
    assert!(matches!(state.report,Some(Err(error)) if error==copy::CANCELLED));
}

#[test]
fn reject_mismatched_inventory_external_paths_and_duplicate_slots_before_io() {
    for raw in [
        "Media/../001.mov",
        "Media/abc.mov",
        "Media/001.mov.exe",
        "C:/001.mov",
        "file:///001.mov",
        "Offline/001/../lost.mov",
        "Media\\001.mov",
        "Media/999.mov",
    ] {
        assert!(!safe_reference(raw), "{raw}");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let show = load(&path);
    let manifest = path.with_file_name("Media.json");
    let original: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    for (field, value) in [
        ("path", Value::from("../private.mov")),
        ("absolute_column", Value::from(59)),
        ("layer", Value::from(0)),
        ("bytes", Value::from(0)),
        ("sha256", Value::from("0".repeat(64))),
    ] {
        let mut data = original.clone();
        data["references"][1][field] = value;
        fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
        let task = Progress::default();
        assert!(verify(&show, &task).is_err());
        assert_eq!(task.counts(), (0, 0, 0));
    }
    let mut data = original;
    data["references"][1] = data["references"][0].clone();
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(verify(&show, &Progress::default()).is_err());
    fs::write(&manifest, vec![b' '; 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        verify(&show, &Progress::default()).unwrap_err(),
        copy::MANIFEST
    );
}

#[test]
fn package_export_rejects_empty_sources_and_does_not_publish() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.mov");
    fs::write(&source, []).unwrap();
    let mut ws = StudioWorkspace::new();
    ws.assign_slot_media(
        0,
        0,
        source.display().to_string(),
        "empty".into(),
        "MOV".into(),
        (32, 32),
    )
    .unwrap();
    let err = collect(ws, dir.path(), &Progress::default()).unwrap_err();
    assert_eq!(err.reason, copy::EMPTY);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn reject_linked_media_directories_and_linked_inventory() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let show = load(&path);
    let media = path.with_file_name("Media");
    let other = dir.path().join("other");
    fs::rename(&media, &other).unwrap();
    symlink(&other, &media).unwrap();
    let task = Progress::default();
    let report = verify(&show, &task).unwrap();
    assert_eq!(task.counts().2, 0);
    assert_eq!(report.errors[0].reason, copy::UNSAFE);
    let manifest = path.with_file_name("Media.json");
    let copy = dir.path().join("manifest");
    fs::rename(&manifest, &copy).unwrap();
    symlink(&copy, &manifest).unwrap();
    assert_eq!(
        verify(&show, &Progress::default()).unwrap_err(),
        copy::UNSAFE
    );
}

#[test]
fn projecting_bad_files_to_offline_survives_save_as_without_playing() {
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let media = path.parent().unwrap().join("Media/001.mov");
    fs::write(&media, b"bad!").unwrap();
    let mut show = load(&path);
    let token = Arc::new(Progress::default());
    let mut state = State {
        task: Some(token.clone()),
        report: None,
        offset: 0,
    };
    let mut ws = StudioWorkspace::new();
    let result = verify(&show, &token);
    state.finish(&token, result, Some(&mut show));
    assert!(state.ready());
    show.apply(&mut ws, true).unwrap();
    state.preserve_offline(&show, &mut ws);
    let saved = crate::show_file::save(&ws, &dir.path().join("elsewhere.voidshow"), None).unwrap();
    assert_eq!(saved.missing(), 3);
    assert!(ws
        .clip_matrix
        .active_slot_per_layer
        .iter()
        .all(Option::is_none));
}

#[test]
fn a_package_show_cannot_resolve_an_external_media_reference() {
    let dir = tempfile::tempdir().unwrap();
    let path = package(dir.path());
    let external = dir.path().join("private.mov");
    fs::write(&external, b"outside").unwrap();
    let mut json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let clip = json["clips"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|clip| clip["file"] == "Media/001.mov")
        .unwrap();
    clip["file"] = Value::from(external.to_str().unwrap());
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    let show = load(&path);
    assert!(show
        .files()
        .any(|(_, _, _, s)| matches!(s, crate::resolume::Source::Blocked)));
    let progress = Progress::default();
    assert_eq!(verify(&show, &progress).unwrap_err(), copy::PROJECT);
    assert_eq!(progress.counts().2, 0);
}
