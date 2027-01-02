//! Compact, visible editor transport. Start and confirm stay in the full
//! editor; this strip can only show progress, return to it, or take over.
use super::*;

fn stamp(ms: u32) -> String {
    format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60)
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn auto_fold(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace.auto_editor_unlocked()
            || self.drawer != Some(Drawer::AutoShow)
            || !self.auto_live()
        {
            return;
        }
        self.auto_runtime.folded = true;
        self.show_drawer(None, w, cx);
        if self.drawer.is_some() {
            self.auto_runtime.folded = false;
        }
    }

    pub(in crate::gpui_app) fn auto_drawer_transition(&mut self, next: Option<Drawer>) {
        if !self.workspace.auto_editor_unlocked() {
            self.auto_stop();
        } else if self.drawer == Some(Drawer::AutoShow) && next != self.drawer {
            // Closing by any other means still stops the performance.
            if !(self.auto_runtime.folded && next.is_none() && self.auto_live()) {
                self.auto_stop();
            }
        } else if self.auto_runtime.folded && next.is_some() {
            if next == Some(Drawer::AutoShow) {
                self.auto_runtime.folded = false;
            } else {
                self.auto_stop();
            }
        }
    }

    pub(in crate::gpui_app) fn auto_strip_escape(&mut self) -> bool {
        if !self.auto_runtime.folded {
            return false;
        }
        self.auto_stop();
        true
    }

    pub(in crate::gpui_app) fn render_auto_live_strip(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let rt = &self.auto_runtime;
        if !rt.folded || self.drawer.is_some() || !self.workspace.auto_editor_unlocked() {
            return None;
        }
        let live = self.auto_live();
        let p = self.theme.palette;
        let project = self.workspace.arena.project_generation;
        let show = self.workspace.auto_show.as_ref()?;
        let source = self.tr(if self.external_timecode_selected() {
            m::AUTO_AIR_TIMECODE
        } else if self.auto_follow_beat() {
            m::AUTO_AIR_BEATS
        } else {
            m::AUTO_AIR_SONG
        });
        let status = self
            .auto_status()
            .unwrap_or_else(|| self.tr(m::AUTO_STOP).to_owned());
        let time = format!("{} / {}", stamp(rt.cursor), stamp(show.song.duration_ms));
        let title = div()
            .w_full()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(13.))
            .text_color(to_gpui_rgb(p.arena_text()))
            .child(format!("AutoShow  ·  {source}     {time}"));
        let note = div()
            .w_full()
            .truncate()
            .text_size(px(12.))
            .text_color(to_gpui_rgb(if live {
                p.arena_teal_bright()
            } else {
                p.arena_amber()
            }))
            .child(status);
        let open = self
            .keycap("auto-reopen", self.tr(m::AUTO_AIR_REOPEN), false)
            .h(px(36.))
            .flex_shrink_0()
            .checked_press(("auto-reopen", project), cx, |v, (_, expected), w, cx| {
                if v.auto_runtime.folded
                    && v.workspace.auto_editor_unlocked()
                    && v.workspace.arena.project_generation == *expected
                {
                    v.show_drawer(Some(Drawer::AutoShow), w, cx);
                }
            });
        let stop = self
            .keycap(
                "auto-strip-stop",
                self.tr(if live {
                    m::AUTO_TAKE
                } else {
                    m::AUTO_AIR_DISMISS
                }),
                live,
            )
            .h(px(36.))
            .w(px(128.))
            .px_0()
            .flex_shrink_0()
            .on_click(cx.listener(|v, _, _, cx| {
                v.auto_stop();
                cx.stop_propagation();
                cx.notify();
            }));
        Some(
            h_flex()
                .w_full()
                .flex_shrink_0()
                .items_center()
                .py(px(4.))
                .px(px(12.))
                .gap(px(9.))
                .bg(to_gpui_rgb(p.arena_panel()))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .gap(px(2.))
                        .child(title)
                        .child(note),
                )
                .child(open)
                .child(stop),
        )
    }
}
