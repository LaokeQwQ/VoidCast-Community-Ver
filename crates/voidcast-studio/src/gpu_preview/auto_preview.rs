//! Operator-only AutoShow monitor. One in-flight request, one private desk
//! and at most one bounded, silent software decoder per row. No Program
//! texture, TAKE stamp, device, output or transport is shared with the worker.
//! The separately armed live route below only accepts a cue, never its pixels.
use super::*;
use crate::autoshow::{AutoFx, AutoShow, Cue, Transition};
use crate::workspace::{ClipPlayMode, ClipTransport, StudioMode};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use voidcast_native::media::LocalMediaPlayer;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Identity {
    mode: StudioMode,
    project: u64,
    revision: u64,
    serial: u64,
    size: [u32; 2],
    order: [u8; 4],
    rows: [Option<(u32, u64, u64)>; 4],
    routes: [(f32, bool, bool, CrossfaderBus); 4],
    pad_gains: [f32; 4],
    master: f32,
    cross: f32,
    knobs: [f32; 8],
    clips: [Option<(f32, f32)>; 4],
}
impl Identity {
    pub(crate) fn read(ws: &StudioWorkspace) -> Self {
        let a = &ws.arena;
        Self {
            mode: ws.mode,
            project: a.project_generation,
            revision: ws.auto_show.as_ref().map_or(0, AutoShow::revision),
            serial: ws.take_serial(),
            size: a.program_size(),
            order: ws.layer_indices(),
            rows: STAGE_LAYERS.map(|layer| {
                ws.running_slot(layer)
                    .map(|s| (s.id, s.transport.generation, s.transport.media_epoch))
            }),
            pad_gains: STAGE_LAYERS.map(|l| ws.auto_layer_gain(l)),
            routes: STAGE_LAYERS.map(|layer| {
                let l = usize::from(layer);
                let strip = &a.layer_strips[l];
                (
                    ws.clip_matrix.layer_opacity.get(l).copied().unwrap_or(0.),
                    strip.solo,
                    strip.bypassed,
                    strip.bus,
                )
            }),
            master: a.master_opacity,
            cross: a.crossfader,
            knobs: a.knobs.each_ref().map(|k| k.value),
            clips: STAGE_LAYERS.map(|l| {
                let c = ws.running_slot(l)?.column;
                let t = ws.clip_transport((l, c))?;
                Some((t.speed, t.opacity))
            }),
        }
    }
}

/// Frame-local adjustments only. Never add a slot, change a fader, launch
/// an effect clip or inject a beat into MIDI, analysis or the desk clock.
#[derive(Clone, Copy)]
pub(crate) struct Shot {
    pub cue: Cue,
    pub ms: u32,
    pub bar: f32,
}
impl Shot {
    fn progress(self) -> f32 {
        if self.cue.transition == Transition::Fade && self.cue.fade_ms > 0 {
            (self.ms.saturating_sub(self.cue.at_ms) as f32 / self.cue.fade_ms as f32).min(1.)
        } else {
            1.
        }
    }
    pub(super) fn apply(self, scene: &mut StageCompositeParams) {
        if scene.blackout || scene.global_bypass {
            return;
        }
        // Pad gains already belong to the committed mix. Only frame-local
        // pulse FX run here; dropping Live must release them immediately.
        let pulse = (1. - self.bar.rem_euclid(1.)).powi(3);
        let wet = self.cue.intensity.clamp(0., 1.) * (0.65 + 0.35 * pulse);
        if wet <= 0. {
            return;
        }
        let fx = &mut scene.fx;
        match self.cue.fx {
            AutoFx::Off => {}
            AutoFx::Bloom => fx.bloom_intensity = (fx.bloom_intensity + wet * 1.1).min(2.5),
            AutoFx::Mirror => {
                fx.mirror_mix = if fx.mirror_x {
                    fx.mirror_mix.max(wet)
                } else {
                    wet
                };
                fx.mirror_x = true;
            }
            AutoFx::Glitch => {
                fx.glitch_tear = fx.glitch_tear.max(0.45 * wet);
                fx.rgb_shift_enabled = true;
                fx.rgb_shift_px = (fx.rgb_shift_px + wet * 4.).min(16.);
            }
            AutoFx::Kaleidoscope => {
                if fx.kaleidoscope_segments >= 2. {
                    fx.kaleidoscope_mix = fx.kaleidoscope_mix.max(wet);
                } else {
                    fx.kaleidoscope_segments = 6.;
                    fx.kaleidoscope_mix = wet;
                }
            }
        }
    }
}

