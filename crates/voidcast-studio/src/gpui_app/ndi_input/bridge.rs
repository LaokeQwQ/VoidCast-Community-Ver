//! The operator thread only exchanges a latest-frame slot and a stop signal.
//! The helper may wedge in a driver or midway through a frame; a supervisor
//! outside GPUI closes stdin and, if necessary, kills and reaps the child.
use super::super::ndi_rate::Counter;
use super::wire::{Directory, Frame, Issue, Source};
use std::{
    net::Ipv4Addr,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

type Finished = Result<Directory, Issue>;

// The UI deliberately skips frames. Measure transport gaps between
// producer arrivals instead of timing how often the UI happened to paint.
#[derive(Default)]
struct Latest {
    frame: Option<Frame>,
    rate: Counter<[u32; 2]>,
    longest_gap: Duration,
}

#[derive(Default)]
pub(super) struct Mailbox {
    #[cfg(target_os = "macos")]
    waiting_for_network: std::sync::atomic::AtomicBool,
    next: Mutex<Latest>,
    spare: Mutex<Option<Vec<u8>>>,
}
impl Mailbox {
    fn publish(&self, frame: Frame) -> Result<(), Issue> {
        let old = {
            let mut slot = self.next.lock().map_err(|_| Issue::Lost)?;
            // Count every completed pipe read before it can displace another
            // frame. Never infer input fps from the UI or retained picture.
            let gap = slot
                .rate
                .record(frame.arrived, frame.size, super::FRESH, 0.25);
            slot.longest_gap = slot.longest_gap.max(gap);
            slot.frame.replace(frame)
        };
        if let Some(frame) = old {
            self.recycle(frame);
        }
        Ok(())
    }
    fn buffer(&self) -> Vec<u8> {
        self.spare
            .try_lock()
            .ok()
            .and_then(|mut s| s.take())
            .unwrap_or_default()
    }
    fn recycle(&self, frame: Frame) {
        if let Ok(pixels) = Arc::try_unwrap(frame.pixels) {
            if let Ok(mut spare) = self.spare.try_lock() {
                let retired = spare.replace(pixels);
                drop(spare);
                // Free the displaced allocation without blocking buffer reuse.
                drop(retired);
            }
        }
    }
    fn take(&self) -> Option<(Frame, Duration)> {
        let mut slot = self.next.try_lock().ok()?;
        let frame = slot.frame.take()?;
        Some((frame, std::mem::take(&mut slot.longest_gap)))
    }
}

#[derive(Clone)]
struct Cancel(SyncSender<()>);
impl Drop for Cancel {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

fn command(ip: Ipv4Addr, id: Option<&str>, config: &std::path::Path) -> Result<Command, Issue> {
    let mut cmd = crate::network::helper().map_err(|_| Issue::Start)?;
    cmd.env("NDI_CONFIG_DIR", config)
        .arg("--ndi-ip")
        .arg(ip.to_string())
        .arg("--config-dir")
        .arg(config);
    if let Some(id) = id {
        cmd.arg("--receive-ndi").arg("--source-id").arg(id);
    } else {
        cmd.arg("--list-ndi");
    }
    Ok(cmd)
}

fn close(child: &mut Child) -> bool {
    drop(child.stdin.take());
    for _ in 0..50 {
        match child.try_wait() {
            Ok(Some(exit)) => return exit.success(),
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

fn run(
    mut cmd: Command,
    receive: bool,
    feed: &Arc<Mailbox>,
    done: Cancel,
    stop: Receiver<()>,
) -> Finished {
    if stop.try_recv().is_ok() {
        return Err(Issue::Start);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Issue::Start)?;
    let stdout = child.stdout.take();
    let producer = feed.clone();
    let reader = thread::Builder::new()
        .name("ndi-input-read".into())
        .spawn(move || {
            // Signal the supervisor even on malformed input or a reader panic.
            let _done = done;
            let mut stdout = stdout.ok_or(Issue::Start)?;
            if !receive {
                return Directory::read(stdout);
            }
            loop {
                let frame = Frame::read(&mut stdout, producer.buffer())?;
                producer.publish(frame)?;
            }
        });
    // A failed spawn drops the closure, which also releases the stop gate.
    let _ = stop.recv();
    let success = close(&mut child);
    let list = reader
        .map_err(|_| Issue::Start)?
        .join()
        .map_err(|_| Issue::Lost)??;
    if success {
        Ok(list)
    } else {
        Err(Issue::Start)
    }
}

pub(super) struct Worker {
    pub receive: bool,
    pub epoch: u64,
    pub started: Instant,
    feed: Arc<Mailbox>,
    finished: Receiver<Finished>,
    _stop: Cancel,
}

impl Worker {
    // A local instance token only: never expose the sender name or address.
    fn next_epoch() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    pub fn start(ip: Ipv4Addr, source: Option<&Source>) -> Result<Self, Issue> {
        let id = source.map(|s| s.id.clone());
        Self::spawn(ip, id.is_some(), move |ip| {
            command(
                ip,
                id.as_deref(),
                &crate::preferences::studio_dir().join("ndi"),
            )
        })
    }

    #[cfg(target_os = "macos")]
    pub fn waiting_for_network(&self) -> bool {
        self.feed
            .waiting_for_network
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn spawn(
        ip: Ipv4Addr,
        receive: bool,
        setup: impl FnOnce(Ipv4Addr) -> Result<Command, Issue> + Send + 'static,
    ) -> Result<Self, Issue> {
        let feed = Arc::<Mailbox>::default();
        let shared = feed.clone();
        let (tx, finished) = mpsc::sync_channel(1);
        let (cancelled, stop) = mpsc::sync_channel(1);
        let cancel = Cancel(cancelled);
        let done = cancel.clone();
        thread::Builder::new()
            .name("ndi-input-supervisor".into())
            .spawn(move || {
                let result = setup(ip).and_then(|cmd| {
                    #[cfg(target_os = "macos")]
                    let request = {
                        if stop.try_recv().is_ok() {
                            return Err(Issue::Start);
                        }
                        let request = super::access_mac::Request::begin(ip, receive);
                        if let Some(probe) = &request {
                            probe.wait(&stop, &shared.waiting_for_network)?;
                        }
                        request
                    };
                    let result = run(cmd, receive, &shared, done, stop);
                    #[cfg(target_os = "macos")]
                    if let Some(probe) = request {
                        return probe.finish(result);
                    }
                    result
                });
                let _ = tx.send(result);
            })
            .map_err(|_| Issue::Start)?;
        Ok(Self {
            receive,
            epoch: Self::next_epoch(),
            started: Instant::now(),
            feed,
            finished,
            _stop: cancel,
        })
    }

    // Prevent unbounded overlapping helper starts during repeated stop/refresh.
    pub fn retire(self) -> Weak<Mailbox> {
        Arc::downgrade(&self.feed)
    }

    pub fn done(&self) -> Option<Finished> {
        match self.finished.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(Issue::Lost)),
        }
    }
    pub fn measured_input(&self) -> Option<([u32; 2], f64)> {
        let slot = self.feed.next.try_lock().ok()?;
        slot.rate.read(Instant::now(), super::FRESH)
    }
    pub fn take(&self) -> Option<Frame> {
        self.feed.take().map(|(frame, _)| frame)
    }
    pub fn take_with_gap(&self) -> Option<(Frame, Duration)> {
        self.feed.take()
    }
    pub fn recycle(&self, frame: Frame) {
        self.feed.recycle(frame);
    }

    #[cfg(test)]
    pub fn fixture(receive: bool) -> (Self, SyncSender<Finished>) {
        let (tx, finished) = mpsc::sync_channel(1);
        let (cancelled, _) = mpsc::sync_channel(1);
        (
            Self {
                receive,
                epoch: Self::next_epoch(),
                started: Instant::now(),
                feed: Arc::default(),
                finished,
                _stop: Cancel(cancelled),
            },
            tx,
        )
    }
    #[cfg(test)]
    pub fn publish(&self, frame: Frame) {
        self.feed.publish(frame).unwrap();
    }
}

/// Explicit support diagnostic from the installed app, never on startup.
/// Exercise the F8 worker with a disposable profile. No addresses, IDs or
/// device names leave the process. Never open a receiver or a sender.
#[cfg(target_os = "macos")]
pub(crate) fn check_discovery() -> bool {
    let result = (|| {
        let dir = tempfile::tempdir().map_err(|_| Issue::Start)?;
        let config = dir.path().to_owned();
        let worker = Worker::spawn(Ipv4Addr::UNSPECIFIED, false, move |ip| {
            command(ip, None, &config)
        })?;
        worker
            .finished
            .recv_timeout(super::START_TIMEOUT)
            .map_err(|_| Issue::Timeout)?
    })();
    match result {
        Ok(dir) if dir.sources.is_empty() => {
            eprintln!("ndi discovery: empty (check Local Network access, interface and sender)");
            false
        }
        Ok(dir) => {
            println!("ndi discovery: {} sources", dir.sources.len());
            true
        }
        Err(issue) => {
            eprintln!("ndi discovery: {issue:?}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latest_frame_wins_and_only_exclusive_buffers_are_reused() {
        let (worker, _) = Worker::fixture(true);
        let frame = |b| Frame {
            size: [64, 64],
            pixels: Arc::new(vec![b; 64 * 64 * 4]),
            arrived: Instant::now(),
        };
        worker.publish(frame(1));
        worker.publish(frame(2));
        let latest = worker.take().unwrap();
        assert_eq!(latest.pixels[0], 2);
        assert!(worker.take().is_none());
        assert_eq!(worker.feed.buffer()[0], 1);
        let retained = latest.clone();
        worker.recycle(latest);
        assert!(worker.feed.buffer().is_empty());
        assert_eq!(retained.pixels[0], 2);
        let held = worker.feed.next.lock().unwrap();
        assert!(worker.take().is_none());
        assert!(worker.measured_input().is_none());
        drop(held);
        assert_eq!(worker.retire().strong_count(), 0);
    }
    #[test]
    fn recycling_replaces_one_spare_without_copying_or_waiting() {
        let feed = Mailbox::default();
        let frame = |byte| Frame {
            size: [64, 64],
            pixels: Arc::new(vec![byte; 64 * 64 * 4]),
            arrived: Instant::now(),
        };
        feed.recycle(frame(1));
        let next = frame(2);
        let allocation = next.pixels.as_ptr();
        feed.recycle(next);
        let held = feed.spare.lock().unwrap();
        feed.recycle(frame(3)); // A busy spare is not a second queue.
        drop(held);
        let pixels = feed.buffer();
        assert_eq!(pixels.as_ptr(), allocation);
        assert_eq!(pixels[0], 2);
        assert!(feed.buffer().is_empty());
    }

    #[test]
    fn missing_helper_returns_failure_and_releases_slot() {
        let worker = Worker::spawn(Ipv4Addr::UNSPECIFIED, false, |_| Err(Issue::Start)).unwrap();
        assert_eq!(
            worker
                .finished
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap_err(),
            Issue::Start
        );
        let retiring = worker.retire();
        let deadline = Instant::now() + Duration::from_secs(1);
        while retiring.strong_count() != 0 {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }
}
