//! Pro-Studio ShadCN × Resolume Arena Custom Interactive Widgets (`gpui::canvas` + `on_drag_move`).
//!
//! Zero fake static `div` bars:
//! - Continuous drag recessed parameter sliders (mouse-down jump, `on_drag_move`, `Shift` = 0.1x
//!   fine precision, right-click or double-click reset to default, clickable modulation dot)
//! - Hardware 4x MSAA `gpui::canvas` Stereo L/R Audio VU Meter
//! - Hardware 4x MSAA `gpui::canvas` Pull-Based Bezier Node Graph (wired to `NodeGraphCanvas`)
//! - Hardware 4x MSAA `gpui::canvas` 2D Advanced Output Slice Warp & Edge-Blend Preview
//! - Hardware 4x MSAA `gpui::canvas` Clip Transport Playhead & In/Out Trim Scrub Bar

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{
    canvas, div, point, prelude::*, px, size, App, BorderStyle, Bounds, Context, Empty,
    FontWeight, MouseButton, PathBuilder, Pixels, Point, Render, SharedString, Window,
};
use gpui_component::h_flex;

use crate::i18n::Strings;
use crate::theme::{to_gpui_hsla, to_gpui_rgb, Color, StudioPalette};
use crate::workspace::{
    ArenaDeckState, GraphNodeKind, ModSource, NodeGraphCanvas, OutputSlice,
};

/// Unique identifier for continuous drag parameter sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamDragId {
    MasterOpacity,
    Crossfader,
    LayerOpacity(usize),
    LayerAudio(usize),
    LayerAutoTrans(usize),
    LayerScale(usize),
    LayerPosX(usize),
    LayerPosY(usize),
    LayerRotZ(usize),
    EffectOpacity(usize),
    EffectParam(usize),
    ClipSpeed,
    ClipIn,
    ClipOut,
    EdgeBlend,
    SliceOffsetX,
    SliceOffsetY,
    ClipPlayhead,
}

/// Extracts `f32` logical pixels from `gpui::Pixels`.
#[inline]
fn px_f(p: Pixels) -> f32 {
    f32::from(p)
}

/// Active drag state tracked by GPUI during continuous horizontal parameter dragging.
pub struct DragParam {
    pub id: ParamDragId,
    pub fine_norm: AtomicU32,
    pub last_x_bits: AtomicU32,
}

impl DragParam {
    pub fn new(id: ParamDragId, initial_norm: f32) -> Self {
        Self {
            id,
            fine_norm: AtomicU32::new(initial_norm.clamp(0.0, 1.0).to_bits()),
            last_x_bits: AtomicU32::new((-1.0_f32).to_bits()),
        }
    }

    pub fn step(&self, cursor_x: f32, bounds: Bounds<Pixels>, shift: bool) -> f32 {
        let left = px_f(bounds.left());
        let width = px_f(bounds.size.width).max(1.0);
        let prev_x = f32::from_bits(self.last_x_bits.load(Ordering::Relaxed));
        let next_norm = if prev_x >= 0.0 && shift {
            let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
            let delta = ((cursor_x - prev_x) / width) * 0.1;
            (cur + delta).clamp(0.0, 1.0)
        } else {
            ((cursor_x - left) / width).clamp(0.0, 1.0)
        };
        self.fine_norm.store(next_norm.to_bits(), Ordering::Relaxed);
        self.last_x_bits.store(cursor_x.to_bits(), Ordering::Relaxed);
        next_norm
    }
}

/// Invisible drag ghost so cursor stays clean while dragging sliders.
pub struct EmptyDragGhost;

impl Render for EmptyDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Configuration for a Resolume-style recessed continuous horizontal parameter slider.
pub struct RecessedSliderSpec<'a> {
    pub elem_id: &'a str,
    pub drag_id: ParamDragId,
    pub label: SharedString,
    pub value_text: SharedString,
    pub norm: f32,
    pub fill_color: Color,
    pub danger_mode: bool,
    pub mod_source: ModSource,
    pub mod_level: f32,
    pub track_height_px: f32,
    pub label_width_px: f32,
    pub value_width_px: f32,
    pub show_mod_badge: bool,
}

