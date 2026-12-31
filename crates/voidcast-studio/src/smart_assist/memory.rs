//! Bounded opt-in learning. Only opaque IDs, coarse timing and preferences
//! enter the history. All serialisation, ranking and disk I/O are off the UI.
#[cfg(feature = "gpui-ui")]
pub(crate) mod profile;
mod tracker;
#[cfg(feature = "gpui-ui")]
pub(crate) mod vault;
use self::tracker::Tracker;
use super::{
    AssetProfile, Feedback, LocalAffinityHistory, Recommendation, SmartAssist, SuggestionContext,
    MAX_HISTORY_EVENTS,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

pub(crate) type Mix = [Option<u64>; 4];
pub(crate) fn key(id: u64) -> String {
    format!("{id:016x}")
}

const MAX_BYTES: u64 = 2 * 1024 * 1024;

fn valid(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate(history: &LocalAffinityHistory) -> io::Result<()> {
    if history.event_count() > MAX_HISTORY_EVENTS
        || history.feedback_count() > super::MAX_FEEDBACK
        || history.edits.len() > super::MAX_EDITS
        || history.feedback_entries().any(|(id, _)| !valid(id))
        || history.edits.iter().any(|(id, _)| !valid(id))
        || history.events.iter().any(|event| {
            !valid(&event.asset_id)
                || event.scene_id.is_some()
                || event.after.as_deref().is_some_and(|id| !valid(id))
                || event.alongside.len() > 3
                || event.alongside.iter().any(|id| !valid(id))
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> io::Result<LocalAffinityHistory> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let history = serde_json::from_slice(bytes)?;
    validate(&history)?;
    Ok(history)
}

fn load(path: &Path) -> io::Result<LocalAffinityHistory> {
    #[cfg(feature = "gpui-ui")]
    profile::local(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(info) if !info.file_type().is_file() => return Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let file = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LocalAffinityHistory::default()),
        file => file?,
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    decode(&bytes)
}

fn save(path: &Path, history: &LocalAffinityHistory) -> io::Result<()> {
    save_if(path, history, || true)
}

fn save_if(
    path: &Path,
    history: &LocalAffinityHistory,
    allowed: impl Fn() -> bool,
) -> io::Result<()> {
    #[cfg(feature = "gpui-ui")]
    profile::local(path)?;
    validate(history)?;
    let bytes = serde_json::to_vec(history)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(&bytes)?;
    pending.as_file().sync_all()?;
    if !allowed() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    pending.persist(path).map_err(|e| e.error)?;
    Ok(())
}

// An inactive window must never repopulate history cleared by another one.
// No file or lock is created for a new user until they explicitly opt in.
fn acquire(path: &Path) -> io::Result<File> {
    #[cfg(feature = "gpui-ui")]
    profile::local(&path.with_extension("lock"))?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.try_lock()?;
    Ok(lock)
}

pub(crate) enum Request {
    Observe {
        mix: Mix,
        at: u64,
        bpm: Option<f32>,
        baseline: bool,
    },
    End(u64),
    Rank(u64, Vec<AssetProfile>, SuggestionContext),
    Enable(bool),
    Prefer(u64, Option<Feedback>, u64),
    Clear,
    #[cfg(feature = "gpui-ui")]
    Snapshot(SyncSender<Option<LocalAffinityHistory>>),
    #[cfg(feature = "gpui-ui")]
    Import(Box<vault::Import>),
    Shutdown,
}

pub(crate) enum Reply {
    Ready {
        enabled: bool,
        count: usize,
        has_edits: bool,
        feedback: Vec<(u64, Feedback)>,
    },
    Failed,
    InUse,
    Count(usize),
    #[cfg(feature = "gpui-ui")]
    Refreshed {
        count: usize,
        has_edits: bool,
        feedback: Vec<(u64, Feedback)>,
    },
    Ranked(u64, Vec<Recommendation>),
}

fn preferences(h: &LocalAffinityHistory) -> Vec<(u64, Feedback)> {
    h.feedback_entries()
        .filter_map(|(id, v)| Some((u64::from_str_radix(id, 16).ok()?, v)))
        .collect()
}

fn ready(h: &LocalAffinityHistory) -> Reply {
    Reply::Ready {
        enabled: h.enabled,
        count: h.event_count(),
        has_edits: !h.edits.is_empty(),
        feedback: preferences(h),
    }
}

pub(crate) struct Worker {
    tx: SyncSender<Request>,
    pub replies: Receiver<Reply>,
    stopped: Option<Receiver<()>>,
}

impl Worker {
    pub fn request(&self, request: Request) -> bool {
        self.tx.try_send(request).is_ok()
    }

    #[cfg(all(test, feature = "gpui-ui"))]
    pub(crate) fn paused() -> (Self, Receiver<Request>, mpsc::Sender<Reply>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let (reply, replies) = mpsc::channel();
        (
            Self {
                tx,
                replies,
                stopped: None,
            },
            rx,
            reply,
        )
    }

    #[cfg(test)]
    pub fn spawn(path: PathBuf) -> io::Result<Self> {
        Self::start(path, None)
    }

    pub fn start(path: PathBuf, previous: Option<PathBuf>) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(32);
        let (reply, replies) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        std::thread::Builder::new()
            .name("vj-local-assist".into())
            .spawn(move || {
                #[cfg(feature = "gpui-ui")]
                if let Some(old) = previous {
                    profile::import_once(&path, &old);
                }
                #[cfg(not(feature = "gpui-ui"))]
                let _ = previous;
                run(&path, rx, reply);
                let _ = stop.send(());
            })?;
        Ok(Self {
            tx,
            replies,
            stopped: Some(stopped),
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Only on view teardown. A stalled profile volume must not hang Quit.
        if let Some(done) = self.stopped.take() {
            let until = Instant::now() + Duration::from_millis(150);
            loop {
                match self.tx.try_send(Request::Shutdown) {
                    Ok(()) => {
                        let _ = done.recv_timeout(until.saturating_duration_since(Instant::now()));
                        break;
                    }
                    Err(mpsc::TrySendError::Full(_)) if Instant::now() < until => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

fn run(path: &Path, rx: Receiver<Request>, reply: mpsc::Sender<Reply>) {
    let mut owner = None;
    let mut tracker = Tracker::default();
    let mut stamp: Option<(u64, Instant)> = None;
    let mut dirty: Option<Instant> = None;
    let mut failed = false;
    let mut history = match load(path) {
        Ok(h) => h,
        Err(_) => {
            // Leave malformed files untouched until an explicit Clear.
            failed = true;
            LocalAffinityHistory::default()
        }
    };
    let mut in_use = false;
    if history.enabled {
        match acquire(path) {
            Ok(lock) => {
                owner = Some(lock);
                match load(path) {
                    Ok(h) => history = h,
                    Err(_) => {
                        failed = true;
                        history.enabled = false;
                    }
                }
            }
            Err(_) => {
                history.enabled = false;
                in_use = true;
            }
        }
    }
    if !history.enabled {
        owner = None;
    }
    let _ = reply.send(if failed {
        Reply::Failed
    } else if in_use {
        Reply::InUse
    } else {
        ready(&history)
    });
    let finish_at = |stamp: Option<(u64, Instant)>| {
        stamp.map_or(0, |(at, t)| {
            at.saturating_add(t.elapsed().as_millis() as u64)
        })
    };
    loop {
        let message = if let Some(deadline) = dirty {
            if deadline <= Instant::now() {
                dirty = None;
                if save(path, &history).is_err() {
                    failed = true;
                    history.enabled = false;
                    tracker.reset();
                    let _ = reply.send(Reply::Failed);
                }
                continue;
            }
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => Request::Shutdown,
                Ok(message) => message,
            }
        } else {
            rx.recv().unwrap_or(Request::Shutdown)
        };
        let result = match message {
            Request::Observe {
                mix,
                at,
                bpm,
                baseline,
            } => {
                if !history.enabled || failed {
                    continue;
                }
                if baseline {
                    tracker.reset();
                }
                stamp = Some((at, Instant::now()));
                let ids = mix.map(|v| v.map(key));
                if !tracker.observe(&mut history, ids, at, bpm) {
                    continue;
                }
                dirty.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
                Reply::Count(history.event_count())
            }
            Request::End(at) => {
                stamp = None;
                if !tracker.finish(&mut history, at) {
                    continue;
                }
                dirty.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
                Reply::Count(history.event_count())
            }
            Request::Rank(serial, candidates, ctx) => Reply::Ranked(
                serial,
                // Files displays three rows. The live preview button rotates
                // through all ranked alternatives on its single visible row.
                SmartAssist.recommend(
                    &candidates,
                    &ctx,
                    &history,
                    usize::from(crate::workspace::DECK_COLUMNS),
                ),
            ),
            #[cfg(feature = "gpui-ui")]
            Request::Snapshot(to) => {
                let _ = to.try_send(
                    (history.enabled && !failed && owner.is_some()).then(|| history.clone()),
                );
                continue;
            }
            #[cfg(feature = "gpui-ui")]
            Request::Import(transfer) => {
                if !transfer.apply(path, &mut history) {
                    continue;
                }
                dirty = None;
                Reply::Refreshed {
                    count: history.event_count(),
                    has_edits: !history.edits.is_empty(),
                    feedback: preferences(&history),
                }
            }
            Request::Shutdown => {
                if (tracker.finish(&mut history, finish_at(stamp)) || dirty.is_some())
                    && owner.is_some()
                    && !failed
                {
                    let _ = save(path, &history);
                }
                break;
            }
            control => {
                if failed && !matches!(control, Request::Clear) {
                    let _ = reply.send(Reply::Failed);
                    continue;
                }
                if owner.is_none() {
                    let Ok(lock) = acquire(path) else {
                        let _ = reply.send(Reply::InUse);
                        continue;
                    };
                    owner = Some(lock);
                    if !matches!(control, Request::Clear) {
                        let Ok(latest) = load(path) else {
                            failed = true;
                            let _ = reply.send(Reply::Failed);
                            continue;
                        };
                        history = latest;
                    }
                }
                match control {
                    Request::Enable(value) => {
                        tracker.reset();
                        stamp = None;
                        history.enabled = value;
                    }
                    Request::Clear => {
                        tracker.reset();
                        stamp = None;
                        history.clear();
                    }
                    Request::Prefer(id, value, at) => {
                        if !history.enabled || !history.set_preference(&key(id), value, at) {
                            let _ = reply.send(ready(&history));
                            continue;
                        }
                    }
                    _ => unreachable!(),
                }
                dirty = None;
                if save(path, &history).is_err() {
                    failed = true;
                    tracker.reset();
                    history.enabled = false;
                    Reply::Failed
                } else {
                    failed = false;
                    if !history.enabled {
                        owner = None;
                    }
                    ready(&history)
                }
            }
        };
        let _ = reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smart_assist::{AssetKind, RecommendationReason};

    #[test]
    fn launches_are_counted_once_and_transitions_are_directional() {
        let a = [Some(1), Some(2), Some(2), None];
        let b = [Some(3), Some(2), None, None];
        let mut h = LocalAffinityHistory::default();
        let mut tracker = Tracker::default();
        let mut record = |h: &mut LocalAffinityHistory, m: Mix, at| {
            tracker.observe(h, m.map(|v| v.map(key)), at, None)
        };
        assert!(!record(&mut h, a, 1));
        h.enabled = true;
        assert!(!record(&mut h, [None; 4], 2));
        assert!(record(&mut h, a, 2_000));
        assert!(!record(&mut h, a, 3_000));
        assert!(record(&mut h, b, 25_000));
        assert_eq!(h.event_count(), 3);
        let reasons = |anchor, id| {
            SmartAssist
                .recommend(
                    &[AssetProfile {
                        id: key(id),
                        label: String::new(),
                        kind: AssetKind::Video,
                        bpm: None,
                        moods: vec![],
                        dominant_color: None,
                        duration_seconds: None,
                    }],
                    &SuggestionContext {
                        anchor_asset_ids: vec![key(anchor)],
                        ..Default::default()
                    },
                    &h,
                    1,
                )
                .remove(0)
                .reasons
        };
        let paired = |anchor| RecommendationReason::OftenPaired {
            anchor_asset_id: key(anchor),
            shared_scenes: 1,
        };
        let after = |anchor| RecommendationReason::Followed {
            anchor_asset_id: key(anchor),
            times: 1,
        };
        assert!(reasons(1, 2).contains(&paired(1)));
        assert!(reasons(2, 1).contains(&paired(2)));
        assert!(reasons(3, 2).contains(&paired(3)));
        assert!(reasons(1, 3).contains(&after(1)));
        assert!(!reasons(3, 1).contains(&after(3)));
    }

    #[test]
    fn worker_is_opt_in_and_clear_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("affinity.json");
        let worker = Worker::spawn(path.clone()).unwrap();
        let reply = || worker.replies.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            reply(),
            Reply::Ready {
                enabled: false,
                count: 0,
                ..
            }
        ));
        assert!(!path.exists());
        assert!(worker.request(Request::Enable(true)));
        assert!(matches!(
            reply(),
            Reply::Ready {
                enabled: true,
                count: 0,
                ..
            }
        ));
        let id = crate::smart_assist::materials::material_id(Some("private.mp4"), None);
        assert!(worker.request(Request::Observe {
            mix: [None; 4],
            at: 1,
            bpm: None,
            baseline: true
        }));
        assert!(worker.request(Request::Observe {
            mix: [id, None, None, None],
            at: 1000,
            bpm: Some(128.),
            baseline: false
        }));
        assert!(worker.request(Request::End(20_000)));
        assert!(matches!(reply(), Reply::Count(1)));
        assert!(matches!(reply(), Reply::Count(1)));
        assert!(worker.request(Request::Rank(9, vec![], SuggestionContext::default())));
        assert!(matches!(reply(), Reply::Ranked(9, rows) if rows.is_empty()));
        assert!(worker.request(Request::Enable(false)));
        assert!(matches!(
            reply(),
            Reply::Ready {
                enabled: false,
                count: 1,
                ..
            }
        ));
        let stored = load(&path).unwrap();
        assert_eq!(stored.event_count(), 1);
        assert_eq!(
            (
                stored.events[0].bpm,
                stored.events[0].dwell,
                stored.events[0].layer
            ),
            (128, 15, 1)
        );
        assert!(!std::fs::read_to_string(&path).unwrap().contains("private"));
        assert!(worker.request(Request::Clear));
        assert!(matches!(
            reply(),
            Reply::Ready {
                enabled: false,
                count: 0,
                ..
            }
        ));
        assert_eq!(load(&path).unwrap(), LocalAffinityHistory::default());
    }

    #[test]
    fn oversized_corrupt_or_plain_text_ids_do_not_enable_learning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("affinity.json");
        for bad in [
            vec![b' '; (MAX_BYTES + 1) as usize],
            b"{".to_vec(),
            br#"{"enabled":true,"events":[{"asset_id":"home.mov","at_ms":10}]}"#.to_vec(),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(load(&path).is_err());
        }
    }

    fn recv(worker: &Worker) -> Reply {
        worker.replies.recv_timeout(Duration::from_secs(3)).unwrap()
    }

    #[test]
    fn second_window_never_represents_or_rewrites_the_first_windows_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("affinity.json");
        let first = Worker::spawn(path.clone()).unwrap();
        assert!(matches!(recv(&first), Reply::Ready { enabled: false, .. }));
        assert!(!path.with_extension("lock").exists());
        assert!(first.request(Request::Enable(true)));
        assert!(matches!(recv(&first), Reply::Ready { enabled: true, .. }));
        assert!(first.request(Request::Prefer(9, Some(Feedback::Favourite), 60)));
        assert!(
            matches!(recv(&first), Reply::Ready { feedback, .. } if feedback == [(9,Feedback::Favourite)])
        );
        let second = Worker::spawn(path.clone()).unwrap();
        assert!(matches!(recv(&second), Reply::InUse));
        assert!(second.request(Request::Clear));
        assert!(matches!(recv(&second), Reply::InUse));
        assert!(first.request(Request::Enable(false)));
        assert!(matches!(recv(&first), Reply::Ready { enabled: false, .. }));
        assert!(second.request(Request::Enable(true)));
        assert!(
            matches!(recv(&second), Reply::Ready { enabled: true, feedback, .. } if feedback.len()==1)
        );
        assert!(second.request(Request::Clear));
        assert!(
            matches!(recv(&second), Reply::Ready { enabled: true, feedback, has_edits: false, .. } if feedback.is_empty())
        );
        drop(first);
        drop(second);
        assert_eq!(load(&path).unwrap(), LocalAffinityHistory::new_enabled());
    }

    #[test]
    fn malformed_history_is_not_truncated_until_clear() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("affinity.json");
        std::fs::write(&path, b"{oops").unwrap();
        let w = Worker::spawn(path.clone()).unwrap();
        assert!(matches!(recv(&w), Reply::Failed));
        assert!(w.request(Request::Enable(true)));
        assert!(matches!(recv(&w), Reply::Failed));
        assert_eq!(std::fs::read(&path).unwrap(), b"{oops");
        assert!(w.request(Request::Clear));
        assert!(matches!(recv(&w), Reply::Ready { enabled: false, .. }));
        assert_eq!(load(&path).unwrap(), LocalAffinityHistory::default());
    }

    #[test]
    fn bounded_edits_protect_favourites_and_remember_undo() {
        let mut h = LocalAffinityHistory::new_enabled();
        assert!(h.set_preference(&key(1), Some(Feedback::Favourite), 4));
        for i in 2..650 {
            assert!(h.set_preference(&key(i), Some(Feedback::Less), i));
            assert!(h.set_preference(&key(i), None, i));
        }
        assert_eq!(h.edits.len(), super::super::MAX_EDITS);
        assert_eq!(h.feedback_count(), 1);
        assert!(h.edits.contains(&(key(1), 4)));
        assert!(h.edits.contains(&(key(649), 650)));
        assert!(decode(&serde_json::to_vec(&h).unwrap()).is_ok());
        h.edits.push((key(1), 2));
        assert!(decode(&serde_json::to_vec(&h).unwrap()).is_err());
        h.clear();
        assert!(h.edits.is_empty());
    }
}
