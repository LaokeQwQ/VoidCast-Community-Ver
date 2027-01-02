use super::{disk, edit_key, record, StudioWorkspace};
use std::fs;
use std::path::{Path, PathBuf};

fn snapshot(tempo: f32) -> Vec<u8> {
    let mut ws = StudioWorkspace::new();
    ws.arena.bpm = tempo;
    edit_key(&ws).unwrap().recovery_bytes().unwrap()
}

fn files(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(root)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .flat_map(|p| {
            fs::read_dir(p)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
        })
        .filter(|p| p.extension().is_some_and(|ext| ext == "vcr"))
        .collect();
    files.sort();
    files
}

#[test]
fn live_window_is_excluded_and_restore_is_detached_until_explicit_close() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("舞台.voidshow");
    fs::write(&original, snapshot(95.)).unwrap();
    let original_bytes = fs::read(&original).unwrap();
    let session = disk::Session::default();
    session.save(root.path(), "舞台", &snapshot(128.)).unwrap();
    assert!(disk::discover(root.path()).unwrap().entries.is_empty());
    drop(session); // A crash: no retire marker.
    let row = disk::discover(root.path()).unwrap().entries.remove(0);
    assert_eq!(row.copies[0].title, "舞台");
    let (claimed, show) = disk::restore(&row).unwrap();
    assert_ne!(show.path, original);
    assert_eq!(show.bpm(), 128.);
    assert!(disk::discard(&row).is_err());
    assert!(disk::restore(&row).is_err());
    assert!(disk::discover(root.path()).unwrap().entries.is_empty());
    claimed.retire().unwrap();
    assert!(claimed.save(root.path(), "late", &snapshot(115.)).is_err());
    drop(claimed);
    assert!(disk::discover(root.path()).unwrap().entries.is_empty());
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    assert!(files(root.path()).is_empty());
}

#[test]
fn rolls_three_good_copies_and_falls_back_past_crc_and_schema_failures() {
    let root = tempfile::tempdir().unwrap();
    let session = disk::Session::default();
    for bpm in [90., 100., 110., 120., 130.] {
        session.save(root.path(), "Set", &snapshot(bpm)).unwrap();
    }
    let paths = files(root.path());
    assert_eq!(paths.len(), 3);
    let before = fs::read(&paths[2]).unwrap();
    assert!(session.save(root.path(), "invalid", b"not a show").is_err());
    assert_eq!(fs::read(&paths[2]).unwrap(), before);
    drop(session);
    let selected = disk::discover(root.path()).unwrap().entries.remove(0);
    let mut broken = before;
    broken[10] ^= 1;
    fs::write(&paths[2], broken).unwrap();
    assert!(disk::restore(&selected).is_err());
    assert!(disk::discard(&selected).is_err());
    let fallback = disk::discover(root.path()).unwrap().entries.remove(0);
    assert!(fallback.damaged);
    assert_eq!(fallback.copies.len(), 2);
    assert_eq!(disk::restore(&fallback).unwrap().1.bpm(), 120.);
    // A valid CRC alone is not enough. The actual reader must also accept it.
    fs::write(&paths[1], record::encode("Set", br#"{"version": 999}"#)).unwrap();
    let oldest = disk::discover(root.path()).unwrap().entries.remove(0);
    assert_eq!(oldest.copies.len(), 1);
    assert_eq!(disk::restore(&oldest).unwrap().1.bpm(), 110.);
}

#[test]
fn discarding_one_crashed_window_preserves_the_other_and_foreign_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let a = disk::Session::default();
    let b = disk::Session::default();
    a.save(path, "A", &snapshot(122.)).unwrap();
    let foreign = files(path)[0].with_file_name("manual.voidshow");
    fs::write(&foreign, b"operator file").unwrap();
    b.save(path, "B", &snapshot(123.)).unwrap();
    drop(a);
    let entry = disk::discover(path).unwrap().entries.remove(0);
    disk::discard(&entry).unwrap();
    assert_eq!(fs::read(&foreign).unwrap(), b"operator file");
    assert!(disk::discover(path).unwrap().entries.is_empty());
    drop(b);
    let remaining = disk::discover(path).unwrap().entries;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].copies[0].title, "B");
}

#[test]
fn failed_storage_and_late_worker_leave_previous_project_intact() {
    let root = tempfile::tempdir().unwrap();
    let active = disk::Session::default();
    let path = root.path();
    active.save(path, "first", &snapshot(124.)).unwrap();
    let stale = disk::Session::default();
    stale.retire();
    assert!(stale.save(path, "stale", &snapshot(126.)).is_err());
    let blocker = path.join("not-a-folder");
    fs::write(&blocker, b"retain").unwrap();
    assert!(disk::Session::default()
        .save(&blocker, "blocked", &snapshot(127.))
        .is_err());
    drop(active);
    let remaining = disk::discover(path).unwrap().entries;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].copies[0].title, "first");
    assert_eq!(fs::read(&blocker).unwrap(), b"retain");
}

#[path = "order_tests.rs"]
mod order_tests;
