//! The inspector owns a small image and a single bounded job across all
//! board revisions. Only the foreground authoring monitor may request silent
//! file playback. No TAKE stamp, device or output surface belongs here.
mod motion;
use super::*;
use crate::workspace::StudioMode;
use crate::workspace::column_check::{ColumnCheck, LaneAction, Reprise};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

type Poster = (u32, u32, Arc<Vec<u8>>);
type Posters = [Option<Poster>; 4];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SketchError {
    MissingPoster,
    Unsupported,
    Changed,
    Busy,
}

struct Request {
    ticket: u64,
    scene: StageCompositeParams,
    posters: Posters,
    plan: Option<Arc<motion::Plan>>,
    elapsed: f32,
    size: [u32; 2],
}

struct Reply {
    ticket: u64,
    elapsed: Duration,
    sample: Result<motion::Sample, SketchError>,
}

struct Worker {
    input: SyncSender<Request>,
    output: Receiver<Reply>,
    busy: bool,
}

impl Worker {
    fn start() -> Result<Self, SketchError> {
        let (input, jobs) = mpsc::sync_channel::<Request>(1);
        let (results, output) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("column-sketch".into())
            .spawn(move || motion::run(jobs, results))
            .map_err(|_| SketchError::Busy)?;
        Ok(Self {
            input,
            output,
            busy: false,
        })
    }

    fn collect(&mut self) -> Result<Option<Reply>, SketchError> {
        if !self.busy {
            return Ok(None);
        }
        match self.output.try_recv() {
            Ok(reply) => {
                self.busy = false;
                Ok(Some(reply))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(SketchError::Busy),
        }
    }
}

struct Sketch {
    ticket: u64,
    check: ColumnCheck,
    session: Option<motion::Session>,
    started: Instant,
    due: Instant,
    size: [u32; 2],
    posters: Posters,
    stamps: [Option<(Key, gpui::ImageId)>; 4],
    image: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct Desk {
    reel: Reel,
    sequence: u64,
    worker: Option<Worker>,
    sketch: Option<Box<Sketch>>,
}

/// The current combination plus eight distinct returns. Addresses and
/// assignment epochs only: not a frame cache and never part of show files.
#[derive(Default)]
struct Reel {
    desk: Option<(u64, StudioMode)>,
    recent: VecDeque<Reprise>,
}

impl Reel {
    fn reset_if_needed(&mut self, ws: &StudioWorkspace) {
        let desk = Some((ws.arena.project_generation, ws.mode));
        if self.desk != desk {
            self.recent.clear();
            self.desk = desk;
        }
    }

    fn record(&mut self, value: Reprise) {
        if self.recent.front() == Some(&value) {
            return;
        }
        self.recent.retain(|&m| m != value);
        self.recent.truncate(8);
        self.recent.push_front(value);
    }
}

impl Desk {
    pub(super) fn clear_history(&mut self) {
        self.reel = Reel::default();
    }

    pub(super) fn begin(&mut self, ws: &StudioWorkspace) {
        self.reel.reset_if_needed(ws);
    }

    pub(super) fn visible(&self) -> Option<&Arc<RenderImage>> {
        self.sketch.as_ref()?.image.as_ref()
    }
}

impl GpuPreviewPipeline {
    pub(super) fn record_composition(
        &mut self,
        ws: &StudioWorkspace,
        scene: &StageCompositeParams,
    ) {
        // The assignment can change several times between draws. Use only
        // completed Program frames with a real backing picture, never the
        // armed target, stalled grace frames or a temporary capture.
        if self.program_image.is_none()
            || self.program_black()
            || self.program_fault()
            || self.live_stage_layer(ws).is_some()
            || self.waiting_for_scene()
            || self.holding_for_media_failure()
            || self.phrase_auditioning()
            || ws.arena.take_active
            || ws.arena.show_test_card
            || ws.arena.freeze_hold
            || scene.blackout
            || scene.master_opacity <= 0.
        {
            return;
        }
        let Some(value) = Reprise::capture(ws) else {
            return;
        };
        if self.storyboard.reel.recent.front() == Some(&value) {
            return;
        }
        // A different row can cover a failed file. Do not record that
        // partial result as a complete, reusable combination.
        if STAGE_LAYERS.iter().enumerate().any(|(i, &layer)| {
            value
                .at(i)
                .and_then(|col| ws.clip_matrix.slot(layer, col))
                .is_some_and(|slot| slot.media_path.is_some() && !self.picture_uploaded(ws, layer))
        }) {
            return;
        }
        self.storyboard.reel.record(value);
    }

    pub(crate) fn recent_program(
        &self,
        ws: &StudioWorkspace,
    ) -> impl Iterator<Item = Reprise> + '_ {
        let desk = Some((ws.arena.project_generation, ws.mode));
        self.storyboard
            .reel
            .recent
            .iter()
            .copied()
            .filter(move |_| self.storyboard.reel.desk == desk)
    }

