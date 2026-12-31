//! Program size shortcuts are draft edits, never commands to a sender or renderer.
use super::*;

struct Family {
    zh: &'static str,
    en: &'static str,
    sizes: &'static [[u32; 2]],
}

// Keep the four desk shortcuts immediately accessible. These are pixel
// dimensions, not timing/colour presets or requests to split an LED wall.
const EXTRA_SIZES: &[Family] = &[
    Family {
        zh: "宽屏 LED",
        en: "Wide LED",
        sizes: &[[2560, 720], [3840, 1080], [5760, 1080], [7680, 1080]],
    },
    Family {
        zh: "竖屏",
        en: "Portrait",
        sizes: &[[720, 1280], [1080, 1920], [2160, 3840]],
    },
    Family {
        zh: "方屏",
        en: "Square",
        sizes: &[[1080, 1080], [2160, 2160]],
    },
    Family {
        zh: "影院",
        en: "Cinema",
        sizes: &[[2048, 1080], [2048, 858], [4096, 2160], [4096, 1716]],
    },
    Family {
        zh: "显示器与投影",
        en: "Display & projector",
        sizes: &[[1024, 768], [1280, 800], [1920, 1200], [2560, 1440]],
    },
];

#[derive(Clone, Copy)]
enum Adjust {
    Swap,
    Half,
    Double,
}

impl Adjust {
    fn size(self, [w, h]: [u32; 2]) -> Option<[u32; 2]> {
        // Never round a custom LED canvas or silently stretch it. Check the
        // result so a pair above the pixel budget can still be halved.
        let size = match self {
            Self::Swap if w != h => [h, w],
            Self::Half if (w | h) & 1 == 0 => [w / 2, h / 2],
            Self::Double => [w.checked_mul(2)?, h.checked_mul(2)?],
            _ => return None,
        };
        valid_program_size(size).then_some(size)
    }
}

