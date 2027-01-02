//! Audition only the embedded audio of local videos on the Program layers.
//! No bus, capture buffers, live textures, preview cursor, or device fallback.
//! A short renewable lease keeps the worker from sounding a stale project.
use super::{
    monitor::{Channel, Device, MediaOutput},
    *,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::SyncSender,
        Arc,
    },
    thread,
};

pub(in crate::gpui_app) mod check;
mod decode;
mod mix;

use mix::{Cursor, Transport, BLOCK, RATE};

const IDLE: u8 = 0;
const HELD: u8 = 1;
const MUTED: u8 = 2;
const LOADING: u8 = 3;
const PLAYING: u8 = 4;
const UNAVAILABLE: u8 = 5;

#[derive(Clone, PartialEq, Eq)]
struct Assignment {
    column: u16,
    epoch: u64,
    path: Arc<str>,
}

#[derive(Clone)]
struct Voice {
    key: Assignment,
    transport: Option<Transport>,
    status: u8,
}

struct Plan {
    at: Instant,
    tracks: [Option<Voice>; 4],
}

impl Plan {
    fn new(v: &VoidCastStudioView, last: &Self) -> Self {
        let w = &v.workspace;
        let hold = w.arena.blackout
            || w.arena.freeze_hold
            || w.arena.show_test_card
            || v.gpu.waiting_for_scene()
            || v.gpu.holding_for_media_failure();
        let tracks = std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            let slot = w.running_slot(layer)?;
            if slot.manual_only()
                || slot.offline_path.is_some()
                || slot.effect_clip.is_some()
                || slot.shader_kind.is_some()
                || !w.slot_role_compatible(layer, slot.column)
            {
                return None;
            }
            let file = slot.media_path.as_deref()?;
            let transport = w.clip_transport((layer, slot.column))?;
            let previous = last.tracks[i].as_ref().filter(|s| {
                s.key.column == slot.column
                    && s.key.epoch == transport.media_epoch
                    && s.key.path.as_ref() == file
            });
            let key = if let Some(previous) = previous {
                previous.key.clone()
            } else {
                if !matches!(
                    crate::file_browser::classify_media_extension(Path::new(file)),
                    Some(FileEntryKind::Video | FileEntryKind::Hap)
                ) {
                    return None;
                }
                Assignment {
                    column: slot.column,
                    epoch: transport.media_epoch,
                    path: file.into(),
                }
            };
            let strip = &w.arena.layer_strips[usize::from(layer)];
            let (lo, hi) = transport.range();
            let frames = f64::from(transport.duration) * RATE as f64;
            let t = Transport {
                generation: transport.generation,
                head: f64::from(transport.head) * frames,
                start: f64::from(lo) * frames,
                end: f64::from(hi) * frames,
                speed: f64::from(transport.speed),
                looping: transport.mode == ClipPlayMode::Loop,
                level: strip.audio_level,
            };
            let status = if !strip.audio_level.is_finite() || strip.audio_level <= 0. {
                MUTED
            } else if hold
                || strip.bypassed
                || !w.solo_allows(layer)
                || v.gpu.live_stage_layer(w) == Some(layer)
                || !transport.playing
                || transport.reverse
                || transport.mode == ClipPlayMode::Pause
            {
                HELD
            } else if v.gpu.media_error((layer, slot.column)).is_some() {
                UNAVAILABLE
            } else if !v.gpu.picture_uploaded(w, layer)
                || !t.valid()
                || !v.gpu.media_info(slot).is_some_and(|m| {
                    m.is_animated
                        && m.duration_sec > 0.
                        && (m.duration_sec - transport.duration).abs() < 0.01
                })
            {
                LOADING
            } else {
                PLAYING
            };
            Some(Voice {
                key,
                transport: (status == PLAYING).then_some(t),
                status,
            })
        });
        Self {
            at: Instant::now(),
            tracks,
        }
    }
}

struct Flags {
    enabled: Arc<AtomicBool>,
    ready: AtomicBool,
    levels: [AtomicU8; 4],
}

pub(super) struct Session {
    tx: SyncSender<Plan>,
    last: Plan,
    flags: Arc<Flags>,
    project: u64,
    pub(super) channel: Channel,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.flags.enabled.store(false, Ordering::Release);
    }
}

