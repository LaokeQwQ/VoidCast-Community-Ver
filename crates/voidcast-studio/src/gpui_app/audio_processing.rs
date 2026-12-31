//! Offline audio copies. A job only owns a file path and a frozen plan; no
//! successful or failed job ever edits a pad, changes Program or opens a device.
use super::*;
mod files;
#[cfg(test)]
mod tests;
mod ui;
mod work;

use work::{Kind, Operation, Outcome, Stop, Worker};

const LIMIT: usize = 12;
const TARGETS: [i16; 4] = [-14, -16, -18, -23];

#[derive(Clone)]
struct Plan {
    target: Option<i16>,
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Ready,
    Running,
    Complete { output: PathBuf, meter: String },
    Failed(String),
    Cancelled,
}

struct Entry {
    source: PathBuf,
    status: Status,
}

struct Batch {
    plan: Plan,
    done: usize,
    total: usize,
}

pub(super) struct AudioProcessing {
    expanded: bool,
    epoch: u64,
    picking: Option<u64>,
    items: Vec<Entry>,
    gain: bool,
    target: i16,
    worker: Option<Worker>,
    batch: Option<Batch>,
    note: Option<(String, bool)>,
}

impl Default for AudioProcessing {
    fn default() -> Self {
        Self {
            expanded: false,
            epoch: 0,
            picking: None,
            items: Vec::new(),
            gain: true,
            target: -18,
            worker: None,
            batch: None,
            note: None,
        }
    }
}

fn localized(en: bool, zh: &str, english: &str) -> String {
    if en { english } else { zh }.to_owned()
}

fn basename(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['\n', '\r', '\t'], " ")
}

fn valid_source(path: &Path) -> bool {
    // Extension and syntax checks only, including when painting the selected pad.
    files::supported(path) && !path.as_os_str().to_string_lossy().contains("://")
}

fn same_source(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    if let (Some(a), Some(b)) = (a.to_str(), b.to_str()) {
        return a.eq_ignore_ascii_case(b);
    }
    a == b
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    pad: (u16, u16),
    project: u64,
    epoch: u64,
    source: PathBuf,
}

impl Selection {
    fn capture(ws: &StudioWorkspace) -> Option<Self> {
        let pad = ws.arena.selected_clip?;
        let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
        if !slot.has_media
            || slot.offline_path.is_some()
            || slot.manual_only()
            || slot.effect_clip.is_some()
            || slot.shader_kind.is_some()
            || !ws.column_picture(pad.0, pad.1)
        {
            return None;
        }
        let source = PathBuf::from(slot.media_path.as_deref()?);
        valid_source(&source).then_some(Self {
            pad,
            project: ws.arena.project_generation,
            epoch: slot.transport.media_epoch,
            source,
        })
    }
}

impl AudioProcessing {
    fn changed(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn busy(&self) -> bool {
        self.worker.is_some() || self.picking.is_some() || self.batch.is_some()
    }

    fn add(&mut self, paths: Vec<PathBuf>, en: bool) {
        if self.busy() {
            return;
        }
        let total = paths.len();
        let start = self.items.len();
        for path in paths {
            if self.items.len() >= LIMIT {
                break;
            }
            if valid_source(&path)
                && !self
                    .items
                    .iter()
                    .any(|item| same_source(&item.source, &path))
            {
                self.items.push(Entry {
                    source: path,
                    status: Status::Ready,
                });
            }
        }
        let skipped = total - (self.items.len() - start);
        self.note = (skipped != 0).then(|| {
            let text = crate::msg::audio::SKIPPED_DUPLICATES_UNSUPPORTED_FILES_OVER_FILE!(en, LIMIT = LIMIT, skipped = skipped);
            (text, true)
        });
        self.changed();
    }

    fn requirement(&self, en: bool) -> Option<&'static str> {
        (!self.gain).then_some(crate::msg::get(en, crate::msg::audio::TURN_LOUDNESS_TARGET_MAKE_COPY))
    }

