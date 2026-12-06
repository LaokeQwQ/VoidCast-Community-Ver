//! Native GPU ShadCN Studio Window built on Zed's `gpui` + `gpui-component`.
//!
//! Zero WebView, Zero Chromium, Zero browser dependency (Redline R2).

use gpui::{
    div, prelude::*, px, rgb, size, App, Context, Render, Rgba, SharedString, Window, WindowBounds,
    WindowOptions,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::{h_flex, v_flex, Root};

use crate::telemetry::TelemetryBank;
use crate::theme::{Color, StudioTheme, ThemeMode};
use crate::workspace::{StudioMode, StudioWorkspace};

#[inline]
fn to_gpui_rgb(c: Color) -> Rgba {
    rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32))
}

/// Root GPUI view rendering the ShadCN Dark Studio / Warm Light VoidCast workspace.
pub struct VoidCastStudioView {
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
}

impl VoidCastStudioView {
    pub fn new(theme: StudioTheme, workspace: StudioWorkspace, telemetry: TelemetryBank) -> Self {
        Self {
            theme,
            workspace,
            telemetry,
        }
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;
        let r = self.theme.radius;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;

        let primary_btn_style = ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(p.primary).into())
            .foreground(to_gpui_rgb(p.primary_foreground).into())
            .hover(to_gpui_rgb(p.primary).into())
            .active(to_gpui_rgb(p.primary).into());

        let tally_btn_style = ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(if is_on_air { p.destructive } else { p.signal_ok }).into())
            .foreground(
                to_gpui_rgb(if is_on_air {
                    p.destructive_foreground
                } else {
                    p.signal_ok_foreground
                })
                .into(),
            )
            .hover(to_gpui_rgb(p.destructive).into())
            .active(to_gpui_rgb(p.destructive).into());

        let preview_btn_style = ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(p.preview).into())
            .foreground(to_gpui_rgb(p.preview_foreground).into())
            .hover(to_gpui_rgb(p.preview).into())
            .active(to_gpui_rgb(p.preview).into());

        let latest = self.telemetry.latest();
        let mode_label = if is_on_air { "ON-AIR LOCKED" } else { "AUTHORING" };
        let theme_label = match self.theme.mode {
            ThemeMode::DarkStudio => "Dark Studio",
            ThemeMode::WarmLight => "Warm Light",
        };

        let visible_slots = self.workspace.clip_matrix.visible_window(0, 8);

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.background))
            .text_color(to_gpui_rgb(p.foreground))
            .p(px(12.0))
            .gap(px(10.0))
            // Top Tally & Control Bar
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .bg(to_gpui_rgb(p.card))
                    .border_1()
                    .border_color(to_gpui_rgb(p.border))
                    .rounded(px(r.panel_px))
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(
                        h_flex()
                            .gap(px(10.0))
                            .items_center()
                            .child(div().text_lg().child("VoidCast Studio"))
                            .child(
                                Button::new("tally-pill")
                                    .custom(tally_btn_style)
                                    .label(mode_label),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!(
                                        "{:.1} FPS | {:.2} ms | VRAM {}/{} MB | {:.2} BPM",
                                        latest.fps,
                                        latest.frame_time_ms,
                                        latest.vram_used_mb,
                                        latest.vram_limit_mb,
                                        latest.bpm
                                    ))),
                            )
                            .child(
                                Button::new("toggle-theme")
                                    .custom(preview_btn_style)
                                    .label(theme_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.theme.toggle_mode();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("toggle-on-air")
                                    .custom(primary_btn_style)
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
            // Main Workspace Panels (Monitors + Virtualized Clip Matrix)
            .child(
                h_flex()
                    .flex_1()
                    .gap(px(10.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .bg(to_gpui_rgb(p.card))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.panel_px))
                            .p(px(12.0))
                            .gap(px(8.0))
                            .child(div().text_sm().child("Program / Preview / 4x4 Multiview Atlas"))
                            .child(
                                div()
                                    .flex_1()
                                    .bg(to_gpui_rgb(p.popover))
                                    .border_1()
                                    .border_color(to_gpui_rgb(p.border))
                                    .rounded(px(r.control_px))
                                    .p(px(12.0))
                                    .child(SharedString::from(format!(
                                        "SHM Drop-Oldest Monitors Ready ({} tiles) | Dock Lock={}",
                                        self.workspace.monitors.tiles.len(),
                                        self.workspace.tally.structural_locked
                                    ))),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .bg(to_gpui_rgb(p.card))
                            .border_1()
                            .border_color(to_gpui_rgb(p.border))
                            .rounded(px(r.panel_px))
                            .p(px(12.0))
                            .gap(px(8.0))
                            .child(SharedString::from(format!(
                                "Clip Matrix ({} virtualized slots, showing {} window slots)",
                                self.workspace.clip_matrix.total_slots(),
                                visible_slots.len()
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.muted_foreground))
                                    .child(SharedString::from(format!(
                                        "WGSL Buffer: {} | Graph Nodes: {} | Hit Target: {:.0}px",
                                        self.workspace.wgsl_editor.shader_name,
                                        self.workspace.node_graph.nodes.len(),
                                        self.workspace.tally.control_hit_target_px
                                    ))),
                            ),
                    ),
            )
    }
}

/// Launches the native GPU ShadCN Studio desktop window via `gpui` + `gpui-component`.
pub fn launch_native_studio(
    theme: StudioTheme,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
) {
    gpui::Application::new().run(move |cx: &mut App| {
        gpui_component::init(cx);
        let bounds =
            WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(1280.), px(800.)), cx));
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|_| VoidCastStudioView::new(theme, workspace.clone(), telemetry.clone()));
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
    });
}
