//! Headless compatibility check for a three-packet OSC show.
//! Prints an ephemeral loopback port, then verifies dispatch and Program state.
//! Run with an external sender, e.g. the companion Go integration test.

// The receiver deliberately does not start the GUI, playback or disk workers.
#![allow(dead_code, unused_imports)]

// Import the model at crate root so its normal crate-relative paths work
// with --no-default-features and under GUI-enabled workspace tests alike.
include!("../src/model_modules.rs");

use real_net_sync::{NetSyncCommand::*, RealNetSyncHub};
use std::io::{self, Write};
use std::time::{Duration, Instant};

fn main() {
    let mut ws = workspace::StudioWorkspace::new();
    // Start dark, with non-target values. A parsed but unapplied OSC command
    // must not accidentally match the fixture via Studio's normal defaults.
    ws.eject_all_arena_layers();
    ws.arena.bpm = 104.0;
    ws.arena.crossfader = 0.25;
    ws.arena.master_opacity = 0.6;
    ws.enter_on_air().unwrap();

    let hub = RealNetSyncHub::start_ephemeral();
    let status = hub.ports_status();
    let port = status
        .osc_7000
        .bound_port()
        .expect("could not bind OSC loopback");
    println!("{port}");
    io::stdout().flush().unwrap();

    let start = Instant::now();
    let mut commands = vec![];
    loop {
        let mut snapshot = hub.poll_snapshot();
        assert_eq!(snapshot.osc_dropped, 0);
        assert_eq!(
            snapshot.apply_controls(&mut ws),
            0,
            "rejected: {:?}",
            snapshot.commands
        );
        commands.append(&mut snapshot.commands);
        if snapshot.osc_packets >= 3 {
            assert_eq!(snapshot.osc_packets, 3);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{commands:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        commands,
        vec![
            TriggerColumn(0),
            SetTempoBpm(128.0),
            SetMasterOpacity(0.9),
            TriggerClip {
                layer: 1,
                col: 2,
                active: true
            },
            SetCrossfader(0.5),
            SetLayerOpacity {
                layer: 3,
                value: 0.8
            },
            SetLayerOpacity {
                layer: 3,
                value: 0.2
            },
        ]
    );

    assert_eq!(workspace::STAGE_COLUMNS, 20);
    assert_eq!(ws.arena.selected_clip, Some((1, 2)));
    // Column 1 put L1/L3/L4 on Program; the next clip replaced only L2.
    for (layer, column) in [(0, 0), (1, 2), (3, 0), (4, 0)] {
        assert!(ws.clip_matrix.slot(layer, column).unwrap().active);
    }
    assert!(!ws.clip_matrix.slot(1, 0).unwrap().active);
    assert_eq!(ws.clip_matrix.layer_opacity[4], 0.2);
    assert_eq!(ws.arena.master_opacity, 0.9);
    assert_eq!(ws.arena.crossfader, 0.5);
    assert_eq!(ws.arena.bpm, 128.0);
    assert_eq!(hub.poll_snapshot().master_bpm, 128.0);
}