/// Callback type for cycling parameter modulation sources.
pub type CycleModCallback = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Configuration for a compact inline fader without label.
pub struct CompactFaderSpec<'a> {
    pub elem_id: &'a str,
    pub drag_id: ParamDragId,
    pub norm: f32,
    pub fill_color: Color,
    pub danger_mode: bool,
}

/// Renders a real continuous-drag recessed horizontal parameter slider:
/// - Left mouse down jumps immediately to cursor position
/// - Dragging updates continuously (`Shift` = 0.1× precision)
/// - Right-click or double-click resets to default
/// - Optional clickable modulation badge (`FFT` / `BPM` / `LFO` / `ENV`)
pub fn recessed_slider(
    spec: RecessedSliderSpec<'_>,
    p: StudioPalette,
    s: &Strings,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
    on_cycle_mod: Option<CycleModCallback>,
) -> gpui::Div {
    let norm = spec.norm.clamp(0.0, 1.0);
    let fill = if spec.danger_mode {
        p.destructive
    } else {
        spec.fill_color
    };
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);
    let drag_id = spec.drag_id;

    let mut track = div()
        .id(SharedString::from(format!("slider-trk-{}", spec.elem_id)))
        .relative()
        .flex_1()
        .h(px(spec.track_height_px))
        .bg(to_gpui_rgb(p.background))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode {
            p.destructive
        } else {
            p.border
        }))
        .rounded(px(2.0))
        .overflow_hidden()
        .cursor_ew_resize()
        // Prepaint canvas captures exact track bounds for immediate click-jump
        .child({
            let bounds_cell = Rc::clone(&track_bounds);
            canvas(
                move |bounds, _, _| {
                    bounds_cell.set(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        })
        // Main filled bar
        .child(
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(to_gpui_rgb(fill)),
        );

    // Optional live modulation indicator line at top edge of track
    if spec.mod_source != ModSource::None {
        let mod_pos = (norm + (spec.mod_level - 0.5) * 0.25).clamp(0.0, 1.0);
        track = track.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h(px(2.0))
                .w(gpui::relative(mod_pos))
                .bg(to_gpui_rgb(p.preview)),
        );
    }

    // Crisp hairline thumb notch at current value
    track = track.child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(gpui::relative((norm - 0.008).clamp(0.0, 0.985)))
            .w(px(2.0))
            .bg(to_gpui_rgb(p.foreground)),
    );

    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_reset_dbl = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    let track = track
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_for_down.get();
            let bw = px_f(b.size.width);
            if bw > 1.0 {
                let n = ((px_f(ev.position.x) - px_f(b.left())) / bw).clamp(0.0, 1.0);
                on_change_down(n, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            on_reset_right(window, cx);
        })
        .on_click(move |ev, window, cx| {
            if ev.click_count() >= 2 {
                on_reset_dbl(window, cx);
            }
        })
        .on_drag(DragParam::new(drag_id, norm), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == drag_id {
                let n = drag.step(px_f(ev.event.position.x), ev.bounds, ev.event.modifiers.shift);
                on_change_drag(n, window, cx);
            }
        });

    let mut row = h_flex()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .py(px(1.5));

    if spec.label_width_px > 0.0 {
        row = row.child(
            div()
                .w(px(spec.label_width_px))
                .flex_shrink_0()
                .text_xs()
                .text_color(to_gpui_rgb(p.muted_foreground))
                .truncate()
                .child(spec.label),
        );
    }

    row = row.child(track);

    if spec.show_mod_badge {
        let active_mod = spec.mod_source != ModSource::None;
        let mod_text = spec.mod_source.short_label(s);
        let mut badge = div()
            .id(SharedString::from(format!("slider-mod-{}", spec.elem_id)))
            .px(px(4.0))
            .py(px(1.0))
            .rounded(px(2.0))
            .border_1()
            .border_color(to_gpui_rgb(if active_mod { p.preview } else { p.border }))
            .bg(to_gpui_rgb(if active_mod { p.popover } else { p.background }))
            .text_color(to_gpui_rgb(if active_mod {
                p.preview
            } else {
                p.muted_foreground
            }))
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .flex_shrink_0()
            .child(mod_text);
        if let Some(cb) = on_cycle_mod {
            badge = badge.cursor_pointer().on_click(move |_, window, cx| {
                cb(window, cx);
            });
        }
        row = row.child(badge);
    }

    if spec.value_width_px > 0.0 {
        row = row.child(
            div()
                .w(px(spec.value_width_px))
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(if spec.danger_mode {
                    p.destructive
                } else {
                    p.secondary_foreground
                }))
                .text_right()
                .truncate()
                .child(spec.value_text),
        );
    }

    row
}

