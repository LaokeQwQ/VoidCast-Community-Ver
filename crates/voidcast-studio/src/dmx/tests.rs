use super::*;
use crate::real_net_sync::{ArtNetDmxFrame, NetSyncCommand::*};
use DmxTarget::*;

fn row(universe: u16, channel: u16, target: DmxTarget) -> DmxPatch {
    DmxPatch {
        binding: DmxBinding {
            universe,
            channel,
            target,
        },
        footprint: 1,
        offset: 0,
        fine: false,
    }
}

fn packet(at: Instant, universe: u16, seq: u8, ip: u8, port: u8, data: &[u8]) -> Arc<ArtNetSample> {
    let mut dmx = [0; 512];
    dmx[..data.len()].copy_from_slice(data);
    Arc::new(ArtNetSample {
        received: at,
        source: IpAddr::from([192, 0, 2, ip]),
        frame: ArtNetDmxFrame {
            sequence: seq,
            physical: port,
            universe,
            channels_len: data.len(),
            dmx,
        },
    })
}

fn push(router: &mut DmxRouter, sample: Arc<ArtNetSample>) -> Vec<NetSyncCommand> {
    let mut commands = Vec::new();
    router.receive(&sample, sample.received, &mut commands);
    commands
}

#[test]
fn fixture_bounds_collisions_and_preset_transactions() {
    let mut router = DmxRouter::default();
    let address = row(0x7fff, 509, MasterOpacity);
    let master = DmxPatch {
        footprint: 4,
        offset: 2,
        fine: true,
        ..address
    };
    assert_eq!(master.coarse(), 511);
    assert!(router.patch(master));
    assert!(router.can_patch(master));
    for conflict in [
        row(0x7fff, 509, Crossfader), // reserved even when no control uses it
        row(0x7fff, 512, Crossfader),
        DmxPatch {
            footprint: 4,
            offset: 3,
            ..row(0x7fff, 509, Crossfader)
        },
        DmxPatch {
            footprint: 5,
            ..address
        },
        DmxPatch {
            footprint: 4,
            offset: 3,
            fine: true,
            ..address
        },
        DmxPatch {
            footprint: 0,
            ..address
        },
        DmxPatch {
            footprint: u16::MAX,
            offset: u16::MAX,
            ..address
        },
        row(0, 0, Crossfader),
        row(0, 513, Crossfader),
        row(32768, 1, Crossfader),
        row(0, 1, ClipTrigger(4, 0)),
        row(0, 1, ColumnTrigger(60)),
        row(0, 1, FxParameter(8)),
    ] {
        assert!(!router.can_patch(conflict), "{conflict:?}");
        assert!(!router.patch(conflict));
        assert_eq!(router.patches(), &[master]);
    }
    assert!(router.patch(DmxPatch {
        footprint: 4,
        offset: 0,
        fine: true,
        ..row(0x7fff, 509, Crossfader)
    }));
    assert!(router.patch(row(0, 512, LayerOpacity(1))));
    assert!(!router.can_preset(DmxPreset::Playback, 0, 505));
    let before = router.export_json();
    assert!(!router.preset(DmxPreset::Playback, 0, 505));
    assert!(!router.preset(DmxPreset::Faders, 0, 506));
    assert_eq!(router.export_json(), before);
    // Replacing those same targets is legal; no stale fragment of the old fixture.
    assert!(router.preset(DmxPreset::Faders, 0, 505));
    assert!(router.preset(DmxPreset::Playback, 1, 505));
    assert_eq!(router.patches().len(), 16);
    assert_eq!(router.patches()[15].coarse(), 512);
    router.remove(ColumnTrigger(7));
    assert_eq!(router.patches().len(), 15);
    router.clear();
    assert!(router.patches().is_empty());
}

