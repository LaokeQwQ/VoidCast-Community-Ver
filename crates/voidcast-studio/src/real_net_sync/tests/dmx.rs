//! Offline packet-to-show integration. No networking or live output.
use super::*;
use crate::dmx::{DmxBinding, DmxPatch, DmxPreset, DmxRouter, DmxTarget};
use crate::workspace::StudioWorkspace;
use DmxTarget::*;

fn hub() -> RealNetSyncHub {
    let mut h = fixture_hub();
    h.ports.artnet_6454 = PortBindStatus::Listening(6454);
    h.state.lock().unwrap().ports = h.ports.clone();
    h
}

fn send(h: &RealNetSyncHub, u: u16, data: &[u8]) {
    let frame = parse_artnet_packet(&build_artnet_dmx_packet(0, u, data)).unwrap();
    h.state
        .lock()
        .unwrap()
        .apply_artnet_from(frame, IpAddr::from([192, 0, 2, 7]));
}

fn run(h: &RealNetSyncHub, router: &mut DmxRouter, ws: &mut StudioWorkspace) -> (usize, usize) {
    h.poll_snapshot()
        .apply_controls_with_dmx(ws, false, Default::default(), |_| false, router)
}

fn live(targets: &[DmxTarget]) -> DmxRouter {
    let mut router = DmxRouter::default();
    for (i, &target) in targets.iter().enumerate() {
        assert!(router.patch(DmxPatch {
            binding: DmxBinding {
                universe: 7,
                channel: i as u16 + 1,
                target
            },
            footprint: 1,
            offset: 0,
            fine: false,
        }));
    }
    router.set_manual(false);
    router
}

#[test]
fn wire_rejects_reserved_address_old_version_bad_length_and_trailing_bytes() {
    let good = build_artnet_dmx_packet(1, 0x7fff, &[1, 2, 3]);
    let frame = parse_artnet_packet(&good).unwrap();
    assert_eq!(frame.universe, 32767);
    assert_eq!(&frame.dmx[..4], &[1, 2, 3, 0]);
    for (index, value) in [
        (9, 0x97),
        (11, 13),
        (15, 0x80),
        (17, 0),
        (17, 1),
        (17, 2),
        (17, 3),
    ] {
        let mut bad = good.clone();
        bad[index] = value;
        assert!(parse_artnet_packet(&bad).is_none());
    }
    let mut odd = good;
    odd[17] = 3;
    odd.pop();
    assert!(parse_artnet_packet(&odd).is_none());
}

