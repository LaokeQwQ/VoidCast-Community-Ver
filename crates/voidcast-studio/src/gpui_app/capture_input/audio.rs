//! Operator-initiated live analysis. A deck's status packets do not carry PCM:
//! choose a local input for analysis.
//! All discovery, stream setup and DSP run outside GPUI. No audio is recorded.

#[cfg(windows)]
mod app_output;
mod controller;
mod gain;
use gain::InputAnalyzer;
#[cfg(target_os = "macos")]
mod output_audio;
#[cfg(windows)]
mod wasapi;
#[cfg(target_os = "macos")]
mod core_audio;
pub(in crate::gpui_app) use controller::Panel;

use super::Issue;
use crate::preferences::{AudioInputBackend, AudioInputSource};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use std::{
    io::Read,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Child, ChildStderr, Command, Stdio},
};
use voidcast_native::audio_analysis::{AudioFeatures, BandSelection};
#[cfg(windows)]
use voidcast_native::media::ffmpeg_command;
#[cfg(windows)]
use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};

#[cfg(target_os = "macos")]
const UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::CANNOT_LIST_AUDIO_INPUTS_CHECK_CONNECTION);
#[cfg(windows)]
const UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::CHECK_MICROPHONE_PERMISSIONS_AUDIO_DRIVER_IF);
const DEVICE_FAILED: Issue = Issue::translated(crate::msg::inputs::NO_PCM_FROM_DEVICE_CHECK_DEVICE);
#[cfg(windows)]
const SUPERVISION: Issue = Issue::translated(crate::msg::inputs::CANNOT_SUPERVISE_FFMPEG_AUDIO_CAPTURE_STOPPED);
#[cfg(windows)]
const SCAN_TIMEOUT: Issue = Issue::translated(crate::msg::inputs::AUDIO_DEVICE_SCAN_TIMED_OUT_CHECK);
const BACKEND_UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::INPUT_DRIVER_UNAVAILABLE);
#[cfg(windows)]
mod direct_format;
#[cfg(windows)]
const PCM_BLOCK_SAMPLES: usize = 512;
/// Stop driving visuals when the last real level is older than this.
const SIGNAL_TTL: Duration = Duration::from_millis(750);
#[cfg(windows)]
const MAX_LISTING_BYTES: u64 = 512 * 1024;

// Publish both cutoffs in one atomic write: the worker cannot observe
// the lower edge of one knob position with the upper edge of the next.
fn band_code(selection: BandSelection) -> u32 {
    match selection {
        BandSelection::Auto => 0,
        BandSelection::Low => 1,
        BandSelection::Mid => 2,
        BandSelection::High => 3,
        BandSelection::Custom { low_hz, high_hz } => (u32::from(low_hz) << 16) | u32::from(high_hz),
    }
}