    /// Poster identity must still belong to this assignment, including
    /// between a drop onto the pad and the next media housekeeping tick.
    pub(crate) fn board_poster(&self, ws: &StudioWorkspace, key: Key) -> Option<&Arc<RenderImage>> {
        let slot = ws.clip_matrix.slot(key.0, key.1)?;
        if slot.media_path.is_none()
            || slot.offline_path.is_some()
            || self.poster_epochs.get(&key) != Some(&slot.transport.media_epoch)
        {
            return None;
        }
        self.custom_thumbs.get(&key)
    }

    pub(crate) fn start_sketch(
        &mut self,
        ws: &StudioWorkspace,
        check: ColumnCheck,
        time: f32,
        now: Instant,
    ) -> Result<u64, SketchError> {
        self.begin_sketch(ws, check, time, now, false)
    }

    pub(crate) fn start_column_motion(
        &mut self,
        ws: &StudioWorkspace,
        check: ColumnCheck,
        time: f32,
        now: Instant,
    ) -> Result<u64, SketchError> {
        if ws.mode != StudioMode::Authoring
            || check.reprise.is_some()
            || self.auto_program_shot(ws).is_some()
            || self.phrase_auditioning()
        {
            return Err(SketchError::Unsupported);
        }
        self.begin_sketch(ws, check, time, now, true)
    }

    fn begin_sketch(
        &mut self,
        ws: &StudioWorkspace,
        check: ColumnCheck,
        time: f32,
        now: Instant,
        motion: bool,
    ) -> Result<u64, SketchError> {
        self.stop_sketch();
        if self.program_fault() || self.live_stage_layer(ws).is_some() {
            return Err(SketchError::Unsupported);
        }
        let scene =
            program::review_scene(ws, &check, time, 0., self.audio_signal, &self.audio_motion)
                .ok_or(SketchError::Unsupported)?;
        let mut posters: Posters = Default::default();
        let mut stamps = [None; 4];
        let mut files: [Option<motion::File>; 4] = Default::default();
        for (i, lane) in check.lanes.iter().enumerate() {
            // A bypassed, solo-excluded, faded or crossfaded-out lane
            // does not need its own decoder. ColumnCheck tracks visibility.
            if !scene.layers[i].active || (motion && !lane.visible) {
                continue;
            }
            // A kept layer may be playing in a different Deck. Never index
            // its art with the destination of a neighbouring layer.
            let column = match lane.action {
                LaneAction::Launch => check.target(lane).ok_or(SketchError::Changed)?,
                LaneAction::KeepManual | LaneAction::KeepIncompatible | LaneAction::KeepRunning => {
                    lane.current.ok_or(SketchError::Changed)?
                }
                _ => return Err(SketchError::Changed),
            };
            let key = (lane.layer, column);
            let slot = ws
                .clip_matrix
                .slot(key.0, key.1)
                .ok_or(SketchError::Changed)?;
            let Some(path) = slot.media_path.as_deref() else {
                continue;
            };
            if motion {
                files[i] = Some(motion::File::capture(ws, key, path, lane.action)?);
            }
            let Some(image) = self.board_poster(ws, key) else {
                if motion {
                    continue; // The private reader can supply an uncached file.
                }
                return Err(SketchError::MissingPoster);
            };
            let bytes = image.as_bytes(0).ok_or(SketchError::MissingPoster)?;
            let size = image.size(0);
            let (w, h) = (u32::from(size.width), u32::from(size.height));
            if w == 0
                || h == 0
                || w > 2048
                || h > 2048
                || w * h > 1024 * 1024
                || bytes.len() != (w * h * 4) as usize
            {
                return Err(SketchError::MissingPoster);
            }
            stamps[i] = Some((key, image.id));
            posters[i] = Some((w, h, Arc::new(bytes.to_vec())));
        }
        if self.storyboard.worker.is_none() {
            self.storyboard.worker = Some(Worker::start()?);
        }
        self.storyboard.sequence = self.storyboard.sequence.wrapping_add(1);
        let ticket = self.storyboard.sequence;
        // Rapid scans across column headers should never start a decoder.
        let started = if motion && files.iter().any(Option::is_some) {
            now + Duration::from_millis(180)
        } else {
            now
        };
        self.storyboard.sketch = Some(Box::new(Sketch {
            ticket,
            check,
            session: motion.then(|| motion::Session::new(ws, files)),
            started,
            due: started,
            posters,
            stamps,
            image: None,
            size: ws.arena.program_size(),
        }));
        if let Err(e) = self.poll_sketch(ws, &check, ticket, time, now) {
            self.stop_sketch();
            return Err(e);
        }
        Ok(ticket)
    }

