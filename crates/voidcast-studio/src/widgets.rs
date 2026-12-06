//! Pro-Studio Hardware × Resolume Arena Custom Interactive Widgets (`gpui::canvas` + `on_drag_move`).
//!
//! Zero toy flat bars:
//! - Resolume-style 20px inset dark recessed sliders (translucent tinted fill + 2px leading cap
//!   + optional center-zero bipolar tick, `Shift` = 0.1x precision, right-click/double-click reset)
//! - Hardware 4x MSAA `gpui::canvas` 8-Knob Rotary Encoders (270° arc + modulation ghost ring)
//! - Hardware 4x MSAA `gpui::canvas` Vertical Channel Faders & Broadcast T-Bar Crossfader
//! - Hardware 4x MSAA `gpui::canvas` 28-segment Stereo L/R LED dB Peak Meter (`L` / `R`)
//! - Hardware 4x MSAA `gpui::canvas` 3-Band RGB DJ Booth Waveform (Pro DJ Link / StageLinQ)
//! - Hardware 4x MSAA `gpui::canvas` Clip Audio Waveform + 16-Beat Grid + Trim Scrub Bar
//! - Hardware 4x MSAA `gpui::canvas` Pull-Based Bezier Node Graph & 2D Slice Perspective Preview

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{
    canvas, div, point, prelude::*, px, size, App, BorderStyle, Bounds, Context, Empty,
    FontWeight, MouseButton, PathBuilder, Pixels, Point, Render, SharedString, Window,
};
use gpui_component::h_flex;

use crate::i18n::Strings;
use crate::theme::{to_gpui_hsla, to_gpui_hsla_alpha, to_gpui_rgb, Color, StudioPalette};
use crate::workspace::{
    ArenaDeckState, DjDeckStatus, GraphNodeKind, ModSource, NodeGraphCanvas, OutputSlice,
};

/// Unique identifier for continuous drag parameter controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamDragId {
    MasterOpacity,
    Crossfader,
    TBar,
    LayerOpacity(usize),
    LayerAudio(usize),
    LayerAutoTrans(usize),
    LayerScale(usize),
    LayerPosX(usize),
    LayerPosY(usize),
    LayerRotZ(usize),
    EffectOpacity(usize),
    EffectParam(usize),
    Knob(usize),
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

/// Active drag state tracked by GPUI during continuous parameter dragging.
pub struct DragParam {
    pub id: ParamDragId,
    pub fine_norm: AtomicU32,
    pub last_coord_bits: AtomicU32,
}

impl DragParam {
    pub fn new(id: ParamDragId, initial_norm: f32) -> Self {
        Self {
            id,
            fine_norm: AtomicU32::new(initial_norm.clamp(0.0, 1.0).to_bits()),
            last_coord_bits: AtomicU32::new((-1.0_f32).to_bits()),
        }
    }

    pub fn step(&self, cursor_x: f32, bounds: Bounds<Pixels>, shift: bool) -> f32 {
        let left = px_f(bounds.left());
        let width = px_f(bounds.size.width).max(1.0);
        let prev_x = f32::from_bits(self.last_coord_bits.load(Ordering::Relaxed));
        let next_norm = if prev_x >= 0.0 && shift {
            let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
            let delta = ((cursor_x - prev_x) / width) * 0.1;
            (cur + delta).clamp(0.0, 1.0)
        } else {
            ((cursor_x - left) / width).clamp(0.0, 1.0)
        };
        self.fine_norm.store(next_norm.to_bits(), Ordering::Relaxed);
        self.last_coord_bits.store(cursor_x.to_bits(), Ordering::Relaxed);
        next_norm
    }

    pub fn step_y(&self, cursor_y: f32, bounds: Bounds<Pixels>, shift: bool) -> f32 {
        let top = px_f(bounds.top());
        let height = px_f(bounds.size.height).max(1.0);
        let prev_y = f32::from_bits(self.last_coord_bits.load(Ordering::Relaxed));
        let next_norm = if prev_y >= 0.0 && shift {
            let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
            let delta = ((prev_y - cursor_y) / height) * 0.1;
            (cur + delta).clamp(0.0, 1.0)
        } else {
            (1.0 - (cursor_y - top) / height).clamp(0.0, 1.0)
        };
        self.fine_norm.store(next_norm.to_bits(), Ordering::Relaxed);
        self.last_coord_bits.store(cursor_y.to_bits(), Ordering::Relaxed);
        next_norm
    }