#[test]
fn all_faders_reach_real_stable_rows_and_use_the_effects_native_range() {
    let h = hub();
    let mut ws = StudioWorkspace::new();
    let mut router = DmxRouter::default();
    assert!(router.preset(DmxPreset::Faders, 3, 1));
    let sparse = ws.clip_matrix.layer_opacity[2];
    send(&h, 3, &[0; 8]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert!(router.manual());
    assert_eq!(router.value(3, 8), Some(0));
    router.set_manual(false);
    send(&h, 3, &[0; 8]);
    send(&h, 3, &[51, 102, 255, 153, 204, 51, 102, 255]);
    send(&h, 4, &[0; 8]);
    let snap = h.poll_snapshot();
    assert_eq!(snap.artnet_universe, 4);
    assert_eq!(
        snap.apply_controls_with_dmx(&mut ws, false, Default::default(), |_| false, &mut router),
        (0, 0)
    );
    assert_eq!(ws.arena.master_opacity, 0.2);
    assert_eq!(ws.arena.crossfader, 0.4);
    assert_eq!(
        &ws.clip_matrix.layer_opacity[..5],
        &[1., 0.6, sparse, 0.8, 0.2]
    );
    let fx = &ws.arena.effects_stack[0];
    assert_eq!(fx.opacity, 0.4);
    assert_eq!(
        fx.param_value,
        crate::fx::CONTROLS[fx.kind_id as usize].value(1.0)
    );
    assert_eq!(router.value(3, 8), Some(255));
    assert_eq!(router.value(4, 8), Some(0));
}

#[test]
fn two_edges_between_polls_and_osc_keep_packet_order_without_refiring() {
    let h = hub();
    let mut ws = StudioWorkspace::new();
    let mut router = live(&[
        ClipSpeed,
        ClipTrigger(0, 1),
        MasterOpacity,
        ColumnTrigger(2),
    ]);
    send(&h, 7, &[0; 4]);
    send(&h, 7, &[255, 255, 102, 0]);
    h.state
        .lock()
        .unwrap()
        .apply_osc_commands(vec![NetSyncCommand::SetMasterOpacity(0.9)]);
    send(&h, 7, &[255, 0, 51, 0]);
    assert_eq!(h.snapshot(false).commands.len(), 0);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.selected_clip, Some((0, 1)));
    assert_eq!(ws.clip_transport((0, 1)).unwrap().speed, 4.);
    assert_eq!(ws.arena.master_opacity, 0.2);
    let generation = ws.running_slot(0).unwrap().transport.generation;
    send(&h, 7, &[255, 255, 51, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    let relaunched = ws.running_slot(0).unwrap().transport.generation;
    assert_ne!(generation, relaunched);
    send(&h, 7, &[255, 255, 51, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.running_slot(0).unwrap().transport.generation, relaunched);
    send(&h, 7, &[255, 255, 51, 255]);
    send(&h, 7, &[255, 255, 51, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.active_column, Some(2));
}

#[test]
fn blocked_queue_and_stale_listener_never_replay_into_the_desk() {
    let h = hub();
    let mut ws = StudioWorkspace::new();
    ws.arena.crossfader = 0.25;
    let mut router = live(&[ColumnTrigger(1), Crossfader]);
    send(&h, 7, &[0, 0]);
    run(&h, &mut router, &mut ws);
    let old = ws.arena.active_column;
    send(&h, 7, &[255, 255]);
    let mut blocked = h.poll_snapshot();
    blocked.observe_blocked_dmx(&mut router, ws.arena.project_generation);
    assert_eq!(router.value(7, 2), Some(255));
    assert_eq!(blocked.discard_controls(), 0);
    send(&h, 7, &[255, 255]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.active_column, old);
    assert_eq!(ws.arena.crossfader, 0.25);
    send(&h, 7, &[0, 51]);
    send(&h, 7, &[255, 102]);
    let late = h.poll_snapshot();
    drop(h);
    assert_eq!(
        late.apply_controls_with_dmx(&mut ws, true, Default::default(), |_| false, &mut router),
        (0, 0)
    );
    assert_eq!(ws.arena.active_column, old);
    assert_eq!(ws.arena.crossfader, 0.25);
    assert!(router.manual());
}

#[test]
fn missing_media_or_locked_fx_rejects_the_whole_packet_not_osc_tally() {
    let h = hub();
    let mut ws = decoder_fixture();
    let mut router = live(&[MasterOpacity, ClipTrigger(2, 8)]);
    let before = ws.arena.master_opacity;
    send(&h, 7, &[0, 0]);
    send(&h, 7, &[51, 255]);
    let result = h.poll_snapshot().apply_controls_with_dmx(
        &mut ws,
        true,
        Default::default(),
        |key| key == (3, 8),
        &mut router,
    );
    assert_eq!(result, (0, 1));
    assert_eq!(ws.arena.master_opacity, before);

    let mut ws = StudioWorkspace::new();
    ws.enter_on_air().unwrap();
    let before = (ws.arena.master_opacity, ws.arena.effects_stack[0].opacity);
    let mut router = live(&[MasterOpacity, FxOpacity(0)]);
    send(&h, 7, &[0, 0]);
    send(&h, 7, &[51, 255]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 1));
    assert_eq!(
        (ws.arena.master_opacity, ws.arena.effects_stack[0].opacity),
        before
    );
}

#[test]
fn overflow_cannot_replay_a_go_or_eat_an_independent_osc_fade() {
    let h = hub();
    let mut router = live(&[ColumnTrigger(2)]);
    let mut ws = StudioWorkspace::new();
    let old = ws.arena.active_column;
    send(&h, 7, &[0, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    send(&h, 7, &[255, 0]);
    h.state
        .lock()
        .unwrap()
        .apply_osc_commands(vec![NetSyncCommand::SetMasterOpacity(0.17); MAX_QUEUED - 1]);
    send(&h, 7, &[0, 0]);
    assert!(!h.snapshot(false).dmx_overrun);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 1));
    send(&h, 7, &[255, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.master_opacity, 0.17);
    assert_eq!(ws.arena.active_column, old);
}

#[test]
fn duplicate_unsequenced_batch_cannot_retrigger_a_clip() {
    let h = hub();
    let mut router = live(&[ClipTrigger(0, 1)]);
    let mut ws = StudioWorkspace::new();
    send(&h, 7, &[0, 0]);
    send(&h, 7, &[255, 0]);
    send(&h, 7, &[0, 0]);
    let snap = h.poll_snapshot();
    assert_eq!(
        snap.apply_controls_with_dmx(&mut ws, false, Default::default(), |_| false, &mut router),
        (0, 0)
    );
    let generation = ws.running_slot(0).unwrap().transport.generation;
    assert_eq!(
        snap.clone().apply_controls_with_dmx(
            &mut ws,
            false,
            Default::default(),
            |_| false,
            &mut router
        ),
        (0, 0)
    );
    assert_eq!(ws.running_slot(0).unwrap().transport.generation, generation);
}

#[test]
fn art_sync_is_an_atomic_visual_commit_even_when_it_arrives_on_the_next_tick() {
    let h = hub();
    let mut ws = StudioWorkspace::new();
    let mut router = live(&[MasterOpacity]);
    assert!(router.patch(DmxPatch {
        binding: DmxBinding {
            universe: 8,
            channel: 1,
            target: ClipTrigger(0, 19)
        },
        footprint: 1,
        offset: 0,
        fine: false,
    }));
    router.set_manual(false);
    let sync = |ip: u8| {
        h.state
            .lock()
            .unwrap()
            .apply_sync(b"Art-Net\0\0\x52\0\x0e\0\0", IpAddr::from([192, 0, 2, ip]))
    };
    let before = ws.arena.master_opacity;
    send(&h, 7, &[0, 0]);
    send(&h, 8, &[0, 0]);
    sync(7);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    send(&h, 7, &[51, 0]);
    send(&h, 8, &[255, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.master_opacity, before);
    sync(8);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    // This Sync has no new DMX in the snapshot. An empty clip on U8
    // rejects U7's accompanying fader in the same transaction.
    sync(7);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 1));
    assert_eq!(ws.arena.master_opacity, before);
    send(&h, 7, &[102, 0]);
    send(&h, 8, &[0, 0]);
    sync(7);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.master_opacity, 0.4);
    send(&h, 7, &[255, 0]);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    router.set_manual(true);
    sync(7);
    assert_eq!(run(&h, &mut router, &mut ws), (0, 0));
    assert_eq!(ws.arena.master_opacity, 0.4);
}

#[test]
fn truncated_wrong_opcode_version_and_nonzero_sync_aux_are_not_commands() {
    let mut state = fixture_state();
    let good = b"Art-Net\0\0\x52\0\x0e\0\0";
    let src = IpAddr::from([192, 0, 2, 4]);
    state.apply_sync(&good[..13], src);
    for (idx, byte) in [(0, 0), (9, 0x50), (11, 13), (12, 1), (13, 1)] {
        let mut data = *good;
        data[idx] = byte;
        state.apply_sync(&data, src);
    }
    assert!(state.commands.is_empty());
    state.apply_sync(good, src);
    assert_eq!(state.commands.len(), 1);
    assert_eq!(state.artnet_packets, 0);
    assert_eq!(state.dmx_events, 1);
}

/// Real listener and desk dispatch. The system clock matters here: a queued
/// packet older than the live guard is deliberately not a valid test frame.
#[test]
#[ignore = "real-time UDP, loopback interfaces and ephemeral ports only"]
fn art_loopback_keeps_sixteen_bit_sync_clock_and_handoff_independent() {
    use crate::timecode::{Follower, Source, Status};
    use std::net::{Ipv4Addr, UdpSocket};
    use std::time::{Duration, Instant};
    let h = RealNetSyncHub::start_ephemeral();
    let port = h.ports_status().artnet_6454.bound_port().expect("loopback");
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let emit = |bytes: &[u8]| {
        assert_eq!(
            socket.send_to(bytes, (Ipv4Addr::LOCALHOST, port)).unwrap(),
            bytes.len()
        );
    };
    let packet = |seq, hi, lo| build_artnet_dmx_packet(seq, 7, &[0, 0, hi, lo]);
    let sync = b"Art-Net\0\0\x52\0\x0e\0\0";
    let wait = |n: u64| {
        let stop = Instant::now() + Duration::from_secs(2);
        while h.snapshot(false).dmx_events < n {
            assert!(Instant::now() < stop, "missing ArtDmx or ArtSync");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let patch = DmxPatch {
        binding: DmxBinding {
            universe: 7,
            channel: 1,
            target: LayerOpacity(1),
        },
        footprint: 4,
        offset: 2,
        fine: true,
    };
    let mut ws = StudioWorkspace::new();
    let mut router = DmxRouter::default();
    assert!(router.patch(patch));
    router.set_manual(false);
    let initial = ws.clip_matrix.layer_opacity[1];
    emit(&packet(254, 0, 0));
    emit(sync);
    wait(2);
    run(&h, &mut router, &mut ws);
    assert_eq!(router.raw_value(patch), Some(0));
    emit(&packet(255, 128, 31));
    wait(3);
    run(&h, &mut router, &mut ws);
    assert_eq!(ws.clip_matrix.layer_opacity[1], initial);
    emit(sync);
    wait(4);
    run(&h, &mut router, &mut ws);
    let held = f32::from(0x801f_u16) / 65535.;
    assert!((ws.clip_matrix.layer_opacity[1] - held).abs() < 0.00001);
    assert_eq!(router.raw_value(patch), Some(0x801f));

    // Master timecode shares the socket, but is not a DMX heartbeat,
    // an ArtSync, or an instruction to change the show.
    let sender = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut follower = Follower::default();
    follower.select(Source::ArtNet, Instant::now());
    follower.choose_art_sender(Some(sender), Instant::now());
    let mut time = *b"Art-Net\0\0\x97\0\x0e\0\0\x00\x00\x00\x01\x01";
    for n in 0..=11 {
        time[14] = n;
        emit(&time);
        std::thread::sleep(Duration::from_millis(40));
        let snap = h.snapshot(false);
        assert_eq!((snap.artnet_packets, snap.dmx_events), (2, 4));
        let sample = follower.art_sample(snap.art_timecode, &snap.art_senders);
        follower.update(sample, Instant::now());
        if follower.position(Instant::now()).is_some() {
            break;
        }
    }
    assert_eq!(follower.status(Instant::now()), Status::Locked);
    assert_eq!(router.raw_value(patch), Some(0x801f));
    // Release after receiving a pending DMX packet, before the sync edge.
    emit(&packet(1, 255, 255));
    wait(5);
    run(&h, &mut router, &mut ws);
    router.set_manual(true);
    emit(sync);
    wait(6);
    run(&h, &mut router, &mut ws);
    assert_eq!(router.raw_value(patch), Some(65535));
    assert!((ws.clip_matrix.layer_opacity[1] - held).abs() < 0.00001);
    std::thread::sleep(Duration::from_millis(270));
    assert_eq!(follower.status(Instant::now()), Status::Lost);
    assert!(follower.position(Instant::now()).is_none());
}