/// Live fades always start at the last delivered Program image. Never read
/// from an isolated monitor or from a cue decoder that is still warming.
struct Live {
    identity: Identity,
    shot: Shot,
    from: Option<Arc<RenderImage>>,
}

#[derive(Default)]
pub(super) struct Bus {
    pub(super) image: Option<Arc<RenderImage>>,
    live: Option<Live>,
    session: Option<Monitor>,
    worker: Option<Worker>,
}

impl GpuPreviewPipeline {
    pub(crate) fn auto_release(&mut self) {
        self.auto_bus.live = None;
        self.auto_bus.session = None;
        self.pending_drops.extend(self.auto_bus.image.take());
    }
    pub(crate) fn auto_monitor(&self) -> Option<Arc<RenderImage>> {
        self.auto_bus.image.clone()
    }
    pub(crate) fn auto_program(&mut self, identity: Identity, shot: Shot) {
        let from = if shot.progress() >= 1. || self.program_black {
            None
        } else if let Some(prev) = self
            .auto_bus
            .live
            .as_mut()
            .filter(|s| s.shot.cue.at_ms == shot.cue.at_ms)
        {
            prev.from.take()
        } else {
            self.program_image.clone()
        };
        self.auto_bus.live = Some(Live {
            identity,
            shot,
            from,
        });
    }

    // Revalidate at draw too: a handoff, emergency or project switch can
    // occur between the transport tick and a desk-only repaint.
    pub(super) fn auto_program_shot(&self, ws: &StudioWorkspace) -> Option<Shot> {
        let live = self.auto_bus.live.as_ref()?;
        let a = &ws.arena;
        (ws.auto_editor_unlocked()
            && !a.take_active
            && !a.blackout
            && !a.freeze_hold
            && !a.show_test_card
            && !a.global_bypass
            && a.audition.draft.is_none()
            && !self.phrase_auditioning()
            && self.live_stage_layer(ws).is_none()
            && live.identity == Identity::read(ws))
        .then_some(live.shot)
    }
    pub(super) fn auto_fade(&self, frame: &mut RenderedFrame) {
        let Some(live) = self.auto_bus.live.as_ref() else {
            return;
        };
        let Some(from) = live.from.as_ref() else {
            return;
        };
        let size = from.size(0);
        if frame.width != u32::from(size.width) || frame.height != u32::from(size.height) {
            return;
        }
        let Some(before) = from
            .as_bytes(0)
            .filter(|pixels| pixels.len() == frame.bgra.len())
        else {
            return;
        };
        let strength = Self::mix_weight(live.shot.progress());
        for (dst, &old) in frame.bgra.iter_mut().zip(before) {
            *dst = Self::mix_channel(old, *dst, strength);
        }
    }
    pub(super) fn auto_fading(&self) -> bool {
        self.auto_bus
            .live
            .as_ref()
            .is_some_and(|s| s.from.is_some())
    }

    pub(crate) fn auto_begin_monitor(&mut self, now: Instant) -> Result<(), ()> {
        self.stop_sketch();
        self.auto_release();
        if self.auto_bus.worker.is_none() {
            self.auto_bus.worker = Some(Worker::start()?);
        }
        self.auto_bus.session = Some(Monitor {
            cancel: Arc::default(),
            due: now,
            first: true,
        });
        Ok(())
    }

