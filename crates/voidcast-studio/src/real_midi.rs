//! Real OS Hardware MIDI (`midir`) + Controller-Agnostic User MIDI Learn & LED Feedback.
//!
//! - Default features: pure-Rust `UserMidiRouter` (MIDI Learn, Pickup SoftTakeover, Relative/Piano/
//!   Toggle/Absolute/Value modes, LED feedback emission, JSON preset export/import) compiles and
//!   passes tests everywhere with zero OS audio/MIDI headers required.
//! - `gpui-ui` feature: adds live `midir` (`MidiInput` + `MidiOutput`) hardware port enumeration,
//!   non-blocking `mpsc::Receiver<LiveMidiPacket>` streaming, and real outbound LED feedback.

mod drums;
mod phrase_bindings;
pub use drums::{DrumLoopMode, DrumPadConfig, DrumState, DrumTail, DRUM_PADS};
pub(crate) use drums::DrumPhrase;
#[cfg(feature = "gpui-ui")]
pub(crate) use drums::DrumVariation;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, SyncSender};

#[cfg(feature = "gpui-ui")]
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

const RECENT_LOG_CAP: usize = 24;
const MAX_PENDING_MIDI: usize = 1024;
const PICKUP_TOLERANCE: f32 = 0.04;

/// Raw 3-byte MIDI message timestamped by the OS MIDI callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveMidiPacket {
    /// Monotonic receipt, not driver time (which resets on hot-plug).
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) received_at: std::time::Instant,
    pub timestamp_us: u64,
    pub raw: [u8; 3],
}

/// Supported MIDI channel message types for mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiMsgKind {
    NoteOn,
    ControlChange,
    PitchBend,
}

impl MidiMsgKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::NoteOn => "NoteOn",
            Self::ControlChange => "ControlChange",
            Self::PitchBend => "PitchBend",
        }
    }

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "NoteOn" => Ok(Self::NoteOn),
            "ControlChange" => Ok(Self::ControlChange),
            "PitchBend" => Ok(Self::PitchBend),
            _ => Err(format!("unknown MidiMsgKind: {s}")),
        }
    }
}

/// Mapping response curve / behavior mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiBindMode {
    Absolute,
    Relative,
    Piano,
    Toggle,
    Value,
}

impl MidiBindMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Absolute => "Absolute",
            Self::Relative => "Relative",
            Self::Piano => "Piano",
            Self::Toggle => "Toggle",
            Self::Value => "Value",
        }
    }

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "Absolute" => Ok(Self::Absolute),
            "Relative" => Ok(Self::Relative),
            "Piano" => Ok(Self::Piano),
            "Toggle" => Ok(Self::Toggle),
            "Value" => Ok(Self::Value),
            _ => Err(format!("unknown MidiBindMode: {s}")),
        }
    }
}

/// VoidCast Studio control target bindable via MIDI Learn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MidiTarget {
    MasterOpacity,
    Crossfader,
    BpmTap,
    Blackout,
    Freeze,
    LayerOpacity(usize),
    LayerBypass(usize),
    ClipTrigger(usize, usize),
    DashboardKnob(usize),
    ColumnTrigger(usize),
    DrumPad(usize),
    /// Optional, zero-based visual phrase shelf controls (0..4 = A..D).
    PhrasePlay(usize),
    PhraseFill(usize),
    PhraseStop,
}

impl MidiTarget {
    /// A saved mapping can target a page that the current show doesn't have.
    /// Ignore that note before converting to u16 or touching a queued launch.
    pub(crate) fn available_in(self, columns: u16) -> bool {
        match self {
            Self::ClipTrigger(layer, col) => {
                col < usize::from(columns) && crate::workspace::track_index_for_layer(layer).is_some()
            }
            Self::ColumnTrigger(col) => col < usize::from(columns),
            _ => true,
        }
    }

    /// Operator-facing name only. Presets retain their zero-based model indices;
    /// the legacy scratch layer must never be presented as a live track.
    pub fn label_ui(self, english: bool) -> String {
        use crate::workspace::{track_index_for_layer, MAX_STAGE_COLUMNS};

        let s = if english { &crate::i18n::EN_US } else { &crate::i18n::ZH_CN };
        let invalid = crate::msg::get(english, crate::msg::midi::INVALID_TARGET);
        let track = |layer: usize, label: &str| {
            track_index_for_layer(layer).map_or_else(
                || invalid.to_owned(),
                |index| format!("L{} · {label}", index + 1),
            )
        };
        let column = |index: usize| {
            crate::msg::midi::COLUMN!(english, index + 1)
        };
        match self {
            Self::MasterOpacity => s.comp_master_opacity.into(),
            Self::Crossfader => s.crossfader_label.into(),
            Self::BpmTap => s.bpm_tap.into(),
            Self::Blackout => crate::msg::get(english, crate::msg::shared::BLACKOUT).into(),
            Self::Freeze => crate::msg::get(english, crate::msg::shared::FREEZE).into(),
            Self::DashboardKnob(k) => s.knob_names.get(k).copied().unwrap_or(invalid).into(),
            Self::LayerOpacity(l) => track(l, s.opacity_label),
            Self::LayerBypass(l) => track(l, crate::msg::get(english, crate::msg::shared::BYPASS)),
            Self::ClipTrigger(l, c) if self.available_in(MAX_STAGE_COLUMNS) => track(l, &column(c)),
            Self::ColumnTrigger(c) if self.available_in(MAX_STAGE_COLUMNS) => column(c),
            Self::DrumPad(pad) => DRUM_PADS.get(pad).map_or_else(
                || invalid.to_owned(),
                |pad| format!("FX · {}", pad.label(english)),
            ),
            Self::PhrasePlay(i) | Self::PhraseFill(i) => self.phrase_label(i, english, invalid),
            Self::PhraseStop => crate::msg::get(english, crate::msg::midi::STOP_PHRASE).into(),
            Self::ColumnTrigger(_) | Self::ClipTrigger(_, _) => invalid.into(),
        }
    }

    fn serialize_tag(self) -> String {
        match self {
            Self::MasterOpacity => "MasterOpacity".to_string(),
            Self::Crossfader => "Crossfader".to_string(),
            Self::BpmTap => "BpmTap".to_string(),
            Self::Blackout => "Blackout".to_string(),
            Self::Freeze => "Freeze".to_string(),
            Self::LayerOpacity(l) => format!("LayerOpacity:{l}"),
            Self::LayerBypass(l) => format!("LayerBypass:{l}"),
            Self::ClipTrigger(l, c) => format!("ClipTrigger:{l}:{c}"),
            Self::DashboardKnob(k) => format!("DashboardKnob:{k}"),
            Self::ColumnTrigger(c) => format!("ColumnTrigger:{c}"),
            Self::DrumPad(pad) => format!("DrumPad:{pad}"),
            Self::PhrasePlay(i) => format!("PhrasePlay:{i}"),
            Self::PhraseFill(i) => format!("PhraseFill:{i}"),
            Self::PhraseStop => "PhraseStop".into(),
        }
    }

    fn parse_tag(s: &str) -> Result<Self, String> {
        match s {
            "MasterOpacity" => return Ok(Self::MasterOpacity),
            "Crossfader" => return Ok(Self::Crossfader),
            "BpmTap" => return Ok(Self::BpmTap),
            "Blackout" => return Ok(Self::Blackout),
            "Freeze" => return Ok(Self::Freeze),
            "PhraseStop" => return Ok(Self::PhraseStop),
            _ => {}
        }
        let parts: Vec<&str> = s.split(':').collect();
        match parts.as_slice() {
            ["LayerOpacity", l] => Ok(Self::LayerOpacity(
                l.parse().map_err(|_| format!("invalid layer index: {l}"))?,
            )),
            ["LayerBypass", l] => Ok(Self::LayerBypass(
                l.parse().map_err(|_| format!("invalid layer index: {l}"))?,
            )),
            ["ClipTrigger", l, c] => Ok(Self::ClipTrigger(
                l.parse().map_err(|_| format!("invalid layer index: {l}"))?,
                c.parse().map_err(|_| format!("invalid col index: {c}"))?,
            )),
            ["DashboardKnob", k] => Ok(Self::DashboardKnob(
                k.parse().map_err(|_| format!("invalid knob index: {k}"))?,
            )),
            ["ColumnTrigger", c] => Ok(Self::ColumnTrigger(
                c.parse().map_err(|_| format!("invalid col index: {c}"))?,
            )),
            ["DrumPad", pad] => Ok(Self::DrumPad(
                pad.parse().map_err(|_| format!("invalid drum pad: {pad}"))?,
            )),
            ["PhrasePlay", i] => Ok(Self::PhrasePlay(phrase_bindings::slot_index(i)?)),
            ["PhraseFill", i] => Ok(Self::PhraseFill(phrase_bindings::slot_index(i)?)),
            _ => Err(format!("unknown MidiTarget: {s}")),
        }
    }
}

/// Complete MIDI binding specification for a Studio parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiBinding {
    pub channel: u8,
    pub kind: MidiMsgKind,
    pub number: u8,
    pub mode: MidiBindMode,
    pub pickup: bool,
    pub invert: bool,
    pub min: f32,
    pub max: f32,
    pub target: MidiTarget,
    pub led_active_vel: u8,
    pub led_idle_vel: u8,
}

/// Keep an entire input batch in the same mode, even after a successful Learn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiRouting {
    Perform,
    LearnOnly,
    Suspended,
}

/// A Learn attempt can be retried without changing either mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiLearnIssue {
    InUse(MidiTarget),
    NeedContinuous,
    NeedButton,
    NeedNote,
}

/// Action emitted by [`UserMidiRouter::ingest_bytes`].
#[derive(Debug, Clone, PartialEq)]
pub enum MidiAction {
    SetFloat { target: MidiTarget, value: f32 },
    Trigger { target: MidiTarget, pressed: bool },
    /// Preserve all 127 attack strengths. Zero denotes release.
    Drum { pad: usize, velocity: u8 },
    Toggle { target: MidiTarget },
    StepRelative { target: MidiTarget, delta: f32 },
    LedFeedback { status: u8, data1: u8, velocity: u8 },
}