#[test]
fn profile_round_trip_excludes_live_state_and_rejects_partial_imports() {
    let mut router = DmxRouter::default();
    assert!(router.patch(DmxPatch {
        footprint: 12,
        offset: 1,
        fine: true,
        ..row(45, 500, ClipSpeed)
    }));
    let ip = IpAddr::from([192, 0, 2, 9]);
    router.set_source(Some(ip));
    router.set_manual(false);
    let before = router.export_json();
    assert!(!router.manual());
    let mut file: serde_json::Value = serde_json::from_str(&before).unwrap();
    let duplicate = file["patches"][0].clone();
    file["patches"].as_array_mut().unwrap().push(duplicate);
    for broken in [
        file.to_string(),
        before.replace("\"version\": 1", "\"version\": 99"),
        before.replace("192.0.2.9", "0.0.0.0"),
        before.replace("\"footprint\": 12", "\"footprint\": 14"),
        before.replace("\"offset\": 1", "\"offset\": 11"),
        before.replace("\"fine\": true", "\"live\": true"),
        "{}".into(),
        " ".repeat(256 * 1024 + 1),
    ] {
        assert!(!router.import_json(&broken));
        assert_eq!(router.export_json(), before);
        assert!(!router.manual());
    }
    assert!(router.import_json(&before));
    assert_eq!(router.preferred_source(), Some(ip));
    assert_eq!(router.export_json(), before);
    assert!(router.manual());
    assert!(router.sources().is_empty());
}

#[test]
fn learn_is_universe_scoped_cumulative_and_only_a_candidate() {
    let mut router = DmxRouter::default();
    router.learn(ClipTrigger(2, 3), 44);
    assert_eq!(router.learning(), Some(ClipTrigger(2, 3)));
    for (u, data) in [
        (44, [99, 201]),
        (43, [0, 55]),
        (43, [200, 255]),
        (44, [101, 199]),
        (44, [102, 198]),
    ] {
        assert!(push(&mut router, packet(Instant::now(), u, 0, 9, 1, &data)).is_empty());
        assert_eq!(router.learned(), None);
    }
    push(
        &mut router,
        packet(Instant::now(), 44, 0, 9, 1, &[100, 197]),
    );
    assert_eq!(router.learning(), None);
    assert_eq!(
        router.learned(),
        Some(row(44, 2, ClipTrigger(2, 3)).binding)
    );
    assert!(router.patches().is_empty());
    assert!(router.manual());
    assert_eq!(router.value(44, 0), None);
    assert_eq!(router.value(44, 2), Some(197));
    assert_eq!(router.value(44, 3), None);
    assert!(router.online(44));
    assert_eq!(router.source(44), Some(IpAddr::from([192, 0, 2, 9])));
    router.cancel_learn();
    assert!(router.learned().is_none());
}

#[test]
fn sixteen_bit_channels_share_one_frame_and_never_synthesize_a_missing_tail() {
    let mut router = DmxRouter::default();
    let fine = DmxPatch {
        footprint: 2,
        fine: true,
        ..row(7, 2, MasterOpacity)
    };
    assert!(router.patch(fine));
    router.set_manual(false);
    let mut sample = |data: &[u8]| push(&mut router, packet(Instant::now(), 7, 0, 4, 0, data));
    assert!(sample(&[0, 1, 0, 0]).is_empty());
    assert_eq!(
        sample(&[0, 1, 2, 0]),
        vec![SetMasterOpacity(258.0 / 65535.0)]
    );
    assert!(sample(&[0, 0]).is_empty());
    assert!(sample(&[0, 203, 9, 0]).is_empty());
    assert_eq!(sample(&[0, 255, 255, 0]), vec![SetMasterOpacity(1.)]);
    assert_eq!(router.raw_value(fine), Some(u16::MAX));
}

