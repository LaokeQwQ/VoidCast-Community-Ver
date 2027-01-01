//! An NDI subscription is never part of a show. It is either being reviewed
//! in F8, or owns the same single transient layer override as camera / Spout.
//! No subscription, discovery or promotion is implicit on startup.
use super::*;
use bridge::{Mailbox, Worker};
use std::net::Ipv4Addr;
use std::sync::Weak;
use wire::{Directory, Frame, Issue};

#[cfg(target_os = "macos")]
mod access_mac;
mod bridge;
#[cfg(target_os = "macos")]
pub(crate) use bridge::check_discovery;
#[cfg(windows)]
mod runtime;
#[cfg(target_os = "macos")]
#[path = "ndi_input/runtime_mac.rs"]
mod runtime;
#[cfg(test)]
mod tests;
mod ui;
mod wire;

const START_TIMEOUT: Duration = Duration::from_secs(15);
const STALE: Duration = Duration::from_millis(1500);
const FRESH: Duration = Duration::from_millis(500);
const MIN_PREVIEW: Duration = Duration::from_millis(150);
const CONFIRM_WINDOW: Duration = Duration::from_secs(5);

// Session-only grace period, measured from receipt of the last valid
// picture. Never affects preview health or a stop / emergency action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LossHold {
    Brief,
    #[default]
    Normal,
    Three,
    Five,
}

