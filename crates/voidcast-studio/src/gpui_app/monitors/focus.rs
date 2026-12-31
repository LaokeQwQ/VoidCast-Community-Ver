//! In-desk inspection only. Keep the console in its usual place and borrow
//! the same monitor image. Nothing here creates a window or touches Program.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feed {
    Program,
    Clip(u16, u16, u64),
    Rack,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    project: u64,
    feed: Feed,
}

impl Target {
    fn capture(ws: &StudioWorkspace, program: bool) -> Option<Self> {
        let a = &ws.arena;
        // Never hide the paired performance desk or a transition control.
        if ws.mode != StudioMode::Authoring || a.take_active || a.take_target.is_some() {
            return None;
        }
        let feed = if program {
            Feed::Program
        } else if a.audition.draft.is_some() {
            Feed::Rack
        } else {
            let (l, c) = a.selected_clip?;
            let slot = ws.clip_matrix.slot(l, c)?;
            if !slot.has_media || slot.offline_path.is_some() || slot.audio_input.is_some() {
                return None;
            }
            Feed::Clip(l, c, slot.transport.media_epoch)
        };
        Some(Self {
            project: a.project_generation,
            feed,
        })
    }

    fn program(self) -> bool {
        self.feed == Feed::Program
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) struct MonitorFocus {
    target: Option<Target>,
    detail: bool,
}

impl MonitorFocus {
    fn fit(target: Target) -> Self {
        Self {
            target: Some(target),
            detail: false,
        }
    }

    fn follow(&mut self, next: Option<Target>) {
        // Browsing the same layer from the preview menu keeps the large
        // view but a new clip always starts at Fit. No leftover crop.
        match (self.target, next) {
            (Some(old), Some(new)) if old == new => (),
            (Some(old), Some(new))
                if old.project == new.project
                    && matches!((old.feed, new.feed), (Feed::Clip(..), Feed::Clip(..))) =>
            {
                *self = Self::fit(new);
            }
            _ => *self = Self::default(),
        }
    }
}

impl VoidCastStudioView {
    fn inspection_target(&self, program: bool) -> Option<Target> {
        if !self.inspector_editable()
            || self.coach.active
            || self.beginner_practice
            || self.selecting()
            || self.board_open()
            || self.launch.pending()
            || self.editing_phrases()
            || self.gpu.phrase_auditioning()
        {
            return None;
        }
        Target::capture(&self.workspace, program)
    }

    pub(in crate::gpui_app) fn prune_monitor_focus(&mut self) {
        if let Some(t) = self.monitor_focus.target {
            let next = self.inspection_target(t.program());
            self.monitor_focus.follow(next);
        }
    }

    pub(in crate::gpui_app) fn expanded_monitor(&self) -> bool {
        self.monitor_focus
            .target
            .is_some_and(|t| self.inspection_target(t.program()) == Some(t))
    }

    pub(in crate::gpui_app) fn restore_monitor(&mut self) -> bool {
        if !self.expanded_monitor() {
            return false;
        }
        self.monitor_focus = MonitorFocus::default();
        true
    }

    pub(super) fn monitor_title(
        &self,
        program: bool,
        name: &str,
        color: Color,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let title = h_flex()
            .id(if program {
                "program-title"
            } else {
                "preview-title"
            })
            .items_center()
            .gap(px(4.))
            .h(px(22.))
            .flex_shrink_0()
            .text_size(px(if self.workspace.mode == StudioMode::OnAir {
                12.
            } else {
                11.
            }))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(to_gpui_rgb(color))
            .child(name.to_owned());
        let Some(t) = self
            .inspection_target(program)
            .filter(|_| !self.expanded_monitor())
        else {
            return title;
        };
        let tip = self.tr(crate::msg::outputs::EXPAND_DESK_ESC_RETURN_OUTPUT_STAYS);
        title
            .cursor_pointer()
            .rounded(px(4.))
            .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
            .child(icon_svg("icons/maximize.svg", px(13.), p.arena_text()))
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(tip).build(w, cx))
            .checked_press(t, cx, |v, t, w, _| {
                if v.inspection_target(t.program()) == Some(*t) && !v.expanded_monitor() {
                    v.monitor_focus = MonitorFocus::fit(*t);
                    v.focus_handle.focus(w);
                }
            })
    }

