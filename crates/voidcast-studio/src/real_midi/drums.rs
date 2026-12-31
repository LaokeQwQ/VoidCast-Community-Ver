//! Master FX performance voices. Only pad settings persist; playing and
//! releasing an effect never changes the project's authored rack.
use super::{MidiBindMode, MidiBinding, MidiMsgKind, MidiTarget, UserMidiRouter};
use crate::fx::{ids, pads};

mod loop_break;
mod phrases;
mod recall;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) use phrases::DrumPhrase;
#[cfg(feature = "gpui-ui")]
pub(crate) use phrases::DrumVariation;

pub struct DrumPad {
    pub key: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
}

impl DrumPad {
    const fn from_catalog(index: usize) -> Self {
        let row = &pads::DEFAULTS[index];
        Self {
            key: row.letter,
            zh: row.zh,
            en: row.en,
        }
    }

    pub fn label(&self, english: bool) -> &'static str {
        if english {
            self.en
        } else {
            self.zh
        }
    }
}

const PAD_COUNT: usize = pads::COUNT;

// Keep the public key/label table. Populate it at compile time so pad hits,
// MIDI learn, FX menus and keyboard shortcuts all read the same bank.
pub const DRUM_PADS: [DrumPad; PAD_COUNT] = {
    let mut data = [const { DrumPad::from_catalog(0) }; PAD_COUNT];
    let mut i = 1;
    while i < PAD_COUNT {
        data[i] = DrumPad::from_catalog(i);
        i += 1;
    }
    data
};

