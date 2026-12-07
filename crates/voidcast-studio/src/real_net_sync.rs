//! Real Live OS UDP Network Sync Hub (`std::net::UdpSocket`).
//!
//! Zero external dependencies, works identically in headless default builds and `gpui-ui` builds:
//! - Pioneer Pro DJ Link (`UDP 50000`, `50001`, `50002`, `"Qspt1WmJOL"` packets)
//! - Denon Engine OS StageLinQ (`UDP 51337`, `"airD"` discovery + `"smaa"` StateMap + BeatInfo)
//! - Resolume-compatible OSC (`UDP 7000`, 4-byte padded address + `,f`/`,i` args)
//! - Art-Net 4 DMX (`UDP 6454`, `"Art-Net\0"` OpOutput `0x5000`, universe + 512 channels)

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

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
    ArtNetDmx { universe: u16, channels: usize },
}

/// Snapshot returned by [`RealNetSyncHub::poll_snapshot`].
#[derive(Debug, Clone)]
pub struct LiveNetSyncSnapshot {
    pub prolink_packets: u64,
    pub stagelinq_packets: u64,
    pub osc_packets: u64,
    pub artnet_packets: u64,
    pub ports: BoundPortsStatus,
    pub decks: [LiveDjDeck; 4],
    pub master_bpm: f32,
    pub beat_phase: f32,
    pub artnet_universe: u16,
    pub artnet_channels_len: usize,
    pub artnet_dmx: [u8; 512],
    pub commands: Vec<NetSyncCommand>,
}

struct HubState {
    prolink_packets: u64,
    stagelinq_packets: u64,
    osc_packets: u64,
    artnet_packets: u64,
    ports: BoundPortsStatus,
    decks: [LiveDjDeck; 4],
    master_bpm: f32,
    beat_phase: f32,
    last_beat_instant: Instant,
    artnet_universe: u16,
    artnet_channels_len: usize,
    artnet_dmx: [u8; 512],
    commands: Vec<NetSyncCommand>,
}

impl HubState {
    fn new(ports: BoundPortsStatus) -> Self {
        Self {
            prolink_packets: 0,
            stagelinq_packets: 0,
            osc_packets: 0,
            artnet_packets: 0,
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
            artnet_universe: 0,
            artnet_channels_len: 0,
            artnet_dmx: [0; 512],
            commands: Vec::new(),
        }
    }

    fn apply_prolink_event(&mut self, event: ProLinkPacket, src_ip: IpAddr) {
        self.prolink_packets = self.prolink_packets.saturating_add(1);
        match event {
            ProLinkPacket::KeepAlive {
                player,
                model,
                ip,
            } => {
                if let Some(deck) = self.deck_mut(player) {
                    deck.online = true;
                    deck.protocol = NetDeckProtocol::ProDjLink;
                    if !model.is_empty() {
                        deck.model = model;
                    }
                    deck.ip = Some(ip.map_or_else(|| src_ip.to_string(), |v| v.to_string()));
                }
            }
            ProLinkPacket::Beat {
                player,
                model,
                track_bpm,
                pitch_pct,
                effective_bpm,
                beat_in_bar,
            } => {
                let mut is_master = false;
                if let Some(deck) = self.deck_mut(player) {
                    deck.online = true;
                    deck.protocol = NetDeckProtocol::ProDjLink;
                    if !model.is_empty() {
                        deck.model = model;
                    }
                    deck.ip.get_or_insert_with(|| src_ip.to_string());
                    deck.track_bpm = track_bpm;
                    deck.pitch_pct = pitch_pct;
                    deck.effective_bpm = effective_bpm;
                    deck.beat_in_bar = beat_in_bar.clamp(1, 4);
                    deck.playing = true;
                    is_master = deck.master;
                }
                if is_master || self.decks.iter().all(|d| !d.master) {
                    if effective_bpm > 10.0 {
                        self.master_bpm = effective_bpm;
                    }
                    self.beat_phase = ((beat_in_bar.saturating_sub(1)) as f32) * 0.25;
                    self.last_beat_instant = Instant::now();
                }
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
                if let Some(deck) = self.deck_mut(player) {
                    deck.online = true;
                    deck.protocol = NetDeckProtocol::ProDjLink;
                    if !model.is_empty() {
                        deck.model = model;
                    }
                    deck.ip.get_or_insert_with(|| src_ip.to_string());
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
                    if track_bpm > 10.0 {
                        deck.track_bpm = track_bpm;
                        deck.pitch_pct = pitch_pct;
                        deck.effective_bpm = effective_bpm;
                    }
                }
                if master && effective_bpm > 10.0 {
                    self.master_bpm = effective_bpm;
                }
            }
        }
    }