impl LossHold {
    fn duration(self) -> Duration {
        match self {
            Self::Brief => FRESH,
            Self::Normal => STALE,
            Self::Three => Duration::from_secs(3),
            Self::Five => Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TakeIntent {
    revision: u64,
    hold: LossHold,
    layer: usize,
    attached: bool,
    sessions: on_air::Sessions,
    confirmation: Option<Instant>,
}

struct SourceFilter {
    field: Entity<InputState>,
    matches: Vec<usize>,
}

// Run only on edits. Discovery limits the list to 128 names, the field to
// 128 bytes. Never search or display opaque IDs.
fn filter_sources(directory: &Directory, query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    directory
        .sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let name = source.name.to_lowercase();
            terms
                .iter()
                .all(|word| name.contains(*word))
                .then_some(index)
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Panel {
    directory: Option<Arc<Directory>>,
    selected: Option<usize>,
    // During a scan the old list is not selectable. Never use its index
    // or its display name alone to restore a selection.
    previous: Option<wire::Source>,
    missing: bool,
    filter: Option<SourceFilter>,
    revision: u64,
    hold: LossHold,
    terminal_loss: bool,
    active: Option<Worker>,
    retiring: Weak<Mailbox>,
    last: Option<Frame>,
    stable_since: Option<Instant>,
    last_thumb: Option<Instant>,
    layer: usize,
    attached: bool,
    confirm: Option<(Instant, on_air::Sessions)>,
    // Program can change via MIDI between two real F8 clicks.
    reviewed: Option<(u64, super::output_settings::OutputLayers)>,
    issue: Option<Issue>,
    #[cfg(any(windows, target_os = "macos"))]
    opening_runtime: bool,
}

impl Panel {
    pub(super) fn cancel_take(&mut self) {
        self.confirm = None;
        self.reviewed = None;
    }

    fn check_review(&mut self, ws: &StudioWorkspace, sessions: on_air::Sessions) {
        if self.confirm.is_some()
            && (!self.confirming(sessions)
                || self.reviewed != Some((ws.arena.project_generation,
                    super::output_settings::OutputLayers::capture(ws))))
        {
            self.cancel_take();
        }
    }
    pub(super) fn receiving(&self) -> bool {
        self.active.as_ref().is_some_and(|w| w.receive)
    }
    fn active_receiver(&self) -> Option<&Worker> {
        self.active
            .as_ref()
            .filter(|w| w.receive && !self.terminal_loss)
    }

    pub(in crate::gpui_app) fn input_epoch(&self) -> Option<u64> {
        self.active_receiver().map(|w| w.epoch)
    }

    pub(in crate::gpui_app) fn measured_input(&self) -> Option<([u32; 2], f64)> {
        self.active_receiver()?.measured_input()
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some() || self.retiring.strong_count() > 0
    }
    pub(super) fn routed_layer(&self) -> Option<u16> {
        self.attached.then(|| STAGE_LAYERS[self.layer])
    }
    pub(super) fn forget_sources(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.directory = None;
        self.selected = None;
        self.previous = None;
        self.missing = false;
        self.filter = None;
        self.issue = None;
    }
    fn begin_refresh(&mut self) {
        let previous = self.source().cloned();
        self.forget_sources();
        self.previous = previous;
    }
    fn apply_directory(&mut self, directory: Directory, previous: Option<wire::Source>) {
        self.selected = previous.as_ref().and_then(|old| {
            directory
                .sources
                .iter()
                .position(|s| s.id == old.id && s.name == old.name)
        });
        self.missing = previous.is_some() && self.selected.is_none();
        self.directory = Some(Arc::new(directory));
        self.revision = self.revision.wrapping_add(1);
    }
    fn source(&self) -> Option<&wire::Source> {
        self.directory.as_ref()?.sources.get(self.selected?)
    }
    fn select(&mut self, id: &str) {
        if self.busy() {
            return;
        }
        let Some(index) = self
            .directory
            .as_ref()
            .and_then(|d| d.sources.iter().position(|s| s.id == id))
        else {
            return;
        };
        self.selected = Some(index);
        self.missing = false;
        self.filter = None;
        self.revision = self.revision.wrapping_add(1);
        self.issue = None;
    }
    fn start(&mut self, ip: Ipv4Addr, receive: bool) {
        if self.busy() {
            return;
        }
        if !receive {
            self.begin_refresh();
        }
        let source = if receive {
            let Some(source) = self.source() else {
                return;
            };
            Some(source)
        } else {
            None
        };
        match Worker::start(ip, source) {
            Ok(w) => {
                self.filter = None;
                self.revision = self.revision.wrapping_add(1);
                self.issue = None;
                self.active = Some(w);
            }
            Err(issue) => {
                self.previous = None;
                self.issue = Some(issue);
            }
        }
    }

    fn clear_thumb(&mut self, gpu: &mut GpuPreviewPipeline) {
        if self.last_thumb.take().is_some() {
            gpu.set_input_monitor(None);
        }
    }

    fn detach(&mut self, gpu: &mut GpuPreviewPipeline) {
        if self.attached && gpu.live_input_layer() == self.routed_layer() {
            gpu.set_live_input(None);
        }
        self.attached = false;
        self.confirm = None;
    }

    /// Never release an override or monitor that belongs to another producer.
    pub(super) fn stop(&mut self, gpu: &mut GpuPreviewPipeline) {
        if let Some(active) = self.active.take() {
            self.retiring = active.retire();
        }
        self.revision = self.revision.wrapping_add(1);
        self.previous = None;
        self.filter = None;
        self.terminal_loss = false;
        self.detach(gpu);
        self.clear_thumb(gpu);
        self.stable_since = None;
        self.last = None;
        self.issue = None;
    }

    fn hold_left(&self) -> Option<Duration> {
        let elapsed = self.last.as_ref()?.arrived.elapsed();
        (self.attached && (self.terminal_loss || elapsed >= FRESH))
            .then(|| self.hold.duration().saturating_sub(elapsed))
    }

    fn intent(&self, sessions: on_air::Sessions) -> TakeIntent {
        TakeIntent {
            revision: self.revision,
            hold: self.hold,
            layer: self.layer,
            attached: self.attached,
            sessions,
            confirmation: self
                .confirm
                .filter(|_| self.confirming(sessions))
                .map(|c| c.0),
        }
    }

    // The Output settings page deliberately drops thumbnails. Signal health
    // must follow arriving frames, not the lifetime of the preview widget.
    pub(super) fn signal_since(&self) -> Option<Instant> {
        self.active_receiver()?;
        let frame = self.last.as_ref()?;
        let start = self.stable_since?;
        // One fresh but frozen picture does not establish a moving stream.
        (frame.arrived.elapsed() < FRESH
            && frame.arrived.saturating_duration_since(start) >= MIN_PREVIEW)
            .then_some(start)
    }

    fn ready(&self) -> bool {
        self.signal_since().is_some() && self.last_thumb.is_some_and(|t| t.elapsed() < FRESH)
    }

    fn confirming(&self, sessions: on_air::Sessions) -> bool {
        self.confirm
            .is_some_and(|(time, expected)| expected == sessions && time.elapsed() < CONFIRM_WINDOW)
    }

    fn route(&mut self, gpu: &mut GpuPreviewPipeline, sessions: on_air::Sessions) -> bool {
        if self.attached {
            if self.hold_left().is_some() {
                // Explicit fallback ends the subscription, never revives it.
                self.stop(gpu);
            } else {
                self.detach(gpu);
            }
            return true;
        }
        if !self.ready() || gpu.live_input_layer().is_some() {
            self.confirm = None;
            return false;
        }
        if sessions != on_air::Sessions::default() {
            if !self.confirming(sessions) {
                self.confirm = Some((Instant::now(), sessions));
                return true;
            }
            // A double click is not a second intentional take.
            if self
                .confirm
                .is_some_and(|(t, _)| t.elapsed() < Duration::from_millis(350))
            {
                return true;
            }
        }
        self.confirm = None;
        let Some(frame) = &self.last else {
            return false;
        };
        send(frame, self.layer, gpu);
        self.attached = true;
        true
    }

    fn poll(&mut self, gpu: &mut GpuPreviewPipeline, visible: bool) -> Option<Issue> {
        let run = self.active.as_ref()?;
        if !visible && !self.attached {
            self.stop(gpu);
            return None;
        }
        if !self.terminal_loss {
            match run.done() {
                Some(Ok(list)) if !run.receive => {
                    let previous = self.previous.take();
                    self.stop(gpu);
                    self.apply_directory(list, previous);
                    return None;
                }
                Some(Err(Issue::Lost)) if self.last.is_none() => return Some(Issue::NoFrames),
                Some(Err(Issue::Lost)) if self.attached => {
                    // A terminated producer cannot recover. Ignore any queued
                    // picture and only keep the one already on the layer.
                    self.terminal_loss = true;
                    self.confirm = None;
                    drop(run.take());
                }
                Some(Err(issue)) => return Some(issue),
                Some(Ok(_)) => return Some(Issue::Invalid),
                None => {}
            }
        }
        let timeout = if self.attached {
            self.hold.duration()
        } else {
            STALE
        };
        let mut refresh_monitor = false;
        let incoming = if self.terminal_loss {
            None
        } else {
            run.take_with_gap()
        };
        if let Some((frame, gap)) = incoming {
            // A new picture does not authorize a late return to air. The
            // maximum is recorded even when the mailbox skips many frames.
            if frame.arrived.elapsed() >= timeout || (self.attached && gap >= timeout) {
                return Some(Issue::Lost);
            }
            let resized = self.last.as_ref().is_none_or(|old| old.size != frame.size);
            if resized && gpu.is_gpu_accelerated() && !gpu.supports_program_size(frame.size) {
                return Some(Issue::Size);
            }
            // If GPUI missed the whole gap, a fresh same-size frame must
            // still invalidate the previous take confirmation. Do not
            // disturb an already routed source during a brief interruption.
            let recovered = !self.attached
                && (self.stable_since.is_none()
                    || self.last.as_ref().is_some_and(|old| {
                        frame.arrived.saturating_duration_since(old.arrived) >= FRESH
                    }));
            if resized || recovered {
                self.revision = self.revision.wrapping_add(1);
                self.stable_since = Some(frame.arrived);
                self.confirm = None;
                refresh_monitor = true;
            }
            if self.attached {
                send(&frame, self.layer, gpu);
            }
            if let Some(old) = self.last.replace(frame) {
                run.recycle(old);
            }
        }
        let Some(frame) = &self.last else {
            return (run.started.elapsed() >= START_TIMEOUT).then_some(Issue::Timeout);
        };
        if frame.arrived.elapsed() >= timeout {
            return Some(Issue::Lost);
        }
        if !self.attached && frame.arrived.elapsed() >= FRESH {
            self.stable_since = None;
            self.confirm = None;
        }
        if !visible {
            self.clear_thumb(gpu);
        } else if refresh_monitor
            || self
                .last_thumb
                .is_none_or(|t| frame.arrived > t && t.elapsed() >= Duration::from_millis(100))
        {
            let ([w, h], bytes) = frame.thumbnail();
            let Some(image) = crate::gpu_preview::bgra_bytes_to_render_image(w, h, bytes) else {
                return Some(Issue::Invalid);
            };
            gpu.set_input_monitor(Some(image));
            self.last_thumb = Some(Instant::now());
        }
        None
    }
}

fn send(frame: &Frame, layer: usize, gpu: &mut GpuPreviewPipeline) {
    let [w, h] = frame.size;
    gpu.set_live_input(Some((STAGE_LAYERS[layer], w, h, frame.pixels.clone())));
}

fn accepts_video(workspace: &StudioWorkspace, index: usize) -> bool {
    STAGE_LAYERS
        .get(index)
        .and_then(|&layer| workspace.track_role(layer))
        .is_some_and(|role| crate::smart_assist::AssetKind::Video.fits(role))
}

impl VoidCastStudioView {
    pub(super) fn poll_ndi_input(&mut self) {
        let visible = self.drawer == Some(Drawer::Network)
            && self.network_panel.section.video()
            && self.preflight.is_none()
            && self.workspace.mode == StudioMode::Authoring;
        let can_search = visible
            && self
                .network_panel
                .ndi_inventory()
                .is_ok_and(|i| i.ndi_available);
        let sessions = self.output_sessions();
        let panel = &mut self.network_panel.ndi_input;
        if !visible || !self.desk_active {
            panel.cancel_take();
        } else {
            panel.check_review(&self.workspace, sessions);
        }
        if !can_search || self.emergency_cut_latched || self.beginner_practice {
            panel.filter = None;
        }
        if panel.active.is_none() {
            return;
        }
        if self.emergency_cut_latched || self.beginner_practice {
            panel.stop(&mut self.gpu);
            return;
        }
        let attached = panel.attached;
        let issue = if attached
            && (!accepts_video(&self.workspace, panel.layer)
                || self.gpu.live_input_layer() != panel.routed_layer())
        {
            Some(Issue::Route)
        } else {
            panel.poll(&mut self.gpu, visible)
        };
        if let Some(issue) = issue {
            panel.stop(&mut self.gpu);
            panel.issue = Some(issue);
            if attached {
                self.preflight = None;
                self.flash(self.tr(crate::msg::inputs::NDI_INPUT_STOPPED_ORIGINAL_LAYER_RESTORED));
            }
        }
    }
}
