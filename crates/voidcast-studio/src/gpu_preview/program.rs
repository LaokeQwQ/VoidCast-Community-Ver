//! Derive immutable render inputs from a single live state. The alternate
//! cue, if present, changes one row without activating it on Program.
use super::*;
use crate::fx::{response, Trigger};
use crate::smart_assist::TrackRole;
use crate::workspace::{
    ArenaEffectSlot, AudioReaction, AudioReactionMode, ClipPlayMode, ClipSlot, StudioMode,
};
use voidcast_native::{
    audio_analysis::{AudioFeatures, BandSelection},
    renderer::FxRack,
};

/// The four-second loop belongs to the built-in generators only. It
/// must never masquerade as a microphone, FFT fader or envelope.
pub(crate) fn visual_signal(beat: f32, time: f32) -> [f32; 4] {
    let time = time.rem_euclid(4.);
    [
        beat,
        (0.35 + 0.55 * (beat * std::f32::consts::TAU).cos().abs()).min(1.),
        (0.30 + 0.48 * (time * std::f32::consts::PI).sin().abs()).min(1.),
        (0.25 + 0.45 * (time * (1.75 * std::f32::consts::PI)).cos().abs()).min(1.),
    ]
}

/// Only untouched projects use the legacy motion controls. Once a real
/// input has supplied PCM, losing it must not look like a fresh beat.
// By-value is intentional: no box, refcount or allocator in the frame loop.
#[allow(clippy::large_enum_variant)]
#[derive(Default, Clone, Copy)]
pub(super) enum AudioSignal {
    #[default]
    Demo,
    Disconnected,
    Live(AudioFeatures),
}

impl AudioSignal {
    /// The very first PCM block may be late or never arrive. Do not play a
    /// synthetic beat while a deliberately armed source is opening.
    pub(super) fn arm(&mut self) {
        if matches!(self, Self::Demo) {
            *self = Self::Disconnected;
        }
    }

    pub(super) fn update(&mut self, features: Option<AudioFeatures>) {
        match features {
            Some(snapshot) => *self = Self::Live(snapshot),
            None if !matches!(self, Self::Demo) => *self = Self::Disconnected,
            None => {}
        }
    }
}

/// Use one conditioned value in the modulator and the corresponding meter.
impl AudioSignal {
    pub(super) fn control_meter(&self, source: ModSource) -> Option<f32> {
        let Self::Live(f) = self else {
            return None;
        };
        match source {
            ModSource::Fft => response::fft(f),
            ModSource::Env => response::env(f),
            _ => None,
        }
    }
}

/// The small signal indicator and legacy dot use the instantaneous curve.
/// The camera also tracks rises between snapshots, even on a quiet mix.
pub(crate) fn reaction_strength(features: AudioFeatures) -> f32 {
    response::Levels::initial(&features).zoom(Trigger::Band)
}

/// Silent rehearsal is a per-layer transform, never a device or DSP signal.
/// A short eased pickup ends at the downbeat, then releases into a rest.
/// The peak spans the beat boundary, including when BPM changes.
fn practice_motion(ws: &StudioWorkspace, layer: u16, beat: f32) -> Option<(AudioReaction, f32)> {
    let arena = &ws.arena;
    if ws.mode != StudioMode::Authoring
        || arena.global_bypass
        || arena.blackout
        || arena.freeze_hold
        || arena.master_opacity <= 0.
        || !beat.is_finite()
        || ws.active_audio_input().is_some()
        || !matches!(
            ws.track_role(layer)?,
            TrackRole::Material | TrackRole::Overlay | TrackRole::Lyrics
        )
    {
        return None;
    }
    let strip = &arena.layer_strips[usize::from(layer)];
    if (strip.bus == CrossfaderBus::A && arena.crossfader >= 1.)
        || (strip.bus == CrossfaderBus::B && arena.crossfader <= 0.)
    {
        return None;
    }
    let pulse = response::clock(beat);
    let link = arena
        .audio_reaction
        .filter(|r| r.layer == layer)
        .unwrap_or(AudioReaction {
            layer,
            mode: AudioReactionMode::Zoom,
            amount: 0.75,
        });
    Some((link, pulse))
}

#[derive(Default, Clone, Copy)]
struct Pose {
    phase: f32,
    size: f32,
    mood: f32,
}

/// The composer ticks once per frame, shared by Preview, Program and TAKE.
#[derive(Default)]
pub(super) struct AudioMotion {
    dot: DotMotion,
    fx: response::PulseBank,
}

impl AudioMotion {
    pub(super) fn advance(&mut self, audio: AudioSignal, now: f32, sensitivity: u16) {
        self.dot.advance(audio, now);
        match audio {
            AudioSignal::Live(f) => self.fx.advance(&f, now, sensitivity),
            AudioSignal::Demo | AudioSignal::Disconnected => self.fx = Default::default(),
        }
    }
}

/// A selected-band onset starts exactly one short flight. The face follows
/// a much slower energy contour; it never flips expression on each kick.
#[derive(Default)]
struct DotMotion {
    last: Option<f32>,
    last_frame: Option<u64>,
    last_beat: f32,
    last_size: f32,
    started: Option<f32>,
    pose: Pose,
}

impl DotMotion {
    fn advance(&mut self, audio: AudioSignal, now: f32) {
        let AudioSignal::Live(signal) = audio else {
            *self = Self::default();
            return;
        };
        if !now.is_finite() || !signal.selected_level.is_finite() || !signal.beat_pulse.is_finite() {
            *self = Self::default();
            return;
        }
        if self.last.is_some_and(|t| now < t || now - t > 0.6)
            || self.last_frame.is_some_and(|f| signal.frames_processed < f)
        {
            *self = Self::default();
        }
        let dt = self.last.replace(now).map_or(1. / 60., |t| (now - t).min(0.12));
        let strength = reaction_strength(signal).clamp(0., 1.);
        let beat = signal.beat_pulse.clamp(0., 1.);
        let level = (signal.selected_level - 0.008).clamp(0., 1.);
        let energy = (1.24 * level / (0.18 + level)).min(1.);
        if self.last_frame.replace(signal.frames_processed) != Some(signal.frames_processed) {
            // A whole-mix downbeat is not an onset in a manually selected band.
            let kick = (signal.selection == BandSelection::Auto && signal.beat)
                || beat > self.last_beat + 0.19;
            let attack = strength > self.last_size + 0.14;
            if strength > 0.13 && (kick || attack)
                && self.started.is_none_or(|t| now - t >= 0.30)
            {
                self.started = Some(now);
            }
            self.last_beat = beat;
            self.last_size = strength;
        }
        let smooth = |value: f32, target: f32, rise: f32, release: f32| {
            let tau = if target > value { rise } else { release };
            value + (target - value) * (1. - (-dt / tau).exp())
        };
        self.pose.size = smooth(self.pose.size, strength, 0.032, 0.14);
        self.pose.mood = smooth(self.pose.mood, energy, 0.74, 1.18);
        self.pose.phase = self.started.map_or(0., |start| ((now - start) / 0.30).clamp(0., 1.));
    }
}

/// phase (squash/flight), radius, blink and sustained expression. The
/// source clock allows a silent dot to breathe without inventing any beat.
fn dot_signal(beat: f32, seconds: f32, input: Option<Pose>) -> [f32; 4] {
    let time = if seconds.is_finite() { seconds.rem_euclid(4.) } else { 0. };
    let breath = 0.5 - 0.5 * (time * std::f32::consts::FRAC_PI_2).cos();
    let pose = input.unwrap_or_else(|| {
        let phase = if beat.is_finite() { beat.rem_euclid(1.) } else { 0. };
        Pose {
            phase: (phase / 0.84).min(1.),
            size: 1. - smoothstep(0.10, 0.82, phase) + smoothstep(0.92, 1., phase),
            mood: 0.25 + 0.59 * breath,
        }
    });
    let blink = 1. - smoothstep(0.01, 0.091, (time - 2.83).abs());
    [pose.phase, pose.size + 0.035 * breath * (1. - pose.size), blink, pose.mood]
}

/// The audio envelope lives on the show clock. A paused generator, however,
/// must keep its last expression and scale even if the input stops. Key the
/// snapshot to both assignment and transport, never to a layer or audio bus.
#[derive(Default)]
pub(super) struct SourceHistory {
    frames: HashMap<Key, SourceFrame>,
}

struct SourceFrame {
    epoch: u64,
    generation: u64,
    signal: [f32; 4],
}

impl SourceHistory {
    pub(super) fn forget(&mut self, key: Key) {
        self.frames.remove(&key);
    }

    pub(super) fn apply(
        &mut self,
        ws: &StudioWorkspace,
        cue: Option<Key>,
        scene: &mut StageCompositeParams,
    ) {
        if ws.arena.show_test_card {
            return;
        }
        for (layer, rendered) in STAGE_LAYERS.into_iter().zip(&mut scene.layers) {
            let Some(signal) = rendered.source_signal.as_mut() else {
                continue;
            };
            let key = if let Some(key) = cue.filter(|key| key.0 == layer) {
                key
            } else {
                let Some(id) = ws.clip_matrix.active_slot_per_layer[layer as usize] else {
                    continue;
                };
                let Some(slot) = ws.clip_matrix.slots.get(id as usize) else {
                    continue;
                };
                (layer, slot.column)
            };
            let Some(clip) = ws.clip_transport(key) else {
                continue;
            };
            let frame = self.frames.entry(key).or_insert_with(|| SourceFrame {
                epoch: clip.media_epoch,
                generation: clip.generation,
                signal: *signal,
            });
            if frame.epoch != clip.media_epoch
                || frame.generation != clip.generation
                || (clip.playing && clip.mode != ClipPlayMode::Pause)
            {
                frame.epoch = clip.media_epoch;
                frame.generation = clip.generation;
                frame.signal = *signal;
            } else {
                *signal = frame.signal;
                if rendered.shader == StarterShader::BeatDot {
                    signal[0] = signal[0].abs().copysign(if clip.dot_bounce { 1. } else { -1. });
                }
            }
        }
    }
}

// Scene overrides are borrowed for one composition. A missing source here is
// an explicit stop, not permission to fall back to the current Program row.
#[derive(Default)]
struct Review<'a> {
    slots: [Option<&'a ClipSlot>; STAGE_LAYERS.len()],
    launched: [Option<crate::workspace::ClipTransport>; STAGE_LAYERS.len()],
}

enum Sources<'a> {
    Desk { live: Option<u16>, cue: Option<Key> },
    Timeline(f32),
    Review(&'a Review<'a>),
}

