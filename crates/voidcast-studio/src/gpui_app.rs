//! Native Resolume Arena 7 Industrial Desktop Application (`gpui` + `gpui-component`).
//!
//! Zero WebView, Zero Chromium, Zero ShadCN rounded cards.
//! Wired 100% end-to-end to real engines:
//! - `voidcast_native::media::LocalMediaPlayer` (PNG/JPG/GIF/HAP/FFmpeg -> `upload_layer_texture`)
//! - `voidcast_native::renderer::OffscreenStageRenderer` (RTX 3050 DX12 + 4-corner Slice Warp)
//! - `crate::real_midi::{RealMidiHost, UserMidiRouter}` (OS hardware `midir` + MIDI Learn + LED)
//! - `crate::real_net_sync::RealNetSyncHub` (UDP Pro DJ Link / StageLinQ / OSC / Art-Net)
//! - `crate::file_browser::LocalFileBrowser` (real OS filesystem explorer)
//! - `crate::stage_output::{StageOutputChannel, enumerate_displays}` (real multi-monitor output)

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, point, prelude::*, px, size, AnyElement, App, BoxShadow, Context, Div, Entity,
    FocusHandle, Focusable, FontWeight, ImageSource, KeyDownEvent, ObjectFit, PathPromptOptions,
    Render, RenderImage, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt, DropdownMenu as _, PopupMenuItem};
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex, Root, Sizable as _};

use crate::file_browser::{FileEntryKind, LocalFileBrowser};
use crate::gpu_preview::{load_png_as_render_image, GpuPreviewPipeline};
use crate::i18n::{strings, Locale, Strings};
use crate::icons::{icon_svg, StudioAssets};
use crate::real_midi::{MidiAction, MidiBindMode, MidiBinding, MidiMsgKind, MidiTarget, RealMidiHost, UserMidiRouter};
use crate::real_net_sync::{LiveNetSyncSnapshot, NetDeckProtocol, NetSyncCommand, RealNetSyncHub};
use crate::stage_output::{enumerate_displays, StageOutputChannel};
use crate::telemetry::TelemetryBank;
use crate::theme::{
    sync_gpui_component_theme, to_gpui_hsla_alpha, to_gpui_rgb, Color, StudioPalette, StudioTheme,
};
use crate::widgets::{
    cdj_waveform_canvas, compact_inline_fader, horizontal_crossfader, horizontal_stereo_vu_canvas,
    interactive_clip_timeline, interactive_slice_warp_canvas, recessed_slider, rotary_knob_widget,
    CompactFaderSpec, ParamDragId, RecessedSliderSpec, RotaryKnobSpec,
};
use crate::win_icon;
use crate::workspace::{
    ArenaBrowserTab, ArenaInspectorTab, AutopilotMode, BeatSnapMode, BlendMode, ClipPlayMode,
    CrossfaderBus, EffectClipKind, ModSource, OutputSlice, StudioMode, StudioWorkspace,
    TriggerStyle,
};

/// 4 Broadcast Layers displayed top-to-bottom (`L4 全局特效`, `L3 空间光束`, `L2 几何律动`, `L1 主背景`).
const WORKSPACE_LAYERS_TOP_TO_BOTTOM: [usize; 4] = [4, 3, 1, 0];
const VISIBLE_COLS: usize = 10;
const LAYER_STRIP_WIDTH_PX: f32 = 220.0;
const SPLASH_DURATION_SECS: f32 = 2.0;
const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/brand/voidcast-logo.png");

/// Controls whether the application boots through the animated GPU Splash Screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    AnimatedSplash,
    DemoSplash72,
    NoSplash,
}

#[inline]
const fn shader_title(shader_id: u8, s: &Strings) -> &'static str {
    s.shader_names_short[(shader_id % 12) as usize]
}

#[inline]
const fn shader_full_title(shader_id: u8, s: &Strings) -> &'static str {
    s.shader_names_full[(shader_id % 12) as usize]
}

#[inline]
const fn shader_beat_tag(shader_id: u8, s: &Strings) -> &'static str {
    s.shader_beat_tags[(shader_id % 12) as usize]
}

#[inline]
const fn fx_clip_title(fx: EffectClipKind, s: &Strings) -> &'static str {
    s.fx_clip_names[(fx as usize) % 5]
}

#[inline]
const fn ui_layer_name(model_layer_idx: usize, s: &Strings) -> &'static str {
    match model_layer_idx {
        0 => s.layer_names[0],
        1 => s.layer_names[1],
        3 => s.layer_names[2],
        4 => s.layer_names[3],
        _ => s.layer_names[1],
    }
}

#[inline]
const fn localized_blend_label(blend: BlendMode, s: &Strings) -> &'static str {
    match blend {
        BlendMode::Alpha => s.blend_alpha,
        BlendMode::Add => s.blend_add,
        BlendMode::Screen => s.blend_screen,
        BlendMode::Multiply => s.blend_multiply,
        BlendMode::FiftyAdd => s.blend_50add,
        BlendMode::LumaKey => s.blend_luma_key,
    }
}

#[inline]
fn format_mm_ss(sec: f32) -> String {
    let total = sec.max(0.0).round() as u32;
    format!("{:02}:{:02}", total / 60, total % 60)
}

#[inline]
fn format_smpte(total_frames: u64, fps: f32) -> String {
    let fps_u = (fps.round() as u64).max(24);
    let ff = total_frames % fps_u;
    let total_sec = total_frames / fps_u;
    let ss = total_sec % 60;
    let mm = (total_sec / 60) % 60;
    let hh = (total_sec / 3600) % 24;
    format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
}

#[inline]
fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[inline]
fn flat_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: Color,
    fg: Color,
    border: Color,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(1.0))
        .px(px(5.0))
        .py(px(1.5))
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .flex_shrink_0()
        .cursor_pointer()
        .child(label.into())
}

#[inline]
fn arena_square_btn(
    id: impl Into<SharedString>,
    size_px: f32,
    bg: Color,
    border: Color,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .w(px(size_px))
        .h(px(size_px))
        .flex()
        .items_center()
        .justify_center()
        .bg(to_gpui_rgb(bg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(1.0))
        .flex_shrink_0()
        .cursor_pointer()
}

#[inline]
fn led_dot(active: bool, on_color: Color, p: StudioPalette) -> Div {
    div()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(3.0))
        .bg(to_gpui_rgb(if active { on_color } else { p.arena_well() }))
        .border_1()
        .border_color(to_gpui_rgb(if active { on_color } else { p.arena_seam() }))
        .flex_shrink_0()
}

/// Flat 20px Resolume Arena 7 dock panel header (`#292929` + 1px `#111111` bottom seam).
fn arena_panel_header(
    title: impl Into<SharedString>,
    right_el: Option<AnyElement>,
    p: StudioPalette,
) -> Div {
    let mut bar = h_flex()
        .w_full()
        .h(px(20.0))
        .flex_shrink_0()
        .bg(to_gpui_rgb(p.arena_header()))
        .border_b_1()
        .border_color(to_gpui_rgb(Color::hex(0x111111)))
        .px(px(6.0))
        .justify_between()
        .items_center()
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.arena_text()))
                .truncate()
                .child(title.into()),
        );
    if let Some(r) = right_el {
        bar = bar.child(r);
    }
    bar
}

/// Flat 18px collapsible Resolume section header (`▾ 视频变换`).
fn arena_section_header(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    expanded: bool,
    right_label: Option<SharedString>,
    p: StudioPalette,
) -> gpui::Stateful<Div> {
    let mut row = h_flex()
        .id(id.into())
        .w_full()
        .h(px(18.0))
        .flex_shrink_0()
        .bg(to_gpui_rgb(p.arena_header()))
        .border_t_1()
        .border_b_1()
        .border_color(to_gpui_rgb(p.arena_seam()))
        .px(px(5.0))
        .justify_between()
        .items_center()
        .cursor_pointer()
        .child(
            h_flex()
                .items_center()
                .gap(px(4.0))
                .child(icon_svg(
                    if expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    px(10.0),
                    p.arena_muted(),
                ))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(title.into()),
                ),
        );
    if let Some(rl) = right_label {
        row = row.child(
            div()
                .font_family("Consolas")
                .text_size(px(9.0))
                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                .child(rl),
        );
    }
    row
}

fn default_user_midi_router() -> UserMidiRouter {
    fn make_cc(ch: u8, num: u8, target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: ch,
            kind: MidiMsgKind::ControlChange,
            number: num,
            mode: MidiBindMode::Absolute,
            pickup: true,
            invert: false,
            min: 0.0,
            max: 1.0,
            target,
            led_active_vel: 127,
            led_idle_vel: 12,
        }
    }
    fn make_note(ch: u8, num: u8, target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: ch,
            kind: MidiMsgKind::NoteOn,
            number: num,
            mode: MidiBindMode::Value,
            pickup: false,
            invert: false,
            min: 0.0,
            max: 1.0,
            target,
            led_active_vel: 127,
            led_idle_vel: 12,
        }
    }

    let mut router = UserMidiRouter::new();
    router.upsert_binding(make_cc(1, 14, MidiTarget::MasterOpacity));
    router.upsert_binding(make_cc(1, 15, MidiTarget::Crossfader));
    router.upsert_binding(make_cc(1, 1, MidiTarget::LayerOpacity(0)));
    router.upsert_binding(make_cc(1, 2, MidiTarget::LayerOpacity(1)));
    router.upsert_binding(make_cc(1, 3, MidiTarget::LayerOpacity(3)));
    router.upsert_binding(make_cc(1, 4, MidiTarget::LayerOpacity(4)));
    for k in 0..8usize {
        router.upsert_binding(make_cc(1, 48 + k as u8, MidiTarget::DashboardKnob(k)));
    }
    for col in 0..6u8 {
        router.upsert_binding(make_note(1, col, MidiTarget::ClipTrigger(0, col as usize)));
        router.upsert_binding(make_note(1, 16 + col, MidiTarget::ClipTrigger(1, col as usize)));
        router.upsert_binding(make_note(1, 32 + col, MidiTarget::ClipTrigger(3, col as usize)));
        router.upsert_binding(make_note(1, 48 + col, MidiTarget::ClipTrigger(4, col as usize)));
        router.upsert_binding(make_note(1, 64 + col, MidiTarget::ColumnTrigger(col as usize)));
    }
    router.upsert_binding(make_note(1, 80, MidiTarget::BpmTap));
    router.upsert_binding(make_note(1, 82, MidiTarget::Blackout));
    router.upsert_binding(make_note(1, 83, MidiTarget::Freeze));
    router
}

/// Root GPUI view powering Resolume Arena 7 style VoidCast Studio.
pub struct VoidCastStudioView {
    theme: StudioTheme,
    locale: Locale,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    gpu: GpuPreviewPipeline,
    file_browser: LocalFileBrowser,
    midi_host: RealMidiHost,
    midi_router: UserMidiRouter,
    net_sync: RealNetSyncHub,
    net_snapshot: LiveNetSyncSnapshot,
    stage_output: StageOutputChannel,
    logo_image: Option<Arc<RenderImage>>,
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    show_splash: bool,
    splash_frozen_demo: bool,
    splash_progress: f32,
    elapsed_sec: f32,
    first_frame_pending: bool,
    theme_dirty: bool,
    capture_path: Option<String>,
    capture_frames_waited: u32,
    ignore_initial_demo_clip_cmd: bool,
    last_media_error: Option<String>,
}

impl Focusable for VoidCastStudioView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Launch configuration passed into [`VoidCastStudioView::new`].
pub struct StudioLaunchConfig {
    pub theme: StudioTheme,
    pub workspace: StudioWorkspace,
    pub telemetry: TelemetryBank,
    pub gpu: GpuPreviewPipeline,
    pub startup: StartupMode,
    pub locale: Locale,
    pub capture_path: Option<String>,
}

