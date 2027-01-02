use super::{export::collect, label, publish, Panel, Progress};
use crate::{
    show_file::{edit_key, LoadedShow},
    workspace::{StudioMode, StudioWorkspace},
};
use std::{fs, path::Path, sync::Arc};
use tempfile::tempdir;

fn assign(ws: &mut StudioWorkspace, col: u16, path: &Path) {
    ws.assign_slot_media(
        0,
        col,
        path.to_str().unwrap().to_owned(),
        format!("Clip {col}"),
        "MOV".into(),
        (1920, 1080),
    )
    .unwrap();
}

#[test]
fn moved_pack_reopens_six_decks_without_originals_or_aliasing_names() {
    let temp = tempdir().unwrap();
    let source = temp.path().join("private-library");
    let parent = temp.path().join("演出 素材 #1");
    fs::create_dir(&parent).unwrap();
    let first = source.join("A/同名 片段.mov");
    let different = source.join("B/同名 片段.mov");
    let copy = source.join("C/副本.MOV");
    for path in [&first, &different, &copy] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    fs::write(&first, b"012").unwrap();
    fs::write(&different, b"345").unwrap();
    fs::copy(&first, &copy).unwrap();

    let mut ws = StudioWorkspace::new();
    for _ in 0..4 {
        ws.add_deck().unwrap();
    }
    assign(&mut ws, 0, &first);
    assign(&mut ws, 10, &first);
    assign(&mut ws, 20, &copy);
    assign(&mut ws, 59, &different);
    ws.toggle_slot_persistent(0, 59).unwrap();
    ws.select_deck(5);
    ws.trigger_clip_live(0, 59).unwrap();
    let before = edit_key(&ws).unwrap();
    let active = ws.clip_matrix.active_slot_per_layer.clone();
    let progress = Progress::default();
    let result = collect(ws.clone(), &parent, &progress).unwrap();
    assert_eq!(edit_key(&ws).unwrap(), before);
    assert_eq!(ws.clip_matrix.active_slot_per_layer, active);
    assert_eq!(
        (result.files, result.offline, result.reused, result.bytes),
        (2, 0, 2, 6)
    );
    assert_eq!(progress.counts(), (4, 4, 6));
    let moved = temp.path().join("新电脑 · 搬迁");
    fs::rename(result.path.parent().unwrap(), &moved).unwrap();
    fs::rename(source, temp.path().join("unplugged")).unwrap();
    let report = fs::read_to_string(moved.join("Media.json")).unwrap();
    assert!(!report.contains("private-library"));
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["references"][3]["deck"], 6);
    assert_eq!(report["references"][3]["column"], 10);
    assert_eq!(
        report["references"][0]["sha256"].as_str().unwrap().len(),
        64
    );
    let path = moved.join("Show.voidshow");
    assert!(!fs::read_to_string(&path)
        .unwrap()
        .contains("private-library"));
    let project = LoadedShow::open(&path, None).unwrap();
    assert_eq!(project.missing(), 0);
    assert_eq!(project.deck_count(), 6);
    for (_, col, raw, resolved) in project.files() {
        assert!(raw.starts_with("Media/"));
        assert_eq!(
            fs::read(resolved.path().unwrap()).unwrap(),
            if col == 59 { b"345" } else { b"012" }
        );
    }
    let mut reopened = StudioWorkspace::new();
    project.apply(&mut reopened, true).unwrap();
    assert!(reopened
        .clip_matrix
        .active_slot_per_layer
        .iter()
        .all(Option::is_none));
    assert!(reopened.clip_matrix.slot(0, 59).unwrap().persistent);
}

#[test]
fn offline_references_keep_names_and_coordinates_but_never_absolute_paths() {
    let temp = tempdir().unwrap();
    let existing = temp.path().join("old-library");
    fs::create_dir(&existing).unwrap();
    let old = existing.join("已断开.mov");
    fs::write(&old, b"never implicitly reconnect").unwrap();
    let mut ws = StudioWorkspace::new();
    assign(&mut ws, 12, &existing.join("缺失.mov"));
    let pad = ws.clip_matrix.slot_mut(0, 13).unwrap();
    pad.offline_path = Some(old.to_str().unwrap().to_owned());
    pad.label = "Unresolved".into();
    let result = collect(ws, temp.path(), &Progress::default()).unwrap();
    assert_eq!((result.files, result.offline), (0, 2));
    let project = LoadedShow::open(&result.path, None).unwrap();
    assert_eq!(project.missing(), 2);
    let report = fs::read_to_string(result.path.with_file_name("Media.json")).unwrap();
    assert!(!report.contains("old-library"));
    assert!(report.contains("已断开.mov"));
    for (_, col, raw, resolved) in project.files() {
        assert!(raw.starts_with("Offline/"));
        assert!(raw.ends_with(if col == 12 {
            "缺失.mov"
        } else {
            "已断开.mov"
        }));
        assert!(resolved.path().is_none());
    }
    let relinked = LoadedShow::open(&result.path, Some(&existing)).unwrap();
    assert_eq!(relinked.missing(), 1);
}

#[test]
fn cancellation_invalid_target_and_late_file_failures_publish_nothing() {
    let temp = tempdir().unwrap();
    let parent = temp.path().join("output");
    fs::create_dir(&parent).unwrap();
    let source = temp.path().join("ok.mov");
    fs::write(&source, b"ok").unwrap();
    let problem = temp.path().join("folder.mov");
    fs::create_dir(&problem).unwrap();
    let mut ws = StudioWorkspace::new();
    assign(&mut ws, 1, &source);
    assign(&mut ws, 2, &problem);
    let cancelled = Progress::default();
    cancelled.cancel();
    assert_eq!(
        collect(ws.clone(), &parent, &cancelled).unwrap_err().reason,
        label::CANCELED
    );
    assert_eq!(
        collect(ws.clone(), &source, &Progress::default())
            .unwrap_err()
            .reason,
        label::FOLDER
    );
    let task = Progress::default();
    assert_eq!(
        collect(ws.clone(), &parent, &task).unwrap_err().reason,
        label::SOURCE
    );
    assert_eq!(task.counts(), (1, 2, 2));
    ws.mode = StudioMode::OnAir;
    assert_eq!(
        collect(ws, &parent, &Progress::default())
            .unwrap_err()
            .reason,
        label::SHOW
    );
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    assert_eq!(fs::read(&source).unwrap(), b"ok");
}

#[test]
fn repeated_exports_and_racing_empty_directories_never_overwrite() {
    let temp = tempdir().unwrap();
    let first = collect(StudioWorkspace::new(), temp.path(), &Progress::default()).unwrap();
    fs::write(&first.path, b"local edits").unwrap();
    let second = collect(StudioWorkspace::new(), temp.path(), &Progress::default()).unwrap();
    assert_ne!(first.path, second.path);
    assert_eq!(fs::read(&first.path).unwrap(), b"local edits");
    let target = publish::destination(temp.path()).unwrap();
    fs::create_dir(&target).unwrap();
    let source = second.path.parent().unwrap();
    assert!(publish::exclusive(source, &target).is_err());
    assert!(second.path.is_file());
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
}

#[test]
fn stale_callbacks_never_release_or_cancel_a_newer_export() {
    let old = Arc::new(Progress::default());
    let current = Arc::new(Progress::default());
    let mut panel = Panel {
        running: Some(current.clone()),
        receipt: None,
    };
    assert!(!panel.release(&old));
    assert!(panel.owns(&current));
    assert!(!current.cancelled());
    drop(panel);
    assert!(current.cancelled());
    assert!(!old.cancelled());
}