/// Sketch a column using the same mixer as Program, without a decoder,
/// launch, drum hit or write to either transport. File textures are supplied
/// separately by the caller; the playhead does not claim a decoded frame.
pub(super) fn review_scene(
    ws: &StudioWorkspace,
    check: &crate::workspace::column_check::ColumnCheck,
    time: f32,
    elapsed: f32,
    audio: AudioSignal,
    motion: &AudioMotion,
) -> Option<StageCompositeParams> {
    use crate::workspace::{column_check::LaneAction, PictureSignals};

    let arena = &ws.arena;
    if !time.is_finite()
        || !elapsed.is_finite()
        || elapsed < 0.
        || !check.valid
        || arena.take_active
        || arena.show_test_card
        || arena.blackout
        || arena.freeze_hold
        || check.lanes.iter().any(|lane| lane.capture.is_some())
        || match check.reprise {
            Some(value) => ws.reprise_check(value, PictureSignals::default()).as_ref() != Some(check),
            None => ws.column_check(check.column, PictureSignals::default()) != *check,
        }
    {
        return None;
    }

    let mut review = Review::default();
    for (i, lane) in check.lanes.iter().enumerate() {
        let column = match lane.action {
            LaneAction::Launch => check.target(lane)?,
            LaneAction::KeepManual | LaneAction::KeepIncompatible | LaneAction::KeepRunning => {
                let Some(column) = lane.current else { continue };
                column
            }
            LaneAction::Stop | LaneAction::Empty | LaneAction::ClearLyrics => continue,
            LaneAction::Offline | LaneAction::Invalid => return None,
        };
        let slot = ws.clip_matrix.slot(lane.layer, column)?;
        if !slot.has_media
            || slot.offline_path.is_some()
            || !ws.slot_role_compatible(lane.layer, column)
        {
            return None;
        }
        if slot.audio_input.is_some() {
            // Only the existing PCM snapshot contributes; never open the pad.
            continue;
        }
        if let Some(visual) = &slot.lyrics {
            // A retained subtitle uses a separate texture. Omitting visible
            // text would misrepresent GO. Bound releases were skipped above.
            if visual.current_text().is_some() && ws.picture_route().visible_if(ws, i, None, true) {
                return None;
            }
            continue;
        }
        review.slots[i] = Some(slot);
        if slot.effect_clip.is_some() {
            continue; // The master rack consumes these, not their poster shader.
        }
        if slot
            .shader_kind
            .is_some_and(|id| id >= SHADER_COUNT || shader_from_id(id) == StarterShader::BeatDot)
            || slot.shader_kind.is_some() == slot.media_path.is_some()
        {
            return None;
        }
        if lane.action == LaneAction::Launch {
            let mut clip = ws.clip_transport((lane.layer, column))?;
            clip.launch(slot.media_path.is_some());
            if slot.shader_kind.is_some() && elapsed > 0. {
                clip.advance_procedural(elapsed, arena.beat_phase);
            }
            review.launched[i] = Some(clip);
        }
    }
    Some(compose(
        ws,
        time,
        Sources::Review(&review),
        None,
        audio,
        None,
        Some(motion),
    ))
}

struct View<'a> {
    ws: &'a StudioWorkspace,
    review: Option<&'a Review<'a>>,
    live: Option<u16>,
    cue: Option<Key>,
    fx_audio: AudioSignal,
    time: f32,
    beat: f32,
    low: f32,
    sequence_clock: f32,
    mid: f32,
    high: f32,
    fft: f32,
    dot_input: Option<Pose>,
    generator_demo: bool,
    audio_pulse: f32,
    camera: response::Levels,
    reaction: Option<(AudioReaction, f32)>,
}

impl AudioSignal {
    /// Never substitute the demo clock for an explicitly assigned audio
    /// trigger. The inspector meter and all three FX scopes share this gate.
    pub(super) fn trigger_level(&self, trigger: crate::fx::Trigger) -> Option<f32> {
        use crate::fx::Trigger::*;
        if trigger == Off {
            return Some(1.);
        }
        let Self::Live(features) = self else {
            return None;
        };
        let rms = match trigger {
            Off => unreachable!(),
            Band | Hit => features.selected_level,
            Bass => features.low,
            Mids => features.mid,
            Treble => features.high,
            Drum | Inst | Kick | Vocal | BassLine | Snare | Hats => {
                return Some(response::Levels::initial(features).zoom(trigger));
            },
        };
        if !rms.is_finite() {
            return None;
        }
        if trigger == Hit {
            let pulse = features.beat_pulse;
            if features.music.sample_rate != 0 {
                return pulse.is_finite().then(|| pulse.clamp(0., 1.));
            }
            return pulse.is_finite().then(|| {
                pulse.clamp(0., 1.) * smoothstep(0.008, 0.04, rms)
            });
        }
        // A small noise floor followed by a soft knee lets quiet changes
        // move the image without jumping to full zoom on moderate inputs.
        let floor = if matches!(trigger, Bass | Mids | Treble) {
            // A half-power crossover can leave a small tail in the adjacent
            // band after a hard attack. Suppress that tail, not weak inputs.
            response::cross_floor(features)
        } else {
            0.008
        };
        let level = ((rms - floor) / (1. - floor)).clamp(0., 1.);
        Some((1.2 * level / (0.2 + level)).min(1.))
    }
}

