//! Real Live OS UDP Network Sync Hub (`std::net::UdpSocket`).
//!
//! Shared by headless and GPU builds. Socket transport is std-only; StateMap values may be JSON.
//! - Pioneer Pro DJ Link (`UDP 50000`, `50001`, `50002`, `"Qspt1WmJOL"` packets)
//! - Denon Engine OS StageLinQ (`UDP 51337`, `"airD"` discovery + `"smaa"` StateMap + BeatInfo)
//! - Resolume-compatible OSC (`UDP 7000`, 4-byte padded address + `,f`/`,i` args)
//! - Art-Net 4 DMX (`UDP 6454`, `"Art-Net\0"` OpOutput `0x5000`, universe + 512 channels)

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(any(feature = "gpui-ui", test))]
mod activity;
mod link;
pub(crate) mod artnet;
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) use activity::ReceiveState;

pub const PROLINK_KEEPALIVE_PORT: u16 = 50_000;
pub const PROLINK_BEAT_PORT: u16 = 50_001;
pub const PROLINK_STATUS_PORT: u16 = 50_002;
pub const STAGELINQ_DISCOVERY_PORT: u16 = 51_337;
pub const OSC_DEFAULT_PORT: u16 = 7_000;
pub const ARTNET_DEFAULT_PORT: u16 = 6_454;

pub const PROLINK_MAGIC: &[u8; 10] = b"Qspt1WmJOL";
pub const STAGELINQ_DISCOVERY_MAGIC: &[u8; 4] = b"airD";
pub const STAGELINQ_STATEMAP_MAGIC: &[u8; 4] = b"smaa";
pub const ARTNET_MAGIC: &[u8; 8] = b"Art-Net\0";

/// UDP port configuration for [`RealNetSyncHub`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetSyncPortConfig {
    pub prolink_keepalive: u16,
    pub prolink_beat: u16,
    pub prolink_status: u16,
    pub stagelinq: u16,
    pub osc: u16,
    pub artnet: u16,
    pub loopback_only: bool,
}

impl Default for NetSyncPortConfig {
    fn default() -> Self {
        Self {
            prolink_keepalive: PROLINK_KEEPALIVE_PORT,
            prolink_beat: PROLINK_BEAT_PORT,
            prolink_status: PROLINK_STATUS_PORT,
            stagelinq: STAGELINQ_DISCOVERY_PORT,
            osc: OSC_DEFAULT_PORT,
            artnet: ARTNET_DEFAULT_PORT,
            loopback_only: false,
        }
    }
}

/// Honest OS socket bind state for a UDP port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortBindStatus {
    Listening(u16),
    PortBusy(u16),
    Offline(String),
}

impl PortBindStatus {
    pub fn bound_port(&self) -> Option<u16> {
        match self {
            Self::Listening(p) => Some(*p),
            Self::PortBusy(_) | Self::Offline(_) => None,
        }
    }

    pub fn is_listening(&self) -> bool {
        matches!(self, Self::Listening(_))
    }
}

/// Per-protocol port binding report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundPortsStatus {
    pub prolink_50000: PortBindStatus,
    pub prolink_50001: PortBindStatus,
    pub prolink_50002: PortBindStatus,
    pub stagelinq_51337: PortBindStatus,
    pub osc_7000: PortBindStatus,
    pub artnet_6454: PortBindStatus,
}

/// Source protocol detected for a live DJ deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetDeckProtocol {
    None,
    ProDjLink,
    StageLinQ,
}

/// Live deck state updated from real Pro DJ Link or StageLinQ UDP packets.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveDjDeck {
    pub deck_number: u8,
    /// Listener-local status epoch; zero only for an unclaimed slot.
    /// A reconnect may occur entirely between two UI snapshots.
    pub source_epoch: u64,
    pub online: bool,
    pub protocol: NetDeckProtocol,
    pub model: String,
    pub ip: Option<String>,
    pub playing: bool,
    pub on_air: bool,
    pub master: bool,
    pub sync: bool,
    pub track_bpm: f32,
    pub pitch_pct: f32,
    pub effective_bpm: f32,
    pub beat_in_bar: u8,
    pub beat_number: u32,
    pub track_id: u32,
    pub remaining_ms: u32,
    pub track_title: String,
    pub track_artist: String,
    pub fader_volume: f32,
}

impl LiveDjDeck {
    fn empty(deck_number: u8) -> Self {
        Self {
            deck_number,
            source_epoch: 0,
            online: false,
            protocol: NetDeckProtocol::None,
            model: String::new(),
            ip: None,
            playing: false,
            on_air: false,
            master: false,
            sync: false,
            track_bpm: 0.0,
            pitch_pct: 0.0,
            effective_bpm: 0.0,
            beat_in_bar: 1,
            beat_number: 0,
            track_id: 0,
            remaining_ms: 0,
            track_title: String::new(),
            track_artist: String::new(),
            fader_volume: 1.0,
        }
    }
}

/// Control commands emitted by incoming OSC / Art-Net packets.
#[derive(Debug, Clone, PartialEq)]
pub enum NetSyncCommand {
    SetMasterOpacity(f32),
    SetCrossfader(f32),
    SetTempoBpm(f32),
    SetLayerOpacity { layer: usize, value: f32 },
    TriggerClip { layer: usize, col: usize, active: bool },
    TriggerColumn(usize),
    SetFxOpacity { slot: usize, value: f32 },
    SetFxParameter { slot: usize, value: f32 },
    SetClipSpeed(f32),
    ArtNetDmx { universe: u16, channels: usize, sample: Arc<ArtNetSample> },
    ArtSync { source: IpAddr, received: Instant },
}

/// A received transport beat, never a predicted phase or a tempo-only update.
/// The timestamp belongs to the listener thread, not the UI polling frame.
#[cfg(any(feature = "gpui-ui", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TransportBeat {
    pub at: Instant,
    pub player: u8,
    pub source_epoch: u64,
    pub track_id: u32,
    pub beat_in_bar: u8,
    pub phase: f32,
}

/// Snapshot returned by [`RealNetSyncHub::poll_snapshot`].
#[derive(Debug, Clone)]
pub struct LiveNetSyncSnapshot {
    #[cfg(any(feature = "gpui-ui", test))]
    traffic: activity::Traffic,
    pub prolink_packets: u64,
    pub stagelinq_packets: u64,
    pub osc_packets: u64,
    pub osc_dropped: u64,
    pub artnet_packets: u64,
    pub art_poll_replies: u64,
    dmx_events: u64,
    pub ports: BoundPortsStatus,
    pub decks: [LiveDjDeck; 4],
    pub master_bpm: f32,
    pub beat_phase: f32,
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) master_beat: Option<TransportBeat>,
    /// Candidate only. StageLinQ does not announce a master in this feed.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) stage_beat: Option<TransportBeat>,
    pub artnet_universe: u16,
    pub artnet_channels_len: usize,
    pub artnet_dmx: [u8; 512],
    #[cfg_attr(not(feature = "gpui-ui"), allow(dead_code))]
    pub(crate) art_timecode: Option<(IpAddr, crate::timecode::Sample)>,
    #[cfg_attr(not(any(feature = "gpui-ui", test)), allow(dead_code))]
    pub(crate) art_senders: crate::timecode::ArtSenders,
    dmx_listener: u64,
    dmx_overrun: bool,
    pub commands: Vec<NetSyncCommand>,
    group_sizes: Vec<u16>,
    // A snapshot may outlive its listener; never keep an old route alive.
    tempo_sink: Weak<Mutex<HubState>>,
}

const DECK_TTL: Duration = Duration::from_secs(6);

const MAX_QUEUED: usize = 1024;
const MAX_BUNDLE: usize = 128;

impl LiveNetSyncSnapshot {

    /// An inert practice snapshot. Even binding loopback or an ephemeral port
    /// would create a listener; build the value without constructing a hub.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn offline() -> Self {
        let offline = || PortBindStatus::Offline(String::new());
        Self {
            traffic: activity::Traffic::default(),
            prolink_packets: 0,
            stagelinq_packets: 0,
            osc_packets: 0,
            osc_dropped: 0,
            artnet_packets: 0,
            dmx_events: 0,
            art_timecode: None,
            art_senders: Default::default(),
            ports: BoundPortsStatus {
                prolink_50000: offline(),
                prolink_50001: offline(),
                prolink_50002: offline(),
                stagelinq_51337: offline(),
                osc_7000: offline(),
                artnet_6454: offline(),
            },
            decks: [1, 2, 3, 4].map(LiveDjDeck::empty),
            master_bpm: 0.0,
            beat_phase: 0.0,
            master_beat: None,
            stage_beat: None,
            artnet_universe: 0,
            artnet_channels_len: 0,
            artnet_dmx: [0; 512],
            dmx_listener: 0,
            art_poll_replies: 0,
            dmx_overrun: false,
            commands: Vec::new(),
            group_sizes: Vec::new(),
            tempo_sink: Weak::new(),
        }
    }

    /// Consume a blocked tick without replaying it when control is restored.
    /// Art-Net groups are not OSC actions; keep the latest telemetry but drop the cue samples.
    pub fn discard_controls(&mut self) -> usize {
        let mut discarded = 0;
        let mut pending = self.commands.as_slice();
        for &n in &self.group_sizes {
            let Some((group, rest)) = pending.split_at_checked(usize::from(n)) else {
                break;
            };
            if !matches!(group, [] | [NetSyncCommand::ArtNetDmx { .. } | NetSyncCommand::ArtSync { .. }]) {
                discarded += 1;
            }
            pending = rest;
        }
        self.commands.clear();
        self.group_sizes.clear();
        discarded
    }

    /// Apply each packet atomically on the UI thread. A cue referencing a
    /// missing pad must not take its accompanying fader changes to Program.
    pub fn apply_controls(&self, ws: &mut crate::workspace::StudioWorkspace) -> usize {
        self.apply_controls_guarded(ws, false)
    }

    /// Also protect an unlocked operator desk with external outputs running.
    pub(crate) fn apply_controls_guarded(
        &self,
        ws: &mut crate::workspace::StudioWorkspace,
        outputs_active: bool,
    ) -> usize {
        self.apply_controls_with(ws, outputs_active, Default::default())
    }

    pub(crate) fn apply_controls_with(
        &self,
        ws: &mut crate::workspace::StudioWorkspace,
        outputs_active: bool,
        signals: crate::workspace::PictureSignals,
    ) -> usize {
        self.apply_controls_with_media(ws, outputs_active, signals, |_| false)
    }

    /// The renderer knows which files have failed without a usable warm frame.
    /// Reject the whole datagram before even its first fader or hit is applied.
    pub(crate) fn apply_controls_with_media(
        &self,
        ws: &mut crate::workspace::StudioWorkspace,
        outputs_active: bool,
        signals: crate::workspace::PictureSignals,
        failed: impl Fn((u16, u16)) -> bool,
    ) -> usize {
        self.dispatch(ws, outputs_active, signals, failed, None).0
    }

    /// The same modal gate protects OSC, MIDI and ArtDmx. Keep DMX meters
    /// fresh while blocked without letting a launch or a Learn survive it.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn observe_blocked_dmx(&self, router: &mut crate::dmx::DmxRouter, project: u64) {
        let now = Instant::now();
        if !self.dmx_available() {
            router.disconnect();
            return;
        }
        router.begin_batch(project, self.dmx_listener, false, now);
        if !router.claim_batch(self.dmx_events) { return; }
        let mut muted = Vec::new();
        for command in &self.commands {
            router.wire_command(command, now, &mut muted);
            muted.clear();
        }
        router.rebase(now);
    }

    fn dmx_available(&self) -> bool {
        self.ports.artnet_6454.is_listening() && self.tempo_sink.strong_count() > 0
    }

    /// Reject counts are separate: the shared controller tally is OSC only.
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn apply_controls_with_dmx(
        &self,
        ws: &mut crate::workspace::StudioWorkspace,
        outputs_active: bool,
        signals: crate::workspace::PictureSignals,
        failed: impl Fn((u16, u16)) -> bool,
        router: &mut crate::dmx::DmxRouter,
    ) -> (usize, usize) {
        self.dispatch(ws, outputs_active, signals, failed, Some(router))
    }

    fn dispatch(
        &self,
        ws: &mut crate::workspace::StudioWorkspace,
        outputs_active: bool,
        signals: crate::workspace::PictureSignals,
        failed: impl Fn((u16, u16)) -> bool,
        mut dmx: Option<&mut crate::dmx::DmxRouter>,
    ) -> (usize, usize) {
        use crate::workspace::{stage_layer, StudioMode};
        let now = Instant::now();
        let mut dmx_rejected = 0;
        let mut budget = MAX_QUEUED;
        let mut mapped = Vec::new();
        if let Some(router) = dmx.as_deref_mut() {
            if !self.dmx_available() {
                router.disconnect();
                dmx = None;
            } else {
                router.begin_batch(ws.arena.project_generation, self.dmx_listener, true, now);
                if !router.claim_batch(self.dmx_events) {
                    dmx = None;
                } else if self.dmx_overrun {
                    // Never infer an edge across a dropped packet.
                    dmx_rejected = 1;
                    router.rebase(now);
                    dmx = None;
                }
            }
        }
        // Parsing knows the protocol limit. Only the receiving show knows
        // which pages are available when this packet reaches the desk.
        let columns = usize::from(ws.stage_columns());
        use NetSyncCommand::*;
        let live = outputs_active || ws.mode == StudioMode::OnAir;
        let mut rejected = 0;
        let mut accepted_tempo = None;
        let mut pending = self.commands.as_slice();
        for &n in &self.group_sizes {
            let Some((group, rest)) = pending.split_at_checked(usize::from(n)) else {
                rejected += 1;
                break;
            };
            pending = rest;
            // Expand just this datagram. Do not coalesce to the last universe
            // or reorder an interleaved OSC command around a console hit.
            let from_dmx = matches!(group, [ArtNetDmx { .. } | ArtSync { .. }]);
            let group = if from_dmx {
                let Some(router) = dmx.as_deref_mut() else { continue; };
                mapped.clear();
                router.wire_command(&group[0], now, &mut mapped);
                if mapped.is_empty() { continue; }
                if mapped.len() > budget {
                    dmx_rejected += 1;
                    router.rebase(now);
                    dmx = None;
                    continue;
                }
                budget -= mapped.len();
                mapped.as_slice()
            } else {
                group
            };
            // One datagram has one visible result. A later launch or fader can
            // restore the picture. Faders, FX and note-off alone remain free.
            let mut route = (live && group.iter().any(|cmd| match *cmd {
                TriggerColumn(_) => true,
                TriggerClip { layer, col, active: true } => col < columns
                    && stage_layer(layer).is_some_and(|l| ws.picture_pad(l, col as u16)),
                _ => false,
            })).then(|| signals.route(ws));
            let initial = route;
            // A speed change in the same packet belongs to its direct clip hit
            // regardless of channel order. Column GO does not change selection.
            let mut speed_target = ws.arena.selected_clip;
            let mut speed = None;
            if !group.iter().all(|cmd| match *cmd {
                TriggerClip { layer, col, active: true } => {
                    let valid = col < columns && stage_layer(layer)
                        .is_some_and(|model| {
                            ws.can_trigger_remote_clip(model, col as u16)
                                && !ws.failed_launch(model, col as u16, &failed)
                        });
                    if valid {
                        speed_target = stage_layer(layer).map(|l| (l, col as u16));
                        if let Some(r) = &mut route {
                            r.project_pad(layer, Some(col as u16), 1.);
                        }
                    }
                    valid
                }
                // Column GO follows the local scene rules. In particular it
                // skips manual pads rather than treating them as direct hits.
                TriggerColumn(c) => {
                    c < columns
                        && !ws.failed_column(c as u16, &failed)
                        && match &mut route {
                            Some(r) => r.project_column(ws, c as u16),
                            None => ws.is_launchable_column(c as u16),
                        }
                }
                SetLayerOpacity { layer, value } => {
                    let valid = value.is_finite() && stage_layer(layer)
                        .is_some_and(|model| usize::from(model) < ws.clip_matrix.layer_opacity.len());
                    if valid {
                        if let Some(r) = &mut route {
                            r.project_fader(layer, value);
                        }
                    }
                    valid
                }
                SetMasterOpacity(v) => {
                    if let Some(r) = &mut route { r.master = v.clamp(0., 1.); }
                    v.is_finite()
                }
                SetCrossfader(v) => {
                    if let Some(r) = &mut route { r.crossfader = v.clamp(0., 1.); }
                    v.is_finite()
                }
                SetTempoBpm(v) => v.is_finite(),
                // Desk locks also protect these inspector-only parameters.
                // Do not change a hidden Program rack during a preview.
                SetFxOpacity { slot, value } | SetFxParameter { slot, value } => {
                    ws.mode == StudioMode::Authoring && !ws.arena.show_midi_map
                        && ws.arena.audition.draft.is_none()
                        && (0.0..=1.0).contains(&value)
                        && ws.arena.effects_stack.get(slot)
                            .is_some_and(|fx| (fx.kind_id as usize) < crate::fx::CONTROLS.len())
                }
                SetClipSpeed(value) => {
                    speed = Some(value);
                    ws.mode == StudioMode::Authoring && !ws.arena.show_midi_map
                        && (0.1..=4.0).contains(&value)
                }
                _ => true,
            }) || initial.zip(route).is_some_and(|(a, b)| a.loses_picture(ws, &b))
                || (speed.is_some() && !speed_target.is_some_and(|(l, c)| {
                    ws.can_trigger_remote_clip(l, c) && ws.picture_pad(l, c) && !failed((l, c))
                }))
            {
                if from_dmx { dmx_rejected += 1; } else { rejected += 1; }
                continue;
            }
            for cmd in group {
                match *cmd {
                    SetMasterOpacity(v) => ws.arena.master_opacity = v.clamp(0., 1.),
                    SetCrossfader(v) => ws.arena.crossfader = v.clamp(0., 1.),
                    SetTempoBpm(bpm) => accepted_tempo = Some(bpm.clamp(40., 240.)),
                    SetLayerOpacity { layer, value } => {
                        if let Some(model) = stage_layer(layer) {
                            let _ = ws.clip_matrix.set_layer_opacity(model, value);
                        }
                    }
                    TriggerClip { layer, col, active: true } => {
                        if let Some(model) = stage_layer(layer) {
                            let _ = ws.commit_preflighted_clip(model, col as u16);
                        }
                    }
                    TriggerColumn(c) => { let _ = ws.commit_preflighted_column(c as u16); }
                    SetFxOpacity { slot, value } => ws.arena.effects_stack[slot].opacity = value,
                    SetFxParameter { slot, value } => {
                        let fx = &mut ws.arena.effects_stack[slot];
                        fx.param_value = crate::fx::CONTROLS[fx.kind_id as usize].value(value);
                    }
                    _ => {}
                }
            }
            if let Some(value) = speed.filter(|_| speed_target == ws.arena.selected_clip) {
                ws.arena.clip_speed = value;
            }
        }
        // All commands in a UI tick share a commit point. Only the last accepted
        // tempo matters; a rejected packet cannot undo an earlier valid one.
        let locked = ws.arena.pro_link.lock_to_master_bpm;
        let mut master = None;
        if accepted_tempo.is_some() || (locked && live_master(&self.decks).is_some()) {
            if let Some(state) = self.tempo_sink.upgrade() {
                let mut state = state.lock().expect("net sync state mutex poisoned");
                let now = Instant::now();
                state.expire_decks(now);
                // A DJ may have taken over or the operator may have disarmed
                // Link since polling. Don't revive an old snapshot on re-arm.
                master = live_master(&state.decks);
                if let Some(bpm) = accepted_tempo.filter(|_| master.is_none()) {
                    state.controller_bpm = Some(bpm);
                    state.set_tempo_at(bpm, now);
                }
            }
        }
        // Unlocking allows local tempo changes without overwriting DJ telemetry.
        if let Some(bpm) = master.filter(|_| locked).or(accepted_tempo) {
            ws.arena.bpm = bpm.clamp(40., 240.);
        }
        (rejected, dmx_rejected)
    }
}