impl VoidCastStudioView {
    pub fn new(
        cfg: StudioLaunchConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let StudioLaunchConfig {
            theme,
            mut workspace,
            telemetry,
            mut gpu,
            startup,
            locale,
            capture_path,
        } = cfg;
        let logo_image = load_png_as_render_image(LOGO_PNG_BYTES);

        let s = strings(locale);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s.search_placeholder)
                .clean_on_escape()
        });

        let samples_dir = PathBuf::from("assets/samples");
        let initial_dir = if samples_dir.is_dir() {
            samples_dir
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        let file_browser = LocalFileBrowser::new(initial_dir);

        let midi_host = RealMidiHost::new();
        let midi_router = default_user_midi_router();
        let net_sync = RealNetSyncHub::start();

        // Sync initial local media samples onto GPU textures immediately
        gpu.sync_workspace_media(&workspace);

        let is_capture = capture_path.is_some();
        let mut ignore_initial_demo_clip_cmd = false;
        if is_capture && startup == StartupMode::NoSplash {
            // Send a genuine UDP loopback burst over 127.0.0.1 so live booth waveforms come
            // directly from real parsed UDP packets.
            if net_sync.send_loopback_demo_burst().is_ok() {
                ignore_initial_demo_clip_cmd = true;
            }
            if workspace.mode == StudioMode::OnAir {
                workspace.arena.slice_warp_enabled = true;
                workspace.arena.browser_tab = ArenaBrowserTab::Outputs;
                workspace.arena.show_midi_map = true;
            }
        }
        let net_snapshot = net_sync.poll_snapshot();

        let (show_splash, splash_frozen_demo, splash_progress) = match startup {
            StartupMode::AnimatedSplash => (true, false, 0.04),
            StartupMode::DemoSplash72 => (true, true, 0.76),
            StartupMode::NoSplash => (false, false, 1.0),
        };

        let view = Self {
            theme,
            locale,
            workspace,
            telemetry,
            gpu,
            file_browser,
            midi_host,
            midi_router,
            net_sync,
            net_snapshot,
            stage_output: StageOutputChannel::new(),
            logo_image,
            search_input,
            focus_handle: cx.focus_handle(),
            show_splash,
            splash_frozen_demo,
            splash_progress,
            elapsed_sec: 0.42,
            first_frame_pending: true,
            theme_dirty: true,
            capture_path,
            capture_frames_waited: 0,
            ignore_initial_demo_clip_cmd,
            last_media_error: None,
        };
        view.start_animation_loop(cx);
        view
    }

    #[inline]
    fn tr(&self) -> &'static Strings {
        strings(self.locale)
    }

    fn start_animation_loop(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(30)).await;
            win_icon::apply_current_thread_window_icons();

            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let now = Instant::now();
                let dt = now.duration_since(last_tick).as_secs_f32().clamp(0.001, 0.1);
                last_tick = now;

                let keep_going = this
                    .update(cx, |view, cx| {
                        view.elapsed_sec += dt;
                        if view.show_splash && !view.splash_frozen_demo {
                            view.splash_progress += dt / SPLASH_DURATION_SECS;
                            if view.splash_progress >= 1.0 {
                                view.splash_progress = 1.0;
                                view.show_splash = false;
                            }
                        }

                        if !view.show_splash {
                            if !view.workspace.arena.freeze_hold {
                                view.workspace.advance_playback(dt);
                            }
                            view.poll_real_io();
                        }

                        if view.capture_path.is_some() {
                            view.capture_frames_waited += 1;
                            if view.capture_frames_waited == 10 {
                                if let Some(path) = view.capture_path.take() {
                                    #[cfg(target_os = "windows")]
                                    if let Err(err) =
                                        win_icon::capture_current_thread_window_png(&path)
                                    {
                                        eprintln!("capture failed ({path}): {err}");
                                    }
                                    #[cfg(not(target_os = "windows"))]
                                    let _ = path;
                                    cx.quit();
                                }
                            }
                        }

                        cx.notify();
                    })
                    .is_ok();

                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn poll_real_io(&mut self) {
        // 1. Drain real OS MIDI input packets (`midir`) and route through `UserMidiRouter`
        let mut midi_pkts = Vec::new();
        self.midi_host.drain_packets(&mut midi_pkts);
        for pkt in midi_pkts {
            let actions = self.midi_router.ingest_bytes(pkt.raw);
            for act in actions {
                match act {
                    MidiAction::SetFloat { target, value } => match target {
                        MidiTarget::MasterOpacity => self.workspace.arena.master_opacity = value,
                        MidiTarget::Crossfader => self.workspace.arena.crossfader = value,
                        MidiTarget::LayerOpacity(l) => {
                            let _ = self.workspace.clip_matrix.set_layer_opacity(l as u16, value);
                        }
                        MidiTarget::DashboardKnob(k) if k < 8 => {
                            self.workspace.arena.knobs[k].value = value;
                        }
                        _ => {}
                    },
                    MidiAction::StepRelative { target, delta } => match target {
                        MidiTarget::DashboardKnob(k) if k < 8 => {
                            let v = (self.workspace.arena.knobs[k].value + delta).clamp(0.0, 1.0);
                            self.workspace.arena.knobs[k].value = v;
                        }
                        _ => {}
                    },
                    MidiAction::Trigger { target, pressed } if pressed => match target {
                        MidiTarget::ClipTrigger(l, c) => {
                            let _ = self.workspace.trigger_clip_live(l as u16, c as u16);
                        }
                        MidiTarget::ColumnTrigger(c) => {
                            let _ = self.workspace.trigger_arena_column(c as u16);
                        }
                        MidiTarget::Blackout => {
                            self.workspace.arena.blackout = !self.workspace.arena.blackout;
                        }
                        MidiTarget::Freeze => {
                            self.workspace.arena.freeze_hold = !self.workspace.arena.freeze_hold;
                        }
                        _ => {}
                    },
                    MidiAction::Toggle { target } => match target {
                        MidiTarget::LayerBypass(l) => {
                            if let Some(st) = self.workspace.arena.layer_strips.get_mut(l) {
                                st.bypassed = !st.bypassed;
                            }
                        }
                        MidiTarget::Blackout => {
                            self.workspace.arena.blackout = !self.workspace.arena.blackout;
                        }
                        MidiTarget::Freeze => {
                            self.workspace.arena.freeze_hold = !self.workspace.arena.freeze_hold;
                        }
                        _ => {}
                    },
                    MidiAction::LedFeedback {
                        status,
                        data1,
                        velocity,
                    } => {
                        let _ = self.midi_host.send_led_feedback(status, data1, velocity);
                    }
                    MidiAction::Trigger { .. } => {}
                }
            }
        }

        // 2. Poll real UDP Network Sync Hub (`Pro DJ Link`, `StageLinQ`, `OSC`, `Art-Net`)
        let snap = self.net_sync.poll_snapshot();
        if snap.decks[0].online {
            let d = &snap.decks[0];
            let ui_d = &mut self.workspace.arena.pro_link.decks[0];
            if d.effective_bpm > 10.0 {
                ui_d.bpm = d.effective_bpm;
            }
            ui_d.pitch_pct = d.pitch_pct;
            ui_d.on_air = d.on_air;
            ui_d.is_master = d.master;
            ui_d.sync_locked = d.sync;
            ui_d.playing = d.playing;
            ui_d.beat_in_bar = d.beat_in_bar;
            if d.remaining_ms > 0 {
                ui_d.remaining_sec = d.remaining_ms as f32 / 1000.0;
            }
        }
        // Mirror StageLinQ (deck 2) or ProLink deck 1 into second booth strip slot
        let src_second = if snap.decks[2].online {
            &snap.decks[2]
        } else {
            &snap.decks[1]
        };
        if src_second.online {
            let ui_d2 = &mut self.workspace.arena.pro_link.decks[1];
            if src_second.effective_bpm > 10.0 {
                ui_d2.bpm = src_second.effective_bpm;
            }
            ui_d2.playing = src_second.playing;
            ui_d2.on_air = src_second.on_air;
            ui_d2.sync_locked = src_second.sync;
        }

        for cmd in &snap.commands {
            match *cmd {
                NetSyncCommand::SetMasterOpacity(v) if !self.ignore_initial_demo_clip_cmd => {
                    self.workspace.arena.master_opacity = v.clamp(0.0, 1.0);
                }
                NetSyncCommand::SetCrossfader(v) => {
                    self.workspace.arena.crossfader = v.clamp(0.0, 1.0);
                }
                NetSyncCommand::SetTempoBpm(bpm) => {
                    self.workspace.arena.bpm = bpm.clamp(40.0, 240.0);
                }
                NetSyncCommand::SetLayerOpacity { layer, value }
                    if !self.ignore_initial_demo_clip_cmd =>
                {
                    let _ = self.workspace.clip_matrix.set_layer_opacity(layer as u16, value);
                }
                NetSyncCommand::TriggerClip { layer, col, active }
                    if active && !self.ignore_initial_demo_clip_cmd =>
                {
                    let _ = self.workspace.trigger_clip_live(layer as u16, col as u16);
                }
                NetSyncCommand::TriggerColumn(c) if !self.ignore_initial_demo_clip_cmd => {
                    let _ = self.workspace.trigger_arena_column(c as u16);
                }
                _ => {}
            }
        }
        if !snap.commands.is_empty() {
            self.ignore_initial_demo_clip_cmd = false;
        }
        self.net_snapshot = snap;
    }

    fn dismiss_splash(&mut self, cx: &mut Context<Self>) {
        self.show_splash = false;
        self.splash_progress = 1.0;
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme.toggle_mode();
        self.theme_dirty = true;
        cx.notify();
    }

    fn toggle_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.locale = self.locale.toggle();
        let placeholder = self.tr().search_placeholder;
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    fn load_file_into_slot(&mut self, path: &Path, trigger_live: bool) {
        let (target_layer, target_col) = self.pick_target_slot();
        match self.gpu.load_media_for_slot(target_layer, target_col, path) {
            Ok((codec, dims)) => {
                let label = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Media")
                    .to_string();
                let path_str = path.to_string_lossy().into_owned();
                if self
                    .workspace
                    .assign_slot_media(target_layer, target_col, path_str, label, codec, dims)
                    .is_ok()
                {
                    self.last_media_error = None;
                    if trigger_live {
                        let _ = self.workspace.trigger_clip_live(target_layer, target_col);
                    }
                }
            }
            Err(err) => {
                self.last_media_error = Some(err);
            }
        }
    }

    fn pick_target_slot(&self) -> (u16, u16) {
        let layer = self.workspace.arena.selected_layer.min(4) as u16;
        if let Some((sl, sc)) = self.workspace.arena.selected_clip {
            let empty = self
                .workspace
                .clip_matrix
                .slot(sl, sc)
                .map(|s| !s.has_media)
                .unwrap_or(false);
            if empty {
                return (sl, sc);
            }
        }
        (0..VISIBLE_COLS as u16)
            .find(|&c| {
                self.workspace
                    .clip_matrix
                    .slot(layer, c)
                    .map(|s| !s.has_media)
                    .unwrap_or(false)
            })
            .map(|c| (layer, c))
            .unwrap_or((layer.min(3), 4))
    }

    fn prompt_open_local_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from(self.tr().open_local_file)),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(first) = paths.into_iter().next() {
                    let _ = this.update(cx, |view, cx| {
                        view.load_file_into_slot(&first, true);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn mount_source_to_slot(&mut self, shader_id: u8, label: &str) {
        let (l, c) = self.pick_target_slot();
        self.gpu.clear_slot_media(l, c);
        let _ = self.workspace.assign_slot_shader(l, c, shader_id, label);
    }

    fn midi_badge_for(&self, target: MidiTarget) -> (Option<SharedString>, bool) {
        if !self.workspace.arena.show_midi_map {
            return (None, false);
        }
        let is_armed = self.midi_router.armed_target() == Some(target);
        if is_armed {
            return (Some(SharedString::from(self.tr().midi_waiting_badge)), true);
        }
        let lbl = self
            .midi_router
            .describe_binding(&target)
            .unwrap_or_else(|| "+MIDI".to_string());
        (Some(SharedString::from(lbl)), false)
    }

    fn maybe_arm_midi(&mut self, target: MidiTarget) -> bool {
        if self.workspace.arena.show_midi_map {
            if self.midi_router.armed_target() == Some(target) {
                self.midi_router.cancel_learn();
            } else {
                self.midi_router.arm_learn(target);
            }
            true
        } else {
            false
        }
    }

    fn button_variant(cx: &App, bg: Color, fg: Color) -> ButtonCustomVariant {
        ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(bg).into())
            .foreground(to_gpui_rgb(fg).into())
            .hover(to_gpui_rgb(bg).into())
            .active(to_gpui_rgb(bg).into())
    }

    fn handle_global_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let key = ev.keystroke.key.as_str();
        if self.show_splash {
            if matches!(key, "escape" | "enter" | "space") {
                self.dismiss_splash(cx);
            }
            return;
        }
        if key == "escape" {
            if self.workspace.arena.show_shortcuts {
                self.workspace.arena.show_shortcuts = false;
                cx.notify();
                return;
            }
            if self.workspace.arena.show_midi_map {
                self.workspace.arena.show_midi_map = false;
                self.midi_router.cancel_learn();
                cx.notify();
            }
            return;
        }
        if key == "m" {
            self.workspace.arena.show_midi_map = !self.workspace.arena.show_midi_map;
            if !self.workspace.arena.show_midi_map {
                self.midi_router.cancel_learn();
            }
            cx.notify();
            return;
        }
        match key {
            "space" => {
                self.workspace.arena.clip_playing = !self.workspace.arena.clip_playing;
                cx.notify();
            }
            "b" => {
                self.workspace.arena.blackout = !self.workspace.arena.blackout;
                cx.notify();
            }
            "f" => {
                self.workspace.arena.freeze_hold = !self.workspace.arena.freeze_hold;
                cx.notify();
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                if let Ok(n) = key.parse::<u16>() {
                    let _ = self.workspace.trigger_arena_column(n - 1);
                    cx.notify();
                }
            }
            "0" => {
                let _ = self.workspace.trigger_arena_column(9);
                cx.notify();
            }
            _ => {}
        }
    }

    // =========================================================================
    // 1. COMMERCIAL SPLASH SCREEN (760x430)
    // =========================================================================
    fn render_splash_screen(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let pct = (self.splash_progress * 100.0).round() as u32;
        let gpu_spec = format!("{} · DirectX 12", self.gpu.adapter_name());
        let hw_line = format!("{} · DirectX 12 · 1920×1080 60fps", self.gpu.adapter_name());

        let spec_items: [(&str, SharedString); 3] = [
            (s.splash_spec_labels[0], gpu_spec.into()),
            (s.splash_spec_labels[1], s.splash_spec_sync.into()),
            (s.splash_spec_labels[2], s.splash_spec_failsafe.into()),
        ];

        let mut spec_strip = h_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .rounded(px(0.0));

        for (idx, (lbl, val)) in spec_items.into_iter().enumerate() {
            let mut cell = v_flex()
                .flex_1()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(9.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(lbl),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .truncate()
                        .child(val),
                );
            if idx < 2 {
                cell = cell.border_r_1().border_color(to_gpui_rgb(p.arena_seam()));
            }
            spec_strip = spec_strip.child(cell);
        }

        let hero_banner = div()
            .relative()
            .w_full()
            .h(px(250.0))
            .bg(to_gpui_rgb(p.arena_well()))
            .overflow_hidden()
            .when_some(self.gpu.splash_hero_image.clone(), |this, hero| {
                this.child(
                    img(ImageSource::Render(hero))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(136.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.arena_well(), 0.0), 0.0),
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.arena_well(), 0.96), 1.0),
                    )),
            )
            .child(
                h_flex()
                    .absolute()
                    .left(px(24.0))
                    .right(px(24.0))
                    .bottom(px(18.0))
                    .items_center()
                    .gap(px(14.0))
                    .when_some(self.logo_image.clone(), |this, logo| {
                        this.child(
                            img(ImageSource::Render(logo))
                                .w(px(38.0))
                                .h(px(38.0))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        v_flex()
                            .gap(px(3.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.arena_text()))
                                            .child(s.splash_title),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .bg(to_gpui_rgb(p.arena_header()))
                                            .border_1()
                                            .border_color(to_gpui_rgb(p.arena_seam()))
                                            .font_family("Consolas")
                                            .text_size(px(9.5))
                                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                            .child(s.splash_version_badge),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(s.splash_subtitle),
                            ),
                    ),
            );

        let splash_card = v_flex()
            .w(px(760.0))
            .h(px(430.0))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .rounded(px(0.0))
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x000000cc).into(),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .overflow_hidden()
            .child(hero_banner)
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .px(px(24.0))
                    .py(px(16.0))
                    .justify_between()
                    .child(spec_strip)
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(6.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.arena_text()))
                                            .child(s.splash_init_label),
                                    )
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                            .child(SharedString::from(format!("{pct}%"))),
                                    ),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(2.0))
                                    .bg(to_gpui_rgb(p.arena_well()))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(self.splash_progress.clamp(0.02, 1.0)))
                                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgb(p.arena_dim()))
                                    .child(hw_line),
                            )
                            .child(
                                flat_btn(
                                    "splash-skip-btn",
                                    s.splash_skip,
                                    p.arena_control(),
                                    p.arena_text(),
                                    p.arena_seam(),
                                )
                                .px(px(10.0))
                                .py(px(3.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_splash(cx);
                                })),
                            ),
                    ),
            );

        div()
            .id("splash-root")
            .font_family("Noto Sans SC")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.dismiss_splash(cx);
            }))
            .when_some(self.gpu.splash_backdrop_image.clone(), |this, bg_img| {
                this.child(
                    img(ImageSource::Render(bg_img))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(to_gpui_hsla_alpha(p.arena_well(), 0.78)),
            )
            .child(div().relative().child(splash_card))
    }

    // =========================================================================
    // 2. TOP NATIVE MENU BAR (22px, #242424, 1px #0e0e0e bottom)
    // =========================================================================
    fn render_top_menu_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;
        let active_deck = arena.active_deck;
        let show_test_card = arena.show_test_card;
        let show_dj = arena.show_dj_booth;
        let warp_on = arena.slice_warp_enabled;
        let show_midi_map = arena.show_midi_map;
        let view = cx.entity().clone();
        let displays = enumerate_displays(cx);

        let make_menu_btn = |idx: usize, label: &'static str| {
            let v = view.clone();
            let disp_list = displays.clone();
            Button::new(SharedString::from(format!("arena-menu-{idx}")))
                .label(label)
                .xsmall()
                .compact()
                .custom(Self::button_variant(cx, p.arena_menu_bar(), p.arena_text()))
                .dropdown_menu(move |menu, _, _| {
                    let v0 = v.clone();
                    let v1 = v.clone();
                    let v2 = v.clone();
                    let v3 = v.clone();
                    match idx {
                        0 => menu
                            .item(PopupMenuItem::new(s.menu_reset_comp).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    let _ = this.workspace.reset_composition();
                                    this.gpu.sync_workspace_media(&this.workspace);
                                    cx.notify();
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_eject_all).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    this.workspace.eject_all_arena_layers();
                                    cx.notify();
                                });
                            }))
                            .separator()
                            .item(PopupMenuItem::new(s.menu_toggle_theme).on_click(move |_, _, cx| {
                                v2.update(cx, |this, cx| {
                                    this.toggle_theme(cx);
                                });
                            })),
                        1 => menu
                            .item(
                                PopupMenuItem::new(s.starter_deck_name)
                                    .checked(active_deck == 0)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.workspace.arena.active_deck = 0;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(s.deck_2_name)
                                    .checked(active_deck == 1)
                                    .on_click(move |_, _, cx| {
                                        v1.update(cx, |this, cx| {
                                            this.workspace.arena.active_deck = 1;
                                            cx.notify();
                                        });
                                    }),
                            ),
                        2 => menu
                            .item(PopupMenuItem::new(s.menu_add_layer).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    let l = this.workspace.arena.selected_layer;
                                    this.workspace.reset_layer_transform(l);
                                    cx.notify();
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_eject_all).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    let l = this.workspace.arena.selected_layer as u16;
                                    this.workspace.eject_arena_layer(l);
                                    cx.notify();
                                });
                            })),
                        3 => menu
                            .item(PopupMenuItem::new(s.open_local_file).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    this.prompt_open_local_file(cx);
                                });
                            }))
                            .item(PopupMenuItem::new(s.ctx_clear_slot).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    if let Some((l, c)) = this.workspace.arena.selected_clip {
                                        let _ = this.workspace.clear_slot(l, c);
                                        this.gpu.clear_slot_media(l, c);
                                    }
                                    cx.notify();
                                });
                            })),
                        4 => {
                            let mut m = menu
                                .item(PopupMenuItem::new(s.open_stage_window).on_click(move |_, _, cx| {
                                    v0.update(cx, |this, cx| {
                                        let _ = this.stage_output.open_window(None, false, cx);
                                        cx.notify();
                                    });
                                }));
                            for d in &disp_list {
                                let d_idx = d.index;
                                let vd = v.clone();
                                m = m.item(
                                    PopupMenuItem::new(SharedString::from(format!(
                                        "Fullscreen -> {}",
                                        d.label
                                    )))
                                    .on_click(move |_, _, cx| {
                                        vd.update(cx, |this, cx| {
                                            let _ = this.stage_output.open_window(Some(d_idx), true, cx);
                                            cx.notify();
                                        });
                                    }),
                                );
                            }
                            m.separator()
                                .item(
                                    PopupMenuItem::new(s.adv_warp_enable)
                                        .checked(warp_on)
                                        .on_click(move |_, _, cx| {
                                            v1.update(cx, |this, cx| {
                                                this.workspace.arena.slice_warp_enabled =
                                                    !this.workspace.arena.slice_warp_enabled;
                                                this.workspace.arena.browser_tab =
                                                    ArenaBrowserTab::Outputs;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(s.menu_toggle_test_card)
                                        .checked(show_test_card)
                                        .on_click(move |_, _, cx| {
                                            v2.update(cx, |this, cx| {
                                                this.workspace.arena.show_test_card =
                                                    !this.workspace.arena.show_test_card;
                                                this.stage_output.set_test_overlay(
                                                    this.workspace.arena.show_test_card,
                                                );
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(PopupMenuItem::new(s.menu_new_slice).on_click(move |_, _, cx| {
                                    v3.update(cx, |this, cx| {
                                        let _ = this.workspace.reset_slice_warp();
                                        cx.notify();
                                    });
                                }))
                        }
                        5 => menu
                            .item(
                                PopupMenuItem::new(s.midi_map_btn)
                                    .checked(show_midi_map)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.workspace.arena.show_midi_map =
                                                !this.workspace.arena.show_midi_map;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(PopupMenuItem::new(s.menu_shortcuts).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    this.workspace.arena.show_shortcuts =
                                        !this.workspace.arena.show_shortcuts;
                                    cx.notify();
                                });
                            })),
                        _ => menu
                            .item(
                                PopupMenuItem::new(s.dj_booth_toggle)
                                    .checked(show_dj)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.workspace.arena.show_dj_booth =
                                                !this.workspace.arena.show_dj_booth;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(PopupMenuItem::new(s.menu_toggle_lang).on_click(move |_, window, cx| {
                                v1.update(cx, |this, cx| {
                                    this.toggle_locale(window, cx);
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_toggle_theme).on_click(move |_, _, cx| {
                                v2.update(cx, |this, cx| {
                                    this.toggle_theme(cx);
                                });
                            })),
                    }
                })
        };

        let mut left_group = h_flex().items_center().gap(px(4.0));
        if let Some(logo) = self.logo_image.clone() {
            left_group = left_group.child(
                img(ImageSource::Render(logo))
                    .w(px(13.0))
                    .h(px(13.0))
                    .object_fit(ObjectFit::Contain),
            );
        }
        let mut menus = h_flex().items_center().gap(px(1.0));
        for (idx, item) in s.menu_items.iter().enumerate() {
            menus = menus.child(make_menu_btn(idx, item));
        }
        left_group = left_group.child(menus);

        // Honest live hardware/protocol indicators
        let midi_live = self.midi_host.active_input_name().is_some()
            || !self.midi_router.recent_log().is_empty()
            || self.workspace.arena.show_midi_map;
        let prolink_live = self.net_snapshot.prolink_packets > 0
            || self.net_snapshot.ports.prolink_50001.is_listening();
        let stagelinq_live = self.net_snapshot.stagelinq_packets > 0
            || self.net_snapshot.ports.stagelinq_51337.is_listening();
        let osc_live =
            self.net_snapshot.osc_packets > 0 || self.net_snapshot.ports.osc_7000.is_listening();
        let dmx_live = self.net_snapshot.artnet_packets > 0
            || self.net_snapshot.ports.artnet_6454.is_listening();

        let proto_indicator = |label: &'static str, active: bool, has_traffic: bool| {
            h_flex()
                .items_center()
                .gap(px(3.0))
                .px(px(4.0))
                .child(led_dot(
                    active,
                    if has_traffic {
                        p.arena_teal_bright()
                    } else {
                        p.arena_amber()
                    },
                    p,
                ))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgb(if has_traffic {
                            p.arena_text()
                        } else {
                            p.arena_muted()
                        }))
                        .child(label),
                )
        };

        let stage_open = self.stage_output.is_open();

        let right_group = h_flex()
            .items_center()
            .gap(px(5.0))
            .child(proto_indicator(
                "MIDI",
                midi_live,
                self.midi_host.active_input_name().is_some(),
            ))
            .child(proto_indicator(
                "ProLink",
                prolink_live,
                self.net_snapshot.prolink_packets > 0,
            ))
            .child(proto_indicator(
                "StageLinQ",
                stagelinq_live,
                self.net_snapshot.stagelinq_packets > 0,
            ))
            .child(proto_indicator("OSC", osc_live, self.net_snapshot.osc_packets > 0))
            .child(proto_indicator("DMX", dmx_live, self.net_snapshot.artnet_packets > 0))
            .child(div().w(px(1.0)).h(px(12.0)).bg(to_gpui_rgb(p.arena_seam())))
            .child(
                flat_btn(
                    "top-midi-overlay",
                    s.midi_map_btn,
                    if arena.show_midi_map {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.show_midi_map {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    if arena.show_midi_map {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    },
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.show_midi_map = !this.workspace.arena.show_midi_map;
                    if !this.workspace.arena.show_midi_map {
                        this.midi_router.cancel_learn();
                    }
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "top-stage-out-btn",
                    if stage_open {
                        s.stage_out_live
                    } else {
                        s.stage_out_idle
                    },
                    if stage_open {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if stage_open {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    if stage_open {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    },
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.stage_output.is_open() {
                        this.stage_output.close();
                    } else {
                        let _ = this.stage_output.open_window(None, false, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "top-lang-btn",
                    self.locale.toggle_label(),
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_locale(window, cx);
                })),
            )
            .child(
                flat_btn(
                    "top-onair-lock-btn",
                    if is_on_air {
                        s.on_air_unlock_btn
                    } else {
                        s.on_air_lock_btn
                    },
                    if is_on_air {
                        p.arena_red()
                    } else {
                        p.arena_control()
                    },
                    if is_on_air {
                        Color::hex(0xfafafa)
                    } else {
                        p.arena_text()
                    },
                    if is_on_air {
                        p.arena_red()
                    } else {
                        p.arena_seam()
                    },
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.workspace.mode == StudioMode::OnAir {
                        this.workspace.exit_on_air();
                    } else {
                        let _ = this.workspace.enter_on_air();
                    }
                    cx.notify();
                })),
            );

        h_flex()
            .w_full()
            .h(px(23.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .border_b_1()
            .border_color(to_gpui_rgb(Color::hex(0x0e0e0e)))
            .px(px(6.0))
            .justify_between()
            .items_center()
            .child(left_group)
            .child(right_group)
    }

    // =========================================================================
    // 2B. ON-AIR LOCK TALLY STRIP (ONLY WHEN ON-AIR LOCK IS ACTIVE)
    // =========================================================================
    fn render_on_air_tally_strip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let tc = format_smpte(arena.pro_link.smpte_frames_total, arena.pro_link.smpte_fps);

        h_flex()
            .w_full()
            .h(px(22.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(Color::hex(0x2a0d10)))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_red()))
            .px(px(8.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .bg(to_gpui_rgb(p.arena_red()))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                            .child(s.on_air_banner_full),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(SharedString::from(format!(
                                "TC {tc} · {:.2} BPM · {} · DX12",
                                arena.bpm,
                                self.gpu.adapter_name()
                            ))),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(if arena.slice_warp_enabled {
                                "SLICE WARP: ACTIVE"
                            } else {
                                "SLICE WARP: BYPASS"
                            }),
                    )
                    .child(
                        flat_btn(
                            "tally-exit-onair",
                            s.exit_on_air,
                            p.arena_control(),
                            p.arena_text(),
                            p.arena_red(),
                        )
                        .h(px(16.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.exit_on_air();
                            cx.notify();
                        })),
                    ),
            )
    }

    // =========================================================================
    // 3. UPPER DECK MATRIX (ROW 0 COMP+COLS + 4x10 MATRIX + MATRIX FOOTER)
    // =========================================================================
    fn render_clip_matrix_section(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        // Row 0 (22px): Left 220px Comp Controls + Right 10 Column Trigger Headers
        let master_op = arena.master_opacity;
        let master_pct = (master_op * 100.0).round() as u32;
        let (master_midi, master_armed) = self.midi_badge_for(MidiTarget::MasterOpacity);
        let v_mst = view.clone();
        let v_mst_r = view.clone();
        let master_slider = compact_inline_fader(
            CompactFaderSpec {
                elem_id: "comp-master-m",
                drag_id: ParamDragId::MasterOpacity,
                norm: master_op,
                value_text: Some(SharedString::from(format!("{master_pct}%"))),
                height_px: 16.0,
                fill_color: p.arena_teal(),
                danger_mode: master_op < 0.995,
                midi_badge: master_midi,
                midi_armed: master_armed,
            },
            p,
            move |val, _, cx| {
                v_mst.update(cx, |this, cx| {
                    if !this.maybe_arm_midi(MidiTarget::MasterOpacity) {
                        this.workspace.arena.master_opacity = val;
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                v_mst_r.update(cx, |this, cx| {
                    this.workspace.arena.master_opacity = 1.0;
                    cx.notify();
                });
            },
        );

        let comp_left = h_flex()
            .w(px(LAYER_STRIP_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(Color::hex(0x262626)))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(4.0))
            .gap(px(3.0))
            .items_center()
            .child(
                arena_square_btn(
                    "comp-eject-all",
                    16.0,
                    p.arena_control(),
                    p.arena_seam(),
                )
                .child(icon_svg("icons/x.svg", px(10.0), p.arena_text()))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.eject_all_arena_layers();
                    cx.notify();
                })),
            )
            .child(
                arena_square_btn(
                    "comp-bypass-all",
                    16.0,
                    if arena.global_bypass {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    p.arena_seam(),
                )
                .child(div().text_size(px(9.5)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if arena.global_bypass { p.arena_active_clip_text() } else { p.arena_text() })).child("B"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                    cx.notify();
                })),
            )
            .child(
                arena_square_btn(
                    "comp-midi-toggle",
                    16.0,
                    if arena.show_midi_map {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    p.arena_seam(),
                )
                .child(div().text_size(px(9.5)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if arena.show_midi_map { p.arena_active_clip_text() } else { p.arena_text() })).child("M"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.show_midi_map = !this.workspace.arena.show_midi_map;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.composition),
            )
            .child(master_slider);

        let mut col_headers_row = h_flex().flex_1().h_full().min_w_0();
        for col in 0..VISIBLE_COLS {
            let col_u16 = col as u16;
            let is_active_col = arena.active_column == Some(col_u16);
            let (col_midi, col_armed) = self.midi_badge_for(MidiTarget::ColumnTrigger(col));
            let mut hdr = div()
                .id(SharedString::from(format!("arena-col-hdr-{col}")))
                .relative()
                .flex_1()
                .h_full()
                .min_w_0()
                .bg(to_gpui_rgb(if is_active_col {
                    p.arena_teal()
                } else {
                    Color::hex(0x262626)
                }))
                .border_r_1()
                .border_color(to_gpui_rgb(p.arena_seam()))
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.maybe_arm_midi(MidiTarget::ColumnTrigger(col)) {
                        let _ = this.workspace.trigger_arena_column(col_u16);
                    }
                    cx.notify();
                }))
                .when(col_midi.is_none(), |this| {
                    this.child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(if is_active_col {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(to_gpui_rgb(if is_active_col {
                                p.arena_active_clip_text()
                            } else {
                                p.arena_text()
                            }))
                            .truncate()
                            .child(s.col_headers[col]),
                    )
                });
            if let Some(badge) = col_midi {
                hdr = hdr.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(to_gpui_hsla_alpha(
                            if col_armed {
                                p.arena_teal()
                            } else {
                                Color::hex(0x134e54)
                            },
                            if col_armed { 0.92 } else { 0.88 },
                        ))
                        .border_1()
                        .border_color(to_gpui_rgb(p.arena_teal_bright()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                                .child(badge),
                        ),
                );
            }
            col_headers_row = col_headers_row.child(hdr);
        }

        let row0 = h_flex()
            .w_full()
            .h(px(22.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(comp_left)
            .child(col_headers_row);

        // Rows 1..4 (4 Layers, each 90px tall -> 4x10 flush 16:9 clip cells)
        let mut rows_col = v_flex().w_full().flex_1().min_h_0();
        for &layer_idx in &WORKSPACE_LAYERS_TOP_TO_BOTTOM {
            rows_col = rows_col.child(self.render_matrix_layer_row(layer_idx, cx));
        }

        // Matrix Footer (23px): Deck tabs | Horizontal A/B Crossfader | Global BPM + 4 beat LEDs
        let footer = self.render_matrix_footer(cx);

        v_flex()
            .w_full()
            .h(px(406.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_b_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(row0)
            .child(rows_col)
            .child(footer)
    }

    fn render_matrix_layer_row(&self, layer_idx: usize, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let strip = &arena.layer_strips[layer_idx];
        let layer_u16 = layer_idx as u16;
        let is_selected = arena.selected_layer == layer_idx;
        let opacity = self
            .workspace
            .clip_matrix
            .layer_opacity
            .get(layer_idx)
            .copied()
            .unwrap_or(1.0);
        let active_slot = self
            .workspace
            .clip_matrix
            .active_slot_per_layer
            .get(layer_idx)
            .copied()
            .flatten()
            .and_then(|id| self.workspace.clip_matrix.slots.get(id as usize));

        let view = cx.entity().clone();
        let (v_midi, v_armed) = self.midi_badge_for(MidiTarget::LayerOpacity(layer_idx));

        // Sub-row 1 (22px): [X] [B] [S] · Layer Name · Blend dropdown · A B
        let sub1 = h_flex()
            .w_full()
            .h(px(22.0))
            .items_center()
            .justify_between()
            .gap(px(3.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .min_w_0()
                    .child(
                        arena_square_btn(
                            format!("lyr-x-{layer_idx}"),
                            16.0,
                            p.arena_control(),
                            p.arena_seam(),
                        )
                        .child(icon_svg("icons/x.svg", px(9.5), p.arena_text()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.eject_arena_layer(layer_u16);
                            cx.notify();
                        })),
                    )
                    .child(
                        arena_square_btn(
                            format!("lyr-b-{layer_idx}"),
                            16.0,
                            if strip.bypassed {
                                p.arena_amber()
                            } else {
                                p.arena_control()
                            },
                            p.arena_seam(),
                        )
                        .child(div().text_size(px(9.0)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if strip.bypassed { p.arena_active_clip_text() } else { p.arena_text() })).child("B"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.maybe_arm_midi(MidiTarget::LayerBypass(layer_idx)) {
                                this.workspace.arena.layer_strips[layer_idx].bypassed =
                                    !this.workspace.arena.layer_strips[layer_idx].bypassed;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        arena_square_btn(
                            format!("lyr-s-{layer_idx}"),
                            16.0,
                            if strip.solo {
                                p.arena_teal()
                            } else {
                                p.arena_control()
                            },
                            p.arena_seam(),
                        )
                        .child(div().text_size(px(9.0)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if strip.solo { p.arena_active_clip_text() } else { p.arena_text() })).child("S"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.arena.layer_strips[layer_idx].solo =
                                !this.workspace.arena.layer_strips[layer_idx].solo;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("lyr-lbl-{layer_idx}")))
                            .pl(px(2.0))
                            .text_size(px(10.0))
                            .font_weight(if is_selected {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(to_gpui_rgb(if is_selected {
                                p.arena_teal_bright()
                            } else {
                                p.arena_text()
                            }))
                            .truncate()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workspace.arena.selected_layer = layer_idx;
                                cx.notify();
                            }))
                            .child(ui_layer_name(layer_idx, s)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(
                        flat_btn(
                            format!("lyr-blend-{layer_idx}"),
                            format!("{} ▾", localized_blend_label(strip.blend, s)),
                            p.arena_control(),
                            p.arena_text(),
                            p.arena_seam(),
                        )
                        .h(px(16.0))
                        .px(px(4.0))
                        .text_size(px(9.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.cycle_layer_blend(layer_idx);
                            cx.notify();
                        })),
                    )
                    .child(
                        arena_square_btn(
                            format!("lyr-bus-a-{layer_idx}"),
                            15.0,
                            if strip.bus == CrossfaderBus::A {
                                p.arena_teal()
                            } else {
                                p.arena_control()
                            },
                            p.arena_seam(),
                        )
                        .child(div().text_size(px(8.5)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if strip.bus == CrossfaderBus::A { p.arena_active_clip_text() } else { p.arena_muted() })).child("A"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.set_layer_bus(layer_idx, CrossfaderBus::A);
                            cx.notify();
                        })),
                    )
                    .child(
                        arena_square_btn(
                            format!("lyr-bus-b-{layer_idx}"),
                            15.0,
                            if strip.bus == CrossfaderBus::B {
                                p.arena_amber()
                            } else {
                                p.arena_control()
                            },
                            p.arena_seam(),
                        )
                        .child(div().text_size(px(8.5)).font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(if strip.bus == CrossfaderBus::B { p.arena_active_clip_text() } else { p.arena_muted() })).child("B"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.set_layer_bus(layer_idx, CrossfaderBus::B);
                            cx.notify();
                        })),
                    ),
            );

        // Sub-row 2 (20px): V full-bar teal opacity slider + compact A audio bar
        let vv = view.clone();
        let vvr = view.clone();
        let v_fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("lyr-v-{layer_idx}"),
                drag_id: ParamDragId::LayerOpacity(layer_idx),
                norm: opacity,
                value_text: Some(SharedString::from(format!("{}%", (opacity * 100.0).round() as u32))),
                height_px: 17.0,
                fill_color: p.arena_teal(),
                danger_mode: false,
                midi_badge: v_midi,
                midi_armed: v_armed,
            },
            p,
            move |val, _, cx| {
                vv.update(cx, |this, cx| {
                    if !this.maybe_arm_midi(MidiTarget::LayerOpacity(layer_idx)) {
                        let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, val);
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                vvr.update(cx, |this, cx| {
                    let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, 1.0);
                    cx.notify();
                });
            },
        );

        let va = view.clone();
        let var = view.clone();
        let a_fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("lyr-a-{layer_idx}"),
                drag_id: ParamDragId::LayerAudio(layer_idx),
                norm: strip.audio_level,
                value_text: None,
                height_px: 17.0,
                fill_color: p.arena_teal(),
                danger_mode: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            move |val, _, cx| {
                va.update(cx, |this, cx| {
                    this.workspace.arena.layer_strips[layer_idx].audio_level = val;
                    cx.notify();
                });
            },
            move |_, cx| {
                var.update(cx, |this, cx| {
                    this.workspace.arena.layer_strips[layer_idx].audio_level = 0.75;
                    cx.notify();
                });
            },
        );

        let sub2 = h_flex()
            .w_full()
            .h(px(20.0))
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child("V"),
            )
            .child(v_fader)
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child("A"),
            )
            .child(div().w(px(36.0)).flex_shrink_0().child(a_fader));

        // Sub-row 3 (18px): T auto-transition bar + clip status
        let vt = view.clone();
        let vtr = view.clone();
        let t_norm = (strip.auto_transition_sec / 3.0).clamp(0.0, 1.0);
        let t_fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("lyr-t-{layer_idx}"),
                drag_id: ParamDragId::LayerAutoTrans(layer_idx),
                norm: t_norm,
                value_text: Some(SharedString::from(format!("{:.1}s", strip.auto_transition_sec))),
                height_px: 15.0,
                fill_color: p.arena_teal(),
                danger_mode: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            move |val, _, cx| {
                vt.update(cx, |this, cx| {
                    this.workspace.arena.layer_strips[layer_idx].auto_transition_sec = val * 3.0;
                    cx.notify();
                });
            },
            move |_, cx| {
                vtr.update(cx, |this, cx| {
                    this.workspace.arena.layer_strips[layer_idx].auto_transition_sec = 0.5;
                    cx.notify();
                });
            },
        );

        let status_label: SharedString = match active_slot {
            Some(sl) if sl.media_codec.is_some() => {
                SharedString::from(sl.media_codec.clone().unwrap_or_default())
            }
            Some(sl) if sl.effect_clip.is_some() => SharedString::from(s.fx_badge),
            Some(sl) if sl.shader_kind.is_some() => {
                SharedString::from(shader_title(sl.shader_kind.unwrap_or(0), s))
            }
            _ => SharedString::from("—"),
        };

        let sub3 = h_flex()
            .w_full()
            .h(px(18.0))
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child("T"),
            )
            .child(div().w(px(72.0)).flex_shrink_0().child(t_fader))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family("Consolas")
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(if active_slot.is_some() {
                        p.arena_teal_bright()
                    } else {
                        p.arena_dim()
                    }))
                    .text_right()
                    .truncate()
                    .child(status_label),
            );

        let left_strip = v_flex()
            .w(px(LAYER_STRIP_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(if is_selected {
                Color::hex(0x232323)
            } else {
                p.arena_panel()
            }))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(5.0))
            .py(px(4.0))
            .justify_between()
            .child(sub1)
            .child(sub2)
            .child(sub3);

        let mut cells_row = h_flex().flex_1().h_full().min_w_0();
        for col in 0..VISIBLE_COLS {
            cells_row = cells_row.child(self.render_matrix_clip_cell(layer_u16, col as u16, cx));
        }

        h_flex()
            .w_full()
            .flex_1()
            .min_h(px(82.0))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(left_strip)
            .child(cells_row)
    }

    fn render_matrix_clip_cell(&self, layer_u16: u16, col: u16, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let slot = self.workspace.clip_matrix.slot(layer_u16, col);
        let is_active = slot.map(|sl| sl.active).unwrap_or(false);
        let is_selected = arena.selected_clip == Some((layer_u16, col));
        let has_media = slot.map(|sl| sl.has_media).unwrap_or(false);
        let fx_kind = slot.and_then(|sl| sl.effect_clip);
        let shader_kind = slot.and_then(|sl| sl.shader_kind);
        let media_path = slot.and_then(|sl| sl.media_path.as_deref());
        let (midi_badge, midi_armed) =
            self.midi_badge_for(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize));

        let thumb = if has_media {
            self.gpu.slot_thumb(
                usize::from(layer_u16),
                usize::from(col),
                shader_kind.unwrap_or(0),
                fx_kind,
            )
        } else {
            None
        };

        let title_str: SharedString = if let Some(sl) = slot {
            if let Some(fx) = sl.effect_clip {
                fx_clip_title(fx, s).into()
            } else if sl.media_path.is_some() {
                sl.label.clone().into()
            } else if let Some(sh) = sl.shader_kind {
                shader_title(sh, s).into()
            } else {
                "".into()
            }
        } else {
            "".into()
        };

        let view = cx.entity().clone();
        let v_ctx = view.clone();

        // Thumbnail region (top ~74px)
        let mut thumb_box = div()
            .id(SharedString::from(format!("clip-img-{layer_u16}-{col}")))
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .bg(to_gpui_rgb(if has_media {
                Color::hex(0x0b0b0b)
            } else {
                Color::hex(0x141414)
            }))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if this.maybe_arm_midi(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize)) {
                    cx.notify();
                    return;
                }
                if has_media {
                    let _ = this.workspace.trigger_clip_live(layer_u16, col);
                } else if ev.click_count() >= 2 {
                    this.workspace.arena.selected_layer = layer_u16 as usize;
                    this.workspace.arena.selected_clip = Some((layer_u16, col));
                    this.prompt_open_local_file(cx);
                } else {
                    this.workspace.arena.selected_layer = layer_u16 as usize;
                    this.workspace.arena.selected_clip = Some((layer_u16, col));
                    this.workspace.arena.browser_tab = ArenaBrowserTab::Files;
                }
                cx.notify();
            }));

        if let Some(img_arc) = thumb {
            thumb_box = thumb_box.child(
                img(ImageSource::Render(img_arc))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if !has_media {
            thumb_box = thumb_box.child(
                div()
                    .text_size(px(12.0))
                    .text_color(to_gpui_rgb(Color::hex(0x2a2a2a)))
                    .child("+"),
            );
        }

        // Subtle media type corner badge ONLY for FX or real local media file
        if let Some(fx) = fx_kind {
            let _ = fx;
            thumb_box = thumb_box.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .left(px(3.0))
                    .px(px(3.0))
                    .bg(to_gpui_hsla_alpha(Color::hex(0x131313), 0.85))
                    .font_family("Consolas")
                    .text_size(px(8.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child("FX"),
            );
        } else if media_path.is_some() {
            let codec_txt = slot
                .and_then(|sl| sl.media_codec.clone())
                .unwrap_or_else(|| "MEDIA".to_string());
            thumb_box = thumb_box.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .left(px(3.0))
                    .px(px(3.0))
                    .bg(to_gpui_hsla_alpha(Color::hex(0x131313), 0.85))
                    .font_family("Consolas")
                    .text_size(px(8.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .child(codec_txt),
            );
        }

        // Playhead 2px progress bar right above title strip when active
        if is_active {
            thumb_box = thumb_box.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.0))
                    .bg(to_gpui_rgb(Color::hex(0x0b0b0b)))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(arena.clip_playhead.clamp(0.04, 1.0)))
                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                    ),
            );
        }

        // MIDI Mapping Overlay Badge (hidden when MIDI map mode is OFF!)
        if let Some(badge_txt) = midi_badge {
            thumb_box = thumb_box.child(
                div()
                    .absolute()
                    .inset(px(3.0))
                    .bg(to_gpui_hsla_alpha(
                        if midi_armed {
                            p.arena_teal()
                        } else {
                            Color::hex(0x165a62)
                        },
                        if midi_armed { 0.85 } else { 0.65 },
                    ))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_teal_bright()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                            .child(badge_txt),
                    ),
            );
        }

        // Flush 16px bottom title strip: #2f9e8f teal with dark text #0f0f0f when active!
        let footer_bg = if is_active {
            p.arena_teal()
        } else if !has_media {
            Color::hex(0x1a1a1a)
        } else if is_selected {
            Color::hex(0x333333)
        } else {
            p.arena_clip_title()
        };
        let footer_fg = if is_active {
            p.arena_active_clip_text()
        } else {
            p.arena_text()
        };

        let title_strip = div()
            .id(SharedString::from(format!("clip-ttl-{layer_u16}-{col}")))
            .w_full()
            .h(px(16.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(footer_bg))
            .border_t_1()
            .border_color(to_gpui_rgb(if is_selected && !is_active {
                p.arena_teal_bright()
            } else {
                p.arena_seam()
            }))
            .px(px(4.0))
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.maybe_arm_midi(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize)) {
                    cx.notify();
                    return;
                }
                if has_media {
                    let _ = this.workspace.select_clip_for_preview(layer_u16, col);
                } else {
                    this.workspace.arena.selected_layer = layer_u16 as usize;
                    this.workspace.arena.selected_clip = Some((layer_u16, col));
                }
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(if is_active {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(to_gpui_rgb(footer_fg))
                    .truncate()
                    .child(title_str),
            );

        let cell = v_flex()
            .id(SharedString::from(format!("clip-cell-{layer_u16}-{col}")))
            .flex_1()
            .h_full()
            .min_w_0()
            .rounded(px(0.0))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .overflow_hidden()
            .child(thumb_box)
            .child(title_strip);

        cell.context_menu(move |menu, _, _| {
            let v1 = v_ctx.clone();
            let v2 = v_ctx.clone();
            let v3 = v_ctx.clone();
            let v4 = v_ctx.clone();
            menu.item(PopupMenuItem::new(s.ctx_trigger_live).on_click(move |_, _, cx| {
                v1.update(cx, |this, cx| {
                    let _ = this.workspace.trigger_clip_live(layer_u16, col);
                    cx.notify();
                });
            }))
            .item(PopupMenuItem::new(s.ctx_preview_only).on_click(move |_, _, cx| {
                v2.update(cx, |this, cx| {
                    let _ = this.workspace.select_clip_for_preview(layer_u16, col);
                    cx.notify();
                });
            }))
            .separator()
            .item(PopupMenuItem::new(s.open_local_file).on_click(move |_, _, cx| {
                v3.update(cx, |this, cx| {
                    this.workspace.arena.selected_layer = layer_u16 as usize;
                    this.workspace.arena.selected_clip = Some((layer_u16, col));
                    this.prompt_open_local_file(cx);
                });
            }))
            .item(PopupMenuItem::new(s.ctx_clear_slot).on_click(move |_, _, cx| {
                v4.update(cx, |this, cx| {
                    let _ = this.workspace.clear_slot(layer_u16, col);
                    this.gpu.clear_slot_media(layer_u16, col);
                    cx.notify();
                });
            }))
        })
        .into_any_element()
    }

    fn render_matrix_footer(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        // Deck tabs
        let decks = h_flex()
            .items_center()
            .gap(px(2.0))
            .child(
                flat_btn(
                    "deck-tab-0",
                    s.starter_deck_name,
                    if arena.active_deck == 0 {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.active_deck == 0 {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    p.arena_seam(),
                )
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.active_deck = 0;
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "deck-tab-1",
                    s.deck_2_name,
                    if arena.active_deck == 1 {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.active_deck == 1 {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    p.arena_seam(),
                )
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.active_deck = 1;
                    cx.notify();
                })),
            );

        // Center horizontal A/B crossfader
        let (xf_midi, xf_armed) = self.midi_badge_for(MidiTarget::Crossfader);
        let vx = view.clone();
        let vxr = view.clone();
        let xf = h_flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child("A"),
            )
            .child(horizontal_crossfader(
                arena.crossfader,
                p,
                xf_midi,
                xf_armed,
                move |val, _, cx| {
                    vx.update(cx, |this, cx| {
                        if !this.maybe_arm_midi(MidiTarget::Crossfader) {
                            this.workspace.arena.crossfader = val;
                        }
                        cx.notify();
                    });
                },
                move |_, cx| {
                    vxr.update(cx, |this, cx| {
                        this.workspace.arena.crossfader = 0.5;
                        cx.notify();
                    });
                },
            ))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .child("B"),
            );

        // Right Global BPM & Sync + 4 crisp Beat LEDs
        let active_beat = arena.pro_link.decks[0].beat_in_bar.saturating_sub(1) as usize % 4;
        let mut beat_leds = h_flex().items_center().gap(px(3.0));
        for b in 0..4usize {
            beat_leds = beat_leds.child(led_dot(
                b == active_beat,
                if b == 0 {
                    p.arena_amber()
                } else {
                    p.arena_teal_bright()
                },
                p,
            ));
        }

        let bpm_group = h_flex()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .font_family("Consolas")
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(SharedString::from(format!("{:.2}", arena.bpm))),
            )
            .child(
                flat_btn("bpm-minus", "-", p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.adjust_bpm(-1.0);
                        cx.notify();
                    })),
            )
            .child(
                flat_btn("bpm-plus", "+", p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.adjust_bpm(1.0);
                        cx.notify();
                    })),
            )
            .child(
                flat_btn("bpm-half", "÷2", p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(0.5);
                        cx.notify();
                    })),
            )
            .child(
                flat_btn("bpm-double", "×2", p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(2.0);
                        cx.notify();
                    })),
            )
            .child(
                flat_btn("bpm-tap", s.bpm_tap, p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.maybe_arm_midi(MidiTarget::BpmTap) {
                            this.workspace.arena.beat_phase = 0.0;
                        }
                        cx.notify();
                    })),
            )
            .child(
                flat_btn("bpm-resync", s.bpm_resync, p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        cx.notify();
                    })),
            )
            .child(
                flat_btn(
                    "bpm-link-tog",
                    "Link",
                    if arena.pro_link.lock_to_master_bpm {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.pro_link.lock_to_master_bpm {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_muted()
                    },
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.pro_link.lock_to_master_bpm =
                        !this.workspace.arena.pro_link.lock_to_master_bpm;
                    cx.notify();
                })),
            )
            .child(beat_leds);

        h_flex()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .px(px(6.0))
            .justify_between()
            .items_center()
            .child(decks)
            .child(xf)
            .child(bpm_group)
    }

    // =========================================================================
    // 4. LOWER 4-COLUMN RESOLUME ARENA 7 DOCK
    // =========================================================================
    fn render_lower_dock(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let _ = p;
        h_resizable("arena-lower-4col")
            .child(
                resizable_panel()
                    .size(px(336.0))
                    .size_range(px(250.0)..px(460.0))
                    .child(self.render_col1_monitors(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(416.0))
                    .size_range(px(320.0)..px(560.0))
                    .child(self.render_col2_inspector(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(432.0))
                    .size_range(px(330.0)..px(560.0))
                    .child(self.render_col3_clip_inspector(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(416.0))
                    .size_range(px(300.0)..px(560.0))
                    .child(self.render_col4_browser(cx)),
            )
            .into_any_element()
    }

    // ---- Col 1: Output Monitor & Preview Monitor ----
    fn render_col1_monitors(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let stage_open = self.stage_output.is_open();

        let pgm_right = h_flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .id("mon-open-stage-win")
                    .px(px(4.0))
                    .py(px(1.0))
                    .bg(to_gpui_rgb(if stage_open {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    }))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.stage_output.is_open() {
                            this.stage_output.close();
                        } else {
                            let _ = this.stage_output.open_window(None, false, cx);
                        }
                        cx.notify();
                    }))
                    .child(icon_svg(
                        "icons/monitor.svg",
                        px(11.0),
                        if stage_open {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                    )),
            )
            .into_any_element();

        let beat_env = (arena.beat_phase * std::f32::consts::TAU).cos().abs();
        let vu_l = if arena.blackout {
            0.0
        } else {
            (0.48 + 0.36 * beat_env) * arena.master_opacity
        };
        let vu_r = if arena.blackout {
            0.0
        } else {
            (0.44 + 0.38 * (arena.beat_phase * 5.0).sin().abs()) * arena.master_opacity
        };

        let pgm_box = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .bg(to_gpui_rgb(Color::hex(0x050505)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .when_some(self.gpu.program_image.clone(), |this, img_arc| {
                        this.child(
                            img(ImageSource::Render(img_arc))
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .when(arena.blackout, |this| {
                        this.child(
                            div()
                                .absolute()
                                .px(px(6.0))
                                .py(px(2.0))
                                .bg(to_gpui_rgb(p.arena_red()))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                                .child(s.blackout_active),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(12.0))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.arena_well()))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .px(px(4.0))
                    .items_center()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(7.5))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child("L/R"),
                    )
                    .child(horizontal_stereo_vu_canvas(vu_l, vu_r, p).flex_1().h(px(10.0))),
            );

        let pvw_right = flat_btn(
            "pvw-take-btn",
            s.trigger_btn,
            p.arena_amber(),
            p.arena_active_clip_text(),
            p.arena_seam(),
        )
        .h(px(15.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.workspace.start_take_transition();
            cx.notify();
        }))
        .into_any_element();

        let pvw_box = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(to_gpui_rgb(Color::hex(0x050505)))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .when_some(self.gpu.preview_image.clone(), |this, img_arc| {
                this.child(
                    img(ImageSource::Render(img_arc))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            });

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(arena_panel_header(
                format!("{} · {}×{} 60fps", s.output_monitor, arena.comp_width, arena.comp_height),
                Some(pgm_right),
                p,
            ))
            .child(pgm_box)
            .child(div().w_full().h(px(2.0)).bg(to_gpui_rgb(p.arena_seam())))
            .child(arena_panel_header(s.preview_monitor, Some(pvw_right), p))
            .child(pvw_box)
    }

    // ---- Col 2: Composition / Layer / Knobs Parameter Tree ----
    fn render_col2_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let sel_layer = arena.selected_layer.min(4);
        let strip = &arena.layer_strips[sel_layer];
        let layer_op = self
            .workspace
            .clip_matrix
            .layer_opacity
            .get(sel_layer)
            .copied()
            .unwrap_or(1.0);
        let view = cx.entity().clone();

        let make_tab = |tab: ArenaInspectorTab, label: &'static str, id: &'static str| {
            let active = arena.inspector_tab == tab;
            div()
                .id(id)
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(to_gpui_rgb(if active {
                    p.arena_panel()
                } else {
                    p.arena_header()
                }))
                .border_r_1()
                .border_b_1()
                .border_color(to_gpui_rgb(if active {
                    p.arena_teal_bright()
                } else {
                    p.arena_seam()
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.inspector_tab = tab;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(to_gpui_rgb(if active {
                            p.arena_text()
                        } else {
                            p.arena_muted()
                        }))
                        .child(label),
                )
        };

        let tab_bar = h_flex()
            .w_full()
            .h(px(20.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(make_tab(ArenaInspectorTab::Composition, s.tab_composition, "insp-tab-comp"))
            .child(make_tab(ArenaInspectorTab::Layer, s.tab_layer, "insp-tab-layer"))
            .child(make_tab(ArenaInspectorTab::Knobs, s.tab_knobs, "insp-tab-knobs"));

        let body: AnyElement = match arena.inspector_tab {
            ArenaInspectorTab::Composition => {
                let (mst_midi, mst_armed) = self.midi_badge_for(MidiTarget::MasterOpacity);
                let (xf_midi, xf_armed) = self.midi_badge_for(MidiTarget::Crossfader);
                let v1 = view.clone();
                let v1r = view.clone();
                let v2 = view.clone();
                let v2r = view.clone();
                let v3 = view.clone();
                let v3r = view.clone();
                let v4 = view.clone();
                let v4r = view.clone();

                v_flex()
                    .w_full()
                    .p(px(6.0))
                    .gap(px(4.0))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-mst-op",
                            drag_id: ParamDragId::MasterOpacity,
                            label: s.comp_master_opacity.into(),
                            value_text: format!("{}%", (arena.master_opacity * 100.0).round() as u32).into(),
                            norm: arena.master_opacity,
                            fill_color: p.arena_teal(),
                            danger_mode: arena.master_opacity < 0.995,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: mst_midi,
                            midi_armed: mst_armed,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v1.update(cx, |this, cx| {
                                if !this.maybe_arm_midi(MidiTarget::MasterOpacity) {
                                    this.workspace.arena.master_opacity = val;
                                }
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v1r.update(cx, |this, cx| {
                                this.workspace.arena.master_opacity = 1.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-xfader",
                            drag_id: ParamDragId::Crossfader,
                            label: s.crossfader_label.into(),
                            value_text: format!("{}%", (arena.crossfader * 100.0).round() as u32).into(),
                            norm: arena.crossfader,
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: xf_midi,
                            midi_armed: xf_armed,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v2.update(cx, |this, cx| {
                                if !this.maybe_arm_midi(MidiTarget::Crossfader) {
                                    this.workspace.arena.crossfader = val;
                                }
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v2r.update(cx, |this, cx| {
                                this.workspace.arena.crossfader = 0.5;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-width",
                            drag_id: ParamDragId::SliceOffsetX,
                            label: s.comp_width_label.into(),
                            value_text: format!("{}", arena.comp_width).into(),
                            norm: ((arena.comp_width as f32 - 640.0) / (3840.0 - 640.0)).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v3.update(cx, |this, cx| {
                                this.workspace.arena.comp_width = (640.0 + val * 3200.0).round() as u32;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v3r.update(cx, |this, cx| {
                                this.workspace.arena.comp_width = 1920;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-height",
                            drag_id: ParamDragId::SliceOffsetY,
                            label: s.comp_height_label.into(),
                            value_text: format!("{}", arena.comp_height).into(),
                            norm: ((arena.comp_height as f32 - 360.0) / (2160.0 - 360.0)).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v4.update(cx, |this, cx| {
                                this.workspace.arena.comp_height = (360.0 + val * 1800.0).round() as u32;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v4r.update(cx, |this, cx| {
                                this.workspace.arena.comp_height = 1080;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .into_any_element()
            }
            ArenaInspectorTab::Knobs => {
                let mut grid = v_flex().w_full().p(px(6.0)).gap(px(6.0));
                for row_idx in 0..2usize {
                    let mut row = h_flex().w_full().gap(px(6.0));
                    for col_idx in 0..4usize {
                        let k_idx = row_idx * 4 + col_idx;
                        let knob = &arena.knobs[k_idx];
                        let vk = view.clone();
                        let vkr = view.clone();
                        let (k_midi, _) = self.midi_badge_for(MidiTarget::DashboardKnob(k_idx));
                        row = row.child(
                            rotary_knob_widget(
                                RotaryKnobSpec {
                                    elem_id: &format!("dial-{k_idx}"),
                                    idx: k_idx,
                                    label: s.knob_names[k_idx].into(),
                                    cc_tag: k_midi.unwrap_or_else(|| knob.cc_label.into()),
                                    value: knob.value,
                                    mod_source: knob.mod_source,
                                    mod_level: 0.5,
                                    accent: p.arena_teal_bright(),
                                    show_midi_badge: arena.show_midi_map,
                                },
                                p,
                                move |val, _, cx| {
                                    vk.update(cx, |this, cx| {
                                        if !this.maybe_arm_midi(MidiTarget::DashboardKnob(k_idx)) {
                                            this.workspace.arena.knobs[k_idx].value = val;
                                        }
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    vkr.update(cx, |this, cx| {
                                        let def = this.workspace.arena.knobs[k_idx].default_value;
                                        this.workspace.arena.knobs[k_idx].value = def;
                                        cx.notify();
                                    });
                                },
                            )
                            .flex_1()
                            .h(px(86.0)),
                        );
                    }
                    grid = grid.child(row);
                }
                grid.into_any_element()
            }
            ArenaInspectorTab::Layer | ArenaInspectorTab::NodeGraph => {
                let mut tree = v_flex().w_full();

                // 1. Dashboard (4 compact full-bar sliders)
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-dash",
                        s.layer_section_dashboard,
                        arena.sec_dashboard,
                        Some("D1–D4".into()),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.sec_dashboard = !this.workspace.arena.sec_dashboard;
                        cx.notify();
                    })),
                );
                if arena.sec_dashboard {
                    let mut dash_box = v_flex().w_full().px(px(6.0)).py(px(4.0)).gap(px(2.0));
                    for k_idx in 0..4usize {
                        let knob = &arena.knobs[k_idx];
                        let (k_midi, k_armed) = self.midi_badge_for(MidiTarget::DashboardKnob(k_idx));
                        let vk = view.clone();
                        let vkr = view.clone();
                        let vkm = view.clone();
                        dash_box = dash_box.child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: &format!("dash-dial-{k_idx}"),
                                drag_id: ParamDragId::Knob(k_idx),
                                label: s.knob_names[k_idx].into(),
                                value_text: format!("{}%", (knob.value * 100.0).round() as u32).into(),
                                norm: knob.value,
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: knob.mod_source,
                                mod_level: (arena.beat_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: k_midi,
                                midi_armed: k_armed,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vk.update(cx, |this, cx| {
                                    if !this.maybe_arm_midi(MidiTarget::DashboardKnob(k_idx)) {
                                        this.workspace.arena.knobs[k_idx].value = val;
                                    }
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vkr.update(cx, |this, cx| {
                                    let def = this.workspace.arena.knobs[k_idx].default_value;
                                    this.workspace.arena.knobs[k_idx].value = def;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vkm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.knobs[k_idx].mod_source;
                                    this.workspace.arena.knobs[k_idx].mod_source = m.cycle();
                                    cx.notify();
                                });
                            })),
                        ));
                    }
                    tree = tree.child(dash_box);
                }

                // 2. 视频变换 (Transform)
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-xform",
                        s.layer_section_transform,
                        arena.sec_transform,
                        Some(ui_layer_name(sel_layer, s).into()),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.sec_transform = !this.workspace.arena.sec_transform;
                        cx.notify();
                    })),
                );
                if arena.sec_transform {
                    let (op_midi, op_armed) = self.midi_badge_for(MidiTarget::LayerOpacity(sel_layer));
                    let vop = view.clone();
                    let vopr = view.clone();
                    let vopm = view.clone();
                    let vsc = view.clone();
                    let vscr = view.clone();
                    let vscm = view.clone();
                    let vpx = view.clone();
                    let vpxr = view.clone();
                    let vpy = view.clone();
                    let vpyr = view.clone();
                    let vrot = view.clone();
                    let vrotr = view.clone();
                    let vrotm = view.clone();

                    let blend_row = h_flex()
                        .w_full()
                        .h(px(18.0))
                        .items_center()
                        .gap(px(4.0))
                        .child(div().w(px(11.0)))
                        .child(
                            div()
                                .w(px(82.0))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(s.blend_mode_label),
                        )
                        .child(
                            flat_btn(
                                "xform-blend-btn",
                                format!("{} ▾", localized_blend_label(strip.blend, s)),
                                p.arena_well(),
                                p.arena_text(),
                                Color::hex(0x0c0c0c),
                            )
                            .flex_1()
                            .h(px(16.0))
                            .justify_between()
                            .px(px(6.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workspace.cycle_layer_blend(sel_layer);
                                cx.notify();
                            })),
                        );

                    let wh_row = h_flex()
                        .w_full()
                        .h(px(17.0))
                        .items_center()
                        .gap(px(4.0))
                        .child(div().w(px(11.0)))
                        .child(
                            div()
                                .w(px(82.0))
                                .text_size(px(10.5))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(format!("{} / {}", s.comp_width_label, s.comp_height_label)),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(16.0))
                                        .bg(to_gpui_rgb(p.arena_well()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(Color::hex(0x0c0c0c)))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .font_family("Consolas")
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .child(format!("{}", arena.comp_width)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(16.0))
                                        .bg(to_gpui_rgb(p.arena_well()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(Color::hex(0x0c0c0c)))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .font_family("Consolas")
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .child(format!("{}", arena.comp_height)),
                                ),
                        );

                    let xform_box = v_flex()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.5))
                        .gap(px(1.5))
                        .child(blend_row)
                        .child(wh_row)
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-op",
                                drag_id: ParamDragId::LayerOpacity(sel_layer),
                                label: s.opacity_label.into(),
                                value_text: format!("{}%", (layer_op * 100.0).round() as u32).into(),
                                norm: layer_op,
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: strip.mod_opacity,
                                mod_level: (arena.beat_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: op_midi,
                                midi_armed: op_armed,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vop.update(cx, |this, cx| {
                                    if !this.maybe_arm_midi(MidiTarget::LayerOpacity(sel_layer)) {
                                        let _ = this.workspace.clip_matrix.set_layer_opacity(sel_layer as u16, val);
                                    }
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vopr.update(cx, |this, cx| {
                                    let _ = this.workspace.clip_matrix.set_layer_opacity(sel_layer as u16, 1.0);
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vopm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.layer_strips[sel_layer].mod_opacity;
                                    this.workspace.arena.layer_strips[sel_layer].mod_opacity = m.cycle();
                                    cx.notify();
                                });
                            })),
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-sc",
                                drag_id: ParamDragId::LayerScale(sel_layer),
                                label: s.scale_label.into(),
                                value_text: format!("{:.0}%", strip.scale * 100.0).into(),
                                norm: ((strip.scale - 0.25) / 2.75).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: strip.mod_scale,
                                mod_level: 0.5,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vsc.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].scale = 0.25 + val * 2.75;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vscr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].scale = 1.0;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vscm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.layer_strips[sel_layer].mod_scale;
                                    this.workspace.arena.layer_strips[sel_layer].mod_scale = m.cycle();
                                    cx.notify();
                                });
                            })),
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-px",
                                drag_id: ParamDragId::LayerPosX(sel_layer),
                                label: s.position_x_label.into(),
                                value_text: format!("{:+.1}", strip.pos_x * 960.0).into(),
                                norm: (strip.pos_x + 0.5).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: ModSource::None,
                                mod_level: 0.0,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vpx.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_x = val - 0.5;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vpxr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_x = 0.0;
                                    cx.notify();
                                });
                            },
                            None,
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-py",
                                drag_id: ParamDragId::LayerPosY(sel_layer),
                                label: s.position_y_label.into(),
                                value_text: format!("{:+.1}", strip.pos_y * 540.0).into(),
                                norm: (strip.pos_y + 0.5).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: ModSource::None,
                                mod_level: 0.0,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vpy.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_y = val - 0.5;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vpyr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_y = 0.0;
                                    cx.notify();
                                });
                            },
                            None,
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-rot",
                                drag_id: ParamDragId::LayerRotZ(sel_layer),
                                label: s.rotation_z_label.into(),
                                value_text: format!("{:.1}°", strip.rotation_deg).into(),
                                norm: ((strip.rotation_deg + 180.0) / 360.0).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: strip.mod_rotation,
                                mod_level: 0.5,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vrot.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].rotation_deg =
                                        val * 360.0 - 180.0;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vrotr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].rotation_deg = 0.0;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vrotm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.layer_strips[sel_layer].mod_rotation;
                                    this.workspace.arena.layer_strips[sel_layer].mod_rotation = m.cycle();
                                    cx.notify();
                                });
                            })),
                        ));
                    tree = tree.child(xform_box);
                }

                // 3. 特效堆栈 (Effects Stack)
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-fx",
                        s.layer_section_fx,
                        arena.sec_fx,
                        Some(format!("{} FX", arena.effects_stack.len()).into()),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.sec_fx = !this.workspace.arena.sec_fx;
                        cx.notify();
                    })),
                );
                if arena.sec_fx {
                    let mut fx_box = v_flex().w_full().px(px(6.0)).py(px(4.0)).gap(px(3.0));
                    for (fx_idx, fx) in arena.effects_stack.iter().enumerate().take(3) {
                        let fx_title = match fx.kind_id {
                            0 => s.fx_chroma_grade,
                            1 => s.fx_rgb_shift,
                            4 => s.fx_stage_bloom,
                            _ => s.fx_vignette,
                        };
                        let v_tog = view.clone();
                        let v_op = view.clone();
                        let v_opr = view.clone();
                        let v_par = view.clone();
                        let v_parr = view.clone();
                        let fx_hdr = h_flex()
                            .w_full()
                            .h(px(17.0))
                            .items_center()
                            .justify_between()
                            .bg(to_gpui_rgb(p.arena_header()))
                            .px(px(4.0))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if fx.bypassed {
                                        p.arena_muted()
                                    } else {
                                        p.arena_text()
                                    }))
                                    .child(fx_title),
                            )
                            .child(
                                flat_btn(
                                    format!("fx-tog-{fx_idx}"),
                                    if fx.bypassed {
                                        s.fx_bypassed_label
                                    } else {
                                        s.fx_active_label
                                    },
                                    if fx.bypassed {
                                        p.arena_control()
                                    } else {
                                        p.arena_teal()
                                    },
                                    if fx.bypassed {
                                        p.arena_muted()
                                    } else {
                                        p.arena_active_clip_text()
                                    },
                                    p.arena_seam(),
                                )
                                .h(px(14.0))
                                .on_click(move |_, _, cx| {
                                    v_tog.update(cx, |this, cx| {
                                        if let Some(slot) =
                                            this.workspace.arena.effects_stack.get_mut(fx_idx)
                                        {
                                            slot.bypassed = !slot.bypassed;
                                        }
                                        cx.notify();
                                    });
                                }),
                            );
                        let p_norm = (fx.param_value / 4.0).clamp(0.0, 1.0);
                        fx_box = fx_box
                            .child(fx_hdr)
                            .child(recessed_slider(
                                RecessedSliderSpec {
                                    elem_id: &format!("fx-mix-{fx_idx}"),
                                    drag_id: ParamDragId::EffectOpacity(fx_idx),
                                    label: s.fx_opacity_label.into(),
                                    value_text: format!("{}%", (fx.opacity * 100.0).round() as u32).into(),
                                    norm: fx.opacity,
                                    fill_color: p.arena_teal(),
                                    danger_mode: false,
                                    bipolar: false,
                                    mod_source: fx.mod_source,
                                    mod_level: 0.5,
                                    track_height_px: 17.0,
                                    label_width_px: 82.0,
                                    value_width_px: 48.0,
                                    show_mod_badge: false,
                                    midi_badge: None,
                                    midi_armed: false,
                                },
                                p,
                                s,
                                move |val, _, cx| {
                                    v_op.update(cx, |this, cx| {
                                        if let Some(slot) =
                                            this.workspace.arena.effects_stack.get_mut(fx_idx)
                                        {
                                            slot.opacity = val;
                                        }
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    v_opr.update(cx, |this, cx| {
                                        if let Some(slot) =
                                            this.workspace.arena.effects_stack.get_mut(fx_idx)
                                        {
                                            slot.opacity = 0.75;
                                        }
                                        cx.notify();
                                    });
                                },
                                None,
                            ))
                            .child(recessed_slider(
                                RecessedSliderSpec {
                                    elem_id: &format!("fx-param-{fx_idx}"),
                                    drag_id: ParamDragId::EffectParam(fx_idx),
                                    label: s.fx_amount_label.into(),
                                    value_text: format!("{:.2}", fx.param_value).into(),
                                    norm: p_norm,
                                    fill_color: p.arena_teal(),
                                    danger_mode: false,
                                    bipolar: false,
                                    mod_source: ModSource::None,
                                    mod_level: 0.0,
                                    track_height_px: 17.0,
                                    label_width_px: 82.0,
                                    value_width_px: 48.0,
                                    show_mod_badge: false,
                                    midi_badge: None,
                                    midi_armed: false,
                                },
                                p,
                                s,
                                move |val, _, cx| {
                                    v_par.update(cx, |this, cx| {
                                        if let Some(slot) =
                                            this.workspace.arena.effects_stack.get_mut(fx_idx)
                                        {
                                            slot.param_value = val * 4.0;
                                        }
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    v_parr.update(cx, |this, cx| {
                                        if let Some(slot) =
                                            this.workspace.arena.effects_stack.get_mut(fx_idx)
                                        {
                                            slot.param_value = 1.0;
                                        }
                                        cx.notify();
                                    });
                                },
                                None,
                            ));
                    }
                    tree = tree.child(fx_box);
                }
                tree.into_any_element()
            }
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(tab_bar)
            .child(
                div()
                    .id("col2-insp-scroll")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }

    // ---- Col 3: Clip Inspector & Real Media Loader ----
    fn render_col3_clip_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let sel_slot = arena
            .selected_clip
            .and_then(|(l, c)| self.workspace.clip_matrix.slot(l, c));

        let clip_name: SharedString = match sel_slot {
            Some(sl) if sl.media_path.is_some() => sl.label.clone().into(),
            Some(sl) if sl.effect_clip.is_some() => fx_clip_title(sl.effect_clip.unwrap(), s).into(),
            Some(sl) if sl.shader_kind.is_some() => shader_full_title(sl.shader_kind.unwrap(), s).into(),
            _ => s.no_clip_selected.into(),
        };

        let meta_badge: SharedString = match sel_slot {
            Some(sl) if sl.media_codec.is_some() => {
                let c = sl.media_codec.as_deref().unwrap_or("MEDIA");
                if let Some((w, h)) = sl.media_dims {
                    format!("{c} {w}×{h}").into()
                } else {
                    c.to_string().into()
                }
            }
            Some(sl) if sl.shader_kind.is_some() => {
                shader_beat_tag(sl.shader_kind.unwrap(), s).into()
            }
            _ => "—".into(),
        };

        let hdr_right = h_flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(meta_badge),
            )
            .child(
                flat_btn(
                    "clip-open-local-file",
                    s.open_local_file,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(15.0))
                .text_size(px(9.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prompt_open_local_file(cx);
                })),
            )
            .into_any_element();

        let header = arena_panel_header(format!("片段 · {clip_name}"), Some(hdr_right), p);

        // Transport & Playback Section
        let mut content = v_flex().w_full();
        content = content.child(
            arena_section_header(
                "clip-sec-transport",
                s.clip_section_transport,
                arena.sec_clip_transport,
                Some(s.bpm_sync_pill.into()),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.sec_clip_transport = !this.workspace.arena.sec_clip_transport;
                cx.notify();
            })),
        );

        if arena.sec_clip_transport {
            let mode_labels = [s.bpm_sync_pill, "时间轴", "SMPTE"];
            let mut mode_row = h_flex().w_full().gap(px(2.0));
            for (m_idx, lbl) in mode_labels.into_iter().enumerate() {
                let active = arena.clip_timeline_mode as usize == m_idx;
                mode_row = mode_row.child(
                    flat_btn(
                        format!("clip-tl-mode-{m_idx}"),
                        lbl,
                        if active { p.arena_teal() } else { p.arena_control() },
                        if active {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(17.0))
                    .text_size(px(9.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.clip_timeline_mode = m_idx as u8;
                        cx.notify();
                    })),
                );
            }

            let vs = view.clone();
            let scrubber = interactive_clip_timeline(arena, p, move |val, _, cx| {
                vs.update(cx, |this, cx| {
                    this.workspace.arena.clip_playhead = val;
                    cx.notify();
                });
            });

            let clip_dur = 8.0_f32;
            let cur_time = format_mm_ss(arena.clip_playhead * clip_dur);
            let total_time = format_mm_ss(clip_dur);

            let transport_row = h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            arena_square_btn("tr-back", 18.0, p.arena_control(), p.arena_seam())
                                .child(icon_svg("icons/skip-back.svg", px(10.0), p.arena_text()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.arena.clip_playhead =
                                        this.workspace.arena.clip_in_norm;
                                    cx.notify();
                                })),
                        )
                        .child(
                            arena_square_btn(
                                "tr-rev",
                                18.0,
                                if arena.clip_reverse {
                                    p.arena_teal()
                                } else {
                                    p.arena_control()
                                },
                                p.arena_seam(),
                            )
                            .child(icon_svg(
                                "icons/chevron-left.svg",
                                px(10.0),
                                if arena.clip_reverse {
                                    p.arena_active_clip_text()
                                } else {
                                    p.arena_text()
                                },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_reverse =
                                    !this.workspace.arena.clip_reverse;
                                cx.notify();
                            })),
                        )
                        .child(
                            arena_square_btn(
                                "tr-play",
                                18.0,
                                if arena.clip_playing {
                                    p.arena_teal()
                                } else {
                                    p.arena_control()
                                },
                                p.arena_seam(),
                            )
                            .child(icon_svg(
                                "icons/play.svg",
                                px(10.0),
                                if arena.clip_playing {
                                    p.arena_active_clip_text()
                                } else {
                                    p.arena_text()
                                },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_playing = true;
                                cx.notify();
                            })),
                        )
                        .child(
                            arena_square_btn(
                                "tr-pause",
                                18.0,
                                if !arena.clip_playing {
                                    p.arena_amber()
                                } else {
                                    p.arena_control()
                                },
                                p.arena_seam(),
                            )
                            .child(icon_svg(
                                "icons/pause.svg",
                                px(10.0),
                                if !arena.clip_playing {
                                    p.arena_active_clip_text()
                                } else {
                                    p.arena_text()
                                },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_playing = false;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(SharedString::from(format!("{cur_time}.40 / {total_time}.00"))),
                );

            let play_modes = [
                (ClipPlayMode::Loop, s.play_mode_loop),
                (ClipPlayMode::Bounce, s.play_mode_bounce),
                (ClipPlayMode::OneShot, s.play_mode_oneshot),
                (ClipPlayMode::Pause, s.play_mode_pause),
            ];
            let mut pm_row = h_flex().w_full().gap(px(2.0));
            for (pm, lbl) in play_modes {
                let active = arena.clip_play_mode == pm;
                pm_row = pm_row.child(
                    flat_btn(
                        format!("pm-{lbl}"),
                        lbl,
                        if active { p.arena_teal() } else { p.arena_control() },
                        if active {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(17.0))
                    .text_size(px(9.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.clip_play_mode = pm;
                        cx.notify();
                    })),
                );
            }

            let v_spd = view.clone();
            let v_spdr = view.clone();
            let spd_slider = recessed_slider(
                RecessedSliderSpec {
                    elem_id: "clip-speed",
                    drag_id: ParamDragId::ClipSpeed,
                    label: s.clip_speed_label.into(),
                    value_text: format!("{:.2}×", arena.clip_speed).into(),
                    norm: ((arena.clip_speed - 0.1) / 3.9).clamp(0.0, 1.0),
                    fill_color: p.arena_teal(),
                    danger_mode: false,
                    bipolar: false,
                    mod_source: ModSource::None,
                    mod_level: 0.0,
                    track_height_px: 17.0,
                    label_width_px: 64.0,
                    value_width_px: 44.0,
                    show_mod_badge: false,
                    midi_badge: None,
                    midi_armed: false,
                },
                p,
                s,
                move |val, _, cx| {
                    v_spd.update(cx, |this, cx| {
                        this.workspace.arena.clip_speed = 0.1 + val * 3.9;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_spdr.update(cx, |this, cx| {
                        this.workspace.arena.clip_speed = 1.0;
                        cx.notify();
                    });
                },
                None,
            );

            // Cue 1..6 + Loopr 1/4..2
            let mut cue_row = h_flex().w_full().gap(px(2.0)).items_center();
            cue_row = cue_row.child(
                div()
                    .w(px(52.0))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.cue_label),
            );
            for idx in 0..6usize {
                let has_cue = arena.clip_cues[idx].is_some();
                let is_cur = arena.active_cue == idx as u8;
                cue_row = cue_row.child(
                    flat_btn(
                        format!("clip-cue-{idx}"),
                        format!("{}", idx + 1),
                        if is_cur {
                            p.arena_teal()
                        } else if has_cue {
                            p.arena_control_hover()
                        } else {
                            p.arena_well()
                        },
                        if is_cur {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(16.0))
                    .font_family("Consolas")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pos) = this.workspace.arena.clip_cues[idx] {
                            this.workspace.arena.clip_playhead = pos;
                        } else {
                            this.workspace.arena.clip_cues[idx] =
                                Some(this.workspace.arena.clip_playhead);
                        }
                        this.workspace.arena.active_cue = idx as u8;
                        cx.notify();
                    })),
                );
            }

            let loopr_opts = [(1u8, "1/4"), (2, "1/2"), (3, "1"), (4, "2")];
            let mut loopr_row = h_flex().w_full().gap(px(2.0)).items_center();
            loopr_row = loopr_row.child(
                div()
                    .w(px(52.0))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.beat_loopr_label),
            );
            for (val, lbl) in loopr_opts {
                let active = arena.beat_loopr == Some(val);
                loopr_row = loopr_row.child(
                    flat_btn(
                        format!("loopr-{val}"),
                        lbl,
                        if active { p.arena_teal() } else { p.arena_control() },
                        if active {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(16.0))
                    .font_family("Consolas")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.beat_loopr = if this.workspace.arena.beat_loopr == Some(val) {
                            None
                        } else {
                            Some(val)
                        };
                        cx.notify();
                    })),
                );
            }

            // Trigger / Snap / Autopilot compact strip
            let trig_row = h_flex()
                .w_full()
                .gap(px(3.0))
                .child(
                    flat_btn(
                        "trig-style",
                        format!(
                            "{}: {}",
                            s.trig_style_label,
                            if arena.trigger_style == TriggerStyle::Normal {
                                s.trig_style_normal
                            } else {
                                s.trig_style_piano
                            }
                        ),
                        p.arena_control(),
                        p.arena_text(),
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(17.0))
                    .text_size(px(9.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.trigger_style =
                            if this.workspace.arena.trigger_style == TriggerStyle::Normal {
                                TriggerStyle::Piano
                            } else {
                                TriggerStyle::Normal
                            };
                        cx.notify();
                    })),
                )
                .child(
                    flat_btn(
                        "trig-snap",
                        format!(
                            "{}: {}",
                            s.trig_snap_label,
                            if arena.beat_snap == BeatSnapMode::OneBeat {
                                s.trig_snap_1beat
                            } else {
                                s.trig_snap_1bar
                            }
                        ),
                        p.arena_control(),
                        p.arena_text(),
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(17.0))
                    .text_size(px(9.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_snap =
                            if this.workspace.arena.beat_snap == BeatSnapMode::OneBeat {
                                BeatSnapMode::OneBar
                            } else {
                                BeatSnapMode::OneBeat
                            };
                        cx.notify();
                    })),
                )
                .child(
                    flat_btn(
                        "trig-auto",
                        format!(
                            "{}: {}",
                            s.trig_auto_label,
                            if arena.autopilot == AutopilotMode::Off {
                                s.trig_auto_off
                            } else {
                                s.trig_auto_next
                            }
                        ),
                        p.arena_control(),
                        p.arena_text(),
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(17.0))
                    .text_size(px(9.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.autopilot =
                            if this.workspace.arena.autopilot == AutopilotMode::Off {
                                AutopilotMode::Next
                            } else {
                                AutopilotMode::Off
                            };
                        cx.notify();
                    })),
                );

            content = content.child(
                v_flex()
                    .w_full()
                    .px(px(6.0))
                    .py(px(4.0))
                    .gap(px(3.0))
                    .child(mode_row)
                    .child(scrubber)
                    .child(transport_row)
                    .child(pm_row)
                    .child(spd_slider)
                    .child(cue_row)
                    .child(loopr_row)
                    .child(trig_row),
            );
        }

        // Clip Video Section
        content = content.child(
            arena_section_header(
                "clip-sec-video",
                s.clip_section_video,
                arena.sec_clip_video,
                None,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.sec_clip_video = !this.workspace.arena.sec_clip_video;
                cx.notify();
            })),
        );

        if arena.sec_clip_video {
            let mut fit_row = h_flex().w_full().gap(px(2.0)).items_center();
            fit_row = fit_row.child(
                div()
                    .w(px(64.0))
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.clip_fit_label),
            );
            for (f_idx, lbl) in s.clip_fit_modes.into_iter().enumerate() {
                let active = arena.clip_fit_mode as usize == f_idx;
                fit_row = fit_row.child(
                    flat_btn(
                        format!("clip-fit-{f_idx}"),
                        lbl,
                        if active { p.arena_teal() } else { p.arena_control() },
                        if active {
                            p.arena_active_clip_text()
                        } else {
                            p.arena_text()
                        },
                        p.arena_seam(),
                    )
                    .flex_1()
                    .h(px(16.0))
                    .text_size(px(9.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.clip_fit_mode = f_idx as u8;
                        cx.notify();
                    })),
                );
            }

            let vco = view.clone();
            let vcor = view.clone();
            let vcs = view.clone();
            let vcsr = view.clone();
            let vcx = view.clone();
            let vcxr = view.clone();
            let vcy = view.clone();
            let vcyr = view.clone();
            let vcr = view.clone();
            let vcrr = view.clone();

            content = content.child(
                v_flex()
                    .w_full()
                    .px(px(6.0))
                    .py(px(4.0))
                    .gap(px(2.0))
                    .child(fit_row)
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-op",
                            drag_id: ParamDragId::ClipOpacity,
                            label: s.opacity_label.into(),
                            value_text: format!("{}%", (arena.clip_opacity * 100.0).round() as u32).into(),
                            norm: arena.clip_opacity,
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vco.update(cx, |this, cx| {
                                this.workspace.arena.clip_opacity = val;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vcor.update(cx, |this, cx| {
                                this.workspace.arena.clip_opacity = 1.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-sc",
                            drag_id: ParamDragId::ClipScale,
                            label: s.scale_label.into(),
                            value_text: format!("{:.0}%", arena.clip_scale * 100.0).into(),
                            norm: ((arena.clip_scale - 0.25) / 2.75).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vcs.update(cx, |this, cx| {
                                this.workspace.arena.clip_scale = 0.25 + val * 2.75;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vcsr.update(cx, |this, cx| {
                                this.workspace.arena.clip_scale = 1.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-px",
                            drag_id: ParamDragId::ClipPosX,
                            label: s.position_x_label.into(),
                            value_text: format!("{:+.1}", arena.clip_pos_x * 960.0).into(),
                            norm: (arena.clip_pos_x + 0.5).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vcx.update(cx, |this, cx| {
                                this.workspace.arena.clip_pos_x = val - 0.5;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vcxr.update(cx, |this, cx| {
                                this.workspace.arena.clip_pos_x = 0.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-py",
                            drag_id: ParamDragId::ClipPosY,
                            label: s.position_y_label.into(),
                            value_text: format!("{:+.1}", arena.clip_pos_y * 540.0).into(),
                            norm: (arena.clip_pos_y + 0.5).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vcy.update(cx, |this, cx| {
                                this.workspace.arena.clip_pos_y = val - 0.5;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vcyr.update(cx, |this, cx| {
                                this.workspace.arena.clip_pos_y = 0.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-rot",
                            drag_id: ParamDragId::ClipRotZ,
                            label: s.rotation_z_label.into(),
                            value_text: format!("{:.1}°", arena.clip_rot_deg).into(),
                            norm: ((arena.clip_rot_deg + 180.0) / 360.0).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vcr.update(cx, |this, cx| {
                                this.workspace.arena.clip_rot_deg = val * 360.0 - 180.0;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vcrr.update(cx, |this, cx| {
                                this.workspace.arena.clip_rot_deg = 0.0;
                                cx.notify();
                            });
                        },
                        None,
                    )),
            );
        }

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(header)
            .child(
                div()
                    .id("col3-clip-scroll")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(content),
            )
    }

    // ---- Col 4: Files | Effects | Sources | MIDI | Advanced Output Browser ----
    fn render_col4_browser(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let make_tab = |tab: ArenaBrowserTab, label: &'static str, id: &'static str| {
            let active = arena.browser_tab == tab;
            div()
                .id(id)
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(to_gpui_rgb(if active {
                    p.arena_panel()
                } else {
                    p.arena_header()
                }))
                .border_r_1()
                .border_b_1()
                .border_color(to_gpui_rgb(if active {
                    p.arena_teal_bright()
                } else {
                    p.arena_seam()
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.browser_tab = tab;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(to_gpui_rgb(if active {
                            p.arena_text()
                        } else {
                            p.arena_muted()
                        }))
                        .truncate()
                        .child(label),
                )
        };

        let tab_bar = h_flex()
            .w_full()
            .h(px(20.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(make_tab(ArenaBrowserTab::Files, s.tab_files, "br-tab-files"))
            .child(make_tab(ArenaBrowserTab::Effects, s.tab_effects, "br-tab-fx"))
            .child(make_tab(ArenaBrowserTab::Sources, s.tab_sources, "br-tab-src"))
            .child(make_tab(ArenaBrowserTab::MidiMap, s.tab_midi, "br-tab-midi"))
            .child(make_tab(ArenaBrowserTab::Outputs, s.tab_outputs, "br-tab-out"));

        let body: AnyElement = match arena.browser_tab {
            ArenaBrowserTab::Files => self.render_browser_files(cx),
            ArenaBrowserTab::Effects => self.render_browser_effects(cx),
            ArenaBrowserTab::Sources => self.render_browser_sources(cx),
            ArenaBrowserTab::MidiMap => self.render_browser_midi(cx),
            ArenaBrowserTab::Outputs => self.render_browser_outputs(cx),
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(tab_bar)
            .child(
                div()
                    .id("col4-browser-scroll")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }

    fn render_browser_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let roots = LocalFileBrowser::quick_roots();
        let cur_dir = self.file_browser.current_dir().display().to_string();
        let entries = self.file_browser.entries();

        let mut root_bar = h_flex().w_full().gap(px(2.0)).flex_wrap();
        let samples_dir = PathBuf::from("assets/samples");
        if samples_dir.is_dir() {
            root_bar = root_bar.child(
                flat_btn(
                    "fb-root-samples",
                    s.file_samples_btn,
                    p.arena_teal(),
                    p.arena_active_clip_text(),
                    p.arena_seam(),
                )
                .h(px(16.0))
                .text_size(px(9.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.file_browser.navigate_to("assets/samples");
                    cx.notify();
                })),
            );
        }
        for (idx, rt) in roots.into_iter().take(5).enumerate() {
            let path = rt.path.clone();
            root_bar = root_bar.child(
                flat_btn(
                    format!("fb-root-{idx}"),
                    rt.label,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(16.0))
                .text_size(px(9.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.file_browser.navigate_to(&path);
                    cx.notify();
                })),
            );
        }

        let nav_bar = h_flex()
            .w_full()
            .gap(px(3.0))
            .items_center()
            .child(
                flat_btn("fb-up", s.file_up_btn, p.arena_control(), p.arena_text(), p.arena_seam())
                    .h(px(17.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.file_browser.navigate_up();
                        cx.notify();
                    })),
            )
            .child(
                flat_btn(
                    "fb-refresh",
                    s.file_refresh_btn,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.file_browser.refresh();
                    cx.notify();
                })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(17.0))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .px(px(5.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .truncate()
                            .child(cur_dir),
                    ),
            );

        let mut list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()));

        if entries.is_empty() {
            list = list.child(
                div()
                    .p(px(8.0))
                    .text_size(px(10.0))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.file_empty_hint),
            );
        } else {
            for (idx, entry) in entries.iter().enumerate() {
                let is_dir = entry.kind == FileEntryKind::Dir;
                let icon = match entry.kind {
                    FileEntryKind::Dir => "icons/folder.svg",
                    FileEntryKind::Image => "icons/image.svg",
                    FileEntryKind::Video | FileEntryKind::Hap => "icons/film.svg",
                };
                let kind_col = match entry.kind {
                    FileEntryKind::Dir => p.arena_muted(),
                    FileEntryKind::Image => p.arena_teal_bright(),
                    FileEntryKind::Video | FileEntryKind::Hap => p.arena_amber(),
                };
                let size_str: SharedString = if is_dir {
                    "DIR".into()
                } else {
                    format_bytes(entry.size_bytes).into()
                };
                let path = entry.path.clone();
                let is_even = idx % 2 == 0;
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("fb-entry-{idx}")))
                        .w_full()
                        .h(px(20.0))
                        .px(px(6.0))
                        .bg(to_gpui_rgb(if is_even {
                            p.arena_well()
                        } else {
                            Color::hex(0x171717)
                        }))
                        .border_b_1()
                        .border_color(to_gpui_rgb(p.arena_seam()))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if is_dir {
                                let _ = this.file_browser.navigate_to(&path);
                            } else {
                                this.load_file_into_slot(&path, true);
                            }
                            cx.notify();
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .child(icon_svg(icon, px(11.0), kind_col))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .truncate()
                                        .child(entry.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(9.0))
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .flex_shrink_0()
                                .child(size_str),
                        ),
                );
            }
        }

        let mut wrap = v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(root_bar)
            .child(nav_bar)
            .child(list);

        if let Some(err) = &self.last_media_error {
            wrap = wrap.child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(Color::hex(0x2a0d10)))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_red()))
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(err.clone()),
            );
        }
        wrap.into_any_element()
    }

    fn render_browser_effects(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let query = self.search_input.read(cx).value().to_string().to_lowercase();

        let search_row = Input::new(&self.search_input).xsmall().w_full();
        let mut list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()));

        for (idx, (name, cat, _cat_id, desc)) in s.browser_effects.iter().enumerate() {
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !desc.to_lowercase().contains(&query)
            {
                continue;
            }
            let active = arena
                .effects_stack
                .iter()
                .any(|fx| fx.kind_id == idx as u8 && !fx.bypassed);
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("br-fx-{idx}")))
                    .w_full()
                    .h(px(20.0))
                    .px(px(6.0))
                    .bg(to_gpui_rgb(if active {
                        Color::hex(0x1a3834)
                    } else if idx % 2 == 0 {
                        p.arena_well()
                    } else {
                        Color::hex(0x171717)
                    }))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.toggle_or_add_effect(idx as u8, name, cat);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgb(if active {
                                p.arena_teal_bright()
                            } else {
                                p.arena_text()
                            }))
                            .truncate()
                            .child(*name),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(*cat),
                    ),
            );
        }

        v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(search_row)
            .child(list)
            .into_any_element()
    }

    fn render_browser_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let query = self.search_input.read(cx).value().to_string().to_lowercase();

        let search_row = Input::new(&self.search_input).xsmall().w_full();
        let mut list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()));

        for (sh_id, (name, beat, _cat_id, desc)) in s.browser_sources.iter().enumerate() {
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !desc.to_lowercase().contains(&query)
            {
                continue;
            }
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("br-src-{sh_id}")))
                    .w_full()
                    .h(px(20.0))
                    .px(px(6.0))
                    .bg(to_gpui_rgb(if sh_id % 2 == 0 {
                        p.arena_well()
                    } else {
                        Color::hex(0x171717)
                    }))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mount_source_to_slot(sh_id as u8, name);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .truncate()
                            .child(*name),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(*beat),
                    ),
            );
        }

        v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(search_row)
            .child(list)
            .into_any_element()
    }

    fn render_browser_midi(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let in_ports = self.midi_host.list_input_ports();
        let out_ports = self.midi_host.list_output_ports();

        let learn_bar = h_flex()
            .w_full()
            .gap(px(4.0))
            .items_center()
            .child(
                flat_btn(
                    "midi-panel-learn",
                    s.midi_map_btn,
                    if arena.show_midi_map {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.show_midi_map {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    p.arena_seam(),
                )
                .flex_1()
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.show_midi_map = !this.workspace.arena.show_midi_map;
                    if !this.workspace.arena.show_midi_map {
                        this.midi_router.cancel_learn();
                    }
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "midi-panel-clear",
                    s.midi_clear_btn,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.midi_router.cancel_learn();
                    cx.notify();
                })),
            );

        let mut in_list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.midi_in_ports_label),
            );
        if in_ports.is_empty() {
            in_list = in_list.child(
                div()
                    .px(px(5.0))
                    .py(px(3.0))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_no_ports),
            );
        } else {
            for (idx, name) in in_ports.into_iter().enumerate() {
                let connected = self.midi_host.active_input_name() == Some(name.as_str());
                in_list = in_list.child(
                    h_flex()
                        .id(SharedString::from(format!("midi-in-{idx}")))
                        .px(px(5.0))
                        .h(px(18.0))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.midi_host.open_input_port(idx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgb(if connected {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_text()
                                }))
                                .truncate()
                                .child(name),
                        )
                        .child(led_dot(connected, p.arena_teal_bright(), p)),
                );
            }
        }

        let mut out_list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.midi_out_ports_label),
            );
        if out_ports.is_empty() {
            out_list = out_list.child(
                div()
                    .px(px(5.0))
                    .py(px(3.0))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_no_ports),
            );
        } else {
            for (idx, name) in out_ports.into_iter().enumerate() {
                let connected = self.midi_host.active_output_name() == Some(name.as_str());
                out_list = out_list.child(
                    h_flex()
                        .id(SharedString::from(format!("midi-out-{idx}")))
                        .px(px(5.0))
                        .h(px(18.0))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.midi_host.open_output_port(idx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(to_gpui_rgb(if connected {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_text()
                                }))
                                .truncate()
                                .child(name),
                        )
                        .child(led_dot(connected, p.arena_teal_bright(), p)),
                );
            }
        }

        // Bindings summary
        let mut binds_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .font_family("Consolas")
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(format!(
                        "ACTIVE BINDINGS ({})",
                        self.midi_router.bindings().len()
                    )),
            );
        for b in self.midi_router.bindings().iter().take(6) {
            let tag = self
                .midi_router
                .describe_binding(&b.target)
                .unwrap_or_default();
            binds_box = binds_box.child(
                h_flex()
                    .px(px(5.0))
                    .h(px(17.0))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(format!("{:?}", b.target)),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(9.0))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(tag),
                    ),
            );
        }

        // Live MIDI Log
        let mut log_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .p(px(4.0))
            .gap(px(1.0))
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_live_log_label),
            );
        for line in self.midi_router.recent_log().iter().rev().take(4) {
            log_box = log_box.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(line.clone()),
            );
        }

        v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(learn_bar)
            .child(in_list)
            .child(out_list)
            .child(binds_box)
            .child(log_box)
            .into_any_element()
    }

    fn render_browser_outputs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let slice = self.workspace.slices.first().copied().unwrap_or(OutputSlice {
            id: 0,
            offset_x_px: 0.0,
            offset_y_px: 0.0,
            width_px: 1920.0,
            height_px: 1080.0,
        });
        let view = cx.entity().clone();
        let displays = enumerate_displays(cx);

        let top_controls = h_flex()
            .w_full()
            .gap(px(4.0))
            .child(
                flat_btn(
                    "adv-warp-toggle",
                    s.adv_warp_enable,
                    if arena.slice_warp_enabled {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.slice_warp_enabled {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    if arena.slice_warp_enabled {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    },
                )
                .flex_1()
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.slice_warp_enabled =
                        !this.workspace.arena.slice_warp_enabled;
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "adv-warp-reset",
                    s.adv_warp_reset,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.slice_corners =
                        [[0.09, 0.11], [0.92, 0.04], [0.96, 0.93], [0.04, 0.89]];
                    this.workspace.arena.edge_blend_4 = [0.14, 0.14, 0.04, 0.04];
                    cx.notify();
                })),
            );

        let vw = view.clone();
        let warp_canvas = div().w_full().h(px(138.0)).child(interactive_slice_warp_canvas(
            slice,
            arena,
            p,
            move |corner_idx, pos, _, cx| {
                vw.update(cx, |this, cx| {
                    if corner_idx < 4 {
                        this.workspace.arena.slice_corners[corner_idx] = pos;
                        this.workspace.arena.slice_warp_enabled = true;
                    }
                    cx.notify();
                });
            },
        ));

        let edge_labels = [
            s.adv_edge_left,
            s.adv_edge_right,
            s.adv_edge_top,
            s.adv_edge_bottom,
        ];
        let mut blend_sliders = v_flex().w_full().gap(px(2.0));
        for (idx, lbl) in edge_labels.into_iter().enumerate() {
            let val = arena.edge_blend_4[idx];
            let ve = view.clone();
            let ver = view.clone();
            blend_sliders = blend_sliders.child(recessed_slider(
                RecessedSliderSpec {
                    elem_id: &format!("adv-edge-{idx}"),
                    drag_id: ParamDragId::EdgeBlendEdge(idx),
                    label: lbl.into(),
                    value_text: format!("{:.0}%", val * 100.0).into(),
                    norm: (val / 0.45).clamp(0.0, 1.0),
                    fill_color: p.arena_teal(),
                    danger_mode: false,
                    bipolar: false,
                    mod_source: ModSource::None,
                    mod_level: 0.0,
                    track_height_px: 17.0,
                    label_width_px: 76.0,
                    value_width_px: 44.0,
                    show_mod_badge: false,
                    midi_badge: None,
                    midi_armed: false,
                },
                p,
                s,
                move |n, _, cx| {
                    ve.update(cx, |this, cx| {
                        this.workspace.arena.edge_blend_4[idx] = n * 0.45;
                        this.workspace.arena.slice_warp_enabled = true;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    ver.update(cx, |this, cx| {
                        this.workspace.arena.edge_blend_4[idx] = 0.0;
                        cx.notify();
                    });
                },
                None,
            ));
        }

        let mut targets_row = h_flex().w_full().gap(px(3.0)).flex_wrap();
        for d in displays {
            let d_idx = d.index;
            targets_row = targets_row.child(
                flat_btn(
                    format!("adv-disp-{d_idx}"),
                    d.label,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(18.0))
                .text_size(px(9.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.stage_output.open_window(Some(d_idx), true, cx);
                    cx.notify();
                })),
            );
        }
        targets_row = targets_row.child(
            flat_btn(
                "adv-disp-win",
                s.adv_window_btn,
                if self.stage_output.is_open() {
                    p.arena_teal()
                } else {
                    p.arena_control()
                },
                if self.stage_output.is_open() {
                    p.arena_active_clip_text()
                } else {
                    p.arena_text()
                },
                p.arena_seam(),
            )
            .h(px(18.0))
            .text_size(px(9.0))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.stage_output.is_open() {
                    this.stage_output.close();
                } else {
                    let _ = this.stage_output.open_window(None, false, cx);
                }
                cx.notify();
            })),
        );

        v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(top_controls)
            .child(warp_canvas)
            .child(blend_sliders)
            .child(
                div()
                    .pt(px(2.0))
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.adv_targets_label),
            )
            .child(targets_row)
            .into_any_element()
    }

    // =========================================================================
    // 5. BOTTOM COLLAPSIBLE DJ BOOTH SYNC STRIP (58px, #161616)
    // =========================================================================
    fn render_dj_booth_strip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let snap = &self.net_snapshot;

        let prolink_up = snap.ports.prolink_50001.is_listening();
        let slq_up = snap.ports.stagelinq_51337.is_listening();
        let osc_up = snap.ports.osc_7000.is_listening();
        let dmx_up = snap.ports.artnet_6454.is_listening();

        let left_status = v_flex()
            .w(px(360.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(Color::hex(0x161616)))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(6.0))
            .py(px(4.0))
            .justify_between()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(s.dj_strip_title),
                    )
                    .child(
                        flat_btn(
                            "dj-loopback-burst",
                            s.dj_send_loopback,
                            p.arena_control(),
                            p.arena_teal_bright(),
                            p.arena_seam(),
                        )
                        .h(px(16.0))
                        .text_size(px(9.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = this.net_sync.send_loopback_demo_burst();
                            cx.notify();
                        })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .child(led_dot(prolink_up, p.arena_teal_bright(), p))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(8.5))
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(format!("ProDJ:50001 ({})", snap.prolink_packets)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .child(led_dot(slq_up, p.arena_teal_bright(), p))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(8.5))
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(format!("SLQ:51337 ({})", snap.stagelinq_packets)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .child(led_dot(osc_up, p.arena_amber(), p))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(8.5))
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(format!("OSC ({})", snap.osc_packets)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .child(led_dot(dmx_up, p.arena_amber(), p))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(8.5))
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(format!("DMX ({})", snap.artnet_packets)),
                            ),
                    ),
            );

        let deck_a = &arena.pro_link.decks[0];
        let deck_b = &arena.pro_link.decks[1];
        let live_d1 = &snap.decks[0];
        let live_d2 = if snap.decks[2].online {
            &snap.decks[2]
        } else {
            &snap.decks[1]
        };

        let deck_card = |ui_deck: &crate::workspace::DjDeckStatus,
                         live: &crate::real_net_sync::LiveDjDeck,
                         fallback_name: &'static str| {
            let title: SharedString = if !live.track_title.is_empty() {
                live.track_title.clone().into()
            } else if live.online && !live.model.is_empty() {
                format!("{} · {}", live.model, ui_deck.track_title).into()
            } else {
                ui_deck.track_title.into()
            };
            let deck_tag: SharedString = if live.protocol == NetDeckProtocol::StageLinQ {
                "SC6000".into()
            } else if !live.model.is_empty() {
                live.model.clone().into()
            } else {
                fallback_name.into()
            };
            let bpm = if live.effective_bpm > 10.0 {
                live.effective_bpm
            } else {
                ui_deck.bpm
            };
            let on_air = live.on_air || ui_deck.on_air;

            v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .bg(to_gpui_rgb(p.arena_well()))
                .border_1()
                .border_color(to_gpui_rgb(if on_air {
                    p.arena_red()
                } else {
                    p.arena_seam()
                }))
                .p(px(3.0))
                .gap(px(2.0))
                .child(
                    h_flex()
                        .w_full()
                        .h(px(14.0))
                        .justify_between()
                        .items_center()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .px(px(4.0))
                                        .bg(to_gpui_rgb(if on_air {
                                            p.arena_red()
                                        } else {
                                            p.arena_control()
                                        }))
                                        .font_family("Consolas")
                                        .text_size(px(8.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                                        .child(deck_tag),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .truncate()
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(9.0))
                                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                .flex_shrink_0()
                                .child(format!("{bpm:.2} BPM · B{}", ui_deck.beat_in_bar)),
                        ),
                )
                .child(cdj_waveform_canvas(ui_deck, arena.beat_phase, p).w_full().flex_1())
        };

        h_flex()
            .w_full()
            .h(px(58.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(Color::hex(0x161616)))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(left_status)
            .child(
                h_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .p(px(4.0))
                    .gap(px(6.0))
                    .child(deck_card(deck_a, live_d1, "CDJ-1"))
                    .child(deck_card(deck_b, live_d2, "CDJ-2")),
            )
    }

    fn render_shortcuts_overlay(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let mut rows = v_flex().w_full().gap(px(4.0));
        for (k, desc) in s.shortcuts_list {
            rows = rows.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .py(px(2.0))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(k),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(desc),
                    ),
            );
        }

        div()
            .id("shortcuts-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(to_gpui_hsla_alpha(Color::hex(0x000000), 0.72))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.show_shortcuts = false;
                cx.notify();
            }))
            .child(
                v_flex()
                    .w(px(380.0))
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(arena_panel_header(
                        s.shortcuts_title,
                        Some(
                            flat_btn(
                                "sc-close",
                                s.close_label,
                                p.arena_control(),
                                p.arena_text(),
                                p.arena_seam(),
                            )
                            .h(px(15.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.show_shortcuts = false;
                                cx.notify();
                            }))
                            .into_any_element(),
                        ),
                        p,
                    ))
                    .child(div().p(px(10.0)).child(rows)),
            )
    }

    fn render_workspace(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;

        let mut root = v_flex()
            .id("arena-workspace-root")
            .font_family("Noto Sans SC")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.arena_seam()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_global_key(ev, window, cx);
            }))
            .child(self.render_top_menu_bar(cx));

        if is_on_air {
            root = root.child(self.render_on_air_tally_strip(cx));
        }

        root = root
            .child(self.render_clip_matrix_section(cx))
            .child(div().flex_1().w_full().min_h_0().child(self.render_lower_dock(cx)));

        if self.workspace.arena.show_dj_booth {
            root = root.child(self.render_dj_booth_strip(cx));
        }

        root.when(self.workspace.arena.show_shortcuts, |this| {
            this.child(self.render_shortcuts_overlay(cx))
        })
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame_pending {
            self.first_frame_pending = false;
            win_icon::apply_current_thread_window_icons();
            self.focus_handle.focus(window, cx);
        }
        if self.theme_dirty {
            self.theme_dirty = false;
            sync_gpui_component_theme(&self.theme, cx);
        }

        if self.show_splash {
            if self.gpu.splash_hero_image.is_none() || !self.splash_frozen_demo {
                self.gpu.render_splash_assets(self.elapsed_sec);
            }
        } else {
            self.gpu.render_tick(
                &self.workspace,
                &self.telemetry,
                self.elapsed_sec,
                self.workspace.arena.freeze_hold,
            );
            if self.stage_output.is_open() {
                if let Some(frame) = self.gpu.program_image.clone() {
                    self.stage_output.push_frame(frame);
                }
            }
        }
        self.gpu.flush_dropped_images(window);

        if self.show_splash {
            return self.render_splash_screen(cx).into_any_element();
        }
        self.render_workspace(cx).into_any_element()
    }
}