#[derive(Debug, Clone, Copy)]
struct PickupTracker {
    caught_up: bool,
    last_hw_norm: Option<f32>,
}

/// Controller-agnostic MIDI Learn, SoftTakeover Pickup, LED Feedback, and JSON preset router.
#[derive(Debug, Clone)]
pub struct UserMidiRouter {
    bindings: Vec<MidiBinding>,
    armed: Option<MidiTarget>,
    learn_issue: Option<MidiLearnIssue>,
    recent_log: VecDeque<String>,
    target_values: HashMap<MidiTarget, f32>,
    toggle_states: HashMap<MidiTarget, bool>,
    pressed_controls: HashSet<(u8, MidiMsgKind, u8)>,
    phrase_buttons: phrase_bindings::PhraseButtons,
    pickup_state: HashMap<(u8, MidiMsgKind, u8, MidiTarget), PickupTracker>,
}

impl Default for UserMidiRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl UserMidiRouter {
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
            armed: None,
            learn_issue: None,
            recent_log: VecDeque::with_capacity(RECENT_LOG_CAP),
            target_values: HashMap::new(),
            toggle_states: HashMap::new(),
            pressed_controls: HashSet::new(),
            phrase_buttons: Default::default(),
            pickup_state: HashMap::new(),
        }
    }

    /// Returns all active MIDI bindings.
    pub fn bindings(&self) -> &[MidiBinding] {
        &self.bindings
    }

    /// Adds or replaces a binding for `binding.target`.
    pub fn upsert_binding(&mut self, binding: MidiBinding) {
        if (binding.target.is_phrase() && !binding.valid_phrase_button())
            || self.bindings.iter().any(|b| binding.phrase_conflict(b))
        {
            return;
        }
        self.remove_binding(&binding.target);
        self.phrase_buttons.bind(&binding, true);
        self.bindings.push(binding);
    }

    /// Removes any binding mapped to `target`.
    pub fn remove_binding(&mut self, target: &MidiTarget) {
        self.bindings.retain(|b| {
            if &b.target == target {
                self.phrase_buttons.bind(b, false);
                return false;
            }
            true
        });
        self.pickup_state.retain(|(_, _, _, t), _| t != target);
        self.toggle_states.remove(target);
    }

    /// A disconnected controller must not carry its pickup latch or pending
    /// Learn target over to the next port. Keep the current software values.
    pub fn reset_input_state(&mut self) {
        self.reset_mapping_state();
        self.pressed_controls.clear();
        self.phrase_buttons.reset_input();
    }

    fn reset_mapping_state(&mut self) {
        self.cancel_learn();
        self.pickup_state.clear();
        self.toggle_states.clear();
    }

    /// Wait for a free, compatible physical control. Incompatible gestures
    /// leave the requested target armed and the original mapping intact.
    pub fn arm_learn(&mut self, target: MidiTarget) {
        self.armed = target.valid_phrase_index().then_some(target);
        self.learn_issue = None;
    }

    /// Cancels active MIDI Learn mode.
    pub fn cancel_learn(&mut self) {
        self.armed = None;
        self.learn_issue = None;
    }

    pub fn learn_issue(&self) -> Option<MidiLearnIssue> {
        self.learn_issue
    }

    pub fn learn_issue_hint(&self, english: bool) -> Option<String> {
        use MidiLearnIssue::*;
        let hint = match (self.learn_issue?, english) {
            (InUse(_), _) => return self.learn_conflict_hint(english),
            (NeedContinuous, true) => "Move a fader, knob or pitch wheel, not a key",
            (NeedContinuous, false) => "请移动推子、旋钮或弯音轮，不要按音符键",
            (NeedButton, true) => "Use a note or a CC button that sends 64–127 when pressed",
            (NeedButton, false) => "请用音符键，或按下时发送 64–127 的 CC 按钮",
            (NeedNote, true) if self.armed.is_some_and(MidiTarget::is_phrase) =>
                "Press a key or button that sends a MIDI note, not CC",
            (NeedNote, false) if self.armed.is_some_and(MidiTarget::is_phrase) =>
                "请按发送 MIDI 音符的按键，不要使用 CC",
            (NeedNote, true) => "Strike a pad that sends MIDI notes, not CC",
            (NeedNote, false) => "请敲发送音符的鼓垫，不要使用 CC",
        };
        Some(hint.to_owned())
    }

    /// The owner of a control rejected by interactive Learn. Explicitly shared
    /// preset bindings are still supported; Learn never creates one by accident.
    pub fn learn_conflict(&self) -> Option<MidiTarget> {
        match self.learn_issue {
            Some(MidiLearnIssue::InUse(owner)) => Some(owner),
            _ => None,
        }
    }

    pub fn learn_conflict_hint(&self, english: bool) -> Option<String> {
        let owner = self.learn_conflict()?.label_ui(english);
        Some(crate::msg::midi::ALREADY_MAPPED_TRY_ANOTHER_CONTROL!(english, owner = owner))
    }

    /// The last note would make a performance pad double as another control.
    pub fn drum_conflict(&self) -> bool {
        self.learn_conflict().is_some_and(|owner| {
            matches!(owner, MidiTarget::DrumPad(_))
                || matches!(self.armed, Some(MidiTarget::DrumPad(_)))
        })
    }

    /// Returns the currently armed MIDI Learn target, if any.
    pub fn armed_target(&self) -> Option<MidiTarget> {
        self.armed
    }

    /// Returns the last 24 human-readable live MIDI messages ingested by the router.
    pub fn recent_log(&self) -> &VecDeque<String> {
        &self.recent_log
    }

    /// Updates the router's known normalized/unit software value for a target (used by Pickup
    /// SoftTakeover when parameters move via mouse or presets).
    pub fn set_target_value(&mut self, target: MidiTarget, value: f32) {
        let prev = self.target_values.insert(target, value);
        if prev.is_none_or(|p| (p - value).abs() > PICKUP_TOLERANCE) {
            for ((_, _, _, t), tracker) in &mut self.pickup_state {
                if *t == target {
                    tracker.caught_up = false;
                }
            }
        }
    }

    /// Formats a short badge string for MIDI Mapping Overlay mode (e.g. `"CH1 CC07"` or `"CH1 N36"`).
    pub fn describe_binding(&self, target: &MidiTarget) -> Option<String> {
        let b = self.bindings.iter().find(|b| &b.target == target)?;
        let label = match b.kind {
            MidiMsgKind::ControlChange => format!("CH{} CC{:02}", b.channel, b.number),
            MidiMsgKind::NoteOn => format!("CH{} N{:02}", b.channel, b.number),
            MidiMsgKind::PitchBend => format!("CH{} PB", b.channel),
        };
        Some(label)
    }

    /// Localized, readable label for UI badges. Raw MIDI abbreviations remain in the protocol log.
    pub fn describe_binding_ui(&self, target: &MidiTarget, english: bool) -> Option<String> {
        let binding = self.bindings.iter().find(|binding| &binding.target == target)?;
        let channel = crate::msg::midi::CHANNEL_REAL_MIDI!(english, binding.channel);
        let signal = match binding.kind {
            MidiMsgKind::ControlChange => crate::msg::midi::CONTROLLER!(english, binding.number),
            MidiMsgKind::NoteOn => crate::msg::midi::NOTE!(english, binding.number),
            MidiMsgKind::PitchBend => crate::msg::get(english, crate::msg::midi::PITCH_WHEEL).into(),
        };
        Some(format!("{channel} · {signal}"))
    }

    /// Converts a raw recent event like `CH1 N36 = 127` into an operator-facing label.
    pub fn format_log_ui(line: &str, english: bool) -> String {
        // Note events have no '=' separator (e.g. "CH1 N36 ON v100").
        if let Some((ch, note)) = line.strip_prefix("CH").and_then(|s| s.split_once(" N")) {
            if let Some((number, state)) = note.split_once(' ') {
                if let (Ok(ch), Ok(number)) = (ch.parse::<u8>(), number.parse::<u8>()) {
                    if state == "OFF" {
                        return crate::msg::midi::CHANNEL_NOTE_RELEASED!(english, ch = ch, number = number);
                    }
                    if let Some(vel) = state.strip_prefix("ON v").and_then(|v| v.parse::<u8>().ok()) {
                        return crate::msg::midi::CHANNEL_NOTE_PRESSED_VELOCITY!(english, ch = ch, number = number, vel = vel);
                    }
                }
            }
        }
        let Some((raw, value)) = line.split_once(" = ") else { return line.to_owned(); };
        let Some(rest) = raw.strip_prefix("CH") else { return line.to_owned(); };
        let Some((channel, signal)) = rest.split_once(' ') else { return line.to_owned(); };
        let channel_num = channel.parse::<u8>().ok();
        let Some(channel_num) = channel_num else { return line.to_owned(); };
        let label = if let Some(number) = signal.strip_prefix("CC").and_then(|v| v.parse::<u8>().ok()) {
            crate::msg::midi::CONTROLLER_REAL_MIDI!(english, number = number)
        } else if let Some(number) = signal.strip_prefix('N').and_then(|v| v.parse::<u8>().ok()) {
            crate::msg::midi::NOTE_REAL_MIDI!(english, number = number)
        } else if signal == "PB" {
            crate::msg::get(english, crate::msg::midi::PITCH_WHEEL).into()
        } else { return line.to_owned(); };
        crate::msg::midi::CHANNEL!(english, channel_num = channel_num, label = label, value = value)
    }

    fn learn_control(&mut self, parsed: &ParsedMidi, repeated_note: bool) {
        let Some(target) = self.armed else { return };
        // Ignore releases, including a CC button going back to zero. In
        // particular a late release must neither learn the next target nor
        // replace the explanation for a rejected press.
        if !parsed.is_learnable() {
            return;
        }
        if let Some(issue) = parsed.learn_issue_for(target) {
            self.learn_issue = Some(issue);
            return;
        }

        // A collision must neither replace the old mapping nor execute its action.
        // Keep listening on the requested target until a free control arrives.
        if let Some(owner) = self.bindings.iter().find(|b| parsed.matches(b) && b.target != target) {
            self.learn_issue = Some(MidiLearnIssue::InUse(owner.target));
            return;
        }
        if repeated_note && target.is_phrase() {
            return;
        }
        // Re-learning the same control must not erase a custom range, LED color or mode.
        if !self.bindings.iter().any(|b| parsed.matches(b) && b.target == target) {
            let (mode, pickup) = default_mode_for_target(target, parsed.kind);
            self.upsert_binding(MidiBinding {
                channel: parsed.channel,
                kind: parsed.kind,
                number: parsed.number,
                mode,
                pickup,
                invert: false,
                min: 0.0,
                max: 1.0,
                target,
                led_active_vel: 127,
                led_idle_vel: if matches!(target, MidiTarget::DrumPad(_)) || target.is_phrase() {
                    0
                } else {
                    12
                },
            });
        }
        self.cancel_learn();
    }

    /// Processes a raw 3-byte MIDI packet: logs it, auto-learns if armed, evaluates matching
    /// bindings (including Pickup SoftTakeover), and returns resulting actions + LED feedback.
    pub fn ingest_bytes(&mut self, raw: [u8; 3]) -> Vec<MidiAction> {
        let route = if self.armed.is_some() { MidiRouting::LearnOnly } else { MidiRouting::Perform };
        self.ingest_routed(raw, route)
    }

    /// Non-performing modes still monitor input and button edges. Neither mode
    /// changes the program, toggles a latch, or emits controller feedback.
    pub fn ingest_routed(&mut self, raw: [u8; 3], route: MidiRouting) -> Vec<MidiAction> {
        self.ingest_with_pad_context(raw, route, false, false)
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn end_pad_preview(&mut self, now: std::time::Instant) {
        self.phrase_buttons.end_preview(now);
    }

    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn ingest_packet(
        &mut self,
        packet: LiveMidiPacket,
        route: MidiRouting,
        preview: bool,
    ) -> Vec<MidiAction> {
        let stale = self.phrase_buttons.before_exit(packet.received_at);
        self.ingest_with_pad_context(packet.raw, route, preview, stale)
    }

    fn ingest_with_pad_context(
        &mut self,
        raw: [u8; 3],
        route: MidiRouting,
        preview: bool,
        stale: bool,
    ) -> Vec<MidiAction> {
        if route == MidiRouting::Suspended {
            self.cancel_learn();
        }
        let Some(parsed) = parse_raw_midi(raw) else {
            return Vec::new();
        };
        self.push_log(parsed.log_line());

        let key = (parsed.channel, parsed.kind, parsed.number);
        let monitoring = route != MidiRouting::Perform || self.armed.is_some();
        let mut repeated_note = false;
        let edge = if parsed.kind == MidiMsgKind::NoteOn {
            let (allowed, repeat) = self.phrase_buttons.observe(&parsed, monitoring);
            // Only pad notes are private. Faders, clips and emergency controls
            // remain live, even in the same callback batch.
            let shield = self.phrase_buttons.guard_pad(&parsed, preview, stale, || {
                self.bindings.iter().any(|b| {
                    matches!(b.target, MidiTarget::DrumPad(_)) && parsed.matches(b)
                })
            });
            repeated_note = repeat;
            // Retain legacy re-strikes (pads can omit NoteOff), except on
            // a phrase button or a key still held through a map change.
            let was_test = self.pressed_controls.remove(&key);
            if monitoring && parsed.is_pressed() {
                self.pressed_controls.insert(key);
            } else if was_test && !parsed.is_pressed() {
                return Vec::new();
            }
            if (!allowed || shield) && !monitoring {
                return Vec::new();
            }
            true
        } else if parsed.is_pressed() {
            // Continuous controls share one edge across all matching bindings.
            self.pressed_controls.insert(key)
        } else {
            self.pressed_controls.remove(&key)
        };

        if monitoring {
            // The hardware may have moved while the software stayed put.
            self.pickup_state.clear();
            if route == MidiRouting::LearnOnly {
                self.learn_control(&parsed, repeated_note);
            }
            return Vec::new();
        }

        let mut actions = Vec::new();
        let matching = self.bindings.iter().filter(|b| parsed.matches(b));
        for binding in matching {
            match binding.mode {
                MidiBindMode::Absolute => {
                    let mut norm = parsed.normalized_value();
                    if binding.invert {
                        norm = 1.0 - norm;
                    }
                    let mapped = binding.min + norm * (binding.max - binding.min);
                    let key = (
                        binding.channel,
                        binding.kind,
                        binding.number,
                        binding.target,
                    );

                    if binding.pickup {
                        let current_val = self
                            .target_values
                            .get(&binding.target)
                            .copied()
                            .unwrap_or(mapped);
                        let tracker = self.pickup_state.entry(key).or_insert(PickupTracker {
                            caught_up: false,
                            last_hw_norm: None,
                        });

                        let near = (mapped - current_val).abs() <= PICKUP_TOLERANCE;
                        let crossed = tracker.last_hw_norm.is_some_and(|prev| {
                            (prev - current_val) * (mapped - current_val) <= 0.0
                        });
                        tracker.last_hw_norm = Some(mapped);

                        if !tracker.caught_up {
                            if near || crossed {
                                tracker.caught_up = true;
                            } else {
                                continue;
                            }
                        }
                    }

                    self.target_values.insert(binding.target, mapped);
                    actions.push(MidiAction::SetFloat {
                        target: binding.target,
                        value: mapped,
                    });
                }
                MidiBindMode::Relative => {
                    if parsed.kind == MidiMsgKind::ControlChange {
                        let raw_val = parsed.data2;
                        let steps: i32 = if raw_val == 0 {
                            0
                        } else if raw_val <= 63 {
                            i32::from(raw_val)
                        } else {
                            i32::from(raw_val) - 128
                        };
                        if steps != 0 {
                            let span = binding.max - binding.min;
                            let mut delta = (steps as f32 / 127.0) * span;
                            if binding.invert {
                                delta = -delta;
                            }
                            actions.push(MidiAction::StepRelative {
                                target: binding.target,
                                delta,
                            });
                        }
                    }
                }
                MidiBindMode::Piano => {
                    if !edge { continue; }
                    let pressed = parsed.is_pressed();
                    if let MidiTarget::DrumPad(pad) = binding.target {
                        if pad >= DRUM_PADS.len() || binding.kind != MidiMsgKind::NoteOn {
                            continue;
                        }
                        actions.push(MidiAction::Drum { pad, velocity: parsed.data2 });
                    } else {
                        actions.push(MidiAction::Trigger {
                            target: binding.target,
                            pressed,
                        });
                    }
                    if binding.kind == MidiMsgKind::NoteOn {
                        actions.push(MidiAction::LedFeedback {
                            status: 0x90 | ((binding.channel.saturating_sub(1)) & 0x0F),
                            data1: binding.number,
                            velocity: if pressed {
                                binding.led_active_vel
                            } else {
                                binding.led_idle_vel
                            },
                        });
                    }
                }
                MidiBindMode::Toggle => {
                    if edge && parsed.is_pressed() {
                        let next_on = !self
                            .toggle_states
                            .get(&binding.target)
                            .copied()
                            .unwrap_or(false);
                        self.toggle_states.insert(binding.target, next_on);
                        actions.push(MidiAction::Toggle {
                            target: binding.target,
                        });
                        if binding.kind == MidiMsgKind::NoteOn {
                            actions.push(MidiAction::LedFeedback {
                                status: 0x90 | ((binding.channel.saturating_sub(1)) & 0x0F),
                                data1: binding.number,
                                velocity: if next_on {
                                    binding.led_active_vel
                                } else {
                                    binding.led_idle_vel
                                },
                            });
                        }
                    }
                }
                MidiBindMode::Value => {
                    if edge && parsed.is_pressed() {
                        actions.push(MidiAction::Trigger {
                            target: binding.target,
                            pressed: true,
                        });
                        if binding.kind == MidiMsgKind::NoteOn {
                            actions.push(MidiAction::LedFeedback {
                                status: 0x90 | ((binding.channel.saturating_sub(1)) & 0x0F),
                                data1: binding.number,
                                velocity: binding.led_active_vel,
                            });
                        }
                    }
                }
            }
        }

        actions
    }

    fn push_log(&mut self, entry: String) {
        while self.recent_log.len() >= RECENT_LOG_CAP {
            self.recent_log.pop_front();
        }
        self.recent_log.push_back(entry);
    }

    /// Exports all MIDI bindings as a clean JSON string without external serde dependencies.
    pub fn export_json(&self) -> String {
        let mut out = String::from("{\n  \"bindings\": [");
        for (idx, b) in self.bindings.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "\n    {{\"channel\":{},\"kind\":\"{}\",\"number\":{},\"mode\":\"{}\",\"pickup\":{},\"invert\":{},\"min\":{},\"max\":{},\"target\":\"{}\",\"led_active_vel\":{},\"led_idle_vel\":{}}}",
                b.channel,
                b.kind.as_str(),
                b.number,
                b.mode.as_str(),
                b.pickup,
                b.invert,
                b.min,
                b.max,
                b.target.serialize_tag(),
                b.led_active_vel,
                b.led_idle_vel,
            ));
        }
        if !self.bindings.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("]\n}\n");
        out
    }

    /// Imports MIDI bindings from JSON produced by [`UserMidiRouter::export_json`].
    pub fn import_json(&mut self, json: &str) -> Result<(), String> {
        self.import_json_preserving_edges(json)?;
        self.pressed_controls.clear();
        self.phrase_buttons.reset_input();
        Ok(())
    }

    /// Swap mappings on the same controller (bank recall or undo/redo).
    /// A held CC is not a fresh press, and a monitored note's late release
    /// must not reach the new target. Never carry pickup or toggles across.
    pub(crate) fn import_json_preserving_edges(&mut self, json: &str) -> Result<(), String> {
        if json.len() > 1024 * 1024 {
            return Err("MIDI preset exceeds 1 MiB".into());
        }
        let preset: BindingPreset = serde_json::from_str(json)
            .map_err(|e| format!("Invalid MIDI preset: {e}"))?;
        let mut seen = HashSet::new();
        let mut notes = HashMap::new();
        let mut bindings = Vec::with_capacity(preset.bindings.len());
        // Commit only a complete preset. A legacy or malformed entry must not
        // discard the operator's current mappings, pickup or pending Learn.
        for (index, record) in preset.bindings.into_iter().enumerate() {
            let binding = record.decode()
                .map_err(|reason| format!("MIDI mapping #{}: {reason}", index + 1))?;
            if !seen.insert(binding.target) {
                return Err(format!("MIDI mapping #{}: duplicate target {}", index + 1, binding.target.serialize_tag()));
            }
            if binding.kind == MidiMsgKind::NoteOn {
                if let Some(owner) = notes.insert((binding.channel, binding.number), binding.target) {
                    if binding.target.is_phrase() || owner.is_phrase() {
                        return Err(format!("MIDI mapping #{}: shared phrase note", index + 1));
                    }
                    if matches!(binding.target, MidiTarget::DrumPad(_))
                        || matches!(owner, MidiTarget::DrumPad(_))
                    {
                        return Err(format!("MIDI mapping #{}: shared drum note", index + 1));
                    }
                }
            }
            bindings.push(binding);
        }
        // Commit edge ownership only after the entire preset was accepted.
        for old in &self.bindings {
            self.phrase_buttons.bind(old, false);
        }
        for new in &bindings {
            self.phrase_buttons.bind(new, true);
        }
        self.bindings = bindings;
        self.reset_mapping_state();
        Ok(())
    }
}

