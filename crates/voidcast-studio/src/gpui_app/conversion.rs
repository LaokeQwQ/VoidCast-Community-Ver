//! Serial batch queue. The encoder runs outside both the render thread and
//! GPUI's executor. Closing the drawer does not cancel a running export.
use super::*;
use crate::workspace::replacement::BakedTrim;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use voidcast_native::media::MediaMetadata;
use voidcast_native::media::convert::{self, Options, Profile, Progress};

const MAX_ITEMS: usize = 128;

fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(path) = path.to_str() {
        return PathBuf::from(path.to_lowercase());
    }
    path.to_owned()
}

fn stable_path_fingerprint(path: &Path) -> u64 {
    let identity = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    identity
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathChoice {
    Files,
    SourceFolder,
    Destination,
}

fn conversion_sources(paths: Vec<PathBuf>, choice: PathChoice) -> Vec<PathBuf> {
    match choice {
        PathChoice::SourceFolder => paths.first().map_or_else(Vec::new, |folder| {
            crate::file_browser::collect_media_files_recursive(folder)
        }),
        PathChoice::Files => paths
            .into_iter()
            .filter(|path| {
                !crate::file_browser::conversion_artifact(path)
                    && crate::resolume::allowed_file(path)
                    && path
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && !crate::resolume::is_link(&m))
            })
            .collect(),
        PathChoice::Destination => paths,
    }
}

fn media_summary(meta: &MediaMetadata) -> (String, Option<f32>) {
    let duration =
        (meta.duration_sec.is_finite() && meta.duration_sec > 0.0).then_some(meta.duration_sec);
    let mut info = format!("{} · {}×{}", meta.codec, meta.width, meta.height);
    if meta.fps.is_finite() && meta.fps > 0.0 {
        info.push_str(&format!(" · {:.2} fps", meta.fps));
    }
    if let Some(seconds) = duration {
        let ms = (f64::from(seconds) * 1000.0).round() as u64;
        info.push_str(&format!(
            " · {:02}:{:02}.{:03}",
            ms / 60_000,
            ms / 1000 % 60,
            ms % 1000
        ));
    }
    (info, duration)
}

fn progress_percent(fraction: f32) -> u32 {
    // The native worker reserves exactly 1.0 for successful publication.
    if fraction == 1.0 {
        100
    } else {
        ((fraction * 100.0) as u32).min(99)
    }
}

struct Published {
    meta: MediaMetadata,
    backup: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum Trim {
    In(f32),
    Out(f32),
    Reset,
}

/// Snapshot the inspector marks, not the playhead, temporary beat slice or
/// the display clock's placeholder duration. Only the queue probe supplies seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct InspectorTrim {
    start: f32,
    end: f32,
}

impl InspectorTrim {
    fn new(start: f32, end: f32) -> Option<Self> {
        (0. <= start && start < end && end <= 1. && (start > 0. || end < 1.))
            .then_some(Self { start, end })
    }

    fn seconds(self, duration: f32) -> Option<(f32, Option<f32>)> {
        let start = self.start * duration;
        let end = self.end * duration;
        (duration.is_finite() && start < end).then_some((start, (self.end < 1.).then_some(end)))
    }
}

// The edit cursor can point at a newly filed pad while Preview keeps playing
// another clip. Bind the queue button to the visible pad and its own marks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClipSource {
    pad: pad_actions::Origin,
    trim: Option<InspectorTrim>,
}

impl ClipSource {
    fn current(ws: &StudioWorkspace) -> Option<Self> {
        let key @ (layer, column) = ws.pad_address(None).ok()?;
        let slot = ws.clip_matrix.slot(layer, column)?;
        if slot.media_path.is_none() || !ws.column_picture(layer, column) {
            return None;
        }
        let t = ws.clip_transport(key)?;
        Some(Self {
            pad: (layer, column, ws.arena.project_generation, t.media_epoch),
            trim: InspectorTrim::new(t.in_norm, t.out_norm),
        })
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct BatchSummary {
    done: usize,
    failed: usize,
    cancelled: usize,
    queued: usize,
}

// Resolve product copy when the queue is drawn: a running export outlives
// its panel and the operator can switch languages while the worker runs.
#[derive(Debug)]
enum QueueError {
    External(String),
    Message(crate::msg::Text),
    AtPad((u16, u16), crate::msg::Text),
}

impl QueueError {
    fn text(&self, english: bool) -> String {
        match self {
            Self::External(reason) => reason.chars().take(320).collect(),
            Self::Message(label) => crate::msg::get(english, *label).to_owned(),
            Self::AtPad((layer, column), label) => {
                let message = crate::msg::get(english, *label);
                let Some(index) = track_index_for_layer(usize::from(*layer)) else {
                    return message.to_owned();
                };
                // Match the visible pad address, not the sparse engine row
                // or an absolute column number on another Deck.
                format!(
                    "L{} D{}/{:02} · {message}",
                    index + 1,
                    *column / DECK_COLUMNS + 1,
                    *column % DECK_COLUMNS + 1
                )
            }
        }
    }
}

enum State {
    Queued,
    Working,
    Done(Published),
    Failed(QueueError),
    Cancelled,
}
struct Item {
    source: PathBuf,
    planned: PathBuf,
    from_app: bool,
    dest: Option<PathBuf>,
    state: State,
    trim_in_sec: f32,
    trim_out_sec: Option<f32>,
    inspector_trim: Option<InspectorTrim>,
    // Pin a queued inspector cut to its source assignment, not the selection
    // at the time the batch starts (which may be in another project).
    inspector_source: Option<((u16, u16), u64)>,
    source_info: Option<String>,
    source_duration_sec: Option<f32>,
    probe_error: Option<QueueError>,
    probing: bool,
}
impl Item {
    fn cut(&self) -> Option<BakedTrim> {
        BakedTrim::new(
            self.source_duration_sec,
            self.trim_in_sec,
            self.trim_out_sec,
        )
    }
}
struct ProbeWorker {
    result: mpsc::Receiver<ProbeResult>,
    cancel: Arc<AtomicBool>,
}
impl Drop for ProbeWorker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
type ProbeResult = (PathBuf, Result<(String, Option<f32>), String>);
struct Worker {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    result: mpsc::Receiver<Result<Published, QueueError>>,
    targets: Vec<Target>,
    index: usize,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

// Separate from the Start control: a double-click must never approve a
// destructive batch. Queue and encoding edits revoke an outstanding review.
#[derive(Clone, Copy, PartialEq, Eq)]
struct InPlaceReview {
    at: Instant,
    project: u64,
    files: usize,
}

pub(super) struct ConversionQueue {
    options: Options,
    directory: Option<PathBuf>,
    checking: bool,
    profiles: Option<Result<Vec<Profile>, String>>,
    items: Vec<Item>,
    worker: Option<Worker>,
    probe_worker: Option<ProbeWorker>,
    batch: bool,
    batch_indices: Vec<usize>,
    picking: Option<Arc<()>>,
    deferred_reloads: Vec<Reload>,
    trim_report: TrimReport,
    in_place: bool,
    review: Option<InPlaceReview>,
    trim_step_sec: f32,
}
impl Default for ConversionQueue {
    fn default() -> Self {
        Self {
            options: Options {
                profile: Profile::Hap,
                max_height: None,
                fps: None,
                audio: true,
                trim_in_sec: None,
                trim_out_sec: None,
            },
            profiles: None,
            checking: false,
            items: vec![],
            directory: None,
            worker: None,
            probe_worker: None,
            batch: false,
            batch_indices: Vec::new(),
            picking: None,
            deferred_reloads: Vec::new(),
            trim_report: TrimReport::default(),
            in_place: false,
            review: None,
            trim_step_sec: 0.5,
        }
    }
}
impl ConversionQueue {
    pub(super) fn running(&self) -> bool {
        self.batch || self.worker.is_some()
    }
    // Never let save-as or a show switch race publication. A late GO may
    // keep an old decoder live after the last encoder worker has exited.
    pub(super) fn pending_trim_update(&self) -> bool {
        self.deferred_reloads.iter().any(|r| r.trim.is_some())
            || (self.running()
                && self.in_place
                && self.items.iter().any(|item| {
                    matches!(item.state, State::Queued | State::Working) && item.cut().is_some()
                }))
    }
    fn metadata_pending(&self) -> bool {
        // Files added while a previous probe is stopping have not been
        // marked probing yet. They still need metadata before batch start.
        self.items
            .iter()
            .any(|item| item.source_info.is_none() && item.probe_error.is_none())
    }
    // One queue uses one output policy. Samples and practice media can
    // be converted, but only to a destination outside the application.
    fn needs_export_folder(&self) -> bool {
        (self.directory.is_none() || self.in_place)
            && self.items.iter().any(|item| {
                item.from_app && matches!(item.state, State::Queued)
            })
    }
    fn ready(&self) -> bool {
        !self.running()
            && self.picking.is_none()
            && self.allowed()
            && !self.checking
            && !self.metadata_pending()
            && self
                .items
                .iter()
                .any(|item| matches!(item.state, State::Queued))
            && !self.needs_export_folder()
            && self.in_place_compatible()
    }
    pub(super) fn badge(&self) -> String {
        self.worker
            .as_ref()
            .and_then(|w| {
                self.batch_indices
                    .iter()
                    .position(|&index| index == w.index)
            })
            .map(|index| format!("{} / {}", index + 1, self.batch_indices.len()))
            .unwrap_or_else(|| "…".into())
    }

    fn request_batch(&mut self, project: u64) {
        if !self.ready() {
            return;
        }
        if self.in_place {
            self.review = Some(InPlaceReview {
                at: Instant::now(),
                project,
                files: self.items.iter().filter(|i| matches!(i.state, State::Queued)).count(),
            });
        } else {
            self.begin_batch();
        }
    }

    fn pending_review(&self, project: u64) -> Option<InPlaceReview> {
        self.review.filter(|review| {
            self.in_place && review.project == project && review.at.elapsed() < Duration::from_secs(12)
        })
    }

    fn confirm_batch(&mut self, project: u64, expected: InPlaceReview) {
        if self.pending_review(project) == Some(expected) && self.ready() {
            self.begin_batch();
        }
    }

    fn begin_batch(&mut self) {
        if !self.ready() {
            return;
        }
        self.review = None;
        self.batch_indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| matches!(item.state, State::Queued).then_some(i))
            .collect();
        self.trim_report = TrimReport::default();
        self.batch = true;
    }

    fn summary(&self) -> BatchSummary {
        let mut result = BatchSummary::default();
        for &index in &self.batch_indices {
            match self.items[index].state {
                State::Done(_) => result.done += 1,
                State::Failed(_) => result.failed += 1,
                State::Cancelled => result.cancelled += 1,
                State::Queued | State::Working => result.queued += 1,
            }
        }
        result
    }

    fn add(&mut self, files: Vec<PathBuf>) -> usize {
        if self.running() {
            return 0;
        }
        let before = self.items.len();
        let mut seen: HashSet<_> = self
            .items
            .iter()
            .map(|item| path_key(&item.source))
            .collect();
        for source in files {
            if self.items.len() >= MAX_ITEMS {
                break;
            }
            if seen.insert(path_key(&source)) {
                self.items.push(Item {
                    from_app: user_files::in_app(&source),
                    source,
                    planned: PathBuf::new(),
                    dest: None,
                    state: State::Queued,
                    trim_in_sec: 0.0,
                    trim_out_sec: None,
                    inspector_trim: None,
                    inspector_source: None,
                    source_info: None,
                    source_duration_sec: None,
                    probe_error: None,
                    probing: false,
                });
            }
        }
        if self.items.len() != before {
            self.refresh_destinations();
            self.start_metadata_probe();
        }
        self.items.len() - before
    }
    fn add_selected(&mut self, ws: &StudioWorkspace, expected: ClipSource) -> bool {
        if ClipSource::current(ws) != Some(expected) {
            return false;
        }
        let (layer, column, _, epoch) = expected.pad;
        let Some(path) = ws.clip_matrix.slot(layer, column).and_then(|s| s.media_path.as_deref()) else {
            return false;
        };
        let index = self.items.len();
        if self.add(vec![PathBuf::from(path)]) != 1 {
            return false; // Never change another item's pending or manually edited range.
        }
        self.items[index].inspector_trim = expected.trim;
        self.items[index].inspector_source = Some(((layer, column), epoch));
        true
    }

    fn clear(&mut self) {
        if let Some(worker) = &self.probe_worker {
            worker.cancel.store(true, Ordering::Release);
        }
        self.review = None;
        self.items.clear();
        self.batch_indices.clear();
        self.trim_report = TrimReport::default();
        self.picking = None;
        self.in_place = false;
    }
    fn cancel(&mut self) {
        self.batch = false;
        if let Some(w) = &self.worker {
            w.cancel.store(true, Ordering::Release);
        }
    }
    fn allowed(&self) -> bool {
        self.profiles.as_ref().is_some_and(|v| {
            v.as_ref()
                .is_ok_and(|set| set.contains(&self.options.profile))
        })
    }
    fn in_place_compatible(&self) -> bool {
        if !self.in_place {
            return true;
        }
        self.items
            .iter()
            .filter(|item| matches!(item.state, State::Queued))
            .all(|item| {
                item.source
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(self.options.profile.extension()))
            })
    }
    fn start_metadata_probe(&mut self) {
        if self.probe_worker.is_some() {
            return;
        }
        let paths = self
            .items
            .iter_mut()
            .filter(|item| item.source_info.is_none() && item.probe_error.is_none())
            .map(|item| {
                item.probing = true;
                item.source.clone()
            })
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return;
        }
        let (tx, result) = mpsc::sync_channel(MAX_ITEMS);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        match std::thread::Builder::new()
            .name("voidcast-media-probe".into())
            .spawn(move || {
                for path in paths {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let result =
                        voidcast_native::media::probe_media_metadata_with_cancel(&path, &stop);
                    let result = result.map(|meta| media_summary(&meta));
                    if stop.load(Ordering::Acquire) || tx.send((path, result)).is_err() {
                        break;
                    }
                }
            }) {
            Ok(_) => self.probe_worker = Some(ProbeWorker { result, cancel }),
            Err(error) => {
                for item in &mut self.items {
                    if item.probing {
                        item.probing = false;
                        item.probe_error = Some(QueueError::External(error.to_string()));
                    }
                }
            }
        }
    }
    fn poll_metadata(&mut self) {
        let Some(worker) = &self.probe_worker else {
            return;
        };
        loop {
            let (path, result) = match worker.result.try_recv() {
                Ok(message) => message,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => break,
            };
            // A removed path may have been added again while its old probe
            // was in flight. Only the original batch owns probing items.
            let Some(item) = self
                .items
                .iter_mut()
                .find(|i| i.probing && i.source == path)
            else {
                continue;
            };
            item.probing = false;
            match result {
                Ok((info, duration)) => {
                    item.source_info = Some(info);
                    let duration = duration.filter(|d| d.is_finite() && *d > 0.);
                    item.source_duration_sec = duration;
                    if let Some(trim) = item.inspector_trim {
                        // Respect even sub-100ms marks; the 100ms manual edit
                        // minimum must not extend a clip outside its selected range.
                        (item.trim_in_sec, item.trim_out_sec) =
                            duration.and_then(|d| trim.seconds(d)).unwrap_or((0., None));
                    } else if let Some(duration) = duration {
                        item.trim_in_sec = item.trim_in_sec.min((duration - 0.1).max(0.0));
                        if let Some(end) = item.trim_out_sec {
                            item.trim_out_sec = Some(end.max(item.trim_in_sec + 0.1).min(duration));
                        }
                    }
                }
                Err(error) => {
                    item.probe_error = Some(QueueError::External(error.chars().take(320).collect()));
                }
            }
        }
        self.probe_worker = None;
        for item in &mut self.items {
            if item.probing {
                item.probing = false;
                item.probe_error = Some(QueueError::Message(crate::msg::conversion::PROBE_STOPPED));
            }
        }
        self.start_metadata_probe();
    }