impl Session {
    pub(super) fn start(device: Device, channel: Channel, project: u64) -> Result<Self, ()> {
        let (tx, rx) = mpsc::sync_channel(32);
        let flags = Arc::new(Flags {
            enabled: Arc::new(AtomicBool::new(true)),
            ready: AtomicBool::new(false),
            levels: std::array::from_fn(|_| AtomicU8::new(IDLE)),
        });
        let worker = flags.clone();
        thread::Builder::new()
            .name("media-phones".into())
            .spawn(move || {
                let _ = run(device, channel, rx, &worker);
                worker.enabled.store(false, Ordering::Release);
            })
            .map_err(|_| ())?;
        Ok(Self {
            tx,
            flags,
            project,
            channel,
            last: Plan {
                at: Instant::now(),
                tracks: std::array::from_fn(|_| None),
            },
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.flags.ready.load(Ordering::Acquire)
    }
}

// Each layer keeps at most the current and next 12-second page. The source
// key excludes transport generation so retrigger/seek can reuse valid PCM.
#[derive(Default)]
struct Lane {
    key: Option<Assignment>,
    pages: [Option<decode::Page>; 2],
    request: Option<decode::Job>,
    failed: bool,
    cursor: Cursor,
    started: Option<Instant>,
}

impl Lane {
    fn obtain(&mut self, voice: &Voice, t: Transport, now: Instant, age: Duration) {
        if self.failed {
            return;
        }
        let (current, next) = t.pages(age);
        if let Some(job) = &self.request {
            if job.index != current && Some(job.index) != next {
                self.request = None;
            } else {
                match job.poll() {
                    Ok(None) => return,
                    Ok(Some(page))
                        if self.pages.iter().flatten().all(|loaded| {
                            crate::smart_assist::portable::same(&loaded.file, &page.file)
                        }) =>
                    {
                        let keep = self.pages[0].as_ref().is_some_and(|p| p.index == current);
                        self.pages[usize::from(keep)] = Some(page);
                    }
                    _ => self.failed = true,
                }
                self.request = None;
                return;
            }
        }
        if self.pages[1].as_ref().is_some_and(|p| p.index == current) {
            self.pages.swap(0, 1);
        }
        let needed = [Some(current), next]
            .into_iter()
            .flatten()
            .find(|index| !self.pages.iter().flatten().any(|page| page.index == *index));
        if let Some(index) = needed {
            if self
                .started
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(180))
            {
                return;
            }
            if let Some(job) = decode::Job::start(voice.key.path.clone(), index) {
                self.request = Some(job);
                self.started = Some(now);
            }
        }
    }

    fn mix(
        &mut self,
        voice: Option<&Voice>,
        out: &mut [f32],
        rate: u32,
        now: Instant,
        age: Duration,
    ) -> u8 {
        if voice.map(|v| &v.key) != self.key.as_ref() {
            *self = Self {
                key: voice.map(|v| v.key.clone()),
                started: self.started,
                ..Default::default()
            };
        }
        let Some(v) = voice else {
            return IDLE;
        };
        let Some(t) = v.transport else {
            self.cursor = Cursor::default();
            self.request = None;
            return v.status;
        };
        self.obtain(v, t, now, age);
        if self.failed {
            return UNAVAILABLE;
        }
        let pages = &self.pages;
        // Never advance a full device buffer at every wake while waiting
        // for the first page. Start from the picture time when PCM arrives.
        let frame = t.position(age) as usize;
        let Some(current) = pages.iter().flatten().find(|p| p.index == frame / BLOCK) else {
            self.cursor = Cursor::default();
            return LOADING;
        };
        if frame % BLOCK >= current.pcm.len() / 4 {
            self.cursor = Cursor::default();
            return HELD;
        }
        if self.cursor.add(out, rate, t, age, |frame| {
            let page = pages.iter().flatten().find(|p| p.index == frame / BLOCK)?;
            mix::stereo(&page.pcm, frame)
        }) {
            PLAYING
        } else {
            LOADING
        }
    }
}

fn run(device: Device, channel: Channel, rx: Receiver<Plan>, flags: &Flags) -> Result<(), ()> {
    let mut output = MediaOutput::open(&device, flags.enabled.clone())?;
    let mut current = rx
        .recv_timeout(Duration::from_millis(750))
        .map_err(|_| ())?;
    let mut checked = None;
    let mut lanes: [Lane; 4] = std::array::from_fn(|_| Lane::default());
    let mut buffer = vec![0.; 2 * 8192];
    flags.ready.store(true, Ordering::Release);
    while flags.enabled.load(Ordering::Acquire) {
        loop {
            match rx.try_recv() {
                Ok(plan) => current = plan,
                Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        let now = Instant::now();
        if checked.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(100)) {
            output.check()?;
            checked = Some(now);
        }
        let elapsed = now.saturating_duration_since(current.at);
        if elapsed > Duration::from_millis(700) {
            return Err(());
        }
        let (rate, room, queued) = output.room()?;
        if room > 0 {
            let out = buffer.get_mut(..room * 2).ok_or(())?;
            out.fill(0.);
            let age = elapsed + Duration::from_secs_f64(queued as f64 / f64::from(rate));
            let mut audible = false;
            for (i, lane) in lanes.iter_mut().enumerate() {
                let voice = (elapsed < Duration::from_millis(145))
                    .then_some(current.tracks[i].as_ref())
                    .flatten();
                let state = lane.mix(voice, out, rate, now, age);
                flags.levels[i].store(state, Ordering::Release);
                audible |= state == PLAYING;
            }
            if audible {
                if channel != Channel::Stereo {
                    for pair in out.chunks_exact_mut(2) {
                        let mono = (pair[0] + pair[1]) * 0.5;
                        pair.fill(0.);
                        pair[usize::from(channel == Channel::Right)] = mono;
                    }
                }
                output.write(out)?;
            }
        }
        thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}

impl VoidCastStudioView {
    pub(super) fn poll_media_monitor(&mut self) -> bool {
        let Some(session) = self.metronome.media.as_ref() else {
            return false;
        };
        if session.project != self.workspace.arena.project_generation
            || self.capture_path.is_some()
            || self.show_splash
            || self.monitor_blocked().is_some()
        {
            self.metronome.media = None;
            return true;
        }
        let plan = Plan::new(self, &session.last);
        let session = self.metronome.media.as_mut().unwrap();
        let message = Plan {
            at: plan.at,
            tracks: plan.tracks.clone(),
        };
        if !session.flags.enabled.load(Ordering::Acquire) || session.tx.try_send(message).is_err() {
            self.metronome.media = None;
            self.flash(self.tr(crate::msg::audio::CLIP_AUDIO_STOPPED_RESELECT_HEADPHONES));
            return true;
        }
        session.last = plan;
        false
    }

    pub(in crate::gpui_app) fn media_monitor_status(&self, layer: usize) -> &'static str {
        let Some(session) = &self.metronome.media else {
            return self.tr(crate::msg::audio::CHOOSE_HEADPHONES_ENABLE_CLIP_AUDIO_METRONOME);
        };
        if !session.ready() {
            return self.tr(crate::msg::audio::CONNECTING_HEADPHONES);
        }
        let status = track_index_for_layer(layer)
            .map_or(IDLE, |i| session.flags.levels[i].load(Ordering::Acquire));
        match status {
            MUTED => self.tr(crate::msg::audio::CLIP_MUTED),
            HELD => self.tr(crate::msg::audio::CLIP_PAUSED_BYPASSED),
            LOADING => self.tr(crate::msg::audio::WAITING_PICTURE_AUDIO),
            PLAYING => self.tr(crate::msg::audio::MONITORING_CLIP_AUDIO),
            UNAVAILABLE => self.tr(crate::msg::audio::NO_PLAYABLE_LOCAL_AUDIO_TRACK),
            _ => self.tr(crate::msg::audio::ONLY_PLAYING_LOCAL_VIDEOS_FEED_HEADPHONES),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice() -> Voice {
        Voice {
            key: Assignment {
                column: 8,
                epoch: 5,
                path: "fixture.mov".into(),
            },
            transport: Some(Transport {
                generation: 1,
                head: 256.,
                start: 0.,
                end: BLOCK as f64 + 4800.,
                speed: 1.,
                looping: true,
                level: 1.,
            }),
            status: PLAYING,
        }
    }

    #[test]
    fn a_short_soundtrack_stays_silent_at_the_tail_and_rejoins_on_wrap() {
        let now = Instant::now();
        let mut v = voice();
        let page = |index, pcm| {
            Some(decode::Page {
                index,
                pcm,
                file: std::fs::metadata(std::env::current_exe().unwrap()).unwrap(),
            })
        };
        let mut lane = Lane {
            key: Some(v.key.clone()),
            pages: [page(0, [0, 64, 0, 32].repeat(500)), page(1, vec![])],
            ..Default::default()
        };
        let mut out = [0.; 128];
        v.transport.as_mut().unwrap().head = BLOCK as f64 + 100.;
        assert_eq!(
            lane.mix(Some(&v), &mut out, 48_000, now, Duration::ZERO),
            HELD
        );
        assert_eq!(out, [0.; 128]);
        v.transport.as_mut().unwrap().head = 256.;
        assert_eq!(
            lane.mix(Some(&v), &mut out, 48_000, now, Duration::ZERO),
            PLAYING
        );
        assert!(out[120] > out[121] && out[121] > 0.);
    }

    #[test]
    fn reassignment_and_eject_retire_cached_failures_even_at_the_same_path() {
        let mut v = voice();
        let mut lane = Lane {
            key: Some(v.key.clone()),
            failed: true,
            ..Default::default()
        };
        let mut out = [0.; 128];
        let now = Instant::now();
        assert_eq!(
            lane.mix(Some(&v), &mut out, 48_000, now, Duration::ZERO),
            UNAVAILABLE
        );
        v.key.epoch += 1;
        v.transport = None;
        v.status = MUTED;
        assert_eq!(
            lane.mix(Some(&v), &mut out, 48_000, now, Duration::ZERO),
            MUTED
        );
        assert!(!lane.failed);
        assert_eq!(lane.mix(None, &mut out, 48_000, now, Duration::ZERO), IDLE);
        assert!(lane.key.is_none());
    }
}
