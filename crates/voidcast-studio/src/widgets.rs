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
use crate::icons::icon_svg;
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
    ClipOpacity,
    ClipScale,
    ClipPosX,
    ClipPosY,
    ClipRotZ,
    EdgeBlend,
    EdgeBlendEdge(usize),
    SliceOffsetX,
    SliceOffsetY,
    SliceCorner,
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

/// Configuration for a Resolume Arena 7 `17px` full-bar inline horizontal parameter slider.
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
    pub midi_badge: Option<SharedString>,
    pub midi_armed: bool,
}

/// Callback type for cycling parameter modulation sources.
pub type CycleModCallback = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Configuration for a compact inline fader without external label (Layer V/A/T & Master M).
pub struct CompactFaderSpec<'a> {
    pub elem_id: &'a str,
    pub drag_id: ParamDragId,
    pub norm: f32,
    pub value_text: Option<SharedString>,
    pub height_px: f32,
    pub fill_color: Color,
    pub danger_mode: bool,
    pub midi_badge: Option<SharedString>,
    pub midi_armed: bool,
}

/// Renders an authentic Resolume Arena 7 `17px` full-bar horizontal inline parameter slider:
/// - Left: tiny `▸` SVG disclosure triangle (clickable to cycle modulation) + `82px` aligned label
/// - Right: `flex_1` `17px` `#131313` recessed trough (`1px` `#0c0c0c` border, `0px` radius)
///   containing `#2f9e8f` (`alpha 0.55`) fill + `1.5px` `#45c4b0` leading edge + right-aligned
///   crisp `"Consolas"` numeric readout INSIDE the recessed trough!
/// - Optional Resolume translucent teal/blue MIDI shortcut overlay badge when `[M] MIDI 映射` is ON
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
        p.arena_red()
    } else {
        spec.fill_color
    };
    let edge = if spec.danger_mode {
        p.arena_red()
    } else if fill == p.arena_teal() {
        p.arena_teal_bright()
    } else {
        fill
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
        .bg(to_gpui_rgb(p.arena_well()))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode {
            p.arena_red()
        } else if spec.midi_armed {
            p.arena_teal_bright()
        } else {
            Color::hex(0x0c0c0c)
        }))
        .rounded(px(0.0))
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
        // Desaturated Resolume teal fill (alpha 0.55)
        .child(
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(to_gpui_hsla_alpha(fill, 0.55)),
        );

    if spec.bipolar {
        track = track.child(
            div()
                .absolute()
                .top(px(2.0))
                .bottom(px(2.0))
                .left(gpui::relative(0.5))
                .w(px(1.0))
                .bg(to_gpui_hsla_alpha(p.arena_dim(), 0.8)),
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
                .bg(to_gpui_rgb(p.arena_amber())),
        );
    }

    // Crisp 1.5px bright leading edge (#45c4b0)
    track = track.child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(gpui::relative((norm - 0.008).clamp(0.0, 0.992)))
            .w(px(1.5))
            .bg(to_gpui_rgb(edge)),
    );

    // Crisp Consolas numeric readout INSIDE the recessed trough (+ optional mod tag on left)
    let mut inner_overlay = h_flex()
        .absolute()
        .inset_0()
        .px(px(5.0))
        .justify_between()
        .items_center();

    if spec.label_width_px == 0.0 {
        inner_overlay = inner_overlay.child(
            div()
                .text_size(px(10.0))
                .text_color(to_gpui_rgb(p.arena_text()))
                .truncate()
                .child(spec.label.clone()),
        );
    } else if spec.mod_source != ModSource::None {
        inner_overlay = inner_overlay.child(
            div()
                .font_family("Consolas")
                .text_size(px(8.5))
                .font_weight(FontWeight::BOLD)
                .text_color(to_gpui_rgb(p.arena_amber()))
                .child(spec.mod_source.short_label(s)),
        );
    } else {
        inner_overlay = inner_overlay.child(div());
    }

    inner_overlay = inner_overlay.child(
        div()
            .font_family("Consolas")
            .text_size(px(10.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(to_gpui_rgb(if spec.danger_mode {
                p.arena_red()
            } else {
                p.arena_text()
            }))
            .child(spec.value_text.clone()),
    );
    track = track.child(inner_overlay);

    // Optional Resolume translucent teal/blue MIDI Mapping overlay badge
    if let Some(badge_txt) = spec.midi_badge {
        track = track.child(
            div()
                .absolute()
                .inset_0()
                .bg(to_gpui_hsla_alpha(
                    if spec.midi_armed {
                        Color::hex(0x2f9e8f)
                    } else {
                        Color::hex(0x134e54)
                    },
                    if spec.midi_armed { 0.92 } else { 0.88 },
                ))
                .border_1()
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                        .child(badge_txt),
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
        .gap(px(4.0))
        .py(px(1.0));

    if spec.label_width_px > 0.0 {
        let mut tri = div()
            .id(SharedString::from(format!("slider-tri-{}", spec.elem_id)))
            .w(px(11.0))
            .h(px(14.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .child(icon_svg(
                if spec.mod_source != ModSource::None {
                    "icons/chevron-down.svg"
                } else {
                    "icons/chevron-right.svg"
                },
                px(9.0),
                if spec.mod_source != ModSource::None {
                    p.arena_teal_bright()
                } else {
                    p.arena_muted()
                },
            ));
        if let Some(cb) = on_cycle_mod {
            tri = tri.cursor_pointer().on_click(move |_, window, cx| {
                cb(window, cx);
            });
        }
        row = row
            .child(tri)
            .child(
                div()
                    .w(px(spec.label_width_px))
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .truncate()
                    .child(spec.label),
            );
    }

    row.child(track)
}

/// Renders a compact inline horizontal fader (`14px`–`17px`, `0px` radius) for Layer Strip `V`/`A`/`T` and Master `M`.
pub fn compact_inline_fader(
    spec: CompactFaderSpec<'_>,
    p: StudioPalette,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let norm = spec.norm.clamp(0.0, 1.0);
    let fill = if spec.danger_mode {
        p.arena_red()
    } else {
        spec.fill_color
    };
    let edge = if spec.danger_mode {
        p.arena_red()
    } else if fill == p.arena_teal() {
        p.arena_teal_bright()
    } else {
        fill
    };
    let drag_id = spec.drag_id;
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);

    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    let mut el = div()
        .id(SharedString::from(format!("inline-fader-{}", spec.elem_id)))
        .relative()
        .flex_1()
        .h(px(spec.height_px))
        .bg(to_gpui_rgb(p.arena_well()))
        .border_1()
        .border_color(to_gpui_rgb(if spec.danger_mode {
            p.arena_red()
        } else if spec.midi_armed {
            p.arena_teal_bright()
        } else {
            Color::hex(0x0c0c0c)
        }))
        .rounded(px(0.0))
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
                .bg(to_gpui_hsla_alpha(fill, 0.55)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(gpui::relative((norm - 0.012).clamp(0.0, 0.985)))
                .w(px(1.5))
                .bg(to_gpui_rgb(edge)),
        );

    if let Some(val_txt) = spec.value_text {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(9.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(val_txt),
                ),
        );
    }

    if let Some(badge_txt) = spec.midi_badge {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .bg(to_gpui_hsla_alpha(
                    if spec.midi_armed {
                        Color::hex(0x2f9e8f)
                    } else {
                        Color::hex(0x134e54)
                    },
                    if spec.midi_armed { 0.92 } else { 0.88 },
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
                        .child(badge_txt),
                ),
        );
    }

    el.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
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

/// Resolume Arena 7 Horizontal A/B Crossfader (`A ◄═══|═══► B`).
pub fn horizontal_crossfader(
    norm: f32,
    p: StudioPalette,
    midi_badge: Option<SharedString>,
    midi_armed: bool,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let norm = norm.clamp(0.0, 1.0);
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);
    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_reset_dbl = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    let mut el = div()
        .id("arena-ab-crossfader")
        .relative()
        .w(px(196.0))
        .h(px(16.0))
        .bg(to_gpui_rgb(p.arena_well()))
        .border_1()
        .border_color(to_gpui_rgb(Color::hex(0x0c0c0c)))
        .rounded(px(0.0))
        .cursor_ew_resize()
        .child({
            let bounds_cell = Rc::clone(&track_bounds);
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, _| {
                    let x0 = px_f(bounds.left());
                    let y0 = px_f(bounds.top());
                    let w = px_f(bounds.size.width).max(40.0);
                    let h = px_f(bounds.size.height).max(12.0);
                    let mid_y = y0 + h * 0.5;

                    // Recessed groove line
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(x0 + 6.0), px(mid_y - 1.5)), size(px(w - 12.0), px(3.0))),
                        to_gpui_hsla(Color::hex(0x080808)),
                    ));
                    // Center detent tick
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(x0 + w * 0.5 - 0.5), px(y0 + 2.0)), size(px(1.0), px(h - 4.0))),
                        to_gpui_hsla(p.arena_dim()),
                    ));

                    // Machined fader cap
                    let cap_w = 12.0;
                    let travel = (w - 12.0 - cap_w).max(1.0);
                    let cap_x = x0 + 6.0 + norm * travel;
                    window.paint_quad(gpui::quad(
                        Bounds::new(point(px(cap_x), px(y0 + 1.5)), size(px(cap_w), px(h - 3.0))),
                        px(1.0),
                        to_gpui_hsla(Color::hex(0x3a3a3a)),
                        px(1.0),
                        to_gpui_hsla(Color::hex(0x111111)),
                        BorderStyle::Solid,
                    ));
                    // Teal center index line
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cap_x + cap_w * 0.5 - 0.75), px(y0 + 2.5)), size(px(1.5), px(h - 5.0))),
                        to_gpui_hsla(p.arena_teal_bright()),
                    ));
                },
            )
            .absolute()
            .size_full()
        });

    if let Some(badge_txt) = midi_badge {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .bg(to_gpui_hsla_alpha(
                    if midi_armed {
                        Color::hex(0x2f9e8f)
                    } else {
                        Color::hex(0x134e54)
                    },
                    if midi_armed { 0.92 } else { 0.88 },
                ))
                .border_1()
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(9.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                        .child(badge_txt),
                ),
        );
    }

    el.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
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
    .on_drag(DragParam::new(ParamDragId::Crossfader, norm), |_, _, _, cx| {
        cx.stop_propagation();
        cx.new(|_| EmptyDragGhost)
    })
    .on_drag_move::<DragParam>(move |ev, window, cx| {
        let drag = ev.drag(cx);
        if drag.id == ParamDragId::Crossfader {
            let n = drag.step(px_f(ev.event.position.x), ev.bounds, ev.event.modifiers.shift);
            on_change_drag(n, window, cx);
        }
    })
}