    /// Polling is non-blocking. Starting another rehearsal cannot create
    /// another decoder pool or make the last job visible in the new session.
    pub(crate) fn auto_poll_monitor(
        &mut self,
        ws: &StudioWorkspace,
        shot: Shot,
        now: Instant,
    ) -> Result<Option<u32>, ()> {
        let bus = &mut self.auto_bus;
        let session = bus.session.as_mut().ok_or(())?;
        let worker = bus.worker.as_mut().ok_or(())?;
        let mut shown = None;
        if worker.busy {
            match worker.output.try_recv() {
                Ok(reply) => {
                    worker.busy = false;
                    if Arc::ptr_eq(&reply.cancel, &session.cancel) {
                        let image = reply.frame.and_then(bgra_frame_to_render_image).ok_or(())?;
                        self.pending_drops.extend(bus.image.replace(image));
                        session.due = session
                            .due
                            .max(now + reply.cost.min(Duration::from_millis(180)));
                        shown = Some(reply.ms);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    bus.worker = None;
                    return Err(());
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
            }
        }
        if now >= session.due {
            let loaded = self.last_render_ms > 20.;
            let tier = if loaded { [192, 108] } else { [320, 180] };
            let request = Request {
                cancel: session.cancel.clone(),
                desk: session.first.then(|| Box::new(ws.clone())),
                shot,
                audio: self.audio_signal,
                size: crate::workspace::monitor_size(ws.arena.program_size(), tier),
            };
            if worker.input.try_send(request).is_err() {
                bus.worker = None;
                return Err(());
            }
            worker.busy = true;
            session.first = false;
            session.due = now + Duration::from_millis(if loaded { 170 } else { 84 });
        }
        Ok(shown)
    }
}

struct Monitor {
    cancel: Arc<AtomicBool>,
    first: bool,
    due: Instant,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct Request {
    cancel: Arc<AtomicBool>,
    desk: Option<Box<StudioWorkspace>>,
    shot: Shot,
    audio: program::AudioSignal,
    size: [u32; 2],
}
struct Reply {
    cancel: Arc<AtomicBool>,
    frame: Option<RenderedFrame>,
    ms: u32,
    cost: Duration,
}
struct Worker {
    input: SyncSender<Request>,
    output: Receiver<Reply>,
    busy: bool,
}
impl Worker {
    fn start() -> Result<Self, ()> {
        let (input, jobs) = mpsc::sync_channel::<Request>(1);
        let (results, output) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("autoshow-monitor".into())
            .spawn(move || {
                let mut desk: Option<Desk> = None;
                loop {
                    if desk
                        .as_ref()
                        .is_some_and(|d| d.cancel.load(Ordering::Acquire))
                    {
                        desk = None;
                    }
                    let request = if desk.is_none() {
                        let Ok(job) = jobs.recv() else {
                            break;
                        };
                        job
                    } else {
                        match jobs.recv_timeout(Duration::from_millis(100)) {
                            Ok(job) => job,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        }
                    };
                    let start = Instant::now();
                    let Request {
                        cancel,
                        desk: initial,
                        shot,
                        audio,
                        size,
                    } = request;
                    if let Some(ws) = initial {
                        desk = Some(Desk::new(ws, cancel.clone()));
                    }
                    let frame = desk
                        .as_mut()
                        .filter(|d| Arc::ptr_eq(&d.cancel, &cancel))
                        .and_then(|d| d.render(shot, audio, size));
                    if results
                        .send(Reply {
                            cancel,
                            frame,
                            ms: shot.ms,
                            cost: start.elapsed(),
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| ())?;
        Ok(Self {
            input,
            output,
            busy: false,
        })
    }
}

type Pixels = (u32, u32, Arc<Vec<u8>>);
pub(super) struct Video {
    player: LocalMediaPlayer,
    pixels: Pixels,
    opened: Instant,
    start: f32,
}
impl Video {
    // The hover decoder is a silent local FFmpeg reader capped at 512×288
    // and 12 fps. It deliberately has no connection to Playback's loop cache.
    fn open(path: &Path, clip: ClipTransport, cancel: &AtomicBool) -> Option<Self> {
        let (lo, hi) = clip.range();
        // Seeking exactly to the end of a one-shot has no decodable frame.
        let tail = (1. / (12. * clip.duration.max(0.01))).min(hi - lo);
        let start = clip.head.clamp(lo, (hi - tail).max(lo));
        let mut player = LocalMediaPlayer::open_hover_at(path, (start, hi), cancel).ok()?;
        player.set_speed(clip.speed);
        let pixels = player.poll_latest_frame()?;
        if !clip.playing {
            player.pause();
        }
        Some(Self {
            player,
            pixels,
            opened: Instant::now(),
            start,
        })
    }

    /// Both operator monitors use the same bounded path. Call on the private
    /// worker only. The caller drops the reader when the row identity changes.
    /// elapsed is this frame's timeline delta, never the age of a decoder.
    pub(super) fn advance(
        video: &mut Option<Self>,
        path: &Path,
        clip: &mut ClipTransport,
        elapsed: f32,
        beat: f32,
        cancel: &AtomicBool,
    ) -> Option<Pixels> {
        if cancel.load(Ordering::Acquire) || !elapsed.is_finite() || elapsed < 0. {
            return None;
        }
        let stopped = || cancel.load(Ordering::Acquire);
        let mut local = None;
        if video.is_none() {
            local = Some(crate::smart_assist::portable::open_local_media(
                path, &stopped,
            )?);
            // A scrub may land minutes into a clip whose duration has never
            // been probed on Program. Static frames don't need FFmpeg.
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if elapsed > 0.25 && !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp") {
                if let Ok(meta) =
                    voidcast_native::media::probe_media_metadata_with_cancel(path, cancel)
                {
                    if meta.duration_sec.is_finite() && meta.duration_sec > 0. {
                        clip.duration = meta.duration_sec;
                    }
                }
            }
        }
        let (lo, hi) = clip.range();
        let speed = clip.speed.clamp(0.1, 4.);
        let wrap = clip.mode == ClipPlayMode::Loop
            && clip.playing
            && clip.head + elapsed * speed / clip.duration.max(0.01) >= hi;
        clip.advance_procedural(elapsed, beat);
        if !clip.head.is_finite() {
            clip.head = lo;
        }
        // Hover readers intentionally end after FIVE seconds of source.
        // Renew on either clock, not only at the end of the full clip. This
        // also covers long GIFs and a worker that skipped a slow frame. Bound
        // relaunches on very short loops and never re-open a paused still.
        if video.as_ref().is_some_and(|v| {
            let age = v.opened.elapsed();
            let end_of_sample =
                age.as_secs_f32() * speed >= 4.8 || (clip.head - v.start) * clip.duration >= 4.8;
            v.player.metadata().is_animated
                && !v.player.is_paused()
                && age >= Duration::from_millis(250)
                && (wrap || end_of_sample)
        }) {
            *video = None;
        }
        if video.is_none() {
            if local.is_none() {
                local = Some(crate::smart_assist::portable::open_local_media(
                    path, &stopped,
                )?);
            }
            let opened = Video::open(path, *clip, cancel)?;
            let duration = opened.player.metadata().duration_sec;
            if duration > 0. && duration.is_finite() {
                clip.duration = duration;
            }
            *video = Some(opened);
        }
        drop(local);
        let v = video.as_mut()?;
        if stopped() || v.player.playback_error().is_some() {
            return None;
        }
        if let Some(pixels) = v.player.poll_latest_frame() {
            v.pixels = pixels;
        }
        if !clip.playing || clip.mode == ClipPlayMode::Pause {
            v.player.pause();
        } else if v.player.is_paused() {
            v.player.resume();
        }
        Some(v.pixels.clone())
    }
}

struct Desk {
    ws: Box<StudioWorkspace>,
    cancel: Arc<AtomicBool>,
    videos: [Option<Video>; 4],
    last_ms: Option<u32>,
    last_cue: Option<u32>,
    last: Option<RenderedFrame>,
    fade: Option<RenderedFrame>,
    motion: program::AudioMotion,
}
impl Desk {
    fn new(mut ws: Box<StudioWorkspace>, cancel: Arc<AtomicBool>) -> Self {
        // Keep authored inspector values but detach the *private* cursor.
        if let Some((l, c)) = ws.arena.selected_clip {
            if let Some(clip) = ws.clip_transport((l, c)) {
                if let Some(slot) = ws.clip_matrix.slot_mut(l, c) {
                    slot.transport = clip;
                }
            }
        }
        ws.arena.selected_clip = None;
        ws.arena.piano_flash = Default::default();
        Self {
            ws,
            cancel,
            videos: Default::default(),
            last_ms: None,
            last_cue: None,
            last: None,
            fade: None,
            motion: Default::default(),
        }
    }

    fn render(
        &mut self,
        shot: Shot,
        audio: program::AudioSignal,
        size: [u32; 2],
    ) -> Option<RenderedFrame> {
        if self.cancel.load(Ordering::Acquire) {
            return None;
        }
        let ws = &mut self.ws;
        let before = STAGE_LAYERS.map(|layer| ws.running_slot(layer).map(|s| s.column));
        let mut targets = before;
        let prev = self.last_ms.unwrap_or(0);
        let mut since = [prev; 4];
        let mut restarted = [false; 4];
        let mut inherited = [None; 4];
        // Seeking to a section or skipping a slow decode must preserve the
        // last assignments and their uninterrupted per-source playheads.
        if self.last_cue != Some(shot.cue.at_ms) {
            if let Some(show) = ws.auto_show.as_ref() {
                for cue in show.cues().take_while(|c| c.at_ms <= shot.ms) {
                    if self.last_cue.is_some_and(|ms| cue.at_ms <= ms) {
                        continue;
                    }
                    for i in 0..4 {
                        if cue.columns[i].is_some() {
                            inherited[i] = Some(cue.opacity[i]);
                        }
                        if cue.columns[i].is_some() && targets[i] != cue.columns[i] {
                            targets[i] = cue.columns[i];
                            since[i] = cue.at_ms;
                            restarted[i] = true;
                        }
                    }
                }
            }
            let mut launch = shot.cue;
            for i in 0..4 {
                if let (None, Some(gain)) = (launch.columns[i], inherited[i]) {
                    launch.columns[i] = targets[i];
                    launch.opacity[i] = gain;
                }
            }
            // Seeking across A -> B -> A must restart A at the most recent
            // assignment, not continue the A that happened to be on the desk.
            for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
                if restarted[i] && before[i] == targets[i] {
                    ws.eject_arena_layer(layer);
                    self.videos[i] = None;
                }
            }
            if !ws.commit_auto_cue(&launch, Default::default()) {
                return None;
            }
            self.fade = if shot.progress() < 1. {
                self.last.take()
            } else {
                None
            };
            self.last_cue = Some(shot.cue.at_ms);
        }
        self.last_ms = Some(shot.ms);
        ws.arena.fx_clock = Some(shot.bar);
        ws.arena.beat_phase = shot.bar.rem_euclid(1.);
        let mut media: [Option<Pixels>; 4] = Default::default();
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            if self.cancel.load(Ordering::Acquire) {
                return None;
            }
            let Some(current) = ws.running_slot(layer) else {
                continue;
            };
            let column = current.column;
            if current.manual_only() || current.effect_clip.is_some() {
                continue;
            }
            let slot = ws.clip_matrix.slot_mut(layer, column)?;
            let clip = &mut slot.transport;
            let elapsed = shot.ms.saturating_sub(since[i]) as f32 * 0.001;
            let Some(path) = slot.media_path.as_deref() else {
                clip.advance_procedural(elapsed, ws.arena.beat_phase);
                continue;
            };
            let path = Path::new(path);
            if before[i] != Some(column) {
                self.videos[i] = None;
            }
            media[i] = Some(Video::advance(
                &mut self.videos[i],
                path,
                clip,
                elapsed,
                ws.arena.beat_phase,
                &self.cancel,
            )?);
        }
        let time = shot.ms as f32 * 0.001;
        self.motion
            .advance(audio, time, ws.arena.beat_response.sensitivity);
        let mut scene =
            program::base_scene(ws, time, None, None, None, audio, None, Some(&self.motion));
        for (i, l) in STAGE_LAYERS.into_iter().enumerate() {
            if ws.running_slot(l).is_some_and(|s| s.lyrics.is_some()) && scene.layers[i].active {
                return None;
            }
        }
        shot.apply(&mut scene);
        let mut frame = voidcast_native::renderer::render_storyboard(&scene, &media, size)?;
        if shot.progress() < 1. {
            if let Some(base) = &self.fade {
                GpuPreviewPipeline::dissolve(&mut frame, base, 1. - shot.progress());
            }
        } else {
            self.fade = None;
        }
        self.last = Some(frame.clone());
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shot(ms: u32) -> Shot {
        Shot {
            ms,
            bar: ms as f32 * 0.002,
            cue: Cue {
                at_ms: 0,
                columns: [Some(1), Some(2), None, None],
                opacity: [1., 0.65, 1., 1.],
                transition: Transition::Cut,
                fade_ms: 0,
                fx: AutoFx::Glitch,
                intensity: 0.6,
            },
        }
    }
    #[test]
    fn auto_preview_moves_real_generators_with_layer_racks_and_never_touches_the_desk() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.clip_speed = 2.;
        ws.arena.clip_scale = 1.25;
        ws.arena.layer_effects[1] = vec![crate::fx::new_slot(4).unwrap()];
        let slots = ws.clip_matrix.slots.clone();
        let before = Identity::read(&ws);
        let original = program::scene(&ws, 1., None, None, None);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut preview = Desk::new(Box::new(ws.clone()), cancel.clone());
        let a = preview
            .render(shot(0), Default::default(), [64, 36])
            .unwrap();
        let b = preview
            .render(shot(250), Default::default(), [64, 36])
            .unwrap();
        assert!(a.bgra != b.bgra);
        let mut params = program::timeline_scene(
            &preview.ws,
            shot(250),
            Default::default(),
            &Default::default(),
        );
        assert!(params.layers[0].active && params.layers[1].active);
        assert!(!params.layers[1].fx.rack.is_empty());
        assert!((params.layers[0].playhead - 0.125).abs() < 0.001);
        let dry = program::scene(&preview.ws, 0.25, None, Some((1, 2)), None);
        assert_eq!(params.layers[1].opacity, dry.layers[1].opacity * 0.65);
        shot(250).apply(&mut params);
        assert_eq!(params.layers[1].opacity, dry.layers[1].opacity * 0.65);
        assert!(params.fx.glitch_tear > 0.);
        assert_eq!(params.beat_phase, 0.5);
        assert_eq!(
            voidcast_native::renderer::render_storyboard(&params, &Default::default(), [64, 36]),
            Some(b)
        );
        assert!(before == Identity::read(&ws));
        assert_eq!(slots, ws.clip_matrix.slots);
        assert_eq!(original, program::scene(&ws, 1., None, None, None));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        cancel.store(true, Ordering::Release);
        assert!(preview
            .render(shot(500), Default::default(), [64, 36])
            .is_none());
    }

    #[test]
    fn auto_release_drops_the_pulse_not_the_mix_or_cover() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let mut shot = shot(0);
        shot.cue.opacity[1] = 0.;
        assert!(ws.commit_auto_cue(&shot.cue, Default::default()));
        let mut gpu = GpuPreviewPipeline::new();
        gpu.auto_program(Identity::read(&ws), shot);
        let dry = program::scene(&ws, 0., None, None, None);
        let mut wet = program::timeline_scene(&ws, shot, Default::default(), &Default::default());
        gpu.auto_program_shot(&ws).unwrap().apply(&mut wet);
        assert!(wet.fx.glitch_tear > dry.fx.glitch_tear);
        assert_eq!(wet.layers[1].opacity, 0.);
        let sibling = program::scene(&ws, 0., None, Some((0, 0)), None);
        assert_eq!(sibling.layers[1].opacity, 0.);
        let preview = program::scene(&ws, 0., None, Some((1, 2)), None);
        assert!(preview.layers[1].opacity > 0.);
        let live = program::scene(&ws, 0., Some(1), None, None);
        assert!(live.layers[1].opacity > 0.);
        let mut moved = ws.clone();
        moved.clip_matrix.set_layer_opacity(1, 1.).unwrap();
        assert!(gpu.auto_program_shot(&moved).is_none());
        let mut replaced = ws.clone();
        replaced.assign_slot_shader(1, 2, 3, "Replacement").unwrap();
        assert!(gpu.auto_program_shot(&replaced).is_none());
        assert_eq!(
            program::scene(&replaced, 0., None, None, None).layers[1].opacity,
            0.
        );
        ws.arena.freeze_hold = true;
        assert!(gpu.auto_program_shot(&ws).is_none());
        ws.arena.blackout = true;
        gpu.auto_release();
        assert!(ws.arena.blackout && ws.arena.freeze_hold);
        ws.arena.freeze_hold = false;
        assert!(program::scene(&ws, 0., None, None, None).blackout);
        ws.arena.blackout = false;
        assert!(gpu.auto_program_shot(&ws).is_none());
        let out = gpu.source_scene(&ws, 0., None, None, gpu.auto_program_shot(&ws));
        assert_eq!(out.fx.glitch_tear, dry.fx.glitch_tear);
        assert_eq!(out.layers[1].opacity, 0.);
        assert_eq!(out.layers[0].opacity, dry.layers[0].opacity);
    }

    #[test]
    fn auto_seek_replays_the_last_assigned_gain_even_when_the_column_did_not_change() {
        use crate::autoshow::{SongAnalysis, Style};
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let mut score =
            AutoShow::generate(&ws, SongAnalysis::preset(120., 30_000), Style::Techno).unwrap();
        let mut first = shot(0);
        first.cue.opacity[1] = 0.;
        let mut next = shot(500);
        next.cue.at_ms = 500;
        next.cue.columns[1] = None;
        score.sections[0].cues = vec![first.cue, next.cue];
        ws.auto_show = Some(score);
        ws.trigger_clip_live(1, 2).unwrap();
        let mut desk = Desk::new(Box::new(ws.clone()), Arc::default());
        desk.render(next, Default::default(), [64, 36]).unwrap();
        assert_eq!(desk.ws.auto_layer_gain(1), 0.);
        assert_eq!(ws.auto_layer_gain(1), 1.);
        assert!(ws.running_slot(0).is_none());
    }

    #[test]
    fn auto_monitor_rejects_late_results_and_does_not_create_take_receipts() {
        let mut gpu = GpuPreviewPipeline::new();
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        let program = bgra_bytes_to_render_image(1, 1, vec![1, 4, 8, 255]).unwrap();
        let cue = bgra_bytes_to_render_image(1, 1, vec![5, 6, 3, 255]).unwrap();
        gpu.program_image = Some(program.clone());
        gpu.preview_image = Some(cue.clone());
        let now = Instant::now();
        gpu.auto_begin_monitor(now).unwrap();
        let cancel = gpu.auto_bus.session.as_ref().unwrap().cancel.clone();
        let (input, _jobs) = mpsc::sync_channel(1);
        let (results, output) = mpsc::sync_channel(1);
        gpu.auto_bus.worker = Some(Worker {
            input,
            output,
            busy: true,
        });
        gpu.auto_begin_monitor(now).unwrap();
        assert!(cancel.load(Ordering::Acquire));
        let stale = RenderedFrame {
            width: 1,
            height: 1,
            bgra: vec![0; 4],
        };
        results
            .send(Reply {
                cancel,
                frame: Some(stale),
                ms: 0,
                cost: Duration::ZERO,
            })
            .unwrap();
        assert_eq!(gpu.auto_poll_monitor(&ws, shot(0), now), Ok(None));
        assert!(gpu.auto_monitor().is_none());
        let cancel = gpu.auto_bus.session.as_ref().unwrap().cancel.clone();
        results
            .send(Reply {
                cancel,
                frame: Some(RenderedFrame {
                    width: 1,
                    height: 1,
                    bgra: vec![20; 4],
                }),
                ms: 360,
                cost: Duration::ZERO,
            })
            .unwrap();
        assert_eq!(gpu.auto_poll_monitor(&ws, shot(360), now), Ok(Some(360)));
        let visible = gpu.auto_monitor().unwrap();
        gpu.remember_presented();
        gpu.auto_release();
        gpu.retire_unpresented();
        assert!(gpu.pending_drops.iter().any(|img| img.id == visible.id));
        assert!(Arc::ptr_eq(&program, gpu.program_image.as_ref().unwrap()));
        assert!(Arc::ptr_eq(&cue, gpu.preview_image.as_ref().unwrap()));
        assert!(gpu.ordinary_preview.is_none());
        assert!(gpu.auto_program_shot(&ws).is_none());
    }

    #[test]
    fn auto_editor_shots_are_rejected_after_lock_even_with_the_current_cue() {
        use crate::autoshow::{SongAnalysis, Style};
        let mut ws = StudioWorkspace::new();
        let score =
            AutoShow::generate(&ws, SongAnalysis::preset(120., 30_000), Style::Techno).unwrap();
        let mut frame = shot(0);
        frame.cue = *score.cue_at(0).unwrap();
        ws.auto_show = Some(score);
        let mut gpu = GpuPreviewPipeline::new();
        gpu.auto_program(Identity::read(&ws), frame);
        ws.enter_on_air().unwrap();
        assert!(gpu.auto_program_shot(&ws).is_none());
        gpu.auto_program(Identity::read(&ws), frame);
        assert!(gpu.auto_program_shot(&ws).is_none());
        ws.hotfix.open = true;
        assert!(gpu.auto_program_shot(&ws).is_none());
        ws.hotfix.open = false;
        let mut wrong = frame;
        wrong.cue.at_ms += 1;
        gpu.auto_program(Identity::read(&ws), wrong);
        assert!(gpu.auto_program_shot(&ws).is_none());
        gpu.auto_program(Identity::read(&ws), frame);
        ws.exit_on_air();
        assert!(gpu.auto_program_shot(&ws).is_none());
    }

    #[test]
    fn auto_live_dissolve_uses_only_program_and_cannot_cross_a_cover_or_handoff() {
        let mut ws = StudioWorkspace::new();
        let mut gpu = GpuPreviewPipeline::new();
        let image =
            |value| bgra_bytes_to_render_image(1, 1, vec![value, value, value, 255]).unwrap();
        gpu.program_image = Some(image(16));
        gpu.preview_image = Some(image(99));
        gpu.auto_bus.image = Some(image(200));
        let mut fade = shot(250);
        fade.cue.transition = Transition::Fade;
        fade.cue.fade_ms = 500;
        gpu.auto_program(Identity::read(&ws), fade);
        gpu.program_image = Some(image(225));
        gpu.auto_program(Identity::read(&ws), fade);
        let mut frame = RenderedFrame {
            width: 1,
            height: 1,
            bgra: vec![96, 96, 96, 255],
        };
        assert!(gpu.auto_program_shot(&ws).is_some());
        gpu.auto_fade(&mut frame);
        assert_eq!(frame.bgra, vec![56, 56, 56, 255]);
        ws.arena.blackout = true;
        assert!(gpu.auto_program_shot(&ws).is_none());
        ws.arena.blackout = false;
        ws.arena.crossfader = 0.;
        assert!(gpu.auto_program_shot(&ws).is_none());
        gpu.auto_release();
        ws.arena.crossfader = 0.5;
        assert!(gpu.auto_program_shot(&ws).is_none());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn auto_preview_decodes_a_real_local_source_and_fails_closed_on_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.png");
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.place_slot_media(
            0,
            1,
            path.to_string_lossy().into_owned(),
            "red".into(),
            "PNG".into(),
            (64, 36),
        )
        .unwrap();
        let mut cue = shot(0);
        cue.cue.columns[1] = None;
        let mut desk = Desk::new(Box::new(ws.clone()), Arc::default());
        assert!(desk.render(cue, Default::default(), [64, 36]).is_none());
        image::RgbaImage::from_pixel(64, 36, image::Rgba([230, 6, 2, 255]))
            .save(&path)
            .unwrap();
        let mut desk = Desk::new(Box::new(ws.clone()), Arc::default());
        let frame = desk.render(cue, Default::default(), [64, 36]).unwrap();
        assert_eq!(
            &desk.videos[0].as_ref().unwrap().pixels.2[..4],
            &[2, 6, 230, 255]
        );
        assert!(frame.bgra.chunks_exact(4).any(|px| px[2] > px[0]));
        assert!(ws.running_slot(0).is_none());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    #[ignore = "Requires the local FFmpeg video tools; generates a silent test film"]
    fn auto_preview_video_advances_instead_of_showing_a_poster() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changing.mp4");
        let status = voidcast_native::media::ffmpeg_command()
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=12",
                "-an",
                "-t",
                "7",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.place_slot_media(
            0,
            1,
            path.to_string_lossy().into_owned(),
            "video".into(),
            "MP4".into(),
            (160, 90),
        )
        .unwrap();
        let mut cue = shot(0);
        cue.cue.columns[1] = None;
        let mut desk = Desk::new(Box::new(ws.clone()), Arc::default());
        let first = desk.render(cue, Default::default(), [64, 36]).unwrap();
        let pixels = desk.videos[0].as_ref().unwrap().pixels.2.clone();
        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(90));
            assert!(start.elapsed() < Duration::from_secs(3));
            cue.ms = start.elapsed().as_millis() as u32;
            let next = desk.render(cue, Default::default(), [64, 36]).unwrap();
            if pixels != desk.videos[0].as_ref().unwrap().pixels.2 {
                assert!(first.bgra != next.bgra);
                break;
            }
        }
        // Jump past the bounded reader's five-second window, then past EOF.
        // Fake only the cold-open throttle, not decoder or media contents.
        for (at, expected) in [(5200, 5.2), (7500, 0.5)] {
            desk.videos[0].as_mut().unwrap().opened -= Duration::from_millis(500);
            cue.ms = at;
            let _frame = desk.render(cue, Default::default(), [64, 36]).unwrap();
            let reader = desk.videos[0].as_ref().unwrap();
            assert!((reader.start * reader.player.metadata().duration_sec - expected).abs() < 0.1);
        }
        assert!(ws.running_slot(0).is_none());
    }
}