/// Renders a compact inline horizontal fader without label (used inside Layer Strip `V` / `A`).
pub fn compact_inline_fader(
    spec: CompactFaderSpec<'_>,
    p: StudioPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let norm = spec.norm.clamp(0.0, 1.0);
    let fill = if spec.danger_mode {
        p.destructive
    } else {
        spec.fill_color
    };
    let drag_id = spec.drag_id;
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);

    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    div()
        .id(SharedString::from(format!("inline-fader-{}", spec.elem_id)))
        .relative()
        .flex_1()
        .h(px(12.0))
        .bg(to_gpui_rgb(p.background))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode { p.destructive } else { p.border }))
        .rounded(px(2.0))
        .overflow_hidden()
        .cursor_ew_resize()
        .child({
            let bounds_cell = Rc::clone(&track_bounds);
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        })
        .child(
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(to_gpui_rgb(fill)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui::relative((norm - 0.015).clamp(0.0, 0.97)))
                .w(px(2.0))
                .bg(to_gpui_rgb(p.foreground)),
        )
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_for_down.get();
            let bw = px_f(b.size.width);
            if bw > 1.0 {
                let n = ((px_f(ev.position.x) - px_f(b.left())) / bw).clamp(0.0, 1.0);
                on_change_down(n, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            on_reset_right(window, cx);
        })
        .on_drag(DragParam::new(drag_id, norm), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == drag_id {
                let n = drag.step(px_f(ev.event.position.x), ev.bounds, ev.event.modifiers.shift);
                on_change_drag(n, window, cx);
            }
        })
}

/// Hardware 4x MSAA `gpui::canvas` Stereo L/R Audio VU Meter.
pub fn stereo_vu_canvas(
    left_level: f32,
    right_level: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let left_lvl = left_level.clamp(0.0, 1.0);
    let right_lvl = right_level.clamp(0.0, 1.0);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _cx| {
            let w = px_f(bounds.size.width).max(12.0);
            let h = px_f(bounds.size.height).max(24.0);
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());

            // Recessed background
            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.background),
                px(1.0),
                to_gpui_hsla(p.border),
                BorderStyle::Solid,
            ));

            let pad = 3.0;
            let gap = 3.0;
            let bar_w = ((w - pad * 2.0 - gap) * 0.5).max(3.0);
            let bar_h = (h - pad * 2.0).max(8.0);
            let segments = 14usize;
            let seg_gap = 1.5;
            let seg_h = ((bar_h - seg_gap * (segments as f32 - 1.0)) / segments as f32).max(1.5);

            for (ch_idx, level) in [left_lvl, right_lvl].into_iter().enumerate() {
                let bx = x0 + pad + (ch_idx as f32) * (bar_w + gap);
                let active_segs = (level * segments as f32).round() as usize;
                for seg in 0..segments {
                    let sy = y0 + pad + (segments - 1 - seg) as f32 * (seg_h + seg_gap);
                    let ratio = (seg + 1) as f32 / segments as f32;
                    let lit = seg < active_segs;
                    let color = if !lit {
                        p.card
                    } else if ratio > 0.85 {
                        p.destructive
                    } else if ratio > 0.65 {
                        p.primary
                    } else {
                        p.signal_ok
                    };
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(bx), px(sy)), size(px(bar_w), px(seg_h))),
                        to_gpui_hsla(color),
                    ));
                }
            }
        },
    )
}