pub(crate) fn live_master(decks: &[LiveDjDeck; 4]) -> Option<f32> {
    decks.iter()
        .find(|d| d.online && d.master && valid_bpm(d.effective_bpm))
        .map(|d| d.effective_bpm)
}

// StateMap fields are deltas, not periodic snapshots. Keep transport/fader
// until replaced or disconnected. Never infer a load from a beat or tempo
// change. At a title edge discard the previous track's metadata, allowing
// for changed fields that arrived just before it in the same update burst.
const STAGE_METADATA_BURST: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Default)]
struct StageMetadata {
    #[cfg(any(feature = "gpui-ui", test))]
    beat: Option<TransportBeat>,
    bpm_changed: Option<Instant>,
    artist_changed: Option<Instant>,
    unloaded: bool,
}

impl StageMetadata {
    fn title(&mut self, deck: &mut LiveDjDeck, next: String, now: Instant) {
        if next.is_empty() && deck.track_title.is_empty() {
            // An untitled track is not evidence of an unload. In particular
            // an initial empty SongName may follow Play in a state snapshot.
            return;
        }
        let same = deck.track_title == next
            || deck
                .track_title
                .chars()
                .flat_map(char::to_lowercase)
                .eq(next.chars().flat_map(char::to_lowercase));
        let unload = next.is_empty();
        if unload || (!same && !deck.track_title.is_empty()) {
            let recent = |at| now.saturating_duration_since(at) <= STAGE_METADATA_BURST;
            if unload || !self.bpm_changed.is_some_and(recent) {
                deck.track_bpm = 0.;
                deck.effective_bpm = 0.;
            }
            if unload || !self.artist_changed.is_some_and(recent) {
                deck.track_artist.clear();
            }
            deck.beat_number = 0;
            deck.beat_in_bar = 1;
            if unload {
                deck.playing = false;
            }
        }
        // Consume any leading changes exactly once, even for a repeated title.
        *self = Self {
            #[cfg(any(feature = "gpui-ui", test))]
            beat: self.beat.filter(|_| same && !unload),
            unloaded: unload,
            ..Self::default()
        };
        deck.track_title = next;
    }
}

struct StageDevice {
    ip: IpAddr,
    model: String,
    token: Option<[u8; 16]>,
    seen: Instant,
    closed: bool,
}

enum StageUpdate {
    Play(bool),
    Bpm(f32),
    Volume(f32),
    Title(String),
    Artist(String),
}

impl StageUpdate {
    /// Both compact feeds and StateMap envelopes are accepted. A malformed
    /// envelope isn't an empty track or permission to take over a slot.
    fn parse(key: &str, raw: &str) -> Option<Self> {
        let (kind, alternative) = match key {
            "Play" => (0, "state"),
            "CurrentBPM" | "ExternalMixerVolume" => (1, "state"),
            "Track/SongName" | "Track/ArtistName" => (8, "string"),
            _ => return None,
        };
        let raw = raw.trim();
        let msg;
        let value = if raw.starts_with('{') {
            msg = serde_json::from_str::<serde_json::Value>(raw).ok()?;
            if msg.get("type").is_some_and(|t| t.as_u64() != Some(kind)) {
                return None;
            }
            match (msg.get("value"), msg.get(alternative)) {
                (Some(v), None) | (None, Some(v)) => Some(v),
                _ => return None,
            }
        } else {
            None
        };
        let number = || match value {
            Some(v) => v.as_f64().map(|n| n as f32),
            None => raw.parse::<f32>().ok(),
        };
        let text = || {
            let s = match value {
                Some(v) => v.as_str()?.trim(),
                None => raw,
            };
            (!s.chars().any(char::is_control)).then(|| s.to_owned())
        };
        match key {
            "Play" => match value {
                Some(v) => v.as_bool(),
                None => parse_bool_like(raw),
            }
            .map(Self::Play),
            "CurrentBPM" => number().filter(|&v| valid_bpm(v)).map(Self::Bpm),
            "ExternalMixerVolume" => number()
                .filter(|v| (0.0..=1.0).contains(v))
                .map(Self::Volume),
            "Track/SongName" => text().map(Self::Title),
            "Track/ArtistName" => text().map(Self::Artist),
            _ => None,
        }
    }
}

struct HubState {
    #[cfg(any(feature = "gpui-ui", test))]
    traffic: activity::Traffic,
    dj_sockets: Option<[Option<UdpSocket>; 4]>,
    dj_epoch: u64,
    controller_bpm: Option<f32>,
    prolink_packets: u64,
    stagelinq_packets: u64,
    osc_packets: u64,
    osc_dropped: u64,
    artnet_packets: u64,
    discovery: artnet::Discovery,
    dmx_events: u64,
    ports: BoundPortsStatus,
    decks: [LiveDjDeck; 4],
    master_bpm: f32,
    beat_phase: f64,
    last_beat_instant: Instant,
    #[cfg(any(feature = "gpui-ui", test))]
    master_beat: Option<TransportBeat>,
    deck_seen: [Option<Instant>; 4],
    // Keepalives establish presence, not which track is playing or on air.
    // A beat can refresh tempo without renewing the last status report.
    prolink_status_seen: [Option<Instant>; 4],
    prolink_tempo_seen: [Option<Instant>; 4],
    deck_sources: [Option<IpAddr>; 4],
    last_source_epoch: u64,
    // A discovery identifies a device, not which of the four decks it controls.
    stage_devices: [Option<StageDevice>; 8],
    stage_metadata: [StageMetadata; 4],
    artnet_universe: u16,
    artnet_channels_len: usize,
    artnet_dmx: [u8; 512],
    art_timecode: crate::timecode::ArtInput,
    dmx_listener: u64,
    dmx_overrun: bool,
    commands: Vec<NetSyncCommand>,
    group_sizes: Vec<u16>,
}

impl HubState {
    fn new(ports: BoundPortsStatus) -> Self {
        Self {
            #[cfg(any(feature = "gpui-ui", test))]
            traffic: activity::Traffic::default(),
            dj_sockets: None,
            dj_epoch: 0,
            controller_bpm: None,
            prolink_packets: 0,
            stagelinq_packets: 0,
            osc_packets: 0,
            osc_dropped: 0,
            artnet_packets: 0,
            dmx_events: 0,
            art_timecode: Default::default(),
            ports,
            decks: [
                LiveDjDeck::empty(1),
                LiveDjDeck::empty(2),
                LiveDjDeck::empty(3),
                LiveDjDeck::empty(4),
            ],
            master_bpm: 128.0,
            beat_phase: 0.0,
            last_beat_instant: Instant::now(),
            #[cfg(any(feature = "gpui-ui", test))]
            master_beat: None,
            deck_seen: [None; 4],
            prolink_status_seen: [None; 4],
            prolink_tempo_seen: [None; 4],
            deck_sources: [None; 4],
            last_source_epoch: 0,
            stage_devices: std::array::from_fn(|_| None),
            stage_metadata: [StageMetadata::default(); 4],
            artnet_universe: 0,
            artnet_channels_len: 0,
            artnet_dmx: [0; 512],
            discovery: Default::default(),
            dmx_listener: {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                NEXT.fetch_add(1, Ordering::Relaxed)
            },
            dmx_overrun: false,
            commands: Vec::new(),
            group_sizes: Vec::new(),
        }
    }

    fn apply_prolink_event(&mut self, event: ProLinkPacket, src_ip: IpAddr) {
        self.prolink_packets = self.prolink_packets.saturating_add(1);
        let protocol = NetDeckProtocol::ProDjLink;
        match event {
            ProLinkPacket::KeepAlive { player, model, ip } => {
                let Some(deck) = self.deck_mut(player, src_ip, protocol, model) else {
                    return;
                };
                deck.ip = Some(ip.map_or_else(|| src_ip.to_string(), |v| v.to_string()));
            }
            ProLinkPacket::Beat {
                player,
                model,
                track_bpm,
                pitch_pct,
                effective_bpm,
                beat_in_bar,
            } => {
                if !valid_tempo(track_bpm, effective_bpm, pitch_pct) || !(1..=4).contains(&beat_in_bar) {
                    return;
                }
                let Some(deck) = self.deck_mut(player, src_ip, protocol, model) else {
                    return;
                };
                deck.track_bpm = track_bpm;
                deck.pitch_pct = pitch_pct;
                deck.effective_bpm = effective_bpm;
                deck.beat_in_bar = beat_in_bar;
                // A beat is not a transport or on-air report. Do not override
                // an explicit pause or revive a player whose status timed out.
                let i = usize::from(player - 1);
                self.prolink_tempo_seen[i] = self.deck_seen[i];
                // Beat packets mark the start of a beat, not a fraction of a bar.
                self.observe_beat(player, effective_bpm, 0.0);
            }
            ProLinkPacket::Status {
                player,
                model,
                on_air,
                master,
                sync,
                playing,
                track_id,
                beat_number,
                beat_in_bar,
                remaining_ms,
                track_bpm,
                pitch_pct,
                effective_bpm,
            } => {
                if !valid_status_tempo(track_bpm, effective_bpm, pitch_pct) {
                    return;
                }
                let Some(deck) = self.deck_mut(player, src_ip, protocol, model) else {
                    return;
                };
                deck.on_air = on_air;
                deck.master = master;
                deck.sync = sync;
                deck.playing = playing;
                deck.track_id = track_id;
                deck.beat_number = beat_number;
                if (1..=4).contains(&beat_in_bar) {
                    deck.beat_in_bar = beat_in_bar;
                }
                deck.remaining_ms = remaining_ms;
                deck.track_bpm = track_bpm;
                deck.pitch_pct = pitch_pct;
                deck.effective_bpm = effective_bpm;
                let i = usize::from(player - 1);
                #[cfg(any(feature = "gpui-ui", test))]
                if self.master_beat.is_some_and(|beat| {
                    (beat.player == player && (!master || !playing || beat.track_id != track_id))
                        || (beat.player != player && master)
                }) {
                    self.master_beat = None;
                }
                self.prolink_status_seen[i] = self.deck_seen[i];
                self.prolink_tempo_seen[i] = self.deck_seen[i];
                if master {
                    for other in &mut self.decks {
                        other.master = other.deck_number == player;
                    }
                    if effective_bpm > 0.0 {
                        self.set_tempo_at(effective_bpm, Instant::now());
                    }
                }
            }
        }
        #[cfg(any(feature = "gpui-ui", test))]
        self.traffic.prolink.mark(self.prolink_packets);
    }

    fn phase_at(&self, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(self.last_beat_instant).as_secs_f64();
        (self.beat_phase + elapsed * f64::from(self.master_bpm) / 60.0).fract()
    }

    fn set_tempo_at(&mut self, bpm: f32, now: Instant) {
        if bpm != self.master_bpm {
            // Integrate the old rate *before* switching tempo. Only a beat
            // observation, not a tempo message, can jump to a new phase.
            self.beat_phase = self.phase_at(now);
            self.last_beat_instant = now;
            self.master_bpm = bpm;
        }
    }

    fn observe_beat(&mut self, player: u8, bpm: f32, phase: f32) {
        if self.decks.iter().any(|d| d.master && d.deck_number != player) {
            return;
        }
        self.master_bpm = bpm;
        self.beat_phase = f64::from(phase);
        self.last_beat_instant = Instant::now();
        #[cfg(any(feature = "gpui-ui", test))]
        {
            self.master_beat = self.decks.iter()
                .find(|d| d.deck_number == player && d.online && d.master && d.playing)
                .map(|d| TransportBeat {
                    at: self.last_beat_instant,
                    player,
                    source_epoch: d.source_epoch,
                    track_id: d.track_id,
                    beat_in_bar: d.beat_in_bar,
                    phase,
                });
        }
    }

    #[cfg(any(feature = "gpui-ui", test))]
    fn fresh_master_beat(&self, now: Instant) -> Option<TransportBeat> {
        // Presence and tempo keepalives must not extend a missing beat stream.
        let beat = self.master_beat?;
        let deck = self.decks.iter().find(|d| d.deck_number == beat.player)?;
        (deck.master && deck.playing && deck.online
            && deck.source_epoch == beat.source_epoch && deck.track_id == beat.track_id
            && valid_bpm(deck.effective_bpm)
            && now.saturating_duration_since(beat.at).as_secs_f64()
                <= 2. * 60. / f64::from(deck.effective_bpm))
            .then_some(beat)
    }

    #[cfg(any(feature = "gpui-ui", test))]
    fn sole_stage_beat(&self, now: Instant) -> Option<TransportBeat> {
        if self.decks.iter().any(|d| d.online && d.master) {
            return None;
        }
        let mut playing = self.decks.iter().enumerate().filter(|(_, d)| d.online && d.playing);
        let (i, deck) = playing.next()?;
        if deck.protocol != NetDeckProtocol::StageLinQ || playing.next().is_some() {
            return None;
        }
        let beat = self.stage_metadata[i].beat?;
        (beat.source_epoch == deck.source_epoch
            && (40.0..=240.0).contains(&deck.effective_bpm)
            && now.saturating_duration_since(beat.at).as_secs_f64()
                <= 2. * 60. / f64::from(deck.effective_bpm))
            .then_some(beat)
    }

