//! Real OS Hardware MIDI (`midir`) + Controller-Agnostic User MIDI Learn & LED Feedback.
//!
//! - Default features: pure-Rust `UserMidiRouter` (MIDI Learn, Pickup SoftTakeover, Relative/Piano/
//!   Toggle/Absolute/Value modes, LED feedback emission, JSON preset export/import) compiles and
//!   passes tests everywhere with zero OS audio/MIDI headers required.
//! - `gpui-ui` feature: adds live `midir` (`MidiInput` + `MidiOutput`) hardware port enumeration,
//!   non-blocking `mpsc::Receiver<LiveMidiPacket>` streaming, and real outbound LED feedback.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};

#[cfg(feature = "gpui-ui")]
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

const RECENT_LOG_CAP: usize = 24;
const PICKUP_TOLERANCE: f32 = 0.04;

/// Raw 3-byte MIDI message timestamped by the OS MIDI callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveMidiPacket {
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
}

impl MidiTarget {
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
        }
    }

    fn parse_tag(s: &str) -> Result<Self, String> {
        match s {
            "MasterOpacity" => return Ok(Self::MasterOpacity),
            "Crossfader" => return Ok(Self::Crossfader),
            "BpmTap" => return Ok(Self::BpmTap),
            "Blackout" => return Ok(Self::Blackout),
            "Freeze" => return Ok(Self::Freeze),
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

/// Action emitted by [`UserMidiRouter::ingest_bytes`].
#[derive(Debug, Clone, PartialEq)]
pub enum MidiAction {
    SetFloat { target: MidiTarget, value: f32 },
    Trigger { target: MidiTarget, pressed: bool },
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
    recent_log: VecDeque<String>,
    target_values: HashMap<MidiTarget, f32>,
    toggle_states: HashMap<MidiTarget, bool>,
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
            recent_log: VecDeque::with_capacity(RECENT_LOG_CAP),
            target_values: HashMap::new(),
            toggle_states: HashMap::new(),
            pickup_state: HashMap::new(),
        }
    }

    /// Returns all active MIDI bindings.
    pub fn bindings(&self) -> &[MidiBinding] {
        &self.bindings
    }

    /// Adds or replaces a binding for `binding.target`.
    pub fn upsert_binding(&mut self, binding: MidiBinding) {
        self.bindings.retain(|b| b.target != binding.target);
        self.bindings.push(binding);
    }

    /// Removes any binding mapped to `target`.
    pub fn remove_binding(&mut self, target: &MidiTarget) {
        self.bindings.retain(|b| &b.target != target);
    }

    /// Arms MIDI Learn mode for `target`. The next incoming NoteOn/CC/PitchBend binds to it.
    pub fn arm_learn(&mut self, target: MidiTarget) {
        self.armed = Some(target);
    }

    /// Cancels active MIDI Learn mode.
    pub fn cancel_learn(&mut self) {
        self.armed = None;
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

    /// Processes a raw 3-byte MIDI packet: logs it, auto-learns if armed, evaluates matching
    /// bindings (including Pickup SoftTakeover), and returns resulting actions + LED feedback.
    pub fn ingest_bytes(&mut self, raw: [u8; 3]) -> Vec<MidiAction> {
        let Some(parsed) = parse_raw_midi(raw) else {
            return Vec::new();
        };

        self.push_log(parsed.log_line());

        if let Some(target) = self.armed {
            // Only bind on NoteOn press (vel > 0), ControlChange, or PitchBend.
            if parsed.is_learnable() {
                let (mode, pickup) = default_mode_for_target(target, parsed.kind);
                let binding = MidiBinding {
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
                    led_idle_vel: 12,
                };
                self.upsert_binding(binding);
                self.armed = None;
                return Vec::new();
            }
        }

        let mut actions = Vec::new();
        let matching: Vec<MidiBinding> = self
            .bindings
            .iter()
            .filter(|b| {
                b.channel == parsed.channel
                    && b.kind == parsed.kind
                    && (b.kind == MidiMsgKind::PitchBend || b.number == parsed.number)
            })
            .cloned()
            .collect();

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
                            let span = (binding.max - binding.min).abs().max(1.0);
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
                    let pressed = parsed.is_pressed();
                    actions.push(MidiAction::Trigger {
                        target: binding.target,
                        pressed,
                    });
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
                    if parsed.is_pressed() {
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
                    if parsed.is_pressed() {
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
                "\n    {{\"channel\":{},\"kind\":\"{}\",\"number\":{},\"mode\":\"{}\",\"pickup\":{},\"invert\":{},\"min\":{:.4},\"max\":{:.4},\"target\":\"{}\",\"led_active_vel\":{},\"led_idle_vel\":{}}}",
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
        let trimmed = json.trim();
        let arr_start = trimmed
            .find('[')
            .ok_or_else(|| "missing bindings JSON array".to_string())?;
        let arr_end = trimmed
            .rfind(']')
            .ok_or_else(|| "missing closing ']' in JSON".to_string())?;
        if arr_end < arr_start {
            return Err("invalid JSON array bounds".into());
        }

        let inner = trimmed[arr_start + 1..arr_end].trim();
        let mut parsed_bindings = Vec::new();
        if !inner.is_empty() {
            for obj_str in split_json_objects(inner)? {
                parsed_bindings.push(parse_binding_object(obj_str)?);
            }
        }

        self.bindings = parsed_bindings;
        self.pickup_state.clear();
        Ok(())
    }
}

// ============================================================================
// OS Hardware MIDI Manager (`midir` under `gpui-ui`, stubbed cleanly otherwise)
// ============================================================================

/// Real OS MIDI hardware host managing `midir` input/output connections & non-blocking RX channel.
pub struct RealMidiHost {
    rx: Receiver<LiveMidiPacket>,
    #[cfg_attr(not(feature = "gpui-ui"), allow(dead_code))]
    tx: Sender<LiveMidiPacket>,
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
        let (tx, rx) = mpsc::channel();
        Self {
            rx,
            tx,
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

    /// Non-blocking receiver for incoming hardware MIDI packets.
    pub fn receiver(&self) -> &Receiver<LiveMidiPacket> {
        &self.rx
    }

    /// Drains all currently queued MIDI packets without blocking.
    pub fn drain_packets(&self, out: &mut Vec<LiveMidiPacket>) {
        while let Ok(pkt) = self.rx.try_recv() {
            out.push(pkt);
        }
    }

    /// Opens an OS MIDI input port by index and streams `[u8; 3]` packets into `receiver()`.
    pub fn open_input_port(&mut self, idx: usize) -> Result<String, String> {
        #[cfg(feature = "gpui-ui")]
        {
            if let Some(prev) = self.input_conn.take() {
                let _ = prev.close();
            }
            self.active_input_name = None;

            let mut midi_in = MidiInput::new("VoidCast Studio Input")
                .map_err(|e| format!("MidiInput init failed: {e}"))?;
            midi_in.ignore(Ignore::None);
            let ports = midi_in.ports();
            let port = ports
                .get(idx)
                .ok_or_else(|| format!("MIDI input port index {idx} out of range ({} available)", ports.len()))?;
            let name = midi_in
                .port_name(port)
                .unwrap_or_else(|_| format!("MIDI In #{idx}"));

            let tx = self.tx.clone();
            let conn = midi_in
                .connect(
                    port,
                    "voidcast-midi-in",
                    move |timestamp_us, msg, _| {
                        if let Some(&status) = msg.first() {
                            if status < 0xF8 {
                                let raw = [
                                    status,
                                    msg.get(1).copied().unwrap_or(0),
                                    msg.get(2).copied().unwrap_or(0),
                                ];
                                let _ = tx.send(LiveMidiPacket { timestamp_us, raw });
                            }
                        }
                    },
                    (),
                )
                .map_err(|e| format!("Failed to open MIDI input '{name}': {e}"))?;

            self.input_conn = Some(conn);
            self.active_input_name = Some(name.clone());
            Ok(name)
        }

        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = idx;
            Err("OS MIDI hardware ports require `--features gpui-ui`".to_string())
        }
    }

    /// Opens an OS MIDI output port by index for LED feedback.
    pub fn open_output_port(&mut self, idx: usize) -> Result<String, String> {
        #[cfg(feature = "gpui-ui")]
        {
            if let Some(prev) = self.output_conn.take() {
                prev.close();
            }
            self.active_output_name = None;

            let midi_out = MidiOutput::new("VoidCast Studio Output")
                .map_err(|e| format!("MidiOutput init failed: {e}"))?;
            let ports = midi_out.ports();
            let port = ports
                .get(idx)
                .ok_or_else(|| format!("MIDI output port index {idx} out of range ({} available)", ports.len()))?;
            let name = midi_out
                .port_name(port)
                .unwrap_or_else(|_| format!("MIDI Out #{idx}"));

            let conn = midi_out
                .connect(port, "voidcast-midi-out")
                .map_err(|e| format!("Failed to open MIDI output '{name}': {e}"))?;

            self.output_conn = Some(conn);
            self.active_output_name = Some(name.clone());
            Ok(name)
        }

        #[cfg(not(feature = "gpui-ui"))]
        {
            let _ = idx;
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
            conn.send(&[status, data1, velocity])
                .map_err(|e| format!("MIDI send failed: {e}"))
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
        midi_in
            .ports()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                midi_in
                    .port_name(p)
                    .unwrap_or_else(|_| format!("MIDI In #{i}"))
            })
            .collect()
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
        midi_out
            .ports()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                midi_out
                    .port_name(p)
                    .unwrap_or_else(|_| format!("MIDI Out #{i}"))
            })
            .collect()
    }

    #[cfg(not(feature = "gpui-ui"))]
    {
        Vec::new()
    }
}

