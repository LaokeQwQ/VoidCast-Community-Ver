//! Local window controls. Never reuse a transport confirmation or change Program.
use super::*;
use crate::stage_output::WindowFit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Fit(WindowFit),
    Matte(bool),
    Reveal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    project: u64,
    session: Option<u64>,
    choice: Choice,
}

impl Press {
    fn current(self, project: u64, session: Option<u64>, fullscreen: bool) -> bool {
        !fullscreen
            && self.project == project
            && self.session == session
            && (self.choice != Choice::Reveal || self.session.is_some())
    }
}

impl VoidCastStudioView {
    fn virtual_button(
        &self,
        id: &'static str,
        title: &'static str,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let stage = &self.stage_output;
        let receipt = Press {
            project: self.workspace.arena.project_generation,
            session: stage.session(),
            choice,
        };
        let active = match choice {
            Choice::Fit(fit) => fit == stage.window_fit(),
            Choice::Matte(gray) => gray == stage.window_matte(),
            Choice::Reveal => false,
        };
        self.output_button(id, title, active, true).checked_press(
            receipt,
            cx,
            |this, press, _, cx| {
                if !this.editing_outputs()
                    || this.beginner_practice
                    || this.output_settings.section != Channel::Stage
                {
                    return;
                }
                if !press.current(
                    this.workspace.arena.project_generation,
                    this.stage_output.session(),
                    this.stage_output.is_fullscreen(),
                ) {
                    this.flash(this.tr(crate::msg::output_settings::VIRTUAL_WINDOW_CHANGED_SELECT_AGAIN));
                    return;
                }
                // Never leave a start/stop confirmation armed behind a local action.
                this.output_settings.cancel();
                match press.choice {
                    Choice::Fit(fit) => this.stage_output.set_window_fit(fit),
                    Choice::Matte(gray) => this.stage_output.set_window_matte(gray),
                    Choice::Reveal => {
                        if !press
                            .session
                            .is_some_and(|id| this.stage_output.reveal_windowed(id, cx))
                        {
                            this.flash(this.tr(crate::msg::output_settings::VIRTUAL_WINDOW_NOT_READY_TRY_AGAIN));
                        }
                    }
                }
            },
        )
    }

    pub(super) fn virtual_controls(&self, cx: &mut Context<Self>) -> Div {
        let stage = &self.stage_output;
        let fit = stage.window_fit();
        let row = || {
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
        };
        let mut title = row()
            .justify_between()
            .child(self.heading(self.tr(crate::msg::output_settings::WINDOW_VIEW)));
        if stage.session().is_some() && stage.topmost_supported() {
            title = title.child(self.virtual_button(
                "output-window-reveal",
                self.tr(crate::msg::output_settings::SHOW_WINDOW),
                Choice::Reveal,
                cx,
            ));
        }
        let mut scale = row().child(self.output_label(self.tr(crate::msg::output_settings::SCALE_VIRTUAL_WINDOW), false));
        for (id, label, mode) in [
            (
                "output-window-contain",
                self.tr(crate::msg::output_settings::FIT),
                WindowFit::Contain,
            ),
            (
                "output-window-cover",
                self.tr(crate::msg::output_settings::FILL),
                WindowFit::Cover,
            ),
            (
                "output-window-pixel",
                self.tr(crate::msg::output_settings::N_1_1_PX),
                WindowFit::Pixel,
            ),
        ] {
            scale = scale.child(self.virtual_button(id, label, Choice::Fit(mode), cx));
        }
        let note = match fit {
            WindowFit::Contain => self.tr(crate::msg::output_settings::FIT_WHOLE_IMAGE_DRAG_PICTURE_MOVE),
            WindowFit::Cover => self.tr(crate::msg::output_settings::FILL_PRESERVES_ASPECT_RATIO_CROPS_EDGES),
            WindowFit::Pixel => self.tr(crate::msg::output_settings::ONE_IMAGE_PIXEL_PER_DISPLAY_PIXEL),
        };
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(to_gpui_rgb(self.theme.palette.arena_well()))
            .child(title)
            .child(scale);
        if fit != WindowFit::Cover {
            body = body.child(
                row()
                    .child(self.output_label(self.tr(crate::msg::output_settings::BARS), false))
                    .child(self.virtual_button(
                        "output-window-black",
                        self.tr(crate::msg::output_settings::BLACK),
                        Choice::Matte(false),
                        cx,
                    ))
                    .child(self.virtual_button(
                        "output-window-gray",
                        self.tr(crate::msg::output_settings::DARK_GRAY),
                        Choice::Matte(true),
                        cx,
                    )),
            );
        }
        body.child(self.output_note(note, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_can_only_target_the_painted_movable_session() {
        let press = Press {
            project: 1,
            session: Some(4),
            choice: Choice::Reveal,
        };
        assert!(press.current(1, Some(4), false));
        assert!(!press.current(1, Some(4), true));
        assert!(!press.current(1, Some(5), false));
        assert!(!press.current(2, Some(4), false));
        assert!(!press.current(1, None, false));
        assert!(!Press {
            session: None,
            ..press
        }
        .current(1, None, false));
    }

    #[test]
    fn preselected_fit_and_matte_do_not_cross_a_stage_start_or_switch() {
        for choice in [Choice::Fit(WindowFit::Pixel), Choice::Matte(true)] {
            let press = Press {
                project: 1,
                session: None,
                choice,
            };
            assert!(press.current(1, None, false));
            assert!(!press.current(1, Some(1), false));
            assert!(!press.current(1, Some(1), true));
            let live = Press {
                session: Some(1),
                ..press
            };
            assert!(live.current(1, Some(1), false));
            assert!(!live.current(1, Some(2), false));
            assert!(!live.current(1, Some(1), true));
        }
    }
}