fn band_from_code(code: u32) -> BandSelection {
    match code {
        1 => BandSelection::Low,
        2 => BandSelection::Mid,
        3 => BandSelection::High,
        0x1_0000.. => BandSelection::custom((code >> 16) as u16, code as u16),
        _ => BandSelection::Auto,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AudioDevice {
    pub backend: AudioInputBackend,
    pub host: String,
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Devices {
    pub entries: Vec<AudioDevice>,
    pub skipped: usize,
}

/// Names are passed as one process argument, not through a shell, but the
/// DirectShow input syntax itself uses punctuation as separators. Reject it
/// instead of letting a listed label change the requested input options.
#[cfg(windows)]
fn safe_name(name: &str) -> bool {
    AudioInputBackend::DirectShow.valid_device(name)
}

#[cfg(windows)]
fn parse_devices(stderr: &[u8]) -> Result<Devices, Issue> {
    let listing = String::from_utf8_lossy(stderr);
    let mut seen = HashMap::<String, usize>::new();
    let mut entries = Vec::new();
    let mut skipped = 0;
    let mut saw_dshow = false;

    for line in listing.lines() {
        let Some(text) = line
            .trim()
            .strip_prefix("[dshow @ ")
            .and_then(|rest| rest.split_once("] ").map(|(_, text)| text.trim()))
        else {
            continue;
        };
        saw_dshow = true;
        let Some(name) = text
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix("\" (audio)"))
        else {
            continue;
        };
        if safe_name(name) {
            *seen.entry(name.to_lowercase()).or_default() += 1;
            entries.push(AudioDevice {
                backend: AudioInputBackend::DirectShow,
                host: String::new(),
                name: name.to_owned(),
                label: name.to_owned(),
            });
        } else {
            skipped += 1;
        }
    }
    if !saw_dshow {
        return Err(UNAVAILABLE);
    }

    // Duplicate labels are ambiguous in dshow's `audio=<name>` grammar.
    // Do not silently select the first similarly named endpoint.
    let total = entries.len();
    entries.retain(|device| seen.get(&device.name.to_lowercase()) == Some(&1));
    skipped += total - entries.len();
    Ok(Devices { entries, skipped })
}

#[cfg(windows)]
pub(in crate::gpui_app) struct Process {
    pub(in crate::gpui_app) child: Child,
    job: Option<OwnedHandle>,
}

#[cfg(windows)]
impl Process {
    /// Use the same process lifetime for short, operator-requested analysis jobs.
    pub(in crate::gpui_app) fn supervised(cmd: &mut Command) -> Option<Self> {
        Self::start(cmd).ok()
    }

    fn start(cmd: &mut Command) -> Result<Self, Issue> {
        // Configure the job before spawning, so a JobObject setup error cannot
        // leave an unowned FFmpeg child behind.
        // SAFETY: handle ownership is transferred once into OwnedHandle and
        // JOBOBJECT_EXTENDED_LIMIT_INFORMATION is passed with its exact size.
        let job = unsafe {
            let handle = CreateJobObjectW(None, None).map_err(|_| SUPERVISION)?;
            let owned = OwnedHandle::from_raw_handle(handle.0);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            )
            .map_err(|_| SUPERVISION)?;
            owned
        };

        let mut child = cmd.spawn().map_err(|_| UNAVAILABLE)?;
        // SAFETY: `child` owns a valid process handle for this call. If
        // assignment fails, terminate and reap it before returning.
        let assigned = unsafe {
            AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
        };
        if assigned.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SUPERVISION);
        }
        Ok(Self {
            child,
            job: Some(job),
        })
    }
}

#[cfg(windows)]
impl Drop for Process {
    fn drop(&mut self) {
        // KILL_ON_JOB_CLOSE first guarantees a driver-stalled pipe reader is
        // released before scoped worker threads join. Explicit kill/wait are
        // retained as a defensive fallback and reap the process handle.
        self.job.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn listing_command() -> Command {
    let mut command = ffmpeg_command();
    command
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

#[cfg(windows)]
fn read_listing(stderr: ChildStderr) -> Result<Devices, Issue> {
    let mut bytes = Vec::new();
    stderr
        .take(MAX_LISTING_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNAVAILABLE)?;
    if bytes.len() as u64 > MAX_LISTING_BYTES {
        return Err(UNAVAILABLE);
    }
    parse_devices(&bytes)
}

const SCAN_STALLED: Issue = Issue::translated(crate::msg::inputs::AUDIO_SCAN_TIMED_OUT_CHECK_DEVICE);
const SCAN_BUSY: Issue = Issue::translated(crate::msg::inputs::DRIVER_STILL_BUSY_RETRY_LATER_CHOOSE);

/// Dropping the list receiver invalidates the results, but it doesn't stop a
/// native API call. Only the worker can return its own per-backend slot.
struct ScanPermit(Arc<AtomicU32>, u32);

impl ScanPermit {
    fn claim(slots: &Arc<AtomicU32>, backend: AudioInputBackend) -> Result<Self, Issue> {
        let bit = 1u32 << backend as u32;
        if slots.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            return Err(SCAN_BUSY);
        }
        Ok(Self(Arc::clone(slots), bit))
    }
}

impl Drop for ScanPermit {
    fn drop(&mut self) {
        self.0.fetch_and(!self.1, Ordering::Release);
    }
}

/// Device enumeration handle. Start/poll are nonblocking for the caller.
pub(super) struct Scanner {
    result: Receiver<Result<Devices, Issue>>,
    deadline: Instant,
}

impl Scanner {
    fn start(backend: AudioInputBackend, slots: &Arc<AtomicU32>) -> Result<Self, Issue> {
        let permit = ScanPermit::claim(slots, backend)?;
        // Allow the DirectShow worker its full 8 s process deadline.
        let deadline = Instant::now() + Duration::from_secs(10);
        let (tx, result) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("audio-device-scan".into())
            .spawn(move || {
                #[cfg(windows)]
                let outcome = scan_devices(backend);
                #[cfg(target_os = "macos")]
                let outcome = match backend {
                    AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput => output_audio::scan(backend),
                    _ => core_audio::scan(backend),
                };
                drop(permit);
                let _ = tx.send(outcome);
            })
            .map_err(|_| Issue::translated(crate::msg::inputs::CANNOT_START_AUDIO_DEVICE_SCAN))?;
        Ok(Self { result, deadline })
    }

    fn poll(&self) -> Option<Result<Devices, Issue>> {
        if Instant::now() >= self.deadline {
            return Some(Err(SCAN_STALLED));
        }
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(UNAVAILABLE)),
        }
    }
}

