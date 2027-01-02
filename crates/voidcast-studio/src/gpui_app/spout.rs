//! Isolated SpoutDX (Windows) / Syphon (macOS) bridge. Each direction has one in-flight request at most.
//! The UI never reads, writes or waits on pipes, including startup and shutdown.
use super::*;
#[cfg(test)]
use crate::workspace::PROGRAM_SIZES;
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::thread;

#[cfg(target_os = "macos")]
mod shared;

const PROGRAM: &[u8] = b"VoidCast Program";
const TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));
pub(super) const BRAND: &str = if cfg!(target_os = "macos") {
    "Syphon"
} else {
    "Spout"
};
const CARD_TITLE: &str = if cfg!(target_os = "macos") {
    "Syphon"
} else {
    "Spout 2"
};

// The display name is not a Syphon address. Pin a receiver to the published
// UUID even if another app later registers a server with the very same name.
// Spout, in contrast, uses the original Windows code-page bytes as its address.
fn syphon_fields(raw: &[u8]) -> Option<(&str, &str)> {
    let (id, name) = std::str::from_utf8(raw).ok()?.split_once('\t')?;
    let valid = id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    (valid && !name.trim().is_empty()).then_some((id, name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source(Vec<u8>);

impl Source {
    fn argument(&self) -> String {
        use std::fmt::Write;
        self.0.iter().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
    }

    fn same_sender(&self, other: &Self) -> bool {
        if cfg!(target_os = "macos") {
            if let (Some((a, _)), Some((b, _))) = (syphon_fields(&self.0), syphon_fields(&other.0))
            {
                return a.eq_ignore_ascii_case(b);
            }
        }
        self == other
    }

    fn label(&self) -> String {
        let raw = if cfg!(target_os = "macos") {
            syphon_fields(&self.0).map_or(self.0.as_slice(), |(_, name)| name.as_bytes())
        } else {
            self.0.as_slice()
        };
        String::from_utf8_lossy(raw)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(36)
            .collect()
    }

    fn receiver_label(&self) -> String {
        if cfg!(target_os = "macos") {
            if let Some((uuid, _)) = syphon_fields(&self.0) {
                return format!("{} · {}", self.label(), &uuid[..8]);
            }
        }
        self.label()
    }
}

#[derive(Debug, PartialEq)]
enum Reply {
    Name(Source),
    Sources(Vec<Source>),
    Done,
    Sent,
    Frame(u32, u32, Vec<u8>),
    Unchanged,
    Waiting,
}

// Must match valid_size() and the tightly packed BGRA8 wire layout in
// tools/spout/bridge.cpp and tools/syphon/bridge.mm. Inputs can be smaller than Program.
const MAX_BRIDGE_PIXELS: u32 = 4096 * 2160;

fn bridge_frame_bytes(w: u32, h: u32) -> Option<usize> {
    if (1..=4096).contains(&w) && (1..=4096).contains(&h) && w * h <= MAX_BRIDGE_PIXELS {
        Some((w * h * 4) as usize)
    } else {
        None
    }
}

fn read_reply(r: &mut impl Read) -> io::Result<Reply> {
    let mut header = [0u8; 12];
    r.read_exact(&mut header)?;
    read_payload(r, header)
}

fn read_payload(r: &mut impl Read, header: [u8; 12]) -> io::Result<Reply> {
    let a = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let b = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let invalid = || io::Error::other(format!("Invalid {BRAND} bridge reply"));
    match (&header[0..4], a, b) {
        (b"BGRA", w, h) => {
            let mut pixels = vec![0; bridge_frame_bytes(w, h).ok_or_else(invalid)?];
            r.read_exact(&mut pixels)?;
            Ok(Reply::Frame(w, h, pixels))
        }
        (b"NAME" | b"FAIL", 1..=255, 0) => {
            let mut bytes = vec![0; a as usize];
            r.read_exact(&mut bytes)?;
            if &header[..4] == b"FAIL" {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
            }
            if bytes.contains(&0) || (cfg!(target_os = "macos") && syphon_fields(&bytes).is_none())
            {
                return Err(invalid());
            }
            Ok(Reply::Name(Source(bytes)))
        }
        (b"DONE", 0, 0) => Ok(Reply::Done),
        (b"SENT", 0, 0) => Ok(Reply::Sent),
        (b"IDLE", 0, 0) => Ok(Reply::Unchanged),
        (b"WAIT", 0, 0) => Ok(Reply::Waiting),
        _ => Err(invalid()),
    }
}

fn read_list(r: &mut impl Read) -> io::Result<Reply> {
    let mut sources: Vec<Source> = Vec::new();
    for _ in 0..=256 {
        match read_reply(r)? {
            Reply::Done => return Ok(Reply::Sources(sources)),
            Reply::Name(source) => {
                if !cfg!(target_os = "macos") || !sources.iter().any(|old| old.same_sender(&source))
                {
                    sources.push(source);
                }
            }
            _ => break,
        }
    }
    Err(io::Error::other(format!("Invalid {BRAND} sender list")))
}

fn bridge_path() -> io::Result<PathBuf> {
    if !SUPPORTED {
        return Err(io::Error::other("GPU sharing requires Windows or macOS"));
    }
    let hint = if cfg!(target_os = "macos") {
        "Reinstall the Mac app for this processor"
    } else {
        "docs/spout.md"
    };
    crate::runtime_tools::Helper::Spout
        .path()
        .map_err(|err| io::Error::new(err.kind(), format!("{err} · {hint}")))
}

enum Request {
    Program(Arc<RenderImage>),
    Poll,
}

fn program_dimensions(image: &RenderImage) -> Option<[u32; 2]> {
    // size(0) indexes directly, unlike as_bytes(0). Never index an empty image.
    (image.frame_count() > 0).then(|| {
        let size = image.size(0);
        [size.width.into(), size.height.into()]
    })
}

fn publication(image: &RenderImage) -> io::Result<([u8; 9], &[u8])> {
    // Check the entire request before writing its first byte: one
    // short or oversized payload would desynchronize the next frame.
    let invalid = || io::Error::other("Unexpected Program image size");
    let [width, height] = program_dimensions(image)
        .filter(|size| crate::workspace::valid_spout_size(*size))
        .ok_or_else(invalid)?;
    let expected = bridge_frame_bytes(width, height).ok_or_else(invalid)?;
    let bytes = image
        .as_bytes(0)
        .filter(|data| data.len() == expected)
        .ok_or_else(invalid)?;
    let mut header = [0; 9];
    header[0] = b'S';
    header[1..5].copy_from_slice(&width.to_le_bytes());
    header[5..9].copy_from_slice(&height.to_le_bytes());
    Ok((header, bytes))
}

fn exchange(r: &mut impl Read, w: &mut impl Write, request: Request) -> io::Result<Reply> {
    match request {
        Request::Program(image) => {
            let (header, bytes) = publication(&image)?;
            w.write_all(&header)?;
            w.write_all(bytes)?;
        }
        Request::Poll => w.write_all(b"P")?,
    }
    w.flush()?;
    read_reply(r)
}

struct Worker {
    session: u64,
    request: SyncSender<Request>,
    response: Receiver<io::Result<Reply>>,
    process: Option<Receiver<Child>>,
    pending: Option<Instant>,
    stopped: Arc<AtomicBool>,
}

impl Worker {
    fn start(mode: &'static str, source: Option<&Source>) -> Result<Self, String> {
        let arg = source.map(Source::argument);
        let (request, inbox) = mpsc::sync_channel(1);
        let (outbox, response) = mpsc::sync_channel(1);
        let (pid, process) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        thread::Builder::new()
            .name(format!("{}{mode}", BRAND.to_ascii_lowercase()))
            .spawn(move || {
                let run = || -> io::Result<()> {
                    let mut cmd = Command::new(bridge_path()?);
                    cmd.env_remove("VOIDCAST_HUB_TOKEN")
                        .arg(mode)
                        .args(arg)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x08000000);
                    }
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    #[cfg(target_os = "macos")]
                    let shared = if matches!(mode, "--send" | "--receive") {
                        shared::Channel::attach(&mut cmd).ok()
                    } else {
                        None
                    };
                    let mut child = cmd.spawn()?;
                    // An inherited socket retained in Command would mask EOF
                    // on a crashed worker. Register the child before any I/O.
                    drop(cmd);
                    let pipes = child.stdin.take().zip(child.stdout.take());
                    if let Err(e) = pid.send(child) {
                        let mut child = e.0;
                        let _ = child.kill();
                        let _ = child.wait();
                        return Ok(());
                    }
                    let serve = |transfer: &mut dyn FnMut(Request) -> io::Result<Reply>| {
                        while let Ok(next) = inbox.recv() {
                            if stop.load(Ordering::Acquire) {
                                break;
                            }
                            let reply = transfer(next)?;
                            if outbox.send(Ok(reply)).is_err() {
                                break;
                            }
                        }
                        Ok(())
                    };
                    #[cfg(target_os = "macos")]
                    if let Some(mut channel) = shared {
                        channel.negotiate()?;
                        return serve(&mut |next| channel.exchange(next));
                    }
                    let (mut stdin, mut stdout) =
                        pipes.ok_or_else(|| io::Error::other("Missing video bridge pipes"))?;
                    if mode == "--list" {
                        let _ = outbox.send(read_list(&mut stdout));
                        return Ok(());
                    }
                    serve(&mut |next| exchange(&mut stdout, &mut stdin, next))
                };
                if let Err(e) = run() {
                    let _ = outbox.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            session: super::on_air::next_output_id(),
            request,
            response,
            process: Some(process),
            pending: (mode == "--list").then(Instant::now),
            stopped,
        })
    }

    fn submit(&mut self, request: Request) -> bool {
        if self.pending.is_some() || self.request.try_send(request).is_err() {
            return false;
        }
        self.pending = Some(Instant::now());
        true
    }

    fn poll(&mut self) -> Result<Option<Reply>, String> {
        match self.response.try_recv() {
            Ok(reply) => {
                self.pending = None;
                reply.map(Some).map_err(|e| e.to_string())
            }
            Err(TryRecvError::Disconnected) => Err(format!("{BRAND} worker stopped")),
            Err(TryRecvError::Empty) if self.pending.is_some_and(|t| t.elapsed() > TIMEOUT) => {
                Err(format!("{BRAND} timed out"))
            }
            Err(TryRecvError::Empty) => Ok(None),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Disconnect alone would still let the worker submit a buffered
        // Program frame after emergency stop.
        self.stopped.store(true, Ordering::Release);
        // Dropping the request channel closes stdin on the worker thread.
        // Give the SDK time to unregister before terminating a stalled helper.
        if let Some(process) = self.process.take() {
            thread::spawn(move || {
                // If spawn itself stalls, release the receiver. A late pid.send
                // then kills and reaps the child on the worker thread.
                let Ok(mut child) = process.recv_timeout(TIMEOUT) else {
                    return;
                };
                for _ in 0..50 {
                    if child.try_wait().ok().flatten().is_some() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Port {
    Input,
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Operation {
    Receive {
        name: Source,
        layer: usize,
        revision: u64,
    },
    Send,
    StopInput(u64),
    StopOutput(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StartRoute {
    sessions: on_air::Sessions,
    size: [u32; 2],
    delay: u16,
    picture: output_settings::Picture,
    live: Option<u16>,
    take_serial: u64,
    taking: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Press {
    project: u64,
    operation: Operation,
    // Stops belong to their own worker even if another output changes.
    start: Option<StartRoute>,
}

impl Press {
    fn accepts(&self, current: Option<&Self>, held: Option<&Self>, mouse: bool) -> bool {
        current == Some(self) && (!mouse || held == Some(self))
    }
}

#[derive(Default)]
pub(super) struct Panel {
    revision: u64,
    held: Option<Press>,
    list: Option<Worker>,
    sources: Vec<Source>,
    selected: Option<Source>,
    layer: usize,
    output: Option<Worker>,
    sender: Option<Source>,
    pending_output_size: Option<[u32; 2]>,
    output_size: Option<[u32; 2]>,
    input: Option<Worker>,
    dimensions: Option<(u32, u32)>,
    next_retry: Option<Instant>,
    error: Option<String>,
    scanned: bool,
    clear_override: bool,
}

fn accepts_video(ws: &StudioWorkspace, layer: usize) -> bool {
    STAGE_LAYERS
        .get(layer)
        .and_then(|&model| ws.track_role(model))
        .is_some_and(|role| crate::smart_assist::AssetKind::Video.fits(role))
}

impl Panel {
    pub(super) fn output_name(&self) -> Option<String> {
        self.sender.as_ref().map(Source::label)
    }

    pub(super) fn error_summary(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn receiving(&self) -> bool {
        self.input.is_some()
    }

    // A receiver can publish its first or next frame on any poll, even
    // while WAIT has temporarily removed its texture from Program.
    pub(super) fn reserved_layer(&self) -> Option<u16> {
        if SUPPORTED && self.input.is_some() {
            STAGE_LAYERS.get(self.layer).copied()
        } else {
            None
        }
    }

    pub(super) fn output_session(&self) -> Option<u64> {
        self.output.as_ref().map(|worker| worker.session)
    }

    pub(super) fn output_live(&self) -> bool {
        // A pending worker has not published a shared texture yet.
        self.output.is_some() && self.sender.is_some()
    }

    // Age only an outstanding Program submission. A held image, an empty
    // delay queue and an idle input worker do not indicate backpressure.
    pub(super) fn output_waiting(&self, now: Instant) -> bool {
        self.output
            .as_ref()
            .and_then(|worker| worker.pending)
            .is_some_and(|sent| now.saturating_duration_since(sent) >= Duration::from_millis(250))
    }

    pub(super) fn emergency_stop(&mut self) {
        self.stop_output();
        self.retire_input();
        self.held = None;
        // The emergency output path has no reference to the renderer. Retire
        // the stale input texture on the next poll, before render_tick.
        self.clear_override = true;
        self.error = Some(format!("{BRAND} output emergency cut"));
    }

    pub(super) fn push(&mut self, image: &Arc<RenderImage>) {
        // The previous ACK may arrive during Program composition, after the
        // input poll. Recheck without waiting before refusing this frame.
        self.poll_output_or_stop();
        if self
            .output
            .as_mut()
            .is_some_and(|output| output.submit(Request::Program(image.clone())))
        {
            // Only a submitted frame can become the next acknowledged size.
            // A held frame or a dropped resize must not relabel the sender.
            self.pending_output_size = program_dimensions(image);
        }
    }

    fn operation(&self, port: Port) -> Option<Operation> {
        if matches!(port, Port::Output) {
            return Some(
                self.output_session()
                    .map_or(Operation::Send, Operation::StopOutput),
            );
        }
        if let Some(input) = &self.input {
            return Some(Operation::StopInput(input.session));
        }
        let name = self.selected.as_ref()?;
        if self.clear_override
            || !self.available(name)
            || self.layer >= STAGE_LAYERS.len()
            || (self.output.is_some() && self.sender.is_none())
        {
            return None;
        }
        Some(Operation::Receive {
            name: name.clone(),
            layer: self.layer,
            revision: self.revision,
        })
    }

    fn available(&self, name: &Source) -> bool {
        self.list.is_none()
            && self.scanned
            && !self.sender.as_ref().is_some_and(|s| s.same_sender(name))
            && self.sources.contains(name)
    }

    fn choose_source(&mut self, revision: u64, name: &Source) {
        if self.revision == revision && self.input.is_none() && self.available(name) {
            self.selected = Some(name.clone());
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn clear_missing_selection(&mut self) {
        // The running worker remains bound to its original name while it
        // reconnects. Never swap it, or leave an absent name armed after Stop.
        if self.input.is_none()
            && self
                .selected
                .as_ref()
                .is_some_and(|s| !self.sources.contains(s))
        {
            self.selected = None;
        }
    }

    fn replace_sources(&mut self, sources: Option<Vec<Source>>) {
        self.revision = self.revision.wrapping_add(1);
        self.scanned = sources.is_some();
        self.sources = sources.unwrap_or_default();
        self.sources
            .retain(|s| !self.sender.as_ref().is_some_and(|own| own.same_sender(s)));
        self.clear_missing_selection();
    }

    fn refresh(&mut self) {
        if self.list.is_some() {
            return;
        }
        self.error = None;
        match Worker::start("--list", None) {
            Ok(task) => self.list = Some(task),
            Err(e) => {
                self.replace_sources(None);
                self.error = Some(e);
            }
        }
    }

    fn retire_input(&mut self) {
        self.input = None;
        self.dimensions = None;
        self.next_retry = None;
        self.revision = self.revision.wrapping_add(1);
        self.clear_missing_selection();
    }

    pub(super) fn stop_input(&mut self, gpu: &mut GpuPreviewPipeline) {
        self.retire_input();
        gpu.set_live_input(None);
    }

    fn stop_output(&mut self) {
        self.output = None;
        self.sender = None;
        self.pending_output_size = None;
        self.output_size = None;
    }

    fn poll_list(&mut self) {
        let Some(list) = &mut self.list else {
            return;
        };
        let result = match list.poll() {
            Ok(None) => return,
            Ok(Some(Reply::Sources(sources))) => Some(sources),
            other => {
                self.error = Some(
                    other
                        .err()
                        .unwrap_or_else(|| format!("Unexpected {BRAND} sender list")),
                );
                None
            }
        };
        self.list = None;
        self.replace_sources(result);
    }

    fn poll_output_or_stop(&mut self) {
        if let Err(e) = self.poll_output() {
            self.stop_output();
            self.error = Some(e);
        }
    }

    fn poll_output(&mut self) -> Result<(), String> {
        let Some(out) = &mut self.output else {
            return Ok(());
        };
        match out.poll()? {
            None => return Ok(()),
            Some(Reply::Name(name)) => {
                if self.selected.as_ref().is_some_and(|s| s.same_sender(&name)) {
                    if self.input.is_some() {
                        return Err(format!("{BRAND} feedback prevented"));
                    }
                    self.selected = None;
                }
                self.sources.retain(|s| !s.same_sender(&name));
                self.sender = Some(name);
            }
            Some(Reply::Sent) if self.sender.is_some() => (),
            _ => return Err(format!("Unexpected {BRAND} output reply")),
        }
        self.output_size = self.pending_output_size.take();
        Ok(())
    }

    fn poll_input(&mut self, gpu: &mut GpuPreviewPipeline) -> Result<(), String> {
        let Some(input) = &mut self.input else {
            return Ok(());
        };
        match input.poll()? {
            None | Some(Reply::Unchanged) => (),
            Some(Reply::Waiting) => {
                if self.dimensions.take().is_some() {
                    gpu.set_live_input(None);
                }
                self.next_retry = Some(Instant::now() + Duration::from_millis(400));
            }
            Some(Reply::Frame(w, h, bytes)) => {
                self.dimensions = Some((w, h));
                gpu.set_live_input(Some((STAGE_LAYERS[self.layer], w, h, Arc::new(bytes))));
            }
            _ => return Err(format!("Unexpected {BRAND} input reply")),
        }
        if self.next_retry.is_none_or(|t| t <= Instant::now()) {
            input.submit(Request::Poll);
            self.next_retry = None;
        }
        Ok(())
    }

    // A role change made outside the layer menu can race the first frame or a
    // reconnect. Return true when this invalidates the route; never consume
    // a queued frame for the wrong role.
    fn poll(&mut self, gpu: &mut GpuPreviewPipeline, ws: &StudioWorkspace) -> bool {
        if std::mem::take(&mut self.clear_override) {
            gpu.set_live_input(None);
        }
        self.poll_list();
        self.poll_output_or_stop();
        if self.input.is_some() && !accepts_video(ws, self.layer) {
            if self.dimensions.is_some()
                && gpu.live_input_layer() == STAGE_LAYERS.get(self.layer).copied()
            {
                gpu.set_live_input(None);
            }
            self.retire_input();
            return true;
        }
        if let Err(e) = self.poll_input(gpu) {
            self.stop_input(gpu);
            self.error = Some(e);
        }
        false
    }
}

impl VoidCastStudioView {
    pub(super) fn poll_spout(&mut self) {
        if self.network_panel.spout.poll(&mut self.gpu, &self.workspace) {
            self.preflight = None;
            self.flash(self.tr(crate::msg::mixer::LAYER_CHANGED_SELECT_AGAIN));
        }
    }

    fn spout_editable(&self) -> bool {
        self.drawer == Some(Drawer::Network)
            && self.network_panel.section.video()
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
    }

    fn spout_press(&self, port: Port) -> Option<Press> {
        if !self.spout_editable() {
            return None;
        }
        let operation = self.network_panel.spout.operation(port)?;
        let start =
            matches!(operation, Operation::Send | Operation::Receive { .. }).then(|| StartRoute {
                sessions: self.output_sessions(),
                size: self.workspace.arena.program_size(),
                delay: self.prefs.output_delay_ms,
                picture: self.output_picture(),
                live: self.gpu.live_input_layer(),
                take_serial: self.workspace.take_serial(),
                taking: self.workspace.arena.take_active,
            });
        Some(Press {
            project: self.workspace.arena.project_generation,
            operation,
            start,
        })
    }

    // GPUI can deliver mouse-up to a newer paint. Check the actual down
    // intent too; a dying worker must never turn Stop into a fresh Start.
    pub(super) fn spout_control(
        &self,
        button: gpui::Stateful<Div>,
        port: Port,
        cx: &mut Context<Self>,
        handle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<Div> {
        let painted = self.spout_press(port);
        let down = painted.clone();
        button
            .when(painted.is_none(), |b| b.opacity(0.5).cursor_default())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, _| {
                    let valid = window.is_window_active() && this.spout_press(port) == down;
                    this.network_panel.spout.held = if valid { down.clone() } else { None };
                }),
            )
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let held = this.network_panel.spout.held.take();
                    let Some(painted) = &painted else {
                        return;
                    };
                    if event.click_count() > 1
                        || !window.is_window_active()
                        || !painted.accepts(
                            this.spout_press(port).as_ref(),
                            held.as_ref(),
                            matches!(event, gpui::ClickEvent::Mouse(_)),
                        )
                    {
                        return;
                    }
                    handle(this, cx);
                    cx.notify();
                }),
            )
    }

    fn can_edit_spout(&mut self) -> bool {
        if self.workspace.mode == StudioMode::OnAir {
            self.flash(self.tr(crate::msg::network::UNLOCK_AIR_FIRST));
            false
        } else {
            true
        }
    }

    pub(super) fn toggle_spout_sender(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        if self.wait_for_phones() { return; }
        if !self.can_edit_spout() {
            return;
        }
        let state = &mut self.network_panel.spout;
        state.error = None;
        if state.output.is_some() {
            state.stop_output();
            return;
        }
        if super::beginner_blocks_external_output(self.beginner_practice) {
            self.flash(self.tr(crate::msg::network::SPOUT_OUTPUT_LOCKED_DURING_SAFE_PRACTICE));
            return;
        }
        if self.emergency_cut_latched {
            self.flash(self.tr(crate::msg::network::CANNOT_START_SPOUT_DURING_EMERGENCY_CUT));
            return;
        }
        if !crate::workspace::valid_spout_size(self.workspace.arena.program_size()) {
            self.flash(self.tr(crate::msg::shared::SPOUT_REQUIRES_BOTH_DIMENSIONS_BE_AT));
            return;
        }
        self.network_panel.meter.stop_local_test();
        match Worker::start("--send", Some(&Source(PROGRAM.to_vec()))) {
            Ok(worker) => state.output = Some(worker),
            Err(err) => state.error = Some(err),
        }
    }

    fn toggle_spout_receiver(&mut self) {
        if !self.spout_editable() {
            return;
        }
        let Some(operation) = self.network_panel.spout.operation(Port::Input) else {
            return;
        };
        if let Operation::StopInput(_) = operation {
            self.network_panel.spout.stop_input(&mut self.gpu);
            return;
        }
        let Operation::Receive { name, layer, .. } = operation else {
            return;
        };
        if self.emergency_cut_latched || self.show_guard.reviewing() || self.show_panel.busy() {
            return;
        }
        if self.workspace.arena.take_active
            || self.workspace.arena.freeze_hold
            || self.gpu.waiting_for_scene()
        {
            self.flash(self.tr(crate::msg::network::FINISH_TRANSITION_RELEASE_FREEZE_FIRST));
            return;
        }
        if !accepts_video(&self.workspace, layer) {
            self.flash(self.tr(crate::msg::shared::CHOOSE_MATERIAL_OVERLAY_LAYER));
            return;
        }
        if self.network_panel.ndi_input.receiving() {
            self.flash(self.tr(crate::msg::shared::STOP_NDI_INPUT_FIRST));
            return;
        }
        #[cfg(windows)]
        if self.network_panel.capture.busy() {
            self.flash(self.tr(crate::msg::network::STOP_WINDOW_CAMERA_INPUT_FIRST));
            return;
        }
        if self.gpu.live_input_layer().is_some() {
            self.flash(self.tr(crate::msg::network::STOP_CURRENT_VIDEO_INPUT_FIRST));
            return;
        }
        let state = &mut self.network_panel.spout;
        state.error = None;
        self.network_panel.meter.stop_local_test();
        match Worker::start("--receive", Some(&name)) {
            Ok(worker) => state.input = Some(worker),
            Err(err) => state.error = Some(err),
        }
    }

    pub(super) fn render_spout(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let state = &self.network_panel.spout;
        let mut card = self.network_card();
        if !SUPPORTED {
            return card.child(
                self.body_text(self.tr(crate::msg::network::SPOUT_2_REQUIRES_WINDOWS_DIRECT3D_11)),
            );
        }

        let status = self.local_output_label(super::output_settings::Channel::Spout);
        let format = state
            .output_size
            .filter(|&size| size != self.workspace.arena.program_size())
            .map_or_else(|| self.output_format_label(), |[w, h]| format!("{w}×{h}"));
        let output = format!(
            "{status}  ·  {format}  ·  {}",
            state
                .output_name()
                .unwrap_or_else(|| self.tr(crate::msg::network::LOCAL_SHARING).to_owned())
        );
        let active = state.input.is_some();
        let mut row = routing::network_row()
            .child(self.heading(CARD_TITLE).flex_shrink_0())
            .child(led_dot(
                true,
                if state.output_waiting(Instant::now()) {
                    p.arena_amber()
                } else if state.sender.is_some() {
                    p.arena_teal_bright()
                } else {
                    p.arena_muted()
                },
                p,
            ))
            .child(self.body_text(output).min_w_0().flex_1().truncate())
            .child(self.quick_spout_button(cx));
        card = card.child(row).children(self.quick_spout_feedback(cx));

        let source = state
            .selected
            .as_ref()
            .map(Source::receiver_label)
            .unwrap_or_else(|| {
                if state.list.is_some() {
                    self.tr(crate::msg::network::REFRESHING_SOURCES)
                } else if !state.sources.is_empty() {
                    self.tr(crate::msg::network::SELECT_SENDER)
                } else if state.scanned {
                    self.tr(crate::msg::network::NO_SENDERS_FOUND)
                } else {
                    self.tr(crate::msg::network::REFRESH_SOURCES_FIRST)
                }
                .into()
            });
        let source_width = self.route_picker_width(290.);
        row = routing::network_row().child(
            self.keycap(
                "spout-scan",
                if state.list.is_some() {
                    self.tr(crate::msg::shared::CHECKING)
                } else {
                    self.tr(crate::msg::network::REFRESH)
                },
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.network_panel.spout.refresh();
                cx.notify();
            })),
        );
        if !active && state.list.is_none() && !state.sources.is_empty() {
            let project = self.workspace.arena.project_generation;
            let revision = state.revision;
            let view = cx.weak_entity();
            let choices = state.sources.clone();
            let current = state.selected.clone();
            let menu_return = self.focus_handle.clone();
            row = row.child(
                self.network_picker("spout-source", source, source_width, false, cx)
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = menu.action_context(menu_return.clone());
                        menu = menu.min_w(px(290.)).max_w(px(520.)).scrollable(true);
                        for name in &choices {
                            let view = view.clone();
                            let name = name.clone();
                            menu = menu.item(
                                routing::network_choice(name.receiver_label())
                                    .checked(current.as_ref() == Some(&name))
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            if this.spout_editable()
                                                && window.is_window_active()
                                                && this.workspace.arena.project_generation
                                                    == project
                                            {
                                                this.network_panel
                                                    .spout
                                                    .choose_source(revision, &name);
                                            }
                                            this.focus_handle.focus(window);
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            );
        } else {
            row = row.child(
                self.body_text(source)
                    .min_w_0()
                    .w(px(source_width))
                    .truncate(),
            );
        }
        row = row.child(div().flex_1()).child(
            self.body_text(self.tr(crate::msg::network::LAYER))
                .flex_shrink_0(),
        );
        for i in 0..STAGE_LAYERS.len() {
            row = row.child(
                self.keycap(
                    format!("spout-target-{i}"),
                    format!("L{}", i + 1),
                    state.layer == i,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.network_panel.spout.input.is_some() {
                        this.flash(
                            this.tr(crate::msg::network::STOP_RECEIVING_BEFORE_CHANGING_LAYERS),
                        );
                    } else if this.spout_editable() {
                        let panel = &mut this.network_panel.spout;
                        panel.layer = i;
                        panel.revision = panel.revision.wrapping_add(1);
                    }
                    cx.notify();
                })),
            );
        }
        row = row.child(self.spout_control(
            self.keycap(
                "spout-input",
                if active {
                    self.tr(crate::msg::shared::STOP_INPUT)
                } else {
                    self.tr(crate::msg::network::RECEIVE)
                },
                active,
            ),
            Port::Input,
            cx,
            |this, _| this.toggle_spout_receiver(),
        ));
        let note = match state.dimensions {
            Some((w, h)) => format!(
                "{}  ·  {w}×{h}  →  L{}  ·  {}",
                self.tr(crate::msg::network::RECEIVING),
                state.layer + 1,
                self.tr(crate::msg::network::STOPS_DISCONNECTS_RESTORE_LAYER)
            ),
            None if active => self
                .tr(crate::msg::network::WAITING_SOURCE_ORIGINAL_LAYER_REMAINS_ACTIVE)
                .into(),
            None if state.output.is_some() && state.sender.is_none() => self
                .tr(crate::msg::network::WAITING_LOCAL_SENDER_NAME)
                .into(),
            None => self
                .tr(crate::msg::network::RECEIVING_OVERRIDES_SELECTED_LAYER_STOP_RESTORE)
                .into(),
        };
        card = card.child(row).child(self.body_text(note));
        if let Some(error) = &state.error {
            card = card.child(
                self.body_text(error.clone())
                    .text_color(to_gpui_rgb(p.arena_red())),
            );
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(tag: &[u8; 4], a: u32, b: u32, payload: &[u8]) -> Vec<u8> {
        [tag.as_slice(), &a.to_le_bytes(), &b.to_le_bytes(), payload].concat()
    }
    // No bridge, graphics device or background worker is needed to model
    // a refresh completing, or a transport disappearing during a press.
    fn offline_worker(session: u64, reply: Option<Reply>) -> Worker {
        let (request, _) = mpsc::sync_channel(1);
        let (tx, response) = mpsc::sync_channel(1);
        if let Some(reply) = reply {
            tx.send(Ok(reply)).unwrap();
        }
        Worker {
            session,
            request,
            response,
            process: None,
            pending: None,
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn refresh_never_selects_a_substitute_or_keeps_a_failed_scan_armed() {
        let mut p = Panel::default();
        let a = Source(b"A".to_vec());
        let b = Source(b"B".to_vec());
        p.replace_sources(Some(vec![a.clone()]));
        assert!(p.selected.is_none());
        p.choose_source(p.revision, &a);
        let stale = p.revision;
        let before = p.operation(Port::Input).unwrap();
        p.list = Some(offline_worker(
            11,
            Some(Reply::Sources(vec![a.clone(), b.clone()])),
        ));
        assert_eq!(p.operation(Port::Input), None);
        p.choose_source(stale, &b);
        p.poll_list();
        assert_eq!(p.selected.as_ref(), Some(&a));
        assert_ne!(p.operation(Port::Input), Some(before));
        p.choose_source(stale, &b);
        assert_eq!(p.selected.as_ref(), Some(&a));
        p.list = Some(offline_worker(12, Some(Reply::Sources(vec![b.clone()]))));
        p.poll_list();
        assert!(p.selected.is_none() && p.operation(Port::Input).is_none());
        p.choose_source(p.revision, &b);
        p.list = Some(offline_worker(13, None));
        p.poll_list();
        assert!(!p.scanned && p.selected.is_none() && p.sources.is_empty());
        assert!(p.error.is_some() && p.operation(Port::Input).is_none());
    }

    #[test]
    fn input_reservation_tracks_the_worker_not_the_last_frame() {
        let mut panel = Panel {
            layer: 2, // L3 is model layer 3, not scratch layer 2.
            ..Panel::default()
        };
        let reserved = SUPPORTED.then_some(3);
        assert_eq!(panel.reserved_layer(), None);
        panel.input = Some(offline_worker(31, Some(Reply::Waiting)));
        assert_eq!(panel.reserved_layer(), reserved); // Before first frame.
        panel.dimensions = Some((1920, 1080));
        assert_eq!(panel.reserved_layer(), reserved);
        let reply = panel.input.as_mut().unwrap().poll().unwrap();
        assert_eq!(reply, Some(Reply::Waiting));
        panel.dimensions = None;
        panel.next_retry = Some(Instant::now() + Duration::from_millis(400));
        assert_eq!(panel.reserved_layer(), reserved);
        panel.retire_input(); // Both user Stop and a worker error retire it.
        assert_eq!(panel.reserved_layer(), None);
        panel.layer = 3;
        panel.input = Some(offline_worker(32, None));
        assert_eq!(panel.reserved_layer(), SUPPORTED.then_some(4));
        panel.emergency_stop();
        assert_eq!(panel.reserved_layer(), None);
    }

    #[test]
    fn role_change_retires_pending_and_reconnecting_inputs_before_a_queued_frame() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let mut gpu = GpuPreviewPipeline::new();
        let mut panel = Panel {
            layer: 2, // L3 is model 3. Model 2 is not a stage layer.
            ..Panel::default()
        };
        let queued = || offline_worker(11, Some(Reply::Frame(1, 1, vec![42; 4])));
        for role in [TrackRole::Effect, TrackRole::Lyrics, TrackRole::Audio] {
            ws.set_track_role(3, TrackRole::Material).unwrap();
            panel.input = Some(queued());
            let stopped = panel.input.as_ref().unwrap().stopped.clone();
            ws.set_track_role(3, role).unwrap();
            assert!(panel.poll(&mut gpu, &ws));
            assert!(stopped.load(Ordering::Acquire));
            assert!(panel.input.is_none() && gpu.live_input_layer().is_none());

            // A new sender may immediately take the same row. Switching
            // between the two picture roles does not disturb it.
            ws.set_track_role(3, TrackRole::Material).unwrap();
            let (bridge, _requests, replies) = sender_fixture();
            panel.input = bridge.output;
            replies.send(Ok(Reply::Frame(1, 1, vec![77; 4]))).unwrap();
            ws.set_track_role(3, TrackRole::Overlay).unwrap();
            assert!(!panel.poll(&mut gpu, &ws));
            assert_eq!(gpu.live_input_layer(), Some(3));
            replies.send(Ok(Reply::Waiting)).unwrap();
            assert!(!panel.poll(&mut gpu, &ws));
            assert!(panel.next_retry.is_some() && gpu.live_input_layer().is_none());

            replies.send(Ok(Reply::Frame(1, 1, vec![88; 4]))).unwrap();
            ws.set_track_role(3, role).unwrap();
            assert!(panel.poll(&mut gpu, &ws));
            assert!(panel.input.is_none() && panel.next_retry.is_none());
            assert!(gpu.live_input_layer().is_none());
        }

        // A routed texture belongs to our old layer, not a different producer.
        for (model, expected) in [(3, None), (0, Some(0))] {
            gpu.set_live_input(Some((model, 1, 1, Arc::new(vec![42; 4]))));
            panel.dimensions = Some((1, 1));
            panel.input = Some(queued());
            assert!(panel.poll(&mut gpu, &ws));
            assert_eq!(gpu.live_input_layer(), expected);
            assert!(panel.dimensions.is_none());
        }
    }

    #[test]
    fn receiver_press_binds_raw_name_layer_and_session_even_when_labels_match() {
        let a = Source(vec![0xfe]);
        let b = Source(vec![0xff]);
        assert_eq!(a.label(), b.label());
        let mut p = Panel::default();
        p.replace_sources(Some(vec![a.clone(), b.clone()]));
        p.choose_source(p.revision, &a);
        let original = p.operation(Port::Input).unwrap();
        p.selected = Some(b.clone());
        assert_ne!(p.operation(Port::Input), Some(original.clone()));
        p.selected = Some(a.clone());
        p.layer = 1;
        assert_ne!(p.operation(Port::Input), Some(original));
        p.sender = Some(a.clone());
        assert!(p.operation(Port::Input).is_none());
        p.sender = None;
        p.input = Some(offline_worker(14, None));
        p.list = Some(offline_worker(15, Some(Reply::Sources(vec![b]))));
        assert_eq!(p.operation(Port::Input), Some(Operation::StopInput(14)));
        p.poll_list();
        assert_eq!(p.selected.as_ref(), Some(&a));
        p.retire_input();
        assert!(p.selected.is_none());
    }

    #[test]
    fn mouse_up_after_stop_cannot_start_or_stop_a_replacement_worker() {
        let mut p = Panel::default();
        p.replace_sources(Some(vec![Source(b"A".to_vec())]));
        p.choose_source(p.revision, &Source(b"A".to_vec()));
        let ticket = |p: &Panel, port| Press {
            project: 7,
            operation: p.operation(port).unwrap(),
            start: None,
        };
        for port in [Port::Output, Port::Input] {
            let attach = |p: &mut Panel, id| match port {
                Port::Output => p.output = Some(offline_worker(id, None)),
                Port::Input => p.input = Some(offline_worker(id, None)),
            };
            attach(&mut p, 41);
            let held = ticket(&p, port);
            assert!(held.accepts(Some(&held), Some(&held), true));
            assert!(!held.accepts(Some(&held), None, true));
            match port {
                Port::Output => p.stop_output(),
                Port::Input => p.retire_input(),
            }
            let restart = ticket(&p, port);
            assert!(!restart.accepts(Some(&restart), Some(&held), true));
            assert!(!held.accepts(Some(&restart), Some(&held), true));
            attach(&mut p, 42);
            let replacement = ticket(&p, port);
            assert!(!replacement.accepts(Some(&replacement), Some(&held), true));
            p.stop_output();
        }
    }

    #[test]
    fn preflight_requires_confirmed_sender_and_cut_retires_input() {
        let (request, _inbox) = mpsc::sync_channel(1);
        let (outbox, response) = mpsc::sync_channel(1);
        let stopped = Arc::new(AtomicBool::new(false));
        let mut panel = Panel {
            output: Some(Worker {
                session: 101,
                stopped: stopped.clone(),
                request,
                response,
                process: None,
                pending: Some(Instant::now()),
            }),
            dimensions: Some((1920, 1080)),
            ..Panel::default()
        };
        assert_eq!(panel.output_session(), Some(101));
        assert!(!panel.output_live());
        outbox
            .send(Ok(Reply::Name(Source(PROGRAM.to_vec()))))
            .unwrap();
        panel.poll_output().unwrap();
        assert!(panel.output_live());
        panel.emergency_stop();
        assert!(stopped.load(Ordering::Acquire));
        assert!(!panel.output_live());
        assert_eq!(panel.output_session(), None);
        assert!(panel.dimensions.is_none() && panel.clear_override);
    }

    fn sender_fixture() -> (Panel, Receiver<Request>, SyncSender<io::Result<Reply>>) {
        let (request, inbox) = mpsc::sync_channel(1);
        let (tx, response) = mpsc::sync_channel(1);
        let panel = Panel {
            output: Some(Worker {
                request,
                response,
                session: 41,
                process: None,
                pending: None,
                stopped: Arc::new(AtomicBool::new(false)),
            }),
            ..Panel::default()
        };
        (panel, inbox, tx)
    }

    #[test]
    fn sender_reuses_a_slot_acknowledged_during_composition() {
        use crate::gpu_preview::bgra_bytes_to_render_image;
        let (mut panel, inbox, tx) = sender_fixture();
        let a = bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap();
        let b = bgra_bytes_to_render_image(2, 1, vec![0; 8]).unwrap();
        panel.push(&a);
        inbox.try_recv().unwrap();

        // Neither the initial NAME nor subsequent SENT is ready at tick start.
        panel.poll_output_or_stop();
        assert!(!panel.output_live());
        tx.try_send(Ok(Reply::Name(Source(PROGRAM.to_vec()))))
            .unwrap();
        panel.push(&b);
        assert!(matches!(inbox.try_recv(), Ok(Request::Program(frame)) if Arc::ptr_eq(&frame, &b)));
        assert!(panel.output_live());
        assert_eq!(panel.output_size, Some([1, 1]));
        assert_eq!(panel.pending_output_size, Some([2, 1]));

        panel.poll_output_or_stop();
        tx.try_send(Ok(Reply::Sent)).unwrap();
        panel.push(&a);
        assert!(matches!(inbox.try_recv(), Ok(Request::Program(frame)) if Arc::ptr_eq(&frame, &a)));
        assert_eq!(panel.output_size, Some([2, 1]));
        assert_eq!(panel.pending_output_size, Some([1, 1]));
        panel.push(&b); // Still no ACK for a. No second frame may enter the pipe.
        assert!(matches!(inbox.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(panel.pending_output_size, Some([1, 1]));

        // A previously successful send cannot mask a later worker disconnect.
        drop(tx);
        panel.push(&b);
        assert_eq!(
            panel.error_summary(),
            Some(format!("{BRAND} worker stopped").as_str())
        );
        assert!(!panel.output_live());
        assert_eq!(panel.output_size, None);
        assert_eq!(panel.pending_output_size, None);
    }

    #[test]
    fn sender_recheck_reports_failures_instead_of_submitting_again() {
        let image = crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap();
        for (reply, reason) in [
            (
                Err(io::Error::other("bridge failure")),
                "bridge failure".to_owned(),
            ),
            (Ok(Reply::Sent), format!("Unexpected {BRAND} output reply")),
            (
                Ok(Reply::Name(Source(PROGRAM.to_vec()))),
                format!("{BRAND} feedback prevented"),
            ),
        ] {
            let (mut panel, inbox, tx) = sender_fixture();
            panel.selected = Some(Source(PROGRAM.to_vec()));
            panel.input = Some(offline_worker(42, None));
            panel.push(&image);
            inbox.try_recv().unwrap();
            panel.poll_output_or_stop();
            tx.try_send(reply).unwrap();
            panel.push(&image);
            assert_eq!(panel.error_summary(), Some(reason.as_str()));
            assert_eq!(panel.output_session(), None);
            assert_eq!(panel.output_size, None);
            assert_eq!(panel.pending_output_size, None);
            assert!(panel.input.is_some());
            assert!(matches!(inbox.try_recv(), Err(TryRecvError::Disconnected)));
        }
    }

    #[test]
    fn sender_wait_is_per_submission_and_clears_on_reply_or_reopen() {
        let (mut panel, inbox, tx) = sender_fixture();
        panel.sender = Some(Source(PROGRAM.to_vec()));
        let image = crate::gpu_preview::bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap();
        panel.push(&image);
        let sent = panel.output.as_ref().unwrap().pending.unwrap();
        assert!(!panel.output_waiting(sent + Duration::from_millis(249)));
        let late = sent + Duration::from_millis(250);
        assert!(panel.output_waiting(late) && panel.output_live());
        // Refused frames must not reset the pending request's timestamp.
        inbox.try_recv().unwrap();
        panel.push(&image);
        assert!(inbox.try_recv().is_err() && panel.output_waiting(late));
        tx.send(Ok(Reply::Sent)).unwrap();
        panel.poll_output().unwrap();
        assert!(!panel.output_waiting(late + TIMEOUT) && panel.output_live());
        panel.push(&image);
        assert!(panel.output_waiting(panel.output.as_ref().unwrap().pending.unwrap() + TIMEOUT));
        panel.stop_output();
        panel.output = Some(offline_worker(42, None));
        assert!(!panel.output_waiting(late + TIMEOUT) && !panel.output_live());
    }

    #[test]
    fn program_exchange_writes_exact_presets_and_labels_only_confirmed_frames() {
        use crate::gpu_preview::bgra_bytes_to_render_image;
        let (request, inbox) = mpsc::sync_channel(1);
        let (outbox, replies) = mpsc::sync_channel(1);
        let mut panel = Panel {
            output: Some(Worker {
                session: 102,
                stopped: Arc::new(AtomicBool::new(false)),
                request,
                response: replies,
                process: None,
                pending: None,
            }),
            ..Panel::default()
        };
        let dropped = bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap();
        for (i, [w, h]) in PROGRAM_SIZES
            .into_iter()
            .chain([[1080, 1920], [2500, 600], [1365, 767], [432, 768]])
            .enumerate()
        {
            let image =
                bgra_bytes_to_render_image(w, h, [0x13, 0x47, 0xac, 0xf1].repeat((w * h) as usize))
                    .unwrap();
            let previous = panel.output_size;
            panel.push(&image);
            let next = inbox.try_recv().unwrap();
            panel.push(&dropped);
            assert!(inbox.try_recv().is_err());
            let ack = if i == 0 {
                let published: &[u8] = if cfg!(target_os = "macos") {
                    b"563A213F-F786-43D1-9B05-7A3029148133\tVoidCast Program"
                } else {
                    PROGRAM
                };
                response(b"NAME", published.len() as u32, 0, published)
            } else {
                response(b"SENT", 0, 0, &[])
            };
            let mut reader = ack.as_slice();
            let mut wire = Vec::new();
            let reply = exchange(&mut reader, &mut wire, next).unwrap();
            assert!(reader.is_empty());
            assert_eq!(wire[0], b'S');
            assert_eq!(wire[1..5], w.to_le_bytes());
            assert_eq!(wire[5..9], h.to_le_bytes());
            assert_eq!(wire.len(), 9 + (w * h * 4) as usize);
            assert!(&wire[9..] == image.as_bytes(0).unwrap());
            outbox.send(Ok(reply)).unwrap();
            assert_eq!(panel.output_size, previous);
            panel.poll_output().unwrap();
            assert!(panel.output_live());
            assert_eq!(panel.output_size, Some([w, h]));
        }
        panel.stop_output();
        assert_eq!(panel.output_size, None);
        assert_eq!(panel.pending_output_size, None);
    }

    #[test]
    fn invalid_program_frames_leave_the_pipe_untouched() {
        use crate::gpu_preview::bgra_bytes_to_render_image;
        let [w, h] = PROGRAM_SIZES[0];
        let len = (w * h * 4) as usize;
        for image in [
            Arc::new(RenderImage::new(
                smallvec::SmallVec::<[image::Frame; 1]>::new(),
            )),
            bgra_bytes_to_render_image(1, 1, vec![0; 4]).unwrap(),
            // Same byte count, but wider than the Spout bridge allows.
            bgra_bytes_to_render_image(5184, 64, vec![0; len]).unwrap(),
            // ImageBuffer accepts excess backing bytes; the bridge must not.
            bgra_bytes_to_render_image(w, h, vec![0; len + 4]).unwrap(),
        ] {
            let ack = response(b"SENT", 0, 0, &[]);
            let mut reader = ack.as_slice();
            let mut wire = Vec::new();
            assert!(exchange(&mut reader, &mut wire, Request::Program(image)).is_err());
            assert!(wire.is_empty());
            assert_eq!(reader.len(), ack.len());
        }
    }

    #[test]
    fn replies_are_bounded_and_truncation_is_detected() {
        for (w, h) in [
            (0, 1),
            (4097, 2),
            (4096, 2161),
            (u32::MAX, u32::MAX),
            (1, 1),
        ] {
            assert!(read_reply(&mut response(b"BGRA", w, h, &[]).as_slice()).is_err());
        }
        assert!(read_reply(&mut response(b"NAME", 256, 0, &[1; 256]).as_slice()).is_err());
        assert!(read_reply(&mut response(b"NAME", 3, 0, b"a\0b").as_slice()).is_err());
        assert!(read_reply(&mut response(b"BAD!", 0, 0, &[]).as_slice()).is_err());
    }

    #[test]
    fn timeout_retires_worker_and_discards_its_late_ack() {
        let (mut panel, _inbox, tx) = sender_fixture();
        let output = panel.output.as_mut().unwrap();
        let stopped = output.stopped.clone();
        output.pending = Some(Instant::now() - TIMEOUT - Duration::from_millis(10));
        panel.pending_output_size = Some([1280, 720]);
        panel.poll_output_or_stop();
        assert!(stopped.load(Ordering::Acquire));
        assert_eq!(panel.output_session(), None);
        assert_eq!(panel.pending_output_size, None);
        assert!(panel.error_summary().unwrap().contains("timed out"));
        assert!(tx.try_send(Ok(Reply::Sent)).is_err());
    }

    #[test]
    fn syphon_sources_require_uuid_and_display_name() {
        let id = "563a213f-f786-43d1-9b05-7a3029148133";
        let raw = format!("{id}\t舞台 · Program");
        assert_eq!(syphon_fields(raw.as_bytes()), Some((id, "舞台 · Program")));
        for malformed in [
            "app\tProgram".to_owned(),
            format!("{id}\t  "),
            format!("{id}/Program"),
            format!("{}\tProgram", id.replace('-', "0")),
            format!("{}\tProgram", id.replace('a', "x")),
        ] {
            assert!(syphon_fields(malformed.as_bytes()).is_none());
        }
        let mut invalid_utf8 = raw.into_bytes();
        invalid_utf8.push(0xff);
        assert!(syphon_fields(&invalid_utf8).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn syphon_aliases_never_reenter_program_or_replace_another_server() {
        let local = Source(b"563A213F-F786-43D1-9B05-7A3029148133\tProgram".to_vec());
        let alias = Source(b"563a213f-f786-43d1-9b05-7a3029148133\tRenamed".to_vec());
        let other = Source(b"D3E9B438-E103-49EB-9B53-4CE228858128\tProgram".to_vec());
        assert_eq!(local.label(), other.label());
        assert_ne!(local.receiver_label(), other.receiver_label());
        let mut wire = Vec::new();
        for source in [&alias, &local, &other] {
            wire.extend(response(b"NAME", source.0.len() as u32, 0, &source.0));
        }
        wire.extend(response(b"DONE", 0, 0, &[]));
        let Reply::Sources(list) = read_list(&mut wire.as_slice()).unwrap() else {
            panic!("no sender list");
        };
        assert_eq!(list, vec![alias.clone(), other.clone()]);
        let mut panel = Panel {
            sender: Some(local.clone()),
            ..Panel::default()
        };
        panel.replace_sources(Some(list));
        assert_eq!(panel.sources, vec![other.clone()]);
        assert!(panel.available(&other) && !panel.available(&alias));

        // A receive operation may start before the first Program ACK arrives.
        panel.selected = Some(alias);
        panel.input = Some(offline_worker(1, None));
        panel.output = Some(offline_worker(2, Some(Reply::Name(local))));
        panel.poll_output_or_stop();
        assert!(panel.input.is_some() && panel.output.is_none());
        assert_eq!(panel.error_summary(), Some("Syphon feedback prevented"));
    }

    #[test]
    fn raw_names_roundtrip_without_codepage_loss() {
        let source = Source(vec![0x30, 0xfe, 0x0a, 0x2a]);
        let mut list = response(b"NAME", 4, 0, &source.0);
        list.extend(response(b"DONE", 0, 0, &[]));
        assert_eq!(source.argument(), "30fe0a2a");
        if cfg!(target_os = "macos") {
            assert!(read_list(&mut list.as_slice()).is_err());
            return;
        }
        assert_eq!(
            read_list(&mut list.as_slice()).unwrap(),
            Reply::Sources(vec![source])
        );
    }

    #[test]
    fn polling_reads_exact_bgra_and_no_frame_events() {
        let mut request = Vec::new();
        let mut replies = response(b"BGRA", 1, 1, &[11, 22, 33, 44]);
        replies.extend(response(b"IDLE", 0, 0, &[]));
        replies.extend(response(b"WAIT", 0, 0, &[]));
        let mut reader = replies.as_slice();
        for expected in [
            Reply::Frame(1, 1, vec![11, 22, 33, 44]),
            Reply::Unchanged,
            Reply::Waiting,
        ] {
            assert_eq!(
                exchange(&mut reader, &mut request, Request::Poll).unwrap(),
                expected
            );
        }
        assert_eq!(request, b"PPP");
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod integration {
    use super::*;
    use crate::gpu_preview::bgra_bytes_to_render_image;

    fn wait(worker: &mut Worker) -> Reply {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < until, "{BRAND} bridge reply timed out");
            if let Some(reply) = worker.poll().expect("local GPU bridge worker") {
                return reply;
            }
            thread::sleep(Duration::from_millis(4));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Requires voidcast-syphon, Syphon.framework and a Metal desktop"]
    fn studio_syphon_roundtrip() {
        let label = format!("VoidCast Studio test {}", std::process::id());
        let mut tx = Worker::start("--send", Some(&Source(label.clone().into_bytes()))).unwrap();
        let pattern = |w: u32, h: u32| {
            // Distinct top and bottom rows detect vertical flips as well as BGRA swaps.
            let mut data = [11, 33, 101, 157].repeat((w * h) as usize);
            data[..w as usize * 4].copy_from_slice(&[191, 17, 24, 255].repeat(w as usize));
            bgra_bytes_to_render_image(w, h, data).unwrap()
        };
        assert!(tx.submit(Request::Program(pattern(320, 180))));
        let Reply::Name(address) = wait(&mut tx) else {
            panic!("missing Syphon address");
        };
        assert!(syphon_fields(&address.0).unwrap().1.contains(&label));
        let until = Instant::now() + TIMEOUT;
        let discovered = loop {
            let mut list = Worker::start("--list", None).unwrap();
            let Reply::Sources(sources) = wait(&mut list) else {
                panic!("missing Syphon directory");
            };
            if let Some(found) = sources.into_iter().find(|s| s.same_sender(&address)) {
                break found;
            }
            assert!(Instant::now() < until, "Syphon publisher not discovered");
            thread::sleep(Duration::from_millis(80));
        };
        let mut rx = Worker::start("--receive", Some(&discovered)).unwrap();
        // Odd pitches, UHD and a downsize exercise both Metal upload paths.
        for [width, height] in [[320, 180], [833, 467], [3840, 2160], [640, 360]] {
            let image = pattern(width, height);
            let until = Instant::now() + TIMEOUT;
            loop {
                assert!(Instant::now() < until, "no matching Syphon frame");
                // The client can connect after the initial publication.
                assert!(tx.submit(Request::Program(image.clone())));
                assert_eq!(wait(&mut tx), Reply::Sent);
                assert!(rx.submit(Request::Poll));
                match wait(&mut rx) {
                    Reply::Frame(w, h, bytes) if [w, h] == [width, height] => {
                        assert!(bytes == image.as_bytes(0).unwrap(), "Syphon pixels changed");
                        break;
                    }
                    Reply::Frame(..) | Reply::Unchanged | Reply::Waiting => (),
                    _ => panic!("unexpected Syphon reply"),
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
        drop(tx);
        let until = Instant::now() + TIMEOUT;
        loop {
            assert!(rx.submit(Request::Poll));
            if wait(&mut rx) == Reply::Waiting {
                break;
            }
            assert!(
                Instant::now() < until,
                "retired Syphon server is still visible"
            );
            thread::sleep(Duration::from_millis(40));
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires voidcast-spout.exe and a Direct3D 11 desktop"]
    fn studio_spout_roundtrip() {
        let source = Source(format!("VoidCast Studio test {}", std::process::id()).into_bytes());
        let mut tx = Worker::start("--send", Some(&source)).unwrap();
        let mut rx = Worker::start("--receive", Some(&source)).unwrap();
        let mut ws = StudioWorkspace::new();
        let mut gpu = GpuPreviewPipeline::new();
        let bank = TelemetryBank::new();
        let render = |gpu: &mut GpuPreviewPipeline, ws: &StudioWorkspace| {
            gpu.render_tick(ws, &bank, 0.5, false);
            gpu.program_image
                .as_ref()
                .unwrap()
                .as_bytes(0)
                .unwrap()
                .to_vec()
        };
        let baseline = render(&mut gpu, &ws);
        rx.submit(Request::Poll);
        assert_eq!(wait(&mut rx), Reply::Waiting);
        let [width, height] = ws.arena.program_size();
        let image = bgra_bytes_to_render_image(
            width,
            height,
            [4, 0, 255, 255].repeat((width * height) as usize),
        )
        .unwrap();
        tx.submit(Request::Program(image.clone()));
        assert_eq!(wait(&mut tx), Reply::Name(source.clone()));
        let mut list = Worker::start("--list", None).unwrap();
        assert!(matches!(wait(&mut list),Reply::Sources(sources) if sources.contains(&source)));
        rx.submit(Request::Poll);
        let Reply::Frame(w, h, data) = wait(&mut rx) else {
            panic!("missing Spout frame")
        };
        assert_eq!((w, h), (width, height));
        assert!(data == image.as_bytes(0).unwrap());
        gpu.set_live_input(Some((STAGE_LAYERS[0], w, h, Arc::new(data))));
        let live = render(&mut gpu, &ws);
        assert!(live != baseline);
        ws.arena.layer_strips[0].bypassed = true;
        assert!(render(&mut gpu, &ws) == baseline);
        ws.arena.layer_strips[0].bypassed = false;
        ws.arena.layer_strips[1].solo = true;
        assert!(render(&mut gpu, &ws) == baseline);
        ws.arena.layer_strips[1].solo = false;
        ws.arena.show_test_card = true;
        assert!(render(&mut gpu, &ws) != live);
        ws.arena.show_test_card = false;
        assert!(render(&mut gpu, &ws) == live);
        gpu.set_live_input(None);
        assert!(render(&mut gpu, &ws) == baseline);
        drop(tx);
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            rx.submit(Request::Poll);
            if wait(&mut rx) == Reply::Waiting {
                break;
            }
            assert!(Instant::now() < until);
        }
    }
}
