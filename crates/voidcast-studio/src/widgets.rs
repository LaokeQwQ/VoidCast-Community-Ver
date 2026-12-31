//! Studio Hardware × Resolume Arena Custom Interactive Widgets (`gpui::canvas` + `on_drag_move`).
//!
//! Zero toy flat bars:
//! - Resolume-style 20px inset dark recessed sliders (translucent tinted fill + 2px leading cap
//!   + optional center-zero bipolar tick, `Shift` = 0.1x precision, right-click/double-click reset)
//! - Hardware 4x MSAA `gpui::canvas` 8-Knob Rotary Encoders (270° arc + modulation ghost ring)
//! - Hardware 4x MSAA `gpui::canvas` Vertical Channel Faders & Broadcast T-Bar Crossfader
//! - Hardware 4x MSAA `gpui::canvas` 28-segment Stereo L/R LED dB Peak Meter (`L` / `R`)
//! - Hardware 4x MSAA `gpui::canvas` 3-Band RGB DJ Booth Waveform (Pro DJ Link / StageLinQ)
//! - Hardware 4x MSAA `gpui::canvas` Adaptive clip ruler, trim range, cues and scrub bar
//! - Hardware 4x MSAA `gpui::canvas` Pull-Based Bezier Node Graph & 2D Slice Perspective Preview

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{
    canvas, div, point, prelude::*, px, size, App, BorderStyle, Bounds, Context, Empty,
    FontWeight, MouseButton, PathBuilder, Pixels, Render, SharedString, Window,
};
use gpui_component::h_flex;

use crate::i18n::Strings;
use crate::icons::icon_svg;
use crate::theme::{
    compact_px, desk_font, mono_family, to_gpui_hsla, to_gpui_hsla_alpha, to_gpui_rgb, ui_px,
    Color, StudioPalette,
};
use crate::workspace::{
    ArenaDeckState, DjDeckStatus, GraphNodeKind, ModSource, NodeGraphCanvas, OutputSlice,
};

/// Unique identifier for continuous drag parameter controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamDragId {
    MasterOpacity,
    Beat(&'static str, u8),
    Crossfader,
    TBar,
    LayerOpacity(usize),
    LayerAudioLevel(usize),
    LayerAutoTrans(usize),
    LayerScale(usize),
    LayerPosX(usize),
    LayerPosY(usize),
    LayerRotZ(usize),
    EffectOpacity(usize),
    EffectParam(usize),
    Knob(usize),
    ClipSpeed(u64),
    ClipIn,
    ClipOut,
    ClipOpacity(u64),
    ClipScale(u64),
    ClipPosX(u64),
    ClipPosY(u64),
    ClipRotZ(u64),
    EdgeBlend,
    EdgeBlendEdge(usize),
    SliceCorner,
    ClipPlayhead(u64),
}

/// Extracts `f32` logical pixels from `gpui::Pixels`.
#[inline]
fn px_f(p: Pixels) -> f32 {
    f32::from(p)
}

/// Keep a one-pixel line one pixel wide while its position changes, including
/// on 125% displays. Only painting is snapped; cursor and timeline math stay
/// in logical coordinates.
#[inline]
fn pixel_rect(scale: f32, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    let snap = |value: f32| px((value * scale).round() / scale);
    let extent = |value: f32| px((value * scale).round().max(1.) / scale);
    Bounds::new(point(snap(x), snap(y)), size(extent(w), extent(h)))
}

// The track's fill already shows the knob value. Draw the separate audio
// meter as an actual 0..1 level, never a synthetic pulse or a baseline on
// disconnect. Non-audio modulation keeps its offset around the knob.
fn modulation_position(source: ModSource, level: f32, value: f32) -> Option<f32> {
    if source == ModSource::None || !(0.0..=1.0).contains(&level) {
        return None;
    }
    Some(match source {
        ModSource::Fft | ModSource::Env => level,
        _ => (value + (level - 0.5) * 0.25).clamp(0.0, 1.0),
    })
}