#[test]
fn sequence_wrap_duplicate_out_of_order_zero_and_physical_source_lock() {
    let mut router = DmxRouter::default();
    assert!(router.patch(row(5, 1, Crossfader)));
    router.set_manual(false);
    let mut sample = |seq, ip, port, v| {
        push(
            &mut router,
            packet(Instant::now(), 5, seq, ip, port, &[v, 0]),
        )
    };
    assert!(sample(254, 7, 1, 0).is_empty());
    assert!(sample(255, 7, 2, 255).is_empty());
    assert!(sample(255, 8, 1, 255).is_empty());
    assert_eq!(sample(255, 7, 1, 255), vec![SetCrossfader(1.)]);
    assert!(sample(255, 7, 1, 0).is_empty());
    assert!(sample(254, 7, 1, 0).is_empty());
    assert_eq!(sample(1, 7, 1, 0), vec![SetCrossfader(0.)]);
    assert!(sample(255, 7, 1, 255).is_empty());
    assert_eq!(sample(0, 7, 1, 255), vec![SetCrossfader(1.)]);
    assert_eq!(sample(0, 7, 1, 0), vec![SetCrossfader(0.)]);
    assert_eq!(router.sources().len(), 2);
    router.set_source(Some(IpAddr::from([192, 0, 2, 8])));
    assert!(router.manual());
    push(&mut router, packet(Instant::now(), 5, 1, 7, 1, &[255, 0]));
    assert!(!router.online(5));
    push(&mut router, packet(Instant::now(), 5, 1, 8, 1, &[25, 0]));
    assert_eq!(router.value(5, 1), Some(25));
}

#[test]
fn no_synthetic_go_after_loss_stall_manual_or_project_change() {
    let mut router = DmxRouter::default();
    assert!(router.patch(row(0, 1, ColumnTrigger(1))));
    router.set_manual(false);
    let start = Instant::now();
    router.begin_batch(5, 31, true, start);
    for (millis, value, expected) in [
        (0, 255, false),
        (1, 0, false),
        (2, 127, false),
        (3, 128, true),
        (4, 127, false),
        (5, 128, false),
        (6, 96, false),
        (7, 129, true),
        (8, 0, false),
        (3000, 255, false),
        (3001, 255, false),
        (3002, 0, false),
        (3003, 255, true),
    ] {
        let next = packet(
            start + Duration::from_millis(millis),
            0,
            0,
            7,
            1,
            &[value, 0],
        );
        let actions = push(&mut router, next);
        assert_eq!(
            actions,
            if expected {
                vec![TriggerColumn(1)]
            } else {
                vec![]
            }
        );
    }
    let at = start + Duration::from_secs(4);
    let mut events = Vec::new();
    router.receive(
        &packet(at, 0, 0, 7, 1, &[0, 0]),
        at + Duration::from_millis(301),
        &mut events,
    );
    assert!(events.is_empty());
    assert!(push(
        &mut router,
        packet(at + Duration::from_millis(302), 0, 0, 7, 1, &[255, 0])
    )
    .is_empty());
    router.set_manual(true);
    assert!(push(
        &mut router,
        packet(at + Duration::from_millis(303), 0, 0, 7, 1, &[0, 0])
    )
    .is_empty());
    router.set_manual(false);
    router.begin_batch(6, 31, true, at);
    assert!(router.manual());
    router.set_manual(false);
    router.begin_batch(6, 32, true, at);
    assert!(router.manual());
}

#[test]
fn fine_faders_end_on_512_and_priority_streams_survive_a_full_monitor() {
    let mut router = DmxRouter::default();
    assert!(router.preset(DmxPreset::FineFaders, 3000, 497));
    assert!(!router.can_preset(DmxPreset::FineFaders, 3000, 498));
    for (i, p) in router.patches().iter().enumerate() {
        assert_eq!(p.coarse(), 497 + i as u16 * 2);
        assert!(p.fine);
    }
    router.learn(ClipSpeed, 3001);
    for u in 0..MAX_STREAMS as u16 {
        push(&mut router, packet(Instant::now(), u, 1, 7, 1, &[0, 0]));
    }
    push(&mut router, packet(Instant::now(), 3000, 1, 7, 1, &[0, 0]));
    push(&mut router, packet(Instant::now(), 3001, 1, 7, 1, &[0, 0]));
    push(
        &mut router,
        packet(Instant::now(), 3001, 2, 7, 1, &[0, 127]),
    );
    assert_eq!(router.streams.len(), MAX_STREAMS);
    assert!(router.online(3000));
    assert_eq!(router.learned(), Some(row(3001, 2, ClipSpeed).binding));
}