/// Ultra-thin 10px Horizontal Stereo L/R dBFS LED Meter directly beneath Program monitor.
pub fn horizontal_stereo_vu_canvas(
    left_level: f32,
    right_level: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let l = left_level.clamp(0.0, 1.0);
    let r = right_level.clamp(0.0, 1.0);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(40.0);
            let h = px_f(bounds.size.height).max(8.0);

            window.paint_quad(gpui::fill(bounds, to_gpui_hsla(p.arena_well())));
            let segs = 38usize;
            let gap = 1.5;
            let bar_x = x0 + 12.0;
            let bar_w = (w - 14.0).max(20.0);
            let seg_w = ((bar_w - gap * (segs as f32 - 1.0)) / segs as f32).max(1.5);
            let row_h = ((h - 3.0) * 0.5).max(2.5);

            for (ch, lvl) in [l, r].into_iter().enumerate() {
                let ry = y0 + 1.0 + ch as f32 * (row_h + 1.0);
                let active = (lvl * segs as f32).round() as usize;
                for s_idx in 0..segs {
                    let sx = bar_x + s_idx as f32 * (seg_w + gap);
                    let ratio = (s_idx + 1) as f32 / segs as f32;
                    let lit = s_idx < active;
                    let col = if !lit {
                        to_gpui_hsla_alpha(p.arena_control(), 0.55)
                    } else if ratio > 0.88 {
                        to_gpui_hsla(p.arena_red())
                    } else if ratio > 0.68 {
                        to_gpui_hsla(p.arena_amber())
                    } else {
                        to_gpui_hsla(p.arena_teal())
                    };
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(sx), px(ry)), size(px(seg_w), px(row_h))),
                        col,
                    ));
                }
            }
        },
    )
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

            let green_led = Color::hex(0x3f7d58);
            let amber_led = Color::hex(0xc4823b);
            let red_led = p.destructive;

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
                    gpui::TextAlign::Left,
                    None,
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
        move |bounds, _, window, _cx| {
            let w = px_f(bounds.size.width).max(28.0);
            let h = px_f(bounds.size.height).max(28.0);
            let center = point(
                px(px_f(bounds.left()) + w * 0.5),
                px(px_f(bounds.top()) + h * 0.5 + 1.5),
            );
            let outer_r = (w.min(h) * 0.5 - 5.5).max(9.0);
            let dial_r = (outer_r * 0.74).max(6.0);

            let start_deg = 135.0_f32;
            let sweep_deg = 270.0_f32;

            // 11 crisp outer radial calibration ticks around the 270° arc
            for t_idx in 0..=10usize {
                let frac = t_idx as f32 / 10.0;
                let ang = (start_deg + frac * sweep_deg).to_radians();
                let is_major = t_idx == 0 || t_idx == 5 || t_idx == 10;
                let r_in = outer_r + 2.2;
                let r_out = outer_r + if is_major { 5.2 } else { 3.8 };
                let mut tick = PathBuilder::stroke(px(if is_major { 1.3 } else { 1.0 }));
                tick.move_to(point(
                    px(px_f(center.x) + r_in * ang.cos()),
                    px(px_f(center.y) + r_in * ang.sin()),
                ));
                tick.line_to(point(
                    px(px_f(center.x) + r_out * ang.cos()),
                    px(px_f(center.y) + r_out * ang.sin()),
                ));
                if let Ok(path) = tick.build() {
                    window.paint_path(
                        path,
                        to_gpui_hsla_alpha(
                            if is_major { p.steel_secondary() } else { p.steel_tertiary() },
                            if is_major { 0.85 } else { 0.65 },
                        ),
                    );
                }
            }

            // Thin 2px dark track arc
            let steps_bg = 24usize;
            let mut bg_arc = PathBuilder::stroke(px(2.0));
            for i in 0..=steps_bg {
                let t = i as f32 / steps_bg as f32;
                let ang = (start_deg + t * sweep_deg).to_radians();
                let pt = point(
                    px(px_f(center.x) + outer_r * ang.cos()),
                    px(px_f(center.y) + outer_r * ang.sin()),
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
                let mut mod_arc = PathBuilder::stroke(px(1.2));
                let m_steps = ((mod_pos * 24.0).ceil() as usize).max(2);
                for i in 0..=m_steps {
                    let t = (i as f32 / m_steps as f32) * mod_pos;
                    let ang = (start_deg + t * sweep_deg).to_radians();
                    let pt = point(
                        px(px_f(center.x) + (outer_r + 1.8) * ang.cos()),
                        px(px_f(center.y) + (outer_r + 1.8) * ang.sin()),
                    );
                    if i == 0 {
                        mod_arc.move_to(pt);
                    } else {
                        mod_arc.line_to(pt);
                    }
                }
                if let Ok(path) = mod_arc.build() {
                    window.paint_path(path, to_gpui_hsla_alpha(p.preview, 0.55));
                }
            }

            // Active luminous value arc (warm terracotta / muted steel blue)
            if val > 0.01 {
                let mut val_arc = PathBuilder::stroke(px(2.2));
                let v_steps = ((val * 24.0).ceil() as usize).max(2);
                for i in 0..=v_steps {
                    let t = (i as f32 / v_steps as f32) * val;
                    let ang = (start_deg + t * sweep_deg).to_radians();
                    let pt = point(
                        px(px_f(center.x) + outer_r * ang.cos()),
                        px(px_f(center.y) + outer_r * ang.sin()),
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

            // Matte dark circular dial body (#25252b) + recessed shadow ring
            let mut body_poly = PathBuilder::fill();
            let segs = 28usize;
            let mut pts = Vec::with_capacity(segs);
            for i in 0..segs {
                let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                pts.push(point(
                    px(px_f(center.x) + dial_r * a.cos()),
                    px(px_f(center.y) + dial_r * a.sin()),
                ));
            }
            body_poly.add_polygon(&pts, true);
            if let Ok(path) = body_poly.build() {
                window.paint_path(path, to_gpui_hsla(Color::hex(0x25252b)));
            }

            // Dark machined dial perimeter ring
            let mut rim_ring = PathBuilder::stroke(px(1.0));
            for i in 0..=segs {
                let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                let pt = point(
                    px(px_f(center.x) + dial_r * a.cos()),
                    px(px_f(center.y) + dial_r * a.sin()),
                );
                if i == 0 {
                    rim_ring.move_to(pt);
                } else {
                    rim_ring.line_to(pt);
                }
            }
            if let Ok(path) = rim_ring.build() {
                window.paint_path(path, to_gpui_hsla(Color::hex(0x0f0f13)));
            }

            // Subtle top specular rim arc highlight (#3d3d46) across upper edge (205°..335°)
            let mut top_rim = PathBuilder::stroke(px(1.1));
            for i in 0..=12usize {
                let a = (205.0_f32 + (i as f32 / 12.0) * 130.0).to_radians();
                let pt = point(
                    px(px_f(center.x) + (dial_r - 0.8) * a.cos()),
                    px(px_f(center.y) + (dial_r - 0.8) * a.sin()),
                );
                if i == 0 {
                    top_rim.move_to(pt);
                } else {
                    top_rim.line_to(pt);
                }
            }
            if let Ok(path) = top_rim.build() {
                window.paint_path(path, to_gpui_hsla(Color::hex(0x3d3d46)));
            }

            // Crisp 2px radial pointer notch inside the dial
            let cur_ang = (start_deg + val * sweep_deg).to_radians();
            let mut needle = PathBuilder::stroke(px(2.0));
            needle.move_to(point(
                px(px_f(center.x) + (dial_r * 0.25) * cur_ang.cos()),
                px(px_f(center.y) + (dial_r * 0.25) * cur_ang.sin()),
            ));
            needle.line_to(point(
                px(px_f(center.x) + (dial_r * 0.90) * cur_ang.cos()),
                px(px_f(center.y) + (dial_r * 0.90) * cur_ang.sin()),
            ));
            if let Ok(path) = needle.build() {
                window.paint_path(
                    path,
                    to_gpui_hsla(if val > 0.01 { p.silver_primary() } else { p.steel_secondary() }),
                );
            }
        },
    );

    let pct_str: SharedString = format!("{:.0}%", val * 100.0).into();
    let mut box_el = div()
        .id(SharedString::from(format!("knob-{elem_id}")))
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .bg(to_gpui_rgb(p.arena_well()))
        .border_1()
        .border_color(to_gpui_rgb(p.arena_seam()))
        .rounded(px(0.0))
        .px(px(4.0))
        .py(px(3.0))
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
        .child(dial.w_full().flex_1().min_h(px(36.0)))
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(9.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .truncate()
                        .child(label),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(9.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(pct_str),
                ),
        );

    if show_midi_badge {
        box_el = box_el.child(
            div()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .px(px(3.0))
                .py(px(1.0))
                .rounded(px(0.0))
                .bg(to_gpui_hsla_alpha(Color::hex(0x1b6d75), 0.85))
                .border_1()
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
                .font_family("Consolas")
                .text_size(px(8.0))
                .font_weight(FontWeight::BOLD)
                .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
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

/// Interactive Machined Broadcast Vertical Channel Fader / Twin-Rail T-Bar Crossfader.
/// Renders flanking calibrated scale ticks, a narrow 5px recessed #08080a groove with thin
/// internal meter line, and a multi-band machined metallic fader cap with drop shadow and
/// crisp 1.5px center index line (ZERO giant solid brown blocks).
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

    div()
        .id(SharedString::from(format!("vfader-{elem_id}")))
        .relative()
        .w_full()
        .flex_1()
        .min_h(px(76.0))
        .bg(to_gpui_rgb(p.app_base()))
        .border_1()
        .border_color(to_gpui_rgb(p.hairline()))
        .rounded(px(2.0))
        .overflow_hidden()
        .cursor_ns_resize()
        .child({
            let bounds_cell = Rc::clone(&track_bounds);
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, cx| {
                    let x0 = px_f(bounds.left());
                    let y0 = px_f(bounds.top());
                    let w = px_f(bounds.size.width).max(20.0);
                    let h = px_f(bounds.size.height).max(48.0);
                    let mid_x = x0 + w * 0.5;

                    let cap_h = if is_tbar { 18.0 } else { 14.0 };
                    let cap_w = if is_tbar {
                        (w - 6.0).clamp(36.0, 56.0)
                    } else {
                        (w - 10.0).clamp(22.0, 28.0)
                    };
                    let pad_y = cap_h * 0.5 + 4.0;
                    let travel = (h - pad_y * 2.0).max(16.0);
                    let groove_top = pad_y;
                    let groove_bot = y0 + h - pad_y;
                    let groove_h = travel;

                    // Flanking fine printed calibration scale ticks (0, 25, 50, 75, 100 + minors)
                    for step in 0..=10usize {
                        let frac = step as f32 / 10.0;
                        let ty = y0 + groove_top + frac * groove_h;
                        let is_major = step == 0 || step == 5 || step == 10;
                        let tick_len = if is_major { 6.0 } else { 3.5 };
                        let tick_col = to_gpui_hsla_alpha(
                            if is_major { p.steel_secondary() } else { p.steel_tertiary() },
                            if is_major { 0.72 } else { 0.45 },
                        );
                        let spread = if is_tbar { 12.0 } else { 6.5 };
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(px(mid_x - spread - tick_len), px(ty)), size(px(tick_len), px(1.0))),
                            tick_col,
                        ));
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(px(mid_x + spread), px(ty)), size(px(tick_len), px(1.0))),
                            tick_col,
                        ));
                    }

                    if is_tbar {
                        // Twin slim vertical guide rails for Broadcast T-Bar
                        for offset in [-7.5_f32, 4.5_f32] {
                            window.paint_quad(gpui::quad(
                                Bounds::new(
                                    point(px(mid_x + offset), px(y0 + groove_top)),
                                    size(px(3.5), px(groove_h)),
                                ),
                                px(1.0),
                                to_gpui_hsla(Color::hex(0x08080a)),
                                px(1.0),
                                to_gpui_hsla(Color::hex(0x282830)),
                                BorderStyle::Solid,
                            ));
                        }
                        // Subtle center travel meter line between rails
                        let active_h = norm * groove_h;
                        window.paint_quad(gpui::fill(
                            Bounds::new(
                                point(px(mid_x - 1.0), px(groove_bot - active_h)),
                                size(px(2.0), px(active_h)),
                            ),
                            to_gpui_hsla_alpha(fill_color, 0.7),
                        ));
                    } else {
                        // Narrow 5px deeply recessed #08080a fader groove
                        window.paint_quad(gpui::quad(
                            Bounds::new(
                                point(px(mid_x - 2.5), px(y0 + groove_top)),
                                size(px(5.0), px(groove_h)),
                            ),
                            px(1.5),
                            to_gpui_hsla(Color::hex(0x08080a)),
                            px(1.0),
                            to_gpui_hsla(Color::hex(0x23232a)),
                            BorderStyle::Solid,
                        ));

                        // Subtle thin active meter inside groove
                        let active_h = (norm * groove_h).max(0.0);
                        if active_h > 1.0 {
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    point(px(mid_x - 1.25), px(groove_bot - active_h)),
                                    size(px(2.5), px(active_h)),
                                ),
                                to_gpui_hsla_alpha(fill_color, 0.72),
                            ));
                        }
                    }

                    // Precision machined metallic fader cap centered at norm
                    let cap_cy = y0 + groove_top + (1.0 - norm) * groove_h;
                    let cap_x = mid_x - cap_w * 0.5;
                    let cap_y = cap_cy - cap_h * 0.5;

                    // Drop shadow beneath machined cap
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 0.5), px(cap_y + 2.5)),
                            size(px(cap_w), px(cap_h)),
                        ),
                        to_gpui_hsla_alpha(Color::hex(0x000000), 0.65),
                    ));

                    // Outer dark bezel
                    window.paint_quad(gpui::quad(
                        Bounds::new(point(px(cap_x), px(cap_y)), size(px(cap_w), px(cap_h))),
                        px(2.0),
                        to_gpui_hsla(Color::hex(0x282830)),
                        px(1.0),
                        to_gpui_hsla(Color::hex(0x101014)),
                        BorderStyle::Solid,
                    ));

                    // Top specular edge highlight (#52525c)
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cap_x + 1.0), px(cap_y + 1.0)), size(px(cap_w - 2.0), px(1.5))),
                        to_gpui_hsla(Color::hex(0x52525c)),
                    ));
                    // Upper metallic chamfer (#34343d)
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cap_x + 1.0), px(cap_y + 2.5)), size(px(cap_w - 2.0), px(cap_h * 0.24))),
                        to_gpui_hsla(Color::hex(0x36363f)),
                    ));
                    // Recessed center grip band (#1c1c22)
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_cy - 2.5)),
                            size(px(cap_w - 2.0), px(5.0)),
                        ),
                        to_gpui_hsla(Color::hex(0x1b1b21)),
                    ));
                    // Lower shadow chamfer (#222229)
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_cy + 2.5)),
                            size(px(cap_w - 2.0), px((cap_h * 0.24).max(2.0))),
                        ),
                        to_gpui_hsla(Color::hex(0x24242c)),
                    ));
                    // Bottom edge shadow (#0a0a0c)
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_y + cap_h - 2.0)),
                            size(px(cap_w - 2.0), px(1.2)),
                        ),
                        to_gpui_hsla(Color::hex(0x0a0a0c)),
                    ));

                    // Crisp 1.5px white / terracotta center index line across machined cap
                    let index_col = if is_tbar || fill_color == p.primary {
                        p.primary
                    } else {
                        p.silver_primary()
                    };
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 2.0), px(cap_cy - 0.75)),
                            size(px(cap_w - 4.0), px(1.5)),
                        ),
                        to_gpui_hsla(index_col),
                    ));
                    let _ = cx;
                },
            )
            .absolute()
            .size_full()
        })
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