    fn plan(&self) -> Option<Plan> {
        let target = self.gain.then_some(self.target);
        let any = self.gain;
        any.then_some(Plan {
            target,
        })
    }

    fn pending(&self) -> usize {
        self.items
            .iter()
            .filter(|item| !matches!(item.status, Status::Complete { .. }))
            .count()
    }

    fn begin(&mut self) -> bool {
        let total = self.pending();
        if self.busy() || total == 0 {
            return false;
        }
        let Some(plan) = self.plan() else {
            return false;
        };
        for row in &mut self.items {
            if !matches!(row.status, Status::Complete { .. }) {
                row.status = Status::Ready
            }
        }
        self.batch = Some(Batch {
            plan,
            done: 0,
            total,
        });
        self.note = None;
        self.changed();
        true
    }

    fn launch(&mut self, op: Operation, en: bool) {
        debug_assert!(self.worker.is_none());
        self.changed();
        self.note = None;
        match Worker::spawn(op, en) {
            Ok(worker) => self.worker = Some(worker),
            Err(_) => self.interrupt(Stop::Disconnected, en),
        }
    }

    fn next(&mut self, en: bool) {
        if self.worker.is_some() {
            return;
        }
        let Some(batch) = &self.batch else { return };
        if let Some((i, item)) = self
            .items
            .iter_mut()
            .enumerate()
            .find(|(_, it)| it.status == Status::Ready)
        {
            item.status = Status::Running;
            let op = Operation::Copy(i, item.source.clone(), batch.plan.clone());
            self.launch(op, en);
        } else {
            self.batch = None;
            self.changed();
        }
    }

    fn interrupt(&mut self, reason: Stop, en: bool) {
        let info = match reason {
            Stop::Protected => localized(
                en,
                crate::msg::audio::STOPPED_RETRY_EDIT_MODE_OUTPUTS_OFF.0, crate::msg::audio::STOPPED_RETRY_EDIT_MODE_OUTPUTS_OFF.1,
            ),
            Stop::User if self.batch.is_none() => localized(en, crate::msg::shared::CANCELLED_FILES.0, crate::msg::shared::CANCELLED_FILES.1),
            Stop::User => localized(
                en,
                crate::msg::audio::CANCELLED_FINISHED_COPIES_WERE_KEPT.0, crate::msg::audio::CANCELLED_FINISHED_COPIES_WERE_KEPT.1,
            ),
            Stop::Timeout => localized(en, crate::msg::audio::TIMED_OUT_QUEUE_STOPPED.0, crate::msg::audio::TIMED_OUT_QUEUE_STOPPED.1),
            Stop::Disconnected => localized(
                en,
                crate::msg::audio::WORKER_UNAVAILABLE_RETRY_JOB.0, crate::msg::audio::WORKER_UNAVAILABLE_RETRY_JOB.1,
            ),
        };
        if self.batch.take().is_some() {
            for item in &mut self.items {
                if matches!(item.status, Status::Ready | Status::Running) {
                    item.status = Status::Cancelled;
                }
            }
        }
        self.note = Some((info, reason != Stop::User));
        self.changed();
    }

    fn settle(
        &mut self,
        kind: Kind,
        result: Result<Outcome, String>,
        step: String,
        stop: Option<Stop>,
        en: bool,
    ) {
        self.changed();
        match kind {
            Kind::Copy(i) => {
                let (Some(item), Some(batch)) = (self.items.get_mut(i), self.batch.as_mut()) else {
                    self.interrupt(Stop::Disconnected, en);
                    return;
                };
                batch.done += 1;
                item.status = match result {
                    // Publication may have won a race with Cancel. Preserve its
                    // actual name and measurements instead of claiming deletion.
                    Ok(Outcome::Copy(output)) => Status::Complete {
                        output,
                        meter: step,
                    },
                    Err(_) if stop.is_some() => Status::Cancelled,
                    Err(issue) => Status::Failed(issue),
                };
                if let Some(reason) = stop {
                    self.interrupt(reason, en)
                }
            }
        }
    }

