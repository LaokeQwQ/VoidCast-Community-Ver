//! VoidCast Tier 2 Native GPU ShadCN Studio (`voidcast-studio`).
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).

pub mod file_browser;
#[cfg(feature = "gpui-ui")]
pub mod gpui_app;
#[cfg(feature = "gpui-ui")]
pub mod gpu_preview;
pub mod i18n;
#[cfg(feature = "gpui-ui")]
pub mod icons;
pub mod preview;
pub mod real_midi;
pub mod real_net_sync;
#[cfg(feature = "gpui-ui")]
pub mod stage_output;
pub mod telemetry;
pub mod theme;
#[cfg(feature = "gpui-ui")]
pub mod widgets;
pub mod win_icon;
pub mod workspace;

use std::env;
use std::process::ExitCode;

use preview::{write_drop_oldest_frame, AlignedShmStorage, ShmPreviewConsumer};
use telemetry::TelemetryBank;
use theme::{Color, StudioTheme};
use voidcast_abi::{
    ShmRingHeader, TelemetryFrame64, PIXEL_FORMAT_BGRA8_UNORM, TELEMETRY_MODE_ON_AIR,
    VOIDCAST_TELEMETRY_MAGIC,
};
use workspace::{GraphNodeKind, StudioError, StudioMode, StudioWorkspace};

fn run_self_test() -> Result<(), String> {
    // 1. Verify WCAG 2.1 AA across Dark Studio + Warm Light themes (Redline R2)
    let dark = StudioTheme::dark_studio();
    dark.verify_wcag_aa().map_err(|e| e.join("; "))?;
    let light = StudioTheme::warm_light();
    light.verify_wcag_aa().map_err(|e| e.join("; "))?;

    // Verify Redline R2 counter-check: #faf9f5 on #d97757 fails AA
    let cr_bad = Color::hex(0xfaf9f5).contrast_ratio(dark.palette.primary);
    if cr_bad >= 4.5 {
        return Err(format!("expected #faf9f5 on #d97757 < 4.5, got {cr_bad:.2}"));
    }

    // 2. Verify Zero-Alloc 60Hz Telemetry Bank
    let mut bank = TelemetryBank::new();
    let frame = TelemetryFrame64 {
        magic: VOIDCAST_TELEMETRY_MAGIC,
        version: 1,
        mode: TELEMETRY_MODE_ON_AIR,
        frame_seq: 600,
        frame_time_us: 16_667,
        gpu_time_us: 4_200,
        vram_used_mb: 1_240,
        vram_limit_mb: 3_584,
        audio_clock_ns: 10_000_000_000,
        master_bpm_x100: 12_800,
        active_layers: 4,
        dropped_frames: 0,
        health_flags: 0x1,
        reserved: [0; 12],
    };
    if !bank.ingest(&frame) {
        return Err("telemetry bank rejected valid TelemetryFrame64".into());
    }

    // 3. Verify Drop-Oldest SHM Preview Consumer
    let hdr = ShmRingHeader {
        width: 4,
        height: 2,
        stride: 16,
        slot_count: 3,
        pixel_format: PIXEL_FORMAT_BGRA8_UNORM,
        ..Default::default()
    };
    let mut shm = AlignedShmStorage::new(hdr).map_err(|e| e.to_string())?;
    for seq in 1..=5 {
        write_drop_oldest_frame(&mut shm, seq, &[seq as u8; 32]);
    }
    let mut consumer = ShmPreviewConsumer::new();
    let mut frame_buf = Vec::with_capacity(32);
    let meta = consumer
        .poll_latest(&shm, &mut frame_buf)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "expected preview frame".to_string())?;
    if meta.write_seq != 5 || meta.skipped_frames != 4 {
        return Err(format!("unexpected SHM drop-oldest state: {meta:?}"));
    }

    // 4. Verify Authoring -> On-Air Lock & >=48px hit targets (Redline R7)
    let mut ws = StudioWorkspace::new();
    if ws.clip_matrix.total_slots() < 500 {
        return Err("expected >=500 virtualized clip matrix slots".into());
    }
    ws.enter_on_air().map_err(|e| e.to_string())?;
    if ws.mode != StudioMode::OnAir || !ws.verify_on_air_hit_targets() {
        return Err("On-Air mode or >=48px hit target check failed".into());
    }
    match ws.add_graph_node(GraphNodeKind::Top, "Blocked", 0.0, 0.0) {
        Err(StudioError::OnAirLocked { .. }) => {}
        other => return Err(format!("expected OnAirLocked, got {other:?}")),
    }

    println!(
        "voidcast-studio self-test PASS: WCAG AA OK (Dark+Light), TelemetryBank FPS={:.1}, SHM seq={} skipped={}, ClipSlots={}, OnAirLock=OK",
        bank.latest().fps,
        meta.write_seq,
        meta.skipped_frames,
        ws.clip_matrix.total_slots(),
    );
    Ok(())
}

