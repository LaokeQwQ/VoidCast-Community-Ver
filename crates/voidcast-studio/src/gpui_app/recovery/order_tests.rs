//! Synthetic local files only. Explicit stamps avoid reliance on filesystem
//! enumeration order, wall-clock resolution or sleeps.
use super::{disk, fs, record, snapshot, Path, PathBuf};

fn session(root: &Path, n: u64) -> PathBuf {
    let dir = root.join(format!("desk-{n:016x}"));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("session.lock"), []).unwrap();
    dir
}

fn put(dir: &Path, data: &[u8], serial: u64, stamp: u64, corrupt: bool) {
    let mut bytes = record::encode_at("Rehearsal", data, stamp);
    if corrupt {
        *bytes.last_mut().unwrap() ^= 1;
    }
    fs::write(dir.join(format!("{serial:016x}.vcr")), bytes).unwrap();
}

#[test]
fn recent_sessions_win_over_directory_order_noise_and_occupied_windows() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = snapshot(110.);
    for n in 0..270 {
        fs::write(root.join(format!("foreign-{n}")), b"untouched").unwrap();
    }
    for n in 0..40 {
        fs::create_dir(root.join(format!("desk-invalid{n:09}"))).unwrap();
    }
    let in_use = disk::Session::default();
    in_use.save(root, "Live window", &data).unwrap();
    for n in 1..=69 {
        // Time and filename deliberately disagree.
        put(&session(root, n), &data, 1, 100 + (n * 23 % 71), false);
    }
    let mut expected: Vec<u64> = (1..=69).map(|n| 100 + (n * 23 % 71)).collect();
    expected.sort_unstable_by(|a, b| b.cmp(a));
    let mut page = disk::discover(root).unwrap();
    for (i, chunk) in expected.chunks(32).enumerate() {
        if i > 0 {
            page = disk::next_page(root, page.next.take().unwrap()).unwrap();
        }
        assert!(page.incomplete); // malformed directories are retained
        assert!(!page.limited); // ordinary pagination isn't a scan failure
        assert_eq!(page.page, i + 1);
        let stamps: Vec<_> = page.entries.iter().map(|r| r.copies[0].stamp).collect();
        assert_eq!(stamps, chunk);
    }
    assert!(page.next.is_none());
    assert_eq!(fs::read(root.join("foreign-269")).unwrap(), b"untouched");
    assert!(root.join("desk-invalid000000000").is_dir());
}

#[test]
fn corrupt_head_is_ranked_by_the_latest_verified_generation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = snapshot(122.);
    let old = session(root, 1);
    put(&old, &data, 1, 3, false);
    put(&old, &data, 2, 900, true);
    for n in 2..=33 {
        put(&session(root, n), &data, 1, n + 9, false);
    }
    let page = disk::discover(root).unwrap();
    assert_eq!(page.entries.len(), 32);
    assert_eq!(page.entries[0].copies[0].stamp, 42);
    assert_eq!(page.entries[31].copies[0].stamp, 11);
    assert!(!page.incomplete && !page.limited);
    let tail = disk::next_page(root, page.next.unwrap()).unwrap();
    assert!(tail.next.is_none());
    assert_eq!(tail.entries.len(), 1);
    assert_eq!(tail.entries[0].copies[0].stamp, 3);
    assert!(tail.entries[0].damaged);
    assert!(old.join("0000000000000002.vcr").exists());
}

#[test]
fn capped_validation_can_resume_without_starting_again_or_losing_valid_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = snapshot(124.);
    let valid = session(root, 1);
    put(&valid, &data, 1, 1, false);
    for n in 2..=68 {
        put(&session(root, n), &data, 1, n, true);
    }
    let first = disk::discover(root).unwrap();
    assert!(first.entries.is_empty() && first.incomplete && first.limited);
    let tail = disk::next_page(root, first.next.unwrap()).unwrap();
    assert_eq!(tail.entries.len(), 1);
    assert_eq!(tail.entries[0].copies[0].stamp, 1);
    assert!(tail.next.is_none() && tail.incomplete && !tail.limited);
    assert!(valid.join("0000000000000001.vcr").exists());
}

#[test]
fn page_turn_rechecks_occupancy_and_refresh_sees_new_publications() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = snapshot(124.);
    put(&session(root, 1), &data, 1, 1, false);
    let saved_row = disk::discover(root).unwrap().entries.remove(0);
    for n in 2..=33 {
        put(&session(root, n), &data, 1, n, false);
    }
    let first = disk::discover(root).unwrap();
    let (claimed, _) = disk::restore(&saved_row).unwrap();
    let next = disk::next_page(root, first.next.unwrap()).unwrap();
    assert!(next.entries.is_empty() && next.next.is_none());
    assert!(!next.incomplete);
    put(&session(root, 99), &data, 1, 99, false);
    let refreshed = disk::discover(root).unwrap();
    assert_eq!(refreshed.entries[0].copies[0].stamp, 99);
    drop(claimed);
}
