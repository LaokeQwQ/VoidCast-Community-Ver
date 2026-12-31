use super::*;
use crate::smart_assist::{
    materials::material_id,
    memory::{key, Reply},
    Feedback, MAX_FEEDBACK,
};
use std::fs;

struct Rig {
    _root: tempfile::TempDir,
    dir: PathBuf,
    first: PathBuf,
    second: PathBuf,
    cloud: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let first = dir.join("studio");
        let second = dir.join("laptop");
        let cloud = dir.join("云盘");
        for p in [&first, &second, &cloud] {
            fs::create_dir(p).unwrap();
        }
        Self {
            _root: root,
            dir,
            first,
            second,
            cloud,
        }
    }
    fn plan(&self, profile: &Path, task: Task) -> Plan {
        Plan {
            folder: self.cloud.clone(),
            key: profile.join("test.vckey"),
            profile: profile.to_path_buf(),
            protected: |_| false,
            task,
        }
    }
    fn worker(&self, profile: &Path) -> Worker {
        let w = Worker::spawn(profile.join("history.json")).unwrap();
        assert!(matches!(recv(&w), Reply::Ready { enabled: false, .. }));
        assert!(w.request(Request::Enable(true)));
        assert!(matches!(recv(&w), Reply::Ready { enabled: true, .. }));
        w
    }
    fn blob(&self) -> PathBuf {
        self.cloud.join("VoidCast.vcmemory")
    }
}

fn recv(w: &Worker) -> Reply {
    w.replies.recv_timeout(Duration::from_secs(5)).unwrap()
}