// ============================================================================
// Internal Helpers & Hand-Rolled JSON Codec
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
    fn is_learnable(&self) -> bool {
        match self.kind {
            MidiMsgKind::NoteOn => !self.is_note_off && self.data2 > 0,
            MidiMsgKind::ControlChange | MidiMsgKind::PitchBend => true,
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
    let d1 = raw[1] & 0x7F;
    let d2 = raw[2] & 0x7F;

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
        MidiTarget::BpmTap | MidiTarget::ClipTrigger(_, _) | MidiTarget::ColumnTrigger(_) => {
            if kind == MidiMsgKind::ControlChange {
                (MidiBindMode::Value, false)
            } else {
                (MidiBindMode::Piano, false)
            }
        }
    }
}

fn split_json_objects(inner: &str) -> Result<Vec<&str>, String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut obj_start = None;

    for (idx, ch) in inner.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    obj_start = Some(idx);
                }
                depth += 1;
            }
            '}' => {
                if depth == 0 {
                    return Err("unmatched '}' in JSON".into());
                }
                depth -= 1;
                if depth == 0 {
                    if let Some(start) = obj_start.take() {
                        out.push(&inner[start..=idx]);
                    }
                }
            }
            _ => {}
        }
    }
    if depth != 0 || in_string {
        return Err("unterminated JSON object".into());
    }
    Ok(out)
}