    pub fn step_knob(&self, cursor_y: f32, shift: bool) -> f32 {
        let prev_y = f32::from_bits(self.last_coord_bits.load(Ordering::Relaxed));
        let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
        let next_norm = if prev_y >= 0.0 {
            let sens = if shift { 0.0015 } else { 0.0075 };
            (cur + (prev_y - cursor_y) * sens).clamp(0.0, 1.0)
        } else {
            cur
        };
        self.fine_norm.store(next_norm.to_bits(), Ordering::Relaxed);
        self.last_coord_bits.store(cursor_y.to_bits(), Ordering::Relaxed);
        next_norm
    }
}

/// Invisible drag ghost so cursor stays clean while dragging sliders/knobs/faders.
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
    pub bipolar: bool,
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

/// Renders a Resolume-style continuous-drag recessed horizontal parameter slider:
/// - `#0b0b0a` recessed track with `1px` hairline border
/// - Translucent tinted fill (`alpha 0.36`) + crisp `2px` bright leading cap edge
/// - Optional center-zero hairline tick for bipolar params
/// - Left mouse down jumps immediately, drag updates (`Shift` = 0.1×), right/double-click resets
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
        .bg(to_gpui_rgb(p.well_bg()))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode {
            p.destructive
        } else {
            p.hairline()
        }))
        .rounded(px(2.0))
        .overflow_hidden()
        .cursor_ew_resize()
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
        // Translucent fill
        .child(
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(to_gpui_hsla_alpha(fill, 0.36)),
        );

    if spec.bipolar {
        track = track.child(
            div()
                .absolute()
                .top(px(2.0))
                .bottom(px(2.0))
                .left(gpui::relative(0.5))
                .w(px(1.0))
                .bg(to_gpui_hsla_alpha(p.muted_foreground, 0.45)),
        );
    }

    // Optional live modulation indicator line along top edge
    if spec.mod_source != ModSource::None {
        let mod_pos = (norm + (spec.mod_level - 0.5) * 0.25).clamp(0.0, 1.0);
        track = track.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h(px(1.5))
                .w(gpui::relative(mod_pos))
                .bg(to_gpui_rgb(p.preview)),
        );
    }

    // Crisp 2px solid bright leading cap edge
    track = track.child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(gpui::relative((norm - 0.008).clamp(0.0, 0.985)))
            .w(px(2.0))
            .bg(to_gpui_rgb(fill)),
    );

    // Integrated subtle label + crisp tabular value inside tall tracks (>=17px)
    let compact_inline_text = spec.track_height_px >= 16.5 && spec.label_width_px == 0.0;
    if compact_inline_text {
        track = track.child(
            h_flex()
                .absolute()
                .inset_0()
                .px(px(6.0))
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(to_gpui_rgb(p.secondary_foreground))
                        .truncate()
                        .child(spec.label.clone()),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(if spec.danger_mode {
                            p.destructive
                        } else {
                            p.foreground
                        }))
                        .child(spec.value_text.clone()),
                ),
        );
    }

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
        .gap(px(5.0))
        .py(px(1.0));

    if spec.label_width_px > 0.0 {
        row = row.child(
            div()
                .w(px(spec.label_width_px))
                .flex_shrink_0()
                .text_size(px(10.5))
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
            .border_color(to_gpui_rgb(if active_mod { p.preview } else { p.hairline() }))
            .bg(to_gpui_rgb(if active_mod { p.control_bg() } else { p.well_bg() }))
            .text_color(to_gpui_rgb(if active_mod {
                p.preview
            } else {
                p.muted_foreground
            }))
            .text_size(px(9.0))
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

    if spec.value_width_px > 0.0 && !compact_inline_text {
        row = row.child(
            div()
                .w(px(spec.value_width_px))
                .flex_shrink_0()
                .text_size(px(10.5))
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

/// Renders a compact inline horizontal fader without label (used inside dense Layer Strip `V` / `A`).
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
        .h(px(11.0))
        .bg(to_gpui_rgb(p.well_bg()))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode {
            p.destructive
        } else {
            p.hairline()
        }))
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
                .bg(to_gpui_hsla_alpha(fill, 0.38)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui::relative((norm - 0.015).clamp(0.0, 0.97)))
                .w(px(2.0))
                .bg(to_gpui_rgb(fill)),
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

/// Hardware 4x MSAA `gpui::canvas` 28-Segment Stereo L/R Audio LED dB Peak Meter.
pub fn stereo_vu_canvas(
    left_level: f32,
    right_level: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let left_lvl = left_level.clamp(0.0, 1.0);
    let right_lvl = right_level.clamp(0.0, 1.0);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let w = px_f(bounds.size.width).max(16.0);
            let h = px_f(bounds.size.height).max(40.0);
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());

            // Recessed obsidian well
            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.well_bg()),
                px(1.0),
                to_gpui_hsla(p.hairline()),
                BorderStyle::Solid,
            ));

            let pad = 3.0;
            let gap = 2.0;
            let footer_h = 12.0;
            let bar_w = ((w - pad * 2.0 - gap) * 0.5).max(3.0);
            let bar_h = (h - pad * 2.0 - footer_h).max(16.0);
            let segments = 28usize;
            let seg_gap = 1.0;
            let seg_h = ((bar_h - seg_gap * (segments as f32 - 1.0)) / segments as f32).max(1.2);

            let green_led = Color::hex(0x22c55e);
            let amber_led = Color::hex(0xf59e0b);
            let red_led = Color::hex(0xef4444);

            for (ch_idx, level) in [left_lvl, right_lvl].into_iter().enumerate() {
                let bx = x0 + pad + (ch_idx as f32) * (bar_w + gap);
                let active_segs = (level * segments as f32).round() as usize;
                let peak_seg = (active_segs + 1).min(segments - 1);
                for seg in 0..segments {
                    let sy = y0 + pad + (segments - 1 - seg) as f32 * (seg_h + seg_gap);
                    let ratio = (seg + 1) as f32 / segments as f32;
                    let lit = seg < active_segs || (active_segs > 0 && seg == peak_seg);
                    let color = if !lit {
                        to_gpui_hsla_alpha(p.control_bg(), 0.75)
                    } else if ratio > 0.85 {
                        to_gpui_hsla(red_led)
                    } else if ratio > 0.65 {
                        to_gpui_hsla(amber_led)
                    } else {
                        to_gpui_hsla(green_led)
                    };
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(bx), px(sy)), size(px(bar_w), px(seg_h))),
                        color,
                    ));
                }

                // Crisp L / R channel label below bar
                let lbl: SharedString = if ch_idx == 0 { "L" } else { "R" }.into();
                let run = gpui::TextRun {
                    len: 1,
                    font: gpui::font("JetBrains Mono"),
                    color: to_gpui_hsla(p.muted_foreground),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(lbl, px(8.5), &[run], None);
                let _ = shaped.paint(
                    point(px(bx + (bar_w * 0.5 - 2.5).max(0.0)), px(y0 + h - 11.0)),
                    px(10.0),
                    window,
                    cx,
                );
            }
        },
    )
}