    // Only re-plan on queue/profile/folder edits. Painting F10 must not
    // canonicalize inputs, stat output files or compare every pair of paths.
    fn refresh_destinations(&mut self) {
        // All additions, removals, requeues and profile/path changes come here.
        self.review = None;
        let mut counts = HashMap::new();
        let mut reserved = HashSet::new();
        for item in &mut self.items {
            let mut path = self.options.profile.output_path(&item.source);
            if let (Some(directory), Some(name)) = (&self.directory, path.file_name()) {
                path = directory.join(name);
            }
            *counts.entry(path_key(&path)).or_insert(0usize) += 1;
            reserved.insert(path_key(&item.source));
            if let Some(dest) = &item.dest {
                reserved.insert(path_key(dest));
            }
            item.planned = path;
        }
        for item in &mut self.items {
            if item.dest.is_some() {
                continue;
            }
            let path = &item.planned;
            let key = path_key(path);
            if counts[&key] == 1 && !reserved.contains(&key) {
                continue;
            }
            let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or("media");
            let ext = path.extension().and_then(|v| v.to_str()).unwrap_or("out");
            let fingerprint = stable_path_fingerprint(&item.source);
            for suffix in 0..=MAX_ITEMS {
                let name = if suffix == 0 {
                    format!("{stem}--{fingerprint:016x}.{ext}")
                } else {
                    format!("{stem}--{fingerprint:016x}-{suffix}.{ext}")
                };
                let candidate = path.with_file_name(name);
                let key = path_key(&candidate);
                if !counts.contains_key(&key) && !reserved.contains(&key) && !candidate.exists() {
                    reserved.insert(key);
                    item.planned = candidate;
                    break;
                }
            }
        }
    }
    fn edit_trim(&mut self, index: usize, trim: Trim) {
        if self.running() {
            return;
        }
        let Some(item) = self.items.get_mut(index) else {
            return;
        };
        if !matches!(item.state, State::Queued) {
            return;
        }
        // Before probing finishes there is no reliable anchor for OUT−.
        // Never substitute IN + 1s for a source's real end.
        let Some(duration) = item.source_duration_sec else {
            return;
        };
        self.review = None;
        item.inspector_trim = None; // Manual edits and Reset also survive a retry.
        match trim {
            Trim::In(step) => {
                let end = item.trim_out_sec.unwrap_or(duration);
                item.trim_in_sec = (item.trim_in_sec + step).clamp(0., (end - 0.1).max(0.));
            }
            Trim::Out(step) => {
                let start = (item.trim_in_sec + 0.1).min(duration);
                let next = item.trim_out_sec.unwrap_or(duration) + step;
                item.trim_out_sec = Some(next.clamp(start, duration));
            }
            Trim::Reset => {
                item.trim_in_sec = 0.;
                item.trim_out_sec = None;
            }
        }
    }

    fn edit_all(&mut self, trim: Trim) {
        if self.metadata_pending() || self.picking.is_some() {
            return;
        }
        for index in 0..self.items.len() {
            self.edit_trim(index, trim);
        }
    }

    fn start_next(&mut self, workspace: &StudioWorkspace) {
        let Some(index) = self
            .items
            .iter()
            .position(|i| matches!(i.state, State::Queued))
        else {
            self.batch = false;
            return;
        };
        let targets = if self.in_place {
            match replacement_targets(workspace, &self.items[index]) {
                Ok(targets) => targets,
                Err(reason) => {
                    self.items[index].state = State::Failed(reason);
                    return; // Remaining items continue on the next poll.
                }
            }
        } else {
            vec![]
        };
        let input = self.items[index].source.clone();
        let mut options = self.options;
        options.trim_in_sec = Some(self.items[index].trim_in_sec);
        options.trim_out_sec = self.items[index].trim_out_sec;
        let in_place = self.in_place;
        let dest = if in_place {
            input.clone()
        } else {
            self.items[index].planned.clone()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress::default()));
        let stop = cancel.clone();
        let latest = progress.clone();
        let (tx, result) = mpsc::sync_channel(1);
        self.items[index].dest = Some(dest.clone());
        let launch = std::thread::Builder::new()
            .name("voidcast-convert".into())
            .spawn(move || {
                let on_progress = |value| {
                    if let Ok(mut slot) = latest.lock() {
                        *slot = value;
                    }
                };
                // Recheck after folder selection, on the worker thread.
                let r = if user_files::protected(&dest) {
                    Err(QueueError::Message(
                        crate::msg::conversion::CHOOSE_OUTPUT_FOLDER_OUTSIDE_APPLICATION,
                    ))
                } else if in_place {
                    convert::transcode_in_place_with_backup(&input, options, &stop, on_progress)
                        .map(|(meta, backup)| Published {
                            meta,
                            backup: Some(backup),
                        })
                        .map_err(QueueError::External)
                } else {
                    convert::transcode(&input, &dest, options, &stop, on_progress)
                        .map(|meta| Published { meta, backup: None })
                        .map_err(QueueError::External)
                };
                let _ = tx.send(r);
            });
        match launch {
            Ok(_) => {
                self.items[index].state = State::Working;
                self.worker = Some(Worker {
                    cancel,
                    progress,
                    result,
                    targets,
                    index,
                });
            }
            Err(e) => {
                self.items[index].state = State::Failed(QueueError::External(e.to_string()));
                self.batch = false;
            }
        }
    }
    fn poll_desk(&mut self, workspace: &mut StudioWorkspace, clipboard: &mut placement::PadClipboard) {
        let was_running = self.running();
        if let Some(index) = self.poll(workspace) {
            // poll reports only verified publications with an original backup.
            let item = &self.items[index];
            if let State::Done(output) = &item.state {
                let source = path_key(&item.source);
                let meta = &output.meta;
                clipboard.remap_file(
                    |path| path_key(Path::new(path)) == source,
                    item.cut(),
                    meta.duration_sec,
                    &meta.codec,
                    (meta.width, meta.height),
                );
            }
        }
        if was_running && !self.running() {
            self.in_place = false;
        }
    }

    fn poll(&mut self, workspace: &mut StudioWorkspace) -> Option<usize> {
        self.poll_metadata();
        let mut replaced = None;
        if let Some(w) = &self.worker {
            let next = match w.result.try_recv() {
                Ok(Ok(output)) => {
                    if output.backup.is_some() {
                        track_replacement(
                            workspace,
                            &w.targets,
                            self.items[w.index].cut(),
                            &output.meta,
                            &mut self.deferred_reloads,
                        );
                        replaced = Some(w.index);
                    }
                    State::Done(output)
                }
                Ok(Err(QueueError::External(e))) if e == "cancelled" => State::Cancelled,
                Ok(Err(e)) => State::Failed(e),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    State::Failed(QueueError::Message(crate::msg::conversion::ENCODER_STOPPED))
                }
            };
            self.items[w.index].state = next;
            self.worker = None;
        }
        if self.batch {
            self.start_next(workspace);
        }
        replaced
    }
}