    fn poll(&mut self, protected: bool, en: bool) -> bool {
        let Some(worker) = &mut self.worker else {
            return false;
        };
        let old = (worker.progress, worker.stop);
        if protected {
            worker.cancel(Stop::Protected)
        }
        let Some(result) = worker.poll(Instant::now()) else {
            return old != (worker.progress, worker.stop);
        };
        let Some(mut worker) = self.worker.take() else {
            return false;
        };
        self.settle(
            worker.kind,
            result,
            std::mem::take(&mut worker.step),
            worker.stop,
            en,
        );
        self.next(en);
        true
    }
}

impl VoidCastStudioView {
    fn audio_copy_safe(&self) -> bool {
        self.audio_copy_lock().is_none()
    }

    fn audio_copy_lock(&self) -> Option<&'static str> {
        if self.workspace.mode != StudioMode::Authoring
            || self.workspace.tally.on_air
            || self.preflight.is_some()
            || self.has_outputs()
        {
            Some(self.tr(crate::msg::audio::RETURN_EDIT_MODE_STOP_ALL_OUTPUTS))
        } else if self.beginner_practice {
            Some(self.tr(crate::msg::audio::FINISH_PRACTICE_BEFORE_PROCESSING))
        } else if self.conversions.running() {
            Some(self.tr(crate::msg::audio::WAIT_CONVERSION_FINISH))
        } else if self.emergency_cut_latched {
            Some(self.tr(crate::msg::audio::PROCESSING_LOCKED_DURING_EMERGENCY_CUT))
        } else if self.workspace.tally.structural_locked
            || self.capture_path.is_some()
            || self.show_guard.reviewing()
            || self.show_panel.busy()
        {
            Some(self.tr(crate::msg::audio::WAIT_SHOW_UNLOCK))
        } else {
            None
        }
    }

    fn audio_copy_page(&self) -> bool {
        self.drawer == Some(Drawer::Network) && self.network_panel.section.audio()
    }

    pub(super) fn poll_audio_processing(&mut self, cx: &mut Context<Self>) {
        if self.audio_processing.worker.is_none() && self.audio_processing.picking.is_none() {
            return;
        }
        let protected = !self.audio_copy_safe();
        if self.audio_processing.picking.is_some() && (protected || !self.audio_copy_page()) {
            self.audio_processing.picking = None;
            self.audio_processing.changed();
            cx.notify();
        }
        if self
            .audio_processing
            .poll(protected, self.locale == Locale::EnUs)
        {
            cx.notify()
        }
    }

    fn pick_audio_copies(&mut self, cx: &mut Context<Self>) {
        if !self.audio_copy_page() || !self.audio_copy_safe() || self.audio_processing.busy() {
            return;
        }
        self.audio_processing.changed();
        let token = self.audio_processing.epoch;
        self.audio_processing.picking = Some(token);
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(self.tr(crate::msg::audio::ADD_AUDIO_VIDEO).into()),
        });
        cx.spawn(async move |view, cx| {
            let paths = selected.await;
            let _ = view.update(cx, |this, cx| {
                if this.audio_processing.picking != Some(token) {
                    return;
                }
                this.audio_processing.picking = None;
                this.audio_processing.changed();
                if this.audio_copy_page() && this.audio_copy_safe() {
                    match paths {
                        Ok(Ok(Some(paths))) => this
                            .audio_processing
                            .add(paths, this.locale == Locale::EnUs),
                        Ok(Ok(None)) => {}
                        _ => {
                            this.audio_processing.note = Some((
                                this.tr(crate::msg::audio::FILE_PICKER_UNAVAILABLE)
                                    .into(),
                                true,
                            ))
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