impl View<'_> {
    fn ordered(&self, slots: &[ArenaEffectSlot]) -> FxRack {
        let mut rack = FxRack::default();
        for slot in slots {
            if slot.bypassed {
                continue;
            }
            // A zoom changes magnification, not opacity. Avoid blending a
            // ghost copy at a second scale on every beat. Other effects
            // retain their authored hue, pattern and audio mix response.
            let zoom = matches!(slot.kind_id,crate::fx::FRAME_ZOOM | crate::fx::LENS);
            let gate = if zoom {
                self.camera.zoom(slot.trigger)
            } else {
                self.fx_audio.trigger_level(slot.trigger).unwrap_or(0.)
            };
            let gate = gate * slot.sequence.sample(self.sequence_clock);
            if gate <= 0. {
                continue;
            }
            let (value, opacity) = if zoom {
                (slot.param_value * gate, slot.opacity)
            } else {
                (slot.param_value, slot.opacity * gate)
            };
            let (value, modulation) = if zoom && slot.mod_source == ModSource::Bpm {
                // A BPM-synced zoom uses the saved amount as its PEAK:
                // no phase delay and no static crop between kicks.
                (value * response::clock(self.beat), 0.)
            } else {
                let depth = eval_mod(
                    slot.mod_source,
                    self.time,
                    self.beat,
                    self.fft,
                    Some(self.audio_pulse),
                );
                (value, depth)
            };
            rack.push(
                slot.kind_id,
                value,
                opacity,
                modulation,
                map_blend(slot.blend_mode),
            );
        }
        rack
    }

    fn slot(&self, model: u16) -> Option<&ClipSlot> {
        if let Some(review) = self.review {
            return review.slots[crate::workspace::track_index_for_layer(usize::from(model))?];
        }
        if self.live == Some(model) {
            return None;
        }
        let matrix = &self.ws.clip_matrix;
        let slot = if let Some((layer, column)) = self.cue.filter(|(layer, _)| *layer == model) {
            matrix.slot(layer, column)
        } else {
            let id = matrix
                .active_slot_per_layer
                .get(usize::from(model))
                .copied()
                .flatten()?;
            matrix.slots.get(id as usize).filter(|s| s.layer == model)
        }?;
        if slot.audio_input.is_some() || !self.ws.slot_role_compatible(model, slot.column) {
            return None;
        }
        // Preview the actual end of a transition. On promotion the workspace
        // will clear lyrics bound to the newly launched clip, not before.
        if let (Some(visual), Some((layer, column))) = (&slot.lyrics, self.cue) {
            if layer != model
                && self.live != Some(layer)
                && self.ws.can_trigger_remote_clip(layer, column)
                && matrix
                    .slot(layer, column)
                    .is_some_and(|next| visual.clears_on_trigger(layer, next.id))
            {
                return None;
            }
        }
        Some(slot)
    }

    fn knob(&self, index: usize) -> f32 {
        let knob = &self.ws.arena.knobs[index];
        // Scale is a unipolar punch; use the beat itself, not the peak
        // of a sine wave a quarter of a cycle later.
        if index == 5 && knob.mod_source == ModSource::Bpm {
            return (knob.value * (1. + 0.8 * response::clock(self.beat))).clamp(0., 1.);
        }
        // A parked control must not silently arm a strobe or an FX pad.
        let depth = eval_mod(
            knob.mod_source,
            self.time,
            self.beat,
            self.fft,
            Some(self.audio_pulse),
        );
        (knob.value * (1. + depth)).clamp(0., 1.)
    }
    fn layer(&self, index: usize) -> LayerRenderInput {
        let model = STAGE_LAYERS[index];
        let strip = &self.ws.arena.layer_strips[usize::from(model)];
        let slot = self
            .slot(model)
            .filter(|s| s.has_media && s.effect_clip.is_none() && s.offline_path.is_none());
        let shader = slot.and_then(|s| s.shader_kind).map(shader_from_id);
        let media = slot.is_some_and(|s| {
            s.media_path.is_some()
                || s.lyrics.as_ref().is_some_and(|visual| {
                    if self.cue == Some((model, s.column)) {
                        visual.document.lines.get(visual.selected_line).is_some()
                    } else {
                        s.active && visual.current_text().is_some()
                    }
                })
        });
        let visible = self.ws.solo_allows(model);
        let base = self
            .ws
            .clip_matrix
            .layer_opacity
            .get(usize::from(model))
            .copied()
            .unwrap_or(1.);
        let zoom = 0.65 + self.knob(5) * 0.70;
        let rotation = (self.knob(6) - 0.5) * 0.6;
        let opacity = eval_mod(
            strip.mod_opacity,
            self.time,
            self.beat,
            self.fft,
            Some(self.audio_pulse),
        );
        let scale = if strip.mod_scale == ModSource::Bpm {
            0.42 * response::clock(self.beat)
        } else {
            eval_mod(
                strip.mod_scale,
                self.time,
                self.beat,
                self.fft,
                Some(self.audio_pulse),
            )
        };
        let rot = eval_mod(
            strip.mod_rotation,
            self.time,
            self.beat,
            self.fft,
            Some(self.audio_pulse),
        );
        // Compose local placement first and then the layer transform. UV
        // translations are normalized; rotations operate in stage pixels.
        // Live textures and FX pads must not inherit the replaced clip.
        let clip = self
            .review
            .and_then(|review| review.launched[index])
            .or_else(|| slot.and_then(|s| self.ws.clip_transport((s.layer, s.column))))
            .unwrap_or_default();
        let active = visible && (shader.is_some() || media || self.live == Some(model));
        let mut layer_zoom = (strip.scale * zoom + scale).clamp(0.25, 3.);
        let mut glow = 0.;
        // Preview a replacement as it would look after TAKE. Retained
        // siblings keep their existing mix on both buses and during review.
        let gain = if self.live == Some(model)
            || self.cue.is_some_and(|(l, _)| l == model)
            || self
                .review
                .is_some_and(|review| review.launched[index].is_some())
        {
            1.
        } else {
            self.ws.auto_layer_gain(model)
        };
        let opacity = (base * (1. + opacity)).clamp(0., 1.) * clip.opacity * gain;
        if let Some((link, strength)) = self.reaction.filter(|(r, _)| {
            r.layer == model && active && !strip.bypassed && opacity > 0. && r.amount.is_finite()
        }) {
            let depth = strength * link.amount.clamp(0., 1.);
            if matches!(link.mode, AudioReactionMode::Zoom | AudioReactionMode::Both) {
                layer_zoom = (layer_zoom * (1. + depth * response::ZOOM_DEPTH)).min(3.);
            }
            if matches!(link.mode, AudioReactionMode::Glow | AudioReactionMode::Both) {
                // A highlight lift, not a full-screen strobe. Black and
                // transparent pixels stay untouched, even at full depth.
                glow = depth * 0.9;
            }
        }
        let angle = strip.rotation_deg.to_radians() + rotation + rot * 0.6;
        let (sin, cos) = angle.sin_cos();
        let [w, h] = self.ws.arena.program_size();
        let aspect = w as f32 / h as f32;
        let source_time_sec = shader.map(|_| clip.position_seconds());
        let mut out = LayerRenderInput {
            active,
            shader: shader.unwrap_or(StarterShader::ObsidianMonolith),
            opacity,
            blend: map_blend(strip.blend),
            bus: map_bus(strip.bus),
            scale: layer_zoom * clip.scale,
            offset_x: strip.pos_x + layer_zoom * (clip.pos_x * cos - clip.pos_y * sin / aspect),
            offset_y: strip.pos_y + layer_zoom * (clip.pos_x * aspect * sin + clip.pos_y * cos),
            rotation_rad: angle + clip.rotation_deg.to_radians(),
            // Keep portrait scrcpy windows and arbitrary slide aspect ratios
            // intact. Never borrow the underlying clip's crop/stretch mode.
            fit_mode: if self.live == Some(model) {
                1
            } else {
                clip.fit_mode
            },
            media_gain_pct: clip
                .video_gain_pct
                .filter(|_| self.live != Some(model) && slot.is_some_and(|s| s.media_path.is_some()))
                .unwrap_or(100),
            playhead: clip.head,
            source_time_sec,
            source_signal: source_time_sec.map(|seconds| {
                let beat = if clip.playing && clip.mode != ClipPlayMode::Pause {
                    self.beat
                } else {
                    clip.held_beat
                };
                if shader == Some(StarterShader::BeatDot) {
                    let input = if !clip.playing || clip.mode == ClipPlayMode::Pause {
                        self.dot_input.map(|_| Pose::default())
                    } else {
                        self.dot_input
                    };
                    let mut signal = dot_signal(beat, seconds, input);
                    // A signed phase selects the per-pad deformation: negative
                    // stays centered and ripples; positive enables lift.
                    if !clip.dot_bounce {
                        signal[0] = -signal[0];
                    }
                    signal
                } else if self.generator_demo {
                    visual_signal(beat, seconds)
                } else {
                    [beat, self.low, self.mid, self.high]
                }
            }),
            bypassed: strip.bypassed,
            ..Default::default()
        };
        // The per-layer strip is independent of the authored rack: no slot
        // is consumed or overwritten, even when both racks are full.
        out.fx.bloom_intensity = glow;
        // A live input replaces the clip including its FX, not the strip.
        if let Some(slot) = slot {
            out.clip_fx = self.ordered(&slot.clip_effects);
        }
        if let Some(rack) = self.ws.arena.layer_effects.get(index) {
            out.fx.rack = self.ordered(rack);
        }
        out
    }
    fn master(&self, layers: &[LayerRenderInput; 4], slots: &[ArenaEffectSlot]) -> FxChainInput {
        let arena = &self.ws.arena;
        let mut fx = FxChainInput {
            bloom_intensity: self.knob(0) * 1.1,
            chroma_enabled: true,
            chroma_sat: 0.4 + self.knob(2) * 1.2,
            rack: self.ordered(slots),
            ..Default::default()
        };
        if self.knob(1) > 0.05 {
            fx.rgb_shift_enabled = true;
            fx.rgb_shift_px = self.knob(1) * 6.;
        }
        if self.knob(3) > 0.08 {
            fx.kaleidoscope_segments = 4. + (self.knob(3) * 8.).round();
        }
        // Use the physical threshold for arming, not the modulated value.
        if arena.knobs[4].value > 0.08 {
            fx.strobe_enabled = true;
            fx.strobe_rate = (2. + self.knob(4) * 14.).clamp(1., 16.);
        }
        if self.knob(7) > 0.05 {
            fx.vignette_enabled = true;
            fx.vignette_radius = 1.15 - self.knob(7) * 0.55;
        }

        // Effect clips are performance controls, never image sources.
        // Whichever visible row hosts one owns its fader, bus and mutes.
        for index in self.ws.layer_indices().map(usize::from) {
            let model = STAGE_LAYERS[index];
            let layer = &layers[index];
            let strip = &arena.layer_strips[usize::from(model)];
            if strip.bypassed || !self.ws.solo_allows(model) {
                continue;
            }
            let Some(kind) = self
                .slot(model)
                .filter(|s| s.has_media)
                .and_then(|s| s.effect_clip)
            else {
                continue;
            };
            let t = arena.crossfader.clamp(0., 1.);
            let wet = layer.opacity
                * match layer.bus {
                    CrossfaderBusGpu::Thru => 1.,
                    CrossfaderBusGpu::BusA => 1. - t,
                    CrossfaderBusGpu::BusB => t,
                };
            if wet <= 0. {
                continue;
            }
            match kind {
                EffectClipKind::Rack(id) => {
                    crate::real_midi::DrumState::push_performance(&mut fx, id, wet);
                }
                EffectClipKind::Kaleidoscope => {
                    fx.kaleidoscope_segments = 6.;
                    fx.kaleidoscope_mix = wet;
                }
                EffectClipKind::MirrorX => {
                    fx.mirror_x = true;
                    fx.mirror_mix = wet;
                }
                EffectClipKind::RgbGlitch => {
                    fx.rgb_shift_enabled = true;
                    fx.rgb_shift_px = (fx.rgb_shift_px + 7.5 * wet).min(16.);
                }
                EffectClipKind::BeatStrobe => {
                    fx.strobe_enabled = true;
                    fx.strobe_beat_sync = true;
                    fx.strobe_rate = 2.;
                    fx.strobe_mix = wet;
                }
                EffectClipKind::BloomSurge => {
                    fx.bloom_intensity = (fx.bloom_intensity + 1.4 * wet).min(2.5);
                }
            }
        }
        // Momentary piano controls, like live drums, belong to the desk.
        if self.review.is_some() {
            return fx;
        }
        if arena.piano_flash.blind {
            fx.bloom_intensity = 2.4;
        }
        if arena.piano_flash.strobe {
            fx.strobe_enabled = true;
            fx.strobe_beat_sync = false;
            fx.strobe_rate = 12.;
            fx.strobe_mix = 1.;
        }
        if arena.piano_flash.glitch {
            fx.rgb_shift_enabled = true;
            fx.rgb_shift_px = 12.;
        }
        if arena.piano_flash.invert {
            fx.invert_mix = 1.;
        }
        fx
    }
}

pub(super) fn scene(
    ws: &StudioWorkspace,
    time: f32,
    live: Option<u16>,
    cue: Option<Key>,
    draft: Option<&[ArenaEffectSlot]>,
) -> StageCompositeParams {
    scene_with_audio(ws, time, live, cue, draft, AudioSignal::Demo, None)
}