/// Configuration for a 4x MSAA rotary encoder knob (`D1..D8`).
pub struct RotaryKnobSpec<'a> {
    pub elem_id: &'a str,
    pub idx: usize,
    pub label: SharedString,
    pub cc_tag: SharedString,
    pub value: f32,
    pub mod_source: ModSource,
    pub mod_level: f32,
    pub accent: Color,
    pub show_midi_badge: bool,
}

/// Hardware 4x MSAA `gpui::canvas` Rotary Encoder Knob (`D1..D8`) with modulation ring & vertical drag.
pub fn rotary_knob_widget(
    spec: RotaryKnobSpec<'_>,
    p: StudioPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let val = spec.value.clamp(0.0, 1.0);
    let drag_id = ParamDragId::Knob(spec.idx);
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);
    let on_change_drag = Rc::clone(&on_change);
    let on_reset_r = Rc::clone(&on_reset);
    let on_reset_d = Rc::clone(&on_reset);
    let mod_pos = (val + (spec.mod_level - 0.5) * 0.25).clamp(0.0, 1.0);
    let has_mod = spec.mod_source != ModSource::None;
    let accent = spec.accent;
    let elem_id = spec.elem_id;
    let label = spec.label;
    let cc_tag = spec.cc_tag;
    let show_midi_badge = spec.show_midi_badge;

    let dial = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let w = px_f(bounds.size.width).max(28.0);
            let h = px_f(bounds.size.height).max(28.0);
            let center = point(
                px(px_f(bounds.left()) + w * 0.5),
                px(px_f(bounds.top()) + h * 0.5 + 1.0),
            );
            let radius = (w.min(h) * 0.5 - 4.5).max(8.0);

            // Outer track arc (270 deg: from 135° to 405°)
            let start_deg = 135.0_f32;
            let sweep_deg = 270.0_f32;
            let steps_bg = 24usize;
            let mut bg_arc = PathBuilder::stroke(px(2.5));
            for i in 0..=steps_bg {
                let t = i as f32 / steps_bg as f32;
                let ang = (start_deg + t * sweep_deg).to_radians();
                let pt = point(
                    px(px_f(center.x) + radius * ang.cos()),
                    px(px_f(center.y) + radius * ang.sin()),
                );
                if i == 0 {
                    bg_arc.move_to(pt);
                } else {
                    bg_arc.line_to(pt);
                }
            }
            if let Ok(path) = bg_arc.build() {
                window.paint_path(path, to_gpui_hsla(p.hairline()));
            }

            // Optional outer modulation ghost arc
            if has_mod && mod_pos > 0.01 {
                let mut mod_arc = PathBuilder::stroke(px(1.5));
                let m_steps = ((mod_pos * 24.0).ceil() as usize).max(2);
                for i in 0..=m_steps {
                    let t = (i as f32 / m_steps as f32) * mod_pos;
                    let ang = (start_deg + t * sweep_deg).to_radians();
                    let pt = point(
                        px(px_f(center.x) + (radius + 2.5) * ang.cos()),
                        px(px_f(center.y) + (radius + 2.5) * ang.sin()),
                    );
                    if i == 0 {
                        mod_arc.move_to(pt);
                    } else {
                        mod_arc.line_to(pt);
                    }
                }
                if let Ok(path) = mod_arc.build() {
                    window.paint_path(path, to_gpui_hsla_alpha(p.preview, 0.7));
                }
            }

            // Active colored value arc
            if val > 0.01 {
                let mut val_arc = PathBuilder::stroke(px(2.8));
                let v_steps = ((val * 24.0).ceil() as usize).max(2);
                for i in 0..=v_steps {
                    let t = (i as f32 / v_steps as f32) * val;
                    let ang = (start_deg + t * sweep_deg).to_radians();
                    let pt = point(
                        px(px_f(center.x) + radius * ang.cos()),
                        px(px_f(center.y) + radius * ang.sin()),
                    );
                    if i == 0 {
                        val_arc.move_to(pt);
                    } else {
                        val_arc.line_to(pt);
                    }
                }
                if let Ok(path) = val_arc.build() {
                    window.paint_path(path, to_gpui_hsla(accent));
                }
            }

            // Short outer radial tick cap (0.76*r .. 1.04*r) so it NEVER crosses the center readout
            let cur_ang = (start_deg + val * sweep_deg).to_radians();
            let mut needle = PathBuilder::stroke(px(2.0));
            needle.move_to(point(
                px(px_f(center.x) + (radius * 0.76) * cur_ang.cos()),
                px(px_f(center.y) + (radius * 0.76) * cur_ang.sin()),
            ));
            needle.line_to(point(
                px(px_f(center.x) + (radius * 1.05) * cur_ang.cos()),
                px(px_f(center.y) + (radius * 1.05) * cur_ang.sin()),
            ));
            if let Ok(path) = needle.build() {
                window.paint_path(path, to_gpui_hsla(p.foreground));
            }

            // Center numeric value readout cleanly inside the open inner circle
            let pct: SharedString = format!("{:.0}", val * 100.0).into();
            let run = gpui::TextRun {
                len: pct.len(),
                font: gpui::font("JetBrains Mono"),
                color: to_gpui_hsla(p.foreground),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(pct, px(9.5), &[run], None);
            let _ = shaped.paint(
                point(
                    px(px_f(center.x) - px_f(shaped.width) * 0.5),
                    px(px_f(center.y) - 6.0),
                ),
                px(11.0),
                window,
                cx,
            );
        },
    );

    let mut box_el = div()
        .id(SharedString::from(format!("knob-{elem_id}")))
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .bg(to_gpui_rgb(p.well_bg()))
        .border_1()
        .border_color(to_gpui_rgb(p.hairline()))
        .rounded(px(2.0))
        .px(px(3.0))
        .py(px(2.0))
        .cursor_ns_resize()
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            on_reset_r(window, cx);
        })
        .on_click(move |ev, window, cx| {
            if ev.click_count() >= 2 {
                on_reset_d(window, cx);
            }
        })
        .on_drag(DragParam::new(drag_id, val), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == drag_id {
                let n = drag.step_knob(px_f(ev.event.position.y), ev.event.modifiers.shift);
                on_change_drag(n, window, cx);
            }
        })
        .child(dial.w_full().flex_1().min_h(px(28.0)))
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.secondary_foreground))
                .truncate()
                .child(label),
        );

    if show_midi_badge {
        box_el = box_el.child(
            div()
                .absolute()
                .top(px(1.5))
                .right(px(2.5))
                .text_size(px(8.0))
                .font_weight(FontWeight::BOLD)
                .text_color(to_gpui_rgb(p.cat_cyan()))
                .child(cc_tag),
        );
    }

    box_el
}