    fn stage_discovery(
        &mut self,
        ip: IpAddr,
        source: String,
        software: String,
        token: Option<[u8; 16]>,
        action: &str,
    ) {
        let exit = match action {
            "DISCOVERER_EXIT_" => true,
            "DISCOVERER_HOWDY_" => false,
            _ => return,
        };
        let now = Instant::now();
        let model = if software.is_empty() || source.is_empty() {
            source
        } else {
            format!("{source} ({software})")
        };
        if model.is_empty() && (!exit || token.is_none()) {
            return;
        }
        let known = self
            .stage_devices
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|device| device.ip == ip));
        let previous = known
            .and_then(|i| self.stage_devices[i].as_ref())
            .filter(|peer| now.saturating_duration_since(peer.seen) <= DECK_TTL);
        let changed = previous.is_some_and(|old| match old.token.zip(token) {
            Some((a, b)) => a != b,
            None => !old.model.is_empty() && !model.is_empty() && old.model != model,
        });
        // Late departure of the previous device must not kill its successor.
        if exit && (changed || previous.is_some_and(|peer| peer.closed)) {
            return;
        }
        let token = token.or_else(|| previous.filter(|_| !changed).and_then(|old| old.token));
        // Announcements can name a live source, never claim or renew a deck.
        for (i, deck) in self.decks.iter_mut().enumerate() {
            if deck.protocol != NetDeckProtocol::StageLinQ || self.deck_sources[i] != Some(ip) {
                continue;
            }
            if exit || changed {
                *deck = LiveDjDeck::empty(deck.deck_number);
                self.deck_seen[i] = None;
                self.deck_sources[i] = None;
                self.stage_metadata[i] = StageMetadata::default();
            } else {
                deck.model.clone_from(&model);
            }
        }
        let index = known.unwrap_or_else(|| {
            self.stage_devices
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.as_ref().map(|device| device.seen))
                .map_or(0, |(i, _)| i)
        });
        // Retain a short tombstone. Queued beats after EXIT cannot immediately
        // reopen a deck, but an explicit HOWDY always permits a new session.
        self.stage_devices[index] = Some(StageDevice {
            ip,
            model,
            token,
            seen: now,
            closed: exit,
        });
        #[cfg(any(feature = "gpui-ui", test))]
        self.stage_presence(exit, now);
    }

    #[cfg(test)]
    fn apply_stagelinq_event(&mut self, event: StageLinQPacket, src_ip: IpAddr) {
        self.apply_stage_frame(event, src_ip, None);
    }

    fn apply_stage_frame(
        &mut self,
        event: StageLinQPacket,
        src_ip: IpAddr,
        token: Option<[u8; 16]>,
    ) {
        self.stagelinq_packets = self.stagelinq_packets.saturating_add(1);
        match event {
            StageLinQPacket::Discovery {
                source_name,
                action,
                software_name,
                ..
            } => {
                self.stage_discovery(src_ip, source_name, software_name, token, &action);
                // Discovery handles presence itself. Only transport frames
                // should reach the desktop traffic indicator below.
                #[cfg(any(feature = "gpui-ui", test))]
                return;
            }
            StageLinQPacket::StateUpdate { deck, key, value } => {
                let Some(update) = StageUpdate::parse(&key, &value) else {
                    return;
                };
                let Some((d, meta)) = self.stage_deck_mut(deck, src_ip) else {
                    return;
                };
                let now = Instant::now();
                match update {
                    StageUpdate::Play(playing) => {
                        d.playing = playing;
                        #[cfg(any(feature = "gpui-ui", test))]
                        if !playing {
                            meta.beat = None;
                        }
                        if playing {
                            meta.unloaded = false;
                        }
                    }
                    StageUpdate::Bpm(bpm) => {
                        if d.track_bpm != bpm {
                            meta.bpm_changed = (d.track_bpm > 0.).then_some(now);
                        }
                        d.track_bpm = bpm;
                        d.effective_bpm = bpm;
                        if d.master || self.decks.iter().all(|x| !x.master) {
                            self.set_tempo_at(bpm, now);
                        }
                    }
                    StageUpdate::Volume(vol) => {
                        d.fader_volume = vol;
                        d.on_air = d.fader_volume > 0.01;
                    }
                    StageUpdate::Title(title) => meta.title(d, title, now),
                    StageUpdate::Artist(artist) => {
                        if d.track_artist != artist {
                            meta.artist_changed = (!d.track_artist.is_empty()).then_some(now);
                            d.track_artist = artist;
                        }
                    }
                }
            }
            StageLinQPacket::BeatInfo { deck, bpm, beat } => {
                if !valid_stage_beat(bpm, beat) {
                    return;
                }
                let Some((d, meta)) = self.stage_deck_mut(deck, src_ip) else {
                    return;
                };
                // An old BeatInfo still in the queue cannot repopulate an
                // explicitly unloaded deck. An initial beat-only feed is fine.
                if meta.unloaded {
                    return;
                }
                // BeatInfo reports the transport position, not a track change.
                if d.track_bpm != bpm {
                    meta.bpm_changed = None;
                }
                d.track_bpm = bpm;
                d.effective_bpm = bpm;
                d.beat_number = beat as u32;
                d.beat_in_bar = ((d.beat_number % 4) + 1) as u8;
                #[cfg(any(feature = "gpui-ui", test))]
                if d.playing {
                    meta.beat = Some(TransportBeat {
                        at: Instant::now(),
                        player: deck,
                        source_epoch: d.source_epoch,
                        track_id: d.track_id,
                        beat_in_bar: d.beat_in_bar,
                        phase: beat.fract(),
                    });
                }
                self.observe_beat(deck, bpm, beat.fract());
            }
        }
        #[cfg(any(feature = "gpui-ui", test))]
        self.traffic.stage.mark(self.stagelinq_packets);
    }

    #[cfg(test)]
    fn apply_osc_commands(&mut self, cmds: Vec<NetSyncCommand>) {
        self.apply_osc_packet((!cmds.is_empty()).then_some(cmds));
    }

    fn apply_osc_packet(&mut self, packet: Option<Vec<NetSyncCommand>>) {
        self.osc_packets = self.osc_packets.saturating_add(1);
        let Some(cmds) = packet.filter(|v| v.len() <= MAX_QUEUED.saturating_sub(self.commands.len()))
        else {
            self.osc_dropped = self.osc_dropped.saturating_add(1);
            return;
        };
        #[cfg(any(feature = "gpui-ui", test))]
        self.traffic.osc.mark(self.osc_packets);
        // A release-only packet is valid but occupies no control queue space.
        if !cmds.is_empty() {
            self.group_sizes.push(cmds.len() as u16);
            self.commands.extend(cmds);
        }
    }

    #[cfg(test)]
    fn apply_artnet(&mut self, frame: ArtNetDmxFrame) {
        self.apply_artnet_from(frame, IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    fn apply_artnet_from(&mut self, frame: ArtNetDmxFrame, source: IpAddr) {
        if !(2..=512).contains(&frame.channels_len) || !frame.channels_len.is_multiple_of(2)
            || frame.universe > 0x7fff
        {
            return;
        }
        self.artnet_packets = self.artnet_packets.saturating_add(1);
        self.dmx_events = self.dmx_events.saturating_add(1);
        #[cfg(any(feature = "gpui-ui", test))]
        self.traffic.dmx.mark(self.artnet_packets);
        self.artnet_universe = frame.universe;
        self.artnet_channels_len = frame.channels_len;
        let copy_len = frame.channels_len;
        self.artnet_dmx[..copy_len].copy_from_slice(&frame.dmx[..copy_len]);
        self.artnet_dmx[copy_len..].fill(0);
        if self.commands.len() >= MAX_QUEUED {
            self.dmx_overrun = true;
            return;
        }
        self.group_sizes.push(1);
        self.commands.push(NetSyncCommand::ArtNetDmx {
            universe: frame.universe,
            channels: frame.channels_len,
            sample: Arc::new(ArtNetSample { received: Instant::now(), source, frame }),
        });
    }

    fn stage_deck_mut(
        &mut self,
        number: u8,
        src_ip: IpAddr,
    ) -> Option<(&mut LiveDjDeck, &mut StageMetadata)> {
        let idx = usize::from(deck_number(number)? - 1);
        let now = Instant::now();
        // Discovery may only be sent once. Keep that identity while its
        // numbered packets are fresh, never while a closed peer drains.
        if let Some(peer) =
            self.stage_devices.iter_mut().flatten().find(|peer| {
                peer.ip == src_ip && now.saturating_duration_since(peer.seen) <= DECK_TTL
            })
        {
            if peer.closed {
                return None;
            }
            peer.seen = now;
        }
        self.deck_mut(number, src_ip, NetDeckProtocol::StageLinQ, String::new())?;
        Some((&mut self.decks[idx], &mut self.stage_metadata[idx]))
    }

    fn deck_mut(
        &mut self,
        number: u8,
        src_ip: IpAddr,
        protocol: NetDeckProtocol,
        model: String,
    ) -> Option<&mut LiveDjDeck> {
        let idx = usize::from(number).checked_sub(1)?;
        let now = Instant::now();
        // A stale master must not block the first beat from a different
        // player, even if the UI is between snapshots.
        self.expire_decks(now);
        let deck = self.decks.get_mut(idx)?;
        if self.deck_sources[idx] != Some(src_ip)
            || deck.protocol != protocol
            || (!model.is_empty() && !deck.model.is_empty() && deck.model != model)
        {
            *deck = LiveDjDeck::empty(number);
            self.last_source_epoch = self.last_source_epoch.wrapping_add(1).max(1);
            deck.source_epoch = self.last_source_epoch;
            self.stage_metadata[idx] = StageMetadata::default();
            self.prolink_status_seen[idx] = None;
            self.prolink_tempo_seen[idx] = None;
            deck.online = true;
            deck.protocol = protocol;
            deck.ip = Some(src_ip.to_string());
            self.deck_sources[idx] = Some(src_ip);
            if protocol == NetDeckProtocol::StageLinQ {
                deck.model = self.stage_devices.iter().flatten()
                    .find(|peer| {
                        peer.ip == src_ip && !peer.closed
                            && now.saturating_duration_since(peer.seen) <= DECK_TTL
                    })
                    .map_or_else(|| "Engine OS".to_owned(), |peer| peer.model.clone());
            }
        }
        if !model.is_empty() {
            deck.model = model;
        }
        self.deck_seen[idx] = Some(now);
        Some(deck)
    }

    fn expire_decks(&mut self, now: Instant) {
        for (i, deck) in self.decks.iter_mut().enumerate() {
            let stale = |t| now.saturating_duration_since(t) > DECK_TTL;
            if self.deck_seen[i].is_some_and(stale) {
                *deck = LiveDjDeck::empty(deck.deck_number);
                self.deck_seen[i] = None;
                self.deck_sources[i] = None;
                self.stage_metadata[i] = StageMetadata::default();
                self.prolink_status_seen[i] = None;
                self.prolink_tempo_seen[i] = None;
                continue;
            }
            if deck.protocol != NetDeckProtocol::ProDjLink {
                continue;
            }
            if self.prolink_status_seen[i].is_some_and(stale) {
                self.prolink_status_seen[i] = None;
                // Even with ongoing beats, recovery after a lost status
                // stream needs a fresh track baseline, just like a reconnect.
                self.last_source_epoch = self.last_source_epoch.wrapping_add(1).max(1);
                deck.source_epoch = self.last_source_epoch;
                deck.on_air = false;
                deck.playing = false;
                deck.master = false;
                deck.sync = false;
                deck.track_id = 0;
                deck.beat_number = 0;
                deck.remaining_ms = 0;
            }
            if self.prolink_tempo_seen[i].is_some_and(stale) {
                self.prolink_tempo_seen[i] = None;
                deck.track_bpm = 0.0;
                deck.effective_bpm = 0.0;
                deck.pitch_pct = 0.0;
                deck.beat_in_bar = 1;
            }
        }
    }
}

/// Real non-blocking background UDP listener hub for DJ link, OSC, and Art-Net.
pub struct RealNetSyncHub {
    #[cfg(any(feature = "gpui-ui", test))]
    dj_epoch: u64,
    dj_ip: Ipv4Addr,
    config: NetSyncPortConfig,
    state: Arc<Mutex<HubState>>,
    running: Arc<AtomicBool>,
    ports: BoundPortsStatus,
    thread: Option<JoinHandle<()>>,
}

impl RealNetSyncHub {
    /// Standard control ports only. DJ monitoring is opt-in on each run.
    pub fn start() -> Self {
        Self::start_routed(Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED)
    }

    /// Starts the UDP hub on ephemeral `127.0.0.1:0` ports (ideal for isolated integration tests).
    pub fn start_ephemeral() -> Self {
        Self::start_with_ports(NetSyncPortConfig {
            prolink_keepalive: 0,
            prolink_beat: 0,
            prolink_status: 0,
            stagelinq: 0,
            osc: 0,
            artnet: 0,
            loopback_only: true,
        })
    }

    /// Start every requested protocol for an explicit port fixture. App startup
    /// uses start_routed; capture tests deliberately exercise all six ports.
    pub fn start_with_ports(config: NetSyncPortConfig) -> Self {
        let ip = if config.loopback_only { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
        let mut hub = Self::bind_routes(config, ip, ip);
        hub.set_dj_enabled(true);
        hub
    }

    /// Bind OSC and Art-Net now. Remember the DJ route but leave it closed until
    /// the user asks for Link. A missing IP never falls back to a wildcard.
    pub fn start_routed(dj_ip: Ipv4Addr, control_ip: Ipv4Addr) -> Self {
        Self::bind_routes(NetSyncPortConfig::default(), dj_ip, control_ip)
    }

    fn bind_routes(config: NetSyncPortConfig, dj: Ipv4Addr, control: Ipv4Addr) -> Self {
        let control_ip = IpAddr::V4(control);
        let off = || PortBindStatus::Offline(String::new());
        let (sock_7000, st_7000) = bind_nonblocking_udp(control_ip, config.osc, false);
        let (sock_6454, st_6454) = bind_nonblocking_udp(control_ip, config.artnet, false);

        let ports = BoundPortsStatus {
            prolink_50000: off(),
            prolink_50001: off(),
            prolink_50002: off(),
            stagelinq_51337: off(),
            osc_7000: st_7000,
            artnet_6454: st_6454,
        };

        let mut initial = HubState::new(ports.clone());
        initial.master_bpm = 0.0;
        let state = Arc::new(Mutex::new(initial));
        let running = Arc::new(AtomicBool::new(true));

        let state_bg = Arc::clone(&state);
        let running_bg = Arc::clone(&running);

        let handle = thread::Builder::new()
            .name("voidcast-real-net-sync".to_string())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                while running_bg.load(Ordering::Relaxed) {
                    let mut got_any = link::drain(&state_bg, &mut buf);

                    if let Some(sock) = &sock_7000 {
                        got_any |= drain_socket(sock, &mut buf, |pkt, _src| {
                            let packet = decode_osc_packet(pkt);
                            if let Ok(mut guard) = state_bg.lock() {
                                guard.apply_osc_packet(packet);
                            }
                        });
                    }

                    if let Some(sock) = &sock_6454 {
                        got_any |= drain_socket(sock, &mut buf, |pkt, src| {
                            if pkt.starts_with(b"Art-Net\0\0\x97") {
                                let now = Instant::now();
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.art_timecode.receive(pkt, src.ip(), now);
                                }
                            } else if pkt.starts_with(b"Art-Net\0\0\x52") {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_sync(pkt, src.ip());
                                }
                            } else if pkt.starts_with(b"Art-Net\0\0\x20") {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.discovery.poll(pkt, src, Instant::now());
                                }
                            } else if let Some(frame) = parse_artnet_packet(pkt) {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_artnet_from(frame, src.ip());
                                }
                            }
                        });
                        if running_bg.load(Ordering::Relaxed) {
                            if let Ok(mut guard) = state_bg.lock() {
                                guard.discovery.reply_due(sock, Instant::now());
                            }
                        }
                    }

                    if !got_any {
                        // Allow an explicit rebind to release ports immediately.
                        thread::park_timeout(Duration::from_millis(4));
                    }
                }
            })
            .ok();

        let mut hub = Self {
            #[cfg(any(feature = "gpui-ui", test))]
            dj_epoch: 0,
            dj_ip: dj,
            config,
            state,
            running,
            ports,
            thread: handle,
        };
        if hub.thread.is_none() {
            hub.ports.osc_7000 = off();
            hub.ports.artnet_6454 = off();
            hub.state.lock().expect("net sync state mutex poisoned").ports = hub.ports.clone();
        }
        hub
    }

    /// Returns the honest socket bind status for every protocol port.
    pub fn ports_status(&self) -> &BoundPortsStatus {
        &self.ports
    }

    /// Drains queued commands and returns a current snapshot of live decks, BPM, and packet counts.
    pub fn poll_snapshot(&self) -> LiveNetSyncSnapshot {
        self.snapshot(true)
    }

    // Switching just the DJ route must not drain an OSC batch before the UI
    // has validated it, nor run one twice if a user taps Link between frames.
    pub(crate) fn snapshot(&self, take_commands: bool) -> LiveNetSyncSnapshot {
        let mut guard = self.state.lock().expect("net sync state mutex poisoned");
        let now = Instant::now();
        guard.expire_decks(now);
        // Casting a value just below 1.0 to f32 can round it up to 1.0.
        let phase = (guard.phase_at(now) as f32).fract();
        let (commands, group_sizes) = if take_commands {
            (std::mem::take(&mut guard.commands), std::mem::take(&mut guard.group_sizes))
        } else {
            (Vec::new(), Vec::new())
        };

        LiveNetSyncSnapshot {
            #[cfg(any(feature = "gpui-ui", test))]
            traffic: guard.traffic,
            prolink_packets: guard.prolink_packets,
            stagelinq_packets: guard.stagelinq_packets,
            osc_packets: guard.osc_packets,
            osc_dropped: guard.osc_dropped,
            artnet_packets: guard.artnet_packets,
            art_poll_replies: guard.discovery.sent,
            dmx_events: guard.dmx_events,
            ports: guard.ports.clone(),
            decks: guard.decks.clone(),
            master_bpm: guard.master_bpm,
            beat_phase: phase,
            #[cfg(any(feature = "gpui-ui", test))]
            master_beat: guard.fresh_master_beat(now),
            #[cfg(any(feature = "gpui-ui", test))]
            stage_beat: guard.sole_stage_beat(now),
            artnet_universe: guard.artnet_universe,
            artnet_channels_len: guard.artnet_channels_len,
            artnet_dmx: guard.artnet_dmx,
            art_timecode: guard.art_timecode.snapshot(),
            art_senders: guard.art_timecode.senders(),
            dmx_listener: guard.dmx_listener,
            dmx_overrun: take_commands && std::mem::take(&mut guard.dmx_overrun),
            commands,
            group_sizes,
            tempo_sink: Arc::downgrade(&self.state),
        }
    }

    /// Constructs and transmits real wire-format Pro DJ Link (`Qspt1WmJOL`), Denon StageLinQ
    /// (`airD` + `smaa`), Resolume OSC, and Art-Net DMX datagrams over `127.0.0.1` to the active
    /// bound local ports for live loopback verification and booth testing.
    pub fn send_loopback_demo_burst(&self) -> Result<usize, String> {
        let sender =
            UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("UDP bind error: {e}"))?;
        let mut sent_count = 0usize;

        if let Some(p) = self.ports.prolink_50000.bound_port() {
            let ka1 = build_prolink_keepalive_packet(1, "CDJ-3000", [127, 0, 0, 1]);
            let ka2 = build_prolink_keepalive_packet(2, "CDJ-3000", [127, 0, 0, 1]);
            if sender.send_to(&ka1, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                sent_count += 1;
            }
            if sender.send_to(&ka2, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                sent_count += 1;
            }
        }

        if let Some(p) = self.ports.prolink_50001.bound_port() {
            let beat = build_prolink_beat_packet(1, "CDJ-3000", 128.0, 0.0, 2);
            if sender.send_to(&beat, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                sent_count += 1;
            }
        }

        if let Some(p) = self.ports.prolink_50002.bound_port() {
            let status = build_prolink_status_packet(
                1,
                "CDJ-3000",
                true,
                true,
                true,
                true,
                4096,
                64,
                2,
                142_000,
                128.0,
                0.0,
            );
            if sender.send_to(&status, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                sent_count += 1;
            }
        }

        if let Some(p) = self.ports.stagelinq_51337.bound_port() {
            let disc = build_stagelinq_discovery_packet("SC6000-Booth", "Engine OS", "4.0.1", 51337);
            let bpm_state =
                build_stagelinq_statemap_packet("/Engine/Deck3/CurrentBPM", "130.5");
            let song_state =
                build_stagelinq_statemap_packet("/Engine/Deck3/Track/SongName", "Obsidian Pulse");
            let play_state = build_stagelinq_statemap_packet("/Engine/Deck3/Play", "true");
            for pkt in [disc, bpm_state, song_state, play_state] {
                if sender.send_to(&pkt, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                    sent_count += 1;
                }
            }
        }

        if let Some(p) = self.ports.osc_7000.bound_port() {
            let master = build_osc_float_packet("/composition/master", 0.92);
            let layer1 = build_osc_float_packet("/composition/layers/1/video/opacity", 0.75);
            let clip = build_osc_int_packet("/composition/layers/1/clips/2/connect", 1);
            for pkt in [master, layer1, clip] {
                if sender.send_to(&pkt, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                    sent_count += 1;
                }
            }
        }

        if let Some(p) = self.ports.artnet_6454.bound_port() {
            let mut dmx = [0u8; 512];
            dmx[0] = 255;
            dmx[1] = 128;
            let pkt = build_artnet_dmx_packet(1, 0, &dmx);
            if sender.send_to(&pkt, (Ipv4Addr::LOCALHOST, p)).is_ok() {
                sent_count += 1;
            }
        }

        Ok(sent_count)
    }
}

