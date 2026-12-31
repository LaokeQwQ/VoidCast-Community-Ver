//! Explicit, one-shot exchange with a user-selected local sync folder.
//! Never copy media paths, never start a decoder, never perform a network request.
//! Local observations keep running while a provider or volume is slow.
mod merge;
mod storage;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

use super::{decode, save_if, validate, LocalAffinityHistory, Request, Worker, MAX_BYTES};
use crate::smart_assist::portable;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Issue {
    Folder,
    Key,
    Separate,
    Existing,
    Exists,
    Damaged,
    Mismatch,
    Changed,
    Full,
    NoData,
    Busy,
    Local,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    KeyReady,
    Merged {
        plays: usize,
        marks: usize,
        skipped: usize,
    },
}

pub(crate) enum Task {
    Create,
    Select,
    Share(Vec<(u64, PathBuf)>),
}

pub(crate) struct Plan {
    pub task: Task,
    pub folder: PathBuf,
    pub key: PathBuf,
    pub profile: PathBuf,
    pub protected: fn(&Path) -> bool,
}

type ResultTx = SyncSender<Result<Report, Issue>>;

pub(crate) struct Import {
    incoming: LocalAffinityHistory,
    skipped: usize,
    cancelled: Arc<AtomicBool>,
    done: ResultTx,
}

impl Import {
    pub(super) fn apply(self, path: &Path, history: &mut LocalAffinityHistory) -> bool {
        let allowed = || !self.cancelled.load(Ordering::Acquire);
        let mut changed = false;
        let result = (|| {
            if !history.enabled || !allowed() {
                return Err(Issue::Cancelled);
            }
            // A launch or a preference change after the outbound snapshot
            // must survive even if the sync folder took several seconds.
            let merged = merge::combine(history, &self.incoming)?;
            if !allowed() {
                return Err(Issue::Cancelled);
            }
            if &merged != history {
                save_if(path, &merged, allowed).map_err(|_| {
                    if allowed() {
                        Issue::Local
                    } else {
                        Issue::Cancelled
                    }
                })?;
                *history = merged;
                changed = true;
            }
            Ok(Report::Merged {
                plays: history.event_count(),
                marks: history.feedback_count(),
                skipped: self.skipped,
            })
        })();
        let _ = self.done.try_send(result);
        changed
    }
}

pub(crate) struct Flight {
    cancelled: Arc<AtomicBool>,
    result: Receiver<Result<Report, Issue>>,
}

impl Flight {
    pub(crate) fn start(plan: Plan, worker: &Worker) -> Result<Self, Issue> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let queue = worker.tx.clone();
        let (done, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("vj-private-transfer".into())
            .spawn(move || {
                match exchange(plan, &queue, &stop, &done) {
                    Ok(Some(report)) => {
                        let _ = done.try_send(Ok(report));
                    }
                    Ok(None) => {} // the local worker sends the final receipt
                    Err(error) => {
                        let _ = done.try_send(Err(error));
                    }
                }
            })
            .map_err(|_| Issue::Busy)?;
        Ok(Self { cancelled, result })
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn poll(&self) -> Option<Result<Report, Issue>> {
        match self.result.try_recv() {
            Ok(outcome) if !self.cancelled.load(Ordering::Acquire) => Some(outcome),
            Ok(_) => Some(Err(Issue::Cancelled)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Issue::Busy)),
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn exchange(
    plan: Plan,
    queue: &SyncSender<Request>,
    stop: &Arc<AtomicBool>,
    done: &ResultTx,
) -> Result<Option<Report>, Issue> {
    let check = || {
        if stop.load(Ordering::Acquire) {
            Err(Issue::Cancelled)
        } else {
            Ok(())
        }
    };
    check()?;
    let (tx, rx) = mpsc::sync_channel(1);
    queue
        .try_send(Request::Snapshot(tx))
        .map_err(|_| Issue::Busy)?;
    let local = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| Issue::Busy)?
        .ok_or(Issue::Cancelled)?;
    check()?;
    let files = storage::Files::check(&plan)?;
    if matches!(plan.task, Task::Create) {
        files.create_key(stop)?;
        return Ok(Some(Report::KeyReady));
    }
    let key = files.read_key()?;
    let prior = storage::read_blob(&files.store)?;
    let remote = match &prior {
        Some(data) => storage::open(&key, data)?,
        None => LocalAffinityHistory::default(),
    };
    let Task::Share(media) = &plan.task else {
        return Ok(Some(Report::KeyReady));
    };
    check()?;
    let map = portable::build(media, stop).ok_or(Issue::Busy)?;
    let outgoing = merge::project(&local, |id| map.to_portable(id));
    let incoming = merge::project(&remote, |id| map.to_local(id));
    let skipped = (local.event_count() - outgoing.event_count())
        + (local.feedback_count() - outgoing.feedback_count())
        + (remote.event_count() - incoming.event_count())
        + (remote.feedback_count() - incoming.feedback_count());
    if [&outgoing, &incoming]
        .iter()
        .all(|h| h.events.is_empty() && h.feedback.is_empty() && h.edits.is_empty())
    {
        return Err(Issue::NoData);
    }
    // Check both capacities *before* committing either side. Unmatched
    // histories are retained on their own side, not assigned by filename.
    merge::combine(&local, &incoming)?;
    let shared = merge::combine(&outgoing, &remote)?;
    check()?;
    if shared != remote {
        let encrypted = storage::seal(&key, &shared)?;
        storage::publish(&files.store, prior.as_deref(), &encrypted, stop)?;
    } else if storage::read_blob(&files.store)? != prior {
        return Err(Issue::Changed);
    }
    check()?;
    queue
        .try_send(Request::Import(Box::new(Import {
            incoming,
            skipped,
            cancelled: stop.clone(),
            done: done.clone(),
        })))
        .map_err(|_| Issue::Busy)?;
    Ok(None)
}
