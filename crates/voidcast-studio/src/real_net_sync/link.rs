//! Toggle the four deck sockets in place. OSC / Art-Net keep both their
//! bindings and their queued messages; tapping back to local needs no join.
use super::*;

impl RealNetSyncHub {
    /// At least one usable DJ feed must exist to leave local mode. A Pioneer
    /// keepalive or beat socket alone cannot identify the elected master.
    pub fn set_dj_enabled(&mut self, enabled: bool) -> bool {
        let armed =
            self.ports.prolink_50002.is_listening() || self.ports.stagelinq_51337.is_listening();
        if armed == enabled || self.thread.is_none() {
            return armed;
        }
        let config = self.config;
        let bind = |port| {
            if enabled {
                bind_nonblocking_udp(IpAddr::V4(self.dj_ip), port, true)
            } else {
                (None, PortBindStatus::Offline(String::new()))
            }
        };
        // No socket setup or packet parsing under the shared state lock.
        let (keepalive, ka) = bind(config.prolink_keepalive);
        let (beat, beats) = bind(config.prolink_beat);
        let (status, states) = bind(config.prolink_status);
        let (stage, discovery) = bind(config.stagelinq);
        if enabled && status.is_none() && stage.is_none() {
            return false;
        }
        self.ports.prolink_50000 = ka;
        self.ports.prolink_50001 = beats;
        self.ports.prolink_50002 = states;
        self.ports.stagelinq_51337 = discovery;
        let sockets = enabled.then_some([keepalive, beat, status, stage]);
        let mut state = self.state.lock().expect("net sync state mutex poisoned");
        let old = std::mem::replace(&mut state.dj_sockets, sockets);
        state.ports = self.ports.clone();
        state.reset_dj();
        #[cfg(any(feature = "gpui-ui", test))]
        {
            self.dj_epoch = state.dj_epoch;
        }
        drop(state);
        drop(old);
        enabled
    }
}

impl HubState {
    pub(super) fn reset_dj(&mut self) {
        self.dj_epoch = self.dj_epoch.wrapping_add(1);
        #[cfg(any(feature = "gpui-ui", test))]
        {
            self.traffic.dj_epoch = self.dj_epoch;
            self.traffic.prolink = Default::default();
            self.traffic.stage = Default::default();
        }
        self.prolink_packets = 0;
        self.stagelinq_packets = 0;
        self.decks = [1, 2, 3, 4].map(LiveDjDeck::empty);
        self.deck_seen = [None; 4];
        self.prolink_status_seen = [None; 4];
        self.prolink_tempo_seen = [None; 4];
        self.deck_sources = [None; 4];
        // Keep last_source_epoch monotonic so a reconnected Denon deck must
        // be explicitly selected again even if the user toggles within a tick.
        self.stage_devices = std::array::from_fn(|_| None);
        self.stage_metadata = [StageMetadata::default(); 4];
        self.master_bpm = self.controller_bpm.unwrap_or(0.);
        self.beat_phase = 0.;
        self.last_beat_instant = Instant::now();
        #[cfg(any(feature = "gpui-ui", test))]
        {
            self.master_beat = None;
        }
    }
}

