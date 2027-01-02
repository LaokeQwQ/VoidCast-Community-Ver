//! On-Air safety, live resource telemetry, and the shared delayed-output edge.

use super::*;
use crate::workspace::{delay_capacity, delay_memory, MAX_DELAY_BYTES, OUTPUT_HZ};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;
use sysinfo::{get_current_pid, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System};

mod cover;
pub(super) use cover::CoverPress;

pub(super) const OUTPUT_GUARD_HEIGHT: f32 = 36.;

/// GPUI captures the pointer on mouse-down, but Windows can clear its
/// window-hover flag during capture. Check the actual owner on frame ticks;
/// GPUI releases capture just before dispatching the final mouse-up.
#[cfg(windows)]
fn owns_hold_pointer(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetCapture;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(native) = handle.as_raw() else {
        return false;
    };
    // SAFETY: called on the GPUI thread; compare handles only, never retain one.
    unsafe { GetCapture().0 == native.hwnd.get() as *mut _ }
}

#[cfg(not(windows))]
fn owns_hold_pointer(window: &Window) -> bool {
    window.is_window_hovered()
}

const HOLD_TIME: Duration = Duration::from_secs(3);
const MEDIA_REVIEW_TTL: Duration = Duration::from_secs(15);
const REVIEW_INTERVAL: Duration = Duration::from_secs(1);

const EXIT_CONFIRM_TIME: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldAction {
    Preflight,
    Reset,
    Unlock,
    ConfirmExit,
}

#[derive(Default)]
pub(super) struct SafetyHold {
    press: Option<(HoldAction, Instant)>,
    confirm_until: Option<Instant>,
    // A completed press cannot become the second press under a new button.
    wait_for_up: bool,
}

impl SafetyHold {
    pub(super) fn in_progress(&self) -> bool {
        self.press.is_some() || self.armed() || self.wait_for_up
    }

    pub(super) fn armed(&self) -> bool {
        self.confirm_until.is_some()
    }

    fn expire(&mut self, now: Instant) -> bool {
        if self.confirm_until.is_some_and(|deadline| now >= deadline) {
            self.press = None;
            self.confirm_until = None;
            return true;
        }
        false
    }

    fn begin(&mut self, action: HoldAction, now: Instant) {
        if self.expire(now)
            || self.wait_for_up
            || self.press.is_some()
            || self.armed() != (action == HoldAction::ConfirmExit)
        {
            return;
        }
        self.press = Some((action, now));
    }

    fn cancel_press(&mut self) {
        self.press = None;
    }

    pub(super) fn remaining(&self, now: Instant) -> Option<Duration> {
        self.press
            .map(|(_, start)| HOLD_TIME.saturating_sub(now.saturating_duration_since(start)))
    }

    // One transition for a frame tick and for a release between frames.
    fn advance(
        &mut self,
        expected: HoldAction,
        inside: bool,
        released: bool,
        now: Instant,
    ) -> Option<HoldAction> {
        if released {
            self.wait_for_up = false;
        }
        if self.expire(now) {
            return None;
        }
        let (action, start) = self.press?;
        if action != expected || !inside {
            self.cancel_press();
            return None;
        }
        if now.saturating_duration_since(start) < HOLD_TIME {
            if released {
                self.cancel_press();
            }
            return None;
        }
        self.cancel_press();
        self.wait_for_up = !released;
        self.confirm_until = (action == HoldAction::Unlock).then(|| now + EXIT_CONFIRM_TIME);
        Some(action)
    }
}

const MIN_CACHE_FREE: u64 = 512 * 1024 * 1024;
const RECOMMENDED_CACHE_FREE: u64 = 4 * 1024 * 1024 * 1024;
const MIN_FREE_MEMORY: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ResourceMetrics {
    sampled_at: Option<Instant>,
    pub rates_ready: bool,
    pub cpu_percent: f32,
    pub memory_total: u64,
    pub memory_available: u64,
    pub network_rx_per_sec: u64,
    pub network_tx_per_sec: u64,
    pub process_read_per_sec: u64,
    pub process_write_per_sec: u64,
    pub cache_free: Option<u64>,
    local_drives: u32,
}