fn parse_title_arg(args: &[String]) -> String {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if let Some(val) = arg.strip_prefix("--title=") {
            if !val.is_empty() {
                return val.to_string();
            }
        } else if arg == "--title" {
            if let Some(val) = iter.next() {
                if !val.is_empty() {
                    return val.clone();
                }
            }
        }
    }
    "VoidCast Studio".to_string()
}

fn parse_lang_arg(args: &[String]) -> i18n::Locale {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if let Some(val) = arg.strip_prefix("--lang=") {
            if let Some(loc) = i18n::Locale::from_arg(val) {
                return loc;
            }
        } else if arg == "--lang" {
            if let Some(val) = iter.next() {
                if let Some(loc) = i18n::Locale::from_arg(val) {
                    return loc;
                }
            }
        }
    }
    i18n::Locale::default()
}

fn parse_capture_arg(args: &[String], flag: &str, default_path: &str) -> Option<String> {
    for arg in args.iter().skip(1) {
        if arg == flag {
            return Some(default_path.to_string());
        }
        if let Some(val) = arg.strip_prefix(&format!("{flag}=")) {
            if !val.is_empty() {
                return Some(val.to_string());
            }
            return Some(default_path.to_string());
        }
    }
    None
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        return match run_self_test() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("voidcast-studio self-test FAILED: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let cap_splash = parse_capture_arg(
        &args,
        "--capture-splash",
        "assets/screenshots/voidcast-splash.png",
    );
    let cap_authoring = parse_capture_arg(
        &args,
        "--capture-authoring",
        "assets/screenshots/voidcast-studio-authoring.png",
    );
    let cap_onair = parse_capture_arg(
        &args,
        "--capture-onair",
        "assets/screenshots/voidcast-studio-onair.png",
    );

    let demo_on_air = args.iter().any(|a| a == "--demo-on-air") || cap_onair.is_some();
    let demo_splash = args.iter().any(|a| a == "--demo-splash") || cap_splash.is_some();
    let no_splash = args.iter().any(|a| a == "--no-splash") || cap_authoring.is_some();
    let locale = parse_lang_arg(&args);
    let window_title = parse_title_arg(&args);

    let theme = StudioTheme::dark_studio();
    let mut ws = StudioWorkspace::new();
    ws.apply_default_scene();
    if demo_on_air {
        let _ = ws.enter_on_air();
    }

    #[cfg(feature = "gpui-ui")]
    {
        let startup = if demo_splash {
            gpui_app::StartupMode::DemoSplash72
        } else if no_splash || demo_on_air {
            gpui_app::StartupMode::NoSplash
        } else {
            gpui_app::StartupMode::AnimatedSplash
        };
        let capture_path = cap_splash.or(cap_authoring).or(cap_onair);
        let bank = TelemetryBank::seeded_demo(demo_on_air);
        gpui_app::launch_native_studio(
            theme,
            ws,
            bank,
            window_title,
            startup,
            locale,
            capture_path,
        );
        ExitCode::SUCCESS
    }

    #[cfg(not(feature = "gpui-ui"))]
    {
        let _ = (demo_splash, no_splash, locale, cap_splash, cap_authoring, cap_onair);
        println!(
            "VoidCast Studio ({:?}, title={}) core ready: {} virtualized clip slots, mode={:?}, primary={} (enable `--features gpui-ui` for native GPUI+gpui-component window)",
            theme.mode,
            window_title,
            ws.clip_matrix.total_slots(),
            ws.mode,
            theme.palette.primary,
        );
        ExitCode::SUCCESS
    }
}