// ============================================================================
// OS Hardware MIDI Manager (`midir` under `gpui-ui`, stubbed cleanly otherwise)
// ============================================================================

// Enumeration and opening must use identical display labels, but the lookup
// when opening must use the very same driver instance and ports as connect().
#[cfg(feature = "gpui-ui")]
fn port_names<M: midir::MidiIO>(midi: &M, ports: &[M::Port], direction: &str) -> Vec<String> {
    ports.iter().enumerate()
        .map(|(i, port)| midi.port_name(port).unwrap_or_else(|_| format!("MIDI {direction} #{i}")))
        .collect()
}

#[cfg(any(feature = "gpui-ui", test))]
fn checked_port_name(names: &[String], idx: usize, expected: Option<&str>) -> Result<String, String> {
    let name = names.get(idx).ok_or_else(|| {
        format!("MIDI port index {idx} out of range ({} available)", names.len())
    })?;
    if expected.is_some_and(|label| label != name) || name.trim().is_empty() {
        return Err("MIDI ports changed; refresh and choose again".into());
    }
    if names.iter().filter(|other| *other == name).take(2).count() > 1 {
        return Err(format!("Duplicate MIDI port name '{name}'"));
    }
    Ok(name.clone())
}

/// Real OS MIDI hardware host managing `midir` input/output connections & non-blocking RX channel.
pub struct RealMidiHost {
    #[cfg(feature = "gpui-ui")]
    mtc: std::sync::Arc<crate::timecode::Latest>,
    rx: Receiver<LiveMidiPacket>,
    #[cfg_attr(not(feature = "gpui-ui"), allow(dead_code))]
    tx: SyncSender<LiveMidiPacket>,
    active_input_name: Option<String>,
    active_output_name: Option<String>,
    #[cfg(feature = "gpui-ui")]
    input_conn: Option<MidiInputConnection<()>>,
    #[cfg(feature = "gpui-ui")]
    output_conn: Option<MidiOutputConnection>,
}