// Snapshot assignment identities at the start of each in-place job. A GO or
// seek may move the clock in the meantime, but a new assignment (even one
// using the same filename in a different show) must not inherit this edit.
#[derive(Clone)]
struct Target {
    key: (u16, u16),
    epoch: u64,
    source: String,
}

impl Target {
    fn matches(&self, slot: &crate::workspace::ClipSlot) -> bool {
        self.epoch == slot.transport.media_epoch && slot.media_path.as_ref() == Some(&self.source)
    }
}

struct Reload {
    target: Target,
    trim: Option<BakedTrim>,
    duration: f32,
}

#[derive(Default)]
struct TrimReport {
    updated: usize,
    removed: usize,
    adjusted: usize,
}

fn replacement_targets(workspace: &StudioWorkspace, item: &Item) -> Result<Vec<Target>, QueueError> {
    let trim = item.cut();
    if trim.is_none()
        && (item.inspector_trim.is_some()
            || item.trim_in_sec != 0.
            || item
                .trim_out_sec
                .is_some_and(|end| Some(end) != item.source_duration_sec))
    {
        return Err(QueueError::Message(
            crate::msg::conversion::INVALID_SOURCE_DURATION_OR_TRIM,
        ));
    }
    let source = path_key(&item.source);
    let mut targets = Vec::new();
    for slot in &workspace.clip_matrix.slots {
        let Some(path) = &slot.media_path else {
            continue;
        };
        if path_key(Path::new(path)) != source {
            continue;
        }
        let key = (slot.layer, slot.column);
        if let Some(trim) = trim {
            if slot.active
                || workspace.mode != StudioMode::Authoring
                || (workspace.arena.take_active && workspace.arena.take_target == Some(key))
            {
                return Err(QueueError::AtPad(
                    key,
                    crate::msg::conversion::FINISH_TAKE_AND_EJECT_BEFORE_TRIM,
                ));
            }
            if !workspace
                .clip_transport(key)
                .is_some_and(|t| trim.compatible(t))
            {
                return Err(QueueError::AtPad(
                    key,
                    crate::msg::conversion::TRIM_OVERLAP_TOO_SHORT_EXPORT_COPY,
                ));
            }
        }
        targets.push(Target {
            key,
            epoch: slot.transport.media_epoch,
            source: path.clone(),
        });
    }
    if item.inspector_source.is_some_and(|(key, epoch)| {
        !targets.iter().any(|target| target.key == key && target.epoch == epoch)
    }) {
        return Err(QueueError::Message(
            crate::msg::conversion::SOURCE_CHANGED_ADD_TO_QUEUE_AGAIN,
        ));
    }
    Ok(targets)
}

// Only called when the worker reports an actual replacement and a backup.
// Don't tear down a decoder in the middle of a live mix or a TAKE.
fn track_replacement(
    workspace: &mut StudioWorkspace,
    targets: &[Target],
    trim: Option<BakedTrim>,
    meta: &MediaMetadata,
    reloads: &mut Vec<Reload>,
) {
    for target in targets {
        let (l, c) = target.key;
        let Some(slot) = workspace.clip_matrix.slot_mut(l, c) else {
            continue;
        };
        if !target.matches(slot) {
            continue;
        }
        slot.media_codec = Some(meta.codec.clone());
        slot.media_dims = Some((meta.width, meta.height));
        reloads.retain(|r| r.target.key != target.key);
        reloads.push(Reload {
            target: target.clone(),
            trim,
            duration: meta.duration_sec,
        });
    }
}

fn refresh_replaced_slots(
    workspace: &mut StudioWorkspace,
    reloads: &mut Vec<Reload>,
    report: &mut TrimReport,
    mut clear: impl FnMut(u16, u16),
) {
    reloads.retain(|reload| {
        let key @ (layer, col) = reload.target.key;
        let Some(slot) = workspace.clip_matrix.slot(layer, col) else {
            return false;
        };
        if !reload.target.matches(slot) {
            return false;
        }
        if slot.active
            || workspace.arena.take_active
            || (reload.trim.is_some() && workspace.mode != StudioMode::Authoring)
        {
            return true;
        }
        if let Some(trim) = reload.trim {
            // Read the current inspector as well as the stored transport:
            // selection and local edits may have changed while encoding.
            let Some(mut t) = workspace.clip_transport(key) else {
                return false;
            };
            let cues = t.cues.iter().flatten().count();
            report.adjusted += usize::from(trim.remap(&mut t, reload.duration));
            report.removed += cues - t.cues.iter().flatten().count();
            report.updated += 1;
            if let Some(slot) = workspace.clip_matrix.slot_mut(layer, col) {
                slot.transport = t;
            }
            if workspace.arena.selected_clip == Some(key) {
                t.show(&mut workspace.arena);
            }
        }
        clear(layer, col);
        false
    });
}

impl VoidCastStudioView {
    pub(super) fn poll_conversions(&mut self) {
        let q = &mut self.conversions;
        let was_running = q.running();
        if self.drawer != Some(Drawer::Conversion) {
            q.review = None;
        }
        q.poll_desk(&mut self.workspace, &mut self.pad_clipboard);
        let waiting = !q.deferred_reloads.is_empty();
        if waiting {
            let mut refreshed = Vec::new();
            refresh_replaced_slots(
                &mut self.workspace,
                &mut q.deferred_reloads,
                &mut q.trim_report,
                |layer, col| refreshed.push((layer, col)),
            );
            for (layer, col) in refreshed {
                self.gpu.clear_slot_media(layer, col);
                self.gpu.queue_poster(&self.workspace, (layer, col));
            }
        }
        let pending = !q.deferred_reloads.is_empty();
        let updated = q.trim_report.updated > 0;
        if was_running && !q.running() {
            let result = q.summary();
            let notice = if pending {
                self.tr(crate::msg::conversion::EJECT_REFRESH)
            } else if updated {
                self.tr(crate::msg::conversion::CLIPS_RETIMED_SAVE_SHOW)
            } else {
                ""
            };
            self.flash(format!(
                "{} {} · {} {} · {} {} · {} {}{notice}    F10",
                self.tr(crate::msg::conversion::CONVERTED),
                result.done,
                self.tr(crate::msg::shared::FAILED),
                result.failed,
                self.tr(crate::msg::conversion::CANCELLED),
                result.cancelled,
                self.tr(crate::msg::shared::QUEUED_UI),
                result.queued,
            ));
        } else if waiting && !pending && updated && !q.running() {
            self.flash(self.tr(crate::msg::conversion::CLIPS_RETIMED_SAVE_SHOW_2));
        }
    }