// Approximate each arc to <0.1 physical pixel sagitta at normal control
// sizes. The cost follows arc length, not the area of the workspace.
fn arc_steps(radius: f32, radians: f32, scale: f32) -> usize {
    let density = (radius * scale / 0.8)
        .sqrt()
        .max(16. / std::f32::consts::PI);
    (radians * density).ceil().clamp(2., 128.) as usize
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
            last_coord_bits: AtomicU32::new(f32::NAN.to_bits()),
        }
    }

    pub fn step(&self, cursor_x: f32, bounds: Bounds<Pixels>, shift: bool) -> f32 {
        let left = px_f(bounds.left());
        let width = px_f(bounds.size.width).max(1.0);
        let prev_x = f32::from_bits(self.last_coord_bits.load(Ordering::Relaxed));
        let next_norm = if shift {
            let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
            let delta = if prev_x.is_finite() { ((cursor_x - prev_x) / width) * 0.1 } else { 0.0 };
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
        let next_norm = if shift {
            let cur = f32::from_bits(self.fine_norm.load(Ordering::Relaxed));
            let delta = if prev_y.is_finite() { ((prev_y - cursor_y) / height) * 0.1 } else { 0.0 };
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
        let next_norm = if prev_y.is_finite() {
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

/// Mapping is a single press, not a parameter edit. Do not install the normal
/// drag/reset handlers: a move would toggle Learn back off, and a reset could
/// change the live value. The callback routes the press to the active target.
fn learn_only(
    control: gpui::Stateful<gpui::Div>,
    current: f32,
    on_change: Rc<impl Fn(f32, &mut Window, &mut App) + 'static>,
) -> gpui::Stateful<gpui::Div> {
    control.cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            if ev.click_count == 1 {
                on_change(current, window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

// DragMove is broadcast to all visible controls of the same payload type.
// A matrix fader and an inspector slider can drive the *same* parameter;
// only the originating widget should translate the pointer coordinates.
struct FaderDrag {
    widget: SharedString,
    value: DragParam,
}

impl FaderDrag {
    fn new(widget: &SharedString, id: ParamDragId, norm: f32) -> Self {
        Self {
            widget: widget.clone(),
            value: DragParam::new(id, norm),
        }
    }

    fn source(&self, widget: &SharedString, id: ParamDragId) -> Option<&DragParam> {
        (self.value.id == id && &self.widget == widget).then_some(&self.value)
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

// A value can sit over either side of the moving fill. Keep unlabelled
// meters stronger, and reserve more contrast for amber/red text on alerts.
fn fader_paint(p: StudioPalette, color: Color, danger: bool, readout: bool) -> (gpui::Hsla, Color) {
    let (fill, edge) = if danger {
        (p.arena_red(), p.arena_red_text())
    } else if color == p.arena_teal() {
        (color, p.arena_teal_bright())
    } else {
        (color, color)
    };
    let alpha = if !readout {
        0.55
    } else if danger {
        0.28
    } else {
        0.33
    };
    (to_gpui_hsla_alpha(fill, alpha), edge)
}

// Opaque paint prevents the changing value behind a MIDI binding from
// showing through the label. Only the armed target is filled with accent.
fn mapping_label(p: StudioPalette, label: SharedString, armed: bool, size_px: f32) -> gpui::Div {
    let (bg, fg) = if armed {
        (p.arena_teal(), p.arena_active_clip_text())
    } else {
        (p.arena_control(), p.arena_teal_bright())
    };
    div()
        .absolute()
        .inset_0()
        .bg(to_gpui_rgb(bg))
        .border_1()
        .border_color(to_gpui_rgb(p.arena_teal_bright()))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .font_family(mono_family())
                .text_size(compact_px(size_px))
                .line_height(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(to_gpui_rgb(fg))
                .child(label),
        )
}

/// Horizontal parameter slider with an optional modulation control and MIDI binding.
pub fn recessed_slider(
    spec: RecessedSliderSpec<'_>,
    p: StudioPalette,
    s: &Strings,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    on_reset: impl Fn(&mut Window, &mut App) + 'static,
    on_cycle_mod: Option<CycleModCallback>,
) -> gpui::Div {
    let norm = spec.norm.clamp(0.0, 1.0);
    let (fill, edge) = fader_paint(p, spec.fill_color, spec.danger_mode, true);
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);
    let drag_id = spec.drag_id;
    let widget = SharedString::from(format!("slider-trk-{}", spec.elem_id));

    let mut track = div()
        .id(widget.clone())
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
            p.arena_seam()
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
        // Keep the readout legible over the filled portion.
        .child(
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(fill),
        );

    if spec.bipolar {
        // A neutral detent belongs on the rim, never through the digits.
        track = track.child(
            div()
                .absolute()
                .top_0()
                .h(px(3.0))
                .left(gpui::relative(0.5))
                .w(px(1.5))
                .bg(to_gpui_hsla_alpha(p.arena_muted(), 0.85)),
        );
    }
    if let Some(mod_pos) = modulation_position(spec.mod_source, spec.mod_level, norm) {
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

    // Show the authored level below the text and modulation above it.
    track = track.child(
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .h(px(1.5))
            .w(gpui::relative(norm))
            .bg(to_gpui_rgb(edge)),
    );
    // Numeric readout inside the trough, with a separate source tag.
    let mut inner_overlay = h_flex()
        .absolute()
        .inset_0()
        .px(px(5.0))
        .justify_between()
        .items_center();

    if spec.label_width_px == 0.0 {
        inner_overlay = inner_overlay.child(
            div()
                .min_w_0()
                .text_size(compact_px(11.))
                .line_height(px(14.))
                .text_color(to_gpui_rgb(p.arena_text()))
                .truncate()
                .child(spec.label.clone()),
        );
    } else if spec.mod_source != ModSource::None {
        inner_overlay = inner_overlay.child(
            div()
                .min_w_0()
                .truncate()
                .text_size(compact_px(11.))
                .line_height(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.arena_amber_text()))
                .child(spec.mod_source.short_label(s)),
        );
    } else {
        inner_overlay = inner_overlay.justify_center();
    }

    inner_overlay = inner_overlay.child(
        div()
            .font_family(mono_family())
            .text_size(compact_px(11.5))
            .line_height(px(14.))
            .whitespace_nowrap()
            .flex_shrink_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgb(if spec.danger_mode {
                p.arena_red_text()
            } else {
                p.arena_text()
            }))
            .child(spec.value_text.clone()),
    );
    track = track.child(inner_overlay);

    let mapping = spec.midi_badge.is_some();
    if let Some(badge_txt) = spec.midi_badge {
        track = track.child(mapping_label(p, badge_txt, spec.midi_armed, 9.5));
    }

    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_reset_dbl = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);

    let track = if mapping {
        learn_only(track, norm, on_change)
    } else {
        track
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                if ev.modifiers.shift {
                    return;
                }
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
            .on_drag(FaderDrag::new(&widget, drag_id, norm), |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| EmptyDragGhost)
            })
            .on_drag_move::<FaderDrag>(move |ev, window, cx| {
                if let Some(drag) = ev.drag(cx).source(&widget, drag_id) {
                    let n = drag.step(
                        px_f(ev.event.position.x),
                        ev.bounds,
                        ev.event.modifiers.shift,
                    );
                    on_change_drag(n, window, cx);
                }
            })
    };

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
        if let Some(cb) = on_cycle_mod.filter(|_| !mapping) {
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
                    .text_size(compact_px(11.))
                    .line_height(px(16.))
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
    let large = spec.height_px >= 32.;
    let (fill, edge) = fader_paint(
        p,
        spec.fill_color,
        spec.danger_mode,
        spec.value_text.is_some() && !large,
    );
    let drag_id = spec.drag_id;
    let track_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let on_change = Rc::new(on_change);
    let on_reset = Rc::new(on_reset);

    let on_change_down = Rc::clone(&on_change);
    let bounds_for_down = Rc::clone(&track_bounds);
    let on_reset_right = Rc::clone(&on_reset);
    let on_change_drag = Rc::clone(&on_change);
    let widget = SharedString::from(format!("inline-fader-{}", spec.elem_id));

    let mut el = div()
        .id(widget.clone())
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
            p.arena_seam()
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
            // The end of the fill is the actual parameter position. A full
            // height thumb through a centred number obscures values near
            // 50%; put the high-contrast mark under labelled faders.
            div()
                .h_full()
                .w(gpui::relative(norm))
                .bg(fill)
                .when(spec.value_text.is_some() && norm > 0., |d| {
                    d.border_b(px(if spec.height_px >= 22. { 2. } else { 1. }))
                })
                .when(spec.value_text.is_none(), |d| d.min_w(px(2.)).border_r_2())
                .border_color(to_gpui_rgb(edge)),
        );

    if let Some(val_txt) = spec.value_text {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .font_family(mono_family())
                        .text_size(if spec.height_px >= 24. {
                            ui_px(13.)
                        } else if spec.height_px >= 18. {
                            compact_px(12.)
                        } else {
                            compact_px(11.)
                        })
                        .line_height(px(if spec.height_px >= 24. { 18. } else { 13. }))
                        .whitespace_nowrap()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(large, |label| {
                            label.px(px(7.)).py(px(2.)).rounded(px(4.))
                                .bg(to_gpui_hsla_alpha(p.arena_well(), 0.68))
                        })
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(val_txt),
                ),
        );
    }

    if let Some(badge_txt) = spec.midi_badge {
        el = el.child(mapping_label(p, badge_txt, spec.midi_armed, 8.5));
        return learn_only(el, norm, on_change);
    }

    el.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
        if ev.modifiers.shift { return; }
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
    .on_drag(FaderDrag::new(&widget, drag_id, norm), |_, _, _, cx| {
        cx.stop_propagation();
        cx.new(|_| EmptyDragGhost)
    })
    .on_drag_move::<FaderDrag>(move |ev, window, cx| {
        if let Some(drag) = ev.drag(cx).source(&widget, drag_id) {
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
        .border_color(to_gpui_rgb(p.arena_seam()))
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
                    let scale = window.scale_factor();

                    // Recessed groove line
                    window.paint_quad(gpui::fill(
                        pixel_rect(scale, x0 + 6.0, mid_y - 1.5, w - 12.0, 3.0),
                        to_gpui_hsla(p.hairline()),
                    ));
                    // Center detent tick
                    window.paint_quad(gpui::fill(
                        pixel_rect(scale, x0 + w * 0.5 - 0.5, y0 + 2.0, 1.0, h - 4.0),
                        to_gpui_hsla(p.arena_dim()),
                    ));

                    // Machined fader cap
                    let cap_w = 12.0;
                    let travel = (w - 12.0 - cap_w).max(1.0);
                    let cap_x = x0 + 6.0 + norm * travel;
                    window.paint_quad(gpui::quad(
                        pixel_rect(scale, cap_x, y0 + 1.5, cap_w, h - 3.0),
                        px(1.0),
                        to_gpui_hsla(p.arena_control_hover()),
                        px(1.0),
                        to_gpui_hsla(p.arena_seam()),
                        BorderStyle::Solid,
                    ));
                    // Teal center index line
                    window.paint_quad(gpui::fill(
                        pixel_rect(scale, cap_x + cap_w * 0.5 - 0.75, y0 + 2.5, 1.5, h - 5.0),
                        to_gpui_hsla(p.arena_teal_bright()),
                    ));
                },
            )
            .absolute()
            .size_full()
        });

    if let Some(badge_txt) = midi_badge {
        el = el.child(mapping_label(p, badge_txt, midi_armed, 9.0));
        return learn_only(el, norm, on_change);
    }

    el.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
        if ev.modifiers.shift { return; }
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
            let w = px_f(bounds.size.width);
            let h = px_f(bounds.size.height);
            if w < 20. || h < 8. {
                return;
            }
            let scale = window.scale_factor();
            window.paint_quad(gpui::fill(bounds, to_gpui_hsla(p.arena_well())));
            let gap = 1.5;
            let bar_x = x0 + 12.0;
            let bar_w = w - 14.0;
            let segs = ((bar_w / 3.) as usize).clamp(1, 38);
            let seg_w = (bar_w + gap) / segs as f32 - gap;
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
                    window.paint_quad(gpui::fill(pixel_rect(scale, sx, ry, seg_w, row_h), col));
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
            let w = px_f(bounds.size.width);
            let h = px_f(bounds.size.height);
            if w < 16. || h < 26. {
                return;
            }
            let scale = window.scale_factor();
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
            let label_size = compact_px(9.);
            let show_labels = w >= 22.;
            let footer_h = if show_labels {
                px_f(label_size) + 2.
            } else {
                0.
            };
            let bar_w = (w - pad * 2.0 - gap) * 0.5;
            let bar_h = h - pad * 2.0 - footer_h;
            // A short meter should lose segments, not paint over its own labels.
            let segments = ((bar_h / 2.2) as usize).clamp(1, 28);
            let seg_gap = 1.0;
            let seg_h = (bar_h + seg_gap) / segments as f32 - seg_gap;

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
                    window.paint_quad(gpui::fill(pixel_rect(scale, bx, sy, bar_w, seg_h), color));
                }

                if !show_labels {
                    continue;
                }
                // L / R channel label below bar
                let lbl: SharedString = if ch_idx == 0 { "L" } else { "R" }.into();
                let run = gpui::TextRun {
                    len: 1,
                    font: gpui::font(mono_family()),
                    color: to_gpui_hsla(p.arena_muted()),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(lbl, label_size, &[run], None);
                let _ = shaped.paint(
                    point(
                        px(bx + (bar_w - px_f(shaped.width)) * 0.5),
                        px(y0 + h - footer_h - 1.),
                    ),
                    px(footer_h),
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
    let mod_pos = modulation_position(spec.mod_source, spec.mod_level, val).unwrap_or_default();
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
            let scale = window.scale_factor();
            let sweep = sweep_deg.to_radians();
            let steps_bg = arc_steps(outer_r, sweep, scale);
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
            if mod_pos > 0.01 {
                let mut mod_arc = PathBuilder::stroke(px(1.2));
                let m_steps = arc_steps(outer_r + 1.8, sweep * mod_pos, scale);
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
                    window.paint_path(path, to_gpui_hsla_alpha(p.cat_cyan(), 0.75));
                }
            }

            // Value arc in the selected controller color
            if val > 0.01 {
                let mut val_arc = PathBuilder::stroke(px(2.2));
                let v_steps = arc_steps(outer_r, sweep * val, scale);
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

            // Use GPUI's signed-distance circle instead of two independent
            // polygons: antialias the rim and face as one shared boundary.
            let r = px(dial_r);
            window.paint_quad(gpui::quad(
                Bounds::new(point(center.x - r, center.y - r), size(r * 2.0, r * 2.0)),
                r,
                to_gpui_hsla(p.arena_control()),
                px(1.),
                to_gpui_hsla(p.arena_seam()),
                BorderStyle::Solid,
            ));

            // Upper rim (205°..335°)
            let mut top_rim = PathBuilder::stroke(px(1.1));
            let rim_steps = arc_steps(dial_r, 130_f32.to_radians(), scale);
            for i in 0..=rim_steps {
                let a = (205.0_f32 + (i as f32 / rim_steps as f32) * 130.0).to_radians();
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
                window.paint_path(path, to_gpui_hsla(p.hairline()));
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
        .py(px(3.0));
    box_el = if show_midi_badge {
        learn_only(box_el, val, on_change)
    } else {
        box_el.cursor_ns_resize()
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
    };
    box_el = box_el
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
                        .text_size(compact_px(10.5))
                        .line_height(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .truncate()
                        .child(label),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono_family())
                        .text_size(compact_px(10.5))
                        .line_height(px(14.))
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
                .bg(to_gpui_rgb(p.arena_teal()))
                .border_1()
                .border_color(to_gpui_rgb(p.arena_teal_bright()))
                .font_family(mono_family())
                .text_size(compact_px(9.5))
                .line_height(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(to_gpui_rgb(p.arena_active_clip_text()))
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
    let widget = SharedString::from(format!("vfader-{elem_id}"));

    div()
        .id(widget.clone())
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
                                to_gpui_hsla(p.arena_seam()),
                                px(1.0),
                                to_gpui_hsla(p.hairline()),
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
                        // Recessed fader groove
                        window.paint_quad(gpui::quad(
                            Bounds::new(
                                point(px(mid_x - 2.5), px(y0 + groove_top)),
                                size(px(5.0), px(groove_h)),
                            ),
                            px(1.5),
                            to_gpui_hsla(p.arena_seam()),
                            px(1.0),
                            to_gpui_hsla(p.hairline()),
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
                        to_gpui_hsla_alpha(Color::hex(0x000000), 0.24),
                    ));

                    // Outer bezel
                    window.paint_quad(gpui::quad(
                        Bounds::new(point(px(cap_x), px(cap_y)), size(px(cap_w), px(cap_h))),
                        px(2.0),
                        to_gpui_hsla(p.arena_control()),
                        px(1.0),
                        to_gpui_hsla(p.arena_seam()),
                        BorderStyle::Solid,
                    ));

                    // Top edge
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cap_x + 1.0), px(cap_y + 1.0)), size(px(cap_w - 2.0), px(1.5))),
                        to_gpui_hsla(p.hairline()),
                    ));
                    // Upper chamfer
                    window.paint_quad(gpui::fill(
                        Bounds::new(point(px(cap_x + 1.0), px(cap_y + 2.5)), size(px(cap_w - 2.0), px(cap_h * 0.24))),
                        to_gpui_hsla(p.arena_control_hover()),
                    ));
                    // Center grip
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_cy - 2.5)),
                            size(px(cap_w - 2.0), px(5.0)),
                        ),
                        to_gpui_hsla(p.arena_panel()),
                    ));
                    // Lower chamfer
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_cy + 2.5)),
                            size(px(cap_w - 2.0), px((cap_h * 0.24).max(2.0))),
                        ),
                        to_gpui_hsla(p.arena_control()),
                    ));
                    // Bottom seam
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            point(px(cap_x + 1.0), px(cap_y + cap_h - 2.0)),
                            size(px(cap_w - 2.0), px(1.2)),
                        ),
                        to_gpui_hsla(p.arena_seam()),
                    ));

                    // Center index line
                    let index_col = if is_tbar || fill_color == p.primary {
                        p.arena_amber_text()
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
            if ev.modifiers.shift { return; }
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
        .on_drag(FaderDrag::new(&widget, drag_id, norm), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<FaderDrag>(move |ev, window, cx| {
            if let Some(drag) = ev.drag(cx).source(&widget, drag_id) {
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

            let font = desk_font();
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
                    color: to_gpui_hsla(p.arena_text()),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(label, compact_px(10.), &[run], None);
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

mod slice_plane;

fn warp_plane(bounds: Bounds<Pixels>, program: [u32; 2]) -> Option<slice_plane::Plane> {
    slice_plane::Plane::fit(
        [
            px_f(bounds.left()),
            px_f(bounds.top()),
            px_f(bounds.size.width),
            px_f(bounds.size.height),
        ],
        program,
    )
}

/// Hardware 4x MSAA `gpui::canvas` 2D Slice Perspective & Edge-Blend Preview (Advanced Output).
pub fn slice_mapping_canvas(
    _slice: OutputSlice,
    arena: &ArenaDeckState,
    p: StudioPalette,
) -> gpui::Canvas<()> {
    let corners = arena.slice_corners;
    let edges = arena.edge_blend_4;
    let warp_on = arena.slice_warp_enabled;
    // The renderer consumes normalized corners directly, not the legacy
    // slice offset scaled against an imaginary 400 px viewport.
    let program = arena.program_size();

    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let Some(plane) = warp_plane(bounds, program) else {
                return;
            };
            let [x0, y0] = plane.origin;
            let [w, h] = plane.size;
            window.paint_quad(gpui::quad(
                bounds,
                px(0.0),
                to_gpui_hsla(p.arena_well()),
                px(1.0),
                to_gpui_hsla(p.arena_seam()),
                BorderStyle::Solid,
            ));

            window.paint_quad(gpui::fill(
                Bounds::new(point(px(x0), px(y0)), size(px(w), px(h))),
                to_gpui_hsla_alpha(p.arena_control(), 0.32),
            ));
            let cols = (w / 28.).round().clamp(1., 12.) as usize;
            let rows = (h / 28.).round().clamp(1., 12.) as usize;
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

            let pts = corners.map(|uv| {
                let [x, y] = plane.point(uv);
                point(px(x), px(y))
            });

            let quad_left = px_f(pts[0].x).max(px_f(pts[3].x));
            let quad_right = px_f(pts[1].x).min(px_f(pts[2].x));
            let quad_top = px_f(pts[0].y).max(px_f(pts[1].y));
            let quad_bot = px_f(pts[2].y).min(px_f(pts[3].y));
            let qw = (quad_right - quad_left).max(0.);
            let qh = (quad_bot - quad_top).max(0.);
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
            let font = gpui::font(mono_family());
            for (idx, anchor) in pts.into_iter().enumerate() {
                let [hx, hy] = plane.handle(corners[idx]);
                let pt = point(px(hx), px(hy));
                if w < 44. || h < 44. {
                    let mut leader = PathBuilder::stroke(px(1.));
                    leader.move_to(anchor);
                    leader.line_to(pt);
                    if let Ok(path) = leader.build() {
                        window.paint_path(path, to_gpui_hsla(p.arena_muted()));
                    }
                }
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
                if w < 64. || h < 50. {
                    continue;
                }
                let lbl: SharedString = corner_names[idx].into();
                let run = gpui::TextRun {
                    len: lbl.len(),
                    font: font.clone(),
                    color: to_gpui_hsla(p.arena_text()),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(lbl, compact_px(9.), &[run], None);
                let lx = if idx == 0 || idx == 3 {
                    px_f(pt.x) + 6.0
                } else {
                    px_f(pt.x) - 6. - px_f(shaped.width)
                }
                .clamp(x0, x0 + (w - px_f(shaped.width)).max(0.));
                let ly = if idx < 2 {
                    px_f(pt.y) + 3.0
                } else {
                    px_f(pt.y) - 15.0
                }
                .clamp(y0, y0 + (h - 13.).max(0.));
                let _ = shaped.paint(point(px(lx), px(ly)), px(13.), window, cx);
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
                .shape_line(info, compact_px(10.), &[run], None);
            let info_width = px_f(shaped.width) + 10.;
            if info_width > w || h < 76. {
                return;
            }
            let left = x0 + (w - info_width) * 0.5;
            window.paint_quad(gpui::fill(
                Bounds::new(
                    point(px(left), px(y0 + h - 16.)),
                    size(px(info_width), px(15.)),
                ),
                to_gpui_hsla_alpha(p.arena_well(), 0.94),
            ));
            let _ = shaped.paint(point(px(left + 5.), px(y0 + h - 15.)), px(13.), window, cx);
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
    let program = arena.program_size();
    type Selection = Rc<Cell<Option<slice_plane::Grab>>>;
    let selection: Selection = Rc::new(Cell::new(None));
    let pressed = Rc::clone(&selection);
    let dragged = Rc::clone(&selection);
    let bounds_down = Rc::clone(&canvas_bounds);

    div()
        .id("interactive-slice-warp-canvas")
        .relative()
        .w_full()
        .h_full()
        .cursor_crosshair()
        .child(
            canvas(
                move |bounds, window, _| {
                    canvas_bounds.set(bounds);
                    // The mesh is rebuilt every frame, even between pointer
                    // down and the drag threshold. Pin the selected handle
                    // across those paints, scoped to this canvas and window.
                    window.with_global_id("warp-grab".into(), |id, window| {
                        window.with_element_state(id, |previous: Option<Selection>, _| {
                            selection.set(previous.and_then(|cell| cell.get()));
                            ((), selection)
                        });
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(slice_mapping_canvas(slice, arena, p).size_full())
        .on_mouse_down(MouseButton::Left, move |ev, _, _| {
            let pointer = [px_f(ev.position.x), px_f(ev.position.y)];
            pressed.set(
                warp_plane(bounds_down.get(), program).and_then(|p| p.grab(corners, pointer)),
            );
        })
        .on_drag(DragParam::new(ParamDragId::SliceCorner, 0.0), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            if ev.drag(cx).id != ParamDragId::SliceCorner {
                return;
            }
            let (Some(grab), Some(plane)) = (dragged.get(), warp_plane(ev.bounds, program)) else {
                return;
            };
            let pointer = [px_f(ev.event.position.x), px_f(ev.event.position.y)];
            let pos = plane.drag(grab, pointer);
            if grab.permits(corners, pos) {
                on_corner_move(grab.index, pos, window, cx);
            }
        })
}

/// Interactive 32px clip ruler with Shift fine scrubbing.
pub fn interactive_clip_timeline(
    arena: &ArenaDeckState,
    serial: u64,
    fps: f32,
    p: StudioPalette,
    on_scrub: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let playhead = arena.clip_playhead.clamp(0.0, 1.0);
    let drag_id = ParamDragId::ClipPlayhead(serial);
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
        .child(clip_timeline_canvas(arena, fps, p).size_full())
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            if ev.modifiers.shift { return; }
            let b = bounds_down.get();
            let bw = px_f(b.size.width);
            if bw > 1.0 {
                let n = ((px_f(ev.position.x) - px_f(b.left())) / bw).clamp(0.0, 1.0);
                on_scrub_down(n, window, cx);
            }
        })
        .on_drag(DragParam::new(drag_id, playhead), |_, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| EmptyDragGhost)
        })
        .on_drag_move::<DragParam>(move |ev, window, cx| {
            let drag = ev.drag(cx);
            if drag.id == drag_id {
                let n = drag.step(px_f(ev.event.position.x), ev.bounds, ev.event.modifiers.shift);
                on_scrub_drag(n, window, cx);
            }
        })
}

/// Number of elapsed grid units at the end of the clip. The beat ruler uses
/// the operator's BPM, not audio analysis or an assumed number of bars.
pub(crate) fn timeline_units(mode: u8, seconds: f32, bpm: f32, fps: f32) -> f64 {
    if !seconds.is_finite() || seconds <= 0. {
        return 0.;
    }
    let seconds = f64::from(seconds);
    match mode {
        0 if bpm.is_finite() && bpm > 0. => seconds * f64::from(bpm) / 60.,
        0 => 0.,
        2 => seconds * if fps.is_finite() && fps > 0. { f64::from(fps) } else { 30. },
        _ => seconds,
    }
}

const MAX_RULER_TICKS: usize = 96;

/// Use powers of two for beats and a 1/2/5 progression for seconds and
/// frames. Tick positions stay anchored to time zero when the desk resizes.
fn ruler_ticks(mode: u8, units: f64, width: f32) -> (f64, usize) {
    if !units.is_finite() || units <= 0. || !width.is_finite() || width < 10. {
        return (1., 0);
    }
    let budget = (width / 10.).floor().min(MAX_RULER_TICKS as f32);
    let spacing = units / f64::from(budget);
    let step = if mode == 0 {
        2.0_f64.powf(spacing.max(0.125).log2().ceil())
    } else {
        let minimum = spacing.max(if mode == 2 { 1. } else { 0.001 });
        let decade = 10.0_f64.powf(minimum.log10().floor());
        let factor = minimum / decade;
        decade * if factor <= 1. { 1. } else if factor <= 2. { 2. } else if factor <= 5. { 5. } else { 10. }
    };
    (step, ((units / step).floor() as usize).min(MAX_RULER_TICKS))
}

fn timeline_progress(range: (f32, f32), head: f32, reverse: bool) -> (f32, f32) {
    let (lo, hi) = range;
    let at = head.clamp(lo, hi);
    if reverse { (at, hi) } else { (lo, at) }
}

/// Adaptive clip ruler, raw trim handles, effective playback range and cue markers.
pub fn clip_timeline_canvas(arena: &ArenaDeckState, fps: f32, p: StudioPalette) -> gpui::Canvas<()> {
    let mode = arena.clip_timeline_mode;
    let units = timeline_units(mode, arena.clip_duration_sec, arena.bpm, fps);
    let playhead = arena.clip_playhead.clamp(0., 1.);
    let trim = (arena.clip_in_norm.clamp(0., 1.), arena.clip_out_norm.clamp(0., 1.));
    let range = arena.clip_range();
    let sliced = matches!(arena.beat_loopr, Some(1..=4));
    let progress = timeline_progress(range, playhead, arena.clip_reverse);
    let cues = arena.clip_cues;
    let active_cue = usize::from(arena.active_cue);

    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let x0 = px_f(bounds.left());
            let y0 = px_f(bounds.top());
            let w = px_f(bounds.size.width);
            let h = px_f(bounds.size.height);
            if w < 8. || h < 20. { return; }
            let x = |position: f32| x0 + 1. + position * (w - 2.);
            let scale = window.scale_factor();
            let rect = |window: &mut Window, left, top, width, height, color: gpui::Hsla| {
                if width > 0. && height > 0. {
                    window.paint_quad(gpui::fill(
                        pixel_rect(scale, left, top, width, height),
                        color,
                    ));
                }
            };
            window.paint_quad(gpui::quad(
                bounds, px(0.), to_gpui_hsla(p.arena_well()), px(1.),
                to_gpui_hsla(p.arena_seam()), BorderStyle::Solid,
            ));

            // Keep the raw trim visible even if the active slice ends sooner.
            let label_size = compact_px(10.);
            let label_line = label_size + px(1.);
            let lane = y0 + px_f(label_line) + 2.;
            let lane_height = (y0 + h - lane - 6.).max(1.);
            rect(window, x(trim.0), lane, x(trim.1) - x(trim.0), lane_height,
                to_gpui_hsla_alpha(p.arena_muted(), 0.2));
            rect(window, x(range.0), lane, x(range.1) - x(range.0), lane_height,
                to_gpui_hsla_alpha(p.arena_teal(), 0.28));
            rect(window, x(progress.0), lane, x(progress.1) - x(progress.0), lane_height,
                to_gpui_hsla_alpha(p.arena_teal(), 0.88));

            let (step, count) = ruler_ticks(mode, units, w - 2.);
            let major = if mode == 0 { 4 } else { 5 };
            let font = gpui::font(mono_family());
            let mut label_end = x0;
            for i in 0..=count {
                if units <= 0. { break; }
                let value = step * i as f64;
                let left = x((value / units) as f32);
                let strong = i % major == 0;
                rect(window, left, lane, 1., if strong { lane_height } else { 4. },
                    to_gpui_hsla_alpha(p.arena_text(), if strong { 0.42 } else { 0.22 }));
                if !strong || left < label_end { continue; }

                // Mode tabs already name the units. Numeric labels work in both locales.
                let label: SharedString = if value >= 1e8 {
                    format!("{value:.1e}").into()
                } else {
                    format!("{value:.3}").trim_end_matches('0').trim_end_matches('.').to_owned().into()
                };
                let run = gpui::TextRun {
                    len: label.len(),
                    font: font.clone(),
                    color: to_gpui_hsla(p.arena_muted()),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(label, label_size, &[run], None);
                let right = left + 2. + px_f(line.width);
                if right < x0 + w - 1. {
                    let _ = line.paint(point(px(left + 2.), px(y0 + 1.)), label_line, window, cx);
                    label_end = right + 5.;
                }
            }

            for pos in [trim.0, trim.1] {
                rect(window, x(pos) - 1., lane, 2., lane_height, to_gpui_hsla(p.arena_text()));
            }
            if sliced {
                rect(window, x(range.0), lane, x(range.1) - x(range.0), 2., to_gpui_hsla(p.arena_amber()));
                rect(window, x(range.1) - 1., lane, 2., lane_height, to_gpui_hsla(p.arena_amber()));
            }

            let head = x(playhead);
            rect(window, head - 1., lane - 2., 2., lane_height + 4., to_gpui_hsla(p.arena_teal_bright()));
            rect(window, (head - 3.).clamp(x0, x0 + w - 6.), lane - 2., 6., 3., to_gpui_hsla(p.arena_teal_bright()));

            // Paint the active cue last, even when two cue positions coincide.
            for index in (0..cues.len()).filter(|&i| i != active_cue).chain(std::iter::once(active_cue)) {
                let Some(&Some(pos)) = cues.get(index) else { continue; };
                if !(0.0..=1.0).contains(&pos) { continue; }
                let (width, height, color) = if index == active_cue {
                    (5., 8., p.arena_amber())
                } else if (range.0..=range.1).contains(&pos) {
                    (2., 4., p.arena_teal_bright())
                } else {
                    (2., 4., p.arena_muted())
                };
                let left = (x(pos) - width / 2.).clamp(x0, x0 + w - width);
                rect(window, left, y0 + h - 1. - height, width, height, to_gpui_hsla(color));
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_signal_is_not_an_animated_modulation() {
        for source in [
            ModSource::Fft,
            ModSource::Env,
            ModSource::Bpm,
            ModSource::Lfo,
        ] {
            for level in [-1., f32::NAN, f32::INFINITY] {
                assert_eq!(modulation_position(source, level, 0.6), None);
            }
        }
        assert_eq!(modulation_position(ModSource::None, 0.5, 0.5), None);
        assert_eq!(modulation_position(ModSource::Fft, 0., 0.9), Some(0.));
        assert_eq!(modulation_position(ModSource::Env, 0.8, 0.2), Some(0.8));
        assert_eq!(modulation_position(ModSource::Bpm, 1., 0.9), Some(1.));
    }

    #[test]
    fn moving_ticks_stay_pixel_aligned_and_round_controls_stay_smooth() {
        for scale in [1., 1.25, 1.5, 1.75, 2., 3.] {
            for i in 0..50 {
                let pos = i as f32 / 13.;
                let r = pixel_rect(scale, pos, -pos, 1., 1.5);
                for v in [r.left(), r.top(), r.right(), r.bottom()] {
                    let physical = scale * px_f(v);
                    assert!((physical.round() - physical).abs() < 1e-5);
                }
                assert!(scale * px_f(r.size.width) >= 1.);
            }
            for radius in [9., 13., 27., 38.] {
                for deg in [2_f32, 130., 270.] {
                    let angle = deg.to_radians();
                    let n = arc_steps(radius, angle, scale);
                    let error = radius * scale * (1. - (angle / (2. * n as f32)).cos());
                    assert!(
                        error < 0.101,
                        "radius {radius}, scale {scale}, error {error}"
                    );
                }
            }
        }
    }

    #[test]
    fn timeline_grid_uses_project_bpm_and_actual_frame_rate() {
        assert_eq!(timeline_units(0, 30., 128., 24.), 64.);
        assert_eq!(timeline_units(1, 30., 128., 24.), 30.);
        assert_eq!(timeline_units(2, 30., 128., 24.), 720.);
        assert!((timeline_units(2, 10., 0., 29.97) - 299.7).abs() < 0.001);
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(timeline_units(2, 3., 128., invalid), 90.);
            assert_eq!(timeline_units(0, 3., invalid, 25.), 0.);
            assert_eq!(timeline_units(1, invalid, 128., 25.), 0.);
        }
    }

    #[test]
    fn timeline_grid_bounds_work_and_never_subdivides_a_frame() {
        assert_eq!(ruler_ticks(2, 3., 480.), (1., 3));
        assert_eq!(ruler_ticks(0, 64., 320.), (2., 32));
        assert_eq!(ruler_ticks(0, 64., 640.), (1., 64));
        assert_eq!(ruler_ticks(1, 20., 100.).0, 2.);
        assert_eq!(ruler_ticks(2, 10., 0.).1, 0);
        for mode in 0..=2 {
            for width in [80., 320., 3840., 65536.] {
                let units = timeline_units(mode, 86_400., 132., 59.94);
                let (step, count) = ruler_ticks(mode, units, width);
                assert!((1..=MAX_RULER_TICKS).contains(&count));
                assert!(step * count as f64 <= units);
                assert!(step * f64::from(width) / units >= 9.999);
            }
        }
    }

    #[test]
    fn timeline_progress_respects_slice_trim_and_reverse_direction() {
        let mut arena = ArenaDeckState::default();
        (arena.clip_in_norm, arena.clip_out_norm) = (0.25, 0.75);
        arena.beat_loopr = Some(2);
        let range = arena.clip_range();
        assert_eq!(range, (0.25, 0.375));
        assert_eq!(timeline_progress(range, 0.8, false), range);
        assert_eq!(timeline_progress(range, 0.2, false), (0.25, 0.25));
        assert_eq!(timeline_progress(range, 0.3, true), (0.3, 0.375));
    }

    #[test]
    fn identical_parameters_only_accept_drag_samples_in_the_origin_widget() {
        let main = SharedString::from("inline-fader-comp-master-m");
        let inspector = SharedString::from("slider-trk-comp-mst-op");
        let gain = ParamDragId::MasterOpacity;
        let drag = FaderDrag::new(&main, gain, 0.7);
        assert!(drag.source(&main, gain).is_some());
        assert!(drag.source(&inspector, gain).is_none());
        assert!(drag.source(&main, ParamDragId::LayerOpacity(0)).is_none());

        let clip = SharedString::from("slider-trk-clip-vid-op");
        let drag = FaderDrag::new(&clip, ParamDragId::ClipOpacity(1), 0.65);
        assert!(drag.source(&clip, ParamDragId::ClipOpacity(2)).is_none());
    }

    #[test]
    fn shift_drag_starts_at_the_current_value_even_outside_the_window() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let x = DragParam::new(ParamDragId::Crossfader, 0.5);
        assert_eq!(x.step(90., bounds, true), 0.5);
        assert!((x.step(80., bounds, true) - 0.49).abs() < 1e-6);
        assert_eq!(x.step(20., bounds, false), 0.2);
        let y = DragParam::new(ParamDragId::MasterOpacity, 0.75);
        assert_eq!(y.step_y(-4., bounds, true), 0.75);
        assert!((y.step_y(-14., bounds, true) - 0.76).abs() < 1e-6);
        let knob = DragParam::new(ParamDragId::Knob(0), 0.5);
        assert_eq!(knob.step_knob(-2., false), 0.5);
        assert!((knob.step_knob(-12., false) - 0.575).abs() < 1e-6);
    }
}