#[test]
fn shipped_input_maps_match_the_channel_chart_and_play_on_the_real_router() {
    for (json, width) in [
        (
            include_str!("../../../../docs/dmx/VoidCast-16.voiddmx.json"),
            16,
        ),
        (
            include_str!("../../../../docs/dmx/VoidCast-32.voiddmx.json"),
            32,
        ),
    ] {
        let mut router = DmxRouter::default();
        assert!(router.import_json(json));
        assert!(router.manual());
        assert_eq!(router.preferred_source(), None);
        let high_res = width == 32;
        let mut expected = vec![
            MasterOpacity,
            Crossfader,
            LayerOpacity(0),
            LayerOpacity(1),
            LayerOpacity(2),
            LayerOpacity(3),
            FxOpacity(0),
            FxParameter(0),
        ];
        if high_res {
            expected.push(ClipSpeed);
        }
        expected.extend((0..8).map(ColumnTrigger));
        if high_res {
            expected.extend((0..4).map(|row| ClipTrigger(row, 0)));
        }
        let mut offset = 0;
        let mut data = vec![0u8; width];
        let mut commands = vec![];
        assert_eq!(router.patches().len(), expected.len());
        for (i, target) in expected.into_iter().enumerate() {
            let fine = high_res && i < 9;
            let patch = router.patches()[i];
            assert_eq!(patch.binding, row(0, 1, target).binding);
            assert_eq!(patch.footprint, width as u16);
            assert_eq!(patch.offset, offset as u16);
            assert_eq!(patch.fine, fine);
            data[offset] = 0x96;
            offset += 1;
            if fine {
                data[offset] = 0x34;
                offset += 1;
            }
            let value = if fine {
                0x9634 as f32 / 65535.
            } else {
                0x96 as f32 / 255.
            };
            commands.push(target.command(value));
        }
        router.set_manual(false);
        assert!(push(
            &mut router,
            packet(Instant::now(), 0, 1, 7, 0, &vec![0; width])
        )
        .is_empty());
        assert_eq!(
            push(&mut router, packet(Instant::now(), 0, 2, 7, 0, &data)),
            commands
        );
        let mut reread = DmxRouter::default();
        assert!(reread.import_json(&router.export_json()));
        assert_eq!(reread.patches(), router.patches());
        assert!(reread.manual());
    }
}

#[test]
fn art_sync_keeps_the_latest_value_per_universe_and_returns_to_immediate_mode() {
    let mut r = DmxRouter::default();
    assert!(r.patch(row(5, 1, MasterOpacity)));
    assert!(r.patch(row(8, 1, Crossfader)));
    r.set_manual(false);
    let base = Instant::now();
    let t = |ms: u64| base + Duration::from_millis(ms);
    let source = IpAddr::from([192, 0, 2, 3]);
    let other = IpAddr::from([192, 0, 2, 9]);
    let frame = |ms, u, v| packet(t(ms), u, 0, 3, 4, &[v, 0]);
    let mut out = vec![];
    // No prior ArtDmx: a stray clock cannot delay the initial show.
    r.receive_sync(source, t(0), t(0), &mut out);
    push(&mut r, frame(1, 5, 0));
    push(&mut r, frame(2, 8, 0));
    assert_eq!(push(&mut r, frame(3, 5, 51)), vec![SetMasterOpacity(0.2)]);
    r.receive_sync(source, t(4), t(4), &mut out);
    assert!(push(&mut r, frame(20, 5, 102)).is_empty());
    assert!(push(&mut r, frame(21, 8, 153)).is_empty());
    assert!(push(&mut r, frame(22, 5, 255)).is_empty());
    r.receive_sync(other, t(30), t(30), &mut out);
    assert!(out.is_empty());
    r.receive_sync(source, t(33), t(33), &mut out);
    assert_eq!(out, vec![SetMasterOpacity(1.), SetCrossfader(0.6)]);
    out.clear();
    r.receive_sync(source, t(40), t(40), &mut out);
    assert!(out.is_empty());
    // Loss: no final buffered changes and no GO on the first new frame.
    assert!(push(&mut r, frame(1900, 5, 0)).is_empty());
    assert!(push(&mut r, frame(3800, 5, 102)).is_empty());
    assert!(push(&mut r, frame(4040, 5, 153)).is_empty());
    assert_eq!(
        push(&mut r, frame(4041, 5, 204)),
        vec![SetMasterOpacity(0.8)]
    );
}

