use super::*;
use ReceiveState::{Listening, Off, Receiving};

// No sockets, I/O thread, sleeps or physical devices. A status-only ProLink
// binding must be a working listener even if its beat socket is unavailable.
fn listening() -> RealNetSyncHub {
    let mut hub = fixture_hub();
    hub.running.store(true, Ordering::Relaxed);
    hub.ports.prolink_50002 = PortBindStatus::Listening(50002);
    hub.ports.stagelinq_51337 = PortBindStatus::Listening(51337);
    hub.ports.osc_7000 = PortBindStatus::Listening(7000);
    hub.ports.artnet_6454 = PortBindStatus::Listening(6454);
    hub.state.lock().unwrap().ports = hub.ports.clone();
    hub
}

fn announce(state: &mut HubState, source: u8, action: &str) {
    state.apply_stagelinq_event(
        StageLinQPacket::Discovery {
            source_name: "Deck".into(),
            action: action.into(),
            software_name: String::new(),
            software_version: String::new(),
            port: 51337,
        },
        IpAddr::from([192, 0, 2, source]),
    );
}

fn frame(channels_len: usize) -> ArtNetDmxFrame {
    ArtNetDmxFrame {
        sequence: 1,
        physical: 0,
        universe: 0,
        channels_len,
        dmx: [0; 512],
    }
}

fn burst(hub: &RealNetSyncHub) {
    let mut state = hub.state.lock().unwrap();
    state.apply_prolink_event(
        parse_prolink_packet(&fixture_master_packet(1)).unwrap(),
        IpAddr::from([192, 0, 2, 1]),
    );
    announce(&mut state, 2, "DISCOVERER_HOWDY_");
    state.apply_osc_packet(Some(vec![NetSyncCommand::SetMasterOpacity(0.65)]));
    state.apply_artnet(frame(8));
}

#[test]
fn accepted_traffic_ages_on_the_listener_clock_even_without_a_new_poll() {
    let hub = listening();
    assert_eq!(
        hub.indicators(&hub.snapshot(false), Instant::now()),
        [Listening; 4]
    );
    burst(&hub);
    let snap = hub.snapshot(false);
    let now = Instant::now();
    let lights = |ms| hub.indicators(&snap, now + Duration::from_millis(ms));
    assert_eq!(lights(0), [Receiving; 4]);
    assert_eq!(lights(1001), [Receiving, Receiving, Listening, Receiving]);
    assert_eq!(lights(2001), [Receiving, Receiving, Listening, Listening]);
    assert_eq!(lights(6001), [Listening; 4]);
    assert_eq!(hub.poll_snapshot().commands.len(), 2);
    assert!(hub.poll_snapshot().commands.is_empty());
}

#[test]
fn rejected_frames_never_light_up_the_strip_and_release_only_osc_is_valid() {
    let hub = listening();
    {
        let mut state = hub.state.lock().unwrap();
        state.apply_osc_packet(None);
        state.apply_artnet(frame(0));
        announce(&mut state, 2, "UNKNOWN");
        state.apply_prolink_event(
            ProLinkPacket::KeepAlive {
                player: 0,
                model: String::new(),
                ip: None,
            },
            IpAddr::from([192, 0, 2, 1]),
        );
    }
    let invalid = hub.poll_snapshot();
    assert_eq!((invalid.osc_packets, invalid.osc_dropped), (1, 1));
    assert_eq!(hub.indicators(&invalid, Instant::now()), [Listening; 4]);
    hub.state.lock().unwrap().apply_osc_packet(Some(Vec::new()));
    let released = hub.poll_snapshot();
    assert!(released.commands.is_empty());
    assert_eq!(hub.indicators(&released, Instant::now())[2], Receiving);
}

#[test]
fn stage_exit_does_not_count_as_activity_or_hide_other_devices() {
    let hub = listening();
    {
        let mut state = hub.state.lock().unwrap();
        announce(&mut state, 2, "DISCOVERER_HOWDY_");
        announce(&mut state, 3, "DISCOVERER_HOWDY_");
        announce(&mut state, 2, "DISCOVERER_EXIT_");
    }
    assert_eq!(
        hub.indicators(&hub.snapshot(false), Instant::now())[1],
        Receiving
    );
    announce(&mut hub.state.lock().unwrap(), 3, "DISCOVERER_EXIT_");
    assert_eq!(
        hub.indicators(&hub.snapshot(false), Instant::now())[1],
        Listening
    );
}

#[test]
fn stale_windows_do_not_survive_counter_rollback_rebinding_or_a_dj_toggle() {
    let mut hub = listening();
    burst(&hub);
    burst(&hub);
    let snap = hub.snapshot(false);
    let now = Instant::now();
    let mut rollback = snap.clone();
    rollback.prolink_packets -= 1;
    rollback.stagelinq_packets -= 1;
    rollback.osc_packets -= 1;
    rollback.artnet_packets -= 1;
    assert_eq!(hub.indicators(&rollback, now), [Listening; 4]);
    assert_eq!(listening().indicators(&snap, now), [Listening; 4]);
    {
        let mut state = hub.state.lock().unwrap();
        state.reset_dj();
        hub.dj_epoch = state.dj_epoch;
    }
    for window in [snap, hub.snapshot(false)] {
        assert_eq!(
            hub.indicators(&window, now),
            [Listening, Listening, Receiving, Receiving]
        );
    }
    hub.ports.osc_7000 = PortBindStatus::PortBusy(7000);
    let latest = hub.snapshot(false);
    assert_eq!(hub.indicators(&latest, now)[2], Off);
    hub.running.store(false, Ordering::Relaxed);
    assert_eq!(hub.indicators(&latest, now), [Off; 4]);
}