fn parse_binding_object(obj: &str) -> Result<MidiBinding, String> {
    let inner = obj
        .trim()
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or_else(|| "invalid JSON object".to_string())?;

    let mut channel: Option<u8> = None;
    let mut kind: Option<MidiMsgKind> = None;
    let mut number: Option<u8> = None;
    let mut mode: Option<MidiBindMode> = None;
    let mut pickup: Option<bool> = None;
    let mut invert: Option<bool> = None;
    let mut min: Option<f32> = None;
    let mut max: Option<f32> = None;
    let mut target: Option<MidiTarget> = None;
    let mut led_active_vel: Option<u8> = None;
    let mut led_idle_vel: Option<u8> = None;

    for field in split_top_level_commas(inner) {
        let trimmed = field.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (k, v) = trimmed
            .split_once(':')
            .ok_or_else(|| format!("invalid JSON field: {trimmed}"))?;
        let key = unquote_json(k.trim())?;
        let val = v.trim();
        match key {
            "channel" => channel = Some(val.parse().map_err(|_| format!("bad channel: {val}"))?),
            "kind" => kind = Some(MidiMsgKind::from_str(unquote_json(val)?)?),
            "number" => number = Some(val.parse().map_err(|_| format!("bad number: {val}"))?),
            "mode" => mode = Some(MidiBindMode::from_str(unquote_json(val)?)?),
            "pickup" => pickup = Some(parse_json_bool(val)?),
            "invert" => invert = Some(parse_json_bool(val)?),
            "min" => min = Some(val.parse().map_err(|_| format!("bad min: {val}"))?),
            "max" => max = Some(val.parse().map_err(|_| format!("bad max: {val}"))?),
            "target" => target = Some(MidiTarget::parse_tag(unquote_json(val)?)?),
            "led_active_vel" => {
                led_active_vel = Some(val.parse().map_err(|_| format!("bad led_active_vel: {val}"))?)
            }
            "led_idle_vel" => {
                led_idle_vel = Some(val.parse().map_err(|_| format!("bad led_idle_vel: {val}"))?)
            }
            _ => {}
        }
    }

    Ok(MidiBinding {
        channel: channel.ok_or_else(|| "missing channel".to_string())?,
        kind: kind.ok_or_else(|| "missing kind".to_string())?,
        number: number.unwrap_or(0),
        mode: mode.ok_or_else(|| "missing mode".to_string())?,
        pickup: pickup.unwrap_or(false),
        invert: invert.unwrap_or(false),
        min: min.unwrap_or(0.0),
        max: max.unwrap_or(1.0),
        target: target.ok_or_else(|| "missing target".to_string())?,
        led_active_vel: led_active_vel.unwrap_or(127),
        led_idle_vel: led_idle_vel.unwrap_or(12),
    })
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            ',' => {
                parts.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start <= s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn unquote_json(s: &str) -> Result<&str, String> {
    s.strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .ok_or_else(|| format!("expected quoted JSON string, got: {s}"))
}

fn parse_json_bool(s: &str) -> Result<bool, String> {
    match s {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("expected bool, got: {s}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn hardware_host_enumeration_never_panics() {
        let host = RealMidiHost::new();
        let _ins = host.list_input_ports();
        let _outs = host.list_output_ports();
        assert!(host.active_input_name().is_none());
        assert!(host.active_output_name().is_none());
    }
}
