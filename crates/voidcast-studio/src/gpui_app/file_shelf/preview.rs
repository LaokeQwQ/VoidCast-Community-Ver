//! Only cells that actually painted can request artwork. UniformList also
//! builds item zero to measure it; that pass must never schedule a decode.
use super::*;
use monitors::Sample;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;

// 72 × 256 × 144 × 4 bytes = 10.125 MiB, plus one small hover frame.
// Cache failures too: one unreadable file must not monopolize the worker.
const LIMIT: usize = 72;
const SETTLE: Duration = Duration::from_millis(125);
const DWELL: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Visible {
    indices: Vec<usize>,
    motion: Option<usize>,
}

#[derive(Default)]
struct Posters(VecDeque<(usize, Option<Arc<RenderImage>>)>);

impl Posters {
    fn next(&self, visible: &Visible) -> Option<usize> {
        visible
            .motion
            .into_iter()
            .chain(visible.indices.iter().copied())
            .find(|idx| !self.0.iter().any(|(i, _)| i == idx))
    }

    fn remember(
        &mut self,
        idx: usize,
        frame: Option<Arc<RenderImage>>,
        visible: &Visible,
    ) -> Option<Arc<RenderImage>> {
        // Pin visible artwork, even when scrolling back to the oldest cell.
        let retired = if self.0.len() == LIMIT {
            let Some(pos) = self
                .0
                .iter()
                .position(|(old, _)| !visible.indices.contains(old))
            else {
                return frame;
            };
            self.0.remove(pos).and_then(|(_, image)| image)
        } else {
            None
        };
        self.0.push_back((idx, frame));
        retired
    }
}

struct Visit {
    idx: usize,
    since: Instant,
    started: bool,
    worker: Option<Sample>,
    frame: Option<Arc<RenderImage>>,
}

impl Visit {
    fn new(idx: usize, since: Instant) -> Self {
        Self {
            idx,
            since,
            started: false,
            worker: None,
            frame: None,
        }
    }

    fn ready(&self, now: Instant) -> bool {
        !self.started && now.saturating_duration_since(self.since) >= DWELL
    }
}

#[derive(Default)]
pub(super) struct Preview {
    painted: Rc<RefCell<Visible>>,
    visible: Visible,
    settled: Option<Instant>,
    posters: Posters,
    pending: Option<(usize, Sample)>,
    visit: Option<Visit>,
    purge: bool,
}

impl Preview {
    // The source index survives filtering but not a refresh of the directory.
    // GPU atlas retirement needs a Window, so defer that part to the next tick.
    pub(super) fn invalidate(&mut self, listing_changed: bool) {
        self.purge |= listing_changed;
        self.painted.take();
        self.pending = None;
        if let Some(visit) = &mut self.visit {
            visit.worker = None;
        }
    }

    pub(super) fn frame(&self, idx: usize) -> Option<Arc<RenderImage>> {
        self.visit
            .as_ref()
            .filter(|v| v.idx == idx)
            .and_then(|v| v.frame.clone())
            .or_else(|| self.posters.0.iter().find(|(i, _)| *i == idx)?.1.clone())
    }

    pub(super) fn playing(&self, idx: usize) -> bool {
        self.visit
            .as_ref()
            .is_some_and(|v| v.idx == idx && v.frame.is_some())
    }

