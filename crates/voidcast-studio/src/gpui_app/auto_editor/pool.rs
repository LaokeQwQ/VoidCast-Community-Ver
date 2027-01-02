//! Ranked private folder. Only an explicit local folder choice can start
//! sampling. The worker owns descriptors and pixels, never a live device.
use super::*;
use crate::autoshow::Preferences as Hints;
use crate::smart_assist::{materials::material_id, AssetProfile};
use recommendations::FolderHints;
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
};

mod sample;

const LIMIT: usize = 18;
const BUDGET: Duration = Duration::from_secs(12);
static BUSY: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

struct Clip {
    path: PathBuf,
    id: u64,
    profile: AssetProfile,
}

impl Clip {
    fn score(&self, history: &FolderHints, style: Style, bpm: f32) -> f32 {
        let (feedback, affinity) = history.get(&self.id).map_or((None, 0.), |v| (v.0, v.1));
        Hints::folder_score(&self.profile, feedback, affinity, style, bpm)
    }
}

fn sort(clips: &mut [Clip], history: &FolderHints, style: Style, bpm: f32) {
    // Ties are not traversal order. One long lexicographic family of files
    // shouldn't take all the available probes or the entire page.
    clips.sort_by_cached_key(|clip| {
        let score = clip.score(history, style, bpm);
        (std::cmp::Reverse((score * 10_000.).round() as i32), clip.id)
    });
}

pub(super) struct Folder {
    clips: Vec<Clip>,
    count: usize,
    partial: bool,
}

impl Folder {
    pub(super) fn describe(&self, en: bool, name: &str, excluded: Option<u64>) -> String {
        let label = |key| crate::msg::get(en, key);
        let usable = self.clips.iter().filter(|c| Some(c.id) != excluded).count();
        if usable == 0 {
            return label(m::POOL_EMPTY).to_owned();
        }
        let partial = if self.partial {
            label(m::POOL_PARTIAL)
        } else {
            ""
        };
        format!(
            "{} {}{}   ·   {} {usable}   ·   {} {}   ·   {name}",
            label(m::POOL_FOUND),
            self.count,
            partial,
            label(m::POOL_VERIFIED),
            label(m::POOL_PLAN),
            usable.min(VISIBLE_COLS)
        )
    }

    pub(super) fn install(
        &self,
        ws: &mut StudioWorkspace,
        prefs: &mut Hints,
        history: &FolderHints,
        style: Style,
        bpm: f32,
        english: bool,
        excluded: Option<u64>,
    ) -> Result<(), String> {
        // Re-rank for the current tempo, style and opt-in preferences. The
        // operator may change any of them after the folder was scanned.
        let mut selected: Vec<_> = self
            .clips
            .iter()
            .filter(|c| Some(c.id) != excluded)
            .collect();
        selected.sort_by(|a, b| {
            b.score(history, style, bpm)
                .total_cmp(&a.score(history, style, bpm))
                .then_with(|| a.id.cmp(&b.id))
        });
        if selected.is_empty() {
            return Err(crate::msg::get(english, m::POOL_EMPTY).to_owned());
        }
        selected.truncate(VISIBLE_COLS);
        let batch = MediaBatch {
            paths: selected.iter().map(|c| c.path.clone()).collect(),
            total: self.count,
        };
        let columns = super::make::file_page(ws, &batch, english)?;
        for (clip, col) in selected.iter().zip(columns.clone()) {
            let layer = STAGE_LAYERS
                .into_iter()
                .find(|&layer| {
                    ws.clip_matrix.slot(layer, col).is_some_and(|slot| {
                        material_id(slot.media_path.as_deref(), None) == Some(clip.id)
                    })
                })
                .ok_or_else(|| crate::msg::get(english, m::AUTO_NO_CLIPS).to_owned())?;
            let (feedback, affinity) = history.get(&clip.id).map_or((None, 0.), |v| (v.0, v.1));
            prefs.include(layer, col, &clip.profile, feedback, affinity);
        }
        prefs.columns = Some(columns);
        Ok(())
    }
}

pub(super) fn usage(show: &AutoShow, added: &[(u16, u16)], english: bool) -> (u64, String) {
    let mut used = HashSet::new();
    for cue in show.cues() {
        for (i, &col) in cue.columns.iter().enumerate() {
            if let Some(col) = col.filter(|_| cue.opacity[i] > 0.) {
                let key = (STAGE_LAYERS[i], col);
                if added.contains(&key) {
                    used.insert(key);
                }
            }
        }
    }
    (
        show.revision(),
        format!(
            "{} {}   ·   {} {}",
            crate::msg::get(english, m::POOL_ADDED),
            added.len(),
            crate::msg::get(english, m::POOL_USED),
            used.len()
        ),
    )
}

pub(super) struct Scan {
    name: String,
    started: Instant,
    cancel: Arc<AtomicBool>,
    checked: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    result: mpsc::Receiver<Folder>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        // In particular: reset_show_transients, Esc, an On-Air hold, and
        // direct drawer changes must not block while the decoder exits.
        self.cancel.store(true, Ordering::Release);
    }
}

