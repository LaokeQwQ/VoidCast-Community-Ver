//! Real Physical Multi-Monitor / Independent Stage Output Window (`gpui`).
//!
//! Enumerates all physical OS displays via `cx.displays()` and opens an independent
//! `StageOutputWindow` (borderless Fullscreen on a secondary display or Windowed Stage
//! monitor) fed by `StageOutputChannel` at 60fps with zero-backpressure frame replacement
//! and strict `window.drop_image(prev)` GPU atlas hygiene.

mod level;
mod presentation;
use presentation::Presentation;
pub(crate) use presentation::WindowFit;
#[cfg(windows)]
mod reveal;
mod sampling;
pub(crate) use sampling::contained_image;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, DisplayId, FocusHandle, Focusable,
    KeyDownEvent, Render, RenderImage,
    Window, WindowBounds, WindowDecorations, WindowOptions,
};

/// Physical display descriptor returned by [`enumerate_displays`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayTarget {
    pub id: DisplayId,
    pub index: usize,
    pub label: String,
    pub width: u32,
    pub height: u32,
    identity: DisplayIdentity,
    // Actual native host, also available for a window-only panel with no
    // verified monitor interface. Never use this to authorize fullscreen.
    monitor: Option<usize>,
}

impl DisplayTarget {
    pub(crate) fn can_project(&self) -> bool {
        self.identity.allows_fullscreen()
    }

    pub(crate) fn pixel_size(&self) -> Option<[u32; 2]> {
        self.identity.physical
    }

    pub(crate) fn primary(&self) -> bool {
        self.identity.primary
    }

    fn same_display(&self, other: &Self, fullscreen: bool) -> bool {
        self.id == other.id && self.identity.accepts(&other.identity, fullscreen)
    }

    fn still_present(&self, displays: &[DisplayTarget], fullscreen: bool) -> bool {
        displays
            .get(self.index)
            .is_some_and(|current| self.same_display(current, fullscreen))
    }
}

// Keep the initial Stage window entirely on the selected display, including
// on a small laptop or a portrait monitor. Frame pixels are not UI points.
fn stage_window_size([w, h]: [u32; 2], display: [f32; 2]) -> [f32; 2] {
    let limit = display.map(|side| (side * 0.85).floor().clamp(1., 1280.));
    let scale = (limit[0] / w.max(1) as f32).min(limit[1] / h.max(1) as f32);
    // Leave a draggable area on unusually thin LED ribbons; contain the
    // original Program inside that window without stretching its content.
    [
        (w as f32 * scale).round().max(96.).min(limit[0]),
        (h as f32 * scale).round().max(96.).min(limit[1]),
    ]
}

fn stage_options(display_id: Option<DisplayId>, bounds: WindowBounds) -> WindowOptions {
    let fullscreen = matches!(bounds, WindowBounds::Fullscreen(_));
    WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        display_id,
        // Leave a usable caption and all four resize borders, even after
        // resizing a thin LED strip to the smallest native client area.
        window_min_size: (!fullscreen).then_some(size(px(96.), px(96.))),
        is_resizable: !fullscreen,
        is_movable: !fullscreen,
        // This controls opening, not explicit clicks. AppKit uses orderFront:
        // and still performs its own fullscreen transition. GPUI 0.2.2 on
        // Windows ignores focus and can activate even during initial placement.
        focus: false,
        show: !cfg!(windows),
        ..Default::default()
    }
}

fn select_display(
    requested: Option<usize>,
    count: usize,
    primary: Option<usize>,
) -> Result<usize, String> {
    if count == 0 {
        return Err("No physical displays reported by OS".into());
    }
    match requested {
        Some(i) if i < count => Ok(i),
        Some(_) => Err("Selected display disconnected. Refresh displays and choose again.".into()),
        None => Ok((0..count).find(|i| Some(*i) != primary).unwrap_or(0)),
    }
}

// GPUI's Windows DisplayId is the EnumDisplayMonitors ordinal. Its UUID is
// derived from the GDI adapter name, which may also be reused after hotplug.
// Retain the menu snapshot, including the monitor interface, not just an ID.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DisplayIdentity {
    uuid: Option<u128>,
    panel: Option<(usize, Arc<str>)>,
    primary: bool,
    bounds: Bounds<gpui::Pixels>,
    physical: Option<[u32; 2]>,
}

impl DisplayIdentity {
    fn allows_fullscreen(&self) -> bool {
        self.uuid.is_some() && (!cfg!(windows) || self.panel.is_some())
    }

    fn accepts(&self, current: &Self, fullscreen: bool) -> bool {
        self == current && (!fullscreen || current.allows_fullscreen())
    }

    fn label(&self, index: usize) -> (String, u32, u32) {
        let [width, height] = self.physical.unwrap_or_else(|| {
            [
                f32::from(self.bounds.size.width).round().max(1.0) as u32,
                f32::from(self.bounds.size.height).round().max(1.0) as u32,
            ]
        });
        let unit = if self.physical.is_some() {
            "px"
        } else {
            "logical"
        };
        let role = if self.primary { "Primary" } else { "Stage" };
        let mode = if self.allows_fullscreen() {
            ""
        } else {
            ", window only"
        };
        (
            format!(
                "Display {} ({role} {width}x{height} {unit}{mode})",
                index + 1
            ),
            width,
            height,
        )
    }
}

// Windows DisplayId is an ordinal. For an already-visible projector only,
// survive a pure renumbering, never a device replacement, HWND migration,
// mode/role change or an ambiguous device-interface snapshot. Opening and
// menu confirmations must still use the original strict DisplayTarget.
fn renumbered_fullscreen_host<'a>(
    last: &DisplayIdentity,
    displays: impl Iterator<Item = (&'a DisplayIdentity, Option<usize>)>,
    actual: Option<usize>,
) -> Option<usize> {
    let (handle, interface) = last.panel.as_ref()?;
    if *handle == 0 || interface.is_empty() || last.physical.is_none() || actual != Some(*handle) {
        return None;
    }
    let mut found = None;
    for (index, (identity, monitor)) in displays.enumerate() {
        let same_path = identity
            .panel
            .as_ref()
            .is_some_and(|(_, path)| path.eq_ignore_ascii_case(interface.as_ref()));
        if monitor == actual || same_path {
            if found.is_some() || monitor != actual || !same_path || !last.accepts(identity, true) {
                return None;
            }
            found = Some(index);
        }
    }
    found
}

// A movable Stage can be dragged, or change DPI on the same physical
// panel. Do not mistake an ordinal reuse or an unplug-induced fallback to
// the operator's screen for an intentional drag. Fullscreen never uses this.
fn windowed_host<'a>(
    last: &DisplayIdentity,
    displays: impl Iterator<Item = (&'a DisplayIdentity, Option<usize>)>,
    actual: Option<usize>,
) -> Option<usize> {
    let mut previous = None;
    let mut current = None;
    for (i, (identity, monitor)) in displays.enumerate() {
        let same_panel = match (&last.panel, &identity.panel) {
            (Some(a), Some(b)) => a == b,
            (None, None) if !cfg!(windows) => last.uuid.is_some() && last.uuid == identity.uuid,
            _ => false,
        };
        if identity == last || same_panel {
            previous = Some(i);
        }
        if actual.is_some() && monitor == actual {
            current = Some(i);
        }
    }
    // Minimized or temporarily off-screen: keep the last verified host.
    let home = previous?;
    Some(current.unwrap_or(home))
}

fn stage_monitor(window: &Window, _cx: &App) -> Option<usize> {
    #[cfg(windows)]
    {
        level::monitor(window)
    }
    #[cfg(not(windows))]
    {
        window.display(_cx).map(|d| u32::from(d.id()) as usize)
    }
}

struct NativeMonitor {
    handle: usize,
    rect: [i32; 4],
    primary: bool,
    interface: Option<Arc<str>>,
}

impl NativeMonitor {
    // GPUI divides both origin and size by the scale of THIS display.
    // Reject mixed snapshots instead of applying the operator window's DPI.
    fn physical_size(&self, bounds: Bounds<gpui::Pixels>, primary: bool) -> Option<[u32; 2]> {
        let [left, top, right, bottom] = self.rect;
        let width = right.checked_sub(left)?;
        let height = bottom.checked_sub(top)?;
        let scale = width as f32 / f32::from(bounds.size.width);
        let agrees = |logical: gpui::Pixels, actual: i32| {
            (f32::from(logical) * scale - actual as f32).abs() < 0.5
        };
        (width > 0
            && height > 0
            && scale.is_finite()
            && scale > 0.0
            && primary == self.primary
            && agrees(bounds.origin.x, left)
            && agrees(bounds.origin.y, top)
            && agrees(bounds.size.height, height))
        .then_some([width as u32, height as u32])
    }
}

#[cfg(windows)]
mod native_display {
    use super::NativeMonitor;
    use std::{ffi::c_void, mem::size_of, ptr, sync::Arc};