impl Drop for RealNetSyncHub {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

fn bind_nonblocking_udp(
    ip: IpAddr,
    port: u16,
    broadcast: bool,
) -> (Option<UdpSocket>, PortBindStatus) {
    match UdpSocket::bind(SocketAddr::new(ip, port)) {
        Ok(sock) => {
            let actual_port = sock.local_addr().map(|a| a.port()).unwrap_or(port);
            if let Err(err) = sock.set_nonblocking(true) {
                return (
                    None,
                    PortBindStatus::Offline(format!("nonblocking failed on {actual_port}: {err}")),
                );
            }
            if broadcast {
                let _ = sock.set_broadcast(true);
            }
            (Some(sock), PortBindStatus::Listening(actual_port))
        }
        Err(err) if err.kind() == ErrorKind::AddrInUse => (None, PortBindStatus::PortBusy(port)),
        Err(err) => (None, PortBindStatus::Offline(err.to_string())),
    }
}

fn drain_socket<F>(sock: &UdpSocket, buf: &mut [u8], mut on_packet: F) -> bool
where
    F: FnMut(&[u8], SocketAddr),
{
    let mut received_any = false;
    for _ in 0..64 {
        match sock.recv_from(buf) {
            Ok((len, src)) => {
                received_any = true;
                if len > 0 {
                    on_packet(&buf[..len], src);
                }
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => break,
            Err(_) => break,
        }
    }
    received_any
}

// ============================================================================
// Pioneer Pro DJ Link ("Qspt1WmJOL") Wire Parser & Builder
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub enum ProLinkPacket {
    KeepAlive {
        player: u8,
        model: String,
        ip: Option<Ipv4Addr>,
    },
    Beat {
        player: u8,
        model: String,
        track_bpm: f32,
        pitch_pct: f32,
        effective_bpm: f32,
        beat_in_bar: u8,
    },
    Status {
        player: u8,
        model: String,
        on_air: bool,
        master: bool,
        sync: bool,
        playing: bool,
        track_id: u32,
        beat_number: u32,
        beat_in_bar: u8,
        remaining_ms: u32,
        track_bpm: f32,
        pitch_pct: f32,
        effective_bpm: f32,
    },
}

fn deck_number(player: u8) -> Option<u8> {
    (1..=4).contains(&player).then_some(player)
}

fn valid_bpm(bpm: f32) -> bool {
    (10.0..=500.0).contains(&bpm)
}

fn valid_tempo(track: f32, effective: f32, pitch: f32) -> bool {
    valid_bpm(track) && valid_bpm(effective) && pitch.is_finite()
}

fn valid_status_tempo(track: f32, effective: f32, pitch: f32) -> bool {
    // An unloaded player can announce status without a measured tempo.
    (track == 0.0 && effective == 0.0 && pitch.is_finite()) || valid_tempo(track, effective, pitch)
}

fn valid_stage_beat(bpm: f32, beat: f32) -> bool {
    valid_bpm(bpm) && (0.0..u32::MAX as f32).contains(&beat)
}

/// Parses a Pioneer Pro DJ Link `"Qspt1WmJOL"` UDP packet (`0x06`, `0x28`, or `0x0a`).
pub fn parse_prolink_packet(data: &[u8]) -> Option<ProLinkPacket> {
    if data.len() < 12 || data.get(0..10)? != PROLINK_MAGIC {
        return None;
    }

    let pkt_type = *data.get(10)?;
    match pkt_type {
        // Keep-Alive announcement (UDP 50000)
        0x06 => {
            let model = read_cstr(data.get(0x0c..0x20)?);
            let player = deck_number(*data.get(0x24)?)?;
            let ip = data
                .get(0x2c..0x30)
                .map(|b| Ipv4Addr::new(b[0], b[1], b[2], b[3]));
            Some(ProLinkPacket::KeepAlive { player, model, ip })
        }
        // Beat packet (UDP 50001)
        0x28 => {
            let model = read_cstr(data.get(0x0b..0x1f)?);
            let player = deck_number(*data.get(0x21)?)?;
            let pitch_raw = u32::from_be_bytes(data.get(0x54..0x58)?.try_into().ok()?);
            let bpm_x100 = u16::from_be_bytes(data.get(0x5a..0x5c)?.try_into().ok()?);
            let beat_in_bar = *data.get(0x5c)?;

            let track_bpm = f32::from(bpm_x100) / 100.0;
            let pitch_ratio = if pitch_raw == 0 {
                1.0
            } else {
                pitch_raw as f32 / 1_048_576.0
            };
            let pitch_pct = (pitch_ratio - 1.0) * 100.0;
            let effective_bpm = track_bpm * pitch_ratio;

            if !valid_tempo(track_bpm, effective_bpm, pitch_pct) || !(1..=4).contains(&beat_in_bar) {
                return None;
            }
            Some(ProLinkPacket::Beat {
                player,
                model,
                track_bpm,
                pitch_pct,
                effective_bpm,
                beat_in_bar,
            })
        }
        // CDJ Status packet (UDP 50002)
        0x0a => {
            let model = read_cstr(data.get(0x0b..0x1f)?);
            let player = deck_number(*data.get(0x21)?)?;
            let track_id = u32::from_be_bytes(data.get(0x2c..0x30)?.try_into().ok()?);
            let flags = *data.get(0x89)?;
            let on_air = (flags & 0x08) != 0;
            let sync = (flags & 0x10) != 0;
            let master = (flags & 0x20) != 0;
            let playing = (flags & 0x40) != 0;

            let pitch_raw = u32::from_be_bytes(data.get(0x8c..0x90)?.try_into().ok()?);
            let bpm_x100 = u16::from_be_bytes(data.get(0x92..0x94)?.try_into().ok()?);
            let beat_number = u32::from_be_bytes(data.get(0xa0..0xa4)?.try_into().ok()?);
            let beat_in_bar = *data.get(0xa6)?;
            let remaining_ms = data
                .get(0xaa..0xae)
                .and_then(|s| s.try_into().ok())
                .map(u32::from_be_bytes)
                .unwrap_or(0);

            let track_bpm = f32::from(bpm_x100) / 100.0;
            let pitch_ratio = if pitch_raw == 0 {
                1.0
            } else {
                pitch_raw as f32 / 1_048_576.0
            };
            let pitch_pct = (pitch_ratio - 1.0) * 100.0;
            let effective_bpm = track_bpm * pitch_ratio;

            if !valid_status_tempo(track_bpm, effective_bpm, pitch_pct) {
                return None;
            }
            Some(ProLinkPacket::Status {
                player,
                model,
                on_air,
                master,
                sync,
                playing,
                track_id,
                beat_number,
                beat_in_bar,
                remaining_ms,
                track_bpm,
                pitch_pct,
                effective_bpm,
            })
        }
        _ => None,
    }
}

pub fn build_prolink_keepalive_packet(player: u8, model: &str, ip: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; 54];
    buf[0..10].copy_from_slice(PROLINK_MAGIC);
    buf[0x0a] = 0x06;
    write_cstr(&mut buf[0x0c..0x20], model);
    buf[0x24] = player;
    buf[0x2c..0x30].copy_from_slice(&ip);
    buf
}

pub fn build_prolink_beat_packet(
    player: u8,
    model: &str,
    track_bpm: f32,
    pitch_pct: f32,
    beat_in_bar: u8,
) -> Vec<u8> {
    let mut buf = vec![0u8; 96];
    buf[0..10].copy_from_slice(PROLINK_MAGIC);
    buf[0x0a] = 0x28;
    write_cstr(&mut buf[0x0b..0x1f], model);
    buf[0x21] = player;

    let pitch_ratio = 1.0 + (pitch_pct / 100.0);
    let pitch_raw = (pitch_ratio * 1_048_576.0).round().max(0.0) as u32;
    buf[0x54..0x58].copy_from_slice(&pitch_raw.to_be_bytes());
    let bpm_x100 = (track_bpm * 100.0).round().clamp(0.0, 65_535.0) as u16;
    buf[0x5a..0x5c].copy_from_slice(&bpm_x100.to_be_bytes());
    buf[0x5c] = beat_in_bar.clamp(1, 4);
    buf
}

#[allow(clippy::too_many_arguments)]
pub fn build_prolink_status_packet(
    player: u8,
    model: &str,
    on_air: bool,
    master: bool,
    sync: bool,
    playing: bool,
    track_id: u32,
    beat_number: u32,
    beat_in_bar: u8,
    remaining_ms: u32,
    track_bpm: f32,
    pitch_pct: f32,
) -> Vec<u8> {
    let mut buf = vec![0u8; 0xd4];
    buf[0..10].copy_from_slice(PROLINK_MAGIC);
    buf[0x0a] = 0x0a;
    write_cstr(&mut buf[0x0b..0x1f], model);
    buf[0x21] = player;
    buf[0x2c..0x30].copy_from_slice(&track_id.to_be_bytes());

    let mut flags = 0u8;
    if on_air {
        flags |= 0x08;
    }
    if sync {
        flags |= 0x10;
    }
    if master {
        flags |= 0x20;
    }
    if playing {
        flags |= 0x40;
    }
    buf[0x89] = flags;

    let pitch_ratio = 1.0 + (pitch_pct / 100.0);
    let pitch_raw = (pitch_ratio * 1_048_576.0).round().max(0.0) as u32;
    buf[0x8c..0x90].copy_from_slice(&pitch_raw.to_be_bytes());
    let bpm_x100 = (track_bpm * 100.0).round().clamp(0.0, 65_535.0) as u16;
    buf[0x92..0x94].copy_from_slice(&bpm_x100.to_be_bytes());
    buf[0xa0..0xa4].copy_from_slice(&beat_number.to_be_bytes());
    buf[0xa6] = beat_in_bar.clamp(1, 4);
    buf[0xaa..0xae].copy_from_slice(&remaining_ms.to_be_bytes());
    buf
}

// ============================================================================
// Denon Engine OS StageLinQ ("airD" + "smaa" + BeatInfo) Parser & Builder
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub enum StageLinQPacket {
    Discovery {
        source_name: String,
        action: String,
        software_name: String,
        software_version: String,
        port: u16,
    },
    StateUpdate {
        deck: u8,
        key: String,
        value: String,
    },
    BeatInfo {
        deck: u8,
        bpm: f32,
        beat: f32,
    },
}

// Used only to distinguish two discovery sessions on the same IP. Never
// expose this identifier in snapshots or interpret state/beat bytes as one.
fn discovery_token(data: &[u8]) -> Option<[u8; 16]> {
    let token: [u8; 16] = data
        .strip_prefix(STAGELINQ_DISCOVERY_MAGIC)?
        .get(..16)?
        .try_into()
        .ok()?;
    (token != [0; 16]).then_some(token)
}

/// Parses Denon StageLinQ `"airD"` discovery, `"smaa"` StateMap, and BeatInfo packets.
pub fn parse_stagelinq_packet(data: &[u8]) -> Option<StageLinQPacket> {
    if data.len() < 8 {
        return None;
    }

    if data.get(0..4)? == STAGELINQ_DISCOVERY_MAGIC {
        // 4 bytes magic + 16 bytes UUID token
        let mut cursor = 20usize;
        let source_name = read_utf16be_len_prefixed(data, &mut cursor)?;
        let action = read_utf16be_len_prefixed(data, &mut cursor)?;
        let software_name = read_utf16be_len_prefixed(data, &mut cursor)?;
        let software_version = read_utf16be_len_prefixed(data, &mut cursor)?;
        let port = u16::from_be_bytes(data.get(cursor..cursor.checked_add(2)?)?.try_into().ok()?);

        return Some(StageLinQPacket::Discovery {
            source_name,
            action,
            software_name,
            software_version,
            port,
        });
    }

    if data.get(0..4)? == STAGELINQ_STATEMAP_MAGIC {
        // Support both StageLinQ length-prefixed UTF-16BE StateMap frames and compact UTF-8 lines.
        if let Some((path, val)) = parse_stagelinq_utf16_state_payload(data) {
            if let Some((deck, key)) = parse_engine_deck_path(&path) {
                return Some(StageLinQPacket::StateUpdate {
                    deck,
                    key,
                    value: val,
                });
            }
        }
        if let Ok(text) = std::str::from_utf8(data.get(4..)?) {
            let trimmed = text.trim_matches('\0').trim();
            if let Some((path, val)) = trimmed.split_once('=') {
                if let Some((deck, key)) = parse_engine_deck_path(path.trim()) {
                    return Some(StageLinQPacket::StateUpdate {
                        deck,
                        key,
                        value: val.trim().to_string(),
                    });
                }
            }
        }
        return None;
    }

    if data.get(0..4)? == b"beat" && data.len() >= 24 {
        let deck = deck_number(*data.get(4)?)?;
        let bpm = f64::from_be_bytes(data.get(8..16)?.try_into().ok()?) as f32;
        let beat = f64::from_be_bytes(data.get(16..24)?.try_into().ok()?) as f32;
        return valid_stage_beat(bpm, beat).then_some(StageLinQPacket::BeatInfo { deck, bpm, beat });
    }

    None
}

fn parse_stagelinq_utf16_state_payload(data: &[u8]) -> Option<(String, String)> {
    // StateMap message IDs need not be zero. Legacy packets omit this field.
    let mut cursor = if data.get(8..10) == Some(&[0, b'/']) {
        4
    } else {
        8
    };
    let path = read_utf16be_len_prefixed(data, &mut cursor)?;
    let val = read_utf16be_len_prefixed(data, &mut cursor)?;
    Some((path, val))
}

fn parse_engine_deck_path(path: &str) -> Option<(u8, String)> {
    let rest = path.strip_prefix("/Engine/Deck")?;
    let deck_char = rest.chars().next()?;
    let deck = deck_number(deck_char.to_digit(10)? as u8)?;
    let key = rest.get(1..)?.strip_prefix('/')?;
    Some((deck, key.to_string()))
}

pub fn build_stagelinq_discovery_packet(
    source_name: &str,
    software_name: &str,
    software_version: &str,
    port: u16,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(128);
    buf.extend_from_slice(STAGELINQ_DISCOVERY_MAGIC);
    buf.extend_from_slice(&[0x56, 0x4f, 0x49, 0x44, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3]);
    write_utf16be_len_prefixed(&mut buf, source_name);
    write_utf16be_len_prefixed(&mut buf, "DISCOVERER_HOWDY_");
    write_utf16be_len_prefixed(&mut buf, software_name);
    write_utf16be_len_prefixed(&mut buf, software_version);
    buf.extend_from_slice(&port.to_be_bytes());
    buf
}

pub fn build_stagelinq_statemap_packet(path: &str, value: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(96);
    buf.extend_from_slice(STAGELINQ_STATEMAP_MAGIC);
    buf.extend_from_slice(&0u32.to_be_bytes());
    write_utf16be_len_prefixed(&mut buf, path);
    write_utf16be_len_prefixed(&mut buf, value);
    buf
}

// ============================================================================
// Resolume-Compatible Zero-Dep OSC Parser & Builder
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub enum OscArg {
    Float(f32),
    Int(i32),
    String(String),
    Bool(bool),
}

/// Parses an OSC 1.0 message or `#bundle` into Resolume-compatible [`NetSyncCommand`] items.
pub fn parse_osc_packet(data: &[u8]) -> Vec<NetSyncCommand> {
    decode_osc_packet(data).unwrap_or_default()
}

// The listener distinguishes malformed packets from valid column releases.
// Count all wire messages, including no-ops and nested bundle members.
fn decode_osc_packet(data: &[u8]) -> Option<Vec<NetSyncCommand>> {
    let mut cmds = Vec::new();
    let mut remaining = MAX_BUNDLE;
    parse_osc_recursive(data, &mut cmds, 0, &mut remaining)?;
    Some(cmds)
}

// Do not return a valid prefix when the rest of a bundle is incomplete.
// Only immediate timetags are supported; a future cue must not fire early.
fn parse_osc_recursive(
    data: &[u8],
    out: &mut Vec<NetSyncCommand>,
    depth: u8,
    remaining: &mut usize,
) -> Option<()> {
    if depth > 8 || !data.len().is_multiple_of(4) {
        return None;
    }
    if let Some(mut rest) = data.strip_prefix(b"#bundle\0") {
        let (tag, elements) = rest.split_at_checked(8)?;
        if u64::from_be_bytes(tag.try_into().ok()?) > 1 || elements.is_empty() {
            return None;
        }
        rest = elements;
        while !rest.is_empty() {
            let (len, body) = rest.split_at_checked(4)?;
            let size = u32::from_be_bytes(len.try_into().ok()?) as usize;
            let (element, tail) = body.split_at_checked(size)?;
            parse_osc_recursive(element, out, depth + 1, remaining)?;
            rest = tail;
        }
        return Some(());
    }
    *remaining = remaining.checked_sub(1)?;
    let (address, cursor) = read_osc_string(data, 0)?;
    let (tags, cursor) = read_osc_string(data, cursor)?;
    let bytes = data.get(cursor..)?;
    let arg = match tags {
        ",f" => OscArg::Float(f32::from_be_bytes(bytes.try_into().ok()?)),
        ",i" => OscArg::Int(i32::from_be_bytes(bytes.try_into().ok()?)),
        ",T" if bytes.is_empty() => OscArg::Bool(true),
        ",F" if bytes.is_empty() => OscArg::Bool(false),
        _ => return None,
    };
    map_resolume_osc_address(address, arg, out)
}

fn map_resolume_osc_address(
    address: &str,
    arg: OscArg,
    out: &mut Vec<NetSyncCommand>,
) -> Option<()> {
    let mut emit = |cmd| {
        out.push(cmd);
        Some(())
    };
    let val_f = match arg {
        OscArg::Float(v) => v,
        OscArg::Int(v) => v as f32,
        OscArg::Bool(b) => {
            if b {
                1.0
            } else {
                0.0
            }
        }
        _ => return None,
    };
    if !val_f.is_finite() { return None; }
    let valid_column = |index: usize| index < usize::from(crate::workspace::MAX_STAGE_COLUMNS);
    let valid_layer = |index: usize| crate::workspace::stage_layer(index).is_some();

    match address {
        "/composition/master" => {
            return emit(NetSyncCommand::SetMasterOpacity(val_f.clamp(0.0, 1.0)));
        }
        "/composition/crossfader" => {
            return emit(NetSyncCommand::SetCrossfader(val_f.clamp(0.0, 1.0)));
        }
        "/composition/tempocontroller/tempo" => {
            let bpm = if val_f <= 1.0 {
                20.0 + val_f.clamp(0.0, 1.0) * 480.0
            } else {
                val_f
            };
            return emit(NetSyncCommand::SetTempoBpm(bpm.clamp(20.0, 300.0)));
        }
        _ => {}
    }

    let mut parts = [""; 6];
    let mut n = 0;
    for part in address.strip_prefix('/')?.split('/') {
        if part.is_empty() {
            return None;
        }
        *parts.get_mut(n)? = part;
        n += 1;
    }
    match &parts[..n] {
        ["composition", "layers", layer_s, "video", "opacity"] => {
            let layer_one_based: usize = layer_s.parse().ok()?;
            let layer = layer_one_based.checked_sub(1).filter(|&l|valid_layer(l))?;
            emit(NetSyncCommand::SetLayerOpacity {
                layer,
                value: val_f.clamp(0.0, 1.0),
            })
        }
        ["composition", "layers", layer_s, "clips", clip_s, "connect"] => {
            let layer_one_based: usize = layer_s.parse().ok()?;
            let clip_one_based: usize = clip_s.parse().ok()?;
            emit(NetSyncCommand::TriggerClip {
                layer: layer_one_based.checked_sub(1).filter(|&l|valid_layer(l))?,
                col: clip_one_based.checked_sub(1).filter(|&c| valid_column(c))?,
                active: val_f > 0.0,
            })
        }
        ["composition", "columns", col_s, "connect"] => {
            let col_one_based: usize = col_s.parse().ok()?;
            let col = col_one_based.checked_sub(1).filter(|&c| valid_column(c))?;
            // Radio buttons can release the old column and press the next in
            // a single bundle. Validate the address even for a release.
            if val_f > 0.0 {
                emit(NetSyncCommand::TriggerColumn(col))
            } else if val_f == 0.0 {
                Some(())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn build_osc_float_packet(address: &str, value: f32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    write_osc_string(&mut buf, address);
    write_osc_string(&mut buf, ",f");
    buf.extend_from_slice(&value.to_be_bytes());
    buf
}

pub fn build_osc_int_packet(address: &str, value: i32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    write_osc_string(&mut buf, address);
    write_osc_string(&mut buf, ",i");
    buf.extend_from_slice(&value.to_be_bytes());
    buf
}

// ============================================================================
// Art-Net 4 DMX ("Art-Net\0" OpOutput 0x5000) Parser & Builder
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtNetDmxFrame {
    pub sequence: u8,
    pub physical: u8,
    pub universe: u16,
    pub channels_len: usize,
    pub dmx: [u8; 512],
}

/// Kept once per datagram, not once per polling tick. A press and release
/// can both arrive between renders, interleaved with other universes or OSC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtNetSample {
    pub received: Instant,
    pub source: IpAddr,
    pub frame: ArtNetDmxFrame,
}

impl ArtNetSample {
    pub(crate) fn channels(&self) -> &[u8] {
        &self.frame.dmx[..self.frame.channels_len.min(512)]
    }
}

/// Parses an Art-Net OpOutput (`0x5000`) UDP packet into universe + 512 DMX channels.
pub fn parse_artnet_packet(data: &[u8]) -> Option<ArtNetDmxFrame> {
    if data.len() < 18 || data.get(0..8)? != ARTNET_MAGIC {
        return None;
    }
    let opcode = u16::from_le_bytes(data.get(8..10)?.try_into().ok()?);
    let protocol = u16::from_be_bytes(data.get(10..12)?.try_into().ok()?);
    if opcode != 0x5000 || protocol < 14 {
        return None;
    }
    let sequence = *data.get(12)?;
    let physical = *data.get(13)?;
    let universe = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?);
    let length = usize::from(u16::from_be_bytes(data.get(16..18)?.try_into().ok()?));
    if universe > 0x7fff || !(2..=512).contains(&length) || length % 2 != 0
        || data.len() != 18 + length
    {
        return None;
    }
    let mut dmx = [0u8; 512];
    dmx[..length].copy_from_slice(data.get(18..18 + length)?);

    Some(ArtNetDmxFrame {
        sequence,
        physical,
        universe,
        channels_len: length,
        dmx,
    })
}

pub fn build_artnet_dmx_packet(sequence: u8, universe: u16, dmx: &[u8]) -> Vec<u8> {
    let used = dmx.len().min(512);
    let len = used.next_multiple_of(2);
    let mut buf = Vec::with_capacity(18 + len);
    buf.extend_from_slice(ARTNET_MAGIC);
    buf.extend_from_slice(&0x5000u16.to_le_bytes()); // OpOutput
    buf.extend_from_slice(&14u16.to_be_bytes()); // ProtVer 14
    buf.push(sequence);
    buf.push(0); // Physical
    buf.extend_from_slice(&universe.to_le_bytes());
    buf.extend_from_slice(&(len as u16).to_be_bytes());
    buf.extend_from_slice(&dmx[..used]);
    buf.resize(18 + len, 0);
    buf
}

// ============================================================================
// Wire Primitives
// ============================================================================

fn read_cstr(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

fn write_cstr(dst: &mut [u8], text: &str) {
    let bytes = text.as_bytes();
    let max_len = dst.len().saturating_sub(1);
    let n = bytes.len().min(max_len);
    dst[..n].copy_from_slice(&bytes[..n]);
    if dst.len() > n {
        dst[n] = 0;
    }
}

fn read_utf16be_len_prefixed(data: &[u8], cursor: &mut usize) -> Option<String> {
    let start = cursor.checked_add(4)?;
    let byte_len = u32::from_be_bytes(data.get(*cursor..start)?.try_into().ok()?) as usize;
    if !byte_len.is_multiple_of(2) {
        return None;
    }
    let end = start.checked_add(byte_len)?;
    let raw = data.get(start..end)?;
    let units = raw.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes);
    let mut text = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
    text.truncate(text.trim_end_matches('\0').len());
    *cursor = end;
    Some(text)
}

fn write_utf16be_len_prefixed(dst: &mut Vec<u8>, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let byte_len = (units.len() * 2) as u32;
    dst.extend_from_slice(&byte_len.to_be_bytes());
    for u in units {
        dst.extend_from_slice(&u.to_be_bytes());
    }
}

fn read_osc_string(data: &[u8], start: usize) -> Option<(&str, usize)> {
    let rest = data.get(start..)?;
    let n = rest.iter().position(|&b| b == 0)?;
    let size = (n + 4) & !3;
    if rest.get(n..size)?.iter().any(|&byte| byte != 0) {
        return None;
    }
    Some((std::str::from_utf8(&rest[..n]).ok()?, start + size))
}

fn write_osc_string(dst: &mut Vec<u8>, text: &str) {
    dst.extend_from_slice(text.as_bytes());
    dst.push(0);
    while !dst.len().is_multiple_of(4) {
        dst.push(0);
    }
}

fn parse_bool_like(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_state() -> HubState {
        HubState::new(LiveNetSyncSnapshot::offline().ports)
    }

    #[test]
    fn fixture_offline_snapshot_has_no_live_route_data_or_controls() {
        let mut snapshot = LiveNetSyncSnapshot::offline();
        let ports = &snapshot.ports;
        for port in [
            &ports.prolink_50000,
            &ports.prolink_50001,
            &ports.prolink_50002,
            &ports.stagelinq_51337,
            &ports.osc_7000,
            &ports.artnet_6454,
        ] {
            assert!(matches!(port, PortBindStatus::Offline(_)));
            assert_eq!(port.bound_port(), None);
        }
        assert_eq!(snapshot.decks, [1, 2, 3, 4].map(LiveDjDeck::empty));
        assert_eq!(
            [
                snapshot.prolink_packets,
                snapshot.stagelinq_packets,
                snapshot.osc_packets,
                snapshot.osc_dropped,
                snapshot.artnet_packets,
                snapshot.art_poll_replies,
            ],
            [0; 6]
        );
        assert_eq!((snapshot.master_bpm, snapshot.beat_phase), (0., 0.));
        assert_eq!((snapshot.artnet_universe, snapshot.artnet_channels_len), (0, 0));
        assert_eq!(snapshot.artnet_dmx, [0; 512]);
        assert!(snapshot.tempo_sink.upgrade().is_none());
        assert!(snapshot.commands.is_empty() && snapshot.group_sizes.is_empty());
        assert_eq!(snapshot.discard_controls(), 0);

        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.arena.bpm = 117.;
        ws.arena.pro_link.lock_to_master_bpm = true;
        assert_eq!(snapshot.apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.bpm, 117.);
    }

    fn fixture_hub() -> RealNetSyncHub {
        let state = fixture_state();
        RealNetSyncHub {
            dj_epoch: 0,
            dj_ip: Ipv4Addr::LOCALHOST,
            config: NetSyncPortConfig::default(),
            ports: state.ports.clone(),
            state: Arc::new(Mutex::new(state)),
            running: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    fn fixture_master_packet(player: u8) -> [u8; 0xd4] {
        let mut packet = [0; 0xd4];
        packet[..11].copy_from_slice(b"Qspt1WmJOL\x0a");
        packet[11..14].copy_from_slice(b"CDJ");
        packet[0x21] = player;
        packet[0x2f] = 42;
        packet[0x89] = 0x78;
        packet[0x92..0x94].copy_from_slice(&12600u16.to_be_bytes());
        packet[0xa6] = 3;
        packet
    }

    mod activity;
    mod dmx;
    mod stage;

    #[test]
    fn fixture_discovery_does_not_claim_a_slot_and_exit_is_source_scoped() {
        let mut state = fixture_state();
        let first = IpAddr::from([192, 0, 2, 1]);
        let second = IpAddr::from([192, 0, 2, 2]);
        let announce = |source: &str, action: &str| StageLinQPacket::Discovery {
            source_name: source.into(),
            action: action.into(),
            software_name: String::new(),
            software_version: String::new(),
            port: 51337,
        };
        state.apply_stagelinq_event(announce("A", "DISCOVERER_HOWDY_"), first);
        assert!(state.decks.iter().all(|d| !d.online));
        state.apply_prolink_event(parse_prolink_packet(&fixture_master_packet(1)).unwrap(), first);
        for deck in 2..=4 {
            let src = if deck == 4 { second } else { first };
            state.apply_stagelinq_event(StageLinQPacket::BeatInfo { deck, bpm: 111.0, beat: 2.5 }, src);
        }
        let prior = state.deck_seen;
        state.apply_stagelinq_event(announce("B", "DISCOVERER_HOWDY_"), second);
        state.apply_stagelinq_event(announce("C", "DISCOVERER_HOWDY_"), IpAddr::from([192, 0, 2, 3]));
        assert_eq!(state.decks.each_ref().map(|d| d.model.as_str()), ["CDJ", "A", "A", "B"]);
        assert_eq!(state.deck_seen, prior);
        state.apply_stagelinq_event(announce("A", "DISCOVERER_EXIT_"), first);
        assert_eq!(state.decks.each_ref().map(|d| d.online), [true, false, false, true]);
        assert_eq!(state.decks[1], LiveDjDeck::empty(2));
    }

    #[test]
    fn fixture_takeover_discards_track_and_tally_on_protocol_or_source_change() {
        let mut state = fixture_state();
        let first = IpAddr::from([192, 0, 2, 1]);
        let second = IpAddr::from([192, 0, 2, 2]);
        state.apply_prolink_event(parse_prolink_packet(&fixture_master_packet(4)).unwrap(), first);
        let master = state.decks[3].clone();
        for data in [&b"smaa/Engine/Deck4/CurrentBPM=NaN"[..], b"smaa/Engine/Deck4/Unknown=1"] {
            state.apply_stagelinq_event(parse_stagelinq_packet(data).unwrap(), second);
            assert_eq!(state.decks[3], master);
        }
        let title = parse_stagelinq_packet(b"smaa/Engine/Deck4/Track/SongName=Clip").unwrap();
        state.apply_stagelinq_event(title, first);
        let deck = &state.decks[3];
        assert_eq!(deck.track_title, "Clip");
        assert!(!deck.on_air && !deck.master && !deck.sync && !deck.playing);
        assert_eq!((deck.track_id, deck.track_bpm), (0, 0.0));
        state.apply_stagelinq_event(parse_stagelinq_packet(b"smaa/Engine/Deck4/Play=true").unwrap(), second);
        assert!(state.decks[3].track_title.is_empty());
        assert_eq!(state.decks[3].ip.as_deref(), Some("192.0.2.2"));
        assert!(state.decks[3].playing);
        state.expire_decks(Instant::now() + Duration::from_secs(7));
        assert_eq!(state.decks[3], LiveDjDeck::empty(4));
    }

    #[test]
    fn fixture_prolink_beats_and_presence_cannot_keep_stale_tally_or_song_alive() {
        let mut state = fixture_state();
        let src = IpAddr::from([192, 0, 2, 1]);
        let mut packet = fixture_master_packet(1);
        packet[0xa0..0xa4].copy_from_slice(&20u32.to_be_bytes());
        packet[0xaa..0xae].copy_from_slice(&6000u32.to_be_bytes());
        let status = parse_prolink_packet(&packet).unwrap();
        let beat = ProLinkPacket::Beat {
            player: 1, model: "CDJ".into(), track_bpm: 119.0, effective_bpm: 119.0,
            pitch_pct: 0.0, beat_in_bar: 4,
        };
        state.apply_prolink_event(status.clone(), src);
        assert_eq!(live_master(&state.decks), Some(126.0));
        assert_eq!((state.decks[0].track_id, state.decks[0].remaining_ms), (42, 6000));
        let stale = Instant::now() - DECK_TTL - Duration::from_millis(1);
        let initial_epoch = state.decks[0].source_epoch;
        state.prolink_status_seen[0] = Some(stale);
        state.prolink_tempo_seen[0] = Some(stale);
        state.apply_prolink_event(beat.clone(), src);
        let deck = &state.decks[0];
        let lost_epoch = deck.source_epoch;
        assert_ne!(lost_epoch, initial_epoch);
        assert!(deck.online && !deck.master && !deck.on_air && !deck.playing && !deck.sync);
        assert_eq!((deck.track_id, deck.beat_number, deck.remaining_ms), (0, 0, 0));
        assert_eq!((deck.effective_bpm, deck.beat_in_bar), (119.0, 4));
        assert_eq!(live_master(&state.decks), None);

        state.apply_prolink_event(beat.clone(), src);
        assert_eq!(state.decks[0].source_epoch, lost_epoch);
        // A keepalive carries no tempo of its own; keep only the device.
        state.prolink_tempo_seen[0] = Some(stale);
        state.apply_prolink_event(ProLinkPacket::KeepAlive {
            player: 1, model: "CDJ".into(), ip: None,
        }, src);
        assert!(state.decks[0].online);
        assert_eq!(state.decks[0].effective_bpm, 0.0);

        state.apply_prolink_event(status, src);
        assert!(state.decks[0].master && state.decks[0].on_air && state.decks[0].playing);
        packet[0x89] &= !0x40; // paused
        state.apply_prolink_event(parse_prolink_packet(&packet).unwrap(), src);
        state.apply_prolink_event(beat, src);
        assert!(!state.decks[0].playing);
        assert_eq!(live_master(&state.decks), Some(119.0));
    }

    #[test]
    fn fixture_only_the_master_can_move_tempo_or_beat_phase() {
        let mut state = fixture_state();
        let src = IpAddr::from([192, 0, 2, 1]);
        state.apply_prolink_event(parse_prolink_packet(&fixture_master_packet(1)).unwrap(), src);
        state.beat_phase = 0.25;
        let instant = state.last_beat_instant;
        let mut beat = [0; 24];
        beat[..5].copy_from_slice(b"beat\x02");
        beat[8..16].copy_from_slice(&97.0f64.to_be_bytes());
        beat[16..].copy_from_slice(&3.75f64.to_be_bytes());
        state.apply_stagelinq_event(parse_stagelinq_packet(&beat).unwrap(), src);
        assert_eq!((state.decks[1].beat_in_bar, state.decks[1].effective_bpm), (4, 97.0));
        assert_eq!((state.master_bpm, state.beat_phase, state.last_beat_instant), (126.0, 0.25, instant));
        state.apply_prolink_event(parse_prolink_packet(&fixture_master_packet(3)).unwrap(), src);
        assert_eq!(state.decks.each_ref().map(|d| d.master), [false, false, true, false]);
        let mut packet = [0; 96];
        packet[..11].copy_from_slice(b"Qspt1WmJOL\x28");
        packet[0x21] = 3;
        packet[0x5a..0x5c].copy_from_slice(&11900u16.to_be_bytes());
        packet[0x5c] = 4;
        state.apply_prolink_event(parse_prolink_packet(&packet).unwrap(), src);
        assert_eq!((state.master_bpm, state.beat_phase), (119.0, 0.0));
        assert_eq!(state.decks[2].beat_in_bar, 4);
    }

    #[test]
    fn metronome_requires_a_fresh_beat_from_a_playing_master() {
        let hub = fixture_hub();
        let src = IpAddr::from([192, 0, 2, 1]);
        let status = parse_prolink_packet(&fixture_master_packet(1)).unwrap();
        let beat = ProLinkPacket::Beat {
            player: 1, model: "CDJ".into(), track_bpm: 120., effective_bpm: 120.,
            pitch_pct: 0., beat_in_bar: 4,
        };
        let mut state = hub.state.lock().unwrap();
        state.apply_prolink_event(beat.clone(), src);
        state.apply_prolink_event(status.clone(), src);
        assert!(state.fresh_master_beat(Instant::now()).is_none());
        state.apply_prolink_event(beat.clone(), src);
        let observed = state.fresh_master_beat(Instant::now()).unwrap();
        assert_eq!((observed.player, observed.beat_in_bar, observed.phase), (1, 4, 0.));
        assert!(state.fresh_master_beat(observed.at + Duration::from_millis(1001)).is_none());
        state.observe_beat(2, 160., 0.25);
        state.set_tempo_at(140., Instant::now());
        drop(state);
        assert_eq!(hub.poll_snapshot().master_beat, Some(observed));

        let mut state = hub.state.lock().unwrap();
        let mut paused = status.clone();
        if let ProLinkPacket::Status { playing, .. } = &mut paused {
            *playing = false;
        }
        state.apply_prolink_event(paused, src);
        state.apply_prolink_event(beat.clone(), src);
        state.apply_prolink_event(status, src);
        assert!(state.fresh_master_beat(Instant::now()).is_none());
        state.apply_prolink_event(beat, src);
        state.decks[0].source_epoch += 1;
        assert!(state.fresh_master_beat(Instant::now()).is_none());
    }

    #[test]
    fn denon_only_offers_a_single_active_deck_with_fresh_transport() {
        let hub = fixture_hub();
        let src = IpAddr::from([192, 0, 2, 2]);
        let play = |deck, enabled: bool| StageLinQPacket::StateUpdate {
            deck, key: "Play".into(), value: enabled.to_string(),
        };
        let beat = StageLinQPacket::BeatInfo { deck: 1, bpm: 128., beat: 9.25 };
        let mut state = hub.state.lock().unwrap();
        state.apply_stagelinq_event(beat.clone(), src);
        assert!(state.sole_stage_beat(Instant::now()).is_none());
        state.apply_stagelinq_event(play(1, true), src);
        state.apply_stagelinq_event(beat.clone(), src);
        drop(state);
        let snapshot = hub.poll_snapshot();
        assert!(snapshot.master_beat.is_none());
        assert!(live_master(&snapshot.decks).is_none());
        let observed = snapshot.stage_beat.unwrap();
        assert_eq!((observed.player, observed.beat_in_bar, observed.phase), (1, 2, 0.25));
        let mut state = hub.state.lock().unwrap();
        assert!(state.sole_stage_beat(observed.at + Duration::from_secs(2)).is_none());
        state.apply_stagelinq_event(play(2, true), src);
        assert!(state.sole_stage_beat(Instant::now()).is_none());
        state.apply_stagelinq_event(play(2, false), src);
        state.apply_stagelinq_event(play(1, false), src);
        state.apply_stagelinq_event(play(1, true), src);
        assert!(state.sole_stage_beat(Instant::now()).is_none());
        state.apply_stagelinq_event(beat, src);
        state.apply_prolink_event(parse_prolink_packet(&fixture_master_packet(2)).unwrap(), src);
        assert!(state.sole_stage_beat(Instant::now()).is_none());
    }

    #[test]
    fn fixture_bad_deck_ids_and_tempo_never_drive_the_clock() {
        let mut state = fixture_state();
        let src = IpAddr::from([192, 0, 2, 1]);
        let instant = state.last_beat_instant;
        for player in [0, 5, 255] {
            assert!(parse_prolink_packet(&fixture_master_packet(player)).is_none());
            state.apply_stagelinq_event(StageLinQPacket::BeatInfo { deck: player, bpm: 144.0, beat: 1.5 }, src);
        }
        let mut packet = fixture_master_packet(1);
        packet[0x8c..0x90].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(parse_prolink_packet(&packet).is_none());
        packet[0x8c..0x90].fill(0);
        packet[0x92..0x94].fill(255);
        assert!(parse_prolink_packet(&packet).is_none());
        for (bpm, beat) in [(f64::INFINITY, 2.0), (501.0, 2.0), (120.0, f64::NAN), (132.0, -1.0)] {
            let mut bytes = [0; 24];
            bytes[..5].copy_from_slice(b"beat\x04");
            bytes[8..16].copy_from_slice(&bpm.to_be_bytes());
            bytes[16..24].copy_from_slice(&beat.to_be_bytes());
            assert!(parse_stagelinq_packet(&bytes).is_none());
        }
        assert!(state.decks.iter().all(|d| !d.online));
        assert_eq!((state.master_bpm, state.beat_phase, state.last_beat_instant), (128.0, 0.0, instant));
    }

    #[test]
    fn fixture_utf16_lengths_are_exact_and_state_ids_are_not_lengths() {
        for raw in [&b"\0\0\0\x01x"[..], b"\0\0\0\x02\xd8\0", b"\xff\xff\xff\xfe", b"\0\0\0\x04\0x"] {
            let mut cursor = 0;
            assert!(read_utf16be_len_prefixed(raw, &mut cursor).is_none());
            assert_eq!(cursor, 0);
        }
        let mut discovery = [0; 38];
        discovery[..4].copy_from_slice(b"airD");
        assert!(parse_stagelinq_packet(&discovery[..37]).is_none());
        let mut data = b"smaa\x01\x02\x03\x04".to_vec();
        let path = "/Engine/Deck4/Track/SongName";
        data.extend_from_slice(&((path.len() * 2) as u32).to_be_bytes());
        for c in path.bytes() {
            data.extend_from_slice(&[0, c]);
        }
        data.extend_from_slice(b"\0\0\0\x06\x66\xf2\xd8\x3c\xdf\xb5");
        let expected = StageLinQPacket::StateUpdate {
            deck: 4,
            key: "Track/SongName".into(),
            value: "曲🎵".into(),
        };
        assert_eq!(parse_stagelinq_packet(&data), Some(expected.clone()));
        data.drain(4..8);
        assert_eq!(parse_stagelinq_packet(&data), Some(expected));
        data.pop();
        assert!(parse_stagelinq_packet(&data).is_none());
    }

    #[test]
    fn fixture_dmx_short_frame_clears_the_old_tail_and_rejects_truncation() {
        let mut state = fixture_state();
        let mut data = b"Art-Net\0\0\x50\0\x0e\x01\0\x01\0\0\x04\x01\x02\x03\x04".to_vec();
        state.apply_artnet(parse_artnet_packet(&data).unwrap());
        data.truncate(20);
        assert!(parse_artnet_packet(&data).is_none());
        data[14] = 2;
        data[17] = 2;
        state.apply_artnet(parse_artnet_packet(&data).unwrap());
        assert_eq!((state.artnet_universe, state.artnet_channels_len), (2, 2));
        assert_eq!(&state.artnet_dmx[..2], &[1, 2]);
        assert!(state.artnet_dmx[2..].iter().all(|&v| v == 0));
        data[16..18].copy_from_slice(&513u16.to_be_bytes());
        data.resize(18 + 513, 255);
        assert!(parse_artnet_packet(&data).is_none());
    }

    #[test]
    fn parses_prolink_keepalive_beat_and_status_wire_packets() {
        let ka = build_prolink_keepalive_packet(1, "CDJ-3000", [10, 0, 0, 21]);
        assert_eq!(
            parse_prolink_packet(&ka),
            Some(ProLinkPacket::KeepAlive {
                player: 1,
                model: "CDJ-3000".into(),
                ip: Some(Ipv4Addr::new(10, 0, 0, 21)),
            })
        );

        let beat = build_prolink_beat_packet(2, "CDJ-3000", 128.0, 2.0, 3);
        match parse_prolink_packet(&beat).expect("valid beat packet") {
            ProLinkPacket::Beat {
                player,
                track_bpm,
                pitch_pct,
                effective_bpm,
                beat_in_bar,
                ..
            } => {
                assert_eq!(player, 2);
                assert!((track_bpm - 128.0).abs() < 0.01);
                assert!((pitch_pct - 2.0).abs() < 0.02);
                assert!((effective_bpm - 130.56).abs() < 0.05);
                assert_eq!(beat_in_bar, 3);
            }
            other => panic!("unexpected packet: {other:?}"),
        }

        let status = build_prolink_status_packet(
            1,
            "CDJ-3000",
            true,
            true,
            false,
            true,
            9988,
            120,
            4,
            95_000,
            126.0,
            0.0,
        );
        match parse_prolink_packet(&status).expect("valid status packet") {
            ProLinkPacket::Status {
                player,
                on_air,
                master,
                sync,
                playing,
                track_id,
                beat_number,
                beat_in_bar,
                remaining_ms,
                ..
            } => {
                assert_eq!(player, 1);
                assert!(on_air);
                assert!(master);
                assert!(!sync);
                assert!(playing);
                assert_eq!(track_id, 9988);
                assert_eq!(beat_number, 120);
                assert_eq!(beat_in_bar, 4);
                assert_eq!(remaining_ms, 95_000);
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn parses_stagelinq_discovery_and_statemap() {
        let disc = build_stagelinq_discovery_packet("SC6000", "Engine OS", "4.0.1", 51337);
        assert_eq!(
            parse_stagelinq_packet(&disc),
            Some(StageLinQPacket::Discovery {
                source_name: "SC6000".into(),
                action: "DISCOVERER_HOWDY_".into(),
                software_name: "Engine OS".into(),
                software_version: "4.0.1".into(),
                port: 51337,
            })
        );

        let state = build_stagelinq_statemap_packet("/Engine/Deck2/CurrentBPM", "132.25");
        assert_eq!(
            parse_stagelinq_packet(&state),
            Some(StageLinQPacket::StateUpdate {
                deck: 2,
                key: "CurrentBPM".into(),
                value: "132.25".into(),
            })
        );
    }

    #[test]
    fn parses_resolume_osc_and_artnet_dmx() {
        let osc = build_osc_float_packet("/composition/layers/1/video/opacity", 0.65);
        assert_eq!(
            parse_osc_packet(&osc),
            vec![NetSyncCommand::SetLayerOpacity {
                layer: 0,
                value: 0.65,
            }]
        );

        let clip_osc = build_osc_int_packet("/composition/layers/2/clips/4/connect", 1);
        assert_eq!(
            parse_osc_packet(&clip_osc),
            vec![NetSyncCommand::TriggerClip {
                layer: 1,
                col: 3,
                active: true,
            }]
        );

        let mut dmx = [0u8; 512];
        dmx[0] = 200;
        dmx[15] = 77;
        let artnet = build_artnet_dmx_packet(9, 3, &dmx);
        let parsed = parse_artnet_packet(&artnet).expect("valid art-net");
        assert_eq!(parsed.sequence, 9);
        assert_eq!(parsed.universe, 3);
        assert_eq!(parsed.channels_len, 512);
        assert_eq!(parsed.dmx[0], 200);
        assert_eq!(parsed.dmx[15], 77);
    }

    #[test]
    fn routed_listener_keeps_controller_online_when_dj_adapter_is_missing() {
        let cfg = NetSyncPortConfig {
            prolink_keepalive: 0, prolink_beat: 0, prolink_status: 0,
            stagelinq: 0, osc: 0, artnet: 0, loopback_only: false,
        };
        let missing = Ipv4Addr::new(203, 0, 113, 252);
        let mut control = RealNetSyncHub::bind_routes(cfg, missing, Ipv4Addr::LOCALHOST);
        assert!(!control.set_dj_enabled(true));
        assert!(!control.ports_status().prolink_50001.is_listening());
        assert!(!control.ports_status().stagelinq_51337.is_listening());
        assert!(control.ports_status().osc_7000.is_listening());
        assert!(control.ports_status().artnet_6454.is_listening());
        let mut dj = RealNetSyncHub::bind_routes(cfg, Ipv4Addr::LOCALHOST, missing);
        assert!(dj.set_dj_enabled(true));
        assert!(dj.ports_status().prolink_50001.is_listening());
        assert!(dj.ports_status().stagelinq_51337.is_listening());
        assert!(!dj.ports_status().osc_7000.is_listening());
        assert!(!dj.ports_status().artnet_6454.is_listening());
    }

    #[test]
    fn stale_decks_lose_tally_and_track_information_without_closing_ports() {
        let hub = RealNetSyncHub::start_ephemeral();
        let mut state = HubState::new(hub.ports_status().clone());
        let packet = ProLinkPacket::KeepAlive { player: 2, model: "CDJ".into(), ip: None };
        state.apply_prolink_event(packet, Ipv4Addr::LOCALHOST.into());
        assert!(state.decks[1].online);
        state.expire_decks(Instant::now() + Duration::from_secs(7));
        assert_eq!(state.decks[1], LiveDjDeck::empty(2));
        assert!(state.ports.prolink_50000.is_listening());
    }

    #[test]
    fn rejects_invalid_controls_before_they_can_change_program() {
        for addr in ["/composition/layers/5/clips/1/connect", "/composition/columns/65537/connect",
            "/composition/layers/0/video/opacity", "/composition/columns/61/connect"] {
            assert!(parse_osc_packet(&build_osc_int_packet(addr,1)).is_empty());
        }
        let mut master = build_osc_float_packet("/composition/master", f32::NAN);
        assert!(parse_osc_packet(&master).is_empty());
        master.pop();
        assert!(parse_osc_packet(&master).is_empty());
        let cmd = build_osc_int_packet("/composition/layers/4/clips/20/connect", 1);
        assert_eq!(parse_osc_packet(&cmd), vec![NetSyncCommand::TriggerClip {layer: 3, col: 19, active: true}]);
    }

    fn bundle(items: &[&[u8]]) -> Vec<u8> {
        let mut bytes = b"#bundle\0".to_vec();
        bytes.extend_from_slice(&1u64.to_be_bytes());
        for item in items {
            bytes.extend_from_slice(&(item.len() as u32).to_be_bytes());
            bytes.extend_from_slice(item);
        }
        bytes
    }

    #[test]
    fn osc_column_release_is_a_valid_noop_even_when_the_queue_is_full() {
        let mut state = fixture_state();
        let address = "/composition/columns/20/connect";
        let mut off = Vec::new();
        write_osc_string(&mut off, address);
        write_osc_string(&mut off, ",F");
        for packet in [
            off,
            build_osc_int_packet(address, 0),
            build_osc_float_packet(address, 0.0),
        ] {
            let decoded = decode_osc_packet(&packet);
            assert_eq!(decoded, Some(vec![]));
            state.apply_osc_packet(decoded);
        }
        assert!(state.commands.is_empty() && state.group_sizes.is_empty());
        state.commands.resize(MAX_QUEUED, NetSyncCommand::SetMasterOpacity(1.));
        state.apply_osc_packet(decode_osc_packet(&build_osc_int_packet(address, 0)));
        assert_eq!(state.commands.len(), MAX_QUEUED);
        assert!(state.group_sizes.is_empty());
        assert_eq!((state.osc_packets, state.osc_dropped), (4, 0));
    }

    #[test]
    fn osc_extra_deck_launches_revalidate_the_entire_group_against_the_open_show() {
        use crate::workspace::{StudioWorkspace, MAX_DECKS, MAX_STAGE_COLUMNS};

        let last = MAX_STAGE_COLUMNS - 1;
        let fade = build_osc_float_packet("/composition/master", 0.25);
        for addr in ["/composition/layers/4/clips/60/connect", "/composition/columns/60/connect"] {
            let hub = fixture_hub();
            let mut ws = StudioWorkspace::new();
            ws.arena.master_opacity = 0.9;
            ws.set_track_role(4, crate::smart_assist::TrackRole::Material).unwrap();
            let go = build_osc_int_packet(addr, 1);
            let packet = bundle(&[&fade, &go]);
            let cmds = parse_osc_packet(&packet);
            assert_eq!(cmds.len(), 2, "{addr}");
            hub.state.lock().unwrap().apply_osc_commands(cmds.clone());
            assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 1);
            assert_eq!(ws.arena.master_opacity, 0.9);

            for _ in ws.deck_count()..MAX_DECKS {
                ws.add_deck().unwrap();
            }
            ws.assign_slot_shader(4, last, 7, "Chrome").unwrap();
            hub.state.lock().unwrap().apply_osc_commands(cmds);
            assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 0, "{addr}");
            assert_eq!(ws.arena.master_opacity, 0.25);
            assert_eq!(ws.running_slot(4).unwrap().column, last, "{addr}");
        }
    }

    #[test]
    fn osc_column_release_keeps_the_new_go_and_fader_in_one_group() {
        use NetSyncCommand::*;
        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.commit_preflighted_column(0).unwrap();
        let release = build_osc_int_packet("/composition/columns/1/connect", 0);
        let press = build_osc_int_packet("/composition/columns/2/connect", 1);
        let fade = build_osc_float_packet("/composition/master", 0.75);
        let packet = bundle(&[&release, &bundle(&[&press, &fade])]);
        assert_eq!(parse_osc_packet(&packet), vec![TriggerColumn(1), SetMasterOpacity(0.75)]);
        hub.state.lock().unwrap().apply_osc_packet(decode_osc_packet(&packet));
        let snap = hub.poll_snapshot();
        assert_eq!((snap.osc_packets, snap.osc_dropped), (1, 0));
        assert_eq!(snap.group_sizes, vec![2]);
        assert_eq!(snap.apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.master_opacity, 0.75);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
    }

    #[test]
    fn osc_invalid_release_still_rejects_the_entire_group_and_respects_the_limit() {
        let mut state = fixture_state();
        let press = build_osc_int_packet("/composition/columns/2/connect", 1);
        for release in [
            build_osc_int_packet("/composition/columns/0/connect", 0),
            build_osc_int_packet("/composition/columns/61/connect", 0),
            build_osc_int_packet("/composition/columns/1/connect", -1),
            build_osc_float_packet("/composition/columns/1/connect", f32::NAN),
        ] {
            let packet = bundle(&[&press, &release]);
            assert_eq!(decode_osc_packet(&packet), None);
            state.apply_osc_packet(decode_osc_packet(&packet));
        }
        assert_eq!((state.osc_packets, state.osc_dropped), (4, 4));
        assert!(state.commands.is_empty() && state.group_sizes.is_empty());
        let release = build_osc_int_packet("/composition/columns/1/connect", 0);
        let mut items = vec![release.as_slice(); MAX_BUNDLE - 1];
        items.push(&press);
        assert_eq!(parse_osc_packet(&bundle(&items)), vec![NetSyncCommand::TriggerColumn(1)]);
        items.push(&release);
        assert_eq!(decode_osc_packet(&bundle(&items)), None);
    }

    #[test]
    fn fixture_discard_controls_counts_osc_packets_without_replaying_or_losing_dmx() {
        use NetSyncCommand::*;
        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        let before = (ws.arena.bpm, ws.arena.master_opacity, ws.arena.crossfader);
        {
            let mut state = hub.state.lock().unwrap();
            state.apply_osc_commands(vec![SetTempoBpm(93.), SetMasterOpacity(0.17)]);
            let dmx = build_artnet_dmx_packet(2, 4, &[42, 87]);
            state.apply_artnet(parse_artnet_packet(&dmx).unwrap());
            state.apply_osc_commands(vec![SetCrossfader(0.32)]);
        }
        let mut snap = hub.poll_snapshot();
        assert_eq!(snap.discard_controls(), 2);
        assert!(snap.commands.is_empty() && snap.group_sizes.is_empty());
        assert_eq!(snap.discard_controls(), 0);
        assert_eq!((snap.artnet_universe, &snap.artnet_dmx[..2]), (4, &[42, 87][..]));
        assert_eq!(snap.apply_controls(&mut ws), 0);
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 0);
        assert_eq!((ws.arena.bpm, ws.arena.master_opacity, ws.arena.crossfader), before);
    }

    #[test]
    fn fixture_rejected_tempo_bundle_preserves_clock_and_independent_fade() {
        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.arena.bpm = 123.0;
        ws.arena.master_opacity = 0.8;
        let tempo = build_osc_float_packet("/composition/tempocontroller/tempo", 84.0);
        let blank = build_osc_int_packet("/composition/layers/4/clips/20/connect", 1);
        let dim = build_osc_float_packet("/composition/master", 0.1);
        let fade = build_osc_float_packet("/composition/crossfader", 0.7);
        let packet = bundle(&[&tempo, &dim, &blank]);
        let before = {
            let mut state = hub.state.lock().unwrap();
            let clock = (state.master_bpm, state.beat_phase, state.last_beat_instant);
            state.apply_osc_commands(parse_osc_packet(&packet));
            state.apply_osc_commands(parse_osc_packet(&fade));
            clock
        };
        let snap = hub.poll_snapshot();
        assert_eq!(snap.master_bpm, before.0);
        assert_eq!(snap.apply_controls(&mut ws), 1);
        assert_eq!(ws.arena.bpm, 123.0);
        assert_eq!(ws.arena.master_opacity, 0.8);
        assert_eq!(ws.arena.crossfader, 0.7);
        {
            let state = hub.state.lock().unwrap();
            assert_eq!((state.master_bpm, state.beat_phase, state.last_beat_instant), before);
        }

        // An independently accepted tempo before the bad packet must still commit.
        let valid = build_osc_float_packet("/composition/tempocontroller/tempo", 96.0);
        {
            let mut state = hub.state.lock().unwrap();
            state.apply_osc_commands(parse_osc_packet(&valid));
            state.apply_osc_commands(parse_osc_packet(&packet));
        }
        let snap = hub.poll_snapshot();
        assert_eq!(snap.master_bpm, before.0);
        assert_eq!(snap.apply_controls(&mut ws), 1);
        assert_eq!(ws.arena.bpm, 96.0);
        assert_eq!(hub.poll_snapshot().master_bpm, 96.0);

        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        ws.assign_slot_shader(4, 19, 7, "Chrome").unwrap();
        hub.state.lock().unwrap().apply_osc_commands(parse_osc_packet(&packet));
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.bpm, 84.0);
        assert_eq!(hub.poll_snapshot().master_bpm, 84.0);
        assert_eq!(ws.arena.selected_clip, Some((4, 19)));
    }

    #[test]
    fn fixture_late_pad_failure_rejects_scene_faders_and_clock_as_a_unit() {
        use crate::{smart_assist::TrackRole, workspace::StudioWorkspace};

        let hub = fixture_hub();
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(3, 19, 7, "Chrome").unwrap();
        ws.trigger_clip_live(1, 0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let selection = ws.arena.selected_clip;
        let current_column = ws.arena.active_column;
        let before = (ws.arena.bpm, ws.arena.master_opacity, ws.clip_matrix.layer_opacity[3]);
        let clock = hub.poll_snapshot().master_bpm;
        let packet = bundle(&[
            &build_osc_float_packet("/composition/master", 0.25),
            &build_osc_float_packet("/composition/tempocontroller/tempo", 97.0),
            &build_osc_float_packet("/composition/layers/3/video/opacity", 0.2),
            &build_osc_int_packet("/composition/columns/2/connect", 1),
            &build_osc_int_packet("/composition/layers/3/clips/20/connect", 1),
        ]);
        let queue = || {
            hub.state.lock().unwrap().apply_osc_commands(parse_osc_packet(&packet));
            hub.poll_snapshot()
        };
        let reject = |snap: LiveNetSyncSnapshot, ws: &mut StudioWorkspace| {
            assert_eq!(snap.apply_controls(ws), 1);
            assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
            assert_eq!(ws.arena.active_column, current_column);
            assert_eq!(ws.arena.selected_clip, selection);
            assert_eq!((ws.arena.bpm, ws.arena.master_opacity, ws.clip_matrix.layer_opacity[3]), before);
            assert_eq!(hub.poll_snapshot().master_bpm, clock);
        };

        // The pad can change *after* network receipt. OSC layer 3 maps to
        // model layer 3, not the hidden compatibility bus at index 2.
        let snap = queue();
        ws.set_track_role(3, TrackRole::Effect).unwrap();
        reject(snap, &mut ws);
        ws.set_track_role(3, TrackRole::Material).unwrap();
        ws.clip_matrix.slot_mut(3, 19).unwrap().offline_path = Some("offline.mov".into());
        reject(queue(), &mut ws);
        let slot = ws.clip_matrix.slot_mut(3, 19).unwrap();
        slot.offline_path = None;
        let id = slot.id;
        slot.id = 0;
        reject(queue(), &mut ws);
        ws.clip_matrix.slot_mut(3, 19).unwrap().id = id;

        assert_eq!(queue().apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.selected_clip, Some((3, 19)));
        assert!(ws.clip_matrix.slot(3, 19).unwrap().active);
        assert_eq!((ws.arena.bpm, ws.arena.master_opacity, ws.clip_matrix.layer_opacity[3]),
                   (97.0, 0.25, 0.2));
    }

    fn decoder_fixture() -> crate::workspace::StudioWorkspace {
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.set_track_role(3, crate::smart_assist::TrackRole::Overlay).unwrap();
        ws.assign_slot_shader(0, 8, 1, "Background").unwrap();
        ws.place_slot_media(3, 8, "bad.mov".into(), "Bad".into(), "MOV".into(), (0, 0)).unwrap();
        ws
    }

    #[test]
    fn osc_failed_file_rejects_only_the_affected_packets_before_any_commit() {
        use NetSyncCommand::*;
        let hub = fixture_hub();
        let mut ws = decoder_fixture();
        ws.assign_slot_shader(3, 7, 2, "Current overlay").unwrap();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.trigger_clip_live(3, 7).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.start_take_timed(Default::default(), 1.);
        assert!(ws.arena.take_active);
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let faders = (ws.arena.master_opacity, ws.arena.crossfader);
        let mut state = hub.state.lock().unwrap();
        // OSC row 2 maps to model layer 3, not the reserved model layer 2.
        state.apply_osc_commands(vec![
            SetMasterOpacity(0.25),
            TriggerClip { layer: 0, col: 8, active: true },
            TriggerClip { layer: 2, col: 8, active: true },
        ]);
        state.apply_osc_commands(vec![SetCrossfader(0.7), TriggerColumn(8)]);
        state.apply_osc_commands(vec![
            TriggerClip { layer: 2, col: 8, active: false },
            SetLayerOpacity { layer: 1, value: 0.5 },
        ]);
        drop(state);

        let snap = hub.poll_snapshot();
        let rejected = snap.apply_controls_with_media(&mut ws, true, Default::default(), |k| k == (3, 8));
        assert_eq!(rejected, 2);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        assert_eq!((ws.arena.master_opacity, ws.arena.crossfader), faders);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert!(ws.arena.take_active);
        assert_eq!(ws.arena.take_target, Some((0, 1)));
        assert_eq!(ws.clip_matrix.layer_opacity[1], 0.5);
    }

    #[test]
    fn osc_failed_file_guard_distinguishes_preview_park_warm_retry_and_eject() {
        use crate::smart_assist::TrackRole;
        use NetSyncCommand::*;
        let hub = fixture_hub();
        let mut ws = decoder_fixture();
        let failed = |k: (u16, u16)| k == (3, 8);
        ws.select_clip_for_preview(3, 8).unwrap();
        assert!(ws.failed_launch(3, 8, failed));
        assert!(ws.failed_column(8, failed));
        assert!(!ws.failed_launch(0, 8, |_| panic!("generator is not a file")));

        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        assert!(!ws.failed_launch(3, 8, |_| panic!("parked")));
        assert!(!ws.failed_column(8, |_| panic!("parked")));
        ws.set_track_role(3, TrackRole::Overlay).unwrap();

        // A warm replacement masks an old error: GO should play both layers.
        hub.state.lock().unwrap().apply_osc_commands(vec![TriggerColumn(8)]);
        assert_eq!(hub.poll_snapshot().apply_controls_with_media(&mut ws, true, Default::default(), |_| false), 0);
        assert_eq!(ws.running_slot(0).unwrap().column, 8);
        let slot = ws.running_slot(3).unwrap();
        assert_eq!(slot.column, 8);
        let generation = slot.transport.generation;
        assert!(!ws.failed_column(8, failed));

        let retry = || {
            hub.state.lock().unwrap().apply_osc_commands(vec![
                TriggerClip { layer: 2, col: 8, active: true },
            ]);
            hub.poll_snapshot()
        };
        assert_eq!(retry().apply_controls_with_media(&mut ws, true, Default::default(), failed), 0);
        assert_ne!(ws.running_slot(3).unwrap().transport.generation, generation);
        ws.eject_arena_layer(3);
        assert!(ws.failed_column(8, failed));
        assert_eq!(retry().apply_controls_with_media(&mut ws, false, Default::default(), failed), 1);
        assert!(ws.running_slot(3).is_none());
    }

    #[test]
    fn fixture_column_uses_local_skip_rules_but_direct_incompatible_pad_rejects_packet() {
        use crate::{smart_assist::TrackRole, workspace::StudioWorkspace};

        let hub = fixture_hub();
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(4, TrackRole::Audio).unwrap(); // old starter FX remains in place
        let go = build_osc_int_packet("/composition/columns/1/connect", 1);
        let dim = build_osc_float_packet("/composition/master", 0.3);
        let hit = build_osc_int_packet("/composition/layers/4/clips/1/connect", 1);
        let mut state = hub.state.lock().unwrap();
        state.apply_osc_commands(parse_osc_packet(&go));
        state.apply_osc_commands(parse_osc_packet(&bundle(&[&dim, &hit])));
        drop(state);

        let before = ws.arena.master_opacity;
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 1);
        assert_eq!(ws.arena.active_column, Some(0));
        assert!(ws.clip_matrix.slot(0, 0).unwrap().active);
        assert!(!ws.clip_matrix.slot(4, 0).unwrap().active);
        assert_eq!(ws.arena.master_opacity, before);
    }

    #[test]
    fn fixture_manual_pads_are_skipped_by_columns_and_rejected_as_remote_hits() {
        use crate::lyrics::{parse_lrc, LyricVisual};
        use crate::smart_assist::TrackRole;

        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.assign_slot_shader(0, 12, 7, "Chrome").unwrap();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        let lyrics = LyricVisual::new(parse_lrc("[00:00]One\n[00:01]Two").unwrap());
        ws.assign_slot_lyrics(3, 12, lyrics, "Test").unwrap();
        ws.set_track_role(4, TrackRole::Audio).unwrap();
        let source = serde_json::from_value(serde_json::json!({
            "backend": "direct_show", "device": "USB", "sample_rate_hz": 48000, "buffer_ms": 100
        })).unwrap();
        ws.assign_slot_audio(4, 12, source).unwrap();

        let before = ws.arena.master_opacity;
        let mut state = hub.state.lock().unwrap();
        state.apply_osc_commands(vec![NetSyncCommand::TriggerColumn(12)]);
        for layer in [2, 3] {
            state.apply_osc_commands(vec![
                NetSyncCommand::SetMasterOpacity(0.1),
                NetSyncCommand::TriggerClip { layer, col: 12, active: true },
            ]);
        }
        drop(state);
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 2);
        assert_eq!(ws.arena.master_opacity, before);
        assert_eq!(ws.arena.active_column, Some(12));
        assert!(ws.clip_matrix.slot(0, 12).unwrap().active);
        assert!(!ws.clip_matrix.slot(3, 12).unwrap().active);
        assert!(!ws.clip_matrix.slot(4, 12).unwrap().active);
    }

    #[test]
    fn visible_column_rehearses_osc_faders_in_order_and_rejects_the_entire_group() {
        use crate::workspace::{CrossfaderBus, StudioWorkspace};
        use NetSyncCommand::*;
        let apply = |ws: &mut StudioWorkspace, commands: Vec<NetSyncCommand>, external: bool| {
            let mut snap = LiveNetSyncSnapshot::offline();
            snap.group_sizes = vec![commands.len() as u16];
            snap.commands = commands;
            snap.apply_controls_guarded(ws, external)
        };
        for locked in [false, true] {
            let mut ws = StudioWorkspace::new();
            ws.assign_slot_shader(0, 18, 1, "Base").unwrap();
            ws.assign_slot_shader(3, 19, 2, "Next").unwrap();
            ws.arena.layer_strips[0].bus = CrossfaderBus::None;
            ws.arena.layer_strips[3].bus = CrossfaderBus::B;
            ws.trigger_arena_column(18).unwrap();
            if locked { ws.enter_on_air().unwrap(); }
            let initial = ws.clip_matrix.active_slot_per_layer.clone();
            let old_bpm = ws.arena.bpm;
            for mut actions in [
                vec![SetCrossfader(0.), TriggerColumn(19)],
                vec![TriggerColumn(19), SetCrossfader(0.)],
                vec![SetLayerOpacity { layer: 2, value: 0. }, TriggerColumn(19)],
                vec![TriggerColumn(19), SetLayerOpacity { layer: 2, value: 0. }],
            ] {
                actions.insert(0, SetTempoBpm(97.));
                assert_eq!(apply(&mut ws, actions, !locked), 1);
                assert_eq!(ws.clip_matrix.active_slot_per_layer, initial);
                assert_eq!(ws.arena.bpm, old_bpm);
                assert_eq!(ws.arena.crossfader, 0.5);
                assert_eq!(ws.clip_matrix.layer_opacity[3], 1.);
            }
            ws.arena.crossfader = 0.;
            assert_eq!(apply(&mut ws, vec![SetCrossfader(0.5), TriggerColumn(19)], !locked), 0);
            assert_eq!(ws.current_scene_column(), Some(19));
            // A deliberate fader-only fade is not a column launch.
            assert_eq!(apply(&mut ws, vec![SetLayerOpacity { layer: 2, value: 0. }], !locked), 0);
            assert_eq!(ws.clip_matrix.layer_opacity[3], 0.);
        }
    }

    #[test]
    fn opacity_osc_accounts_for_uploaded_capture_and_its_fader() {
        use crate::workspace::{CrossfaderBus, PictureSignals, StudioWorkspace};
        use NetSyncCommand::*;
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 18, 1, "Base").unwrap();
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        ws.arena.layer_strips[3].bus = CrossfaderBus::None;
        ws.trigger_arena_column(18).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.arena.clip_opacity = 0.;
        let signals = PictureSignals::observe(&ws, Some(3), [true, false, true, false]);
        let mut snap = LiveNetSyncSnapshot::offline();
        snap.group_sizes = vec![2];
        snap.commands = vec![
            TriggerClip { layer: 0, col: 1, active: true },
            SetLayerOpacity { layer: 2, value: 0. },
        ];
        assert_eq!(snap.apply_controls_with(&mut ws, true, signals), 1);
        assert_eq!(ws.running_slot(0).unwrap().column, 18);
        assert_eq!(ws.clip_matrix.layer_opacity[3], 1.);
        snap.commands.pop();
        snap.group_sizes = vec![1];
        assert_eq!(snap.apply_controls_with(&mut ws, true, signals), 0);
        assert_eq!(ws.running_slot(0).unwrap().column, 1);
    }

    #[test]
    fn capture_fallback_osc_uses_final_packet_route_and_preserves_standalone_faders() {
        use crate::workspace::{CrossfaderBus, PictureSignals, StudioWorkspace};
        use NetSyncCommand::*;
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_shader(0, 18, 1, "Base").unwrap();
        ws.assign_slot_shader(3, 19, 2, "Next").unwrap();
        ws.arena.layer_strips[0].bus = CrossfaderBus::None;
        ws.arena.layer_strips[3].bus = CrossfaderBus::None;
        ws.trigger_arena_column(18).unwrap();
        let signals = PictureSignals::observe(&ws, Some(0), [true; 4]);
        let mut snap = LiveNetSyncSnapshot::offline();
        snap.commands = vec![SetLayerOpacity { layer: 2, value: 0. }, TriggerColumn(19)];
        snap.group_sizes = vec![2];
        assert_eq!(snap.apply_controls_with(&mut ws, true, signals), 1);
        assert_eq!(ws.running_slot(0).unwrap().column, 18);
        assert!(ws.running_slot(3).is_none());
        assert_eq!(ws.clip_matrix.layer_opacity[3], 1.);

        let mut offline = ws.clone();
        assert_eq!(snap.apply_controls_with(&mut offline, false, signals), 0);
        assert!(offline.running_slot(0).is_none());
        assert_eq!(offline.clip_matrix.layer_opacity[3], 0.);

        // A later fader in this same packet supplies the replacement picture.
        snap.commands.push(SetLayerOpacity { layer: 2, value: 0.75 });
        snap.group_sizes = vec![3];
        assert_eq!(snap.apply_controls_with(&mut ws, true, signals), 0);
        assert!(ws.running_slot(0).is_none());
        assert_eq!(ws.running_slot(3).unwrap().column, 19);
        assert_eq!(ws.clip_matrix.layer_opacity[3], 0.75);
        snap.commands.truncate(1);
        snap.group_sizes = vec![1];
        assert_eq!(snap.apply_controls_with(&mut ws, true, signals), 0);
        assert_eq!(ws.clip_matrix.layer_opacity[3], 0.);
    }

    #[test]
    fn opacity_zero_osc_checks_packet_result_not_each_intermediate_pad() {
        use crate::workspace::{CrossfaderBus, StudioWorkspace};
        use NetSyncCommand::*;
        let hit = |layer, col| TriggerClip { layer, col, active: true };
        for locked in [false, true] {
            let apply = |ws: &mut StudioWorkspace, commands: Vec<NetSyncCommand>| {
                let mut snap = LiveNetSyncSnapshot::offline();
                snap.group_sizes = vec![commands.len() as u16];
                snap.commands = commands;
                snap.apply_controls_guarded(ws, !locked)
            };
            let mut ws = StudioWorkspace::new();
            ws.assign_slot_shader(0, 18, 1, "Base").unwrap();
            ws.assign_slot_shader(3, 19, 2, "Next").unwrap();
            ws.arena.layer_strips[0].bus = CrossfaderBus::None;
            ws.arena.layer_strips[3].bus = CrossfaderBus::None;
            ws.trigger_arena_column(18).unwrap();
            ws.select_clip_for_preview(0, 1).unwrap();
            ws.arena.clip_opacity = 0.;
            if locked { ws.enter_on_air().unwrap(); }
            let before = ws.clip_matrix.active_slot_per_layer.clone();
            for actions in [
                vec![hit(0, 1)],
                vec![SetMasterOpacity(0.3), hit(0, 1), hit(2, 19), SetLayerOpacity { layer: 2, value: 0. }],
                vec![hit(0, 1), TriggerColumn(17), hit(2, 19)], // invalid even if covered
            ] {
                assert_eq!(apply(&mut ws, actions), 1);
                assert_eq!(ws.clip_matrix.active_slot_per_layer, before);
                assert_eq!(ws.arena.master_opacity, 1.);
                assert_eq!(ws.clip_matrix.layer_opacity[3], 1.);
                assert_eq!(ws.arena.selected_clip, Some((0, 1)));
            }
            // Both commands must commit, including the first transparent hit.
            assert_eq!(apply(&mut ws, vec![hit(0, 1), hit(2, 19)]), 0);
            assert_eq!(ws.running_slot(0).unwrap().column, 1);
            assert_eq!(ws.running_slot(3).unwrap().column, 19);
            // An intermediate GO clears L3 while L0 is faded down. The packet
            // restores L0 before rendering; don't reject or silently skip GO.
            assert_eq!(apply(&mut ws, vec![
                SetLayerOpacity { layer: 0, value: 0. },
                TriggerColumn(18),
                SetLayerOpacity { layer: 0, value: 1. },
            ]), 0);
            assert_eq!(ws.running_slot(0).unwrap().column, 18);
            assert!(ws.running_slot(3).is_none());
            assert_eq!(apply(&mut ws, vec![SetMasterOpacity(0.), hit(0, 1)]), 0);
            assert_eq!(ws.running_slot(0).unwrap().column, 1);
        }
    }

    #[test]
    fn fixture_column_go_rejects_blank_fx_only_and_partially_offline_groups() {
        use crate::workspace::{EffectClipKind, StudioWorkspace};

        let hub = fixture_hub();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        ws.arena.master_opacity = 0.8;
        ws.arena.bpm = 117.0;
        let tempo = build_osc_float_packet("/composition/tempocontroller/tempo", 96.0);
        let dim = build_osc_float_packet("/composition/master", 0.2);
        let column = build_osc_int_packet("/composition/columns/20/connect", 1);
        let go = bundle(&[&tempo, &dim, &column]);
        let apply = |ws: &mut StudioWorkspace, bytes: &[u8]| {
            hub.state.lock().unwrap().apply_osc_commands(parse_osc_packet(bytes));
            hub.poll_snapshot().apply_controls(ws)
        };
        let clock = hub.poll_snapshot().master_bpm;
        let reject = |ws: &mut StudioWorkspace| {
            assert_eq!(apply(ws, &go), 1);
            assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
            assert_eq!(ws.arena.active_column, Some(0));
            assert_eq!((ws.arena.bpm, ws.arena.master_opacity), (117.0, 0.8));
            assert_eq!(hub.poll_snapshot().master_bpm, clock);
        };
        reject(&mut ws);
        // Effect pads carry a shader ID for thumbnails, not a picture source.
        let fx = ws.clip_matrix.slot_mut(4, 19).unwrap();
        fx.has_media = true;
        fx.effect_clip = Some(EffectClipKind::MirrorX);
        reject(&mut ws);
        ws.assign_slot_shader(0, 19, 7, "Chrome").unwrap();
        ws.clip_matrix.slot_mut(3, 19).unwrap().offline_path = Some("missing.mov".into());
        reject(&mut ws);

        // Relinking or clearing the unavailable row restores launchability.
        // Empty rows in a valid scene deliberately eject their previous clips.
        ws.clip_matrix.slot_mut(3, 19).unwrap().offline_path = None;
        assert_eq!(apply(&mut ws, &go), 0);
        assert_eq!(ws.arena.active_column, Some(19));
        assert_eq!((ws.arena.bpm, ws.arena.master_opacity), (96.0, 0.2));
        assert_eq!(hub.poll_snapshot().master_bpm, 96.0);
        assert!(ws.clip_matrix.slot(0, 19).unwrap().active);
        assert!(ws.clip_matrix.slot(4, 19).unwrap().active);
        assert!(ws.clip_matrix.active_slot_per_layer[1].is_none());
        assert!(ws.clip_matrix.active_slot_per_layer[3].is_none());
    }

    #[test]
    fn fixture_fx_pad_remains_individually_triggerable_without_replacing_the_scene() {
        use crate::workspace::{EffectClipKind, StudioWorkspace};

        let hub = fixture_hub();
        let mut ws = StudioWorkspace::new();
        ws.trigger_arena_column(0).unwrap();
        let fx = ws.clip_matrix.slot_mut(4, 19).unwrap();
        fx.has_media = true;
        fx.effect_clip = Some(EffectClipKind::MirrorX);
        let clip = build_osc_int_packet("/composition/layers/4/clips/20/connect", 1);
        hub.state.lock().unwrap().apply_osc_commands(parse_osc_packet(&clip));
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 0);
        assert!(ws.clip_matrix.slot(4, 19).unwrap().active);
        for layer in [0, 1, 3] {
            assert!(ws.clip_matrix.slot(layer, 0).unwrap().active);
        }
    }

    #[test]
    fn fixture_partial_matrix_cannot_commit_an_unavailable_bus_with_tempo() {
        use crate::workspace::{ClipMatrixModel, StudioWorkspace, STAGE_COLUMNS};

        let hub = fixture_hub();
        let mut ws = StudioWorkspace::new();
        ws.clip_matrix = ClipMatrixModel::new(1, STAGE_COLUMNS);
        assert!(ws.column_has_content(0));
        let before = (ws.arena.bpm, ws.arena.master_opacity, hub.poll_snapshot().master_bpm);
        for target in [
            NetSyncCommand::TriggerColumn(0),
            NetSyncCommand::SetLayerOpacity { layer: 3, value: 0.4 },
        ] {
            hub.state.lock().unwrap().apply_osc_commands(vec![
                NetSyncCommand::SetTempoBpm(88.0),
                NetSyncCommand::SetMasterOpacity(0.1),
                target,
            ]);
        }
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 2);
        assert_eq!((ws.arena.bpm, ws.arena.master_opacity, hub.poll_snapshot().master_bpm), before);
    }