#[cfg(target_os = "macos")]
fn studio_application() -> gpui::Application {
    gpui::Application::with_platform(std::rc::Rc::new(gpui_macos::MacPlatform::new(false)))
}

#[cfg(target_os = "windows")]
fn studio_application() -> gpui::Application {
    gpui::Application::with_platform(std::rc::Rc::new(
        gpui_windows::WindowsPlatform::new(false)
            .expect("failed to initialize Windows GPUI platform"),
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn studio_application() -> gpui::Application {
    panic!("VoidCast native gpui-ui window requires macOS or Windows platform backend")
}

/// Launches the native Resolume Arena 7 GPU Studio desktop window (`1600x960`).
pub fn launch_native_studio(
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    window_title: String,
    startup: StartupMode,
    locale: Locale,
    capture_path: Option<String>,
) {
    let mut gpu = GpuPreviewPipeline::new();
    gpu.render_splash_assets(0.42);
    gpu.render_tick(&workspace, &telemetry, 0.42, false);
    studio_application()
        .with_assets(StudioAssets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            sync_gpui_component_theme(&theme, cx);
            let bounds =
                WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(1600.), px(960.)), cx));
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    titlebar: Some(TitlebarOptions {
                        title: Some(SharedString::from(window_title.clone())),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    win_icon::apply_current_thread_window_icons();
                    window.activate_window();
                    let view = cx.new(|cx| {
                        VoidCastStudioView::new(
                            StudioLaunchConfig {
                                theme,
                                workspace: workspace.clone(),
                                telemetry: telemetry.clone(),
                                gpu,
                                startup,
                                locale,
                                capture_path: capture_path.clone(),
                            },
                            window,
                            cx,
                        )
                    });
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .detach();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_metadata_helpers_cover_all_twelve_starters_and_fx() {
        let s = strings(Locale::ZhCn);
        for id in 0..12u8 {
            assert!(!shader_title(id, s).is_empty());
            assert!(!shader_full_title(id, s).is_empty());
            assert!(!shader_beat_tag(id, s).is_empty());
        }
        assert!(!fx_clip_title(EffectClipKind::Kaleidoscope, s).is_empty());
        assert_eq!(localized_blend_label(BlendMode::Multiply, s), s.blend_multiply);
    }
}