#[test]
fn art_sync_meters_track_accepted_frames_during_manual_and_ignore_other_ports() {
    let mut r = DmxRouter::default();
    let at = Instant::now();
    let source = IpAddr::from([192, 0, 2, 4]);
    let t = |ms: u64| at + Duration::from_millis(ms);
    // Use real monitor time, no sleeping.
    let Some(start) = at.checked_sub(Duration::from_millis(40)) else {
        return;
    };
    push(&mut r, packet(start, 12, 1, 4, 9, &[10, 0]));
    push(&mut r, packet(at, 12, 2, 4, 9, &[25, 0]));
    push(&mut r, packet(at, 12, 3, 4, 10, &[255, 0]));
    assert_eq!(r.physical(12), Some(9));
    assert_eq!(r.last_seen(12), Some(at));
    assert_eq!(r.value(12, 1), Some(25));
    assert!(r.source_conflict(12));
    assert!((r.rate(12).unwrap() - 25.).abs() < 0.01);
    let mut out = vec![];
    r.receive_sync(source, t(0), t(0), &mut out);
    assert!(r.sync_active(12));
    assert!(r.manual() && out.is_empty());
    r.disconnect();
    assert!(!r.sync_active(12));
    assert_eq!(r.last_seen(12), None);
}

#[test]
fn art_sync_short_tail_cannot_restore_a_stale_edge_or_fader_pair() {
    let mut r = DmxRouter::default();
    assert!(r.patch(row(7, 1, MasterOpacity)));
    assert!(r.patch(DmxPatch {
        footprint: 2,
        fine: true,
        ..row(7, 2, Crossfader)
    }));
    assert!(r.patch(row(7, 4, ColumnTrigger(1))));
    r.set_manual(false);
    let now = Instant::now();
    let source = IpAddr::from([192, 0, 2, 3]);
    let mut out = Vec::new();
    let baseline = packet(now, 7, 1, 3, 0, &[0; 4]);
    push(&mut r, Arc::clone(&baseline));
    r.receive_sync(source, now, now, &mut out);
    push(&mut r, packet(now, 7, 2, 3, 0, &[51, 255]));
    push(&mut r, packet(now, 7, 3, 3, 0, &[255; 4]));
    r.receive_sync(source, now, now, &mut out);
    assert_eq!(baseline.channels().len(), 4);
    assert_eq!(out, vec![SetMasterOpacity(1.)]);
    out.clear();
    push(&mut r, packet(now, 7, 4, 3, 0, &[255, 0, 0, 96]));
    r.receive_sync(source, now, now, &mut out);
    assert_eq!(out, vec![SetCrossfader(0.)]);
    out.clear();
    push(&mut r, packet(now, 7, 5, 3, 0, &[255, 0, 0, 128]));
    r.receive_sync(source, now, now, &mut out);
    assert_eq!(out, vec![TriggerColumn(1)]);
}

