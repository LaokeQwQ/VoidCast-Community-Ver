//! The pack picker borrows the very same generator RenderImages as the
//! matrix and library. It never opens a project, launches a cue, advances a
//! decoder or does a synchronous GPU readback on its own.
use super::super::*;
use crate::{autoshow::Style as PackStyle, workspace::STARTER_SLOT_LAYOUT};

/// One representative authored column, with the most distinctive source
/// first. These are source thumbnails, not a simulation of the final FX mix.
/// Keep the IDs in sync with the real template via the integration test.
fn sources(style: PackStyle) -> [u8; 3] {
    match style {
        PackStyle::Techno => [6, 5, 3],
        PackStyle::Edm => [8, 11, 1],
        PackStyle::House => [11, 0, 1],
        PackStyle::Trap => [2, 7, 0],
        PackStyle::Guofeng => [7, 1, 10],
        PackStyle::Livehouse => [1, 5, 11],
        PackStyle::Corporate => [5, 10, 11],
        PackStyle::Ambient => [10, 7, 11],
    }
}

fn accent(style: PackStyle) -> Color {
    let index = match style {
        PackStyle::Techno => 7,
        PackStyle::Edm => 2,
        PackStyle::House => 6,
        PackStyle::Trap => 3,
        PackStyle::Guofeng => 5,
        PackStyle::Livehouse => 4,
        PackStyle::Corporate => 1,
        PackStyle::Ambient => 0,
    };
    Color::hex(TRACK_COLOR_PALETTE[index])
}

impl VoidCastStudioView {
    fn style_board_thumb(&self, id: u8, tint: Color) -> Div {
        // Only read generator variants from their permanent startup layout.
        // Never show imported files or thumbnails belonging to the active Deck.
        let cached = STARTER_SLOT_LAYOUT
            .iter()
            .filter(|(_, _, shader, fx)| *shader == id && fx.is_none())
            .find_map(|&(l, c, ..)| self.gpu.matrix_thumbs[usize::from(l)][usize::from(c)].clone());
        // A cache miss only sets a bit in the existing throttled request set.
        let image = cached.or_else(|| self.gpu.starter_thumb(id));
        let frame = div()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(to_gpui_rgb(Color::hex(0x080b10)));
        match image {
            Some(image) => frame.child(
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            ),
            None => frame
                .bg(to_gpui_hsla_alpha(tint, 0.12))
                .child(div().w(px(22.)).h(px(3.)).bg(to_gpui_rgb(tint))),
        }
    }

    pub(in crate::gpui_app) fn pack_card_body(
        &self,
        style: PackStyle,
        compact: bool,
        selected: bool,
    ) -> Div {
        let p = self.theme.palette;
        let en = self.prefs.english;
        let [lead, mid, end] = sources(style);
        let hue = accent(style);
        let ink = if selected {
            p.arena_active_clip_text()
        } else {
            p.arena_text()
        };
        let hint = if selected { ink } else { p.arena_muted() };
        // Let the text take its measured width. A zero-width text layout
        // under a percentage thumbnail would show only an ellipsis.
        let title = div()
            .whitespace_nowrap()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(if compact { 13. } else { 12. }))
            .text_color(to_gpui_rgb(ink))
            .child(style.label(en));
        let pace = div()
            .flex_shrink_0()
            .whitespace_nowrap()
            .font_family(crate::theme::mono_family())
            .text_size(px(11.))
            .text_color(to_gpui_rgb(if selected {
                ink
            } else {
                p.arena_teal_bright()
            }))
            .child(format!("{:.0} BPM", style.bpm()));
        if compact {
            return h_flex()
                .size_full()
                .items_center()
                .gap(px(10.))
                .pr(px(8.))
                .child(
                    self.style_board_thumb(lead, hue)
                        .w(gpui::relative(0.395))
                        .h_full()
                        .flex_shrink_0(),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(title.flex_shrink_0().line_height(px(16.)))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(to_gpui_rgb(hint))
                                .truncate()
                                .child(style.pack_name(en)),
                        )
                        .child(pace),
                );
        }
        let cut = v_flex()
            .w(gpui::relative(0.31))
            .h_full()
            .gap(px(2.))
            .flex_shrink_0()
            .child(self.style_board_thumb(mid, hue).w_full().flex_1().min_h_0())
            .child(self.style_board_thumb(end, hue).w_full().flex_1().min_h_0());
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .bg(to_gpui_rgb(p.arena_seam()))
                    .child(self.style_board_thumb(lead, hue).flex_1().min_w_0().h_full())
                    .child(cut),
            )
            .child(
                h_flex()
                    .h(px(32.))
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .px(px(9.))
                    .child(title)
                    .child(div().flex_1())
                    .child(pace),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storyboard_sources_match_an_installed_pack_column() {
        let mut leads = std::collections::HashSet::new();
        for style in PackStyle::ALL {
            let mut ids = sources(style);
            assert!(leads.insert(ids[0]));
            ids.sort_unstable();
            let mut ws = StudioWorkspace::new();
            let show = crate::scene_packs::install_localized(&mut ws, style, None, true).unwrap();
            let col = show.sections[0].cues[0].columns[0].unwrap();
            let start = col / DECK_COLUMNS * DECK_COLUMNS;
            assert!(
                (start..start + DECK_COLUMNS).any(|c| {
                    let mut actual =
                        [0, 1, 3].map(|l| ws.clip_matrix.slot(l, c).unwrap().shader_kind.unwrap());
                    actual.sort_unstable();
                    actual == ids
                }),
                "{style:?}"
            );
        }
    }
}