/// Configuration for a hardware vertical channel fader or T-Bar crossfader.
pub struct VerticalFaderSpec<'a> {
    pub elem_id: &'a str,
    pub drag_id: ParamDragId,
    pub norm_val: f32,
    pub fill_color: Color,
    pub is_tbar: bool,
}

/// Interactive Hardware Vertical Channel Fader / T-Bar Crossfader.
pub fn vertical_fader_widget(
    spec: VerticalFaderSpec<'_>,
    p: StudioPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let norm = spec.norm_val.clamp(0.0, 1.0);
    let fill_color = spec.fill_color;
    let is_tbar = spec.is_tbar;
    let drag_id = spec.drag_id;
    let elem_id = spec.elem_id;
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);
    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    let handle_top_pct = (1.0 - norm).clamp(0.0, 0.92);

    div()
        .id(SharedString::from(format!("vfader-{elem_id}")))
        .relative()
        .w_full()
        .flex_1()
        .min_h(px(72.0))
        .bg(to_gpui_rgb(p.well_bg()))
        .border_1()
        .border_color(to_gpui_rgb(p.hairline()))
        .rounded(px(2.0))
        .overflow_hidden()
        .cursor_ns_resize()
        .child({
            let bounds_cell = Rc::clone(&track_bounds);
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, _| {
                    let x0 = px_f(bounds.left());
                    let y0 = px_f(bounds.top());
                    let w = px_f(bounds.size.width).max(12.0);
                    let h = px_f(bounds.size.height).max(40.0);

                    // Fine horizontal calibration ticks
                    for step in 1..8usize {
                        let ty = y0 + h * (step as f32 / 8.0);
                        let tick_w = if step == 4 { w * 0.65 } else { w * 0.3 };
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(px(x0 + 2.0), px(ty)), size(px(tick_w), px(1.0))),
                            to_gpui_hsla_alpha(p.muted_foreground, 0.3),
                        ));
                    }

                    // Active translucent column fill
                    let fill_h = norm * h;
                    let fill_y = y0 + h - fill_h;
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(x0 + 1.0), px(fill_y)), size(px(w - 2.0), px(fill_h))),
                        to_gpui_hsla_alpha(fill_color, 0.34),
                    ));
                },
            )
            .absolute()
            .size_full()
        })
        // Machined fader cap handle with center hairline notch
        .child(
            div()
                .absolute()
                .left(px(1.5))
                .right(px(1.5))
                .top(gpui::relative(handle_top_pct))
                .h(px(if is_tbar { 12.0 } else { 9.0 }))
                .bg(to_gpui_rgb(p.control_bg()))
                .border_1()
                .border_color(to_gpui_rgb(fill_color))
                .rounded(px(1.5))
                .flex()
                .items_center()
                .justify_center()
                .child(div().w_full().h(px(1.5)).bg(to_gpui_rgb(p.foreground))),
        )
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_for_down.get();
            let bh = px_f(b.size.height);
            if bh > 1.0 {
                let n = (1.0 - (px_f(ev.position.y) - px_f(b.top())) / bh).clamp(0.0, 1.0);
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
                let n = drag.step_y(px_f(ev.event.position.y), ev.bounds, ev.event.modifiers.shift);
                on_change_drag(n, window, cx);
            }
        })
}

