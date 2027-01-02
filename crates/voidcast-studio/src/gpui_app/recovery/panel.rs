use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

impl VoidCastStudioView {
    fn recovery_age(&self, stamp: u64) -> String {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_sub(stamp);
        let (n, unit) = match seconds {
            0..60 => (seconds, copy::RECOVERY_SECONDS),
            60..3600 => (seconds / 60, copy::RECOVERY_MINUTES),
            3600..86400 => (seconds / 3600, copy::RECOVERY_HOURS),
            _ => (seconds / 86400, copy::RECOVERY_DAYS),
        };
        format!("{n} {}", self.tr(unit))
    }

    pub(in crate::gpui_app) fn render_recovery(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.recovery;
        let p = self.theme.palette;
        let count = state.index.entries.len();
        let generation = state.page_generation;
        let caption = self.tr(copy::RECOVERY_CENTER);
        let label = if count == 0 {
            caption.to_string()
        } else {
            format!("{caption}  ·  {count}")
        };
        let mut bar = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                self.keycap("recovery-center", label, state.open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recovery.open = !this.recovery.open;
                        this.recovery.confirm = None;
                        cx.notify();
                    })),
            );
        let summary = if state.failed {
            self.body_text(self.tr(copy::RECOVERY_WRITE_ERROR))
                .text_color(to_gpui_rgb(p.arena_amber()))
        } else if let Some(time) = state.stamp {
            self.body_text(format!(
                "{} · {}",
                self.tr(copy::RECOVERY_VERIFIED),
                self.recovery_age(time)
            ))
        } else {
            self.body_text(self.tr(copy::RECOVERY_INTERVAL))
        };
        bar = bar.child(summary).child(div().flex_1());
        if state.busy {
            bar = bar.child(self.body_text(self.tr(crate::msg::shared::LOADING)));
        } else if state.open {
            if state.index.page > 1 || state.index.next.is_some() {
                bar = bar.child(self.body_text(format!(
                    "{} {}",
                    self.tr(crate::msg::projects::RECOVERY_PAGE),
                    state.index.page
                )));
            }
            if state.index.next.is_some() {
                bar = bar.child(
                    self.keycap(
                        "recovery-next-page",
                        self.tr(crate::msg::audio::NEXT_PAGE),
                        false,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.recovery.page_generation == generation
                            && this.drawer == Some(Drawer::Shows)
                            && this.recovery.open
                        {
                            this.scan_recovery(false, true, window, cx);
                        }
                    })),
                );
            }
            bar = bar.child(
                self.keycap(
                    "recovery-refresh",
                    self.tr(crate::msg::shared::REFRESH),
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| this.scan_recovery(false, false, window, cx))),
            );
        }
        let mut body = v_flex().w_full().gap(px(9.)).child(bar);
        if let Some(issue) = state
            .issue
            .or_else(|| state.index.incomplete.then_some(copy::RECOVERY_INCOMPLETE))
        {
            body = body.child(
                self.body_text(self.tr(issue))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if !state.open || state.busy {
            return body;
        }
        if state.index.limited && state.index.next.is_some() {
            body = body.child(
                self.body_text(self.tr(crate::msg::projects::RECOVERY_SCAN_LIMIT))
                    .whitespace_normal(),
            );
        }
        if count == 0 && state.issue.is_none() && (state.index.page > 1 || state.index.next.is_some()) {
            return body.child(self.body_text(self.tr(crate::msg::projects::RECOVERY_PAGE_EMPTY)));
        }
        if count == 0 && state.issue.is_none() && !state.index.incomplete {
            return body.child(self.body_text(self.tr(copy::RECOVERY_EMPTY)));
        }
        if count == 0 {
            return body;
        }
        body = body.child(self.body_text(self.tr(copy::RECOVERY_HINT)));
        let armed = |choice| {
            state
                .confirm
                .as_ref()
                .is_some_and(|prior| prior.armed(&choice))
        };
        for (i, entry) in state.index.entries.iter().enumerate() {
            let latest = &entry.copies[0];
            let title = if latest.title.is_empty() {
                self.tr(copy::RECOVERY_UNTITLED).to_owned()
            } else {
                latest.title.clone()
            };
            let mut detail = v_flex()
                .gap(px(4.))
                .min_w_0()
                .flex_1()
                .child(self.heading(title).truncate())
                .child(self.body_text(format!(
                    "{} · v{} · {} {} · {} {}",
                    self.recovery_age(latest.stamp),
                    latest.version,
                    latest.clips,
                    self.tr(copy::CLIPS),
                    entry.copies.len(),
                    self.tr(copy::RECOVERY_COPIES)
                )));
            if entry.damaged {
                detail = detail.child(
                    self.body_text(self.tr(copy::RECOVERY_FALLBACK))
                        .text_color(to_gpui_rgb(p.arena_amber())),
                );
            }
            let mut row = h_flex()
                .w_full()
                .items_center()
                .p(px(12.))
                .gap(px(8.))
                .bg(to_gpui_rgb(p.arena_well()))
                .child(detail);
            if !self.show_panel.previewing() && self.workspace.mode == StudioMode::Authoring {
                let restore = if armed(Choice::Restore(i)) {
                    copy::RECOVERY_REPLACE
                } else {
                    copy::RECOVERY_RESTORE
                };
                let discard = if armed(Choice::Discard(i)) {
                    copy::RECOVERY_DELETE
                } else {
                    copy::RECOVERY_DISCARD
                };
                row = row
                    .child(
                        self.keycap(format!("recover-{i}"), self.tr(restore), true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_recovery(generation, Choice::Restore(i), window, cx)
                            })),
                    )
                    .child(
                        self.keycap(format!("recovery-discard-{i}"), self.tr(discard), false)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_recovery(generation, Choice::Discard(i), window, cx)
                            })),
                    );
            }
            body = body.child(row);
        }
        body
    }
}