/// Low-frequency OS telemetry. The GPUI render path only reads the last sample.
pub(super) struct ResourceMonitor {
    latest: Arc<RwLock<ResourceMetrics>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ResourceMonitor {
    pub(super) fn new(cache_path: PathBuf) -> Self {
        let latest = Arc::new(RwLock::new(ResourceMetrics::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_latest = latest.clone();
        let thread_stop = stop.clone();
        let worker = thread::Builder::new()
            .name("voidcast-resource-monitor".into())
            .spawn(move || {
                let mut system = System::new();
                let mut networks = Networks::new_with_refreshed_list();
                let mut disks = Disks::new_with_refreshed_list();
                let pid = get_current_pid().ok();
                let mut last_disk_refresh = Instant::now();
                let mut last_sample = None;
                while !thread_stop.load(Ordering::Acquire) {
                    let now = Instant::now();
                    let interval = last_sample
                        .replace(now)
                        .map(|last| now.duration_since(last));
                    system.refresh_cpu_usage();
                    system.refresh_memory();
                    let mut read_rate = 0;
                    let mut write_rate = 0;
                    if let Some(pid) = pid {
                        system.refresh_processes_specifics(
                            ProcessesToUpdate::Some(&[pid]),
                            ProcessRefreshKind::new().with_disk_usage(),
                        );
                        if let Some(process) = system.process(pid) {
                            let usage = process.disk_usage();
                            read_rate = bytes_per_second(usage.read_bytes, interval);
                            write_rate = bytes_per_second(usage.written_bytes, interval);
                        }
                    }
                    networks.refresh();
                    let network_rx = bytes_per_second(
                        networks.values().map(|net| net.received()).sum(),
                        interval,
                    );
                    let network_tx = bytes_per_second(
                        networks.values().map(|net| net.transmitted()).sum(),
                        interval,
                    );
                    if last_disk_refresh.elapsed() >= Duration::from_secs(10) {
                        disks.refresh();
                        last_disk_refresh = Instant::now();
                    }
                    let cache_free = find_cache_free(&disks, &cache_path);
                    let cpu = system.global_cpu_usage();
                    let sample = ResourceMetrics {
                        sampled_at: Some(now),
                        rates_ready: interval.is_some_and(|dt| !dt.is_zero()),
                        cpu_percent: cpu,
                        memory_total: system.total_memory(),
                        memory_available: system.available_memory(),
                        network_rx_per_sec: network_rx,
                        network_tx_per_sec: network_tx,
                        process_read_per_sec: read_rate,
                        process_write_per_sec: write_rate,
                        cache_free,
                        local_drives: local_drives(&disks),
                    };
                    if let Ok(mut current) = thread_latest.write() {
                        *current = sample;
                    }
                    thread::park_timeout(Duration::from_secs(1));
                }
            })
            .ok();
        Self {
            latest,
            stop,
            worker,
        }
    }

    pub(super) fn try_report_sample(&self) -> Option<(Instant, ResourceMetrics)> {
        let sample = *self.latest.try_read().ok()?;
        let at = sample.sampled_at?;
        (at.elapsed() < Duration::from_secs(5)).then_some((at, sample))
    }

    pub(super) fn snapshot(&self) -> ResourceMetrics {
        self.latest
            .read()
            .ok()
            .map(|metrics| *metrics)
            .filter(|m| {
                m.sampled_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
            })
            .unwrap_or_default()
    }
}

impl Drop for ResourceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn bytes_per_second(bytes: u64, interval: Option<Duration>) -> u64 {
    match interval {
        Some(dt) if !dt.is_zero() => (bytes as f64 / dt.as_secs_f64()).round() as u64,
        _ => 0, // A first sample has no previous timestamp.
    }
}

fn cache_mount_matches(cache: &Path, mount: &Path) -> bool {
    #[cfg(windows)]
    {
        let cache = cache.to_string_lossy().to_lowercase();
        let mount = mount.to_string_lossy().to_lowercase();
        Path::new(&cache).starts_with(mount)
    }
    #[cfg(not(windows))]
    cache.starts_with(mount)
}

fn find_cache_free(disks: &Disks, cache_path: &Path) -> Option<u64> {
    disks
        .iter()
        .filter(|disk| cache_mount_matches(cache_path, disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().as_os_str().len())
        .map(|disk| disk.available_space())
}

pub(super) fn next_output_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Include starting transports: Spout cannot acknowledge its name until
/// the first image is submitted. Never rely on just the number of outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Sessions {
    stage: Option<u64>,
    ndi: Option<u64>,
    spout: Option<u64>,
}

impl Sessions {
    #[cfg(test)]
    pub(super) fn test_stage(id: u64) -> Self {
        Self {
            stage: Some(id),
            ..Self::default()
        }
    }

    fn intersect(self, now: Self) -> Self {
        Self {
            stage: self.stage.filter(|id| Some(*id) == now.stage),
            ndi: self.ndi.filter(|id| Some(*id) == now.ndi),
            spout: self.spout.filter(|id| Some(*id) == now.spout),
        }
    }

    fn any(self) -> bool {
        self != Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OutputStatus {
    requested: Sessions,
    ready: Sessions,
    // Local backpressure is distinct from first submission and remote tally.
    stalled_ndi: bool,
    stalled_spout: bool,
}

impl OutputStatus {
    fn new(
        requested: Sessions,
        ready: Sessions,
        traffic: Option<ndi_output::Traffic>,
        spout_waiting: bool,
    ) -> Self {
        Self {
            requested,
            ready,
            stalled_ndi: requested.ndi.is_some()
                && traffic == Some(ndi_output::Traffic::WaitingForWrite),
            stalled_spout: requested.spout.is_some() && spout_waiting,
        }
    }

    fn writer_warning(self, locale: Locale) -> Option<String> {
        let targets = match (self.stalled_ndi, self.stalled_spout) {
            (true, true) if cfg!(target_os = "macos") => "NDI + Syphon",
            (true, true) => "NDI + Spout",
            (true, false) => "NDI",
            (false, true) => spout::BRAND,
            (false, false) => return None,
        };
        Some(crate::msg::desk::LOCAL_SEND_STALLED!(locale == Locale::EnUs, targets = targets))
    }

    fn label(self) -> String {
        let mut names = Vec::new();
        for (name, requested, ready) in [
            ("Stage", self.requested.stage, self.ready.stage),
            ("NDI", self.requested.ndi, self.ready.ndi),
            (spout::BRAND, self.requested.spout, self.ready.spout),
        ] {
            if requested.is_some() {
                names.push(if ready.is_some() {
                    name.to_owned()
                } else {
                    format!("{name}…")
                });
            }
        }
        if names.is_empty() {
            return "—".into();
        }
        names.join(" · ")
    }
}

const SAMPLE_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / OUTPUT_HZ as u64);
const SAMPLE_JITTER: Duration = Duration::from_millis(4);

struct ProgramFrame {
    image: Arc<RenderImage>,
    targets: Sessions,
    test_overlay: bool,
}

#[derive(Default)]
pub(super) struct OutputDelay {
    delay_ms: u16,
    frames: VecDeque<(Instant, ProgramFrame)>,
    next_sample: Option<Instant>,
    // Freeze can restore the very same Arc after a temporary blackout.
    // Do not apply current menu state to a held or restored Program image.
    last_visible: std::sync::Weak<RenderImage>,
    last_test_card: bool,
    released: Sessions,
}

impl OutputDelay {
    pub(super) fn set_delay(&mut self, delay_ms: u16) {
        let next = match delay_ms {
            250 | 500 | 1_000 | 2_000 | 4_000 => delay_ms,
            _ => 0,
        };
        // A live authoring feed may already be primed. Simply locking the
        // show must not interrupt that feed for another delay interval.
        if self.delay_ms != next {
            self.delay_ms = next;
            self.clear();
        }
    }

    pub(super) fn clear(&mut self) {
        self.frames.clear();
        self.next_sample = None;
        self.released = Sessions::default();
    }

    pub(super) fn only_immediate_ndi(&self, sessions: Sessions) -> bool {
        self.delay_ms == 0
            && self.frames.is_empty()
            && sessions.stage.is_none()
            && sessions.spout.is_none()
            && sessions.ndi.is_some()
            && self.released.ndi == sessions.ndi
    }

    pub(super) fn capacity_frames(&self) -> usize {
        delay_capacity(self.delay_ms)
    }

    fn push(
        &mut self,
        image: Arc<RenderImage>,
        sessions: Sessions,
        blackout: bool,
        test_card: bool,
        master_opacity: f32,
        now: Instant,
    ) -> Option<ProgramFrame> {
        if !blackout && self.last_visible.as_ptr() != Arc::as_ptr(&image) {
            self.last_visible = Arc::downgrade(&image);
            // Master zero renders a new black image. Unlike a temporary B
            // blackout it must record its own (empty) label, even under F.
            self.last_test_card = test_card && master_opacity > 0.;
        }
        if !sessions.any() {
            self.clear();
            return None;
        }
        let capacity = self.capacity_frames();
        let mut frame = delayed_frame(
            &mut self.frames,
            &mut self.next_sample,
            Duration::from_millis(self.delay_ms.into()),
            capacity,
            now,
            ProgramFrame {
                image,
                targets: sessions,
                test_overlay: !blackout && self.last_test_card,
            },
        )?;
        // A newly enabled or reopened output may not see material captured
        // before its session. Other outputs retain their uninterrupted delay.
        frame.targets = frame.targets.intersect(sessions);
        self.released = frame.targets;
        frame.targets.any().then_some(frame)
    }
}

// Use monotonic capture times rather than assuming every GPU delivers 60 fps.
// Keep the preflight memory budget even on high-refresh-rate displays.
fn delayed_frame<T>(
    frames: &mut VecDeque<(Instant, T)>,
    next_sample: &mut Option<Instant>,
    delay: Duration,
    capacity: usize,
    now: Instant,
    frame: T,
) -> Option<T> {
    if delay.is_zero() || capacity == 0 {
        frames.clear();
        *next_sample = None;
        return Some(frame);
    }
    // Alternating fast/slow draws can mature zero then two frames per tick.
    // Keep the second only within its first due interval, with the same age
    // bound on the head. A gap in capture (even with only two frames in the
    // queue) or three mature frames means a stall: use the latest due frame.
    let continuous = frames
        .back()
        .is_some_and(|(at, _)| now.saturating_duration_since(*at) < 3 * SAMPLE_INTERVAL);
    let age = |index| {
        frames
            .get(index)
            .map(|(at, _)| now.saturating_duration_since(*at))
    };
    let preserve_second = continuous
        && age(1).is_some_and(|d| (delay..delay + SAMPLE_INTERVAL).contains(&d))
        && age(0).is_some_and(|d| d <= delay + 2 * SAMPLE_INTERVAL + SAMPLE_JITTER)
        && age(2).is_none_or(|d| d < delay);
    let mut ready = None;
    while frames
        .front()
        .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= delay)
    {
        ready = frames.pop_front().map(|(_, frame)| frame);
        if preserve_second {
            break;
        }
    }
    // Sample against the nominal clock with slack, but always store the
    // actual capture time. The release check above never permits early output.
    let due = next_sample.unwrap_or(now);
    if due.saturating_duration_since(now) <= SAMPLE_JITTER && frames.len() < capacity {
        // Re-anchoring on every late draw otherwise rejects the following
        // short one (e.g. 55 Hz alternating by 6 ms). Retain at most one
        // jitter allowance on a rebase, and no timing debt after a stall.
        *next_sample = Some(if !continuous {
            now + SAMPLE_INTERVAL
        } else if now.saturating_duration_since(due) > SAMPLE_INTERVAL / 2 {
            now + (SAMPLE_INTERVAL - SAMPLE_JITTER)
        } else {
            due + SAMPLE_INTERVAL
        });
        frames.push_back((now, frame));
    }
    ready
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckLevel {
    Error,
    Recommendation,
    Information,
}

struct PreflightCheck {
    level: CheckLevel,
    title: String,
    detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileState {
    Present,
    Missing,
    Unknown,
}

// sysinfo's Windows volume inventory includes only fixed/removable devices.
// Never stat a mapped share, UNC, URI, relative path or unverified mount.
// macOS checks the local volume list without refreshing network mounts.
// Other platforms without that distinction only use existing player state.
fn drive_bit(path: &str) -> u32 {
    match path.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() => {
            1 << (drive.to_ascii_uppercase() - b'A')
        }
        _ => 0,
    }
}

fn local_drives(disks: &Disks) -> u32 {
    if !cfg!(windows) {
        return 0;
    }
    disks.iter().fold(0, |bits, disk| {
        let root = disk.mount_point().to_string_lossy();
        if root.len() == 3 {
            bits | drive_bit(&root)
        } else {
            bits
        }
    })
}

fn local_file_state(raw: &str, drives: u32) -> FileState {
    #[cfg(target_os = "macos")]
    let local = {
        let _ = drives;
        crate::smart_assist::portable::local_mount(Path::new(raw))
    };
    #[cfg(not(target_os = "macos"))]
    let local = drives & drive_bit(raw) != 0;
    if !local || !crate::resolume::local_reference(&raw.replace('\\', "/")) {
        return FileState::Unknown;
    }
    inspect_plain_file(Path::new(raw))
}

fn inspect_plain_file(path: &Path) -> FileState {
    use std::path::Component;
    if !path.is_absolute() {
        return FileState::Unknown;
    }
    let mut current = PathBuf::new();
    let mut state = FileState::Unknown;
    for part in path.components() {
        if part == Component::ParentDir {
            return FileState::Unknown;
        }
        current.push(part);
        if let Component::Normal(_) = part {
            // Stop at a link or an unreadable ancestor before accessing its children.
            match crate::resolume::ancestor_metadata(&current) {
                Ok(m) if crate::resolume::is_link(&m) => return FileState::Unknown,
                #[cfg(target_os = "macos")]
                Ok(m)
                    if crate::smart_assist::portable::mac_dataless(
                        std::os::macos::fs::MetadataExt::st_flags(&m),
                    ) =>
                {
                    return FileState::Unknown;
                }
                Ok(m) => {
                    state = if m.is_file() {
                        FileState::Present
                    } else {
                        FileState::Missing
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return FileState::Missing,
                Err(_) => return FileState::Unknown,
            }
        }
    }
    state
}

#[derive(Default)]
struct MediaScan {
    results: HashMap<String, FileState>,
    pending: Option<mpsc::Receiver<(String, FileState)>>,
}

impl MediaScan {
    fn paths(workspace: &StudioWorkspace) -> impl Iterator<Item = &String> {
        workspace
            .clip_matrix
            .slots
            .iter()
            .filter(move |s| {
                STAGE_LAYERS.contains(&s.layer)
                    && s.column < workspace.stage_columns()
                    && s.media_path.is_some()
                    && !s.manual_only()
                    && workspace.slot_role_compatible(s.layer, s.column)
            })
            .filter_map(|s| s.media_path.as_ref())
    }

    fn start(workspace: &StudioWorkspace, drives: u32) -> Self {
        let paths: BTreeSet<_> = Self::paths(workspace).cloned().collect();
        if paths.is_empty() || (!cfg!(target_os = "macos") && drives == 0) {
            return Self::default();
        }
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("voidcast-preflight-files".into())
            .spawn(move || {
                // A stalled volume must not accumulate workers when preflight is reopened.
                static SCAN: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let Ok(_guard) = SCAN.try_lock() else {
                    return;
                };
                for path in paths {
                    let result = local_file_state(&path, drives);
                    if tx.send((path, result)).is_err() {
                        break;
                    }
                }
            });
        Self {
            results: HashMap::new(),
            pending: Some(rx),
        }
    }

    fn ready(&mut self, elapsed: Duration) -> bool {
        let Some(rx) = &self.pending else {
            return true;
        };
        loop {
            match rx.try_recv() {
                Ok((path, status)) => {
                    self.results.insert(path, status);
                }
                Err(mpsc::TryRecvError::Empty) if elapsed < Duration::from_secs(3) => return false,
                Err(_) => {
                    self.pending = None;
                    return true;
                }
            }
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct MediaIssues {
    active: Vec<String>,
    offline: Vec<String>,
    unknown: Vec<String>,
    parked: Vec<String>,
    unbound_audio: Vec<String>,
}

impl MediaIssues {
    fn collect(
        ws: &StudioWorkspace,
        scan: &MediaScan,
        player: impl Fn((u16, u16)) -> FileState,
    ) -> Self {
        let mut issues = Self::default();
        let matrix = &ws.clip_matrix;
        for (row, layer) in STAGE_LAYERS.into_iter().enumerate() {
            let current = matrix
                .active_slot_per_layer
                .get(layer as usize)
                .copied()
                .flatten();
            if current.is_some_and(|id| {
                matrix
                    .slots
                    .get(id as usize)
                    .is_none_or(|s| s.layer != layer || s.column >= ws.stage_columns())
            }) {
                issues.active.push(format!("L{} · ?", row + 1));
            }
            for col in 0..ws.stage_columns() {
                let Some(slot) = matrix.slot(layer, col) else {
                    continue;
                };
                let live = slot.active || current == Some(slot.id);
                let label = || {
                    format!(
                        "D{} L{} C{:02}",
                        col / DECK_COLUMNS + 1,
                        row + 1,
                        col % DECK_COLUMNS + 1
                    )
                };
                // Retyping a lane parks old clips without deleting them. Do
                // not probe these files or require confirmation to use the
                // new lane. Even an offline file blocks scene GO only when
                // routed, matching the workspace's scene plan.
                if !live
                    && ws.slot_kind(layer, col).is_some()
                    && !ws.slot_role_compatible(layer, col)
                {
                    issues.parked.push(label());
                    continue;
                }
                if slot.manual_only() {
                    // Never open a device, stat an LRC path or step a line in
                    // preflight. Shows deliberately reopen with unbound pads.
                    if !live
                        && slot
                            .audio_input
                            .as_ref()
                            .is_some_and(|p| p.source.is_none())
                    {
                        issues.unbound_audio.push(label());
                    } else if !ws.can_trigger_clip(layer, col)
                        || slot
                            .lyrics
                            .as_ref()
                            .is_some_and(|v| !v.valid() || (live && v.current_text().is_none()))
                    {
                        if live {
                            issues.active.push(label());
                        } else {
                            issues.offline.push(label());
                        }
                    }
                    continue;
                }
                let (file, playback) = if let Some(path) = &slot.media_path {
                    (
                        scan.results
                            .get(path)
                            .copied()
                            .unwrap_or(FileState::Unknown),
                        player((layer, col)),
                    )
                } else {
                    (FileState::Present, FileState::Present) // Procedural and effect pads need no file.
                };
                let invalid = slot.offline_path.is_some()
                    || file == FileState::Missing
                    || playback == FileState::Missing
                    || slot
                        .media_path
                        .as_ref()
                        .is_some_and(|s| s.trim().is_empty());
                if live
                    && (invalid
                        || !ws.can_trigger_clip(layer, col)
                        || (slot.media_path.is_none()
                            && slot.shader_kind.is_none()
                            && slot.effect_clip.is_none()))
                {
                    issues.active.push(label());
                } else if invalid {
                    issues.offline.push(label());
                } else if file == FileState::Unknown || (live && playback == FileState::Unknown) {
                    issues.unknown.push(label());
                }
            }
        }
        issues
    }

    fn append(&self, checks: &mut Vec<PreflightCheck>, locale: Locale) {
        let t = |zh, en| if locale == Locale::ZhCn { zh } else { en };
        for (slots, level, title) in [
            (
                &self.active,
                CheckLevel::Error,
                crate::msg::with(crate::msg::desk::ACTIVE_CLIP_INVALID_OFFLINE_FAILED_PLAY, t),
            ),
            (
                &self.offline,
                CheckLevel::Recommendation,
                crate::msg::with(crate::msg::desk::BACKUP_CLIPS_UNAVAILABLE_CHECK_RELINK_THEM, t),
            ),
            (
                &self.unknown,
                CheckLevel::Recommendation,
                crate::msg::with(crate::msg::desk::FILE_STATUS_UNKNOWN_TIMEOUT_NON_LOCAL, t),
            ),
            (
                &self.unbound_audio,
                CheckLevel::Information,
                crate::msg::with(crate::msg::desk::AUDIO_PADS_ARE_UNASSIGNED_CHOOSE_LOCAL, t),
            ),
            (
                &self.parked,
                CheckLevel::Information,
                crate::msg::with(crate::msg::desk::THESE_PADS_ARE_PARKED_SWITCH_BACK, t),
            ),
        ] {
            if !slots.is_empty() {
                checks.push(PreflightCheck {
                    level,
                    title: title.into(),
                    detail: {
                        let total = slots.len();
                        let shown = slots[..total.min(4)].join(" · ");
                        crate::msg::desk::TOTAL!(locale == Locale::EnUs, shown = shown, total = total)
                    },
                });
            }
        }
        if self == &Self::default() {
            checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::desk::MEDIA_STATUS, t).into(),
                detail: crate::msg::with(crate::msg::desk::NO_OFFLINE_CLIPS_PLAYBACK_ERRORS_FOUND, t).into(),
            });
        }
    }
}

struct PreflightReport {
    checks: Vec<PreflightCheck>,
    outputs: OutputStatus,
    media: MediaIssues,
}

impl PreflightReport {
    fn build(
        metrics: ResourceMetrics,
        gpu_accelerated: bool,
        driver_info: &str,
        delay_ms: u16,
        program_size: [u32; 2],
        outputs: OutputStatus,
        locale: Locale,
    ) -> Self {
        let t = |zh, en| if locale == Locale::ZhCn { zh } else { en };
        let mut checks = Vec::new();
        let buffer_bytes = delay_memory(program_size, delay_ms);
        let required_memory = MIN_FREE_MEMORY.saturating_add(buffer_bytes);
        let memory_detail = if metrics.memory_total > 0 {
            let free = format_bytes(metrics.memory_available);
            let total = format_bytes(metrics.memory_total);
            crate::msg::desk::AVAILABLE_TOTAL!(locale == Locale::EnUs, free = free, total = total)
        } else {
            crate::msg::with(crate::msg::desk::AVAILABLE_MEMORY_UNKNOWN, t).into()
        };
        if metrics.memory_total == 0 || metrics.memory_available < required_memory {
            checks.push(PreflightCheck {
                level: CheckLevel::Error,
                title: crate::msg::with(crate::msg::desk::NOT_ENOUGH_AVAILABLE_MEMORY, t).into(),
                detail: {
                    let needed = format_bytes(required_memory);
                    crate::msg::desk::NEED_INCLUDING_DELAY_BUFFER!(locale == Locale::EnUs, memory_detail = memory_detail, needed = needed)
                },
            });
        } else if metrics.memory_available < 2 * 1024 * 1024 * 1024 {
            checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: crate::msg::with(crate::msg::desk::LOW_AVAILABLE_MEMORY, t).into(),
                detail: format!(
                    "{memory_detail} · {}",
                    crate::msg::with(crate::msg::desk::CLOSE_MEMORY_INTENSIVE_APPS, t)
                ),
            });
        } else {
            checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::desk::AVAILABLE_MEMORY, t).into(),
                detail: memory_detail,
            });
        }

        match metrics.cache_free {
            None => checks.push(PreflightCheck {
                level: CheckLevel::Error,
                title: crate::msg::with(crate::msg::desk::CACHE_DRIVE_SPACE_UNKNOWN, t).into(),
                detail: crate::msg::with(crate::msg::desk::CANNOT_READ_CACHE_DRIVE_AIR_BLOCKED, t)
                .into(),
            }),
            Some(free) if free < MIN_CACHE_FREE => checks.push(PreflightCheck {
                level: CheckLevel::Error,
                title: crate::msg::with(crate::msg::desk::NOT_ENOUGH_CACHE_DRIVE_SPACE, t).into(),
                detail: {
                    let available = format_bytes(free);
                    let needed = format_bytes(MIN_CACHE_FREE);
                    crate::msg::desk::FREE_REQUIRED!(locale == Locale::EnUs, available = available, needed = needed)
                },
            }),
            Some(free) if free < RECOMMENDED_CACHE_FREE => checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: crate::msg::with(crate::msg::desk::LOW_CACHE_DRIVE_SPACE, t).into(),
                detail: format!(
                    "{} {} · {}",
                    crate::msg::with(crate::msg::desk::FREE, t),
                    format_bytes(free),
                    crate::msg::with(crate::msg::desk::KEEP_AT_LEAST_4_GIB_FREE, t)
                ),
            }),
            Some(free) => checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::desk::CACHE_DRIVE_SPACE, t).into(),
                detail: format!("{} {}", crate::msg::with(crate::msg::desk::FREE_AIR, t), format_bytes(free)),
            }),
        }

        if !gpu_accelerated {
            checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: crate::msg::with(crate::msg::desk::GPU_ACCELERATION_OFF, t).into(),
                detail: crate::msg::with(crate::msg::desk::COMPLEX_SCENES_MAY_MISS_TARGET_FRAME, t).into(),
            });
        } else if driver_info.trim().is_empty() {
            checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: crate::msg::with(crate::msg::desk::GPU_DRIVER_VERSION_UNKNOWN, t).into(),
                detail: crate::msg::with(crate::msg::desk::CHECK_DRIVER_UPDATES_GPU_MANUFACTURERS_UTILITY, t)
                .into(),
            });
        } else {
            checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::desk::GPU_RENDERER_READY, t).into(),
                detail: format!("{} · {}", crate::msg::with(crate::msg::desk::DRIVER_VERSION, t), driver_info.trim()),
            });
        }

        if !metrics.rates_ready {
            checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::shared::SYSTEM_CPU, t).into(),
                detail: crate::msg::with(crate::msg::desk::CPU_USAGE_NEEDS_TWO_VALID_SAMPLES, t)
                .into(),
            });
        } else if metrics.cpu_percent >= 90.0 {
            checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: crate::msg::with(crate::msg::desk::HIGH_CPU_USAGE, t).into(),
                detail: format!(
                    "{:.0}% · {}",
                    metrics.cpu_percent,
                    crate::msg::with(crate::msg::desk::PAUSE_BACKGROUND_TASKS, t)
                ),
            });
        } else {
            checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: crate::msg::with(crate::msg::shared::SYSTEM_CPU, t).into(),
                detail: format!("{:.0}%", metrics.cpu_percent),
            });
        }

        if delay_ms > 0 {
            let exceeds = buffer_bytes > MAX_DELAY_BYTES;
            checks.push(PreflightCheck {
                level: if exceeds {
                    CheckLevel::Error
                } else {
                    CheckLevel::Information
                },
                title: if exceeds {
                    crate::msg::with(crate::msg::desk::OUTPUT_DELAY_EXCEEDS_512_MIB_LIMIT, t)
                } else {
                    crate::msg::with(crate::msg::shared::OUTPUT_DELAY, t)
                }
                .into(),
                detail: format!(
                    "{}×{} · {} s · {} {} · {}",
                    program_size[0],
                    program_size[1],
                    delay_ms as f32 / 1_000.0,
                    crate::msg::with(crate::msg::desk::APPROX, t),
                    format_bytes(buffer_bytes),
                    if exceeds {
                        crate::msg::with(crate::msg::desk::SHORTEN_DELAY_REDUCE_PROGRAM_RESOLUTION, t)
                    } else {
                        crate::msg::with(crate::msg::desk::BUFFER_MUST_FILL_BEFORE_FIRST_FRAME, t)
                    }
                ),
            });
        }
        let pending = outputs.requested != outputs.ready;
        let warning = outputs.writer_warning(locale);
        let stalled = warning.is_some();
        checks.push(PreflightCheck {
            level: if pending || stalled {
                CheckLevel::Recommendation
            } else {
                CheckLevel::Information
            },
            title: warning.unwrap_or_else(|| {
                if pending {
                    crate::msg::with(crate::msg::desk::OUTPUTS_STARTING_BUFFERING, t)
                } else {
                    crate::msg::with(crate::msg::desk::OUTPUTS, t)
                }
                .into()
            }),
            detail: if stalled {
                format!(
                    "{} · {}",
                    outputs.label(),
                    crate::msg::with(crate::msg::desk::PREVIOUS_FRAME_MAY_STILL_BE_VISIBLE_AIR, t)
                )
            } else if outputs.requested.any() {
                format!(
                    "{} · {}",
                    outputs.label(),
                    crate::msg::with(crate::msg::desk::MEANS_PENDING_STAGE_RECEIVER_PICTURES_ARE, t)
                )
            } else {
                crate::msg::with(crate::msg::desk::NO_EXTERNAL_OUTPUT_ACTIVE_ENTERING_AIR, t)
                .into()
            },
        });
        Self {
            checks,
            outputs,
            media: MediaIssues::default(),
        }
    }

    // Keep approval semantics independent from presentation. Errors win,
    // then advice, then information. Within each severity show the current
    // performance (including lost sources) before routine machine status.
    fn prioritize(&mut self, system_count: usize) {
        self.checks.rotate_left(system_count);
        self.checks.sort_by_key(|check| match check.level {
            CheckLevel::Error => 0,
            CheckLevel::Recommendation => 1,
            CheckLevel::Information => 2,
        });
    }

    // A GPU fallback is temporary. The same delay must be storable with
    // the original canvas, or confirming preflight would break later saves.
    fn check_compatibility_size(
        &mut self,
        current: [u32; 2],
        saved: [u32; 2],
        delay_ms: u16,
        locale: Locale,
    ) {
        if current == saved {
            return;
        }
        let exceeds = delay_memory(saved, delay_ms) > MAX_DELAY_BYTES;
        let [w, h] = current;
        let [sw, sh] = saved;
        let (title, detail) = match (locale, exceeds) {
            (Locale::ZhCn, true) => (
                "原尺寸的延迟缓冲会超过 512 MiB",
                format!("已保存 {sw}×{sh}，本次使用 {w}×{h}。请缩短延迟，或先在输出设置里保存当前尺寸。"),
            ),
            (Locale::ZhCn, false) => (
                "本次使用兼容尺寸",
                format!("当前 {w}×{h}，原设置 {sw}×{sh} 已保留。"),
            ),
            (_, true) => (
                "Delay exceeds 512 MiB at the saved size",
                format!("Saved {sw}×{sh}, active {w}×{h}. Shorten the delay or save the current size in Outputs."),
            ),
            (_, false) => (
                "Using a fallback size",
                format!("Current {w}×{h}. Saved {sw}×{sh} is unchanged."),
            ),
        };
        self.checks.push(PreflightCheck {
            level: if exceeds { CheckLevel::Error } else { CheckLevel::Information },
            title: title.into(),
            detail,
        });
    }

    fn errors(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.level == CheckLevel::Error)
            .count()
    }
    fn recommendations(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.level == CheckLevel::Recommendation)
            .count()
    }
}