#[test]
fn art_sync_two_interleaved_senders_commit_only_their_own_universes() {
    let mut r = DmxRouter::default();
    assert!(r.patch(row(5, 1, MasterOpacity)));
    assert!(r.patch(row(6, 1, Crossfader)));
    r.set_manual(false);
    let now = Instant::now();
    let (a, b) = (IpAddr::from([192, 0, 2, 1]), IpAddr::from([192, 0, 2, 2]));
    let mut out = Vec::new();
    push(&mut r, packet(now, 5, 1, 1, 0, &[0, 0]));
    r.receive_sync(a, now, now, &mut out);
    push(&mut r, packet(now, 5, 2, 1, 0, &[255, 0]));
    push(&mut r, packet(now, 6, 1, 2, 0, &[0, 0]));
    r.receive_sync(a, now, now, &mut out);
    assert_eq!(out, vec![SetMasterOpacity(1.)]);
    out.clear();
    r.receive_sync(b, now, now, &mut out);
    assert!(push(&mut r, packet(now, 5, 3, 1, 0, &[0, 0])).is_empty());
    assert!(push(&mut r, packet(now, 6, 2, 2, 0, &[255, 0])).is_empty());
    r.receive_sync(b, now, now, &mut out);
    r.receive_sync(a, now, now, &mut out);
    r.receive_sync(a, now, now, &mut out);
    assert_eq!(out, vec![SetCrossfader(1.), SetMasterOpacity(0.)]);
}

#[test]
fn art_sync_loss_does_not_consume_another_direct_sources_go() {
    let mut r = DmxRouter::default();
    assert!(r.patch(row(5, 1, MasterOpacity)));
    assert!(r.patch(row(6, 1, ColumnTrigger(1))));
    r.set_manual(false);
    let now = Instant::now();
    let t = |ms: u64| now + Duration::from_millis(ms);
    let mut out = Vec::new();
    push(&mut r, packet(now, 5, 1, 1, 0, &[0, 0]));
    r.receive_sync(IpAddr::from([192, 0, 2, 1]), now, now, &mut out);
    push(&mut r, packet(t(3998), 6, 1, 2, 0, &[0, 0]));
    assert_eq!(
        push(&mut r, packet(t(4001), 6, 2, 2, 0, &[255, 0])),
        vec![TriggerColumn(1)]
    );
}

#[test]
fn art_sync_manual_takeover_and_rearm_discard_pending_go() {
    let mut r = DmxRouter::default();
    assert!(r.patch(row(0, 1, ColumnTrigger(0))));
    r.set_manual(false);
    let now = Instant::now();
    let a = IpAddr::from([192, 0, 2, 3]);
    let mut out = Vec::new();
    push(&mut r, packet(now, 0, 1, 3, 0, &[0, 0]));
    r.receive_sync(a, now, now, &mut out);
    push(&mut r, packet(now, 0, 2, 3, 0, &[255, 0]));
    r.set_manual(true);
    r.receive_sync(a, now, now, &mut out);
    r.set_manual(false);
    let resumed = Instant::now();
    push(&mut r, packet(resumed, 0, 3, 3, 0, &[255, 0]));
    r.receive_sync(a, resumed, resumed, &mut out);
    assert!(out.is_empty());
    push(&mut r, packet(resumed, 0, 4, 3, 0, &[0, 0]));
    r.receive_sync(a, resumed, resumed, &mut out);
    push(&mut r, packet(resumed, 0, 5, 3, 0, &[255, 0]));
    r.receive_sync(a, resumed, resumed, &mut out);
    assert_eq!(out, vec![TriggerColumn(0)]);
}

#[test]
fn learn_pair_preserves_coarse_address_across_fine_rollover() {
    let mut r = DmxRouter::default();
    let patch = DmxPatch {
        footprint: 4,
        offset: 1,
        fine: true,
        ..row(7, 1, Crossfader)
    };
    r.learn_patch(patch);
    let now = Instant::now();
    push(&mut r, packet(now, 7, 1, 3, 0, &[0, 31, 255, 0]));
    push(&mut r, packet(now, 7, 2, 3, 0, &[0, 32, 0, 0]));
    assert_eq!(r.learned(), None); // only one 16-bit count, not a 255-step move
    push(&mut r, packet(now, 7, 3, 3, 0, &[255, 32, 3, 0]));
    assert_eq!(r.learned(), Some(row(7, 2, Crossfader).binding));
    assert!(r.manual());
    assert!(r.patches().is_empty());
}
