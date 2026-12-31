//! Background media scheduling. No file open, HAP decompression, FFmpeg wait
//! or decoder teardown is allowed on the GPUI render thread.
pub(crate) mod still_bank;
mod still_decode;
mod poster_cache;
mod recent;
mod posters;
mod video_gain;
pub(crate) use video_gain::Reading as VideoGain;

use crate::workspace::{ClipPlayMode, ClipTransport, StudioWorkspace, DECK_COLUMNS, STAGE_LAYERS};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};
use voidcast_native::media::{LocalMediaPlayer, MediaMetadata};

pub type Key = (u16, u16);
pub type Pixels = (u32, u32, Arc<Vec<u8>>);

#[derive(Default)]
struct Latest {
    video_gain: Option<video_gain::Entry>,
    hot: Option<recent::Entry>,
    ready: Option<(MediaMetadata, Option<Pixels>)>,
    frame_zero: Option<poster_cache::Fingerprint>,
    frame: Option<Pixels>,
    failure: Option<String>,
    finished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    Opening,
    // Pixels have arrived, but their presentation clock must not
    // consume a short hit behind the previous Program image.
    Primed,
    Running(Instant),
}

impl Clock {
    fn begin(control: &Control, now: Instant) -> Self {
        control.first_consumed.store(true, Ordering::Release);
        control.wake();
        Self::Running(now)
    }
}

struct Job {
    path: String,
    generation: u64,
    one_shot: bool,
    range: (f32, f32),
    wraps: u64,
    clock: Clock,
    control: Arc<Control>,
}
struct Control {
    worker: std::sync::OnceLock<std::thread::Thread>,
    stopped: AtomicBool,
    speed: AtomicU32,
    paused: AtomicBool,
    first_consumed: AtomicBool,
    restart_on_wrap: AtomicBool,
    latest: Mutex<Latest>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.control.stopped.store(true, Ordering::Release);
        self.control.wake();
    }
}

struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

// Match the current stage to a supported decoder budget, including tall LED
// walls and custom aspect ratios. Avoid reopening at every slider increment.
pub(crate) fn still_budget([w, h]: [u32; 2]) -> u32 {
    let pixels = u64::from(w) * u64::from(h);
    if w.max(h) <= 1280 && pixels <= 1280 * 720 {
        1280
    } else if w.max(h) <= 1920 && pixels <= 1920 * 1080 {
        1920
    } else {
        3840
    }
}

