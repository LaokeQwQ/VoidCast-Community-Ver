//! In-place visual gesture picker. Artwork is a static key to each edit;
//! painting it never resolves bindings or creates an audition.
use super::*;
use gpui::{AvailableSpace, Bounds, PathBuilder, Pixels};

#[derive(Clone, Copy)]
struct Card {
    edit: Edit,
    ink: Color,
    title: &'static str,
    summary: &'static str,
}

impl Card {
    fn preset(preset: Preset, p: StudioPalette, english: bool) -> Self {
        let (ink, summary) = match preset {
            Preset::Tide => (
                p.arena_teal_bright(),
                crate::msg::performance::TWO_WASHES_FADING_OUT,
            ),
            Preset::Prism => (
                p.cat_violet(),
                crate::msg::performance::PEAK_MIDWAY_THEN_REST,
            ),
            Preset::Push => (
                p.cat_amber(),
                crate::msg::performance::THREE_PUSHES_SOFT_RELEASE,
            ),
            Preset::Break => (
                p.arena_red_text(),
                crate::msg::performance::PAUSE_THEN_THREE_ACCENTS,
            ),
        };
        Self {
            edit: Edit::Preset(preset),
            ink,
            title: preset.label(english),
            summary: crate::msg::get(english, summary),
        }
    }

    fn variations(p: StudioPalette, en: bool) -> [Self; 8] {
        use DrumVariation::*;
        let tr = |text| crate::msg::get(en, text);
        let item = |edit, ink, title, summary| Self {
            edit,
            ink,
            title,
            summary: tr(summary),
        };
        let [echo, lift] = Twist::ALL;
        [
            item(
                Edit::Vary(Earlier),
                p.cat_cyan(),
                tr(crate::msg::performance::STEP_EARLIER),
                crate::msg::performance::MOVE_FIRST_STEP_TO_END,
            ),
            item(
                Edit::Vary(Later),
                p.cat_cyan(),
                tr(crate::msg::performance::STEP_LATER),
                crate::msg::performance::MOVE_LAST_STEP_TO_START,
            ),
            item(
                Edit::Vary(SwapHalves),
                p.cat_violet(),
                tr(crate::msg::performance::SWAP_BAR_HALVES),
                crate::msg::performance::SWAP_FIRST_TWO_BEATS_WITH_LAST_TWO,
            ),
            item(
                Edit::Vary(RepeatLastBeat),
                p.cat_violet(),
                tr(crate::msg::performance::REPEAT_LAST_BEAT),
                crate::msg::performance::LOOP_LAST_BEAT_ACROSS_BAR,
            ),
            item(
                Edit::Vary(HalfStrength),
                p.arena_teal_bright(),
                tr(crate::msg::performance::HALF_STRENGTH),
                crate::msg::performance::KEEP_TIMING_AND_DURATION,
            ),
            item(
                Edit::Twist(echo),
                p.arena_teal_bright(),
                echo.label(en),
                crate::msg::performance::ADD_ECHO_ONE_BEAT_LATER,
            ),
            item(
                Edit::Twist(lift),
                p.cat_amber(),
                lift.label(en),
                crate::msg::performance::ADD_ACCENT_IN_LATE_GAP,
            ),
            item(
                Edit::Back,
                p.arena_dim(),
                tr(crate::msg::performance::BACK_STEPS),
                crate::msg::performance::KEEP_CURRENT_DRAFT,
            ),
        ]
    }