pub(super) fn scene_with_audio(
    ws: &StudioWorkspace,
    time: f32,
    live: Option<u16>,
    cue: Option<Key>,
    draft: Option<&[ArenaEffectSlot]>,
    audio: AudioSignal,
    practice: Option<u16>,
) -> StageCompositeParams {
    scene_with_motion(ws, time, live, cue, draft, audio, practice, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scene_with_motion(
    ws: &StudioWorkspace,
    time: f32,
    live: Option<u16>,
    cue: Option<Key>,
    draft: Option<&[ArenaEffectSlot]>,
    audio: AudioSignal,
    practice: Option<u16>,
    motion_state: Option<&AudioMotion>,
) -> StageCompositeParams {
    let mut params = base_scene(ws, time, live, cue, draft, audio, practice, motion_state);
    apply_live_drums(ws, &mut params);
    params
}

pub(super) fn apply_live_drums(ws: &StudioWorkspace, params: &mut StageCompositeParams) {
    if !ws.arena.show_test_card {
        ws.arena.drum.apply_fx(&mut params.fx);
    }
}

// Resolve all clocks, strip/clip FX, performance pads and master controls
// once. Only the final strike voices differ between Program and rehearsal.
#[allow(clippy::too_many_arguments)]
pub(super) fn base_scene(
    ws: &StudioWorkspace,
    time: f32,
    live: Option<u16>,
    cue: Option<Key>,
    draft: Option<&[ArenaEffectSlot]>,
    audio: AudioSignal,
    practice: Option<u16>,
    motion_state: Option<&AudioMotion>,
) -> StageCompositeParams {
    compose(
        ws,
        time,
        Sources::Desk { live, cue },
        draft,
        audio,
        practice,
        motion_state,
    )
}

// Only the explicitly confirmed Program route receives a song clock.
pub(super) fn timeline_scene(
    ws: &StudioWorkspace,
    shot: auto_preview::Shot,
    audio: AudioSignal,
    motion: &AudioMotion,
) -> StageCompositeParams {
    compose(ws, shot.ms as f32 * 0.001, Sources::Timeline(shot.bar), None, audio, None, Some(motion))
}

fn compose(
    ws: &StudioWorkspace,
    time: f32,
    sources: Sources<'_>,
    draft: Option<&[ArenaEffectSlot]>,
    audio: AudioSignal,
    practice: Option<u16>,
    motion_state: Option<&AudioMotion>,
) -> StageCompositeParams {
    let arena = &ws.arena;
    let (live, cue, review, clock) = match sources {
        Sources::Desk { live, cue } => (live, cue, None, arena.fx_clock),
        Sources::Review(review) => (None, None, Some(review), arena.fx_clock),
        Sources::Timeline(bar) => (None, None, None, Some(bar)),
    };
    let live = live.filter(|&layer| ws.track_role(layer) != Some(TrackRole::Audio));
    let beat = clock.filter(|time| time.is_finite())
        .map_or(arena.beat_phase, |time| time.rem_euclid(1.));
    let global_bypass = arena.global_bypass && draft.is_none();
    let generator_demo = matches!(audio, AudioSignal::Demo)
        && arena.audio_reaction.is_none()
        && ws.active_audio_input().is_none();
    let ([low, mid, high], camera) = match audio {
        AudioSignal::Demo if generator_demo => {
            let [_, low, mid, high] = visual_signal(beat, time);
            ([low, mid, high], response::Levels::default())
        }
        AudioSignal::Live(features) => (
            [features.low, features.mid, features.high],
            motion_state.map_or_else(
                || response::Levels::initial(&features),
                |state| state.fx.read(&features),
            ),
        ),
        AudioSignal::Demo | AudioSignal::Disconnected => ([0.; 3], response::Levels::default()),
    };
    let reaction = camera.zoom(Trigger::Band);
    // Even a completely silent PCM stream owns the response. Changing the
    // rehearsal switch must not alter band values, ENV, FFT or source clocks.
    let motion = if matches!(audio, AudioSignal::Live(_)) {
        arena
            .audio_reaction
            .filter(|_| !global_bypass)
            .map(|link| (link, reaction))
    } else {
        practice.and_then(|layer| practice_motion(ws, layer, beat))
    };
    let view = View {
        ws,
        sequence_clock: clock.unwrap_or(beat),
        review,
        fx_audio: audio,
        time,
        beat,
        live,
        cue,
        reaction: motion,
        dot_input: match audio {
            AudioSignal::Demo if ws.active_audio_input().is_none() => None,
            AudioSignal::Live(_) => Some(motion_state.map_or(Pose {
                size: reaction,
                ..Pose::default()
            }, |state| state.dot.pose)),
            AudioSignal::Demo | AudioSignal::Disconnected => Some(Pose::default()),
        },
        low,
        mid,
        high,
        camera,
        generator_demo,
        fft: audio.control_meter(ModSource::Fft).unwrap_or(0.5),
        audio_pulse: audio.control_meter(ModSource::Env).unwrap_or(0.),
    };
    let mut params = StageCompositeParams {
        time_sec: time,
        beat_phase: beat,
        fft_low: view.low,
        fft_mid: view.mid,
        fft_high: view.high,
        master_opacity: arena.master_opacity.clamp(0., 1.),
        crossfader: arena.crossfader.clamp(0., 1.),
        blackout: arena.blackout,
        global_bypass,
        ..Default::default()
    };
    if arena.show_test_card {
        params.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::TestBars,
            ..Default::default()
        };
        params.global_bypass = true;
        return params;
    }
    params.layer_order = ws.layer_indices();
    params.layers = std::array::from_fn(|i| view.layer(i));
    params.fx = view.master(&params.layers, draft.unwrap_or(&arena.effects_stack));
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lyrics::{parse_lrc, LyricBinding, LyricVisual},
        preferences::{AudioInputBackend, AudioInputSource},
    };
    use voidcast_native::audio_analysis::{AudioAnalyzer, AudioBand};
    fn layer(ws: &StudioWorkspace, cue: Option<Key>) -> LayerRenderInput {
        scene(ws, 4., None, cue, None).layers[0]
    }
    fn close(x: f32, y: f32) {
        assert!((x - y).abs() < 0.00001, "{x} vs {y}");
    }

    fn sketch(ws: &StudioWorkspace, column: u16, elapsed: f32) -> Option<StageCompositeParams> {
        let check = ws.column_check(column, Default::default());
        review_scene(
            ws,
            &check,
            2.,
            elapsed,
            AudioSignal::Demo,
            &AudioMotion::default(),
        )
    }

    #[test]
    fn layer_order_reaches_program_preview_and_column_review_without_moving_sources() {
        use crate::workspace::LayerMove;

        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let pgm = scene(&ws, 2., None, None, None);
        let preview = scene(&ws, 2., None, Some((0, 1)), None);
        let review = sketch(&ws, 1, 0.).unwrap();
        let before = ws.column_check(1, Default::default());
        ws.move_layer(0, LayerMove::Top).unwrap();
        for (old, next) in [
            (pgm, scene(&ws, 2., None, None, None)),
            (preview, scene(&ws, 2., None, Some((0, 1)), None)),
            (review, sketch(&ws, 1, 0.).unwrap()),
        ] {
            assert_eq!(old.layer_order, [0, 1, 2, 3]);
            assert_eq!(next.layer_order, [1, 2, 3, 0]);
            assert_eq!(next.layers, old.layers);
        }
        assert!(
            review_scene(
                &ws,
                &before,
                2.,
                0.,
                AudioSignal::Demo,
                &AudioMotion::default()
            )
            .is_none()
        );
    }

    #[test]
    fn column_review_matches_go_with_audio_and_fx_without_hitting_program() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.clip_in_norm = 0.18;
        ws.arena.clip_out_norm = 0.75;
        ws.arena.clip_speed = 1.25;
        ws.arena.clip_playhead = 0.48;
        ws.arena.clip_scale = 1.2;
        ws.arena.layer_strips[4].bus = CrossfaderBus::A;
        ws.arena.crossfader = 0.25;
        ws.clip_matrix.layer_opacity[4] = 0.5;
        let mut fx = crate::fx::new_slot(4).unwrap();
        fx.trigger = Trigger::Treble;
        ws.arena.layer_effects[0] = vec![fx.clone()];
        ws.clip_matrix.slot_mut(0, 1).unwrap().clip_effects = vec![fx.clone()];
        ws.arena.effects_stack = vec![fx];
        ws.arena.audio_reaction = Some(AudioReaction {
            layer: 0,
            mode: AudioReactionMode::Both,
            amount: 0.75,
        });
        let audio = AudioSignal::Live(AudioFeatures {
            selected_level: 0.15,
            high: 0.22,
            beat_pulse: 0.6,
            ..Default::default()
        });
        let mut motion = AudioMotion::default();
        motion.advance(audio, 2., 100);
        let check = ws.column_check(1, Default::default());
        let render =
            |ws: &StudioWorkspace| review_scene(ws, &check, 2., 0.125, audio, &motion).unwrap();
        let expected = render(&ws);
        assert!(expected.fx.mirror_x && !expected.fx.rack.is_empty());
        assert!(!expected.layers[0].clip_fx.is_empty() && !expected.layers[0].fx.rack.is_empty());
        assert!(expected.layers[0].playhead > 0.18 && expected.layers[0].playhead < 0.48);
        ws.arena.piano_flash.invert = true;
        ws.arena.drum.keyboard(6, 127);
        let playing = |ws: &StudioWorkspace| {
            scene_with_motion(ws, 2., None, None, None, audio, None, Some(&motion))
        };
        let before = playing(&ws);
        let slots = ws.clip_matrix.slots.clone();
        assert_eq!(render(&ws), expected);
        assert_eq!(playing(&ws), before);
        assert_eq!(ws.clip_matrix.slots, slots);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert_eq!(ws.arena.clip_playhead, 0.48);

        ws.arena.piano_flash.invert = false;
        let beat = ws.arena.beat_phase;
        ws.trigger_arena_column(1).unwrap();
        ws.advance_playback(0.125);
        ws.arena.beat_phase = beat; // compare against the same mixer clock
        assert_eq!(
            expected,
            base_scene(&ws, 2., None, None, None, audio, None, Some(&motion))
        );
    }

    #[test]
    fn column_review_restarts_a_running_generator_stops_empty_rows_and_places_file_art() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        ws.assign_slot_shader(0, 8, 8, "Loop").unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        ws.advance_playback(0.75);
        ws.assign_slot_media(
            3,
            8,
            "poster.mov".into(),
            "Poster".into(),
            "video".into(),
            (800, 600),
        )
        .unwrap();
        ws.arena.clip_in_norm = 0.25;
        ws.arena.clip_playhead = 0.5;
        ws.arena.clip_pos_x = 0.1;
        let expected = sketch(&ws, 8, 0.).unwrap();
        assert_eq!(expected.layers[0].playhead, 0.);
        assert!(!expected.layers[1].active && !expected.fx.mirror_x);
        assert!(expected.layers[2].active && expected.layers[2].source_time_sec.is_none());
        assert_eq!(expected.layers[2].playhead, 0.25);
        let later = sketch(&ws, 8, 0.25).unwrap();
        assert!(later.layers[0].playhead > 0.);
        assert_eq!(later.layers[2].playhead, 0.25);
        assert!(ws.clip_transport((0, 8)).unwrap().head > 0.);
        ws.trigger_arena_column(8).unwrap();
        assert_eq!(expected, scene(&ws, 2., None, None, None));
    }

    #[test]
    fn column_review_preserves_running_picture_and_fx_under_parked_destinations() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.set_track_role(1, TrackRole::Effect).unwrap();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.clip_matrix.slot_mut(1, 1).unwrap().effect_clip = Some(EffectClipKind::MirrorX);
        ws.trigger_clip_live(1, 1).unwrap();
        let lyrics = LyricVisual::new(parse_lrc("[00:00]Manual").unwrap());
        ws.clear_slot(3, 0).unwrap();
        ws.assign_slot_lyrics(3, 0, lyrics, "Words").unwrap();
        ws.trigger_clip_live(3, 1).unwrap();
        ws.advance_playback(0.35);
        let before = scene(&ws, 2., None, None, None);
        let expected = sketch(&ws, 0, 0.).unwrap();
        assert!(expected.fx.mirror_x && expected.layers[2].active);
        assert_eq!(sketch(&ws, 0, 0.9).unwrap().layers[2], before.layers[2]);
        ws.trigger_arena_column(0).unwrap();
        assert_eq!(expected, scene(&ws, 2., None, None, None));
    }

    #[test]
    fn column_review_allows_bound_lyric_release_but_not_a_missing_overlay() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let mut text = LyricVisual::new(parse_lrc("[00:00]Verse").unwrap());
        text.set_binding(Some(LyricBinding {
            track_id: 0,
            clip_id: Some(ws.clip_matrix.slot(0, 0).unwrap().id),
            clear_on_other_clip_on_track: true,
        }));
        ws.assign_slot_lyrics(3, 10, text, "Verse").unwrap();
        ws.trigger_clip_live(3, 10).unwrap();
        assert!(sketch(&ws, 0, 0.).is_none());
        let expected = sketch(&ws, 1, 0.).unwrap();
        assert!(!expected.layers[2].active);
        assert_eq!(ws.running_slot(3).unwrap().column, 10);
        ws.trigger_arena_column(1).unwrap();
        assert_eq!(expected, scene(&ws, 2., None, None, None));
    }

    #[test]
    fn column_review_rejects_stale_incomplete_and_captured_compositions() {
        use crate::workspace::{PictureSignals, BEAT_DOT_SHADER};
        let mut ws = StudioWorkspace::new();
        let try_review = |ws: &StudioWorkspace, check| {
            review_scene(
                ws,
                &check,
                2.,
                0.,
                AudioSignal::Demo,
                &AudioMotion::default(),
            )
        };
        let check = ws.column_check(1, Default::default());
        assert!(try_review(&ws, check).is_some());
        for ready in [true, false] {
            let signals = PictureSignals::observe(&ws, Some(1), [ready; 4]);
            assert!(try_review(&ws, ws.column_check(1, signals)).is_none());
        }
        ws.trigger_clip_live(0, 0).unwrap();
        assert!(try_review(&ws, check).is_none());
        ws.assign_slot_shader(0, 8, BEAT_DOT_SHADER, "Legacy")
            .unwrap();
        assert!(sketch(&ws, 8, 0.).is_none());
        ws.clip_matrix.slot_mut(1, 1).unwrap().offline_path = Some("lost.mov".into());
        assert!(sketch(&ws, 1, 0.).is_none());
        assert!(sketch(&ws, 0, f32::NAN).is_none());
        ws.arena.freeze_hold = true;
        assert!(sketch(&ws, 0, 0.).is_none());
    }

    #[test]
    fn generator_cycles_without_driving_a_fake_audio_control() {
        let first = visual_signal(0., 0.);
        assert_eq!(first, visual_signal(0., 4.));
        for (a, b) in visual_signal(0., 3.99999).into_iter().zip(first) {
            assert!((a - b).abs() < 0.0001);
        }
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.knobs[5].mod_source = ModSource::None;
        for source in [ModSource::Fft, ModSource::Env] {
            ws.arena.layer_strips[0].mod_scale = source;
            for input in [
                AudioSignal::Demo,
                AudioSignal::Disconnected,
                AudioSignal::Live(AudioFeatures::default()),
            ] {
                for phase in [0., 0.25, 0.7] {
                    ws.arena.beat_phase = phase;
                    assert_eq!(input.control_meter(source), None);
                    let out = scene_with_audio(&ws, phase, None, None, None, input, None);
                    close(out.layers[0].scale, 1.);
                    if matches!(input, AudioSignal::Demo) {
                        assert!(out.fft_low > 0.);
                    }
                }
            }
        }
    }

    #[test]
    fn camera_follows_clock_peak_and_returns_to_the_authored_transform() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.knobs[5].mod_source = ModSource::None;
        let mut zoom = crate::fx::new_slot(crate::fx::FRAME_ZOOM).unwrap();
        zoom.param_value = 1.6;
        zoom.mod_source = ModSource::Bpm;
        ws.arena.effects_stack = vec![zoom.clone()];
        ws.arena.layer_strips[0].mod_scale = ModSource::Bpm;
        ws.arena.beat_phase = 0.;
        let hit = scene(&ws, 1., None, None, None);
        close(hit.fx.rack.as_slice()[0].value, 0.4);
        close(hit.layers[0].scale, 1.42);
        ws.arena.beat_phase = 0.25;
        let later = scene(&ws, 1.12, None, None, None);
        assert!(later.fx.rack.as_slice()[0].value < 0.4);
        assert!(later.layers[0].scale < 1.42);
        ws.arena.beat_phase = 0.8;
        let dry = scene(&ws, 1.4, None, None, None);
        assert!(dry.fx.rack.is_empty());
        close(dry.layers[0].scale, 1.);
        assert_eq!(&ws.arena.effects_stack, &[zoom]);
    }

    #[test]
    fn quiet_kick_reaches_program_and_preview_once_even_without_tempo_lock() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.knobs[5].mod_source = ModSource::None;
        ws.arena.audio_reaction = Some(AudioReaction {
            layer: 0,
            mode: AudioReactionMode::Zoom,
            amount: 0.6,
        });
        let mut zoom = crate::fx::new_slot(crate::fx::FRAME_ZOOM).unwrap();
        zoom.trigger = Trigger::Hit;
        ws.arena.effects_stack = vec![zoom];
        let mut motion = AudioMotion::default();
        let mut f = AudioFeatures { frames_processed: 100, ..Default::default() };
        motion.advance(AudioSignal::Live(f), 0., 100);
        f.selected_level = 0.050;
        f.low = f.selected_level;
        f.frames_processed += 800;
        motion.advance(AudioSignal::Live(f), 0.016, 100);
        let render = |motion: &AudioMotion, audio: AudioSignal, now| {
            scene_with_motion(&ws, now, None, None, None, audio, None, Some(motion))
        };
        let hit = render(&motion, AudioSignal::Live(f), 0.016);
        let preview = scene_with_motion(
            &ws, 0.016, None, Some((0, 0)), None, AudioSignal::Live(f), None, Some(&motion),
        );
        assert!(hit.layers[0].scale > 1.30);
        close(hit.layers[0].scale, preview.layers[0].scale);
        assert_eq!(hit.fx.rack, preview.fx.rack);
        assert!(hit.fx.rack.as_slice()[0].value > 0.35);
        motion.advance(AudioSignal::Live(f), 0.28, 100);
        let rest = render(&motion, AudioSignal::Live(f), 0.28);
        assert!(rest.fx.rack.is_empty());
        assert!(rest.layers[0].scale < 1.03);
        motion.advance(AudioSignal::Disconnected, 0.29, 100);
        let unplugged = render(&motion, AudioSignal::Disconnected, 0.29);
        close(unplugged.layers[0].scale, 1.);
        assert!(unplugged.fx.rack.is_empty());
    }

    #[test]
    fn beat_dot_follows_the_band_or_bpm_but_never_fills_in_missing_audio() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.assign_slot_shader(3, 10, crate::workspace::BEAT_DOT_SHADER, "Beat Dot").unwrap();
        let source = |ws: &StudioWorkspace, audio, cue| {
            let layer = &scene_with_audio(ws, 0., None, cue, None, audio, None).layers[2];
            assert!(layer.active);
            assert_eq!(layer.shader, StarterShader::BeatDot);
            layer.source_signal.unwrap()
        };
        let mut audio = AudioSignal::Demo;
        ws.arena.beat_phase = 0.;
        let preview = source(&ws, audio, Some((3, 10)));
        close(preview[1], 1.);
        ws.trigger_clip_live(3, 10).unwrap();
        assert_eq!(source(&ws, audio, None), preview);
        ws.arena.beat_phase = 0.41;
        let fluid = source(&ws, audio, None);
        assert!(fluid[0] < 0.);
        ws.set_dot_bounce(3, 10, true).unwrap();
        close(source(&ws, audio, None)[0], -fluid[0]);
        ws.arena.beat_phase = 0.82;
        close(source(&ws, audio, None)[1], 0.);
        ws.arena.beat_phase = 0.;
        audio.arm();
        audio.update(None);
        assert_eq!(source(&ws, audio, None), [0.; 4]);
        let mut features = AudioFeatures {
            low: 1., envelope: 1., beat_pulse: 1., selected_band: AudioBand::High,
            ..Default::default()
        };
        audio.update(Some(features));
        assert_eq!(source(&ws, audio, None), [0.; 4], "wrong band");
        features.selected_level = 0.82;
        audio.update(Some(features));
        let hit = source(&ws, audio, None);
        close(hit[1], reaction_strength(features));
        assert!(hit[1] > 0.9);
        features.beat_pulse = 0.;
        audio.update(Some(features));
        assert!(source(&ws, audio, None)[1] < hit[1]);
        audio.update(None);
        assert_eq!(source(&ws, audio, None), [0.; 4]);
        let resting = dot_signal(0., 2.83, Some(Pose::default()));
        assert_eq!(resting, dot_signal(0.5, 2.83, Some(Pose::default())));
        assert!(resting[1] < 0.035 && resting[2] > 0.99);
        close(dot_signal(0., 2.83, None)[2], 1.);
    }

    #[test]
    fn beat_dot_bounces_only_on_the_assigned_band_over_a_steady_tone() {
        for selection in [BandSelection::High, BandSelection::custom(5000, 7000)] {
            let mut dot = DotMotion::default();
            let mut pcm = AudioFeatures {
                selected_level: 0.08,
                selection,
                ..Default::default()
            };
            for frame in 0..=30 {
                pcm.frames_processed = frame;
                dot.advance(AudioSignal::Live(pcm), frame as f32 / 60.);
            }
            let resting = dot.pose.phase;
            pcm.beat = true; // Bass kick under a sustained treble note.
            pcm.frames_processed += 1;
            dot.advance(AudioSignal::Live(pcm), 0.55);
            dot.advance(AudioSignal::Live(pcm), 0.66);
            assert_eq!(dot.pose.phase, resting);
            pcm.frames_processed += 1;
            pcm.beat = false;
            pcm.beat_pulse = 1.;
            dot.advance(AudioSignal::Live(pcm), 0.71);
            dot.advance(AudioSignal::Live(pcm), 0.84);
            assert!((0.40..0.48).contains(&dot.pose.phase));
        }
    }

    #[test]
    fn beat_dot_separates_expression_from_single_hits_and_releases_without_a_clock() {
        let mut dot = DotMotion::default();
        let mut pcm = AudioFeatures { selected_level: 0.87, beat_pulse: 1., ..Default::default() };
        dot.advance(AudioSignal::Live(pcm), 0.);
        dot.advance(AudioSignal::Live(pcm), 0.12);
        assert!(dot.pose.phase > 0.3 && dot.pose.size > 0.8 && dot.pose.mood < 0.2);
        for frame in 8..=120 {
            pcm.frames_processed = frame;
            dot.advance(AudioSignal::Live(pcm), frame as f32 / 60.);
        }
        assert!(dot.pose.mood > 0.85);
        assert_eq!(dot.pose.phase, 1., "a sustained level is not a second hit");
        pcm.selected_level = 0.;
        for frame in 121..=360 {
            pcm.frames_processed = frame;
            pcm.beat = true;
            dot.advance(AudioSignal::Live(pcm), frame as f32 / 60.);
            assert_eq!(dot.pose.phase, 1., "wrong-band kick");
        }
        assert!(dot.pose.size < 0.001 && dot.pose.mood < 0.05);
        dot.advance(AudioSignal::Disconnected, 6.);
        assert_eq!(dot_signal(0., 0., Some(dot.pose)), [0.; 4]);
    }

    #[test]
    fn live_audio_drives_shader_bands_and_selected_band_modulation() {
        let mut ws = StudioWorkspace::new();
        ws.arena.knobs[5].mod_source = ModSource::None;
        let strip = &mut ws.arena.layer_strips[0];
        strip.scale = 1.0;
        strip.mod_scale = ModSource::Fft;
        let features = AudioFeatures {
            low: 0.91,
            mid: 0.42,
            high: 0.12,
            envelope: 0.48,
            beat_pulse: 0.80,
            full_beat_pulse: 0.8,
            bpm: Some(124.0),
            tempo_confidence: 0.8,
            tempo_frame: None,
            transient: 0.82,
            beat: true,
            selected_band: AudioBand::Low,
            selection: voidcast_native::audio_analysis::BandSelection::Low,
            selected_level: 0.91,
            frames_processed: 512,
            music: Default::default(),
        };
        let live = AudioSignal::Live(features);
        let params = scene_with_audio(&ws, 4.0, None, None, None, live, None);
        assert_eq!(params.fft_low, 0.91);
        assert_eq!(params.fft_mid, 0.42);
        assert_eq!(params.fft_high, 0.12);
        close(params.layers[0].scale, 1.0 + (0.91 - 0.5) * 0.28);
        if let Some(signal) = params.layers[0].source_signal {
            assert_eq!(signal[1], features.low);
            assert_eq!(signal[2], features.mid);
            assert_eq!(signal[3], features.high);
        }

        ws.arena.layer_strips[0].mod_scale = ModSource::Env;
        let env = scene_with_audio(&ws, 4.0, None, None, None, live, None);
        close(
            env.layers[0].scale,
            1.0 + (0.48 * 0.55 + 0.80 * 0.45) * 0.22,
        );
    }
    #[test]
    fn audio_gates_are_independent_of_the_demo_clock_and_each_other() {
        use crate::fx::Trigger::*;
        for silent in [AudioSignal::Demo, AudioSignal::Disconnected] {
            assert_eq!(silent.trigger_level(Off), Some(1.));
            for trigger in [Band, Bass, Mids, Treble, Hit, Drum, Inst] {
                assert_eq!(silent.trigger_level(trigger), None);
            }
        }
        let rms = AudioSignal::Live(AudioFeatures {
            low: 0.9,
            mid: 0.3,
            high: 0.004,
            selected_level: 0.,
            beat_pulse: 1.,
            ..Default::default()
        });
        let gate = |source| rms.trigger_level(source).unwrap();
        assert!(gate(Bass) > gate(Mids) && gate(Mids) > 0.);
        for source in [Band, Hit, Treble] {
            assert_eq!(gate(source), 0.);
        }
        let bad = AudioSignal::Live(AudioFeatures {
            low: f32::NAN,
            selected_level: 0.9,
            beat_pulse: f32::INFINITY,
            ..Default::default()
        });
        assert_eq!(bad.trigger_level(Bass), None);
        assert_eq!(bad.trigger_level(Hit), None);
        assert!(bad.trigger_level(Band).unwrap() > 0.);
    }

    #[test]
    fn a_quiet_band_can_move_an_fx_without_echoing_the_loudest_band() {
        use crate::fx::Trigger::*;
        let sparse = |low| {
            AudioSignal::Live(AudioFeatures {
                low,
                mid: 0.022,
                selected_level: 0.022,
                ..Default::default()
            })
        };
        assert!(sparse(0.).trigger_level(Mids).unwrap() > 0.);
        assert_eq!(sparse(0.7).trigger_level(Mids), Some(0.));
        // A deliberately chosen narrow band stays independent.
        assert_eq!(sparse(0.).trigger_level(Band), sparse(0.7).trigger_level(Band));
    }

    #[test]
    fn audio_drives_zoom_depth_and_fx_mix_in_all_three_racks() {
        use crate::fx::{new_slot, Trigger, FRAME_ZOOM};
        use voidcast_native::renderer::FxKind;
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let mut zoom = new_slot(FRAME_ZOOM).unwrap();
        zoom.trigger = Trigger::Band;
        let mut glow = new_slot(4).unwrap();
        glow.trigger = Trigger::Treble;
        let mut hit = new_slot(15).unwrap();
        hit.trigger = Trigger::Hit;
        ws.arena.effects_stack = vec![zoom.clone()];
        ws.arena.layer_effects[0] = vec![glow.clone()];
        ws.clip_matrix.slot_mut(0, 0).unwrap().clip_effects = vec![hit.clone()];
        let render = |audio| scene_with_audio(&ws, 1., None, None, None, audio, None);
        for silent in [
            AudioSignal::Demo,
            AudioSignal::Disconnected,
            AudioSignal::Live(AudioFeatures::default()),
        ] {
            let frame = render(silent);
            assert!(frame.fx.rack.is_empty());
            assert!(frame.layers[0].fx.rack.is_empty());
            assert!(frame.layers[0].clip_fx.is_empty());
        }
        let live = AudioSignal::Live(AudioFeatures {
            selected_level: 0.15,
            high: 0.22,
            beat_pulse: 0.6,
            ..Default::default()
        });
        let frame = render(live);
        let op = frame.fx.rack.as_slice()[0];
        assert_eq!(op.kind, FxKind::Zoom);
        close(op.mix, 1.);
        assert!(op.value > 0.30 && op.value <= 0.50);
        close(
            frame.layers[0].fx.rack.as_slice()[0].mix,
            glow.opacity * live.trigger_level(Trigger::Treble).unwrap(),
        );
        close(frame.layers[0].clip_fx.as_slice()[0].mix, 0.6 * hit.opacity);
        let mut preview = zoom;
        preview.trigger = Trigger::Bass;
        let draft = scene_with_audio(&ws, 1., None, None, Some(&[preview]), live, None);
        assert!(draft.fx.rack.is_empty());
        assert_eq!(render(live).fx.rack, frame.fx.rack);
    }

    #[test]
    fn default_fx_solo_preserves_program_preview_and_live_input_pixels() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        let frames = |ws: &StudioWorkspace| {
            [
                scene(ws, 1., None, None, None),
                scene(ws, 1., None, Some((0, 2)), None),
                scene(ws, 1., Some(3), None, None),
            ]
        };
        let normal = frames(&ws);
        assert!(normal[0].fx.mirror_x && normal[0].layers[..3].iter().all(|l| l.active));
        ws.arena.layer_strips[4].solo = true;
        assert_eq!(frames(&ws), normal);
        ws.arena.layer_strips[4].bypassed = true;
        let bypassed = frames(&ws);
        assert!(!bypassed[0].fx.mirror_x);
        assert_eq!(bypassed[0].layers[..3], normal[0].layers[..3]);
        ws.arena.layer_strips[4].bypassed = false;
        ws.eject_arena_layer(4);
        let empty = frames(&ws);
        assert!(!empty[0].fx.mirror_x);
        assert_eq!(empty[0].layers[..3], normal[0].layers[..3]);
    }

    #[test]
    fn effect_lane_rack_follows_its_fader_and_bus_without_muting_live_pads() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(1, TrackRole::Effect).unwrap();
        ws.clip_matrix.slot_mut(1, 1).unwrap().effect_clip = Some(EffectClipKind::Rack(15));
        ws.trigger_arena_column(1).unwrap();
        let strip = &mut ws.arena.layer_strips[1];
        strip.bus = CrossfaderBus::A;
        strip.mod_opacity = ModSource::None;
        ws.clip_matrix.layer_opacity[1] = 0.5;
        ws.arena.crossfader = 0.5;
        let render = |ws: &StudioWorkspace| scene(ws, 1., None, None, None).fx.performance;
        let first = render(&ws);
        assert_eq!(first.as_slice().len(), 1);
        assert!((first.as_slice()[0].mix - 0.85 * 0.25).abs() < 0.0001);
        assert!(ws.arena.drum.set_effect(0, Some(crate::fx::FRAME_ZOOM)));
        assert_eq!(render(&ws), first);
        ws.arena.drum.keyboard(0, 127);
        assert_eq!(render(&ws).as_slice().len(), 2);
        ws.arena.crossfader = 1.;
        let pads = render(&ws);
        assert_eq!(pads.as_slice().len(), 1);
        ws.arena.crossfader = 0.;
        ws.arena.layer_strips[1].bypassed = true;
        assert_eq!(render(&ws), pads);
    }

    #[test]
    fn mixed_solos_isolate_the_selected_picture_and_fx_lanes_only() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(1, TrackRole::Effect).unwrap();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        let pad = ws.clip_matrix.slot_mut(1, 1).unwrap();
        pad.effect_clip = Some(EffectClipKind::BeatStrobe);
        ws.trigger_arena_column(1).unwrap();
        let routing = |ws: &StudioWorkspace| {
            let p = scene(ws, 1., None, None, None);
            (
                p.layers[0].active,
                p.layers[2].active,
                p.fx.strobe_enabled,
                p.fx.mirror_x,
            )
        };
        assert_eq!(routing(&ws), (true, true, true, true));
        ws.arena.layer_strips[4].solo = true;
        assert_eq!(routing(&ws), (true, true, false, true));
        ws.arena.layer_strips[3].solo = true;
        assert_eq!(routing(&ws), (false, true, false, true));
        ws.arena.layer_strips[4].solo = false;
        assert_eq!(routing(&ws), (false, true, false, false));
        ws.arena.layer_strips[1].solo = true;
        assert_eq!(routing(&ws), (false, true, true, false));
        ws.arena.layer_strips[3].solo = false;
        ws.arena.layer_strips[4].solo = true;
        assert_eq!(routing(&ws), (true, true, true, true));
    }

    #[test]
    fn input_pad_is_not_a_picture_and_its_solo_never_mutes_visuals() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.set_track_role(3, TrackRole::Audio).unwrap();
        let profile = AudioInputSource {
            backend: AudioInputBackend::DirectShow,
            device: "Test input".into(),
            host: String::new(),
            buffer_ms: 100,
            sample_rate_hz: 48_000,
            buffer_frames: 0,
            channel_pair: 0,
            auto_gain: false,
            continuous: true,
        };
        ws.assign_slot_audio(3, 10, profile).unwrap();
        ws.trigger_clip_live(3, 10).unwrap();
        ws.trigger_clip_live(4, 1).unwrap();
        ws.arena.layer_strips[3].solo = true;
        let draft = sketch(&ws, 1, 0.).unwrap();
        assert_eq!([draft.fft_low, draft.fft_mid, draft.fft_high], [0.; 3]);
        assert!(draft.layers[0].active && !draft.layers[2].active);
        assert_eq!(ws.active_audio_input().map(|(l, c, _)| (l, c)), Some((3, 10)));
        // A connected pad awaiting its first block must not be mistaken for
        // an invitation to demonstrate a beat.
        for audio in [AudioSignal::Demo, AudioSignal::Disconnected] {
            assert_eq!(rehearsal(&ws, audio, Some(0)), rehearsal(&ws, audio, None));
        }
        for cue in [None, Some((3, 10))] {
            let p = scene(&ws, 1., Some(3), cue, None);
            assert!(p.layers[0].active && p.fx.mirror_x);
            assert_eq!([p.fft_low, p.fft_mid, p.fft_high], [0.; 3]);
            assert!(!p.layers[2].active);
            assert!(p.layers[2].source_signal.is_none());
        }
        ws.arena.layer_strips[1].solo = true;
        assert!(!layer(&ws, None).active);
    }

    #[test]
    fn preview_models_bound_lyric_release_without_clearing_program() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        let mut visual = LyricVisual::new(parse_lrc("[00:00]Row A").unwrap());
        visual.set_binding(Some(LyricBinding {
            track_id: 0,
            clip_id: Some(ws.clip_matrix.slot(0, 0).unwrap().id),
            clear_on_other_clip_on_track: true,
        }));
        ws.assign_slot_lyrics(3, 10, visual, "Test").unwrap();
        ws.trigger_clip_live(3, 10).unwrap();
        let shown = |ws: &StudioWorkspace, cue| scene(ws, 0., None, cue, None).layers[2].active;
        assert!(shown(&ws, Some((0, 0))));
        assert!(shown(&ws, Some((1, 1))));
        ws.select_clip_for_preview(0, 1).unwrap();
        assert!(!shown(&ws, Some((0, 1))));
        assert!(shown(&ws, None));
        ws.start_take_transition();
        ws.advance_playback(2.);
        assert!(!shown(&ws, None));
    }

    #[test]
    fn drum_hits_reach_master_without_mutating_the_authored_rack() {
        let mut ws = StudioWorkspace::new();
        let master = |ws: &StudioWorkspace| scene(ws, 0., None, None, None).fx;
        let dry = master(&ws);
        ws.arena.drum.midi(1, 63);
        ws.arena.drum.keyboard(6, 127);
        let hit = master(&ws);
        close(hit.glitch_tear, 0.75 * 63. / 127.);
        close(hit.color_flow, 0.95);
        assert_eq!(hit.rack, dry.rack);
        assert_eq!(hit.strobe_enabled, dry.strobe_enabled);
        ws.arena.drum.keyboard(6, 0);
        ws.arena.drum.advance(2.);
        assert_eq!(master(&ws), dry);
    }

    fn rehearsal(
        ws: &StudioWorkspace,
        audio: AudioSignal,
        layer: Option<u16>,
    ) -> StageCompositeParams {
        scene_with_audio(ws, 2., None, None, None, audio, layer)
    }

    #[test]
    fn practice_pulse_only_scales_l2_then_restores_the_entire_scene() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        ws.arena.beat_phase = 0.;
        ws.arena.layer_strips[0].mod_scale = ModSource::Fft;
        ws.arena.layer_strips[3].mod_opacity = ModSource::Env;
        let original = scene(&ws, 2., None, None, None);
        let mut hit = rehearsal(&ws, AudioSignal::Demo, Some(1));
        assert!(hit.layers[1].active);
        close(hit.layers[1].scale, original.layers[1].scale * 1.525);
        hit.layers[1].scale = original.layers[1].scale;
        assert_eq!(hit, original, "no signal, rack or other layer may change");
        assert_eq!(rehearsal(&ws, AudioSignal::Demo, None), original);
        assert!(ws.arena.audio_reaction.is_none());

        let scale = |ws: &StudioWorkspace| {
            rehearsal(ws, AudioSignal::Disconnected, Some(1)).layers[1].scale
        };
        let peak = scale(&ws);
        ws.arena.beat_phase = 0.32;
        let mid = scale(&ws);
        ws.arena.beat_phase = 0.8;
        let rest = scale(&ws);
        assert!(peak > mid && mid > rest);
        close(
            rest,
            rehearsal(&ws, AudioSignal::Disconnected, None).layers[1].scale,
        );
        ws.arena.beat_phase = 0.9999;
        close(scale(&ws), peak);
    }

    #[test]
    fn practice_zoom_uses_the_calibrated_fx_beat_before_the_local_phase() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        for (local, clock, gain) in [
            (0.8, Some(2.), 1.525),
            (0., Some(1.8), 1.),
            (0., None, 1.525),
            (0.8, Some(f32::NAN), 1.),
        ] {
            ws.arena.beat_phase = local;
            ws.arena.fx_clock = clock;
            let dry = rehearsal(&ws, AudioSignal::Disconnected, None);
            let hit = rehearsal(&ws, AudioSignal::Disconnected, Some(1));
            close(hit.layers[1].scale, dry.layers[1].scale * gain);
        }
    }

    #[test]
    fn practice_pulse_uses_matching_controls_and_always_yields_to_live_pcm() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        ws.arena.beat_phase = 0.;
        for mode in [
            AudioReactionMode::Zoom,
            AudioReactionMode::Glow,
            AudioReactionMode::Both,
        ] {
            let saved = AudioReaction {
                layer: 3,
                mode,
                amount: 0.3,
            };
            ws.arena.audio_reaction = Some(saved);
            let dry = rehearsal(&ws, AudioSignal::Disconnected, None);
            let hit = rehearsal(&ws, AudioSignal::Disconnected, Some(3));
            let mut expected = dry;
            if mode != AudioReactionMode::Glow {
                expected.layers[2].scale *= 1. + saved.amount * 0.70;
            }
            if mode != AudioReactionMode::Zoom {
                expected.layers[2].fx.bloom_intensity = 0.9 * saved.amount;
            }
            assert_eq!(hit, expected);
            let other = rehearsal(&ws, AudioSignal::Disconnected, Some(1));
            assert_eq!(other.layers[2], dry.layers[2]);
            close(other.layers[1].scale, dry.layers[1].scale * 1.525);
            assert_eq!(ws.arena.audio_reaction, Some(saved));
            for level in [0., 0.85] {
                let live = AudioSignal::Live(AudioFeatures {
                    selected_level: level,
                    low: level,
                    beat_pulse: level,
                    ..Default::default()
                });
                assert_eq!(rehearsal(&ws, live, Some(3)), rehearsal(&ws, live, None));
                assert_eq!(rehearsal(&ws, live, Some(1)), rehearsal(&ws, live, None));
            }
        }
    }

    #[test]
    fn practice_pulse_respects_on_air_bypasses_and_hidden_layers() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        ws.arena.beat_phase = 0.;
        let unchanged = |ws: &StudioWorkspace| {
            assert_eq!(
                rehearsal(ws, AudioSignal::Demo, Some(1)),
                rehearsal(ws, AudioSignal::Demo, None)
            );
        };
        ws.arena.global_bypass = true;
        unchanged(&ws);
        ws.arena.global_bypass = false;
        ws.arena.layer_strips[1].bypassed = true;
        unchanged(&ws);
        ws.arena.layer_strips[1].bypassed = false;
        ws.arena.layer_strips[0].solo = true;
        unchanged(&ws);
        ws.arena.layer_strips[0].solo = false;
        ws.arena.layer_strips[1].bus = CrossfaderBus::A;
        ws.arena.crossfader = 1.;
        unchanged(&ws);
        ws.arena.layer_strips[1].bus = CrossfaderBus::None;
        ws.clip_matrix.layer_opacity[1] = 0.;
        unchanged(&ws);
        ws.clip_matrix.layer_opacity[1] = 1.;
        ws.eject_arena_layer(1);
        unchanged(&ws);
        ws.trigger_clip_live(1, 1).unwrap();
        ws.enter_on_air().unwrap();
        unchanged(&ws);
    }

    #[test]
    fn reaction_follows_selected_pcm_band_on_sparse_layer_only() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(1).unwrap();
        let signal = AudioSignal::Live(AudioFeatures {
            low: 0.8,
            selected_level: 0.8,
            beat_pulse: 1.,
            ..Default::default()
        });
        let render =
            |ws: &StudioWorkspace, signal| scene_with_audio(ws, 0., None, None, None, signal, None);
        let dry = render(&ws, signal);
        for mode in [
            AudioReactionMode::Zoom,
            AudioReactionMode::Glow,
            AudioReactionMode::Both,
        ] {
            ws.arena.audio_reaction = Some(AudioReaction {
                layer: 3,
                mode,
                amount: 0.8,
            });
            let hit = render(&ws, signal);
            let src = &hit.layers[2];
            assert!(src.active);
            assert_eq!(hit.fx, dry.fx);
            assert_eq!(src.fx.rack, dry.layers[2].fx.rack);
            assert_eq!(src.opacity, dry.layers[2].opacity);
            assert_eq!(
                src.scale > dry.layers[2].scale,
                mode != AudioReactionMode::Glow
            );
            assert_eq!(src.fx.bloom_intensity > 0., mode != AudioReactionMode::Zoom);
            for i in [0, 1, 3] {
                assert_eq!(hit.layers[i], dry.layers[i]);
            }
        }
        // A loud transient entirely outside the selected band must not
        // light up the layer, even if the wide-band detector sees a beat.
        let other = AudioSignal::Live(AudioFeatures {
            low: 1.,
            envelope: 1.,
            beat_pulse: 1.,
            selected_band: AudioBand::High,
            ..Default::default()
        });
        let no_hit = render(&ws, other);
        close(no_hit.layers[2].scale, dry.layers[2].scale);
        close(no_hit.layers[2].fx.bloom_intensity, 0.);
        ws.arena.global_bypass = true;
        assert_eq!(render(&ws, signal).layers, dry.layers);
        ws.arena.global_bypass = false;
        ws.arena.audio_reaction = None;
        assert_eq!(render(&ws, signal).layers, dry.layers);
    }

    #[test]
    fn measured_low_hit_decays_and_disconnection_never_simulates_beats() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.arena.audio_reaction = Some(AudioReaction {
            layer: 0,
            mode: AudioReactionMode::Both,
            amount: 1.,
        });
        let mut state = AudioSignal::default();
        let render = |state| scene_with_audio(&ws, 0., None, None, None, state, None);
        let dry = render(state);
        let mut analyzer = AudioAnalyzer::new(48_000, 1);
        analyzer.set_selection(BandSelection::Low);
        // A single test impulse, followed by silence. No external device.
        let kick = analyzer.process_mono(&[0.8; 1024]);
        state.update(Some(kick));
        let hit = render(state);
        assert!(hit.layers[0].scale > 1.1 * dry.layers[0].scale);
        assert!(hit.layers[0].fx.bloom_intensity > 0.15);
        for _ in 0..120 {
            state.update(Some(analyzer.process_mono(&[0.; 1024])));
        }
        let quiet = render(state);
        close(quiet.layers[0].scale, dry.layers[0].scale);
        close(quiet.layers[0].fx.bloom_intensity, 0.);
        state.update(Some(kick));
        state.update(None);
        let disconnected = render(state);
        assert_eq!(disconnected.layers, dry.layers);
        assert_eq!(disconnected.fx, dry.fx);
        ws.arena.audio_reaction = None;
        ws.arena.layer_strips[0].mod_scale = ModSource::Fft;
        for time in [0., 1.8] {
            let p = scene_with_audio(&ws, time, None, None, None, state, None);
            assert_eq!([p.fft_low, p.fft_mid, p.fft_high], [0.; 3]);
            close(p.layers[0].scale, 1.);
        }
    }

    #[test]
    fn live_texture_reaction_lifts_highlights_only_and_releases_to_the_same_pixels() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.arena.effects_stack.clear();
        ws.arena.layer_effects[0].clear();
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        ws.clip_matrix.layer_opacity[0] = 1.;
        for (i, knob) in ws.arena.knobs.iter_mut().enumerate() {
            knob.mod_source = ModSource::None;
            knob.value = if matches!(i, 2 | 5 | 6) { 0.5 } else { 0. };
        }
        let mut pipe = GpuPreviewPipeline::new();
        let mut texture = vec![0u8; 16 * 16 * 4];
        for y in 4..12 {
            for x in 4..12 {
                let p = 4 * (16 * y + x);
                texture[p..p + 4].copy_from_slice(&[185, 185, 185, 255]);
            }
        }
        pipe.set_live_input(Some((0, 16, 16, Arc::new(texture))));
        let frame = |pipe: &mut GpuPreviewPipeline, ws: &StudioWorkspace| {
            pipe.output_tick(ws, 0., false);
            let data = pipe.program_image.as_ref().unwrap().as_bytes(0).unwrap();
            let coverage = data.chunks_exact(4).filter(|p| p[1] > 16).count();
            let [w, h] = ws.arena.program_size();
            let center = data[4 * ((h / 2) * w + w / 2) as usize + 1];
            assert_eq!(&data[..4], &[0, 0, 0, 255]);
            (coverage, center)
        };
        let dry = frame(&mut pipe, &ws);
        assert!(dry.0 > 0 && dry.1 > 0);
        ws.arena.audio_reaction = Some(AudioReaction {
            layer: 0,
            mode: AudioReactionMode::Both,
            amount: 1.,
        });
        pipe.set_audio_features(Some(AudioFeatures {
            selected_level: 0.8,
            low: 0.8,
            beat_pulse: 1.,
            ..Default::default()
        }));
        let hit = frame(&mut pipe, &ws);
        assert!(hit.0 > dry.0 && hit.1 > dry.1, "dry={dry:?}, hit={hit:?}");
        pipe.set_audio_features(None);
        assert_eq!(frame(&mut pipe, &ws), dry);
    }

    #[test]
    fn clip_placement_precedes_the_layer_in_pixel_space_and_stays_on_its_pad() {
        let mut ws = StudioWorkspace::new();
        ws.arena.knobs[5].value = 0.5;
        ws.arena.knobs[5].mod_source = ModSource::None;
        ws.arena.knobs[6].value = 0.5;
        ws.arena.knobs[6].mod_source = ModSource::None;
        let strip = &mut ws.arena.layer_strips[0];
        strip.scale = 1.5;
        strip.rotation_deg = 90.;
        strip.pos_x = 0.12;
        strip.pos_y = -0.01;
        strip.mod_opacity = ModSource::None;
        strip.mod_rotation = ModSource::None;
        strip.mod_scale = ModSource::None;
        ws.clip_matrix.layer_opacity[0] = 0.8;
        ws.trigger_clip_live(0, 0).unwrap();
        let before = layer(&ws, None);
        ws.assign_slot_media(
            0,
            1,
            "tile.png".into(),
            "tile".into(),
            "PNG".into(),
            (400, 300),
        )
        .unwrap();
        assert_eq!(layer(&ws, Some((0, 1))).fit_mode, 1);
        ws.arena.clip_pos_x = 0.12;
        ws.arena.clip_pos_y = 0.15;
        ws.arena.clip_rot_deg = -60.;
        ws.arena.clip_scale = 0.5;
        ws.arena.clip_opacity = 0.7;
        ws.arena.clip_fit_mode = 0;
        let cue = layer(&ws, Some((0, 1)));
        assert!(cue.active);
        assert_eq!(cue.fit_mode, 0);
        assert!(cue.source_time_sec.is_none() && cue.source_signal.is_none());
        close(cue.scale, 0.75);
        close(cue.opacity, 0.56);
        close(cue.rotation_rad, 30_f32.to_radians());
        close(cue.offset_x, 0.12 - 0.15 * 1.5 * 9. / 16.);
        close(cue.offset_y, -0.01 + 0.12 * 1.5 * 16. / 9.);
        assert_eq!(layer(&ws, None), before);
        ws.trigger_clip_live(0, 1).unwrap();
        ws.select_clip_for_preview(0, 0).unwrap();
        assert_eq!(layer(&ws, None), cue);
        ws.trigger_clip_live(0, 1).unwrap();
        assert_eq!(layer(&ws, None), cue);
        let live = scene(&ws, 1., Some(0), None, None).layers[0];
        assert_eq!((live.opacity, live.scale, live.fit_mode), (0.8, 1.5, 1));
        ws.assign_slot_shader(0, 1, 2, "wave").unwrap();
        let replaced = layer(&ws, Some((0, 1)));
        assert_eq!(
            (replaced.opacity, replaced.scale, replaced.fit_mode),
            (0.8, 1.5, 2)
        );
        ws.clear_slot(0, 1).unwrap();
        assert!(!layer(&ws, None).active);
    }
    #[test]
    fn video_gain_follows_the_pad_through_preview_and_go_but_not_live_input_or_replacement() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.assign_slot_media(0, 1, "pad.mov".into(), "Pad".into(), "Video".into(), (4, 3))
            .unwrap();
        let t = &mut ws.clip_matrix.slot_mut(0, 1).unwrap().transport;
        t.video_gain_pct = Some(154);
        assert_eq!(layer(&ws, Some((0, 1))).media_gain_pct, 154);
        assert_eq!(layer(&ws, None).media_gain_pct, 100);
        ws.trigger_clip_live(0, 1).unwrap();
        ws.select_clip_for_preview(0, 0).unwrap();
        assert_eq!(layer(&ws, None).media_gain_pct, 154);
        assert_eq!(layer(&ws, Some((0, 0))).media_gain_pct, 100);
        assert_eq!(scene(&ws, 1., Some(0), None, None).layers[0].media_gain_pct, 100);
        ws.assign_slot_media(0, 1, "pad.mov".into(), "Pad".into(), "Video".into(), (4, 3))
            .unwrap();
        assert_eq!(ws.clip_transport((0, 1)).unwrap().video_gain_pct, None);
        assert_eq!(layer(&ws, Some((0, 1))).media_gain_pct, 100);
    }

    #[test]
    fn pause_holds_live_expression_per_pad_across_input_changes_and_resets_on_launch() {
        let mut ws = StudioWorkspace::new();
        for col in [10, 11] {
            ws.assign_slot_shader(0, col, crate::workspace::BEAT_DOT_SHADER, "Dot").unwrap();
        }
        ws.trigger_clip_live(0, 10).unwrap();
        let mut frames = SourceHistory::default();
        let mut render = |ws: &StudioWorkspace, cue, audio| {
            let mut scene = scene_with_audio(ws, 0., None, cue, None, audio, None);
            frames.apply(ws, cue, &mut scene);
            scene.layers[0].source_signal.unwrap()
        };
        let live = AudioSignal::Live(AudioFeatures {
            selected_level: 0.92,
            beat_pulse: 1.,
            ..Default::default()
        });
        let first = render(&ws, None, live);
        assert!(first[1] > 0.90);
        ws.play_selected(false);
        ws.advance_playback(0.11);
        assert_eq!(render(&ws, None, AudioSignal::Disconnected), first);
        assert_ne!(render(&ws, Some((0, 11)), AudioSignal::Disconnected), first);
        assert_eq!(render(&ws, Some((0, 10)), AudioSignal::Demo), first);
        ws.trigger_clip_live(0, 10).unwrap();
        ws.play_selected(false);
        assert_ne!(render(&ws, None, AudioSignal::Disconnected), first);
        ws.play_selected(true);
        ws.set_clip_play_mode(ClipPlayMode::OneShot);
        ws.seek_selected_clip(0.99);
        let last = render(&ws, None, live);
        ws.advance_playback(0.1);
        assert_eq!(render(&ws, None, AudioSignal::Disconnected), last);
        ws.assign_slot_shader(0, 10, crate::workspace::BEAT_DOT_SHADER, "New").unwrap();
        ws.play_selected(false);
        assert_ne!(render(&ws, Some((0, 10)), AudioSignal::Disconnected), last);
    }

    #[test]
    fn pause_and_end_hold_all_source_inputs_not_the_stage_or_another_pad() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(1, 1).unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.advance_playback(0.23);
        let first = layer(&ws, None);
        ws.play_selected(false);
        ws.advance_playback(0.17);
        let next = scene(&ws, 23., None, None, None);
        assert_eq!(next.layers[0].source_signal, first.source_signal);
        assert_eq!(next.layers[0].source_time_sec, first.source_time_sec);
        assert_ne!(next.layers[1].source_signal, first.source_signal);
        assert_ne!(next.beat_phase, first.source_signal.unwrap()[0]);
        ws.select_clip_for_preview(1, 1).unwrap();
        ws.advance_playback(0.13);
        assert_eq!(layer(&ws, None).source_signal, first.source_signal);
        ws.select_clip_for_preview(0, 0).unwrap();
        ws.play_selected(true);
        ws.advance_playback(0.13);
        assert_ne!(layer(&ws, None).source_signal, first.source_signal);
        ws.set_clip_play_mode(ClipPlayMode::OneShot);
        ws.seek_selected_clip(0.99);
        ws.advance_playback(0.1);
        let end = layer(&ws, None);
        assert_eq!(end.source_time_sec, Some(4.));
        ws.advance_playback(0.2);
        assert_eq!(layer(&ws, None).source_signal, end.source_signal);
        ws.trigger_clip_live(0, 0).unwrap();
        assert_eq!(layer(&ws, None).source_time_sec, Some(0.));
    }
}
