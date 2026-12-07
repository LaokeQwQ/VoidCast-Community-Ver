//! Native GPU ShadCN Studio Window built on Zed's `gpui` + `gpui-component`.
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).
//! Powered by 12 real `wgpu 31.0.1` raymarched/FBM WGSL shaders (`voidcast_native::renderer`),
//! 1600x960 ultra-dense FOH VJ Cockpit (5x8 user-mappable MIDI matrix, Unified Pro DJ Link /
//! StageLinQ / Ableton Link / SMPTE Booth Monitor, 8-Knob Rotary Dashboard, 28-segment Stereo VU,
//! Broadcast Dual-View T-Bar + Piano Flash Pads + 6 Vertical Channel Faders).

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, point, prelude::*, px, size, AnyElement, App, BoxShadow, Context, Div, Entity,
    FocusHandle, Focusable, FontWeight, ImageSource, KeyDownEvent, MouseButton, ObjectFit, Render,
    RenderImage, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{ContextMenuExt, DropdownMenu as _, PopupMenuItem};
use gpui_component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{h_flex, v_flex, Root, Sizable as _};

use crate::gpu_preview::{load_png_as_render_image, GpuPreviewPipeline};
use crate::i18n::{strings, Locale, Strings};
use crate::icons::{icon_svg, StudioAssets};
use crate::telemetry::TelemetryBank;
use crate::theme::{
    keycap_gradient, panel_header_gradient, sync_gpui_component_theme, to_gpui_hsla_alpha,
    to_gpui_rgb, Color, StudioPalette, StudioTheme, ThemeMode,
};
use crate::widgets::{
    cdj_waveform_canvas, clip_timeline_canvas, compact_inline_fader, node_graph_canvas,
    recessed_slider, rotary_knob_widget, slice_mapping_canvas, stereo_vu_canvas,
    vertical_fader_widget, CompactFaderSpec, ParamDragId, RecessedSliderSpec, RotaryKnobSpec,
    VerticalFaderSpec,
};
use crate::win_icon;
use crate::workspace::{
    ArenaBrowserTab, ArenaInspectorTab, AutopilotMode, BeatSnapMode, BlendMode, ClipPlayMode,
    CrossfaderBus, DjDeckStatus, EffectClipKind, ModSource, ShowSyncProtocol, StudioMode,
    StudioWorkspace, TriggerStyle,
};

/// 4 Broadcast Layers displayed in Authoring & On-Air (`L1 BG`, `L2 Geo`, `L3 Beams`, `L4 Global FX`).
const WORKSPACE_LAYER_INDICES: [usize; 4] = [0, 1, 3, 4];
const VISIBLE_COLS: usize = 8;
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

fn micro_badge(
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
        .px(px(5.0))
        .py(px(1.0))
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
        .child(label.into());
    if let Some(b) = border {
        el = el.border_1().border_color(to_gpui_rgb(b));
    }
    el
}

fn compact_btn(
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
        .gap(px(4.0))
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(radius_px))
        .px(px(6.0))
        .py(px(2.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .flex_shrink_0()
        .cursor_pointer()
        .child(label.into())
}

/// Machined metallic panel header bar (`24px`) with subtle vertical gradient,
/// 1px top specular highlight `#2f2f37`, and 1px bottom seam `#0c0c0e`.
fn panel_header_bar(
    icon_path: Option<&'static str>,
    title: impl Into<SharedString>,
    right_el: Option<AnyElement>,
    p: StudioPalette,
) -> Div {
    let mut left = h_flex().items_center().gap(px(5.0));
    if let Some(path) = icon_path {
        left = left.child(icon_svg(path, px(11.5), p.steel_secondary()));
    }
    left = left.child(
        div()
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgb(p.silver_primary()))
            .child(title.into()),
    );

    let mut bar = h_flex()
        .w_full()
        .h(px(24.0))
        .flex_shrink_0()
        .bg(panel_header_gradient(p))
        .border_t_1()
        .border_b_1()
        .border_color(to_gpui_rgb(p.panel_seam()))
        .relative()
        .px(px(7.0))
        .justify_between()
        .items_center()
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(1.0))
                .bg(to_gpui_rgb(p.panel_specular())),
        )
        .child(left);
    if let Some(r) = right_el {
        bar = bar.child(r);
    }
    bar
}

/// Tactile machined hardware keycap with metallic gradient (`#2e2e36 -> #222228`),
/// 1px top specular edge (`#3b3b45`), vector SVG icon, and slim 2.5px recessed LED bar along bottom.
fn hardware_keycap(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    led_color: Color,
    led_lit: bool,
    p: StudioPalette,
) -> gpui::Stateful<Div> {
    let mut inner = h_flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(8.0))
        .pb(px(3.5));
    if let Some(path) = icon_path {
        inner = inner.child(icon_svg(
            path,
            px(12.0),
            if led_lit { led_color } else { p.steel_secondary() },
        ));
    }
    inner = inner.child(
        div()
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgb(p.silver_primary()))
            .truncate()
            .child(label.into()),
    );

    div()
        .id(id.into())
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .bg(keycap_gradient(p))
        .border_1()
        .border_color(to_gpui_rgb(if led_lit { led_color } else { p.panel_seam() }))
        .rounded(px(3.0))
        .overflow_hidden()
        .cursor_pointer()
        // 1px top specular edge highlight
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(1.0))
                .bg(to_gpui_rgb(p.keycap_highlight())),
        )
        .child(inner)
        // Slim 2.5px recessed LED indicator bar along bottom edge
        .child(
            div()
                .absolute()
                .bottom(px(2.0))
                .left(px(6.0))
                .right(px(6.0))
                .h(px(2.5))
                .rounded(px(1.0))
                .bg(if led_lit {
                    to_gpui_hsla_alpha(led_color, 1.0)
                } else {
                    to_gpui_hsla_alpha(led_color, 0.22)
                }),
        )
}

fn led_dot(active: bool, on_color: Color, p: StudioPalette) -> Div {
    div()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(3.0))
        .bg(to_gpui_rgb(if active { on_color } else { p.well_bg() }))
        .border_1()
        .border_color(to_gpui_rgb(if active { on_color } else { p.hairline() }))
        .flex_shrink_0()
}

/// Root GPUI view powering VoidCast Studio (Splash, FOH Authoring Cockpit, On-Air Console).
pub struct VoidCastStudioView {
    theme: StudioTheme,
    locale: Locale,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    gpu: GpuPreviewPipeline,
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
            workspace,
            telemetry,
            gpu,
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

                        if !view.show_splash && !view.workspace.arena.freeze_hold {
                            view.workspace.advance_playback(dt);
                        }