/// High-Definition `1.3px`-Stride CDJ-3000 / ShowKontrol 3-Band RGB Waveform
/// (`#214e8a` sub-bass, `#b86e35` midrange, `#d8dee9` transient peaks)
/// with fine beatgrid, crimson downbeats, Hot-Cue triangles, and razor-thin playhead needle.
pub fn cdj_waveform_canvas(
    deck: &DjDeckStatus,
    beat_phase: f32,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let playhead = deck.playhead_norm.clamp(0.0, 1.0);
    let cues = deck.hot_cues;
    let seed = f32::from(deck.deck_id) * 1.73;
    let is_playing = deck.playing;

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width).max(80.0);
            let h = px_f(bounds.size.height).max(22.0);
            let mid_y = y0 + h * 0.56;

            // Deep #131313 industrial waveform well (0px radius)
            window.paint_quad(gpui::quad(
                bounds,
                px(0.0),
                to_gpui_hsla(p.arena_well()),
                px(1.0),
                to_gpui_hsla(p.arena_seam()),
                BorderStyle::Solid,
            ));

            // Center zero axis hairline
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(x0 + 2.0), px(mid_y)), size(px(w - 4.0), px(1.0))),
                to_gpui_hsla_alpha(p.steel_tertiary(), 0.25),
            ));

            // Subtle vertical beatgrid every beat + crimson 1px downbeat bar markers every 4 beats
            let scroll = playhead * 32.0 + if is_playing { beat_phase * 0.25 } else { 0.0 };
            for i in 0..32usize {
                let gx = x0 + (((i as f32) - scroll.fract()) / 32.0) * w;
                if gx > x0 + 2.0 && gx < x0 + w - 2.0 {
                    let is_downbeat = i % 4 == 0;
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(gx), px(y0 + 1.0)), size(px(1.0), px(h - 2.0))),
                        to_gpui_hsla_alpha(
                            if is_downbeat { p.destructive } else { p.silver_primary() },
                            if is_downbeat { 0.45 } else { 0.08 },
                        ),
                    ));
                }
            }

            // 180+ razor-sharp 1.3px-wide 3-band spectral bars
            let cols = ((w / 2.0) as usize).clamp(120, 240);
            let col_step = (w - 4.0) / cols as f32;
            let bar_w = (col_step * 0.72).clamp(1.0, 1.5);
            let low_col = Color::hex(0x214e8a);
            let mid_col = Color::hex(0xb86e35);
            let high_col = Color::hex(0xd8dee9);

            for c in 0..cols {
                let u = c as f32 / cols as f32 + playhead * 0.45;
                // Realistic musical phrase macro-envelope + punchy kicks + off-beat transients
                let phrase_env = (0.45 + 0.55 * (u * 5.2 + seed).sin().abs())
                    * (0.72 + 0.28 * (u * 13.0 + seed).cos());
                let kick = ((u * 48.0 + seed).cos().powi(6)).abs();
                let snare_hat = ((u * 96.0 + seed * 1.9).sin().powi(4)).abs();
                let micro_tex = ((u * 173.0 + seed * 2.7).sin() * 0.5 + 0.5).powf(0.8);

                let bass = (phrase_env * (0.45 + 0.55 * kick)).clamp(0.10, 1.0);
                let mid = (phrase_env * (0.35 + 0.45 * micro_tex)).clamp(0.08, 0.92);
                let high = (phrase_env * (0.20 + 0.65 * snare_hat * micro_tex)).clamp(0.04, 0.85);

                let bx = x0 + 2.0 + (c as f32) * col_step;
                let max_up = h * 0.44;
                let max_dn = h * 0.36;

                let low_up = (bass * max_up).max(1.5);
                let low_dn = (bass * max_dn).max(1.5);
                let mid_up = (mid * max_up * 0.78).max(1.2);
                let mid_dn = (mid * max_dn * 0.74).max(1.2);
                let high_up = (high * max_up * 0.52).max(1.0);
                let high_dn = (high * max_dn * 0.48).max(1.0);

                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - low_up)), size(px(bar_w), px(low_up + low_dn))),
                    to_gpui_hsla_alpha(low_col, 0.90),
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - mid_up)), size(px(bar_w), px(mid_up + mid_dn))),
                    to_gpui_hsla_alpha(mid_col, 0.84),
                ));
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - high_up)), size(px(bar_w), px(high_up + high_dn))),
                    to_gpui_hsla_alpha(high_col, 0.76),
                ));
            }

            // Tiny triangular Hot-Cue markers along top edge
            let cue_colors = [p.primary, p.preview, p.silver_primary(), p.steel_secondary()];
            for (idx, cue) in cues.into_iter().enumerate() {
                if cue > 0.01 {
                    let cx_pos = x0 + (cue * 0.85 + 0.08) * w;
                    let mut tri = PathBuilder::fill();
                    tri.move_to(point(px(cx_pos - 3.0), px(y0 + 1.0)));
                    tri.line_to(point(px(cx_pos + 3.0), px(y0 + 1.0)));
                    tri.line_to(point(px(cx_pos), px(y0 + 5.5)));
                    tri.close();
                    if let Ok(path) = tri.build() {
                        window.paint_path(path, to_gpui_hsla(cue_colors[idx % 4]));
                    }
                }
            }

            // Razor-thin 1.5px white playhead needle
            let needle_x = x0 + w * 0.36;
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(needle_x), px(y0 + 1.0)), size(px(1.5), px(h - 2.0))),
                to_gpui_hsla(p.silver_primary()),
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
                        p.steel_secondary()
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
                    GraphNodeKind::Chop => p.steel_secondary(),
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
                    gpui::TextAlign::Left,
                    None,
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
    let edges = arena.edge_blend_4;
    let warp_on = arena.slice_warp_enabled;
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
                px(0.0),
                to_gpui_hsla(p.arena_well()),
                px(1.0),
                to_gpui_hsla(p.arena_seam()),
                BorderStyle::Solid,
            ));

            let cols = 8usize;
            let rows = 4usize;
            for c in 1..cols {
                let gx = x0 + w * (c as f32 / cols as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(gx), px(y0)), size(px(1.0), px(h))),
                    to_gpui_hsla_alpha(p.arena_control(), 0.7),
                ));
            }
            for r in 1..rows {
                let gy = y0 + h * (r as f32 / rows as f32);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
                    to_gpui_hsla_alpha(p.arena_control(), 0.7),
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

            let quad_left = px_f(pts[0].x).max(px_f(pts[3].x));
            let quad_right = px_f(pts[1].x).min(px_f(pts[2].x));
            let quad_top = px_f(pts[0].y).max(px_f(pts[1].y));
            let quad_bot = px_f(pts[2].y).min(px_f(pts[3].y));
            let qw = (quad_right - quad_left).max(10.0);
            let qh = (quad_bot - quad_top).max(10.0);
            let blend_tint = to_gpui_hsla_alpha(p.arena_teal(), 0.22);

            if edges[0] > 0.005 {
                let fw = qw * edges[0].clamp(0.0, 0.45);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(quad_left), px(quad_top)), size(px(fw), px(qh))),
                    blend_tint,
                ));
            }
            if edges[1] > 0.005 {
                let fw = qw * edges[1].clamp(0.0, 0.45);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(quad_right - fw), px(quad_top)), size(px(fw), px(qh))),
                    blend_tint,
                ));
            }
            if edges[2] > 0.005 {
                let fh = qh * edges[2].clamp(0.0, 0.45);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(quad_left), px(quad_top)), size(px(qw), px(fh))),
                    blend_tint,
                ));
            }
            if edges[3] > 0.005 {
                let fh = qh * edges[3].clamp(0.0, 0.45);
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(quad_left), px(quad_bot - fh)), size(px(qw), px(fh))),
                    blend_tint,
                ));
            }

            let mut pb = PathBuilder::stroke(px(1.75));
            pb.add_polygon(&pts, true);
            if let Ok(path) = pb.build() {
                window.paint_path(
                    path,
                    to_gpui_hsla(if warp_on {
                        p.arena_teal_bright()
                    } else {
                        p.arena_muted()
                    }),
                );
            }
            let mut diag = PathBuilder::stroke(px(1.0)).dash_array(&[px(4.0), px(4.0)]);
            diag.move_to(pts[0]);
            diag.line_to(pts[2]);
            diag.move_to(pts[1]);
            diag.line_to(pts[3]);
            if let Ok(path) = diag.build() {
                window.paint_path(path, to_gpui_hsla_alpha(p.arena_muted(), 0.5));
            }

            let corner_names = ["TL", "TR", "BR", "BL"];
            let font = gpui::font("Consolas");
            for (idx, pt) in pts.into_iter().enumerate() {
                window.paint_quad(gpui::fill(
                    Bounds::new(
                        point(px(px_f(pt.x) - 4.0), px(px_f(pt.y) - 4.0)),
                        size(px(8.0), px(8.0)),
                    ),
                    to_gpui_hsla(if idx == 0 || idx == 2 {
                        p.arena_teal_bright()
                    } else {
                        p.arena_amber()
                    }),
                ));
                let lbl: SharedString = corner_names[idx].into();
                let run = gpui::TextRun {
                    len: lbl.len(),
                    font: font.clone(),
                    color: to_gpui_hsla(p.arena_text()),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(lbl, px(8.5), &[run], None);
                let lx = if idx == 0 || idx == 3 {
                    px_f(pt.x) + 6.0
                } else {
                    px_f(pt.x) - 18.0
                };
                let ly = if idx < 2 {
                    px_f(pt.y) + 3.0
                } else {
                    px_f(pt.y) - 12.0
                };
                let _ = shaped.paint(
                    point(px(lx), px(ly)),
                    px(10.0),
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }

            let info: SharedString = format!(
                "Slice 1 · L{:.0}% R{:.0}% T{:.0}% B{:.0}%",
                edges[0] * 100.0,
                edges[1] * 100.0,
                edges[2] * 100.0,
                edges[3] * 100.0
            )
            .into();
            let run = gpui::TextRun {
                len: info.len(),
                font,
                color: to_gpui_hsla(p.arena_text()),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(info, px(8.5), &[run], None);
            window.paint_quad(gpui::fill(
                Bounds::new(
                    point(px(x0 + w * 0.5 - 92.0), px(y0 + h - 13.0)),
                    size(px(184.0), px(12.0)),
                ),
                to_gpui_hsla_alpha(Color::hex(0x0b0b0b), 0.88),
            ));
            let _ = shaped.paint(
                point(px(x0 + w * 0.5 - 88.0), px(y0 + h - 12.0)),
                px(11.0),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        },
    )
}

/// Interactive draggable 4-corner perspective warp & soft edge-blend canvas (`TL/TR/BR/BL`).
pub fn interactive_slice_warp_canvas(
    slice: OutputSlice,
    arena: &ArenaDeckState,
    p: StudioPalette,
    on_corner_move: impl Fn(usize, [f32; 2], &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let corners = arena.slice_corners;
    let canvas_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let active_corner = Rc::new(Cell::new(0usize));
    let on_corner = Rc::new(on_corner_move);
    let on_corner_down = Rc::clone(&on_corner);
    let on_corner_drag = Rc::clone(&on_corner);
    let bounds_down = Rc::clone(&canvas_bounds);
    let active_down = Rc::clone(&active_corner);
    let active_drag = Rc::clone(&active_corner);

    div()
        .id("interactive-slice-warp-canvas")
        .relative()
        .w_full()
        .h_full()
        .cursor_crosshair()
        .child({
            let bounds_cell = Rc::clone(&canvas_bounds);
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        })
        .child(slice_mapping_canvas(slice, arena, p).size_full())
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_down.get();
            let bw = px_f(b.size.width).max(1.0);
            let bh = px_f(b.size.height).max(1.0);
            let nx = ((px_f(ev.position.x) - px_f(b.left())) / bw).clamp(0.02, 0.98);
            let ny = ((px_f(ev.position.y) - px_f(b.top())) / bh).clamp(0.02, 0.98);
            let mut best_i = 0usize;
            let mut best_d = f32::MAX;
            for (i, c) in corners.iter().enumerate() {
                let d = (c[0] - nx).hypot(c[1] - ny);
                if d < best_d {
                    best_d = d;
                    best_i = i;
                }
            }
            active_down.set(best_i);
            on_corner_down(best_i, [nx, ny], window, cx);
        })
        .on_drag(DragParam::new(ParamDragId::SliceCorner, 0.0), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == ParamDragId::SliceCorner {
                let b = ev.bounds;
                let bw = px_f(b.size.width).max(1.0);
                let bh = px_f(b.size.height).max(1.0);
                let nx = ((px_f(ev.event.position.x) - px_f(b.left())) / bw).clamp(0.02, 0.98);
                let ny = ((px_f(ev.event.position.y) - px_f(b.top())) / bh).clamp(0.02, 0.98);
                on_corner_drag(active_drag.get(), [nx, ny], window, cx);
            }
        })
}