    fn caption(self, english: bool, width: f32, height: f32) -> &'static str {
        // A split dock can be narrow on a large monitor. Fit the actual cell,
        // not the outer window. The short copy always fits a two-row label.
        if height >= 74. && width >= if english { 272. } else { 168. } {
            match self.edit {
                Edit::Preset(preset) => return preset.hint(english),
                Edit::Twist(twist) => return twist.hint(english),
                _ => {}
            }
        }
        self.summary
    }

    fn surfaces(self, p: StudioPalette) -> [Color; 2] {
        let base = if matches!(self.edit, Edit::Back) {
            p.arena_well()
        } else {
            pad_tint(p.arena_header(), self.ink, 0.055)
        };
        [base, pad_tint(p.arena_control_hover(), self.ink, 0.08)]
    }

    fn face(self, p: StudioPalette, english: bool) -> impl IntoElement {
        let preset = matches!(self.edit, Edit::Preset(_));
        gpui::canvas(
            move |bounds, window, cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let left = (w * if preset { 0.24 } else { 0.17 }).min(h * 1.12);
                let available = (w - left - 12.).max(1.);
                let roomy = h >= 74.;
                let title = crate::theme::compact_px(if h >= 115. {
                    17.
                } else if roomy {
                    14.
                } else {
                    12.
                });
                let copy = crate::theme::compact_px(if h >= 115. { 12. } else { 11. });
                let mut text = v_flex()
                    .w(px(available))
                    .h_full()
                    .justify_center()
                    .gap(px(if roomy { 4. } else { 1. }))
                    .child(
                        div()
                            .text_size(title)
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(title + px(4.))
                            .text_color(to_gpui_rgb(if matches!(self.edit, Edit::Back) {
                                p.arena_muted()
                            } else {
                                p.arena_text()
                            }))
                            .child(self.title),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(copy)
                            .line_height(copy + px(3.))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(self.caption(english, available, h)),
                    )
                    .into_any_element();
                let origin = point(bounds.origin.x + px(left + 4.), bounds.origin.y);
                text.prepaint_as_root(
                    origin,
                    size(px(available), bounds.size.height).map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                (left, text)
            },
            move |bounds, (left, mut text), window, cx| {
                let art = Bounds::new(bounds.origin, size(px(left), bounds.size.height));
                self.draw(art, window);
                text.paint(window, cx);
            },
        )
        .size_full()
    }

    fn draw(self, area: Bounds<Pixels>, window: &mut Window) {
        use DrumVariation::*;
        let preset = matches!(self.edit, Edit::Preset(_));
        let side =
            f32::from(area.size.width.min(area.size.height)).min(if preset { 108. } else { 64. });
        let unit = side / 32.;
        let at = |x: f32, y: f32| {
            point(
                area.center().x + px((x - 12.) * unit),
                area.center().y + px((y - 12.) * unit),
            )
        };
        let mut line = |points: &[(f32, f32)], opacity: f32| {
            let mut path = PathBuilder::stroke(px((unit * 1.25).clamp(1.25, 2.5)));
            path.move_to(at(points[0].0, points[0].1));
            for &(x, y) in &points[1..] {
                path.line_to(at(x, y));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, to_gpui_hsla_alpha(self.ink, opacity));
            }
        };
        match self.edit {
            Edit::Preset(Preset::Tide) => {
                for (offset, alpha) in [(0., 0.4), (4., 1.), (8., 0.65)] {
                    line(
                        &[
                            (1., 9. + offset),
                            (4., 6. + offset),
                            (7., 5. + offset),
                            (10., 6. + offset),
                            (14., 10. + offset),
                            (17., 11. + offset),
                            (20., 10. + offset),
                            (23., 7. + offset),
                        ],
                        alpha,
                    );
                }
            }
            Edit::Preset(Preset::Prism) => {
                for (x, alpha) in [(8., 0.42), (16., 0.65), (12., 1.)] {
                    line(
                        &[(x, 2.), (x + 7., 12.), (x, 22.), (x - 7., 12.), (x, 2.)],
                        alpha,
                    );
                }
            }
            Edit::Preset(Preset::Push) => {
                for (d, alpha) in [(10., 0.4), (7., 0.65), (3., 1.)] {
                    let (a, b) = (12. - d, 12. + d);
                    line(&[(a, a), (b, a), (b, b), (a, b), (a, a)], alpha);
                }
            }
            Edit::Preset(Preset::Break) => {
                for (x, y, w) in [
                    (4., 3., 15.),
                    (2., 6., 9.),
                    (8., 9., 14.),
                    (1., 12., 13.),
                    (6., 15., 12.),
                    (3., 18., 8.),
                    (11., 21., 10.),
                ] {
                    line(&[(x, y), (x + w, y)], if y % 2. == 0. { 0.5 } else { 1. });
                }
            }
            Edit::Vary(Earlier | Later) => {
                let (edge, tip, base) = if matches!(self.edit, Edit::Vary(Earlier)) {
                    (3., 7., 13.)
                } else {
                    (21., 17., 11.)
                };
                line(&[(edge, 4.), (edge, 20.)], 0.5);
                line(&[(24. - edge, 12.), (tip, 12.)], 1.);
                line(&[(base, 6.), (tip, 12.), (base, 18.)], 1.);
            }
            Edit::Vary(SwapHalves) => {
                line(&[(3., 7.), (20., 7.), (16., 3.)], 1.);
                line(&[(21., 17.), (4., 17.), (8., 21.)], 1.);
            }
            Edit::Vary(RepeatLastBeat) => {
                for x in [3., 9., 15., 21.] {
                    line(
                        &[(x, 17.), (x, 7.), (x + 2., 7.)],
                        if x == 21. { 1. } else { 0.55 },
                    );
                }
            }
            Edit::Vary(HalfStrength) => {
                line(&[(4., 20.), (4., 4.), (9., 4.), (9., 20.), (4., 20.)], 0.5);
                line(
                    &[(15., 20.), (15., 12.), (20., 12.), (20., 20.), (15., 20.)],
                    1.,
                );
            }
            Edit::Twist(Twist::Echo) => {
                for (x, d, a) in [(3., 9., 1.), (11., 6., 0.72), (18., 3., 0.46)] {
                    line(&[(x, 12. - d), (x + d * 0.55, 12.), (x, 12. + d)], a);
                }
            }
            Edit::Twist(Twist::Lift) => {
                line(&[(2., 19.), (10., 19.)], 0.55);
                line(&[(9., 12.), (15., 5.), (21., 12.)], 1.);
                line(&[(15., 5.), (15., 20.)], 1.);
            }
            _ => {
                for y in [5., 12., 19.] {
                    for x in [3., 10., 17.] {
                        line(&[(x, y), (x + 4., y)], 0.85);
                    }
                }
            }
        }
    }
}

