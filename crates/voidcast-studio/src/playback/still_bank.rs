//! A user-requested, session-only snapshot of one page. This is not a
//! filesystem cache: a file can change on disk between two launches. Use
//! Refresh to replace the snapshot, or Clear to return to normal decoding.
//! Neither the Program nor Preview is triggered by warming or releasing it.
use super::{
    static_picture, still_decode, Key, MediaMetadata, Pixels, StudioWorkspace, DECK_COLUMNS,
    STAGE_LAYERS,
};
use crate::workspace::StudioMode;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{sync_channel, Receiver, TryRecvError},
    Arc, Weak,
};

const MAX_PICTURES: usize = 8;
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Status {
    pub loading: bool,
    pub pictures: usize,
    pub bytes: usize,
    pub page: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    Done { loaded: usize, requested: usize },
    Resized,
    Cancelled,
    Failed,
}

struct Request {
    path: String,
    slots: Vec<(Key, u64)>,
}

fn binding(ws: &StudioWorkspace, key: Key) -> Option<(&str, u64)> {
    let slot = ws.clip_matrix.slot(key.0, key.1)?;
    if !slot.has_media
        || slot.offline_path.is_some()
        || slot.effect_clip.is_some()
        || slot.lyrics.is_some()
        || slot.audio_input.is_some()
        || !ws.slot_role_compatible(key.0, key.1)
    {
        return None;
    }
    Some((slot.media_path.as_deref()?, slot.transport.media_epoch))
}

fn plan(ws: &StudioWorkspace) -> Vec<Request> {
    let start = ws.deck_start();
    let page = start..start + DECK_COLUMNS;
    let mut requests: Vec<Request> = Vec::new();
    // Prefer the selected picture. Never use the path alone as permission
    // to supply stale data to a pad added or reassigned later.
    let selected = ws
        .arena
        .selected_clip
        .filter(|k| page.contains(&k.1) && STAGE_LAYERS.contains(&k.0));
    for key in selected.into_iter().chain(
        page.flat_map(|col| STAGE_LAYERS.map(|layer| (layer, col)))
            .filter(|k| Some(*k) != selected),
    ) {
        let Some((file, epoch)) = binding(ws, key) else {
            continue;
        };
        if !static_picture(file) {
            continue;
        }
        if let Some(req) = requests.iter_mut().find(|r| r.path == file) {
            req.slots.push((key, epoch));
        } else {
            requests.push(Request {
                path: file.to_owned(),
                slots: vec![(key, epoch)],
            });
        }
    }
    requests
}

pub(super) struct Picture {
    pub meta: MediaMetadata,
    pub pixels: Pixels,
    pub thumb: Pixels,
    slots: Vec<(Key, u64)>,
}
impl Picture {
    fn bytes(&self) -> usize {
        self.pixels
            .2
            .capacity()
            .saturating_add(self.thumb.2.capacity())
    }

    fn valid(&self, ws: &StudioWorkspace, key: Key) -> bool {
        self.slots.iter().any(|&(k, epoch)| {
            k == key && binding(ws, key) == Some((self.meta.path.as_str(), epoch))
        })
    }
}

fn build(
    requests: Vec<Request>,
    width: u32,
    cancel: &AtomicBool,
    byte_limit: usize,
    decode: impl Fn(&str, u32, &AtomicBool) -> Option<(MediaMetadata, Pixels, Pixels)>,
) -> Vec<Picture> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for req in requests {
        if out.len() == MAX_PICTURES || used >= byte_limit || cancel.load(Ordering::Acquire) {
            break;
        }
        let Some((meta, pixels, thumb)) = decode(&req.path, width, cancel) else {
            continue;
        };
        if meta.is_animated || meta.path != req.path {
            continue;
        }
        let picture = Picture {
            meta,
            pixels,
            thumb,
            slots: req.slots,
        };
        let size = picture.bytes();
        if size <= byte_limit - used {
            used += size;
            out.push(picture)
        }
    }
    out
}