    fn apply_stagelinq_event(&mut self, event: StageLinQPacket, src_ip: IpAddr) {
        self.stagelinq_packets = self.stagelinq_packets.saturating_add(1);
        match event {
            StageLinQPacket::Discovery {
                source_name,
                software_name,
                ..
            } => {
                let idx = self
                    .decks
                    .iter()
                    .position(|d| d.online && d.protocol == NetDeckProtocol::StageLinQ)
                    .or_else(|| self.decks.iter().position(|d| !d.online))
                    .unwrap_or(0);
                let target = &mut self.decks[idx];
                target.online = true;
                target.protocol = NetDeckProtocol::StageLinQ;
                target.model = if software_name.is_empty() {
                    source_name
                } else {
                    format!("{source_name} ({software_name})")
                };
                target.ip = Some(src_ip.to_string());
            }
            StageLinQPacket::StateUpdate { deck, key, value } => {
                if let Some(d) = self.deck_mut(deck) {
                    d.online = true;
                    d.protocol = NetDeckProtocol::StageLinQ;
                    if d.model.is_empty() {
                        d.model = "Engine OS".to_string();
                    }
                    d.ip.get_or_insert_with(|| src_ip.to_string());
                    match key.as_str() {
                        "Play" => {
                            if let Some(b) = parse_bool_like(&value) {
                                d.playing = b;
                            }
                        }
                        "CurrentBPM" => {
                            if let Ok(bpm) = value.parse::<f32>() {
                                d.track_bpm = bpm;
                                d.effective_bpm = bpm;
                                if d.master || self.decks.iter().all(|x| !x.master) {
                                    self.master_bpm = bpm;
                                }
                            }
                        }
                        "ExternalMixerVolume" => {
                            if let Ok(vol) = value.parse::<f32>() {
                                d.fader_volume = vol.clamp(0.0, 1.0);
                                d.on_air = d.fader_volume > 0.01;
                            }
                        }
                        "Track/SongName" => {
                            d.track_title = value;
                        }
                        "Track/ArtistName" => {
                            d.track_artist = value;
                        }
                        _ => {}
                    }
                }
            }
            StageLinQPacket::BeatInfo {
                deck,
                bpm,
                beat,
                ..
            } => {
                let mut update_master = false;
                if let Some(d) = self.deck_mut(deck) {
                    d.online = true;
                    d.protocol = NetDeckProtocol::StageLinQ;
                    if d.model.is_empty() {
                        d.model = "Engine OS".to_string();
                    }
                    d.ip.get_or_insert_with(|| src_ip.to_string());
                    if bpm > 10.0 {
                        d.track_bpm = bpm;
                        d.effective_bpm = bpm;
                        update_master = true;
                    }
                    d.beat_number = beat.max(0.0) as u32;
                    d.beat_in_bar = ((d.beat_number % 4) + 1) as u8;
                }
                if update_master {
                    self.master_bpm = bpm;
                }
                self.beat_phase = beat.fract().abs();
                self.last_beat_instant = Instant::now();
            }
        }
    }

    fn apply_osc_commands(&mut self, cmds: Vec<NetSyncCommand>) {
        self.osc_packets = self.osc_packets.saturating_add(1);
        for cmd in cmds {
            if let NetSyncCommand::SetTempoBpm(bpm) = cmd {
                self.master_bpm = bpm.clamp(20.0, 300.0);
            }
            self.commands.push(cmd);
        }
    }