    // Win32 MONITORINFOEXW / DISPLAY_DEVICEW, no dependency on private GPUI types.
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        cb: u32,
        monitor: [i32; 4],
        work: [i32; 4],
        flags: u32,
        device: [u16; 32],
    }

    #[repr(C)]
    struct DisplayDevice {
        cb: u32,
        name: [u16; 32],
        description: [u16; 128],
        flags: u32,
        id: [u16; 128],
        key: [u16; 128],
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(
            dc: *mut c_void,
            clip: *const [i32; 4],
            callback: unsafe extern "system" fn(
                *mut c_void,
                *mut c_void,
                *mut [i32; 4],
                isize,
            ) -> i32,
            data: isize,
        ) -> i32;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        fn EnumDisplayDevicesW(
            device: *const u16,
            index: u32,
            info: *mut DisplayDevice,
            flags: u32,
        ) -> i32;
    }

    fn interface(name: &[u16; 32]) -> Option<Arc<str>> {
        const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
        const DISPLAY_DEVICE_ACTIVE: u32 = 1;
        let mut active = None;
        if name[0] == 0 || !name.contains(&0) {
            return None;
        }
        for index in 0..32 {
            // SAFETY: all fields are integers; name is terminated, device writable.
            let mut device: DisplayDevice = unsafe { std::mem::zeroed() };
            device.cb = size_of::<DisplayDevice>() as u32;
            if unsafe {
                EnumDisplayDevicesW(
                    name.as_ptr(),
                    index,
                    &mut device,
                    EDD_GET_DEVICE_INTERFACE_NAME,
                )
            } == 0
            {
                return active;
            }
            if device.flags & DISPLAY_DEVICE_ACTIVE != 0 {
                let len = device.id.iter().position(|&v| v == 0)?;
                if active.is_some() || len == 0 {
                    return None; // mirrored or missing device identity
                }
                active = Some(Arc::from(String::from_utf16(&device.id[..len]).ok()?));
            }
        }
        None
    }

    unsafe extern "system" fn collect(
        monitor: *mut c_void,
        _: *mut c_void,
        _: *mut [i32; 4],
        data: isize,
    ) -> i32 {
        let mut info = MonitorInfo {
            cb: size_of::<MonitorInfo>() as u32,
            ..MonitorInfo::default()
        };
        // SAFETY: EnumDisplayMonitors invokes this synchronously with our Vec
        // and a live HMONITOR. Abort the entire join if any ordinal is missing.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return 0;
        }
        let monitors = unsafe { &mut *(data as *mut Vec<NativeMonitor>) };
        monitors.push(NativeMonitor {
            handle: monitor as usize,
            rect: info.monitor,
            primary: info.flags & 1 != 0,
            interface: interface(&info.device),
        });
        1
    }

    pub(super) fn monitors() -> Vec<NativeMonitor> {
        let mut result = Vec::new();
        let data = &mut result as *mut Vec<NativeMonitor> as isize;
        // SAFETY: the callback cannot outlive the synchronous enumeration.
        if unsafe { EnumDisplayMonitors(ptr::null_mut(), ptr::null(), collect, data) } == 0 {
            result.clear();
        }
        result
    }
}

fn read_displays(cx: &App) -> Vec<DisplayTarget> {
    let primary = cx.primary_display().map(|d| d.id());
    let displays = cx.displays();
    #[cfg(windows)]
    let native = native_display::monitors();
    #[cfg(not(windows))]
    let native = Vec::<NativeMonitor>::new();
    let same_count = native.len() == displays.len();
    displays
        .into_iter()
        .enumerate()
        .map(|(index, disp)| {
            let bounds = disp.bounds();
            let primary = primary == Some(disp.id());
            let monitor = native
                .get(index)
                .filter(|_| same_count && index == u32::from(disp.id()) as usize);
            let physical = monitor.and_then(|m| m.physical_size(bounds, primary));
            let panel = monitor
                .filter(|_| physical.is_some())
                .and_then(|m| m.interface.clone().map(|path| (m.handle, path)));
            let identity = DisplayIdentity {
                uuid: disp
                    .uuid()
                    .ok()
                    .filter(|uuid| !uuid.is_nil())
                    .map(|uuid| uuid.as_u128()),
                panel,
                primary,
                bounds,
                physical,
            };
            let (label, width, height) = identity.label(index);
            DisplayTarget {
                id: disp.id(),
                index,
                label,
                width,
                height,
                identity,
                #[cfg(windows)]
                monitor: monitor.filter(|_| physical.is_some()).map(|m| m.handle),
                #[cfg(not(windows))]
                monitor: Some(u32::from(disp.id()) as usize),
            }
        })
        .collect()
}

// The Output panel renders at preview rate. Only its list can be stale;
// an explicit open and the Stage watchdog always refresh the shared snapshot.
const DISPLAY_INTERVAL: Duration = Duration::from_millis(500);
thread_local! {
    static DISPLAY_CACHE: std::cell::RefCell<Option<(Instant, Vec<DisplayTarget>)>> =
        const { std::cell::RefCell::new(None) };
}

fn display_snapshot(
    now: Instant,
    force: bool,
    load: impl FnOnce() -> Vec<DisplayTarget>,
) -> Vec<DisplayTarget> {
    DISPLAY_CACHE.with(|cache| {
        if !force {
            if let Some((at, targets)) = cache.borrow().as_ref() {
                if now.saturating_duration_since(*at) < DISPLAY_INTERVAL {
                    return targets.clone();
                }
            }
        }
        let targets = load();
        *cache.borrow_mut() = Some((now, targets.clone()));
        targets
    })
}

pub fn enumerate_displays(cx: &App) -> Vec<DisplayTarget> {
    display_snapshot(Instant::now(), false, || read_displays(cx))
}

fn refresh_displays(cx: &App) -> Vec<DisplayTarget> {
    display_snapshot(Instant::now(), true, || read_displays(cx))
}

/// Only a deliberate chord may stop all outputs; Esc targets just Stage.
pub(crate) fn emergency_shortcut(ev: &KeyDownEvent) -> bool {
    let m = &ev.keystroke.modifiers;
    !ev.is_held && ev.keystroke.key == "f12" && m.control && m.shift && !m.alt && !m.platform
}

/// Match repeats too, so the desk consumes this chord even when nothing
/// is playing. Only the initial press sends a stop request.
pub(crate) fn pad_stop_shortcut(ev: &KeyDownEvent) -> bool {
    ev.keystroke.key == "escape" && ev.keystroke.modifiers == gpui::Modifiers::shift()
}

fn console_session(
    session: Option<u64>,
    fullscreen: bool,
    stage_monitor: Option<usize>,
    desk_monitor: Option<usize>,
) -> Option<u64> {
    session.filter(|_| fullscreen && stage_monitor.is_some() && stage_monitor == desk_monitor)
}