#[cfg(windows)]
fn scan_devices(backend: AudioInputBackend) -> Result<Devices, Issue> {
    match backend {
        AudioInputBackend::SystemOutput | AudioInputBackend::Microphone => return wasapi::scan(backend),
        AudioInputBackend::AppOutput => return app_output::scan(),
        AudioInputBackend::DirectShow => {}
        _ => return Err(BACKEND_UNAVAILABLE),
    }
    scan_dshow(None)
}

#[cfg(windows)]
fn scan_dshow(stop: Option<&AtomicBool>) -> Result<Devices, Issue> {
    let cancelled = || stop.is_some_and(|flag| flag.load(Ordering::Acquire));
    if cancelled() {
        return Err(DEVICE_FAILED);
    }
    let mut process = Process::start(&mut listing_command())?;
    let stderr = process.child.stderr.take().ok_or(UNAVAILABLE)?;
    let reader = thread::Builder::new()
        .name("audio-device-list-read".into())
        .spawn(move || read_listing(stderr))
        .map_err(|_| {
            Issue::translated(crate::msg::inputs::CANNOT_START_AUDIO_LISTING_READER)
        })?;
    let start = Instant::now();
    while !reader.is_finished() {
        if cancelled() {
            // The supervised process drops before the caller can retire this
            // session. Do not strand a source switch behind the 8 s timeout.
            return Err(DEVICE_FAILED);
        }
        if start.elapsed() > Duration::from_secs(8) {
            // Dropping the process closes the pipe and stops a wedged scanner;
            // the detached reader owns only its pipe handle and bounded buffer.
            return Err(SCAN_TIMEOUT);
        }
        thread::sleep(Duration::from_millis(20));
    }
    reader.join().map_err(|_| UNAVAILABLE)?
}

#[derive(Clone, Copy)]
struct Signal {
    // Pre-trim RMS and sample peak, paired with the feature timestamp.
    levels: u64,
    features: AudioFeatures,
    captured: Instant,
    ttl: Duration,
}

#[derive(Default)]
struct Mailbox {
    ltc: crate::timecode::LtcPort,
    // Single producer scratch. Read only by publish_at on the same worker.
    pcm_levels: AtomicU64,
    auto_gain: AtomicBool,
    stop: AtomicBool,
    latest: Mutex<Option<Signal>>,
    format: AtomicU64,
    dropouts: AtomicU32,
    #[cfg(windows)]
    dshow_overflow: AtomicBool,
}

impl Mailbox {
    // The driver can change both values in one notification. A single atomic
    // avoids reporting the previous period next to the new clock.
    fn set_stream_format(&self, sample_rate_hz: u32, buffer_frames: u32) {
        self.format.store(
            (u64::from(sample_rate_hz) << 32) | u64::from(buffer_frames),
            Ordering::Release,
        );
    }

    /// Batches with lost continuity; this is not an exact dropped-frame count.
    fn note_dropout(&self) {
        let _ = self
            .dropouts
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_add(1))
            });
    }

    #[cfg(test)]
    fn publish(&self, features: AudioFeatures) -> Result<(), Issue> {
        self.publish_at(features, Instant::now(), SIGNAL_TTL)
    }

    fn publish_at(
        &self,
        features: AudioFeatures,
        captured: Instant,
        ttl: Duration,
    ) -> Result<(), Issue> {
        self.publish_signal(Signal {
            levels: self.pcm_levels.load(Ordering::Relaxed),
            features,
            captured,
            ttl,
        })
    }

    fn publish_signal(&self, signal: Signal) -> Result<(), Issue> {
        if self.stop.load(Ordering::Acquire) {
            return Err(DEVICE_FAILED);
        }
        let Ok(mut latest) = self.latest.try_lock() else {
            // No waiting behind the UI; next PCM block will publish the latest.
            return Ok(());
        };
        *latest = Some(signal);
        Ok(())
    }
}

