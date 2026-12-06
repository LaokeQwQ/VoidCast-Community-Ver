//! Native GPU ShadCN Studio Window built on Zed's `gpui` + `gpui-component`.
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).

use gpui::{
    div, prelude::*, px, rgb, size, App, Context, Div, FontWeight, Render, Rgba, SharedString,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{h_flex, v_flex, Root, Sizable as _};

use crate::telemetry::TelemetryBank;
use crate::theme::{Color, StudioPalette, StudioTheme, ThemeMode};
use crate::workspace::{StudioMode, StudioWorkspace};

const VISIBLE_LAYERS: usize = 4;
const VISIBLE_COLS: usize = 6;

#[derive(Clone, Copy)]
struct ClipDescriptor {
    title: &'static str,
    short_name: &'static str,
    codec: &'static str,
    vram_mb: u32,
}

#[derive(Clone, Copy)]
struct LayerMeta {
    name: &'static str,
    blend: &'static str,
}

const LAYER_META: [LayerMeta; VISIBLE_LAYERS] = [
    LayerMeta {
        name: "L1 MAIN",
        blend: "ADD",
    },
    LayerMeta {
        name: "L2 TUNNEL",
        blend: "SCREEN",
    },
    LayerMeta {
        name: "L3 FX OVER",
        blend: "ALPHA",
    },
    LayerMeta {
        name: "L4 TEXT",
        blend: "NORMAL",
    },
];

const CLIP_DECK: [[ClipDescriptor; VISIBLE_COLS]; VISIBLE_LAYERS] = [
    [
        ClipDescriptor {
            title: "01 · Cyber_Pulse_4K.hap",
            short_name: "Cyber_Pulse",
            codec: "HAP",
            vram_mb: 312,
        },
        ClipDescriptor {
            title: "02 · Neon_Grid_Loop.hap",
            short_name: "Neon_Grid",
            codec: "HAP",
            vram_mb: 284,
        },
        ClipDescriptor {
            title: "03 · Strobe_Matrix.wgsl",
            short_name: "Strobe_Mat",
            codec: "WGSL",
            vram_mb: 24,
        },
        ClipDescriptor {
            title: "04 · Stage_Riser_Cam.nv",
            short_name: "Stage_Riser",
            codec: "NVDEC",
            vram_mb: 190,
        },
        ClipDescriptor {
            title: "05 · Arena_Wash_4K.hap",
            short_name: "Arena_Wash",
            codec: "HAP Q",
            vram_mb: 410,
        },
        ClipDescriptor {
            title: "06 · Blackout_Hold.wgsl",
            short_name: "Blackout_Fx",
            codec: "WGSL",
            vram_mb: 8,
        },
    ],
    [
        ClipDescriptor {
            title: "07 · Plasma_Core_4K.hap",
            short_name: "Plasma_Core",
            codec: "HAP Q",
            vram_mb: 380,
        },
        ClipDescriptor {
            title: "02 · Laser_Tunnel_Q.hap",
            short_name: "Laser_Tunl",
            codec: "HAP Q",
            vram_mb: 344,
        },
        ClipDescriptor {
            title: "08 · Prism_Beams.wgsl",
            short_name: "Prism_Beams",
            codec: "WGSL",
            vram_mb: 18,
        },
        ClipDescriptor {
            title: "09 · DJ_Booth_Feed.nv",
            short_name: "DJ_Booth",
            codec: "NVDEC",
            vram_mb: 168,
        },
        ClipDescriptor {
            title: "10 · Horizon_Sweep.hap",
            short_name: "Horizon_Swp",
            codec: "HAP",
            vram_mb: 256,
        },
        ClipDescriptor {
            title: "11 · Sub_Bass_Ring.wgsl",
            short_name: "Sub_Bass",
            codec: "CHOP",
            vram_mb: 12,
        },
    ],
    [
        ClipDescriptor {
            title: "12 · Glitch_Tear_FX.wgsl",
            short_name: "Glitch_Tear",
            codec: "WGSL",
            vram_mb: 14,
        },
        ClipDescriptor {
            title: "13 · Chromatic_Shift.wgsl",
            short_name: "Chroma_Shft",
            codec: "WGSL",
            vram_mb: 16,
        },
        ClipDescriptor {
            title: "14 · Scanline_Mask.hap",
            short_name: "Scan_Mask",
            codec: "HAP",
            vram_mb: 142,
        },
        ClipDescriptor {
            title: "15 · Particle_Burst.wgsl",
            short_name: "Particle_Fx",
            codec: "WGSL",
            vram_mb: 32,
        },
        ClipDescriptor {
            title: "16 · Halftone_Pulse.wgsl",
            short_name: "Halftone_Fx",
            codec: "WGSL",
            vram_mb: 14,
        },
        ClipDescriptor {
            title: "17 · Vignette_Grade.wgsl",
            short_name: "Vignette_Fx",
            codec: "WGSL",
            vram_mb: 10,
        },
    ],
    [
        ClipDescriptor {
            title: "18 · VOIDCAST_Title.msdf",
            short_name: "Void_Title",
            codec: "MSDF",
            vram_mb: 22,
        },
        ClipDescriptor {
            title: "19 · BPM_Timecode.msdf",
            short_name: "BPM_Clock",
            codec: "MSDF",
            vram_mb: 16,
        },
        ClipDescriptor {
            title: "20 · Sponsor_Bug_4K.hap",
            short_name: "Sponsor_Bug",
            codec: "HAP",
            vram_mb: 96,
        },
        ClipDescriptor {
            title: "21 · Lower_Third_Cue.msdf",
            short_name: "Lower_3rd",
            codec: "MSDF",
            vram_mb: 18,
        },
        ClipDescriptor {
            title: "22 · Setlist_Ticker.msdf",
            short_name: "Setlist_Bar",
            codec: "MSDF",
            vram_mb: 14,
        },
        ClipDescriptor {
            title: "23 · Audio_FFT_Meter.wgsl",
            short_name: "FFT_Meter",
            codec: "CHOP",
            vram_mb: 12,
        },
    ],
];

#[inline]
fn to_gpui_rgb(c: Color) -> Rgba {
    rgb(((u32::from(c.r)) << 16) | ((u32::from(c.g)) << 8) | u32::from(c.b))
}

#[inline]
fn clip_info(layer: u16, col: u16) -> ClipDescriptor {
    let l = usize::from(layer).min(VISIBLE_LAYERS - 1);
    let c = usize::from(col).min(VISIBLE_COLS - 1);
    CLIP_DECK[l][c]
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
        .px(px(7.0))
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

fn kv_row(label: &str, value: impl Into<SharedString>, p: StudioPalette, value_color: Color) -> Div {
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .py(px(2.0))
        .child(
            div()
                .text_xs()
                .text_color(to_gpui_rgb(p.muted_foreground))
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(value_color))
                .child(value.into()),
        )
}

/// Root GPUI view rendering the ShadCN Dark Studio / Warm Light VoidCast workspace.
pub struct VoidCastStudioView {
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    program_clip: (u16, u16),
    preview_clip: (u16, u16),
    selected_layer: u16,
}

impl VoidCastStudioView {
    pub fn new(
        theme: StudioTheme,
        mut workspace: StudioWorkspace,
        telemetry: TelemetryBank,
    ) -> Self {
        let default_opacities = [1.0_f32, 0.82, 0.65, 0.40];
        for (idx, opacity) in default_opacities.iter().enumerate() {
            let _ = workspace.clip_matrix.set_layer_opacity(idx as u16, *opacity);
        }
        let _ = workspace.clip_matrix.trigger_slot(0, 0);
        Self {
            theme,
            workspace,
            telemetry,
            program_clip: (0, 0),
            preview_clip: (1, 1),
            selected_layer: 0,
        }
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

    fn render_tally_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;
        let latest = self.telemetry.latest();
        let theme_label = match self.theme.mode {
            ThemeMode::DarkStudio => "Dark Studio",
            ThemeMode::WarmLight => "Warm Light",
        };

        let mode_pill_bg = if is_on_air {
            p.destructive
        } else {
            p.signal_ok
        };
        let mode_pill_fg = if is_on_air {
            p.destructive_foreground
        } else {
            p.signal_ok_foreground
        };
        let mode_label = if is_on_air {
            "ON-AIR LOCKED"
        } else {
            "AUTHORING"
        };

        let theme_btn = Self::button_variant(cx, p.popover, p.secondary_foreground, Some(p.border));
        let cta_btn = Self::button_variant(cx, p.primary, p.primary_foreground, None);
        let tally_border = if is_on_air { p.destructive } else { p.border };

        h_flex()
            .w_full()
            .h(px(if is_on_air { 58.0 } else { 48.0 }))
            .justify_between()
            .items_center()
            .bg(to_gpui_rgb(p.card))
            .border_1()
            .border_color(to_gpui_rgb(tally_border))
            .rounded(px(r.panel_px))
            .px(px(12.0))
            .gap(px(8.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .bg(to_gpui_rgb(p.primary))
                            .text_color(to_gpui_rgb(p.primary_foreground))
                            .rounded(px(r.badge_px))
                            .px(px(8.0))
                            .py(px(3.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child("VOIDCAST"),
                    )
                    .child(pill(
                        "STUDIO CE",
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(pill(
                        mode_label,
                        mode_pill_bg,
                        mode_pill_fg,
                        None,
                        r.badge_px,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(pill(
                        "RTX 3050 · DX12",
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(pill(
                        format!("{:.1} FPS · {:.2} ms", latest.fps, latest.frame_time_ms),
                        p.popover,
                        p.foreground,
                        Some(p.signal_ok),
                        r.badge_px,
                    ))
                    .child(pill(
                        format!("VRAM {}/{} MB", latest.vram_used_mb, latest.vram_limit_mb),
                        p.popover,
                        p.secondary_foreground,
                        Some(p.border),
                        r.badge_px,
                    ))
                    .child(pill(
                        format!("{:.2} BPM · SYNC", latest.bpm),
                        p.popover,
                        p.foreground,
                        Some(p.preview),
                        r.badge_px,
                    ))
                    .child(pill(
                        "0 B/frame",
                        p.popover,
                        p.muted_foreground,
                        Some(p.border),
                        r.badge_px,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        Button::new("toggle-theme")
                            .small()
                            .custom(theme_btn)
                            .label(theme_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.theme.toggle_mode();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_h(px(if is_on_air { 48.0 } else { 30.0 }))
                            .flex()
                            .items_center()
                            .child(
                                Button::new("toggle-on-air")
                                    .custom(cta_btn)
                                    .small()
                                    .label(if is_on_air {
                                        "Exit On-Air"
                                    } else {
                                        "Go On-Air"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.workspace.mode == StudioMode::OnAir {
                                            this.workspace.exit_on_air();
                                        } else {
                                            let _ = this.workspace.enter_on_air();
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_stage_artwork_program(&self, p: StudioPalette, latest_gpu_ms: f32) -> Div {
        let bar_heights: [f32; 16] = [
            18.0, 34.0, 52.0, 40.0, 64.0, 72.0, 48.0, 76.0, 70.0, 54.0, 72.0, 44.0, 60.0, 36.0,
            50.0, 24.0,
        ];
        let mut bars_row = h_flex().items_end().justify_center().gap(px(4.0)).h(px(76.0));
        for (idx, h) in bar_heights.iter().enumerate() {
            let color = match idx % 4 {
                0 | 1 => p.primary,
                2 => p.preview,
                _ => p.signal_ok,
            };
            bars_row = bars_row.child(
                div()
                    .w(px(12.0))
                    .h(px(*h))
                    .bg(to_gpui_rgb(color))
                    .rounded(px(2.0)),
            );
        }

        v_flex()
            .flex_1()
            .w_full()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(self.theme.radius.control_px))
            .px(px(10.0))
            .py(px(6.0))
            .justify_between()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.primary))
                            .child("PGM LIVE · 3840x2160"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child("L1-L4 COMP"),
                    ),
            )
            .child(bars_row)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child(SharedString::from(format!(
                                "GPU {latest_gpu_ms:.2} ms · ZERO DROP"
                            ))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.signal_ok))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("DX12 PRESENT"),
                    ),
            )
    }

    fn render_stage_artwork_preview(&self, p: StudioPalette) -> Div {
        let tunnel_widths: [(f32, Color); 5] = [
            (280.0, p.border),
            (220.0, p.preview),
            (164.0, p.signal_ok),
            (112.0, p.preview),
            (64.0, p.primary),
        ];

        let mut stack = v_flex().items_center().justify_center().gap(px(5.0)).h(px(76.0));
        for (w, color) in tunnel_widths {
            stack = stack.child(
                div()
                    .w(px(w))
                    .h(px(8.0))
                    .bg(to_gpui_rgb(color))
                    .rounded(px(3.0)),
            );
        }

        v_flex()
            .flex_1()
            .w_full()
            .bg(to_gpui_rgb(p.background))
            .border_1()
            .border_color(to_gpui_rgb(p.border))
            .rounded(px(self.theme.radius.control_px))
            .px(px(10.0))
            .py(px(6.0))
            .justify_between()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.preview))
                            .child("PVW CUED · NEXT DECK"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child("XFADE 500ms"),
                    ),
            )
            .child(stack)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.muted_foreground))
                            .child("PRE-WARMED · 0.0ms STUTTER"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.preview))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("ARMED"),
                    ),
            )
    }

    fn render_monitors_row(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let latest = self.telemetry.latest();
        let pgm = clip_info(self.program_clip.0, self.program_clip.1);
        let pvw = clip_info(self.preview_clip.0, self.preview_clip.1);
        let take_variant = Self::button_variant(cx, p.preview, p.preview_foreground, None);

        let multiview_tiles = [
            ("L1 PGM", pgm.short_name, p.primary),
            ("L2 PVW", pvw.short_name, p.preview),
            ("L3 FX", "Glitch_Tear", p.border),
            ("L4 TXT", "Void_Title", p.border),
        ];

        let mut mv_row = h_flex().w_full().gap(px(6.0));
        for (tag, name, border_col) in multiview_tiles {
            mv_row = mv_row.child(
                v_flex()
                    .flex_1()
                    .h(px(58.0))
                    .bg(to_gpui_rgb(p.background))
                    .border_1()
                    .border_color(to_gpui_rgb(border_col))
                    .rounded(px(r.control_px))
                    .p(px(6.0))
                    .justify_between()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if border_col == p.border {
                                p.muted_foreground
                            } else {
                                border_col
                            }))
                            .child(tag),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(name),
                    ),
            );
        }

        h_flex()
            .w_full()
            .h(px(214.0))
            .gap(px(8.0))
            // 1. PROGRAM BUS
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.primary))
                    .rounded(px(r.panel_px))
                    .p(px(10.0))
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(pill(
                                "PROGRAM BUS",
                                p.primary,
                                p.primary_foreground,
                                None,
                                r.badge_px,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child("PGM · 4K60 · FREEZE-HOLD ARMED"),
                            ),
                    )
                    .child(self.render_stage_artwork_program(p, latest.gpu_time_ms))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(pgm.title),
                            )
                            .child(pill(
                                format!("{} · 60.0 FPS", pgm.codec),
                                p.popover,
                                p.primary,
                                Some(p.border),
                                r.badge_px,
                            )),
                    ),
            )
            // 2. PREVIEW BUS
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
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
                            .child(pill(
                                "PREVIEW BUS",
                                p.preview,
                                p.preview_foreground,
                                None,
                                r.badge_px,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child("PVW · CROSSFADE 500ms"),
                            ),
                    )
                    .child(self.render_stage_artwork_preview(p))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(pvw.title),
                            )
                            .child(
                                Button::new("take-transition")
                                    .xsmall()
                                    .custom(take_variant)
                                    .label("TAKE")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        std::mem::swap(&mut this.program_clip, &mut this.preview_clip);
                                        let _ = this.workspace.clip_matrix.trigger_slot(
                                            this.program_clip.0,
                                            this.program_clip.1,
                                        );
                                        this.selected_layer = this.program_clip.0;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // 3. OUTPUTS & 4x4 MULTIVIEW
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.panel_px))
                    .p(px(10.0))
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child("OUTPUTS & 4x4 MULTIVIEW"),
                            )
                            .child(pill(
                                "16 TILES READY",
                                p.popover,
                                p.secondary_foreground,
                                Some(p.border),
                                r.badge_px,
                            )),
                    )
                    .child(mv_row)
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(4.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .bg(to_gpui_rgb(p.popover))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.border))
                                    .rounded(px(r.control_px))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child("EDID-DP1 · 3840x2160@60"),
                                    )
                                    .child(pill(
                                        "ONLINE",
                                        p.signal_ok,
                                        p.signal_ok_foreground,
                                        None,
                                        r.badge_px,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .bg(to_gpui_rgb(p.popover))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.border))
                                    .rounded(px(r.control_px))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.foreground))
                                            .child("EDID-HDMI2 · 1920x1080@60"),
                                    )
                                    .child(pill(
                                        "ONLINE",
                                        p.signal_ok,
                                        p.signal_ok_foreground,
                                        None,
                                        r.badge_px,
                                    )),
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
                                    .text_color(to_gpui_rgb(p.signal_ok))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("SHM Ring: Drop-Oldest · 0ms Backpressure"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!(
                                        "{} slices",
                                        self.workspace.slices.len()
                                    ))),
                            ),
                    ),
            )
    }

    fn render_clip_matrix(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;
        let row_height = if is_on_air { 50.0 } else { 46.0 };
        let active_pg = clip_info(self.program_clip.0, self.program_clip.1);

        let mut rows = v_flex().w_full().gap(px(6.0));
        for layer_idx in 0..VISIBLE_LAYERS {
            let layer_u16 = layer_idx as u16;
            let meta = LAYER_META[layer_idx];
            let opacity = self
                .workspace
                .clip_matrix
                .layer_opacity
                .get(layer_idx)
                .copied()
                .unwrap_or(1.0);
            let pct = (opacity * 100.0).round() as u32;
            let bar_fill_w = (54.0 * opacity).clamp(4.0, 54.0);
            let is_selected_layer = self.selected_layer == layer_u16;

            let mixer_cell = h_flex()
                .w(px(238.0))
                .h(px(row_height))
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.popover))
                .border_1()
                .border_color(to_gpui_rgb(if is_selected_layer {
                    p.primary
                } else {
                    p.border
                }))
                .rounded(px(r.control_px))
                .px(px(8.0))
                .justify_between()
                .items_center()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(p.foreground))
                                .child(meta.name),
                        )
                        .child(pill(
                            meta.blend,
                            p.card,
                            p.muted_foreground,
                            Some(p.border),
                            r.badge_px,
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(54.0))
                                .h(px(6.0))
                                .bg(to_gpui_rgb(p.background))
                                .rounded(px(3.0))
                                .child(
                                    div()
                                        .w(px(bar_fill_w))
                                        .h(px(6.0))
                                        .bg(to_gpui_rgb(if layer_idx == 0 {
                                            p.primary
                                        } else {
                                            p.preview
                                        }))
                                        .rounded(px(3.0)),
                                ),
                        )
                        .child(
                            div()
                                .w(px(34.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(to_gpui_rgb(p.secondary_foreground))
                                .child(SharedString::from(format!("{pct}%"))),
                        ),
                );

            let mut pads_row = h_flex().flex_1().gap(px(6.0));
            for (col_idx, &clip) in CLIP_DECK[layer_idx].iter().enumerate() {
                let col_u16 = col_idx as u16;
                let is_pgm = self.program_clip == (layer_u16, col_u16);
                let is_pvw = self.preview_clip == (layer_u16, col_u16);

                let border_col = if is_pgm {
                    p.primary
                } else if is_pvw {
                    p.preview
                } else {
                    p.border
                };
                let badge_bg = if is_pgm {
                    p.primary
                } else if is_pvw {
                    p.preview
                } else {
                    p.card
                };
                let badge_fg = if is_pgm {
                    p.primary_foreground
                } else if is_pvw {
                    p.preview_foreground
                } else {
                    p.muted_foreground
                };
                let badge_text = if is_pgm {
                    "PGM"
                } else if is_pvw {
                    "PVW"
                } else {
                    clip.codec
                };

                let pad_id = SharedString::from(format!("clip-pad-{layer_idx}-{col_idx}"));
                let pad = v_flex()
                    .id(pad_id)
                    .flex_1()
                    .h(px(row_height))
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(border_col))
                    .rounded(px(r.control_px))
                    .px(px(7.0))
                    .py(px(4.0))
                    .justify_between()
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.workspace.clip_matrix.trigger_slot(layer_u16, col_u16);
                        if this.program_clip != (layer_u16, col_u16) {
                            this.preview_clip = this.program_clip;
                            this.program_clip = (layer_u16, col_u16);
                        }
                        this.selected_layer = layer_u16;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .truncate()
                                    .child(clip.short_name),
                            )
                            .child(pill(badge_text, badge_bg, badge_fg, None, r.badge_px)),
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
                                    .child(clip.codec),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!("{} MB", clip.vram_mb))),
                            ),
                    );
                pads_row = pads_row.child(pad);
            }

            rows = rows.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.0))
                    .child(mixer_cell)
                    .child(pads_row),
            );
        }

        v_flex()
            .w_full()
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
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(SharedString::from(format!(
                                        "CLIP MATRIX · {} VIRTUALIZED SLOTS (ACTIVE 4x6)",
                                        self.workspace.clip_matrix.total_slots()
                                    ))),
                            )
                            .child(pill(
                                format!("ACTIVE: {}", active_pg.short_name),
                                p.primary,
                                p.primary_foreground,
                                None,
                                r.badge_px,
                            )),
                    )
                    .child(if is_on_air {
                        pill(
                            "HIT TARGET >=48px · TOPOLOGY LOCKED",
                            p.destructive,
                            p.destructive_foreground,
                            None,
                            r.badge_px,
                        )
                    } else {
                        pill(
                            "CLICK PAD TO TRIGGER PGM",
                            p.popover,
                            p.muted_foreground,
                            Some(p.border),
                            r.badge_px,
                        )
                    }),
            )
            .child(rows)
    }

    fn render_lower_dock_row(&self) -> Div {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;
        let latest = self.telemetry.latest();
        let active_pg = clip_info(self.program_clip.0, self.program_clip.1);
        let selected_meta = LAYER_META[usize::from(self.selected_layer).min(VISIBLE_LAYERS - 1)];
        let selected_opacity = self
            .workspace
            .clip_matrix
            .layer_opacity
            .get(usize::from(self.selected_layer))
            .copied()
            .unwrap_or(1.0);

        let graph_nodes = [
            ("[TOP] HAP Src", "COOKED 0.28ms", p.primary),
            ("[TOP] WGSL FX", "COOKED 0.41ms", p.primary),
            ("[TOP] Comp", "COOKED 0.19ms", p.preview),
            ("[OUT] EDID Out", "LIVE 60Hz", p.signal_ok),
        ];
        let mut chain_row = h_flex().w_full().items_center().gap(px(4.0));
        for (idx, (title, timing, accent)) in graph_nodes.iter().enumerate() {
            if idx > 0 {
                chain_row = chain_row.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.muted_foreground))
                        .child("->"),
                );
            }
            chain_row = chain_row.child(
                v_flex()
                    .flex_1()
                    .bg(to_gpui_rgb(p.popover))
                    .border_1()
                    .border_color(to_gpui_rgb(*accent))
                    .rounded(px(r.control_px))
                    .p(px(7.0))
                    .gap(px(4.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(p.foreground))
                            .truncate()
                            .child(*title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(to_gpui_rgb(*accent))
                            .truncate()
                            .child(*timing),
                    ),
            );
        }

        let lock_badge = if is_on_air {
            pill(
                "LOCKED · ON-AIR",
                p.destructive,
                p.destructive_foreground,
                None,
                r.badge_px,
            )
        } else {
            pill(
                "PULL-EVAL ACTIVE",
                p.signal_ok,
                p.signal_ok_foreground,
                None,
                r.badge_px,
            )
        };

        h_flex()
            .w_full()
            .flex_1()
            .gap(px(8.0))
            // 1. Pull-Based Lazy RenderGraph
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.panel_px))
                    .p(px(10.0))
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child("PULL-BASED LAZY RENDERGRAPH"),
                            )
                            .child(lock_badge),
                    )
                    .child(chain_row)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .gap(px(6.0))
                            .child(pill(
                                "[CHOP] Audio FFT 60Hz",
                                p.preview,
                                p.preview_foreground,
                                None,
                                r.badge_px,
                            ))
                            .child(pill(
                                "[TOP] Idle Branch · LAZY SKIPPED 0.00ms",
                                p.popover,
                                p.muted_foreground,
                                Some(p.border),
                                r.badge_px,
                            )),
                    ),
            )
            // 2. WGSL Shader Buffer
            .child(
                v_flex()
                    .w(px(385.0))
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.panel_px))
                    .p(px(10.0))
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child(SharedString::from(format!(
                                        "WGSL · {}",
                                        self.workspace.wgsl_editor.shader_name
                                    ))),
                            )
                            .child(pill(
                                if is_on_air {
                                    "READ-ONLY · 0.0ms Stutter"
                                } else {
                                    "Pre-Compiled · 0.0ms Stutter"
                                },
                                p.signal_ok,
                                p.signal_ok_foreground,
                                None,
                                r.badge_px,
                            )),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .flex_1()
                            .bg(to_gpui_rgb(p.background))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.control_px))
                            .p(px(8.0))
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.primary))
                                    .child("@fragment fn fs_main(@location(0) uv: vec2<f32>)"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.preview))
                                    .child("    -> @location(0) vec4<f32> {"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.secondary_foreground))
                                    .child("  let pulse = sin(u_clock.bpm_phase * 6.2831);"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.signal_ok))
                                    .child("  return vec4<f32>(uv, 0.25 + pulse * 0.1, 1.0);"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.preview))
                                    .child("}"),
                            ),
                    ),
            )
            // 3. Inspector Panel
            .child(
                v_flex()
                    .w(px(300.0))
                    .h_full()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(if is_on_air { p.destructive } else { p.border }))
                    .rounded(px(r.panel_px))
                    .p(px(10.0))
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(p.foreground))
                                    .child("INSPECTOR"),
                            )
                            .child(pill(
                                if is_on_air {
                                    "LOCKED"
                                } else {
                                    selected_meta.name
                                },
                                if is_on_air { p.destructive } else { p.primary },
                                if is_on_air {
                                    p.destructive_foreground
                                } else {
                                    p.primary_foreground
                                },
                                None,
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
                            .px(px(8.0))
                            .py(px(6.0))
                            .gap(px(2.0))
                            .child(kv_row("Active Clip", active_pg.short_name, p, p.foreground))
                            .child(kv_row(
                                "Opacity",
                                format!("{:.0}% ({})", selected_opacity * 100.0, selected_meta.blend),
                                p,
                                p.primary,
                            ))
                            .child(kv_row("Scale / Mapping", "100.0% · 3840x2160", p, p.foreground))
                            .child(kv_row("Crossfade", "500 ms · Cubic Ease", p, p.preview))
                            .child(kv_row(
                                "VRAM Budget",
                                format!(
                                    "{} / {} MB ({:.0}%)",
                                    latest.vram_used_mb,
                                    latest.vram_limit_mb,
                                    latest.vram_ratio() * 100.0
                                ),
                                p,
                                p.signal_ok,
                            )),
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
                                    .child(if is_on_air {
                                        "Hot-Fix Overlay: Standby"
                                    } else {
                                        "Edit Lock: Unlocked"
                                    }),
                            )
                            .child(pill(
                                "Pre-Flight: ALL PASS",
                                p.signal_ok,
                                p.signal_ok_foreground,
                                None,
                                r.badge_px,
                            )),
                    ),
            )
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
            .p(px(10.0))
            .gap(px(8.0))
            .child(self.render_tally_bar(cx))
            .child(self.render_monitors_row(cx))
            .child(self.render_clip_matrix(cx))
            .child(self.render_lower_dock_row())
    }
}

/// Launches the native GPU ShadCN Studio desktop window via `gpui` + `gpui-component`.
pub fn launch_native_studio(
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    window_title: String,
) {
    gpui::Application::new().run(move |cx: &mut App| {
        gpui_component::init(cx);
        let bounds =
            WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(1280.), px(800.)), cx));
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
                let view = cx.new(|_| {
                    VoidCastStudioView::new(theme, workspace.clone(), telemetry.clone())
                });
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
    });
}
