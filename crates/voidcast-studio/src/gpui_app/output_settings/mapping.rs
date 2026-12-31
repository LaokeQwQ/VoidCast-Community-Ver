//! GPUI can dispatch a mouse-up to a newer tree than the one that accepted
//! mouse-down. A stable button index does not identify a physical display.
use super::*;
use stage::StageShortcut;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MappingPress<D = DisplayTarget, S = StageShortcut> {
    Open {
        target: Option<D>,
        console: Option<D>,
        shortcut: S,
    },
    // A changed picture or NDI sender must never prevent closing Stage.
    Close {
        project: u64,
        session: u64,
    },
}

impl<D: Eq, S: Eq> MappingPress<D, S> {
    fn accepts(&self, mouse: bool, pressed: Option<&Self>) -> bool {
        !mouse || pressed == Some(self)
    }
}

impl VoidCastStudioView {
    fn mapping_intent(
        &self,
        painted: StageShortcut,
        target: Option<&DisplayTarget>,
        close: bool,
        window: &mut Window,
        cx: &App,
    ) -> Option<MappingPress> {
        if !window.is_window_active() {
            return None;
        }
        if close {
            let project = self.workspace.arena.project_generation;
            let session = self.stage_output.session()?;
            return painted
                .can_close(project, Some(session))
                .then_some(MappingPress::Close { project, session });
        }
        if painted != self.stage_shortcut() {
            return None;
        }
        let displays = enumerate_displays(cx);
        if target.is_some_and(|d| !displays.contains(d)) {
            return None;
        }
        let console = window
            .display(cx)
            .and_then(|screen| displays.into_iter().find(|d| d.id == screen.id()));
        Some(MappingPress::Open {
            target: target.cloned(),
            console,
            shortcut: painted,
        })
    }

    fn mapping_button(
        &self,
        button: gpui::Stateful<Div>,
        stage: StageShortcut,
        target: Option<DisplayTarget>,
        close: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let down = target.clone();
        button
            .h(px(27.))
            .text_size(compact_px(12.))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    view.output_settings.mapping_press =
                        view.mapping_intent(stage, down.as_ref(), close, window, cx);
                }),
            )
            .on_click(
                cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                    let pressed = view.output_settings.mapping_press.take();
                    if event.click_count() > 1 || !window.is_window_active() {
                        return;
                    }
                    let intent = view.mapping_intent(stage, target.as_ref(), close, window, cx);
                    if !intent.is_some_and(|now| {
                        now.accepts(
                            matches!(event, gpui::ClickEvent::Mouse(_)),
                            pressed.as_ref(),
                        )
                    }) {
                        view.flash(view.tr(crate::msg::output_settings::OUTPUT_CHANGED_SELECT_DESTINATION_AGAIN));
                        cx.notify();
                        return;
                    }
                    if close {
                        view.close_stage_shortcut(stage, window, cx);
                    } else {
                        // Stage still re-enumerates the physical panel before opening.
                        view.run_stage_shortcut(stage, target.as_ref(), window, cx);
                    }
                }),
            )
    }

    pub(in crate::gpui_app) fn render_mapping_targets(
        &self,
        displays: Vec<DisplayTarget>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let stage = self.stage_shortcut();
        let opened = self.stage_output.is_open();
        let mut row = h_flex().w_full().gap(px(5.)).flex_wrap();
        for d in displays {
            let active =
                self.stage_output.is_fullscreen() && self.stage_output.is_active_display(&d);
            let button = flat_btn(
                format!("adv-disp-{}", d.index),
                d.label.clone(),
                if active {
                    p.arena_teal()
                } else {
                    p.arena_control()
                },
                if active {
                    p.arena_active_clip_text()
                } else {
                    p.arena_text()
                },
                p.arena_seam(),
            );
            row = row.child(self.mapping_button(button, stage, Some(d), false, cx));
        }
        let button = flat_btn(
            "adv-disp-win",
            if opened {
                self.tr(crate::msg::shared::CLOSE_STAGE)
            } else {
                self.tr(crate::msg::shared::WINDOW_DISPLAY)
            },
            p.arena_control(),
            if opened {
                p.arena_amber_text()
            } else {
                p.arena_text()
            },
            p.arena_seam(),
        );
        row = row.child(self.mapping_button(button, stage, None, opened, cx));
        if self.can_pin_stage() {
            row = row.child(self.stage_pin_button("adv-stage-topmost", false, cx));
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_release_keeps_the_original_panel_action_and_source() {
        // Same list position, dimensions and DPI; only native identity changed.
        let display = |panel| (1, [1920, 1080], 96, panel);
        let open = |target, console, shortcut| MappingPress::Open {
            target,
            console,
            shortcut,
        };
        let window = |shortcut| open(None, Some(display(10)), shortcut);
        let a = open(Some(display(1)), Some(display(10)), 7);
        let b = open(Some(display(2)), Some(display(10)), 7);
        let stop = |session| MappingPress::Close {
            project: 1,
            session,
        };
        assert!(a.accepts(true, Some(&a)));
        assert!(a.accepts(false, None));
        assert!(!a.accepts(true, None));
        assert!(!b.accepts(true, Some(&a)));
        assert!(!open(Some(display(1)), Some(display(10)), 8).accepts(true, Some(&a)));
        assert!(!open(None, Some(display(11)), 7).accepts(true, Some(&window(7))));
        assert!(!window(7).accepts(true, Some(&a)));
        assert!(!window(7).accepts(true, Some(&stop(9))));
        assert!(!stop(9).accepts(true, Some(&window(7))));
        assert!(!stop(10).accepts(true, Some(&stop(9))));
        assert!(stop(9).accepts(true, Some(&stop(9))));
    }
}