impl UserMidiRouter {
    /// GM percussion channel. Never steal a user's note or overwrite a learned pad.
    pub fn bind_default_drums(&mut self) {
        for pad in 0..DRUM_PADS.len() {
            let target = MidiTarget::DrumPad(pad);
            let number = 36 + pad as u8;
            if self.bindings.iter().any(|b| {
                b.target == target
                    || (b.channel == 10 && b.kind == MidiMsgKind::NoteOn && b.number == number)
            }) {
                continue;
            }
            self.upsert_binding(MidiBinding {
                channel: 10,
                kind: MidiMsgKind::NoteOn,
                number,
                mode: MidiBindMode::Piano,
                pickup: false,
                invert: false,
                min: 0.,
                max: 1.,
                target,
                led_active_vel: 127,
                led_idle_vel: 0,
            });
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrumTail {
    Short,
    #[default]
    Medium,
    Long,
}

impl DrumTail {
    fn seconds(self) -> f32 {
        match self {
            Self::Short => pads::TAIL_SECONDS[0],
            Self::Medium => pads::TAIL_SECONDS[1],
            Self::Long => pads::TAIL_SECONDS[2],
        }
    }
}

/// Per-pad performance settings. The store uses whole percentages so the same
/// values round-trip exactly between live editing, preferences and MIDI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct DrumPadConfig {
    /// Velocity and selected global tail multipliers (100 = unchanged).
    pub strength: u16,
    pub tail: u16,
    /// 0–100% of 32px per-channel radial displacement and 1x extra zoom.
    pub rgb: u16,
    pub zoom: u16,
}

impl DrumPadConfig {
    const NEUTRAL: Self = Self {
        strength: 100,
        tail: 100,
        rgb: 0,
        zoom: 0,
    };

    pub const fn for_pad(pad: usize) -> Self {
        if pad >= PAD_COUNT {
            return Self::NEUTRAL;
        }
        let row = &pads::DEFAULTS[pad];
        Self {
            strength: row.strength,
            tail: row.tail,
            rgb: row.rgb,
            zoom: row.zoom,
        }
    }

    fn bounded(self) -> Self {
        Self {
            strength: self.strength.min(200),
            tail: self.tail.min(200),
            rgb: self.rgb.min(100),
            zoom: self.zoom.min(100),
        }
    }

    pub(crate) fn seconds(self, base: DrumTail) -> f32 {
        base.seconds() * (f32::from(self.tail) / 100.)
    }
}

impl Default for DrumPadConfig {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Pulse,
    Held,
    Release,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Strike {
    peak: f32,
    remaining: f32,
    decay_seconds: f32,
    phase: Phase,
}

impl Strike {
    fn press(&mut self, velocity: u8, seconds: f32, held: bool) {
        debug_assert!((1..=127).contains(&velocity));
        // Hardware and rhythm hits always decay on their own, even if a
        // controller never sends NoteOff. A zero-tail tap is still a pulse.
        self.peak = f32::from(velocity) / 127.;
        self.remaining = 1.;
        self.decay_seconds = if held { seconds } else { seconds.max(0.1) };
        self.phase = if held { Phase::Held } else { Phase::Pulse };
    }

    fn release(&mut self) {
        if self.phase != Phase::Release && self.remaining > 0. {
            // Keep the exact level at key-up. Repeated NoteOff packets must
            // neither reset the level nor keep shortening the release.
            if self.decay_seconds == 0. {
                *self = Self::default();
            } else {
                self.decay_seconds *= 0.5;
                self.phase = Phase::Release;
            }
        }
    }

    fn advance(&mut self, dt: f32) {
        if self.phase != Phase::Held && self.remaining > 0. {
            self.remaining -= dt / self.decay_seconds;
            if self.remaining <= 0. {
                *self = Self::default();
            }
        }
    }

    fn level(&self) -> f32 {
        self.peak * self.remaining * self.remaining
    }
}

// Sixteen cells in the transport, but retain the player's swing inside each
// cell. 384 ticks × 8 pads × 3 velocity bytes; no allocations per frame.
const LOOP_STEPS: usize = 16;
const TICKS_PER_BEAT: usize = 96;
const LOOP_TICKS: usize = 4 * TICKS_PER_BEAT;
const TICKS_PER_STEP: usize = LOOP_TICKS / LOOP_STEPS;
// Absorb a few f32 ulps at a beat boundary without rounding each frame's delta.
const START_TICK: f64 = 0.0001;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DrumLoopMode {
    #[default]
    Empty,
    Armed,
    Recording,
    Playing,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RecordedPad {
    tap: u8,
    // Keyboard and pointer holds are independent. Each tick carries the
    // gate's level, not a note-off event that could be skipped on a stall.
    held: [u8; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct OpenHold {
    tick: usize,
    velocity: u8,
    // Nonzero for a pressure segment continuing an already-open gate.
    previous: u8,
}

impl OpenHold {
    fn mark(self, peaks: &mut [u8; LOOP_STEPS]) {
        if self.velocity != self.previous {
            let peak = &mut peaks[self.tick / TICKS_PER_STEP];
            *peak = (*peak).max(self.velocity);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct DrumLoop {
    mode: DrumLoopMode,
    tick: f64,
    hits: Vec<[RecordedPad; PAD_COUNT]>,
    active: Option<u64>,
    pending: Option<phrases::Pending>,
    break_fx: loop_break::LoopBreak,
    open: [[Option<OpenHold>; 2]; PAD_COUNT],
    peaks: [u8; LOOP_STEPS],
    voices: [[Strike; 3]; PAD_COUNT],
}

impl DrumLoop {
    fn record(&mut self, pad: usize, velocity: u8, gate: Option<usize>) {
        debug_assert!((1..=127).contains(&velocity));
        if self.mode == DrumLoopMode::Armed {
            self.hits.clear();
            self.hits
                .resize(LOOP_TICKS, [RecordedPad::default(); PAD_COUNT]);
            self.peaks.fill(0);
            self.tick = START_TICK;
            self.mode = DrumLoopMode::Recording;
        }
        if self.mode == DrumLoopMode::Recording {
            let tick = self.tick as usize;
            if let Some(channel) = gate {
                let mut previous = 0;
                if let Some(open) = &mut self.open[pad][channel] {
                    if open.tick == tick {
                        // A pointer can cross several levels between two ticks.
                        open.velocity = velocity;
                        return;
                    }
                    previous = open.velocity;
                    self.close_hold(pad, channel, tick);
                }
                self.open[pad][channel] = Some(OpenHold {
                    tick,
                    velocity,
                    previous,
                });
                return;
            }
            let hit = &mut self.hits[tick][pad].tap;
            *hit = (*hit).max(velocity);
            let peak = &mut self.peaks[tick / TICKS_PER_STEP];
            *peak = (*peak).max(velocity);
        }
    }

    fn close_hold(&mut self, pad: usize, channel: usize, end: usize) {
        let Some(held) = self.open[pad][channel].take() else {
            return;
        };
        if held.tick == end && held.previous != 0 {
            // Pressure and release at the same instant: no extra attack.
            return;
        }
        held.mark(&mut self.peaks);
        if held.tick == end {
            // Both edges in one frame still count as a real hit.
            let tap = &mut self.hits[held.tick][pad].tap;
            *tap = (*tap).max(held.velocity);
        } else {
            for notes in &mut self.hits[held.tick..end] {
                notes[pad].held[channel] = held.velocity;
            }
        }
    }

    fn finish_holds(&mut self, end: usize) {
        if self.mode == DrumLoopMode::Recording {
            for pad in 0..PAD_COUNT {
                self.close_hold(pad, 0, end);
                self.close_hold(pad, 1, end);
            }
        }
    }

    fn strike(&mut self, tick: usize, tail: DrumTail, configs: &[DrumPadConfig; PAD_COUNT]) {
        for ((voices, hit), config) in self.voices.iter_mut().zip(self.hits[tick]).zip(configs) {
            let seconds = config.seconds(tail);
            if hit.tap != 0 {
                voices[0].press(hit.tap, seconds, false);
                voices[0].release();
            }
            for (voice, velocity) in voices[1..].iter_mut().zip(hit.held) {
                if velocity == 0 {
                    voice.release();
                } else if voice.phase != Phase::Held || voice.peak != f32::from(velocity) / 127. {
                    voice.press(velocity, seconds, true);
                }
            }
        }
    }

    // A skipped note-off must not start a brand-new tail on the first
    // healthy frame. Age only the gates already sounding before the stall;
    // never replay an attack that began and ended during the missing frames.
    fn age_skipped_gates(&mut self, first: usize, start: usize, end: f64, bpm: f32) {
        let tick_seconds = 60. / (f64::from(bpm) * TICKS_PER_BEAT as f64);
        for (pad, voices) in self.voices.iter_mut().enumerate() {
            for (channel, voice) in voices[1..].iter_mut().enumerate() {
                if voice.phase == Phase::Held {
                    let off =
                        (first..start).find(|&t| self.hits[t % LOOP_TICKS][pad].held[channel] == 0);
                    if let Some(tick) = off {
                        voice.release();
                        voice.advance(((end - tick as f64) * tick_seconds) as f32);
                    }
                }
            }
        }
    }

    fn advance(&mut self, dt: f32, bpm: f32, tail: DrumTail, configs: &[DrumPadConfig; PAD_COUNT]) {
        if !matches!(self.mode, DrumLoopMode::Recording | DrumLoopMode::Playing) {
            return;
        }
        // Integrate only the current frame at the new tempo. Both edges of
        // each gate stay on their recorded beats even when the DJ speeds up.
        let end = self.tick + f64::from(dt) * f64::from(bpm) * TICKS_PER_BEAT as f64 / 60.;
        let mut first = if self.mode == DrumLoopMode::Recording {
            LOOP_TICKS // Don't echo the notes just played during this take.
        } else {
            self.tick as usize + 1
        };
        self.tick = end % LOOP_TICKS as f64;
        if end < first as f64 {
            return;
        }
        self.finish_holds(LOOP_TICKS);
        self.mode = DrumLoopMode::Playing;

        // Quantize to the loop, including a tempo change inside the last
        // frame. Keep the fractional overshoot. A long stall can cross both
        // a one-bar fill and its return, but never queue further changes.
        if end >= LOOP_TICKS as f64 && self.pending.is_some() {
            // A hold belongs to the previous pattern, never to its replacement.
            self.break_fx = Default::default();
            self.switch_bar();
            first = LOOP_TICKS;
            if end >= (2 * LOOP_TICKS) as f64 {
                self.switch_bar();
            }
        }

        // Never replay a backlog after a stall. At normal frame rates cover
        // the ticks since the previous frame; after a gap only the current
        // tick is eligible. A multi-bar seek is silent.
        if end >= (2 * LOOP_TICKS) as f64 {
            self.voices = Default::default();
            return;
        }
        let last = end as usize;
        let start = if dt > 0.05 {
            last
        } else {
            first.max(last.saturating_sub(TICKS_PER_STEP - 1))
        };
        if start > first {
            self.age_skipped_gates(first, start, end, bpm);
        }
        for tick in start..=last {
            self.strike(tick % LOOP_TICKS, tail, configs);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrumState {
    // A mouse-up must not release a keyboard hit or a hardware pad, even
    // when the performer is retriggering the same effect with both hands.
    pads: [[Strike; 3]; PAD_COUNT],
    auto_voices: [Strike; PAD_COUNT],
    configs: [DrumPadConfig; PAD_COUNT],
    effects: [Option<u8>; PAD_COUNT],
    pub tail: DrumTail,
    looper: DrumLoop,
    recall: Option<recall::Recent>,
}

impl Default for DrumState {
    fn default() -> Self {
        Self {
            pads: Default::default(),
            auto_voices: Default::default(),
            configs: std::array::from_fn(DrumPadConfig::for_pad),
            effects: [None; PAD_COUNT],
            tail: DrumTail::default(),
            looper: DrumLoop::default(),
            recall: None,
        }
    }
}

impl DrumState {
    /// Copy the mapping only. No hit, recent gesture, recording, shelf
    /// position, queued change or automatic voice crosses this boundary.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn blank_patch(&self) -> Self {
        Self {
            configs: self.configs,
            effects: self.effects,
            tail: self.tail,
            ..Self::default()
        }
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn same_patch(&self, other: &Self) -> bool {
        self.configs == other.configs && self.effects == other.effects && self.tail == other.tail
    }

    #[cfg(feature = "gpui-ui")]
    fn hand_only(&self) -> bool {
        self.loop_mode() == DrumLoopMode::Empty
            && self.auto_voices.iter().all(|voice| voice.remaining == 0.)
    }

    /// End practice notes on the desk without losing the last four beats.
    /// Release both gate sources at this tick so later edits cannot lengthen them.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn silence_practice(&mut self) {
        if !self.hand_only() {
            return;
        }
        for pad in 0..PAD_COUNT {
            self.keyboard(pad, 0);
            self.mouse_hold(pad, 0);
        }
        self.pads = Default::default();
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn accepts_preview_hands(&self, hands: &Self) -> bool {
        !std::ptr::eq(self, hands)
            && self.same_patch(hands)
            && hands.hand_only()
            && (0..PAD_COUNT).all(|pad| hands.allows_automation(pad) || !hands.pad_busy(pad))
    }

    /// Copy envelopes directly, never replay note events. This preserves
    /// the private loop clock and cannot record the hand hits a second time.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn copy_preview_hands(&mut self, hands: &Self) -> bool {
        let private = self.loop_mode() == DrumLoopMode::Playing
            && self.looper.active == Some(phrases::REHEARSAL);
        if (!private && self.loop_mode() != DrumLoopMode::Empty)
            || self.looper.pending.is_some()
            || self.recall.is_some()
            || self.auto_voices.iter().any(|voice| voice.remaining > 0.)
            || !self.accepts_preview_hands(hands)
        {
            return false;
        }
        self.pads = hands.pads;
        true
    }

    pub fn loop_mode(&self) -> DrumLoopMode {
        self.looper.mode
    }

    /// Zero-based sixteenth-note playhead. No cursor while waiting for the first hit.
    pub fn loop_step(&self) -> Option<usize> {
        matches!(
            self.loop_mode(),
            DrumLoopMode::Recording | DrumLoopMode::Playing
        )
        .then_some(self.looper.tick as usize / TICKS_PER_STEP)
    }

    /// Strongest strike in each display cell (0 = empty, 127 = full strength).
    pub fn loop_pattern(&self) -> [u8; LOOP_STEPS] {
        let mut peaks = self.looper.peaks;
        if self.loop_mode() == DrumLoopMode::Recording {
            // Pending levels can still change within this tick. Publish
            // them provisionally without latching a discarded peak.
            for hold in self.looper.open.iter().flatten().flatten() {
                hold.mark(&mut peaks);
            }
        }
        peaks
    }

    /// Keep the previous take until a valid, non-release strike starts a new one.
    pub fn arm_loop(&mut self) {
        self.stop_loop();
        if self.looper.hits.is_empty() {
            self.looper.hits.reserve_exact(LOOP_TICKS);
        }
        self.looper.mode = DrumLoopMode::Armed;
    }

    /// Stop immediately, retaining a partial take with silence to the end of the bar.
    pub fn stop_loop(&mut self) {
        self.looper.finish_holds(self.looper.tick as usize);
        self.looper.detach_phrase();
        self.looper.break_fx = Default::default();
        self.looper.voices = Default::default();
        self.looper.tick = 0.;
        self.looper.mode = if self.looper.hits.is_empty() {
            DrumLoopMode::Empty
        } else {
            DrumLoopMode::Stopped
        };
    }

    /// Start a stopped take on its first stroke, without waiting for the next frame.
    pub fn play_loop(&mut self) -> bool {
        if self.loop_mode() != DrumLoopMode::Stopped {
            return false;
        }
        self.looper.break_fx = Default::default();
        self.looper.mode = DrumLoopMode::Playing;
        self.looper.tick = START_TICK;
        self.looper.strike(0, self.tail, &self.configs);
        true
    }

    pub fn clear_loop(&mut self) {
        self.looper = DrumLoop::default();
    }

    /// Workspace clock for both physical and looped FX; no wall-clock catch-up.
    pub fn advance_with_bpm(&mut self, dt: f32, bpm: f32) {
        if !dt.is_finite() || dt <= 0. {
            return;
        }
        self.advance(dt);
        if bpm.is_finite() && bpm > 0. {
            if self
                .recall
                .as_mut()
                .is_some_and(|memory| !memory.advance(dt, bpm))
            {
                self.recall = None;
            }
            self.looper.advance(dt, bpm, self.tail, &self.configs);
        } else {
            self.recall = None;
            self.stop_loop();
        }
    }

    fn gesture(&mut self, pad: usize, source: usize, velocity: u8, hold: bool) {
        if pad >= PAD_COUNT || velocity > 127 {
            return;
        }
        if velocity == 0 {
            if source != 0 {
                if self.pads[pad][source].phase == Phase::Held {
                    self.remember(pad, 0, Some(source - 1));
                }
                self.looper
                    .close_hold(pad, source - 1, self.looper.tick as usize);
            }
            self.pads[pad][source].release();
            return;
        }

        // Ignore keyboard repeat packets. The first key-down owns the
        // strength and start tick even if Shift changes before key-up.
        if self.pads[pad][source].phase == Phase::Held {
            return;
        }
        self.clear_automatic();
        let seconds = self.configs[pad].seconds(self.tail);
        self.pads[pad][source].press(velocity, seconds, hold);
        if self.allows_automation(pad) {
            let gate = if hold { Some(source - 1) } else { None };
            self.remember(pad, velocity, gate);
            self.looper.record(pad, velocity, gate);
        }
    }

    /// Hardware NoteOn always re-attacks. A missing NoteOff cannot latch FX.
    pub fn midi(&mut self, pad: usize, velocity: u8) {
        self.gesture(pad, 0, velocity, false);
    }

    /// Hold from key-down to key-up (velocity zero), then release smoothly.
    pub fn keyboard(&mut self, pad: usize, velocity: u8) {
        self.gesture(pad, 1, velocity, true);
    }

    /// One-shot for callers without a paired pointer-up event.
    pub fn mouse(&mut self, pad: usize, velocity: u8) {
        self.gesture(pad, 2, velocity, false);
    }

    pub fn mouse_hold(&mut self, pad: usize, velocity: u8) {
        self.gesture(pad, 2, velocity, true);
    }

    /// A glide changes only the pointer's held level. Do not re-attack
    /// its envelope, refresh its tail, or steal a manual key or MIDI note.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn glide_pressure(&mut self, pad: usize, velocity: u8) -> bool {
        if pad >= PAD_COUNT || velocity > 127 {
            return false;
        }
        if velocity == 0 {
            self.mouse_hold(pad, 0);
            return true;
        }
        if matches!(
            self.effects[pad],
            Some(ids::BEAT_STROBE | ids::INVERT | ids::BEAT_SHUTTER)
        ) {
            return false;
        }
        let pointer = &mut self.pads[pad][2];
        let peak = f32::from(velocity) / 127.;
        if pointer.phase != Phase::Held {
            self.mouse_hold(pad, velocity);
        } else if pointer.peak != peak {
            pointer.peak = peak;
            self.remember(pad, velocity, Some(1));
            self.looper.record(pad, velocity, Some(1));
        }
        true
    }

    /// Cancel captured input when changing focus. Never cut a hardware
    /// note or lose a recorded take because the user opened a text field.
    pub fn cancel_local(&mut self) {
        self.recall = None;
        self.set_loop_break(false);
        self.looper.break_fx = Default::default();
        self.looper.finish_holds(self.looper.tick as usize);
        for [_, keyboard, pointer] in &mut self.pads {
            *keyboard = Strike::default();
            *pointer = Strike::default();
        }
    }

    /// Only a local key or pointer that's still down can hold open a lesson.
    pub fn local_held(&self, pad: usize) -> bool {
        self.pads.get(pad).is_some_and(|[_, keyboard, pointer]| {
            keyboard.phase == Phase::Held || pointer.phase == Phase::Held
        })
    }

    pub fn manual_active(&self) -> bool {
        self.pads.iter().flatten().any(|voice| voice.remaining > 0.)
    }

    /// Automatic hits do not enter an armed loop or pollute its pattern.
    /// A manual player, including the release of the last note, has priority.
    pub fn automatic(&mut self, pad: usize, velocity: u8) {
        if pad >= PAD_COUNT || velocity > 127 {
            return;
        }
        if velocity == 0 || !self.allows_automation(pad) {
            self.auto_voices[pad] = Strike::default();
        } else if !self.manual_active() {
            self.auto_voices[pad].press(velocity, self.configs[pad].seconds(self.tail), false);
        }
    }

    pub fn clear_automatic(&mut self) {
        self.auto_voices = Default::default();
    }

    pub fn config(&self, pad: usize) -> DrumPadConfig {
        self.configs.get(pad).copied().unwrap_or_default()
    }

    pub fn set_config(&mut self, pad: usize, config: DrumPadConfig) {
        if let Some(slot) = self.configs.get_mut(pad) {
            *slot = config.bounded();
        }
    }

    pub fn effect(&self, pad: usize) -> Option<u8> {
        self.effects.get(pad).copied().flatten()
    }

    pub fn allows_automation(&self, pad: usize) -> bool {
        // A take can predate the binding. Never convert recorded strikes
        // or an automatic accompaniment into a strobe.
        pad < PAD_COUNT && self.effects[pad] != Some(ids::BEAT_STROBE)
    }

    pub fn pad_busy(&self, pad: usize) -> bool {
        pad < PAD_COUNT
            && self.pads[pad]
                .iter()
                .chain(&self.looper.voices[pad])
                .chain(std::iter::once(&self.auto_voices[pad]))
                .any(|voice| voice.remaining > 0.)
    }

    /// Change the patch, never a strike already sounding (including its tail).
    pub fn set_effect(&mut self, pad: usize, effect: Option<u8>) -> bool {
        if pad >= PAD_COUNT || effect.is_some_and(|id| usize::from(id) >= crate::fx::COUNT) {
            return false;
        }
        if self.effects[pad] != effect
            && (self.pad_busy(pad) || self.looper.active.is_some() || self.looper.pending.is_some())
        {
            return false;
        }
        if self.effects[pad] != effect {
            self.recall = None;
            self.effects[pad] = effect;
        }
        true
    }

    fn amount(&self, pad: usize) -> f32 {
        let manual = self.pads[pad].iter().map(Strike::level).fold(0., f32::max);
        let raw = if self.allows_automation(pad) {
            let recorded = self.looper.voices[pad]
                .iter()
                .map(Strike::level)
                .fold(0., f32::max);
            manual
                .max(self.auto_voices[pad].level())
                .max(recorded * self.loop_gain())
        } else {
            manual
        };
        raw * (f32::from(self.configs[pad].strength) / 100.)
    }

    pub fn level(&self, pad: usize) -> f32 {
        if pad < PAD_COUNT {
            self.amount(pad).min(1.)
        } else {
            0.
        }
    }

    /// Advance tails without a beat clock. Studio uses advance_with_bpm.
    pub fn advance(&mut self, dt: f32) {
        if dt.is_finite() && dt > 0. {
            self.looper.break_fx.advance(dt);
            if self.recall.as_mut().is_some_and(|memory| !memory.age(dt)) {
                self.recall = None;
            }
            for voice in self
                .pads
                .iter_mut()
                .chain(&mut self.looper.voices)
                .flatten()
                .chain(&mut self.auto_voices)
            {
                voice.advance(dt);
            }
        }
    }

    /// Silence all sources immediately without erasing the take or user settings.
    pub fn end_rehearsal(&mut self) {
        self.recall = None;
        self.stop_loop();
        self.pads = Default::default();
        self.clear_automatic();
    }

    pub fn clear(&mut self) {
        self.recall = None;
        self.pads = Default::default();
        self.clear_automatic();
        self.clear_loop();
    }

    /// Pads, effect-layer clips and their thumbnails share a single preset.
    /// Fade spatial distortion by varying its depth, not by crossfading
    /// differently sized versions of the picture.
    #[cfg(feature = "gpui-ui")]
    pub(crate) fn performance_slot(
        kind: u8,
        wet: f32,
    ) -> Option<crate::workspace::ArenaEffectSlot> {
        if !wet.is_finite() || wet <= 0. {
            return None;
        }
        let mut slot = crate::fx::new_slot(kind)?;
        // A remapped Twist should feel like U. Drive the rotation itself,
        // not a crossfade between two copies of the picture. The rack knob
        // uses 0..4, while the direct strip below uses normalized depth.
        if kind == ids::ORBIT_TWIST {
            slot.param_value = 4. * (0.9 * wet).min(1.);
            slot.opacity = 1.;
            return Some(slot);
        }
        let wet = wet.min(1.);
        slot.param_value = match kind {
            ids::CHROMA_GRADE => 2.2,
            ids::RGB_SHIFT | ids::RADIAL_SPLIT => 3.75,
            ids::STAGE_BLOOM => 1.4,
            ids::PIXELATE => 2.,
            crate::fx::FRAME_ZOOM | crate::fx::LENS => {
                slot.param_value *= wet;
                return Some(slot);
            }
            _ => slot.param_value,
        };
        // new_slot caps the strobe at 20% even for a 200% strength pad.
        slot.opacity *= wet;
        Some(slot)
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn push_performance(
        fx: &mut voidcast_native::renderer::FxChainInput,
        kind: u8,
        wet: f32,
    ) -> bool {
        let Some(slot) = Self::performance_slot(kind, wet) else {
            return false;
        };
        fx.performance.push(
            kind,
            slot.param_value,
            slot.opacity,
            0.,
            voidcast_native::renderer::BlendModeGpu::Alpha,
        )
    }

    /// Overlay the hit on this frame's composite only. Leave authored FX,
    /// exposure, timing, blackout and strobe controls alone.
    #[cfg(feature = "gpui-ui")]
    pub fn apply_fx(&self, fx: &mut voidcast_native::renderer::FxChainInput) {
        // All eight pads share one dispersion and one zoom pass. Stack by
        // strongest contribution, not by summing an unpredictable chord.
        let mut peaks = [0_f32; crate::fx::COUNT];
        for (pad, settings) in self.configs.iter().enumerate() {
            let amount = self.amount(pad);
            if amount <= 0. {
                continue;
            }
            if let Some(kind) = self.effects[pad] {
                let peak = &mut peaks[usize::from(kind)];
                *peak = peak.max(amount);
                continue;
            }
            let rgb = (f32::from(settings.rgb) / 100. * amount).min(1.);
            if rgb > 0. {
                fx.radial_shift_px = fx.radial_shift_px.max(32. * rgb);
            }
            let zoom = (f32::from(settings.zoom) / 100. * amount).min(1.);
            if zoom > 0. {
                fx.punch_zoom = fx.punch_zoom.max(zoom);
            }
            // Impact is defined entirely by its editable zoom + RGB pair.
            let field = match pads::NATIVE[pad] {
                ids::GLITCH_TEAR => &mut fx.glitch_tear,
                ids::PIXELATE => &mut fx.pixelate_px,
                ids::COLOR_EDGES => &mut fx.edge_glow,
                ids::ORBIT_TWIST => &mut fx.orbit_twist,
                ids::PRISM_TILES => &mut fx.prism_tile,
                ids::LUMA_FLOW => &mut fx.color_flow,
                ids::INK_TIDE => &mut fx.ink_tide,
                _ => continue,
            };
            let voice = &pads::DEFAULTS[pad];
            *field = field.max((voice.full * amount).min(voice.ceiling));
        }
        // Keep patch order stable across chords. A duplicate mapping is a
        // second trigger for the same voice, not an extra shader pass.
        for kind in self.effects.iter().flatten().copied() {
            let peak = std::mem::take(&mut peaks[usize::from(kind)]);
            if peak > 0. {
                Self::push_performance(fx, kind, peak);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_midi::MidiAction;

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn hand_monitor_copies_only_envelopes_into_an_empty_or_private_transport() {
        let mut live = DrumState {
            tail: DrumTail::Short,
            ..DrumState::default()
        };
        let mut config = live.config(2);
        config.strength = 130;
        live.set_config(2, config);
        assert!(live.set_effect(6, Some(3)));
        let phrase = DrumPhrase::single(2, 0, 75).unwrap();
        assert!(live.launch_phrase(&phrase, 1, false));
        live.keyboard(4, 88);
        let mut hands = live.blank_patch();
        assert!(hands.same_patch(&live));
        assert_eq!(hands.loop_mode(), DrumLoopMode::Empty);
        assert!(!hands.recall_ready() && !hands.manual_active());
        assert_eq!(hands.level(2), 0.);
        hands.midi(2, 51);
        hands.keyboard(3, 77);
        hands.mouse_hold(4, 119);
        assert!(!hands.accepts_preview_hands(&hands));
        let untouched = live.clone();
        assert!(!live.copy_preview_hands(&hands));
        live.silence_practice();
        assert_eq!(live, untouched);

        let mut player = live.blank_patch();
        assert!(player.start_rehearsal(&phrase));
        player.advance_with_bpm(0.16, 120.);
        let before = player.looper.clone();
        assert!(player.copy_preview_hands(&hands));
        assert_eq!(player.pads, hands.pads);
        assert_eq!(player.looper, before);
        assert!(hands.recall_ready() && !player.recall_ready());

        let previous = player.clone();
        hands.keyboard(6, 90);
        hands.keyboard(6, 0); // A forbidden tail is still a live voice.
        assert!(!player.copy_preview_hands(&hands));
        assert_eq!(player, previous);
        let mut automated = live.blank_patch();
        automated.automatic(0, 82);
        assert!(!automated.copy_preview_hands(&live.blank_patch()));
        assert!(!player.copy_preview_hands(&automated));
        assert_eq!(player, previous);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn silence_practice_closes_both_gates_and_keeps_the_recall_not_the_tails() {
        let mut hands = DrumState::default();
        hands.keyboard(0, 82);
        hands.mouse_hold(1, 104);
        hands.midi(2, 116);
        hands.advance_with_bpm(0.125, 120.);
        let expected = hands.recall_phrase().unwrap();
        hands.silence_practice();
        assert!(!hands.manual_active());
        assert_eq!(hands.recall_phrase().as_ref(), Some(&expected));
        hands.advance_with_bpm(3., 120.);
        hands.silence_practice();
        assert_eq!(hands.recall_phrase().as_ref(), Some(&expected));
        hands.advance_with_bpm(60., 120.);
        assert!(!hands.recall_ready());
    }

    #[test]
    fn published_bank_keeps_keys_note_order_and_playing_defaults() {
        let expected = ["Q", "W", "E", "R", "U", "I", "O", "P"];
        assert_eq!(DRUM_PADS.each_ref().map(|pad| pad.key), expected);
        assert_eq!(pads::NATIVE, [u8::MAX, 7, 12, 10, 19, 18, 9, 17]);
        assert_eq!(pads::LEGEND, "Q W E R / U I O P");
        assert_eq!(pads::GROUPS, ["QWER", "UIOP"]);
        assert_eq!(pads::VELOCITY, [112, 46]);
        assert_eq!(pads::TAIL_SECONDS, [0.20, 0.48, 0.96]);
        let config = DrumState::default();
        for (index, key) in expected.into_iter().enumerate() {
            let pad = &DRUM_PADS[index];
            assert_eq!(pad.key, key);
            assert!(!pad.label(false).is_empty() && !pad.label(true).is_empty());
            let retained = match index {
                0 => DrumPadConfig { strength: 100, tail: 100, rgb: 88, zoom: 16 },
                _ => DrumPadConfig::default(),
            };
            assert_eq!(config.config(index), retained);
        }
        assert_eq!(DrumPadConfig::for_pad(usize::MAX), DrumPadConfig::default());
    }

    #[test]
    fn all_default_pads_retrigger_with_full_velocity_and_release_either_way() {
        let mut router = UserMidiRouter::new();
        router.bind_default_drums();
        router.bind_default_drums();
        assert_eq!(router.bindings().len(), DRUM_PADS.len());
        for pad in 0..DRUM_PADS.len() {
            let note = 36 + pad as u8;
            assert!(router.ingest_bytes([0x90, note, 120]).is_empty());
            for (status, raw, velocity) in [
                (0x99, 1, 1),
                (0x99, 119, 119),
                (0x89, 71, 0),
                (0x99, 127, 127),
                (0x99, 0, 0),
            ] {
                assert_eq!(
                    router.ingest_bytes([status, note, raw]),
                    vec![
                        MidiAction::Drum { pad, velocity },
                        MidiAction::LedFeedback {
                            status: 0x99,
                            data1: note,
                            velocity: if velocity == 0 { 0 } else { 127 }
                        },
                    ]
                );
            }
        }
    }

    #[test]
    fn learn_requires_a_free_note_and_never_shares_blackout_or_freeze() {
        let mut router = UserMidiRouter::new();
        router.bind_default_drums();
        for (target, note) in [(MidiTarget::Blackout, 82), (MidiTarget::Freeze, 83)] {
            router.arm_learn(target);
            router.ingest_bytes([0x90, note, 127]);
        }
        let pad = MidiTarget::DrumPad(0);
        router.arm_learn(pad);
        for bytes in [
            [0xB0, 48, 127],
            [0xE0, 0, 64],
            [0x90, 24, 0],
            [0x90, 82, 127],
            [0x90, 83, 127],
            [0x99, 37, 127],
        ] {
            assert!(router.ingest_bytes(bytes).is_empty());
            assert_eq!(router.armed_target(), Some(pad));
        }
        assert!(router.drum_conflict());
        assert!(router.ingest_bytes([0x91, 48, 94]).is_empty());
        assert_eq!(router.armed_target(), None);
        assert!(!router.drum_conflict());
        router.bind_default_drums();
        assert_eq!(router.describe_binding(&pad).as_deref(), Some("CH2 N48"));
        assert!(router.ingest_bytes([0x99, 36, 127]).is_empty());
        router.arm_learn(MidiTarget::Blackout);
        assert!(router.ingest_bytes([0x91, 48, 88]).is_empty());
        assert!(router.drum_conflict());
        router.reset_input_state();
        assert!(!router.drum_conflict());
        for (target, note) in [(MidiTarget::Blackout, 82), (MidiTarget::Freeze, 83)] {
            assert_eq!(
                router.ingest_bytes([0x90, note, 127])[0],
                MidiAction::Toggle { target }
            );
        }
        assert_eq!(
            router.ingest_bytes([0x91, 48, 42])[0],
            MidiAction::Drum {
                pad: 0,
                velocity: 42
            }
        );
    }

    #[test]
    fn drum_preset_roundtrips_and_rejects_conflicting_or_invalid_bindings_atomically() {
        let mut router = UserMidiRouter::new();
        router.bind_default_drums();
        let preset = router.export_json();
        let mut restored = UserMidiRouter::new();
        restored.import_json(&preset).unwrap();
        assert_eq!(restored.bindings(), router.bindings());
        for invalid in [
            preset.replace("DrumPad:0", "DrumPad:8"),
            preset.replace("NoteOn", "PitchBend"),
            preset.replace("Piano", "Toggle"),
            preset.replace("\"number\":36", "\"number\":37"),
            preset
                .replace("\"number\":36", "\"number\":37")
                .replace("DrumPad:0", "Blackout"),
            preset
                .replace("\"number\":36", "\"number\":37")
                .replace("DrumPad:1", "Freeze"),
        ] {
            assert!(restored.import_json(&invalid).is_err(), "{invalid}");
            assert_eq!(restored.bindings(), router.bindings());
        }
        assert_eq!(MidiTarget::DrumPad(0).label_ui(true), "FX · Impact");
        assert_eq!(MidiTarget::DrumPad(1).label_ui(false), "FX · 撕裂");
    }

    #[test]
    fn velocity_is_continuous_and_missing_note_off_cannot_latch() {
        let mut drum = DrumState::default();
        for velocity in 1..=127 {
            drum.midi(0, velocity);
            assert_eq!(drum.level(0), f32::from(velocity) / 127.);
        }
        drum.midi(usize::MAX, 127);
        drum.midi(0, 128);
        drum.advance(f32::NAN);
        drum.advance(-1.);
        assert_eq!(drum.level(usize::MAX), 0.);
        assert_eq!(drum.level(0), 1.);
        drum.advance(0.1);
        assert!((0.0..1.0).contains(&drum.level(0)));
        drum.midi(0, 32);
        assert_eq!(drum.level(0), 32. / 127.);
        drum.advance(1.);
        assert!(!drum.manual_active());
        assert_eq!(drum.level(0), 0.);
        assert!(drum.recall_ready());
        drum.advance(59.);
        assert_eq!(drum, DrumState::default());
    }

    #[test]
    fn release_does_not_cancel_overlapping_inputs_or_a_same_tick_strike() {
        let mut drum = DrumState {
            tail: DrumTail::Long,
            ..Default::default()
        };
        drum.midi(1, 120);
        drum.keyboard(1, 64);
        drum.mouse(2, 100);
        drum.midi(1, 0);
        assert_eq!(drum.level(1), 120. / 127.);
        drum.advance(0.18);
        assert!(drum.level(1) > 0.);
        assert!(drum.level(2) > drum.level(1));
        drum.mouse(2, 0);
        drum.advance(0.40);
        assert!(drum.level(1) > 0.);
        assert_eq!(drum.level(2), 0.);
        drum.clear();
        assert_eq!(drum.level(1), 0.);
        assert_eq!(drum.tail, DrumTail::Long);
        drum.tail = DrumTail::Short;
        drum.mouse(0, 127);
        drum.advance(0.21);
        assert_eq!(drum.level(0), 0.);
    }

    #[test]
    fn short_taps_respect_tail_choice_and_duplicate_off_does_not_accelerate_release() {
        let mut drum = DrumState::default();
        for (pad, tail) in [DrumTail::Short, DrumTail::Medium, DrumTail::Long]
            .into_iter()
            .enumerate()
        {
            drum.tail = tail;
            drum.midi(pad, 127);
            drum.midi(pad, 0);
            drum.midi(pad, 0);
        }
        drum.advance(0.13);
        assert_eq!(drum.level(0), 0.);
        assert!(drum.level(1) > 0.);
        assert!(drum.level(2) > drum.level(1));
        drum.advance(0.12);
        assert_eq!(drum.level(1), 0.);
        assert!(drum.level(2) > 0.);
    }

    #[test]
    fn a_take_waits_for_real_hits_and_records_only_pad_velocity() {
        use DrumLoopMode::*;
        let mut drum = DrumState::default();
        assert_eq!(drum.loop_mode(), Empty);
        assert!(!drum.play_loop());
        drum.arm_loop();
        drum.midi(0, 0);
        drum.keyboard(0, 128);
        drum.mouse(PAD_COUNT, 127);
        drum.advance_with_bpm(8., 120.);
        assert_eq!(drum.loop_mode(), Armed);
        assert_eq!(drum.loop_step(), None);
        assert_eq!(drum.loop_pattern(), [0; 16]);

        drum.mouse(0, 64);
        drum.mouse(0, 0);
        drum.midi(1, 120);
        drum.midi(1, 0);
        assert_eq!(drum.loop_mode(), Recording);
        assert_eq!(drum.loop_step(), Some(0));
        drum.advance_with_bpm(0.5, 120.);
        drum.keyboard(2, 46);
        drum.keyboard(2, 0);
        assert_eq!(drum.loop_step(), Some(4));
        let mut expected = [0; 16];
        expected[0] = 120;
        expected[4] = 46;
        assert_eq!(drum.loop_pattern(), expected);
        drum.advance_with_bpm(1.5, 120.);
        assert_eq!(drum.loop_mode(), Playing);
        assert_eq!(drum.loop_step(), Some(0));
        assert_eq!(drum.level(0), 64. / 127.);
        assert_eq!(drum.level(1), 120. / 127.);
        drum.advance_with_bpm(0.5, 120.);
        assert_eq!(drum.level(2), 46. / 127.);
        assert_eq!(drum.level(1), 0.);
        drum.mouse(7, 127);
        assert_eq!(drum.level(7), 1.);
        assert_eq!(drum.loop_pattern(), expected);
        drum.advance_with_bpm(1.5, 120.);
        drum.advance_with_bpm(0.5, 120.);
        assert_eq!(drum.level(7), 0.);
    }

    #[test]
    fn tempo_changes_keep_phase_and_two_hits_within_one_display_cell() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.keyboard(0, 80);
        drum.advance_with_bpm(0.0625, 120.); // Half of step 0, tick 12.
        drum.midi(1, 127);
        assert_eq!(drum.loop_step(), Some(0));
        assert_eq!(drum.loop_pattern()[0], 127);
        drum.advance_with_bpm(0.875, 60.);
        assert_eq!(drum.loop_step(), Some(4));
        drum.advance_with_bpm(0.75, 240.);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Playing);
        assert_eq!(drum.level(0), 80. / 127.);
        assert_eq!(drum.level(1), 0.);
        drum.advance_with_bpm(0.0625, 60.);
        assert_eq!(drum.level(1), 0.);
        drum.advance_with_bpm(0.03125, 120.);
        assert_eq!(drum.level(1), 1.);
        drum.advance_with_bpm(0.01, 120.);
        assert!(drum.level(1) < 1.);
        drum.advance_with_bpm(0.25, 120.);
        assert_eq!(drum.level(1), 0.);
    }

    #[test]
    fn stop_and_clear_only_cut_the_loop_and_rearming_is_not_destructive_until_first_hit() {
        use DrumLoopMode::*;
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.mouse(3, 127);
        drum.stop_loop();
        assert_eq!(drum.loop_mode(), Stopped);
        assert_eq!(drum.loop_step(), None);
        drum.arm_loop();
        drum.stop_loop();
        drum.advance_with_bpm(1., 120.);
        assert!(drum.play_loop());
        assert_eq!(drum.level(3), 1.);
        assert!(!drum.play_loop());
        drum.midi(3, 45);
        drum.keyboard(7, 77);
        drum.stop_loop();
        assert_eq!(drum.level(3), 45. / 127.);
        assert_eq!(drum.level(7), 77. / 127.);
        assert!(drum.play_loop());
        drum.clear_loop();
        assert_eq!(drum.level(3), 45. / 127.);
        assert_eq!(drum.level(7), 77. / 127.);
        assert_eq!(drum.loop_pattern(), [0; 16]);
        assert!(!drum.play_loop());

        drum.arm_loop();
        drum.mouse(2, 127);
        drum.advance_with_bpm(0.25, 120.);
        drum.mouse(3, 125);
        drum.arm_loop();
        drum.midi(4, 20);
        assert_eq!(drum.loop_pattern()[0], 20);
        assert_eq!(drum.loop_pattern()[2], 0);
        drum.stop_loop();
        drum.advance_with_bpm(1., 120.);
        assert!(drum.play_loop());
        assert_eq!(drum.level(4), 20. / 127.);
        assert_eq!(drum.level(2), 0.);
    }

    #[test]
    fn safety_clear_forgets_every_take_and_preserves_tail_preference() {
        for mode in [
            DrumLoopMode::Armed,
            DrumLoopMode::Recording,
            DrumLoopMode::Playing,
        ] {
            let mut drum = DrumState {
                tail: DrumTail::Long,
                ..Default::default()
            };
            drum.arm_loop();
            if mode != DrumLoopMode::Armed {
                drum.mouse(5, 127);
            }
            if mode == DrumLoopMode::Playing {
                drum.advance_with_bpm(2., 120.);
            }
            assert_eq!(drum.loop_mode(), mode);
            drum.clear();
            assert_eq!(drum.level(5), 0.);
            assert!(!drum.play_loop());
            drum.advance_with_bpm(2., 120.);
            assert_eq!(
                drum,
                DrumState {
                    tail: DrumTail::Long,
                    ..Default::default()
                }
            );
        }
    }

    #[test]
    fn frame_rates_preserve_the_downbeat_and_never_double_trigger_it() {
        for fps in [24, 30, 60, 144] {
            let mut drum = DrumState::default();
            drum.arm_loop();
            drum.midi(0, 127);
            for _ in 0..8 {
                for _ in 0..fps * 2 {
                    drum.advance_with_bpm(1. / fps as f32, 120.);
                }
                assert_eq!(drum.loop_step(), Some(0));
                assert_eq!(drum.level(0), 1.);
            }
            drum.advance_with_bpm(1. / fps as f32, 120.);
            assert!(drum.level(0) < 1.);
        }
    }

    #[test]
    fn dense_input_stalls_and_bad_clocks_cannot_create_a_backlog() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        let capacity = drum.looper.hits.capacity();
        for velocity in (1..=127).rev() {
            for pad in 0..PAD_COUNT {
                drum.midi(pad, velocity);
            }
        }
        assert_eq!(drum.looper.hits.len(), LOOP_TICKS);
        assert_eq!(drum.looper.hits.capacity(), capacity);
        assert_eq!(drum.loop_pattern()[0], 127);
        drum.advance_with_bpm(0.5, 120.);
        drum.mouse(5, 127);
        drum.advance_with_bpm(1.6, 120.); // Stalled across the first downbeat.
        assert_eq!(drum.loop_mode(), DrumLoopMode::Playing);
        assert_eq!(drum.level(0), 0.);
        drum.advance_with_bpm(0.5, 120.); // Missed beat two too.
        assert_eq!(drum.level(5), 0.);
        drum.advance_with_bpm(0.01, 120.);
        assert_eq!(drum.level(5), 0.);
        let snapshot = drum.clone();
        for dt in [0., -1., f32::NAN, f32::INFINITY] {
            drum.advance_with_bpm(dt, 120.);
            assert_eq!(drum, snapshot);
        }
        drum.advance_with_bpm(f32::MAX, 240.);
        assert!(drum.loop_step().unwrap() < LOOP_STEPS);
        assert_eq!(drum.level(0), 0.);
        drum.advance_with_bpm(0.01, f32::NAN);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Stopped);
        drum.advance_with_bpm(2., 120.);
        assert_eq!(drum.level(0), 0.);
    }

    #[test]
    fn patch_changes_never_retarget_a_held_voice_or_its_release() {
        let mut drum = DrumState::default();
        assert!(!drum.set_effect(PAD_COUNT, Some(1)));
        assert!(!drum.set_effect(0, Some(crate::fx::COUNT as u8)));
        assert_eq!(drum, DrumState::default());
        assert!(drum.set_effect(0, Some(8)));
        assert_eq!(drum.level(0), 0.);
        drum.keyboard(0, 90);
        assert!(!drum.set_effect(0, Some(3)));
        drum.keyboard(0, 0);
        assert!(!drum.set_effect(0, None));
        drum.advance(4.);
        assert_eq!(drum.effect(0), Some(8));
        drum.automatic(0, 95);
        assert!(!drum.set_effect(0, Some(3)));
        drum.clear();
        assert_eq!(drum.effect(0), Some(8));
        assert!(drum.set_effect(0, None));
        assert_eq!(drum, DrumState::default());
    }

    #[test]
    fn strobe_can_only_be_played_manually_even_after_remapping_a_recorded_take() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.midi(0, 96);
        drum.advance_with_bpm(2.1, 120.);
        drum.end_rehearsal();
        assert!(drum.set_effect(0, Some(3)));
        assert!(drum.play_loop());
        assert_eq!(drum.level(0), 0.);
        drum.stop_loop();
        drum.automatic(0, 127);
        assert_eq!(drum.level(0), 0.);
        drum.arm_loop();
        drum.mouse_hold(0, 120);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Armed);
        assert!(drum.level(0) > 0.);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn mapped_pad_replaces_q_without_consuming_an_authored_slot() {
        use voidcast_native::renderer::{BlendModeGpu, FxChainInput};
        let mut base = FxChainInput::default();
        for _ in 0..crate::fx::COUNT {
            assert!(base.rack.push(1, 2., 0.6, 0., BlendModeGpu::Alpha));
        }
        for id in 0..crate::fx::COUNT as u8 {
            let mut drum = DrumState::default();
            assert!(drum.set_effect(0, Some(id)));
            let mut fx = base.clone();
            drum.apply_fx(&mut fx);
            assert_eq!(fx, base);
            drum.midi(0, 127);
            drum.apply_fx(&mut fx);
            assert_eq!(fx.performance.as_slice().len(), 1, "effect {id}");
            if id == 3 {
                assert!(fx.performance.as_slice()[0].mix <= 0.20);
            }
            fx.performance = Default::default();
            assert_eq!(fx, base);
            drum.advance(4.);
            assert!(drum.set_effect(0, None));
            drum.keyboard(0, 127);
            drum.apply_fx(&mut fx);
            assert!(fx.punch_zoom > 0. && fx.radial_shift_px > 0.);
            assert!(fx.performance.is_empty());
        }
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn twist_pad_matches_u_through_pressure_hold_and_release_without_ghosts() {
        use voidcast_native::renderer::FxChainInput;
        for velocity in [1, 44, 80, 127] {
            let mut d = DrumState::default();
            assert!(d.set_effect(1, Some(19)));
            let compare = |d: &DrumState| {
                let mut fx = FxChainInput::default();
                d.apply_fx(&mut fx);
                if fx.orbit_twist == 0. {
                    assert!(fx.performance.is_empty());
                } else {
                    let op = fx.performance.as_slice()[0];
                    assert_eq!((op.value, op.mix), (fx.orbit_twist, 1.));
                }
                fx.orbit_twist
            };
            d.keyboard(4, velocity);
            d.keyboard(1, velocity);
            let peak = compare(&d);
            assert!(peak > 0.);
            d.advance(1.);
            assert_eq!(compare(&d), peak);
            d.keyboard(4, 0);
            d.keyboard(1, 0);
            assert_eq!(compare(&d), peak);
            let mut previous = peak;
            for _ in 0..16 {
                d.advance(1. / 60.);
                let next = compare(&d);
                assert!(next <= previous);
                previous = next;
            }
            assert_eq!(previous, 0.);
            d.midi(4, velocity);
            d.midi(1, velocity);
            assert_eq!(compare(&d), peak);
        }
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn mapped_chord_keeps_velocity_release_and_peak_per_effect() {
        use voidcast_native::renderer::FxChainInput;
        let mut drum = DrumState::default();
        for (i, effect) in [crate::fx::FRAME_ZOOM, 7, crate::fx::FRAME_ZOOM]
            .into_iter()
            .enumerate()
        {
            assert!(drum.set_effect(i, Some(effect)));
        }
        drum.keyboard(0, 50);
        drum.keyboard(1, 80);
        drum.mouse_hold(2, 127);
        let render = |drum: &DrumState| {
            let mut fx = FxChainInput::default();
            drum.apply_fx(&mut fx);
            fx.performance
        };
        let strong = render(&drum);
        assert_eq!(strong.as_slice().len(), 2);
        assert_eq!(strong.as_slice()[0].mix, 1.);
        assert!((strong.as_slice()[1].mix - 0.85 * 80. / 127.).abs() < 0.001);
        drum.mouse_hold(2, 0);
        drum.advance(4.);
        assert!(render(&drum).as_slice()[0].value < strong.as_slice()[0].value);
        drum.clear();
        drum.automatic(1, 80);
        assert_eq!(render(&drum).as_slice(), &strong.as_slice()[1..]);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn looped_fx_mix_with_live_pads_without_touching_the_authored_chain() {
        use voidcast_native::renderer::FxChainInput;
        let original = FxChainInput {
            glitch_tear: 0.95,
            strobe_enabled: true,
            ..Default::default()
        };
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.midi(0, 80);
        drum.keyboard(1, 127);
        drum.advance_with_bpm(2., 120.);
        drum.mouse(2, 127);
        let mut fx = original;
        drum.apply_fx(&mut fx);
        assert_eq!(
            fx,
            FxChainInput {
                radial_shift_px: 32. * (0.88 * (80. / 127.)),
                punch_zoom: 0.16 * (80. / 127.),
                pixelate_px: 32.,
                ..original
            }
        );
        drum.stop_loop();
        let mut fx = original;
        drum.apply_fx(&mut fx);
        assert_eq!(
            fx,
            FxChainInput {
                pixelate_px: 32.,
                ..original
            }
        );
        drum.clear();
        let mut fx = original;
        drum.apply_fx(&mut fx);
        assert_eq!(fx, original);
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn live_punches_only_raise_their_own_parameters() {
        use voidcast_native::renderer::FxChainInput;
        let original = FxChainInput {
            glitch_tear: 0.98,
            ..Default::default()
        };
        let mut fx = original;
        let mut drum = DrumState::default();
        drum.apply_fx(&mut fx);
        assert_eq!(fx, original);
        drum.midi(0, 64);
        drum.midi(1, 127);
        drum.midi(2, 127);
        drum.apply_fx(&mut fx);
        assert_eq!(
            fx,
            FxChainInput {
                radial_shift_px: 32. * (0.88 * (64. / 127.)),
                punch_zoom: 0.16 * (64. / 127.),
                pixelate_px: 32.,
                ..original
            }
        );
    }

    #[test]
    fn a_key_owns_its_velocity_until_lift_then_fades_without_a_second_attack() {
        let mut drum = DrumState::default();
        let pressed = 46. / 127.;
        drum.keyboard(0, 46);
        for tempo in [80., 128., 220.] {
            drum.advance_with_bpm(10., tempo);
            drum.keyboard(0, 112); // Key repeat with Shift released.
            assert_eq!(drum.level(0), pressed);
        }
        drum.keyboard(0, 0);
        assert_eq!(drum.level(0), pressed);
        drum.advance(0.12);
        let half = drum.level(0);
        assert!((half - pressed * 0.25).abs() < 1e-5);
        drum.keyboard(0, 0);
        drum.advance(0.06);
        assert!(drum.level(0) > 0. && drum.level(0) < half);
        drum.advance(0.07);
        assert_eq!(drum.level(0), 0.);
        assert!(!drum.manual_active());
    }

    #[test]
    fn local_hold_excludes_other_pads_midi_and_release_tails() {
        let mut drum = DrumState::default();
        drum.keyboard(1, 127);
        drum.midi(0, 127);
        drum.mouse(0, 72);
        assert!(drum.manual_active());
        assert!(!drum.local_held(0));
        assert!(!drum.local_held(usize::MAX));
        drum.keyboard(0, 64);
        assert!(drum.local_held(0));
        drum.mouse_hold(0, 96);
        drum.keyboard(0, 0);
        assert!(drum.local_held(0));
        drum.mouse_hold(0, 0);
        assert!(!drum.local_held(0));
        assert!(drum.local_held(1));
        drum.cancel_local();
        assert!(!drum.local_held(1));
    }

    #[test]
    fn pointer_and_keyboard_holds_release_independently_even_on_one_pad() {
        let mut drum = DrumState::default();
        drum.keyboard(2, 127);
        drum.mouse_hold(2, 66);
        drum.midi(2, 122);
        drum.advance(5.);
        assert_eq!(drum.level(2), 1.);
        drum.keyboard(2, 0);
        drum.advance(0.3);
        assert_eq!(drum.level(2), 66. / 127.);
        drum.midi(2, 0);
        drum.advance(5.);
        assert_eq!(drum.level(2), 66. / 127.);
        drum.mouse_hold(2, 0);
        drum.advance(0.3);
        assert_eq!(drum.level(2), 0.);
    }

    #[test]
    fn auto_does_not_arm_record_or_steal_the_players_gesture() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.automatic(0, 127);
        assert!(!drum.manual_active());
        assert_eq!(drum.loop_mode(), DrumLoopMode::Armed);
        assert_eq!(drum.level(0), 1.);
        drum.keyboard(4, 46);
        assert_eq!(drum.level(0), 0.);
        assert_eq!(drum.loop_pattern()[0], 46);
        drum.automatic(4, 127);
        drum.advance(2.);
        assert_eq!(drum.level(4), 46. / 127.);
        drum.keyboard(4, 0);
        drum.automatic(5, 127);
        assert_eq!(drum.level(5), 0.);
        drum.advance(0.25);
        drum.automatic(3, 127);
        assert_eq!(drum.level(3), 1.);
        assert_eq!(drum.loop_pattern()[0], 46);
        drum.advance(1.);
        assert_eq!(drum.level(3), 0.);
        drum.automatic(2, 127);
        drum.clear_automatic();
        assert_eq!(drum.level(2), 0.);
        drum.automatic(usize::MAX, 127);
        drum.automatic(0, 255);
        assert_eq!(drum.level(0), 0.);
    }

    #[test]
    fn recorded_gates_follow_the_tempo_and_keep_independent_release_edges() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.keyboard(0, 95);
        drum.advance_with_bpm(0.5, 120.);
        drum.mouse_hold(0, 120); // beat 2
        drum.advance_with_bpm(0.25, 120.);
        drum.keyboard(0, 0);
        drum.advance_with_bpm(0.25, 120.);
        drum.mouse_hold(0, 0); // beat 3
        drum.advance_with_bpm(1., 120.);
        assert_eq!(drum.loop_mode(), DrumLoopMode::Playing);
        assert!(!drum.manual_active());
        assert_eq!(drum.loop_pattern()[0], 95);
        assert_eq!(drum.loop_pattern()[4], 120);
        drum.advance_with_bpm(0.95, 60.);
        assert_eq!(drum.level(0), 95. / 127.);
        drum.advance_with_bpm(0.05, 60.);
        assert_eq!(drum.level(0), 120. / 127.);
        drum.advance_with_bpm(0.75, 60.);
        assert_eq!(drum.level(0), 120. / 127.);
        drum.advance_with_bpm(0.25, 60.);
        drum.advance_with_bpm(0.09, 60.);
        assert!(drum.level(0) > 0. && drum.level(0) < 120. / 127.);
        drum.advance_with_bpm(0.16, 60.);
        assert_eq!(drum.level(0), 0.);
    }

    #[test]
    fn losing_focus_closes_the_capture_without_dropping_an_existing_take() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.keyboard(0, 100);
        drum.mouse_hold(2, 80);
        drum.advance_with_bpm(0.25, 120.);
        drum.midi(3, 126);
        drum.cancel_local();
        assert_eq!(drum.level(0), 0.);
        assert_eq!(drum.level(2), 0.);
        assert_eq!(drum.level(3), 126. / 127.);
        drum.end_rehearsal();
        assert!(!drum.manual_active());
        assert_eq!(drum.loop_mode(), DrumLoopMode::Stopped);
        assert!(drum.play_loop());
        drum.advance_with_bpm(0.22, 120.);
        assert_eq!(drum.level(0), 100. / 127.);
        assert_eq!(drum.level(2), 80. / 127.);
        drum.advance_with_bpm(0.03, 120.);
        drum.advance_with_bpm(0.3, 120.);
        assert_eq!(drum.level(0), 0.);
        assert_eq!(drum.level(2), 0.);
        drum.automatic(6, 126);
        drum.end_rehearsal();
        assert_eq!(drum.level(6), 0.);
    }

    #[test]
    fn an_unreleased_hold_is_capped_at_the_bar_and_a_multi_bar_stall_is_silent() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.midi(1, 127);
        drum.advance_with_bpm(1.5, 120.);
        drum.keyboard(2, 110);
        drum.advance_with_bpm(0.5, 120.);
        drum.keyboard(2, 0);
        drum.advance_with_bpm(0.5, 120.);
        assert_eq!(drum.level(2), 0.);
        drum.advance_with_bpm(1., 120.);
        drum.advance_with_bpm(0.45, 120.);
        assert_eq!(drum.level(2), 110. / 127.);
        drum.advance_with_bpm(4., 120.);
        assert_eq!(drum.level(2), 0.);
    }

    #[test]
    fn local_settings_are_bounded_independent_and_survive_a_panic_clear() {
        let mut drum = DrumState::default();
        let hard = DrumPadConfig {
            strength: 233,
            tail: 0,
            rgb: u16::MAX,
            zoom: 133,
        };
        let restored: DrumPadConfig =
            serde_json::from_str(&serde_json::to_string(&hard).unwrap()).unwrap();
        drum.set_config(2, restored);
        drum.set_config(usize::MAX, hard);
        assert_eq!(
            drum.config(2),
            DrumPadConfig {
                strength: 200,
                tail: 0,
                rgb: 100,
                zoom: 100
            }
        );
        assert_eq!(drum.config(0), DrumPadConfig::for_pad(0));
        assert_eq!(drum.config(3), DrumPadConfig::default());
        drum.keyboard(2, 70);
        drum.advance(1.);
        assert_eq!(drum.level(2), 1.);
        drum.keyboard(2, 0);
        assert_eq!(drum.level(2), 0.);
        drum.keyboard(3, 70);
        drum.keyboard(3, 0);
        drum.advance(0.12);
        assert!(drum.level(3) > 0.);
        let edited = drum.config(2);
        drum.clear();
        assert_eq!(drum.config(2), edited);
        assert!(!drum.manual_active());
    }

    #[cfg(feature = "gpui-ui")]
    #[test]
    fn custom_color_and_zoom_obey_the_hardest_voice_not_the_number_of_pads() {
        use voidcast_native::renderer::FxChainInput;
        let mut drum = DrumState::default();
        drum.set_config(
            2,
            DrumPadConfig {
                strength: 125,
                tail: 120,
                rgb: 60,
                zoom: 40,
            },
        );
        drum.keyboard(2, 127);
        drum.keyboard(0, 127);
        let mut fx = FxChainInput::default();
        drum.apply_fx(&mut fx);
        assert_eq!(fx.pixelate_px, 40.);
        assert_eq!(fx.punch_zoom, 0.5);
        assert_eq!(fx.radial_shift_px, 32. * 0.88);
        assert!(fx.rack.is_empty());

        drum.set_config(
            2,
            DrumPadConfig {
                strength: 0,
                ..drum.config(2)
            },
        );
        drum.set_config(
            0,
            DrumPadConfig {
                zoom: 0,
                rgb: 0,
                ..drum.config(0)
            },
        );
        let original = FxChainInput {
            radial_shift_px: 9.,
            punch_zoom: 0.75,
            ..Default::default()
        };
        let mut fx = original;
        drum.apply_fx(&mut fx);
        assert_eq!(fx, original);
    }

    #[test]
    fn a_stall_cannot_relaunch_a_release_that_already_finished() {
        let mut drum = DrumState::default();
        drum.arm_loop();
        drum.keyboard(0, 127);
        drum.advance_with_bpm(0.25, 120.);
        drum.keyboard(0, 0);
        drum.advance_with_bpm(0.5, 120.);
        drum.keyboard(0, 46);
        drum.advance_with_bpm(0.25, 120.);
        drum.keyboard(0, 0);
        drum.advance_with_bpm(1., 120.);
        assert_eq!(drum.level(0), 1.);
        drum.advance_with_bpm(1.05, 120.); // first gate finished and second missed
        assert_eq!(drum.level(0), 0.);
    }

    #[test]
    fn replay_at_a_different_frame_rate_follows_both_edges_of_a_short_hold() {
        for fps in [24, 30, 60, 120, 144] {
            let mut drum = DrumState::default();
            drum.arm_loop();
            drum.keyboard(3, 112);
            drum.advance_with_bpm(0.5, 120.);
            drum.keyboard(3, 0);
            drum.advance_with_bpm(1.5, 120.);
            for _ in 0..fps {
                assert_eq!(drum.level(3), 112. / 127.);
                drum.advance_with_bpm(1. / fps as f32, 60.);
            }
            for _ in 0..fps / 3 {
                drum.advance_with_bpm(1. / fps as f32, 60.);
            }
            assert_eq!(drum.level(3), 0.);
        }
    }

    #[test]
    fn glide_changes_pointer_pressure_without_retriggering_or_stealing_other_voices() {
        let mut d = DrumState::default();
        d.keyboard(1, 89);
        d.midi(1, 74);
        d.mouse_hold(4, 61);
        let (key, midi, unrelated) = (d.pads[1][1], d.pads[1][0], d.pads[4]);
        assert!(d.glide_pressure(1, 123));
        let down = d.pads[1][2];
        d.tail = DrumTail::Long;
        assert!(d.glide_pressure(1, 31));
        assert_eq!(
            d.pads[1][2],
            Strike {
                peak: 31. / 127.,
                ..down
            }
        );
        assert_eq!(d.level(1), 89. / 127.);
        let stable = d.clone();
        d.mouse_hold(1, 47); // the ordinary pointer still ignores repeats
        d.keyboard(1, 127);
        assert!(d.glide_pressure(1, 31));
        assert_eq!(d, stable);
        assert!(d.glide_pressure(1, 0));
        assert_eq!(d.pads[1][2].phase, Phase::Release);
        assert_eq!(d.pads[1][2].decay_seconds, down.decay_seconds * 0.5);
        assert_eq!(d.pads[1][2].level(), 31. / 127.);
        assert_eq!(
            (d.pads[1][1], d.pads[1][0], d.pads[4]),
            (key, midi, unrelated)
        );
        assert!(d.glide_pressure(1, 0));
        d.advance(0.5);
        assert_eq!(d.pads[1][2], Strike::default());
        assert!(d.local_held(1));
    }

    #[test]
    fn glide_rejects_dangerous_overrides_and_invalid_values_but_always_releases() {
        for effect in [3, 15, 16] {
            let mut d = DrumState::default();
            assert!(d.set_effect(2, Some(effect)));
            d.arm_loop();
            let before = d.clone();
            for (pad, v) in [
                (2, 1),
                (2, 127),
                (0, 128),
                (7, 255),
                (8, 0),
                (usize::MAX, 55),
            ] {
                assert!(!d.glide_pressure(pad, v));
            }
            assert_eq!(d, before);
            d.mouse_hold(2, 67);
            assert!(d.local_held(2));
            assert!(!d.glide_pressure(2, 57));
            assert_eq!(d.level(2), 67. / 127.);
            assert!(d.glide_pressure(2, 0));
            assert!(!d.local_held(2));
        }
    }

    #[test]
    fn glide_take_and_recall_keep_substep_levels_and_independent_key_gate_at_variable_tempo() {
        let mut d = DrumState::default();
        d.arm_loop();
        assert!(d.glide_pressure(4, 124));
        assert!(d.glide_pressure(4, 32));
        assert_eq!(d.loop_pattern()[0], 32);
        d.advance_with_bpm(0.0625, 120.); // 12 ticks
        d.keyboard(4, 74);
        assert!(d.glide_pressure(4, 116));
        assert!(d.glide_pressure(4, 61));
        assert_eq!(d.loop_pattern()[0], 74);
        d.advance_with_bpm(0.125, 60.); // 24
        d.midi(4, 41);
        assert!(d.glide_pressure(4, 97));
        assert_eq!(d.recall_phrase().unwrap().lanes()[4][1], 97);
        d.advance_with_bpm(0.03125, 240.); // 36
        d.keyboard(4, 0);
        assert!(d.glide_pressure(4, 25));
        d.advance_with_bpm(0.125, 60.); // 48
        assert!(d.glide_pressure(4, 115));
        assert!(d.glide_pressure(4, 0)); // no extra tap at the pressure-change edge
        d.stop_loop();
        for (t, tick) in d.looper.hits.iter().enumerate() {
            let pad = tick[4];
            assert_eq!(pad.tap, if t == 24 { 41 } else { 0 });
            assert_eq!(pad.held[0], if (12..36).contains(&t) { 74 } else { 0 });
            assert_eq!(
                pad.held[1],
                [32, 61, 97, 25].get(t / 12).copied().unwrap_or_default()
            );
        }
        let take = d.capture_phrase().unwrap();
        assert_eq!(take, d.recall_phrase().unwrap());
        assert_eq!(take.pattern(), d.loop_pattern());
        assert_eq!(take.pattern()[0..3], [74, 97, 0]);
        assert_eq!(take.timing(4)[0], (1 | (1 << 12), (1 << 24) - 1));
        assert_eq!(take.timing(4)[1], (1 | (1 << 12), (1 << 24) - 1));
        assert_eq!(take.timing(4)[2], (0, 0));
    }

    #[test]
    fn same_tick_glide_keeps_one_short_attack_and_never_duplicates_a_continuation() {
        let mut d = DrumState::default();
        d.arm_loop();
        for v in [105, 27, 53, 0] {
            assert!(d.glide_pressure(0, v));
        }
        d.advance_with_bpm(0.125, 120.);
        assert!(d.glide_pressure(0, 71));
        d.advance_with_bpm(0.125, 120.);
        for v in [114, 63, 71] {
            assert!(d.glide_pressure(0, v));
        }
        assert_eq!(d.loop_pattern()[2], 0);
        d.advance_with_bpm(0.125, 120.);
        assert!(d.glide_pressure(0, 0));
        d.stop_loop();
        let expected = DrumPhrase::single_hold(0, 1, 2, 71).unwrap();
        let take = d.capture_phrase().unwrap();
        assert_eq!(d.looper.hits[0][0].tap, 53);
        assert_eq!(take.timing(0)[0], (1, 0));
        assert_eq!(take.timing(0)[1..3], expected.timing(0)[1..3]);
        assert_eq!(take.pattern(), d.loop_pattern());
        assert_eq!(d.recall_phrase(), Some(take));
    }

    #[test]
    fn live_glide_across_the_downbeat_never_overwrites_the_completed_first_bar() {
        let mut d = DrumState::default();
        d.arm_loop();
        assert!(d.glide_pressure(1, 45));
        d.advance_with_bpm(1., 120.);
        assert!(d.glide_pressure(1, 99));
        d.advance_with_bpm(1., 120.);
        assert_eq!(d.loop_mode(), DrumLoopMode::Playing);
        let bar = d.capture_phrase().unwrap();
        assert_eq!(bar.lanes()[1][..8], [45; 8]);
        assert_eq!(bar.lanes()[1][8..], [99; 8]);
        assert_eq!(d.recall_phrase().as_ref(), Some(&bar));
        let before = d.looper.clone();
        assert!(d.glide_pressure(1, 71));
        assert_eq!(d.looper, before);
        d.advance_with_bpm(0.125, 120.);
        assert!(d.glide_pressure(1, 0));
        assert_eq!(d.capture_phrase(), Some(bar));
        let recalled = d.recall_phrase().unwrap();
        assert_eq!(recalled.lanes()[1][..7], [45; 7]);
        assert_eq!(recalled.lanes()[1][7..15], [99; 8]);
        assert_eq!(recalled.lanes()[1][15], 71);
        d.cancel_local();
        assert!(!d.local_held(1) && !d.recall_ready());
    }

    #[test]
    fn glide_at_bar_end_preserves_the_first_tick_and_never_writes_private_playback() {
        let mut d = DrumState::default();
        d.arm_loop();
        assert!(d.glide_pressure(3, 107));
        d.advance_with_bpm(1.0, 120.);
        assert!(d.glide_pressure(3, 48));
        d.advance_with_bpm(1.0, 120.);
        assert!(d.glide_pressure(3, 31));
        assert!(d.glide_pressure(3, 0));
        let expected = d.capture_phrase().unwrap();
        assert_eq!(d.recall_phrase().as_ref(), Some(&expected));
        let mut preview = DrumState::default();
        assert!(preview.start_rehearsal(&expected));
        let playback = preview.looper.clone();
        for value in [92, 79, 115, 0] {
            assert!(preview.glide_pressure(0, value));
            assert_eq!(preview.looper, playback);
            assert!(!preview.recall_ready());
        }
    }
}