    pub(super) fn check_profiles(&mut self, cx: &mut Context<Self>) {
        self.conversions.review = None;
        if self.conversions.checking || self.conversions.running() {
            return;
        }
        self.conversions.checking = true;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async { convert::available_profiles() })
                .await;
            let _ = view.update(cx, |this, cx| {
                let q = &mut this.conversions;
                q.checking = false;
                if let Ok(list) = &result {
                    if !list.contains(&q.options.profile) {
                        if let Some(&first) = list.first() {
                            q.options.profile = first;
                            q.refresh_destinations();
                        }
                    }
                }
                q.profiles = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_conversion_paths(&mut self, choice: PathChoice, cx: &mut Context<Self>) {
        if self.conversions.running() || self.conversions.picking.is_some() {
            return;
        }
        let request = Arc::new(());
        self.conversions.review = None;
        self.conversions.picking = Some(request.clone());
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: choice == PathChoice::Files,
            directories: choice != PathChoice::Files,
            multiple: choice == PathChoice::Files,
            prompt: Some(
                match choice {
                    PathChoice::Files => self.tr(crate::msg::conversion::ADD_MEDIA),
                    PathChoice::SourceFolder => {
                        self.tr(crate::msg::conversion::ADD_MEDIA_FOLDER_RECURSIVELY)
                    }
                    PathChoice::Destination => self.tr(crate::msg::conversion::OUTPUT_FOLDER),
                }
                .into(),
            ),
        });
        cx.notify();
        cx.spawn(async move |view, cx| {
            let paths = match selected.await {
                Ok(Ok(Some(paths))) => Some(
                    cx.background_executor()
                        .spawn(async move { conversion_sources(paths, choice) })
                        .await,
                ),
                _ => None,
            };
            let _ = view.update(cx, |this, cx| {
                let q = &mut this.conversions;
                if !q
                    .picking
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &request))
                {
                    return; // The queue was cleared while scanning.
                }
                q.picking = None;
                cx.notify();
                let Some(paths) = paths else {
                    return;
                };
                if q.running() {
                    return;
                }
                if choice == PathChoice::Destination {
                    if let Some(dir) = paths.into_iter().next() {
                        if user_files::protected(&dir) {
                            this.flash(this.tr(crate::msg::conversion::CHOOSE_OUTPUT_FOLDER_OUTSIDE_APPLICATION));
                            return;
                        }
                        q.in_place = false;
                        q.directory = Some(dir);
                        q.refresh_destinations();
                    }
                } else {
                    let total = paths.len();
                    let added = q.add(paths);
                    if total == 0 {
                        this.flash(this.tr(crate::msg::conversion::NO_SUPPORTED_LOCAL_MEDIA_FOUND));
                    } else if added < total {
                        this.flash(format!(
                            "{} {added} · {} {}",
                            this.tr(crate::msg::conversion::ADDED),
                            this.tr(crate::msg::conversion::SKIPPED_DUPLICATES_OVER_LIMIT_128),
                            total - added
                        ));
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn render_conversions(&self, cx: &mut Context<Self>) -> Div {
        let q = &self.conversions;
        let busy = q.running();
        let options = q.options;
        let p = self.theme.palette;
        let accent = to_gpui_rgb(p.arena_teal_bright());
        let mut page = v_flex()
            .w_full()
            .p(px(21.))
            .gap(px(13.))
            .text_size(crate::theme::ui_px(13.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.heading(self.tr(crate::msg::conversion::N_01_OUTPUT_FORMAT)))
                    .child(div().flex_1())
                    .child(self.body_text(if q.checking {
                        self.tr(crate::msg::shared::CHECKING)
                    } else {
                        "FFmpeg"
                    }))
                    .child(
                        self.keycap("convert-scan", self.tr(crate::msg::conversion::RESCAN), false)
                            .on_click(cx.listener(|this, _, _, cx| this.check_profiles(cx))),
                    ),
            );
        if !q.checking {
            match &q.profiles {
                Some(Ok(list)) if !list.is_empty() => {
                    let mut formats = h_flex().w_full().flex_wrap().gap(px(6.));
                    for &profile in list {
                        formats = formats.child(
                            self.keycap(
                                format!("convert-{}", profile.slug()),
                                profile.label(),
                                options.profile == profile,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if !busy {
                                        this.conversions.options.profile = profile;
                                        this.conversions.refresh_destinations();
                                        cx.notify();
                                    }
                                },
                            )),
                        );
                    }
                    page=page.child(formats)
                        .child(self.body_text(if options.profile.supports_alpha() {
                            self.tr(crate::msg::conversion::SUPPORTS_ALPHA_OVERLAYS_MASKS)
                        } else if options.profile==Profile::H264 {
                            self.tr(crate::msg::conversion::MP4_PREVIEWS_SHARING_NO_ALPHA)
                        } else {
                            self.tr(crate::msg::conversion::MOV_WITHOUT_ALPHA_CHOOSE_HAP_ALPHA)
                        }));
                }
                other => {
                    page=page.child(self.heading(self.tr(crate::msg::conversion::NO_COMPATIBLE_ENCODER)).text_color(to_gpui_rgb(p.arena_red())))
                        .child(self.body_text(if cfg!(target_os = "macos") {
                            self.tr(crate::msg::conversion::VIDEO_TOOLS_UNAVAILABLE_COPY_COMPLETE_APP)
                        } else {
                            self.tr(crate::msg::conversion::VIDEO_TOOLS_UNAVAILABLE_RUN_SETUP_REPAIR)
                        }));
                    if let Some(Err(error)) = other {
                        page = page.child(self.body_text(error.clone()));
                    }
                }
            }
        }
        for (i, values) in [vec![0, 720, 1080, 2160], vec![0, 24, 25, 30, 50, 60]]
            .into_iter()
            .enumerate()
        {
            let value = if i == 0 {
                options.max_height
            } else {
                options.fps
            };
            let mut row = h_flex().items_center().gap(px(6.)).child(
                self.body_text(if i == 0 {
                    self.tr(crate::msg::conversion::HEIGHT_LIMIT)
                } else {
                    self.tr(crate::msg::conversion::FRAME_RATE)
                })
                .w(px(88.)),
            );
            for n in values {
                let v = if n == 0 { None } else { Some(n) };
                let label = if n == 0 {
                    self.tr(crate::msg::conversion::ORIGINAL).to_owned()
                } else if i == 0 {
                    format!("{n}p")
                } else {
                    format!("{n} fps")
                };
                row = row.child(
                    self.keycap(format!("conv-{i}-{n}"), label, value == v)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if busy {
                                return;
                            }
                            this.conversions.review = None;
                            if i == 0 {
                                this.conversions.options.max_height = v;
                            } else {
                                this.conversions.options.fps = v;
                            }
                            cx.notify();
                        })),
                );
            }
            page = page.child(row);
        }
        page = page.child(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    self.keycap(
                        "audio-keep",
                        self.tr(crate::msg::conversion::INCLUDE_AUDIO),
                        options.audio,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !busy {
                            this.conversions.review = None;
                            this.conversions.options.audio = !options.audio;
                            cx.notify();
                        }
                    })),
                )
                .child(
                    self.keycap(
                        "conv-in-place",
                        self.tr(crate::msg::conversion::RENDER_PLACE),
                        q.in_place,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !busy {
                            this.conversions.review = None;
                            this.conversions.in_place = !this.conversions.in_place;
                            if this.conversions.in_place {
                                this.conversions.directory = None;
                                this.conversions.refresh_destinations();
                            }
                            cx.notify();
                        }
                    })),
                )
                .child(self.body_text(if q.in_place {
                    self.tr(crate::msg::conversion::VERIFY_THEN_REPLACE_ORIGINALS_KEPT_AS)
                } else {
                    self.tr(crate::msg::conversion::WRITE_NEW_FILE_WITHOUT_REPLACING_SOURCE)
                }))
                .child(
                    self.keycap(
                        "convert-browse",
                        self.tr(crate::msg::conversion::OUTPUT_FOLDER_2),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !busy {
                            this.choose_conversion_paths(PathChoice::Destination, cx);
                        }
                    })),
                )
                .child(
                    self.keycap(
                        "conv-beside",
                        self.tr(crate::msg::conversion::BESIDE_SOURCE),
                        q.directory.is_none() && !q.in_place,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !busy {
                            this.conversions.in_place = false;
                            this.conversions.directory = None;
                            this.conversions.refresh_destinations();
                            cx.notify();
                        }
                    })),
                )
                .child(
                    self.body_text(
                        q.directory
                            .as_ref()
                            .map(|v| v.display().to_string())
                            .unwrap_or_default(),
                    )
                    .flex_1()
                    .truncate(),
                ),
        );
        let selected = ClipSource::current(&self.workspace);
        let ready = q.ready();
        let in_place = q.in_place;
        let review = q.pending_review(self.workspace.arena.project_generation);
        if q.needs_export_folder() {
            page = page.child(self.body_text(self.tr(crate::msg::conversion::QUEUE_INCLUDES_BUNDLED_MEDIA_CHOOSE_OUTPUT)));
        } else if q.in_place && !q.in_place_compatible() {
            page = page.child(
                div()
                    .px(px(8.))
                    .py(px(5.))
                    .bg(to_gpui_rgb(Color::hex(0x2a0d10)))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_red()))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .text_size(crate::theme::ui_px(11.))
                    .child(self.tr(crate::msg::conversion::RENDER_PLACE_REQUIRES_MATCHING_EXTENSIONS_USE)),
            );
        }
        page = page.child(
            h_flex()
                .w_full()
                .mt(px(9.))
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(self.heading(format!(
                    "02   {}  ·  {}",
                    self.tr(crate::msg::conversion::QUEUE),
                    q.items.len()
                )))
                .child(div().flex_1())
                .when(!busy, |row| {
                    row.child(
                        self.keycap("convert-add", self.tr(crate::msg::shared::ADD_FILES), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose_conversion_paths(PathChoice::Files, cx)
                            })),
                    )
                    .child(
                        self.keycap("conv-add-folder", self.tr(crate::msg::conversion::ADD_FOLDER), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose_conversion_paths(PathChoice::SourceFolder, cx)
                            })),
                    )
                    .when_some(selected, |row, source| {
                        let (layer, column, ..) = source.pad;
                        let track = track_index_for_layer(usize::from(layer)).unwrap_or_default() + 1;
                        let label = format!(
                            "{} D{} · L{} · {:02}{}",
                            self.tr(crate::msg::conversion::ADD),
                            column / DECK_COLUMNS + 1,
                            track,
                            column % DECK_COLUMNS + 1,
                            if source.trim.is_some() { self.tr(crate::msg::conversion::OUT) } else { "" },
                        );
                        row.child(
                            self.keycap("conv-sel", label, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.conversions.add_selected(&this.workspace, source) {
                                        this.flash(this.tr(crate::msg::conversion::NOT_ADDED_CHECK_SELECTION_DUPLICATE_PATHS));
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!q.items.is_empty() || q.picking.is_some(), |row| {
                        row.child(
                            self.keycap("conv-clear", self.tr(crate::msg::shared::CLEAR), false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.conversions.running() {
                                        this.conversions.clear();
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                })
                .child(
                    self.keycap(
                        "convert-start",
                        if busy {
                            self.tr(crate::msg::conversion::STOP_QUEUE)
                        } else if review.is_some() {
                            self.tr(crate::msg::conversion::USE_COPIES_INSTEAD)
                        } else if in_place {
                            self.tr(crate::msg::conversion::REVIEW_REPLACEMENT)
                        } else {
                            self.tr(crate::msg::conversion::START)
                        },
                        ready || busy,
                    )
                    .when(!ready && !busy, |b| b.opacity(0.5))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() > 1 || this.drawer != Some(Drawer::Conversion)
                            || this.conversions.running() != busy || this.conversions.in_place != in_place
                        {
                            return;
                        }
                        if busy {
                            this.conversions.cancel();
                        } else if review.is_some() {
                            this.conversions.review = None;
                            this.conversions.in_place = false;
                        } else if ready && this.conversions.ready() {
                            if this.conversions.pending_trim_update() {
                                this.flash(this.tr(crate::msg::conversion::EJECT_TRIMMED_CLIPS_FINISH_UPDATING_FIRST));
                            } else if !in_place || this.show_action_allowed(true, cx) {
                                this.conversions.request_batch(this.workspace.arena.project_generation);
                            }
                        }
                        cx.notify();
                    })),
                ),
        );
        if let Some(expected) = review {
            page = page.child(
                h_flex().w_full().items_center().gap(px(10.))
                    .child(self.body_text(format!(
                        "{} {} {}",
                        self.tr(crate::msg::conversion::REPLACE),
                        expected.files,
                        self.tr(crate::msg::conversion::ORIGINAL_FILE_S_BACKUPS_VOIDCAST_BAK)
                    )).flex_1().text_color(to_gpui_rgb(p.arena_amber())))
                    .child(self.keycap("convert-confirm", self.tr(crate::msg::conversion::REPLACE_ORIGINALS), false)
                        .text_color(to_gpui_rgb(p.arena_amber()))
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                            if ev.click_count() == 1 && this.drawer == Some(Drawer::Conversion) {
                                if this.show_action_allowed(true, cx) {
                                    this.conversions.confirm_batch(this.workspace.arena.project_generation, expected);
                                } else {
                                    this.conversions.review = None;
                                }
                                cx.notify();
                            }
                        }))),
            );
        }
        if !q.deferred_reloads.is_empty() {
            page = page.child(
                self.body_text(self.tr(crate::msg::conversion::RELOAD_PENDING_RETURN_EDIT_MODE_FINISH))
                .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if q.trim_report.updated > 0 {
            page = page.child(self.body_text(format!(
                "{} {} · {} {} · {} {} · {}",
                self.tr(crate::msg::conversion::RETIMED_CLIPS),
                q.trim_report.updated,
                self.tr(crate::msg::conversion::OUT_RANGE_CUES_REMOVED),
                q.trim_report.removed,
                self.tr(crate::msg::conversion::RANGES_EXPANDED_MINIMUM),
                q.trim_report.adjusted,
                self.tr(crate::msg::conversion::SAVE_SHOW)
            )));
        } else if q.in_place
            && q.items
                .iter()
                .any(|i| matches!(i.state, State::Queued) && i.cut().is_some())
        {
            page = page.child(self.body_text(self.tr(crate::msg::conversion::TRIMMING_PLACE_RETIMES_ALL_MATCHING_CLIPS)));
        }
        if q.picking.is_some() {
            page = page.child(
                self.body_text(self.tr(crate::msg::conversion::SELECTING_SCANNING_FILES)),
            );
        } else if q.items.is_empty() {
            page = page.child(
                v_flex()
                    .w_full()
                    .gap(px(9.))
                    .items_center()
                    .py(px(34.))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .rounded(px(6.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(icon_svg("icons/film.svg", px(28.), p.arena_muted()))
                    .child(self.heading(self.tr(crate::msg::conversion::CHOOSE_FILES_FOLDER_LOCAL_MATRIX_CLIP)))
                    .child(self.body_text(self.tr(crate::msg::conversion::FOLDERS_INCLUDE_SUBFOLDERS_UP_128_JOBS))),
            );
        }
        let mut step_row = h_flex()
            .items_center()
            .gap(px(5.))
            .child(self.body_text(self.tr(crate::msg::conversion::TRIM_STEP)));
        for step in [0.1_f32, 0.5, 1.0, 5.0] {
            step_row = step_row.child(
                self.keycap(
                    format!("trim-step-{step}"),
                    format!("{step:.1}s"),
                    (q.trim_step_sec - step).abs() < 0.001,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.conversions.running() {
                        this.conversions.trim_step_sec = step;
                        cx.notify();
                    }
                })),
            );
        }
        page = page.child(step_row);
        if !busy && !q.metadata_pending() && q.picking.is_none() {
            let count = q
                .items
                .iter()
                .filter(|i| matches!(i.state, State::Queued) && i.source_duration_sec.is_some())
                .count();
            if count > 1 {
                let step = q.trim_step_sec;
                let mut all = h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.))
                    .child(self.heading(format!(
                        "{} {count}",
                        self.tr(crate::msg::conversion::TRIM_QUEUED_FILES)
                    )))
                    .child(self.body_text(self.tr(crate::msg::conversion::CLAMPED_PER_SOURCE)));
                for (id, label, trim) in [
                    ("all-in-minus", self.tr(crate::msg::conversion::IN_3), Trim::In(-step)),
                    ("all-in-plus", self.tr(crate::msg::conversion::IN_2), Trim::In(step)),
                    ("all-out-minus", self.tr(crate::msg::conversion::OUT_4), Trim::Out(-step)),
                    ("all-out-plus", self.tr(crate::msg::conversion::OUT_3), Trim::Out(step)),
                    ("all-reset", self.tr(crate::msg::conversion::RESET_ALL), Trim::Reset),
                ] {
                    all = all.child(self.keycap(id, label, false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.conversions.edit_all(trim);
                            cx.notify();
                        },
                    )));
                }
                page = page.child(all);
            }
        }
        for (index, item) in q.items.iter().enumerate() {
            let target = item.dest.as_ref().unwrap_or(if q.in_place {
                &item.source
            } else {
                &item.planned
            });
            let name = item
                .source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut row = h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    self.body_text(format!("{:02}", index + 1))
                        .font_family(crate::theme::mono_family()),
                )
                .child(div().flex_1().min_w(px(100.)).truncate().child(name));
            let trim_in = item.trim_in_sec;
            let trim_out = item.trim_out_sec;
            let trim_step = q.trim_step_sec;
            let pending_trim = item.inspector_trim.is_some()
                && item.probe_error.is_none()
                && item.source_info.is_none();
            if let Some(trim) = item.inspector_trim {
                let (note, color) = if pending_trim {
                    (
                        format!(
                            "{} {:.1}% – {:.1}%",
                            self.tr(crate::msg::conversion::PENDING_DURATION),
                            trim.start * 100.,
                            trim.end * 100.
                        ),
                        accent,
                    )
                } else if trim_in > 0. || trim_out.is_some() {
                    (self.tr(crate::msg::conversion::CLIP_OUT).to_owned(), accent)
                } else {
                    (
                        self.tr(crate::msg::conversion::DURATION_UNAVAILABLE_FULL_SOURCE)
                        .to_owned(),
                        to_gpui_rgb(p.arena_amber()),
                    )
                };
                row = row.child(self.body_text(note).text_color(color));
            }
            if !pending_trim {
                row = row
                    .child(self.body_text(format!("{} {:.3}s", self.tr(crate::msg::conversion::IN), trim_in)))
                    .child(self.body_text(format!(
                    "{} {}",
                    self.tr(crate::msg::conversion::OUT_2),
                    trim_out
                        .map(|value| format!("{value:.3}s"))
                        .unwrap_or_else(|| self.tr(crate::msg::conversion::END).to_owned())
                )));
            }
            if !busy && matches!(item.state, State::Queued) && item.source_duration_sec.is_some() {
                row = row
                    .child(
                        self.keycap(
                            format!("trim-in-minus-{index}"),
                            self.tr(crate::msg::conversion::IN_3),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conversions.edit_trim(index, Trim::In(-trim_step));
                            cx.notify();
                        })),
                    )
                    .child(
                        self.keycap(
                            format!("trim-in-plus-{index}"),
                            self.tr(crate::msg::conversion::IN_2),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conversions.edit_trim(index, Trim::In(trim_step));
                            cx.notify();
                        })),
                    )
                    .child(
                        self.keycap(
                            format!("trim-out-minus-{index}"),
                            self.tr(crate::msg::conversion::OUT_4),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conversions.edit_trim(index, Trim::Out(-trim_step));
                            cx.notify();
                        })),
                    )
                    .child(
                        self.keycap(
                            format!("trim-out-plus-{index}"),
                            self.tr(crate::msg::conversion::OUT_3),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conversions.edit_trim(index, Trim::Out(trim_step));
                            cx.notify();
                        })),
                    )
                    .child(
                        self.keycap(
                            format!("trim-reset-{index}"),
                            self.tr(crate::msg::shared::RESET_BANDS),
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conversions.edit_trim(index, Trim::Reset);
                            cx.notify();
                        })),
                    );
            }
            let mut error = None;
            match &item.state {
                State::Working => {
                    if let Some(worker) = &q.worker {
                        if let Ok(progress) = worker.progress.try_lock() {
                            let percent = progress
                                .fraction
                                .map(|n| format!("{}%", progress_percent(n)))
                                .unwrap_or_default();
                            row = row.child(
                                self.body_text(format!(
                                    "{percent}   {} f   {:.1} s",
                                    progress.frame, progress.seconds
                                ))
                                .text_color(accent),
                            );
                        }
                    }
                }
                State::Done(output) => {
                    row = row
                        .child(
                            self.body_text(format!("100% · {}", media_summary(&output.meta).0))
                                .text_color(accent),
                        )
                        .child(
                            self.keycap(
                                format!("conv-open-{index}"),
                                self.tr(crate::msg::conversion::LOAD_CLIP),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(file) = this
                                        .conversions
                                        .items
                                        .get(index)
                                        .and_then(|i| i.dest.clone())
                                    {
                                        this.load_file_into_slot(&file);
                                        cx.notify();
                                    }
                                },
                            )),
                        );
                }
                State::Queued => row = row.child(self.body_text(self.tr(crate::msg::conversion::QUEUED))),
                State::Failed(_) | State::Cancelled => {
                    if let State::Failed(reason) = &item.state {
                        error = Some(reason.text(self.prefs.english));
                    }
                    row = row
                        .child(self.body_text(if error.is_some() {
                            self.tr(crate::msg::shared::FAILED)
                        } else {
                            self.tr(crate::msg::shared::CANCELLED)
                        }))
                        .when(!busy, |row| {
                            row.child(
                                self.keycap(
                                    format!("conv-retry-{index}"),
                                    self.tr(crate::msg::conversion::REQUEUE),
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if !this.conversions.running() {
                                            if let Some(i) = this.conversions.items.get_mut(index) {
                                                i.state = State::Queued;
                                                i.dest = None;
                                                i.source_info = None;
                                                i.source_duration_sec = None;
                                                if i.inspector_trim.is_some() {
                                                    i.trim_in_sec = 0.;
                                                    i.trim_out_sec = None;
                                                }
                                                i.probe_error = None;
                                                this.conversions.refresh_destinations();
                                                this.conversions.start_metadata_probe();
                                            }
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                        });
                }
            }
            if !busy {
                row = row.child(
                    self.keycap(format!("conv-del-{index}"), "×", false)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.conversions.running() && index < this.conversions.items.len() {
                                this.conversions.items.remove(index);
                                if !this.conversions.items.iter().any(|i| i.probing) {
                                    if let Some(worker) = &this.conversions.probe_worker {
                                        worker.cancel.store(true, Ordering::Release);
                                    }
                                }
                                this.conversions.refresh_destinations();
                                cx.notify();
                            }
                        })),
                );
            }
            page = page.child(
                v_flex()
                    .w_full()
                    .gap(px(6.))
                    .p(px(11.))
                    .rounded(px(5.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(row)
                    .child(
                        self.body_text(item.source_info.clone().unwrap_or_else(|| {
                            if item.probing {
                                self.tr(crate::msg::conversion::READING_RESOLUTION_FRAME_RATE_DURATION)
                                .into()
                            } else if let Some(error) = &item.probe_error {
                                let error = error.text(self.prefs.english);
                                format!(
                                    "{} · {error}",
                                    self.tr(crate::msg::conversion::MEDIA_INFO_UNAVAILABLE)
                                )
                            } else {
                                self.tr(crate::msg::conversion::WAITING_MEDIA_PROBE).into()
                            }
                        }))
                        .text_color(to_gpui_rgb(
                            if item.probe_error.is_some() {
                                p.arena_amber()
                            } else {
                                p.arena_muted()
                            },
                        )),
                    )
                    .child(self.body_text(target.display().to_string()).truncate())
                    .when_some(
                        match &item.state {
                            State::Done(output) => output.backup.clone(),
                            _ => None,
                        },
                        |row, backup| {
                            row.child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        self.body_text(format!(
                                            "{} · {}",
                                            self.tr(crate::msg::conversion::ORIGINAL_BACKUP),
                                            backup.display()
                                        ))
                                        .flex_1()
                                        .min_w_0()
                                        .truncate(),
                                    )
                                    .child(
                                        self.keycap(
                                            format!("conv-backup-{index}"),
                                            self.tr(crate::msg::conversion::REVEAL_BACKUP),
                                            false,
                                        )
                                        .on_click(move |_, _, cx| cx.reveal_path(&backup)),
                                    ),
                            )
                        },
                    )
                    .when_some(error, |row, reason| {
                        row.child(
                            self.body_text(reason)
                                .text_color(to_gpui_rgb(p.arena_red())),
                        )
                    }),
            );
        }
        page.child(self.body_text(self.tr(crate::msg::conversion::CONVERSION_CONTINUES_PANEL_CLOSED_QUITTING_INTERRUPTS)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Only the opt-in solid-color integration test runs ffmpeg/ffprobe.
    fn fixture() -> (ConversionQueue, mpsc::SyncSender<ProbeResult>) {
        let (tx, result) = mpsc::sync_channel(MAX_ITEMS);
        let worker = ProbeWorker {
            result,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        (
            ConversionQueue {
                probe_worker: Some(worker),
                ..Default::default()
            },
            tx,
        )
    }

    #[test]
    fn selected_clip_trim_requires_real_duration_and_valid_marks() {
        for (start, end) in [
            (0., 1.),
            (0.5, 0.5),
            (0.9, 0.3),
            (-0.1, 1.),
            (0., 1.1),
            (f32::NAN, 0.5),
        ] {
            assert!(InspectorTrim::new(start, end).is_none());
        }
        let marks = InspectorTrim::new(0.25, 0.75).unwrap();
        for duration in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(marks.seconds(duration), None);
        }
        assert_eq!(marks.seconds(8.), Some((2., Some(6.))));
        assert_eq!(marks.seconds(0.125), Some((0.03125, Some(0.09375))));
        assert_eq!(
            InspectorTrim::new(0.5, 1.).unwrap().seconds(3.),
            Some((1.5, None))
        );
        assert_eq!(
            InspectorTrim::new(0., 0.5).unwrap().seconds(3.),
            Some((0., Some(1.5)))
        );
    }

    fn selected_fixture() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            0,
            2,
            "selected.mov".into(),
            "clip".into(),
            "HAP".into(),
            (1, 1),
        )
        .unwrap();
        ws.arena.clip_duration_sec = 4.; // Placeholder; never use as an export duration.
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_out_norm = 0.75;
        ws.arena.beat_loopr = Some(1);
        ws
    }

    #[test]
    fn queue_uses_the_placed_pads_marks_without_touching_the_old_preview() {
        let (mut q, tx) = fixture();
        let mut ws = selected_fixture();
        assert!(ws.select_empty_pad(1, 8));
        ws.place_slot_media(1, 8, "placed.mov".into(), "B".into(), "HAP".into(), (1, 1))
            .unwrap();
        let t = &mut ws.clip_matrix.slot_mut(1, 8).unwrap().transport;
        t.in_norm = 0.125;
        t.out_norm = 0.875;
        let epoch = t.media_epoch;
        let source = ClipSource::current(&ws).unwrap();
        assert!(q.add_selected(&ws, source));
        let item = &mut q.items[0];
        assert_eq!(item.source, PathBuf::from("placed.mov"));
        assert_eq!(item.inspector_source, Some(((1, 8), epoch)));
        item.probing = true;
        tx.send(("placed.mov".into(), Ok(("B".into(), Some(8.))))).unwrap();
        q.poll_metadata();
        assert_eq!((q.items[0].trim_in_sec, q.items[0].trim_out_sec), (1., Some(7.)));
        assert_eq!(ws.arena.selected_clip, Some((0, 2)));
        assert_eq!((ws.arena.clip_in_norm, ws.arena.clip_out_norm), (0.25, 0.75));
    }

    #[test]
    fn empty_stale_or_changed_queue_targets_never_fall_back_to_preview() {
        let (mut q, _tx) = fixture();
        let mut ws = selected_fixture();
        let preview = ClipSource::current(&ws).unwrap();
        assert!(ws.select_empty_pad(1, 8));
        assert!(ClipSource::current(&ws).is_none());
        assert!(!q.add_selected(&ws, preview));
        let place = |ws: &mut StudioWorkspace| {
            ws.place_slot_media(1, 8, "placed.mov".into(), "B".into(), "HAP".into(), (1, 1))
                .unwrap();
        };
        place(&mut ws);
        let placed = ClipSource::current(&ws).unwrap();
        ws.clear_slot(1, 8).unwrap();
        assert!(ClipSource::current(&ws).is_none());
        place(&mut ws);
        assert!(!q.add_selected(&ws, placed)); // Same path, new assignment.
        let placed = ClipSource::current(&ws).unwrap();
        ws.arena.edit_pad = None;
        ws.arena.selected_layer = 0;
        assert_eq!(ClipSource::current(&ws), Some(preview));
        assert!(!q.add_selected(&ws, placed));
        ws.arena.clip_in_norm = 0.5;
        assert!(!q.add_selected(&ws, preview));
        ws.arena.edit_pad = Some((0, DECK_COLUMNS + 1));
        assert!(ClipSource::current(&ws).is_none());
        assert!(q.items.is_empty());
    }

    #[test]
    fn selected_clip_snapshots_current_marks_and_converts_only_after_queue_probe() {
        let (mut q, tx) = fixture();
        let mut ws = selected_fixture();
        assert!(q.add_selected(&ws, ClipSource::current(&ws).unwrap()));
        assert_eq!(
            (q.items[0].trim_in_sec, q.items[0].trim_out_sec),
            (0., None)
        );
        ws.arena.clip_in_norm = 0.5;
        assert!(!q.add_selected(&ws, ClipSource::current(&ws).unwrap())); // Duplicate cannot replace a pending snapshot.
        q.items[0].probing = true;
        tx.send(("selected.mov".into(), Ok(("clip".into(), Some(12.)))))
            .unwrap();
        q.poll_metadata();
        assert_eq!(
            (q.items[0].trim_in_sec, q.items[0].trim_out_sec),
            (3., Some(9.))
        );
        q.edit_trim(0, Trim::In(1.));
        assert!(!q.add_selected(&ws, ClipSource::current(&ws).unwrap()));
        assert_eq!(q.items.len(), 1);
        assert!(q.items[0].inspector_trim.is_none());
        assert_eq!(
            (q.items[0].trim_in_sec, q.items[0].trim_out_sec),
            (4., Some(9.))
        );
    }

    #[test]
    fn selected_clip_unknown_duration_or_no_marks_keeps_full_source() {
        for duration in [None, Some(0.), Some(f32::NAN), Some(10.)] {
            let (mut q, tx) = fixture();
            let mut ws = selected_fixture();
            if duration == Some(10.) {
                ws.arena.clip_in_norm = 0.;
                ws.arena.clip_out_norm = 1.;
            }
            assert!(q.add_selected(&ws, ClipSource::current(&ws).unwrap()));
            q.items[0].probing = true;
            tx.send(("selected.mov".into(), Ok(("clip".into(), duration))))
                .unwrap();
            q.poll_metadata();
            assert_eq!(
                (q.items[0].trim_in_sec, q.items[0].trim_out_sec),
                (0., None)
            );
        }
    }

    #[test]
    fn selected_clip_keeps_in_place_extension_guard_and_existing_manual_jobs() {
        let (mut q, _tx) = fixture();
        let ws = selected_fixture();
        q.in_place = true;
        assert_eq!(q.add(vec!["existing.mp4".into()]), 1);
        q.items[0].trim_in_sec = 1.;
        assert!(q.add_selected(&ws, ClipSource::current(&ws).unwrap()));
        assert!(q.in_place);
        assert!(!q.in_place_compatible()); // Hap requires MOV.
        assert_eq!(q.items[0].trim_in_sec, 1.);
        assert!(q.items[0].inspector_trim.is_none());
        assert!(q.items[1].inspector_trim.is_some());
    }

    #[test]
    fn shipped_media_is_input_only_and_never_replaced() {
        let (mut q, _tx) = fixture();
        q.profiles = Some(Ok(vec![Profile::Hap]));
        assert_eq!(q.add(vec!["VJ.app/Contents/Resources/Lessons/场景.mov".into()]), 1);
        q.items[0].source_info = Some("sample".into());
        assert!(q.needs_export_folder());
        assert!(!q.ready());
        q.in_place = true;
        assert!(!q.ready());
        q.in_place = false;
        q.directory = Some("Videos".into());
        q.refresh_destinations();
        assert!(!q.needs_export_folder());
        assert!(q.ready());
        assert_eq!(q.items[0].planned, Path::new("Videos").join("场景.hap.mov"));
    }

    #[test]
    fn queue_deduplicates_limits_and_retains_output_identity() {
        let (mut q, _tx) = fixture();
        assert_eq!(q.add(vec!["片段 A.mov".into(), "片段 A.mov".into()]), 1);
        q.directory = Some("转码".into());
        q.refresh_destinations();
        assert_eq!(q.items[0].planned, Path::new("转码").join("片段 A.hap.mov"));
        assert_eq!(
            q.add((0..200).map(|i| PathBuf::from(i.to_string())).collect()),
            127
        );
        assert!(!q.allowed());
        q.profiles = Some(Ok(vec![Profile::Hap]));
        assert!(q.allowed());
    }

    #[test]
    fn output_names_are_unique_beside_source_and_in_shared_folder() {
        let (mut q, _tx) = fixture();
        q.add(vec![
            "a/loop.mov".into(),
            "a/loop.mp4".into(),
            "b/loop.mov".into(),
        ]);
        assert_ne!(q.items[0].planned, q.items[1].planned);
        assert_eq!(q.items[2].planned, Path::new("b/loop.hap.mov"));
        q.directory = Some("exports".into());
        q.refresh_destinations();
        let outputs: HashSet<_> = q.items.iter().map(|i| path_key(&i.planned)).collect();
        assert_eq!(outputs.len(), 3);
        assert!(outputs.iter().all(|p| p.starts_with("exports")));
        #[cfg(windows)]
        assert_eq!(q.add(vec!["A/LOOP.MOV".into()]), 0);
    }

    #[test]
    fn clearing_then_readding_a_path_rejects_the_old_result() {
        let (mut q, tx) = fixture();
        q.profiles = Some(Ok(vec![Profile::Hap]));
        q.add(vec!["loop.mov".into()]);
        q.items[0].probing = true;
        tx.send(("loop.mov".into(), Ok(("old".into(), Some(15.0)))))
            .unwrap();
        q.clear();
        assert!(
            q.probe_worker
                .as_ref()
                .unwrap()
                .cancel
                .load(Ordering::Acquire)
        );
        q.add(vec!["loop.mov".into()]);
        q.poll_metadata();
        assert!(q.items[0].source_info.is_none());
        assert!(q.metadata_pending() && !q.ready());
    }

    #[test]
    fn probes_publish_individually_and_trim_from_the_source_end() {
        let (mut q, tx) = fixture();
        q.add(vec!["loop.mov".into(), "tiny.mov".into()]);
        q.profiles = Some(Ok(vec![Profile::Hap]));
        for item in &mut q.items {
            item.probing = true;
        }
        tx.send(("loop.mov".into(), Ok(("loop".into(), Some(123.0)))))
            .unwrap();
        q.poll_metadata();
        q.edit_trim(0, Trim::Out(-0.5));
        assert_eq!(q.items[0].trim_out_sec, Some(122.5));
        assert!(!q.ready());
        q.edit_trim(1, Trim::Out(1.0));
        assert_eq!(q.items[1].trim_out_sec, None);
        tx.send(("tiny.mov".into(), Ok(("tiny".into(), Some(0.04)))))
            .unwrap();
        drop(tx);
        q.poll_metadata();
        q.edit_trim(1, Trim::Out(1.0));
        assert_eq!(q.items[1].trim_out_sec, Some(0.04));
        assert!(q.ready());
    }

    #[test]
    fn batch_trim_uses_each_end_and_leaves_finished_or_unknown_items_alone() {
        let (mut q, _tx) = fixture();
        q.add(
            ["a.mov", "b.mov", "c.mov", "d.mov"]
                .map(PathBuf::from)
                .into(),
        );
        for (item, duration) in q
            .items
            .iter_mut()
            .zip([Some(10.), Some(4.), Some(9.), None])
        {
            item.source_duration_sec = duration;
            item.source_info = Some("fixture".into());
        }
        q.items[2].state = State::Cancelled;
        q.edit_all(Trim::Out(-1.));
        q.edit_all(Trim::In(5.));
        assert_eq!(q.items[0].trim_out_sec, Some(9.));
        assert_eq!(q.items[0].trim_in_sec, 5.);
        assert_eq!(q.items[1].trim_out_sec, Some(3.));
        assert_eq!(q.items[1].trim_in_sec, 2.9);
        for item in &q.items[2..] {
            assert_eq!(item.trim_out_sec, None);
            assert_eq!(item.trim_in_sec, 0.);
        }
        q.edit_all(Trim::Reset);
        assert!(
            q.items
                .iter()
                .all(|i| i.trim_in_sec == 0. && i.trim_out_sec.is_none())
        );
    }

    #[test]
    fn queued_issues_follow_the_ui_language_and_visible_pad_addresses() {
        let label = crate::msg::conversion::FINISH_TAKE_AND_EJECT_BEFORE_TRIM;
        let error = QueueError::AtPad((STAGE_LAYERS[2], DECK_COLUMNS), label);
        for english in [false, true] {
            let text = crate::msg::get(english, label);
            assert_eq!(error.text(english), format!("L3 D2/01 · {text}"));
            assert_eq!(QueueError::Message(label).text(english), text);
        }
        let raw = QueueError::External("🔊".repeat(400));
        assert_eq!(raw.text(false), raw.text(true));
        assert_eq!(raw.text(true).chars().count(), 320);
    }

    #[test]
    fn cancellation_does_not_hide_an_error_or_count_previous_attempts() {
        assert_eq!(progress_percent(0.999), 99);
        assert_eq!(progress_percent(1.0), 100);
        for (error, failed, cancelled) in [("publish failed", 1, 0), ("cancelled", 0, 1)] {
            let (mut q, _probe) = fixture();
            q.add(["previous.mov", "a.mov", "b.mov"].map(PathBuf::from).into());
            q.profiles = Some(Ok(vec![Profile::Hap]));
            for item in &mut q.items {
                item.source_info = Some("fixture".into());
            }
            q.items[0].state = State::Cancelled;
            q.begin_batch();
            let (tx, result) = mpsc::sync_channel(1);
            q.items[1].state = State::Working;
            q.worker = Some(Worker {
                cancel: Arc::new(AtomicBool::new(false)),
                progress: Arc::new(Mutex::new(Progress::default())),
                index: 1,
                result,
                targets: Vec::new(),
            });
            assert_eq!(q.badge(), "1 / 2");
            q.cancel();
            tx.send(Err(QueueError::External(error.into()))).unwrap();
            assert_eq!(q.poll(&mut StudioWorkspace::new()), None);
            assert_eq!(
                q.summary(),
                BatchSummary {
                    done: 0,
                    failed,
                    cancelled,
                    queued: 1
                }
            );
        }
    }

    fn trim_queue(ws: &StudioWorkspace) -> ConversionQueue {
        let (mut q, tx) = fixture();
        q.profiles = Some(Ok(vec![Profile::Hap]));
        q.in_place = true;
        assert!(q.add_selected(ws, ClipSource::current(ws).unwrap()));
        q.items[0].probing = true;
        tx.send((q.items[0].source.clone(), Ok(("Hap".into(), Some(10.)))))
            .unwrap();
        q.poll_metadata();
        q.begin_batch();
        assert!(q.pending_trim_update());
        q
    }

    // Complete a simulated render without launching the encoder. A successful
    // copy has no backup and must not touch any source references.
    fn finish_job(q: &mut ConversionQueue, ws: &StudioWorkspace, status: Result<bool, &str>) {
        let item = &mut q.items[0];
        let targets = replacement_targets(ws, item).unwrap();
        let (tx, result) = mpsc::sync_channel(1);
        let output = status
            .map(|replace| Published {
                meta: MediaMetadata {
                    path: item.source.to_string_lossy().into_owned(),
                    codec: "HAP".into(),
                    width: 320,
                    height: 180,
                    fps: 25.,
                    duration_sec: item.trim_out_sec.unwrap() - item.trim_in_sec,
                    is_animated: true,
                },
                backup: replace.then(|| "source.mov.voidcast.bak".into()),
            })
            .map_err(|error| QueueError::External(error.to_owned()));
        item.state = State::Working;
        q.worker = Some(Worker {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(Progress::default())),
            index: 0,
            result,
            targets,
        });
        tx.send(output).unwrap();
    }

    fn ready_queue() -> ConversionQueue {
        let (mut q, _tx) = fixture();
        q.profiles = Some(Ok(vec![Profile::Hap]));
        assert_eq!(q.add(vec!["clip.mov".into()]), 1);
        q.items[0].source_info = Some("Hap".into());
        q.items[0].source_duration_sec = Some(10.);
        assert!(q.ready());
        q
    }

    #[test]
    fn export_defaults_to_copies_and_replacement_needs_a_current_review() {
        let mut copy = ready_queue();
        assert!(!copy.in_place);
        assert_ne!(copy.items[0].planned, copy.items[0].source);
        copy.request_batch(7);
        assert!(copy.running() && copy.review.is_none());

        let mut q = ready_queue();
        q.in_place = true;
        q.request_batch(7);
        let consent = q.pending_review(7).unwrap();
        assert_eq!(consent.files, 1);
        assert!(!q.running());
        q.confirm_batch(8, consent);
        assert!(!q.running());
        q.edit_trim(0, Trim::In(1.));
        q.confirm_batch(7, consent);
        assert!(!q.running() && q.review.is_none());
        q.request_batch(7);
        q.review.as_mut().unwrap().at -= Duration::from_secs(13);
        let expired = q.review.unwrap();
        q.confirm_batch(7, expired);
        assert!(!q.running());
        q.request_batch(7);
        let current = q.pending_review(7).unwrap();
        q.confirm_batch(7, current);
        assert!(q.running() && q.review.is_none());
    }

    #[test]
    fn replacing_a_queued_source_revokes_review_and_full_length_pad_assignment() {
        let mut ws = selected_fixture();
        ws.arena.clip_in_norm = 0.;
        ws.arena.clip_out_norm = 1.;
        let (mut q, _tx) = fixture();
        q.profiles = Some(Ok(vec![Profile::Hap]));
        q.in_place = true;
        assert!(q.add_selected(&ws, ClipSource::current(&ws).unwrap()));
        q.items[0].source_info = Some("Hap".into());
        q.request_batch(7);
        let pending = q.pending_review(7).unwrap();
        assert!(replacement_targets(&ws, &q.items[0]).is_ok());
        assert!(replacement_targets(&selected_fixture(), &q.items[0]).is_err());
        q.clear();
        assert!(!q.in_place);
        q.in_place = true;
        q.add(vec!["other.mov".into()]);
        q.items[0].source_info = Some("Hap".into());
        q.confirm_batch(7, pending);
        assert!(!q.running() && q.review.is_none());
    }

    #[test]
    fn only_a_verified_replacement_retimes_the_matching_clipboard_snapshot() {
        for status in [Ok(true), Ok(false), Err("cancelled"), Err("failed")] {
            let mut ws = selected_fixture();
            ws.arena.clip_cues = [Some(0.1), Some(0.5), None, None, None, None];
            let mut clipboard = placement::PadClipboard::default();
            clipboard.copy(&ws, None).unwrap();
            let mut q = trim_queue(&ws);
            finish_job(&mut q, &ws, status);
            q.poll_desk(&mut ws, &mut clipboard);
            assert!(!q.running() && !q.in_place);
            assert!(ws.select_empty_pad(1, 8));
            let key = clipboard.paste(&mut ws, None).unwrap();
            let t = ws.clip_transport(key).unwrap();
            if status == Ok(true) {
                assert_eq!((t.in_norm, t.out_norm, t.duration), (0., 1., 5.));
                assert_eq!((t.cues[0], t.cues[1]), (None, Some(0.5)));
                assert_eq!(ws.clip_matrix.slot(1, 8).unwrap().media_dims, Some((320, 180)));
            } else {
                assert_eq!((t.in_norm, t.out_norm), (0.25, 0.75));
                assert_eq!((t.cues[0], t.cues[1]), (Some(0.1), Some(0.5)));
            }
        }
    }

    #[test]
    fn a_removed_copied_interval_is_not_replaced_with_an_unrelated_slice() {
        for path in ["selected.mov", "other.mov"] {
            let mut ws = selected_fixture();
            let mut clipboard = placement::PadClipboard::default();
            ws.assign_slot_media(1, 8, path.into(), "copy".into(), "Hap".into(), (1, 1))
                .unwrap();
            assert!(ws.set_clip_trim(0., 0.1));
            clipboard.copy(&ws, None).unwrap();
            ws.clear_slot(1, 8).unwrap();
            ws.select_clip_for_preview(0, 2).unwrap();
            let mut q = trim_queue(&ws);
            finish_job(&mut q, &ws, Ok(true));
            q.poll_desk(&mut ws, &mut clipboard);
            assert_eq!(clipboard.available_in(&ws), path == "other.mov");
        }
    }

    #[test]
    fn in_place_cut_retimes_both_decks_and_round_trips_without_second_trim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.mov");
        std::fs::write(&path, []).unwrap();
        let mut ws = StudioWorkspace::new();
        let assign = |ws: &mut StudioWorkspace, col| {
            ws.assign_slot_media(
                0,
                col,
                path.to_str().unwrap().into(),
                "clip".into(),
                "H264".into(),
                (1, 1),
            )
            .unwrap();
        };
        assign(&mut ws, 10);
        assert!(ws.set_clip_trim(0.3, 0.9));
        ws.arena.clip_cues = [None, Some(0.8), Some(0.9), None, None, None];
        ws.arena.clip_speed = 2.;
        assign(&mut ws, 2);
        assert!(ws.set_clip_trim(0.2, 0.8));
        ws.arena.clip_opacity = 0.7;
        let mut q = trim_queue(&ws);
        finish_job(&mut q, &ws, Ok(true));
        // Uncommitted inspector changes and a seek during encoding are not
        // a source replacement. Apply the cut to the latest controls.
        ws.arena.clip_cues = [Some(0.), Some(0.5), None, None, None, None];
        ws.seek_selected_clip(0.5);
        let generation = ws.clip_transport((0, 2)).unwrap().generation;
        assert_eq!(q.poll(&mut ws), Some(0));
        assert!(q.pending_trim_update());
        let mut cleared = Vec::new();
        refresh_replaced_slots(
            &mut ws,
            &mut q.deferred_reloads,
            &mut q.trim_report,
            |l, c| cleared.push((l, c)),
        );
        assert_eq!(cleared, [(0, 2), (0, 10)]);
        assert!(!q.pending_trim_update());
        assert_eq!((q.trim_report.updated, q.trim_report.removed), (2, 2));
        assert_eq!(ws.arena.selected_clip, Some((0, 2)));
        assert_eq!(ws.arena.clip_duration_sec, 6.);
        assert_eq!(ws.arena.clip_playhead, 0.5);
        assert_eq!(ws.arena.active_cue, 1);
        assert_ne!(ws.clip_transport((0, 2)).unwrap().generation, generation);
        let check = |ws: &StudioWorkspace| {
            let a = ws.clip_transport((0, 2)).unwrap();
            let b = ws.clip_transport((0, 10)).unwrap();
            assert_eq!((a.in_norm, a.out_norm, a.opacity), (0., 1., 0.7));
            assert_eq!(a.cues, [None, Some(0.5), None, None, None, None]);
            assert_eq!((b.in_norm, b.out_norm, b.speed), (1. / 6., 1., 2.));
            assert_eq!(b.cues, [None, Some(1.), None, None, None, None]);
        };
        check(&ws);
        ws.select_clip_for_preview(0, 10).unwrap();
        check(&ws);
        let saved = crate::show_file::save(&ws, &dir.path().join("cut.voidshow"), None).unwrap();
        let mut restored = StudioWorkspace::new();
        saved.apply(&mut restored, true).unwrap();
        check(&restored);
    }

    #[test]
    fn in_place_preflight_refuses_live_take_or_too_little_shared_media() {
        for (start, end) in [(0., 0.1), (0.21, 0.26)] {
            let mut ws = selected_fixture();
            let mut q = trim_queue(&ws);
            ws.assign_slot_media(
                3,
                10,
                "selected.mov".into(),
                "other".into(),
                "Hap".into(),
                (1, 1),
            )
            .unwrap();
            assert!(ws.set_clip_trim(start, end));
            let before = ws.clip_matrix.slots.clone();
            assert!(replacement_targets(&ws, &q.items[0]).is_err());
            q.start_next(&ws);
            assert!(q.worker.is_none());
            assert!(matches!(q.items[0].state, State::Failed(_)));
            assert_eq!(ws.clip_matrix.slots, before);
        }
        let mut ws = selected_fixture();
        let q = trim_queue(&ws);
        ws.arena.take_active = true;
        ws.arena.take_target = Some((0, 2));
        assert!(replacement_targets(&ws, &q.items[0]).is_err());
        ws.cancel_take();
        ws.trigger_clip_live(0, 2).unwrap();
        assert!(replacement_targets(&ws, &q.items[0]).is_err());
    }

    #[test]
    fn queued_inspector_cut_follows_assignment_not_selection_or_new_show() {
        let mut ws = selected_fixture();
        let mut q = trim_queue(&ws);
        ws.select_clip_for_preview(1, 4).unwrap();
        assert!(replacement_targets(&ws, &q.items[0]).is_ok());
        assert!(replacement_targets(&selected_fixture(), &q.items[0]).is_err());
        q.items[0].source_duration_sec = None;
        assert!(replacement_targets(&ws, &q.items[0]).is_err());
    }

    #[test]
    fn late_go_defers_retiming_until_eject_and_stale_assignments_are_ignored() {
        for replace_slot in [false, true] {
            let mut ws = selected_fixture();
            let mut q = trim_queue(&ws);
            finish_job(&mut q, &ws, Ok(true));
            ws.trigger_clip_live(0, 2).unwrap();
            let old = ws.clip_transport((0, 2)).unwrap();
            assert_eq!(q.poll(&mut ws), Some(0));
            refresh_replaced_slots(
                &mut ws,
                &mut q.deferred_reloads,
                &mut q.trim_report,
                |_, _| panic!("live reload"),
            );
            assert!(q.pending_trim_update());
            assert_eq!(ws.clip_transport((0, 2)).unwrap(), old);
            ws.eject_arena_layer(0);
            if replace_slot {
                ws.assign_slot_media(
                    0,
                    2,
                    "selected.mov".into(),
                    "new".into(),
                    "HAP".into(),
                    (1, 1),
                )
                .unwrap();
                assert!(ws.set_clip_trim(0.3, 0.6));
            }
            let mut cleared = Vec::new();
            refresh_replaced_slots(
                &mut ws,
                &mut q.deferred_reloads,
                &mut q.trim_report,
                |l, c| cleared.push((l, c)),
            );
            assert!(!q.pending_trim_update());
            let t = ws.clip_transport((0, 2)).unwrap();
            if replace_slot {
                assert!(cleared.is_empty());
                assert_eq!((t.in_norm, t.out_norm), (0.3, 0.6));
            } else {
                assert_eq!(cleared, [(0, 2)]);
                assert_eq!((t.in_norm, t.out_norm, t.beat_loopr), (0., 1., Some(1)));
            }
        }
    }

    #[test]
    fn no_publication_copy_or_another_show_never_retimes_source_references() {
        for status in [Err("cancelled"), Err("failed"), Ok(false), Ok(true)] {
            let mut ws = selected_fixture();
            let mut q = trim_queue(&ws);
            finish_job(&mut q, &ws, status);
            if status == Ok(true) {
                ws = selected_fixture(); // Same slot, source and controls, but a fresh assignment.
            }
            let before = ws.clip_matrix.slots.clone();
            let selected = ws.clip_transport((0, 2));
            assert_eq!(q.poll(&mut ws), (status == Ok(true)).then_some(0));
            assert_eq!(ws.clip_matrix.slots, before);
            assert_eq!(ws.clip_transport((0, 2)), selected);
            assert!(!q.pending_trim_update());
            assert!(q.deferred_reloads.is_empty());
        }
    }

    #[test]
    fn replacement_refreshes_all_references_but_defers_live_decoders() {
        let mut ws = StudioWorkspace::new();
        let source = Path::new("loop.mov");
        for col in [0, 1, 10] {
            ws.assign_slot_media(
                0,
                col,
                "loop.mov".into(),
                "demo".into(),
                "old".into(),
                (1, 1),
            )
            .unwrap();
        }
        ws.trigger_clip_live(0, 0).unwrap();
        let meta = MediaMetadata {
            path: "loop.mov".into(),
            codec: "Hap".into(),
            width: 320,
            height: 240,
            fps: 25.,
            duration_sec: 0.375,
            is_animated: true,
        };
        assert!(media_summary(&meta).0.contains("00:00.375"));
        let mut pending = vec![];
        let (mut q, _tx) = fixture();
        q.add(vec![source.into()]);
        let targets = replacement_targets(&ws, &q.items[0]).unwrap();
        track_replacement(&mut ws, &targets, None, &meta, &mut pending);
        let mut report = TrimReport::default();
        assert_eq!(
            ws.clip_matrix.slot(0, 10).unwrap().media_dims,
            Some((320, 240))
        );
        let mut cleared = vec![];
        refresh_replaced_slots(&mut ws, &mut pending, &mut report, |l, c| {
            cleared.push((l, c))
        });
        assert_eq!(cleared, [(0, 1), (0, 10)]);
        ws.trigger_clip_live(0, 1).unwrap();
        refresh_replaced_slots(&mut ws, &mut pending, &mut report, |l, c| {
            cleared.push((l, c))
        });
        assert_eq!(cleared.last(), Some(&(0, 0)));
        assert!(pending.is_empty());
    }

    #[test]
    #[ignore = "requires a video-capable ffmpeg and ffprobe in VOIDCAST_FFMPEG_DIR"]
    fn solid_color_folder_to_verified_in_place_batch() {
        let ffmpeg = PathBuf::from(std::env::var_os("VOIDCAST_FFMPEG_DIR").unwrap())
            .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX));
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        std::fs::create_dir(base.join("子目录")).unwrap();
        let source = base.join("a.mp4");
        let another = base.join("子目录/b.mp4");
        assert!(
            std::process::Command::new(ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=0x335577:size=64x48:rate=25:duration=1",
                    "-an",
                    "-c:v",
                    "libx264"
                ])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        std::fs::copy(&source, &another).unwrap();
        let original = std::fs::read(&source).unwrap();
        let old_backup = base.join("a.mp4.voidcast.bak");
        std::fs::write(&old_backup, b"keep").unwrap();
        let paths = conversion_sources(vec![base.to_owned()], PathChoice::SourceFolder);
        assert_eq!(
            paths,
            conversion_sources(vec![source.clone(), another.clone()], PathChoice::Files)
        );
        let mut q = ConversionQueue::default();
        q.options.profile = Profile::H264;
        q.options.audio = false;
        q.in_place = true;
        q.profiles = Some(convert::available_profiles());
        assert_eq!(q.add(paths), 2);
        let start = std::time::Instant::now();
        while q.metadata_pending() {
            q.poll_metadata();
            assert!(start.elapsed().as_secs() < 30);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(q.ready());
        for item in &q.items {
            assert_eq!(item.source_duration_sec, Some(1.0));
            assert!(
                item.source_info
                    .as_ref()
                    .unwrap()
                    .contains("64×48 · 25.00 fps")
            );
        }
        q.edit_all(Trim::In(0.2));
        q.edit_all(Trim::Out(-0.2));
        q.begin_batch();
        let mut refreshed = Vec::new();
        let mut ws = StudioWorkspace::new();
        while q.running() {
            refreshed.extend(q.poll(&mut ws));
            assert!(start.elapsed().as_secs() < 60);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(refreshed, [0, 1]);
        assert_eq!(q.summary().done, 2);
        assert_eq!(std::fs::read(&old_backup).unwrap(), b"keep");
        for (item, expected) in q.items.iter().zip([
            base.join("a.mp4.voidcast.bak.1"),
            base.join("子目录/b.mp4.voidcast.bak"),
        ]) {
            let State::Done(output) = &item.state else {
                panic!("failed export")
            };
            assert_eq!(output.backup.as_ref(), Some(&expected));
            assert_eq!(std::fs::read(expected).unwrap(), original);
            assert!((output.meta.duration_sec - 0.6).abs() < 0.05);
        }
    }
}