/// Running PCM capture. `poll` returns the newest available feature snapshot;
/// it never blocks, allocates, or waits on the FFmpeg process.
pub(super) struct Session {
    backend: AudioInputBackend,
    mailbox: Arc<Mailbox>,
    status: Receiver<Result<(), Issue>>,
    selection: Arc<AtomicU32>,
}

impl Session {
    pub(super) fn start(
        source: &AudioInputSource,
        #[cfg(target_os = "macos")] may_prompt: bool,
    ) -> Result<Self, Issue> {
        if !source.valid() {
            return Err(DEVICE_FAILED);
        }
        let backend = source.backend;
        let source = source.clone();
        let mailbox = Arc::new(Mailbox::default());
        mailbox.auto_gain.store(source.auto_gain, Ordering::Release);
        let worker_mailbox = Arc::clone(&mailbox);
        let selection = Arc::new(AtomicU32::new(band_code(BandSelection::Auto)));
        let worker_selection = Arc::clone(&selection);
        let (tx, status) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("live-audio-capture".into())
            .spawn(move || {
                #[cfg(windows)]
                let result = capture_source(&source, &worker_mailbox, &worker_selection);
                #[cfg(target_os = "macos")]
                let result = match source.backend {
                    AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput if may_prompt => {
                        output_audio::capture(&source, &worker_mailbox, &worker_selection)
                    }
                    AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput => Err(Issue::translated(crate::msg::inputs::ENABLE_SYSTEM_APP_AUDIO_SOURCES_FIRST)),
                    _ => core_audio::capture(&source, &worker_mailbox, &worker_selection, may_prompt),
                };
                let _ = tx.send(result);
            })
            .map_err(|_| {
                Issue::translated(crate::msg::inputs::CANNOT_START_AUDIO_CAPTURE_WORKER)
            })?;
        Ok(Self {
            backend,
            mailbox,
            status,
            selection,
        })
    }

    fn poll(&self) -> Option<Signal> {
        self.mailbox.latest.try_lock().ok()?.take()
    }