    #[test]
    fn fixture_skipped_snapshot_does_not_commit_tempo_and_limits_match_program() {
        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        let baseline = hub.poll_snapshot().master_bpm;
        let queue = |bpm| {
            hub.state.lock().unwrap().apply_osc_commands(vec![NetSyncCommand::SetTempoBpm(bpm)]);
            hub.poll_snapshot()
        };
        drop(queue(70.0)); // e.g. ignored initial demo controls
        assert_eq!(hub.poll_snapshot().master_bpm, baseline);
        for (request, expected) in [(20.0, 40.0), (300.0, 240.0)] {
            assert_eq!(queue(request).apply_controls(&mut ws), 0);
            assert_eq!(ws.arena.bpm, expected);
            assert_eq!(hub.poll_snapshot().master_bpm, expected);
        }
    }

    #[test]
    fn fixture_tempo_changes_integrate_the_previous_rate_at_20ms_intervals() {
        let mut state = fixture_state();
        let start = state.last_beat_instant;
        state.master_bpm = 120.0;
        state.beat_phase = 0.95;
        let tick = Duration::from_millis(20);
        state.set_tempo_at(60.0, start + tick);
        assert!((state.phase_at(start + tick) - 0.99).abs() < 1e-12);
        assert!((state.phase_at(start + tick * 2) - 0.01).abs() < 1e-12);
        state.set_tempo_at(60.0, start + tick * 2);
        assert_eq!(state.last_beat_instant, start + tick);
        for i in 2..=2001 {
            let rate = if i % 2 == 0 { 120.0 } else { 60.0 };
            state.set_tempo_at(rate, start + tick * i);
        }
        // 1,000 pairs of 20ms at 60/120 BPM = exactly 60 additional beats.
        assert!((state.phase_at(start + tick * 2001) - 0.99).abs() < 1e-10);
    }

