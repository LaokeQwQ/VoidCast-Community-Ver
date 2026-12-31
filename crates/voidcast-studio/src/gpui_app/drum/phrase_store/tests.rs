use super::*;
use std::fs;
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn hit(pad: usize) -> DrumPhrase {
    DrumPhrase::single(pad, 15 - pad, 127).unwrap()
}

fn finish(book: &mut PhraseBook) -> Result<usize, StoreError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = book.poll() {
            assert!(!book.busy());
            assert_eq!(book.poll(), None);
            assert_eq!(book.error(), result.err());
            return result;
        }
        assert!(Instant::now() < deadline, "favorite writer did not finish");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn passive_load_capture_and_invalid_edits_never_create_files() {
    let root = tempdir().unwrap();
    let home = root.path().join("missing");
    let mut capture = PhraseBook::default();
    assert!(!capture.writable());
    assert_eq!(capture.submit(0, Some(hit(1))), Err(StoreError::Disabled));
    let mut book = PhraseBook::load(&home);
    assert!(book.writable());
    assert_eq!(book.error(), None);
    assert_eq!(book.get(4), None);
    assert_eq!(book.submit(4, Some(hit(1))), Err(StoreError::InvalidSlot));
    assert_eq!(book.submit(0, None), Err(StoreError::Unchanged));
    book.reload().unwrap();
    drop(book);
    assert!(!home.exists());
}

#[test]
fn four_slots_commit_then_replace_and_clear_only_the_selected_gesture() {
    let root = tempdir().unwrap();
    let home = root.path();
    let mut book = PhraseBook::load(home);
    for i in 0..4 {
        book.submit(i, Some(hit(i))).unwrap();
        assert_eq!(book.pending(), Some(i));
        assert!(!book.writable());
        assert_eq!(book.get(i), None);
        assert_eq!(book.submit(0, Some(hit(7))), Err(StoreError::Busy));
        assert_eq!(book.reload(), Err(StoreError::Busy));
        assert_eq!(finish(&mut book), Ok(i));
        assert_eq!(book.get(i), Some(&hit(i)));
    }
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(home.join(FILE)).unwrap()).unwrap();
    assert_eq!(saved.as_object().unwrap().len(), 2);
    assert_eq!(saved["version"], 1);
    let slots = saved["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 4);
    for slot in slots {
        assert_eq!(slot.as_object().unwrap().len(), 1);
        assert_eq!(slot["hits"].as_array().unwrap().len(), 384);
    }
    assert_eq!(book.submit(3, Some(hit(3))), Err(StoreError::Unchanged));
    book.submit(3, Some(hit(7))).unwrap();
    assert_eq!(finish(&mut book), Ok(3));
    book.submit(1, None).unwrap();
    assert_eq!(book.get(1), Some(&hit(1)));
    assert_eq!(finish(&mut book), Ok(1));
    let reopened = PhraseBook::load(home);
    assert_eq!(reopened.get(0), Some(&hit(0)));
    assert_eq!(reopened.get(1), None);
    assert_eq!(reopened.get(2), Some(&hit(2)));
    assert_eq!(reopened.get(3), Some(&hit(7)));
}

#[test]
fn bad_or_newer_documents_are_not_empty_editable_books() {
    let root = tempdir().unwrap();
    let path = root.path().join(FILE);
    for bytes in [
        br#"{"version":1,"slots":["#.to_vec(),
        br#"{"version":2,"slots":[null,null,null,null]}"#.to_vec(),
        br#"{"version":1,"slots":[null,null,null,null],"armed":true}"#.to_vec(),
        br#"{"version":1,"slots":[null,null,null]}"#.to_vec(),
        br#"{"version":1,"slots":[null,null,null,null,null]}"#.to_vec(),
        br#"{"version":1,"slots":[{"hits":[]},null,null,null]}"#.to_vec(),
        br#"[1,[null,null,null,null]]"#.to_vec(),
        vec![b' '; 256 * 1024 + 1],
    ] {
        fs::write(&path, &bytes).unwrap();
        let mut book = PhraseBook::load(root.path());
        assert_eq!(book.error(), Some(StoreError::Format));
        assert!(!book.writable());
        assert_eq!(book.submit(1, Some(hit(7))), Err(StoreError::Format));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    assert!(!path.with_extension("lock").exists());
}

#[test]
fn stale_instance_must_refresh_before_saving_another_slot() {
    let root = tempdir().unwrap();
    let mut a = PhraseBook::load(root.path());
    let mut b = PhraseBook::load(root.path());
    a.submit(1, Some(hit(1))).unwrap();
    assert_eq!(finish(&mut a), Ok(1));
    b.submit(2, Some(hit(2))).unwrap();
    assert_eq!(finish(&mut b), Err(StoreError::Conflict));
    assert!(!b.writable());
    assert_eq!(b.submit(1, Some(hit(6))), Err(StoreError::Conflict));
    b.reload().unwrap();
    assert_eq!(b.get(1), Some(&hit(1)));
    b.submit(2, Some(hit(2))).unwrap();
    assert_eq!(finish(&mut b), Ok(2));
    a.submit(1, None).unwrap();
    assert_eq!(finish(&mut a), Err(StoreError::Conflict));
    a.reload().unwrap();
    assert_eq!(a.get(1), Some(&hit(1)));
    assert_eq!(a.get(2), Some(&hit(2)));
}

#[test]
fn corruption_after_open_blocks_save_and_failed_reload_preserves_last_good_slots() {
    let root = tempdir().unwrap();
    let path = root.path().join(FILE);
    let mut book = PhraseBook::load(root.path());
    book.submit(0, Some(hit(0))).unwrap();
    assert_eq!(finish(&mut book), Ok(0));
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["slots"][0]["hits"][0][0][0] = 128.into();
    let damaged = serde_json::to_vec(&data).unwrap();
    fs::write(&path, &damaged).unwrap();
    book.submit(0, None).unwrap();
    assert_eq!(finish(&mut book), Err(StoreError::Format));
    assert_eq!(book.reload(), Err(StoreError::Format));
    assert!(!book.writable());
    assert_eq!(book.get(0), Some(&hit(0)));
    assert_eq!(fs::read(&path).unwrap(), damaged);
}

#[test]
fn locked_book_keeps_prior_value_until_explicit_retry() {
    let root = tempdir().unwrap();
    let path = root.path().join(FILE);
    let mut book = PhraseBook::load(root.path());
    book.submit(0, Some(hit(0))).unwrap();
    assert_eq!(finish(&mut book), Ok(0));
    let lock = fs::File::options()
        .write(true)
        .read(true)
        .open(path.with_extension("lock"))
        .unwrap();
    lock.try_lock().unwrap();
    book.submit(0, Some(hit(1))).unwrap();
    assert_eq!(finish(&mut book), Err(StoreError::InUse));
    assert!(book.writable());
    assert_eq!(book.get(0), Some(&hit(0)));
    drop(lock);
    assert_eq!(PhraseBook::load(root.path()).get(0), Some(&hit(0)));
    book.submit(0, Some(hit(1))).unwrap();
    assert_eq!(finish(&mut book), Ok(0));
    assert_eq!(book.get(0), Some(&hit(1)));
}

#[test]
fn teardown_finishes_the_explicit_write_in_the_supplied_practice_root_only() {
    let root = tempdir().unwrap();
    let practice = root.path().join("Practice");
    let mut book = PhraseBook::load(&practice);
    book.submit(3, Some(hit(7))).unwrap();
    drop(book);
    assert_eq!(PhraseBook::load(&practice).get(3), Some(&hit(7)));
    assert!(!root.path().join(FILE).exists());
}
