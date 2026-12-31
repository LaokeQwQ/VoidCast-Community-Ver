//! One lazy worker serves the whole desk. Paging through a show only looks up
//! cached previews. The five shipped practice images can seed their own posters.
use super::{poster_cache as disk, Key, LocalMediaPlayer, Pixels};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TryRecvError},
    Arc,
};
use std::time::{Duration, Instant};

const BREATHER: Duration = Duration::from_millis(350);

fn built_in_image(root: &Path, file: &Path) -> bool {
    let Ok(relative) = file.strip_prefix(root) else {
        return false;
    };
    [
        "assets/samples/stage_monolith_still.png",
        "assets/samples/stage_kinetic_loop.gif",
        "Lessons/随拍光球/media/pool.png",
        "Lessons/随拍光球/media/coral.png",
        "Lessons/随拍光球/media/cyan.png",
    ]
    .iter()
    .any(|name| relative == Path::new(name))
}

fn shipped_sample(file: &Path) -> bool {
    static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let Some(root) = ROOT.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let root = exe.parent()?;
        #[cfg(target_os = "macos")]
        if root.file_name()? == "MacOS" {
            return Some(root.parent()?.join("Resources"));
        }
        Some(root.to_owned())
    }) else {
        return false;
    };
    #[cfg(windows)]
    let file = file
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map_or(file, Path::new);
    built_in_image(root, file)
}

#[cfg(test)]
mod tests;

#[derive(Clone)]
enum Work {
    Lookup,
    Generate,
    // A real decoder already supplied frame zero. Never cache a seek position.
    Save(disk::Fingerprint, Pixels, Key),
}

struct Batch {
    path: String,
    keys: Vec<Key>,
    work: Work,
}