    #[test]
    fn fixture_dj_master_wins_even_if_it_arrives_during_osc_validation() {
        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.arena.pro_link.lock_to_master_bpm = true;
        let queue_tempo = || {
            hub.state.lock().unwrap().apply_osc_commands(vec![NetSyncCommand::SetTempoBpm(92.0)]);
            hub.poll_snapshot()
        };
        let snap = queue_tempo();
        let master = parse_prolink_packet(&fixture_master_packet(2)).unwrap();
        hub.state.lock().unwrap().apply_prolink_event(master, IpAddr::from([192, 0, 2, 2]));
        assert_eq!(snap.apply_controls(&mut ws), 0);
        assert_eq!((ws.arena.bpm, hub.poll_snapshot().master_bpm), (126.0, 126.0));
        ws.arena.pro_link.lock_to_master_bpm = false;
        assert_eq!(queue_tempo().apply_controls(&mut ws), 0);
        assert_eq!((ws.arena.bpm, hub.poll_snapshot().master_bpm), (92.0, 126.0));
        ws.arena.pro_link.lock_to_master_bpm = true;
        assert_eq!(hub.poll_snapshot().apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.bpm, 126.0);
        hub.state.lock().unwrap().expire_decks(Instant::now() + Duration::from_secs(7));
        assert_eq!(queue_tempo().apply_controls(&mut ws), 0);
        assert_eq!((ws.arena.bpm, hub.poll_snapshot().master_bpm), (92.0, 92.0));
    }