    /// Polls worker status without waiting. `None` means it is still running.
    pub(super) fn finished(&self) -> Option<Result<(), Issue>> {
        match self.status.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(DEVICE_FAILED)),
        }
    }

    pub(super) fn stop(&self) {
        self.mailbox.stop.store(true, Ordering::Release);
    }

    /// Change the analyzed frequency range without stopping/restarting the
    /// capture stream. Auto follows the currently dominant band.
    pub(super) fn set_band(&self, selection: BandSelection) {
        self.selection
            .store(band_code(selection), Ordering::Release);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn capture_source(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
) -> Result<(), Issue> {
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    match source.backend {
        AudioInputBackend::Microphone | AudioInputBackend::SystemOutput => wasapi::capture(source, mailbox, selection),
        AudioInputBackend::AppOutput => app_output::capture(source, mailbox, selection),
        AudioInputBackend::DirectShow => capture_dshow(source, mailbox, selection),
        _ => Err(BACKEND_UNAVAILABLE),
    }
}

#[cfg(windows)]
fn capture_dshow(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
) -> Result<(), Issue> {
    let name = &source.device;
    let sample_rate_hz = source.sample_rate_hz;
    if !safe_name(name)
        || !source.valid()
        || mailbox.stop.load(Ordering::Acquire)
    {
        return Err(DEVICE_FAILED);
    }
    // Re-check a saved endpoint after hotplug. FFmpeg would otherwise take
    // the first input with a matching (now ambiguous) display name.
    let listing = scan_dshow(Some(&mailbox.stop));
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let devices = listing?;
    if !devices.entries.iter().any(|d| d.name == *name) {
        return Err(Issue::translated(crate::msg::inputs::INPUT_MISSING_AMBIGUOUS_SCAN_DEVICES_AGAIN));
    }
    let buffer_ms = direct_format::period(source)?;
    let mut cmd = capture_command(name, sample_rate_hz, buffer_ms);
    let mut process = Process::start(&mut cmd)?;
    let mut stdout = process.child.stdout.take().ok_or(UNAVAILABLE)?;
    let stderr = process.child.stderr.take().ok_or(UNAVAILABLE)?;
    let frames = AtomicU64::new(0);
    thread::scope(|scope| {
        // Own/close Process in the monitor scope. Returning from this closure
        // kills FFmpeg before `scope` joins a reader blocked on stdout.
        let _process = process;
        thread::Builder::new()
            .name("dshow-warning-read".into())
            .spawn_scoped(scope, || {
                watch_dshow_warnings(stderr, &mailbox.dshow_overflow)
            })
            .map_err(|_| UNAVAILABLE)?;
        let reader = thread::Builder::new()
            .name("dshow-pcm-read".into())
            .spawn_scoped(scope, || {
                // Read in the supervised reader, not the monitor: a stalled
                // device must remain cancellable even before the first block.
                let sample_rate_hz = if sample_rate_hz == 0 {
                    direct_format::wave_rate(&mut stdout)?
                } else {
                    sample_rate_hz
                };
                mailbox.set_stream_format(sample_rate_hz, 0);
                read_pcm(
                    stdout,
                    mailbox,
                    &frames,
                    selection,
                    sample_rate_hz,
                    buffer_ms,
                )
            })
            .map_err(|_| Issue::translated(crate::msg::inputs::CANNOT_START_PCM_READER))?;
        let mut last_change = Instant::now();
        let mut last_frames = 0;
        loop {
            if mailbox.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            if reader.is_finished() {
                return reader.join().map_err(|_| DEVICE_FAILED)?;
            }
            let current = frames.load(Ordering::Acquire);
            if current != last_frames {
                last_frames = current;
                last_change = Instant::now();
            } else if last_change.elapsed() >= Duration::from_secs(if current == 0 { 5 } else { 3 })
            {
                return Err(DEVICE_FAILED);
            }
            thread::sleep(Duration::from_millis(16));
        }
    })
}

/// Drain FFmpeg even if its diagnostic stream contains an unterminated line.
/// No input names or diagnostic text leave this bounded, transient buffer.
#[cfg(windows)]
fn watch_dshow_warnings(mut stderr: impl Read, overflow: &AtomicBool) {
    let mut buf = [0u8; 2048];
    let mut line = [0u8; 2048];
    let mut used = 0;
    loop {
        let read = match stderr.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for &byte in &buf[..read] {
            if matches!(byte, b'\r' | b'\n') {
                let text = &line[..used];
                let contains = |phrase: &[u8]| text.windows(phrase.len()).any(|s| s == phrase);
                if contains(b"real-time buffer") && contains(b"frame dropped") {
                    overflow.store(true, Ordering::Release);
                }
                used = 0;
            } else if used < line.len() {
                line[used] = byte.to_ascii_lowercase();
                used += 1;
            }
        }
    }
}

#[cfg(windows)]
fn dshow_gap(elapsed: Duration, buffer_ms: u16) -> bool {
    // A large requested DirectShow buffer can deliver many 512-sample blocks
    // in a single burst. One ordinary driver cycle isn't a dropout.
    elapsed >= SIGNAL_TTL.max(Duration::from_millis(2 * u64::from(buffer_ms)))
}

// FFmpeg sends raw, untimestamped PCM. After a long stall, bytes already
// queued in the pipe cannot be distinguished from a new attack. Drain the
// burst until a read actually waits for the producer. Discard that boundary
// block too: read_exact may have combined a stale prefix and a fresh suffix.
#[cfg(windows)]
struct DshowDrain {
    active: bool,
    half_block: Duration,
}

#[cfg(windows)]
impl DshowDrain {
    fn new(sample_rate_hz: u32) -> Self {
        Self {
            active: false,
            half_block: Duration::from_secs_f64(
                PCM_BLOCK_SAMPLES as f64 / (2. * f64::from(sample_rate_hz)),
            ),
        }
    }

    fn discard(&mut self, elapsed: Duration, read_time: Duration) -> bool {
        if elapsed >= SIGNAL_TTL {
            self.active = true;
            return true;
        }
        if !self.active {
            return false;
        }
        self.active = read_time < self.half_block;
        true
    }
}

#[cfg(windows)]
fn read_pcm(
    input: impl Read,
    mailbox: &Mailbox,
    frames: &AtomicU64,
    selection: &AtomicU32,
    sample_rate_hz: u32,
    buffer_ms: u16,
) -> Result<(), Issue> {
    read_pcm_timed(
        input,
        mailbox,
        frames,
        selection,
        sample_rate_hz,
        buffer_ms,
        Instant::now,
    )
}

#[cfg(windows)]
fn read_pcm_timed(
    mut input: impl Read,
    mailbox: &Mailbox,
    frames: &AtomicU64,
    selection: &AtomicU32,
    sample_rate_hz: u32,
    buffer_ms: u16,
    mut clock: impl FnMut() -> Instant,
) -> Result<(), Issue> {
    let mut bytes = [0_u8; PCM_BLOCK_SAMPLES * 4];
    let mut samples = [0.0_f32; PCM_BLOCK_SAMPLES];
    let mut analyzer = InputAnalyzer::new(sample_rate_hz, 1);
    let mut last_selection = BandSelection::Auto;
    let mut previous = None;
    let mut drain = DshowDrain::new(sample_rate_hz);
    while !mailbox.stop.load(Ordering::Acquire) {
        let started = clock();
        if input.read_exact(&mut bytes).is_err() {
            return Err(DEVICE_FAILED);
        }
        let now = clock();
        let elapsed = previous
            .replace(now)
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        let overflow = mailbox.dshow_overflow.swap(false, Ordering::AcqRel);
        if dshow_gap(elapsed, buffer_ms) || overflow {
            mailbox.note_dropout();
        }
        // Expiry is independent of the driver's warning threshold. With a
        // 500 ms buffer, 850 ms is too late to keep DSP history but too
        // early to blame the driver. Never reintroduce a previous kick.
        if elapsed >= SIGNAL_TTL || overflow {
            analyzer.reset();
        }
        let read_time = now.saturating_duration_since(started);
        if drain.discard(elapsed.max(read_time), read_time) {
            continue;
        }
        let selected = band_from_code(selection.load(Ordering::Acquire));
        if selected != last_selection {
            analyzer.set_selection(selected);
            last_selection = selected;
        }
        for (dst, raw) in samples.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *dst = f32::from_le_bytes(*raw);
        }
        let features = analyzer.process(&mut samples, mailbox);
        mailbox.publish_at(features, now, SIGNAL_TTL)?;
        frames.fetch_add(1, Ordering::Release);
    }
    Ok(())
}