impl Default for RealMidiHost {
    fn default() -> Self {
        Self::new()
    }
}

impl RealMidiHost {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(MAX_PENDING_MIDI);
        Self {
            rx,
            tx,
            #[cfg(feature = "gpui-ui")]
            mtc: Default::default(),
            active_input_name: None,
            active_output_name: None,
            #[cfg(feature = "gpui-ui")]
            input_conn: None,
            #[cfg(feature = "gpui-ui")]
            output_conn: None,
        }
    }

    /// Enumerates all live OS MIDI input ports (USB, DIN, loopMIDI, IAC, ALSA).
    pub fn list_input_ports(&self) -> Vec<String> {
        list_input_ports()
    }

    /// Enumerates all live OS MIDI output ports.
    pub fn list_output_ports(&self) -> Vec<String> {
        list_output_ports()
    }

    /// Returns the name of the currently open MIDI input port, if connected.
    pub fn active_input_name(&self) -> Option<&str> {
        self.active_input_name.as_deref()
    }

    /// Returns the name of the currently open MIDI output port, if connected.
    pub fn active_output_name(&self) -> Option<&str> {
        self.active_output_name.as_deref()
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn timecode(&self) -> Option<crate::timecode::Sample> {
        self.active_input_name.as_ref()?;
        self.mtc.read()
    }

    /// Non-blocking receiver for incoming hardware MIDI packets.
    pub fn receiver(&self) -> &Receiver<LiveMidiPacket> {
        &self.rx
    }

    /// Drains all currently queued MIDI packets without blocking.
    pub fn drain_packets(&self, out: &mut Vec<LiveMidiPacket>) {
        // Even a continuously busy controller cannot monopolize one UI tick.
        out.extend(self.rx.try_iter().take(MAX_PENDING_MIDI));
    }

    /// Reconcile an asynchronous port refresh without querying the device from
    /// the render path. Returns which active connections were just lost.
    pub fn reconcile_ports(&mut self, inputs: &[String], outputs: &[String]) -> (bool, bool) {
        let lost_in = self.active_input_name.as_ref().is_some_and(|n| !inputs.contains(n));
        let lost_out = self.active_output_name.as_ref().is_some_and(|n| !outputs.contains(n));
        if lost_in {
            self.close_input();
        }
        if lost_out {
            self.close_output();
        }
        (lost_in, lost_out)
    }

    /// Opens an OS MIDI input port by index and streams `[u8; 3]` packets into `receiver()`.
    pub fn open_input_port(&mut self, idx: usize) -> Result<String, String> {
        self.open_input_port_impl(idx, None)
    }

    /// Open only the unique input the operator selected, even after a hot-plug.
    /// On failure the existing input remains connected.
    pub fn open_input_port_checked(
        &mut self,
        idx: usize,
        expected_name: &str,
    ) -> Result<String, String> {
        self.open_input_port_impl(idx, Some(expected_name))
    }

    fn open_input_port_impl(
        &mut self,
        idx: usize,
        expected: Option<&str>,
    ) -> Result<String, String> {
        #[cfg(feature = "gpui-ui")]
        {
            let mut midi_in = MidiInput::new("VoidCast Studio Input")
                .map_err(|e| format!("MidiInput init failed: {e}"))?;
            midi_in.ignore(Ignore::None);
            let ports = midi_in.ports();
            let names = port_names(&midi_in, &ports, "In");
            let name = checked_port_name(&names, idx, expected)?;
            let port = &ports[idx];
            // Stage the new callback with an independent queue. Even a driver
            // that sends startup packets before returning an error cannot
            // inject those events into the controller still in service.
            let (tx, rx) = mpsc::sync_channel(MAX_PENDING_MIDI);
            let callback_tx = tx.clone();
            let mtc = std::sync::Arc::new(crate::timecode::Latest::default());
            let callback_mtc = mtc.clone();
            let mut reader = crate::timecode::MidiReader::default();
            let conn = midi_in
                .connect(
                    port,
                    "voidcast-midi-in",
                    move |timestamp_us, msg, _| {
                        let received_at = std::time::Instant::now();
                        reader.receive(msg, received_at, &callback_mtc);
                        if let Ok(raw) = <[u8; 3]>::try_from(msg) {
                            if parse_raw_midi(raw).is_some() {
                                let _ = callback_tx.try_send(LiveMidiPacket { received_at, timestamp_us, raw });
                            }
                        }
                    },
                    (),
                )
                .map_err(|e| format!("Failed to open MIDI input '{name}': {e}"))?;

            let previous = self.input_conn.replace(conn);
            (self.tx, self.rx) = (tx, rx);
            self.mtc = mtc;
            self.active_input_name = Some(name.clone());
            if let Some(old) = previous {
                let _ = old.close();
            }
            Ok(name)
        }

        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = (idx, expected);
            Err("OS MIDI hardware ports require `--features gpui-ui`".to_string())
        }
    }

    /// Opens an OS MIDI output port by index for LED feedback.
    pub fn open_output_port(&mut self, idx: usize) -> Result<String, String> {
        self.open_output_port_impl(idx, None)
    }

    /// Open only the unique output the operator selected, even after a hot-plug.
    /// On failure the existing output remains connected.
    pub fn open_output_port_checked(
        &mut self,
        idx: usize,
        expected_name: &str,
    ) -> Result<String, String> {
        self.open_output_port_impl(idx, Some(expected_name))
    }

    fn open_output_port_impl(
        &mut self,
        idx: usize,
        expected: Option<&str>,
    ) -> Result<String, String> {
        #[cfg(feature = "gpui-ui")]
        {
            let midi_out = MidiOutput::new("VoidCast Studio Output")
                .map_err(|e| format!("MidiOutput init failed: {e}"))?;
            let ports = midi_out.ports();
            let names = port_names(&midi_out, &ports, "Out");
            let name = checked_port_name(&names, idx, expected)?;
            let port = &ports[idx];
            let conn = midi_out
                .connect(port, "voidcast-midi-out")
                .map_err(|e| format!("Failed to open MIDI output '{name}': {e}"))?;

            self.close_output();
            self.output_conn = Some(conn);
            self.active_output_name = Some(name.clone());
            Ok(name)
        }

        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = (idx, expected);
            Err("OS MIDI hardware ports require `--features gpui-ui`".to_string())
        }
    }

    /// Closes the active input connection, if any.
    pub fn close_input(&mut self) {
        #[cfg(feature = "gpui-ui")]
        if let Some(prev) = self.input_conn.take() {
            let _ = prev.close();
        }
        self.active_input_name = None;
        #[cfg(feature = "gpui-ui")]
        { self.mtc = Default::default(); }
        // Retire the queue as well as the driver: queued events (and late
        // callbacks holding an old sender) must not reach the next controller.
        (self.tx, self.rx) = mpsc::sync_channel(MAX_PENDING_MIDI);
    }

    /// Closes the active output connection, if any.
    pub fn close_output(&mut self) {
        #[cfg(feature = "gpui-ui")]
        if let Some(prev) = self.output_conn.take() {
            prev.close();
        }
        self.active_output_name = None;
    }

    /// Sends 3-byte MIDI LED feedback (`[status, data1, velocity]`) over the open output port.
    pub fn send_led_feedback(
        &mut self,
        status: u8,
        data1: u8,
        velocity: u8,
    ) -> Result<(), String> {
        #[cfg(feature = "gpui-ui")]
        {
            let Some(conn) = self.output_conn.as_mut() else {
                return Err("No MIDI output port connected".to_string());
            };
            if let Err(err) = conn.send(&[status, data1, velocity]) {
                self.close_output();
                return Err(format!("MIDI send failed: {err}"));
            }
            Ok(())
        }

        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = (status, data1, velocity);
            Err("No MIDI output port connected".to_string())
        }
    }
}

