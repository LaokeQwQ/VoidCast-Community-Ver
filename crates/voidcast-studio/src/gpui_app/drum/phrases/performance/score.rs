//! A read-only score, not a second editor. A single canvas per used pad
//! displays the timing cache; nothing here creates a player or selects a pad.
use super::*;
use gpui::{Bounds, Pixels};

const STEP: u32 = 24;
const MASK: u32 = (1 << STEP) - 1;
const TICKS: u32 = 16 * STEP;
type Timing = [(u32, u32); 16];

// Yield half-open holds, including continuations from the previous bar.
// Merge across cells and beats, but never draw a bridge across a release.
fn holds(cells: &Timing, mut emit: impl FnMut(u32, u32)) {
    let (mut start, mut end) = (0, 0);
    for (i, &(_, gate)) in cells.iter().enumerate() {
        let bits = gate & MASK;
        let mut edges = bits & !(bits << 1);
        while edges != 0 {
            let offset = edges.trailing_zeros();
            let at = (i as u32) * STEP + offset;
            if at != end {
                if start < end {
                    emit(start, end);
                }
                start = at;
            }
            end = at + (bits >> offset).trailing_ones();
            edges &= edges - 1;
        }
    }
    if start < end {
        emit(start, end);
    }
}

// Skip attacks under the preceding stroke's footprint rather than painting
// an opaque rectangle repeatedly. The underlying recording stays untouched.
fn attacks(cells: &Timing, spacing: u32, mut emit: impl FnMut(u32, usize)) {
    let mut next = 0;
    for (i, &(attacks, _)) in cells.iter().enumerate() {
        let base = i as u32 * STEP;
        let mut bits = attacks & MASK;
        while bits != 0 {
            let offset = bits.trailing_zeros();
            if base + offset >= next {
                emit(base + offset, i);
                next = base + offset + spacing.max(1);
            }
            bits &= u32::MAX.checked_shl(next - base).unwrap_or(0);
        }
    }
}

// One span for a normal hold. For pressure, sample every four ticks
// (96 columns for a full-bar gesture) and coalesce equal widths. Endpoints are always the original gate.
fn ribbon_spans(
    start: u32,
    end: u32,
    contour: Option<&[u8; TICKS as usize]>,
    mut emit: impl FnMut(u32, u32, u8),
) {
    let Some(trace) = contour.filter(|v| v[start as usize] != 0) else {
        emit(start, end, 0);
        return;
    };
    let mut left = start;
    let mut width = 0;
    for at in (start..end).step_by(4) {
        let mid = at + (end - at).min(4) / 2;
        let next = 1 + trace[mid as usize] / 8;
        if width != next {
            if left < at {
                emit(left, at, width);
                left = at;
            }
            width = next;
        }
    }
    emit(left, end, width);
}

fn paint(
    b: Bounds<Pixels>,
    window: &mut Window,
    p: StudioPalette,
    color: Color,
    levels: [u8; 16],
    timing: &Timing,
    contour: Option<&[u8; TICKS as usize]>,
) {
    let w = f32::from(b.size.width);
    let h = f32::from(b.size.height);
    if w < 20. || h < 5. {
        return;
    }
    let mut mark = |x: f32, width: f32, height: f32, radius: f32, ink: Color| {
        let top = b.top() + px((h - height) * 0.5);
        let rect = Bounds::new(point(b.left() + px(x), top), size(px(width), px(height)));
        window.paint_quad(gpui::fill(rect, to_gpui_rgb(ink)).corner_radii(px(radius)));
    };
    let baseline = pad_tint(p.arena_well(), p.arena_muted(), 0.18);
    let divider = pad_tint(p.arena_well(), p.arena_muted(), 0.34);
    mark(0., w, 1., 0., baseline);
    for beat in 0..=4 {
        mark(
            (w - 1.) * beat as f32 * 0.25,
            1.,
            (h * 0.62).min(12.),
            0.,
            divider,
        );
    }
    let stem = (w * 0.011).clamp(2.6, 4.2);
    let pitch = w / TICKS as f32;
    let ribbon = pad_tint(p.arena_well(), color, 0.72);
    let thickness = (h * 0.2).clamp(2.6, 4.5);
    holds(timing, |start, end| {
        let len = ((end - start) as f32 * pitch).max(1.25);
        let x = (start as f32 * pitch).min(w - len);
        let edge = |at: u32| {
            if at == start {
                x
            } else if at == end {
                x + len
            } else {
                (at as f32 * pitch).round().clamp(x, x + len)
            }
        };
        ribbon_spans(start, end, contour, |a, b, width| {
            if width == 0 {
                mark(x, len, thickness, thickness.min(len) * 0.5, ribbon);
            } else {
                // A connected band below stem height. No rounded seams
                // between slices: those would look like separate taps.
                let left = edge(a);
                let right = edge(b);
                if right > left {
                    let depth = (h - 1.).min(19.) * 0.44;
                    let height = 1.5 + (depth - 1.5) * f32::from(width) / 16.;
                    mark(left, right - left, height, 0., ribbon);
                }
            }
        });
    });
    let spacing = ((stem + 0.65) / pitch).ceil() as u32;
    attacks(timing, spacing, |at, cell| {
        let level = f32::from(levels[cell]) / 127.;
        let height = (h - 1.).min(19.) * (0.47 + 0.53 * level);
        let x = (at as f32 * pitch - stem * 0.5).clamp(0., w - stem);
        mark(x, stem, height, stem * 0.5, color);
    });
}

