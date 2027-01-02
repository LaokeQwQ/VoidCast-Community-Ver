//! VoidCast Tier 2 Native GPU ShadCN Studio (`voidcast-studio`).
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).

#![cfg_attr(all(windows, feature = "gpui-ui"), windows_subsystem = "windows")]

include!("model_modules.rs");
pub mod community;
pub mod dj_assist;
pub mod file_browser;
pub mod preview;
pub mod show_file;
pub mod source_catalog;
pub mod telemetry;
pub mod transfer;
#[cfg(feature = "gpui-ui")]
mod stage_soak;
pub mod win_icon;

#[cfg(feature = "gpui-ui")]
pub mod gpui_app;
#[cfg(feature = "gpui-ui")]
pub mod song_analysis;
#[cfg(feature = "gpui-ui")]
pub mod gpu_preview;
#[cfg(feature = "gpui-ui")]
pub mod hub_client;
#[cfg(feature = "gpui-ui")]
pub mod icons;
#[cfg(feature = "gpui-ui")]
pub mod playback;
#[cfg(feature = "gpui-ui")]
pub mod stage_output;
#[cfg(feature = "gpui-ui")]
mod voidpkg;
#[cfg(feature = "gpui-ui")]
pub mod widgets;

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
    i18n::APP_NAME.to_string()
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

#[cfg(feature = "gpui-ui")]
fn startup_mode(
    cli: &[String], demo_splash: bool, demo_on_air: bool, capture_authoring: bool,
) -> gpui_app::StartupMode {
    use gpui_app::StartupMode::*;
    if demo_splash {
        // Keep the deterministic screenshot/demo independent of normal startup.
        DemoSplash72
    } else if demo_on_air || capture_authoring || cli.iter().any(|a| a == "--no-splash") {
        NoSplash
    } else {
        AnimatedSplash
    }
}

fn main() -> ExitCode {
    let Ok(args) = env::args_os().map(|s| s.into_string()).collect::<Result<Vec<_>, _>>() else {
        eprintln!("voidcast-studio: expected UTF-8 command-line arguments");
        return ExitCode::FAILURE;
    };
    let cli = args.get(1..).unwrap_or_default();
    if cli.iter().any(|arg| arg.starts_with("--stage-soak")) {
        #[cfg(feature = "gpui-ui")]
        return stage_soak::run(cli);
        #[cfg(not(feature = "gpui-ui"))]
        {
            eprintln!("Stage soak requires a Studio build with gpui-ui");
            return ExitCode::from(2);
        }
    }
    // Packaging probes the binary that will actually ship. Do not construct
    // the Studio, load drivers or read local preferences to answer this.
    if cli.iter().any(|arg| arg == "--edition") {
        if cli.len() != 1 {
            return ExitCode::FAILURE;
        }
        let edition = "community";
        println!("{edition}");
        return ExitCode::SUCCESS;
    }
    #[cfg(all(target_os = "macos", feature = "gpui-ui"))]
    if cli.iter().any(|arg| arg == "--check-ndi-discovery") {
        return if cli.len() == 1 && gpui_app::check_discovery() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if cli.iter().any(|arg| arg == "--audio-backends") {
        if cli.len() != 1 {
            return ExitCode::FAILURE;
        }
        let mut compiled = Vec::new();
        if cfg!(all(windows, feature = "gpui-ui")) {
            compiled.extend(["dshow", "wasapi", "system-output", "app-output"]);
        }
        if cfg!(all(target_os = "macos", feature = "gpui-ui")) {
            compiled.extend(["coreaudio", "system-output", "app-output"]);
        }
        if compiled.is_empty() {
            compiled.push("none");
        }
        println!("{}", compiled.join(","));
        return ExitCode::SUCCESS;
    }
    if show_file::inspect::requested(cli) {
        return match show_file::inspect::run(cli, std::io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("voidcast-studio: {err}");
                ExitCode::FAILURE
            }
        };
    }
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

    let captures = [cap_splash.as_ref(), cap_authoring.as_ref(), cap_onair.as_ref()];
    if let Some(path) = captures.iter().flatten().next() {
        if !cfg!(all(feature="gpui-ui", target_os="windows")) || cli.iter().filter(|s|s.starts_with("--capture-")).count()!=1 {
            eprintln!("Expected one Windows GPUI capture mode");
            return ExitCode::FAILURE;
        }
        let path = std::path::Path::new(path);
        if !path.extension().is_some_and(|ext|ext.eq_ignore_ascii_case("png"))
            || !resolume::plain_path(path) || path.exists() {
            eprintln!("Expected a new, local .png capture path without links");
            return ExitCode::FAILURE;
        }
    }

    let demo_on_air = args.iter().any(|a| a == "--demo-on-air") || cap_onair.is_some();
    let demo_splash = args.iter().any(|a| a == "--demo-splash") || cap_splash.is_some();
    let locale = parse_lang_arg(&args);
    let window_title = parse_title_arg(&args);

    #[cfg(not(feature = "gpui-ui"))]
    let theme = StudioTheme::dark_studio();
    let mut ws = StudioWorkspace::new();
    ws.apply_default_scene();
    #[cfg(not(feature = "gpui-ui"))]
    if demo_on_air {
        let _ = ws.enter_on_air();
    }

    #[cfg(feature = "gpui-ui")]
    {
        let startup = startup_mode(cli, demo_splash, demo_on_air, cap_authoring.is_some());
        let capture_path = cap_splash.or(cap_authoring).or(cap_onair);
        let bank = TelemetryBank::seeded_demo(demo_on_air);
        if gpui_app::launch_native_studio(
            ws,
            bank,
            window_title,
            startup,
            demo_on_air,
            locale,
            capture_path,
        ) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    }

    #[cfg(not(feature = "gpui-ui"))]
    {
        let _ = (demo_splash, locale, cap_splash, cap_authoring, cap_onair);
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

#[cfg(all(test, feature = "gpui-ui"))]
#[test]
fn interactive_startup_does_not_change_direct_capture_or_demo_modes() {
    use gpui_app::StartupMode::*;
    assert_eq!(startup_mode(&[], false, false, false), AnimatedSplash);
    let explicit = ["--splash".into(), "--lang=en".into()];
    assert_eq!(startup_mode(&explicit, false, false, false), AnimatedSplash);
    let skip = ["--splash".into(), "--no-splash".into()];
    assert_eq!(startup_mode(&skip, false, false, false), NoSplash);
    assert_eq!(startup_mode(&explicit, false, true, false), NoSplash);
    assert_eq!(startup_mode(&explicit, false, false, true), NoSplash);
    assert_eq!(startup_mode(&skip, true, false, false), DemoSplash72);
}