/// Enumerates all live OS MIDI input ports.
pub fn list_input_ports() -> Vec<String> {
    #[cfg(feature = "gpui-ui")]
    {
        let Ok(midi_in) = MidiInput::new("VoidCast Studio Enum In") else {
            return Vec::new();
        };
        port_names(&midi_in, &midi_in.ports(), "In")
    }

    #[cfg(not(feature = "gpui-ui"))]
    {
        Vec::new()
    }
}

/// Enumerates all live OS MIDI output ports.
pub fn list_output_ports() -> Vec<String> {
    #[cfg(feature = "gpui-ui")]
    {
        let Ok(midi_out) = MidiOutput::new("VoidCast Studio Enum Out") else {
            return Vec::new();
        };
        port_names(&midi_out, &midi_out.ports(), "Out")
    }

    #[cfg(not(feature = "gpui-ui"))]
    {
        Vec::new()
    }
}

// ============================================================================
// Internal Helpers & MIDI Preset Validation
// ============================================================================

struct ParsedMidi {
    channel: u8,
    kind: MidiMsgKind,
    number: u8,
    data2: u8,
    is_note_off: bool,
    pitch_14bit: u16,
}

impl ParsedMidi {
    fn matches(&self, binding: &MidiBinding) -> bool {
        binding.channel == self.channel
            && binding.kind == self.kind
            && (self.kind == MidiMsgKind::PitchBend || binding.number == self.number)
    }

    fn is_learnable(&self) -> bool {
        match self.kind {
            MidiMsgKind::NoteOn => !self.is_note_off && self.data2 > 0,
            MidiMsgKind::ControlChange => self.data2 != 0,
            MidiMsgKind::PitchBend => true,
        }
    }

    /// Interactive Learn only. Explicit presets can still specify note-driven
    /// faders or wheel-driven buttons, but neither is a safe default on stage.
    fn learn_issue_for(&self, target: MidiTarget) -> Option<MidiLearnIssue> {
        use MidiTarget::*;
        match target {
            MasterOpacity | Crossfader | LayerOpacity(_) | DashboardKnob(_) => {
                // Releasing a note sends zero and could cut Program to black.
                (self.kind == MidiMsgKind::NoteOn).then_some(MidiLearnIssue::NeedContinuous)
            }
            DrumPad(_) | PhrasePlay(_) | PhraseFill(_) | PhraseStop => {
                (self.kind != MidiMsgKind::NoteOn).then_some(MidiLearnIssue::NeedNote)
            }
            BpmTap | ClipTrigger(_, _) | ColumnTrigger(_) | Blackout | Freeze | LayerBypass(_) => {
                // A low CC sample may be a moving fader, not a 1/0 button.
                // Use the same threshold as Perform. A wheel springs back
                // through its threshold and could trigger an unwanted toggle.
                (self.kind == MidiMsgKind::PitchBend || !self.is_pressed())
                    .then_some(MidiLearnIssue::NeedButton)
            }
        }
    }

    fn is_pressed(&self) -> bool {
        match self.kind {
            MidiMsgKind::NoteOn => !self.is_note_off && self.data2 > 0,
            MidiMsgKind::ControlChange => self.data2 >= 64,
            MidiMsgKind::PitchBend => self.pitch_14bit >= 8192,
        }
    }

    fn normalized_value(&self) -> f32 {
        match self.kind {
            MidiMsgKind::PitchBend => f32::from(self.pitch_14bit) / 16_383.0,
            MidiMsgKind::NoteOn => {
                if self.is_note_off {
                    0.0
                } else {
                    f32::from(self.data2) / 127.0
                }
            }
            MidiMsgKind::ControlChange => f32::from(self.data2) / 127.0,
        }
    }

    fn log_line(&self) -> String {
        match self.kind {
            MidiMsgKind::ControlChange => {
                format!("CH{} CC{:02} = {}", self.channel, self.number, self.data2)
            }
            MidiMsgKind::NoteOn => {
                if self.is_note_off || self.data2 == 0 {
                    format!("CH{} N{:02} OFF", self.channel, self.number)
                } else {
                    format!("CH{} N{:02} ON v{}", self.channel, self.number, self.data2)
                }
            }
            MidiMsgKind::PitchBend => {
                format!("CH{} PB = {}", self.channel, self.pitch_14bit)
            }
        }
    }
}

fn parse_raw_midi(raw: [u8; 3]) -> Option<ParsedMidi> {
    let status = raw[0];
    let msg_type = status & 0xF0;
    let channel = (status & 0x0F) + 1;
    let [_, d1, d2] = raw;
    if d1 >= 128 || d2 >= 128 {
        return None;
    }

    match msg_type {
        0x80 => Some(ParsedMidi {
            channel,
            kind: MidiMsgKind::NoteOn,
            number: d1,
            data2: 0,
            is_note_off: true,
            pitch_14bit: 0,
        }),
        0x90 => Some(ParsedMidi {
            channel,
            kind: MidiMsgKind::NoteOn,
            number: d1,
            data2: d2,
            is_note_off: d2 == 0,
            pitch_14bit: 0,
        }),
        0xB0 => Some(ParsedMidi {
            channel,
            kind: MidiMsgKind::ControlChange,
            number: d1,
            data2: d2,
            is_note_off: false,
            pitch_14bit: 0,
        }),
        0xE0 => {
            let pb = (u16::from(d2) << 7) | u16::from(d1);
            Some(ParsedMidi {
                channel,
                kind: MidiMsgKind::PitchBend,
                number: 0,
                data2: d2,
                is_note_off: false,
                pitch_14bit: pb,
            })
        }
        _ => None,
    }
}

