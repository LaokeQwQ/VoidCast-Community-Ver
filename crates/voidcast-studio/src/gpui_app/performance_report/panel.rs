//! A read-only report in About. The existing entry is unavailable On-Air;
//! the recording continues without opening a drawer or enabling the lab.
use super::*;
use statistics::Summary;

fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn milliseconds(value: Option<f64>) -> String {
    match value {
        Some(ms) if ms >= 10000. => format!("{:.1} s", ms / 1000.),
        Some(ms) if ms < 0.1 => "<0.1".into(),
        Some(ms) => format!("{ms:.1}"),
        None => "—".into(),
    }
}

fn peak(value: Option<f64>, memory: bool) -> String {
    match value {
        Some(mib) if memory => format!("{:.1} GiB", mib / 1024.),
        Some(pct) => format!("{pct:.0}%"),
        None => "—".into(),
    }
}

impl VoidCastStudioView {
    fn report_times(&self, name: &str, data: Option<Summary>) -> Div {
        let mut row = h_flex().items_center().w_full().gap(px(4.)).child(
            self.body_text(name.to_owned())
                .w(px(if self.window_size.0 < 440. { 70. } else { 105. }))
                .whitespace_normal(),
        );
        let values = match data {
            Some(row) => [
                milliseconds(row.p95_ms),
                milliseconds(row.p99_ms),
                milliseconds(row.max_ms),
            ],
            None => [
                "P95".into(),
                "P99".into(),
                self.tr(crate::msg::desk::PERF_MAX).to_owned(),
            ],
        };
        for value in values {
            row = row.child(self.body_text(value).flex_1().min_w_0().text_right().when(
                data.is_some(),
                |cell| {
                    cell.font_family(crate::theme::mono_family())
                        .text_color(to_gpui_rgb(self.theme.palette.arena_text()))
                },
            ));
        }
        row
    }

    fn report_switch(&self, run: &Run, cx: &mut Context<Self>) -> Div {
        let id = run.id;
        let mut row = h_flex().w_full().items_center().flex_wrap().gap(px(8.));
        if self.performance_report.last_show.is_some() {
            for (key, label, desk) in [
                ("report-last-show", crate::msg::desk::PERF_LAST_SHOW, false),
                ("report-current-desk", crate::msg::desk::PERF_DESK, true),
            ] {
                let active = desk == self.performance_report.show_desk;
                row = row.child(
                    self.keycap(key, self.tr(label), active)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if !active && v.report_click_valid(id) {
                                v.performance_report.show_desk = desk;
                                cx.notify();
                            }
                        })),
                );
            }
        } else {
            row = row.child(self.body_text(self.tr(crate::msg::desk::PERF_DESK)));
        }
        let [w, h] = id.scope.canvas;
        row.child(
            self.body_text(format!(
                "{} · {w}×{h} · {} · n={}",
                elapsed(run.elapsed),
                self.tr(id.scope.preview.label()),
                run.counters.compose_passes
            ))
            .whitespace_normal(),
        )
    }

    pub(in crate::gpui_app) fn performance_panel(&self, cx: &mut Context<Self>) -> Div {
        let Some(run) = self
            .performance_report
            .selected()
            .filter(|r| r.id.scope.project == self.workspace.arena.project_generation)
        else {
            return div();
        };
        let id = run.id;
        let p = self.theme.palette;
        let writing = matches!(run.export, Export::Writing);
        let export = self
            .keycap(
                "performance-export",
                self.tr(if writing {
                    crate::msg::desk::PERF_EXPORTING
                } else {
                    crate::msg::desk::PERF_EXPORT
                }),
                false,
            )
            .when(writing, |button| button.opacity(0.6).cursor_default())
            .when(!writing, |button| {
                button.on_click(cx.listener(move |v, ev: &gpui::ClickEvent, _, cx| {
                    if ev.click_count() <= 1 {
                        v.export_performance_report(id, cx);
                    }
                }))
            });

        let mut head = h_flex()
            .items_center()
            .w_full()
            .justify_between()
            .gap(px(6.))
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::desk::PERF_TITLE)))
            .child(export);
        if let Export::Saved(path) = &run.export {
            let path = path.clone();
            head = head.child(
                self.keycap(
                    "performance-reveal",
                    self.tr(crate::msg::desk::PERF_REVEAL),
                    false,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    if v.report_click_valid(id)
                        && v.performance_report.selected().is_some_and(
                            |r| matches!(&r.export, Export::Saved(saved) if saved == &path),
                        )
                    {
                        cx.reveal_path(&path);
                    }
                })),
            );
        }

        let loads = &run.telemetry.loads;
        let mut peaks = h_flex()
            .items_center()
            .w_full()
            .flex_wrap()
            .gap(px(10.))
            .child(self.body_text(self.tr(crate::msg::desk::PERF_PEAKS)));
        for (name, value, memory) in [
            ("CPU", loads.cpu_pct.peak, false),
            ("GPU", loads.gpu_pct.peak, false),
            ("RAM", loads.ram_used_mib.peak, true),
            ("VRAM", loads.vram_used_mib.peak, true),
        ] {
            peaks = peaks.child(
                self.body_text(format!("{name} {}", peak(value, memory)))
                    .text_color(to_gpui_rgb(p.arena_text())),
            );
        }

        let metrics = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(self.report_times("ms", None))
            .child(self.report_times(
                self.tr(crate::msg::desk::PERF_COMPOSE),
                Some(run.times.compose.summary()),
            ))
            .child(self.report_times(
                self.tr(crate::msg::desk::PERF_INTERVAL),
                Some(run.times.cadence.summary()),
            ))
            .child(div().w_full().h(px(1.)).bg(to_gpui_rgb(p.border)))
            .child(peaks)
            .when(!run.longest_block.is_zero(), |block| {
                block.child(
                    self.body_text(format!(
                        "{}: {:.2} s",
                        self.tr(crate::msg::desk::PERF_HOLD),
                        run.longest_block.as_secs_f64()
                    ))
                    .text_color(to_gpui_rgb(p.arena_amber_text()))
                    .whitespace_normal(),
                )
            });

        v_flex()
            .gap(px(9.))
            .w_full()
            .flex_shrink_0()
            .child(head)
            .when(matches!(run.export, Export::Failed), |panel| {
                panel.child(
                    self.body_text(self.tr(crate::msg::desk::PERF_EXPORT_ERROR))
                        .whitespace_normal()
                        .text_color(to_gpui_rgb(p.arena_amber_text())),
                )
            })
            .child(self.report_switch(run, cx))
            .child(metrics)
            .child(
                self.body_text(self.tr(crate::msg::desk::PERF_BOUNDARY))
                    .whitespace_normal(),
            )
            .when(
                loads.gpu_pct.samples == 0 || loads.vram_used_mib.samples == 0,
                |panel| {
                    panel.child(
                        self.body_text(self.tr(crate::msg::desk::PERF_METER_NOTE))
                            .whitespace_normal(),
                    )
                },
            )
            .child(
                self.body_text(self.tr(crate::msg::desk::PERF_LOCAL_ONLY))
                    .whitespace_normal(),
            )
            .child(div().w_full().h(px(1.)).bg(to_gpui_rgb(p.border)))
            .child(self.performance_profiles(id, cx))
    }
}