impl VoidCastStudioView {
    pub(super) fn phrase_picker(&self, variations: bool, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let en = self.prefs.english;
        let presets;
        let transforms;
        let cards: &[Card] = if variations {
            transforms = Card::variations(p, en);
            &transforms
        } else {
            presets = Preset::ALL.map(|preset| Card::preset(preset, p, en));
            &presets
        };
        let mut grid = v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .tab_group()
            .gap(px(4.));
        for (row, pair) in cards.chunks_exact(2).enumerate() {
            let mut strip = h_flex().w_full().min_h_0().flex_1().gap(px(6.));
            for (col, &card) in pair.iter().enumerate() {
                let index = row * 2 + col;
                let action = card.edit;
                let ink = card.ink;
                let back = matches!(action, Edit::Back);
                let [base, hover] = card.surfaces(p);
                strip = strip.child(
                    div()
                        .id((
                            if variations {
                                "phrase-variation"
                            } else {
                                "phrase-preset"
                            },
                            index,
                        ))
                        .tab_index(index as isize)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .border_1()
                        .border_color(to_gpui_rgb(if back {
                            p.arena_control()
                        } else {
                            pad_tint(base, ink, 0.24)
                        }))
                        .bg(to_gpui_rgb(base))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |v| v.bg(to_gpui_rgb(hover)).border_color(to_gpui_rgb(ink)))
                        .focus(move |v| v.border_color(to_gpui_rgb(ink)).bg(to_gpui_rgb(hover)))
                        .on_click(
                            cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                if event.click_count() <= 1 {
                                    cx.stop_propagation();
                                    this.focus_handle.focus(window);
                                    this.edit_phrase(action, window, cx);
                                }
                            }),
                        )
                        .child(card.face(p, en)),
                );
            }
            grid = grid.child(strip);
        }
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Accent, StudioTheme, ThemeMode};

    #[test]
    fn compact_prompts_keep_contrast_in_both_themes_and_languages() {
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            for accent in Accent::ALL {
                let mut p = StudioTheme::new(mode).palette;
                p.accent = accent;
                for en in [false, true] {
                    let templates = Preset::ALL.map(|v| Card::preset(v, p, en));
                    let actions = Card::variations(p, en);
                    assert!(matches!(actions[7].edit, Edit::Back));
                    for card in templates.into_iter().chain(actions) {
                        let prompt = card.caption(en, 196., 39.);
                        assert!(!card.title.is_empty() && !prompt.is_empty());
                        assert!(prompt.chars().count() <= if en { 30 } else { 14 });
                        for surface in card.surfaces(p) {
                            assert!(p.arena_text().contrast_ratio(surface) >= 4.5);
                            assert!(p.arena_muted().contrast_ratio(surface) >= 4.5);
                        }
                    }
                }
            }
        }
    }
}