    fn apply_artnet(&mut self, frame: ArtNetDmxFrame) {
        self.artnet_packets = self.artnet_packets.saturating_add(1);
        self.artnet_universe = frame.universe;
        self.artnet_channels_len = frame.channels_len;
        let copy_len = frame.channels_len.min(512);
        self.artnet_dmx[..copy_len].copy_from_slice(&frame.dmx[..copy_len]);
        self.commands.push(NetSyncCommand::ArtNetDmx {
            universe: frame.universe,
            channels: frame.channels_len,
        });
    }

    fn deck_mut(&mut self, one_based_player: u8) -> Option<&mut LiveDjDeck> {
        let idx = usize::from(one_based_player).checked_sub(1)?;
        self.decks.get_mut(idx)
    }
}

/// Real non-blocking background UDP listener hub for DJ link, OSC, and Art-Net.
pub struct RealNetSyncHub {
    state: Arc<Mutex<HubState>>,
    running: Arc<AtomicBool>,
    ports: BoundPortsStatus,
    thread: Option<JoinHandle<()>>,
}

impl RealNetSyncHub {
    /// Starts the UDP hub on standard Pro DJ Link / StageLinQ / OSC / Art-Net ports.
    pub fn start() -> Self {
        Self::start_with_ports(NetSyncPortConfig::default())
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

    /// Starts the UDP hub using explicit port numbers. Never panics when ports are busy.
    pub fn start_with_ports(config: NetSyncPortConfig) -> Self {
        let bind_ip = if config.loopback_only {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        };

        let (sock_50000, st_50000) = bind_nonblocking_udp(bind_ip, config.prolink_keepalive, true);
        let (sock_50001, st_50001) = bind_nonblocking_udp(bind_ip, config.prolink_beat, true);
        let (sock_50002, st_50002) = bind_nonblocking_udp(bind_ip, config.prolink_status, true);
        let (sock_51337, st_51337) = bind_nonblocking_udp(bind_ip, config.stagelinq, true);
        let (sock_7000, st_7000) = bind_nonblocking_udp(bind_ip, config.osc, false);
        let (sock_6454, st_6454) = bind_nonblocking_udp(bind_ip, config.artnet, false);

        let ports = BoundPortsStatus {
            prolink_50000: st_50000,
            prolink_50001: st_50001,
            prolink_50002: st_50002,
            stagelinq_51337: st_51337,
            osc_7000: st_7000,
            artnet_6454: st_6454,
        };

        let state = Arc::new(Mutex::new(HubState::new(ports.clone())));
        let running = Arc::new(AtomicBool::new(true));

        let state_bg = Arc::clone(&state);
        let running_bg = Arc::clone(&running);

        let handle = thread::Builder::new()
            .name("voidcast-real-net-sync".to_string())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                while running_bg.load(Ordering::Relaxed) {
                    let mut got_any = false;

                    for sock in [&sock_50000, &sock_50001, &sock_50002].into_iter().flatten() {
                        got_any |= drain_socket(sock, &mut buf, |pkt, src| {
                            if let Some(parsed) = parse_prolink_packet(pkt) {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_prolink_event(parsed, src.ip());
                                }
                            }
                        });
                    }

                    if let Some(sock) = &sock_51337 {
                        got_any |= drain_socket(sock, &mut buf, |pkt, src| {
                            if let Some(parsed) = parse_stagelinq_packet(pkt) {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_stagelinq_event(parsed, src.ip());
                                }
                            }
                        });
                    }

                    if let Some(sock) = &sock_7000 {
                        got_any |= drain_socket(sock, &mut buf, |pkt, _src| {
                            let cmds = parse_osc_packet(pkt);
                            if !cmds.is_empty() {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_osc_commands(cmds);
                                }
                            }
                        });
                    }