/// Hardware 4x MSAA `gpui::canvas` Pull-Based Node Graph rendering `NodeGraphCanvas` + smooth
/// cubic Bezier wires + animated cooking dashes + typed ports.
pub fn node_graph_canvas(
    graph: &NodeGraphCanvas,
    beat_phase: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let nodes = graph.nodes.clone();
    let edges = graph.edges.clone();
    let selected = graph.selected_node;
    let pulse = (beat_phase * std::f32::consts::TAU).sin() * 0.5 + 0.5;

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _cx| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(120.0);
            let h = px_f(bounds.size.height).max(80.0);

            // Recessed canvas backdrop
            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.background),
                px(1.0),
                to_gpui_hsla(p.border),
                BorderStyle::Solid,
            ));

            // Subtle alignment dot grid
            let step = 22.0;
            let mut gx = x0 + 12.0;
            while gx < x0 + w - 8.0 {
                let mut gy = y0 + 12.0;
                while gy < y0 + h - 8.0 {
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(gx), px(gy)), size(px(1.5), px(1.5))),
                        to_gpui_hsla(p.border),
                    ));
                    gy += step;
                }
                gx += step;
            }

            // Scale node coordinates gracefully into canvas width/height
            let scale_x = (w / 460.0).clamp(0.65, 1.35);
            let scale_y = (h / 220.0).clamp(0.65, 1.35);
            let node_w = 104.0 * scale_x;
            let node_h = 38.0 * scale_y;

            let node_rect = |nx: f32, ny: f32| -> Bounds<Pixels> {
                let px_x = (x0 + nx * scale_x).min(x0 + w - node_w - 6.0).max(x0 + 6.0);
                let px_y = (y0 + ny * scale_y).min(y0 + h - node_h - 6.0).max(y0 + 6.0);
                Bounds::new(point(px(px_x), px(px_y)), size(px(node_w), px(node_h)))
            };

            // Paint smooth cubic Bezier wires first
            for edge in &edges {
                let from = nodes.iter().find(|n| n.id == edge.from_node);
                let to = nodes.iter().find(|n| n.id == edge.to_node);
                if let (Some(a), Some(b)) = (from, to) {
                    let ra = node_rect(a.x, a.y);
                    let rb = node_rect(b.x, b.y);
                    let p_out = point(ra.right(), ra.center().y);
                    let p_in = point(rb.left(), rb.center().y);
                    let dx = (px_f(p_in.x) - px_f(p_out.x)).abs() * 0.48 + 20.0;
                    let c1 = point(px(px_f(p_out.x) + dx), p_out.y);
                    let c2 = point(px(px_f(p_in.x) - dx), p_in.y);

                    let wire_color = if a.kind == GraphNodeKind::Chop {
                        p.signal_ok
                    } else {
                        p.preview
                    };
                    let mut pb = PathBuilder::stroke(px(2.0));
                    pb.move_to(p_out);
                    pb.cubic_bezier_to(p_in, c1, c2);
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, to_gpui_hsla(wire_color));
                    }

                    // Dashed cooking overlay wire
                    let dash_on = 5.0 + pulse * 2.0;
                    let mut pb_dash = PathBuilder::stroke(px(1.5)).dash_array(&[px(dash_on), px(5.0)]);
                    pb_dash.move_to(p_out);
                    pb_dash.cubic_bezier_to(p_in, c1, c2);
                    if let Ok(path) = pb_dash.build() {
                        window.paint_path(path, to_gpui_hsla(p.foreground));
                    }
                }
            }

            // Paint nodes & typed ports
            let font = gpui::font("Inter");
            for node in &nodes {
                let rect = node_rect(node.x, node.y);
                let is_sel = selected == Some(node.id);
                let accent = match node.kind {
                    GraphNodeKind::Top => p.preview,
                    GraphNodeKind::Chop => p.signal_ok,
                    GraphNodeKind::Compute => p.primary,
                    GraphNodeKind::Output => p.primary,
                };
                window.paint_quad(gpui::quad(
                    rect,
                    px(3.0),
                    to_gpui_hsla(p.card),
                    px(if is_sel { 1.5 } else { 1.0 }),
                    to_gpui_hsla(if is_sel { p.preview } else { p.border }),
                    BorderStyle::Solid,
                ));
                // Top accent bar
                window.paint_quad(gpui::fill(
                    Bounds::new(rect.origin, size(rect.size.width, px(3.0))),
                    to_gpui_hsla(accent),
                ));
                // Typed input/output ports
                let port_sz = size(px(6.0), px(6.0));
                if node.kind != GraphNodeKind::Top {
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(px_f(rect.left()) - 3.0), px(px_f(rect.center().y) - 3.0)),
                            port_sz,
                        ),
                        to_gpui_hsla(accent),
                    ));
                }
                if node.kind != GraphNodeKind::Output {
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(px_f(rect.right()) - 3.0), px(px_f(rect.center().y) - 3.0)),
                            port_sz,
                        ),
                        to_gpui_hsla(accent),
                    ));
                }
                // Crisp node title via TextSystem
                let label: SharedString = node.title.clone().into();
                let run = gpui::TextRun {
                    len: label.len(),
                    font: font.clone(),
                    color: to_gpui_hsla(p.foreground),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(label, px(10.0), &[run], None);
                let _ = shaped.paint(
                    point(px(px_f(rect.left()) + 7.0), px(px_f(rect.top()) + 12.0)),
                    px(14.0),
                    window,
                    _cx,
                );
            }
        },
    )
}