/// Hardware 4x MSAA `gpui::canvas` 3-Band RGB DJ Waveform (`Low=Blue, Mid=Amber, High=White`)
/// with 4-beat phrase grid, Hot Cues (`A/B/C/D`), and moving center playhead needle.
pub fn cdj_waveform_canvas(
    deck: &DjDeckStatus,
    beat_phase: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let playhead = deck.playhead_norm.clamp(0.0, 1.0);
    let cues = deck.hot_cues;
    let seed = f32::from(deck.deck_id) * 1.37;
    let is_playing = deck.playing;

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(60.0);
            let h = px_f(bounds.size.height).max(20.0);
            let mid_y = y0 + h * 0.56;

            // Deep obsidian waveform well
            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.well_bg()),
                px(1.0),
                to_gpui_hsla(p.hairline()),
                BorderStyle::Solid,
            ));

            // 4-beat bar grid ticks
            let scroll = playhead * 16.0 + if is_playing { beat_phase * 0.25 } else { 0.0 };
            for i in 0..16usize {
                let gx = x0 + (((i as f32) - scroll.fract()) / 16.0) * w;
                if gx > x0 + 2.0 && gx < x0 + w - 2.0 {
                    let is_downbeat = i % 4 == 0;
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(gx), px(y0 + 1.0)), size(px(1.0), px(h - 2.0))),
                        to_gpui_hsla_alpha(
                            if is_downbeat { p.destructive } else { p.muted_foreground },
                            if is_downbeat { 0.45 } else { 0.16 },
                        ),
                    ));
                }
            }

            // 3-Band RGB spectral bars
            let cols = ((w / 3.0) as usize).clamp(24, 96);
            let col_w = (w - 4.0) / cols as f32;
            let low_col = Color::hex(0x2563eb);
            let mid_col = Color::hex(0xf59e0b);
            let high_col = Color::hex(0xf8fafc);

            for c in 0..cols {
                let u = c as f32 / cols as f32 + playhead * 0.5;
                let bass = ((u * 23.0 + seed).sin() * 0.5 + 0.5)
                    * (0.55 + 0.45 * (u * 7.0 + seed).cos());
                let mid = ((u * 41.0 + seed * 1.7).cos() * 0.5 + 0.5) * 0.72;
                let high = ((u * 89.0 + seed * 2.3).sin().abs()) * 0.42;

                let bx = x0 + 2.0 + (c as f32) * col_w;
                let bw = (col_w - 0.7).max(1.2);
                let max_amp = h * 0.40;

                let low_h = (bass * max_amp).max(2.0);
                let mid_h = (mid * max_amp * 0.78).max(1.5);
                let high_h = (high * max_amp * 0.52).max(1.0);

                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - low_h)), size(px(bw), px(low_h * 1.85))),
                    to_gpui_hsla_alpha(low_col, 0.85),
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - mid_h)), size(px(bw), px(mid_h * 1.6))),
                    to_gpui_hsla_alpha(mid_col, 0.82),
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - high_h)), size(px(bw), px(high_h * 1.4))),
                    to_gpui_hsla_alpha(high_col, 0.75),
                ));
            }

            // Hot Cue flags along top edge
            let cue_colors = [
                Color::hex(0x22c55e),
                Color::hex(0xf59e0b),
                Color::hex(0x38bdf8),
                Color::hex(0xa78bfa),
            ];
            for (idx, cue) in cues.into_iter().enumerate() {
                if cue > 0.01 {
                    let cx_pos = x0 + (cue * 0.85 + 0.08) * w;
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cx_pos), px(y0 + 1.0)), size(px(4.0), px(4.0))),
                        to_gpui_hsla(cue_colors[idx % 4]),
                    ));
                }
            }

            // Center crisp white playhead needle
            let needle_x = x0 + w * 0.38;
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(needle_x), px(y0 + 1.0)), size(px(1.5), px(h - 2.0))),
                to_gpui_hsla(p.foreground),
            ));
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

            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.well_bg()),
                px(1.0),
                to_gpui_hsla(p.hairline()),
                BorderStyle::Solid,
            ));

            let step = 22.0;
            let mut gx = x0 + 12.0;
            while gx < x0 + w - 8.0 {
                let mut gy = y0 + 12.0;
                while gy < y0 + h - 8.0 {
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(gx), px(gy)), size(px(1.5), px(1.5))),
                        to_gpui_hsla(p.hairline()),
                    ));
                    gy += step;
                }
                gx += step;
            }

            let scale_x = (w / 460.0).clamp(0.65, 1.35);
            let scale_y = (h / 220.0).clamp(0.65, 1.35);
            let node_w = 104.0 * scale_x;
            let node_h = 34.0 * scale_y;

            let node_rect = |nx: f32, ny: f32| -> Bounds<Pixels> {
                let px_x = (x0 + nx * scale_x).min(x0 + w - node_w - 6.0).max(x0 + 6.0);
                let px_y = (y0 + ny * scale_y).min(y0 + h - node_h - 6.0).max(y0 + 6.0);
                Bounds::new(point(px(px_x), px(px_y)), size(px(node_w), px(node_h)))
            };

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

                    let dash_on = 5.0 + pulse * 2.0;
                    let mut pb_dash = PathBuilder::stroke(px(1.5)).dash_array(&[px(dash_on), px(5.0)]);
                    pb_dash.move_to(p_out);
                    pb_dash.cubic_bezier_to(p_in, c1, c2);
                    if let Ok(path) = pb_dash.build() {
                        window.paint_path(path, to_gpui_hsla(p.foreground));
                    }
                }
            }

            let font = gpui::font("Inter");
            for node in &nodes {
                let rect = node_rect(node.x, node.y);
                let is_sel = selected == Some(node.id);
                let accent = match node.kind {
                    GraphNodeKind::Top => p.preview,
                    GraphNodeKind::Chop => p.signal_ok,
                    GraphNodeKind::Compute | GraphNodeKind::Output => p.primary,
                };
                window.paint_quad(gpui::quad(
                    rect,
                    px(3.0),
                    to_gpui_hsla(p.panel_bg()),
                    px(if is_sel { 1.5 } else { 1.0 }),
                    to_gpui_hsla(if is_sel { p.preview } else { p.hairline() }),
                    BorderStyle::Solid,
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(rect.origin, size(rect.size.width, px(2.5))),
                    to_gpui_hsla(accent),
                ));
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
                    .shape_line(label, px(9.5), &[run], None);
                let _ = shaped.paint(
                    point(px(px_f(rect.left()) + 6.0), px(px_f(rect.top()) + 10.0)),
                    px(12.0),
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
            let h = px_f(bounds.size.height).max(50.0);

            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.well_bg()),
                px(1.0),
                to_gpui_hsla(p.hairline()),
                BorderStyle::Solid,
            ));

            let cols = 8usize;
            let rows = 4usize;
            for c in 1..cols {
                let gx = x0 + w * (c as f32 / cols as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(gx), px(y0)), size(px(1.0), px(h))),
                    to_gpui_hsla_alpha(p.hairline(), 0.7),
                ));
            }
            for r in 1..rows {
                let gy = y0 + h * (r as f32 / rows as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
                    to_gpui_hsla_alpha(p.hairline(), 0.7),
                ));
            }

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

            if edge_blend > 0.01 {
                let quad_left = px_f(pts[0].x).max(px_f(pts[3].x));
                let quad_right = px_f(pts[1].x).min(px_f(pts[2].x));
                let quad_top = px_f(pts[0].y).max(px_f(pts[1].y));
                let quad_bot = px_f(pts[2].y).min(px_f(pts[3].y));
                let qw = (quad_right - quad_left).max(10.0);
                let qh = (quad_bot - quad_top).max(10.0);
                let feather_w = qw * edge_blend;
                let blend_tint = to_gpui_hsla_alpha(p.preview, 0.22);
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
                window.paint_path(path, to_gpui_hsla_alpha(p.muted_foreground, 0.6));
            }

            for pt in pts {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(px_f(pt.x) - 3.0), px(px_f(pt.y) - 3.0)),
                        size(px(6.0), px(6.0)),
                    ),
                    to_gpui_hsla(p.primary),
                ));
            }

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
                .shape_line(info, px(9.5), &[run], None);
            let _ = shaped.paint(point(px(x0 + 6.0), px(y0 + 3.0)), px(12.0), window, cx);
        },
    )
}

