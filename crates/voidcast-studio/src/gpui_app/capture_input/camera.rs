//! Explicit DirectShow video-only input via Studio's configured FFmpeg.
use super::{Feed, Issue, NO_FRAME, SIGNAL_LOST, START_FAILED, Shape};
use std::{
    collections::HashMap,
    io::Read,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};
use voidcast_native::media::ffmpeg_command;
use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};

const UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::CHECK_CAMERA_PERMISSIONS_CAPTURE_DRIVER_IF);
const DEVICE_FAILED: Issue = Issue::translated(crate::msg::inputs::NO_CAMERA_FRAMES_CHECK_PERMISSION_DEVICE);
const SUPERVISION: Issue = Issue::translated(crate::msg::inputs::CANNOT_SUPERVISE_FFMPEG_CAPTURE_STOPPED);
const SCAN_TIMEOUT: Issue = Issue::translated(crate::msg::inputs::DEVICE_SEARCH_TIMED_OUT_CHECK_DRIVER);

pub(super) struct Devices {
    pub names: Vec<String>,
    pub skipped: usize,
}
fn safe_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && name.len() <= 512 && !name.chars().any(|c| {
        c.is_control()
            || matches!(c,':'|'='|'"'|'\u{fffd}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    })
}
fn parse(stderr: &[u8]) -> Result<Devices, Issue> {
    let listing = String::from_utf8_lossy(stderr);
    let mut seen = HashMap::new();
    let mut names = Vec::new();
    let mut skipped = 0;
    let mut dshow = false;
    for line in listing.lines() {
        let Some(txt) = line
            .trim()
            .strip_prefix("[dshow @ ")
            .and_then(|s| s.split_once("] ").map(|(_, l)| l.trim()))
        else {
            continue;
        };
        dshow = true;
        let Some(name) = txt
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix("\" (video)"))
        else {
            continue;
        };
        if safe_name(name) {
            *seen.entry(name.to_lowercase()).or_insert(0usize) += 1;
            names.push(name.to_owned());
        } else {
            skipped += 1;
        }
    }
    if !dshow {
        return Err(UNAVAILABLE);
    }
    // DirectShow defaults to the first identical display name. Avoid
    // unexpectedly opening a different camera on an ambiguous selection.
    let total = names.len();
    names.retain(|s| seen.get(&s.to_lowercase()) == Some(&1));
    skipped += total - names.len();
    Ok(Devices { names, skipped })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Profile {
    #[default]
    Auto,
    Hd,
    Full,
    Fast,
}
impl Profile {
    pub(super) const ALL: [Self; 4] = [Self::Auto, Self::Hd, Self::Full, Self::Fast];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto → 720p30",
            Self::Hd => "720p30",
            Self::Full => "1080p30",
            Self::Fast => "1080p60",
        }
    }
    fn target(self) -> (Shape, u32) {
        match self {
            Self::Auto | Self::Hd => (
                Shape {
                    width: 1280,
                    height: 720,
                },
                30,
            ),
            Self::Full => (
                Shape {
                    width: 1920,
                    height: 1080,
                },
                30,
            ),
            Self::Fast => (
                Shape {
                    width: 1920,
                    height: 1080,
                },
                60,
            ),
        }
    }
    fn configure(self, cmd: &mut Command, name: &str) -> Result<(), Issue> {
        if !safe_name(name) {
            return Err(DEVICE_FAILED);
        }
        let (shape, rate) = self.target();
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "dshow",
            "-rtbufsize",
            "32M",
        ]);
        if self != Self::Auto {
            cmd.arg("-video_size")
                .arg(format!("{}x{}", shape.width, shape.height))
                .arg("-framerate")
                .arg(rate.to_string());
        }
        cmd.arg("-i").arg(format!("video={name}"));
        self.output(cmd);
        Ok(())
    }
    fn output(self, cmd: &mut Command) {
        let (
            Shape {
                width: w,
                height: h,
            },
            rate,
        ) = self.target();
        let filter = format!(
            "fps={rate},scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1"
        );
        cmd.args([
            "-an",
            "-sn",
            "-dn",
            "-map",
            "0:v:0",
            "-filter_threads",
            "2",
            "-vf",
            &filter,
            "-pix_fmt",
            "bgra",
            "-threads",
            "2",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    }
}

// The worker owns the only job handle. The device process cannot outlive
// Studio, including while a driver blocks the first read.
struct Process {
    child: Child,
    job: Option<OwnedHandle>,
}
impl Process {
    fn start(cmd: &mut Command) -> Result<Self, Issue> {
        let mut proc = Self {
            child: cmd.spawn().map_err(|_| UNAVAILABLE)?,
            job: None,
        };
        // SAFETY: non-inheritable job, one owned handle, exact struct size.
        // The child owns its raw process handle throughout the assignment.
        unsafe {
            let h = CreateJobObjectW(None, None).map_err(|_| SUPERVISION)?;
            let owned = OwnedHandle::from_raw_handle(h.0);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            )
            .map_err(|_| SUPERVISION)?;
            AssignProcessToJobObject(h, HANDLE(proc.child.as_raw_handle()))
                .map_err(|_| SUPERVISION)?;
            proc.job = Some(owned);
        }
        Ok(proc)
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.job.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn scan(feed: &Feed) -> Result<Devices, Issue> {
    if feed.stopped() {
        return Err(SIGNAL_LOST);
    }
    let mut proc = Process::start(
        ffmpeg_command()
            .args([
                "-nostdin",
                "-hide_banner",
                "-list_devices",
                "true",
                "-f",
                "dshow",
                "-i",
                "dummy",
            ])
            .stdout(Stdio::null()),
    )?;
    let stderr = proc.child.stderr.take().ok_or(UNAVAILABLE)?;
    let reader = thread::Builder::new()
        .name("camera-list".into())
        .spawn(move || {
            let mut bytes = vec![];
            const LIMIT: u64 = 512 * 1024;
            stderr
                .take(LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| UNAVAILABLE)?;
            if bytes.len() as u64 > LIMIT {
                return Err(UNAVAILABLE);
            }
            parse(&bytes)
        })
        .map_err(|_| START_FAILED)?;
    let start = Instant::now();
    while !reader.is_finished() {
        if feed.stopped() {
            return Err(SIGNAL_LOST);
        }
        if start.elapsed() > Duration::from_secs(8) {
            return Err(SCAN_TIMEOUT);
        }
        thread::sleep(Duration::from_millis(20));
    }
    // The dummy device exits non-zero even with a valid list.
    reader.join().map_err(|_| UNAVAILABLE)?
}

fn read_stream(
    mut input: impl Read,
    shape: Shape,
    feed: &Feed,
    frames: &AtomicU64,
) -> Result<(), Issue> {
    while !feed.stopped() {
        let mut bytes = feed.buffer(shape);
        if input.read_exact(&mut bytes).is_err() {
            return Err(if frames.load(Ordering::Relaxed) == 0 {
                DEVICE_FAILED
            } else {
                SIGNAL_LOST
            });
        }
        feed.publish(shape, bytes)?;
        frames.fetch_add(1, Ordering::Release);
    }
    Ok(())
}

fn run(cmd: &mut Command, shape: Shape, feed: &Feed) -> Result<(), Issue> {
    if feed.stopped() {
        return Ok(());
    }
    let mut proc = Process::start(cmd)?;
    let stdout = proc.child.stdout.take().ok_or(UNAVAILABLE)?;
    let frames = AtomicU64::new(0);
    thread::scope(|scope| {
        // Drop the process before scope joins a reader blocked on the pipe.
        let _proc = proc;
        let reader = thread::Builder::new()
            .name("camera-pipe".into())
            .spawn_scoped(scope, || read_stream(stdout, shape, feed, &frames))
            .map_err(|_| START_FAILED)?;
        let mut last = Instant::now();
        let mut count = 0;
        while !reader.is_finished() {
            if feed.stopped() {
                return Ok(());
            }
            let seen = frames.load(Ordering::Acquire);
            if count != seen {
                last = Instant::now();
                count = seen;
            }
            let timeout = if count == 0 { 10 } else { 3 };
            if last.elapsed() >= Duration::from_secs(timeout) {
                return Err(if count == 0 { NO_FRAME } else { SIGNAL_LOST });
            }
            thread::sleep(Duration::from_millis(16));
        }
        reader.join().map_err(|_| SIGNAL_LOST)?
    })
}
pub(super) fn capture(name: &str, profile: Profile, feed: &Feed) -> Result<(), Issue> {
    let mut cmd = ffmpeg_command();
    profile.configure(&mut cmd, name)?;
    run(&mut cmd, profile.target().0, feed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enumerate_ignores_audio_aliases_duplicate_and_ambiguous_names() {
        let listing = concat!(
            "[dshow @ 101] \"USB 采集器 #1\" (video)\r\n",
            "[dshow @ 102] \"Mic\" (audio)\r\n",
            "[dshow @ 103]   Alternative name \"@device_path\"\n",
            "[dshow @ 104] \"WebCam\" (video)\n",
            "[dshow @ 105] \"webcam\" (video)\n",
            "[dshow @ 106] \"desk:audio=mic\" (video)\n"
        );
        let devices = parse(listing.as_bytes()).unwrap();
        assert_eq!(devices.names, ["USB 采集器 #1"]);
        assert_eq!(devices.skipped, 3);
        assert!(parse(b"[avfoundation @ 100] dummy").is_err());
        for name in ["", "a:b", "a\r\nb", "a\"b", "a=b", "\u{202e}v"] {
            assert!(
                Profile::Full
                    .configure(&mut ffmpeg_command(), name)
                    .is_err()
            );
        }
    }
    #[test]
    fn video_options_are_one_argument_not_an_audio_or_shell_input() {
        for profile in Profile::ALL {
            let mut cmd = ffmpeg_command();
            profile.configure(&mut cmd, "Camera & HDMI").unwrap();
            let args = cmd
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.windows(2).any(|w| w == ["-i", "video=Camera & HDMI"]));
            assert!(args.contains(&"-an"));
            assert_eq!(args.contains(&"-video_size"), profile != Profile::Auto);
            assert!(args.ends_with(&["-f", "rawvideo", "pipe:1"]));
        }
    }
    #[test]
    fn partial_last_frame_is_never_published() {
        let shape = Shape::new(2, 2).unwrap();
        let frames = AtomicU64::new(0);
        let feed = Feed::default();
        assert_eq!(
            read_stream(&[7u8; 31][..], shape, &feed, &frames),
            Err(SIGNAL_LOST)
        );
        assert_eq!(frames.load(Ordering::Relaxed), 1);
        assert_eq!(&**feed.take().unwrap().pixels, &[7; 16]);
    }
    #[test]
    #[ignore = "requires FFmpeg with lavfi; private video-only test source, no physical devices"]
    fn ffmpeg_private_rawvideo_job_and_cancellation() {
        let mut cmd = ffmpeg_command();
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=480x360:rate=30:duration=5",
        ]);
        Profile::Auto.output(&mut cmd);
        let shape = Profile::Auto.target().0;
        let feed = Feed::default();
        thread::scope(|s| {
            let started = Instant::now();
            let worker = s.spawn(|| run(&mut cmd, shape, &feed));
            let mut frames = 0;
            while frames < 8 && !worker.is_finished() && started.elapsed() < Duration::from_secs(4)
            {
                if let Some(frame) = feed.take() {
                    assert_eq!(frame.shape, shape);
                    assert_eq!(frame.pixels.len(), shape.bytes());
                    assert_eq!(frame.pixels[3], 255);
                    assert!(frame.pixels.chunks_exact(4).any(|s| s[1] > 160));
                    frames += 1;
                }
                thread::sleep(Duration::from_millis(5));
            }
            feed.stop.store(true, Ordering::Release);
            let _ = worker.join().unwrap();
            assert_eq!(frames, 8);
            assert!(started.elapsed() < Duration::from_secs(5));
        });
    }
}