fn default_mode_for_target(target: MidiTarget, kind: MidiMsgKind) -> (MidiBindMode, bool) {
    match target {
        MidiTarget::MasterOpacity
        | MidiTarget::Crossfader
        | MidiTarget::LayerOpacity(_)
        | MidiTarget::DashboardKnob(_) => (MidiBindMode::Absolute, true),
        MidiTarget::Blackout | MidiTarget::Freeze | MidiTarget::LayerBypass(_) => {
            (MidiBindMode::Toggle, false)
        }
        MidiTarget::DrumPad(_) | MidiTarget::PhrasePlay(_)
        | MidiTarget::PhraseFill(_) | MidiTarget::PhraseStop => (MidiBindMode::Piano, false),
        MidiTarget::BpmTap | MidiTarget::ClipTrigger(_, _) | MidiTarget::ColumnTrigger(_) => {
            if kind == MidiMsgKind::ControlChange {
                (MidiBindMode::Value, false)
            } else {
                (MidiBindMode::Piano, false)
            }
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingPreset {
    bindings: Vec<BindingRecord>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BindingRecord {
    channel: u8,
    kind: String,
    #[serde(default, deserialize_with = "phrase_bindings::explicit_number")]
    number: Option<u8>,
    mode: String,
    #[serde(default)]
    pickup: bool,
    #[serde(default)]
    invert: bool,
    min: Option<f32>,
    max: Option<f32>,
    target: String,
    led_active_vel: Option<u8>,
    led_idle_vel: Option<u8>,
}

impl BindingRecord {
    fn decode(self) -> Result<MidiBinding, String> {
        let target = MidiTarget::parse_tag(&self.target)?;
        if target.is_phrase() && self.number.is_none() {
            return Err("Missing phrase note number".into());
        }
        let binding = MidiBinding {
            channel: self.channel,
            kind: MidiMsgKind::from_str(&self.kind)?,
            number: self.number.unwrap_or_default(),
            mode: MidiBindMode::from_str(&self.mode)?,
            pickup: self.pickup,
            invert: self.invert,
            min: self.min.unwrap_or(0.0),
            max: self.max.unwrap_or(1.0),
            target,
            led_active_vel: self.led_active_vel.unwrap_or(127),
            led_idle_vel: self.led_idle_vel.unwrap_or(if target.is_phrase() { 0 } else { 12 }),
        };
        use crate::workspace::{track_index_for_layer, MAX_STAGE_COLUMNS};
        let valid_target = match binding.target {
            MidiTarget::LayerOpacity(l) | MidiTarget::LayerBypass(l) => track_index_for_layer(l).is_some(),
            target @ (MidiTarget::ClipTrigger(..) | MidiTarget::ColumnTrigger(_)) => {
                target.available_in(MAX_STAGE_COLUMNS)
            }
            MidiTarget::DashboardKnob(k) => k < 8,
            MidiTarget::DrumPad(pad) => pad < DRUM_PADS.len(),
            _ => true,
        };
        if !valid_target {
            return Err(format!("Target {} is hidden or outside the stage", self.target));
        }
        let valid_mode = match binding.target {
            MidiTarget::MasterOpacity | MidiTarget::Crossfader
            | MidiTarget::LayerOpacity(_) | MidiTarget::DashboardKnob(_) => {
                matches!(binding.mode, MidiBindMode::Absolute | MidiBindMode::Relative)
            }
            MidiTarget::DrumPad(_) => {
                binding.mode == MidiBindMode::Piano && binding.kind == MidiMsgKind::NoteOn
            }
            MidiTarget::PhrasePlay(_) | MidiTarget::PhraseFill(_) | MidiTarget::PhraseStop => {
                binding.valid_phrase_button()
            }
            MidiTarget::LayerBypass(_) => binding.mode == MidiBindMode::Toggle,
            MidiTarget::Blackout | MidiTarget::Freeze => {
                matches!(binding.mode, MidiBindMode::Toggle | MidiBindMode::Piano | MidiBindMode::Value)
            }
            MidiTarget::BpmTap | MidiTarget::ColumnTrigger(_) | MidiTarget::ClipTrigger(_, _) => {
                matches!(binding.mode, MidiBindMode::Value | MidiBindMode::Piano)
            }
        };
        if !valid_mode {
            return Err(format!("Mode {} is not supported for {}", self.mode, self.target));
        }
        if !(1..=16).contains(&binding.channel)
            || binding.number > 127
            || binding.led_active_vel > 127
            || binding.led_idle_vel > 127
            || !(binding.max - binding.min).is_finite()
            || (binding.mode == MidiBindMode::Relative && binding.kind != MidiMsgKind::ControlChange)
        {
            return Err(format!("Invalid MIDI mapping for {}", self.target));
        }
        Ok(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_labels_use_stage_tracks_and_one_based_columns_in_both_languages() {
        for (layer, track) in [(0, 1), (1, 2), (3, 3), (4, 4)] {
            assert_eq!(MidiTarget::LayerOpacity(layer).label_ui(false), format!("L{track} · 不透明度"));
            assert_eq!(MidiTarget::LayerBypass(layer).label_ui(true), format!("L{track} · Bypass"));
            assert_eq!(MidiTarget::ClipTrigger(layer, 0).label_ui(false), format!("L{track} · 第 1 列"));
        }
        let last = usize::from(crate::workspace::MAX_STAGE_COLUMNS) - 1;
        assert_eq!(MidiTarget::ClipTrigger(4, last).label_ui(true), format!("L4 · Column {}", last + 1));
        assert_eq!(MidiTarget::ColumnTrigger(10).label_ui(false), "第 11 列");
        assert_eq!(MidiTarget::DashboardKnob(7).label_ui(false), "D8 暗角");
        assert_eq!(MidiTarget::Blackout.label_ui(false), "黑场");
        assert_eq!(MidiTarget::Freeze.label_ui(false), "定格");
        assert_eq!(MidiTarget::Crossfader.label_ui(false), "A/B 交叉推子");
        assert_eq!(MidiTarget::MasterOpacity.label_ui(false), "总输出推子 (M)");
        assert_eq!(MidiTarget::BpmTap.label_ui(false), "拍速");
    }

    #[test]
    fn target_labels_reject_hidden_rows_and_out_of_range_indices_without_wrapping() {
        for target in [
            MidiTarget::LayerOpacity(2),
            MidiTarget::LayerBypass(2),
            MidiTarget::ClipTrigger(2, 0),
            MidiTarget::LayerOpacity(usize::MAX),
            MidiTarget::ClipTrigger(0, usize::from(crate::workspace::MAX_STAGE_COLUMNS)),
            MidiTarget::ColumnTrigger(usize::MAX),
            MidiTarget::DashboardKnob(8),
        ] {
            assert_eq!(target.label_ui(false), "无效目标");
            assert_eq!(target.label_ui(true), "Invalid target");
        }
    }

    #[test]
    fn midi_learn_binds_formats_and_disarms() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::MasterOpacity);
        assert_eq!(router.armed_target(), Some(MidiTarget::MasterOpacity));

        // Incoming CH1 CC07 value 127 learns MasterOpacity
        let actions = router.ingest_bytes([0xB0, 7, 127]);
        assert!(actions.is_empty());
        assert_eq!(router.armed_target(), None);
        assert_eq!(
            router.describe_binding(&MidiTarget::MasterOpacity).as_deref(),
            Some("CH1 CC07")
        );

        // Next Learn for ClipTrigger(0, 2) via CH1 Note 36
        router.arm_learn(MidiTarget::ClipTrigger(0, 2));
        let _ = router.ingest_bytes([0x90, 36, 100]);
        assert_eq!(
            router
                .describe_binding(&MidiTarget::ClipTrigger(0, 2))
                .as_deref(),
            Some("CH1 N36")
        );
    }

    #[test]
    fn pickup_soft_takeover_prevents_jump_until_crossed() {
        let mut router = UserMidiRouter::new();
        router.upsert_binding(MidiBinding {
            channel: 1,
            kind: MidiMsgKind::ControlChange,
            number: 1,
            mode: MidiBindMode::Absolute,
            pickup: true,
            invert: false,
            min: 0.0,
            max: 1.0,
            target: MidiTarget::LayerOpacity(0),
            led_active_vel: 127,
            led_idle_vel: 12,
        });
        router.set_target_value(MidiTarget::LayerOpacity(0), 0.75);

        // Far below 0.75 -> suppressed
        let a1 = router.ingest_bytes([0xB0, 1, 10]);
        assert!(a1.is_empty(), "should stay locked below target");

        // Crosses 0.75 (0.787) -> unlocks and emits SetFloat
        let a2 = router.ingest_bytes([0xB0, 1, 100]);
        assert_eq!(a2.len(), 1);
        match a2[0] {
            MidiAction::SetFloat { target, value } => {
                assert_eq!(target, MidiTarget::LayerOpacity(0));
                assert!((value - 100.0 / 127.0).abs() < 0.01);
            }
            ref other => panic!("unexpected action: {other:?}"),
        }
    }

    #[test]
    fn piano_toggle_relative_and_json_roundtrip() {
        let mut router = UserMidiRouter::new();
        router.upsert_binding(MidiBinding {
            channel: 2,
            kind: MidiMsgKind::NoteOn,
            number: 48,
            mode: MidiBindMode::Piano,
            pickup: false,
            invert: false,
            min: 0.0,
            max: 1.0,
            target: MidiTarget::BpmTap,
            led_active_vel: 127,
            led_idle_vel: 16,
        });
        router.upsert_binding(MidiBinding {
            channel: 1,
            kind: MidiMsgKind::ControlChange,
            number: 48,
            mode: MidiBindMode::Relative,
            pickup: false,
            invert: false,
            min: 0.0,
            max: 1.0,
            target: MidiTarget::DashboardKnob(0),
            led_active_vel: 127,
            led_idle_vel: 0,
        });

        let press = router.ingest_bytes([0x91, 48, 120]);
        assert_eq!(
            press,
            vec![
                MidiAction::Trigger {
                    target: MidiTarget::BpmTap,
                    pressed: true,
                },
                MidiAction::LedFeedback {
                    status: 0x91,
                    data1: 48,
                    velocity: 127,
                },
            ]
        );

        let release = router.ingest_bytes([0x81, 48, 0]);
        assert_eq!(
            release,
            vec![
                MidiAction::Trigger {
                    target: MidiTarget::BpmTap,
                    pressed: false,
                },
                MidiAction::LedFeedback {
                    status: 0x91,
                    data1: 48,
                    velocity: 16,
                },
            ]
        );

        let rel_neg = router.ingest_bytes([0xB0, 48, 126]); // -2
        assert_eq!(rel_neg.len(), 1);
        match rel_neg[0] {
            MidiAction::StepRelative { target, delta } => {
                assert_eq!(target, MidiTarget::DashboardKnob(0));
                assert!(delta < 0.0);
            }
            ref other => panic!("unexpected relative action: {other:?}"),
        }

        // JSON export + import roundtrip
        let json = router.export_json();
        let mut restored = UserMidiRouter::new();
        restored.import_json(&json).expect("valid exported JSON");
        assert_eq!(restored.bindings(), router.bindings());
        assert_eq!(
            restored.describe_binding(&MidiTarget::BpmTap).as_deref(),
            Some("CH2 N48")
        );
    }

    #[test]
    fn learning_never_shares_a_control_or_fires_its_previous_owner() {
        for raw in [[0x90, 82, 100], [0xb0, 7, 127], [0xe0, 96, 100]] {
            let mut router = UserMidiRouter::new();
            let (owner, target, previous) = if raw[0] == 0xe0 {
                (MidiTarget::Crossfader, MidiTarget::MasterOpacity, [0xb0, 30, 120])
            } else {
                (MidiTarget::Blackout, MidiTarget::ClipTrigger(3, 2), [0x90, 30, 120])
            };
            router.arm_learn(owner);
            router.ingest_bytes(raw);
            router.arm_learn(target);
            router.ingest_bytes(previous);
            let before = router.bindings().to_vec();
            router.arm_learn(target);
            assert!(router.ingest_bytes(raw).is_empty());
            assert_eq!(router.bindings(), before);
            assert_eq!(router.armed_target(), Some(target));
            assert_eq!(router.learn_conflict(), Some(owner));
            assert!(!router.drum_conflict());
            for english in [false, true] {
                assert!(router.learn_issue_hint(english).unwrap().contains(&owner.label_ui(english)));
            }
            // Same control on another channel is free.
            assert!(router.ingest_bytes([raw[0] + 1, raw[1], raw[2]]).is_empty());
            assert_eq!(router.bindings()[1].channel, 2);
            assert_eq!(router.armed_target(), None);
            assert!(router.learn_conflict().is_none());
        }
    }

    #[test]
    fn interactive_learning_cannot_black_out_a_fader_on_note_release() {
        use MidiTarget::*;
        for target in [MasterOpacity, Crossfader, LayerOpacity(3), DashboardKnob(4)] {
            let mut router = UserMidiRouter::new();
            router.arm_learn(target);
            router.ingest_bytes([0xb0, 14, 127]);
            let before = router.bindings().to_vec();
            router.arm_learn(target);
            for raw in [[0x90, 75, 127], [0x80, 75, 64], [0x90, 75, 0], [0xb0, 7, 0]] {
                assert!(router.ingest_bytes(raw).is_empty());
                assert_eq!(router.learn_issue(), Some(MidiLearnIssue::NeedContinuous));
                assert!(router.learn_conflict().is_none());
                assert_eq!(router.armed_target(), Some(target));
                assert_eq!(router.bindings(), before);
            }
            assert!(router.learn_issue_hint(false).unwrap().contains("推子"));
            assert!(router.learn_issue_hint(true).unwrap().contains("fader"));
            router.cancel_learn();
            router.set_target_value(target, 1.);
            assert!(router.ingest_bytes([0x90, 75, 127]).is_empty());
            assert!(router.ingest_bytes([0x80, 75, 0]).is_empty());
            assert_eq!(router.target_values[&target], 1.);
            assert!(router.learn_issue_hint(false).is_none());
            router.arm_learn(target);
            router.ingest_bytes([0xe0, 0, 64]);
            assert_eq!(router.bindings()[0].kind, MidiMsgKind::PitchBend);
            assert!(router.armed_target().is_none());
        }
    }

    #[test]
    fn button_learn_requires_an_actual_press_and_never_arms_on_wheel_return() {
        use MidiTarget::*;
        for target in [BpmTap, ClipTrigger(3, 2), ColumnTrigger(0), Blackout, Freeze, LayerBypass(4)] {
            let mut router = UserMidiRouter::new();
            router.arm_learn(target);
            for raw in [[0x80, 75, 40], [0x90, 75, 0], [0xb0, 75, 0]] {
                assert!(router.ingest_bytes(raw).is_empty());
                assert!(router.learn_issue().is_none());
                assert_eq!(router.armed_target(), Some(target));
            }
            for raw in [[0xb0, 75, 1], [0xb0, 75, 0], [0xb0, 75, 63], [0xe0, 0, 0], [0xe0, 0, 64]] {
                assert!(router.ingest_bytes(raw).is_empty());
                assert_eq!(router.learn_issue(), Some(MidiLearnIssue::NeedButton));
                assert_eq!(router.armed_target(), Some(target));
                assert!(router.bindings().is_empty());
                assert!(!router.drum_conflict());
            }
            for english in [false, true] {
                assert!(router.learn_issue_hint(english).unwrap().contains("64"));
            }
            router.ingest_bytes([0xb0, 75, 64]);
            assert!(router.learn_issue().is_none() && router.armed_target().is_none());
            assert!(router.ingest_bytes([0xb0, 75, 127]).is_empty());
            assert!(router.ingest_bytes([0xb0, 75, 0]).is_empty());
            assert_eq!(router.ingest_bytes([0xb0, 75, 64]).len(), 1);
            // Low velocities on a real note remain valid, unlike a low CC.
            router.arm_learn(target);
            router.ingest_bytes([0x90, 75, 1]);
            assert!(router.armed_target().is_none());
            assert_eq!(router.bindings()[0].kind, MidiMsgKind::NoteOn);
        }
    }

    #[test]
    fn drum_learn_explains_non_notes_and_releases_keep_the_conflict_hint() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::DrumPad(0));
        router.ingest_bytes([0xb0, 75, 127]);
        assert_eq!(router.learn_issue(), Some(MidiLearnIssue::NeedNote));
        assert!(router.learn_issue_hint(false).unwrap().contains("鼓垫"));
        assert!(router.learn_issue_hint(true).unwrap().contains("pad"));
        router.arm_learn(MidiTarget::Blackout);
        assert!(router.learn_issue().is_none());
        router.ingest_bytes([0xb0, 75, 127]);
        router.arm_learn(MidiTarget::Freeze);
        for value in [127, 0] {
            assert!(router.ingest_bytes([0xb0, 75, value]).is_empty());
            assert_eq!(router.learn_issue(), Some(MidiLearnIssue::InUse(MidiTarget::Blackout)));
        }
    }

    #[test]
    fn explicit_note_fader_presets_still_load_and_apply_as_authored() {
        let mut router = UserMidiRouter::new();
        router.import_json(r#"{"bindings":[
            {"channel":1,"number":75,"kind":"NoteOn","mode":"Absolute","target":"MasterOpacity"}
        ]}"#).unwrap();
        for (raw, value) in [([0x90, 75, 127], 1.), ([0x80, 75, 0], 0.)] {
            assert_eq!(router.ingest_bytes(raw), [MidiAction::SetFloat {
                target: MidiTarget::MasterOpacity, value,
            }]);
        }
    }

    #[test]
    fn learning_same_control_keeps_user_settings_and_explicit_presets_can_share_it() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::Crossfader);
        let raw = [0xb0, 1, 64];
        router.ingest_bytes(raw);
        let custom = MidiBinding {
            mode: MidiBindMode::Relative,
            pickup: false,
            invert: true,
            max: 0.75,
            ..router.bindings()[0].clone()
        };
        router.upsert_binding(custom.clone());
        router.arm_learn(MidiTarget::Crossfader);
        assert!(router.ingest_bytes(raw).is_empty());
        assert_eq!(router.bindings(), std::slice::from_ref(&custom));
        router.upsert_binding(MidiBinding { target: MidiTarget::MasterOpacity, ..custom });
        let mut restored = UserMidiRouter::new();
        restored.import_json(&router.export_json()).unwrap();
        assert_eq!(restored.bindings(), router.bindings());
        assert_eq!(restored.ingest_bytes([0xb0, 1, 1]).len(), 2);
    }

    #[test]
    fn learn_and_suspension_consume_whole_batches_and_late_releases() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::Blackout);
        let blackout = [0x90, 82, 110];
        router.ingest_bytes(blackout);
        for mode in [MidiRouting::LearnOnly, MidiRouting::Suspended] {
            let pad = [0x90, 31, 127];
            router.arm_learn(MidiTarget::ClipTrigger(0, 1));
            for raw in [pad, blackout, pad] {
                assert!(router.ingest_routed(raw, mode).is_empty());
            }
            assert!(router.armed_target().is_none());
            assert!(router.toggle_states.is_empty());
            assert!(router.target_values.is_empty());
            assert!(router.ingest_bytes([0x80, 31, 20]).is_empty());
        }
        assert_eq!(router.recent_log().len(), 9);
        assert_eq!(router.ingest_bytes(blackout)[0], MidiAction::Toggle { target: MidiTarget::Blackout });
        router.arm_learn(MidiTarget::Freeze);
        assert!(router.ingest_routed([0x90, 42, 127], MidiRouting::Suspended).is_empty());
        assert!(router.describe_binding(&MidiTarget::Freeze).is_none());
    }

    #[test]
    fn monitored_cc_motion_requires_release_or_a_new_pickup_after_resume() {
        for mode in [MidiRouting::LearnOnly, MidiRouting::Suspended] {
            let mut router = UserMidiRouter::new();
            router.arm_learn(MidiTarget::Blackout);
            router.ingest_bytes([0xb0, 7, 127]);
            router.ingest_bytes([0xb0, 7, 0]);
            router.arm_learn(MidiTarget::MasterOpacity);
            router.ingest_bytes([0xb0, 8, 64]);
            router.set_target_value(MidiTarget::MasterOpacity, 0.5);
            assert_eq!(router.ingest_bytes([0xb0, 8, 64]).len(), 1);
            for raw in [[0xb0, 7, 80], [0xb0, 8, 10]] {
                assert!(router.ingest_routed(raw, mode).is_empty());
            }
            assert!(router.ingest_bytes([0xb0, 7, 127]).is_empty());
            assert!(router.ingest_bytes([0xb0, 8, 10]).is_empty());
            assert!(router.ingest_bytes([0xb0, 7, 0]).is_empty());
            assert_eq!(router.ingest_bytes([0xb0, 7, 127]).len(), 1);
            assert_eq!(router.ingest_bytes([0xb0, 8, 64]).len(), 1);
        }
    }

    #[test]
    fn continuous_buttons_fire_once_per_edge_including_shared_and_learned_controls() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::Blackout);
        assert!(router.ingest_bytes([0xb0, 7, 64]).is_empty());
        assert!(router.ingest_bytes([0xb0, 7, 80]).is_empty());
        // Only explicit preset/API bindings may share a control.
        router.upsert_binding(MidiBinding {
            target: MidiTarget::ColumnTrigger(0),
            mode: MidiBindMode::Value,
            ..router.bindings()[0].clone()
        });
        assert!(router.ingest_bytes([0xb0, 7, 100]).is_empty());
        assert!(router.ingest_bytes([0xb0, 7, 127]).is_empty());
        let expected = [
            MidiAction::Toggle { target: MidiTarget::Blackout },
            MidiAction::Trigger { target: MidiTarget::ColumnTrigger(0), pressed: true },
        ];
        assert!(router.ingest_bytes([0xb0, 7, 63]).is_empty());
        assert_eq!(router.ingest_bytes([0xb0, 7, 64]), expected);
        // Another channel or a different control cannot re-arm this button.
        assert!(router.ingest_bytes([0xb1, 7, 0]).is_empty());
        assert!(router.ingest_bytes([0xb0, 6, 0]).is_empty());
        assert!(router.ingest_bytes([0xb0, 7, 90]).is_empty());
        assert!(router.ingest_bytes([0xb0, 7, 0]).is_empty());
        assert_eq!(router.ingest_bytes([0xb0, 7, 100]), expected);
        router.reset_input_state();
        assert_eq!(router.ingest_bytes([0xb0, 7, 100]), expected);
    }

    #[test]
    fn pitch_wheel_buttons_require_release_but_repeated_note_strikes_are_distinct() {
        let mut router = UserMidiRouter::new();
        // A legacy preset can opt into a spring-loaded wheel button;
        // a new interactive assignment must not choose it automatically.
        router.import_json(r#"{"bindings":[
            {"channel":1,"kind":"PitchBend","mode":"Piano","target":"BpmTap"}
        ]}"#).unwrap();
        router.ingest_bytes([0xe0, 0, 0]);
        let tap = MidiAction::Trigger { target: MidiTarget::BpmTap, pressed: true };
        assert_eq!(router.ingest_bytes([0xe0, 0, 64]), std::slice::from_ref(&tap));
        assert!(router.ingest_bytes([0xe0, 127, 127]).is_empty());
        assert_eq!(router.ingest_bytes([0xe0, 0, 0]),
            [MidiAction::Trigger { target: MidiTarget::BpmTap, pressed: false }]);
        router.arm_learn(MidiTarget::BpmTap);
        router.ingest_bytes([0x90, 60, 127]);
        for _ in 0..2 {
            assert_eq!(router.ingest_bytes([0x90, 60, 127])[0], tap);
        }
    }

    #[test]
    fn recent_log_caps_at_24_entries() {
        let mut router = UserMidiRouter::new();
        for i in 0..30u8 {
            let _ = router.ingest_bytes([0xB0, 1, i]);
        }
        assert_eq!(router.recent_log().len(), 24);
        assert_eq!(router.recent_log().front().map(String::as_str), Some("CH1 CC01 = 6"));
        assert_eq!(router.recent_log().back().map(String::as_str), Some("CH1 CC01 = 29"));
    }

    #[test]
    fn mapping_recall_does_not_turn_a_held_cc_into_a_blackout() {
        let mut bank = UserMidiRouter::new();
        bank.arm_learn(MidiTarget::Blackout);
        bank.ingest_bytes([0xb0, 75, 127]);
        bank.arm_learn(MidiTarget::ClipTrigger(0, 1));
        bank.ingest_bytes([0x90, 31, 100]);
        let preset = bank.export_json();

        let mut router = UserMidiRouter::new();
        router.ingest_routed([0xb0, 75, 85], MidiRouting::LearnOnly);
        router.ingest_routed([0x90, 31, 100], MidiRouting::LearnOnly);
        router.arm_learn(MidiTarget::Freeze);
        assert!(router.import_json_preserving_edges("bad preset").is_err());
        assert_eq!(router.armed_target(), Some(MidiTarget::Freeze));
        router.import_json_preserving_edges(&preset).unwrap();
        assert!(router.armed_target().is_none());
        assert!(router.ingest_bytes([0x80, 31, 0]).is_empty());
        assert!(router.ingest_bytes([0xb0, 75, 127]).is_empty());
        // Undo to an empty bank, then redo, without lifting the physical key.
        router.import_json_preserving_edges(r#"{"bindings":[]}"#).unwrap();
        router.import_json_preserving_edges(&preset).unwrap();
        assert!(router.ingest_bytes([0xb0, 75, 90]).is_empty());
        assert!(router.ingest_bytes([0xb0, 75, 63]).is_empty());
        assert_eq!(router.ingest_bytes([0xb0, 75, 64]), [
            MidiAction::Toggle { target: MidiTarget::Blackout },
        ]);
        // Legacy import is a fresh session and still clears the physical state.
        router.import_json(&preset).unwrap();
        assert_eq!(router.ingest_bytes([0xb0, 75, 127]).len(), 1);
    }

    #[test]
    fn checked_port_requires_the_expected_index_and_a_unique_name() {
        let names = ["Keys".into(), "Pads".into(), "Keys".into(), " ".into()];
        assert_eq!(checked_port_name(&names, 1, Some("Pads")).unwrap(), "Pads");
        assert_eq!(checked_port_name(&names, 1, None).unwrap(), "Pads");
        assert!(checked_port_name(&names, 0, Some("Pads")).is_err());
        assert!(checked_port_name(&names, 0, Some("Keys")).is_err());
        assert!(checked_port_name(&names, 2, Some("Keys")).is_err());
        assert!(checked_port_name(&names, 3, Some(" ")).is_err());
        assert!(checked_port_name(&names, usize::MAX, Some("Pads")).is_err());
    }

    #[test]
    fn disconnected_ports_discard_old_packets_and_keep_the_other_endpoint() {
        let mut host = RealMidiHost::new();
        host.active_input_name = Some("Keys".into());
        host.active_output_name = Some("Lights".into());
        let old_sender = host.tx.clone();
        let packet = LiveMidiPacket { received_at: std::time::Instant::now(), timestamp_us: 1, raw: [0x90, 48, 127] };
        old_sender.try_send(packet).unwrap();
        assert_eq!(host.reconcile_ports(&[], &["Lights".into()]), (true, false));
        assert!(host.active_input_name().is_none());
        assert_eq!(host.active_output_name(), Some("Lights"));
        assert!(old_sender.try_send(packet).is_err());
        assert!(host.receiver().try_recv().is_err());
        assert_eq!(host.reconcile_ports(&[], &[]), (false, true));
        assert_eq!(host.reconcile_ports(&[], &[]), (false, false));
    }

    #[test]
    fn stale_pickup_and_learn_do_not_survive_reconnection_or_rebinding() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::MasterOpacity);
        router.ingest_bytes([0xB0, 7, 64]);
        let original = router.bindings()[0].clone();
        router.set_target_value(MidiTarget::MasterOpacity, 0.5);
        assert_eq!(router.ingest_bytes([0xB0, 7, 64]).len(), 1);
        router.arm_learn(MidiTarget::Blackout);
        router.reset_input_state();
        assert!(router.armed_target().is_none());
        assert!(router.ingest_bytes([0xB0, 7, 10]).is_empty());
        assert_eq!(router.ingest_bytes([0xB0, 7, 64]).len(), 1);
        router.upsert_binding(original);
        assert!(router.ingest_bytes([0xB0, 7, 127]).is_empty());
        assert!(router.ingest_bytes([0xB0, 7, 255]).is_empty());
    }

    #[test]
    fn invalid_import_keeps_mappings_and_good_roundtrip_preserves_float_precision() {
        let mut router = UserMidiRouter::new();
        let binding = r#"{"channel":1,"number":7,"kind":"ControlChange","mode":"Relative","min":0.1234567,"max":0.5,"target":"Crossfader"}"#;
        let json = format!(r#"{{"bindings":[{binding}]}}"#);
        router.import_json(&json).unwrap();
        let before = router.bindings().to_vec();
        router.arm_learn(MidiTarget::Freeze);
        for invalid in [
            r#"{"junk":[]}"#.into(),
            r#"{"bindings":[garbage]}"#.into(),
            format!(r#"{{"bindings":[{binding},{binding}]}}"#),
            json.replace("0.1234567", "1e99"),
            json.replace("0.1234567", "NaN"),
            json.replace("Crossfader", "ClipTrigger:5:2"),
            json.replace("Crossfader", "ColumnTrigger:65536"),
            json.replace("Crossfader", "DashboardKnob:8"),
            json.replace("channel\":1", "channel\":17"),
            json.replace("number\":7", "number\":128"),
        ] {
            assert!(router.import_json(&invalid).is_err(), "{invalid}");
            assert_eq!(router.bindings(), before);
            assert_eq!(router.armed_target(), Some(MidiTarget::Freeze));
        }
        router.import_json(&router.export_json()).unwrap();
        assert_eq!(router.bindings(), before);
        assert!(router.armed_target().is_none());
        assert_eq!(router.ingest_bytes([0xB0, 7, 1]), [MidiAction::StepRelative {
            target: MidiTarget::Crossfader, delta: (1.0 / 127.0) * (0.5 - 0.1234567),
        }]);
    }

    #[test]
    fn saved_last_deck_mappings_follow_the_current_show_size() {
        use crate::workspace::{MAX_STAGE_COLUMNS, STAGE_COLUMNS};

        let last = usize::from(MAX_STAGE_COLUMNS) - 1;
        let mut router = UserMidiRouter::new();
        for (note, target) in [(37, MidiTarget::ClipTrigger(4, last)), (38, MidiTarget::ColumnTrigger(last))] {
            assert!(!target.available_in(STAGE_COLUMNS));
            assert!(target.available_in(MAX_STAGE_COLUMNS));
            router.arm_learn(target);
            router.ingest_bytes([0x90, note, 127]);
        }
        assert_eq!(router.bindings().len(), 2);
        let mut restored = UserMidiRouter::new();
        restored.import_json(&router.export_json()).unwrap();
        assert_eq!(restored.bindings(), router.bindings());
        assert!(!MidiTarget::ClipTrigger(2, 0).available_in(MAX_STAGE_COLUMNS));
        assert!(!MidiTarget::ColumnTrigger(usize::MAX).available_in(MAX_STAGE_COLUMNS));
    }

    #[test]
    fn invalid_stage_targets_or_modes_reject_the_whole_preset_with_a_location() {
        let mut router = UserMidiRouter::new();
        router.arm_learn(MidiTarget::ClipTrigger(4, 19));
        router.ingest_bytes([0x90, 38, 127]);
        let before = router.bindings().to_vec();
        router.arm_learn(MidiTarget::LayerBypass(3));
        for (target, mode) in [
            ("LayerOpacity:2", "Absolute"), ("LayerBypass:2", "Toggle"),
            ("ClipTrigger:2:1", "Piano"), ("ClipTrigger:3:4", "Absolute"),
            ("LayerBypass:4", "Piano"), ("Freeze", "Absolute"),
            ("ColumnTrigger:19", "Toggle"), ("MasterOpacity", "Value"),
            ("ClipTrigger:4:60", "Piano"), ("ColumnTrigger:60", "Value"),
        ] {
            let json = format!(r#"{{"bindings":[
                {{"channel":1,"kind":"NoteOn","mode":"Value","target":"BpmTap"}},
                {{"channel":1,"kind":"NoteOn","mode":"{mode}","target":"{target}"}}
            ]}}"#);
            let error = router.import_json(&json).unwrap_err();
            assert!(error.contains("#2") && error.contains(target), "{error}");
            assert_eq!(router.bindings(), before);
            assert_eq!(router.armed_target(), Some(MidiTarget::LayerBypass(3)));
        }
        router.import_json(&router.export_json()).unwrap();
        assert_eq!(router.bindings(), before);
    }

    #[test]
    fn note_press_and_release_logs_use_the_operator_language() {
        let mut router = UserMidiRouter::new();
        router.ingest_bytes([0x91, 48, 100]);
        router.ingest_bytes([0x81, 48, 0]);
        assert_eq!(UserMidiRouter::format_log_ui(&router.recent_log()[0], false),
            "通道 2 · 音符 48 按下 · 力度 100");
        assert_eq!(UserMidiRouter::format_log_ui(&router.recent_log()[1], true),
            "Channel 2 · Note 48 released");
    }

    #[test]
    fn hardware_host_enumeration_never_panics() {
        let host = RealMidiHost::new();
        let _ins = host.list_input_ports();
        let _outs = host.list_output_ports();
        assert!(host.active_input_name().is_none());
        assert!(host.active_output_name().is_none());
    }
}