                        if view.capture_path.is_some() {
                            view.capture_frames_waited += 1;
                            if view.capture_frames_waited == 8 {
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

    fn button_variant(
        cx: &App,
        bg: Color,
        fg: Color,
        border: Option<Color>,
    ) -> ButtonCustomVariant {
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
            if self.workspace.mode == StudioMode::OnAir && !self.workspace.tally.exit_hotkey_inhibited {
                self.workspace.exit_on_air();
                cx.notify();
            }
            return;
        }

        if self.workspace.arena.show_shortcuts {
            return;
        }

        match key {
            "space" => {
                if self.workspace.mode == StudioMode::OnAir {
                    self.workspace.start_take_transition();
                } else {
                    self.workspace.arena.clip_playing = !self.workspace.arena.clip_playing;
                }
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
            "m" => {
                self.workspace.arena.show_midi_map = !self.workspace.arena.show_midi_map;
                cx.notify();
            }
            "x" => {
                self.workspace.arena.global_bypass = !self.workspace.arena.global_bypass;
                cx.notify();
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => {
                if let Ok(n) = key.parse::<u16>() {
                    let _ = self.workspace.trigger_arena_column(n - 1);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn mount_source_to_slot(&mut self, shader_id: u8, label: &str) {
        let layer = self.workspace.arena.selected_layer.min(4) as u16;
        let target_col = if let Some((sl, sc)) = self.workspace.arena.selected_clip {
            let slot_empty = self
                .workspace
                .clip_matrix
                .slot(sl, sc)
                .map(|s| !s.has_media)
                .unwrap_or(false);
            if slot_empty {
                (sl, sc)
            } else {
                (0..VISIBLE_COLS as u16)
                    .find(|&c| {
                        self.workspace
                            .clip_matrix
                            .slot(layer, c)
                            .map(|s| !s.has_media)
                            .unwrap_or(false)
                    })
                    .map(|c| (layer, c))
                    .unwrap_or((sl, sc))
            }
        } else {
            (layer, 5)
        };
        let _ = self
            .workspace
            .assign_slot_shader(target_col.0, target_col.1, shader_id, label);
    }

    fn trigger_midi_learn_or(&mut self, target_name: &str) -> bool {
        if self.workspace.arena.show_midi_map && self.workspace.arena.midi_learn_armed.is_some() {
            self.workspace.arena.midi_learn_armed = Some(target_name.to_string());
            true
        } else {
            false
        }
    }

    // -------------------------------------------------------------------------
    // 1. FLAGSHIP COMMERCIAL GPU SPLASH SCREEN (760 x 430 FLOATING OBSIDIAN CARD)
    // -------------------------------------------------------------------------
    fn render_splash_screen(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let pct = (self.splash_progress * 100.0).round() as u32;
        let gpu_spec = format!("{} · DirectX 12", self.gpu.adapter_name());
        let hw_line = format!(
            "{} · DirectX 12 · 1920×1080 60fps",
            self.gpu.adapter_name()
        );

        let spec_items: [(&str, SharedString); 3] = [
            (s.splash_spec_labels[0], gpu_spec.into()),
            (s.splash_spec_labels[1], s.splash_spec_sync.into()),
            (s.splash_spec_labels[2], s.splash_spec_failsafe.into()),
        ];

        let mut spec_strip = h_flex()
            .w_full()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(3.0))
            .overflow_hidden();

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
                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                        .child(lbl),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.silver_primary()))
                        .truncate()
                        .child(val),
                );
            if idx < 2 {
                cell = cell.border_r_1().border_color(to_gpui_rgb(p.hairline()));
            }
            spec_strip = spec_strip.child(cell);
        }

        let hero_banner = div()
            .relative()
            .w_full()
            .h(px(250.0))
            .bg(to_gpui_rgb(p.well_bg()))
            .overflow_hidden()
            .when_some(self.gpu.splash_hero_image.clone(), |this, hero| {
                this.child(
                    img(ImageSource::Render(hero))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            // Multi-stop dark vignette scrim for crisp typography contrast
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(136.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.well_bg(), 0.0), 0.0),
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.well_bg(), 0.96), 1.0),
                    )),
            )
            .child(
                h_flex()
                    .absolute()
                    .left(px(26.0))
                    .right(px(26.0))
                    .bottom(px(20.0))
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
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
                                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                                    .child(s.splash_title),
                                            )
                                            .child(micro_badge(
                                                s.splash_version_badge,
                                                p.panel_header_bg(),
                                                p.steel_secondary(),
                                                Some(p.hairline()),
                                                2.0,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.steel_secondary()))
                                            .child(s.splash_subtitle),
                                    ),
                            ),
                    ),
            );

        let splash_card = v_flex()
            .w(px(760.0))
            .h(px(430.0))
            .bg(to_gpui_rgb(p.app_base()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(6.0))
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x000000cc).into(),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
            }])
            .overflow_hidden()
            .child(hero_banner)
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .bg(to_gpui_rgb(p.panel_bg()))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .px(px(26.0))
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
                                            .text_color(to_gpui_rgb(p.silver_primary()))
                                            .child(s.splash_init_label),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.steel_secondary()))
                                            .child(SharedString::from(format!("{pct}%"))),
                                    ),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(2.0))
                                    .bg(to_gpui_rgb(p.well_bg()))
                                    .rounded(px(1.0))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(self.splash_progress.clamp(0.02, 1.0)))
                                            .bg(to_gpui_rgb(p.primary)),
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
                                    .text_size(px(10.0))
                                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                                    .child(hw_line),
                            )
                            .child(
                                compact_btn(
                                    "splash-skip-btn",
                                    s.splash_skip,
                                    p.control_bg(),
                                    p.silver_primary(),
                                    p.hairline(),
                                    3.0,
                                )
                                .px(px(10.0))
                                .py(px(2.5))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_splash(cx);
                                })),
                            ),
                    ),
            );

        div()
            .id("splash-root")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.well_bg()))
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
                    .bg(to_gpui_hsla_alpha(p.well_bg(), 0.78)),
            )
            .child(div().relative().child(splash_card))
    }

    // -------------------------------------------------------------------------
    // 2. TOP BAR (32px MONOCHROME CARBON FOH STUDIO TOOLBAR)
    // -------------------------------------------------------------------------
    fn render_top_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let active_deck = arena.active_deck;
        let show_test_card = arena.show_test_card;
        let snap = self.telemetry.latest();
        let view = cx.entity().clone();

        let make_menu_btn = |idx: usize, label: &'static str| {
            let v = view.clone();
            Button::new(SharedString::from(format!("top-menu-{idx}")))
                .label(label)
                .xsmall()
                .compact()
                .custom(Self::button_variant(cx, p.panel_header_bg(), p.steel_secondary(), None))
                .dropdown_menu(move |menu, _, _| {
                    let v0 = v.clone();
                    let v1 = v.clone();
                    let v2 = v.clone();
                    let v3 = v.clone();
                    let v4 = v.clone();
                    let v5 = v.clone();
                    match idx {
                        0 => menu
                            .item(PopupMenuItem::new(s.menu_reset_comp).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    let _ = this.workspace.reset_composition();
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
                            .item(PopupMenuItem::new(s.menu_enter_on_air).on_click(move |_, _, cx| {
                                v2.update(cx, |this, cx| {
                                    let _ = this.workspace.enter_on_air();
                                    cx.notify();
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
                        2 | 3 => menu
                            .item(PopupMenuItem::new(s.menu_add_layer).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    let l = this.workspace.arena.selected_layer;
                                    this.workspace.reset_layer_transform(l);
                                    cx.notify();
                                });
                            }))
                            .item(PopupMenuItem::new(s.ctx_preview_only).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    let l = this.workspace.arena.selected_layer as u16;
                                    let _ = this.workspace.select_clip_for_preview(l, 0);
                                    cx.notify();
                                });
                            })),
                        4 => menu
                            .item(
                                PopupMenuItem::new(s.menu_toggle_test_card)
                                    .checked(show_test_card)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.workspace.arena.show_test_card =
                                                !this.workspace.arena.show_test_card;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(PopupMenuItem::new(s.menu_new_slice).on_click(move |_, _, cx| {
                                v1.update(cx, |this, cx| {
                                    let _ = this.workspace.reset_slice_warp();
                                    this.workspace.arena.browser_tab = ArenaBrowserTab::Outputs;
                                    cx.notify();
                                });
                            })),
                        5 => menu.item(
                            PopupMenuItem::new(s.midi_map_btn).on_click(move |_, _, cx| {
                                v0.update(cx, |this, cx| {
                                    this.workspace.arena.show_midi_map =
                                        !this.workspace.arena.show_midi_map;
                                    this.workspace.arena.browser_tab = ArenaBrowserTab::MidiMap;
                                    cx.notify();
                                });
                            }),
                        ),
                        _ => menu
                            .item(PopupMenuItem::new(s.menu_toggle_theme).on_click(move |_, _, cx| {
                                v3.update(cx, |this, cx| {
                                    this.toggle_theme(cx);
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_toggle_lang).on_click(move |_, window, cx| {
                                v4.update(cx, |this, cx| {
                                    this.toggle_locale(window, cx);
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_shortcuts).on_click(move |_, _, cx| {
                                v5.update(cx, |this, cx| {
                                    this.workspace.arena.show_shortcuts =
                                        !this.workspace.arena.show_shortcuts;
                                    cx.notify();
                                });
                            })),
                    }
                })
        };

        let mut menu_row = h_flex().items_center().gap(px(1.0));
        for (idx, item) in s.menu_items.iter().enumerate() {
            menu_row = menu_row.child(make_menu_btn(idx, item));
        }

        // 4 subtle beat dots (downbeat terracotta, beats 2-4 steel silver)
        let active_beat = arena.pro_link.decks[0].beat_in_bar.saturating_sub(1) as usize % 4;
        let mut beat_dots = h_flex().items_center().gap(px(2.5));
        for b in 0..4usize {
            let lit = b == active_beat;
            beat_dots = beat_dots.child(
                div()
                    .w(px(4.5))
                    .h(px(4.5))
                    .rounded(px(2.5))
                    .bg(to_gpui_rgb(if lit {
                        if b == 0 { p.primary } else { p.silver_primary() }
                    } else {
                        p.hairline()
                    })),
            );
        }

        let bpm_lcd = h_flex()
            .items_center()
            .gap(px(5.0))
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(2.5))
            .px(px(6.0))
            .py(px(1.5))
            .child(beat_dots)
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.silver_primary()))
                    .child(SharedString::from(format!("{:.2}", arena.bpm))),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                    .child(s.bpm_label),
            )
            .child(micro_badge(
                "LINK",
                p.panel_header_bg(),
                p.steel_secondary(),
                Some(p.hairline()),
                2.0,
            ))
            .child(
                compact_btn("bpm-half", "÷2", p.panel_bg(), p.steel_secondary(), p.hairline(), 2.0)
                    .px(px(4.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(0.5);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-dbl", "×2", p.panel_bg(), p.steel_secondary(), p.hairline(), 2.0)
                    .px(px(4.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(2.0);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-tap", s.bpm_tap, p.control_bg(), p.silver_primary(), p.hairline(), 2.0)
                    .px(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-resync", s.bpm_resync, p.control_bg(), p.silver_primary(), p.hairline(), 2.0)
                    .px(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        this.workspace.arena.clip_playhead = this.workspace.arena.clip_in_norm;
                        cx.notify();
                    })),
            );

        let gpu_label = format!(
            "{} · {:.0} fps",
            self.gpu.adapter_name().replace("NVIDIA GeForce ", ""),
            snap.fps,
        );

        let mode_switch = h_flex()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(3.0))
            .p(px(1.5))
            .gap(px(2.0))
            .child(
                compact_btn(
                    "mode-edit",
                    s.mode_edit,
                    p.control_bg(),
                    p.silver_primary(),
                    p.hairline(),
                    2.0,
                )
                .px(px(8.0)),
            )
            .child(
                div()
                    .id("mode-live")
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .bg(keycap_gradient(p))
                    .border_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .rounded(px(2.0))
                    .px(px(8.0))
                    .py(px(1.5))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.workspace.enter_on_air();
                        cx.notify();
                    }))
                    .child(led_dot(true, p.primary, p))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.silver_primary()))
                            .child(s.mode_live),
                    ),
            );

        h_flex()
            .w_full()
            .h(px(32.0))
            .flex_shrink_0()
            .bg(panel_header_gradient(p))
            .border_b_1()
            .border_color(to_gpui_rgb(p.panel_seam()))
            .px(px(8.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(self.logo_image.clone(), |this, logo| {
                        this.child(
                            img(ImageSource::Render(logo))
                                .w(px(16.0))
                                .h(px(16.0))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.silver_primary()))
                            .child(s.app_name),
                    )
                    .child(menu_row),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(bpm_lcd)
                    .child(
                        div()
                            .id("top-midi-map")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if arena.show_midi_map { p.control_bg() } else { p.panel_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.show_midi_map { p.preview } else { p.hairline() }))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.show_midi_map = !this.workspace.arena.show_midi_map;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/midi.svg",
                                px(11.0),
                                if arena.show_midi_map { p.preview } else { p.steel_secondary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if arena.show_midi_map {
                                        p.preview
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.midi_map_btn),
                            ),
                    )
                    .child(
                        div()
                            .id("top-blackout")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if arena.blackout { p.control_bg() } else { p.panel_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.blackout { p.destructive } else { p.hairline() }))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.blackout = !this.workspace.arena.blackout;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/power.svg",
                                px(11.0),
                                if arena.blackout { p.destructive } else { p.steel_secondary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if arena.blackout {
                                        p.destructive
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.blackout_btn),
                            ),
                    )
                    .child(
                        div()
                            .id("top-freeze")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if arena.freeze_hold { p.control_bg() } else { p.panel_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.freeze_hold { p.preview } else { p.hairline() }))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.freeze_hold = !this.workspace.arena.freeze_hold;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/lock.svg",
                                px(11.0),
                                if arena.freeze_hold { p.preview } else { p.steel_secondary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if arena.freeze_hold {
                                        p.preview
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.freeze_btn),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(to_gpui_rgb(p.steel_tertiary()))
                            .child(gpu_label),
                    )
                    .child(
                        compact_btn(
                            "top-lang",
                            self.locale.toggle_label(),
                            p.panel_bg(),
                            p.steel_secondary(),
                            p.hairline(),
                            2.5,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_locale(window, cx);
                        })),
                    )
                    .child(
                        compact_btn(
                            "top-theme",
                            match self.theme.mode {
                                ThemeMode::DarkStudio => s.theme_dark,
                                ThemeMode::WarmLight => s.theme_light,
                            },
                            p.panel_bg(),
                            p.steel_secondary(),
                            p.hairline(),
                            2.5,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_theme(cx);
                        })),
                    )
                    .child(mode_switch),
            )
    }

    // -------------------------------------------------------------------------
    // 3. UPPER DECK: 4x8 UN-SQUASHED 16:9 CLIP MATRIX + 4 LAYER STRIPS
    // -------------------------------------------------------------------------
    fn render_clip_cell(
        &self,
        layer_u16: u16,
        col: u16,
        compact_on_air: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();
        let layer_idx = usize::from(layer_u16);

        let slot = self.workspace.clip_matrix.slot(layer_u16, col);
        let is_active = slot.map(|sl| sl.active).unwrap_or(false);
        let is_selected = arena.selected_clip == Some((layer_u16, col));
        let shader_id = slot.and_then(|sl| sl.shader_kind);
        let fx_kind = slot.and_then(|sl| sl.effect_clip);
        let is_persistent = slot.map(|sl| sl.persistent).unwrap_or(false);
        let midi_note = layer_idx * 8 + usize::from(col);
        let midi_tag = format!("N{midi_note:02}");

        let border_col = if is_active {
            p.primary
        } else if is_selected {
            p.preview
        } else {
            p.hairline()
        };

        let cell_inner: AnyElement = if let Some(sh_id) = shader_id {
            let thumb_opt = self
                .gpu
                .slot_thumb(layer_idx, usize::from(col), sh_id, fx_kind);
            let title: &'static str = if let Some(fx) = fx_kind {
                fx_clip_title(fx, s)
            } else {
                shader_title(sh_id, s)
            };
            let tag: &'static str = if fx_kind.is_some() {
                s.fx_badge
            } else {
                shader_beat_tag(sh_id, s)
            };
            let play_progress = if is_active {
                arena.clip_playhead.clamp(0.05, 1.0)
            } else {
                0.0
            };

            let mut thumb_area = div()
                .id(SharedString::from(format!(
                    "clip-card-{}-{layer_idx}-{col}",
                    if compact_on_air { "oa" } else { "au" }
                )))
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .bg(to_gpui_rgb(p.well_bg()))
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.trigger_midi_learn_or(&format!("Pad L{}-C{}", layer_u16 + 1, col + 1)) {
                        let _ = this.workspace.trigger_clip_live(layer_u16, col);
                    }
                    cx.notify();
                }))
                .when_some(thumb_opt, |this, frame_img| {
                    this.child(
                        img(ImageSource::Render(frame_img))
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                });

            if arena.show_midi_map {
                thumb_area = thumb_area.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .right(px(3.0))
                        .px(px(3.5))
                        .py(px(0.5))
                        .rounded(px(2.0))
                        .bg(to_gpui_hsla_alpha(p.well_bg(), 0.85))
                        .border_1()
                        .border_color(to_gpui_rgb(p.hairline()))
                        .text_size(px(8.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(if is_active { p.primary } else { p.preview }))
                        .child(midi_tag),
                );
            }

            if is_persistent {
                thumb_area = thumb_area.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .left(px(3.0))
                        .px(px(3.5))
                        .rounded(px(1.5))
                        .bg(to_gpui_rgb(p.preview))
                        .text_color(to_gpui_rgb(p.preview_foreground))
                        .text_size(px(8.0))
                        .font_weight(FontWeight::BOLD)
                        .child(s.persistent_badge),
                );
            }

            // 2px live playback scrubber bar along thumbnail bottom edge when active
            if is_active {
                thumb_area = thumb_area.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.0))
                        .bg(to_gpui_hsla_alpha(p.well_bg(), 0.75))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(play_progress))
                                .bg(to_gpui_rgb(p.primary)),
                        ),
                );
            }

            // Slim 17px dark footer bar cleanly below thumbnail
            let footer_strip = h_flex()
                .id(SharedString::from(format!(
                    "clip-title-{}-{layer_idx}-{col}",
                    if compact_on_air { "oa" } else { "au" }
                )))
                .w_full()
                .h(px(17.0))
                .flex_shrink_0()
                .bg(to_gpui_rgb(Color::hex(0x111114)))
                .border_t_1()
                .border_color(to_gpui_rgb(p.panel_seam()))
                .px(px(5.0))
                .justify_between()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let _ = this.workspace.select_clip_for_preview(layer_u16, col);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(3.5))
                        .when(is_active, |this| {
                            this.child(icon_svg("icons/play.svg", px(8.5), p.primary))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(9.5))
                                .font_weight(if is_active || is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(to_gpui_rgb(if is_active {
                                    p.silver_primary()
                                } else if is_selected {
                                    p.preview
                                } else {
                                    p.silver_primary()
                                }))
                                .truncate()
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .text_size(px(8.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                        .child(tag),
                );

            v_flex()
                .size_full()
                .overflow_hidden()
                .child(thumb_area)
                .child(footer_strip)
                .into_any_element()
        } else {
            // Quiet recessed empty slot
            let mut empty = div()
                .id(SharedString::from(format!(
                    "clip-empty-{}-{layer_idx}-{col}",
                    if compact_on_air { "oa" } else { "au" }
                )))
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(to_gpui_rgb(p.well_bg()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let sh = this.workspace.arena.preview_shader.unwrap_or(6);
                    let name = shader_title(sh, strings(this.locale));
                    let _ = this.workspace.assign_slot_shader(layer_u16, col, sh, name);
                    cx.notify();
                }))
                .child(icon_svg("icons/plus.svg", px(11.0), p.hairline()));
            if arena.show_midi_map {
                empty = empty.child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .right(px(3.0))
                        .text_size(px(8.0))
                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                        .child(midi_tag),
                );
            }
            empty.into_any_element()
        };

        let v_ctx = view.clone();
        let mut cell = div()
            .id(SharedString::from(format!(
                "clip-cell-{}-{layer_idx}-{col}",
                if compact_on_air { "oa" } else { "au" }
            )))
            .flex_1()
            .h_full()
            .min_w_0()
            .border_color(to_gpui_rgb(border_col))
            .rounded(px(2.5))
            .overflow_hidden()
            .child(cell_inner);

        if is_active {
            cell = cell.border(px(1.5));
        } else {
            cell = cell.border_1();
        }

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
            .item(
                PopupMenuItem::new(s.ctx_toggle_persistent).on_click(move |_, _, cx| {
                    v3.update(cx, |this, cx| {
                        let _ = this.workspace.toggle_slot_persistent(layer_u16, col);
                        cx.notify();
                    });
                }),
            )
            .item(PopupMenuItem::new(s.ctx_clear_slot).on_click(move |_, _, cx| {
                v4.update(cx, |this, cx| {
                    let _ = this.workspace.clear_slot(layer_u16, col);
                    cx.notify();
                });
            }))
        })
    }

    fn render_clip_matrix_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let master_op = arena.master_opacity;
        let master_danger = master_op < 0.995;
        let master_pct = (master_op * 100.0).round() as u32;
        let v_master = view.clone();
        let master_slider = compact_inline_fader(
            CompactFaderSpec {
                elem_id: "comp-master-m",
                drag_id: ParamDragId::MasterOpacity,
                norm: master_op,
                fill_color: p.primary,
                danger_mode: master_danger,
            },
            p,
            move |val, _, cx| {
                v_master.update(cx, |this, cx| {
                    this.workspace.arena.master_opacity = val;
                    cx.notify();
                });
            },
            {
                let vr = view.clone();
                move |_, cx| {
                    vr.update(cx, |this, cx| {
                        this.workspace.arena.master_opacity = 1.0;
                        cx.notify();
                    });
                }
            },
        );

        let mut col_headers = h_flex().flex_1().h_full().gap(px(3.0)).px(px(5.0));
        for col in 0..VISIBLE_COLS as u16 {
            let is_active = arena.active_column == Some(col);
            col_headers = col_headers.child(
                div()
                    .id(SharedString::from(format!("col-hdr-{col}")))
                    .relative()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(if is_active {
                        keycap_gradient(p)
                    } else {
                        to_gpui_rgb(p.panel_bg()).into()
                    })
                    .border_1()
                    .border_color(to_gpui_rgb(if is_active { p.primary } else { p.hairline() }))
                    .rounded(px(2.0))
                    .overflow_hidden()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(if is_active {
                        p.silver_primary()
                    } else {
                        p.steel_secondary()
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.workspace.trigger_arena_column(col);
                        cx.notify();
                    }))
                    .child(SharedString::from(format!("{} {}", s.col_prefix, col + 1)))
                    .when(is_active, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(1.5))
                                .bg(to_gpui_rgb(p.primary)),
                        )
                    }),
            );
        }

        let matrix_header = h_flex()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .bg(panel_header_gradient(p))
            .border_b_1()
            .border_color(to_gpui_rgb(p.panel_seam()))
            .px(px(6.0))
            .py(px(2.0))
            .gap(px(4.0))
            .items_center()
            .child(
                h_flex()
                    .w(px(214.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon_svg("icons/layers.svg", px(11.0), p.steel_secondary()))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.silver_primary()))
                            .child(s.composition),
                    )
                    .child(
                        div()
                            .id("comp-eject")
                            .p(px(2.5))
                            .rounded(px(2.0))
                            .bg(to_gpui_rgb(p.well_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.eject_all_arena_layers();
                                cx.notify();
                            }))
                            .child(icon_svg("icons/x.svg", px(10.0), p.steel_secondary())),
                    )
                    .child(
                        div()
                            .id("comp-byp-dot")
                            .p(px(2.5))
                            .rounded(px(2.0))
                            .bg(to_gpui_rgb(p.well_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.global_bypass =
                                    !this.workspace.arena.global_bypass;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/power.svg",
                                px(10.0),
                                if !arena.global_bypass {
                                    p.silver_primary()
                                } else {
                                    p.steel_tertiary()
                                },
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(9.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if master_danger {
                                p.destructive
                            } else {
                                p.steel_secondary()
                            }))
                            .child("M"),
                    )
                    .child(master_slider)
                    .child(
                        div()
                            .w(px(30.0))
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(if master_danger {
                                p.destructive
                            } else {
                                p.silver_primary()
                            }))
                            .text_right()
                            .child(SharedString::from(format!("{master_pct}%"))),
                    ),
            )
            .child(col_headers);

        // 4 Broadcast Layers bottom-up (L4 Global FX on top -> L1 Main BG at bottom)
        let mut layer_rows = v_flex().w_full().flex_1().min_h_0().bg(to_gpui_rgb(p.app_base()));
        for (ui_idx, &layer_idx) in WORKSPACE_LAYER_INDICES.iter().enumerate().rev() {
            let layer_u16 = layer_idx as u16;
            let strip = &arena.layer_strips[layer_idx];
            let is_layer_selected = arena.selected_layer == layer_idx;
            let opacity = self
                .workspace
                .clip_matrix
                .layer_opacity
                .get(layer_idx)
                .copied()
                .unwrap_or(1.0);
            let op_pct = (opacity * 100.0).round() as u32;

            let v_op = view.clone();
            let v_op_r = view.clone();
            let v_fader = compact_inline_fader(
                CompactFaderSpec {
                    elem_id: &format!("layer-v-{layer_idx}"),
                    drag_id: ParamDragId::LayerOpacity(layer_idx),
                    norm: opacity,
                    fill_color: if layer_idx == 4 { p.steel_secondary() } else { p.primary },
                    danger_mode: false,
                },
                p,
                move |val, _, cx| {
                    v_op.update(cx, |this, cx| {
                        let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, val);
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_op_r.update(cx, |this, cx| {
                        let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, 1.0);
                        cx.notify();
                    });
                },
            );

            let v_aud = view.clone();
            let v_aud_r = view.clone();
            let a_fader = compact_inline_fader(
                CompactFaderSpec {
                    elem_id: &format!("layer-a-{layer_idx}"),
                    drag_id: ParamDragId::LayerAudio(layer_idx),
                    norm: strip.audio_level,
                    fill_color: p.steel_secondary(),
                    danger_mode: false,
                },
                p,
                move |val, _, cx| {
                    v_aud.update(cx, |this, cx| {
                        this.workspace.arena.layer_strips[layer_idx].audio_level = val;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_aud_r.update(cx, |this, cx| {
                        this.workspace.arena.layer_strips[layer_idx].audio_level = 0.75;
                        cx.notify();
                    });
                },
            );

            let mut layer_strip = v_flex()
                .relative()
                .w(px(214.0))
                .h_full()
                .flex_shrink_0()
                .bg(to_gpui_rgb(if is_layer_selected {
                    p.panel_header_bg()
                } else {
                    p.panel_bg()
                }))
                .border_r_1()
                .border_color(to_gpui_rgb(p.hairline()))
                .px(px(6.0))
                .py(px(5.0))
                .justify_between()
                .when(is_layer_selected, |this| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(2.0))
                            .bg(to_gpui_rgb(p.preview)),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(3.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("l-ej-{layer_idx}")))
                                        .p(px(2.5))
                                        .rounded(px(1.5))
                                        .bg(to_gpui_rgb(p.well_bg()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(p.hairline()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.eject_arena_layer(layer_u16);
                                            cx.notify();
                                        }))
                                        .child(icon_svg("icons/x.svg", px(9.5), p.steel_secondary())),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("l-byp-{layer_idx}")))
                                        .p(px(2.5))
                                        .rounded(px(1.5))
                                        .bg(to_gpui_rgb(p.well_bg()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(p.hairline()))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.arena.layer_strips[layer_idx].bypassed =
                                                !this.workspace.arena.layer_strips[layer_idx].bypassed;
                                            cx.notify();
                                        }))
                                        .child(icon_svg(
                                            "icons/power.svg",
                                            px(9.5),
                                            if !strip.bypassed {
                                                p.silver_primary()
                                            } else {
                                                p.steel_tertiary()
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("l-solo-{layer_idx}")))
                                        .p(px(2.5))
                                        .rounded(px(1.5))
                                        .bg(to_gpui_rgb(if strip.solo {
                                            p.control_bg()
                                        } else {
                                            p.well_bg()
                                        }))
                                        .border_1()
                                        .border_color(to_gpui_rgb(if strip.solo {
                                            p.preview
                                        } else {
                                            p.hairline()
                                        }))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.arena.layer_strips[layer_idx].solo =
                                                !this.workspace.arena.layer_strips[layer_idx].solo;
                                            cx.notify();
                                        }))
                                        .child(icon_svg(
                                            "icons/eye.svg",
                                            px(9.5),
                                            if strip.solo {
                                                p.preview
                                            } else {
                                                p.steel_secondary()
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("l-sel-{layer_idx}")))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgb(if is_layer_selected {
                                            p.silver_primary()
                                        } else {
                                            p.steel_secondary()
                                        }))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.arena.selected_layer = layer_idx;
                                            cx.notify();
                                        }))
                                        .child(s.layer_names[ui_idx]),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    compact_btn(
                                        format!("l-blend-{layer_idx}"),
                                        localized_blend_label(strip.blend, s),
                                        p.well_bg(),
                                        p.steel_secondary(),
                                        p.hairline(),
                                        1.5,
                                    )
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.cycle_layer_blend(layer_idx);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_btn(
                                        format!("l-bus-a-{layer_idx}"),
                                        "A",
                                        if strip.bus == CrossfaderBus::A {
                                            p.control_bg()
                                        } else {
                                            p.well_bg()
                                        },
                                        if strip.bus == CrossfaderBus::A {
                                            p.primary
                                        } else {
                                            p.steel_tertiary()
                                        },
                                        if strip.bus == CrossfaderBus::A {
                                            p.primary
                                        } else {
                                            p.hairline()
                                        },
                                        1.5,
                                    )
                                    .px(px(3.5))
                                    .py(px(1.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.set_layer_bus(layer_idx, CrossfaderBus::A);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_btn(
                                        format!("l-bus-b-{layer_idx}"),
                                        "B",
                                        if strip.bus == CrossfaderBus::B {
                                            p.control_bg()
                                        } else {
                                            p.well_bg()
                                        },
                                        if strip.bus == CrossfaderBus::B {
                                            p.preview
                                        } else {
                                            p.steel_tertiary()
                                        },
                                        if strip.bus == CrossfaderBus::B {
                                            p.preview
                                        } else {
                                            p.hairline()
                                        },
                                        1.5,
                                    )
                                    .px(px(3.5))
                                    .py(px(1.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.set_layer_bus(layer_idx, CrossfaderBus::B);
                                        cx.notify();
                                    })),
                                ),
                        ),
                );

            let mut fader_row = h_flex()
                .w_full()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                        .child("V"),
                )
                .child(v_fader)
                .child(
                    div()
                        .w(px(28.0))
                        .flex_shrink_0()
                        .text_size(px(9.5))
                        .text_color(to_gpui_rgb(p.silver_primary()))
                        .text_right()
                        .child(SharedString::from(format!("{op_pct}%"))),
                )
                .child(
                    div()
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                        .child("A"),
                )
                .child(a_fader);

            if arena.show_midi_map {
                fader_row = fader_row.child(
                    div()
                        .text_size(px(8.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.preview))
                        .child(SharedString::from(format!("CC0{}", ui_idx + 1))),
                );
            }
            layer_strip = layer_strip.child(fader_row);

            let mut cells = h_flex().flex_1().h_full().gap(px(3.0)).px(px(5.0)).py(px(3.0));
            for col in 0..VISIBLE_COLS as u16 {
                cells = cells.child(self.render_clip_cell(layer_u16, col, false, cx));
            }

            layer_rows = layer_rows.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .child(layer_strip)
                    .child(cells),
            );
        }

        let v_xf = view.clone();
        let v_xf_r = view.clone();
        let xf_pct = (arena.crossfader * 100.0).round() as u32;
        let xf_slider = recessed_slider(
            RecessedSliderSpec {
                elem_id: "deck-xfader",
                drag_id: ParamDragId::Crossfader,
                label: s.crossfader_label.into(),
                value_text: SharedString::from(format!("A {xf_pct}% B")),
                norm: arena.crossfader,
                fill_color: p.primary,
                danger_mode: false,
                bipolar: true,
                mod_source: ModSource::None,
                mod_level: 0.0,
                track_height_px: 16.0,
                label_width_px: 72.0,
                value_width_px: 52.0,
                show_mod_badge: false,
            },
            p,
            s,
            move |val, _, cx| {
                v_xf.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = val;
                    cx.notify();
                });
            },
            move |_, cx| {
                v_xf_r.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = 0.5;
                    cx.notify();
                });
            },
            None,
        );

        let deck_footer = h_flex()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .bg(panel_header_gradient(p))
            .border_t_1()
            .border_color(to_gpui_rgb(p.panel_seam()))
            .px(px(6.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        compact_btn(
                            "deck-0",
                            s.starter_deck_name,
                            if arena.active_deck == 0 { p.control_bg() } else { p.panel_bg() },
                            if arena.active_deck == 0 { p.silver_primary() } else { p.steel_secondary() },
                            if arena.active_deck == 0 { p.primary } else { p.hairline() },
                            2.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.active_deck = 0;
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_btn(
                            "deck-1",
                            s.deck_2_name,
                            if arena.active_deck == 1 { p.control_bg() } else { p.panel_bg() },
                            if arena.active_deck == 1 { p.silver_primary() } else { p.steel_secondary() },
                            if arena.active_deck == 1 { p.primary } else { p.hairline() },
                            2.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.active_deck = 1;
                            cx.notify();
                        })),
                    )
                    .child(micro_badge(
                        s.midi_bank_badge,
                        p.well_bg(),
                        p.steel_secondary(),
                        Some(p.hairline()),
                        2.0,
                    )),
            )
            .child(div().w(px(330.0)).child(xf_slider));

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .child(matrix_header)
            .child(layer_rows)
            .child(deck_footer)
    }

    // -------------------------------------------------------------------------
    // 4. UNIFIED MULTI-PROTOCOL SHOW SYNC & DJ BOOTH STRIP (PRO DJ LINK / STAGELINQ / LINK / SMPTE)
    // -------------------------------------------------------------------------
    fn render_show_sync_booth_strip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let booth = &arena.pro_link;
        let active_proto = booth.active_protocol;

        let protos: [(ShowSyncProtocol, &str); 4] = [
            (ShowSyncProtocol::ProDjLink, s.sync_proto_names[0]),
            (ShowSyncProtocol::StageLinQ, s.sync_proto_names[1]),
            (ShowSyncProtocol::AbletonLink, s.sync_proto_names[2]),
            (ShowSyncProtocol::SmpteLtc, s.sync_proto_names[3]),
        ];

        let mut proto_tabs = h_flex().items_center().gap(px(2.5));
        for (proto, label) in protos {
            let active = active_proto == proto;
            proto_tabs = proto_tabs.child(
                div()
                    .id(SharedString::from(format!("sync-tab-{label}")))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(to_gpui_rgb(if active { p.control_bg() } else { p.well_bg() }))
                    .border_1()
                    .border_color(to_gpui_rgb(if active { p.preview } else { p.hairline() }))
                    .rounded(px(2.0))
                    .px(px(7.0))
                    .py(px(1.5))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(if active {
                        p.silver_primary()
                    } else {
                        p.steel_secondary()
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.pro_link.active_protocol = proto;
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        // Phrase 1..4 subtle monochrome step indicators
        let cur_beat = booth.decks[0].beat_in_bar.saturating_sub(1) as usize % 4;
        let mut phrase_dots = h_flex().items_center().gap(px(2.0));
        for b in 0..4usize {
            let lit = b == cur_beat;
            phrase_dots = phrase_dots.child(
                div()
                    .px(px(4.5))
                    .py(px(0.5))
                    .rounded(px(1.5))
                    .bg(to_gpui_rgb(if lit { p.control_bg() } else { p.well_bg() }))
                    .border_1()
                    .border_color(to_gpui_rgb(if lit {
                        if b == 0 { p.primary } else { p.silver_primary() }
                    } else {
                        p.hairline()
                    }))
                    .text_size(px(8.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(if lit {
                        p.silver_primary()
                    } else {
                        p.steel_tertiary()
                    }))
                    .child(SharedString::from(format!("{}", b + 1))),
            );
        }

        let smpte_tc = format_smpte(booth.smpte_frames_total, booth.smpte_fps);

        let header = h_flex()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .bg(panel_header_gradient(p))
            .border_b_1()
            .border_color(to_gpui_rgb(p.panel_seam()))
            .px(px(7.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon_svg("icons/radio.svg", px(11.0), p.steel_secondary()))
                    .child(proto_tabs)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(icon_svg("icons/link.svg", px(10.0), p.steel_tertiary()))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(SharedString::from(format!(
                                        "Pro DJ Link · StageLinQ · Link {}P · SMPTE {}",
                                        booth.link_peers, smpte_tc
                                    ))),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(8.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.steel_tertiary()))
                            .child(s.prolink_phrase_label),
                    )
                    .child(phrase_dots)
                    .child(
                        div()
                            .id("booth-sync-bpm")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if booth.lock_to_master_bpm { p.control_bg() } else { p.well_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if booth.lock_to_master_bpm { p.preview } else { p.hairline() }))
                            .rounded(px(2.0))
                            .px(px(6.0))
                            .py(px(1.5))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.pro_link.lock_to_master_bpm =
                                    !this.workspace.arena.pro_link.lock_to_master_bpm;
                                this.workspace.arena.bpm = this.workspace.arena.pro_link.decks[0].bpm;
                                cx.notify();
                            }))
                            .child(led_dot(booth.lock_to_master_bpm, p.preview, p))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if booth.lock_to_master_bpm {
                                        p.silver_primary()
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.prolink_sync_btn),
                            ),
                    )
                    .child(
                        div()
                            .id("booth-autotrig")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if booth.auto_trigger_on_track { p.control_bg() } else { p.well_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if booth.auto_trigger_on_track { p.primary } else { p.hairline() }))
                            .rounded(px(2.0))
                            .px(px(6.0))
                            .py(px(1.5))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.pro_link.auto_trigger_on_track =
                                    !this.workspace.arena.pro_link.auto_trigger_on_track;
                                cx.notify();
                            }))
                            .child(led_dot(booth.auto_trigger_on_track, p.primary, p))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if booth.auto_trigger_on_track {
                                        p.silver_primary()
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.prolink_auto_trig),
                            ),
                    ),
            );

        // Structured 2-Row CDJ Deck Card + High-Definition 1.3px Waveform
        let deck_card = |deck: &DjDeckStatus, is_stagelinq: bool| {
            let name = if is_stagelinq {
                format!("SC6000-{}", deck.deck_id)
            } else {
                deck.player_name.to_string()
            };
            let meta_row = format!(
                "{:.2} BPM · {:+.1}% · {} · BAR {}.{} · {} / -{}",
                deck.bpm,
                deck.pitch_pct,
                deck.key_camelot,
                deck.bar_num,
                deck.beat_in_bar,
                format_mm_ss(deck.elapsed_sec),
                format_mm_ss(deck.remaining_sec),
            );

            v_flex()
                .flex_1()
                .h_full()
                .bg(to_gpui_rgb(p.panel_bg()))
                .border_1()
                .border_color(to_gpui_rgb(if deck.on_air {
                    p.destructive
                } else {
                    p.hairline()
                }))
                .rounded(px(2.5))
                .px(px(7.0))
                .py(px(3.5))
                .gap(px(2.5))
                // Row 1: Deck ID + ● ON-AIR / MASTER / PREVIEW + Track Title & Artist
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(p.steel_secondary()))
                                        .child(name),
                                )
                                .when(deck.on_air, |this| {
                                    this.child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(3.5))
                                            .bg(to_gpui_rgb(p.well_bg()))
                                            .border_1()
                                            .border_color(to_gpui_rgb(p.destructive))
                                            .rounded(px(2.0))
                                            .px(px(4.5))
                                            .py(px(0.5))
                                            .child(led_dot(true, p.destructive, p))
                                            .child(
                                                div()
                                                    .text_size(px(8.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                                    .child(s.prolink_on_air_badge),
                                            ),
                                    )
                                })
                                .when(deck.is_master, |this| {
                                    this.child(micro_badge(
                                        s.prolink_master_badge,
                                        p.control_bg(),
                                        p.steel_secondary(),
                                        Some(p.hairline()),
                                        1.5,
                                    ))
                                })
                                .when(!deck.on_air, |this| {
                                    this.child(
                                        h_flex()
                                            .items_center()
                                            .gap(px(3.5))
                                            .bg(to_gpui_rgb(p.well_bg()))
                                            .border_1()
                                            .border_color(to_gpui_rgb(p.preview))
                                            .rounded(px(2.0))
                                            .px(px(4.5))
                                            .py(px(0.5))
                                            .child(led_dot(true, p.preview, p))
                                            .child(
                                                div()
                                                    .text_size(px(8.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(to_gpui_rgb(p.preview))
                                                    .child(s.prolink_cue_badge),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgb(p.silver_primary()))
                                        .truncate()
                                        .child(SharedString::from(format!(
                                            "{} — {}",
                                            deck.track_title, deck.artist
                                        ))),
                                ),
                        )
                        // Row 2 right-aligned crisp tabular telemetry (or clean second sub-row)
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(9.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(to_gpui_rgb(p.steel_secondary()))
                                .child(meta_row),
                        ),
                )
                .child(
                    cdj_waveform_canvas(deck, arena.beat_phase, p)
                        .w_full()
                        .flex_1()
                        .min_h(px(32.0)),
                )
        };

        let body: AnyElement = match active_proto {
            ShowSyncProtocol::ProDjLink | ShowSyncProtocol::StageLinQ => {
                let is_slq = active_proto == ShowSyncProtocol::StageLinQ;
                let mixer_label = if is_slq { "X1850 CH1–4" } else { "DJM-A9 CH1–4" };
                let ch_levels = [0.92_f32, 0.22, 0.10, 0.08];
                let mut mixer_bars = h_flex().w_full().h(px(38.0)).items_end().gap(px(3.0)).pt(px(2.0));
                for (i, lvl) in ch_levels.into_iter().enumerate() {
                    mixer_bars = mixer_bars.child(
                        v_flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .gap(px(1.5))
                            .child(
                                div()
                                    .w_full()
                                    .h(px(26.0))
                                    .bg(to_gpui_rgb(p.well_bg()))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.hairline()))
                                    .rounded(px(1.5))
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .justify_end()
                                    .child(
                                        div()
                                            .w_full()
                                            .h(gpui::relative(lvl))
                                            .bg(to_gpui_rgb(if i == 0 {
                                                p.destructive
                                            } else {
                                                p.steel_secondary()
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(8.0))
                                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                                    .child(SharedString::from(format!("{}", i + 1))),
                            ),
                    );
                }

                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.0))
                    .p(px(4.0))
                    .child(deck_card(&booth.decks[0], is_slq))
                    .child(deck_card(&booth.decks[1], is_slq))
                    .child(
                        v_flex()
                            .w(px(240.0))
                            .h_full()
                            .flex_shrink_0()
                            .bg(to_gpui_rgb(p.panel_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(4.0))
                            .gap(px(3.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.silver_primary()))
                                            .child(if is_slq {
                                                "SC6000-3/4 · UDP:51337"
                                            } else {
                                                "CDJ-3/4 · UDP:50001"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .text_color(to_gpui_rgb(p.steel_secondary()))
                                            .child(mixer_label),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_1()
                                    .gap(px(5.0))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(9.0))
                                                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                                                    .child("D3 STANDBY · USB-A"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(9.0))
                                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                                    .child("D4 LINKED · 128.0"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(8.5))
                                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                                    .child("SYNC · C1 ARMED"),
                                            ),
                                    )
                                    .child(div().w(px(76.0)).h_full().child(mixer_bars)),
                            ),
                    )
                    .into_any_element()
            }
            ShowSyncProtocol::AbletonLink => h_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .child(
                    v_flex()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.silver_primary()))
                                .child(s.link_banner_title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.steel_secondary()))
                                .child(s.link_peers_label),
                        ),
                )
                .child(cdj_waveform_canvas(&booth.decks[0], arena.beat_phase, p).w(px(620.0)).h(px(54.0)))
                .into_any_element(),
            ShowSyncProtocol::SmpteLtc => h_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .child(
                    v_flex()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.silver_primary()))
                                .child(SharedString::from(format!("TC  {smpte_tc}"))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.steel_secondary()))
                                .child(s.smpte_lock_label),
                        ),
                )
                .child(cdj_waveform_canvas(&booth.decks[0], arena.beat_phase, p).w(px(620.0)).h(px(54.0)))
                .into_any_element(),
        };

        v_flex()
            .w_full()
            .h(px(102.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_y_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .child(header)
            .child(body)
    }

    // -------------------------------------------------------------------------
    // 5. BOTTOM DOCK COL 1: PGM & PVW MONITORS + 28-SEG STEREO VU
    // -------------------------------------------------------------------------
    fn render_monitors_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let fft_l = (0.35 + 0.55 * (arena.beat_phase * std::f32::consts::TAU).cos().abs())
            * arena.layer_strips[0].audio_level.max(0.25);
        let fft_r = (0.30 + 0.58 * (self.elapsed_sec * 4.2).sin().abs())
            * arena.layer_strips[2].audio_level.max(0.25);

        let prog_box = div()
            .relative()
            .flex_1()
            .h_full()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(if arena.blackout {
                p.destructive
            } else {
                p.hairline()
            }))
            .rounded(px(2.5))
            .overflow_hidden()
            // 2px Broadcast Crimson top tally bar on PROGRAM
            .child(div().w_full().h(px(2.0)).bg(to_gpui_rgb(p.destructive)))
            .when_some(self.gpu.program_image.clone(), |this, img_arc| {
                this.child(
                    img(ImageSource::Render(img_arc))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            })
            .when(arena.blackout, |this| {
                this.child(div().absolute().top(px(6.0)).left(px(5.0)).child(micro_badge(
                    s.blackout_active,
                    p.destructive,
                    p.destructive_foreground,
                    None,
                    2.0,
                )))
            })
            .when(arena.show_test_card, |this| {
                this.child(div().absolute().top(px(6.0)).right(px(5.0)).child(micro_badge(
                    s.test_card_badge,
                    p.preview,
                    p.preview_foreground,
                    None,
                    2.0,
                )))
            });

        let pvw_box = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(2.5))
            .overflow_hidden()
            // 2px Muted Steel Blue top tally bar on PREVIEW
            .child(div().w_full().h(px(2.0)).bg(to_gpui_rgb(p.preview)))
            .when_some(self.gpu.preview_image.clone(), |this, img_arc| {
                this.child(
                    img(ImageSource::Render(img_arc))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            });

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.panel_bg()))
            .child(panel_header_bar(
                Some("icons/monitor.svg"),
                s.output_monitor,
                Some(
                    h_flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(led_dot(!arena.blackout, p.destructive, p))
                        .child(
                            div()
                                .text_size(px(9.0))
                                .text_color(to_gpui_rgb(p.steel_secondary()))
                                .child("1920×1080 60fps"),
                        )
                        .child(micro_badge(
                            s.armed_badge,
                            p.well_bg(),
                            p.steel_secondary(),
                            Some(p.hairline()),
                            2.0,
                        ))
                        .into_any_element(),
                ),
                p,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(5.0))
                    .gap(px(5.0))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .gap(px(4.0))
                            .child(prog_box)
                            .child(stereo_vu_canvas(fft_l, fft_r, p).w(px(24.0)).h_full()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .child(led_dot(true, p.preview, p))
                                    .child(icon_svg("icons/eye.svg", px(11.0), p.steel_secondary()))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.silver_primary()))
                                            .child(s.preview_monitor),
                                    ),
                            )
                            .child(
                                hardware_keycap(
                                    "pvw-take-btn",
                                    if arena.take_active { "TAKE..." } else { s.trigger_btn },
                                    Some("icons/play.svg"),
                                    p.primary,
                                    true,
                                    p,
                                )
                                .h(px(22.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.start_take_transition();
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(pvw_box),
            )
    }

    // -------------------------------------------------------------------------
    // SHARED: 8-KNOB ROTARY DASHBOARD (D1..D8 MACHINED ENCODERS)
    // -------------------------------------------------------------------------
    fn render_knob_dashboard(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();
        let fft_mod = (0.5 + 0.5 * (arena.beat_phase * std::f32::consts::TAU).sin()).clamp(0.0, 1.0);

        let mut row1 = h_flex().w_full().flex_1().min_h_0().gap(px(3.5));
        let mut row2 = h_flex().w_full().flex_1().min_h_0().gap(px(3.5));
        for idx in 0..8usize {
            let k = &arena.knobs[idx];
            let v_chg = view.clone();
            let v_rst = view.clone();
            let def_v = k.default_value;
            // Strict 3-color semantic budget: warm terracotta for direct dials, muted steel blue if modulated
            let accent = if k.mod_source != ModSource::None && k.value > 0.01 {
                p.preview
            } else {
                p.primary
            };
            let knob = rotary_knob_widget(
                RotaryKnobSpec {
                    elem_id: if compact { "oa" } else { "au" },
                    idx,
                    label: s.knob_names[idx].into(),
                    cc_tag: k.cc_label.into(),
                    value: k.value,
                    mod_source: k.mod_source,
                    mod_level: fft_mod,
                    accent,
                    show_midi_badge: arena.show_midi_map,
                },
                p,
                move |val, _, cx| {
                    v_chg.update(cx, |this, cx| {
                        this.workspace.arena.knobs[idx].value = val;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_rst.update(cx, |this, cx| {
                        this.workspace.arena.knobs[idx].value = def_v;
                        cx.notify();
                    });
                },
            )
            .flex_1()
            .h_full();

            if idx < 4 {
                row1 = row1.child(knob);
            } else {
                row2 = row2.child(knob);
            }
        }

        v_flex()
            .w_full()
            .gap(px(3.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon_svg("icons/sliders.svg", px(10.5), p.steel_tertiary()))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.steel_secondary()))
                            .child(s.knobs_title),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .h(px(if compact { 126.0 } else { 108.0 }))
                    .gap(px(3.5))
                    .child(row1)
                    .child(row2),
            )
    }

    // -------------------------------------------------------------------------
    // 6. BOTTOM DOCK COL 2: INSPECTOR + 8-KNOB DASHBOARD + WGSL FX STACK
    // -------------------------------------------------------------------------
    fn render_inspector_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let tab_idx = match arena.inspector_tab {
            ArenaInspectorTab::Layer => 0,
            ArenaInspectorTab::Composition => 1,
            ArenaInspectorTab::NodeGraph => 2,
        };

        let v_tab = view.clone();
        let tab_bar = TabBar::new("insp-tabs")
            .underline()
            .xsmall()
            .selected_index(tab_idx)
            .on_click(move |ix, _, cx| {
                v_tab.update(cx, |this, cx| {
                    this.workspace.arena.inspector_tab = match *ix {
                        0 => ArenaInspectorTab::Layer,
                        1 => ArenaInspectorTab::Composition,
                        _ => ArenaInspectorTab::NodeGraph,
                    };
                    cx.notify();
                });
            })
            .child(Tab::new().label(s.tab_layer))
            .child(Tab::new().label(s.tab_composition))
            .child(Tab::new().label(s.tab_node_graph));

        let body: AnyElement = match arena.inspector_tab {
            ArenaInspectorTab::Layer => {
                let layer_idx = arena.selected_layer.min(4);
                let strip = &arena.layer_strips[layer_idx];
                let layer_op = self
                    .workspace
                    .clip_matrix
                    .layer_opacity
                    .get(layer_idx)
                    .copied()
                    .unwrap_or(1.0);
                let fft_mod = (0.5 + 0.5 * (arena.beat_phase * std::f32::consts::TAU).sin()).clamp(0.0, 1.0);

                let v1 = view.clone();
                let v1r = view.clone();
                let v1m = view.clone();
                let sl_op = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "insp-l-op",
                        drag_id: ParamDragId::LayerOpacity(layer_idx),
                        label: s.opacity_label.into(),
                        value_text: SharedString::from(format!("{:.0}%", layer_op * 100.0)),
                        norm: layer_op,
                        fill_color: p.primary,
                        danger_mode: false,
                        bipolar: false,
                        mod_source: strip.mod_opacity,
                        mod_level: fft_mod,
                        track_height_px: 13.0,
                        label_width_px: 58.0,
                        value_width_px: 38.0,
                        show_mod_badge: true,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v1.update(cx, |this, cx| {
                            let _ = this.workspace.clip_matrix.set_layer_opacity(layer_idx as u16, val);
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v1r.update(cx, |this, cx| {
                            let _ = this.workspace.clip_matrix.set_layer_opacity(layer_idx as u16, 1.0);
                            cx.notify();
                        });
                    },
                    Some(Box::new(move |_, cx| {
                        v1m.update(cx, |this, cx| {
                            let m = &mut this.workspace.arena.layer_strips[layer_idx].mod_opacity;
                            *m = m.cycle();
                            cx.notify();
                        });
                    })),
                );

                let v2 = view.clone();
                let v2r = view.clone();
                let sl_px = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "insp-l-px",
                        drag_id: ParamDragId::LayerPosX(layer_idx),
                        label: s.position_x_label.into(),
                        value_text: SharedString::from(format!("{:+.2}", strip.pos_x)),
                        norm: (strip.pos_x + 0.5).clamp(0.0, 1.0),
                        fill_color: p.preview,
                        danger_mode: false,
                        bipolar: true,
                        mod_source: ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 13.0,
                        label_width_px: 58.0,
                        value_width_px: 38.0,
                        show_mod_badge: false,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v2.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].pos_x = val - 0.5;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v2r.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].pos_x = 0.0;
                            cx.notify();
                        });
                    },
                    None,
                );

                let v3 = view.clone();
                let v3r = view.clone();
                let v3m = view.clone();
                let sl_sc = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "insp-l-sc",
                        drag_id: ParamDragId::LayerScale(layer_idx),
                        label: s.scale_label.into(),
                        value_text: SharedString::from(format!("{:.2}×", strip.scale)),
                        norm: ((strip.scale - 0.25) / 2.25).clamp(0.0, 1.0),
                        fill_color: p.preview,
                        danger_mode: false,
                        bipolar: false,
                        mod_source: strip.mod_scale,
                        mod_level: fft_mod,
                        track_height_px: 13.0,
                        label_width_px: 58.0,
                        value_width_px: 38.0,
                        show_mod_badge: true,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v3.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].scale = 0.25 + val * 2.25;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v3r.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].scale = 1.0;
                            cx.notify();
                        });
                    },
                    Some(Box::new(move |_, cx| {
                        v3m.update(cx, |this, cx| {
                            let m = &mut this.workspace.arena.layer_strips[layer_idx].mod_scale;
                            *m = m.cycle();
                            cx.notify();
                        });
                    })),
                );

                let v4 = view.clone();
                let v4r = view.clone();
                let v4m = view.clone();
                let sl_rot = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "insp-l-rot",
                        drag_id: ParamDragId::LayerRotZ(layer_idx),
                        label: s.rotation_z_label.into(),
                        value_text: SharedString::from(format!("{:+.0}°", strip.rotation_deg)),
                        norm: ((strip.rotation_deg + 180.0) / 360.0).clamp(0.0, 1.0),
                        fill_color: p.preview,
                        danger_mode: false,
                        bipolar: true,
                        mod_source: strip.mod_rotation,
                        mod_level: fft_mod,
                        track_height_px: 13.0,
                        label_width_px: 58.0,
                        value_width_px: 38.0,
                        show_mod_badge: true,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v4.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].rotation_deg =
                                (val - 0.5) * 360.0;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v4r.update(cx, |this, cx| {
                            this.workspace.arena.layer_strips[layer_idx].rotation_deg = 0.0;
                            cx.notify();
                        });
                    },
                    Some(Box::new(move |_, cx| {
                        v4m.update(cx, |this, cx| {
                            let m = &mut this.workspace.arena.layer_strips[layer_idx].mod_rotation;
                            *m = m.cycle();
                            cx.notify();
                        });
                    })),
                );

                let mut fx_list = v_flex().w_full().gap(px(2.5));
                for (fx_idx, fx) in arena.effects_stack.iter().enumerate() {
                    let active = !fx.bypassed;
                    let fx_title = match fx.kind_id {
                        0 => s.fx_chroma_grade,
                        1 => s.fx_rgb_shift,
                        4 => s.fx_stage_bloom,
                        2 => s.fx_vignette,
                        _ => fx.name,
                    };

                    let vf_mix = view.clone();
                    let vf_mix_r = view.clone();
                    let mix_slider = recessed_slider(
                        RecessedSliderSpec {
                            elem_id: &format!("fx-mix-{fx_idx}"),
                            drag_id: ParamDragId::EffectOpacity(fx_idx),
                            label: s.fx_opacity_label.into(),
                            value_text: SharedString::from(format!("{:.0}%", fx.opacity * 100.0)),
                            norm: fx.opacity,
                            fill_color: if active { p.primary } else { p.hairline() },
                            danger_mode: false,
                            bipolar: false,
                            mod_source: fx.mod_source,
                            mod_level: fft_mod,
                            track_height_px: 13.0,
                            label_width_px: 44.0,
                            value_width_px: 34.0,
                            show_mod_badge: false,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            vf_mix.update(cx, |this, cx| {
                                if let Some(slot) = this.workspace.arena.effects_stack.get_mut(fx_idx) {
                                    slot.opacity = val;
                                }
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            vf_mix_r.update(cx, |this, cx| {
                                if let Some(slot) = this.workspace.arena.effects_stack.get_mut(fx_idx) {
                                    slot.opacity = 0.85;
                                }
                                cx.notify();
                            });
                        },
                        None,
                    );

                    let mut card = v_flex()
                        .w_full()
                        .bg(to_gpui_rgb(p.well_bg()))
                        .border_1()
                        .border_color(to_gpui_rgb(p.hairline()))
                        .rounded(px(2.0))
                        .px(px(5.0))
                        .py(px(2.5))
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .child(
                                    h_flex()
                                        .id(SharedString::from(format!("fx-exp-{fx_idx}")))
                                        .items_center()
                                        .gap(px(4.0))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(slot) =
                                                this.workspace.arena.effects_stack.get_mut(fx_idx)
                                            {
                                                slot.expanded = !slot.expanded;
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon_svg(
                                            if fx.expanded {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            },
                                            px(10.0),
                                            p.steel_secondary(),
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_gpui_rgb(if active {
                                                    p.foreground
                                                } else {
                                                    p.muted_foreground
                                                }))
                                                .child(fx_title),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .text_size(px(9.0))
                                                .text_color(to_gpui_rgb(p.muted_foreground))
                                                .child(fx.param_summary),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("fx-tog-{fx_idx}")))
                                                .p(px(2.5))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(slot) =
                                                        this.workspace.arena.effects_stack.get_mut(fx_idx)
                                                    {
                                                        slot.bypassed = !slot.bypassed;
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(led_dot(active, p.primary, p)),
                                        ),
                                ),
                        );

                    if fx.expanded {
                        card = card.child(mix_slider);
                    }
                    fx_list = fx_list.child(card);
                }

                v_flex()
                    .id("insp-layer-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.0))
                    .overflow_y_scrollbar()
                    .child(self.render_knob_dashboard(false, cx))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.video_transform),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.preview))
                                    .child(ui_layer_name(layer_idx, s)),
                            ),
                    )
                    .child(sl_op)
                    .child(sl_sc)
                    .child(sl_px)
                    .child(sl_rot)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(s.effects_stack_title),
                            )
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                                    .child(SharedString::from(format!(
                                        "{} FX",
                                        arena.effects_stack.len()
                                    ))),
                            ),
                    )
                    .child(fx_list)
                    .into_any_element()
            }
            ArenaInspectorTab::Composition => {
                let v_m = view.clone();
                let v_mr = view.clone();
                let sl_master = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "comp-tab-m",
                        drag_id: ParamDragId::MasterOpacity,
                        label: s.comp_master_opacity.into(),
                        value_text: SharedString::from(format!("{:.0}%", arena.master_opacity * 100.0)),
                        norm: arena.master_opacity,
                        fill_color: p.primary,
                        danger_mode: arena.master_opacity < 0.995,
                        bipolar: false,
                        mod_source: ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 16.0,
                        label_width_px: 110.0,
                        value_width_px: 44.0,
                        show_mod_badge: false,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v_m.update(cx, |this, cx| {
                            this.workspace.arena.master_opacity = val;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v_mr.update(cx, |this, cx| {
                            this.workspace.arena.master_opacity = 1.0;
                            cx.notify();
                        });
                    },
                    None,
                );

                let snap = self.telemetry.latest();
                v_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.comp_master_canvas),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child("3840 × 2160 @ 60Hz"),
                            ),
                    )
                    .child(sl_master)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.comp_vram_budget),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                    .child(SharedString::from(format!(
                                        "{} / {} MB",
                                        snap.vram_used_mb, snap.vram_limit_mb
                                    ))),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .child(micro_badge(
                                s.comp_failsafe_pill,
                                p.well_bg(),
                                p.steel_secondary(),
                                Some(p.hairline()),
                                2.0,
                            ))
                            .child(micro_badge(
                                s.comp_preflight_pill,
                                p.well_bg(),
                                p.silver_primary(),
                                Some(p.hairline()),
                                2.0,
                            )),
                    )
                    .into_any_element()
            }
            ArenaInspectorTab::NodeGraph => {
                let mut node_chips = h_flex().w_full().gap(px(4.0)).flex_wrap();
                for n in &self.workspace.node_graph.nodes {
                    let nid = n.id;
                    let sel = self.workspace.node_graph.selected_node == Some(nid);
                    node_chips = node_chips.child(
                        compact_btn(
                            format!("ng-sel-{nid}"),
                            n.title.clone(),
                            if sel { p.preview } else { p.well_bg() },
                            if sel { p.preview_foreground } else { p.secondary_foreground },
                            if sel { p.preview } else { p.hairline() },
                            2.0,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.node_graph.selected_node = Some(nid);
                            cx.notify();
                        })),
                    );
                }

                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(5.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                    .child(s.ng_pull_eval),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.steel_tertiary()))
                                    .child(s.ng_lazy_skipped),
                            ),
                    )
                    .child(
                        node_graph_canvas(&self.workspace.node_graph, arena.beat_phase, p)
                            .w_full()
                            .flex_1()
                            .min_h(px(140.0)),
                    )
                    .child(node_chips)
                    .into_any_element()
            }
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.panel_bg()))
            .p(px(5.0))
            .gap(px(4.0))
            .child(tab_bar)
            .child(body)
    }

    // -------------------------------------------------------------------------
    // 7. BOTTOM DOCK COL 3: CLIP TRANSPORT + WAVEFORM + TRIGGER PROPERTIES
    // -------------------------------------------------------------------------
    fn render_clip_transport_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let clip_title: SharedString = if let Some((l, c)) = arena.selected_clip {
            if let Some(slot) = self.workspace.clip_matrix.slot(l, c) {
                if let Some(fx) = slot.effect_clip {
                    fx_clip_title(fx, s).into()
                } else if let Some(sh) = slot.shader_kind {
                    shader_full_title(sh, s).into()
                } else {
                    format!("L{}-C{} ({})", l + 1, c + 1, s.no_clip_selected).into()
                }
            } else {
                s.no_clip_selected.into()
            }
        } else {
            s.no_clip_selected.into()
        };

        let cur_sec = arena.clip_playhead * 8.0;
        let timecode_str = format!("{:02}:{:05.2} / 00:08.00", 0, cur_sec);

        let transport_bar = h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap(px(4.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .id("tr-prev")
                            .p(px(4.0))
                            .rounded(px(2.0))
                            .bg(keycap_gradient(p))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_playhead = this.workspace.arena.clip_in_norm;
                                cx.notify();
                            }))
                            .child(icon_svg("icons/skip-back.svg", px(11.0), p.silver_primary())),
                    )
                    .child(
                        div()
                            .id("tr-rev")
                            .p(px(4.0))
                            .rounded(px(2.0))
                            .bg(keycap_gradient(p))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.clip_reverse {
                                p.preview
                            } else {
                                p.hairline()
                            }))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_reverse = !this.workspace.arena.clip_reverse;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/chevron-left.svg",
                                px(11.0),
                                if arena.clip_reverse { p.preview } else { p.silver_primary() },
                            )),
                    )
                    .child(
                        div()
                            .id("tr-play")
                            .px(px(7.0))
                            .py(px(4.0))
                            .rounded(px(2.0))
                            .bg(keycap_gradient(p))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.clip_playing {
                                p.primary
                            } else {
                                p.hairline()
                            }))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_playing = !this.workspace.arena.clip_playing;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                if arena.clip_playing {
                                    "icons/pause.svg"
                                } else {
                                    "icons/play.svg"
                                },
                                px(11.0),
                                if arena.clip_playing { p.primary } else { p.silver_primary() },
                            )),
                    )
                    .child(
                        div()
                            .id("tr-next")
                            .p(px(4.0))
                            .rounded(px(2.0))
                            .bg(keycap_gradient(p))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.clip_playhead = this.workspace.arena.clip_out_norm;
                                cx.notify();
                            }))
                            .child(icon_svg("icons/skip-forward.svg", px(11.0), p.silver_primary())),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.silver_primary()))
                    .child(timecode_str),
            );

        let mode_buttons = h_flex()
            .w_full()
            .gap(px(2.5))
            .child(
                compact_btn(
                    "pm-loop",
                    s.play_mode_loop,
                    if arena.clip_play_mode == ClipPlayMode::Loop { p.control_bg() } else { p.well_bg() },
                    if arena.clip_play_mode == ClipPlayMode::Loop {
                        p.silver_primary()
                    } else {
                        p.steel_secondary()
                    },
                    if arena.clip_play_mode == ClipPlayMode::Loop { p.preview } else { p.hairline() },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.clip_play_mode = ClipPlayMode::Loop;
                    this.workspace.arena.clip_playing = true;
                    cx.notify();
                })),
            )
            .child(
                compact_btn(
                    "pm-bounce",
                    s.play_mode_bounce,
                    if arena.clip_play_mode == ClipPlayMode::Bounce { p.control_bg() } else { p.well_bg() },
                    if arena.clip_play_mode == ClipPlayMode::Bounce {
                        p.silver_primary()
                    } else {
                        p.steel_secondary()
                    },
                    if arena.clip_play_mode == ClipPlayMode::Bounce { p.preview } else { p.hairline() },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.clip_play_mode = ClipPlayMode::Bounce;
                    this.workspace.arena.clip_playing = true;
                    cx.notify();
                })),
            )
            .child(
                compact_btn(
                    "pm-oneshot",
                    s.play_mode_oneshot,
                    if arena.clip_play_mode == ClipPlayMode::OneShot { p.control_bg() } else { p.well_bg() },
                    if arena.clip_play_mode == ClipPlayMode::OneShot {
                        p.silver_primary()
                    } else {
                        p.steel_secondary()
                    },
                    if arena.clip_play_mode == ClipPlayMode::OneShot { p.preview } else { p.hairline() },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.clip_play_mode = ClipPlayMode::OneShot;
                    this.workspace.arena.clip_playhead = this.workspace.arena.clip_in_norm;
                    this.workspace.arena.clip_playing = true;
                    cx.notify();
                })),
            )
            .child(
                compact_btn(
                    "pm-pause",
                    s.play_mode_pause,
                    if arena.clip_play_mode == ClipPlayMode::Pause || !arena.clip_playing {
                        p.control_bg()
                    } else {
                        p.well_bg()
                    },
                    if arena.clip_play_mode == ClipPlayMode::Pause || !arena.clip_playing {
                        p.primary
                    } else {
                        p.steel_secondary()
                    },
                    if arena.clip_play_mode == ClipPlayMode::Pause || !arena.clip_playing {
                        p.primary
                    } else {
                        p.hairline()
                    },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.clip_playing = !this.workspace.arena.clip_playing;
                    if !this.workspace.arena.clip_playing {
                        this.workspace.arena.clip_play_mode = ClipPlayMode::Pause;
                    } else if this.workspace.arena.clip_play_mode == ClipPlayMode::Pause {
                        this.workspace.arena.clip_play_mode = ClipPlayMode::Loop;
                    }
                    cx.notify();
                })),
            );

        let loopr_opts: [(u8, &str); 4] = [(1, "1/4"), (2, "1/2"), (3, "1"), (4, "2")];
        let mut loopr_row = h_flex().w_full().items_center().gap(px(2.5)).child(
            div()
                .w(px(52.0))
                .text_size(px(10.0))
                .text_color(to_gpui_rgb(p.steel_secondary()))
                .child(s.beat_loopr_label),
        );
        for (code, lbl) in loopr_opts {
            let active = arena.beat_loopr == Some(code);
            loopr_row = loopr_row.child(
                compact_btn(
                    format!("loopr-{code}"),
                    lbl,
                    if active { p.control_bg() } else { p.well_bg() },
                    if active { p.primary } else { p.steel_secondary() },
                    if active { p.primary } else { p.hairline() },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.beat_loopr = if this.workspace.arena.beat_loopr == Some(code) {
                        None
                    } else {
                        Some(code)
                    };
                    cx.notify();
                })),
            );
        }

        let mut cue_row = h_flex().w_full().items_center().gap(px(2.5)).child(
            div()
                .w(px(52.0))
                .text_size(px(10.0))
                .text_color(to_gpui_rgb(p.steel_secondary()))
                .child(s.cue_label),
        );
        for idx in 0..6usize {
            let cue_pos = arena.clip_cues[idx];
            let active = arena.active_cue as usize == idx + 1;
            cue_row = cue_row.child(
                compact_btn(
                    format!("cue-btn-{idx}"),
                    format!("{}", idx + 1),
                    if active {
                        p.control_bg()
                    } else if cue_pos.is_some() {
                        p.panel_header_bg()
                    } else {
                        p.well_bg()
                    },
                    if active {
                        p.primary
                    } else {
                        p.steel_secondary()
                    },
                    if active {
                        p.primary
                    } else if cue_pos.is_some() {
                        p.preview
                    } else {
                        p.hairline()
                    },
                    2.0,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace.arena.active_cue = (idx + 1) as u8;
                    if let Some(pos) = this.workspace.arena.clip_cues[idx] {
                        this.workspace.arena.clip_playhead = pos;
                    } else {
                        this.workspace.arena.clip_cues[idx] = Some(this.workspace.arena.clip_playhead);
                    }
                    cx.notify();
                })),
            );
        }

        let v_sp = view.clone();
        let v_spr = view.clone();
        let sl_speed = recessed_slider(
            RecessedSliderSpec {
                elem_id: "clip-speed",
                drag_id: ParamDragId::ClipSpeed,
                label: s.clip_speed_label.into(),
                value_text: SharedString::from(format!("{:.2}×", arena.clip_speed)),
                norm: ((arena.clip_speed - 0.25) / 3.75).clamp(0.0, 1.0),
                fill_color: p.preview,
                danger_mode: false,
                bipolar: false,
                mod_source: ModSource::None,
                mod_level: 0.0,
                track_height_px: 15.0,
                label_width_px: 52.0,
                value_width_px: 42.0,
                show_mod_badge: false,
            },
            p,
            s,
            move |val, _, cx| {
                v_sp.update(cx, |this, cx| {
                    this.workspace.arena.clip_speed = 0.25 + val * 3.75;
                    cx.notify();
                });
            },
            move |_, cx| {
                v_spr.update(cx, |this, cx| {
                    this.workspace.arena.clip_speed = 1.0;
                    cx.notify();
                });
            },
            None,
        );

        let v_in = view.clone();
        let v_inr = view.clone();
        let sl_in = recessed_slider(
            RecessedSliderSpec {
                elem_id: "clip-in",
                drag_id: ParamDragId::ClipIn,
                label: s.clip_in_label.into(),
                value_text: SharedString::from(format!("{:.0}%", arena.clip_in_norm * 100.0)),
                norm: arena.clip_in_norm,
                fill_color: p.steel_secondary(),
                danger_mode: false,
                bipolar: false,
                mod_source: ModSource::None,
                mod_level: 0.0,
                track_height_px: 14.0,
                label_width_px: 52.0,
                value_width_px: 42.0,
                show_mod_badge: false,
            },
            p,
            s,
            move |val, _, cx| {
                v_in.update(cx, |this, cx| {
                    let hi = this.workspace.arena.clip_out_norm;
                    this.workspace.arena.clip_in_norm = val.min(hi - 0.05).max(0.0);
                    cx.notify();
                });
            },
            move |_, cx| {
                v_inr.update(cx, |this, cx| {
                    this.workspace.arena.clip_in_norm = 0.0;
                    cx.notify();
                });
            },
            None,
        );

        let v_out = view.clone();
        let v_outr = view.clone();
        let sl_out = recessed_slider(
            RecessedSliderSpec {
                elem_id: "clip-out",
                drag_id: ParamDragId::ClipOut,
                label: s.clip_out_label.into(),
                value_text: SharedString::from(format!("{:.0}%", arena.clip_out_norm * 100.0)),
                norm: arena.clip_out_norm,
                fill_color: p.steel_secondary(),
                danger_mode: false,
                bipolar: false,
                mod_source: ModSource::None,
                mod_level: 0.0,
                track_height_px: 14.0,
                label_width_px: 52.0,
                value_width_px: 42.0,
                show_mod_badge: false,
            },
            p,
            s,
            move |val, _, cx| {
                v_out.update(cx, |this, cx| {
                    let lo = this.workspace.arena.clip_in_norm;
                    this.workspace.arena.clip_out_norm = val.max(lo + 0.05).min(1.0);
                    cx.notify();
                });
            },
            move |_, cx| {
                v_outr.update(cx, |this, cx| {
                    this.workspace.arena.clip_out_norm = 1.0;
                    cx.notify();
                });
            },
            None,
        );

        let trig_props = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .rounded(px(2.0))
            .px(px(6.0))
            .py(px(4.0))
            .gap(px(3.5))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.trig_props_title),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(
                        compact_btn(
                            "trig-style-btn",
                            format!(
                                "{}: {}",
                                s.trig_style_label,
                                match arena.trigger_style {
                                    TriggerStyle::Normal => s.trig_style_normal,
                                    TriggerStyle::Piano => s.trig_style_piano,
                                }
                            ),
                            p.control_bg(),
                            p.secondary_foreground,
                            p.hairline(),
                            2.0,
                        )
                        .flex_1()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.trigger_style =
                                match this.workspace.arena.trigger_style {
                                    TriggerStyle::Normal => TriggerStyle::Piano,
                                    TriggerStyle::Piano => TriggerStyle::Normal,
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_btn(
                            "trig-snap-btn",
                            format!(
                                "{}: {}",
                                s.trig_snap_label,
                                match arena.beat_snap {
                                    BeatSnapMode::OneBeat => s.trig_snap_1beat,
                                    BeatSnapMode::OneBar => s.trig_snap_1bar,
                                }
                            ),
                            p.control_bg(),
                            p.silver_primary(),
                            p.hairline(),
                            2.0,
                        )
                        .flex_1()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.beat_snap = match this.workspace.arena.beat_snap {
                                BeatSnapMode::OneBeat => BeatSnapMode::OneBar,
                                BeatSnapMode::OneBar => BeatSnapMode::OneBeat,
                            };
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_btn(
                            "trig-auto-btn",
                            format!(
                                "{}: {}",
                                s.trig_auto_label,
                                match arena.autopilot {
                                    AutopilotMode::Off => s.trig_auto_off,
                                    AutopilotMode::Next => s.trig_auto_next,
                                }
                            ),
                            if arena.autopilot == AutopilotMode::Next {
                                p.control_bg()
                            } else {
                                p.well_bg()
                            },
                            if arena.autopilot == AutopilotMode::Next {
                                p.primary
                            } else {
                                p.steel_secondary()
                            },
                            if arena.autopilot == AutopilotMode::Next {
                                p.primary
                            } else {
                                p.hairline()
                            },
                            2.0,
                        )
                        .flex_1()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.autopilot = match this.workspace.arena.autopilot {
                                AutopilotMode::Off => AutopilotMode::Next,
                                AutopilotMode::Next => AutopilotMode::Off,
                            };
                            cx.notify();
                        })),
                    ),
            );

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.panel_bg()))
            .p(px(5.0))
            .justify_between()
            .gap(px(4.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(clip_title),
                    )
                    .child(micro_badge(
                        s.bpm_sync_pill,
                        p.well_bg(),
                        p.steel_secondary(),
                        Some(p.hairline()),
                        1.5,
                    )),
            )
            .child(clip_timeline_canvas(arena, p).w_full().h(px(44.0)))
            .child(transport_bar)
            .child(mode_buttons)
            .child(cue_row)
            .child(loopr_row)
            .child(sl_speed)
            .child(sl_in)
            .child(sl_out)
            .child(trig_props)
    }

    // -------------------------------------------------------------------------
    // 8. BOTTOM DOCK COL 4: CATEGORIZED BROWSER + USER MIDI MAP + ADV OUTPUT
    // -------------------------------------------------------------------------
    fn render_browser_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let tab_idx = match arena.browser_tab {
            ArenaBrowserTab::Effects => 0,
            ArenaBrowserTab::Sources => 1,
            ArenaBrowserTab::MidiMap => 2,
            ArenaBrowserTab::Outputs => 3,
        };

        let v_tab = view.clone();
        let tab_bar = TabBar::new("browser-tabs")
            .underline()
            .xsmall()
            .selected_index(tab_idx)
            .on_click(move |ix, _, cx| {
                v_tab.update(cx, |this, cx| {
                    this.workspace.arena.browser_tab = match *ix {
                        0 => ArenaBrowserTab::Effects,
                        1 => ArenaBrowserTab::Sources,
                        2 => ArenaBrowserTab::MidiMap,
                        _ => ArenaBrowserTab::Outputs,
                    };
                    cx.notify();
                });
            })
            .child(Tab::new().label(s.tab_effects))
            .child(Tab::new().label(s.tab_sources))
            .child(Tab::new().label(s.tab_midi_map))
            .child(Tab::new().label(s.tab_outputs));

        let query = self.search_input.read(cx).value().to_ascii_lowercase();

        let body: AnyElement = match arena.browser_tab {
            ArenaBrowserTab::Outputs => {
                let slice = self.workspace.slices.first().copied().unwrap_or(crate::workspace::OutputSlice {
                    id: 0,
                    offset_x_px: 0.0,
                    offset_y_px: 0.0,
                    width_px: 3840.0,
                    height_px: 2160.0,
                });
                let v_eb = view.clone();
                let v_ebr = view.clone();
                let sl_blend = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "adv-edge-blend",
                        drag_id: ParamDragId::EdgeBlend,
                        label: s.adv_edge_blend.into(),
                        value_text: SharedString::from(format!("{:.0}%", arena.edge_blend_pct * 100.0)),
                        norm: (arena.edge_blend_pct / 0.45).clamp(0.0, 1.0),
                        fill_color: p.preview,
                        danger_mode: false,
                        bipolar: false,
                        mod_source: ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 14.0,
                        label_width_px: 64.0,
                        value_width_px: 38.0,
                        show_mod_badge: false,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v_eb.update(cx, |this, cx| {
                            this.workspace.arena.edge_blend_pct = val * 0.45;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v_ebr.update(cx, |this, cx| {
                            this.workspace.arena.edge_blend_pct = 0.18;
                            cx.notify();
                        });
                    },
                    None,
                );

                let v_ox = view.clone();
                let v_oxr = view.clone();
                let sl_ox = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "adv-offset-x",
                        drag_id: ParamDragId::SliceOffsetX,
                        label: s.adv_slice_offset_x.into(),
                        value_text: SharedString::from(format!("{:+.1}px", slice.offset_x_px)),
                        norm: ((slice.offset_x_px + 80.0) / 160.0).clamp(0.0, 1.0),
                        fill_color: p.primary,
                        danger_mode: false,
                        bipolar: true,
                        mod_source: ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 14.0,
                        label_width_px: 64.0,
                        value_width_px: 44.0,
                        show_mod_badge: false,
                    },
                    p,
                    s,
                    move |val, _, cx| {
                        v_ox.update(cx, |this, cx| {
                            if let Some(sl) = this.workspace.slices.first_mut() {
                                sl.offset_x_px = (val - 0.5) * 160.0;
                            }
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        v_oxr.update(cx, |this, cx| {
                            if let Some(sl) = this.workspace.slices.first_mut() {
                                sl.offset_x_px = 0.0;
                            }
                            cx.notify();
                        });
                    },
                    None,
                );

                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(s.adv_output_title),
                            )
                            .child(
                                compact_btn(
                                    "adv-reset-warp",
                                    s.menu_new_slice,
                                    p.well_bg(),
                                    p.secondary_foreground,
                                    p.hairline(),
                                    2.0,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.reset_slice_warp();
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(slice_mapping_canvas(slice, arena, p).w_full().flex_1().min_h(px(110.0)))
                    .child(sl_blend)
                    .child(sl_ox)
                    .into_any_element()
            }
            ArenaBrowserTab::MidiMap => {
                let mut rows = v_flex()
                    .id("midi-map-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(3.0))
                    .overflow_y_scrollbar();
                for (idx, entry) in arena.midi_mappings.iter().enumerate() {
                    let is_learning = arena
                        .midi_learn_armed
                        .as_deref()
                        .map(|t| t == entry.target)
                        .unwrap_or(false);
                    rows = rows.child(
                        h_flex()
                            .w_full()
                            .bg(to_gpui_rgb(p.well_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(if is_learning {
                                p.primary
                            } else {
                                p.hairline()
                            }))
                            .rounded(px(2.0))
                            .px(px(5.0))
                            .py(px(3.5))
                            .justify_between()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .truncate()
                                            .child(entry.target),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.0))
                                            .text_color(to_gpui_rgb(p.muted_foreground))
                                            .child(SharedString::from(format!(
                                                "{} · {} · {}",
                                                entry.binding, entry.mode, entry.range
                                            ))),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(3.0))
                                    .child(
                                        compact_btn(
                                            format!("midi-lrn-{idx}"),
                                            s.midi_learn_btn,
                                            if is_learning { p.control_bg() } else { p.panel_bg() },
                                            if is_learning {
                                                p.primary
                                            } else {
                                                p.silver_primary()
                                            },
                                            if is_learning { p.primary } else { p.hairline() },
                                            2.0,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let tgt = this.workspace.arena.midi_mappings[idx].target;
                                            this.workspace.arena.midi_learn_armed =
                                                Some(tgt.to_string());
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        compact_btn(
                                            format!("midi-clr-{idx}"),
                                            s.midi_clear_btn,
                                            p.control_bg(),
                                            p.muted_foreground,
                                            p.hairline(),
                                            2.0,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.arena.midi_mappings[idx].binding =
                                                "—".to_string();
                                            cx.notify();
                                        })),
                                    ),
                            ),
                    );
                }

                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if arena.midi_learn_armed.is_some() {
                                p.primary
                            } else {
                                p.steel_secondary()
                            }))
                            .child(s.midi_learn_waiting),
                    )
                    .child(rows)
                    .into_any_element()
            }
            ArenaBrowserTab::Effects | ArenaBrowserTab::Sources => {
                let mut cat_pills = h_flex().w_full().gap(px(2.5));
                for c_idx in 0..4u8 {
                    let sel = arena.browser_category == c_idx;
                    cat_pills = cat_pills.child(
                        compact_btn(
                            format!("br-cat-{c_idx}"),
                            s.browser_cat_names[usize::from(c_idx)],
                            if sel { p.control_bg() } else { p.well_bg() },
                            if sel { p.silver_primary() } else { p.steel_secondary() },
                            if sel { p.preview } else { p.hairline() },
                            2.0,
                        )
                        .flex_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.arena.browser_category = c_idx;
                            cx.notify();
                        })),
                    );
                }

                let mut list = v_flex()
                    .id("browser-list-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.5))
                    .overflow_y_scrollbar();

                let mut footer_desc: SharedString = "".into();
                let mut mount_target: (bool, u8, &'static str) = (false, 0, "");

                if arena.browser_tab == ArenaBrowserTab::Effects {
                    for (idx, (name, cost, _cat, desc)) in s.browser_effects.iter().enumerate() {
                        if !query.is_empty() && !name.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        let kind_id = idx as u8;
                        let is_enabled = arena
                            .effects_stack
                            .iter()
                            .any(|fx| fx.kind_id == kind_id && !fx.bypassed);
                        let is_sel = arena.selected_browser_idx == idx;
                        if is_sel {
                            footer_desc = (*desc).into();
                            mount_target = (true, kind_id, *name);
                        }
                        list = list.child(
                            h_flex()
                                .id(SharedString::from(format!("br-fx-{idx}")))
                                .w_full()
                                .h(px(25.0))
                                .bg(to_gpui_rgb(if is_sel { p.control_bg() } else { p.well_bg() }))
                                .border_1()
                                .border_color(to_gpui_rgb(if is_sel {
                                    p.preview
                                } else {
                                    p.hairline()
                                }))
                                .rounded(px(2.0))
                                .px(px(6.0))
                                .justify_between()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workspace.arena.selected_browser_idx = idx;
                                    this.workspace.toggle_or_add_effect(kind_id, name, cost);
                                    cx.notify();
                                }))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(icon_svg(
                                            "icons/sparkles.svg",
                                            px(10.5),
                                            if is_enabled { p.primary } else { p.steel_tertiary() },
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_gpui_rgb(p.silver_primary()))
                                                .child(*name),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .text_size(px(9.0))
                                                .text_color(to_gpui_rgb(p.steel_tertiary()))
                                                .child(*cost),
                                        )
                                        .child(led_dot(is_enabled, p.primary, p)),
                                ),
                        );
                    }
                } else {
                    for (idx, (name, cost, _cat, desc)) in s.browser_sources.iter().enumerate() {
                        if !query.is_empty() && !name.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        let shader_id = idx as u8;
                        let thumb_opt = self.gpu.starter_thumbs[idx].clone();
                        let is_sel = arena.selected_browser_idx == idx;
                        if is_sel {
                            footer_desc = (*desc).into();
                            mount_target = (false, shader_id, *name);
                        }
                        list = list.child(
                            h_flex()
                                .id(SharedString::from(format!("br-src-{idx}")))
                                .w_full()
                                .h(px(27.0))
                                .bg(to_gpui_rgb(if is_sel { p.control_bg() } else { p.well_bg() }))
                                .border_1()
                                .border_color(to_gpui_rgb(if is_sel {
                                    p.preview
                                } else {
                                    p.hairline()
                                }))
                                .rounded(px(2.0))
                                .px(px(5.0))
                                .gap(px(6.0))
                                .justify_between()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workspace.arena.selected_browser_idx = idx;
                                    this.mount_source_to_slot(shader_id, name);
                                    cx.notify();
                                }))
                                .when_some(thumb_opt, |this, frame_img| {
                                    this.child(
                                        img(ImageSource::Render(frame_img))
                                            .w(px(36.0))
                                            .h(px(20.0))
                                            .rounded(px(1.5))
                                            .object_fit(ObjectFit::Cover),
                                    )
                                })
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(to_gpui_rgb(p.silver_primary()))
                                                .truncate()
                                                .child(*name),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.0))
                                        .text_color(to_gpui_rgb(p.steel_tertiary()))
                                        .child(*cost),
                                ),
                        );
                    }
                }

                let (is_fx_mount, mount_id, mount_name) = mount_target;
                let footer_bar = h_flex()
                    .w_full()
                    .bg(to_gpui_rgb(p.well_bg()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .rounded(px(2.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .justify_between()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(9.5))
                            .text_color(to_gpui_rgb(p.steel_secondary()))
                            .truncate()
                            .child(footer_desc),
                    )
                    .child(
                        compact_btn(
                            "br-mount-btn",
                            s.browser_mount_btn,
                            p.control_bg(),
                            p.silver_primary(),
                            p.hairline(),
                            2.0,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if is_fx_mount {
                                this.workspace.toggle_or_add_effect(mount_id, mount_name, "FX");
                            } else {
                                this.mount_source_to_slot(mount_id, mount_name);
                            }
                            cx.notify();
                        })),
                    );

                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(4.0))
                    .child(Input::new(&self.search_input).xsmall())
                    .child(cat_pills)
                    .child(list)
                    .child(footer_bar)
                    .into_any_element()
            }
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.panel_bg()))
            .p(px(5.0))
            .gap(px(4.0))
            .child(tab_bar)
            .child(body)
    }

    // -------------------------------------------------------------------------
    // 9. BOTTOM QUIET MONOCHROME BROADCAST STATUS BAR (22px)
    // -------------------------------------------------------------------------
    fn render_hardware_status_bar(&self, on_air: bool) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let snap = self.telemetry.latest();
        let tc = format_smpte(arena.pro_link.smpte_frames_total, arena.pro_link.smpte_fps);

        let left_text = if on_air {
            format!(
                "{}  |  Pro DJ Link · StageLinQ · Link · SMPTE {}  |  {}",
                s.on_air_lock_strip, tc, s.midi_status_footer
            )
        } else {
            format!(
                "Pro DJ Link · StageLinQ · Link · SMPTE {}  |  {}",
                tc, s.midi_status_footer
            )
        };

        let gpu_short = self.gpu.adapter_name().replace("NVIDIA GeForce ", "");
        let right_text = format!(
            "1920×1080 · {:.1} fps · {} 丢帧 · {}  |  {} · {}",
            snap.fps,
            snap.dropped_frames,
            s.status_output_ready,
            self.gpu.backend_name().to_uppercase(),
            gpu_short,
        );

        h_flex()
            .w_full()
            .h(px(22.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.well_bg()))
            .border_t_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .px(px(8.0))
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_size(px(9.5))
                    .text_color(to_gpui_rgb(p.steel_secondary()))
                    .child(left_text),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(to_gpui_rgb(p.steel_secondary()))
                    .child(right_text),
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
                    .items_center()
                    .py(px(3.0))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .child(micro_badge(k, p.well_bg(), p.primary, Some(p.hairline()), 2.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(desc),
                    ),
            );
        }

        div()
            .id("shortcuts-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.show_shortcuts = false;
                cx.notify();
            }))
            .child(
                v_flex()
                    .id("shortcuts-modal-card")
                    .w(px(420.0))
                    .bg(to_gpui_rgb(p.panel_bg()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .rounded(px(3.0))
                    .p(px(14.0))
                    .gap(px(10.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(s.shortcuts_title),
                            )
                            .child(
                                compact_btn(
                                    "shortcuts-close",
                                    s.close_label,
                                    p.control_bg(),
                                    p.secondary_foreground,
                                    p.hairline(),
                                    2.0,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.arena.show_shortcuts = false;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(rows),
            )
    }

    // -------------------------------------------------------------------------
    // 10. FULL AUTHORING WORKSPACE (1600 x 960 ULTRA-DENSE FOH COCKPIT)
    // -------------------------------------------------------------------------
    fn render_authoring_workspace(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;

        let bottom_dock = h_resizable("studio-h-split")
            .child(
                resizable_panel()
                    .size(px(345.0))
                    .size_range(px(260.0)..px(480.0))
                    .child(self.render_monitors_pane(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(450.0))
                    .size_range(px(340.0)..px(600.0))
                    .child(self.render_inspector_pane(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(415.0))
                    .size_range(px(310.0)..px(560.0))
                    .child(self.render_clip_transport_pane(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(390.0))
                    .size_range(px(280.0)..px(560.0))
                    .child(self.render_browser_pane(cx)),
            );

        let main_split = v_resizable("studio-v-split")
            .child(
                resizable_panel()
                    .size(px(442.0))
                    .size_range(px(320.0)..px(560.0))
                    .child(self.render_clip_matrix_panel(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(434.0))
                    .size_range(px(280.0)..px(540.0))
                    .child(
                        v_flex()
                            .size_full()
                            .child(self.render_show_sync_booth_strip(cx))
                            .child(div().flex_1().w_full().min_h_0().child(bottom_dock)),
                    ),
            );

        v_flex()
            .id("authoring-root")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_global_key(ev, window, cx);
            }))
            .child(self.render_top_bar(cx))
            .child(div().flex_1().w_full().min_h_0().child(main_split))
            .child(self.render_hardware_status_bar(false))
            .when(self.workspace.arena.show_shortcuts, |this| {
                this.child(self.render_shortcuts_overlay(cx))
            })
    }

    // -------------------------------------------------------------------------
    // 11. DEDICATED ON-AIR PERFORMANCE CONSOLE (DENSE FOH VISION-MIXER COCKPIT)
    // -------------------------------------------------------------------------
    fn render_on_air_console(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let hotfix = self.workspace.hotfix;
        let snap = self.telemetry.latest();
        let view = cx.entity().clone();

        let tc = format_smpte(arena.pro_link.smpte_frames_total, arena.pro_link.smpte_fps);
        let deck0 = &arena.pro_link.decks[0];

        let header = h_flex()
            .w_full()
            .h(px(32.0))
            .flex_shrink_0()
            .bg(panel_header_gradient(p))
            .border_b_1()
            .border_color(to_gpui_rgb(p.panel_seam()))
            .px(px(10.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(self.logo_image.clone(), |this, logo| {
                        this.child(
                            img(ImageSource::Render(logo))
                                .w(px(16.0))
                                .h(px(16.0))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(micro_badge(
                        s.on_air_tally,
                        p.destructive,
                        p.destructive_foreground,
                        None,
                        2.0,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.silver_primary()))
                            .child(SharedString::from(format!("TC {tc}"))),
                    )
                    .child(micro_badge(
                        SharedString::from(format!(
                            "{:.2} BPM · BAR {}.{}",
                            deck0.bpm, deck0.bar_num, deck0.beat_in_bar
                        )),
                        p.well_bg(),
                        p.steel_secondary(),
                        Some(p.hairline()),
                        2.0,
                    ))
                    .child(micro_badge(
                        SharedString::from(format!(
                            "{} · {:.1} fps · {}",
                            self.gpu.adapter_name().replace("NVIDIA GeForce ", ""),
                            snap.fps,
                            s.on_air_lock_badge
                        )),
                        p.well_bg(),
                        p.steel_secondary(),
                        Some(p.hairline()),
                        2.0,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .id("onair-midi-tog")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if arena.show_midi_map { p.control_bg() } else { p.panel_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if arena.show_midi_map { p.preview } else { p.hairline() }))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.show_midi_map = !this.workspace.arena.show_midi_map;
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/midi.svg",
                                px(11.0),
                                if arena.show_midi_map { p.preview } else { p.steel_secondary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if arena.show_midi_map {
                                        p.preview
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.midi_map_btn),
                            ),
                    )
                    .child(
                        div()
                            .id("onair-hotfix-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(if hotfix.open { p.control_bg() } else { p.panel_bg() }))
                            .border_1()
                            .border_color(to_gpui_rgb(if hotfix.open { p.primary } else { p.hairline() }))
                            .rounded(px(2.5))
                            .px(px(6.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.workspace.hotfix.open {
                                    this.workspace.hotfix.open = false;
                                } else {
                                    this.workspace.open_hotfix_overlay();
                                }
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/sliders.svg",
                                px(11.0),
                                if hotfix.open { p.primary } else { p.steel_secondary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(if hotfix.open {
                                        p.silver_primary()
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.hotfix_overlay_btn),
                            ),
                    )
                    .child(
                        compact_btn(
                            "onair-lang",
                            self.locale.toggle_label(),
                            p.panel_bg(),
                            p.steel_secondary(),
                            p.hairline(),
                            2.5,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_locale(window, cx);
                        })),
                    )
                    .child(
                        div()
                            .id("onair-exit")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .bg(to_gpui_rgb(p.well_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .rounded(px(2.5))
                            .px(px(7.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.exit_on_air();
                                cx.notify();
                            }))
                            .child(icon_svg("icons/unlock.svg", px(10.5), p.steel_secondary()))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                    .child(s.exit_on_air),
                            ),
                    ),
            );

        let fft_l = (0.35 + 0.55 * (arena.beat_phase * std::f32::consts::TAU).cos().abs())
            * arena.layer_strips[0].audio_level.max(0.25);
        let fft_r = (0.30 + 0.58 * (self.elapsed_sec * 4.2).sin().abs())
            * arena.layer_strips[2].audio_level.max(0.25);

        // Center Hardware Vision-Mixer T-Bar + CUT/TAKE/FTB/FREEZE + 4 Piano Strobe Keycaps
        let v_tbar = view.clone();
        let v_tbar_r = view.clone();
        let tbar_fader = vertical_fader_widget(
            VerticalFaderSpec {
                elem_id: "onair-tbar",
                drag_id: ParamDragId::TBar,
                norm_val: arena.crossfader,
                fill_color: p.primary,
                is_tbar: true,
            },
            p,
            move |val, _, cx| {
                v_tbar.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = val;
                    cx.notify();
                });
            },
            move |_, cx| {
                v_tbar_r.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = 0.5;
                    cx.notify();
                });
            },
        );

        let piano_pads = v_flex()
            .flex_1()
            .h_full()
            .gap(px(5.0))
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(5.0))
                    .child(
                        hardware_keycap(
                            "piano-blind",
                            s.piano_pad_names[0],
                            Some("icons/zap.svg"),
                            p.silver_primary(),
                            arena.piano_flash.blind,
                            p,
                        )
                        .flex_1()
                        .h_full()
                        .min_h(px(48.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.piano_flash.blind =
                                !this.workspace.arena.piano_flash.blind;
                            cx.notify();
                        })),
                    )
                    .child(
                        hardware_keycap(
                            "piano-strobe",
                            s.piano_pad_names[1],
                            Some("icons/sparkles.svg"),
                            p.primary,
                            arena.piano_flash.strobe,
                            p,
                        )
                        .flex_1()
                        .h_full()
                        .min_h(px(48.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.piano_flash.strobe =
                                !this.workspace.arena.piano_flash.strobe;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .gap(px(5.0))
                    .child(
                        hardware_keycap(
                            "piano-glitch",
                            s.piano_pad_names[2],
                            Some("icons/radio.svg"),
                            p.preview,
                            arena.piano_flash.glitch,
                            p,
                        )
                        .flex_1()
                        .h_full()
                        .min_h(px(48.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.piano_flash.glitch =
                                !this.workspace.arena.piano_flash.glitch;
                            cx.notify();
                        })),
                    )
                    .child(
                        hardware_keycap(
                            "piano-invert",
                            s.piano_pad_names[3],
                            Some("icons/repeat.svg"),
                            p.steel_secondary(),
                            arena.piano_flash.invert,
                            p,
                        )
                        .flex_1()
                        .h_full()
                        .min_h(px(48.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.piano_flash.invert =
                                !this.workspace.arena.piano_flash.invert;
                            cx.notify();
                        })),
                    ),
            );

        let pvw_title: SharedString = arena
            .preview_shader
            .map(|sh| shader_full_title(sh, s))
            .unwrap_or("—")
            .into();

        // Row 2: Broadcast Dual-View + Center T-Bar & Machined Broadcast Switcher (~272px)
        let upper_dual_view = h_flex()
            .w_full()
            .h(px(272.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.hairline()))
            .child(
                // Left (~36%): Preview Monitor
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.panel_bg()))
                    .border_r_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .p(px(5.0))
                    .gap(px(4.0))
                    .child(div().w_full().h(px(2.0)).bg(to_gpui_rgb(p.preview)))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .child(led_dot(true, p.preview, p))
                                    .child(icon_svg("icons/eye.svg", px(11.0), p.preview))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.silver_primary()))
                                            .child(s.preview_hero_label),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(pvw_title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .bg(to_gpui_rgb(p.well_bg()))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .rounded(px(2.5))
                            .overflow_hidden()
                            .when_some(self.gpu.preview_image.clone(), |this, img_arc| {
                                this.child(
                                    img(ImageSource::Render(img_arc))
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                )
                            }),
                    ),
            )
            .child(
                // Center (~28%): Twin-Rail T-Bar + CUT / TAKE / FTB / FREEZE + 4 Piano Keycaps
                h_flex()
                    .w(px(440.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.panel_bg()))
                    .border_r_1()
                    .border_color(to_gpui_rgb(p.hairline()))
                    .p(px(7.0))
                    .gap(px(8.0))
                    .child(
                        // Twin-rail T-Bar column
                        v_flex()
                            .w(px(64.0))
                            .h_full()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(SharedString::from(format!("A {:.0}%", arena.crossfader * 100.0))),
                            )
                            .child(tbar_fader)
                            .child(
                                div()
                                    .text_size(px(8.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                    .child("T-BAR"),
                            ),
                    )
                    .child(
                        // Broadcast Switcher Keycaps + Piano Strobe stack
                        v_flex()
                            .flex_1()
                            .h_full()
                            .gap(px(5.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(5.0))
                                    .child(
                                        hardware_keycap(
                                            "onair-cut",
                                            s.cut_btn,
                                            Some("icons/zap.svg"),
                                            p.silver_primary(),
                                            false,
                                            p,
                                        )
                                        .w(px(92.0))
                                        .min_h(px(48.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some((l, c)) = this.workspace.arena.selected_clip {
                                                let _ = this.workspace.trigger_clip_live(l, c);
                                            }
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        hardware_keycap(
                                            "onair-take",
                                            s.take_big_btn,
                                            Some("icons/play.svg"),
                                            p.primary,
                                            true,
                                            p,
                                        )
                                        .flex_1()
                                        .min_h(px(48.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace.start_take_transition();
                                            cx.notify();
                                        })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(5.0))
                                    .child(
                                        hardware_keycap(
                                            "onair-blackout",
                                            s.blackout_big_btn,
                                            Some("icons/power.svg"),
                                            p.destructive,
                                            arena.blackout,
                                            p,
                                        )
                                        .flex_1()
                                        .min_h(px(48.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace.arena.blackout =
                                                !this.workspace.arena.blackout;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        hardware_keycap(
                                            "onair-freeze",
                                            s.freeze_big_btn,
                                            Some("icons/lock.svg"),
                                            p.preview,
                                            arena.freeze_hold,
                                            p,
                                        )
                                        .flex_1()
                                        .min_h(px(48.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace.arena.freeze_hold =
                                                !this.workspace.arena.freeze_hold;
                                            cx.notify();
                                        })),
                                    ),
                            )
                            .child(piano_pads),
                    ),
            )
            .child(
                // Right (~36%): Program Monitor + 28-seg Stereo VU
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.panel_bg()))
                    .p(px(5.0))
                    .gap(px(4.0))
                    .child(div().w_full().h(px(2.0)).bg(to_gpui_rgb(p.destructive)))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .child(led_dot(!arena.blackout, p.destructive, p))
                                    .child(icon_svg("icons/monitor.svg", px(11.0), p.silver_primary()))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.silver_primary()))
                                            .child(s.program_hero_label),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(SharedString::from(format!(
                                        "1920×1080 · {:.1} fps",
                                        snap.fps
                                    ))),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .h_full()
                                    .bg(to_gpui_rgb(p.well_bg()))
                                    .border_1()
                                    .border_color(to_gpui_rgb(if arena.blackout {
                                        p.destructive
                                    } else {
                                        p.hairline()
                                    }))
                                    .rounded(px(2.5))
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
                                            div().absolute().top(px(5.0)).left(px(5.0)).child(
                                                micro_badge(
                                                    s.blackout_active,
                                                    p.destructive,
                                                    p.destructive_foreground,
                                                    None,
                                                    2.0,
                                                ),
                                            ),
                                        )
                                    })
                                    .when(arena.freeze_hold, |this| {
                                        this.child(
                                            div().absolute().top(px(5.0)).right(px(5.0)).child(
                                                micro_badge(
                                                    s.freeze_active,
                                                    p.preview,
                                                    p.preview_foreground,
                                                    None,
                                                    2.0,
                                                ),
                                            ),
                                        )
                                    }),
                            )
                            .child(stereo_vu_canvas(fft_l, fft_r, p).w(px(28.0)).h_full()),
                    ),
            );

        // Row 3: Dense Live Performance Surface:
        // Left (~54%): Quick Scene Triggers C1..C6 + 4x6 Live GPU Clip Matrix
        let mut scene_col_bar = h_flex().w_full().gap(px(3.5));
        for col in 0..6u16 {
            let active = arena.active_column == Some(col);
            scene_col_bar = scene_col_bar.child(
                div()
                    .id(SharedString::from(format!("onair-scol-{col}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(keycap_gradient(p))
                    .border_1()
                    .border_color(to_gpui_rgb(if active { p.primary } else { p.hairline() }))
                    .rounded(px(2.5))
                    .overflow_hidden()
                    .px(px(4.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.selected_cue = usize::from(col);
                        let _ = this.workspace.trigger_arena_column(col);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(if active {
                                p.silver_primary()
                            } else {
                                p.steel_secondary()
                            }))
                            .truncate()
                            .child(s.cue_names[usize::from(col)]),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(4.0))
                            .right(px(4.0))
                            .bottom(px(2.0))
                            .h(px(2.0))
                            .rounded(px(1.0))
                            .bg(if active {
                                to_gpui_hsla_alpha(p.primary, 1.0)
                            } else {
                                to_gpui_hsla_alpha(p.hairline(), 0.5)
                            }),
                    ),
            );
        }

        let mut live_grid = v_flex().w_full().flex_1().min_h_0().gap(px(3.0));
        for &layer_idx in WORKSPACE_LAYER_INDICES.iter().rev() {
            let layer_u16 = layer_idx as u16;
            let mut row = h_flex().w_full().flex_1().min_h_0().gap(px(3.0));
            for col in 0..6u16 {
                row = row.child(self.render_clip_cell(layer_u16, col, true, cx));
            }
            live_grid = live_grid.child(row);
        }

        // Right (~25%): 5 Machined Vertical Hardware Channel Faders (L1..L4, MST)
        let mut fader_cols = h_flex().w_full().flex_1().min_h_0().gap(px(4.0));
        let fader_defs: [(&str, Option<usize>); 5] = [
            ("L1", Some(0)),
            ("L2", Some(1)),
            ("L3", Some(3)),
            ("L4", Some(4)),
            (s.master_fader_short, None),
        ];
        for (col_idx, (flabel, model_layer_opt)) in fader_defs.into_iter().enumerate() {
            let is_mst = model_layer_opt.is_none();
            let val = if let Some(l_idx) = model_layer_opt {
                self.workspace
                    .clip_matrix
                    .layer_opacity
                    .get(l_idx)
                    .copied()
                    .unwrap_or(1.0)
            } else {
                arena.master_opacity
            };
            let pct = (val * 100.0).round() as u32;
            let fill = if is_mst {
                if val < 0.995 { p.destructive } else { p.primary }
            } else if model_layer_opt == Some(4) {
                p.steel_secondary()
            } else {
                p.primary
            };
            let bypassed = if let Some(l_idx) = model_layer_opt {
                arena.layer_strips[l_idx].bypassed
            } else {
                arena.global_bypass
            };

            let v_f = view.clone();
            let v_fr = view.clone();
            let drag_id = if let Some(l_idx) = model_layer_opt {
                ParamDragId::LayerOpacity(l_idx)
            } else {
                ParamDragId::MasterOpacity
            };
            let vf = vertical_fader_widget(
                VerticalFaderSpec {
                    elem_id: &format!("oa-vf-{col_idx}"),
                    drag_id,
                    norm_val: val,
                    fill_color: fill,
                    is_tbar: false,
                },
                p,
                move |nv, _, cx| {
                    v_f.update(cx, |this, cx| {
                        if let Some(l_idx) = model_layer_opt {
                            let _ = this.workspace.clip_matrix.set_layer_opacity(l_idx as u16, nv);
                        } else {
                            this.workspace.arena.master_opacity = nv;
                        }
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_fr.update(cx, |this, cx| {
                        if let Some(l_idx) = model_layer_opt {
                            let _ = this.workspace.clip_matrix.set_layer_opacity(l_idx as u16, 1.0);
                        } else {
                            this.workspace.arena.master_opacity = 1.0;
                        }
                        cx.notify();
                    });
                },
            );

            fader_cols = fader_cols.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.silver_primary()))
                            .child(SharedString::from(format!("{pct}%"))),
                    )
                    .child(vf)
                    .child(
                        div()
                            .id(SharedString::from(format!("oa-vbyp-{col_idx}")))
                            .w_full()
                            .py(px(2.5))
                            .px(px(2.0))
                            .bg(keycap_gradient(p))
                            .border_1()
                            .border_color(to_gpui_rgb(p.hairline()))
                            .rounded(px(2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(3.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(l_idx) = model_layer_opt {
                                    this.workspace.arena.layer_strips[l_idx].bypassed =
                                        !this.workspace.arena.layer_strips[l_idx].bypassed;
                                } else {
                                    this.workspace.arena.global_bypass =
                                        !this.workspace.arena.global_bypass;
                                }
                                cx.notify();
                            }))
                            .child(icon_svg(
                                "icons/power.svg",
                                px(9.5),
                                if !bypassed { p.silver_primary() } else { p.steel_tertiary() },
                            ))
                            .child(
                                div()
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.silver_primary()))
                                    .child(flabel),
                            ),
                    )
                    .when(arena.show_midi_map, |this| {
                        this.child(
                            div()
                                .text_size(px(8.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.preview))
                                .child(SharedString::from(if is_mst {
                                    "CC14".to_string()
                                } else {
                                    format!("CC0{}", col_idx + 1)
                                })),
                        )
                    }),
            );
        }

        // Cue Stack compact column + 8-Knob Live FX
        let mut cue_rows = v_flex().w_full().flex_1().min_h_0().gap(px(3.0));
        for (idx, cue) in arena.cue_stack.iter().enumerate() {
            let is_cur = arena.selected_cue == idx;
            let is_next = (arena.selected_cue + 1) % 6 == idx;
            cue_rows = cue_rows.child(
                h_flex()
                    .id(SharedString::from(format!("oa-cue-{idx}")))
                    .w_full()
                    .flex_1()
                    .min_h(px(22.0))
                    .bg(to_gpui_rgb(if is_cur { p.control_bg() } else { p.well_bg() }))
                    .border_1()
                    .border_color(to_gpui_rgb(if is_cur {
                        p.primary
                    } else if is_next {
                        p.preview
                    } else {
                        p.hairline()
                    }))
                    .rounded(px(2.0))
                    .px(px(6.0))
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.arena.selected_cue = idx;
                        let col = this.workspace.arena.cue_stack[idx].column;
                        let _ = this.workspace.trigger_arena_column(col);
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(led_dot(is_cur, p.destructive, p))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if is_cur {
                                        p.silver_primary()
                                    } else if is_next {
                                        p.preview
                                    } else {
                                        p.steel_secondary()
                                    }))
                                    .child(s.cue_names[idx]),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(8.5))
                            .text_color(to_gpui_rgb(if is_cur {
                                p.primary
                            } else {
                                p.steel_tertiary()
                            }))
                            .child(SharedString::from(if is_cur {
                                "ON-AIR".to_string()
                            } else if is_next {
                                "NEXT".to_string()
                            } else {
                                format!("{}ms", cue.transition_ms)
                            })),
                    ),
            );
        }

        let lower_deck = h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(to_gpui_rgb(p.panel_bg()))
            .p(px(6.0))
            .gap(px(8.0))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.steel_secondary()))
                                    .child(s.live_bank_title),
                            )
                            .child(micro_badge(
                                match self.locale {
                                    Locale::ZhCn => "4×6 矩阵",
                                    Locale::EnUs => "4×6 MATRIX",
                                },
                                p.well_bg(),
                                p.steel_secondary(),
                                Some(p.hairline()),
                                1.5,
                            )),
                    )
                    .child(scene_col_bar)
                    .child(live_grid),
            )
            .child(
                v_flex()
                    .w(px(345.0))
                    .h_full()
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .child(self.render_knob_dashboard(true, cx))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.steel_secondary()))
                            .pt(px(2.0))
                            .child(s.cue_stack_title),
                    )
                    .child(cue_rows),
            )
            .child(
                v_flex()
                    .w(px(330.0))
                    .h_full()
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.steel_secondary()))
                            .child(s.vertical_mixer_title),
                    )
                    .child(fader_cols),
            );

        let mut root = v_flex()
            .id("onair-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.app_base()))
            .text_color(to_gpui_rgb(p.silver_primary()))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_global_key(ev, window, cx);
            }))
            .child(header);

        if hotfix.open {
            let slice = self.workspace.slices.first().copied().unwrap_or(crate::workspace::OutputSlice {
                id: 0,
                offset_x_px: 0.0,
                offset_y_px: 0.0,
                width_px: 3840.0,
                height_px: 2160.0,
            });
            let mut bar = h_flex()
                .w_full()
                .h(px(36.0))
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.panel_header_bg()))
                .border_b_1()
                .border_color(to_gpui_rgb(p.primary))
                .px(px(10.0))
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(to_gpui_rgb(p.silver_primary()))
                        .child(s.hotfix_banner_text),
                );
            if hotfix.operator_confirmed {
                bar = bar.child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.silver_primary()))
                                .child(SharedString::from(format!(
                                    "{}: dx={:+.1} dy={:+.1}px",
                                    s.hotfix_nudge_label, slice.offset_x_px, slice.offset_y_px
                                ))),
                        )
                        .child(
                            div()
                                .id("nudge-l")
                                .p(px(5.0))
                                .rounded(px(2.0))
                                .bg(keycap_gradient(p))
                                .border_1()
                                .border_color(to_gpui_rgb(p.hairline()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, -1.0, 0.0);
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/chevron-left.svg", px(11.0), p.silver_primary())),
                        )
                        .child(
                            div()
                                .id("nudge-u")
                                .p(px(5.0))
                                .rounded(px(2.0))
                                .bg(keycap_gradient(p))
                                .border_1()
                                .border_color(to_gpui_rgb(p.hairline()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 0.0, -1.0);
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/chevron-up.svg", px(11.0), p.silver_primary())),
                        )
                        .child(
                            div()
                                .id("nudge-d")
                                .p(px(5.0))
                                .rounded(px(2.0))
                                .bg(keycap_gradient(p))
                                .border_1()
                                .border_color(to_gpui_rgb(p.hairline()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 0.0, 1.0);
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/chevron-down.svg", px(11.0), p.silver_primary())),
                        )
                        .child(
                            div()
                                .id("nudge-r")
                                .p(px(5.0))
                                .rounded(px(2.0))
                                .bg(keycap_gradient(p))
                                .border_1()
                                .border_color(to_gpui_rgb(p.hairline()))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 1.0, 0.0);
                                    cx.notify();
                                }))
                                .child(icon_svg("icons/chevron-right.svg", px(11.0), p.silver_primary())),
                        )
                        .child(micro_badge(
                            s.hotfix_confirmed_badge,
                            p.control_bg(),
                            p.primary,
                            Some(p.primary),
                            2.0,
                        )),
                );
            } else {
                bar = bar.child(
                    hardware_keycap(
                        "onair-hotfix-confirm",
                        s.hotfix_confirm_btn,
                        Some("icons/unlock.svg"),
                        p.primary,
                        true,
                        p,
                    )
                    .h(px(26.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.confirm_hotfix_overlay();
                        cx.notify();
                    })),
                );
            }
            root = root.child(bar);
        }

        root.child(self.render_show_sync_booth_strip(cx))
            .child(upper_dual_view)
            .child(lower_deck)
            .child(self.render_hardware_status_bar(true))
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame_pending {
            self.first_frame_pending = false;
            win_icon::apply_current_thread_window_icons();
            self.focus_handle.focus(window);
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
        }
        self.gpu.flush_dropped_images(window);

        if self.show_splash {
            return self.render_splash_screen(cx).into_any_element();
        }
        if self.workspace.mode == StudioMode::OnAir {
            return self.render_on_air_console(cx).into_any_element();
        }
        self.render_authoring_workspace(cx).into_any_element()
    }
}

/// Launches the native GPU ShadCN Studio desktop window (`1600x960`) via `gpui` + `gpui-component`.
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
    gpui::Application::new()
        .with_assets(StudioAssets)
        .run(move |cx: &mut App| {
        gpui_component::init(cx);
        sync_gpui_component_theme(&theme, cx);
        let bounds =
            WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(1600.), px(960.)), cx));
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
        );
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
