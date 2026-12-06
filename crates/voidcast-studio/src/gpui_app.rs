//! Native GPU ShadCN Studio Window built on Zed's `gpui` + `gpui-component`.
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).
//! Supports Chinese-first (`zh-CN`) & English (`en-US`) i18n, starter procedural sample clips,
//! full Resolume Arena 7 Authoring workspace, and a structurally separate On-Air console.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, rgb, size, App, Context, Div, FocusHandle, Focusable, FontWeight,
    Image, ImageFormat, ImageSource, KeyDownEvent, ObjectFit, Render, Rgba, SharedString,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{h_flex, v_flex, Root, Sizable as _};

use crate::i18n::{strings, Locale, Strings};
use crate::telemetry::TelemetryBank;
use crate::theme::{Color, StudioPalette, StudioTheme, ThemeMode};
use crate::win_icon;
use crate::workspace::{
    ArenaBrowserTab, ArenaInspectorTab, BlendMode, ClipPlayMode, CrossfaderBus, StudioMode,
    StudioWorkspace,
};

const VISIBLE_LAYERS: usize = 4;
const VISIBLE_COLS: usize = 8;
const SPLASH_DURATION_SECS: f32 = 2.2;
const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/brand/voidcast-logo.png");

/// Controls whether the application boots through the animated GPU Splash Screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    AnimatedSplash,
    DemoSplash72,
    NoSplash,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtworkKind {
    AudioSpectrum,
    TestBars,
    LaserBeams,
    PulseScan,
    GlitchWave,
    MsdfTitle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    AudioFft,
    TestBars,
    PrismBeams,
    PulseScan,
    GlitchWave,
    StageTitle,
}

impl SampleKind {
    const fn short_name(self, s: &Strings) -> &'static str {
        match self {
            Self::AudioFft => s.sample_audio_fft_short,
            Self::TestBars => s.sample_test_bars_short,
            Self::PrismBeams => s.sample_prism_beams_short,
            Self::PulseScan => s.sample_pulse_scan_short,
            Self::GlitchWave => s.sample_glitch_wave_short,
            Self::StageTitle => s.sample_stage_title_short,
        }
    }

    const fn full_name(self, s: &Strings) -> &'static str {
        match self {
            Self::AudioFft => s.sample_audio_fft_full,
            Self::TestBars => s.sample_test_bars_full,
            Self::PrismBeams => s.sample_prism_beams_full,
            Self::PulseScan => s.sample_pulse_scan_full,
            Self::GlitchWave => s.sample_glitch_wave_full,
            Self::StageTitle => s.sample_stage_title_full,
        }
    }

    const fn codec(self) -> &'static str {
        match self {
            Self::AudioFft => "CHOP",
            Self::TestBars => "GEN",
            Self::PrismBeams | Self::PulseScan | Self::GlitchWave => "WGSL",
            Self::StageTitle => "MSDF",
        }
    }

    const fn vram_mb(self) -> u32 {
        match self {
            Self::AudioFft => 8,
            Self::TestBars => 4,
            Self::PrismBeams => 12,
            Self::PulseScan => 10,
            Self::GlitchWave => 14,
            Self::StageTitle => 16,
        }
    }

    const fn artwork(self) -> ArtworkKind {
        match self {
            Self::AudioFft => ArtworkKind::AudioSpectrum,
            Self::TestBars => ArtworkKind::TestBars,
            Self::PrismBeams => ArtworkKind::LaserBeams,
            Self::PulseScan => ArtworkKind::PulseScan,
            Self::GlitchWave => ArtworkKind::GlitchWave,
            Self::StageTitle => ArtworkKind::MsdfTitle,
        }
    }
}

/// Built-in procedural starter sample slots ONLY (6 genuine starter samples, remaining slots empty).
const STARTER_SAMPLES: [(u16, u16, SampleKind); 6] = [
    (0, 0, SampleKind::AudioFft),
    (0, 1, SampleKind::TestBars),
    (1, 0, SampleKind::PrismBeams),
    (1, 1, SampleKind::PulseScan),
    (2, 0, SampleKind::GlitchWave),
    (3, 0, SampleKind::StageTitle),
];

#[inline]
fn starter_sample_at(layer: u16, col: u16) -> Option<SampleKind> {
    STARTER_SAMPLES
        .iter()
        .find(|&&(l, c, _)| l == layer && c == col)
        .map(|&(_, _, kind)| kind)
}

#[inline]
fn to_gpui_rgb(c: Color) -> Rgba {
    rgb(((u32::from(c.r)) << 16) | ((u32::from(c.g)) << 8) | u32::from(c.b))
}

#[inline]
fn localized_blend_label(blend: BlendMode, s: &Strings) -> &'static str {
    match blend {
        BlendMode::Alpha => s.blend_alpha,
        BlendMode::Add => s.blend_add,
        BlendMode::Screen => s.blend_screen,
        BlendMode::FiftyAdd => s.blend_50add,
    }
}

fn pill(
    label: impl Into<SharedString>,
    bg: Color,
    fg: Color,
    border: Option<Color>,
    radius_px: f32,
) -> Div {
    let mut el = div()
        .flex()
        .items_center()
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .rounded(px(radius_px))
        .px(px(6.0))
        .py(px(2.0))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
        .child(label.into());
    if let Some(b) = border {
        el = el.border_1().border_color(to_gpui_rgb(b));
    }
    el
}

fn compact_tag(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: Color,
    fg: Color,
    border: Color,
    radius_px: f32,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(radius_px))
        .px(px(5.0))
        .py(px(1.0))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
        .cursor_pointer()
        .child(label.into())
}

fn param_slider_row(
    label: &str,
    value_label: impl Into<SharedString>,
    ratio: f32,
    fill_color: Color,
    p: StudioPalette,
) -> Div {
    let pct_w = (ratio.clamp(0.05, 1.0) * 100.0).round();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .py(px(2.0))
        .child(
            div()
                .w(px(86.0))
                .text_xs()
                .text_color(to_gpui_rgb(p.muted_foreground))
                .truncate()
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .flex_1()
                .h(px(7.0))
                .bg(to_gpui_rgb(p.background))
                .border_1()
                .border_color(to_gpui_rgb(p.border))
                .rounded(px(3.0))
                .overflow_hidden()
                .child(
                    div()
                        .w(gpui::relative(pct_w / 100.0))
                        .h_full()
                        .bg(to_gpui_rgb(fill_color)),
                ),
        )
        .child(
            div()
                .w(px(80.0))
                .min_w_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.secondary_foreground))
                .text_right()
                .truncate()
                .child(value_label.into()),
        )
}

/// Renders procedural visual artwork for built-in starter samples and monitors.
fn render_procedural_artwork(kind: ArtworkKind, p: StudioPalette, height_px: f32, phase: f32) -> Div {
    let canvas = div()
        .w_full()
        .h(px(height_px))
        .bg(to_gpui_rgb(p.background))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();

    match kind {
        ArtworkKind::AudioSpectrum => {
            let heights = [0.35, 0.72, 0.90, 0.55, 0.96, 0.68, 0.84, 0.42, 0.76, 0.58];
            let mut row = h_flex()
                .w_full()
                .h_full()
                .items_end()
                .justify_center()
                .gap(px(2.0))
                .px(px(6.0))
                .pb(px(3.0));
            for (i, h) in heights.iter().enumerate() {
                let jitter = ((phase * std::f32::consts::TAU + i as f32 * 0.7).sin() * 0.10)
                    .clamp(-0.1, 0.1);
                let bh = ((h + jitter).clamp(0.18, 0.96) * (height_px - 6.0)).max(4.0);
                let col = match i % 3 {
                    0 => p.primary,
                    1 => p.preview,
                    _ => p.signal_ok,
                };
                row = row.child(div().flex_1().h(px(bh)).bg(to_gpui_rgb(col)).rounded(px(1.5)));
            }
            canvas.child(row)
        }
        ArtworkKind::TestBars => {
            let bar_cols = [
                p.foreground,
                p.primary,
                p.preview,
                p.signal_ok,
                p.destructive,
                p.secondary_foreground,
                p.muted_foreground,
            ];
            let mut row = h_flex().w_full().h_full().gap(px(2.0)).p(px(4.0));
            for col in bar_cols {
                row = row.child(div().flex_1().h_full().bg(to_gpui_rgb(col)).rounded(px(1.5)));
            }
            canvas.child(row)
        }
        ArtworkKind::LaserBeams => {
            let mut col = v_flex()
                .w_full()
                .h_full()
                .justify_center()
                .gap(px(3.0))
                .px(px(6.0));
            for idx in 0..4 {
                let offset = ((idx as f32) * 0.14 + (phase * 0.25)) % 0.45;
                let accent = if idx % 2 == 0 { p.primary } else { p.preview };
                col = col.child(
                    h_flex().w_full().pl(gpui::relative(offset)).child(
                        div()
                            .w(gpui::relative(0.52))
                            .h(px(3.5))
                            .bg(to_gpui_rgb(accent))
                            .rounded(px(2.0)),
                    ),
                );
            }
            canvas.child(col)
        }
        ArtworkKind::PulseScan => {
            let levels = [0.28, 0.52, 0.86, 0.94, 0.86, 0.52, 0.28];
            let mut row = h_flex()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .gap(px(2.5))
                .px(px(8.0));
            for (idx, lv) in levels.iter().enumerate() {
                let bh = (lv * (height_px - 8.0)).max(4.0);
                let col = if idx == 3 { p.primary } else { p.preview };
                row = row.child(div().flex_1().h(px(bh)).bg(to_gpui_rgb(col)).rounded(px(2.0)));
            }
            canvas.child(row)
        }
        ArtworkKind::GlitchWave => {
            let mut rows = v_flex()
                .w_full()
                .h_full()
                .justify_center()
                .gap(px(2.5))
                .px(px(5.0));
            let bands = [
                (0.08, 0.65, p.destructive),
                (0.24, 0.55, p.preview),
                (0.04, 0.82, p.primary),
                (0.32, 0.45, p.signal_ok),
            ];
            for (l, w, c) in bands {
                rows = rows.child(
                    h_flex().w_full().pl(gpui::relative(l)).child(
                        div()
                            .w(gpui::relative(w))
                            .h(px(4.0))
                            .bg(to_gpui_rgb(c))
                            .rounded(px(1.0)),
                    ),
                );
            }
            canvas.child(rows)
        }
        ArtworkKind::MsdfTitle => canvas.child(
            v_flex()
                .items_center()
                .justify_center()
                .gap(px(2.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.foreground))
                        .child("VOID // 零帧"),
                )
                .child(
                    div()
                        .w(px(52.0))
                        .h(px(2.0))
                        .bg(to_gpui_rgb(p.primary))
                        .rounded(px(1.0)),
                ),
        ),
    }
}