    // An in-flight job is allowed to finish. A late image never replaces a
    // new column, even if the user reopened the same one in the meantime.
    pub(crate) fn stop_sketch(&mut self) {
        if let Some(mut sketch) = self.storyboard.sketch.take() {
            self.pending_drops.extend(sketch.image.take());
        }
    }

    pub(crate) fn sketch_view(&self, ticket: u64) -> Option<(Option<Arc<RenderImage>>, bool)> {
        let sketch = self
            .storyboard
            .sketch
            .as_ref()
            .filter(|s| s.ticket == ticket)?;
        Some((
            sketch.image.clone(),
            sketch.stamps.iter().any(Option::is_some),
        ))
    }

    /// None is the explicit poster-only sketch. A motion review can still
    /// show art for a failed source, which the header must disclose.
    pub(crate) fn column_motion(&self, ticket: u64) -> Option<bool> {
        self.storyboard.sketch.as_ref()
            .filter(|sketch| sketch.ticket == ticket)?
            .session.as_ref().map(|session| !session.fallback)
    }

    pub(crate) fn poll_sketch(
        &mut self,
        ws: &StudioWorkspace,
        check: &ColumnCheck,
        ticket: u64,
        time: f32,
        now: Instant,
    ) -> Result<(), SketchError> {
        let sketch = self
            .storyboard
            .sketch
            .as_ref()
            .filter(|s| s.ticket == ticket && s.check == *check)
            .ok_or(SketchError::Changed)?;
        if self.program_fault()
            || self.live_stage_layer(ws).is_some()
            || ws.arena.program_size() != sketch.size
            || sketch.session.as_ref().is_some_and(|session| {
                !session.current(ws)
                    || self.auto_program_shot(ws).is_some()
                    || self.phrase_auditioning()
            })
            || sketch.stamps.iter().flatten().any(|&(key, id)| {
                self.board_poster(ws, key)
                    .is_none_or(|image| image.id != id)
            })
        {
            return Err(SketchError::Changed);
        }
        let worker = self.storyboard.worker.as_mut().ok_or(SketchError::Busy)?;
        let reply = match worker.collect() {
            Ok(r) => r,
            Err(e) => {
                self.storyboard.worker = None;
                return Err(e);
            }
        };
        let sketch = self
            .storyboard
            .sketch
            .as_mut()
            .ok_or(SketchError::Changed)?;
        if let Some(result) = reply.filter(|r| r.ticket == ticket) {
            let motion::Sample::Frame { frame, fallback } = result.sample? else {
                // A second file starts on another tick, never in this batch.
                sketch.due = sketch.due.max(now + Duration::from_millis(80));
                return Ok(());
            };
            if let Some(session) = &mut sketch.session {
                session.fallback = fallback;
            }
            let image = bgra_frame_to_render_image(frame).ok_or(SketchError::Busy)?;
            self.pending_drops.extend(sketch.image.replace(image));
            // Avoid saturating a CPU core on complex stacks. The rate is
            // bounded even if the main desk is repainting at 144 Hz.
            sketch.due = sketch
                .due
                .max(now + result.elapsed.min(Duration::from_secs(1)) * 2);
        }
        if worker.busy || now < sketch.due {
            return Ok(());
        }
        let elapsed = now.saturating_duration_since(sketch.started).as_secs_f32();
        let scene = program::review_scene(
            ws,
            check,
            time,
            elapsed,
            self.audio_signal,
            &self.audio_motion,
        )
        .ok_or(SketchError::Changed)?;
        let loaded = self.last_render_ms > 20.;
        let tier = if loaded { [192, 108] } else { [320, 180] };
        worker
            .input
            .try_send(Request {
                ticket,
                scene,
                posters: sketch.posters.clone(),
                plan: sketch.session.as_ref().map(|session| session.plan.clone()),
                elapsed,
                size: crate::workspace::monitor_size(sketch.size, tier),
            })
            .map_err(|_| SketchError::Busy)?;
        worker.busy = true;
        sketch.due = now + Duration::from_millis(if loaded { 260 } else { 125 });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_history_tracks_only_finished_draws_not_picks_stalls_or_hidden_pictures() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        pipe.output_tick(&ws, 0.1, false);
        let first = pipe.recent_program(&ws).next().unwrap();
        assert_eq!(first.at(0), Some(0));
        ws.select_clip_for_preview(0, 1).unwrap();
        pipe.output_tick(&ws, 0.2, true);
        assert_eq!(pipe.recent_program(&ws).count(), 1);
        ws.arena.freeze_hold = true;
        ws.trigger_clip_live(0, 1).unwrap();
        pipe.output_tick(&ws, 0.3, false);
        assert_eq!(pipe.recent_program(&ws).next(), Some(first));
        ws.arena.freeze_hold = false;
        ws.arena.blackout = true;
        pipe.output_tick(&ws, 0.4, false);
        ws.arena.blackout = false;
        pipe.program_retry = Some(Instant::now() + Duration::from_secs(2));
        pipe.output_tick(&ws, 0.5, true);
        assert_eq!(pipe.recent_program(&ws).count(), 1);
        pipe.program_retry = None;
        pipe.output_tick(&ws, 0.6, true);
        assert_eq!(pipe.recent_program(&ws).count(), 2);
        assert_eq!(pipe.recent_program(&ws).next().unwrap().at(0), Some(1));
        ws.trigger_clip_live(0, 0).unwrap();
        pipe.output_tick(&ws, 0.7, false);
        assert_eq!(pipe.recent_program(&ws).next(), Some(first));
        assert_eq!(pipe.recent_program(&ws).count(), 2);
        ws.mode = StudioMode::OnAir;
        assert_eq!(pipe.recent_program(&ws).count(), 0);
        pipe.output_tick(&ws, 0.8, false);
        assert_eq!(pipe.recent_program(&ws).count(), 1);
        assert_eq!(pipe.recent_program(&StudioWorkspace::new()).count(), 0);
        pipe.reset_media();
        assert_eq!(pipe.recent_program(&ws).count(), 0);
    }