    pub(super) fn watch(&self, idx: usize, motion: bool) -> impl IntoElement {
        let painted = self.painted.clone();
        gpui::canvas(
            move |bounds, window, _| {
                let clipped = bounds.intersect(&window.content_mask().bounds);
                let hit = (motion && clipped.contains(&window.mouse_position())).then(|| {
                    window
                        .insert_hitbox(clipped, gpui::HitboxBehavior::Normal)
                        .id
                });
                (!clipped.is_empty(), hit)
            },
            move |_, (visible, hit), window, _| {
                if visible {
                    let mut paint = painted.borrow_mut();
                    let hovered = hit.is_some_and(|id| id.is_hovered(window));
                    if paint.indices.len() < LIMIT {
                        paint.indices.push(idx);
                    } else if hovered {
                        // A very tall operator display can show more cells
                        // than the cache budget. Always admit the pointer.
                        paint.indices[LIMIT - 1] = idx;
                    }
                    if hovered {
                        paint.motion = Some(idx);
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }

    // Consume a fresh set of painted cells every frame. Neither scrolling a
    // cell away under a stationary mouse nor hiding the dock fires on_hover.
    fn observe(&mut self, enabled: bool, animate: bool, now: Instant) -> Option<Arc<RenderImage>> {
        let mut next = self.painted.borrow_mut();
        if !enabled {
            next.indices.clear();
        }
        if !enabled || !animate {
            next.motion = None;
        }
        if self.visible.indices != next.indices {
            self.settled = Some(now + SETTLE);
        }
        std::mem::swap(&mut self.visible, &mut next);
        next.indices.clear();
        next.motion = None;
        if self
            .pending
            .as_ref()
            .is_some_and(|(idx, _)| !self.visible.indices.contains(idx))
        {
            self.pending = None;
        }
        if self.visit.as_ref().map(|v| v.idx) != self.visible.motion {
            let old = self.visit.take().and_then(|visit| visit.frame);
            self.visit = self.visible.motion.map(|idx| Visit::new(idx, now));
            return old;
        }
        None
    }

    pub(super) fn tick(
        &mut self,
        entries: &[FileEntry],
        enabled: bool,
        animate: bool,
        window: &mut Window,
    ) {
        let now = Instant::now();
        if std::mem::take(&mut self.purge) {
            for (_, image) in self.posters.0.drain(..) {
                if let Some(old) = image {
                    let _ = window.drop_image(old);
                }
            }
        }
        if let Some(old) = self.observe(enabled, animate, now) {
            let _ = window.drop_image(old);
        }
        if self.visible.indices.is_empty() {
            return;
        }

        // A hover takes precedence. The shared permit may still be held
        // while a cancelled thumbnail is being reaped; retry on the next tick.
        if let Some(visit) = &mut self.visit {
            if visit.ready(now) {
                self.pending = None;
                if Sample::busy() {
                    return;
                }
                visit.started = true;
                if let Some(path) = entries.get(visit.idx).and_then(|e| e.path.to_str()) {
                    visit.worker = Sample::start(path, (0., 1.));
                    return;
                }
            }
            if let Some(worker) = &visit.worker {
                let old = match worker.poll() {
                    Ok(frame) => visit.frame.replace(frame),
                    Err(TryRecvError::Disconnected) => {
                        visit.worker = None;
                        visit.frame.take()
                    }
                    Err(TryRecvError::Empty) => None,
                };
                if let Some(old) = old {
                    let _ = window.drop_image(old);
                }
                return;
            }
        }

        if let Some((idx, worker)) = &self.pending {
            let result = match worker.poll() {
                Ok(frame) => Some(frame),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            };
            if let Some(old) = self.posters.remember(*idx, result, &self.visible) {
                let _ = window.drop_image(old);
            }
            self.pending = None;
        }
        if self.settled.is_none_or(|t| now < t) || Sample::busy() {
            return;
        }
        let Some(idx) = self.posters.next(&self.visible) else {
            return;
        };
        if let Some(entry) = entries.get(idx) {
            self.pending = Sample::poster(&entry.path).map(|job| (idx, job));
            if self.pending.is_none() {
                self.settled = Some(now + DWELL);
            }
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn tick_file_preview(&mut self, window: &mut Window, cx: &Context<Self>) {
        let arena = &self.workspace.arena;
        let enabled = arena.browser_tab == ArenaBrowserTab::Files
            && !self.shelf.loading()
            && window.is_window_active()
            && !cx.has_active_drag()
            && self.media_grid_ready()
            && self.surface_hints()
            && !self.board_open()
            && !self.hover_preview.sampling_or_pressed()
            && !self.has_outputs()
            && !self.workspace.tally.on_air
            && !self.workspace.tally.structural_locked
            && !arena.take_active
            && arena.take_target.is_none()
            && !arena.blackout
            && !arena.freeze_hold
            && !self.gpu.waiting_for_scene()
            && !self.gpu.holding_for_media_failure()
            && !self.gpu.program_fault();
        self.shelf.preview.tick(
            self.file_browser.entries(),
            enabled,
            self.prefs.hover_preview && window.is_window_hovered(),
            window,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hover(preview: &mut Preview, idx: usize, now: Instant) {
        *preview.painted.borrow_mut() = Visible {
            indices: vec![idx],
            motion: Some(idx),
        };
        let _ = preview.observe(true, true, now);
    }

    #[test]
    fn one_second_per_visible_visit_and_never_behind_a_hidden_or_live_surface() {
        let now = Instant::now();
        let mut preview = Preview::default();
        hover(&mut preview, 2, now);
        hover(&mut preview, 2, now + Duration::from_millis(999));
        let v = preview.visit.as_mut().unwrap();
        assert!(!v.ready(now + Duration::from_millis(999)));
        assert!(v.ready(now + DWELL));
        v.started = true;
        assert!(!v.ready(now + DWELL * 4));
        hover(&mut preview, 3, now + DWELL * 5);
        assert!(!preview.visit.as_ref().unwrap().ready(now + DWELL * 5));
        let _ = preview.observe(true, true, now + DWELL * 6);
        assert!(preview.visit.is_none());
        for (enabled, animate) in [(true, false), (false, true)] {
            hover(&mut preview, 2, now);
            *preview.painted.borrow_mut() = Visible {
                indices: vec![2],
                motion: Some(2),
            };
            let _ = preview.observe(enabled, animate, now + DWELL);
            assert!(preview.visit.is_none());
            assert_eq!(preview.visible.indices.is_empty(), !enabled);
        }
    }

    #[test]
    fn settled_cells_only_and_stale_indices_cannot_survive_a_rescan() {
        let mut preview = Preview::default();
        let now = Instant::now();
        hover(&mut preview, 42, now);
        assert_eq!(preview.settled, Some(now + SETTLE));
        hover(&mut preview, 42, now + SETTLE);
        assert_eq!(preview.settled, Some(now + SETTLE));
        hover(&mut preview, 99, now + SETTLE);
        assert_eq!(preview.settled, Some(now + SETTLE * 2));
        preview.invalidate(false);
        assert!(!preview.purge);
        preview.invalidate(true);
        preview.invalidate(false);
        let _ = preview.observe(true, true, now + DWELL);
        assert!(preview.purge);
        assert!(preview.visit.is_none());
        assert!(preview.visible.indices.is_empty());
    }

    #[test]
    fn bounded_cache_prioritizes_hover_and_pins_visible_entries_including_failures() {
        let visible = Visible {
            indices: vec![0, LIMIT, LIMIT + 1],
            motion: Some(LIMIT + 1),
        };
        let mut cache = Posters::default();
        for idx in 0..LIMIT {
            assert!(cache.remember(idx, None, &visible).is_none());
        }
        assert_eq!(cache.next(&visible), Some(LIMIT + 1));
        for idx in [LIMIT + 1, LIMIT] {
            assert!(cache.remember(idx, None, &visible).is_none());
            assert_eq!(cache.0.len(), LIMIT);
        }
        assert_eq!(cache.next(&visible), None);
        assert!(!cache.0.iter().any(|(idx, _)| *idx == 1));
    }
}