    pub(super) fn focused_pair(&self, program: Div, preview: Div, cx: &mut Context<Self>) -> Div {
        let state = self.monitor_focus;
        let pgm = state.target.is_some_and(Target::program);
        let p = self.theme.palette;
        let switch = self.inspection_target(!pgm);
        let label = if state.detail {
            self.tr(crate::msg::outputs::N_2_CENTER_CROP_DESK_ONLY)
        } else {
            self.tr(crate::msg::outputs::FIT_DESK_ONLY)
        };
        let bar = h_flex()
            .w_full()
            .h(px(36.))
            .flex_shrink_0()
            .items_center()
            .px(px(10.))
            .gap(px(8.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                self.keycap("monitor-back", self.tr(crate::msg::outputs::BACK_ESC), false)
                    .h(px(26.))
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.restore_monitor();
                        v.focus_handle.focus(w);
                        cx.notify();
                    })),
            )
            .when_some(switch, |row, next| {
                row.child(
                    self.keycap(
                        "monitor-switch",
                        if pgm {
                            self.tr(crate::msg::outputs::VIEW_PREVIEW)
                        } else {
                            self.tr(crate::msg::outputs::VIEW_PROGRAM)
                        },
                        false,
                    )
                    .h(px(26.))
                    .checked_press(next, cx, |v, next, w, _| {
                        if v.expanded_monitor()
                            && v.inspection_target(next.program()) == Some(*next)
                        {
                            v.monitor_focus = MonitorFocus::fit(*next);
                            v.focus_handle.focus(w);
                        }
                    }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(to_gpui_rgb(if state.detail {
                        p.arena_amber_text()
                    } else {
                        p.arena_muted()
                    }))
                    .child(label),
            )
            .child(
                self.keycap(
                    "monitor-detail",
                    if state.detail {
                        self.tr(crate::msg::outputs::FIT)
                    } else {
                        self.tr(crate::msg::outputs::INSPECT_2)
                    },
                    state.detail,
                )
                .h(px(26.))
                .checked_press(state, cx, |v, old, w, _| {
                    if v.expanded_monitor() && v.monitor_focus == *old {
                        v.monitor_focus.detail = !old.detail;
                        v.focus_handle.focus(w);
                    }
                }),
            );
        v_flex().size_full().overflow_hidden().child(bar).child(
            if pgm { program } else { preview }
                .w_full()
                .overflow_hidden(),
        )
    }

    pub(super) fn monitor_image(&self, el: Div, frame: Arc<RenderImage>, program: bool) -> Div {
        let image = self.gpu.monitors.image_aspect(
            frame,
            program,
            self.workspace.arena.program_size(),
        );
        if self.monitor_focus.detail
            && self.expanded_monitor()
            && self
                .monitor_focus
                .target
                .is_some_and(|t| t.program() == program)
        {
            // Scale both axes of the *viewport*, not just the decoded width.
            // The canvas still fits the frame inside, including portrait/LED.
            el.child(
                div()
                    .absolute()
                    .left(gpui::relative(-0.5))
                    .top(gpui::relative(-0.5))
                    .w(gpui::relative(2.))
                    .h(gpui::relative(2.))
                    .child(image),
            )
        } else {
            el.child(image)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspecting_follows_selection_at_fit_but_cannot_leak_across_projects_or_live_mode() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 0).unwrap();
        let program = Target::capture(&ws, true).unwrap();
        let first = Target::capture(&ws, false).unwrap();
        let mut focus = MonitorFocus::fit(first);
        focus.detail = true;
        focus.follow(Target::capture(&ws, false));
        assert!(focus.detail);
        ws.select_clip_for_preview(0, 1).unwrap();
        focus.follow(Target::capture(&ws, false));
        assert!(!focus.detail && focus.target.is_some() && focus.target != Some(first));
        ws.arena.project_generation += 1;
        focus.follow(Target::capture(&ws, false));
        assert!(focus.target.is_none());
        assert!(Target::capture(&ws, true) != Some(program));
        ws.mode = StudioMode::OnAir;
        assert!(Target::capture(&ws, true).is_none());
        assert!(Target::capture(&ws, false).is_none());
    }

    #[test]
    fn inspection_is_a_view_not_a_play_command() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        let live = ws.clip_matrix.active_slot_per_layer.clone();
        let before = ws.arena.program_size();
        let mut focus = MonitorFocus::fit(Target::capture(&ws, false).unwrap());
        ws.close_clip_preview();
        focus.follow(Target::capture(&ws, false));
        assert!(focus.target.is_none());
        assert_eq!(ws.clip_matrix.active_slot_per_layer, live);
        assert_eq!(ws.arena.program_size(), before);
        assert!(Target::capture(&ws, true).is_some());
        ws.arena.take_target = Some((0, 1));
        assert!(Target::capture(&ws, true).is_none());
    }
}