const ESC_CONFIRM: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitSource {
    Stage,
    Console,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExitKey {
    Escape,
    AltF4,
}

impl ExitKey {
    fn from_press(ev: &KeyDownEvent) -> Option<Self> {
        let m = ev.keystroke.modifiers;
        match ev.keystroke.key.as_str() {
            "escape" if !m.modified() => Some(Self::Escape),
            "f4" if m == gpui::Modifiers::alt() => Some(Self::AltF4),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Escape => "escape",
            Self::AltF4 => "f4",
        }
    }
}

#[derive(Default)]
struct ExitGuard {
    on_air: bool,
    first_press: Option<(Instant, ExitSource, ExitKey)>,
    released: bool,
    // A closing key can repeat into the desk before the user lets go.
    closed_by: Option<ExitKey>,
    unexpected: bool,
    #[cfg(feature = "studio-pro")]
    lost_index: Option<usize>,
}

impl ExitGuard {
    fn pending(&self, now: Instant) -> bool {
        self.first_press
            .is_some_and(|(at, _, _)| now.saturating_duration_since(at) < ESC_CONFIRM)
    }

    fn cancel(&mut self) {
        self.first_press = None;
        self.released = false;
    }

    fn cancel_from(&mut self, source: ExitSource) {
        if self.first_press.is_some_and(|(_, from, _)| from == source) {
            self.cancel();
        }
    }

    fn release(&mut self, source: ExitSource, stroke: &gpui::Keystroke) {
        let Some((_, from, chord)) = self.first_press else {
            return;
        };
        if source != from || stroke.key != chord.key() {
            return;
        }
        // Alt may be released first. Other modifiers invalidate the gesture.
        let m = stroke.modifiers;
        if !m.modified() || (chord == ExitKey::AltF4 && m == gpui::Modifiers::alt()) {
            self.released = true;
        } else {
            self.cancel();
        }
    }

    fn confirm(&mut self, now: Instant, source: ExitSource, chord: ExitKey) -> bool {
        if !self.on_air {
            return true;
        }
        if self.pending(now)
            && self
                .first_press
                .is_some_and(|(_, from, key)| (from, key) == (source, chord))
        {
            // Even an unflagged repeat must never count as a second press.
            return self.released;
        }
        self.first_press = Some((now, source, chord));
        self.released = false;
        false
    }
}

/// Keep the diagnostic label with the same image, including when the
/// window skips intermediate frames or the delay queue is warming up.
type StageFrame = (Arc<RenderImage>, bool);

// There can be at most one invalidation in flight. A late or minimized
// window always paints the latest image, never a queue of obsolete frames.
#[derive(Default, PartialEq)]
enum Repaint {
    #[default]
    Idle,
    Ready,
    Requested,
}

#[derive(Default)]
struct Mailbox {
    latest: Option<StageFrame>,
    owner: Option<gpui::EntityId>,
    repaint: Repaint,
    shown_window: Option<gpui::WindowHandle<StageOutputWindow>>,
    paint_failed: bool,
    visible: bool,
}

enum StagePoll {
    Retire,
    Unchanged,
    Changed(Option<StageFrame>),
}

// Only return an atlas entry when the window no longer displays it. Changing
// the diagnostic label does not require dropping and re-uploading a UHD image.
fn replace_frame(
    displayed: &mut Option<StageFrame>,
    incoming: Option<StageFrame>,
) -> Option<Arc<RenderImage>> {
    let (old, _) = std::mem::replace(displayed, incoming)?;
    if displayed
        .as_ref()
        .is_some_and(|(new, _)| Arc::ptr_eq(&old, new))
    {
        None
    } else {
        Some(old)
    }
}

/// Latest-frame bridge between the main Studio and
/// [`StageOutputWindow`].
#[derive(Clone)]
pub struct StageOutputChannel {
    mailbox: Arc<Mutex<Mailbox>>,
    pub open_flag: Arc<AtomicBool>,
    cut_requested: Arc<AtomicBool>,
    pad_stop_requested: Arc<AtomicBool>,
    exit_guard: Arc<Mutex<ExitGuard>>,
    pub fullscreen_flag: Arc<AtomicBool>,
    pub active_display_label: Arc<Mutex<String>>,
    generation: Arc<AtomicU64>,
    active_display: Arc<Mutex<Option<DisplayTarget>>>,
    // This is an operator preference for this process, never a show setting.
    topmost: Arc<AtomicBool>,
    topmost_error: Arc<Mutex<Option<String>>>,
    presentation: Arc<Mutex<Presentation>>,
    window_error: Arc<Mutex<Option<String>>>,
}

impl Default for StageOutputChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl StageOutputChannel {
    pub fn new() -> Self {
        Self {
            mailbox: Arc::new(Mutex::new(Mailbox::default())),
            open_flag: Arc::new(AtomicBool::new(false)),
            cut_requested: Arc::new(AtomicBool::new(false)),
            pad_stop_requested: Arc::new(AtomicBool::new(false)),
            exit_guard: Arc::new(Mutex::new(ExitGuard::default())),
            fullscreen_flag: Arc::new(AtomicBool::new(false)),
            active_display_label: Arc::new(Mutex::new(String::new())),
            generation: Arc::new(AtomicU64::new(0)),
            active_display: Arc::new(Mutex::new(None)),
            topmost: Arc::new(AtomicBool::new(false)),
            topmost_error: Arc::new(Mutex::new(None)),
            presentation: Arc::new(Mutex::new(Presentation::default())),
            window_error: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn session(&self) -> Option<u64> {
        self.is_open().then(|| self.generation.load(Ordering::Acquire))
    }

    pub(crate) fn push_frame(&self, session: u64, frame: Arc<RenderImage>, test_overlay: bool) {
        let Ok(mut slot) = self.mailbox.lock() else { return };
        if !self.is_current(session) || slot.latest.as_ref().is_some_and(|(last, label)| {
            *label == test_overlay && Arc::ptr_eq(last, &frame)
        }) {
            return;
        }
        slot.latest = Some((frame, test_overlay));
        if slot.repaint == Repaint::Idle {
            slot.repaint = Repaint::Ready;
        }
    }

    fn bind_window(&self, generation: u64, owner: gpui::EntityId) {
        if let Ok(mut slot) = self.mailbox.lock() {
            if self.is_current(generation) {
                slot.owner = Some(owner);
            }
        }
    }

    fn take_notification(&self, generation: u64) -> Option<gpui::EntityId> {
        let mut slot = self.mailbox.lock().ok()?;
        if !self.is_current(generation) || slot.repaint != Repaint::Ready {
            return None;
        }
        let owner = slot.owner?;
        slot.repaint = Repaint::Requested;
        Some(owner)
    }

    /// Call on the transport tick immediately after dispatch. Release the
    /// mailbox lock before GPUI invalidates the particular projector view.
    pub(crate) fn notify_pending(&self, cx: &mut App) {
        if let Some(owner) = self.session().and_then(|id| self.take_notification(id)) {
            cx.notify(owner);
        }
    }

    fn poll_frame(&self, generation: u64, displayed: Option<&StageFrame>) -> StagePoll {
        let Ok(mut slot) = self.mailbox.lock() else {
            return StagePoll::Retire;
        };
        if !self.is_current(generation) {
            return StagePoll::Retire;
        }
        slot.repaint = Repaint::Idle;
        match (displayed, slot.latest.as_ref()) {
            (None, None) => StagePoll::Unchanged,
            (Some((a, x)), Some((b, y))) if x == y && Arc::ptr_eq(a, b) => StagePoll::Unchanged,
            _ => StagePoll::Changed(slot.latest.clone()),
        }
    }

    pub(crate) fn take_cut_request(&self) -> bool {
        self.cut_requested.swap(false, Ordering::AcqRel)
    }

    /// Studio polls on both its transport tick and render. Coalesce stops
    /// without invalidating the projector or waiting for another video frame.
    pub(crate) fn take_pad_stop_request(&self) -> bool {
        self.pad_stop_requested.load(Ordering::Acquire)
            && self.pad_stop_requested.swap(false, Ordering::AcqRel)
    }

    fn exit_state(&self) -> std::sync::MutexGuard<'_, ExitGuard> {
        self.exit_guard.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Mirror Studio's mode, not whether a display is open or fullscreen.
    pub(crate) fn set_on_air(&self, on_air: bool) {
        let mut state = self.exit_state();
        if state.on_air != on_air {
            state.on_air = on_air;
            state.cancel();
        }
    }

    /// For the Studio console only. No confirmation UI on the projector.
    pub(crate) fn exit_chord(&self) -> Option<&'static str> {
        let state = self.exit_state();
        let (_, _, key) = state.first_press?;
        state.pending(Instant::now()).then_some(match key {
            ExitKey::Escape => "Esc",
            ExitKey::AltF4 => "Alt+F4",
        })
    }

    #[cfg(test)]
    fn exit_pending(&self) -> bool {
        self.exit_chord().is_some()
    }

    /// A display disappeared or its window was closed outside Studio.
    pub(crate) fn take_unexpected_close(&self) -> bool {
        std::mem::take(&mut self.exit_state().unexpected)
    }

    fn cancel_exit(&self, generation: u64) {
        let mut state = self.exit_state();
        if self.is_current(generation) {
            state.cancel_from(ExitSource::Stage);
        }
    }

    pub(crate) fn cancel_console_exit(&self) {
        self.exit_state().cancel_from(ExitSource::Console);
    }

    pub(crate) fn mask_closed_repeat(&self, ev: &KeyDownEvent) -> bool {
        if !matches!(ev.keystroke.key.as_str(), "escape" | "f4") {
            return false;
        }
        let mut state = self.exit_state();
        if state
            .closed_by
            .is_some_and(|key| key.key() == ev.keystroke.key)
        {
            if ev.is_held {
                return true;
            }
            state.closed_by = None;
        }
        false
    }

    fn release_key(&self, generation: u64, source: ExitSource, stroke: &gpui::Keystroke) {
        let mut state = self.exit_state();
        if self.is_current(generation) {
            state.release(source, stroke);
        }
    }

    #[cfg(test)]
    fn escape_released(&self, generation: u64) {
        self.release_key(
            generation,
            ExitSource::Stage,
            &gpui::Keystroke::parse("escape").unwrap(),
        );
    }

    pub(crate) fn console_key_up(&self, generation: u64, stroke: &gpui::Keystroke) {
        self.release_key(generation, ExitSource::Console, stroke);
    }

    pub(crate) fn console_key(&self, generation: u64, ev: &KeyDownEvent) {
        self.close_key_from(generation, ExitSource::Console, ev, Instant::now());
    }

    fn close_key(&self, generation: u64, ev: &KeyDownEvent, now: Instant) -> bool {
        self.close_key_from(generation, ExitSource::Stage, ev, now)
    }

    fn close_key_from(
        &self,
        generation: u64,
        source: ExitSource,
        ev: &KeyDownEvent,
        now: Instant,
    ) -> bool {
        let mut state = self.exit_state();
        if !self.is_current(generation) || (source == ExitSource::Console && !self.is_fullscreen())
        {
            return false;
        }
        if emergency_shortcut(ev) {
            // The cut also stops the pads. Never deliver an extra stop
            // after the operator has reset the emergency state.
            self.pad_stop_requested.store(false, Ordering::Release);
            self.cut_requested.store(true, Ordering::Release);
        } else if let Some(key) = ExitKey::from_press(ev) {
            if ev.is_held || !state.confirm(now, source, key) {
                return false;
            }
            state.closed_by = Some(key);
        } else {
            // A modified Esc is never the second half of an on-air exit.
            // In particular, a Shift release before key-up must not arm it.
            if matches!(ev.keystroke.key.as_str(), "escape" | "f4") {
                state.cancel();
            }
            if source == ExitSource::Stage && !ev.is_held && pad_stop_shortcut(ev) {
                self.pad_stop_requested.store(true, Ordering::Release);
            }
            return false;
        }
        self.close_locked(&mut state, false);
        true
    }

    pub fn is_open(&self) -> bool {
        self.open_flag.load(Ordering::Acquire)
    }

    pub(crate) fn topmost_supported(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    /// Requested level. The Stage watchdog rolls this back if its own
    /// window cannot apply the change. Closing Stage keeps the preference.
    pub(crate) fn is_topmost(&self) -> bool {
        self.topmost.load(Ordering::Acquire)
    }

    pub(crate) fn set_topmost(&self, enabled: bool) -> Result<(), String> {
        if enabled && !self.topmost_supported() {
            return Err("Always on top is unavailable on this platform.".into());
        }
        let mut error = self.topmost_error.lock().unwrap_or_else(|e| e.into_inner());
        *error = None;
        self.topmost.store(enabled, Ordering::Release);
        Ok(())
    }

    /// Report errors in Studio, never on the audience's screen.
    pub(crate) fn take_topmost_error(&self) -> Option<String> {
        self.topmost_error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn apply_topmost_if_needed(
        &self,
        generation: u64,
        applied: &mut bool,
        apply: impl FnOnce(bool) -> Result<(), String>,
    ) {
        let requested = self.is_topmost();
        if requested == *applied || !self.is_current(generation) {
            return;
        }
        // Never hold a channel lock across a native call. The OS may
        // synchronously dispatch window messages from SetWindowPos.
        match apply(requested) {
            Ok(()) => *applied = requested,
            Err(message) => {
                let mut error = self.topmost_error.lock().unwrap_or_else(|e| e.into_inner());
                if self.is_current(generation) && self.is_topmost() == requested {
                    self.topmost.store(*applied, Ordering::Release);
                    *error = Some(message);
                }
            }
        }
    }

    pub fn active_display_id(&self) -> Option<DisplayId> {
        self.active_display.lock().ok()?.as_ref().map(|d| d.id)
    }

    // The fullscreen keyboard proxy belongs to a visible projector only.
    // Invalidate an armed exit across a hide, and wake once on restoration.
    fn update_visibility(&self, generation: u64, visible: bool) -> bool {
        let Ok(mut slot) = self.mailbox.lock() else {
            return false;
        };
        if !self.is_current(generation) || slot.visible == visible {
            return false;
        }
        slot.visible = visible;
        drop(slot);
        if !visible {
            let mut state = self.exit_state();
            if self.is_current(generation) {
                state.cancel();
            }
        }
        visible
    }

    fn visible_projector(&self) -> bool {
        self.is_fullscreen() && self.mailbox.lock().is_ok_and(|slot| slot.visible)
    }

    /// Only the covered console may act as a keyboard proxy for Stage.
    /// Never guess from an index, an old screen selection or the primary display.
    pub(crate) fn covered_session(&self, window: &Window, _cx: &App) -> Option<u64> {
        if !self.visible_projector() {
            return None;
        }
        let session = self.session();
        #[cfg(windows)]
        let (target, desk) = {
            use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
            // GPUI display() enumerates every panel per keypress and uses transient
            // indices on Windows. Compare the same HMONITOR used to reveal Stage.
            let hwnd = level::hwnd(window).ok()?;
            // SAFETY: this is the live GPUI console on its UI thread; read only.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
            let target = self
                .active_display
                .lock()
                .ok()?
                .as_ref()?
                .identity
                .panel
                .as_ref()?
                .0;
            (
                Some(target),
                (!monitor.0.is_null()).then_some(monitor.0 as usize),
            )
        };
        #[cfg(not(windows))]
        let (target, desk) = (
            self.active_display_id().map(|id| u32::from(id) as usize),
            window.display(_cx).map(|d| u32::from(d.id()) as usize),
        );
        console_session(session, self.is_fullscreen(), target, desk)
    }

    pub fn is_active_display(&self, target: &DisplayTarget) -> bool {
        self.active_display.lock().is_ok_and(|current| {
            current
                .as_ref()
                .is_some_and(|d| d.same_display(target, self.is_fullscreen()))
        })
    }

    pub fn close(&self) {
        self.close_locked(&mut self.exit_state(), false);
    }

    fn close_locked(&self, state: &mut ExitGuard, unexpected: bool) {
        state.cancel();
        state.unexpected = unexpected;
        self.open_flag.store(false, Ordering::Release);
        self.fullscreen_flag.store(false, Ordering::Release);
        if let Ok(mut current) = self.active_display.lock() {
            // Capture the diagnostic ordinal at close, never on the frame path.
            #[cfg(feature = "studio-pro")]
            {
                state.lost_index = current.as_ref().map(|display| display.index);
            }
            *current = None;
        }
        if let Ok(mut slot) = self.mailbox.lock() {
            *slot = Mailbox::default();
        }
        if let Ok(mut label) = self.active_display_label.lock() {
            label.clear();
        }
    }

    fn begin_window(&self, target: Option<&DisplayTarget>, label: &str, fullscreen: bool) {
        // GPUI removes windows asynchronously. A retired window must never
        // render the new session's frames or clear its open flag on Drop.
        let mut state = self.exit_state();
        state.cancel();
        state.unexpected = false;
        self.pad_stop_requested.store(false, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.window_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Ok(mut current) = self.active_display.lock() {
            *current = target.cloned();
        }
        if let Ok(mut active) = self.active_display_label.lock() {
            label.clone_into(&mut *active);
        }
        self.fullscreen_flag.store(fullscreen, Ordering::Release);
        self.open_flag.store(true, Ordering::Release);
    }

    fn is_current(&self, generation: u64) -> bool {
        self.is_open() && self.generation.load(Ordering::Acquire) == generation
    }

    // A native close button or taskbar close is an intentional dismissal.
    // A late WM_CLOSE must not claim a later window or hide a disconnect.
    fn native_close(&self, generation: u64) {
        let mut state = self.exit_state();
        if self.is_current(generation) {
            self.close_locked(&mut state, false);
        }
    }

    fn close_if_current(&self, generation: u64) {
        // A failed reveal, watchdog or disappearing window can still own
        // an open session. Intentional exits close the channel first.
        let mut state = self.exit_state();
        if self.is_current(generation) {
            self.close_locked(&mut state, true);
        }
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen_flag.load(Ordering::Acquire)
    }

    /// Opens the independent [`StageOutputWindow`] on the requested display index (or secondary
    /// display when `display_idx` is `None` and >=2 monitors exist), either borderless Fullscreen
    /// or Windowed.
    pub fn open_window(
        &self,
        display_idx: Option<usize>,
        fullscreen: bool,
        cx: &mut App,
    ) -> Result<DisplayTarget, String> {
        self.open_target(display_idx, None, fullscreen, None, cx)
    }

    /// The menu token must describe the same display in a fresh snapshot.
    /// An ordinal alone can be reassigned to the operator screen.
    pub fn open_window_on(
        &self,
        selected: &DisplayTarget,
        fullscreen: bool,
        cx: &mut App,
    ) -> Result<DisplayTarget, String> {
        self.open_target(Some(selected.index), Some(selected), fullscreen, None, cx)
    }

    pub(crate) fn open_program_window(
        &self,
        selected: &DisplayTarget,
        program: [u32; 2],
        cx: &mut App,
    ) -> Result<DisplayTarget, String> {
        self.open_target(Some(selected.index), Some(selected), false, Some(program), cx)
    }

    fn open_target(
        &self,
        display_idx: Option<usize>,
        selected: Option<&DisplayTarget>,
        fullscreen: bool,
        program: Option<[u32; 2]>,
        cx: &mut App,
    ) -> Result<DisplayTarget, String> {
        let displays = refresh_displays(cx);
        let primary = displays.iter().position(|d| d.identity.primary);
        let target_idx = select_display(display_idx, displays.len(), primary)?;
        let target = displays[target_idx].clone();
        if fullscreen && !target.identity.allows_fullscreen() {
            return Err("Cannot verify the physical display. Use windowed Stage instead.".into());
        }
        if selected.is_some_and(|old| !old.same_display(&target, fullscreen)) {
            return Err(
                "Display changed or disconnected. Refresh displays and choose again.".into(),
            );
        }
        if self.is_open() {
            if self.is_fullscreen() == fullscreen && self.is_active_display(&target) {
                if !fullscreen
                    && self.topmost_supported()
                    && !self
                        .session()
                        .is_some_and(|id| self.reveal_windowed(id, cx))
                {
                    return Err("Stage is still opening. Try again.".into());
                }
                return Ok(target);
            }
            return Err(
                "Close the active Stage window before changing its display or mode.".into(),
            );
        }

        // GPUI places the native window in logical units, even on a UHD monitor.
        let window_bounds = if fullscreen {
            WindowBounds::Fullscreen(target.identity.bounds)
        } else {
            let bounds = target.identity.bounds;
            let [w, h] = stage_window_size(
                program.unwrap_or([1280, 720]),
                [bounds.size.width.into(), bounds.size.height.into()],
            );
            WindowBounds::Windowed(Bounds::centered_at(bounds.center(), size(px(w), px(h))))
        };

        #[cfg(windows)]
        let placement = reveal::Placement::new(&target, window_bounds)?;
        self.begin_window(Some(&target), &target.label, fullscreen);
        let generation = self.generation.load(Ordering::Acquire);
        let channel = self.clone();
        let res = cx.open_window(
            stage_options(Some(target.id), window_bounds),
            move |window, cx| {
                window.set_window_title(if fullscreen {
                    "VoidCast · Stage"
                } else {
                    "VoidCast · Virtual Screen"
                });
                #[cfg(any(windows, target_os = "macos"))]
                if !fullscreen {
                    level::enable_resize(window);
                }
                cx.new(|cx| {
                    let view = StageOutputWindow::new(channel, cx);
                    view.watch_window(window, cx);
                    // GPUI focus within Stage, not native keyboard activation.
                    view.focus_handle.focus(window);
                    view
                })
            },
        );

        let _stage = res.map_err(|err| {
            self.native_close(generation);
            format!("Failed to open Stage Output window: {err}")
        })?;

        // The OS can renumber outputs while GPUI creates its HWND. No program
        // frame is published by Studio until this synchronous call returns.
        if !self.is_current(generation) || !target.still_present(&refresh_displays(cx), fullscreen)
        {
            self.native_close(generation);
            return Err("Display changed while opening Stage. Choose the display again.".into());
        }
        #[cfg(windows)]
        placement.reveal(_stage, self.clone(), cx);
        #[cfg(not(windows))]
        self.register_shown(generation, _stage);
        Ok(target)
    }
}

/// Independent GPUI stage projector / secondary-monitor output window.
pub struct StageOutputWindow {
    channel: StageOutputChannel,
    generation: u64,
    target: Option<DisplayTarget>,
    checked_display_at: Instant,
    displayed: Option<StageFrame>,
    topmost_applied: bool,
    focus_handle: FocusHandle,
}

impl StageOutputWindow {
    pub fn new(channel: StageOutputChannel, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let target = channel.active_display.lock().ok().and_then(|d| d.clone());
        let generation = channel.generation.load(Ordering::Acquire);
        channel.bind_window(generation, cx.entity_id());
        Self {
            generation,
            target,
            channel,
            checked_display_at: Instant::now(),
            displayed: None,
            topmost_applied: false,
            focus_handle,
        }
    }

    fn check_target(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.target.as_ref() else {
            return true;
        };
        self.checked_display_at = Instant::now();
        let displays = refresh_displays(cx);
        let actual = level::presentable(window)
            .then(|| stage_monitor(window, cx))
            .flatten();
        let fullscreen = self.channel.is_fullscreen();
        let hosts = displays.iter().map(|d| (&d.identity, d.monitor));
        let index = if fullscreen {
            if target.still_present(&displays, true) {
                return actual.is_none() || actual == target.monitor;
            }
            if !self.channel.visible_projector() || target.monitor != actual {
                return false;
            }
            renumbered_fullscreen_host(&target.identity, hosts, actual)
                .filter(|&i| i != target.index)
        } else {
            windowed_host(&target.identity, hosts, actual)
        };
        let Some(index) = index else {
            return false;
        };
        let next = &displays[index];
        if next != target {
            // Serialize with close/reopen; an old watchdog must never change
            // another session's display label or the fullscreen keyboard proxy.
            {
                let _guard = self.channel.exit_state();
                if !self.channel.is_current(self.generation)
                    || self.channel.is_fullscreen() != fullscreen
                {
                    return false;
                }
                if let Ok(mut current) = self.channel.active_display.lock() {
                    *current = Some(next.clone());
                }
                if let Ok(mut label) = self.channel.active_display_label.lock() {
                    next.label.clone_into(&mut *label);
                }
            }
            self.target = Some(next.clone());
            cx.notify();
        }
        true
    }

    fn watch_window(&self, window: &mut Window, cx: &Context<Self>) {
        let channel = self.channel.clone();
        let generation = self.generation;
        window.on_window_should_close(cx, move |_, _| {
            channel.native_close(generation);
            true
        });

        cx.observe_window_activation(window, |view, window, _| {
            if !window.is_window_active() {
                view.channel.cancel_exit(view.generation);
            }
        })
        .detach();

        // On a hot-unplug Windows can move the existing HWND to the primary
        // screen before the next watchdog tick. Never follow it in fullscreen.
        cx.observe_window_bounds(window, |view, window, cx| {
            if !view.channel.is_current(view.generation) || !level::presentable(window) {
                return;
            }
            let Some(actual) = stage_monitor(window, cx) else {
                return;
            };
            if view.target.as_ref().and_then(|d| d.monitor) != Some(actual)
                && (view.channel.is_fullscreen() || !view.check_target(window, cx))
            {
                view.retire(window);
            }
        })
        .detach();

        // On Windows a minimized HWND has no frame callback. Use the weak
        // view and this particular window handle, not a future paint, so
        // closing a retired generation never depends on restoring its HWND.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let keep = this.update_in(cx, |view, window, cx| {
                if !view.channel.is_current(view.generation)
                    || (view.checked_display_at.elapsed() >= DISPLAY_INTERVAL
                        && !view.check_target(window, cx))
                {
                    view.retire(window);
                    return false;
                }
                // A hidden/minimized HWND may consume an invalidation without
                // drawing. Wake exactly once on restore, including frozen frames.
                let visible = level::presentable(window);
                let wake = view.channel.update_visibility(view.generation, visible);
                if !visible {
                    return true;
                }
                if view.channel.take_notification(view.generation).is_some() || wake {
                    cx.notify();
                }
                // This is the owning Stage window, even when a frozen
                // image means no render callback is being scheduled.
                view.channel.apply_topmost_if_needed(
                    view.generation,
                    &mut view.topmost_applied,
                    |enabled| level::set(window, enabled),
                );
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    fn present(&mut self, window: &mut Window, next: Option<StageFrame>) {
        if let Some(old) = replace_frame(&mut self.displayed, next) {
            let _ = window.drop_image(old);
        }
    }

    fn retire(&mut self, window: &mut Window) {
        self.channel.close_if_current(self.generation);
        self.present(window, None);
        window.remove_window();
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Alt+F4 would otherwise become an unguarded native WM_CLOSE.
        if emergency_shortcut(ev)
            || ev.keystroke.key == "escape"
            || (ev.keystroke.key == "f4" && ev.keystroke.modifiers.alt)
        {
            window.prevent_default();
            cx.stop_propagation();
            if self.channel.close_key(self.generation, ev, Instant::now()) {
                self.retire(window);
            }
        }
    }
}

impl Drop for StageOutputWindow {
    fn drop(&mut self) {
        self.channel.close_if_current(self.generation);
    }
}

impl Focusable for StageOutputWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for StageOutputWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self
            .channel
            .poll_frame(self.generation, self.displayed.as_ref())
        {
            StagePoll::Retire => {
                self.present(window, None);
                window.defer(cx, |win, _| win.remove_window());
                return div().size_full().bg(gpui::black());
            }
            StagePoll::Changed(next) => self.present(window, next),
            StagePoll::Unchanged => {}
        }

        let presentation = self.channel.stage_presentation();
        let mut root = div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_key_up(cx.listener(|view, ev: &gpui::KeyUpEvent, _, cx| {
                if matches!(ev.keystroke.key.as_str(), "escape" | "f4") {
                    cx.stop_propagation();
                    view.channel
                        .release_key(view.generation, ExitSource::Stage, &ev.keystroke);
                }
            }))
            .relative()
            .size_full()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center();

        let movable = !self.channel.is_fullscreen() && !window.is_fullscreen();
        let Some((frame, test_overlay)) = &self.displayed else {
            // Never replace a missing/cleared frame or a delay warm-up with gray.
            return if movable {
                level::draggable(root)
            } else {
                root
            };
        };
        if presentation.gray {
            root = root.bg(gpui::rgb(0x292929));
        }
        root = root.overflow_hidden().child(sampling::stage_image(
            frame.clone(),
            (!self.channel.is_fullscreen()).then_some(presentation.fit),
            self.channel.clone(),
            self.generation,
        ));

        if *test_overlay {
            let display_label = self.channel.active_display_label.lock()
                .map(|s| s.clone()).unwrap_or_else(|_| "Stage Output".to_string());
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_2()
                    .border_color(gpui::rgb(0xE87D55))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .bg(gpui::rgba(0x141413D8))
                            .border_1()
                            .border_color(gpui::rgb(0xE87D55))
                            .text_sm()
                            .text_color(gpui::rgb(0xFAF9F5))
                            .child(format!("VOIDCAST STAGE OUTPUT • {display_label}")),
                    ),
            );
        }

        // Keep the native drag hit area above the test card as well.
        if movable {
            level::draggable(root)
        } else {
            root
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_window_respects_logical_bounds_and_rotation() {
        assert_eq!(stage_window_size([1920, 1080], [1920., 1080.]), [1280., 720.]);
        assert_eq!(stage_window_size([1080, 1920], [1080., 1920.]), [720., 1280.]);
        assert_eq!(stage_window_size([1024, 1024], [1024., 720.]), [612., 612.]);
        assert_eq!(stage_window_size([8192, 64], [1280., 720.]), [1088., 96.]);
    }

    fn key(name: &str, is_held: bool) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: gpui::Keystroke::parse(name).unwrap(),
            is_held,
        }
    }

    #[test]
    fn only_fullscreen_on_the_console_panel_owns_the_desk_keyboard() {
        assert_eq!(console_session(Some(42), true, Some(5), Some(5)), Some(42));
        for (session, full, stage, desk) in [
            (None, true, Some(5), Some(5)),
            (Some(42), false, Some(5), Some(5)),
            (Some(42), true, Some(5), Some(8)),
            (Some(42), true, None, None),
            (Some(42), true, Some(5), None),
            (Some(42), true, None, Some(5)),
        ] {
            assert_eq!(console_session(session, full, stage, desk), None);
        }
    }

    #[test]
    fn covered_desk_closes_just_stage_and_masks_repeats_until_a_fresh_key() {
        for chord in ["escape", "alt-f4"] {
            let stage = StageOutputChannel::new();
            let press = key(chord, false);
            let repeat = key(chord, true);
            stage.begin_window(None, "Windowed", false);
            stage.console_key(stage.session().unwrap(), &press);
            assert!(stage.is_open());
            stage.begin_window(None, "Full", true);
            let id = stage.session().unwrap();
            stage.console_key(id, &key("b", false));
            stage.console_key(id, &key("alt-shift-f4", false));
            stage.console_key(id, &key("shift-escape", false));
            stage.console_key(id, &repeat);
            assert!(stage.is_open());
            assert!(!stage.take_pad_stop_request()); // desk handles Shift+Esc directly
            stage.console_key(id, &press);
            assert!(!stage.is_open());
            assert!(!stage.take_cut_request() && !stage.take_unexpected_close());
            assert!(stage.mask_closed_repeat(&repeat));
            assert!(!stage.mask_closed_repeat(&key("b", true)));
            assert!(!stage.mask_closed_repeat(&press));
            assert!(!stage.mask_closed_repeat(&repeat));
        }
    }

    #[test]
    fn console_confirmation_requires_same_origin_chord_session_and_release() {
        let stage = StageOutputChannel::new();
        let esc = key("escape", false);
        let alt = key("alt-f4", false);
        let now = Instant::now();
        stage.begin_window(None, "Stage", true);
        stage.set_on_air(true);
        let old = stage.session().unwrap();
        stage.console_key(old, &esc);
        stage.console_key_up(old, &esc.keystroke);
        stage.cancel_console_exit();
        assert!(!stage.exit_pending());
        stage.console_key(old, &esc);
        stage.console_key_up(old, &esc.keystroke);
        assert!(!stage.close_key(old, &esc, now)); // no confirmation across windows
        stage.escape_released(old);
        stage.console_key(old, &esc);
        stage.console_key_up(old, &key("shift-escape", false).keystroke);
        assert!(!stage.exit_pending());
        stage.console_key(old, &esc);
        stage.console_key_up(old, &esc.keystroke);
        stage.console_key(old, &alt);
        assert_eq!(stage.exit_chord(), Some("Alt+F4"));
        stage.begin_window(None, "Next", true);
        let id = stage.session().unwrap();
        stage.console_key(id, &alt);
        stage.console_key_up(old, &alt.keystroke);
        stage.console_key_up(id, &esc.keystroke);
        stage.console_key(id, &alt);
        stage.console_key_up(id, &key("f4", false).keystroke); // Alt released first
        stage.console_key(id, &key("alt-f4", true));
        assert!(stage.is_open());
        stage.console_key(id, &alt);
        assert!(!stage.is_open() && !stage.exit_pending());
    }

    #[test]
    fn alt_f4_and_native_dismissal_are_intentional_not_lost_displays() {
        let stage = StageOutputChannel::new();
        let now = Instant::now();
        let alt = key("alt-f4", false);
        stage.begin_window(None, "Stage", false);
        stage.set_on_air(true);
        let id = stage.session().unwrap();
        assert!(!stage.close_key(id, &alt, now));
        assert!(!stage.close_key(id, &alt, now)); // missing KeyUp
        stage.release_key(id, ExitSource::Stage, &alt.keystroke);
        assert!(!stage.close_key(id, &alt, now + ESC_CONFIRM));
        stage.release_key(id, ExitSource::Stage, &alt.keystroke);
        assert!(stage.close_key(id, &alt, now + ESC_CONFIRM));
        assert!(!stage.take_unexpected_close());
        stage.begin_window(None, "Next", true);
        stage.native_close(id);
        let next = stage.session().unwrap();
        stage.native_close(next);
        stage.close_if_current(next); // native close followed by Drop
        assert!(!stage.is_open() && !stage.take_unexpected_close());
        stage.begin_window(None, "Lost", true);
        let lost = stage.session().unwrap();
        stage.close_if_current(lost);
        stage.native_close(lost);
        assert!(stage.take_unexpected_close());
    }

    #[test]
    fn on_air_escape_needs_a_release_and_two_presses_in_the_same_window() {
        for fullscreen in [true, false] {
            let stage = StageOutputChannel::new();
            let console = stage.clone();
            stage.begin_window(None, "Stage", fullscreen);
            let session = stage.session().unwrap();
            let image = crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap();
            stage.push_frame(session, image.clone(), false);
            console.set_on_air(true);
            let press = key("escape", false);
            let repeat = key("escape", true);
            let now = Instant::now();
            assert!(!stage.close_key(session, &repeat, now));
            assert!(!console.exit_pending());
            assert!(!stage.close_key(session, &press, now));
            assert!(console.exit_pending());
            assert!(!stage.close_key(session, &press, now));
            assert!(!stage.close_key(session, &repeat, now));
            stage.escape_released(session);
            console.set_on_air(true);
            assert!(!stage.close_key(session, &repeat, now));
            assert!(matches!(
                stage.poll_frame(session, None),
                StagePoll::Changed(Some((frame, false))) if Arc::ptr_eq(&image, &frame)
            ));
            assert!(stage.close_key(session, &press, now + Duration::from_millis(1999)));
            stage.close_if_current(session);
            assert!(!console.is_open() && !console.exit_pending());
            assert!(!console.take_cut_request() && !console.take_unexpected_close());
        }
    }

    #[test]
    fn shift_escape_only_requests_pad_stop_in_both_modes_and_window_types() {
        for fullscreen in [true, false] {
            for live in [true, false] {
                let stage = StageOutputChannel::new();
                let console = stage.clone();
                stage.begin_window(None, "Stage", fullscreen);
                let id = stage.session().unwrap();
                stage.set_on_air(live);
                let now = Instant::now();
                let stop = key("shift-escape", false);
                assert!(pad_stop_shortcut(&stop));
                assert!(!stage.close_key(id, &stop, now));
                assert!(!stage.close_key(id, &stop, now));
                assert!(!console.take_cut_request());
                assert!(console.take_pad_stop_request());
                assert!(!console.take_pad_stop_request());
                let repeat = key("shift-escape", true);
                assert!(pad_stop_shortcut(&repeat));
                assert!(!stage.close_key(id, &repeat, now));
                stage.escape_released(id);
                assert!(!console.take_pad_stop_request());
                assert!(!console.exit_pending() && !console.take_unexpected_close());
                assert_eq!(console.session(), Some(id));
                assert_eq!(console.is_fullscreen(), fullscreen);
            }
        }
    }

    #[test]
    fn modified_escape_cannot_confirm_a_pending_exit_or_trigger_a_different_stop() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "Stage", true);
        let id = stage.session().unwrap();
        let now = Instant::now();
        let plain = key("escape", false);
        for chord in [
            "shift-escape",
            "ctrl-escape",
            "alt-escape",
            "cmd-escape",
            "fn-escape",
            "ctrl-shift-escape",
            "alt-shift-escape",
            "fn-shift-escape",
        ] {
            let modified = key(chord, false);
            let stop = chord == "shift-escape";
            assert_eq!(pad_stop_shortcut(&modified), stop);
            stage.set_on_air(true);
            assert!(!stage.close_key(id, &plain, now));
            stage.escape_released(id);
            assert!(!stage.close_key(id, &modified, now));
            stage.escape_released(id); // Shift may have been released first.
            assert!(!stage.exit_pending());
            assert_eq!(stage.take_pad_stop_request(), stop);
            assert!(!stage.close_key(id, &plain, now));
            stage.set_on_air(false);
            assert!(!stage.close_key(id, &modified, now));
            assert_eq!(stage.take_pad_stop_request(), stop);
            assert!(!stage.take_cut_request() && stage.is_open());
        }
    }

    #[test]
    fn stage_pad_requests_do_not_cross_sessions_and_emergency_cut_supersedes_them() {
        let stage = StageOutputChannel::new();
        let now = Instant::now();
        let stop = key("shift-escape", false);
        stage.begin_window(None, "First", false);
        let old = stage.session().unwrap();
        assert!(!stage.close_key(old, &stop, now));
        stage.close();
        stage.begin_window(None, "Next", true);
        assert!(!stage.take_pad_stop_request());
        assert!(!stage.close_key(old, &stop, now));
        assert!(!stage.take_pad_stop_request());
        let id = stage.session().unwrap();
        assert!(!stage.close_key(id, &stop, now));
        assert!(stage.close_key(id, &key("ctrl-shift-f12", false), now));
        assert!(!stage.take_pad_stop_request());
        assert!(stage.take_cut_request());
        assert!(!stage.take_cut_request());
        assert!(!stage.is_open());
    }

    #[test]
    fn escape_timeout_blur_and_mode_changes_each_cancel_confirmation() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "Stage", true);
        let session = stage.session().unwrap();
        let press = key("escape", false);
        let now = Instant::now();
        stage.set_on_air(true);
        assert!(!stage.close_key(session, &press, now));
        stage.escape_released(session);
        assert!(!stage.exit_state().pending(now + ESC_CONFIRM));
        assert!(!stage.close_key(session, &press, now + ESC_CONFIRM));
        stage.escape_released(session);
        stage.cancel_exit(session);
        assert!(!stage.exit_pending());
        assert!(!stage.close_key(session, &press, now + ESC_CONFIRM));
        stage.escape_released(session);
        stage.set_on_air(false);
        assert!(!stage.exit_pending());
        stage.set_on_air(true);
        assert!(!stage.close_key(session, &press, now + ESC_CONFIRM));
        stage.set_on_air(false);
        assert!(stage.close_key(session, &press, now + ESC_CONFIRM));
        assert!(!stage.is_open() && !stage.take_unexpected_close());
    }

    #[test]
    fn emergency_and_console_close_never_wait_for_escape_confirmation() {
        let stage = StageOutputChannel::new();
        stage.set_on_air(true);
        let now = Instant::now();
        let esc = key("escape", false);
        let cut = key("ctrl-shift-f12", false);
        stage.begin_window(None, "First", false);
        let old = stage.session().unwrap();
        assert!(!stage.close_key(old, &esc, now));
        stage.close();
        assert!(!stage.is_open() && !stage.exit_pending());
        stage.begin_window(None, "Second", true);
        let current = stage.session().unwrap();
        assert!(!stage.close_key(old, &cut, now));
        assert!(!stage.take_cut_request());
        assert!(!stage.close_key(current, &esc, now));
        stage.escape_released(old);
        assert!(!stage.close_key(current, &esc, now));
        stage.cancel_exit(old);
        assert!(stage.exit_pending());
        assert!(stage.close_key(current, &cut, now));
        stage.close_if_current(current);
        assert!(!stage.exit_pending() && !stage.is_open());
        assert!(stage.take_cut_request() && !stage.take_cut_request());
        assert!(!stage.take_unexpected_close());
    }

    #[test]
    fn display_loss_still_retires_and_warns_studio_only_once() {
        let stage = StageOutputChannel::new();
        let console = stage.clone();
        stage.begin_window(None, "Lost", true);
        stage.set_on_air(true);
        let old = stage.session().unwrap();
        assert!(!stage.close_key(old, &key("escape", false), Instant::now()));
        stage.close_if_current(old);
        assert!(!console.is_open() && !console.exit_pending());
        assert!(console.take_unexpected_close());
        stage.close_if_current(old);
        assert!(!console.take_unexpected_close() && !console.take_cut_request());
        stage.begin_window(None, "Lost again", true);
        stage.close_if_current(stage.session().unwrap());
        stage.begin_window(None, "New", false);
        stage.close_if_current(old);
        assert!(console.is_open() && !console.take_unexpected_close());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn topmost_is_session_local_and_applied_once_per_window_or_change() {
        let stage = StageOutputChannel::new();
        let controls = stage.clone();
        assert!(!controls.is_topmost());
        controls.set_topmost(true).unwrap();
        let mut applied = false;
        let mut calls = Vec::new();
        let mut set = |enabled| {
            calls.push(enabled);
            Ok(())
        };
        stage.apply_topmost_if_needed(0, &mut applied, &mut set);
        stage.begin_window(None, "Windowed", false);
        let first = stage.session().unwrap();
        for _ in 0..120 {
            stage.apply_topmost_if_needed(first, &mut applied, &mut set);
        }
        assert!(applied);
        stage.close();
        stage.begin_window(None, "Fullscreen", true);
        let second = stage.session().unwrap();
        let mut reopened = false;
        stage.apply_topmost_if_needed(second, &mut reopened, &mut set);
        assert!(reopened);
        controls.set_topmost(false).unwrap();
        stage.apply_topmost_if_needed(first, &mut applied, &mut set);
        stage.apply_topmost_if_needed(second, &mut reopened, &mut set);
        assert!(!reopened);
        assert_eq!(calls, [true, true, false]);
        assert!(controls.take_topmost_error().is_none());
        assert!(stage.is_open() && stage.is_fullscreen());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn level_failure_rolls_back_without_retry_or_losing_program() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "Stage", false);
        let generation = stage.session().unwrap();
        let mut applied = false;
        for requested in [true, false] {
            stage.set_topmost(requested).unwrap();
            stage.apply_topmost_if_needed(generation, &mut applied, |_| Err("denied".into()));
            assert_eq!(stage.is_topmost(), !requested);
            assert_eq!(stage.is_topmost(), applied);
            stage.apply_topmost_if_needed(generation, &mut applied, |_| panic!("retry loop"));
            assert_eq!(stage.take_topmost_error().as_deref(), Some("denied"));
            assert!(stage.take_topmost_error().is_none());
            assert_eq!(stage.session(), Some(generation));
            stage.set_topmost(requested).unwrap();
            stage.apply_topmost_if_needed(generation, &mut applied, |_| Ok(()));
            assert_eq!(applied, requested);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn failed_retired_window_cannot_undo_a_newer_request() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "First", false);
        stage.set_topmost(true).unwrap();
        let first = stage.session().unwrap();
        let mut applied = false;
        stage.apply_topmost_if_needed(first, &mut applied, |_| {
            stage.close();
            stage.begin_window(None, "Second", false);
            Err("retired".into())
        });
        assert!(stage.is_topmost());
        assert!(stage.take_topmost_error().is_none());
        assert_ne!(stage.session(), Some(first));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn missing_platform_support_cannot_enable_topmost() {
        let stage = StageOutputChannel::new();
        assert!(!stage.topmost_supported());
        assert!(stage.set_topmost(true).is_err());
        assert!(!stage.is_topmost());
    }

    #[test]
    fn cut_only_accepts_one_deliberate_ctrl_shift_f12() {
        assert!(emergency_shortcut(&key("ctrl-shift-f12", false)));
        assert!(!emergency_shortcut(&key("ctrl-shift-f12", true)));
        for keys in ["escape", "f12", "ctrl-f12", "shift-f12", "ctrl-alt-shift-f12", "ctrl-shift-f11"] {
            assert!(!emergency_shortcut(&key(keys, false)));
        }
        let stage = StageOutputChannel::new();
        stage.cut_requested.store(true, Ordering::Release);
        stage.close();
        assert!(stage.take_cut_request());
        assert!(!stage.take_cut_request());
    }

    #[test]
    fn physical_pixels_keep_mixed_dpi_placement_logical() {
        let bounds = Bounds::new(
            gpui::point(px(-2560.0), px(0.0)),
            size(px(2560.0), px(1440.0)),
        );
        let native = NativeMonitor {
            handle: 4,
            rect: [-3840, 0, 0, 2160],
            primary: false,
            interface: Some("panel".into()),
        };
        let physical = native.physical_size(bounds, false);
        assert_eq!(physical, Some([3840, 2160]));
        let mut identity = DisplayIdentity {
            uuid: Some(12),
            panel: Some((4, "panel".into())),
            primary: false,
            bounds,
            physical,
        };
        let (label, width, height) = identity.label(1);
        assert!(label.contains("3840x2160 px"));
        assert_eq!([width, height], [3840, 2160]);
        assert_eq!(identity.bounds, bounds);
        assert_eq!(native.physical_size(bounds, true), None);
        let mut other = bounds;
        other.origin.x = px(0.0);
        assert_eq!(native.physical_size(other, false), None);
        identity.physical = None;
        identity.panel = None;
        assert!(identity.label(1).0.contains("2560x1440 logical"));
    }

    #[test]
    fn reused_display_number_or_adapter_uuid_cannot_redirect_fullscreen() {
        let selected = DisplayIdentity {
            uuid: Some(123),
            panel: Some((8, "old".into())),
            primary: false,
            bounds: Bounds::default(),
            physical: Some([1920, 1080]),
        };
        assert!(selected.accepts(&selected, true));
        let mut current = selected.clone();
        current.uuid = Some(124);
        assert!(!selected.accepts(&current, true));
        current = selected.clone();
        current.panel = Some((8, "other".into()));
        assert!(!selected.accepts(&current, true));
        current = selected.clone();
        current.primary = true;
        assert!(!selected.accepts(&current, true));
        current = selected.clone();
        current.physical = Some([3840, 2160]);
        assert!(!selected.accepts(&current, true));
        current = selected.clone();
        current.panel = None;
        assert!(!selected.accepts(&current, true));
        if cfg!(windows) {
            assert!(!current.accepts(&current, true));
        }
        current.uuid = None;
        assert!(!current.accepts(&current, true));
        assert!(current.accepts(&current, false));
    }

    #[test]
    fn visible_projector_survives_only_verified_ordinal_changes() {
        let c = DisplayIdentity {
            uuid: Some(33),
            panel: Some((303, "panel-c".into())),
            primary: false,
            bounds: Bounds::default(),
            physical: Some([1920, 1080]),
        };
        let mut desk = c.clone();
        desk.panel = Some((101, "desk".into()));
        desk.primary = true;
        let mut b = c.clone();
        b.panel = Some((202, "panel-b".into()));
        let abc = [(&desk, Some(101)), (&b, Some(202)), (&c, Some(303))];
        let ac = [(&desk, Some(101)), (&c, Some(303))];
        assert_eq!(
            renumbered_fullscreen_host(&c, abc.into_iter(), Some(303)),
            Some(2)
        );
        assert_eq!(
            renumbered_fullscreen_host(&c, ac.into_iter(), Some(303)),
            Some(1)
        );
        assert_eq!(
            renumbered_fullscreen_host(&b, ac.into_iter(), Some(303)),
            None
        );
        assert_eq!(
            renumbered_fullscreen_host(&c, ac.into_iter(), Some(101)),
            None
        );
        assert_eq!(renumbered_fullscreen_host(&c, ac.into_iter(), None), None);
        assert_eq!(
            renumbered_fullscreen_host(&c, [(&c, None)].into_iter(), Some(303)),
            None
        );
        let mut other = c.clone();
        other.panel = Some((303, "different".into()));
        let verify = |candidate: &DisplayIdentity| {
            renumbered_fullscreen_host(&c, [(candidate, Some(303))].into_iter(), Some(303))
        };
        assert_eq!(verify(&other), None); // reused HMONITOR, name, resolution and UUID
        other = c.clone();
        other.primary = true;
        assert_eq!(verify(&other), None);
        other = c.clone();
        other.bounds.origin.x = px(1.);
        assert_eq!(verify(&other), None);
        other = c.clone();
        other.panel = None;
        assert_eq!(verify(&other), None);
        other = c.clone();
        other.panel = Some((404, "PANEL-C".into()));
        let duplicates = [(&c, Some(303)), (&other, Some(404))];
        assert_eq!(
            renumbered_fullscreen_host(&c, duplicates.into_iter(), Some(303)),
            None
        );
        assert_eq!(
            renumbered_fullscreen_host(&c, duplicates.into_iter().rev(), Some(303)),
            None
        );
    }

    #[test]
    fn drag_rebinds_the_window_but_unplug_cannot_redirect_it() {
        let a = DisplayIdentity {
            uuid: Some(1),
            panel: Some((11, "desk".into())),
            primary: true,
            bounds: Bounds::default(),
            physical: Some([1920, 1080]),
        };
        let mut b = a.clone();
        b.uuid = Some(2);
        b.panel = Some((22, "second".into()));
        b.primary = false;
        let both = [(&a, Some(11)), (&b, Some(22))];
        assert_eq!(windowed_host(&a, both.into_iter(), Some(22)), Some(1));
        assert_eq!(windowed_host(&b, both.into_iter(), None), Some(1));

        // The user dragged to B. Removing A, reordering or a DPI change on
        // B must not shut down the movable output. Physical projection is strict.
        let mut changed = b.clone();
        changed.primary = true;
        changed.bounds.size.width = px(1280.);
        let just_b = [(&changed, Some(22))];
        assert_eq!(windowed_host(&b, just_b.into_iter(), Some(22)), Some(0));
        assert!(!b.accepts(&changed, true));
        assert_eq!(windowed_host(&a, just_b.into_iter(), Some(22)), None);
        changed.panel = Some((22, "replacement".into()));
        assert_eq!(
            windowed_host(&b, [(&changed, Some(22))].into_iter(), Some(22)),
            None
        );
    }

    #[test]
    fn hide_releases_the_console_and_restore_wakes_a_frozen_stage_only_once() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "A", true);
        let a = stage.session().unwrap();
        stage.set_on_air(true);
        assert!(stage.update_visibility(a, true));
        stage.console_key(a, &key("escape", false));
        assert!(stage.exit_pending());
        assert!(!stage.update_visibility(a, false));
        assert!(!stage.exit_pending());
        assert!(!stage.visible_projector());
        for _ in 0..4 {
            assert!(!stage.update_visibility(a, false));
        }
        assert!(stage.update_visibility(a, true));
        assert!(!stage.update_visibility(a, true));
        assert!(stage.visible_projector());
        stage.close();
        stage.begin_window(None, "B", true);
        assert!(!stage.update_visibility(a, true));
        assert!(!stage.visible_projector());
        let b = stage.session().unwrap();
        assert!(stage.update_visibility(b, true));
        assert!(!stage.update_visibility(a, false));
        assert!(stage.visible_projector());
    }

    #[test]
    fn ui_display_cache_expires_but_open_and_watchdog_bypass_it() {
        let start = Instant::now();
        let loads = std::cell::Cell::new(0);
        let read = || {
            loads.set(loads.get() + 1);
            Vec::new()
        };
        display_snapshot(start, true, read);
        for ms in 0..500 {
            display_snapshot(start + Duration::from_millis(ms), false, read);
        }
        assert_eq!(loads.get(), 1);
        display_snapshot(start + DISPLAY_INTERVAL, false, read);
        assert_eq!(loads.get(), 2);
        display_snapshot(start + DISPLAY_INTERVAL, true, read);
        assert_eq!(loads.get(), 3);
        DISPLAY_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn stage_opens_without_taking_keyboard_focus_or_changing_its_bounds() {
        let rect = Bounds::new(gpui::point(px(-1280.), px(0.)), size(px(1280.), px(720.)));
        for bounds in [WindowBounds::Windowed(rect), WindowBounds::Fullscreen(rect)] {
            let options = stage_options(None, bounds);
            assert!(!options.focus);
            assert_eq!(options.show, !cfg!(windows));
            assert_eq!(options.window_bounds, Some(bounds));
            assert_eq!(
                options.is_movable,
                matches!(bounds, WindowBounds::Windowed(_))
            );
            assert_eq!(options.is_resizable, options.is_movable);
            assert_eq!(
                options.window_min_size,
                options.is_movable.then_some(size(px(96.), px(96.)))
            );
        }
    }

    #[test]
    fn missing_stage_target_never_silently_redirects_to_the_operator() {
        assert!(select_display(Some(1), 1, Some(0)).is_err());
        assert!(select_display(None, 0, None).is_err());
        assert_eq!(select_display(None, 1, Some(0)), Ok(0));
        assert_eq!(select_display(None, 3, Some(0)), Ok(1));
        assert_eq!(select_display(None, 3, Some(1)), Ok(0));
        assert_eq!(select_display(Some(2), 3, Some(2)), Ok(2));
    }

    #[test]
    fn diagnostics_and_delayed_images_belong_to_one_stage_session() {
        let stage = StageOutputChannel::new();
        let frame = crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0, 0, 0, 255]).unwrap();
        stage.begin_window(None, "A", false);
        let a = stage.session().unwrap();
        stage.push_frame(a, frame.clone(), true);
        assert!(stage.mailbox.lock().unwrap().latest.as_ref().unwrap().1);
        stage.push_frame(a, frame.clone(), false);
        assert!(!stage.mailbox.lock().unwrap().latest.as_ref().unwrap().1);
        stage.close();
        stage.begin_window(None, "B", false);
        stage.push_frame(a, frame, true);
        assert!(stage.mailbox.lock().unwrap().latest.is_none());
        assert_ne!(stage.session(), Some(a));
    }

    #[test]
    fn dispatch_notifies_the_current_stage_once_until_it_paints() {
        let stage = StageOutputChannel::new();
        let image = |red| {
            crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0, 0, red, 255]).unwrap()
        };
        stage.begin_window(None, "First", true);
        let a = stage.session().unwrap();
        let owner = gpui::EntityId::from(17u64);
        stage.bind_window(a, owner);
        assert_eq!(stage.take_notification(a), None);
        stage.push_frame(a, image(1), false);
        assert_eq!(stage.take_notification(a), Some(owner));
        let last = image(2);
        stage.push_frame(a, last.clone(), false);
        assert_eq!(stage.take_notification(a), None);
        assert!(matches!(stage.poll_frame(a, None),
            StagePoll::Changed(Some((img, false))) if Arc::ptr_eq(&img, &last)));
        stage.push_frame(a, last.clone(), false);
        assert_eq!(stage.take_notification(a), None, "frozen image");
        stage.push_frame(a, last, true);
        assert_eq!(stage.take_notification(a), Some(owner), "overlay changed");

        stage.close();
        stage.begin_window(None, "Second", false);
        let b = stage.session().unwrap();
        let replacement = gpui::EntityId::from(18u64);
        stage.push_frame(b, image(3), false);
        assert_eq!(stage.take_notification(b), None, "window not bound yet");
        stage.bind_window(b, replacement);
        stage.bind_window(a, owner);
        assert_eq!(stage.take_notification(a), None);
        assert_eq!(stage.take_notification(b), Some(replacement));
    }

    #[test]
    fn minimized_window_retires_without_paint_and_cannot_borrow_new_generation() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "First", false);
        let a = stage.session().unwrap();
        let frame =
            crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0, 20, 30, 255]).unwrap();
        let weak = Arc::downgrade(&frame);
        stage.push_frame(a, frame.clone(), false);
        let mut displayed = Some((frame, false));
        assert!(matches!(
            stage.poll_frame(a, displayed.as_ref()),
            StagePoll::Unchanged
        ));

        // No render callback between closing this Stage and opening its successor.
        stage.close();
        stage.begin_window(None, "Second", false);
        let b = stage.session().unwrap();
        let newer =
            crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![4, 0, 3, 255]).unwrap();
        stage.push_frame(b, newer.clone(), true);
        assert!(matches!(
            stage.poll_frame(a, displayed.as_ref()),
            StagePoll::Retire
        ));
        stage.close_if_current(a);
        drop(replace_frame(&mut displayed, None));
        assert!(weak.upgrade().is_none());
        assert!(replace_frame(&mut displayed, None).is_none());
        assert_eq!(stage.session(), Some(b));
        assert!(matches!(stage.poll_frame(b, displayed.as_ref()),
            StagePoll::Changed(Some((img, true))) if Arc::ptr_eq(&newer, &img)));
        stage.close();
        assert!(matches!(
            stage.poll_frame(b, displayed.as_ref()),
            StagePoll::Retire
        ));
    }

    #[test]
    fn stage_reuses_frozen_image_and_drops_only_the_superseded_atlas_entry() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "Stage", false);
        let id = stage.session().unwrap();
        let image = |red| {
            crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0, 0, red, 255]).unwrap()
        };
        let held = image(10);
        let mut displayed = Some((held.clone(), false));
        stage.push_frame(id, held.clone(), true);
        let StagePoll::Changed(next) = stage.poll_frame(id, displayed.as_ref()) else {
            panic!("diagnostic overlay change was lost");
        };
        assert!(replace_frame(&mut displayed, next).is_none());
        assert!(matches!(
            stage.poll_frame(id, displayed.as_ref()),
            StagePoll::Unchanged
        ));

        let skipped = image(20);
        let weak = Arc::downgrade(&skipped);
        stage.push_frame(id, skipped, false);
        let newest = image(30);
        stage.push_frame(id, newest.clone(), false);
        assert!(weak.upgrade().is_none());
        let StagePoll::Changed(next) = stage.poll_frame(id, displayed.as_ref()) else {
            panic!("latest frame missing");
        };
        let retired = replace_frame(&mut displayed, next).unwrap();
        assert!(Arc::ptr_eq(&retired, &held));
        assert!(Arc::ptr_eq(&displayed.as_ref().unwrap().0, &newest));
        assert!(matches!(
            stage.poll_frame(id, displayed.as_ref()),
            StagePoll::Unchanged
        ));
    }

    #[test]
    fn retiring_window_cannot_close_a_reopened_stage() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "A", true);
        let old = stage.generation.load(Ordering::Acquire);
        stage.close();
        assert!(!stage.is_open());
        assert!(!stage.is_fullscreen());
        assert!(stage.active_display_label.lock().unwrap().is_empty());
        stage.begin_window(None, "B", false);
        assert!(!stage.is_current(old));
        stage.close_if_current(old);
        assert!(stage.is_open());
        assert_eq!(*stage.active_display_label.lock().unwrap(), "B");
        stage.close_if_current(stage.generation.load(Ordering::Acquire));
        assert!(!stage.is_open());
    }
}