                    if let Some(sock) = &sock_6454 {
                        got_any |= drain_socket(sock, &mut buf, |pkt, _src| {
                            if let Some(frame) = parse_artnet_packet(pkt) {
                                if let Ok(mut guard) = state_bg.lock() {
                                    guard.apply_artnet(frame);
                                }
                            }
                        });
                    }

                    if !got_any {
                        thread::sleep(Duration::from_millis(4));
                    }
                }
            })
            .ok();

        Self {
            state,
            running,
            ports,
            thread: handle,
        }
    }

    /// Returns the honest socket bind status for every protocol port.
    pub fn ports_status(&self) -> &BoundPortsStatus {
        &self.ports
    }

    /// Drains queued commands and returns a current snapshot of live decks, BPM, and packet counts.
    pub fn poll_snapshot(&self) -> LiveNetSyncSnapshot {
        let mut guard = self.state.lock().expect("net sync state mutex poisoned");
        let elapsed = guard.last_beat_instant.elapsed().as_secs_f32();
        let beats_per_sec = (guard.master_bpm.max(20.0)) / 60.0;
        let phase = (guard.beat_phase + elapsed * beats_per_sec).fract();
        let commands = std::mem::take(&mut guard.commands);

        LiveNetSyncSnapshot {
            prolink_packets: guard.prolink_packets,
            stagelinq_packets: guard.stagelinq_packets,
            osc_packets: guard.osc_packets,
            artnet_packets: guard.artnet_packets,
            ports: guard.ports.clone(),
            decks: guard.decks.clone(),
            master_bpm: guard.master_bpm,
            beat_phase: phase,
            artnet_universe: guard.artnet_universe,
            artnet_channels_len: guard.artnet_channels_len,
            artnet_dmx: guard.artnet_dmx,
            commands,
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
            let player = *data.get(0x24)?;
            let ip = data
                .get(0x2c..0x30)
                .map(|b| Ipv4Addr::new(b[0], b[1], b[2], b[3]));
            Some(ProLinkPacket::KeepAlive { player, model, ip })
        }
        // Beat packet (UDP 50001)
        0x28 => {
            let model = read_cstr(data.get(0x0b..0x1f)?);
            let player = *data.get(0x21)?;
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
            let player = *data.get(0x21)?;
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

/// Parses Denon StageLinQ `"airD"` discovery, `"smaa"` StateMap, and BeatInfo packets.
pub fn parse_stagelinq_packet(data: &[u8]) -> Option<StageLinQPacket> {
    if data.len() < 8 {
        return None;
    }

    if data.get(0..4)? == STAGELINQ_DISCOVERY_MAGIC {
        // 4 bytes magic + 16 bytes UUID token
        let mut cursor = 20usize;
        let source_name = read_utf16be_len_prefixed(data, &mut cursor)?;
        let action = read_utf16be_len_prefixed(data, &mut cursor).unwrap_or_default();
        let software_name = read_utf16be_len_prefixed(data, &mut cursor).unwrap_or_default();
        let software_version = read_utf16be_len_prefixed(data, &mut cursor).unwrap_or_default();
        let port = data
            .get(cursor..cursor + 2)
            .and_then(|s| s.try_into().ok())
            .map(u16::from_be_bytes)
            .unwrap_or(STAGELINQ_DISCOVERY_PORT);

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
        let mut cursor = 4usize;
        if let Some((path, val)) = parse_stagelinq_utf16_state_payload(data, &mut cursor) {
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
        let deck = *data.get(4)?;
        let bpm = f64::from_be_bytes(data.get(8..16)?.try_into().ok()?) as f32;
        let beat = f64::from_be_bytes(data.get(16..24)?.try_into().ok()?) as f32;
        return Some(StageLinQPacket::BeatInfo { deck, bpm, beat });
    }

    None
}

fn parse_stagelinq_utf16_state_payload(data: &[u8], cursor: &mut usize) -> Option<(String, String)> {
    // StageLinQ StateMap frames include a 4-byte state message id (0x00000000) before UTF-16 strings
    if data.len() >= *cursor + 4 {
        let maybe_len = u32::from_be_bytes(data.get(*cursor..*cursor + 4)?.try_into().ok()?);
        if maybe_len == 0 {
            *cursor += 4;
        }
    }
    let path = read_utf16be_len_prefixed(data, cursor)?;
    let val = read_utf16be_len_prefixed(data, cursor)?;
    Some((path, val))
}

fn parse_engine_deck_path(path: &str) -> Option<(u8, String)> {
    let rest = path.strip_prefix("/Engine/Deck")?;
    let deck_char = rest.chars().next()?;
    let deck = deck_char.to_digit(10)? as u8;
    if !(1..=4).contains(&deck) {
        return None;
    }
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
    let mut cmds = Vec::new();
    parse_osc_recursive(data, &mut cmds);
    cmds
}

fn parse_osc_recursive(data: &[u8], out: &mut Vec<NetSyncCommand>) {
    if data.starts_with(b"#bundle\0") {
        // 8 bytes "#bundle\0" + 8 bytes NTP timetag
        let mut cursor = 16usize;
        while let Some(len_bytes) = data.get(cursor..cursor + 4) {
            let elem_len = i32::from_be_bytes(len_bytes.try_into().unwrap_or([0; 4]));
            cursor += 4;
            if elem_len <= 0 {
                break;
            }
            let end = cursor.saturating_add(elem_len as usize);
            if let Some(sub) = data.get(cursor..end) {
                parse_osc_recursive(sub, out);
            } else {
                break;
            }
            cursor = end;
        }
        return;
    }

    let Some((address, mut cursor)) = read_osc_string(data, 0) else {
        return;
    };
    let Some((tags, next_cursor)) = read_osc_string(data, cursor) else {
        return;
    };
    cursor = next_cursor;

    let Some(type_chars) = tags.strip_prefix(',') else {
        return;
    };

    let mut args = Vec::new();
    for tag in type_chars.chars() {
        match tag {
            'f' => {
                if let Some(bytes) = data.get(cursor..cursor + 4) {
                    if let Ok(arr) = bytes.try_into() {
                        args.push(OscArg::Float(f32::from_be_bytes(arr)));
                    }
                    cursor += 4;
                }
            }
            'i' => {
                if let Some(bytes) = data.get(cursor..cursor + 4) {
                    if let Ok(arr) = bytes.try_into() {
                        args.push(OscArg::Int(i32::from_be_bytes(arr)));
                    }
                    cursor += 4;
                }
            }
            's' => {
                if let Some((s, next)) = read_osc_string(data, cursor) {
                    args.push(OscArg::String(s));
                    cursor = next;
                }
            }
            'T' => args.push(OscArg::Bool(true)),
            'F' => args.push(OscArg::Bool(false)),
            _ => {}
        }
    }

    if let Some(cmd) = map_resolume_osc_address(&address, &args) {
        out.push(cmd);
    }
}

fn map_resolume_osc_address(address: &str, args: &[OscArg]) -> Option<NetSyncCommand> {
    let val_f = match args.first() {
        Some(OscArg::Float(v)) => *v,
        Some(OscArg::Int(v)) => *v as f32,
        Some(OscArg::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => 1.0,
    };

    match address {
        "/composition/master" => {
            return Some(NetSyncCommand::SetMasterOpacity(val_f.clamp(0.0, 1.0)));
        }
        "/composition/crossfader" => {
            return Some(NetSyncCommand::SetCrossfader(val_f.clamp(0.0, 1.0)));
        }
        "/composition/tempocontroller/tempo" => {
            let bpm = if val_f <= 1.0 {
                20.0 + val_f.clamp(0.0, 1.0) * 480.0
            } else {
                val_f
            };
            return Some(NetSyncCommand::SetTempoBpm(bpm.clamp(20.0, 300.0)));
        }
        _ => {}
    }

    let parts: Vec<&str> = address.split('/').filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        ["composition", "layers", layer_s, "video", "opacity"] => {
            let layer_one_based: usize = layer_s.parse().ok()?;
            let layer = layer_one_based.checked_sub(1)?;
            Some(NetSyncCommand::SetLayerOpacity {
                layer,
                value: val_f.clamp(0.0, 1.0),
            })
        }
        ["composition", "layers", layer_s, "clips", clip_s, "connect"] => {
            let layer_one_based: usize = layer_s.parse().ok()?;
            let clip_one_based: usize = clip_s.parse().ok()?;
            Some(NetSyncCommand::TriggerClip {
                layer: layer_one_based.checked_sub(1)?,
                col: clip_one_based.checked_sub(1)?,
                active: val_f > 0.0,
            })
        }
        ["composition", "columns", col_s, "connect"] => {
            let col_one_based: usize = col_s.parse().ok()?;
            if val_f > 0.0 {
                Some(NetSyncCommand::TriggerColumn(col_one_based.checked_sub(1)?))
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

/// Parses an Art-Net OpOutput (`0x5000`) UDP packet into universe + 512 DMX channels.
pub fn parse_artnet_packet(data: &[u8]) -> Option<ArtNetDmxFrame> {
    if data.len() < 18 || data.get(0..8)? != ARTNET_MAGIC {
        return None;
    }
    let opcode = u16::from_le_bytes(data.get(8..10)?.try_into().ok()?);
    if opcode != 0x5000 {
        return None;
    }
    let sequence = *data.get(12)?;
    let physical = *data.get(13)?;
    let universe = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?);
    let length = usize::from(u16::from_be_bytes(data.get(16..18)?.try_into().ok()?));
    let payload = data.get(18..)?;
    let copy_len = length.min(payload.len()).min(512);
    let mut dmx = [0u8; 512];
    dmx[..copy_len].copy_from_slice(&payload[..copy_len]);

    Some(ArtNetDmxFrame {
        sequence,
        physical,
        universe,
        channels_len: copy_len,
        dmx,
    })
}

pub fn build_artnet_dmx_packet(sequence: u8, universe: u16, dmx: &[u8]) -> Vec<u8> {
    let len = dmx.len().min(512);
    let mut buf = Vec::with_capacity(18 + len);
    buf.extend_from_slice(ARTNET_MAGIC);
    buf.extend_from_slice(&0x5000u16.to_le_bytes()); // OpOutput
    buf.extend_from_slice(&14u16.to_be_bytes()); // ProtVer 14
    buf.push(sequence);
    buf.push(0); // Physical
    buf.extend_from_slice(&universe.to_le_bytes());
    buf.extend_from_slice(&(len as u16).to_be_bytes());
    buf.extend_from_slice(&dmx[..len]);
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
    let byte_len = u32::from_be_bytes(data.get(*cursor..*cursor + 4)?.try_into().ok()?) as usize;
    *cursor += 4;
    let raw = data.get(*cursor..*cursor + byte_len)?;
    *cursor += byte_len;

    let mut units = Vec::with_capacity(byte_len / 2);
    for pair in raw.chunks_exact(2) {
        units.push(u16::from_be_bytes([pair[0], pair[1]]));
    }
    Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_string())
}

fn write_utf16be_len_prefixed(dst: &mut Vec<u8>, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let byte_len = (units.len() * 2) as u32;
    dst.extend_from_slice(&byte_len.to_be_bytes());
    for u in units {
        dst.extend_from_slice(&u.to_be_bytes());
    }
}

fn read_osc_string(data: &[u8], start: usize) -> Option<(String, usize)> {
    let rest = data.get(start..)?;
    let nul_pos = rest.iter().position(|&b| b == 0)?;
    let s = std::str::from_utf8(&rest[..nul_pos]).ok()?.to_string();
    let padded_len = (nul_pos + 1 + 3) & !3;
    let next = start.checked_add(padded_len)?;
    if next > data.len() {
        return None;
    }
    Some((s, next))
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