pub(super) struct OnAirPreflight {
    started: Instant,
    scroll: gpui::ScrollHandle,
    report: Option<PreflightReport>,
    review_started: Option<Instant>,
    review_changed: bool,
    initial_delay_ms: u16,
    proposed_delay_ms: u16,
    media: MediaScan,
}

#[derive(Debug, PartialEq, Eq)]
enum Approval {
    Wait,
    ResetCut,
    Enter,
}

impl OnAirPreflight {
    fn new(proposed_delay_ms: u16) -> Self {
        Self {
            started: Instant::now(),
            scroll: gpui::ScrollHandle::new(),
            report: None,
            review_started: None,
            review_changed: false,
            initial_delay_ms: proposed_delay_ms,
            proposed_delay_ms,
            media: MediaScan::default(),
        }
    }

    // Never re-time a primed queue, even when a sender is still warming up.
    // Delay edits and final approval both re-check the active sessions.
    fn propose_delay(
        &mut self,
        scan: Instant,
        active: u16,
        outputs: Sessions,
        reset: bool,
        next: u16,
    ) -> bool {
        if self.started != scan
            || self.initial_delay_ms != active
            || outputs.any()
            || reset
            || self.proposed_delay_ms == next
        {
            return false;
        }
        self.proposed_delay_ms = next;
        true
    }

    fn delay_current(&self, active: u16, outputs: Sessions, reset: bool) -> bool {
        self.initial_delay_ms == active
            && (self.proposed_delay_ms == active || (!outputs.any() && !reset))
    }

    fn scan(&mut self, workspace: &StudioWorkspace, drives: u32) {
        self.started = Instant::now();
        self.scroll = gpui::ScrollHandle::new();
        self.report = None;
        self.review_started = None;
        self.media = MediaScan::start(workspace, drives);
    }

    fn refresh_if_stale(&mut self, workspace: &StudioWorkspace, drives: u32, now: Instant) -> bool {
        if now.saturating_duration_since(self.started) < MEDIA_REVIEW_TTL
            || MediaScan::paths(workspace).next().is_none()
        {
            return false;
        }
        self.scan(workspace, drives);
        self.review_changed = true;
        true
    }

    // A review click must never double as authorization. Start a new interval
    // for each report and require a new press after the guard has elapsed.
    fn start_review(&mut self, now: Instant, clicks: usize) {
        if clicks != 1
            || self.review_started.is_some()
            || !self
                .report
                .as_ref()
                .is_some_and(|report| report.errors() == 0 && report.recommendations() > 0)
        {
            return;
        }
        self.review_started = Some(now);
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn review_ready_at(&self, now: Instant) -> bool {
        self.review_started
            .is_some_and(|start| now.saturating_duration_since(start) >= REVIEW_INTERVAL)
    }

    fn approve(&mut self, fresh: PreflightReport, cut: bool) -> Approval {
        self.approve_at(fresh, cut, Instant::now())
    }

    fn approve_at(&mut self, fresh: PreflightReport, cut: bool, now: Instant) -> Approval {
        let Some(previous) = &self.report else {
            return Approval::Wait;
        };
        // A modal can stay open indefinitely. Never approve a new error or
        // silently carry a review of one warning across to a different one.
        if previous.outputs != fresh.outputs
            || previous.errors() > 0
            || fresh.errors() > 0
            || previous.media != fresh.media
            || fresh.checks.iter().any(|check| {
                check.level == CheckLevel::Recommendation
                    && !previous
                        .checks
                        .iter()
                        .any(|prior| prior.level == check.level && prior.title == check.title)
            })
        {
            self.report = Some(fresh);
            self.scroll = gpui::ScrollHandle::new();
            self.review_started = None;
            self.review_changed = true;
            return Approval::Wait;
        }
        if previous.recommendations() > 0 && !self.review_ready_at(now) {
            return Approval::Wait;
        }
        if cut {
            Approval::ResetCut
        } else {
            Approval::Enter
        }
    }
}

/// Retire the logical request as well as stopping the device. An unbypass
/// or a subsequent poll must not reopen a microphone after an emergency cut.
fn inhibit_performance(ws: &mut StudioWorkspace) {
    // Blackout itself does not suspend the transport. A hard cut must
    // disarm delayed changes before releasing Freeze, without discarding
    // a draft the operator may still want to review after the stop.
    ws.cancel_take();
    ws.arena.audition.next_beat = false;
    ws.arena.freeze_hold = false;
    ws.arena.show_test_card = false;
    ws.arena.blackout = true;
    ws.arena.drum.clear();
    ws.arena.audio_reaction = None;
    if let Some((layer, _, _)) = ws.active_audio_input() {
        ws.eject_arena_layer(layer);
    }
}

impl VoidCastStudioView {
    pub(super) fn output_sessions(&self) -> Sessions {
        Sessions {
            stage: self.stage_output.session(),
            ndi: self.network_panel.ndi_session(),
            spout: self.network_panel.spout.output_session(),
        }
    }

    fn output_status(&self) -> OutputStatus {
        let requested = self.output_sessions();
        OutputStatus::new(
            requested,
            self.ready_outputs(requested),
            self.network_panel.ndi_status().map(|status| status.traffic),
            self.network_panel.spout.output_waiting(Instant::now()),
        )
    }

    // VCT1 reports first local submission, not a live throughput guarantee.
    fn ready_outputs(&self, requested: Sessions) -> Sessions {
        let mut ready = self.output_delay.released.intersect(requested);
        if !self.network_panel.ndi_live() {
            ready.ndi = None;
        }
        if !self.network_panel.spout.output_live() {
            ready.spout = None;
        }
        ready
    }

    // Used by the output settings on all platforms and by Windows local status.
    pub(super) fn output_masks(&self) -> (u32, u32) {
        let mask = |s: Sessions| {
            u32::from(s.stage.is_some())
                | (u32::from(s.ndi.is_some()) << 1)
                | (u32::from(s.spout.is_some()) << 2)
        };
        let requested = self.output_sessions();
        (mask(requested), mask(self.ready_outputs(requested)))
    }

    pub(super) fn has_outputs(&self) -> bool {
        self.output_sessions().any()
    }

    pub(super) fn output_tally(&self) -> String {
        let status = self.output_status();
        if self.emergency_cut_latched {
            self.tr(crate::msg::desk::CUT_BLACK_LOCKED_OUTPUTS_OFF)
            .to_owned()
        } else if let Some(warning) = status.writer_warning(self.locale) {
            format!(
                "{warning} · {}",
                self.tr(crate::msg::desk::PREVIOUS_FRAME_MAY_STILL_BE_VISIBLE)
            )
        } else if !status.requested.any() {
            self.tr(crate::msg::desk::NO_EXTERNAL_OUTPUTS).to_owned()
        } else {
            let title = if status.requested == status.ready {
                self.tr(crate::msg::desk::LOCAL_OUTPUTS)
            } else {
                self.tr(crate::msg::desk::LOCAL_OUTPUTS_STARTING_WARMING)
            };
            format!("{title} · {}", status.label())
        }
    }