struct Loading {
    cancel: Arc<AtomicBool>,
    done: Receiver<Vec<Picture>>,
    requested: usize,
    invalidated: Vec<Key>,
}
impl Drop for Loading {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Bank {
    size: [u32; 2],
    page: usize,
    active: Vec<Picture>,
    loading: Option<Loading>,
    // Dropping a request cancels publication immediately. Its one in-flight
    // native image decoder must still return before another one can start.
    worker: Weak<AtomicBool>,
    notice: Option<Notice>,
}

impl Bank {
    pub(super) fn start(&mut self, ws: &StudioWorkspace) -> Result<usize, &'static str> {
        if ws.mode != StudioMode::Authoring {
            return Err("locked");
        }
        if self.loading.is_some() || self.worker.upgrade().is_some() {
            return Err("busy");
        }
        let requests = plan(ws);
        if requests.is_empty() {
            return Err("empty");
        }
        let size = ws.arena.program_size();
        let width = super::still_budget(size);
        let requested = requests.len();
        let (tx, done) = sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        std::thread::Builder::new()
            .name("still-preheat".into())
            .spawn(move || {
                let results = build(requests, width, &signal, MAX_BYTES, still_decode::decode);
                if !signal.load(Ordering::Acquire) {
                    let _ = tx.send(results);
                }
            })
            .map_err(|_| "thread")?;
        self.size = size;
        self.page = ws.arena.active_deck;
        self.worker = Arc::downgrade(&cancel);
        self.active.clear();
        self.notice = None;
        self.loading = Some(Loading {
            cancel,
            done,
            requested,
            invalidated: Vec::new(),
        });
        Ok(requested)
    }