    #[test]
    fn osc_bundles_cannot_partially_update_program() {
        let master = build_osc_float_packet("/composition/master", 0.1);
        let take = build_osc_int_packet("/composition/layers/4/clips/20/connect", 1);
        let bad = build_osc_int_packet("/composition/layers/5/clips/1/connect", 1);
        let good = bundle(&[&master, &bundle(&[&take])]);
        assert_eq!(parse_osc_packet(&good).len(), 2);
        assert!(parse_osc_packet(&good[..good.len()-4]).is_empty());
        assert!(parse_osc_packet(&bundle(&[&master, &bad])).is_empty());
        let mut invalid = good.clone();
        invalid[15] = 2;
        assert!(parse_osc_packet(&invalid).is_empty());
        invalid = good.clone();
        invalid.extend_from_slice(&[1]);
        assert!(parse_osc_packet(&invalid).is_empty());
        assert!(parse_osc_packet(&bundle(&vec![master.as_slice(); MAX_BUNDLE + 1])).is_empty());

        let hub = fixture_hub();
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.arena.master_opacity = 0.8;
        hub.state.lock().unwrap().apply_osc_commands(parse_osc_packet(&good));
        let snap = hub.poll_snapshot();
        assert_eq!(snap.apply_controls(&mut ws), 1);
        assert_eq!(ws.arena.master_opacity, 0.8);
        ws.set_track_role(4, crate::smart_assist::TrackRole::Material)
            .unwrap();
        ws.assign_slot_shader(4, 19, 7, "Chrome").unwrap();
        assert_eq!(snap.apply_controls(&mut ws), 0);
        assert_eq!(ws.arena.master_opacity, 0.1);
        assert_eq!(ws.arena.selected_clip, Some((4, 19)));

        let mut guard = hub.state.lock().unwrap();
        guard.commands.resize(MAX_QUEUED - 1, NetSyncCommand::SetCrossfader(0.5));
        let bpm = guard.master_bpm;
        guard.apply_osc_commands(vec![NetSyncCommand::SetTempoBpm(80.), NetSyncCommand::SetMasterOpacity(0.)]);
        assert_eq!(guard.commands.len(), MAX_QUEUED - 1);
        assert_eq!(guard.osc_dropped, 1);
        assert_eq!(guard.master_bpm, bpm);
    }