struct Running {
    batch: Batch,
    stop: Arc<AtomicBool>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Request {
    path: String,
    work: Work,
    stop: Arc<AtomicBool>,
}

impl Request {
    fn resolve(&self, home: &Path) -> Option<Pixels> {
        let path = Path::new(&self.path);
        let cancelled = || self.stop.load(Ordering::Acquire);
        if cancelled() {
            return None;
        }
        let stamp = disk::fingerprint(path)?;
        if let Work::Save(before, _, _) = &self.work {
            if *before != stamp {
                return None;
            }
        }
        if let Some(hit) = disk::load_at(home, &stamp) {
            return (!cancelled() && disk::fingerprint(path)? == stamp).then_some(hit);
        }
        if cancelled() {
            return None;
        }
        let image = match &self.work {
            Work::Lookup => return None,
            Work::Save(_, image, _) => image.clone(),
            Work::Generate => LocalMediaPlayer::first_frame_thumbnail(path, &self.stop)?,
        };
        if cancelled() || disk::fingerprint(path)? != stamp {
            return None;
        }
        // Even if the cache directory is read-only, the pad is still usable.
        let _ = disk::store_at(home, &stamp, &image);
        Some(image)
    }
}

struct Worker {
    send: SyncSender<Request>,
    results: Receiver<Option<Pixels>>,
}

impl Worker {
    fn start(home: PathBuf) -> Option<Self> {
        let (send, requests) = mpsc::sync_channel::<Request>(1);
        let (publish, results) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("media-posters".into())
            .spawn(move || {
                while let Ok(request) = requests.recv() {
                    let output =
                        std::panic::catch_unwind(|| request.resolve(&home)).unwrap_or_default();
                    if publish.send(output).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { send, results })
    }
}

#[derive(Default)]
pub(super) struct Queue {
    // No more than one target per bound pad. Duplicate paths share a decode.
    pending: VecDeque<Batch>,
    // A duplicated source can fill an entire deck. Spread atlas uploads
    // across paints instead of copying dozens of identical images at once.
    publish: VecDeque<(Key, Pixels)>,
    running: Option<Running>,
    worker: Option<Worker>,
    next_decode: Option<Instant>,
    #[cfg(test)]
    pub(super) test_home: Option<PathBuf>,
}

impl Queue {
    pub(super) fn clear(&mut self) {
        self.pending.clear();
        self.publish.clear();
        self.next_decode = None;
        if let Some(run) = &mut self.running {
            // Keep the lane occupied until even a cancelled decoder has exited.
            run.stop.store(true, Ordering::Release);
            run.batch.keys.clear();
        }
    }

    pub(super) fn forget(&mut self, key: Key) {
        self.publish.retain(|&(target, _)| target != key);
        self.pending.retain_mut(|batch| {
            batch.keys.retain(|&other| other != key);
            !batch.keys.is_empty()
        });
        if let Some(run) = &mut self.running {
            run.batch.keys.retain(|&other| other != key);
            if run.batch.keys.is_empty() {
                run.stop.store(true, Ordering::Release);
            }
        }
    }

    pub(super) fn lookup(&mut self, key: Key, path: &str) {
        if shipped_sample(path.as_ref()) {
            self.generate(key, path);
        } else {
            self.enqueue(key, path, Work::Lookup);
        }
    }

    pub(super) fn generate(&mut self, key: Key, path: &str) {
        self.next_decode = Some(Instant::now() + BREATHER);
        self.enqueue(key, path, Work::Generate);
    }

    pub(super) fn save(&mut self, key: Key, path: &str, stamp: disk::Fingerprint, pixels: Pixels) {
        self.enqueue(key, path, Work::Save(stamp, pixels, key));
    }

    fn enqueue(&mut self, key: Key, path: &str, work: Work) {
        self.forget(key);
        // A running batch may already have published a reply for the previous
        // contents of this path. Only coalesce requests that have not started.
        if let Some(batch) = self.pending.iter_mut().find(|batch| batch.path == path) {
            batch.keys.push(key);
            if matches!(batch.work, Work::Lookup) || matches!(work, Work::Save(..)) {
                batch.work = work;
            }
        } else {
            self.pending.push_back(Batch {
                path: path.to_owned(),
                keys: vec![key],
                work,
            });
        }
    }

    pub(super) fn reading(&self) -> bool {
        self.running.is_some() || !self.pending.is_empty() || !self.publish.is_empty()
    }

    pub(super) fn generating(&self) -> bool {
        self.running.as_ref().is_some_and(|run| {
            matches!(run.batch.work, Work::Generate) && !run.stop.load(Ordering::Acquire)
        }) || self
            .pending
            .iter()
            .any(|batch| matches!(batch.work, Work::Generate))
    }

    pub(super) fn cancel_generation(&mut self) {
        self.pending
            .retain(|batch| !matches!(batch.work, Work::Generate));
        if let Some(run) = &self.running {
            if matches!(run.batch.work, Work::Generate) {
                run.stop.store(true, Ordering::Release);
            }
        }
    }

    // Process at most one reply per tick. A miss has no effect on errors,
    // metadata, the preview, or the eligibility of a TAKE.
    pub(super) fn tick(&mut self, visible: bool, idle: bool, output: &mut Vec<(Key, Pixels)>) {
        if visible {
            if let Some(ready) = self.publish.pop_front() {
                output.push(ready);
            }
        }
        if let (Some(run), Some(worker)) = (&mut self.running, &self.worker) {
            if !idle
                && matches!(run.batch.work, Work::Generate)
                && !run.stop.swap(true, Ordering::AcqRel)
            {
                let keys = std::mem::take(&mut run.batch.keys);
                self.pending.push_front(Batch {
                    keys,
                    path: run.batch.path.clone(),
                    work: Work::Generate,
                });
                self.next_decode = Some(Instant::now() + BREATHER);
            }
            match worker.results.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.worker = None,
                Ok(Some(image)) if !run.stop.load(Ordering::Acquire) => {
                    for &key in &run.batch.keys {
                        if !matches!(run.batch.work, Work::Save(_, _, owner) if key == owner) {
                            self.publish.push_back((key, image.clone()));
                        }
                    }
                }
                _ => {}
            }
            self.running = None;
        }
        if self.pending.is_empty() || !visible {
            return;
        }
        let now = Instant::now();
        let may_decode = idle && self.next_decode.is_none_or(|at| now >= at);
        let Some(index) = self
            .pending
            .iter()
            .position(|b| !matches!(b.work, Work::Generate) || may_decode)
        else {
            return;
        };
        let batch = self.pending.remove(index).unwrap();
        if self.worker.is_none() {
            #[cfg(test)]
            let Some(home) = self.test_home.clone() else {
                return;
            };
            #[cfg(not(test))]
            let home = crate::preferences::studio_dir();
            self.worker = Worker::start(home);
        }
        let Some(worker) = &self.worker else { return };
        let stop = Arc::new(AtomicBool::new(false));
        let req = Request {
            path: batch.path.clone(),
            work: batch.work.clone(),
            stop: stop.clone(),
        };
        if worker.send.try_send(req).is_ok() {
            if matches!(batch.work, Work::Generate) {
                self.next_decode = Some(now + BREATHER);
            }
            self.running = Some(Running { batch, stop });
        } else {
            self.worker = None;
        }
    }
}