    pub(super) fn show_output_guard(&self) -> bool {
        self.workspace.mode != StudioMode::OnAir
            && (self.emergency_cut_latched || self.has_outputs())
    }

    // Outside the workspace, so a drawer or preflight cannot cover the cut.
    pub(super) fn render_output_guard(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let delay = self.prefs.output_delay_ms;
        let mut row = h_flex()
            .w_full()
            .h(px(OUTPUT_GUARD_HEIGHT))
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(10.))
            .items_center()
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                self.heading(self.output_tally())
                    .text_size(px(12.))
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .truncate()
                    .min_w_0(),
            );
        if self.emergency_cut_latched {
            return row;
        }
        row = row.child(
            self.body_text(format!(
                "{} · {} {:.2}s",
                self.tr(crate::msg::desk::OUTPUTS_REMAIN_ENABLED_STUDIO),
                self.tr(crate::msg::shared::DELAY),
                delay as f32 / 1000.
            ))
            .truncate()
            .flex_1()
            .min_w_0(),
        );
        row.child(
            self.cut_button(
                "authoring-cut",
                self.tr(crate::msg::desk::EMERGENCY_CUT_CTRL_SHIFT_F12),
                cx,
            ),
        )
    }

    pub(super) fn dispatch_program(&mut self) {
        self.observe_program_pass();
        if self.emergency_cut_latched {
            return;
        }
        let Some(image) = self.gpu.program_image.clone() else {
            return;
        };
        let sessions = self.output_sessions();
        let Some(frame) = self.output_delay.push(
            image,
            sessions,
            self.workspace.arena.blackout || self.gpu.program_black(),
            self.workspace.arena.show_test_card,
            self.workspace.arena.master_opacity,
            Instant::now(),
        ) else {
            return;
        };
        if frame.targets.ndi.is_some() {
            self.push_ndi_frame(&frame.image);
        }
        if frame.targets.spout.is_some() {
            self.network_panel.spout.push(&frame.image);
        }
        if let Some(id) = frame.targets.stage {
            self.stage_output
                .push_frame(id, frame.image, frame.test_overlay);
        }
    }

    fn hold_action(&self) -> HoldAction {
        if self.workspace.mode == StudioMode::OnAir {
            if self.on_air_hold.armed() {
                HoldAction::ConfirmExit
            } else {
                HoldAction::Unlock
            }
        } else if self.emergency_cut_latched {
            HoldAction::Reset
        } else {
            HoldAction::Preflight
        }
    }

    pub(super) fn hold_caption(&self, label: &'static str) -> String {
        let now = Instant::now();
        if let Some(left) = self.on_air_hold.remaining(now) {
            let millis = left.as_millis();
            return format!("{label} · {}.{} s", millis / 1000, (millis % 1000) / 100);
        }
        let hint = self.tr(crate::msg::desk::HOLD_3S);
        if let Some(deadline) = self.on_air_hold.confirm_until {
            let seconds = deadline
                .saturating_duration_since(now)
                .as_millis()
                .div_ceil(1000);
            return format!("{label} · 2/2 · {seconds}s");
        }
        format!("{label} · {hint}")
    }

    pub(super) fn hold_button(
        &self,
        button: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let action = self.hold_action();
        let hold = &self.on_air_hold;
        let ticking = hold.press.is_some() || hold.armed();
        let down = cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
            if window.is_window_active() && this.hold_action() == action {
                this.cancel_auto_folder();
                this.on_air_hold.begin(action, Instant::now());
                cx.notify();
            }
            cx.stop_propagation();
        });
        let cancel = cx.listener(|this, _: &(), _, cx| {
            if this.on_air_hold.press.is_some() {
                this.on_air_hold.cancel_press();
                cx.notify();
            }
        });
        let advance = cx.listener(Self::advance_on_air_hold);
        let release = cx.listener(Self::advance_on_air_hold);
        let progress = hold
            .remaining(Instant::now())
            .map(|left| 1. - left.as_secs_f32() / HOLD_TIME.as_secs_f32());

        button
            .relative()
            .whitespace_nowrap()
            .when_some(progress, |button, fraction| {
                button.child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .h(px(3.))
                        .w(gpui::relative(fraction))
                        .bg(to_gpui_rgb(self.theme.palette.arena_amber())),
                )
            })
            .child(
                gpui::canvas(
                    |bounds, window, _| {
                        window
                            .insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                            .id
                    },
                    move |_, id, window, _| {
                        // Install capture handlers even on idle frames. A quick down/up
                        // may both arrive before GPUI paints the first progress frame.
                        window.on_mouse_event(
                            move |ev: &gpui::MouseDownEvent, phase, window, cx| {
                                if phase.bubble()
                                    && ev.button == gpui::MouseButton::Left
                                    && id.is_hovered(window)
                                {
                                    down(ev, window, cx);
                                }
                            },
                        );
                        window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                            if phase.capture() && ev.button == gpui::MouseButton::Left {
                                release(&(id, true), window, cx);
                            }
                        });
                        let cancel = std::rc::Rc::new(cancel);
                        let leave = cancel.clone();
                        window.on_mouse_event(
                            move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase.capture() && (!ev.dragging() || !id.is_hovered(window)) {
                                    cancel(&(), window, cx);
                                }
                            },
                        );
                        window.on_mouse_event(
                            move |_: &gpui::MouseExitEvent, phase, window, cx| {
                                if phase.capture() {
                                    leave(&(), window, cx);
                                }
                            },
                        );
                        if ticking {
                            window.on_next_frame(move |window, cx| {
                                advance(&(id, false), window, cx);
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    pub(super) fn cancel_safety_gesture(&mut self) {
        self.on_air_hold = SafetyHold::default();
    }

    fn advance_on_air_hold(
        &mut self,
        &(id, released): &(gpui::HitboxId, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let holding = self.on_air_hold.press.is_some();
        if !holding && !self.on_air_hold.armed() && !self.on_air_hold.wait_for_up {
            return;
        }
        if !window.is_window_active()
            || self.beginner_practice
            || self.preflight.is_some()
            || self.show_guard.reviewing()
        {
            self.cancel_safety_gesture();
            cx.notify();
            return;
        }
        let inside = id.is_hovered(window) && (released || owns_hold_pointer(window));
        let action = self.hold_action();
        let armed = self.on_air_hold.armed();
        let done = self
            .on_air_hold
            .advance(action, inside, released, Instant::now());
        if !released || holding || armed != self.on_air_hold.armed() {
            cx.notify();
        }
        let Some(done) = done else {
            if holding && released && inside && armed == self.on_air_hold.armed() {
                self.flash(self.tr(crate::msg::desk::KEEP_HOLDING_3_SECONDS));
            }
            return;
        };
        self.focus_handle.focus(window);
        match done {
            HoldAction::Preflight | HoldAction::Reset => self.begin_on_air_preflight(cx),
            HoldAction::Unlock => self.flash(self.tr(crate::msg::desk::RELEASE_THEN_HOLD_AGAIN_3_SECONDS)),
            HoldAction::ConfirmExit => {
                self.auto_reset();
                self.workspace.exit_on_air();
                self.stage_output.set_on_air(false);
                self.picture_guard.reset();
            }
        }
    }

    pub(super) fn emergency_cut(&mut self, cx: &mut Context<Self>) {
        // Cut the actual destinations before any capture/AI/queue cleanup.
        // In particular an audio driver must not delay revoking NDI.
        self.launch.clear();
        self.stage_press = Default::default();
        self.emergency_cut_latched = true;
        self.dmx.set_manual(true);
        self.network_panel.emergency_stop_outputs();
        self.stage_output.close();
        self.auto_reset();
        self.stop_click_monitor();
        self.output_delay.clear();
        self.output_settings.cancel();
        self.cancel_pending_warm_stills();
        self.cancel_safety_gesture();
        self.preflight = None;
        self.stop_auto_drum();
        self.close_pad_editor();
        self.show_guard.cancel();
        self.picture_guard.reset();
        self.stage_disconnected = false;
        self.workspace.arena.show_shortcuts = false;
        self.domo.close();
        self.coach.pause();
        inhibit_performance(&mut self.workspace);
        #[cfg(any(windows, target_os = "macos"))]
        self.release_audio_pad();
        self.network_panel.stop_all_inputs(&mut self.gpu);
        self.flash(self.tr(crate::msg::desk::EMERGENCY_CUT_ALL_EXTERNAL_OUTPUTS_STOPPED));
        cx.notify();
    }

    pub(super) fn live_metrics(&self) -> ResourceMetrics {
        self.resources.snapshot()
    }

    pub(super) fn begin_on_air_preflight(&mut self, cx: &mut Context<Self>) {
        self.cancel_auto_folder();
        self.network_panel.meter.cancel();
        self.cancel_safety_gesture();
        if super::beginner_blocks_external_output(self.beginner_practice) {
            self.flash(self.tr(crate::msg::desk::END_LOCAL_PRACTICE_BEFORE_PREFLIGHT_EMERGENCY));
            cx.notify();
            return;
        }
        if !self.show_action_allowed(false, cx) {
            return;
        }
        if self.workspace.arena.show_midi_map && !self.emergency_cut_latched {
            self.flash(self.tr(crate::msg::desk::MIDI_LEARN_PRESS_M_CHECK_CONTROLS));
            cx.notify();
            return;
        }
        self.auto_stop();
        self.cancel_pending_warm_stills();
        self.stop_auto_drum();
        self.close_pad_editor();
        self.workspace.arena.drum.cancel_local();
        self.cancel_midi_assignment();
        self.midi_router.cancel_learn();
        let mut state = OnAirPreflight::new(self.prefs.output_delay_ms);
        state.scan(&self.workspace, self.resources.snapshot().local_drives);
        self.preflight = Some(state);
        cx.notify();
    }

    fn preflight_report(
        &self,
        metrics: ResourceMetrics,
        state: &OnAirPreflight,
    ) -> PreflightReport {
        let mut report = PreflightReport::build(
            metrics,
            self.gpu.is_gpu_accelerated(),
            self.gpu.driver_info(),
            state.proposed_delay_ms,
            self.workspace.arena.program_size(),
            self.output_status(),
            self.locale,
        );
        report.check_compatibility_size(
            self.workspace.arena.program_size(),
            self.prefs.program_size,
            state.proposed_delay_ms,
            self.locale,
        );
        report.media = MediaIssues::collect(&self.workspace, &state.media, |key| {
            if self.gpu.media_error(key).is_some() {
                FileState::Missing
            } else if self
                .workspace
                .clip_matrix
                .slot(key.0, key.1)
                .and_then(|slot| self.gpu.media_info(slot))
                .is_some()
            {
                FileState::Present
            } else {
                FileState::Unknown
            }
        });
        let system_count = report.checks.len();
        #[cfg(any(windows, target_os = "macos"))]
        for detail in self.preflight_audio_pads() {
            report.checks.push(PreflightCheck {
                level: CheckLevel::Information,
                title: self.tr(crate::msg::desk::AUDIO_PADS).into(),
                detail,
            });
        }
        report.media.append(&mut report.checks, self.locale);
        #[cfg(windows)]
        if self.network_panel.capture.monitoring_only() {
            report.checks.push(PreflightCheck {
                level: CheckLevel::Error,
                title: self.tr(crate::msg::desk::LOCAL_CAPTURE_STILL_PREVIEW).into(),
                detail: self.tr(crate::msg::desk::F8_ROUTE_PREVIEW_LAYER_STOP_LOCAL).into(),
            });
        }
        if let Some(i) = self
            .gpu
            .live_input_layer()
            .and_then(|l| STAGE_LAYERS.iter().position(|&v| v == l))
        {
            report.checks.push(PreflightCheck {
                level: CheckLevel::Recommendation,
                title: format!("{} L{}", self.tr(crate::msg::desk::LIVE_INPUT_OVERRIDES), i + 1),
                detail: self.tr(crate::msg::desk::CLIP_CHANGES_WILL_NOT_REPLACE_LIVE).into(),
            });
        }
        report.prioritize(system_count);
        report
    }

    pub(super) fn update_on_air_preflight(&mut self) {
        let Some(state) = self.preflight.as_mut() else {
            return;
        };
        let elapsed = state.started.elapsed();
        if state.report.is_some()
            || elapsed < Duration::from_millis(1_800)
            || !state.media.ready(elapsed)
        {
            return;
        }
        let metrics = self.resources.snapshot();
        if metrics.memory_total == 0 && state.started.elapsed() < Duration::from_secs(5) {
            return;
        }
        let Some(mut state) = self.preflight.take() else {
            return;
        };
        state.report = Some(self.preflight_report(metrics, &state));
        self.preflight = Some(state);
    }

    fn confirm_preflight(&mut self, cx: &mut Context<Self>) {
        let Some(mut state) = self.preflight.take() else {
            return;
        };
        let metrics = self.resources.snapshot();
        if !state.delay_current(
            self.prefs.output_delay_ms,
            self.output_sessions(),
            self.emergency_cut_latched,
        ) {
            state = OnAirPreflight::new(self.prefs.output_delay_ms);
            state.scan(&self.workspace, metrics.local_drives);
            state.review_changed = true;
            self.preflight = Some(state);
            cx.notify();
            return;
        }
        if state.refresh_if_stale(&self.workspace, metrics.local_drives, Instant::now()) {
            self.preflight = Some(state);
            cx.notify();
            return;
        }
        let report = self.preflight_report(metrics, &state);
        match state.approve(report, self.emergency_cut_latched) {
            Approval::Wait => {
                self.preflight = Some(state);
                cx.notify();
                return;
            }
            Approval::ResetCut => {
                // Reset only the inhibit. Keep black, remain in Authoring,
                // and never recreate any of the three output transports.
                self.workspace.arena.blackout = true;
                self.output_delay.clear();
                self.emergency_cut_latched = false;
                self.flash(self.tr(crate::msg::desk::CUT_RESET_STILL_BLACK_START_OUTPUTS));
            }
            Approval::Enter => {
                if !self.show_action_allowed(false, cx) {
                    return;
                }
                let previous = self.prefs.output_delay_ms;
                if previous != state.proposed_delay_ms {
                    // Validate before saving. Do not lock the desk or touch
                    // the running queue if the preferences write fails.
                    if let Err(error) = self.workspace.preflight.validate() {
                        self.flash(error.to_string());
                        cx.notify();
                        return;
                    }
                    self.prefs.output_delay_ms = state.proposed_delay_ms;
                    if !self.try_save_preferences() {
                        self.prefs.output_delay_ms = previous;
                        cx.notify();
                        return;
                    }
                    self.output_delay.set_delay(state.proposed_delay_ms);
                }
                if let Err(error) = self.workspace.enter_on_air() {
                    self.flash(error.to_string());
                    cx.notify();
                    return;
                }
                self.stage_output.set_on_air(true);
                self.picture_guard.reset();
                self.drawer = None;
                self.auto_enter_show();
                // A change of layout is not consent to start launching from taps.
                self.launch.clear();
                self.workspace.arena.show_shortcuts = false;
                self.track_rename_index = None;
                self.midi_router.cancel_learn();
            }
        }
        self.cancel_safety_gesture();
        cx.notify();
    }

    fn preflight_delay_controls(&self, state: &OnAirPreflight, cx: &mut Context<Self>) -> Div {
        let scan = state.started;
        let locked = self.has_outputs() || self.emergency_cut_latched;
        let caption = if self.emergency_cut_latched {
            self.tr(crate::msg::desk::RESET_KEEPS_CURRENT_DELAY)
        } else if locked {
            self.tr(crate::msg::desk::STOP_ALL_OUTPUTS_BEFORE_CHANGING_DELAY)
        } else {
            self.tr(crate::msg::desk::APPLIES_STAGE_NDI_SPOUT_CONFIRMATION_PREVIEW)
        };
        let row = h_flex()
            .w_full()
            .flex_shrink_0()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(154.))
                    .gap(px(1.))
                    .child(self.heading(self.tr(crate::msg::shared::OUTPUT_DELAY)))
                    .child(self.body_text(caption).w_full()),
            );
        if locked {
            return row.child(self.heading(format!("{} ms", self.prefs.output_delay_ms)));
        }
        let mut choices = h_flex().max_w_full().gap(px(6.)).flex_wrap();
        for delay in [0u16, 250, 500, 1_000, 2_000, 4_000] {
            let active = state.proposed_delay_ms == delay;
            let label: SharedString = if delay == 0 {
                self.tr(crate::msg::shared::OFF_MODELS).into()
            } else {
                format!("{} s", delay as f32 / 1_000.0).into()
            };
            choices = choices.child(
                self.keycap(format!("preflight-delay-{delay}"), label, active)
                    .h(px(30.))
                    .w(px(58.))
                    .px(px(3.))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if !window.is_window_active() || ev.click_count() != 1 {
                            return;
                        }
                        let sessions = this.output_sessions();
                        let Some(state) = this.preflight.as_mut() else {
                            return;
                        };
                        if state.propose_delay(
                            scan,
                            this.prefs.output_delay_ms,
                            sessions,
                            this.emergency_cut_latched,
                            delay,
                        ) {
                            state.scan(&this.workspace, this.resources.snapshot().local_drives);
                            state.review_changed = false;
                            cx.notify();
                        }
                    })),
            );
        }
        row.child(choices)
    }

    pub(super) fn render_on_air_preflight(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        use gpui_component::scroll::{Scrollbar, ScrollbarShow};
        let p = self.theme.palette;
        let Some(state) = self.preflight.as_ref() else {
            return div().id("preflight-empty");
        };
        let report = state.report.as_ref();
        let errors = report.map_or(0, PreflightReport::errors);
        let warnings = report.map_or(0, PreflightReport::recommendations);
        let scan = state.started;
        let review = state.review_started;
        let reviewed = review.is_some() && errors == 0 && warnings > 0;
        let reset = self.emergency_cut_latched;
        let guard = if self.show_output_guard() {
            OUTPUT_GUARD_HEIGHT
        } else {
            0.
        };
        let width = (self.window_size.0 - 40.).clamp(1., 800.);
        // Leave the emergency strip outside the overlay. Allocate a definite
        // height; only the checks may shrink or scroll, never the controls.
        let height = (self.window_size.1 - guard - 40.)
            .clamp(1., if report.is_some() { 688. } else { 260. });
        let title = if reset {
            self.tr(crate::msg::desk::RESET_EMERGENCY_CUT)
        } else {
            self.tr(crate::msg::desk::AIR_PREFLIGHT)
        };
        let subtitle = if reset {
            self.tr(crate::msg::desk::RESET_KEEPS_SCREEN_BLACK_STUDIO_START)
        } else if report.is_some_and(|r| !r.outputs.requested.any()) {
            self.tr(crate::msg::desk::NO_EXTERNAL_OUTPUT_ACTIVE_ENTERING_AIR_2)
        } else {
            self.tr(crate::msg::desk::CHECK_PICTURE_STAGE_AT_RECEIVER_CHECK)
        };
        let header = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(crate::theme::ui_px(19.))
                            .child(title),
                    )
                    .child(self.body_text(subtitle).w_full()),
            )
            .child(
                self.keycap("preflight-close", self.tr(crate::msg::shared::CANCEL), false)
                    .h(px(32.))
                    .px(px(16.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preflight = None;
                        cx.notify();
                    })),
            );

        let mut card = v_flex()
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .gap(px(12.))
            .px(px(18.))
            .py(px(14.))
            .rounded(px(14.))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_control_hover()))
            .bg(to_gpui_rgb(p.arena_panel()))
            .shadow_lg()
            .child(header)
            .child(self.preflight_delay_controls(state, cx));
        if let Some(report) = report {
            let mut list = v_flex()
                .id("preflight-checks")
                .size_full()
                .min_h_0()
                .gap(px(6.))
                .pr(px(14.))
                .overflow_y_scroll()
                .track_scroll(&state.scroll);
            for check in &report.checks {
                let (color, badge) = match check.level {
                    CheckLevel::Error => (p.arena_red_text(), self.tr(crate::msg::desk::ERROR)),
                    CheckLevel::Recommendation => (p.arena_amber_text(), self.tr(crate::msg::desk::REVIEW)),
                    CheckLevel::Information => (p.arena_teal_bright(), self.tr(crate::msg::desk::INFO)),
                };
                list = list.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(10.))
                        .items_start()
                        .px(px(12.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(to_gpui_rgb(p.arena_well()))
                        .border_1()
                        .border_color(to_gpui_rgb(p.arena_seam()))
                        .child(
                            div()
                                .mt(px(5.))
                                .flex_shrink_0()
                                .size(px(7.))
                                .rounded(px(4.))
                                .bg(to_gpui_rgb(color)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(12.))
                                        .items_start()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(crate::theme::ui_px(13.))
                                                .child(check.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(crate::theme::compact_px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_gpui_rgb(color))
                                                .child(badge),
                                        ),
                                )
                                .child(self.body_text(check.detail.clone()).w_full()),
                        ),
                );
            }
            let scroll = &state.scroll;
            card = card.child(
                div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(list)
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(scroll)
                                .id("preflight-scrollbar")
                                .scrollbar_show(ScrollbarShow::Always),
                        ),
                    ),
            );
            let summary = format!(
                "{} {}   ·   {} {}   ·   {} {}",
                self.tr(crate::msg::desk::ERRORS),
                errors,
                self.tr(crate::msg::desk::REVIEW),
                warnings,
                self.tr(crate::msg::desk::INFO),
                report.checks.len().saturating_sub(errors + warnings)
            );
            let note = if reviewed {
                self.tr(crate::msg::desk::AFTER_REVIEWING_CONFIRM_BUTTON_LEFT)
            } else if state.review_changed {
                self.tr(crate::msg::desk::REPORT_CHANGED_REVIEW_AGAIN)
            } else if warnings > 0 && errors == 0 {
                self.tr(crate::msg::desk::WARNINGS_REQUIRE_SECOND_CONFIRMATION)
            } else if errors > 0 {
                self.tr(crate::msg::desk::FIX_ERRORS_RUN_CHECK_AGAIN)
            } else {
                self.tr(crate::msg::desk::NO_BLOCKING_ISSUES_FOUND)
            };
            let action = if errors > 0 {
                // This is a status, not a clickable confirmation.
                div()
                    .id("preflight-blocked")
                    .flex_shrink_0()
                    .text_color(to_gpui_rgb(p.arena_red_text()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.tr(crate::msg::desk::BLOCKED_BY_ERRORS))
            } else if warnings > 0 && !reviewed {
                self.keycap(
                    "preflight-force-arm",
                    self.tr(crate::msg::desk::REVIEW_WARNINGS),
                    false,
                )
                .on_click(cx.listener(
                    move |this, ev: &gpui::ClickEvent, window, cx| {
                        if window.is_window_active() {
                            if let Some(preflight) =
                                this.preflight.as_mut().filter(|s| s.started == scan)
                            {
                                preflight.start_review(Instant::now(), ev.click_count());
                                cx.notify();
                            }
                        }
                    },
                ))
            } else if reviewed && !state.review_ready_at(Instant::now()) {
                // No click handler here. A press started during this interval
                // cannot finish on the confirmation button after it appears.
                div()
                    .id("preflight-reading")
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.arena_well()))
                    .rounded(px(7.))
                    .text_size(crate::theme::compact_px(12.))
                    .text_color(to_gpui_rgb(p.arena_amber_text()))
                    .child(self.tr(crate::msg::desk::REVIEW_WARNINGS_AIR))
            } else {
                flat_btn(
                    "preflight-enter",
                    if reset {
                        self.tr(crate::msg::desk::RESET_STAY_BLACK)
                    } else if warnings > 0 {
                        self.tr(crate::msg::desk::GO_AIR_ANYWAY)
                    } else {
                        self.tr(crate::msg::desk::ENTER_AIR)
                    },
                    p.arena_red(),
                    p.destructive_foreground,
                    p.arena_red(),
                )
                .rounded(px(7.))
                .text_size(crate::theme::compact_px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(move |style| style.border_color(to_gpui_rgb(p.destructive_foreground)))
                .on_click(cx.listener(
                    move |this, ev: &gpui::ClickEvent, window, cx| {
                        if window.is_window_active()
                            && ev.click_count() == 1
                            && this
                                .preflight
                                .as_ref()
                                .is_some_and(|s| s.started == scan && s.review_started == review)
                        {
                            this.confirm_preflight(cx);
                        }
                    },
                ))
            };
            // Move the final action to the opposite side. The review button's
            // old hit area is now plain text, even on rapid repeated presses.
            let mut footer = h_flex()
                .when(reviewed, |row| row.flex_row_reverse())
                .w_full()
                .flex_shrink_0()
                .items_center()
                .border_t_1()
                .border_color(to_gpui_rgb(p.arena_seam()))
                .pt(px(10.))
                .gap(px(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(crate::theme::ui_px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(summary),
                        )
                        .child(
                            self.body_text(note)
                                .w_full()
                                .when(reviewed || state.review_changed, |n| {
                                    n.text_color(to_gpui_rgb(p.arena_amber_text()))
                                }),
                        ),
                );
            if f32::from(scroll.max_offset().height) > 1. {
                let more =
                    f32::from(scroll.max_offset().height) + f32::from(scroll.offset().y) > 1.;
                footer = footer.child(
                    self.keycap(
                        "preflight-page",
                        if more {
                            self.tr(crate::msg::desk::PAGE_DOWN)
                        } else {
                            self.tr(crate::msg::desk::BACK_TOP)
                        },
                        false,
                    )
                    .h(px(30.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(state) = &this.preflight {
                            let scroll = &state.scroll;
                            let delta = (f32::from(scroll.bounds().size.height) - 40.).max(1.);
                            let y = if more {
                                (f32::from(scroll.offset().y) - delta)
                                    .max(-f32::from(scroll.max_offset().height))
                            } else {
                                0.
                            };
                            scroll.set_offset(gpui::point(px(0.), px(y)));
                            cx.notify();
                        }
                    })),
                );
            }
            card = card.child(
                footer.child(
                    action
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(14.)),
                ),
            );
        } else {
            card = card.child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .justify_center()
                    .items_center()
                    .rounded(px(8.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .gap(px(4.))
                    .child(self.heading(self.tr(crate::msg::desk::CHECKING_MEDIA_OUTPUTS_SYSTEM_RESOURCES)))
                    .child(
                        self.body_text(format!("{:.1} s", state.started.elapsed().as_secs_f32())),
                    ),
            );
        }

        h_flex()
            .id("on-air-preflight-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(to_gpui_hsla_alpha(Color::hex(0x050708), 0.74))
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_includes_other_decks_but_not_unallocated_slots() {
        let mut ws = StudioWorkspace::new();
        ws.add_deck().unwrap();
        ws.assign_slot_media(0, 20, "local.mov".into(), "Scene".into(), "MOV".into(), (1, 1)).unwrap();
        ws.clip_matrix.slot_mut(3, 29).unwrap().offline_path = Some("lost.mov".into());
        ws.clip_matrix.slot_mut(3, 30).unwrap().offline_path = Some("hidden.mov".into());
        assert_eq!(MediaScan::paths(&ws).map(String::as_str).collect::<Vec<_>>(), ["local.mov"]);
        let issues = MediaIssues::collect(&ws, &MediaScan::default(), |_| FileState::Unknown);
        assert_eq!(issues.offline, ["D3 L3 C10"]);
    }

    #[test]
    fn preflight_reports_sparse_visible_tracks_and_skips_the_scratch_row() {
        let mut ws = StudioWorkspace::new();
        for col in 10..16 {
            ws.clip_matrix.slot_mut(3, col).unwrap().offline_path = Some("lost.mov".into());
        }
        ws.clip_matrix.slot_mut(2, 0).unwrap().offline_path = Some("scratch".into());
        ws.clip_matrix.trigger_slot(0, 0).unwrap(); // Active generator, not a file.
        let issues = MediaIssues::collect(&ws, &MediaScan::default(), |_| panic!("no media jobs"));
        assert_eq!(issues.offline.len(), 6);
        assert_eq!(issues.offline[0], "D2 L3 C01");
        assert!(issues.active.is_empty());
        let mut checks = vec![];
        issues.append(&mut checks, Locale::ZhCn);
        assert_eq!(checks[0].level, CheckLevel::Recommendation);
        assert!(checks[0].detail.contains("D2 L3 C04"));
        assert!(!checks[0].detail.contains("D2 L3 C05"));
    }

    fn fixture_input() -> crate::preferences::AudioInputSource {
        use crate::preferences::{AudioInputBackend, AudioInputSource};
        AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            host: String::new(),
            device: "private input".into(),
            sample_rate_hz: 48_000,
            buffer_ms: 100,
            channel_pair: 0,
            auto_gain: false,
            buffer_frames: 0,
            continuous: true,
        }
    }

    #[test]
    fn emergency_cut_disarms_pending_take_and_fx_even_when_clocks_keep_running() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.layer_strips[0].auto_transition_sec = 1.;
        ws.start_take_transition();
        ws.advance_playback(0.4);
        assert!(ws.arena.take_active);
        ws.arena.freeze_hold = true;
        inhibit_performance(&mut ws);
        ws.advance_playback(2.);
        assert!(!ws.arena.take_active && ws.arena.take_target.is_none());
        assert_eq!(ws.arena.take_mix, 0.);
        assert_eq!(ws.running_slot(0).unwrap().column, 0);
        assert!(ws.arena.blackout);

        let mut ws = StudioWorkspace::new();
        let before = ws.arena.effects_stack.clone();
        let draft = vec![crate::fx::new_slot(0).unwrap()];
        assert!(ws.audition_rack(draft.clone()) && ws.arm_rack());
        inhibit_performance(&mut ws);
        ws.advance_playback(2.);
        assert!(!ws.arena.audition.next_beat);
        assert_eq!(ws.arena.audition.draft, Some(draft));
        assert_eq!(ws.arena.effects_stack, before);
    }

    #[test]
    fn cut_retires_bypassed_audio_and_drum_hits_without_erasing_the_set() {
        use crate::workspace::{AudioReaction, AudioReactionMode};

        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        ws.assign_slot_audio(4, DECK_COLUMNS, fixture_input())
            .unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(4, DECK_COLUMNS).unwrap();
        ws.arena.layer_strips[4].bypassed = true;
        ws.arena.drum.midi(0, 127);
        ws.arena.freeze_hold = true;
        ws.arena.audio_reaction = Some(AudioReaction {
            layer: 0,
            mode: AudioReactionMode::Zoom,
            amount: 1.0,
        });
        assert!(ws.active_audio_input().is_some() && ws.routed_audio_input().is_none());

        inhibit_performance(&mut ws);
        ws.arena.layer_strips[4].bypassed = false;
        assert!(ws.active_audio_input().is_none() && ws.routed_audio_input().is_none());
        assert_eq!(ws.arena.drum.level(0), 0.0);
        assert!(ws.arena.audio_reaction.is_none());
        assert!(ws.arena.blackout && !ws.arena.freeze_hold && !ws.arena.show_test_card);
        assert!(ws.can_trigger_clip(4, DECK_COLUMNS));
        assert!(ws.clip_matrix.slot(0, 0).unwrap().active);
    }

    #[test]
    fn manual_pads_need_no_player_and_unbound_audio_is_information_only() {
        use crate::lyrics::{parse_lrc, LyricVisual};

        let mut ws = StudioWorkspace::new();
        let col = DECK_COLUMNS;
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        let lyric = LyricVisual::new(parse_lrc("[00:00]private line").unwrap());
        ws.assign_slot_lyrics(1, col, lyric, "private title")
            .unwrap();
        let source = fixture_input();
        ws.assign_slot_audio(4, col, source.clone()).unwrap();
        ws.assign_slot_audio(4, col + 1, source).unwrap();
        ws.clip_matrix.slot_mut(4, col + 1).unwrap().audio_input = Some(Default::default());
        ws.trigger_clip_live(1, col).unwrap();
        ws.trigger_clip_live(4, col).unwrap();

        let before = ws.clip_matrix.slots.clone();
        let scan = MediaScan::start(&ws, u32::MAX);
        assert!(scan.pending.is_none());
        let issues = MediaIssues::collect(&ws, &scan, |_| panic!("no player"));
        assert_eq!(issues.unbound_audio, ["D2 L4 C02"]);
        assert!(!issues.parked.is_empty()); // former FX pads
        let mut checks = Vec::new();
        issues.append(&mut checks, Locale::ZhCn);
        assert_eq!(checks.len(), 2);
        assert!(checks.iter().all(|c| {
            c.level == CheckLevel::Information
                && !c.title.contains("private")
                && !c.detail.contains("private")
        }));
        let reviewed = || {
            let mut ready = report(20., RECOMMENDED_CACHE_FREE);
            ready.media = MediaIssues::collect(&ws, &scan, |_| panic!("no player"));
            ready.media.append(&mut ready.checks, Locale::ZhCn);
            ready
        };
        let mut modal = OnAirPreflight::new(0);
        modal.report = Some(reviewed());
        assert_eq!(modal.approve(reviewed(), false), Approval::Enter);
        assert_eq!(ws.clip_matrix.slots, before);

        // A malformed live pad must not use the placeholder exemption.
        ws.clip_matrix.slot_mut(4, col).unwrap().audio_input = Some(Default::default());
        ws.clip_matrix
            .slot_mut(1, col)
            .unwrap()
            .lyrics
            .as_mut()
            .unwrap()
            .hide();
        let invalid = MediaIssues::collect(&ws, &scan, |_| panic!("no player"));
        assert_eq!(invalid.active, ["D2 L2 C01", "D2 L4 C01"]);
    }

    #[test]
    fn inactive_parked_media_is_not_probed_but_live_mismatch_is_an_error() {
        let mut ws = StudioWorkspace::new();
        let col = DECK_COLUMNS;
        ws.assign_slot_media(
            3,
            col,
            "private".into(),
            "clip".into(),
            "MOV".into(),
            (1, 1),
        )
        .unwrap();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let scan = MediaScan::start(&ws, u32::MAX);
        assert!(scan.pending.is_none());
        let issues = MediaIssues::collect(&ws, &scan, |_| panic!("no player"));
        assert!(issues.parked.iter().any(|label| label == "D2 L3 C01"));
        assert!(issues.unknown.is_empty() && issues.active.is_empty());
        let mut modal = OnAirPreflight::new(0);
        let expired = modal.started + MEDIA_REVIEW_TTL;
        assert!(!modal.refresh_if_stale(&ws, u32::MAX, expired));

        // Simulate inconsistent state that cannot be reached through normal GO.
        ws.clip_matrix.trigger_slot(3, col).unwrap();
        let issues = MediaIssues::collect(&ws, &scan, |_| FileState::Present);
        assert_eq!(issues.active, ["D2 L3 C01"]);
    }

    #[test]
    fn offline_files_are_reported_only_when_routed() {
        let mut ws = StudioWorkspace::new();
        let col = DECK_COLUMNS;
        ws.assign_slot_shader(0, col, 1, "Backdrop").unwrap();
        ws.clip_matrix.slot_mut(4, col).unwrap().offline_path = Some("missing.mov".into());
        let collect = |ws: &StudioWorkspace| {
            MediaIssues::collect(ws, &MediaScan::default(), |_| panic!("no player"))
        };
        let parked = collect(&ws);
        assert!(ws.is_launchable_column(col));
        assert!(parked.offline.is_empty());
        assert_eq!(parked.parked, ["D2 L4 C01"]);
        ws.set_track_role(4, TrackRole::Material).unwrap();
        assert!(!ws.is_launchable_column(col));
        assert_eq!(collect(&ws).offline, ["D2 L4 C01"]);
    }

    #[test]
    fn invalid_live_pads_and_reported_playback_failures_block_on_air() {
        let mut ws = StudioWorkspace::new();
        ws.clip_matrix.slot_mut(0, 0).unwrap().offline_path = Some("lost.mov".into());
        ws.clip_matrix.trigger_slot(0, 0).unwrap();
        ws.clip_matrix.trigger_slot(1, 19).unwrap(); // Empty pad.
        let mut scan = MediaScan::default();
        for (layer, path, status) in [
            (3, "missing.mov", FileState::Missing),
            (4, "broken.mov", FileState::Present),
        ] {
            let slot = ws.clip_matrix.slot_mut(layer, 10).unwrap();
            slot.has_media = true;
            slot.media_path = Some(path.into());
            ws.clip_matrix.trigger_slot(layer, 10).unwrap();
            scan.results.insert(path.into(), status);
        }
        let issues = MediaIssues::collect(&ws, &scan, |(layer, _)| {
            if layer == 4 {
                FileState::Missing
            } else {
                FileState::Present
            }
        });
        assert_eq!(
            issues.active,
            ["D1 L1 C01", "D2 L2 C10", "D2 L3 C01", "D2 L4 C01"]
        );
        let mut fresh = report(10., RECOMMENDED_CACHE_FREE);
        issues.append(&mut fresh.checks, Locale::ZhCn);
        assert_eq!(fresh.errors(), 1);
        let mut modal = OnAirPreflight::new(0);
        modal.report = Some(report(10., RECOMMENDED_CACHE_FREE));
        modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        assert_eq!(modal.approve(fresh, false), Approval::Wait);
    }

    #[test]
    fn unavailable_scans_and_missing_player_info_are_not_claimed_as_verified() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(0, 2, "fixture".into(), "test".into(), "MOV".into(), (1, 1))
            .unwrap();
        ws.clip_matrix.trigger_slot(0, 2).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut scan = MediaScan {
            pending: Some(rx),
            ..Default::default()
        };
        assert!(!scan.ready(Duration::from_secs(2)));
        assert!(scan.ready(Duration::from_secs(3)));
        assert!(tx.send(("fixture".into(), FileState::Present)).is_err());
        let unresolved = MediaIssues::collect(&ws, &scan, |_| FileState::Present);
        assert_eq!(unresolved.unknown, ["D1 L1 C03"]);
        assert!(unresolved.active.is_empty());
        scan.results.insert("fixture".into(), FileState::Present);
        let warming = MediaIssues::collect(&ws, &scan, |_| FileState::Unknown);
        assert_eq!(warming.unknown, ["D1 L1 C03"]);
    }

    #[test]
    fn local_probe_only_checks_file_type_and_does_not_follow_links_or_remote_references() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("fixture.mov");
        std::fs::write(&file, b"not actually a video").unwrap();
        assert_eq!(inspect_plain_file(&file), FileState::Present);
        assert_eq!(
            inspect_plain_file(&folder.path().join("absent.mov")),
            FileState::Missing
        );
        for path in [
            "//host/share/clip",
            r"\\host\share\clip",
            "https://example.invalid/file",
            "relative.mov",
            "Z:/unlisted.mov",
        ] {
            assert_eq!(local_file_state(path, drive_bit("C:/")), FileState::Unknown);
        }
        #[cfg(unix)]
        {
            let link = folder.path().join("alias");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert_eq!(inspect_plain_file(&link), FileState::Unknown);
        }
    }

    #[test]
    fn hold_fires_once_at_threshold_without_waiting_for_mouse_up() {
        for action in [HoldAction::Preflight, HoldAction::Reset, HoldAction::Unlock] {
            let start = Instant::now();
            let end = start + HOLD_TIME;
            let mut hold = SafetyHold::default();
            hold.begin(action, start);
            assert_eq!(hold.remaining(start), Some(HOLD_TIME));
            let early = end - Duration::from_millis(1);
            assert_eq!(hold.advance(action, true, false, early), None);
            assert_eq!(hold.remaining(early), Some(Duration::from_millis(1)));
            assert_eq!(hold.advance(action, true, false, end), Some(action));
            assert_eq!(hold.remaining(end), None);
            assert_eq!(hold.advance(action, true, false, end + HOLD_TIME), None);
            assert_eq!(hold.advance(action, true, true, end + HOLD_TIME), None);
        }
    }

    #[test]
    fn click_early_release_leave_escape_and_changed_action_never_complete() {
        use HoldAction::*;
        let start = Instant::now();
        let end = start + HOLD_TIME;
        let mut hold = SafetyHold::default();
        for release in [start, end - Duration::from_millis(1)] {
            hold.begin(Preflight, start);
            assert_eq!(hold.advance(Preflight, true, true, release), None);
            assert_eq!(hold.advance(Preflight, true, false, end), None);
        }
        hold.begin(Preflight, start);
        assert_eq!(hold.advance(Preflight, false, false, start), None);
        assert_eq!(hold.advance(Preflight, true, false, end), None);
        hold.begin(Preflight, start);
        hold.cancel_press();
        assert_eq!(hold.advance(Preflight, true, false, end), None);
        hold.begin(Preflight, start);
        assert_eq!(hold.advance(Reset, true, false, end), None);
        assert_eq!(hold.advance(Preflight, true, true, end), None);
        hold.begin(Preflight, start);
        assert_eq!(hold.advance(Unlock, true, false, end), None);
    }

    #[test]
    fn exit_needs_a_fresh_press_and_the_second_hold_must_finish_before_expiry() {
        use HoldAction::*;
        let start = Instant::now();
        let armed = start + HOLD_TIME;
        let mut hold = SafetyHold::default();
        hold.begin(Unlock, start);
        assert_eq!(hold.advance(Unlock, true, false, armed), Some(Unlock));
        hold.begin(ConfirmExit, armed);
        assert_eq!(
            hold.advance(ConfirmExit, true, false, armed + HOLD_TIME),
            None
        );
        assert_eq!(
            hold.advance(ConfirmExit, true, true, armed + HOLD_TIME),
            None
        );
        hold.begin(ConfirmExit, armed + HOLD_TIME);
        assert_eq!(
            hold.advance(ConfirmExit, true, false, armed + 2 * HOLD_TIME),
            Some(ConfirmExit)
        );
        assert!(!hold.armed());

        let mut hold = SafetyHold::default();
        hold.begin(Unlock, start);
        // A mouse-up exactly between animation frames uses the same one-shot guard.
        assert_eq!(hold.advance(Unlock, true, true, armed), Some(Unlock));
        let timeout = armed + Duration::from_secs(12);
        hold.begin(ConfirmExit, timeout - HOLD_TIME);
        assert_eq!(hold.advance(ConfirmExit, true, false, timeout), None);
        assert!(!hold.armed());
        assert_eq!(hold.advance(Unlock, true, true, timeout + HOLD_TIME), None);

        hold.begin(Unlock, start);
        assert_eq!(hold.advance(Unlock, true, true, armed), Some(Unlock));
        hold.begin(ConfirmExit, timeout); // stale button on a delayed frame
        assert!(!hold.armed());
        assert_eq!(
            hold.advance(ConfirmExit, true, true, timeout + HOLD_TIME),
            None
        );
    }

    #[test]
    fn cancelling_preflight_or_reusing_the_delay_keeps_the_live_feed_primed() {
        let mut output = OutputDelay::default();
        let frame =
            crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![10, 20, 30, 255]).unwrap();
        output.set_delay(4_000);
        let sessions = Sessions {
            stage: Some(1),
            ..Sessions::default()
        };
        assert!(output
            .push(frame.clone(), sessions, false, false, 1., Instant::now())
            .is_none());
        let due = output.next_sample;
        let mut modal = Some(OnAirPreflight::new(250));
        assert_eq!(modal.take().unwrap().proposed_delay_ms, 250);
        assert_eq!(output.delay_ms, 4_000);
        output.set_delay(4_000);
        assert_eq!(output.next_sample, due);
        assert_eq!(output.frames.len(), 1);
        assert!(Arc::ptr_eq(&output.frames[0].1.image, &frame));
        output.set_delay(500);
        assert!(output.next_sample.is_none() && output.frames.is_empty());
        assert!(output
            .push(frame, sessions, false, false, 1., Instant::now())
            .is_none());
        output.clear();
        assert!(output.next_sample.is_none() && output.frames.is_empty());
    }

    fn pixel(red: u8) -> Arc<RenderImage> {
        crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0, 0, red, 255]).unwrap()
    }

    #[test]
    fn standby_requires_the_same_released_ndi_session_and_no_other_output() {
        let sessions = Sessions { ndi: Some(81), ..Sessions::default() };
        let mut delay = OutputDelay::default();
        assert!(!delay.only_immediate_ndi(sessions));
        delay.released = sessions;
        assert!(delay.only_immediate_ndi(sessions));
        for other in [
            Sessions::default(),
            Sessions { ndi: Some(82), ..sessions },
            Sessions { stage: Some(1), ..sessions },
            Sessions { spout: Some(3), ..sessions },
        ] {
            assert!(!delay.only_immediate_ndi(other));
        }
        delay.set_delay(250);
        delay.released = sessions;
        assert!(!delay.only_immediate_ndi(sessions));
    }

    #[test]
    fn new_outputs_cannot_receive_authoring_history_or_a_prior_sessions_frames() {
        let t = Instant::now();
        let mut delay = OutputDelay::default();
        delay.set_delay(250);
        let none = Sessions::default();
        assert!(delay.push(pixel(1), none, false, false, 1., t).is_none());
        assert!(delay.frames.is_empty());
        let a = Sessions {
            stage: Some(1),
            ndi: Some(11),
            spout: Some(21),
        };
        let b = Sessions {
            stage: Some(2),
            ndi: Some(11),
            spout: Some(22),
        };
        let c = Sessions { ndi: Some(12), ..b };
        let at = |ms| t + Duration::from_millis(ms);
        let black = pixel(0);
        assert!(delay.push(pixel(2), a, false, true, 1., at(100)).is_none());
        assert!(delay.push(black.clone(), b, true, false, 1., at(250)).is_none());
        // Only NDI was already running at capture time. Stage and Spout
        // were reopened before the delayed frame was due.
        let old = delay.push(black.clone(), b, true, false, 1., at(350)).unwrap();
        assert_eq!(
            old.targets,
            Sessions {
                ndi: Some(11),
                ..none
            }
        );
        let fresh = delay.push(black.clone(), c, true, false, 1., at(500)).unwrap();
        assert_eq!(fresh.targets, Sessions { ndi: None, ..b });
        assert!(Arc::ptr_eq(&fresh.image, &black));
        assert!(!fresh.test_overlay);
        let all = delay.push(black.clone(), c, true, false, 1., at(750)).unwrap();
        assert_eq!(all.targets, c);
        assert!(delay.push(black, none, true, false, 1., at(1000)).is_none());
        assert!(!delay.released.any() && delay.frames.is_empty());
    }

    #[test]
    fn stage_label_is_delayed_and_survives_freeze_without_covering_black() {
        let start = Instant::now();
        let mut delay = OutputDelay::default();
        delay.set_delay(250);
        let sessions = Sessions {
            stage: Some(1),
            ..Sessions::default()
        };
        let mut push = |ms, frame, blackout, test_card| {
            delay
                .push(
                    frame,
                    sessions,
                    blackout,
                    test_card,
                    1.,
                    start + Duration::from_millis(ms),
                )
                .map(|frame| frame.test_overlay)
        };
        let normal = pixel(1);
        let card = pixel(2);
        assert_eq!(push(0, normal.clone(), false, false), None);
        assert_eq!(push(250, normal, false, true), Some(false)); // frozen normal
        assert_eq!(push(500, card.clone(), false, true), Some(false));
        assert_eq!(push(750, pixel(0), true, true), Some(true)); // delayed test bars
        assert_eq!(push(1000, card.clone(), false, false), Some(false)); // delayed black
        assert_eq!(push(1250, card, false, false), Some(true)); // restored frozen bars
    }

    #[test]
    fn zero_master_card_keeps_stage_black_across_delay_freeze_and_blackout() {
        let mut delay = OutputDelay::default();
        delay.set_delay(250);
        let start = Instant::now();
        let sessions = Sessions::test_stage(1);
        let mut send = |step: u64, image, blackout, master| {
            delay.push(
                image,
                sessions,
                blackout,
                true,
                master,
                start + Duration::from_millis(step * 250),
            )
        };
        let dark = pixel(0);
        let bars = pixel(200);
        assert!(send(0, pixel(200), false, 1.).is_none());
        assert!(send(1, dark.clone(), false, 0.).unwrap().test_overlay);
        // F holds the dark frame while the master is raised, then B covers it.
        let frame = send(2, dark.clone(), false, 1.).unwrap();
        assert!(Arc::ptr_eq(&frame.image, &dark) && !frame.test_overlay);
        assert!(!send(3, pixel(0), true, 1.).unwrap().test_overlay);
        assert!(!send(4, dark, false, 1.).unwrap().test_overlay);
        assert!(!send(5, bars.clone(), false, 1.).unwrap().test_overlay);
        // The reverse is also true: lowering master cannot relabel frozen bars.
        assert!(send(6, bars.clone(), false, 0.).unwrap().test_overlay);
        assert!(send(7, pixel(0), true, 0.).unwrap().test_overlay);
        assert!(!send(8, bars, false, 0.).unwrap().test_overlay);
        assert!(send(9, pixel(0), false, 0.).unwrap().test_overlay);
        assert!(!send(10, pixel(0), false, 0.).unwrap().test_overlay);
    }

    #[test]
    fn stalled_writers_warn_before_warmup_without_changing_submission_state() {
        use ndi_output::Traffic;
        let sessions = Sessions {
            stage: Some(1),
            ndi: Some(2),
            spout: Some(3),
        };
        for traffic in [
            None,
            Some(Traffic::Regular),
            Some(Traffic::Standby),
            Some(Traffic::Replacing),
        ] {
            let status = OutputStatus::new(sessions, sessions, traffic, false);
            assert!(status.writer_warning(Locale::ZhCn).is_none());
        }
        let waiting = Some(Traffic::WaitingForWrite);
        let ndi = OutputStatus::new(sessions, sessions, waiting, false);
        assert_eq!(ndi.ready, sessions);
        assert_eq!(
            ndi.writer_warning(Locale::ZhCn).unwrap(),
            "NDI 本机发送受阻"
        );
        let spout = OutputStatus::new(sessions, sessions, None, true);
        assert_eq!(
            spout.writer_warning(Locale::EnUs).unwrap(),
            format!("{} local send stalled", crate::gpui_app::spout::BRAND)
        );
        let reopened = OutputStatus::new(sessions, Sessions::default(), None, false);
        assert!(reopened.writer_warning(Locale::ZhCn).is_none());
        let build = |outputs| {
            PreflightReport::build(
                ResourceMetrics {
                    rates_ready: true,
                    memory_total: 8 << 30,
                    memory_available: 4 << 30,
                    cache_free: Some(RECOMMENDED_CACHE_FREE),
                    ..Default::default()
                },
                true,
                "fixture",
                250,
                [768, 432],
                outputs,
                Locale::ZhCn,
            )
        };
        let mut modal = OnAirPreflight::new(250);
        modal.report = Some(build(ndi));
        assert_eq!(modal.approve(build(spout), false), Approval::Wait);
        assert!(modal.review_changed);
        let both = build(OutputStatus::new(
            sessions,
            Sessions::default(),
            waiting,
            true,
        ));
        assert!(both.checks.iter().any(|c| {
            c.level == CheckLevel::Recommendation
                && c.title == format!("NDI + {} 本机发送受阻", crate::gpui_app::spout::BRAND)
                && c.detail.contains("上一帧")
        }));
    }

    fn report(cpu: f32, cache: u64) -> PreflightReport {
        PreflightReport::build(
            ResourceMetrics {
                rates_ready: true,
                cpu_percent: cpu,
                memory_total: 8 << 30,
                memory_available: 4 << 30,
                cache_free: Some(cache),
                ..ResourceMetrics::default()
            },
            true,
            "fixture",
            4_000,
            [768, 432],
            OutputStatus::default(),
            Locale::ZhCn,
        )
    }

    #[test]
    fn preflight_surfaces_faults_and_live_audio_before_routine_information() {
        let mut fresh = report(20., RECOMMENDED_CACHE_FREE);
        let system_count = fresh.checks.len();
        let row = |level, name: &str| PreflightCheck {
            level,
            title: name.into(),
            detail: String::new(),
        };
        fresh.checks.extend([
            row(CheckLevel::Information, "JACK"),
            row(CheckLevel::Information, "D2 L4 C02"),
            row(CheckLevel::Recommendation, "backup"),
            row(CheckLevel::Error, "missing"),
            row(CheckLevel::Error, "offline"),
        ]);
        fresh.prioritize(system_count);
        assert_eq!(fresh.errors(), 2);
        assert_eq!(fresh.recommendations(), 1);
        assert_eq!(fresh.checks.len(), system_count + 5);
        let names: Vec<_> = fresh.checks.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            names[..5],
            ["missing", "offline", "backup", "JACK", "D2 L4 C02"]
        );
        assert!(fresh.checks.iter().all(|c| !c.detail.contains('\\')));
    }

    #[test]
    fn preflight_language_keeps_counts_and_media_evidence() {
        let sample = |locale| {
            let mut report = PreflightReport::build(
                ResourceMetrics {
                    memory_total: 8 << 30,
                    memory_available: 4 << 30,
                    rates_ready: true,
                    cpu_percent: 96.,
                    cache_free: Some(0),
                    ..ResourceMetrics::default()
                },
                true,
                "GPU 99.123",
                250,
                [768, 432],
                OutputStatus::default(),
                locale,
            );
            report.media.offline.push("D2 L3 C04".into());
            report.media.append(&mut report.checks, locale);
            report
        };
        let zh = sample(Locale::ZhCn);
        let en = sample(Locale::EnUs);
        assert!(zh.checks.iter().any(|c| c.detail == "驱动版本 · GPU 99.123"));
        assert!(en.checks.iter().any(|c| c.detail == "Driver version · GPU 99.123"));
        assert_eq!(zh.errors(), 1);
        assert_eq!(en.errors(), zh.errors());
        assert_eq!(zh.recommendations(), 2);
        assert_eq!(en.recommendations(), zh.recommendations());
        assert_eq!(zh.checks.len(), en.checks.len());
        for (a, b) in zh.checks.iter().zip(&en.checks) {
            assert_eq!(a.level, b.level);
            assert!(!b
                .title
                .chars()
                .chain(b.detail.chars())
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)));
        }
        for detail in ["D2 L3 C04", "96%", "GPU 99.123", "0.25 s"] {
            assert!(zh.checks.iter().any(|c| c.detail.contains(detail)));
            assert!(en.checks.iter().any(|c| c.detail.contains(detail)));
        }
    }

    #[test]
    fn resetting_a_cut_is_never_approval_to_go_live() {
        let mut modal = OnAirPreflight::new(0);
        let fresh = || report(20., RECOMMENDED_CACHE_FREE);
        assert_eq!(modal.approve(fresh(), true), Approval::Wait);
        modal.report = Some(fresh());
        assert_eq!(modal.approve(fresh(), true), Approval::ResetCut);
        assert_eq!(modal.approve(fresh(), false), Approval::Enter);
    }

    #[test]
    fn warning_review_needs_a_new_click_after_the_reading_interval() {
        let mut state = OnAirPreflight::new(0);
        let warning = || report(98., RECOMMENDED_CACHE_FREE);
        let now = Instant::now();
        state.report = Some(warning());
        state.start_review(now, 2);
        assert_eq!(state.review_started, None);
        state.start_review(now, 1);
        assert_eq!(state.review_started, Some(now));
        let boundary = now + REVIEW_INTERVAL;
        state.start_review(boundary, 1);
        assert_eq!(state.review_started, Some(now));
        for time in [now, boundary - Duration::from_millis(1)] {
            assert_eq!(state.approve_at(warning(), false, time), Approval::Wait);
            assert_eq!(state.approve_at(warning(), true, time), Approval::Wait);
        }
        assert_eq!(
            state.approve_at(warning(), false, boundary),
            Approval::Enter
        );
        assert_eq!(
            state.approve_at(warning(), true, boundary),
            Approval::ResetCut
        );
        assert_eq!(
            state.approve_at(report(20., MIN_CACHE_FREE), false, boundary),
            Approval::Wait
        );
        assert_eq!(state.review_started, None);
    }

    #[test]
    fn approval_rechecks_errors_and_does_not_reuse_review_for_another_warning() {
        let mut modal = OnAirPreflight::new(4_000);
        let busy = || report(98., RECOMMENDED_CACHE_FREE);
        let low_disk = || report(40., MIN_CACHE_FREE);
        modal.report = Some(busy());
        assert_eq!(modal.approve(busy(), false), Approval::Wait);
        modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        assert_eq!(modal.approve(low_disk(), false), Approval::Wait);
        assert!(modal.review_started.is_none());
        modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        assert_eq!(modal.approve(low_disk(), false), Approval::Enter);
        assert_eq!(
            modal.approve(report(40., MIN_CACHE_FREE - 1), false),
            Approval::Wait
        );
        assert_eq!(modal.report.as_ref().unwrap().errors(), 1);
    }

    #[test]
    fn preflight_never_retimes_live_or_starting_outputs() {
        let mut state = OnAirPreflight::new(250);
        let scan = state.started;
        let idle = Sessions::default();
        for sessions in [
            Sessions::test_stage(9),
            Sessions {
                ndi: Some(11),
                ..idle
            },
            Sessions {
                spout: Some(15),
                ..idle
            },
        ] {
            assert!(!state.propose_delay(scan, 250, sessions, false, 1000));
            assert_eq!(state.proposed_delay_ms, 250);
            assert!(state.delay_current(250, sessions, false));
        }
        assert!(state.propose_delay(scan, 250, idle, false, 1000));
        assert!(state.delay_current(250, idle, false));
        // A feed appeared after the edit but before the final click.
        assert!(!state.delay_current(250, Sessions::test_stage(9), false));
        assert!(!state.delay_current(250, idle, true));
        assert!(!state.delay_current(500, idle, false));
    }

    #[test]
    fn stale_delay_buttons_cannot_retime_a_new_review_or_emergency_reset() {
        let mut state = OnAirPreflight::new(500);
        let scan = state.started;
        let idle = Sessions::default();
        assert!(!state.propose_delay(scan + Duration::from_secs(1), 500, idle, false, 0));
        assert!(!state.propose_delay(scan, 250, idle, false, 0));
        assert!(!state.propose_delay(scan, 500, idle, true, 0));
        assert_eq!(state.proposed_delay_ms, 500);
        assert!(state.delay_current(500, idle, true));
        assert!(state.propose_delay(scan, 500, idle, false, 0));
        assert_eq!(state.proposed_delay_ms, 0);
        assert!(state.delay_current(500, idle, false));
    }

    #[test]
    fn changed_or_reopened_outputs_cannot_reuse_a_review_even_if_count_matches() {
        let mut modal = OnAirPreflight::new(0);
        let make = |stage| {
            let mut report = report(98., RECOMMENDED_CACHE_FREE);
            report.outputs.requested.stage = stage;
            report.outputs.ready.stage = stage;
            report
        };
        modal.report = Some(make(Some(1)));
        for change in [Some(2), None] {
            modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
            assert_eq!(modal.approve(make(change), false), Approval::Wait);
            assert!(modal.review_started.is_none() && modal.review_changed);
            assert_eq!(modal.approve(make(change), false), Approval::Wait);
        }
        modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        assert_eq!(modal.approve(make(None), false), Approval::Enter);
    }

    #[test]
    fn expired_file_scan_revokes_old_results_and_forced_confirmation() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(0, 2, "fixture".into(), "test".into(), "MOV".into(), (1, 1))
            .unwrap();
        let mut modal = OnAirPreflight::new(250);
        let expires = modal.started + MEDIA_REVIEW_TTL;
        modal.report = Some(report(98., RECOMMENDED_CACHE_FREE));
        modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        modal
            .media
            .results
            .insert("fixture".into(), FileState::Present);
        assert!(!modal.refresh_if_stale(&ws, 0, expires - Duration::from_millis(1)));
        assert!(modal.refresh_if_stale(&ws, 0, expires));
        assert!(modal.report.is_none() && modal.media.results.is_empty());
        assert!(modal.review_started.is_none() && modal.review_changed);
        assert_eq!(modal.proposed_delay_ms, 250);
        assert_eq!(
            modal.approve(report(10., RECOMMENDED_CACHE_FREE), false),
            Approval::Wait
        );
    }

    #[test]
    fn expired_monitor_data_cannot_satisfy_preflight() {
        let stale = ResourceMetrics {
            sampled_at: Instant::now().checked_sub(Duration::from_secs(6)),
            memory_total: 8 << 30,
            memory_available: 4 << 30,
            cache_free: Some(RECOMMENDED_CACHE_FREE),
            ..ResourceMetrics::default()
        };
        let monitor = ResourceMonitor {
            latest: Arc::new(RwLock::new(stale)),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        };
        assert!(
            PreflightReport::build(
                monitor.snapshot(),
                true,
                "fixture",
                0,
                [768, 432],
                OutputStatus::default(),
                Locale::ZhCn,
            )
            .errors()
                > 0
        );
    }

    #[test]
    fn resource_rates_use_elapsed_seconds_and_mount_boundaries() {
        assert_eq!(bytes_per_second(1250, None), 0);
        assert_eq!(
            bytes_per_second(1250, Some(Duration::from_millis(1250))),
            1000
        );
        assert_eq!(
            bytes_per_second(1250, Some(Duration::from_millis(500))),
            2500
        );
        assert!(!cache_mount_matches(
            Path::new("data/cache2/studio"),
            Path::new("data/cache")
        ));
        assert!(cache_mount_matches(
            Path::new("data/cache/studio"),
            Path::new("data/cache")
        ));
    }

    #[test]
    fn output_delay_tracks_elapsed_time_not_number_of_frames() {
        let start = Instant::now();
        let mut frames = VecDeque::new();
        let mut next = None;
        let mut push = |ms| {
            delayed_frame(
                &mut frames,
                &mut next,
                Duration::from_millis(250),
                15,
                start + Duration::from_millis(ms),
                ms,
            )
        };
        for ms in [0, 33, 66, 100, 133, 166, 200, 233, 249] {
            assert_eq!(push(ms), None);
        }
        assert_eq!(push(250), Some(0));
        assert_eq!(push(382), Some(100));
        assert_eq!(push(2000), Some(382));
    }

    #[test]
    fn one_millisecond_render_jitter_does_not_halve_delayed_cadence() {
        let start = Instant::now();
        for (hz, delay_ms) in [(60_u64, 250_u16), (30, 500), (60, 4000)] {
            let mut frames = VecDeque::new();
            let mut next = None;
            let capacity = delay_capacity(delay_ms);
            let delay = Duration::from_millis(delay_ms.into());
            let mut sent = 0;
            for i in 0..=hz * 10 {
                let now = start
                    + Duration::from_nanos(i * 1_000_000_000 / hz)
                    + Duration::from_millis(i % 2);
                if let Some(captured) =
                    delayed_frame(&mut frames, &mut next, delay, capacity, now, now)
                {
                    let age = now.duration_since(captured);
                    assert!(age >= delay && age <= delay + Duration::from_millis(36));
                    sent += 1;
                }
                assert!(frames.len() <= capacity);
            }
            let expected = hz * (10_000 - u64::from(delay_ms)) / 1000;
            assert!(
                (expected..=expected + 1).contains(&sent),
                "{hz} Hz: {sent} of {expected}"
            );
        }
    }

    #[test]
    fn alternating_render_cost_preserves_delayed_frames_in_order() {
        let start = Instant::now();
        for (millihz, delay_ms, jitter_ms) in [
            (60_000_u64, 250_u16, 5_u64),
            (59_940, 250, 8),
            (59_000, 250, 7),
            (55_000, 250, 6),
            (30_000, 500, 8),
            (60_000, 4_000, 8),
        ] {
            let mut frames = VecDeque::new();
            let mut next = None;
            let capacity = delay_capacity(delay_ms);
            let delay = Duration::from_millis(delay_ms.into());
            let mut sent = 0;
            for i in 0..=millihz / 100 {
                let now = start
                    + Duration::from_nanos(i * 1_000_000_000_000 / millihz)
                    + Duration::from_millis(i % 2 * jitter_ms);
                if let Some((index, captured)) =
                    delayed_frame(&mut frames, &mut next, delay, capacity, now, (i, now))
                {
                    assert_eq!(index, sent, "{millihz} mHz, {jitter_ms} ms jitter");
                    let age = now.duration_since(captured);
                    assert!(age >= delay && age <= delay + Duration::from_millis(36));
                    sent += 1;
                }
                assert!(frames.len() <= capacity);
            }
            let expected = millihz * (10_000 - u64::from(delay_ms)) / 1_000_000;
            assert!((expected..=expected + 1).contains(&sent));
        }
    }

    #[test]
    fn delayed_pair_after_a_stall_skips_stale_frame_and_resets_sampling() {
        let start = Instant::now();
        let mut frames = VecDeque::new();
        let mut next = None;
        let delay = Duration::from_millis(250);
        let mut push = |ms| {
            let now = start + Duration::from_millis(ms);
            delayed_frame(&mut frames, &mut next, delay, delay_capacity(250), now, ms)
        };
        assert_eq!(push(0), None);
        assert_eq!(push(20), None);
        assert_eq!(push(270), Some(20));
        assert_eq!(push(271), None);
        assert_eq!(push(282), None);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].1, 270);
        assert_eq!(
            next,
            Some(start + Duration::from_millis(270) + SAMPLE_INTERVAL)
        );
    }

    #[test]
    fn hd_preflight_uses_the_actual_program_bytes_and_hard_queue_limit() {
        let metrics = ResourceMetrics {
            memory_total: 16 << 30,
            memory_available: 8 << 30,
            cache_free: Some(RECOMMENDED_CACHE_FREE),
            ..ResourceMetrics::default()
        };
        for (size, largest, too_much) in [
            ([1280, 720], 2000, 4000),
            ([1920, 1080], 1000, 2000),
            ([3840, 2160], 250, 500),
            ([5760, 1080], 250, 500),
            ([1080, 1920], 1000, 2000),
            ([8192, 1080], 0, 250),
        ] {
            let build = |ms| {
                PreflightReport::build(metrics, true, "GPU", ms, size, OutputStatus::default(), Locale::ZhCn)
            };
            assert_eq!(build(largest).errors(), 0);
            let report = build(too_much);
            assert_eq!(report.errors(), 1);
            let mut modal = OnAirPreflight::new(too_much);
            modal.report = Some(report);
            modal.review_started = Some(Instant::now() - REVIEW_INTERVAL);
            assert_eq!(modal.approve(build(too_much), false), Approval::Wait);
        }
    }

    #[test]
    fn temporary_gpu_fallback_does_not_approve_an_unsavable_delay() {
        let test = |ms| {
            let mut report = PreflightReport {
                checks: Vec::new(),
                outputs: OutputStatus::default(),
                media: MediaIssues::default(),
            };
            report.check_compatibility_size([768, 432], [5760, 1080], ms, Locale::ZhCn);
            report
        };
        assert_eq!(test(250).errors(), 0);
        let mut state = OnAirPreflight::new(500);
        state.report = Some(test(500));
        state.review_started = Some(Instant::now() - REVIEW_INTERVAL);
        assert_eq!(state.approve(test(500), false), Approval::Wait);
        assert_eq!(test(500).errors(), 1);
    }

    #[test]
    fn preflight_reserves_the_jitter_frame_and_stall_drops_obsolete_content() {
        assert_eq!(delay_capacity(0), 0);
        assert_eq!(delay_capacity(250), 16);
        assert_eq!(delay_capacity(4_000), 241);
        let report = PreflightReport::build(
            ResourceMetrics {
                memory_total: 8 << 30,
                memory_available: MIN_FREE_MEMORY + delay_memory([768, 432], 4_000) - 1,
                cache_free: Some(RECOMMENDED_CACHE_FREE),
                ..ResourceMetrics::default()
            },
            true,
            "fixture",
            4_000,
            [768, 432],
            OutputStatus::default(),
            Locale::ZhCn,
        );
        assert_eq!(report.errors(), 1);
        let start = Instant::now();
        let mut frames = VecDeque::new();
        let mut next = None;
        let mut push = |ms| {
            delayed_frame(
                &mut frames,
                &mut next,
                Duration::from_millis(250),
                delay_capacity(250),
                start + Duration::from_millis(ms),
                ms,
            )
        };
        assert!(push(0).is_none());
        assert!(push(200).is_none());
        assert_eq!(push(450), Some(200)); // Never resurrect the pre-stall image.
        assert_eq!(push(699), None);
        assert_eq!(push(700), Some(450));
    }

    #[test]
    fn high_refresh_stays_within_budget_and_delay_off_discards_backlog() {
        let start = Instant::now();
        let mut frames = VecDeque::new();
        let mut next = None;
        let mut sent = 0;
        for ms in 0..1000 {
            let out = delayed_frame(
                &mut frames,
                &mut next,
                Duration::from_millis(250),
                15,
                start + Duration::from_millis(ms),
                ms,
            );
            assert!(frames.len() <= 15);
            if let Some(captured) = out {
                sent += 1;
                assert!((250..=251).contains(&(ms - captured)));
            }
        }
        assert!((44..=45).contains(&sent));
        assert_eq!(
            delayed_frame(&mut frames, &mut next, Duration::ZERO, 0, start, 1234),
            Some(1234)
        );
        assert!(frames.is_empty() && next.is_none());
    }
}