    #[test]
    fn udp_loopback_roundtrip_end_to_end() {
        let hub = RealNetSyncHub::start_ephemeral();
        assert!(hub.ports_status().prolink_50000.is_listening());
        assert!(hub.ports_status().prolink_50001.is_listening());
        assert!(hub.ports_status().prolink_50002.is_listening());
        assert!(hub.ports_status().stagelinq_51337.is_listening());
        assert!(hub.ports_status().osc_7000.is_listening());
        assert!(hub.ports_status().artnet_6454.is_listening());

        let sent = hub.send_loopback_demo_burst().expect("send loopback burst");
        assert!(sent >= 10, "expected >=10 loopback UDP datagrams sent, got {sent}");

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut snap = hub.poll_snapshot();
        let mut all_cmds = std::mem::take(&mut snap.commands);
        while Instant::now() < deadline {
            if snap.prolink_packets >= 4
                && snap.stagelinq_packets >= 4
                && snap.osc_packets >= 3
                && snap.artnet_packets >= 1
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
            snap = hub.poll_snapshot();
            all_cmds.extend(std::mem::take(&mut snap.commands));
        }

        assert!(snap.prolink_packets >= 4, "prolink_packets={}", snap.prolink_packets);
        assert!(snap.stagelinq_packets >= 4, "stagelinq_packets={}", snap.stagelinq_packets);
        assert!(snap.osc_packets >= 3, "osc_packets={}", snap.osc_packets);
        assert!(snap.artnet_packets >= 1, "artnet_packets={}", snap.artnet_packets);

        assert!(snap.decks[0].online);
        assert_eq!(snap.decks[0].protocol, NetDeckProtocol::ProDjLink);
        assert_eq!(snap.decks[0].model, "CDJ-3000");
        assert!(snap.decks[0].on_air);
        assert!(snap.decks[0].master);

        assert!(snap.decks[2].online);
        assert_eq!(snap.decks[2].protocol, NetDeckProtocol::StageLinQ);
        assert_eq!(snap.decks[2].track_title, "Obsidian Pulse");

        assert!(all_cmds.iter().any(|c| matches!(
            c,
            NetSyncCommand::SetLayerOpacity { layer: 0, value } if (*value - 0.75).abs() < 0.001
        )));
        assert_eq!(snap.artnet_dmx[0], 255);
        assert_eq!(snap.artnet_dmx[1], 128);
    }

    #[test]
    fn busy_port_reports_port_busy_without_panicking() {
        let occupied = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        let hub = RealNetSyncHub::start_with_ports(NetSyncPortConfig {
            prolink_keepalive: 0,
            prolink_beat: 0,
            prolink_status: 0,
            stagelinq: 0,
            osc: busy_port,
            artnet: 0,
            loopback_only: true,
        });
        assert_eq!(
            hub.ports_status().osc_7000,
            PortBindStatus::PortBusy(busy_port)
        );
    }
}