pub(super) fn staff(
    view: &VoidCastStudioView,
    phrase: &DrumPhrase,
    button: gpui::Stateful<Div>,
) -> Div {
    let p = view.theme.palette;
    let drum = &view.workspace.arena.drum;
    let lanes = phrase.lanes();
    let active = lanes.iter().filter(|l| l.iter().any(|&v| v != 0)).count();
    let small = view.window_size.1 < 700. || view.beginner_practice;
    let narrow = view.window_size.0 < 1170.;
    let indent = if narrow { 85. } else { 144. };
    let title = if view.phrases.viewing_original() {
        view.tr(crate::msg::performance::ORIGINAL_PANEL).to_string()
    } else if view.phrases.page == Page::Borrow {
        view.tr(crate::msg::shared::BORROW).to_string()
    } else {
        format!("{} {}", view.tr(crate::msg::performance::DRAFT_GROOVE), LETTERS[view.phrases.slot])
    };
    let mut score = v_flex()
        .w_full()
        .max_w(px(488.))
        .min_h_0()
        .flex_1()
        .max_h(px(if small {
            55. + active as f32 * 25.
        } else {
            76. + active as f32 * 34.
        }))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .flex_shrink_0()
                .gap(px(9.))
                .mb(px(if small { 4. } else { 10. }))
                .child(view.heading(title))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .text_size(crate::theme::compact_px(12.))
                        .child(view.tr(crate::msg::shared::FOUR_BEAT_LOOP)),
                )
                .child(button),
        );

    // On short screens leave the full height to the busiest scores.
    if !small || active <= 6 {
        let mut ruler = h_flex()
            .w_full()
            .pl(px(indent))
            .flex_shrink_0()
            .items_center()
            .h(px(if small { 15. } else { 19. }))
            .text_size(crate::theme::compact_px(11.))
            .font_family(crate::theme::mono_family())
            .text_color(to_gpui_rgb(p.arena_muted()));
        for beat in ["1", "2", "3", "4"] {
            ruler = ruler.child(div().flex_1().child(beat));
        }
        score = score.child(ruler);
    }
    for (pad, levels) in lanes.into_iter().enumerate() {
        if !levels.iter().any(|&v| v != 0) {
            continue;
        }
        let timing = phrase.stroke_timing(pad);
        let contour = phrase.glide_contour(pad);
        let color = if drum.allows_automation(pad) {
            p.arena_amber_text()
        } else {
            p.arena_red_text()
        };
        let key = &DRUM_PADS[pad];
        let name = match drum.effect(pad) {
            Some(id) if narrow => bound_caption(id, view.prefs.english, false),
            Some(id) => view.pad_effect_name(id),
            None => key.label(view.prefs.english),
        };
        score = score.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .child(
                    h_flex()
                        .w(px(indent))
                        .flex_shrink_0()
                        .items_center()
                        .pr(px(7.))
                        .gap(px(7.))
                        .line_height(px(if small { 13. } else { 16. }))
                        .text_size(crate::theme::compact_px(if small { 11. } else { 12. }))
                        .child(
                            div()
                                .font_family(crate::theme::mono_family())
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(color))
                                .child(key.key),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(name),
                        ),
                )
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |b, _, window, _| {
                            paint(b, window, p, color, levels, &timing, contour.as_deref())
                        },
                    )
                    .flex_1()
                    .min_w_0()
                    .h_full(),
                ),
        );
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_ribbons_merge_across_beats_but_stop_at_release() {
        let mut cells = [(0, 0); 16];
        cells[0].1 = 3;
        cells[2].1 = MASK & !7;
        cells[3].1 = MASK;
        cells[4].1 = 0b110_011;
        cells[15].1 = 1 << 23;
        let mut spans = Vec::new();
        holds(&cells, |a, b| spans.push((a, b)));
        assert_eq!(spans, [(0, 2), (51, 98), (100, 102), (383, 384)]);
        spans.clear();
        holds(&[(0, MASK); 16], |a, b| spans.push((a, b)));
        assert_eq!(spans, [(0, TICKS)]);
    }

    #[test]
    fn stroke_spacing_uses_absolute_time_and_never_invents_a_downbeat() {
        let mut cells = [(0, MASK); 16];
        cells[0].0 = 1 << 23;
        cells[1].0 = 0b1000011;
        cells[15].0 = 1 << 23;
        let mut hits = Vec::new();
        attacks(&cells, 6, |at, cell| hits.push((at, cell)));
        assert_eq!(hits, [(23, 0), (30, 1), (383, 15)]);
        hits.clear();
        attacks(&[(u32::MAX, 0); 16], 12, |at, cell| hits.push((at, cell)));
        assert_eq!(hits.len(), 32);
        assert_eq!(hits[31], (372, 15));
    }

    #[test]
    fn pressure_bands_follow_strength_without_seams_or_extra_stems() {
        let mut trace = [0; TICKS as usize];
        trace[5..13].fill(1);
        trace[13..17].fill(127);
        trace[17..19].fill(64);
        let mut spans = Vec::new();
        ribbon_spans(5, 19, Some(&trace), |a, b, v| spans.push((a, b, v)));
        assert_eq!(spans, [(5, 13, 1), (13, 17, 16), (17, 19, 9)]);
        spans.clear();
        ribbon_spans(20, 300, Some(&trace), |a, b, v| spans.push((a, b, v)));
        ribbon_spans(383, TICKS, None, |a, b, v| spans.push((a, b, v)));
        assert_eq!(spans, [(20, 300, 0), (383, 384, 0)]);
    }
}