/// Root GPUI view rendering Splash, Authoring Arena Workspace, and On-Air Performance Console.
pub struct VoidCastStudioView {
    theme: StudioTheme,
    locale: Locale,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    logo_image: Arc<Image>,
    focus_handle: FocusHandle,
    show_splash: bool,
    splash_frozen_demo: bool,
    splash_progress: f32,
    shimmer_phase: f32,
    program_clip: (u16, u16),
    preview_clip: (u16, u16),
    selected_layer: u16,
    last_menu_status: &'static str,
}

impl Focusable for VoidCastStudioView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl VoidCastStudioView {
    pub fn new(
        theme: StudioTheme,
        mut workspace: StudioWorkspace,
        telemetry: TelemetryBank,
        startup: StartupMode,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_opacities = [1.0_f32, 0.85, 0.72, 1.0];
        for (idx, opacity) in default_opacities.iter().enumerate() {
            let _ = workspace.clip_matrix.set_layer_opacity(idx as u16, *opacity);
        }
        let _ = workspace.clip_matrix.trigger_slot(0, 0);
        let _ = workspace.clip_matrix.trigger_slot(1, 0);
        let _ = workspace.clip_matrix.trigger_slot(3, 0);

        let logo_image = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            LOGO_PNG_BYTES.to_vec(),
        ));

        let (show_splash, splash_frozen_demo, splash_progress) = match startup {
            StartupMode::AnimatedSplash => (true, false, 0.02),
            StartupMode::DemoSplash72 => (true, true, 0.72),
            StartupMode::NoSplash => (false, false, 1.0),
        };

        let view = Self {
            theme,
            locale,
            workspace,
            telemetry,
            logo_image,
            focus_handle: cx.focus_handle(),
            show_splash,
            splash_frozen_demo,
            splash_progress,
            shimmer_phase: 0.35,
            program_clip: (0, 0),
            preview_clip: (1, 0),
            selected_layer: 0,
            last_menu_status: "",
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
            cx.background_executor().timer(Duration::from_millis(35)).await;
            win_icon::apply_current_thread_window_icons();

            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let now = Instant::now();
                let dt = now.duration_since(last_tick).as_secs_f32().clamp(0.001, 0.1);
                last_tick = now;

                let keep_going = this
                    .update(cx, |view, cx| {
                        view.shimmer_phase = (view.shimmer_phase + dt * 0.75) % 1.0;

                        if view.show_splash && !view.splash_frozen_demo {
                            view.splash_progress += dt / SPLASH_DURATION_SECS;
                            if view.splash_progress >= 1.0 {
                                view.splash_progress = 1.0;
                                view.show_splash = false;
                            }
                        }

                        if !view.show_splash && !view.workspace.arena.freeze_hold {
                            let beats_per_sec = view.workspace.arena.bpm / 60.0;
                            view.workspace.arena.beat_phase =
                                (view.workspace.arena.beat_phase + dt * beats_per_sec * 0.25) % 1.0;
                            if view.workspace.arena.clip_playing {
                                view.workspace.arena.clip_playhead = (view.workspace.arena.clip_playhead
                                    + dt * 0.08 * view.workspace.arena.clip_speed)
                                    % 1.0;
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

    fn dismiss_splash(&mut self, cx: &mut Context<Self>) {
        self.show_splash = false;
        self.splash_progress = 1.0;
        cx.notify();
    }

    fn button_variant(cx: &App, bg: Color, fg: Color, border: Option<Color>) -> ButtonCustomVariant {
        let mut variant = ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(bg).into())
            .foreground(to_gpui_rgb(fg).into())
            .hover(to_gpui_rgb(bg).into())
            .active(to_gpui_rgb(bg).into());
        if let Some(b) = border {
            variant = variant.border(to_gpui_rgb(b).into());
        }
        variant
    }

    fn active_sample_or_default(&self, coords: (u16, u16)) -> SampleKind {
        starter_sample_at(coords.0, coords.1).unwrap_or(SampleKind::AudioFft)
    }

    // -------------------------------------------------------------------------
    // 1. NATIVE GPU ANIMATED SPLASH SCREEN (zh-CN / en-US)
    // -------------------------------------------------------------------------
    fn render_splash_screen(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let pct = (self.splash_progress * 100.0).round() as u32;
        let shimmer_left = (self.shimmer_phase * 0.82).clamp(0.0, 0.82);

        let mut log_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.control_px))
            .px(px(14.0))
            .py(px(10.0))
            .gap(px(5.0));

        let thresholds = [0.14_f32, 0.32, 0.50, 0.68, 0.88];
        for (idx, text) in s.splash_steps.iter().enumerate() {
            let threshold = thresholds[idx];
            let next_threshold = thresholds.get(idx + 1).copied().unwrap_or(1.01);
            let (tag, tag_col, text_col) = if self.splash_progress >= next_threshold {
                ("OK", p.signal_ok, p.secondary_foreground)
            } else if self.splash_progress >= threshold {
                (">>", p.primary, p.foreground)
            } else {
                ("..", p.muted_foreground, p.muted_foreground)
            };

            log_box = log_box.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(24.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(tag_col))
                            .child(tag),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(text_col))
                            .child(*text),
                    ),
            );
        }

        v_flex()
            .id("splash-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .items_center()
            .justify_between()
            .p(px(24.0))
            .cursor_pointer()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    || event.keystroke.key == "enter"
                    || event.keystroke.key == "space"
                {
                    this.dismiss_splash(cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.dismiss_splash(cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(pill(
                        s.splash_badge,
                        p.card,
                        p.muted_foreground,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .child(pill(s.splash_gpu_tag, p.card, p.preview, Some(p.border), r.badge_px))
                            .child(pill(s.splash_tier0_tag, p.card, p.signal_ok, Some(p.border), r.badge_px)),
                    ),
            )
            .child(
                v_flex()
                    .w(px(680.0))
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.panel_px))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(3.0))
                            .bg(to_gpui_rgb(p.border))
                            .child(div().w(gpui::relative(0.55)).h_full().bg(to_gpui_rgb(p.primary)))
                            .child(div().w(gpui::relative(0.45)).h_full().bg(to_gpui_rgb(p.preview))),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .px(px(32.0))
                            .py(px(28.0))
                            .items_center()
                            .gap(px(18.0))
                            .child(
                                div()
                                    .w(px(140.0))
                                    .h(px(140.0))
                                    .bg(to_gpui_rgb(p.background))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.border))
                                    .rounded(px(24.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        img(ImageSource::Image(self.logo_image.clone()))
                                            .w(px(116.0))
                                            .h(px(116.0))
                                            .object_fit(ObjectFit::Contain),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child("VOIDCAST"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(s.splash_subtitle),
                                    ),
                            )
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
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(to_gpui_rgb(p.secondary_foreground))
                                                    .child(s.splash_init_label),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(to_gpui_rgb(p.primary))
                                                    .child(SharedString::from(format!("{pct}%"))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(8.0))
                                            .bg(to_gpui_rgb(p.background))
                                            .border_1()
                                            .border_color(to_gpui_rgb(p.border))
                                            .rounded(px(4.0))
                                            .overflow_hidden()
                                            .relative()
                                            .child(
                                                div()
                                                    .w(gpui::relative(self.splash_progress.clamp(0.02, 1.0)))
                                                    .h_full()
                                                    .bg(to_gpui_rgb(p.primary))
                                                    .rounded(px(3.0)),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .bottom_0()
                                                    .left(gpui::relative(shimmer_left))
                                                    .w(gpui::relative(0.18))
                                                    .bg(to_gpui_rgb(p.preview)),
                                            ),
                                    ),
                            )
                            .child(log_box)
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(s.splash_hint),
                                    )
                                    .child(pill(
                                        s.splash_skip,
                                        p.popover,
                                        p.secondary_foreground,
                                        Some(p.border),
                                        r.badge_px,
                                    )),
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
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(s.splash_footer_left),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(s.splash_footer_right),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // SHARED SUB-COMPONENTS: BPM CLOCK & STEREO VU
    // -------------------------------------------------------------------------
    fn render_bpm_clock_block(&self, cx: &mut Context<Self>, compact: bool) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let active_beat = ((arena.beat_phase * 4.0).floor() as usize).min(3);

        let mut beat_leds = h_flex().items_center().gap(px(3.0));
        for beat in 0..4 {
            let is_cur = beat == active_beat;
            let led_bg = if is_cur {
                if beat == 0 { p.primary } else { p.preview }
            } else {
                p.popover
            };
            let led_fg = if is_cur {
                if beat == 0 {
                    p.primary_foreground
                } else {
                    p.preview_foreground
                }
            } else {
                p.muted_foreground
            };
            beat_leds = beat_leds.child(
                div()
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded(px(3.0))
                    .bg(to_gpui_rgb(led_bg))
                    .border_1()
                    .border_color(to_gpui_rgb(if is_cur { led_bg } else { p.border }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(led_fg))
                    .child(SharedString::from(format!("{}", beat + 1))),
            );
        }

        let mut row = h_flex()
            .items_center()
            .gap(px(5.0))
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.control_px))
            .px(px(8.0))
            .py(px(3.0))
            .flex_shrink_0()
            .child(
                div()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.bpm_label),
            )
            .child(
                div()
                    .w(px(48.0))
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.primary))
                    .child(SharedString::from(format!("{:.2}", arena.bpm))),
            );

        if !compact {
            row = row
                .child(
                    compact_tag("bpm-minus", "-", p.popover, p.secondary_foreground, p.border, r.badge_px)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.adjust_bpm(-1.0);
                            cx.notify();
                        })),
                )
                .child(
                    compact_tag("bpm-plus", "+", p.popover, p.secondary_foreground, p.border, r.badge_px)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.adjust_bpm(1.0);
                            cx.notify();
                        })),
                );
        }

        row = row
            .child(
                compact_tag("bpm-tap", s.bpm_tap, p.popover, p.foreground, p.border, r.badge_px)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        cx.notify();
                    })),
            )
            .child(
                compact_tag("bpm-resync", s.bpm_resync, p.popover, p.secondary_foreground, p.border, r.badge_px)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        this.workspace.arena.clip_playhead = 0.0;
                        cx.notify();
                    })),
            );

        if !compact {
            row = row
                .child(
                    compact_tag("bpm-half", "÷2", p.popover, p.muted_foreground, p.border, r.badge_px)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.scale_bpm(0.5);
                            cx.notify();
                        })),
                )
                .child(
                    compact_tag("bpm-double", "×2", p.popover, p.muted_foreground, p.border, r.badge_px)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.scale_bpm(2.0);
                            cx.notify();
                        })),
                );
        }

        row.child(beat_leds).child(
            compact_tag(
                "sync-fft",
                "FFT",
                if arena.fft_sync { p.signal_ok } else { p.popover },
                if arena.fft_sync {
                    p.signal_ok_foreground
                } else {
                    p.muted_foreground
                },
                if arena.fft_sync { p.signal_ok } else { p.border },
                r.badge_px,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.fft_sync = !this.workspace.arena.fft_sync;
                cx.notify();
            })),
        )
    }

    fn render_vu_meter_column(&self, label: &'static str, level: f32, p: StudioPalette) -> Div {
        let lit_count = (level.clamp(0.0, 1.0) * 12.0).round() as usize;
        let mut segments = v_flex().flex_1().w(px(8.0)).gap(px(2.0)).justify_end();
        for idx in (0..12).rev() {
            let is_lit = idx < lit_count;
            let seg_col = if !is_lit {
                p.background
            } else if idx >= 10 {
                p.destructive
            } else if idx >= 7 {
                p.primary
            } else {
                p.signal_ok
            };
            segments = segments.child(
                div()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(seg_col))
                    .rounded(px(1.5)),
            );
        }
        v_flex()
            .h_full()
            .items_center()
            .gap(px(3.0))
            .child(segments)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(label),
            )
    }

    fn render_crossfader_widget(&self, cx: &mut Context<Self>, wide: bool) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let mut xfade_track = if wide {
            h_flex().flex_1().h(px(24.0))
        } else {
            h_flex().w(px(184.0)).h(px(18.0))
        }
        .bg(to_gpui_rgb(p.background))
        .border_1()
        .border_color(to_gpui_rgb(p.border))
        .rounded(px(4.0))
        .p(px(2.0))
        .gap(px(2.0));
        let active_seg = ((arena.crossfader * 8.0).round() as usize).min(8);
        for seg in 0..9 {
            let val = seg as f32 / 8.0;
            let is_thumb = seg == active_seg;
            let seg_col = if is_thumb {
                if seg < 4 {
                    p.primary
                } else if seg > 4 {
                    p.preview
                } else {
                    p.foreground
                }
            } else {
                p.popover
            };
            xfade_track = xfade_track.child(
                div()
                    .id(SharedString::from(format!("xfade-seg-{seg}")))
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(seg_col))
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.crossfader = val;
                        cx.notify();
                    })),
            );
        }

        let xfade_pct_b = (arena.crossfader * 100.0).round() as u32;
        let xfade_pct_a = 100 - xfade_pct_b;
        let snap_min_h = if wide { 34.0 } else { 20.0 };

        h_flex()
            .when(wide, |el| el.w_full())
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(if wide {
                        s.master_crossfader_label
                    } else {
                        s.crossfader_label
                    }),
            )
            .child(
                compact_tag(
                    "xfade-snap-a",
                    "A",
                    if arena.crossfader < 0.35 { p.primary } else { p.popover },
                    if arena.crossfader < 0.35 {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.primary,
                    r.badge_px,
                )
                .min_h(px(snap_min_h))
                .px(px(7.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.crossfader = 0.0;
                    cx.notify();
                })),
            )
            .child(xfade_track)
            .child(
                compact_tag(
                    "xfade-snap-b",
                    "B",
                    if arena.crossfader > 0.65 { p.preview } else { p.popover },
                    if arena.crossfader > 0.65 {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.preview,
                    r.badge_px,
                )
                .min_h(px(snap_min_h))
                .px(px(7.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.crossfader = 1.0;
                    cx.notify();
                })),
            )
            .child(
                compact_tag(
                    "xfade-snap-mid",
                    "50/50",
                    p.popover,
                    p.secondary_foreground,
                    p.border,
                    r.badge_px,
                )
                .min_h(px(snap_min_h))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.crossfader = 0.5;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .w(px(58.0))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .text_right()
                    .child(SharedString::from(format!("A{xfade_pct_a}/B{xfade_pct_b}"))),
            )
    }

    // -------------------------------------------------------------------------
    // 2. AUTHORING MODE: RESOLUME ARENA 7 WORKSPACE
    // -------------------------------------------------------------------------
    fn render_authoring_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let latest = self.telemetry.latest();
        let arena = &self.workspace.arena;

        let mut menu_row = h_flex().items_center().gap(px(1.0));
        for item in s.menu_items {
            menu_row = menu_row.child(
                div()
                    .id(SharedString::from(format!("menu-{item}")))
                    .px(px(5.0))
                    .py(px(3.0))
                    .rounded(px(r.badge_px))
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.last_menu_status = item;
                        cx.notify();
                    }))
                    .child(item),
            );
        }

        let theme_label = match self.theme.mode {
            ThemeMode::DarkStudio => s.theme_dark,
            ThemeMode::WarmLight => s.theme_light,
        };
        let theme_btn = Self::button_variant(cx, p.popover, p.secondary_foreground, Some(p.border));
        let cta_btn = Self::button_variant(cx, p.primary, p.primary_foreground, None);

        h_flex()
            .w_full()
            .h(px(38.0))
            .justify_between()
            .items_center()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .px(px(8.0))
            .gap(px(5.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .w(px(24.0))
                            .h(px(24.0))
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(ImageSource::Image(self.logo_image.clone()))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(s.app_name),
                    )
                    .child(div().w(px(1.0)).h(px(16.0)).bg(to_gpui_rgb(p.border)))
                    .child(menu_row),
            )
            .child(self.render_bpm_clock_block(cx, false))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child(
                        compact_tag(
                            "global-blackout",
                            s.blackout_btn,
                            if arena.blackout { p.destructive } else { p.popover },
                            if arena.blackout {
                                p.destructive_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if arena.blackout { p.destructive } else { p.border },
                            r.badge_px,
                        )
                        .min_h(px(24.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.blackout = !this.workspace.arena.blackout;
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_tag(
                            "global-bypass",
                            s.bypass_btn,
                            if arena.global_bypass { p.primary } else { p.popover },
                            if arena.global_bypass {
                                p.primary_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if arena.global_bypass { p.primary } else { p.border },
                            r.badge_px,
                        )
                        .min_h(px(24.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                            cx.notify();
                        })),
                    )
                    .child(pill(
                        format!("RTX 3050 · {:.1} FPS", latest.fps),
                        p.popover,
                        p.signal_ok,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(
                        compact_tag(
                            "toggle-locale-auth",
                            self.locale.toggle_label(),
                            p.popover,
                            p.secondary_foreground,
                            p.border,
                            r.badge_px,
                        )
                        .min_h(px(24.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.locale = this.locale.toggle();
                            cx.notify();
                        })),
                    )
                    .child(
                        Button::new("toggle-theme")
                            .xsmall()
                            .custom(theme_btn)
                            .label(theme_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.theme.toggle_mode();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("enter-on-air")
                            .xsmall()
                            .custom(cta_btn)
                            .label(s.enter_on_air)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.workspace.enter_on_air();
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_arena_clip_deck(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let comp_master_pct = (arena.master_opacity * 100.0).round() as u32;
        let comp_header = h_flex()
            .w(px(252.0))
            .h(px(26.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.popover))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.control_px))
            .px(px(8.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(s.composition),
                    )
                    .child(
                        compact_tag("comp-eject", "X", p.card, p.muted_foreground, p.border, 3.0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.eject_all_arena_layers();
                                cx.notify();
                            })),
                    )
                    .child(
                        compact_tag(
                            "comp-bypass",
                            "B",
                            if arena.global_bypass { p.primary } else { p.card },
                            if arena.global_bypass {
                                p.primary_foreground
                            } else {
                                p.muted_foreground
                            },
                            p.border,
                            3.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(5.0))
                            .bg(to_gpui_rgb(p.background))
                            .rounded(px(2.0))
                            .child(
                                div()
                                    .w(gpui::relative(arena.master_opacity.clamp(0.05, 1.0)))
                                    .h_full()
                                    .bg(to_gpui_rgb(p.primary))
                                    .rounded(px(2.0)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.secondary_foreground))
                            .child(SharedString::from(format!("{comp_master_pct}%"))),
                    ),
            );

        let mut col_triggers = h_flex().flex_1().gap(px(5.0));
        for col_idx in 0..VISIBLE_COLS {
            let col_u16 = col_idx as u16;
            let is_active_col = arena.active_column == Some(col_u16);
            col_triggers = col_triggers.child(
                div()
                    .id(SharedString::from(format!("col-trig-{col_idx}")))
                    .flex_1()
                    .h(px(26.0))
                    .bg(to_gpui_rgb(if is_active_col { p.primary } else { p.popover }))
                    .border_1()
                    .border_color(to_gpui_rgb(if is_active_col { p.primary } else { p.border }))
                    .rounded(px(r.control_px))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(if is_active_col {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.workspace.trigger_arena_column(col_u16);
                        this.program_clip = (this.selected_layer, col_u16);
                        cx.notify();
                    }))
                    .child(SharedString::from(format!("{} {}", s.col_prefix, col_idx + 1))),
            );
        }

        let trigger_row = h_flex().w_full().gap(px(6.0)).child(comp_header).child(col_triggers);

        // Layer 4 down to Layer 1
        let mut layer_rows = v_flex().w_full().flex_1().gap(px(4.0));
        for layer_idx in (0..VISIBLE_LAYERS).rev() {
            let layer_u16 = layer_idx as u16;
            let strip = &arena.layer_strips[layer_idx];
            let layer_name = s.layer_names[layer_idx];
            let blend_label = localized_blend_label(strip.blend, s);
            let opacity = self
                .workspace
                .clip_matrix
                .layer_opacity
                .get(layer_idx)
                .copied()
                .unwrap_or(1.0);
            let op_pct = (opacity * 100.0).round() as u32;
            let is_selected = self.selected_layer == layer_u16;
            let active_slot = self.workspace.clip_matrix.active_slot_per_layer[layer_idx];

            let layer_strip = v_flex()
                .id(SharedString::from(format!("layer-strip-{layer_idx}")))
                .w(px(252.0))
                .h_full()
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.popover))
                .border_1()
                .border_color(to_gpui_rgb(if is_selected { p.primary } else { p.border }))
                .rounded(px(r.control_px))
                .px(px(7.0))
                .py(px(4.0))
                .justify_between()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected_layer = layer_u16;
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .gap(px(3.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    compact_tag(
                                        format!("l-eject-{layer_idx}"),
                                        "X",
                                        p.card,
                                        p.muted_foreground,
                                        p.border,
                                        3.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.eject_arena_layer(layer_u16);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_tag(
                                        format!("l-bypass-{layer_idx}"),
                                        "B",
                                        if strip.bypassed { p.destructive } else { p.card },
                                        if strip.bypassed {
                                            p.destructive_foreground
                                        } else {
                                            p.muted_foreground
                                        },
                                        p.border,
                                        3.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.arena.layer_strips[layer_idx].bypassed =
                                            !this.workspace.arena.layer_strips[layer_idx].bypassed;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_tag(
                                        format!("l-solo-{layer_idx}"),
                                        "S",
                                        if strip.solo { p.signal_ok } else { p.card },
                                        if strip.solo {
                                            p.signal_ok_foreground
                                        } else {
                                            p.muted_foreground
                                        },
                                        p.border,
                                        3.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.arena.layer_strips[layer_idx].solo =
                                            !this.workspace.arena.layer_strips[layer_idx].solo;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_tag(
                                        format!("l-bus-a-{layer_idx}"),
                                        "A",
                                        if strip.bus == CrossfaderBus::A {
                                            p.primary
                                        } else {
                                            p.card
                                        },
                                        if strip.bus == CrossfaderBus::A {
                                            p.primary_foreground
                                        } else {
                                            p.muted_foreground
                                        },
                                        if strip.bus == CrossfaderBus::A {
                                            p.primary
                                        } else {
                                            p.border
                                        },
                                        3.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.set_layer_bus(layer_idx, CrossfaderBus::A);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_tag(
                                        format!("l-bus-b-{layer_idx}"),
                                        "B",
                                        if strip.bus == CrossfaderBus::B {
                                            p.preview
                                        } else {
                                            p.card
                                        },
                                        if strip.bus == CrossfaderBus::B {
                                            p.preview_foreground
                                        } else {
                                            p.muted_foreground
                                        },
                                        if strip.bus == CrossfaderBus::B {
                                            p.preview
                                        } else {
                                            p.border
                                        },
                                        3.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.set_layer_bus(layer_idx, CrossfaderBus::B);
                                        cx.notify();
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.foreground))
                                .truncate()
                                .child(layer_name),
                        )
                        .child(
                            compact_tag(
                                format!("l-blend-{layer_idx}"),
                                blend_label,
                                p.card,
                                p.secondary_foreground,
                                p.border,
                                3.0,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workspace.cycle_layer_blend(layer_idx);
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(p.primary))
                                        .child("V"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(5.0))
                                        .bg(to_gpui_rgb(p.background))
                                        .rounded(px(2.0))
                                        .child(
                                            div()
                                                .w(gpui::relative(opacity.clamp(0.05, 1.0)))
                                                .h_full()
                                                .bg(to_gpui_rgb(p.primary))
                                                .rounded(px(2.0)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w(px(30.0))
                                        .text_xs()
                                        .text_color(to_gpui_rgb(p.secondary_foreground))
                                        .child(SharedString::from(format!("{op_pct}%"))),
                                ),
                        )
                        .child(
                            h_flex()
                                .w(px(68.0))
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(p.preview))
                                        .child("A"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(5.0))
                                        .bg(to_gpui_rgb(p.background))
                                        .rounded(px(2.0))
                                        .child(
                                            div()
                                                .w(gpui::relative(strip.audio_level.clamp(0.04, 1.0)))
                                                .h_full()
                                                .bg(to_gpui_rgb(p.preview))
                                                .rounded(px(2.0)),
                                        ),
                                ),
                        ),
                );

            let mut clips_row = h_flex().flex_1().h_full().gap(px(5.0));
            for col_idx in 0..VISIBLE_COLS {
                let col_u16 = col_idx as u16;
                let Some(sample) = starter_sample_at(layer_u16, col_u16) else {
                    clips_row = clips_row.child(
                        div()
                            .id(SharedString::from(format!("clip-empty-{layer_idx}-{col_idx}")))
                            .flex_1()
                            .h_full()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.control_px))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .truncate()
                                    .child(if col_idx == 2 { s.empty_slot_hint } else { "+" }),
                            ),
                    );
                    continue;
                };

                let slot_id =
                    u32::from(layer_u16) * u32::from(self.workspace.clip_matrix.columns) + u32::from(col_u16);
                let is_playing = active_slot == Some(slot_id);
                let is_preview = self.preview_clip == (layer_u16, col_u16);
                let border_col = if is_playing {
                    p.primary
                } else if is_preview {
                    p.preview
                } else {
                    p.border
                };

                let thumb_el = render_procedural_artwork(sample.artwork(), p, 38.0, arena.beat_phase);
                let clip_card = v_flex()
                    .id(SharedString::from(format!("clip-pad-{layer_idx}-{col_idx}")))
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(border_col))
                    .rounded(px(r.control_px))
                    .overflow_hidden()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.workspace.clip_matrix.trigger_slot(layer_u16, col_u16);
                        this.preview_clip = this.program_clip;
                        this.program_clip = (layer_u16, col_u16);
                        this.selected_layer = layer_u16;
                        cx.notify();
                    }))
                    .child(thumb_el)
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(18.0))
                            .px(px(5.0))
                            .justify_between()
                            .items_center()
                            .gap(px(3.0))
                            .bg(to_gpui_rgb(if is_playing { p.primary } else { p.card }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if is_playing {
                                        p.primary_foreground
                                    } else {
                                        p.foreground
                                    }))
                                    .truncate()
                                    .child(sample.short_name(s)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(if is_playing {
                                        p.primary_foreground
                                    } else if is_preview {
                                        p.preview
                                    } else {
                                        p.muted_foreground
                                    }))
                                    .flex_shrink_0()
                                    .child(if is_preview && !is_playing {
                                        s.preview_badge
                                    } else {
                                        sample.codec()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(2.0))
                            .bg(to_gpui_rgb(p.background))
                            .child(
                                div()
                                    .w(gpui::relative(if is_playing {
                                        arena.clip_playhead.clamp(0.08, 1.0)
                                    } else if is_preview {
                                        0.35
                                    } else {
                                        0.0
                                    }))
                                    .h_full()
                                    .bg(to_gpui_rgb(if is_playing {
                                        p.primary
                                    } else {
                                        p.preview
                                    })),
                            ),
                    );

                clips_row = clips_row.child(clip_card);
            }

            layer_rows = layer_rows.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(54.0))
                    .gap(px(6.0))
                    .child(layer_strip)
                    .child(clips_row),
            );
        }

        let deck_and_xfader_row = h_flex()
            .w_full()
            .h(px(30.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        compact_tag(
                            "deck-starter",
                            s.starter_deck_name,
                            p.primary,
                            p.primary_foreground,
                            p.primary,
                            r.control_px,
                        )
                        .py(px(3.0))
                        .px(px(8.0)),
                    )
                    .child(pill(
                        s.builtin_badge,
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(
                        compact_tag("deck-add", "+", p.popover, p.muted_foreground, p.border, r.control_px)
                            .py(px(3.0))
                            .px(px(8.0)),
                    ),
            )
            .child(self.render_crossfader_widget(cx, false));

        v_flex()
            .w_full()
            .flex_1()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(8.0))
            .gap(px(5.0))
            .child(trigger_row)
            .child(layer_rows)
            .child(deck_and_xfader_row)
    }

    fn render_authoring_monitors_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let pgm = self.active_sample_or_default(self.program_clip);
        let pvw = self.active_sample_or_default(self.preview_clip);

        let beat_pulse = (arena.beat_phase * std::f32::consts::TAU).sin().abs();
        let vu_left = if arena.blackout { 0.05 } else { 0.66 + beat_pulse * 0.28 };
        let vu_right = if arena.blackout { 0.05 } else { 0.60 + beat_pulse * 0.30 };

        let output_canvas = if arena.blackout {
            v_flex()
                .w_full()
                .flex_1()
                .bg(to_gpui_rgb(p.background))
                .border_1()
                .border_color(to_gpui_rgb(p.destructive))
                .rounded(px(r.control_px))
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .child(pill(
                    s.blackout_active,
                    p.destructive,
                    p.destructive_foreground,
                    None,
                    r.badge_px,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(to_gpui_rgb(p.muted_foreground))
                        .child(s.blackout_muted),
                )
        } else {
            v_flex()
                .w_full()
                .flex_1()
                .bg(to_gpui_rgb(p.background))
                .border_1()
                .border_color(to_gpui_rgb(p.primary))
                .rounded(px(r.control_px))
                .overflow_hidden()
                .justify_between()
                .child(render_procedural_artwork(pgm.artwork(), p, 92.0, arena.beat_phase))
                .child(
                    h_flex()
                        .w_full()
                        .px(px(6.0))
                        .py(px(3.0))
                        .justify_between()
                        .items_center()
                        .bg(to_gpui_rgb(p.popover))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.foreground))
                                .truncate()
                                .child(pgm.short_name(s)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.signal_ok))
                                .child("60.0 FPS"),
                        ),
                )
        };

        let preview_canvas = v_flex()
            .w_full()
            .flex_1()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.preview))
            .rounded(px(r.control_px))
            .overflow_hidden()
            .justify_between()
            .child(render_procedural_artwork(
                pvw.artwork(),
                p,
                78.0,
                if arena.preview_playing {
                    arena.beat_phase
                } else {
                    0.0
                },
            ))
            .child(
                h_flex()
                    .w_full()
                    .px(px(6.0))
                    .py(px(3.0))
                    .justify_between()
                    .items_center()
                    .gap(px(4.0))
                    .bg(to_gpui_rgb(p.popover))
                    .child(
                        compact_tag(
                            "pvw-play-toggle",
                            if arena.preview_playing { "||" } else { "▶" },
                            p.card,
                            p.foreground,
                            p.border,
                            r.badge_px,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.preview_playing = !this.workspace.arena.preview_playing;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.secondary_foreground))
                            .truncate()
                            .child(pvw.short_name(s)),
                    )
                    .child(
                        compact_tag(
                            "pvw-trigger-btn",
                            s.trigger_btn,
                            p.preview,
                            p.preview_foreground,
                            p.preview,
                            r.badge_px,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            std::mem::swap(&mut this.program_clip, &mut this.preview_clip);
                            let _ = this
                                .workspace
                                .clip_matrix
                                .trigger_slot(this.program_clip.0, this.program_clip.1);
                            this.selected_layer = this.program_clip.0;
                            cx.notify();
                        })),
                    ),
            );

        h_flex()
            .w(px(272.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(8.0))
            .gap(px(7.0))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .gap(px(6.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(pill(s.output_monitor, p.primary, p.primary_foreground, None, r.badge_px))
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                                    .child("L1+L2+L4"),
                                            )
                                            .child(pill(
                                                s.armed_badge,
                                                p.signal_ok,
                                                p.signal_ok_foreground,
                                                None,
                                                r.badge_px,
                                            )),
                                    ),
                            )
                            .child(output_canvas),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(pill(s.preview_monitor, p.preview, p.preview_foreground, None, r.badge_px))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child("3840x2160"),
                                    ),
                            )
                            .child(preview_canvas),
                    ),
            )
            .child(
                v_flex()
                    .w(px(32.0))
                    .h_full()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .py(px(6.0))
                    .px(px(4.0))
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(s.vu_label),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .gap(px(3.0))
                            .child(self.render_vu_meter_column("L", vu_left, p))
                            .child(self.render_vu_meter_column("R", vu_right, p)),
                    ),
            )
    }

    fn render_layer_comp_node_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let layer_idx = usize::from(self.selected_layer).min(VISIBLE_LAYERS - 1);
        let strip = &arena.layer_strips[layer_idx];
        let layer_name = s.layer_names[layer_idx];
        let blend_label = localized_blend_label(strip.blend, s);
        let layer_opacity = self
            .workspace
            .clip_matrix
            .layer_opacity
            .get(layer_idx)
            .copied()
            .unwrap_or(1.0);
        let latest = self.telemetry.latest();

        let tabs = [
            (ArenaInspectorTab::Layer, s.tab_layer),
            (ArenaInspectorTab::Composition, s.tab_composition),
            (ArenaInspectorTab::NodeGraph, s.tab_node_graph),
        ];
        let mut tab_bar = h_flex().items_center().gap(px(4.0));
        for (tab_kind, label) in tabs {
            let active = arena.inspector_tab == tab_kind;
            tab_bar = tab_bar.child(
                compact_tag(
                    format!("insp-tab-{label}"),
                    label,
                    if active { p.primary } else { p.popover },
                    if active {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    },
                    if active { p.primary } else { p.border },
                    r.badge_px,
                )
                .py(px(3.0))
                .px(px(8.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.inspector_tab = tab_kind;
                    cx.notify();
                })),
            );
        }

        let fx_localized = [
            (s.fx_chroma_grade, s.fx_chroma_summary),
            (s.fx_rgb_shift, s.fx_rgb_summary),
            (s.fx_vignette, s.fx_vignette_summary),
        ];

        let body = match arena.inspector_tab {
            ArenaInspectorTab::Layer => {
                let mut fx_list = v_flex().w_full().gap(px(4.0));
                for (fx_idx, (fx_name, fx_summary)) in fx_localized.iter().enumerate() {
                    let bypassed = arena
                        .effects_stack
                        .get(fx_idx)
                        .map(|f| f.bypassed)
                        .unwrap_or(false);
                    fx_list = fx_list.child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.badge_px))
                            .px(px(7.0))
                            .py(px(3.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child(*fx_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(*fx_summary),
                                    ),
                            )
                            .child(
                                compact_tag(
                                    format!("fx-bypass-{fx_idx}"),
                                    if bypassed {
                                        s.fx_bypass_short
                                    } else {
                                        s.fx_active_short
                                    },
                                    if bypassed { p.popover } else { p.signal_ok },
                                    if bypassed {
                                        p.muted_foreground
                                    } else {
                                        p.signal_ok_foreground
                                    },
                                    if bypassed { p.border } else { p.signal_ok },
                                    3.0,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(slot) =
                                        this.workspace.arena.effects_stack.get_mut(fx_idx)
                                    {
                                        slot.bypassed = !slot.bypassed;
                                    }
                                    cx.notify();
                                })),
                            ),
                    );
                }

                v_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(6.0))
                    .child(
                        v_flex()
                            .w_full()
                            .bg(to_gpui_rgb(p.popover))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.control_px))
                            .p(px(7.0))
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.dashboard_macros),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(4.0))
                                    .child(pill(s.macro_pills[0], p.card, p.primary, Some(p.border), r.badge_px))
                                    .child(pill(s.macro_pills[1], p.card, p.secondary_foreground, Some(p.border), r.badge_px))
                                    .child(pill(s.macro_pills[2], p.card, p.preview, Some(p.border), r.badge_px))
                                    .child(pill(s.macro_pills[3], p.card, p.signal_ok, Some(p.border), r.badge_px)),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .bg(to_gpui_rgb(p.popover))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.control_px))
                            .p(px(7.0))
                            .gap(px(2.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(SharedString::from(format!(
                                                "{} · {layer_name}",
                                                s.video_transform
                                            ))),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.secondary_foreground))
                                            .child("3840x2160"),
                                    ),
                            )
                            .child(param_slider_row(
                                s.opacity_label,
                                format!("{:.0}% · {blend_label}", layer_opacity * 100.0),
                                layer_opacity,
                                p.primary,
                                p,
                            ))
                            .child(param_slider_row(s.position_xy_label, "0.0 / 0.0 px", 0.50, p.preview, p))
                            .child(param_slider_row(s.scale_label, "100.0%", 0.65, p.preview, p))
                            .child(param_slider_row(s.rotation_z_label, "0.0°", 0.50, p.signal_ok, p)),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .flex_1()
                            .bg(to_gpui_rgb(p.popover))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.control_px))
                            .p(px(7.0))
                            .gap(px(4.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(s.effects_stack_title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.signal_ok))
                                            .child(s.effects_3_wgsl),
                                    ),
                            )
                            .child(fx_list),
                    )
            }
            ArenaInspectorTab::Composition => v_flex()
                .w_full()
                .flex_1()
                .bg(to_gpui_rgb(p.popover))
                .border_1()
                .border_color(to_gpui_rgb(p.border))
                .rounded(px(r.control_px))
                .p(px(10.0))
                .gap(px(6.0))
                .child(param_slider_row(s.comp_master_canvas, "3840x2160 @ 60", 1.0, p.primary, p))
                .child(param_slider_row(
                    s.comp_master_opacity,
                    format!("{:.0}%", arena.master_opacity * 100.0),
                    arena.master_opacity,
                    p.primary,
                    p,
                ))
                .child(param_slider_row(
                    s.comp_audio_pll,
                    format!("{:.2} BPM", arena.bpm),
                    0.72,
                    p.preview,
                    p,
                ))
                .child(param_slider_row(
                    s.comp_vram_budget,
                    format!("{}/{} MB", latest.vram_used_mb, latest.vram_limit_mb),
                    latest.vram_ratio(),
                    p.signal_ok,
                    p,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .pt(px(6.0))
                        .child(pill(s.comp_tier0_pill, p.card, p.signal_ok, Some(p.border), r.badge_px))
                        .child(pill(s.comp_preflight_pill, p.signal_ok, p.signal_ok_foreground, None, r.badge_px)),
                ),
            ArenaInspectorTab::NodeGraph => {
                let accents = [p.primary, p.primary, p.preview, p.signal_ok];
                let mut chain = h_flex().w_full().gap(px(4.0)).items_center();
                for (i, &col) in accents.iter().enumerate() {
                    if i > 0 {
                        chain = chain.child(
                            div()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.muted_foreground))
                                .child("->"),
                        );
                    }
                    chain = chain.child(
                        v_flex()
                            .flex_1()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(col))
                            .rounded(px(r.badge_px))
                            .p(px(6.0))
                            .gap(px(2.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .truncate()
                                    .child(s.ng_node_titles[i]),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(col))
                                    .truncate()
                                    .child(s.ng_node_stats[i]),
                            ),
                    );
                }

                v_flex()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .p(px(8.0))
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(pill(s.ng_pull_eval, p.card, p.signal_ok, Some(p.border), r.badge_px))
                            .child(pill(s.ng_lazy_skipped, p.card, p.muted_foreground, Some(p.border), r.badge_px)),
                    )
                    .child(chain)
                    .child(
                        v_flex()
                            .w_full()
                            .flex_1()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.badge_px))
                            .p(px(6.0))
                            .gap(px(2.0))
                            .child(div().text_xs().text_color(to_gpui_rgb(p.primary)).child(s.ng_shader_comment))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.secondary_foreground))
                                    .child("let pulse = sin(u_clock.bpm_phase * 6.2831);"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.signal_ok))
                                    .child("return vec4<f32>(uv, 0.25 + pulse * 0.1, 1.0);"),
                            ),
                    )
            }
        };

        v_flex()
            .flex_1()
            .h_full()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(8.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(tab_bar)
                    .child(pill(
                        layer_name,
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    )),
            )
            .child(body)
    }

    fn render_clip_transport_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let sample = self.active_sample_or_default(self.program_clip);

        let cur_sec = arena.clip_playhead * 16.0;
        let timecode = format!("00:{cur_sec:05.2} / 00:16.00");

        let mut scrub_bar = h_flex()
            .flex_1()
            .h(px(14.0))
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(3.0))
            .p(px(2.0))
            .gap(px(2.0));
        let active_seg = ((arena.clip_playhead * 11.0).round() as usize).min(11);
        for seg in 0..12 {
            let val = seg as f32 / 11.0;
            let fill = seg <= active_seg;
            scrub_bar = scrub_bar.child(
                div()
                    .id(SharedString::from(format!("clip-scrub-{seg}")))
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(if seg == active_seg {
                        p.primary
                    } else if fill {
                        p.preview
                    } else {
                        p.popover
                    }))
                    .rounded(px(1.5))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.clip_playhead = val;
                        cx.notify();
                    })),
            );
        }

        let play_modes = [
            (ClipPlayMode::Loop, s.play_mode_loop),
            (ClipPlayMode::Bounce, s.play_mode_bounce),
            (ClipPlayMode::OneShot, s.play_mode_oneshot),
            (ClipPlayMode::Pause, s.play_mode_pause),
        ];
        let mut modes_row = h_flex().items_center().gap(px(3.0));
        for (mode, label) in play_modes {
            let active = arena.clip_play_mode == mode;
            modes_row = modes_row.child(
                compact_tag(
                    format!("play-mode-{label}"),
                    label,
                    if active { p.primary } else { p.card },
                    if active {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    },
                    if active { p.primary } else { p.border },
                    r.badge_px,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.clip_play_mode = mode;
                    this.workspace.arena.clip_playing = mode != ClipPlayMode::Pause;
                    cx.notify();
                })),
            );
        }

        let mut cue_row = h_flex().items_center().gap(px(4.0));
        for cue in 1..=6u8 {
            let active = arena.active_cue == cue;
            cue_row = cue_row.child(
                compact_tag(
                    format!("cue-pt-{cue}"),
                    format!("{cue}"),
                    if active { p.preview } else { p.card },
                    if active {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    if active { p.preview } else { p.border },
                    r.badge_px,
                )
                .w(px(26.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.active_cue = cue;
                    this.workspace.arena.clip_playhead = f32::from(cue - 1) / 6.0;
                    cx.notify();
                })),
            );
        }

        v_flex()
            .flex_1()
            .h_full()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(8.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .child(pill(s.clip_badge, p.primary, p.primary_foreground, None, r.badge_px))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .truncate()
                                    .child(sample.full_name(s)),
                            ),
                    )
                    .child(pill(
                        format!("{} · {} MB", sample.codec(), sample.vram_mb()),
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    )),
            )
            .child(
                v_flex()
                    .w_full()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .p(px(7.0))
                    .gap(px(5.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(
                                        compact_tag("tr-start", "|<", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_playhead = 0.0;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        compact_tag("tr-rev", "<", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_playhead =
                                                    (this.workspace.arena.clip_playhead - 0.1).max(0.0);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        compact_tag(
                                            "tr-pause",
                                            "||",
                                            if !arena.clip_playing { p.primary } else { p.card },
                                            if !arena.clip_playing {
                                                p.primary_foreground
                                            } else {
                                                p.foreground
                                            },
                                            p.border,
                                            3.0,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace.arena.clip_playing = false;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        compact_tag(
                                            "tr-play",
                                            "▶",
                                            if arena.clip_playing { p.signal_ok } else { p.card },
                                            if arena.clip_playing {
                                                p.signal_ok_foreground
                                            } else {
                                                p.foreground
                                            },
                                            p.border,
                                            3.0,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace.arena.clip_playing = true;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        compact_tag("tr-fwd", ">", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_playhead =
                                                    (this.workspace.arena.clip_playhead + 0.1).min(1.0);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        compact_tag("tr-end", ">|", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_playhead = 0.99;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.secondary_foreground))
                                    .child(timecode),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.primary))
                                    .child("["),
                            )
                            .child(scrub_bar)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.primary))
                                    .child("]"),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .p(px(7.0))
                    .gap(px(5.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(modes_row)
                            .child(pill(s.bpm_sync_pill, p.card, p.preview, Some(p.border), r.badge_px)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(s.cue_label),
                                    )
                                    .child(cue_row),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(
                                        compact_tag("spd-dec", "-", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_speed =
                                                    (this.workspace.arena.clip_speed - 0.25).max(0.25);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child(SharedString::from(format!("{:.2}x", arena.clip_speed))),
                                    )
                                    .child(
                                        compact_tag("spd-inc", "+", p.card, p.secondary_foreground, p.border, 3.0)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workspace.arena.clip_speed =
                                                    (this.workspace.arena.clip_speed + 0.25).min(4.0);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .p(px(7.0))
                    .justify_center()
                    .gap(px(2.0))
                    .child(param_slider_row(s.position_label, "0.0, 0.0 px", 0.50, p.preview, p))
                    .child(param_slider_row(s.scale_label, "100.0%", 0.68, p.primary, p))
                    .child(param_slider_row(s.rotation_label, "0.0°", 0.50, p.signal_ok, p))
                    .child(param_slider_row(s.opacity_label, "100%", 1.00, p.primary, p)),
            )
    }

    fn render_arena_browser_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let tabs = [
            (ArenaBrowserTab::Effects, s.tab_effects),
            (ArenaBrowserTab::Sources, s.tab_sources),
            (ArenaBrowserTab::Files, s.tab_files),
            (ArenaBrowserTab::Outputs, s.tab_outputs),
        ];
        let mut tab_bar = h_flex().w_full().gap(px(3.0));
        for (tab, label) in tabs {
            let active = arena.browser_tab == tab;
            tab_bar = tab_bar.child(
                compact_tag(
                    format!("br-tab-{label}"),
                    label,
                    if active { p.primary } else { p.popover },
                    if active {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    },
                    if active { p.primary } else { p.border },
                    r.badge_px,
                )
                .flex_1()
                .py(px(3.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.browser_tab = tab;
                    cx.notify();
                })),
            );
        }

        let items: Vec<(&'static str, &'static str, Color)> = match arena.browser_tab {
            ArenaBrowserTab::Effects => s
                .browser_effects
                .iter()
                .enumerate()
                .map(|(i, (name, kind))| (*name, *kind, if i % 2 == 0 { p.primary } else { p.preview }))
                .collect(),
            ArenaBrowserTab::Sources => s
                .browser_sources
                .iter()
                .enumerate()
                .map(|(i, (name, kind))| (*name, *kind, if i % 2 == 0 { p.signal_ok } else { p.preview }))
                .collect(),
            ArenaBrowserTab::Files => STARTER_SAMPLES
                .iter()
                .map(|&(_, _, sample)| (sample.short_name(s), s.builtin_badge, p.primary))
                .collect(),
            ArenaBrowserTab::Outputs => s
                .browser_outputs
                .iter()
                .enumerate()
                .map(|(i, (name, kind))| (*name, *kind, if i < 2 { p.signal_ok } else { p.preview }))
                .collect(),
        };

        let mut list = v_flex().w_full().flex_1().gap(px(4.0));
        for (idx, (name, tag, accent)) in items.iter().enumerate() {
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("br-item-{idx}")))
                    .w_full()
                    .justify_between()
                    .items_center()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.badge_px))
                    .px(px(7.0))
                    .py(px(4.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(*name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(*accent))
                            .flex_shrink_0()
                            .child(*tag),
                    ),
            );
        }

        if arena.browser_tab == ArenaBrowserTab::Files {
            list = list.child(
                div()
                    .w_full()
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.badge_px))
                    .px(px(7.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.drop_import_hint),
            );
        }

        v_flex()
            .w(px(268.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(8.0))
            .gap(px(6.0))
            .child(tab_bar)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .px(px(8.0))
                    .py(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .truncate()
                            .child(s.search_placeholder),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child("Ctrl+F"),
                    ),
            )
            .child(list)
    }

    fn render_authoring_workspace(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
            .p(px(8.0))
            .gap(px(7.0))
            .child(self.render_authoring_top_bar(cx))
            .child(self.render_arena_clip_deck(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(8.0))
                    .child(self.render_authoring_monitors_pane(cx))
                    .child(self.render_layer_comp_node_inspector(cx))
                    .child(self.render_clip_transport_inspector(cx))
                    .child(self.render_arena_browser_pane(cx)),
            )
    }

    // -------------------------------------------------------------------------
    // 3. ON-AIR PERFORMANCE CONSOLE (STRUCTURALLY SEPARATE SHOW-SAFE UI)
    // -------------------------------------------------------------------------
    fn render_on_air_console(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let hotfix = &self.workspace.hotfix;
        let pgm = self.active_sample_or_default(self.program_clip);
        let pvw = self.active_sample_or_default(self.preview_clip);

        let beat_pulse = (arena.beat_phase * std::f32::consts::TAU).sin().abs();
        let vu_left = if arena.blackout { 0.04 } else { 0.70 + beat_pulse * 0.26 };
        let vu_right = if arena.blackout { 0.04 } else { 0.64 + beat_pulse * 0.28 };

        // 1. Top Broadcast On-Air Tally Header (>=48px safe targets, ZERO authoring menus)
        let header = h_flex()
            .w_full()
            .h(px(60.0))
            .justify_between()
            .items_center()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.destructive))
            .rounded(px(r.panel_px))
            .px(px(12.0))
            .gap(px(10.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .w(px(34.0))
                            .h(px(34.0))
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(ImageSource::Image(self.logo_image.clone()))
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        div()
                            .bg(to_gpui_rgb(p.destructive))
                            .text_color(to_gpui_rgb(p.destructive_foreground))
                            .rounded(px(r.control_px))
                            .px(px(10.0))
                            .py(px(6.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(s.on_air_tally),
                    )
                    .child(
                        compact_tag(
                            "onair-hotfix-btn",
                            s.hotfix_overlay_btn,
                            if hotfix.open { p.primary } else { p.popover },
                            if hotfix.open {
                                p.primary_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if hotfix.open { p.primary } else { p.border },
                            r.control_px,
                        )
                        .min_h(px(48.0))
                        .px(px(10.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.workspace.hotfix.open {
                                this.workspace.hotfix.open = false;
                                this.workspace.hotfix.operator_confirmed = false;
                            } else {
                                this.workspace.open_hotfix_overlay();
                            }
                            cx.notify();
                        })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.render_bpm_clock_block(cx, true))
                    .child(pill(
                        s.on_air_safety_telemetry,
                        p.popover,
                        p.signal_ok,
                        Some(p.border),
                        r.badge_px,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(
                        compact_tag(
                            "toggle-locale-onair",
                            self.locale.toggle_label(),
                            p.popover,
                            p.secondary_foreground,
                            p.border,
                            r.control_px,
                        )
                        .min_h(px(48.0))
                        .px(px(10.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.locale = this.locale.toggle();
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_tag(
                            "exit-on-air-btn",
                            s.exit_on_air,
                            p.popover,
                            p.foreground,
                            p.destructive,
                            r.control_px,
                        )
                        .min_h(px(48.0))
                        .px(px(12.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.exit_on_air();
                            cx.notify();
                        })),
                    ),
            );

        // 2. Upper Hero Monitors & Big Stage Controls
        let program_hero = v_flex()
            .flex_1()
            .h_full()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(if arena.blackout {
                p.destructive
            } else {
                p.primary
            }))
            .rounded(px(r.panel_px))
            .p(px(10.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(pill(s.program_hero_label, p.primary, p.primary_foreground, None, r.badge_px))
                    .child(pill(
                        if arena.blackout {
                            s.blackout_active
                        } else if arena.freeze_hold {
                            s.freeze_active
                        } else {
                            s.armed_badge
                        },
                        if arena.blackout {
                            p.destructive
                        } else if arena.freeze_hold {
                            p.primary
                        } else {
                            p.signal_ok
                        },
                        if arena.blackout {
                            p.destructive_foreground
                        } else if arena.freeze_hold {
                            p.primary_foreground
                        } else {
                            p.signal_ok_foreground
                        },
                        None,
                        r.badge_px,
                    )),
            )
            .child(if arena.blackout {
                v_flex()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(p.destructive))
                    .rounded(px(r.control_px))
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(pill(
                        s.blackout_active,
                        p.destructive,
                        p.destructive_foreground,
                        None,
                        r.badge_px,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(s.blackout_muted),
                    )
            } else {
                v_flex()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(if arena.freeze_hold { p.primary } else { p.border }))
                    .rounded(px(r.control_px))
                    .overflow_hidden()
                    .justify_between()
                    .child(render_procedural_artwork(pgm.artwork(), p, 198.0, arena.beat_phase))
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(10.0))
                            .py(px(5.0))
                            .justify_between()
                            .items_center()
                            .bg(to_gpui_rgb(p.popover))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(pgm.full_name(s)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if arena.freeze_hold {
                                        p.primary
                                    } else {
                                        p.signal_ok
                                    }))
                                    .child(if arena.freeze_hold {
                                        s.freeze_held
                                    } else {
                                        "60.0 FPS · 0.00ms STUTTER"
                                    }),
                            ),
                    )
            });

        let vu_panel = v_flex()
            .w(px(42.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .py(px(8.0))
            .px(px(6.0))
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.vu_label),
            )
            .child(
                h_flex()
                    .flex_1()
                    .gap(px(4.0))
                    .child(self.render_vu_meter_column("L", vu_left, p))
                    .child(self.render_vu_meter_column("R", vu_right, p)),
            );

        let preview_hero = v_flex()
            .w(px(340.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.preview))
            .rounded(px(r.panel_px))
            .p(px(10.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(pill(s.preview_hero_label, p.preview, p.preview_foreground, None, r.badge_px))
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(pvw.short_name(s)),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .flex_1()
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .overflow_hidden()
                    .justify_between()
                    .child(render_procedural_artwork(pvw.artwork(), p, 198.0, arena.beat_phase))
                    .child(
                        h_flex()
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .justify_between()
                            .items_center()
                            .bg(to_gpui_rgb(p.popover))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.secondary_foreground))
                                    .truncate()
                                    .child(pvw.full_name(s)),
                            )
                            .child(pill(pvw.codec(), p.card, p.preview, Some(p.border), r.badge_px)),
                    ),
            );

        let master_stage_pod = v_flex()
            .w(px(456.0))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(10.0))
            .justify_between()
            .gap(px(8.0))
            .child(
                compact_tag(
                    "onair-take-big",
                    s.take_big_btn,
                    p.preview,
                    p.preview_foreground,
                    p.preview,
                    r.control_px,
                )
                .w_full()
                .h(px(62.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    std::mem::swap(&mut this.program_clip, &mut this.preview_clip);
                    let _ = this
                        .workspace
                        .clip_matrix
                        .trigger_slot(this.program_clip.0, this.program_clip.1);
                    cx.notify();
                })),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        compact_tag(
                            "onair-blackout-big",
                            s.blackout_big_btn,
                            if arena.blackout { p.destructive } else { p.popover },
                            if arena.blackout {
                                p.destructive_foreground
                            } else {
                                p.foreground
                            },
                            if arena.blackout { p.destructive } else { p.border },
                            r.control_px,
                        )
                        .flex_1()
                        .h(px(58.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.blackout = !this.workspace.arena.blackout;
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_tag(
                            "onair-freeze-big",
                            s.freeze_big_btn,
                            if arena.freeze_hold { p.primary } else { p.popover },
                            if arena.freeze_hold {
                                p.primary_foreground
                            } else {
                                p.foreground
                            },
                            if arena.freeze_hold { p.primary } else { p.border },
                            r.control_px,
                        )
                        .flex_1()
                        .h(px(58.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.freeze_hold = !this.workspace.arena.freeze_hold;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(54.0))
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.render_crossfader_widget(cx, true)),
            );

        let upper_hero = h_flex()
            .w_full()
            .h(px(300.0))
            .gap(px(8.0))
            .child(program_hero)
            .child(vu_panel)
            .child(preview_hero)
            .child(master_stage_pod);

        // 3. Lower Clean Performance Trigger Deck (Big >=48px Scene Buttons + Loaded Samples + 4 Layer Faders)
        let mut scene_row = h_flex().w_full().gap(px(8.0));
        for scene_idx in 0..4usize {
            let col_u16 = scene_idx as u16;
            let active = arena.active_column == Some(col_u16);
            scene_row = scene_row.child(
                compact_tag(
                    format!("onair-scene-{scene_idx}"),
                    s.scene_names[scene_idx],
                    if active { p.primary } else { p.popover },
                    if active {
                        p.primary_foreground
                    } else {
                        p.foreground
                    },
                    if active { p.primary } else { p.border },
                    r.control_px,
                )
                .flex_1()
                .h(px(52.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.workspace.trigger_arena_column(col_u16);
                    if starter_sample_at(0, col_u16).is_some() {
                        this.program_clip = (0, col_u16);
                    }
                    cx.notify();
                })),
            );
        }

        // Loaded Starter Samples ONLY (3x2 grid of big clean performance trigger cards, ZERO empty clutter / ZERO delete buttons)
        let mut sample_row_1 = h_flex().w_full().flex_1().gap(px(8.0));
        let mut sample_row_2 = h_flex().w_full().flex_1().gap(px(8.0));
        for (idx, &(layer_u16, col_u16, sample)) in STARTER_SAMPLES.iter().enumerate() {
            let is_pgm = self.program_clip == (layer_u16, col_u16);
            let is_pvw = self.preview_clip == (layer_u16, col_u16);
            let border_col = if is_pgm {
                p.primary
            } else if is_pvw {
                p.preview
            } else {
                p.border
            };

            let card = h_flex()
                .id(SharedString::from(format!("onair-sample-{idx}")))
                .flex_1()
                .h_full()
                .min_h(px(62.0))
                .bg(to_gpui_rgb(p.popover))
                .border_1()
                .border_color(to_gpui_rgb(border_col))
                .rounded(px(r.control_px))
                .p(px(6.0))
                .gap(px(8.0))
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.workspace.clip_matrix.trigger_slot(layer_u16, col_u16);
                    this.preview_clip = this.program_clip;
                    this.program_clip = (layer_u16, col_u16);
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(78.0))
                        .h(px(48.0))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        .border_1()
                        .border_color(to_gpui_rgb(p.border))
                        .flex_shrink_0()
                        .child(render_procedural_artwork(sample.artwork(), p, 48.0, arena.beat_phase)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.foreground))
                                .truncate()
                                .child(sample.short_name(s)),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(pill(
                                    if is_pgm {
                                        "PGM"
                                    } else if is_pvw {
                                        s.preview_badge
                                    } else {
                                        sample.codec()
                                    },
                                    if is_pgm {
                                        p.primary
                                    } else if is_pvw {
                                        p.preview
                                    } else {
                                        p.card
                                    },
                                    if is_pgm {
                                        p.primary_foreground
                                    } else if is_pvw {
                                        p.preview_foreground
                                    } else {
                                        p.muted_foreground
                                    },
                                    None,
                                    r.badge_px,
                                )),
                        ),
                );

            if idx < 3 {
                sample_row_1 = sample_row_1.child(card);
            } else {
                sample_row_2 = sample_row_2.child(card);
            }
        }

        // 4 Clean Large Layer Faders (Read-Only Topology, >=48px tall)
        let mut fader_list = v_flex().w_full().flex_1().gap(px(6.0));
        for layer_idx in (0..VISIBLE_LAYERS).rev() {
            let layer_u16 = layer_idx as u16;
            let strip = &arena.layer_strips[layer_idx];
            let opacity = self
                .workspace
                .clip_matrix
                .layer_opacity
                .get(layer_idx)
                .copied()
                .unwrap_or(1.0);
            let op_pct = (opacity * 100.0).round() as u32;

            let mut step_bar = h_flex().flex_1().h(px(16.0)).gap(px(3.0));
            for step in 1..=5 {
                let target_op = step as f32 * 0.2;
                let filled = opacity >= target_op - 0.05;
                step_bar = step_bar.child(
                    div()
                        .id(SharedString::from(format!("onair-lfade-{layer_idx}-{step}")))
                        .flex_1()
                        .h_full()
                        .bg(to_gpui_rgb(if filled { p.primary } else { p.background }))
                        .border_1()
                        .border_color(to_gpui_rgb(p.border))
                        .rounded(px(3.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, target_op);
                            cx.notify();
                        })),
                );
            }

            fader_list = fader_list.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(48.0))
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.control_px))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        div()
                            .w(px(76.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(s.layer_names[layer_idx]),
                    )
                    .child(step_bar)
                    .child(
                        div()
                            .w(px(36.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.secondary_foreground))
                            .text_right()
                            .child(SharedString::from(format!("{op_pct}%"))),
                    )
                    .child(
                        compact_tag(
                            format!("onair-lbyp-{layer_idx}"),
                            "B",
                            if strip.bypassed { p.destructive } else { p.card },
                            if strip.bypassed {
                                p.destructive_foreground
                            } else {
                                p.muted_foreground
                            },
                            p.border,
                            r.badge_px,
                        )
                        .min_h(px(32.0))
                        .px(px(8.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.arena.layer_strips[layer_idx].bypassed =
                                !this.workspace.arena.layer_strips[layer_idx].bypassed;
                            cx.notify();
                        })),
                    ),
            );
        }

        let lower_deck = v_flex()
            .w_full()
            .flex_1()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.panel_px))
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(s.scene_triggers_title),
                    )
                    .child(pill(
                        s.on_air_hit_target_badge,
                        p.destructive,
                        p.destructive_foreground,
                        None,
                        r.badge_px,
                    )),
            )
            .child(scene_row)
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .h_full()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.active_samples_title),
                            )
                            .child(sample_row_1)
                            .child(sample_row_2),
                    )
                    .child(
                        v_flex()
                            .w(px(456.0))
                            .h_full()
                            .flex_shrink_0()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.layer_faders_title),
                            )
                            .child(fader_list),
                    ),
            );

        let lock_strip = h_flex()
            .w_full()
            .h(px(30.0))
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(r.control_px))
            .px(px(10.0))
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.on_air_lock_strip),
            )
            .child(pill(
                s.comp_preflight_pill,
                p.signal_ok,
                p.signal_ok_foreground,
                None,
                r.badge_px,
            ));

        let mut root = v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
            .p(px(8.0))
            .gap(px(7.0))
            .child(header);

        if hotfix.open {
            root = root.child(
                h_flex()
                    .w_full()
                    .h(px(38.0))
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(p.primary))
                    .rounded(px(r.control_px))
                    .px(px(10.0))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(s.hotfix_banner_text),
                    )
                    .child(
                        compact_tag(
                            "onair-hotfix-confirm",
                            if hotfix.operator_confirmed {
                                s.hotfix_confirmed_badge
                            } else {
                                s.hotfix_confirm_btn
                            },
                            if hotfix.operator_confirmed { p.signal_ok } else { p.primary },
                            if hotfix.operator_confirmed {
                                p.signal_ok_foreground
                            } else {
                                p.primary_foreground
                            },
                            p.primary,
                            r.badge_px,
                        )
                        .min_h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.confirm_hotfix_overlay();
                            cx.notify();
                        })),
                    ),
            );
        }

        root.child(upper_hero).child(lower_deck).child(lock_strip)
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.show_splash {
            return self.render_splash_screen(cx).into_any_element();
        }
        if self.workspace.mode == StudioMode::OnAir {
            return self.render_on_air_console(cx).into_any_element();
        }
        self.render_authoring_workspace(cx).into_any_element()
    }
}

/// Launches the native GPU ShadCN Studio desktop window via `gpui` + `gpui-component`.
pub fn launch_native_studio(
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    window_title: String,
    startup: StartupMode,
    locale: Locale,
) {
    gpui::Application::new().run(move |cx: &mut App| {
        gpui_component::init(cx);
        let bounds =
            WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(1440.), px(860.)), cx));
        let _ = cx.open_window(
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
                        theme,
                        workspace.clone(),
                        telemetry.clone(),
                        startup,
                        locale,
                        cx,
                    )
                });
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
    });
}
