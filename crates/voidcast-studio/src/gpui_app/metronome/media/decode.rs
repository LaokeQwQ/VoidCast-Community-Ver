//! Fixed-size local soundtrack pages. No capture-device names, user filters
//! or output endpoints enter FFmpeg. Even four looped videos open at most two
//! decoders at once. Cancelling a page never waits on the UI or mixer.
use super::mix::{BLOCK, RATE, SECONDS};
#[cfg(windows)]
use crate::gpui_app::capture_input::audio::Process;
use crate::smart_assist::portable;
use std::{
    fs::Metadata,
    io::Read,
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = BLOCK * 4;
static JOBS: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        JOBS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(target_os = "macos")]
struct Process {
    child: std::process::Child,
    reaped: bool,
}
#[cfg(target_os = "macos")]
impl Process {
    fn supervised(cmd: &mut std::process::Command) -> Option<Self> {
        use std::os::unix::process::CommandExt;
        Some(Self {
            child: cmd.process_group(0).spawn().ok()?,
            reaped: false,
        })
    }
}
#[cfg(target_os = "macos")]
impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            let pid = self.child.id() as libc::pid_t;
            if pid > 1 {
                // SAFETY: this unreaped child leads our private process group.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) struct Page {
    pub index: usize,
    pub pcm: Vec<u8>,
    pub file: Metadata,
}

fn read(path: &Path, index: usize, cancel: &AtomicBool) -> Option<Page> {
    decode_at(path, index, None, cancel)
}

// A separate entry point, not a new source type for Program's video lanes.
// Seek from the operator's exact cursor; the decoded bytes never touch disk.
pub(super) fn excerpt(path: &Path, ms: u32, cancel: &AtomicBool) -> Option<Vec<u8>> {
    let name = path.file_name()?.to_str()?;
    if crate::file_browser::conversion_artifact(path)
        || name.split('.').any(|part| part.eq_ignore_ascii_case("partial"))
    {
        return None;
    }
    decode_at(path, 0, Some(ms), cancel).map(|p| p.pcm)
}

fn decode_at(
    path: &Path, index: usize, start_ms: Option<u32>, cancel: &AtomicBool,
) -> Option<Page> {
    let deadline = Instant::now() + Duration::from_secs(if start_ms.is_some() { 3 } else { 5 });
    let stopped = || cancel.load(Ordering::Acquire) || Instant::now() >= deadline;
    let open = || match start_ms {
        None => portable::open_local_media(path, &stopped),
        Some(_) => portable::open_local_groove(path, &stopped),
    };
    let file = open()?;
    let before = file.metadata().ok()?;
    if stopped() || !before.is_file() || before.len() == 0 {
        return None;
    }
    #[cfg(windows)]
    let (source, input) = {
        let name = path.to_str()?;
        (
            Path::new(name.strip_prefix(r"\\?\").unwrap_or(name)),
            Stdio::null(),
        )
    };
    #[cfg(target_os = "macos")]
    let (source, input) = (Path::new("/dev/fd/0"), Stdio::from(file.try_clone().ok()?));
    let mut cmd = voidcast_native::media::ffmpeg_command();
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-max_alloc",
        "67108864",
        "-probesize",
        "5000000",
        "-analyzeduration",
        "2000000",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        if start_ms.is_some() {
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,ogg,wav,mp3,flac,aac,aiff"
        } else {
            "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,flv,asf,mxf,mpeg,mpegts,ogg"
        },
    ])
    .arg("-ss")
    .arg(match start_ms {
        Some(ms) => format!("{}.{:03}", ms / 1000, ms % 1000),
        None => (index.checked_mul(SECONDS)?).to_string(),
    })
    .arg("-i")
    .arg(source)
    .args([
        "-map",
        "0:a:0",
        "-vn",
        "-sn",
        "-dn",
        "-t",
        &SECONDS.to_string(),
        "-af",
        "aresample=48000:async=1:first_pts=0",
        "-ac",
        "2",
        "-ar",
        &RATE.to_string(),
        "-c:a",
        "pcm_s16le",
        "-f",
        "s16le",
        "pipe:1",
    ])
    .env_remove("FFREPORT")
    .stdin(input)
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let mut job = Process::supervised(&mut cmd)?;
    let stdout = job.child.stdout.take()?;
    let pcm = thread::scope(|scope| {
        // Own the process inside this scope: dropping it unblocks a pipe read
        // before the scope joins the reader on a cancellation or timeout.
        let mut job = job;
        let reader = thread::Builder::new()
            .name("media-pcm".into())
            .spawn_scoped(scope, move || {
                let mut data = Vec::with_capacity(LIMIT + 1);
                stdout
                    .take((LIMIT + 1) as u64)
                    .read_to_end(&mut data)
                    .ok()?;
                Some(data)
            })
            .ok()?;
        while !stopped() {
            if reader.is_finished() {
                if let Some(status) = job.child.try_wait().ok()? {
                    #[cfg(target_os = "macos")]
                    {
                        job.reaped = true;
                    }
                    if !status.success() {
                        return None;
                    }
                    return reader.join().ok()?;
                }
            }
            thread::sleep(Duration::from_millis(8));
        }
        None
    })?;
    // A valid but shorter soundtrack can end before the video. A successful
    // empty page is silence, not a decoder failure that mutes the next loop.
    // A missing stream still fails the mandatory -map 0:a:0 above.
    if stopped() || pcm.len() % 4 != 0 || pcm.len() > LIMIT {
        return None;
    }
    let after = open()?
        .metadata()
        .ok()?;
    portable::same(&before, &after).then_some(Page {
        index,
        pcm,
        file: after,
    })
}

pub(super) struct Job {
    pub index: usize,
    rx: Receiver<Option<Page>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Job {
    pub fn start(path: Arc<str>, index: usize) -> Option<Self> {
        JOBS.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < 2).then_some(n + 1)
        })
        .ok()?;
        let permit = Permit;
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        // A thread creation failure drops the sender and resolves as an
        // unavailable file, rather than retrying at audio packet frequency.
        let _ = thread::Builder::new()
            .name("media-read".into())
            .spawn(move || {
                let _permit = permit;
                let _ = tx.send(read(Path::new(path.as_ref()), index, &flag));
            });
        Some(Self { index, rx, cancel })
    }

    pub fn poll(&self) -> Result<Option<Page>, ()> {
        match self.rx.try_recv() {
            Ok(Some(page)) => Ok(Some(page)),
            Err(TryRecvError::Empty) => Ok(None),
            _ => Err(()),
        }
    }
}