fn perform(worker: &Worker, plan: Plan) -> Result<Report, Issue> {
    let run = Flight::start(plan, worker)?;
    run.result.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn record(w: &Worker, id: u64, ms: u64) {
    assert!(w.request(Request::Observe {
        mix: [None; 4],
        at: ms - 1,
        bpm: None,
        baseline: true
    }));
    assert!(w.request(Request::Observe {
        mix: [Some(id), None, None, None],
        at: ms,
        bpm: Some(126.),
        baseline: false
    }));
    assert!(matches!(recv(w), Reply::Count(_)));
    assert!(w.request(Request::End(ms + 20_000)));
    assert!(matches!(recv(w), Reply::Count(_)));
}

#[test]
fn maps_renamed_material_across_machines_without_paths_or_duplicate_plays() {
    let rig = Rig::new();
    let a = rig.worker(&rig.first);
    let b = rig.worker(&rig.second);
    let material = |name: &str, profile: &Path| {
        let path = profile.join(name);
        fs::write(&path, vec![0x83; 1024 * 80]).unwrap();
        (material_id(path.to_str(), None).unwrap(), path)
    };
    let one = material("舞池-private-name.mov", &rig.first);
    let two = material("other-location.mp4", &rig.second);
    assert_ne!(one.0, two.0);
    let share_a = || rig.plan(&rig.first, Task::Share(vec![one.clone()]));
    let share_b = || rig.plan(&rig.second, Task::Share(vec![two.clone()]));
    assert_eq!(
        perform(&a, rig.plan(&rig.first, Task::Create)),
        Ok(Report::KeyReady)
    );
    assert!(!rig.blob().exists());
    assert_eq!(perform(&a, share_a()), Err(Issue::NoData));
    record(&a, one.0, 5_000);
    assert!(a.request(Request::Prefer(one.0, Some(Feedback::Favourite), 123)));
    assert!(matches!(recv(&a), Reply::Ready { .. }));
    let ok = Ok(Report::Merged {
        plays: 1,
        marks: 1,
        skipped: 0,
    });
    assert_eq!(perform(&a, share_a()), ok);
    let first_blob = fs::read(rig.blob()).unwrap();
    assert_eq!(fs::read_dir(&rig.cloud).unwrap().count(), 1);
    for word in [
        "private-name",
        "asset_id",
        "events",
        "favourite",
        &key(one.0),
    ] {
        assert!(!first_blob.windows(word.len()).any(|w| w == word.as_bytes()));
    }
    let key_file = storage::Files::check(&share_a())
        .unwrap()
        .read_key()
        .unwrap();
    let clear = storage::open(&key_file, &first_blob).unwrap();
    assert!(!clear.enabled);
    assert_ne!(clear.events[0].asset_id, key(one.0));
    assert_eq!(clear.events[0].dwell, 15);
    assert_eq!(clear.events[0].bpm, 126);
    assert_eq!(
        perform(&b, rig.plan(&rig.second, Task::Create)),
        Err(Issue::Existing)
    );
    fs::copy(share_a().key, share_b().key).unwrap();
    assert_eq!(
        perform(&b, rig.plan(&rig.second, Task::Select)),
        Ok(Report::KeyReady)
    );
    assert_eq!(perform(&b, share_b()), ok);
    assert!(
        matches!(recv(&b), Reply::Refreshed { count:1, feedback, .. }
        if feedback == [(two.0, Feedback::Favourite)])
    );
    assert_eq!(perform(&b, share_b()), ok);
    assert_eq!(fs::read(rig.blob()).unwrap(), first_blob);
    let saved = super::super::load(&rig.second.join("history.json")).unwrap();
    assert!(saved.enabled);
    assert_eq!(saved.events[0].asset_id, key(two.0));
    assert!(b.request(Request::Prefer(two.0, None, 420)));
    assert!(matches!(recv(&b), Reply::Ready { .. }));
    assert_eq!(
        perform(&b, share_b()),
        Ok(Report::Merged {
            plays: 1,
            marks: 0,
            skipped: 0
        })
    );
    assert_eq!(
        perform(&a, share_a()),
        Ok(Report::Merged {
            plays: 1,
            marks: 0,
            skipped: 0
        })
    );
    assert!(matches!(recv(&a), Reply::Refreshed {count:1,feedback,..} if feedback.is_empty()));
    let encrypted = fs::read(rig.blob()).unwrap();
    assert!(a.request(Request::Clear));
    assert!(matches!(recv(&a), Reply::Ready { count: 0, .. }));
    assert_eq!(fs::read(rig.blob()).unwrap(), encrypted);
}

#[test]
fn wrong_key_tampered_store_and_oversized_files_are_never_overwritten() {
    let rig = Rig::new();
    let a = rig.worker(&rig.first);
    let b = rig.worker(&rig.second);
    for (user, w) in [(&rig.first, &a), (&rig.second, &b)] {
        assert_eq!(
            perform(w, rig.plan(user, Task::Create)),
            Ok(Report::KeyReady)
        );
        assert_eq!(perform(w, rig.plan(user, Task::Create)), Err(Issue::Exists));
    }
    record(&a, 1, 5_000);
    let share = || rig.plan(&rig.first, Task::Share(vec![]));
    perform(&a, share()).unwrap();
    let original = fs::read(rig.blob()).unwrap();
    assert_eq!(
        perform(&b, rig.plan(&rig.second, Task::Share(vec![]))),
        Err(Issue::Mismatch)
    );
    assert_eq!(fs::read(rig.blob()).unwrap(), original);
    let mut corrupt = original.clone();
    *corrupt.last_mut().unwrap() ^= 0x10;
    for (data, error) in [
        (corrupt, Issue::Mismatch),
        (b"short".to_vec(), Issue::Damaged),
        (vec![0; MAX_BYTES as usize + 100], Issue::Damaged),
    ] {
        fs::write(rig.blob(), &data).unwrap();
        assert_eq!(perform(&a, share()), Err(error));
        assert_eq!(fs::read(rig.blob()).unwrap(), data);
    }
    assert!(!rig.second.join("test.vckey").starts_with(&rig.cloud));
    assert!(a.request(Request::Enable(false)));
    assert!(matches!(
        recv(&a),
        Reply::Ready {
            enabled: false,
            count: 1,
            ..
        }
    ));
    assert_eq!(perform(&a, share()), Err(Issue::Cancelled));
}

#[test]
fn key_and_local_data_must_stay_out_of_the_sync_tree() {
    let rig = Rig::new();
    let a = rig.worker(&rig.first);
    let mut plan = rig.plan(&rig.first, Task::Create);
    plan.key = rig.cloud.join("bad.vckey");
    assert_eq!(perform(&a, plan), Err(Issue::Separate));
    let mut plan = rig.plan(&rig.first, Task::Create);
    plan.folder = rig.dir.clone();
    assert_eq!(perform(&a, plan), Err(Issue::Separate));
    let mut plan = rig.plan(&rig.first, Task::Create);
    plan.key = rig.first.join("wrong.json");
    assert_eq!(perform(&a, plan), Err(Issue::Key));
    let mut plan = rig.plan(&rig.first, Task::Create);
    plan.protected = |_| true;
    assert_eq!(perform(&a, plan), Err(Issue::Folder));
    assert_eq!(fs::read_dir(&rig.cloud).unwrap().count(), 0);
}

#[test]
fn cancelled_or_concurrently_replaced_files_do_not_get_published() {
    let rig = Rig::new();
    let flag = AtomicBool::new(false);
    let file = rig.blob();
    fs::write(&file, b"provider version").unwrap();
    assert_eq!(
        storage::publish(&file, Some(b"old"), b"new", &flag),
        Err(Issue::Changed)
    );
    assert_eq!(
        storage::publish(&file, None, b"new", &flag),
        Err(Issue::Changed)
    );
    flag.store(true, Ordering::Release);
    assert_eq!(
        storage::publish(&file, Some(b"provider version"), b"new", &flag),
        Err(Issue::Cancelled)
    );
    assert_eq!(fs::read(&file).unwrap(), b"provider version");
    assert_eq!(fs::read_dir(&rig.cloud).unwrap().count(), 1);
}

#[test]
fn no_partial_import_on_cancel_and_new_local_changes_survive() {
    let rig = Rig::new();
    let path = rig.first.join("local.json");
    let mut current = LocalAffinityHistory::new_enabled();
    current.record_use(key(3), None, 300);
    current.set_preference(&key(1), Some(Feedback::Less), 300);
    let mut incoming = LocalAffinityHistory::new_enabled();
    incoming.record_use(key(1), None, 200);
    incoming.set_preference(&key(1), Some(Feedback::Favourite), 200);
    for cancelled in [true, false] {
        let (done, rx) = mpsc::sync_channel(1);
        let import = Import {
            incoming: incoming.clone(),
            cancelled: Arc::new(AtomicBool::new(cancelled)),
            done,
            skipped: 0,
        };
        assert_eq!(import.apply(&path, &mut current), !cancelled);
        assert_eq!(path.exists(), !cancelled);
        assert_eq!(current.event_count(), if cancelled { 1 } else { 2 });
        assert_eq!(current.feedback(&key(1)), Some(Feedback::Less));
        assert_eq!(rx.recv().unwrap().is_ok(), !cancelled);
    }
}

#[test]
fn project_skips_missing_anchors_and_never_invents_a_path_mapping() {
    let mut h = LocalAffinityHistory::new_enabled();
    h.record_use(key(7), None, 1);
    h.events[0].alongside = vec![key(2), key(8)];
    h.events[0].after = Some(key(8));
    h.record_use(key(8), None, 2);
    h.set_preference(&key(8), Some(Feedback::Less), 4);
    let projected = merge::project(&h, |id| (id != 8).then_some(id + 10));
    assert_eq!(projected.event_count(), 1);
    assert_eq!(projected.events[0].asset_id, key(17));
    assert_eq!(projected.events[0].alongside, [key(12)]);
    assert_eq!(projected.events[0].after, None);
    assert!(projected.feedback.is_empty() && projected.edits.is_empty());
}

#[test]
fn independent_preferences_never_overflow_or_evict_an_artist_choice() {
    let mut a = LocalAffinityHistory::new_enabled();
    let mut b = LocalAffinityHistory::new_enabled();
    for i in 0..MAX_FEEDBACK {
        assert!(a.set_preference(&key(i as u64), Some(Feedback::Favourite), 1));
    }
    b.set_preference(&key(900), Some(Feedback::Less), 2);
    assert_eq!(merge::combine(&a, &b), Err(Issue::Full));
    a.set_preference(&key(5), None, 3);
    let result = merge::combine(&a, &b).unwrap();
    assert_eq!(result.feedback_count(), MAX_FEEDBACK);
    assert_eq!(result.feedback(&key(5)), None);
    assert_eq!(result, merge::combine(&result, &b).unwrap());
}

#[test]
fn round_trip_uses_a_fresh_nonce_and_never_includes_opt_in() {
    let rig = Rig::new();
    let files = storage::Files::check(&rig.plan(&rig.first, Task::Create)).unwrap();
    files.create_key(&AtomicBool::new(false)).unwrap();
    let key = files.read_key().unwrap();
    let mut h = LocalAffinityHistory::default();
    let a = storage::seal(&key, &h).unwrap();
    let b = storage::seal(&key, &h).unwrap();
    assert_ne!(a, b);
    assert_eq!(storage::open(&key, &a).unwrap(), h);
    h.enabled = true;
    assert_eq!(storage::seal(&key, &h), Err(Issue::Damaged));
}

#[test]
fn simultaneous_preferences_converge_regardless_of_sync_order() {
    let profile = |value: Option<Feedback>, stamp: u64| {
        let mut h = LocalAffinityHistory {
            enabled: true,
            ..Default::default()
        };
        if value.is_none() {
            // An undo is only meaningful after a deliberate choice.
            assert!(h.set_preference(&key(7), Some(Feedback::Favourite), stamp - 1));
        }
        assert!(h.set_preference(&key(7), value, stamp));
        h
    };
    let fav = profile(Some(Feedback::Favourite), 41);
    let less = profile(Some(Feedback::Less), 41);
    let undo = profile(None, 41);
    for (a, b, expected) in [
        (&fav, &less, &less),
        (&less, &undo, &undo),
        (&fav, &undo, &undo),
    ] {
        assert_eq!(&merge::combine(a, b).unwrap(), expected);
        assert_eq!(&merge::combine(b, a).unwrap(), expected);
    }
    let fresh = profile(Some(Feedback::Favourite), 42);
    assert_eq!(merge::combine(&undo, &fresh).unwrap(), fresh);
}

/// Offline interoperability rehearsal. Each test host receives only the
/// preceding synthetic export and a throwaway test key. No studio folders.
#[test]
#[ignore = "run sequentially on the sending and receiving platforms with a fresh fixture directory"]
fn encrypted_history_handoff_between_test_hosts() {
    use std::io::Write;
    let root = PathBuf::from(std::env::var_os("VOIDCAST_TEST_HANDOFF").unwrap());
    let hop = std::env::var("VOIDCAST_TEST_HOP")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!((1..=4).contains(&hop) && root.is_absolute());
    assert_eq!(
        fs::read(root.join("fixture.txt")).unwrap(),
        b"VoidCast synthetic handoff"
    );
    let rig = Rig::new();
    let worker = rig.worker(&rig.first);
    let path = rig.first.join(format!("重命名-{hop}.mov"));
    fs::write(&path, (0..=254u8).cycle().take(98_443).collect::<Vec<_>>()).unwrap();
    let id = material_id(path.to_str(), None).unwrap();
    let plan = |task| rig.plan(&rig.first, task);
    let share = || plan(Task::Share(vec![(id, path.clone())]));
    let exchange = |n: usize| root.join(format!("fixture-{n}.bin"));
    let test_key = root.join("throwaway-key.bin");
    let write_new = |p: &Path, bytes: &[u8]| {
        let mut f = fs::File::create_new(p).unwrap();
        f.write_all(bytes).unwrap();
        f.sync_all().unwrap();
    };
    if hop == 1 {
        assert_eq!(perform(&worker, plan(Task::Create)), Ok(Report::KeyReady));
        write_new(&test_key, &fs::read(share().key).unwrap());
    } else {
        write_new(&share().key, &fs::read(test_key).unwrap());
        write_new(&rig.blob(), &fs::read(exchange(hop - 1)).unwrap());
        assert_eq!(perform(&worker, plan(Task::Select)), Ok(Report::KeyReady));
        let expected = match hop {
            2 => Some(Feedback::Favourite),
            3 => Some(Feedback::Less),
            _ => None,
        };
        let imported = Ok(Report::Merged {
            plays: hop - 1,
            marks: usize::from(expected.is_some()),
            skipped: 0,
        });
        assert_eq!(perform(&worker, share()), imported);
        let Reply::Refreshed {
            count, feedback, ..
        } = recv(&worker)
        else {
            panic!("no import receipt")
        };
        assert_eq!(count, hop - 1);
        assert_eq!(
            feedback,
            expected.map(|v| (id, v)).into_iter().collect::<Vec<_>>()
        );
        let local = super::super::load(&rig.first.join("history.json")).unwrap();
        assert!(local
            .events
            .iter()
            .all(|e| e.asset_id == key(id) && e.dwell == 15 && e.bpm == 126));
        assert_eq!(perform(&worker, share()), imported);
        assert_eq!(
            fs::read(rig.blob()).unwrap(),
            fs::read(exchange(hop - 1)).unwrap()
        );
    }
    if hop < 4 {
        let at = hop as u64 * 80_000;
        record(&worker, id, at);
        let mark = match hop {
            1 => Some(Feedback::Favourite),
            2 => Some(Feedback::Less),
            _ => None,
        };
        assert!(worker.request(Request::Prefer(id, mark, at + 1)));
        assert!(matches!(recv(&worker), Reply::Ready { .. }));
        assert_eq!(
            perform(&worker, share()),
            Ok(Report::Merged {
                plays: hop,
                marks: usize::from(mark.is_some()),
                skipped: 0
            })
        );
        write_new(&exchange(hop), &fs::read(rig.blob()).unwrap());
    }
}