    pub(super) fn status(&self) -> Status {
        Status {
            loading: self.loading.is_some(),
            pictures: self.active.len(),
            bytes: self.active.iter().map(Picture::bytes).sum(),
            page: self.page,
        }
    }
    pub(super) fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }
    pub(super) fn clear(&mut self) {
        self.active.clear();
        self.loading = None;
        self.notice = None;
    }
    pub(super) fn forget(&mut self, key: Key) {
        // A shared image is immutable; replacing a single pad cannot
        // invalidate the snapshot another pad is still relying on.
        self.active.retain_mut(|pic| {
            pic.slots.retain(|&(k, _)| k != key);
            !pic.slots.is_empty()
        });
        if let Some(load) = self.loading.as_mut() {
            if !load.invalidated.contains(&key) {
                load.invalidated.push(key)
            }
        }
    }

    pub(super) fn hit(&self, ws: &StudioWorkspace, key: Key) -> Option<&Picture> {
        if self.active.is_empty() || ws.arena.program_size() != self.size {
            return None;
        }
        self.active.iter().find(|pic| pic.valid(ws, key))
    }

    // Only for scheduler bookkeeping immediately after poll. Actual
    // launches always use hit(), including binding + size validation.
    pub(super) fn covers(&self, key: Key) -> bool {
        self.active
            .iter()
            .any(|pic| pic.slots.iter().any(|&(k, _)| k == key))
    }
    pub(super) fn poll(&mut self, ws: &StudioWorkspace, mut publish: impl FnMut(Key, &Picture)) {
        if self.loading.is_none() && self.active.is_empty() {
            return;
        }
        if self.size != ws.arena.program_size() {
            self.clear();
            self.notice = Some(Notice::Resized);
            return;
        }
        if let Some(work) = self.loading.as_ref() {
            if ws.mode != StudioMode::Authoring {
                self.clear();
                self.notice = Some(Notice::Cancelled);
                return;
            }
            let mut results = match work.done.try_recv() {
                Ok(results) => results,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.notice = Some(Notice::Failed);
                    return;
                }
            };
            for pic in &mut results {
                pic.slots.retain(|&(k, _)| !work.invalidated.contains(&k));
            }
            self.active = results;
        }
        // Re-check the fast in-memory assignment stamp, never stat a file on
        // the render thread. A new show, relink, reimport or parked pad is cold.
        self.active.retain_mut(|pic| {
            pic.slots
                .retain(|&(key, epoch)| binding(ws, key) == Some((pic.meta.path.as_str(), epoch)));
            !pic.slots.is_empty()
        });
        if let Some(work) = self.loading.take() {
            for pic in &self.active {
                for &(key, _) in &pic.slots {
                    publish(key, pic);
                }
            }
            self.notice = Some(Notice::Done {
                loaded: self.active.len(),
                requested: work.requested,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Playback;
    use super::*;

    fn assign(ws: &mut StudioWorkspace, key: Key, path: &str) {
        ws.assign_slot_media(
            key.0,
            key.1,
            path.into(),
            "picture".into(),
            "PNG".into(),
            (1, 1),
        )
        .unwrap()
    }
    fn sample(path: &str, _: u32, _: &AtomicBool) -> Option<(MediaMetadata, Pixels, Pixels)> {
        let mini = || (1, 1, Arc::new(vec![0, 84, 120, 196]));
        Some((
            MediaMetadata {
                path: path.into(),
                codec: "PNG".into(),
                width: 1,
                height: 1,
                fps: 0.,
                duration_sec: 0.,
                is_animated: false,
            },
            mini(),
            mini(),
        ))
    }
    fn seed(ws: &StudioWorkspace) -> Playback {
        let mut playback = Playback::default();
        // Starve all ordinary workers; a miss must not accidentally look warm.
        playback
            .streams
            .store(STAGE_LAYERS.len() + 1, Ordering::Release);
        playback.stills.active = build(plan(ws), 1280, &AtomicBool::new(false), MAX_BYTES, sample);
        playback.stills.size = ws.arena.program_size();
        playback
    }
    #[test]
    fn selected_picture_first_then_page_order_with_exact_path_deduplication() {
        let mut ws = StudioWorkspace::new();
        for col in 0..=DECK_COLUMNS {
            assign(&mut ws, (0, col), &format!("item-{col}.png"));
        }
        assign(&mut ws, (1, 0), "ignore.gif");
        assign(&mut ws, (1, 1), "item-2.png");
        let todo = plan(&ws);
        assert_eq!(todo.len(), usize::from(DECK_COLUMNS));
        assert_eq!(todo[0].path, "item-2.png");
        assert_eq!(todo[0].slots.len(), 2);
        assert_eq!(todo[1].path, "item-0.png");
        let p = seed(&ws);
        assert_eq!(p.still_status().pictures, MAX_PICTURES);
        assert!(!p.still_is_warm(&ws, (0, 9)));
        assert!(!p.still_is_warm(&ws, (1, 0)));
        assert!(p.still_is_warm(&ws, (0, 2)));
        ws.select_deck(1);
        assert_eq!(plan(&ws).len(), 1);
        assert!(p.still_is_warm(&ws, (1, 1)));
        assert!(!p.still_is_warm(&ws, (0, DECK_COLUMNS)));
    }

    #[test]
    fn warm_go_and_retrigger_relabel_shared_pixels_without_reopening_a_file() {
        let mut ws = StudioWorkspace::new();
        for col in 0..2 {
            assign(&mut ws, (0, col), "same.PNG");
        }
        let mut p = seed(&ws);
        let orig = p.stills.active[0].pixels.2.clone();
        let mut prior = None;
        for col in [0, 0, 1, 0] {
            let key = (0, col);
            ws.trigger_clip_live(key.0, key.1).unwrap();
            let changes = p.tick(&ws);
            assert!(changes.frames.contains(&key));
            assert!(changes.errors.is_empty());
            let generation = ws.clip_transport(key).unwrap().generation;
            assert!(p.frame_ready(key, generation));
            assert!(Arc::ptr_eq(&orig, &p.frame(key).unwrap().2));
            assert!(!p.jobs.contains_key(&key));
            if let Some((k, g)) = prior {
                assert!(!p.frame_ready(k, g));
            }
            prior = Some((key, generation));
        }
        assert_eq!(p.still_status().pictures, 1);
        p.release_warm_stills();
        assert!(!p.still_is_warm(&ws, (0, 0)));
        assert!(p.tick(&ws).frames.is_empty());
        assert!(Arc::ptr_eq(&orig, &p.frame((0, 0)).unwrap().2));
        ws.trigger_clip_live(0, 0).unwrap();
        p.tick(&ws);
        assert!(p.frame((0, 0)).is_none());
    }
    #[test]
    fn warm_snapshot_never_follows_new_assignments_or_wrong_sizes() {
        let mut ws = StudioWorkspace::new();
        assign(&mut ws, (0, 0), "same.png");
        let mut p = seed(&ws);
        assign(&mut ws, (1, 3), "same.png");
        assert!(!p.still_is_warm(&ws, (1, 3)));
        assign(&mut ws, (0, 0), "same.png");
        assert!(!p.still_is_warm(&ws, (0, 0)));
        p.tick(&ws);
        assert!(p.stills.active.is_empty());
        let mut p = seed(&ws);
        p.clear((1, 3));
        assert!(!p.still_is_warm(&ws, (1, 3)));
        assert!(p.still_is_warm(&ws, (0, 0)));
        p.clear((0, 0));
        assert_eq!(p.still_status().pictures, 0);
        let mut p = seed(&ws);
        assert!(ws.set_program_size([1920, 1080]));
        assert!(!p.still_is_warm(&ws, (0, 0)));
        p.tick(&ws);
        assert_eq!(p.still_notice(), Some(Notice::Resized));
        let mut p = seed(&ws);
        p.reset();
        assert_eq!(p.still_status().pictures, 0);
    }

    #[test]
    fn failed_or_cancelled_work_never_introduces_playback_errors_or_late_pixels() {
        let mut ws = StudioWorkspace::new();
        assign(&mut ws, (0, 1), "snapshot.png");
        for op in ["clear", "reset", "edit", "thread", "lock"] {
            let mut p = seed(&ws);
            let cancel = Arc::new(AtomicBool::new(false));
            let (tx, done) = sync_channel(1);
            let batch = std::mem::take(&mut p.stills.active);
            p.stills.loading = Some(Loading {
                cancel: cancel.clone(),
                done,
                requested: 1,
                invalidated: vec![],
            });
            if op != "thread" {
                assert!(tx.send(batch).is_ok())
            }
            drop(tx);
            match op {
                "clear" => p.release_warm_stills(),
                "reset" => p.reset(),
                "edit" => p.clear((0, 1)),
                "lock" => ws.mode = StudioMode::OnAir,
                _ => {}
            }
            let updates = p.tick(&ws);
            assert!(cancel.load(Ordering::Acquire));
            assert!(updates.errors.is_empty());
            assert!(p.error((0, 1)).is_none());
            assert!(p.frame((0, 1)).is_none());
            assert!(!p.still_is_warm(&ws, (0, 1)));
            if op == "thread" {
                assert_eq!(p.still_notice(), Some(Notice::Failed))
            }
        }
        assert_eq!(Playback::default().warm_stills(&ws), Err("locked"));
    }

    #[test]
    fn failures_are_skipped_and_bucket_accounts_for_pixel_and_poster_capacity() {
        let mut ws = StudioWorkspace::new();
        assign(&mut ws, (0, 1), "a.png");
        assign(&mut ws, (0, 2), "b.png");
        assign(&mut ws, (0, 3), "c.png");
        let decoded = build(
            plan(&ws),
            1280,
            &AtomicBool::new(false),
            MAX_BYTES,
            |file, w, cancel| {
                let (mut m, full, thumb) = sample(file, w, cancel)?;
                if file == "a.png" {
                    return None;
                }
                if file == "b.png" {
                    m.is_animated = true;
                }
                Some((m, full, thumb))
            },
        );
        assert_eq!(decoded.len(), 1);
        let pic = &decoded[0];
        assert_eq!(
            pic.bytes(),
            pic.pixels.2.capacity() + pic.thumb.2.capacity()
        );
        assert_eq!(pic.meta.path, "c.png");
        let skipped = build(
            plan(&ws),
            1280,
            &AtomicBool::new(true),
            MAX_BYTES,
            |_, _, _| panic!("cancelled"),
        );
        assert!(skipped.is_empty());
    }

    #[test]
    fn byte_limit_includes_thumbnail_and_skips_oversized_entries_without_starving_later_pads() {
        let mut ws = StudioWorkspace::new();
        for col in 0..3 {
            assign(&mut ws, (0, col), &format!("{col}.png"));
        }
        ws.select_clip_for_preview(0, 0).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(build(plan(&ws), 1280, &cancel, 7, sample).is_empty());
        assert_eq!(build(plan(&ws), 1280, &cancel, 8, sample).len(), 1);
        let batch = build(plan(&ws), 1280, &cancel, 16, |path, w, c| {
            let (m, mut frame, thumb) = sample(path, w, c)?;
            if path == "1.png" {
                frame = (2, 1, Arc::new(vec![0u8; 8]));
            }
            Some((m, frame, thumb))
        });
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].meta.path, "0.png");
        assert_eq!(batch[1].meta.path, "2.png");
        assert_eq!(batch.iter().map(Picture::bytes).sum::<usize>(), 16);
    }

    fn deliver(p: &mut Playback) {
        let (tx, done) = sync_channel(1);
        let batch = std::mem::take(&mut p.stills.active);
        p.stills.loading = Some(Loading {
            cancel: Arc::new(AtomicBool::new(false)),
            done,
            requested: batch.len(),
            invalidated: vec![],
        });
        assert!(tx.send(batch).is_ok());
    }

    #[test]
    fn batch_replaces_all_bound_posters_once_and_retires_late_cold_mailboxes() {
        use super::super::{Clock, Control, Job};
        let mut ws = StudioWorkspace::new();
        let path = "same.png";
        for col in 0..3 {
            assign(&mut ws, (0, col), path);
        }
        ws.arena.selected_clip = None;
        let mut p = seed(&ws);
        let thumb = p.stills.active[0].thumb.2.clone();
        let key = (0, 0);
        let t = ws.clip_transport(key).unwrap();
        let control = Arc::new(Control::new(t));
        let (meta, _, mut stale) = sample(path, 1280, &AtomicBool::new(false)).unwrap();
        stale.2 = Arc::new(vec![244; 4]);
        {
            let mut mailbox = control.latest.lock().unwrap();
            mailbox.ready = Some((meta.clone(), Some(stale)));
            mailbox.failure = Some("expired poster error".into());
            mailbox.finished = true;
        }
        p.jobs.insert(
            key,
            Job {
                path: path.into(),
                control: control.clone(),
                generation: t.generation,
                one_shot: false,
                range: t.range(),
                wraps: 0,
                clock: Clock::Opening,
            },
        );
        p.info.insert((0, 1), meta);
        p.errors
            .insert((0, 2), (t.generation, "failed earlier".into()));
        deliver(&mut p);
        let updates = p.tick(&ws);
        assert!(updates.errors.is_empty() && updates.frames.is_empty());
        assert!(control.stopped.load(Ordering::Acquire));
        assert!(p.errors.is_empty() && p.jobs.is_empty());
        assert_eq!(updates.posters.len(), 3);
        for col in 0..3 {
            let (key, pixels) = &updates.posters[col];
            assert_eq!(*key, (0, col as u16));
            assert!(Arc::ptr_eq(&thumb, &pixels.2));
            assert!(p.still_is_warm(&ws, *key));
            assert_eq!(p.metadata(*key).unwrap().path, path);
        }
        assert!(p.tick(&ws).posters.is_empty());
        assert!(p.jobs.is_empty());
        for col in [1, 0, 2, 2] {
            ws.trigger_clip_live(0, col).unwrap();
            let updates = p.tick(&ws);
            assert_eq!(updates.frames, [(0, col)]);
            assert!(updates.posters.is_empty() && updates.errors.is_empty());
            assert!(p.jobs.is_empty());
        }
    }

    #[test]
    fn editing_one_shared_pad_during_warmup_never_unpins_its_neighbors() {
        let mut ws = StudioWorkspace::new();
        for col in 0..3 {
            assign(&mut ws, (0, col), "shared.png");
        }
        ws.arena.selected_clip = None;
        let mut p = seed(&ws);
        let original = p.stills.active[0].pixels.2.clone();
        deliver(&mut p);
        p.clear((0, 0));
        let changes = p.tick(&ws);
        assert_eq!(
            changes.posters.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            [(0, 1), (0, 2)]
        );
        p.clear((0, 1));
        assert!(!p.still_is_warm(&ws, (0, 0)));
        assert!(!p.still_is_warm(&ws, (0, 1)));
        ws.trigger_clip_live(0, 2).unwrap();
        assert_eq!(p.tick(&ws).frames, [(0, 2)]);
        assert!(Arc::ptr_eq(&original, &p.frame((0, 2)).unwrap().2));
    }

    #[test]
    fn prior_failed_launch_stays_dark_until_next_explicit_trigger_not_retry() {
        let key = (0, 0);
        let mut ws = StudioWorkspace::new();
        assign(&mut ws, key, "retry.png");
        ws.trigger_clip_live(0, 0).unwrap();
        let mut p = seed(&ws);
        let generation = ws.clip_transport(key).unwrap().generation;
        p.errors
            .insert(key, (generation, "previous failure".into()));
        deliver(&mut p);
        let updates = p.tick(&ws);
        assert_eq!(updates.posters.len(), 1);
        assert!(updates.frames.is_empty() && p.frame(key).is_none());
        assert!(p.retry_error(key).is_none());
        assert_eq!(p.error(key), Some("previous failure"));
        assert!(!p.frame_ready(key, generation));
        assert!(p.tick(&ws).frames.is_empty());
        ws.trigger_clip_live(0, 0).unwrap();
        let updates = p.tick(&ws);
        assert_eq!(updates.frames, [key]);
        assert!(p.frame_ready(key, ws.clip_transport(key).unwrap().generation));
        assert!(p.error(key).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn explicitly_refreshed_local_picture_becomes_visible_only_on_next_go() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("随拍 图.png");
        let save = |r| {
            image::RgbaImage::from_pixel(3, 2, image::Rgba([r, 5, 9, 146]))
                .save(&file)
                .unwrap()
        };
        save(31);
        let mut ws = StudioWorkspace::new();
        assign(&mut ws, (0, 4), file.to_str().unwrap());
        let mut p = Playback::default();
        p.streams.store(STAGE_LAYERS.len() + 1, Ordering::Release);
        let warm = |p: &mut Playback, ws: &StudioWorkspace| {
            let t = std::time::Instant::now();
            while p.stills.worker.upgrade().is_some() {
                assert!(t.elapsed().as_secs() < 4);
                std::thread::yield_now();
            }
            assert_eq!(p.warm_stills(ws), Ok(1));
            assert_eq!(p.warm_stills(ws), Err("busy"));
            let mut posters = Vec::new();
            while p.still_status().loading {
                posters.extend(p.tick(ws).posters);
                assert!(t.elapsed().as_secs() < 4);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(
                p.still_notice(),
                Some(Notice::Done {
                    loaded: 1,
                    requested: 1
                })
            );
            assert_eq!(posters.len(), 1);
            let (key, (w, h, thumb)) = posters.pop().unwrap();
            assert_eq!(key, (0, 4));
            let center = ((h / 2 * w + w / 2) * 4) as usize;
            thumb[center + 2]
        };
        assert_eq!(warm(&mut p, &ws), 31);
        ws.trigger_clip_live(0, 4).unwrap();
        p.tick(&ws);
        let key = (0, 4);
        assert_eq!(&p.frame(key).unwrap().2[..4], &[9, 5, 31, 146]);
        save(165);
        ws.trigger_clip_live(0, 4).unwrap();
        p.tick(&ws);
        assert_eq!(&p.frame(key).unwrap().2[..4], &[9, 5, 31, 146]);
        assert_eq!(warm(&mut p, &ws), 165);
        assert_eq!(&p.frame(key).unwrap().2[..4], &[9, 5, 31, 146]);
        ws.trigger_clip_live(0, 4).unwrap();
        assert!(p.tick(&ws).posters.is_empty());
        assert_eq!(&p.frame(key).unwrap().2[..4], &[9, 5, 165, 146]);
    }
}