impl VoidCastStudioView {
    pub(super) fn program_title(&self, edit: Edit, locked: bool, cx: &mut Context<Self>) -> Div {
        let [w, h] = edit.draft;
        let header = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(8.))
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::output_settings::PROGRAM_SIZE_PX)))
            .when(valid_program_size(edit.draft), |row| {
                let orientation = if w > h {
                    self.tr(crate::msg::output_settings::LANDSCAPE)
                } else if w < h {
                    self.tr(crate::msg::output_settings::PORTRAIT)
                } else {
                    self.tr(crate::msg::output_settings::SQUARE)
                };
                row.child(
                    self.output_label(format!("{}  ·  {orientation}", aspect(edit.draft)), false),
                )
            })
            .child(div().flex_1());
        let more = self.tr(crate::msg::output_settings::MORE_SIZES);
        if locked {
            return header.child(self.output_button("output-extra-locked", more, false, false));
        }
        let owner = cx.weak_entity();
        let focus = self.focus_handle.clone();
        let origin = self.output_format_origin();
        let english = self.locale == Locale::EnUs;
        let extra = EXTRA_SIZES.iter().any(|f| f.sizes.contains(&edit.draft));
        let picker = self.network_picker("program-preset", more.to_owned(), 144., extra, cx);
        header.child(picker.dropdown_menu(move |mut menu, _, _| {
            menu = menu
                .action_context(focus.clone())
                .min_w(px(228.))
                .scrollable(true);
            for family in EXTRA_SIZES {
                menu = menu.label(if english { family.en } else { family.zh });
                for &size in family.sizes {
                    let [x, y] = size;
                    let owner = owner.clone();
                    let label = format!("{x}×{y}    ·    {}", aspect(size));
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(size == edit.draft)
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    // A popup may outlive its fields. Don't replace newer input.
                                    if this.format_edit(cx) == edit {
                                        this.stage_dimensions(
                                            origin,
                                            Channel::Program,
                                            size,
                                            window,
                                            cx,
                                        );
                                    }
                                });
                            }),
                    );
                }
            }
            menu
        }))
    }

    pub(super) fn size_shortcuts(&self, edit: Edit, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex().gap(px(5.)).items_center().flex_shrink_0();
        for (op, id, label, help) in [
            (
                Adjust::Swap,
                "output-rotate",
                self.tr(crate::msg::output_settings::SWAP),
                self.tr(crate::msg::output_settings::SWAP_WIDTH_HEIGHT),
            ),
            (
                Adjust::Half,
                "output-half",
                "÷ 2",
                self.tr(crate::msg::output_settings::HALVE_BOTH_DIMENSIONS),
            ),
            (
                Adjust::Double,
                "output-double",
                "× 2",
                self.tr(crate::msg::output_settings::DOUBLE_BOTH_DIMENSIONS),
            ),
        ] {
            let size = op.size(edit.draft);
            if matches!(op, Adjust::Half) {
                row = row.child(self.output_label(self.tr(crate::msg::output_settings::SCALE), false).ml(px(4.)));
            }
            let tip = match (size, op) {
                (None, Adjust::Half) => self.tr(crate::msg::output_settings::HALVED_SIDES_MUST_BE_WHOLE_PIXELS),
                (None, Adjust::Double) => self.tr(crate::msg::output_settings::DOUBLED_DIMENSIONS_FALL_OUTSIDE_ALLOWED_RANGE),
                _ => help,
            };
            row = row.child(
                self.fill_button(id, label, size.unwrap_or_default(), false, cx)
                    .tooltip(move |w, cx| {
                        let text = match size {
                            Some([x, y]) => format!("{tip}  ·  {x}×{y}"),
                            None => tip.to_owned(),
                        };
                        gpui_component::tooltip::Tooltip::new(text).build(w, cx)
                    }),
            );
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_sizes_are_distinct_valid_drafts_for_video_output() {
        let mut seen = PROGRAM_SIZES.to_vec();
        for family in EXTRA_SIZES {
            assert!(!family.zh.is_empty() && !family.en.is_empty());
            for &size in family.sizes {
                assert!(!seen.contains(&size), "{size:?}");
                assert!(valid_program_size(size) && valid_ndi_size(size), "{size:?}");
                seen.push(size);
            }
        }
        assert!(seen.contains(&[7680, 1080]));
        assert!(!valid_spout_size([7680, 1080]));
        assert!(seen.contains(&[1080, 1920]));
        assert!(seen.contains(&[4096, 2160]));
    }

    #[test]
    fn scaling_is_exact_reversible_and_checked_against_output_limits() {
        for size in [
            [7680, 1080],
            [1080, 1920],
            [3840, 2160],
            [2048, 858],
            [1730, 996],
        ] {
            let half = Adjust::Half.size(size).unwrap();
            assert_eq!(aspect(half), aspect(size));
            assert_eq!(Adjust::Double.size(half), Some(size));
            let swapped = Adjust::Swap.size(size).unwrap();
            assert_eq!(Adjust::Swap.size(swapped), Some(size));
        }
        assert_eq!(Adjust::Swap.size([1080, 1080]), None);
        assert_eq!(Adjust::Half.size([1281, 720]), None);
        assert_eq!(Adjust::Half.size([1920, 126]), None);
        assert_eq!(Adjust::Half.size([7680, 4320]), Some([3840, 2160]));
        assert_eq!(Adjust::Double.size([2560, 1440]), None);
        assert_eq!(Adjust::Double.size([4097, 64]), None);
        assert_eq!(Adjust::Double.size([u32::MAX, 128]), None);
        for op in [Adjust::Swap, Adjust::Half, Adjust::Double] {
            assert_eq!(op.size([0, 0]), None);
        }
    }

    #[test]
    fn selecting_a_wide_canvas_does_not_bypass_the_delay_budget() {
        let edit = Edit {
            current: [1920, 1080],
            saved: [1920, 1080],
            current_ms: 1000,
            draft: [7680, 1080],
            ms: 1000,
        };
        assert!(edit.dirty());
        assert!(!edit.can_save());
        assert!(Edit { ms: 250, ..edit }.can_save());
        assert!(
            Edit {
                draft: Adjust::Half.size(edit.draft).unwrap(),
                ..edit
            }
            .can_save()
        );
        assert!(
            !Edit {
                draft: [4096, 2160],
                ms: 250,
                ..edit
            }
            .can_save()
        );
    }
}
