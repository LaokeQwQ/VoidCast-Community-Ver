//! VoidCast Tier 0 Freeze-Hold Output Keeper CLI entry.

use voidcast_abi::{TelemetryFrame64, VOIDCAST_ABI_VERSION};
use voidcast_presenter::output::{
    OutputAction, OutputTargetPlatform, PresentMode, SurfaceTick, VirtualOutput,
    select_present_mode,
};
use voidcast_presenter::recovery::{
    PresentedOutput, RecoveryConfig, RecoveryStateMachine,
};

fn run_self_test() -> Result<(), String> {
    if core::mem::size_of::<TelemetryFrame64>() != 64 {
        return Err("TelemetryFrame64 size mismatch".to_string());
    }

    let mut sm = RecoveryStateMachine::new(RecoveryConfig::default());
    sm.on_frame_received(1);
    sm.on_heartbeat_miss();
    sm.on_heartbeat_miss();
    match sm.on_heartbeat_miss() {
        PresentedOutput::FreezeHold {
            frame_seq: 1,
            missed_frames: 3,
        } => {}
        other => return Err(format!("unexpected freeze-hold state: {:?}", other)),
    }
    sm.on_frame_received(2);
    for _ in 0..10 {
        sm.tick(50.0);
    }
    if !matches!(
        sm.tick(0.0),
        PresentedOutput::Live { frame_seq: 2 }
    ) {
        return Err("crossfade did not complete to Live".to_string());
    }

    let mut out = VirtualOutput::new(
        "EDID-SELF-TEST",
        "DP-1",
        1920,
        1080,
        OutputTargetPlatform::current(),
        true,
    );
    if out.handle_surface_tick(SurfaceTick::Lost) != OutputAction::RunOffscreenVirtual {
        return Err("Lost surface tick did not switch to OffscreenVirtual".to_string());
    }
    out.reattach_by_edid("EDID-SELF-TEST", "DP-2", 1920, 1080)
        .map_err(|e| e.to_string())?;

    if select_present_mode(OutputTargetPlatform::MacOs, true) != PresentMode::Fifo {
        return Err("macOS present mode violated no-Mailbox invariant".to_string());
    }

    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let self_test = args.iter().any(|a| a == "--self-test");
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let version = args.iter().any(|a| a == "--version");

    if version {
        println!(
            "voidcast-presenter 0.1.0 (abi=0x{:08x})",
            VOIDCAST_ABI_VERSION
        );
        return;
    }

    if self_test || dry_run || args.is_empty() {
        match run_self_test() {
            Ok(()) => {
                let mode = if self_test {
                    "self-test"
                } else if dry_run {
                    "dry-run"
                } else {
                    "keeper-ready"
                };
                println!(
                    "voidcast-presenter {} OK (abi=0x{:08x}, freeze-hold=3f, crossfade=500ms)",
                    mode, VOIDCAST_ABI_VERSION
                );
            }
            Err(err) => {
                eprintln!("voidcast-presenter FAILED: {}", err);
                std::process::exit(1);
            }
        }
        return;
    }

    eprintln!("unknown arguments: {:?}", args);
    std::process::exit(2);
}