#[cfg(windows)]
fn capture_command(name: &str, sample_rate_hz: u32, buffer_ms: u16) -> Command {
    let mut cmd = ffmpeg_command();
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-f",
        "dshow",
    ]);
    if buffer_ms != 0 {
        cmd.args(["-audio_buffer_size", &buffer_ms.to_string()]);
    }
    cmd.arg("-i")
        .arg(format!("audio={name}"))
        .args(["-vn", "-sn", "-dn", "-map", "0:a:0", "-ac", "1"]);
    if sample_rate_hz != 0 {
        cmd.args(["-ar", &sample_rate_hz.to_string()]);
    }
    let muxer = if sample_rate_hz == 0 { "wav" } else { "f32le" };
    cmd.args(["-c:a", "pcm_f32le", "-f", muxer, "pipe:1"])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    cmd
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use voidcast_native::audio_analysis::AudioBand;

    #[test]
    fn directshow_samples_round_only_at_the_driver_boundary() {
        let mut input: AudioInputSource =
            serde_json::from_str(r#"{"backend":"direct_show","device":"Deck"}"#).unwrap();
        assert_eq!(direct_format::period(&input).unwrap(), 0);
        input.set_buffer_samples(256);
        assert!(direct_format::period(&input).is_err());
        input.set_input_rate(44_100);
        assert_eq!(direct_format::period(&input).unwrap(), 6);
        input.set_input_rate(48_000);
        assert_eq!(direct_format::period(&input).unwrap(), 5);
        assert_eq!(input.buffer_frames, 256);
    }

    #[test]
    fn dshow_options_belong_to_the_correct_side_of_the_input() {
        let native = capture_command("USB Capture 1", 0, 0);
        let args: Vec<_> = native.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(!args.contains(&"-audio_buffer_size") && !args.contains(&"-ar"));
        assert!(args.ends_with(&["-f", "wav", "pipe:1"]));
        let cmd = capture_command("USB Capture 1", 44_100, 20);
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(args
            .windows(4)
            .any(|w| w == ["-audio_buffer_size", "20", "-i", "audio=USB Capture 1"]));
        let split = args.iter().position(|&a| a == "-i").unwrap();
        assert!(args[split..].windows(2).any(|w| w == ["-ar", "44100"]));
        assert!(!args[..split].contains(&"-ar"));
        assert_eq!(args.last(), Some(&"pipe:1"));
    }

    #[test]
    fn listing_keeps_only_safe_unique_audio_endpoints() {
        let input = concat!(
            "[dshow @ 1] \"DJ Mixer Line In\" (audio)\r\n",
            "[dshow @ 2] \"Webcam\" (video)\r\n",
            "[dshow @ 3] \"DJ Mixer Line In\" (audio)\r\n",
            "[dshow @ 4] \"USB mic\" (audio)\n",
            "[dshow @ 5] \"Virtual:Audio\" (audio)\n",
            "[dshow @ 6]   Alternative name \"@device_path\"\n",
        );
        let parsed = parse_devices(input.as_bytes()).unwrap();
        assert_eq!(
            parsed
                .entries
                .iter()
                .map(|device| device.name.as_str())
                .collect::<Vec<_>>(),
            ["USB mic"]
        );
        assert_eq!(parsed.skipped, 3);
    }

    #[test]
    fn listing_rejects_non_dshow_and_malformed_names() {
        assert!(parse_devices(b"[avfoundation @ 1] fake").is_err());
        for name in [
            "",
            " Mic",
            "Mic\nInjected",
            "Mic:rate=48000",
            "Mic\"x",
            "\u{202e}mic",
        ] {
            assert!(!safe_name(name), "accepted {name:?}");
        }
        assert!(safe_name("USB Mixer (Line 1)"));
    }

    #[test]
    fn dropout_warning_does_not_abort_the_signal_or_wrap() {
        let mailbox = Mailbox::default();
        mailbox.note_dropout();
        assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), 1);
        mailbox.dropouts.store(u32::MAX, Ordering::Relaxed);
        mailbox.note_dropout();
        assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), u32::MAX);
        assert!(mailbox.publish(AudioFeatures::default()).is_ok());
    }

    #[test]
    fn mailbox_is_latest_only_and_stop_is_visible() {
        let mailbox = Mailbox::default();
        let mut analyzer = voidcast_native::audio_analysis::AudioAnalyzer::new(48_000, 1);
        let one = analyzer.process_mono(&[0.1; 512]);
        let two = analyzer.process_mono(&[0.3; 512]);
        mailbox.publish(one).unwrap();
        mailbox.publish(two).unwrap();
        let latest = mailbox.latest.try_lock().unwrap().unwrap();
        assert_eq!(latest.features, two);
        mailbox.stop.store(true, Ordering::Release);
        assert!(mailbox.publish(two).is_err());
    }

    #[test]
    fn dshow_detects_real_gaps_but_not_a_normal_buffer_cycle() {
        assert!(!dshow_gap(Duration::from_millis(749), 100));
        assert!(dshow_gap(Duration::from_millis(750), 100));
        assert!(!dshow_gap(Duration::from_millis(800), 500));
        assert!(dshow_gap(Duration::from_millis(1000), 500));
    }

    #[test]
    fn dshow_drains_old_bursts_only_after_expiry_and_then_reopens() {
        for rate in [44_100, 48_000, 96_000] {
            let mut drain = DshowDrain::new(rate);
            let instant = Duration::ZERO;
            let period = Duration::from_secs_f64(PCM_BLOCK_SAMPLES as f64 / f64::from(rate));
            // An ordinary 500 ms delivery followed by a burst is valid.
            assert!(!drain.discard(Duration::from_millis(500), period));
            assert!(!drain.discard(instant, instant));
            assert!(drain.discard(SIGNAL_TTL, instant));
            for _ in 0..256 {
                assert!(drain.discard(instant, instant));
            }
            // Scheduling delay between calls is not evidence of an empty pipe.
            assert!(drain.discard(period, instant));
            assert!(drain.discard(period, period));
            assert!(!drain.discard(instant, instant));
            assert!(!drain.discard(period, period));
        }
    }

    #[test]
    fn stalled_dshow_reader_skips_old_attacks_and_mixed_boundary_on_resume() {
        for (buffer_ms, dropouts) in [(100, 1), (500, 0)] {
            let mailbox = Mailbox::default();
            let frames = AtomicU64::new(0);
            let selection = AtomicU32::new(band_code(BandSelection::Low));
            let start = Instant::now() - Duration::from_secs(1);
            // A valid hit, an 860 ms pause followed by two queued hits,
            // a block straddling the next delivery, then actual silence.
            let mut times = [0, 10, 10, 870, 870, 870, 870, 881, 881, 882, 882].into_iter();
            let bytes: Vec<u8> = [0.8_f32, 0.8, 0.8, 0.8, 0.]
                .into_iter()
                .flat_map(|v| v.to_le_bytes().repeat(PCM_BLOCK_SAMPLES))
                .collect();
            assert_eq!(
                read_pcm_timed(
                    bytes.as_slice(),
                    &mailbox,
                    &frames,
                    &selection,
                    48_000,
                    buffer_ms,
                    || start + Duration::from_millis(times.next().unwrap()),
                ),
                Err(DEVICE_FAILED)
            );
            assert_eq!(frames.load(Ordering::Acquire), 2);
            assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), dropouts);
            let signal = mailbox.latest.lock().unwrap().unwrap();
            assert_eq!(signal.captured, start + Duration::from_millis(882));
            assert_eq!(signal.ttl, SIGNAL_TTL);
            let frame = signal.features;
            assert_eq!(frame.frames_processed, PCM_BLOCK_SAMPLES as u64);
            assert_eq!(frame.selected_band, AudioBand::Low);
            assert_eq!((frame.beat_pulse, frame.selected_level), (0., 0.));
        }
    }

    #[test]
    fn dshow_warnings_are_bounded_and_coalesce_without_exposing_device_names() {
        let overflow = AtomicBool::new(false);
        watch_dshow_warnings(
            &b"frame dropped in video\nreal-time buffer\n"[..],
            &overflow,
        );
        assert!(!overflow.load(Ordering::Acquire));
        let mut bytes = vec![b'x'; 8192 + 2010];
        bytes.extend_from_slice(b"\r\n[dshow @ 0] real-time buffer too full: frame dropped!\n");
        watch_dshow_warnings(bytes.as_slice(), &overflow);
        assert!(overflow.swap(false, Ordering::AcqRel));
        assert!(!overflow.load(Ordering::Acquire));
    }

    #[test]
    fn overflow_clears_old_energy_before_resumed_silence() {
        let mailbox = Mailbox::default();
        let frames = AtomicU64::new(0);
        let blocks = std::io::Cursor::new(
            [0.8_f32; PCM_BLOCK_SAMPLES]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        let silenced = std::io::Cursor::new(vec![0u8; PCM_BLOCK_SAMPLES * 4]);
        struct Discontinuity<'a>(&'a AtomicBool);
        impl Read for Discontinuity<'_> {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(true, Ordering::Release);
                Ok(0)
            }
        }
        let stream = blocks
            .chain(Discontinuity(&mailbox.dshow_overflow))
            .chain(silenced);
        let selection = AtomicU32::new(band_code(BandSelection::Low));
        assert_eq!(
            read_pcm(stream, &mailbox, &frames, &selection, 48_000, 100),
            Err(DEVICE_FAILED)
        );
        assert_eq!(frames.load(Ordering::Acquire), 2);
        assert_eq!(mailbox.dropouts.load(Ordering::Relaxed), 1);
        let f = mailbox.latest.lock().unwrap().unwrap().features;
        assert_eq!((f.low, f.beat_pulse, f.selected_level), (0., 0., 0.));
        assert_eq!(f.selected_band, AudioBand::Low);
        assert_eq!(f.frames_processed, PCM_BLOCK_SAMPLES as u64);
    }

    #[test]
    fn a_cancelled_dshow_recheck_does_not_launch_a_scanner() {
        let stop = AtomicBool::new(true);
        assert_eq!(scan_dshow(Some(&stop)), Err(DEVICE_FAILED));
    }

    #[test]
    fn pcm_reader_does_not_publish_after_stop_and_handles_little_endian() {
        let mailbox = Mailbox::default();
        let frames = AtomicU64::new(0);
        let samples = [0.5_f32; PCM_BLOCK_SAMPLES];
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let selection = AtomicU32::new(band_code(BandSelection::Low));
        assert_eq!(
            read_pcm(bytes.as_slice(), &mailbox, &frames, &selection, 48_000, 100),
            Err(DEVICE_FAILED)
        );
        assert_eq!(frames.load(Ordering::Acquire), 1);
        assert!(mailbox
            .latest
            .try_lock()
            .unwrap()
            .as_ref()
            .is_some_and(|signal| {
                let f = signal.features;
                f.frames_processed == PCM_BLOCK_SAMPLES as u64 && f.selected_band == AudioBand::Low
            }));
    }
}