impl Scan {
    pub(super) fn progress(&self) -> String {
        let total = self.total.load(Ordering::Acquire);
        if total == 0 {
            String::new()
        } else {
            format!("  {} / {}", self.checked.load(Ordering::Acquire), total)
        }
    }

    fn start(
        path: PathBuf,
        name: String,
        history: FolderHints,
        style: Style,
        bpm: f32,
        excluded: Option<u64>,
    ) -> Option<Self> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return None;
        }
        let permit = Permit;
        let (sender, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let checked = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        let started = Instant::now();
        let job = Self {
            name,
            started,
            cancel: cancel.clone(),
            checked: checked.clone(),
            total: total.clone(),
            result,
        };
        std::thread::Builder::new()
            .name("vj-folder-sample".into())
            .spawn(move || {
                let _permit = permit;
                let stop = || cancel.load(Ordering::Acquire) || started.elapsed() >= BUDGET;
                let (mut candidates, limited) = sample::collect(&path, &history, &stop);
                candidates.retain(|clip| Some(clip.id) != excluded);
                sort(&mut candidates, &history, style, bpm);
                let count = candidates.len();
                let mut folder = Folder {
                    clips: Vec::new(),
                    count,
                    partial: limited || count > LIMIT,
                };
                total.store(count.min(LIMIT), Ordering::Release);
                for mut clip in candidates.into_iter().take(LIMIT) {
                    if stop() {
                        folder.partial = true;
                        break;
                    }
                    if sample::measure(&mut clip, &cancel) && !cancel.load(Ordering::Acquire) {
                        folder.clips.push(clip);
                    }
                    checked.fetch_add(1, Ordering::Release);
                }
                if !cancel.load(Ordering::Acquire) {
                    let _ = sender.try_send(folder);
                }
            })
            .ok()?;
        Some(job)
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn cancel_auto_folder(&mut self) -> bool {
        if matches!(
            &self.auto_editor.job,
            Some(Job::Picking(_, true) | Job::Folder(_))
        ) {
            self.auto_editor.abandon();
            true
        } else {
            false
        }
    }

    pub(super) fn auto_pool_safe(&self) -> bool {
        self.auto_here()
            && self.auto_editor.building(&self.workspace)
            && !self.has_outputs()
            && !self.on_air_hold.in_progress()
            && !self.auto_live()
            && !self.auto_previewing()
            && !self.auto_live_armed()
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && !self.workspace.arena.take_active
            && !self.workspace.arena.take_returning
            && self.workspace.arena.take_target.is_none()
            && !self.launch.pending()
            && !self.emergency_cut_latched
            && !self.selecting()
            && self.gpu.live_input_layer().is_none()
            && self.midi_routing() == MidiRouting::Perform
    }

    pub(super) fn start_auto_folder(&mut self, path: PathBuf, name: String) {
        self.auto_editor.folder = None;
        self.auto_editor.pool = Pool::Folder;
        if !self.auto_pool_safe() {
            self.auto_editor.error = Some(self.tr(m::POOL_LOCKED).into());
            return;
        }
        let style = self.auto_editor.style();
        let bpm = self
            .auto_editor
            .measured_grid()
            .map(|s| s.bpm)
            .or_else(|| self.auto_editor.fixed.map(|f| f32::from(f.0)))
            .unwrap_or_else(|| style.bpm());
        if let Some(scan) = Scan::start(
            path,
            name,
            self.auto_folder_hints(),
            style,
            bpm,
            self.auto_editor.song_id(),
        ) {
            self.auto_editor.job = Some(Job::Folder(scan));
        } else {
            self.auto_editor.error = Some(self.tr(m::POOL_BUSY).into());
        }
    }

    pub(super) fn poll_auto_folder(&mut self) {
        if !self.auto_pool_safe() {
            self.auto_editor.abandon();
            self.auto_editor.error = Some(self.tr(m::POOL_LOCKED).into());
            return;
        }
        let Some(Job::Folder(scan)) = &self.auto_editor.job else {
            return;
        };
        let result = match scan.result.try_recv() {
            Ok(folder) if !folder.clips.is_empty() => Ok((scan.name.clone(), folder)),
            Err(mpsc::TryRecvError::Empty)
                if scan.started.elapsed() < BUDGET + Duration::from_secs(1) =>
            {
                return
            }
            Err(mpsc::TryRecvError::Empty) => Err(m::POOL_TIMEOUT),
            _ => Err(m::POOL_EMPTY),
        };
        self.auto_editor.abandon();
        match result {
            Ok(pair) => self.auto_editor.folder = Some(pair),
            Err(key) => self.auto_editor.error = Some(self.tr(key).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_folder_scan_stops_the_worker_without_a_join() {
        let cancel = Arc::new(AtomicBool::new(false));
        let (_sender, result) = mpsc::sync_channel(1);
        let mut state = Editor::default();
        state.job = Some(Job::Folder(Scan {
            name: String::new(),
            started: Instant::now(),
            cancel: cancel.clone(),
            checked: Arc::new(AtomicUsize::new(0)),
            total: Arc::new(AtomicUsize::new(0)),
            result,
        }));
        state.abandon();
        assert!(cancel.load(Ordering::Acquire));
        assert!(state.job.is_none());
    }
}
