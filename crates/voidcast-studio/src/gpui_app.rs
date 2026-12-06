//! Native GPU ShadCN Studio Window built on Zed's `gpui` + `gpui-component`.
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).
//! Powered by real `wgpu 31.0.1` WGSL shaders (`voidcast_native::renderer::OffscreenStageRenderer`),
//! Pro-Studio 1px resizable split-pane layout, continuous-drag recessed sliders,
//! 4x MSAA `gpui::canvas` Node Graph / 2D Slice Mapping / Stereo VU, and a dedicated On-Air Console.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, size, AnyElement, App, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, ImageSource, KeyDownEvent, MouseButton, ObjectFit, Render, RenderImage,
    SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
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
use crate::telemetry::TelemetryBank;
use crate::theme::{sync_gpui_component_theme, to_gpui_rgb, Color, StudioTheme, ThemeMode};
use crate::widgets::{
    clip_timeline_canvas, compact_inline_fader, node_graph_canvas, recessed_slider,
    slice_mapping_canvas, stereo_vu_canvas, CompactFaderSpec, ParamDragId, RecessedSliderSpec,
};
use crate::win_icon;
use crate::workspace::{
    ArenaBrowserTab, ArenaInspectorTab, BlendMode, ClipPlayMode, CrossfaderBus, StudioMode,
    StudioWorkspace,
};

const VISIBLE_LAYERS: usize = 4;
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
    match shader_id % 6 {
        0 => s.sample_audio_fft_short,
        1 => s.sample_prism_beams_short,
        2 => s.sample_glitch_wave_short,
        3 => s.sample_pulse_scan_short,
        4 => s.sample_test_bars_short,
        _ => s.sample_stage_title_short,
    }
}

#[inline]
const fn shader_full_title(shader_id: u8, s: &Strings) -> &'static str {
    match shader_id % 6 {
        0 => s.sample_audio_fft_full,
        1 => s.sample_prism_beams_full,
        2 => s.sample_glitch_wave_full,
        3 => s.sample_pulse_scan_full,
        4 => s.sample_test_bars_full,
        _ => s.sample_stage_title_full,
    }
}

#[inline]
const fn shader_codec(shader_id: u8) -> &'static str {
    match shader_id % 6 {
        0 => "CHOP",
        4 => "GEN",
        _ => "WGSL",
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
        .py(px(1.5))
        .text_xs()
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
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(radius_px))
        .px(px(5.0))
        .py(px(1.5))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
        .cursor_pointer()
        .child(label.into())
}