pub(super) fn drain(shared: &Mutex<HubState>, buf: &mut [u8]) -> bool {
    let mut received = false;
    for index in 0..4 {
        for _ in 0..64 {
            let (epoch, len, ip) = {
                let Ok(state) = shared.lock() else {
                    return received;
                };
                let Some(sockets) = state.dj_sockets.as_ref() else {
                    return received;
                };
                let Some(socket) = sockets[index].as_ref() else {
                    break;
                };
                // One nonblocking read only. Never hold a cloned socket open
                // across a close, or decode wire data while blocking the desk.
                let Ok((len, src)) = socket.recv_from(buf) else {
                    break;
                };
                (state.dj_epoch, len, src.ip())
            };
            received = true;
            if len == 0 {
                continue;
            }
            let pkt = &buf[..len];
            if index == 3 {
                if let Some(frame) = parse_stagelinq_packet(pkt) {
                    let token = discovery_token(pkt);
                    if let Ok(mut state) = shared.lock() {
                        if state.dj_epoch == epoch {
                            state.apply_stage_frame(frame, ip, token);
                        }
                    }
                }
            } else if let Some(parsed) = parse_prolink_packet(pkt) {
                if let Ok(mut state) = shared.lock() {
                    if state.dj_epoch == epoch {
                        state.apply_prolink_event(parsed, ip);
                    }
                }
            }
        }
    }
    received
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::StudioWorkspace;

    fn loopback() -> RealNetSyncHub {
        RealNetSyncHub::bind_routes(
            NetSyncPortConfig {
                prolink_keepalive: 0,
                prolink_beat: 0,
                prolink_status: 0,
                stagelinq: 0,
                osc: 0,
                artnet: 0,
                loopback_only: true,
            },
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::LOCALHOST,
        )
    }

    fn dj_ports(ports: &BoundPortsStatus) -> [Option<u16>; 4] {
        [
            ports.prolink_50000.bound_port(),
            ports.prolink_50001.bound_port(),
            ports.prolink_50002.bound_port(),
            ports.stagelinq_51337.bound_port(),
        ]
    }

    fn wait_for(hub: &RealNetSyncHub, ready: impl Fn(&LiveNetSyncSnapshot) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ready(&hub.snapshot(false)) {
            assert!(Instant::now() < deadline, "timed out waiting for loopback");
            thread::sleep(Duration::from_millis(3));
        }
    }

    #[test]
    fn control_only_boot_has_no_decks_beat_or_simulated_tracks() {
        let ws = StudioWorkspace::new();
        let booth = &ws.arena.pro_link;
        assert!(!booth.lock_to_master_bpm && !booth.auto_trigger_on_track);
        assert_eq!(booth.link_peers, 0);
        assert!(booth.decks.iter().all(|deck| !deck.playing
            && !deck.on_air
            && !deck.is_master
            && !deck.sync_locked
            && deck.track_title.is_empty()));
        let hub = loopback();
        assert_eq!(dj_ports(hub.ports_status()), [None; 4]);
        assert!(hub.state.lock().unwrap().dj_sockets.is_none());
        assert_eq!(hub.send_loopback_demo_burst().unwrap(), 4);
        wait_for(&hub, |s| s.osc_packets == 3 && s.artnet_packets == 1);
        let snapshot = hub.poll_snapshot();
        assert_eq!(snapshot.decks, [1, 2, 3, 4].map(LiveDjDeck::empty));
        assert_eq!(snapshot.prolink_packets + snapshot.stagelinq_packets, 0);
        assert_eq!(snapshot.master_bpm, 0.);
        assert!(snapshot.master_beat.is_none() && snapshot.stage_beat.is_none());
    }

    #[test]
    fn tap_back_to_local_releases_four_ports_without_dropping_controls() {
        let mut hub = loopback();
        let original = hub.ports_status().clone();
        assert!(hub.set_dj_enabled(true));
        let bound = dj_ports(hub.ports_status()).map(Option::unwrap);
        hub.send_loopback_demo_burst().unwrap();
        wait_for(&hub, |s| {
            s.prolink_packets == 4
                && s.stagelinq_packets == 4
                && s.osc_packets == 3
                && s.artnet_packets == 1
        });
        let first = hub.snapshot(false);
        assert_eq!(live_master(&first.decks), Some(128.));
        assert!(first.decks[2].online);
        assert!(hub.set_dj_enabled(true));
        assert_eq!(hub.snapshot(false).prolink_packets, 4);
        assert!(!hub.set_dj_enabled(false));
        assert_eq!(*hub.ports_status(), original);
        for port in bound {
            let _free = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        }
        let current = hub.snapshot(false);
        assert_eq!(current.decks, [1, 2, 3, 4].map(LiveDjDeck::empty));
        assert_eq!((current.master_bpm, current.beat_phase), (0., 0.));
        assert_eq!((current.prolink_packets, current.stagelinq_packets), (0, 0));
        assert!(current.master_beat.is_none() && current.stage_beat.is_none());
        assert_eq!((current.osc_packets, current.artnet_packets), (3, 1));
        assert_eq!(current.artnet_dmx, first.artnet_dmx);
        assert!(current.commands.is_empty());
        let next = hub.poll_snapshot();
        assert_eq!(next.commands.len(), 4);
        assert!(hub.poll_snapshot().commands.is_empty());
        assert!(hub.set_dj_enabled(true));
        let mut ws = StudioWorkspace::new();
        ws.arena.pro_link.lock_to_master_bpm = true;
        ws.arena.bpm = 86.;
        first.apply_controls(&mut ws);
        assert_eq!(ws.arena.bpm, 86., "old snapshot must not re-lock the clock");
        hub.send_loopback_demo_burst().unwrap();
        wait_for(&hub, |s| s.decks[2].online);
        assert_ne!(
            first.decks[2].source_epoch,
            hub.snapshot(false).decks[2].source_epoch
        );
    }

    #[test]
    fn busy_dj_feeds_fail_closed_and_release_keepalive_and_beat() {
        let mut hub = loopback();
        let blocked = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = blocked.local_addr().unwrap().port();
        hub.config.prolink_status = port;
        hub.config.stagelinq = port;
        assert!(!hub.set_dj_enabled(true));
        assert_eq!(dj_ports(hub.ports_status()), [None; 4]);
        assert_eq!(hub.send_loopback_demo_burst().unwrap(), 4);
        wait_for(&hub, |s| s.artnet_packets == 1);
        hub.config.stagelinq = 0;
        assert!(hub.set_dj_enabled(true));
        assert_eq!(
            hub.ports_status().prolink_50002,
            PortBindStatus::PortBusy(port)
        );
        assert!(hub.ports_status().stagelinq_51337.is_listening());
    }

    #[test]
    fn repeated_stop_start_never_carries_over_an_inflight_status_frame() {
        let mut hub = loopback();
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let status = build_prolink_status_packet(
            1, "CDJ", true, true, true, true, 9, 88, 1, 30000, 130.0, 0.0,
        );
        for _ in 0..25 {
            assert!(hub.set_dj_enabled(true));
            let port = hub.ports_status().prolink_50002.bound_port().unwrap();
            for _ in 0..12 {
                socket
                    .send_to(&status, (Ipv4Addr::LOCALHOST, port))
                    .unwrap();
            }
            assert!(!hub.set_dj_enabled(false));
            let clear = hub.poll_snapshot();
            assert_eq!(clear.prolink_packets, 0);
            assert!(clear.decks.iter().all(|d| !d.online));
        }
        assert!(hub.set_dj_enabled(true));
        thread::sleep(Duration::from_millis(16));
        assert_eq!(hub.poll_snapshot().prolink_packets, 0);
    }
}