    #[test]
    fn sketch_late_reply_can_never_take_over_another_board_or_either_bus() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        pipe.output_tick(&ws, 0.12, true);
        let pgm = pipe.program_image.clone().unwrap();
        let preview = pipe.preview_image.as_ref().map(|v| v.id);
        let first = ws.column_check(1, Default::default());
        let second = ws.column_check(2, Default::default());
        let serial = ws.take_serial();
        let now = Instant::now();
        let old = pipe.start_sketch(&ws, first, 1., now).unwrap();
        pipe.stop_sketch();
        let ticket = pipe.start_sketch(&ws, second, 1., now).unwrap();
        assert_ne!(ticket, old);
        assert!(pipe.sketch_view(old).is_none());
        assert_eq!(
            pipe.poll_sketch(&ws, &first, old, 1., now),
            Err(SketchError::Changed)
        );
        let timeout = now + Duration::from_secs(12);
        let image = loop {
            let actual = Instant::now();
            assert!(actual < timeout);
            pipe.poll_sketch(&ws, &second, ticket, 1., actual).unwrap();
            if let Some((Some(image), false)) = pipe.sketch_view(ticket) {
                break image;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(image.as_bytes(0).unwrap().len() <= 320 * 180 * 4);
        assert!(Arc::ptr_eq(&pgm, pipe.program_image.as_ref().unwrap()));
        assert_eq!(preview, pipe.preview_image.as_ref().map(|v| v.id));
        assert_eq!(ws.take_serial(), serial);
        assert_eq!(ws.column_check(2, Default::default()), second);
        pipe.remember_presented();
        pipe.stop_sketch();
        pipe.retire_unpresented();
        assert!(pipe.sketch_view(ticket).is_none());
        assert!(
            pipe.pending_drops
                .iter()
                .any(|img| Arc::ptr_eq(img, &image))
        );
    }

    #[test]
    fn sketch_uses_only_bound_posters_and_rejects_changed_art() {
        let mut ws = StudioWorkspace::new();
        let mut pipe = GpuPreviewPipeline::new();
        let key = (0, 1);
        ws.assign_slot_media(
            0,
            1,
            "no-open.mp4".into(),
            "Cold".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        let check = ws.column_check(1, Default::default());
        let now = Instant::now();
        assert_eq!(
            pipe.start_sketch(&ws, check, 1., now),
            Err(SketchError::MissingPoster)
        );
        assert!(pipe.storyboard.worker.is_none());
        let picture = || bgra_bytes_to_render_image(2, 1, [7, 53, 100, 255].repeat(2)).unwrap();
        pipe.custom_thumbs.insert(key, picture());
        assert_eq!(
            pipe.start_sketch(&ws, check, 1., now),
            Err(SketchError::MissingPoster)
        );
        let epoch = ws.clip_matrix.slot(0, 1).unwrap().transport.media_epoch;
        pipe.poster_epochs.insert(key, epoch);
        let token = pipe.start_sketch(&ws, check, 1., now).unwrap();
        assert!(pipe.sketch_view(token).unwrap().1);
        pipe.custom_thumbs.insert(key, picture());
        assert_eq!(
            pipe.poll_sketch(&ws, &check, token, 1., now),
            Err(SketchError::Changed)
        );
        assert!(pipe.playback.frame(key).is_none());
        assert!(pipe.program_image.is_none() && pipe.preview_image.is_none());
        assert!(pipe.ordinary_preview.is_none());
        pipe.reset_media();
        assert!(pipe.sketch_view(token).is_none());
    }
}