fn static_picture(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(|s| s.to_str())
        .is_some_and(|ext| ["png", "jpg", "jpeg", "webp", "bmp"]
            .iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

impl Control {
    fn new(t: ClipTransport) -> Self {
        Self {
            worker: std::sync::OnceLock::new(),
            stopped: AtomicBool::new(false),
            speed: AtomicU32::new(t.speed.to_bits()),
            paused: AtomicBool::new(!t.playing || t.mode == ClipPlayMode::Pause),
            first_consumed: AtomicBool::new(false),
            restart_on_wrap: AtomicBool::new(false),
            latest: Mutex::default(),
        }
    }

    fn wake(&self) {
        if let Some(worker) = self.worker.get() {
            worker.unpark();
        }
    }

    fn run(
        &self,
        path: &str,
        t: ClipTransport,
        still_width: u32,
        video_hd: bool,
        hot: Option<recent::Entry>,
        saved_gain: Option<video_gain::Entry>,
    ) -> Result<(), String> {
        let _ = self.worker.set(std::thread::current());
        if self.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        let one_shot = t.mode == ClipPlayMode::OneShot;
        let (lo, hi) = t.range();
        let start = t.head;
        let segment = (lo > 0. || hi < 1.) && start < hi;
        // A scrub into the middle plays the remaining section once. On its
        // first wrap, reopen at the actual in point and repeat the full range.
        let partial = segment && !one_shot && start != lo;
        let still = static_picture(path);
        let full_gif = start == 0. && !segment;
        // Validate even a previously played file on this worker. A hot entry
        // never permits display after removal, reassignment, or loss of access.
        let stamp = poster_cache::fingerprint(path.as_ref());
        let hot = hot.filter(|e| e.epoch == t.media_epoch
            && Some(&e.stamp) == stamp.as_ref() && std::fs::File::open(path).is_ok());
        let mut probe = None;
        let mut gif = None;
        if let Some(entry) = hot {
            match entry.data {
                recent::Data::Still(width, meta, first) if still && width == still_width => {
                    let mut out = self.latest.lock().unwrap();
                    out.ready = Some((meta.clone(), None));
                    out.frame = Some(first.clone());
                    out.hot = Some(recent::Entry {
                        data: recent::Data::Still(width, meta, first),
                        ..entry
                    });
                    return Ok(());
                }
                recent::Data::Gif(saved) if full_gif => gif = Some(saved),
                recent::Data::Video(saved) => probe = Some(saved),
                _ => {}
            }
        }
        let prior_probe = probe.clone();
        let mut player = if still {
            // Preserve title edges at HD/UHD. Only demanded stills use this
            // budget: 4 Program layers and at most one distinct Preview.
            LocalMediaPlayer::open_reference_at(path, 0., still_width, &self.stopped)?
        } else if let Some(saved) = &gif {
            saved.restart(one_shot)
        } else {
            LocalMediaPlayer::open_playback_reusing_probe(
                path,
                start,
                segment.then_some(hi),
                one_shot || partial,
                video_hd,
                &self.stopped,
                &mut probe,
            )?
        };
        let outside = (lo > 0. || hi < 1.) && start >= hi;
        self.restart_on_wrap.store(partial || outside || player.needs_restart_on_wrap(), Ordering::Release);
        if self.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        let thumbnail = player.thumbnail().filter(|(_, _, pixels)| {
            gif.is_none() && !prior_probe.as_ref().is_some_and(|p| p.shares_thumbnail(pixels))
        });
        let first = player.initial_frame().ok_or("no initial video frame")?;
        let once = !player.metadata().is_animated;
        let hot = stamp.as_ref().and_then(|before| {
            let data = if still && once {
                recent::Data::Still(still_width, player.metadata().clone(), first.clone())
            } else if let Some(probe) = probe {
                recent::Data::Video(probe)
            } else if full_gif {
                gif.map(recent::Data::Gif).or_else(|| recent::Data::gif(&player))?
            } else {
                return None;
            };
            let after = poster_cache::fingerprint(path.as_ref())?;
            (before == &after).then_some(recent::Entry { stamp: after, epoch: t.media_epoch, data })
        });
        // Reuse the decoder's file check. A new assignment, a changed file or
        // an unavailable fingerprint must never inherit an old recommendation.
        let cached = saved_gain.filter(|entry| !once && entry.reusable(stamp.as_ref(), t.media_epoch));
        let mut meter = (!once && cached.is_none()).then(|| {
            let mut meter = video_gain::Meter::start(stamp.as_ref(), t.media_epoch);
            if one_shot || self.restart_on_wrap.load(Ordering::Relaxed) {
                let remaining = (hi - start).max(0.) * player.metadata().duration_sec / t.speed;
                meter.limit_pass(remaining);
            }
            meter
        });
        let gain = cached.or_else(|| {
            meter.as_mut()?.observe(Some(&first), self.paused.load(Ordering::Relaxed), Instant::now())
        });
        if gain.as_ref().is_some_and(|e| matches!(e.reading, VideoGain::Ready(_))) {
            meter = None;
        }
        {
            let mut out = self.latest.lock().unwrap();
            out.video_gain = gain;
            out.ready = Some((player.metadata().clone(), thumbnail));
            out.hot = hot;
            out.frame_zero = stamp.filter(|_| start == 0. || still);
            out.frame = Some(first);
        }
        if once {
            return Ok(());
        }
        // Do not start native presentation or overwrite the cue while GPUI
        // is busy. Cancellation also releases a worker that was never shown.
        while !self.first_consumed.load(Ordering::Acquire) {
            if self.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            // A column can wait for a sibling for up to 1.5 s. Both the
            // common start and Job::drop unpark us without polling at 1 kHz.
            std::thread::park_timeout(Duration::from_millis(20));
        }
        player.set_speed(f32::from_bits(self.speed.load(Ordering::Relaxed)));
        if self.paused.load(Ordering::Relaxed) {
            player.pause();
        }
        // The first frame was already copied into the renderer's mailbox.
        let _ = player.poll_latest_frame();
        while !self.stopped.load(Ordering::Acquire) {
            let pause = self.paused.load(Ordering::Relaxed);
            if pause != player.is_paused() {
                if pause {
                    player.pause();
                } else {
                    player.resume();
                }
            }
            let speed = f32::from_bits(self.speed.load(Ordering::Relaxed));
            if player.speed() != speed {
                player.set_speed(speed);
            }
            let frame = player.poll_latest_frame();
            // Never scan under the frame mailbox lock. A completed meter drops
            // out entirely; no further pixel reads or clocks for the loop.
            let gain = meter
                .as_mut()
                .and_then(|m| m.observe(frame.as_ref(), pause, Instant::now()));
            if gain.as_ref().is_some_and(|e| matches!(e.reading, VideoGain::Ready(_))) {
                meter = None;
            }
            if frame.is_some() || gain.is_some() {
                let mut out = self.latest.lock().unwrap();
                if frame.is_some() {
                    out.frame = frame;
                }
                if gain.is_some() {
                    out.video_gain = gain;
                }
            }
            if let Some(err) = player.playback_error() {
                return Err(err);
            }
            if pause {
                // Wake on resume or retirement, not after a full paused poll.
                std::thread::park_timeout(Duration::from_millis(20));
            } else {
                // A parked thread can round up to a 15ms Windows clock tick.
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Playback {
    video_gains: HashMap<Key, video_gain::Entry>,
    recent: recent::Cache,
    stills: still_bank::Bank,
    still_width: u32,
    video_hd: bool,
    // A budget change refreshes only active stills. Keep their valid source
    // frames until replacements arrive, including while workers are busy.
    refreshing: HashSet<Key>,
    jobs: HashMap<Key, Job>,
    paths: HashMap<Key, String>,
    info: HashMap<Key, MediaMetadata>,
    errors: HashMap<Key, (u64, String)>,
    // The generation belongs to the pixels, not the worker. During a soft
    // segment rewind the old worker may already be gone while the last frame is valid.
    frames: HashMap<Key, (u64, Pixels)>,
    streams: Arc<AtomicUsize>,
    posters: posters::Queue,
    media_epochs: HashMap<Key, u64>,
}

#[derive(Default)]
pub struct Updates {
    pub removed: Vec<Key>,
    pub posters: Vec<(Key, Pixels)>,
    pub frames: Vec<Key>,
    pub errors: Vec<(Key, String)>,
}

impl Playback {
    /// Apply to new workers only. A display setting must never re-cue a live clip.
    pub(crate) fn set_video_hd(&mut self, enabled: bool) {
        self.video_hd = enabled;
    }

    // Only a bounded scene launch may delay the first presentation. A file
    // still demanded as independent Preview after a new GO or eject must
    // start even if the replacement column is also waiting for a sibling.
    pub(crate) fn release_column_frames(&mut self, ws: &StudioWorkspace, holding: bool, now: Instant) {
        for (&key, job) in &mut self.jobs {
            if job.clock == Clock::Primed && (!holding || !ws.is_column_file_launch(key)) {
                job.clock = Clock::begin(&job.control, now);
            }
        }
    }

    pub fn sync_transport_clocks(&mut self, ws: &mut StudioWorkspace) {
        self.sync_transport_clocks_at(ws, Instant::now());
    }

    fn sync_transport_clocks_at(&mut self, ws: &mut StudioWorkspace, now: Instant) {
        for (&key, job) in &mut self.jobs {
            let Clock::Running(last) = &mut job.clock else { continue };
            let dt = now.saturating_duration_since(*last).as_secs_f32();
            *last = now;
            if let Some(meta) = self.info.get(&key) {
                ws.advance_file_clock(key, job.generation, dt, meta.duration_sec,
                    job.control.restart_on_wrap.load(Ordering::Acquire));
            }
        }
    }

    pub fn frame_ready(&self, key: Key, generation: u64) -> bool {
        self.frames.get(&key).is_some_and(|(g, _)| *g == generation)
            && !self.errors.contains_key(&key)
    }

    pub fn metadata(&self, key: Key) -> Option<&MediaMetadata> {
        self.info.get(&key)
    }
    pub(crate) fn video_gain(&self, slot: &crate::workspace::ClipSlot) -> Option<VideoGain> {
        let key = (slot.layer, slot.column);
        let entry = self.video_gains.get(&key)?;
        (entry.epoch == slot.transport.media_epoch
            && slot.media_path.is_some()
            && self.paths.get(&key) == slot.media_path.as_ref()
            && self.frame_ready(key, slot.transport.generation)
            && !self.errors.contains_key(&key))
            .then_some(entry.reading)
    }
    pub fn frame(&self, key: Key) -> Option<&Pixels> {
        self.frames.get(&key).map(|(_, pixels)| pixels)
    }
    pub fn error(&self, key: Key) -> Option<&str> {
        self.errors.get(&key).map(|(_, e)| e.as_str())
    }
    // A failed launch must not quietly start playing when a later warmup
    // succeeds. Keep that generation latched internally, but let the next pad
    // press launch the snapshot instead of clearing it as a failed file.
    pub(crate) fn retry_error(&self, key: Key) -> Option<&str> {
        self.error(key).filter(|_| !self.stills.covers(key))
    }
    pub(crate) fn warm_stills(&mut self, ws: &StudioWorkspace) -> Result<usize, &'static str> {
        self.stills.start(ws)
    }
    pub(crate) fn still_status(&self) -> still_bank::Status {
        self.stills.status()
    }
    pub(crate) fn still_notice(&mut self) -> Option<still_bank::Notice> {
        self.stills.take_notice()
    }
    pub(crate) fn still_is_warm(&self, ws: &StudioWorkspace, key: Key) -> bool {
        self.stills.hit(ws, key).is_some()
    }
    pub(crate) fn release_warm_stills(&mut self) {
        // A running image owns its own Arc. Never clear live or Preview
        // textures just because the operator released the snapshot.
        self.stills.clear();
        self.recent = recent::Cache::default();
    }
    pub fn clear(&mut self, key: Key) {
        self.recent.forget(key);
        self.stills.forget(key);
        self.posters.forget(key);
        self.media_epochs.remove(&key);
        self.video_gains.remove(&key);
        self.jobs.remove(&key);
        self.refreshing.remove(&key);
        self.paths.remove(&key);
        self.frames.remove(&key);
        self.info.remove(&key);
        self.errors.remove(&key);
    }
    pub fn reset(&mut self) {
        self.stills.clear();
        self.recent = recent::Cache::default();
        // Keep the same counters until the retired workers actually exit.
        self.posters.clear();
        self.media_epochs.clear();
        self.video_gains.clear();
        self.jobs.clear();
        self.refreshing.clear();
        self.paths.clear();
        self.frames.clear();
        self.info.clear();
        self.errors.clear();
    }

    pub(crate) fn queue_poster(&mut self, ws: &StudioWorkspace, key: Key) -> bool {
        let Some(slot) = ws.clip_matrix.slot(key.0, key.1) else { return false };
        let Some(path) = slot.media_path.as_deref() else { return false };
        if !ws.slot_role_compatible(key.0, key.1) {
            return false;
        }
        self.paths.insert(key, path.to_owned());
        self.media_epochs.insert(key, slot.transport.media_epoch);
        self.recent.forget(key);
        self.posters.generate(key, path);
        true
    }

    pub(crate) fn reading_posters(&self) -> bool {
        self.posters.reading()
    }

    pub(crate) fn generating_posters(&self) -> bool {
        self.posters.generating()
    }

    pub(crate) fn cancel_posters(&mut self) {
        self.posters.cancel_generation();
    }

    fn start(&mut self, key: Key, path: &str, t: ClipTransport) -> Result<(), String> {
        let count = &self.streams;
        let limit = STAGE_LAYERS.len() + 1;
        if count.load(Ordering::Acquire) >= limit {
            return Ok(());
        }
        count.fetch_add(1, Ordering::AcqRel);
        let permit = Permit(count.clone());
        let control = Arc::new(Control::new(t));
        let one_shot = t.mode == ClipPlayMode::OneShot;
        let worker = control.clone();
        let file = path.to_owned();
        let still_width = self.still_width;
        let video_hd = self.video_hd;
        let hot = self.recent.get(key);
        let saved_gain = self.video_gains.remove(&key);
        std::thread::Builder::new()
            .name(format!("clip-{}-{}", key.0, key.1))
            .spawn(move || {
                let _permit = permit;
                let result = std::panic::catch_unwind(|| {
                    worker.run(&file, t, still_width, video_hd, hot, saved_gain)
                })
                    .unwrap_or_else(|_| Err("解码线程异常退出".to_owned()));
                let mut out = worker.latest.lock().unwrap_or_else(|e| e.into_inner());
                out.failure = result.err();
                out.finished = true;
            })
            .map_err(|e| e.to_string())?;
        self.paths.insert(key, path.to_owned());
        self.jobs.insert(
            key,
            Job {
                path: path.to_owned(),
                control,
                generation: t.generation,
                one_shot,
                range: t.range(),
                wraps: t.wraps,
                clock: Clock::Opening,
            },
        );
        Ok(())
    }

    #[cfg(test)]
    fn tick(&mut self, ws: &StudioWorkspace) -> Updates {
        self.tick_with_visibility(ws, true, false)
    }

    pub(crate) fn tick_with_visibility(&mut self, ws: &StudioWorkspace, visible: bool, output: bool) -> Updates {
        let mut changes = Updates::default();
        let path = |key: Key| {
            ws.clip_matrix
                .slot(key.0, key.1)
                .filter(|_| ws.slot_role_compatible(key.0, key.1))
                .and_then(|s| s.media_path.as_deref())
        };
        let width = still_budget(ws.arena.program_size());
        let resized = self.still_width != 0 && self.still_width != width;
        self.still_width = width;
        for (&key, file) in &self.paths {
            let replaced = self.media_epochs.get(&key).is_some_and(|&epoch| {
                ws.clip_matrix.slot(key.0, key.1).is_none_or(|slot| slot.transport.media_epoch != epoch)
            });
            if replaced || path(key) != Some(file.as_str()) {
                changes.removed.push(key);
            } else if resized && static_picture(file) {
                // Never carry pixels into a replacement assignment. For the
                // same pad, cancel only the old-size reader, not the texture.
                self.jobs.remove(&key);
                if self.frames.contains_key(&key) && !self.errors.contains_key(&key) {
                    self.refreshing.insert(key);
                }
            }
        }
        for &key in &changes.removed {
            self.clear(key);
        }

        // At most one stream per Program layer plus a distinct Preview.
        // Keep the hot polling path allocation-free when nothing has changed.
        let mut demand = [None; STAGE_LAYERS.len() + 1];
        for (request, layer) in demand.iter_mut().zip(STAGE_LAYERS) {
            if let Some(slot) = ws
                .clip_matrix
                .active_slot_per_layer
                .get(layer as usize)
                .copied()
                .flatten()
                .and_then(|id| ws.clip_matrix.slots.get(id as usize))
                .filter(|s| s.media_path.is_some() && ws.slot_role_compatible(layer, s.column))
            {
                *request = Some((layer, slot.column));
            }
        }
        if let Some(selected) = ws.arena.selected_clip.filter(|&k| path(k).is_some()) {
            if !demand.contains(&Some(selected)) {
                demand[STAGE_LAYERS.len()] = Some(selected);
            }
        }
        let wanted = |key: Key| demand.contains(&Some(key));
        self.frames.retain(|&key, _| wanted(key));
        self.refreshing.retain(|&key| {
            wanted(key) && ws.clip_transport(key).is_some_and(|t| {
                self.frames.get(&key).is_some_and(|(g, _)| *g == t.generation)
            })
        });
        // Publish the pad grid and its next launch as a single snapshot.
        // This runs once per completed batch, including already-seen and
        // inactive pads. Retire cold mailboxes BEFORE accepting any results
        // from them; a late thumbnail or error must not cover the snapshot.
        self.stills.poll(ws, |key, pic| {
            self.paths.insert(key, pic.meta.path.clone());
            self.posters.forget(key);
            changes.posters.push((key, pic.thumb.clone()));
            if !self.frames.contains_key(&key) {
                self.info.insert(key, pic.meta.clone());
            }
            if self.jobs.get(&key).is_some_and(|job| job.clock == Clock::Opening) {
                self.jobs.remove(&key);
            }
        });
        if !self.errors.is_empty() {
            self.errors.retain(|&key, _| wanted(key) || !self.stills.covers(key));
        }
        self.jobs.retain(|&key, job| {
            if !wanted(key) {
                return false;
            }
            let control = &job.control;
            let Some(t) = ws.clip_transport(key) else { return false };
            if job.generation != t.generation {
                // Drop the old mailbox BEFORE polling it: neither a late frame nor
                // a late error from the retired worker may reach the new launch.
                self.frames.remove(&key);
                return false;
            }
            // Reconfiguring a range or seeking a non-cached long section
            // is not a GO. Retain the last texture and keep the cue ready.
            if job.range != t.range()
                || (t.mode != ClipPlayMode::Pause && job.one_shot != (t.mode == ClipPlayMode::OneShot))
                || (job.wraps != t.wraps && control.restart_on_wrap.load(Ordering::Acquire))
            {
                return false;
            }
            job.wraps = t.wraps;
            let pause = !t.playing || t.mode == ClipPlayMode::Pause;
            if pause != control.paused.load(Ordering::Relaxed) {
                control.paused.store(pause, Ordering::Relaxed);
                control.wake();
            }
            control.speed.store(t.speed.to_bits(), Ordering::Relaxed);
            let mut out = match control.latest.try_lock() {
                Ok(out) => out,
                Err(TryLockError::WouldBlock) => return true,
                // The panic handler publishes a final failure even after poisoning.
                Err(TryLockError::Poisoned(err)) => err.into_inner(),
            };
            if let Some((meta, thumb)) = out.ready.take() {
                if let Some(entry) = out.hot.take() {
                    self.recent.put(key, entry);
                } else {
                    self.recent.forget(key);
                }
                self.info.insert(key, meta);
                if let Some(thumb) = thumb {
                    self.posters.forget(key);
                    if let Some(stamp) = out.frame_zero.take() {
                        self.posters.save(key, &job.path, stamp, thumb.clone());
                    }
                    changes.posters.push((key, thumb));
                }
            }
            if let Some(gain) = out.video_gain.take() {
                self.video_gains.insert(key, gain);
            }
            if let Some(frame) = out.frame.take() {
                self.refreshing.remove(&key);
                let previous = self.frames.insert(key, (job.generation, frame));
                changes.frames.push(key);
                if job.clock == Clock::Opening {
                    // A soft loop/reopen still has a valid frame and is not
                    // a new GO. Never suspend an existing or preview clock.
                    job.clock = if previous.is_none() && ws.is_column_file_launch(key) {
                        Clock::Primed
                    } else {
                        Clock::begin(control, Instant::now())
                    };
                }
            }
            if let Some(error) = out.failure.take() {
                self.recent.forget(key);
                changes
                    .errors
                    .push((key, format!("{} · {}", job.path, error)));
                // A failed detail upgrade still reports a notice, but the
                // last correct picture stays on air and remains TAKE-ready.
                if !self.refreshing.remove(&key) {
                    self.errors.insert(key, (job.generation, error));
                }
            }
            !out.finished
        });

        for key in demand.into_iter().flatten() {
            if self.jobs.contains_key(&key) {
                continue;
            }
            let Some(t) = ws.clip_transport(key) else { continue };
            if let Some((generation, _)) = self.errors.get(&key) {
                if *generation == t.generation {
                    continue;
                }
                self.errors.remove(&key);
                self.frames.remove(&key);
            }
            if let Some((generation, _)) = self.frames.get(&key) {
                if *generation != t.generation {
                    self.frames.remove(&key);
                } else if !self.refreshing.contains(&key)
                    && self.info.get(&key).is_none_or(|m| !m.is_animated)
                {
                    continue;
                }
            }
            // Only satisfy fresh demand. Warming does not replace a running
            // frame mid-show, seek a transport, or bypass the scene gate.
            if let Some(pic) = self.stills.hit(ws, key) {
                self.info.insert(key, pic.meta.clone());
                self.paths.insert(key, pic.meta.path.clone());
                self.refreshing.remove(&key);
                self.frames.insert(key, (t.generation, pic.pixels.clone()));
                changes.frames.push(key);
                continue;
            }
            if let Some(file) = path(key) {
                self.media_epochs.insert(key, t.media_epoch);
                if let Err(e) = self.start(key, file, t) {
                    self.paths.insert(key, file.to_owned());
                    if !self.refreshing.remove(&key) {
                        self.errors.insert(key, (t.generation, e.clone()));
                    }
                    changes.errors.push((key, e));
                }
            }
        }
        // A reopened show only asks for small cached images on its current page.
        // A miss is final until import, an explicit refresh, or real playback.
        if visible {
            let page = ws.deck_start()..ws.deck_start() + DECK_COLUMNS;
            for key in page.flat_map(|col| STAGE_LAYERS.map(|layer| (layer, col))) {
                if self.paths.contains_key(&key) || wanted(key) {
                    continue;
                }
                let Some(slot) = ws.clip_matrix.slot(key.0, key.1) else { continue };
                if let Some(file) = slot.media_path.as_deref().filter(|_| ws.slot_role_compatible(key.0, key.1)) {
                    self.paths.insert(key, file.to_owned());
                    self.media_epochs.insert(key, slot.transport.media_epoch);
                    self.posters.lookup(key, file);
                }
            }
        }
        let idle = visible && !output && ws.mode == crate::workspace::StudioMode::Authoring
            && !ws.arena.take_active && ws.arena.audition.draft.is_none()
            && !self.stills.status().loading
            && self.jobs.values().all(|job| matches!(job.clock, Clock::Running(_)));
        self.posters.tick(visible, idle, &mut changes.posters);
        changes
    }
}

#[cfg(test)]
pub(crate) mod column_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(ws: &mut StudioWorkspace, key: Key) -> String {
        let path = format!("fixture-{}-{}.mov", key.0, key.1);
        ws.assign_slot_media(key.0, key.1, path.clone(), "demo".into(), "fixture".into(), (1, 1))
            .unwrap();
        path
    }

    #[test]
    fn video_gain_cache_is_bound_to_the_file_revision_assignment_and_presented_frame() {
        let dir = tempfile::tempdir().unwrap();
        // macOS may expose TMPDIR through /var -> /private/var. The cache
        // rejects symlinked ancestors by design, including in this fixture.
        let source = dir.path().canonicalize().unwrap().join("measured.mov");
        std::fs::write(&source, b"revision-1").unwrap();
        let path = source.to_str().unwrap().to_owned();
        let mut ws = StudioWorkspace::new();
        let mut p = Playback::default();
        let key = (0, 7);
        let assign = |w: &mut StudioWorkspace| {
            w.assign_slot_media(0, 7, path.clone(), "Meter".into(), "Video".into(), (1, 1)).unwrap();
        };
        assign(&mut ws);
        let slot = ws.clip_matrix.slot(0, 7).unwrap();
        let epoch = slot.transport.media_epoch;
        let stamp = poster_cache::fingerprint(&source).unwrap();
        let frame = (1, 1, Arc::new(vec![43, 43, 43, 255]));
        let entry = video_gain::Meter::start(Some(&stamp), epoch)
            .observe(Some(&frame), true, Instant::now()).unwrap();
        assert!(entry.reusable(Some(&stamp), epoch));
        assert!(!entry.reusable(Some(&stamp), epoch.wrapping_add(1)));
        std::fs::write(&source, b"replacement revision").unwrap();
        assert!(!entry.reusable(poster_cache::fingerprint(&source).as_ref(), epoch));
        p.paths.insert(key, path.clone());
        p.video_gains.insert(key, entry);
        assert_eq!(p.video_gain(slot), None);
        p.frames.insert(key, (slot.transport.generation, frame));
        assert_eq!(p.video_gain(slot), Some(VideoGain::Ready(180)));
        ws.seek_selected_clip(0.5);
        assert_eq!(p.video_gain(ws.clip_matrix.slot(0, 7).unwrap()), None);
        assign(&mut ws);
        let replacement = ws.clip_matrix.slot(0, 7).unwrap();
        p.frames.get_mut(&key).unwrap().0 = replacement.transport.generation;
        assert_eq!(p.video_gain(replacement), None);
        p.clear(key);
        assert!(!p.video_gains.contains_key(&key));
    }

    #[test]
    fn custom_stage_sizes_select_supported_still_budgets() {
        for (size, expected) in [
            ([768, 432], 1280),
            ([720, 1280], 1280),
            ([1080, 1080], 1920),
            ([1080, 1920], 1920),
            ([2048, 512], 3840),
            ([8192, 1024], 3840),
        ] {
            assert_eq!(still_budget(size), expected);
        }
    }

    #[test]
    fn program_size_refreshes_active_stills_but_does_not_seek_video() {
        let mut ws = StudioWorkspace::new();
        let mut p = Playback::default();
        p.streams.store(5, Ordering::Relaxed);
        for (layer, path) in [(0, "Title.PNG"), (1, "Scene.mov")] {
            ws.assign_slot_media(layer, 0, path.into(), "Test".into(), "test".into(), (1, 1)).unwrap();
            ws.trigger_clip_live(layer, 0).unwrap();
            p.paths.insert((layer,0), path.into());
            let generation = ws.clip_transport((layer,0)).unwrap().generation;
            p.frames.insert((layer,0), (generation,(1,1,Arc::new(vec![0;4]))));
        }
        assert!(p.tick(&ws).removed.is_empty());
        assert!(ws.set_program_size([1920,1080]));
        let title = (0, 0);
        let old = p.frame(title).unwrap().2.clone();
        let t = ws.clip_transport(title).unwrap();
        assert!(p.tick(&ws).removed.is_empty());
        assert_eq!(p.refreshing, HashSet::from([title]));
        assert!(p.frame_ready(title, t.generation));
        assert!(Arc::ptr_eq(&p.frame(title).unwrap().2, &old));
        assert!(p.frame((1, 0)).is_some());

        // A failed resize while a drive is offline must not blank a live title.
        let control = Arc::new(Control::new(t));
        {
            let mut out = control.latest.lock().unwrap();
            out.failure = Some("offline".into());
            out.finished = true;
        }
        p.jobs.insert(title, Job {
            path: "Title.PNG".into(),
            generation: t.generation,
            one_shot: t.mode == ClipPlayMode::OneShot,
            range: t.range(),
            wraps: t.wraps,
            clock: Clock::Opening,
            control,
        });
        assert_eq!(p.tick(&ws).errors.len(), 1);
        assert!(p.refreshing.is_empty());
        assert!(p.frame_ready(title, t.generation));
        assert!(Arc::ptr_eq(&p.frame(title).unwrap().2, &old));
        assert!(p.tick(&ws).errors.is_empty());

        // Reassignment must still retire the old image immediately.
        ws.assign_slot_media(0, 0, "Next.png".into(), "Next".into(), "test".into(), (1, 1)).unwrap();
        assert!(p.tick(&ws).removed.contains(&title));
        assert!(p.frame(title).is_none());
    }

    #[test]
    fn program_frames_survive_preview_changes_on_a_full_stage() {
        let mut ws = StudioWorkspace::new();
        let mut playback = Playback::default();
        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        // Simulate full worker pools so this test never launches a decoder.
        playback.streams.store(STAGE_LAYERS.len() + 1, Ordering::Relaxed);
        let preview = (0, 8);
        for key in STAGE_LAYERS.map(|layer| (layer, 0)).into_iter().chain([preview]) {
            playback.paths.insert(key, fixture(&mut ws, key));
            if key != preview {
                ws.trigger_clip_live(key.0, key.1).unwrap();
            }
            let generation = ws.clip_transport(key).unwrap().generation;
            playback.frames.insert(key, (generation, (1, 1, Arc::new(vec![0; 4]))));
        }
        playback.tick(&ws);
        assert_eq!(playback.frames.len(), STAGE_LAYERS.len() + 1);
        ws.select_clip_for_preview(0, 0).unwrap();
        playback.tick(&ws);
        assert!(playback.frame(preview).is_none());
        assert_eq!(playback.frames.len(), STAGE_LAYERS.len());
        assert!(playback.jobs.is_empty());
    }

    #[test]
    fn old_frames_and_errors_do_not_cross_a_go_while_waiting_for_capacity() {
        let mut ws = StudioWorkspace::new();
        let key = (0, 8);
        let path = fixture(&mut ws, key);
        let mut p = Playback::default();
        p.streams.store(STAGE_LAYERS.len() + 1, Ordering::Relaxed);
        let t = ws.clip_transport(key).unwrap();
        let control = Arc::new(Control::new(t));
        let frame = (1, 1, Arc::new(vec![0; 4]));
        p.frames.insert(key, (t.generation, frame.clone()));
        p.paths.insert(key, path.clone());
        {
            let mut out = control.latest.lock().unwrap();
            out.failure = Some("retired worker".into());
            out.frame = Some(frame);
        }
        p.jobs.insert(key, Job {
            path, generation: t.generation, one_shot: false,
            range: t.range(), wraps: t.wraps,
            clock: Clock::Opening, control: control.clone(),
        });
        ws.trigger_clip_live(key.0, key.1).unwrap();
        let generation = ws.clip_transport(key).unwrap().generation;
        assert!(!p.frame_ready(key, generation));
        let updates = p.tick(&ws);
        assert!(updates.errors.is_empty() && updates.frames.is_empty());
        assert!(p.frame(key).is_none() && p.jobs.is_empty());
        assert!(control.stopped.load(Ordering::Acquire));
        p.errors.insert(key, (generation, "temporary failure".into()));
        p.tick(&ws);
        assert!(p.error(key).is_some());
        ws.trigger_arena_column(key.1).unwrap();
        p.tick(&ws);
        assert!(p.error(key).is_none(), "a new GO permits one retry");
    }

    #[test]
    fn uncached_rewind_holds_ready_frame_until_replacement_permit_arrives() {
        let mut ws = StudioWorkspace::new();
        let key = (0, 8);
        let path = fixture(&mut ws, key);
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_out_norm = 0.5;
        ws.trigger_clip_live(key.0, key.1).unwrap();
        let t = ws.clip_transport(key).unwrap();
        let control = Arc::new(Control::new(t));
        control.restart_on_wrap.store(true, Ordering::Release);
        let mut p = Playback::default();
        p.streams.store(STAGE_LAYERS.len() + 1, Ordering::Relaxed);
        p.paths.insert(key, path.clone());
        p.info.insert(key, MediaMetadata {
            path: path.clone(), codec: "fixture".into(), width: 1, height: 1,
            fps: 25., duration_sec: 4., is_animated: true,
        });
        let hold = Arc::new(vec![100; 4]);
        p.frames.insert(key, (t.generation, (1, 1, hold.clone())));
        p.jobs.insert(key, Job {
            path, generation: t.generation, one_shot: false,
            range: t.range(), wraps: t.wraps,
            clock: Clock::Running(Instant::now() - Duration::from_secs(2)), control: control.clone(),
        });
        ws.start_take_transition();
        p.sync_transport_clocks(&mut ws);
        assert_eq!(ws.arena.clip_playhead, 0.25);
        p.tick(&ws);
        assert!(p.jobs.is_empty() && control.stopped.load(Ordering::Acquire));
        assert!(p.frame_ready(key, t.generation));
        assert!(Arc::ptr_eq(&p.frame(key).unwrap().2, &hold));
        assert!(ws.arena.take_active);
        ws.trigger_clip_live(key.0, key.1).unwrap();
        assert!(!p.frame_ready(key, ws.clip_transport(key).unwrap().generation));
        p.tick(&ws);
        assert!(p.frame(key).is_none(), "a new GO must invalidate a held rewind frame");
    }

    #[test]
    #[ignore = "requires VOIDCAST_FFMPEG_DIR with ffmpeg and ffprobe; silent generated fixture only"]
    fn silent_video_preview_seek_and_repeat_go_decode_the_requested_frame() {
        let ffmpeg = std::path::PathBuf::from(std::env::var_os("VOIDCAST_FFMPEG_DIR").unwrap())
            .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX));
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("transport.mp4");
        let input = concat!(
            "color=c=red:size=64x48:rate=25:duration=1[r];",
            "color=c=blue:size=64x48:rate=25:duration=1[b];",
            "[r][b]concat=n=2:v=1:a=0"
        );
        assert!(std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", input, "-an", "-c:v", "libx264"])
            .arg(&source).status().unwrap().success());
        let mut ws = StudioWorkspace::new();
        let mut p = Playback::default();
        let key = (0, 8);
        ws.assign_slot_media(key.0, key.1, source.to_string_lossy().into_owned(),
            "clip".into(), "H264".into(), (64, 48)).unwrap();
        ws.arena.clip_play_mode = ClipPlayMode::OneShot;
        ws.arena.clip_speed = 0.5;
        ws.arena.clip_in_norm = 0.1;
        let check = |p: &mut Playback, ws: &mut StudioWorkspace, blue: bool| {
            let start = Instant::now();
            loop {
                p.sync_transport_clocks(ws);
                let updates = p.tick(ws);
                assert!(updates.errors.is_empty(), "{:?}", updates.errors);
                if let Some((w, h, pixels)) = p.frame(key) {
                    assert_eq!((*w, *h), (64, 48));
                    let (blue_channel, red_channel) = (pixels[0], pixels[2]);
                    assert!(if blue { blue_channel > 200 && red_channel < 40 }
                        else { red_channel > 200 && blue_channel < 40 },
                        "expected blue={blue}, got BGRA {:?}", &pixels[..4]);
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "no decoded frame");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        for by_column in [false, true] {
            ws.arena.clip_playing = false;
            ws.seek_selected_clip(0.7);
            check(&mut p, &mut ws, true);
            let retired = p.jobs[&key].control.clone();
            if by_column {
                ws.select_clip_for_preview(0, 0).unwrap();
                ws.trigger_arena_column(key.1).unwrap();
            } else {
                ws.trigger_clip_live(key.0, key.1).unwrap();
            }
            check(&mut p, &mut ws, false);
            assert!(retired.stopped.load(Ordering::Acquire));
            let current = &p.jobs[&key].control;
            assert!(!current.paused.load(Ordering::Relaxed));
            assert_eq!(f32::from_bits(current.speed.load(Ordering::Relaxed)), 0.5);
        }
        // Hold back the UI longer than one half of this 4x-speed clip. A
        // decoder that starts on the worker's first poll would already be blue.
        ws.select_clip_for_preview(key.0, key.1).unwrap();
        ws.arena.clip_speed = 4.;
        ws.arena.clip_in_norm = 0.4;
        ws.arena.clip_out_norm = 0.6;
        assert!(ws.set_clip_play_mode(ClipPlayMode::Loop));
        ws.trigger_clip_live(key.0, key.1).unwrap();
        p.tick(&ws);
        let pending = p.jobs[&key].control.clone();
        let start = Instant::now();
        while pending.latest.lock().unwrap().frame.is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "no first frame published");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(260));
        p.sync_transport_clocks(&mut ws);
        assert_eq!(ws.arena.clip_playhead, 0.4);
        assert!(!pending.first_consumed.load(Ordering::Acquire));
        check(&mut p, &mut ws, false);
        assert!(pending.first_consumed.load(Ordering::Acquire));
        assert!(!pending.restart_on_wrap.load(Ordering::Acquire));
        let generation = ws.clip_transport(key).unwrap().generation;
        let timeout = Instant::now() + Duration::from_secs(6);
        let mut changes = 0;
        while changes < 6 {
            assert!(Instant::now() < timeout, "did not observe three color cycles");
            p.sync_transport_clocks(&mut ws);
            let updates = p.tick(&ws);
            assert!(updates.errors.is_empty(), "{:?}", updates.errors);
            assert!(p.frame_ready(key, generation));
            assert!(Arc::ptr_eq(&pending, &p.jobs[&key].control), "short loop reopened the worker");
            let pixels = &p.frame(key).unwrap().2;
            if pixels[if changes % 2 == 0 { 0 } else { 2 }] > 200 {
                changes += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ws.clip_transport(key).unwrap().wraps > 0);
        p.reset();
        let start = Instant::now();
        while p.streams.load(Ordering::Acquire) != 0 {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
        dir.close().unwrap();
    }

    #[test]
    fn worker_failure_retires_poisoned_jobs_without_retrying() {
        let mut ws = StudioWorkspace::new();
        let key = (0, 8);
        let path = fixture(&mut ws, key);
        let mut playback = Playback::default();
        let transport = ws.clip_transport(key).unwrap();
        let control = Arc::new(Control::new(transport));
        let result = std::panic::catch_unwind(|| {
            let _guard = control.latest.lock().unwrap();
            panic!("fixture worker");
        });
        assert!(result.is_err());
        {
            let mut out = control.latest.lock().unwrap_or_else(|err| err.into_inner());
            out.failure = Some("fixture failure".into());
            out.finished = true;
        }
        playback.paths.insert(key, path.clone());
        playback.jobs.insert(key, Job {
            path, generation: transport.generation, one_shot: false,
            range: transport.range(), wraps: transport.wraps,
            clock: Clock::Opening, control: control.clone(),
        });
        assert_eq!(playback.tick(&ws).errors.len(), 1);
        assert_eq!(playback.error(key), Some("fixture failure"));
        assert!(control.stopped.load(Ordering::Acquire));
        assert!(playback.tick(&ws).errors.is_empty());
        assert!(playback.jobs.is_empty());
        ws.clear_slot(key.0, key.1).unwrap();
        assert_eq!(playback.tick(&ws).removed, [key]);
        assert!(playback.error(key).is_none());
    }
}