/// Root GPUI view powering VoidCast Studio (Splash, Authoring Workbench, On-Air Console).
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
            StartupMode::DemoSplash72 => (true, true, 0.72),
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

    /// Assigns a source/sample shader into the selected (or first empty) slot on the selected layer.
    fn mount_source_to_slot(&mut self, shader_id: u8, label: &str) {
        let layer = self.workspace.arena.selected_layer.min(3) as u16;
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
            (layer, 2)
        };
        let _ = self
            .workspace
            .assign_slot_shader(target_col.0, target_col.1, shader_id, label);
    }

    // -------------------------------------------------------------------------
    // 1. NATIVE GPU SPLASH SCREEN
    // -------------------------------------------------------------------------
    fn render_splash_screen(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let pct = (self.splash_progress * 100.0).round() as u32;
        let gpu_tag = format!("{} · WGPU v31", self.gpu.backend_name().to_uppercase());
        let step1_line = format!(
            "{} {} ({})",
            s.splash_step1_prefix,
            self.gpu.adapter_name(),
            self.gpu.backend_name()
        );

        let all_steps: [String; 5] = [
            step1_line,
            s.splash_steps_tail[0].to_string(),
            s.splash_steps_tail[1].to_string(),
            s.splash_steps_tail[2].to_string(),
            s.splash_steps_tail[3].to_string(),
        ];

        let mut log_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(2.0))
            .px(px(14.0))
            .py(px(10.0))
            .gap(px(5.0));

        let thresholds = [0.14_f32, 0.32, 0.50, 0.68, 0.88];
        for (idx, text) in all_steps.iter().enumerate() {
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
                            .child(SharedString::from(text.clone())),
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
            .on_click(cx.listener(|this, _, _, cx| {
                this.dismiss_splash(cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(micro_badge(
                        s.splash_badge,
                        p.card,
                        p.muted_foreground,
                        Some(p.border),
                        2.0,
                    ))
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .child(micro_badge(gpu_tag, p.card, p.preview, Some(p.border), 2.0))
                            .child(micro_badge(
                                s.splash_tier0_tag,
                                p.card,
                                p.signal_ok,
                                Some(p.border),
                                2.0,
                            )),
                    ),
            )
            .child(
                v_flex()
                    .w(px(680.0))
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(2.0))
                    .p(px(26.0))
                    .gap(px(16.0))
                    .items_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(14.0))
                            .when_some(self.logo_image.clone(), |this, logo| {
                                this.child(
                                    img(ImageSource::Render(logo))
                                        .w(px(58.0))
                                        .h(px(58.0))
                                        .object_fit(ObjectFit::Contain),
                                )
                            })
                            .child(
                                v_flex()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_2xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child(s.app_name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.primary))
                                            .child(s.splash_subtitle),
                                    ),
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
                                    .relative()
                                    .w_full()
                                    .h(px(6.0))
                                    .bg(to_gpui_rgb(p.background))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.border))
                                    .rounded(px(2.0))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(self.splash_progress.clamp(0.02, 1.0)))
                                            .bg(to_gpui_rgb(p.primary)),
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
                            .child(
                                Button::new("splash-skip-btn")
                                    .label(s.splash_skip)
                                    .xsmall()
                                    .compact()
                                    .custom(Self::button_variant(
                                        cx,
                                        p.popover,
                                        p.secondary_foreground,
                                        Some(p.border),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_splash(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.splash_footer_left)
                    .child(s.splash_footer_right),
            )
    }

    // -------------------------------------------------------------------------
    // 2. TOP MENU & TRANSPORT BAR (PRO-STUDIO SHADCN)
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
                .custom(Self::button_variant(cx, p.card, p.secondary_foreground, None))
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
                        5 => menu
                            .item(PopupMenuItem::new(s.menu_toggle_theme).on_click(move |_, _, cx| {
                                v3.update(cx, |this, cx| {
                                    this.toggle_theme(cx);
                                });
                            }))
                            .item(PopupMenuItem::new(s.menu_toggle_lang).on_click(move |_, window, cx| {
                                v4.update(cx, |this, cx| {
                                    this.toggle_locale(window, cx);
                                });
                            })),
                        _ => menu.item(PopupMenuItem::new(s.menu_shortcuts).on_click(
                            move |_, _, cx| {
                                v5.update(cx, |this, cx| {
                                    this.workspace.arena.show_shortcuts =
                                        !this.workspace.arena.show_shortcuts;
                                    cx.notify();
                                });
                            },
                        )),
                    }
                })
        };

        let mut menu_row = h_flex().items_center().gap(px(2.0));
        for (idx, item) in s.menu_items.iter().enumerate() {
            menu_row = menu_row.child(make_menu_btn(idx, item));
        }

        // BPM beat phase indicator box (lights up on quarter beat)
        let beat_lit = arena.beat_phase < 0.25;
        let bpm_transport = h_flex()
            .items_center()
            .gap(px(4.0))
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(3.0))
            .px(px(6.0))
            .py(px(2.0))
            .child(
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(1.5))
                    .bg(to_gpui_rgb(if beat_lit { p.preview } else { p.border })),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.foreground))
                    .child(SharedString::from(format!("{:.2}", arena.bpm))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.bpm_label),
            )
            .child(
                compact_btn("bpm-minus", "-", p.card, p.secondary_foreground, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.adjust_bpm(-1.0);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-plus", "+", p.card, p.secondary_foreground, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.adjust_bpm(1.0);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-half", "÷2", p.card, p.muted_foreground, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(0.5);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-dbl", "×2", p.card, p.muted_foreground, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.scale_bpm(2.0);
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-tap", s.bpm_tap, p.popover, p.secondary_foreground, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        cx.notify();
                    })),
            )
            .child(
                compact_btn("bpm-resync", s.bpm_resync, p.popover, p.preview, p.border, 2.0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.beat_phase = 0.0;
                        this.workspace.arena.clip_playhead = this.workspace.arena.clip_in_norm;
                        cx.notify();
                    })),
            );

        let gpu_label = format!(
            "{} · {:.1} FPS · {:.1}ms",
            self.gpu.adapter_name(),
            snap.fps,
            self.gpu.last_render_ms
        );

        h_flex()
            .w_full()
            .h(px(34.0))
            .bg(to_gpui_rgb(p.card))
            .border_b_1()
            .border_color(to_gpui_rgb(p.border))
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
                                .w(px(18.0))
                                .h(px(18.0))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(s.app_name),
                    )
                    .child(menu_row),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(bpm_transport)
                    .child(
                        compact_btn(
                            "top-blackout",
                            s.blackout_btn,
                            if arena.blackout { p.destructive } else { p.popover },
                            if arena.blackout {
                                p.destructive_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if arena.blackout { p.destructive } else { p.border },
                            3.0,
                        )
                        .px(px(7.0))
                        .py(px(3.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.blackout = !this.workspace.arena.blackout;
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_btn(
                            "top-bypass",
                            s.bypass_btn,
                            if arena.global_bypass { p.primary } else { p.popover },
                            if arena.global_bypass {
                                p.primary_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if arena.global_bypass { p.primary } else { p.border },
                            3.0,
                        )
                        .px(px(7.0))
                        .py(px(3.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(micro_badge(
                        gpu_label,
                        p.background,
                        p.signal_ok,
                        Some(p.border),
                        2.0,
                    ))
                    .child(
                        compact_btn(
                            "top-lang",
                            self.locale.toggle_label(),
                            p.popover,
                            p.secondary_foreground,
                            p.border,
                            3.0,
                        )
                        .px(px(6.0))
                        .py(px(3.0))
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
                            p.popover,
                            p.secondary_foreground,
                            p.border,
                            3.0,
                        )
                        .px(px(6.0))
                        .py(px(3.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_theme(cx);
                        })),
                    )
                    .child(
                        Button::new("enter-on-air")
                            .label(s.enter_on_air)
                            .xsmall()
                            .compact()
                            .custom(Self::button_variant(
                                cx,
                                p.primary,
                                p.primary_foreground,
                                Some(p.primary),
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.workspace.enter_on_air();
                                cx.notify();
                            })),
                    ),
            )
    }

    // -------------------------------------------------------------------------
    // 3. TOP SPLIT PANE: CLIP MATRIX & LAYER STACK (RESOLUME ARENA ERGONOMICS)
    // -------------------------------------------------------------------------
    fn render_clip_matrix_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        // Master M slider turns red when < 100%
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

        let mut col_headers = h_flex().flex_1().h_full().gap(px(3.0));
        for col in 0..VISIBLE_COLS as u16 {
            let is_active = arena.active_column == Some(col);
            col_headers = col_headers.child(
                div()
                    .id(SharedString::from(format!("col-hdr-{col}")))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(to_gpui_rgb(if is_active { p.primary } else { p.popover }))
                    .border_1()
                    .border_color(to_gpui_rgb(if is_active { p.primary } else { p.border }))
                    .rounded(px(2.0))
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(if is_active {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.workspace.trigger_arena_column(col);
                        cx.notify();
                    }))
                    .child(SharedString::from(format!("{} {}", s.col_prefix, col + 1))),
            );
        }

        let matrix_header = h_flex()
            .w_full()
            .h(px(26.0))
            .bg(to_gpui_rgb(p.card))
            .border_b_1()
            .border_color(to_gpui_rgb(p.border))
            .px(px(6.0))
            .py(px(2.0))
            .gap(px(6.0))
            .items_center()
            .child(
                h_flex()
                    .w(px(266.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .child(s.composition),
                    )
                    .child(
                        compact_btn("comp-eject", "X", p.popover, p.muted_foreground, p.border, 2.0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.eject_all_arena_layers();
                                cx.notify();
                            })),
                    )
                    .child(
                        compact_btn(
                            "comp-byp",
                            if arena.global_bypass { s.fx_bypassed_label } else { s.fx_active_label },
                            if arena.global_bypass { p.background } else { p.signal_ok },
                            if arena.global_bypass {
                                p.muted_foreground
                            } else {
                                p.signal_ok_foreground
                            },
                            if arena.global_bypass { p.border } else { p.signal_ok },
                            2.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if master_danger {
                                p.destructive
                            } else {
                                p.muted_foreground
                            }))
                            .child("M"),
                    )
                    .child(master_slider)
                    .child(
                        div()
                            .w(px(34.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(if master_danger {
                                p.destructive
                            } else {
                                p.secondary_foreground
                            }))
                            .text_right()
                            .child(SharedString::from(format!("{master_pct}%"))),
                    ),
            )
            .child(col_headers);

        // 4 Layers bottom-up (L4 on top -> L1 at bottom)
        let mut layer_rows = v_flex().w_full().flex_1().min_h_0().bg(to_gpui_rgb(p.background));
        for layer_idx in (0..VISIBLE_LAYERS).rev() {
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
                    fill_color: p.primary,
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
                    fill_color: p.signal_ok,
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

            // Unified Bypass semantics: active = sage lit, bypassed = muted dark
            let layer_strip = v_flex()
                .w(px(266.0))
                .h_full()
                .flex_shrink_0()
                .bg(to_gpui_rgb(if is_layer_selected { p.popover } else { p.card }))
                .border_r_1()
                .border_color(to_gpui_rgb(p.border))
                .px(px(6.0))
                .py(px(4.0))
                .justify_between()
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
                                    compact_btn(
                                        format!("l-ej-{layer_idx}"),
                                        "X",
                                        p.background,
                                        p.muted_foreground,
                                        p.border,
                                        2.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.eject_arena_layer(layer_u16);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_btn(
                                        format!("l-byp-{layer_idx}"),
                                        if strip.bypassed {
                                            s.fx_bypassed_label
                                        } else {
                                            s.fx_active_label
                                        },
                                        if strip.bypassed {
                                            p.background
                                        } else {
                                            p.signal_ok
                                        },
                                        if strip.bypassed {
                                            p.muted_foreground
                                        } else {
                                            p.signal_ok_foreground
                                        },
                                        if strip.bypassed { p.border } else { p.signal_ok },
                                        2.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.arena.layer_strips[layer_idx].bypassed =
                                            !this.workspace.arena.layer_strips[layer_idx].bypassed;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    compact_btn(
                                        format!("l-solo-{layer_idx}"),
                                        "S",
                                        if strip.solo { p.preview } else { p.background },
                                        if strip.solo {
                                            p.preview_foreground
                                        } else {
                                            p.muted_foreground
                                        },
                                        if strip.solo { p.preview } else { p.border },
                                        2.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.arena.layer_strips[layer_idx].solo =
                                            !this.workspace.arena.layer_strips[layer_idx].solo;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("l-sel-{layer_idx}")))
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(if is_layer_selected {
                                            p.preview
                                        } else {
                                            p.foreground
                                        }))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.workspace.arena.selected_layer = layer_idx;
                                            cx.notify();
                                        }))
                                        .child(s.layer_names[layer_idx]),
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
                                        p.background,
                                        p.secondary_foreground,
                                        p.border,
                                        2.0,
                                    )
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
                                            p.primary
                                        } else {
                                            p.background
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
                                        2.0,
                                    )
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
                                            p.preview
                                        } else {
                                            p.background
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
                                        2.0,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workspace.set_layer_bus(layer_idx, CrossfaderBus::B);
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.muted_foreground))
                                .child("V"),
                        )
                        .child(v_fader)
                        .child(
                            div()
                                .w(px(36.0))
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.secondary_foreground))
                                .text_right()
                                .child(SharedString::from(format!("{op_pct}%"))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.muted_foreground))
                                .child("A"),
                        )
                        .child(a_fader),
                );

            let mut cells = h_flex().flex_1().h_full().gap(px(3.0)).px(px(6.0)).py(px(2.0));
            for col in 0..VISIBLE_COLS as u16 {
                let slot = self.workspace.clip_matrix.slot(layer_u16, col);
                let is_active = slot.map(|sl| sl.active).unwrap_or(false);
                let is_selected = arena.selected_clip == Some((layer_u16, col));
                let shader_id = slot.and_then(|sl| sl.shader_kind);
                let is_persistent = slot.map(|sl| sl.persistent).unwrap_or(false);

                let border_col = if is_active {
                    p.primary
                } else if is_selected {
                    p.preview
                } else {
                    p.border
                };

                let cell_inner: AnyElement = if let Some(sh_id) = shader_id {
                    let thumb_opt = self.gpu.starter_thumbs[usize::from(sh_id % 6)].clone();
                    let label = shader_title(sh_id, s);

                    let thumb_area = div()
                        .id(SharedString::from(format!("clip-thumb-{layer_idx}-{col}")))
                        .relative()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .bg(to_gpui_rgb(p.background))
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.workspace.trigger_clip_live(layer_u16, col);
                            cx.notify();
                        }))
                        .when_some(thumb_opt, |this, frame_img| {
                            this.child(
                                img(ImageSource::Render(frame_img))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                        })
                        .when(is_active, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .left(px(3.0))
                                    .px(px(4.0))
                                    .py(px(0.5))
                                    .rounded(px(2.0))
                                    .bg(to_gpui_rgb(p.primary))
                                    .text_color(to_gpui_rgb(p.primary_foreground))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .child("LIVE"),
                            )
                        })
                        .when(is_persistent, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .right(px(3.0))
                                    .px(px(3.0))
                                    .rounded(px(2.0))
                                    .bg(to_gpui_rgb(p.preview))
                                    .text_color(to_gpui_rgb(p.preview_foreground))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .child(s.persistent_badge),
                            )
                        });

                    // Clicking bottom name bar selects & previews WITHOUT interrupting live Program!
                    let name_bar = div()
                        .id(SharedString::from(format!("clip-name-{layer_idx}-{col}")))
                        .w_full()
                        .h(px(18.0))
                        .flex_shrink_0()
                        .bg(to_gpui_rgb(if is_selected { p.popover } else { p.card }))
                        .border_t_1()
                        .border_color(to_gpui_rgb(p.border))
                        .px(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.workspace.select_clip_for_preview(layer_u16, col);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if is_active || is_selected {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(to_gpui_rgb(if is_active {
                                    p.primary
                                } else if is_selected {
                                    p.preview
                                } else {
                                    p.secondary_foreground
                                }))
                                .truncate()
                                .child(label),
                        );

                    v_flex()
                        .size_full()
                        .child(thumb_area)
                        .child(name_bar)
                        .into_any_element()
                } else {
                    div()
                        .id(SharedString::from(format!("clip-empty-{layer_idx}-{col}")))
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(to_gpui_rgb(p.background))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let sh = this.workspace.arena.preview_shader.unwrap_or(0);
                            let name = shader_title(sh, strings(this.locale));
                            let _ = this.workspace.assign_slot_shader(layer_u16, col, sh, name);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(to_gpui_rgb(p.border))
                                .child(s.empty_slot_hint),
                        )
                        .into_any_element()
                };

                let v_ctx = view.clone();
                let cell = div()
                    .id(SharedString::from(format!("clip-cell-{layer_idx}-{col}")))
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .border_1()
                    .border_color(to_gpui_rgb(border_col))
                    .rounded(px(2.0))
                    .overflow_hidden()
                    .child(cell_inner)
                    .context_menu(move |menu, _, _| {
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
                    });

                cells = cells.child(cell);
            }

            layer_rows = layer_rows.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.border))
                    .child(layer_strip)
                    .child(cells),
            );
        }

        // Bottom Deck Switcher & Real Continuous A/B Crossfader
        let v_xf = view.clone();
        let v_xf_r = view.clone();
        let xf_pct = (arena.crossfader * 100.0).round() as u32;
        let xf_slider = recessed_slider(
            RecessedSliderSpec {
                elem_id: "deck-xfader",
                drag_id: ParamDragId::Crossfader,
                label: s.crossfader_label.into(),
                value_text: SharedString::from(format!("A {}% B", xf_pct)),
                norm: arena.crossfader,
                fill_color: p.primary,
                danger_mode: false,
                mod_source: crate::workspace::ModSource::None,
                mod_level: 0.0,
                track_height_px: 10.0,
                label_width_px: 92.0,
                value_width_px: 64.0,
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
            .h(px(28.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .px(px(8.0))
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
                            if arena.active_deck == 0 { p.popover } else { p.card },
                            if arena.active_deck == 0 {
                                p.foreground
                            } else {
                                p.muted_foreground
                            },
                            if arena.active_deck == 0 { p.primary } else { p.border },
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
                            if arena.active_deck == 1 { p.popover } else { p.card },
                            if arena.active_deck == 1 {
                                p.foreground
                            } else {
                                p.muted_foreground
                            },
                            if arena.active_deck == 1 { p.primary } else { p.border },
                            2.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.arena.active_deck = 1;
                            cx.notify();
                        })),
                    ),
            )
            .child(div().w(px(360.0)).child(xf_slider));

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .child(matrix_header)
            .child(layer_rows)
            .child(deck_footer)
    }

    // -------------------------------------------------------------------------
    // 4. BOTTOM DOCK PANE 1: GPU MONITORS + STEREO VU
    // -------------------------------------------------------------------------
    fn render_monitors_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;

        let fft_l = (0.35 + 0.55 * (arena.beat_phase * std::f32::consts::TAU).cos().abs())
            * arena.layer_strips[0].audio_level.max(0.2);
        let fft_r = (0.30 + 0.58 * (self.elapsed_sec * 4.2).sin().abs())
            * arena.layer_strips[1].audio_level.max(0.2);

        let prog_box = div()
            .relative()
            .flex_1()
            .h_full()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(if arena.blackout { p.destructive } else { p.primary }))
            .rounded(px(2.0))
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
                        .top(px(4.0))
                        .left(px(4.0))
                        .child(micro_badge(
                            s.blackout_active,
                            p.destructive,
                            p.destructive_foreground,
                            None,
                            2.0,
                        )),
                )
            })
            .when(arena.show_test_card, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .child(micro_badge(
                            s.test_card_badge,
                            p.preview,
                            p.preview_foreground,
                            None,
                            2.0,
                        )),
                )
            });

        let pvw_box = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.preview))
            .rounded(px(2.0))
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
            .bg(to_gpui_rgb(p.card))
            .p(px(6.0))
            .gap(px(5.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.primary))
                            .child(s.output_monitor),
                    )
                    .child(micro_badge(
                        s.armed_badge,
                        p.background,
                        p.signal_ok,
                        Some(p.border),
                        2.0,
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(5.0))
                    .child(prog_box)
                    .child(
                        v_flex()
                            .w(px(24.0))
                            .h_full()
                            .gap(px(2.0))
                            .child(stereo_vu_canvas(fft_l, fft_r, p).flex_1().w_full())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .text_center()
                                    .child(s.vu_label),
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
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.preview))
                            .child(s.preview_monitor),
                    )
                    .child(
                        compact_btn(
                            "pvw-take-btn",
                            if arena.take_active { "TAKE..." } else { s.trigger_btn },
                            p.primary,
                            p.primary_foreground,
                            p.primary,
                            2.0,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.start_take_transition();
                            cx.notify();
                        })),
                    ),
            )
            .child(pvw_box)
    }

    // -------------------------------------------------------------------------
    // 5. BOTTOM DOCK PANE 2: INSPECTOR (LAYER | COMPOSITION | NODE GRAPH)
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
                let layer_idx = arena.selected_layer.min(3);
                let strip = &arena.layer_strips[layer_idx];
                let layer_op = self
                    .workspace
                    .clip_matrix
                    .layer_opacity
                    .get(layer_idx)
                    .copied()
                    .unwrap_or(1.0);
                let fft_mod = (0.5 + 0.5 * (arena.beat_phase * std::f32::consts::TAU).sin()).clamp(0.0, 1.0);

                // Layer Transform sliders (all real draggable!)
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
                        mod_source: strip.mod_opacity,
                        mod_level: fft_mod,
                        track_height_px: 10.0,
                        label_width_px: 76.0,
                        value_width_px: 52.0,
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
                        mod_source: crate::workspace::ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 10.0,
                        label_width_px: 76.0,
                        value_width_px: 52.0,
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
                        mod_source: strip.mod_scale,
                        mod_level: fft_mod,
                        track_height_px: 10.0,
                        label_width_px: 76.0,
                        value_width_px: 52.0,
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
                        mod_source: strip.mod_rotation,
                        mod_level: fft_mod,
                        track_height_px: 10.0,
                        label_width_px: 76.0,
                        value_width_px: 52.0,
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

                let mut fx_list = v_flex().w_full().gap(px(4.0));
                for (fx_idx, fx) in arena.effects_stack.iter().enumerate() {
                    let active = !fx.bypassed;
                    let vf_mix = view.clone();
                    let vf_mix_r = view.clone();
                    let mix_slider = recessed_slider(
                        RecessedSliderSpec {
                            elem_id: &format!("fx-mix-{fx_idx}"),
                            drag_id: ParamDragId::EffectOpacity(fx_idx),
                            label: s.fx_opacity_label.into(),
                            value_text: SharedString::from(format!("{:.0}%", fx.opacity * 100.0)),
                            norm: fx.opacity,
                            fill_color: if active { p.signal_ok } else { p.border },
                            danger_mode: false,
                            mod_source: fx.mod_source,
                            mod_level: fft_mod,
                            track_height_px: 8.0,
                            label_width_px: 44.0,
                            value_width_px: 40.0,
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

                    fx_list = fx_list.child(
                        v_flex()
                            .w_full()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(2.0))
                            .px(px(6.0))
                            .py(px(4.0))
                            .gap(px(2.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(if active {
                                                p.foreground
                                            } else {
                                                p.muted_foreground
                                            }))
                                            .child(fx.name),
                                    )
                                    .child(
                                        compact_btn(
                                            format!("fx-tog-{fx_idx}"),
                                            if active { s.fx_active_label } else { s.fx_bypassed_label },
                                            if active { p.signal_ok } else { p.card },
                                            if active {
                                                p.signal_ok_foreground
                                            } else {
                                                p.muted_foreground
                                            },
                                            if active { p.signal_ok } else { p.border },
                                            2.0,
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
                            )
                            .child(mix_slider),
                    );
                }

                v_flex()
                    .id("insp-layer-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(6.0))
                    .overflow_y_scrollbar()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(s.video_transform),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.preview))
                                    .child(s.layer_names[layer_idx]),
                            ),
                    )
                    .child(sl_op)
                    .child(sl_px)
                    .child(sl_sc)
                    .child(sl_rot)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .pt(px(2.0))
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
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!(
                                        "{} WGSL",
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
                        value_text: SharedString::from(format!(
                            "{:.0}%",
                            arena.master_opacity * 100.0
                        )),
                        norm: arena.master_opacity,
                        fill_color: p.primary,
                        danger_mode: arena.master_opacity < 0.995,
                        mod_source: crate::workspace::ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 11.0,
                        label_width_px: 120.0,
                        value_width_px: 52.0,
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
                                    .text_color(to_gpui_rgb(p.signal_ok))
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
                                s.comp_tier0_pill,
                                p.background,
                                p.signal_ok,
                                Some(p.border),
                                2.0,
                            ))
                            .child(micro_badge(
                                s.comp_preflight_pill,
                                p.background,
                                p.signal_ok,
                                Some(p.border),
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
                            if sel { p.preview } else { p.background },
                            if sel { p.preview_foreground } else { p.secondary_foreground },
                            if sel { p.preview } else { p.border },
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
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.signal_ok))
                                    .child(s.ng_pull_eval),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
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
            .bg(to_gpui_rgb(p.card))
            .p(px(6.0))
            .gap(px(6.0))
            .child(tab_bar)
            .child(body)
    }

    // -------------------------------------------------------------------------
    // 6. BOTTOM DOCK PANE 3: CLIP TRANSPORT, PLAYHEAD, CUES & BEATLOOPR
    // -------------------------------------------------------------------------
    fn render_clip_transport_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let clip_title: SharedString = if let Some((l, c)) = arena.selected_clip {
            if let Some(sh) = self
                .workspace
                .clip_matrix
                .slot(l, c)
                .and_then(|sl| sl.shader_kind)
            {
                shader_full_title(sh, s).into()
            } else {
                format!("L{}-C{} ({})", l + 1, c + 1, s.no_clip_selected).into()
            }
        } else {
            s.no_clip_selected.into()
        };

        let mode_buttons = h_flex()
            .w_full()
            .gap(px(3.0))
            .child(
                compact_btn(
                    "pm-loop",
                    s.play_mode_loop,
                    if arena.clip_play_mode == ClipPlayMode::Loop {
                        p.preview
                    } else {
                        p.background
                    },
                    if arena.clip_play_mode == ClipPlayMode::Loop {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.border,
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
                    if arena.clip_play_mode == ClipPlayMode::Bounce {
                        p.preview
                    } else {
                        p.background
                    },
                    if arena.clip_play_mode == ClipPlayMode::Bounce {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.border,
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
                    if arena.clip_play_mode == ClipPlayMode::OneShot {
                        p.preview
                    } else {
                        p.background
                    },
                    if arena.clip_play_mode == ClipPlayMode::OneShot {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.border,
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
                        p.primary
                    } else {
                        p.background
                    },
                    if arena.clip_play_mode == ClipPlayMode::Pause || !arena.clip_playing {
                        p.primary_foreground
                    } else {
                        p.secondary_foreground
                    },
                    p.border,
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

        // BeatLoopr 1/4, 1/2, 1, 2
        let loopr_opts: [(u8, &str); 4] = [(1, "1/4"), (2, "1/2"), (3, "1"), (4, "2")];
        let mut loopr_row = h_flex().w_full().items_center().gap(px(3.0)).child(
            div()
                .w(px(58.0))
                .text_xs()
                .text_color(to_gpui_rgb(p.muted_foreground))
                .child(s.beat_loopr_label),
        );
        for (code, lbl) in loopr_opts {
            let active = arena.beat_loopr == Some(code);
            loopr_row = loopr_row.child(
                compact_btn(
                    format!("loopr-{code}"),
                    lbl,
                    if active { p.primary } else { p.background },
                    if active { p.primary_foreground } else { p.secondary_foreground },
                    if active { p.primary } else { p.border },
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

        // Cue 1..6
        let mut cue_row = h_flex().w_full().items_center().gap(px(3.0)).child(
            div()
                .w(px(58.0))
                .text_xs()
                .text_color(to_gpui_rgb(p.muted_foreground))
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
                        p.preview
                    } else if cue_pos.is_some() {
                        p.popover
                    } else {
                        p.background
                    },
                    if active {
                        p.preview_foreground
                    } else {
                        p.secondary_foreground
                    },
                    if cue_pos.is_some() { p.preview } else { p.border },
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
                mod_source: crate::workspace::ModSource::None,
                mod_level: 0.0,
                track_height_px: 10.0,
                label_width_px: 64.0,
                value_width_px: 48.0,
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
                fill_color: p.signal_ok,
                danger_mode: false,
                mod_source: crate::workspace::ModSource::None,
                mod_level: 0.0,
                track_height_px: 9.0,
                label_width_px: 64.0,
                value_width_px: 48.0,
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
                fill_color: p.signal_ok,
                danger_mode: false,
                mod_source: crate::workspace::ModSource::None,
                mod_level: 0.0,
                track_height_px: 9.0,
                label_width_px: 64.0,
                value_width_px: 48.0,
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

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.card))
            .p(px(6.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(clip_title),
                    )
                    .child(micro_badge(
                        s.bpm_sync_pill,
                        p.background,
                        p.preview,
                        Some(p.border),
                        2.0,
                    )),
            )
            .child(clip_timeline_canvas(arena, p).w_full().h(px(26.0)))
            .child(mode_buttons)
            .child(cue_row)
            .child(loopr_row)
            .child(sl_speed)
            .child(sl_in)
            .child(sl_out)
    }

    // -------------------------------------------------------------------------
    // 7. BOTTOM DOCK PANE 4: RESOURCE BROWSER & ADVANCED OUTPUT (2D SLICE CANVAS)
    // -------------------------------------------------------------------------
    fn render_browser_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let tab_idx = match arena.browser_tab {
            ArenaBrowserTab::Effects => 0,
            ArenaBrowserTab::Sources => 1,
            ArenaBrowserTab::Files => 2,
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
                        2 => ArenaBrowserTab::Files,
                        _ => ArenaBrowserTab::Outputs,
                    };
                    cx.notify();
                });
            })
            .child(Tab::new().label(s.tab_effects))
            .child(Tab::new().label(s.tab_sources))
            .child(Tab::new().label(s.tab_files))
            .child(Tab::new().label(s.tab_outputs));

        let query = self.search_input.read(cx).value().to_ascii_lowercase();

        let body: AnyElement = if arena.browser_tab == ArenaBrowserTab::Outputs {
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
                    mod_source: crate::workspace::ModSource::None,
                    mod_level: 0.0,
                    track_height_px: 9.0,
                    label_width_px: 88.0,
                    value_width_px: 44.0,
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
                    mod_source: crate::workspace::ModSource::None,
                    mod_level: 0.0,
                    track_height_px: 9.0,
                    label_width_px: 88.0,
                    value_width_px: 52.0,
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
                .gap(px(5.0))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.foreground))
                                .child(s.adv_output_title),
                        )
                        .child(
                            compact_btn(
                                "adv-reset-warp",
                                s.menu_new_slice,
                                p.background,
                                p.secondary_foreground,
                                p.border,
                                2.0,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.workspace.reset_slice_warp();
                                cx.notify();
                            })),
                        ),
                )
                .child(slice_mapping_canvas(slice, arena, p).w_full().flex_1().min_h(px(120.0)))
                .child(sl_blend)
                .child(sl_ox)
                .into_any_element()
        } else {
            let mut list = v_flex()
                .id("browser-list-scroll")
                .w_full()
                .flex_1()
                .min_h_0()
                .gap(px(3.0))
                .overflow_y_scrollbar();

            match arena.browser_tab {
                ArenaBrowserTab::Effects => {
                    for (idx, (name, kind)) in s.browser_effects.iter().enumerate() {
                        if !query.is_empty() && !name.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        let kind_id = idx as u8;
                        let is_enabled = arena
                            .effects_stack
                            .iter()
                            .any(|fx| fx.kind_id == kind_id && !fx.bypassed);
                        list = list.child(
                            h_flex()
                                .id(SharedString::from(format!("br-fx-{idx}")))
                                .w_full()
                                .h(px(28.0))
                                .bg(to_gpui_rgb(if is_enabled { p.popover } else { p.background }))
                                .border_1()
                                .border_color(to_gpui_rgb(if is_enabled { p.signal_ok } else { p.border }))
                                .rounded(px(2.0))
                                .px(px(8.0))
                                .justify_between()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workspace.toggle_or_add_effect(kind_id, name, kind);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgb(p.foreground))
                                        .child(*name),
                                )
                                .child(micro_badge(
                                    if is_enabled { s.fx_active_label } else { *kind },
                                    if is_enabled { p.signal_ok } else { p.card },
                                    if is_enabled {
                                        p.signal_ok_foreground
                                    } else {
                                        p.muted_foreground
                                    },
                                    None,
                                    2.0,
                                )),
                        );
                    }
                }
                ArenaBrowserTab::Sources | ArenaBrowserTab::Files => {
                    for (idx, (name, kind)) in s.browser_sources.iter().enumerate() {
                        if !query.is_empty() && !name.to_ascii_lowercase().contains(&query) {
                            continue;
                        }
                        let shader_id = match idx {
                            0 => 0,
                            1 => 1,
                            2 => 2,
                            3 => 3,
                            4 => 4,
                            _ => 5,
                        };
                        let thumb_opt = self.gpu.starter_thumbs[usize::from(shader_id)].clone();
                        list = list.child(
                            h_flex()
                                .id(SharedString::from(format!("br-src-{idx}")))
                                .w_full()
                                .h(px(34.0))
                                .bg(to_gpui_rgb(p.background))
                                .border_1()
                                .border_color(to_gpui_rgb(p.border))
                                .rounded(px(2.0))
                                .px(px(6.0))
                                .gap(px(8.0))
                                .justify_between()
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.mount_source_to_slot(shader_id, name);
                                    cx.notify();
                                }))
                                .when_some(thumb_opt, |this, frame_img| {
                                    this.child(
                                        img(ImageSource::Render(frame_img))
                                            .w(px(44.0))
                                            .h(px(24.0))
                                            .rounded(px(1.5))
                                            .object_fit(ObjectFit::Cover),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(to_gpui_rgb(p.foreground))
                                        .truncate()
                                        .child(*name),
                                )
                                .child(micro_badge(*kind, p.card, p.preview, Some(p.border), 2.0)),
                        );
                    }
                }
                ArenaBrowserTab::Outputs => {}
            }

            v_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .gap(px(5.0))
                .child(Input::new(&self.search_input).xsmall())
                .child(list)
                .child(
                    div()
                        .text_xs()
                        .text_color(to_gpui_rgb(p.muted_foreground))
                        .child(s.drop_import_hint),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.card))
            .p(px(6.0))
            .gap(px(5.0))
            .child(tab_bar)
            .child(body)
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
                    .border_color(to_gpui_rgb(p.border))
                    .child(micro_badge(k, p.background, p.primary, Some(p.border), 2.0))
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
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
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
                                    p.popover,
                                    p.secondary_foreground,
                                    p.border,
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
    // 8. FULL AUTHORING WORKSPACE (RESIZABLE PRO-STUDIO DOCK)
    // -------------------------------------------------------------------------
    fn render_authoring_workspace(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;

        let bottom_dock = h_resizable("studio-h-split")
            .child(
                resizable_panel()
                    .size(px(330.0))
                    .size_range(px(260.0)..px(520.0))
                    .child(self.render_monitors_pane(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(370.0))
                    .size_range(px(290.0)..px(560.0))
                    .child(self.render_inspector_pane(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(340.0))
                    .size_range(px(260.0)..px(500.0))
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
                    .size(px(390.0))
                    .size_range(px(280.0)..px(560.0))
                    .child(self.render_clip_matrix_panel(cx)),
            )
            .child(
                resizable_panel()
                    .size(px(430.0))
                    .size_range(px(250.0)..px(540.0))
                    .child(bottom_dock),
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
            .when(self.workspace.arena.show_shortcuts, |this| {
                this.child(self.render_shortcuts_overlay(cx))
            })
    }

    // -------------------------------------------------------------------------
    // 9. DEDICATED ON-AIR PERFORMANCE CONSOLE (ZERO AUTHORING CLUTTER)
    // -------------------------------------------------------------------------
    fn render_on_air_console(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.tr();
        let arena = &self.workspace.arena;
        let hotfix = self.workspace.hotfix;
        let snap = self.telemetry.latest();
        let view = cx.entity().clone();

        let safety_telemetry = format!(
            "{} · {:.1} FPS · {} 丢帧 · {}",
            self.gpu.adapter_name(),
            snap.fps,
            snap.dropped_frames,
            s.on_air_lock_badge
        );

        let header = h_flex()
            .w_full()
            .h(px(46.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_b_1()
            .border_color(to_gpui_rgb(p.border))
            .px(px(12.0))
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.0))
                    .when_some(self.logo_image.clone(), |this, logo| {
                        this.child(
                            img(ImageSource::Render(logo))
                                .w(px(22.0))
                                .h(px(22.0))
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.signal_ok))
                            .child(SharedString::from(safety_telemetry)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        compact_btn(
                            "onair-hotfix-btn",
                            s.hotfix_overlay_btn,
                            if hotfix.open { p.primary } else { p.popover },
                            if hotfix.open {
                                p.primary_foreground
                            } else {
                                p.secondary_foreground
                            },
                            if hotfix.open { p.primary } else { p.border },
                            3.0,
                        )
                        .min_h(px(34.0))
                        .px(px(10.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.workspace.hotfix.open {
                                this.workspace.hotfix.open = false;
                            } else {
                                this.workspace.open_hotfix_overlay();
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        compact_btn(
                            "onair-lang",
                            self.locale.toggle_label(),
                            p.popover,
                            p.secondary_foreground,
                            p.border,
                            3.0,
                        )
                        .min_h(px(34.0))
                        .px(px(8.0))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_locale(window, cx);
                        })),
                    )
                    .child(
                        compact_btn(
                            "onair-exit",
                            s.exit_on_air,
                            p.background,
                            p.secondary_foreground,
                            p.border,
                            3.0,
                        )
                        .min_h(px(34.0))
                        .px(px(10.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.exit_on_air();
                            cx.notify();
                        })),
                    ),
            );

        let fft_l = (0.35 + 0.55 * (arena.beat_phase * std::f32::consts::TAU).cos().abs())
            * arena.layer_strips[0].audio_level.max(0.2);
        let fft_r = (0.30 + 0.58 * (self.elapsed_sec * 4.2).sin().abs())
            * arena.layer_strips[1].audio_level.max(0.2);

        let v_onair_xf = view.clone();
        let v_onair_xfr = view.clone();
        let xf_slider = recessed_slider(
            RecessedSliderSpec {
                elem_id: "onair-xf",
                drag_id: ParamDragId::Crossfader,
                label: s.master_crossfader_label.into(),
                value_text: SharedString::from(format!("A {:.0}% B", arena.crossfader * 100.0)),
                norm: arena.crossfader,
                fill_color: p.primary,
                danger_mode: false,
                mod_source: crate::workspace::ModSource::None,
                mod_level: 0.0,
                track_height_px: 18.0,
                label_width_px: 108.0,
                value_width_px: 64.0,
                show_mod_badge: false,
            },
            p,
            s,
            move |val, _, cx| {
                v_onair_xf.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = val;
                    cx.notify();
                });
            },
            move |_, cx| {
                v_onair_xfr.update(cx, |this, cx| {
                    this.workspace.arena.crossfader = 0.5;
                    cx.notify();
                });
            },
            None,
        );

        let upper_hero = h_flex()
            .w_full()
            .h(px(310.0))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.border))
            .child(
                // Left: Big Program Monitor + Stereo VU
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_r_1()
                    .border_color(to_gpui_rgb(p.border))
                    .p(px(8.0))
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.primary))
                                    .child(s.program_hero_label),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!(
                                        "{:.1} FPS · {:.1}ms",
                                        snap.fps, self.gpu.last_render_ms
                                    ))),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .h_full()
                                    .bg(to_gpui_rgb(p.background))
                                    .border_1()
                                    .border_color(to_gpui_rgb(if arena.blackout {
                                        p.destructive
                                    } else {
                                        p.primary
                                    }))
                                    .rounded(px(2.0))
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
                                            div().absolute().top(px(6.0)).left(px(6.0)).child(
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
                                            div().absolute().top(px(6.0)).right(px(6.0)).child(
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
            )
            .child(
                // Center: Preview Monitor
                v_flex()
                    .w(px(380.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.card))
                    .border_r_1()
                    .border_color(to_gpui_rgb(p.border))
                    .p(px(8.0))
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.preview))
                            .child(s.preview_hero_label),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.preview))
                            .rounded(px(2.0))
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
                // Right: >=48px Live Show Controls
                v_flex()
                    .w(px(340.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(p.card))
                    .p(px(8.0))
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        compact_btn(
                            "onair-take",
                            s.take_big_btn,
                            p.primary,
                            p.primary_foreground,
                            p.primary,
                            3.0,
                        )
                        .w_full()
                        .min_h(px(56.0))
                        .text_sm()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workspace.start_take_transition();
                            cx.notify();
                        })),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.0))
                            .child(
                                compact_btn(
                                    "onair-blackout",
                                    s.blackout_big_btn,
                                    if arena.blackout { p.destructive } else { p.popover },
                                    if arena.blackout {
                                        p.destructive_foreground
                                    } else {
                                        p.foreground
                                    },
                                    if arena.blackout { p.destructive } else { p.border },
                                    3.0,
                                )
                                .flex_1()
                                .min_h(px(52.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.arena.blackout = !this.workspace.arena.blackout;
                                    cx.notify();
                                })),
                            )
                            .child(
                                compact_btn(
                                    "onair-freeze",
                                    s.freeze_big_btn,
                                    if arena.freeze_hold { p.preview } else { p.popover },
                                    if arena.freeze_hold {
                                        p.preview_foreground
                                    } else {
                                        p.foreground
                                    },
                                    if arena.freeze_hold { p.preview } else { p.border },
                                    3.0,
                                )
                                .flex_1()
                                .min_h(px(52.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.arena.freeze_hold =
                                        !this.workspace.arena.freeze_hold;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(3.0))
                            .px(px(8.0))
                            .py(px(10.0))
                            .child(xf_slider),
                    ),
            );

        // Scene Triggers (>=48px tall, clean quiet dark chrome, active column = terracotta)
        let mut scene_row = h_flex().w_full().gap(px(6.0));
        for col in 0..4u16 {
            let active = arena.active_column == Some(col);
            scene_row = scene_row.child(
                compact_btn(
                    format!("onair-scene-{col}"),
                    s.scene_names[usize::from(col)],
                    if active { p.primary } else { p.popover },
                    if active { p.primary_foreground } else { p.foreground },
                    if active { p.primary } else { p.border },
                    3.0,
                )
                .flex_1()
                .min_h(px(48.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.workspace.trigger_arena_column(col);
                    cx.notify();
                })),
            );
        }

        // 6 Loaded Visual Cards with REAL RTX 3050 GPU thumbnails
        let mut row1 = h_flex().w_full().flex_1().min_h_0().gap(px(6.0));
        let mut row2 = h_flex().w_full().flex_1().min_h_0().gap(px(6.0));
        let starter_coords: [(u16, u16, u8); 6] = [
            (0, 0, 0),
            (0, 1, 4),
            (1, 0, 1),
            (1, 1, 3),
            (2, 0, 2),
            (3, 0, 5),
        ];
        for (idx, (l, c, sh_id)) in starter_coords.into_iter().enumerate() {
            let active = self
                .workspace
                .clip_matrix
                .slot(l, c)
                .map(|sl| sl.active)
                .unwrap_or(false);
            let thumb_opt = self.gpu.starter_thumbs[usize::from(sh_id)].clone();
            let card = v_flex()
                .id(SharedString::from(format!("onair-vis-{idx}")))
                .flex_1()
                .h_full()
                .min_h(px(64.0))
                .bg(to_gpui_rgb(p.background))
                .border_1()
                .border_color(to_gpui_rgb(if active { p.primary } else { p.border }))
                .rounded(px(2.0))
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.workspace.trigger_clip_live(l, c);
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .when_some(thumb_opt, |this, img_arc| {
                            this.child(
                                img(ImageSource::Render(img_arc))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .w_full()
                        .h(px(22.0))
                        .flex_shrink_0()
                        .bg(to_gpui_rgb(if active { p.popover } else { p.card }))
                        .border_t_1()
                        .border_color(to_gpui_rgb(p.border))
                        .px(px(6.0))
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(if active { p.primary } else { p.foreground }))
                                .truncate()
                                .child(shader_title(sh_id, s)),
                        )
                        .child(micro_badge(
                            if active { "LIVE" } else { shader_codec(sh_id) },
                            if active { p.primary } else { p.background },
                            if active { p.primary_foreground } else { p.muted_foreground },
                            None,
                            2.0,
                        )),
                );
            if idx < 3 {
                row1 = row1.child(card);
            } else {
                row2 = row2.child(card);
            }
        }

        // 4 Large Read-Only Layer Faders (>=48px tall)
        let mut fader_list = v_flex().w_full().flex_1().min_h_0().gap(px(6.0));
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
            let v_lf = view.clone();
            let v_lfr = view.clone();
            let fader = compact_inline_fader(
                CompactFaderSpec {
                    elem_id: &format!("onair-fader-{layer_idx}"),
                    drag_id: ParamDragId::LayerOpacity(layer_idx),
                    norm: opacity,
                    fill_color: p.primary,
                    danger_mode: false,
                },
                p,
                move |val, _, cx| {
                    v_lf.update(cx, |this, cx| {
                        let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, val);
                        cx.notify();
                    });
                },
                move |_, cx| {
                    v_lfr.update(cx, |this, cx| {
                        let _ = this.workspace.clip_matrix.set_layer_opacity(layer_u16, 1.0);
                        cx.notify();
                    });
                },
            );

            fader_list = fader_list.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h(px(48.0))
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(3.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        div()
                            .w(px(78.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(s.layer_names[layer_idx]),
                    )
                    .child(fader)
                    .child(
                        div()
                            .w(px(38.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.secondary_foreground))
                            .text_right()
                            .child(SharedString::from(format!("{op_pct}%"))),
                    )
                    .child(
                        compact_btn(
                            format!("onair-lbyp-{layer_idx}"),
                            if strip.bypassed {
                                s.fx_bypassed_label
                            } else {
                                s.fx_active_label
                            },
                            if strip.bypassed { p.card } else { p.signal_ok },
                            if strip.bypassed {
                                p.muted_foreground
                            } else {
                                p.signal_ok_foreground
                            },
                            if strip.bypassed { p.border } else { p.signal_ok },
                            2.0,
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
            .min_h_0()
            .bg(to_gpui_rgb(p.card))
            .p(px(8.0))
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.scene_triggers_title),
            )
            .child(scene_row)
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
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
                            .child(row1)
                            .child(row2),
                    )
                    .child(
                        v_flex()
                            .w(px(450.0))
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
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.card))
            .border_t_1()
            .border_color(to_gpui_rgb(p.border))
            .px(px(12.0))
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(to_gpui_rgb(p.muted_foreground))
                    .child(s.on_air_lock_strip),
            )
            .child(micro_badge(
                s.comp_preflight_pill,
                p.background,
                p.signal_ok,
                Some(p.border),
                2.0,
            ));

        let mut root = v_flex()
            .id("onair-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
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
                .h(px(44.0))
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.popover))
                .border_b_1()
                .border_color(to_gpui_rgb(p.primary))
                .px(px(12.0))
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(to_gpui_rgb(p.foreground))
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
                                .text_color(to_gpui_rgb(p.signal_ok))
                                .child(SharedString::from(format!(
                                    "{}: dx={:+.1} dy={:+.1}px",
                                    s.hotfix_nudge_label, slice.offset_x_px, slice.offset_y_px
                                ))),
                        )
                        .child(
                            compact_btn("nudge-l", "◄", p.card, p.foreground, p.border, 2.0)
                                .min_h(px(30.0))
                                .px(px(8.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, -1.0, 0.0);
                                    cx.notify();
                                })),
                        )
                        .child(
                            compact_btn("nudge-u", "▲", p.card, p.foreground, p.border, 2.0)
                                .min_h(px(30.0))
                                .px(px(8.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 0.0, -1.0);
                                    cx.notify();
                                })),
                        )
                        .child(
                            compact_btn("nudge-d", "▼", p.card, p.foreground, p.border, 2.0)
                                .min_h(px(30.0))
                                .px(px(8.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 0.0, 1.0);
                                    cx.notify();
                                })),
                        )
                        .child(
                            compact_btn("nudge-r", "►", p.card, p.foreground, p.border, 2.0)
                                .min_h(px(30.0))
                                .px(px(8.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.workspace.nudge_slice_mapping(0, 1.0, 0.0);
                                    cx.notify();
                                })),
                        )
                        .child(micro_badge(
                            s.hotfix_confirmed_badge,
                            p.signal_ok,
                            p.signal_ok_foreground,
                            None,
                            2.0,
                        )),
                );
            } else {
                bar = bar.child(
                    compact_btn(
                        "onair-hotfix-confirm",
                        s.hotfix_confirm_btn,
                        p.primary,
                        p.primary_foreground,
                        p.primary,
                        3.0,
                    )
                    .min_h(px(32.0))
                    .px(px(10.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.confirm_hotfix_overlay();
                        cx.notify();
                    })),
                );
            }
            root = root.child(bar);
        }

        root.child(upper_hero).child(lower_deck).child(lock_strip)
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

        if !self.show_splash {
            self.gpu.render_tick(
                &self.workspace,
                &self.telemetry,
                self.elapsed_sec,
                self.workspace.arena.freeze_hold,
            );
        }
        // ZERO-LEAK ATLAS DISCIPLINE: drop superseded streaming RenderImages BEFORE painting new ones!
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

/// Launches the native GPU ShadCN Studio desktop window via `gpui` + `gpui-component`.
pub fn launch_native_studio(
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    window_title: String,
    startup: StartupMode,
    locale: Locale,
) {
    let mut gpu = GpuPreviewPipeline::new();
    gpu.render_tick(&workspace, &telemetry, 0.42, false);
    gpui::Application::new().run(move |cx: &mut App| {
        gpui_component::init(cx);
        sync_gpui_component_theme(&theme, cx);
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
                        StudioLaunchConfig {
                            theme,
                            workspace: workspace.clone(),
                            telemetry: telemetry.clone(),
                            gpu,
                            startup,
                            locale,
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
    fn shader_metadata_helpers_cover_all_six_starters() {
        let s = strings(Locale::ZhCn);
        for id in 0..6u8 {
            assert!(!shader_title(id, s).is_empty());
            assert!(!shader_full_title(id, s).is_empty());
            assert!(!shader_codec(id).is_empty());
        }
        assert_eq!(localized_blend_label(BlendMode::Multiply, s), s.blend_multiply);
    }
}