/// Hardware 4x MSAA `gpui::canvas` 2D Slice Perspective & Edge-Blend Preview (Advanced Output).
pub fn slice_mapping_canvas(
    slice: OutputSlice,
    arena: &ArenaDeckState,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let corners = arena.slice_corners;
    let edge_blend = arena.edge_blend_pct.clamp(0.0, 0.45);
    let ox_norm = (slice.offset_x_px / 400.0).clamp(-0.2, 0.2);
    let oy_norm = (slice.offset_y_px / 400.0).clamp(-0.2, 0.2);

    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(80.0);
            let h = px_f(bounds.size.height).max(60.0);

            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.background),
                px(1.0),
                to_gpui_hsla(p.border),
                BorderStyle::Solid,
            ));

            // 8x4 alignment grid inside stage area
            let cols = 8usize;
            let rows = 4usize;
            for c in 1..cols {
                let gx = x0 + w * (c as f32 / cols as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(gx), px(y0)), size(px(1.0), px(h))),
                    to_gpui_hsla(p.card),
                ));
            }
            for r in 1..rows {
                let gy = y0 + h * (r as f32 / rows as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
                    to_gpui_hsla(p.card),
                ));
            }

            // Compute 4 perspective quad corners
            let pts: [Point<Pixels>; 4] = [
                point(
                    px(x0 + (corners[0][0] + ox_norm).clamp(0.02, 0.98) * w),
                    px(y0 + (corners[0][1] + oy_norm).clamp(0.02, 0.98) * h),
                ),
                point(
                    px(x0 + (corners[1][0] + ox_norm).clamp(0.02, 0.98) * w),
                    px(y0 + (corners[1][1] + oy_norm).clamp(0.02, 0.98) * h),
                ),
                point(
                    px(x0 + (corners[2][0] + ox_norm).clamp(0.02, 0.98) * w),
                    px(y0 + (corners[2][1] + oy_norm).clamp(0.02, 0.98) * h),
                ),
                point(
                    px(x0 + (corners[3][0] + ox_norm).clamp(0.02, 0.98) * w),
                    px(y0 + (corners[3][1] + oy_norm).clamp(0.02, 0.98) * h),
                ),
            ];

            // Soft Edge-Blend feather overlay zones (left + right edge overlap)
            if edge_blend > 0.01 {
                let quad_left = px_f(pts[0].x).max(px_f(pts[3].x));
                let quad_right = px_f(pts[1].x).min(px_f(pts[2].x));
                let quad_top = px_f(pts[0].y).max(px_f(pts[1].y));
                let quad_bot = px_f(pts[2].y).min(px_f(pts[3].y));
                let qw = (quad_right - quad_left).max(10.0);
                let qh = (quad_bot - quad_top).max(10.0);
                let feather_w = qw * edge_blend;
                let mut blend_tint = to_gpui_hsla(p.preview);
                blend_tint.a = 0.22;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(quad_left), px(quad_top)), size(px(feather_w), px(qh))),
                    blend_tint,
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(quad_right - feather_w), px(quad_top)),
                        size(px(feather_w), px(qh)),
                    ),
                    blend_tint,
                ));
            }

            // Perspective slice wireframe outline + cross-diagonals
            let mut pb = PathBuilder::stroke(px(1.75));
            pb.add_polygon(&pts, true);
            if let Ok(path) = pb.build() {
                window.paint_path(path, to_gpui_hsla(p.preview));
            }
            let mut diag = PathBuilder::stroke(px(1.0)).dash_array(&[px(4.0), px(4.0)]);
            diag.move_to(pts[0]);
            diag.line_to(pts[2]);
            diag.move_to(pts[1]);
            diag.line_to(pts[3]);
            if let Ok(path) = diag.build() {
                window.paint_path(path, to_gpui_hsla(p.muted_foreground));
            }

            // 4 corner warp handles
            for pt in pts {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(px_f(pt.x) - 3.5), px(px_f(pt.y) - 3.5)),
                        size(px(7.0), px(7.0)),
                    ),
                    to_gpui_hsla(p.primary),
                ));
            }

            // Crisp offset telemetry readout in corner
            let info: SharedString = format!(
                "Slice 0  dx={:+.1}px  dy={:+.1}px  Blend={:.0}%",
                slice.offset_x_px,
                slice.offset_y_px,
                edge_blend * 100.0
            )
            .into();
            let run = gpui::TextRun {
                len: info.len(),
                font: gpui::font("JetBrains Mono"),
                color: to_gpui_hsla(p.secondary_foreground),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(info, px(10.0), &[run], None);
            let _ = shaped.paint(point(px(x0 + 6.0), px(y0 + 4.0)), px(14.0), window, cx);
        },
    )
}