/// Interactive Clip Timeline Scrubber (`32px`) with Resolume teal played bars & drag scrubbing.
pub fn interactive_clip_timeline(
    arena: &ArenaDeckState,
    p: StudioPalette,
    on_scrub: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let playhead = arena.clip_playhead.clamp(0.0, 1.0);
    let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let bounds_down = Rc::clone(&bounds_cell);
    let on_scrub = Rc::new(on_scrub);
    let on_scrub_down = Rc::clone(&on_scrub);
    let on_scrub_drag = Rc::clone(&on_scrub);

    div()
        .id("interactive-clip-timeline")
        .relative()
        .w_full()
        .h(px(32.0))
        .cursor_ew_resize()
        .child(
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(clip_timeline_canvas(arena, p).size_full())
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let b = bounds_down.get();
            let bw = px_f(b.size.width);
            if bw > 1.0 {
                let n = ((px_f(ev.position.x) - px_f(b.left())) / bw).clamp(0.0, 1.0);
                on_scrub_down(n, window, cx);
            }
        })
        .on_drag(DragParam::new(ParamDragId::ClipPlayhead, playhead), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == ParamDragId::ClipPlayhead {
                let n = drag.step(px_f(ev.event.position.x), ev.bounds, ev.event.modifiers.shift);
                on_scrub_drag(n, window, cx);
            }
        })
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
                px(0.0),
                to_gpui_hsla(p.arena_well()),
                px(1.0),
                to_gpui_hsla(p.arena_seam()),
                BorderStyle::Solid,
            ));

            // 16-beat rhythmic grid lines
            for beat in 1..16usize {
                let bx = x0 + w * (beat as f32 / 16.0);
                let is_bar = beat % 4 == 0;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(y0 + 1.0)), size(px(1.0), px(h - 2.0))),
                    to_gpui_hsla_alpha(p.arena_muted(), if is_bar { 0.35 } else { 0.14 }),
                ));
            }

            // Active In..Out trim region
            let rx = x0 + in_n * w;
            let rw = ((out_n - in_n) * w).max(4.0);
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(rx), px(y0 + 2.0)), size(px(rw), px(h - 4.0))),
                to_gpui_hsla_alpha(p.arena_control(), 0.45),
            ));

            // Procedural audio waveform inside trim region (96 crisp bars)
            let bars = 96usize;
            let bar_w = ((w - 4.0) / bars as f32).max(1.2);
            let mid_y = y0 + h * 0.54;
            for i in 0..bars {
                let u = i as f32 / bars as f32;
                let in_range = u >= in_n && u <= out_n;
                let amp = ((u * 43.0).sin().abs() * 0.55 + (u * 17.0).cos().abs() * 0.45)
                    .clamp(0.10, 1.0);
                let bh = amp * (h * 0.66);
                let bx = x0 + 2.0 + u * (w - 4.0);
                let col = if u <= playhead && in_range {
                    to_gpui_hsla_alpha(p.arena_teal(), 0.85)
                } else if in_range {
                    to_gpui_hsla_alpha(p.arena_muted(), 0.45)
                } else {
                    to_gpui_hsla_alpha(p.arena_control(), 0.4)
                };
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(bx), px(mid_y - bh * 0.5)), size(px((bar_w - 0.5).max(1.0)), px(bh))),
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
                    to_gpui_hsla_alpha(p.arena_teal(), 0.26),
                ));
            }

            // Cue markers
            for c in cues.into_iter().flatten() {
                let cx_pos = x0 + c.clamp(0.0, 1.0) * w;
                window.paint_quad(gpui::fill(
                    Bounds::new(point(px(cx_pos), px(y0 + h - 5.0)), size(px(2.0), px(4.0))),
                    to_gpui_hsla(p.arena_teal_bright()),
                ));
            }

            // Playhead line + top bright teal wedge
            let px_pos = x0 + playhead * (w - 2.0);
            window.paint_quad(gpui::fill(
                Bounds::new(point(px(px_pos), px(y0 + 1.0)), size(px(1.5), px(h - 2.0))),
                to_gpui_hsla(p.arena_teal_bright()),
            ));
            let mut wedge = PathBuilder::fill();
            wedge.move_to(point(px(px_pos - 3.5), px(y0 + 1.0)));
            wedge.line_to(point(px(px_pos + 4.5), px(y0 + 1.0)));
            wedge.line_to(point(px(px_pos + 0.5), px(y0 + 6.0)));
            wedge.close();
            if let Ok(path) = wedge.build() {
                window.paint_path(path, to_gpui_hsla(p.arena_teal_bright()));
            }
        },
    )
}
