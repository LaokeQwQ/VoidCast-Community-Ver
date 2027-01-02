//! Only the column inspector owns this transport. The UI sends the same
//! reviewed scene it would use for a poster sketch; decoded video replaces
//! bound poster pixels on the sketch worker, never on either playback bus.
use super::*;
use crate::gpu_preview::auto_preview::Video;
use crate::workspace::ClipTransport;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct File {
    key: Key,
    path: String,
    clip: ClipTransport,
    launch: bool,
}

impl File {
    pub(super) fn capture(
        ws: &StudioWorkspace,
        key: Key,
        path: &str,
        action: LaneAction,
    ) -> Result<Self, SketchError> {
        Ok(Self {
            key,
            path: path.to_owned(),
            clip: ws.clip_transport(key).ok_or(SketchError::Changed)?,
            launch: action == LaneAction::Launch,
        })
    }

    fn matches(&self, ws: &StudioWorkspace) -> bool {
        let (layer, column) = self.key;
        ws.clip_matrix.slot(layer, column).is_some_and(|slot| {
            slot.offline_path.is_none() && slot.media_path.as_deref() == Some(self.path.as_str())
        }) && ws.clip_transport(self.key).is_some_and(|clip| {
            clip.media_epoch == self.clip.media_epoch
                && clip.generation == self.clip.generation
                && clip.mode == self.clip.mode
                && clip.speed == self.clip.speed
                && clip.range() == self.clip.range()
                && (self.launch || clip.playing == self.clip.playing)
        })
    }
}

pub(super) struct Plan {
    files: [Option<File>; 4],
    stop: AtomicBool,
}

impl Plan {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// Only the UI owns a Session. Closing it also interrupts a slow open,
/// without joining a decoder or waiting for an empty worker queue.
pub(super) struct Session {
    pub(super) plan: Arc<Plan>,
    pub(super) fallback: bool,
    project: u64,
    take: u64,
}

impl Session {
    pub(super) fn new(ws: &StudioWorkspace, files: [Option<File>; 4]) -> Self {
        Self {
            plan: Arc::new(Plan {
                files,
                stop: AtomicBool::new(false),
            }),
            fallback: false,
            project: ws.arena.project_generation,
            take: ws.take_serial(),
        }
    }

    pub(super) fn current(&self, ws: &StudioWorkspace) -> bool {
        !self.plan.stopped()
            && ws.mode == StudioMode::Authoring
            && !ws.tally.on_air
            && !ws.tally.structural_locked
            && !ws.hotfix.open
            && ws.arena.take_target.is_none()
            && !ws.arena.take_returning
            && ws.arena.project_generation == self.project
            && ws.take_serial() == self.take
            && ws.arena.selected_clip.is_none()
            && ws.edit_pad().is_none()
            && !ws.arena.take_active
            && !ws.arena.blackout
            && !ws.arena.freeze_hold
            && !ws.arena.show_test_card
            && ws.arena.audition.draft.is_none()
            && self.plan.files.iter().flatten().all(|f| f.matches(ws))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.plan.stop.store(true, Ordering::Release);
    }
}

pub(super) enum Sample {
    Warming,
    Frame {
        frame: RenderedFrame,
        fallback: bool,
    },
}

#[derive(Default)]
struct Reader {
    video: Option<Video>,
    clip: ClipTransport,
    last: Option<f32>,
    failed: bool,
}

struct Player {
    plan: Arc<Plan>,
    readers: [Reader; 4],
    last_job: Instant,
}

impl Player {
    fn new(plan: Arc<Plan>) -> Self {
        Self {
            plan,
            readers: Default::default(),
            last_job: Instant::now(),
        }
    }

    // Open at most one new row per accepted request. Every row has its
    // own trim, speed and loop but uses the same column clock. Do not
    // present a partial composition while the remaining rows warm up.
    fn fill(
        &mut self,
        posters: &mut Posters,
        elapsed: f32,
        beat: f32,
    ) -> Result<Option<bool>, SketchError> {
        let mut opened = false;
        let mut fallback = false;
        for (i, source) in self.plan.files.iter().enumerate() {
            let Some(source) = source else { continue };
            if self.plan.stopped() {
                return Err(SketchError::Changed);
            }
            let row = &mut self.readers[i];
            if row.last.is_none() {
                if opened {
                    return Ok(None);
                }
                opened = true;
                row.clip = source.clip;
                if source.launch {
                    row.clip.launch(true);
                }
            }
            let previous = row.last.replace(elapsed).unwrap_or(0.);
            if !row.failed {
                if let Some(pixels) = Video::advance(
                    &mut row.video,
                    Path::new(&source.path),
                    &mut row.clip,
                    (elapsed - previous).max(0.),
                    beat,
                    &self.plan.stop,
                ) {
                    posters[i] = Some(pixels);
                    continue;
                }
                if self.plan.stopped() {
                    return Err(SketchError::Changed);
                }
                // Matching art only. Never substitute a generator, and
                // never keep retrying a broken clip on the preview clock.
                row.failed = true;
                row.video = None;
            }
            if posters[i].is_none() {
                return Err(SketchError::MissingPoster);
            }
            fallback = true;
        }
        Ok(Some(fallback))
    }
}

fn render(player: &mut Option<Player>, job: &mut Request) -> Result<Sample, SketchError> {
    let mut fallback = false;
    if let Some(plan) = &job.plan {
        if plan.stopped() {
            return Err(SketchError::Changed);
        }
        if player.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.plan, plan)) {
            *player = Some(Player::new(plan.clone()));
        }
        let current = player.as_mut().ok_or(SketchError::Changed)?;
        let ready = current.fill(&mut job.posters, job.elapsed, job.scene.beat_phase)?;
        current.last_job = Instant::now();
        let Some(stills) = ready else {
            return Ok(Sample::Warming);
        };
        if plan.stopped() {
            return Err(SketchError::Changed);
        }
        fallback = stills;
    } else {
        *player = None;
    }
    let frame = voidcast_native::renderer::render_storyboard(&job.scene, &job.posters, job.size)
        .ok_or(SketchError::Busy)?;
    Ok(Sample::Frame { frame, fallback })
}

/// Reuse the single storyboard queue. Timed waits exist only while the
/// worker owns readers, so a closed or hidden desk cannot strand a process.
pub(super) fn run(jobs: Receiver<Request>, results: SyncSender<Reply>) {
    let mut player: Option<Player> = None;
    loop {
        let mut job = if player.is_some() {
            match jobs.recv_timeout(Duration::from_millis(100)) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if player.as_ref().is_some_and(|p| {
                        p.plan.stopped() || p.last_job.elapsed() >= Duration::from_secs(4)
                    }) {
                        player = None;
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(job) = jobs.recv() else { break };
            job
        };
        let start = Instant::now();
        let sample = render(&mut player, &mut job);
        if sample.is_err() {
            player = None;
        }
        if results
            .send(Reply {
                ticket: job.ticket,
                sample,
                elapsed: start.elapsed(),
            })
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