/// Hardware 4x MSAA `gpui::canvas` Clip Playhead, Trim Range, BeatLoopr & Cue Bar.
pub fn clip_timeline_canvas(arena: &ArenaDeckState, p: StudioPalette) -> gpui::Canvas<()> {
    let playhead = arena.clip_playhead.clamp(0.0, 1.0);
    let in_n = arena.clip_in_norm.clamp(0.0, 0.95);
    let out_n = arena.clip_out_norm.clamp(in_n + 0.05, 1.0);
    let cues = arena.clip_cues;
    let loopr = arena.beat_loopr;

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _cx| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(40.0);
            let h = px_f(bounds.size.height).max(18.0);

            // Recessed track
            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.background),
                px(1.0),
                to_gpui_hsla(p.border),
                BorderStyle::Solid,
            ));

            // Active In..Out trim region
            let rx = x0 + in_n * w;
            let rw = ((out_n - in_n) * w).max(4.0);
            let mut active_bg = to_gpui_hsla(p.popover);
            active_bg.a = 0.85;
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(rx), px(y0 + 2.0)), size(px(rw), px(h - 4.0))),
                active_bg,
            ));

            // Optional BeatLoopr active slice highlight
            if let Some(l) = loopr {
                let span: f32 = match l {
                    1 => 0.0625,
                    2 => 0.125,
                    3 => 0.25,
                    _ => 0.5,
                };
                let lw = (span * w).max(6.0).min(w - (rx - x0));
                let mut loop_tint = to_gpui_hsla(p.primary);
                loop_tint.a = 0.28;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(rx), px(y0 + 2.0)), size(px(lw), px(h - 4.0))),
                    loop_tint,
                ));
            }

            // Cue point markers
            for c in cues.into_iter().flatten() {
                let cx_pos = x0 + c.clamp(0.0, 1.0) * w;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(cx_pos), px(y0 + h - 5.0)), size(px(2.0), px(4.0))),
                    to_gpui_hsla(p.signal_ok),
                ));
            }

            // Playhead line + top slate-blue wedge
            let px_pos = x0 + playhead * (w - 2.0);
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(px_pos), px(y0 + 1.0)), size(px(2.0), px(h - 2.0))),
                to_gpui_hsla(p.preview),
            ));
            let mut wedge = PathBuilder::fill();
            wedge.move_to(point(px(px_pos - 4.0), px(y0 + 1.0)));
            wedge.line_to(point(px(px_pos + 6.0), px(y0 + 1.0)));
            wedge.line_to(point(px(px_pos + 1.0), px(y0 + 7.0)));
            wedge.close();
            if let Ok(path) = wedge.build() {
                window.paint_path(path, to_gpui_hsla(p.preview));
            }
        },
    )
}