/// Hardware 4x MSAA `gpui::canvas` Clip Audio Waveform + 16-Beat Grid + In/Out Trim + Playhead.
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
            let h = px_f(bounds.size.height).max(24.0);

            window.paint_quad(gpui::quad(
                bounds,
                px(2.0),
                to_gpui_hsla(p.well_bg()),
                px(1.0),
                to_gpui_hsla(p.hairline()),
                BorderStyle::Solid,
            ));

            // 16-beat rhythmic grid lines
            for beat in 1..16usize {
                let bx = x0 + w * (beat as f32 / 16.0);
                let is_bar = beat % 4 == 0;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(y0 + 1.0)), size(px(1.0), px(h - 2.0))),
                    to_gpui_hsla_alpha(p.muted_foreground, if is_bar { 0.35 } else { 0.14 }),
                ));
            }

            // Active In..Out trim region
            let rx = x0 + in_n * w;
            let rw = ((out_n - in_n) * w).max(4.0);
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(rx), px(y0 + 2.0)), size(px(rw), px(h - 4.0))),
                to_gpui_hsla_alpha(p.control_bg(), 0.55),
            ));

            // Procedural audio waveform inside trim region
            let bars = 48usize;
            let bar_w = ((w - 4.0) / bars as f32).max(1.5);
            let mid_y = y0 + h * 0.54;
            for i in 0..bars {
                let u = i as f32 / bars as f32;
                let in_range = u >= in_n && u <= out_n;
                let amp = ((u * 29.0).sin().abs() * 0.65 + (u * 11.0).cos().abs() * 0.35)
                    .clamp(0.12, 1.0);
                let bh = amp * (h * 0.66);
                let bx = x0 + 2.0 + u * (w - 4.0);
                let col = if u <= playhead && in_range {
                    to_gpui_hsla_alpha(p.preview, 0.78)
                } else if in_range {
                    to_gpui_hsla_alpha(p.cat_slate(), 0.48)
                } else {
                    to_gpui_hsla_alpha(p.hairline(), 0.5)
                };
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - bh * 0.5)), size(px((bar_w - 0.8).max(1.0)), px(bh))),
                    col,
                ));
            }

            // BeatLoopr active slice highlight
            if let Some(l) = loopr {
                let span: f32 = match l {
                    1 => 0.0625,
                    2 => 0.125,
                    3 => 0.25,
                    _ => 0.5,
                };
                let lw = (span * w).max(6.0).min(w - (rx - x0));
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(rx), px(y0 + 2.0)), size(px(lw), px(h - 4.0))),
                    to_gpui_hsla_alpha(p.primary, 0.30),
                ));
            }

            // Cue markers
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
