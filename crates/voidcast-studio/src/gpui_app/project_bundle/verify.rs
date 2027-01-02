//! F11 portable inventory. Only a preview's in-memory links may change; an
//! explicit check of the attached copy is read-only, including on failure.
use super::{export::Progress, *};
use crate::{
    msg::{bundle_verify as copy, Text},
    show_file::LoadedShow,
};
use check::Summary;

mod check;
#[cfg(test)]
mod tests;

pub(in crate::gpui_app) fn preview(
    path: &Path,
    search: Option<&Path>,
    expected_package: bool,
) -> Result<(LoadedShow, bool), String> {
    let packed = expected_package || check::candidate(path);
    let show = if packed {
        LoadedShow::open_bundle_preview(path, search, check::safe_reference)?
    } else {
        LoadedShow::open(path, search)?
    };
    Ok((show, packed))
}

#[derive(Default)]
pub(in crate::gpui_app) struct State {
    task: Option<Arc<Progress>>,
    report: Option<Result<Summary, Text>>,
    offset: usize,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    pub(in crate::gpui_app) fn ready(&self) -> bool {
        self.task.is_none() && matches!(self.report, Some(Ok(_)))
    }

    fn cancel(&self) {
        if let Some(task) = &self.task {
            task.cancel();
        }
    }

    fn owns(&self, job: &Arc<Progress>) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| Arc::ptr_eq(task, job))
    }

    fn finish(
        &mut self,
        job: &Arc<Progress>,
        result: Result<Summary, Text>,
        preview: Option<&mut LoadedShow>,
    ) {
        if !self.owns(job) {
            return;
        }
        self.task = None;
        let result = if job.cancelled() {
            Err(copy::CANCELLED)
        } else {
            result
        };
        if let (Ok(summary), Some(show)) = (&result, preview) {
            summary.isolate(show);
        }
        self.report = Some(result);
    }

    // An offline slot pointing at an existing corrupt file could silently
    // reconnect on Save As. Retain its source leaf under the package's offline
    // namespace for explicit relinking instead. Never modify the source file.
    pub(in crate::gpui_app) fn preserve_offline(
        &self,
        show: &LoadedShow,
        ws: &mut StudioWorkspace,
    ) {
        let Some(Ok(report)) = &self.report else {
            return;
        };
        for issue in &report.errors {
            let Some(slot) = ws
                .clip_matrix
                .slot_mut(STAGE_LAYERS[issue.row as usize], issue.col)
            else {
                continue;
            };
            if slot.offline_path.is_some() {
                let name = format!(
                    "Offline/repair-{:02}-{:02}/{}",
                    issue.row + 1,
                    issue.col + 1,
                    issue.name
                );
                slot.offline_path = Some(
                    show.path
                        .parent()
                        .unwrap_or(Path::new("."))
                        .join(name)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn start_inventory_check(
        &mut self,
        pending: bool,
        cx: &mut Context<Self>,
    ) {
        if pending {
            if let Some((_, prior)) = self.show_panel.inventory_mut(false) {
                prior.cancel();
            }
        }
        let Some((show, state)) = self.show_panel.inventory_mut(pending) else {
            return;
        };
        if state.task.is_some() {
            return;
        }
        let show = show.clone();
        let generation = self.workspace.arena.project_generation;
        let task = Arc::new(Progress::default());
        state.task = Some(task.clone());
        state.report = None;
        state.offset = 0;
        self.show_panel.reset_confirmation();
        cx.notify();
        let monitor = task.clone();
        cx.spawn(async move |view, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let alive = view.update(cx, |this, cx| {
                if generation != this.workspace.arena.project_generation
                    || !this
                        .show_panel
                        .inventory_mut(pending)
                        .is_some_and(|(_, state)| state.owns(&monitor))
                {
                    monitor.cancel();
                    return false;
                }
                if this.drawer == Some(Drawer::Shows) {
                    cx.notify();
                }
                true
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |view, cx| {
            let worker = task.clone();
            let result = cx
                .background_executor()
                .spawn(async move { check::verify(&show, &worker) })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.workspace.arena.project_generation != generation {
                    task.cancel();
                }
                let Some((show, state)) = this.show_panel.inventory_mut(pending) else {
                    return;
                };
                if state.owns(&task) {
                    state.finish(&task, result, pending.then_some(show));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(in crate::gpui_app) fn render_inventory(
        &self,
        pending: bool,
        state: &State,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let warn = to_gpui_rgb(p.arena_amber());
        let mut card = v_flex()
            .w_full()
            .gap(px(6.))
            .p(px(10.))
            .bg(to_gpui_rgb(p.arena_well()));
        if let Some(job) = &state.task {
            let (done, total, bytes) = job.counts();
            let task = job.clone();
            let mut row = h_flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .child(self.heading(self.tr(if task.cancelled() {
                    label::STOPPING
                } else {
                    copy::WORK
                })))
                .child(self.body_text(format!(
                    "{done} / {total}  ·  {:.1} MiB",
                    bytes as f64 / 1_048_576.
                )));
            if !task.cancelled() {
                row = row.child(
                    self.keycap("package-check-stop", self.tr(copy::CANCEL), false)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            task.cancel();
                            cx.notify();
                        })),
                );
            }
            card = card.child(row);
        } else {
            let mut row = h_flex().gap(px(8.)).items_center().flex_wrap().child(
                self.keycap("package-check", self.tr(copy::CHECK), false)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.start_inventory_check(pending, cx)),
                    ),
            );
            match &state.report {
                Some(Err(error)) => {
                    card = card
                        .child(row)
                        .child(self.body_text(self.tr(*error)).text_color(warn))
                }
                Some(Ok(summary)) => {
                    let affected = summary.errors.len();
                    let text = format!(
                        "{} {}/{}  ·  {} {}  ·  {} {}  ·  {} {}",
                        self.tr(copy::SUMMARY),
                        summary.passed,
                        summary.files,
                        self.tr(copy::REFS),
                        summary.refs,
                        self.tr(copy::SKIPPED),
                        summary.offline,
                        self.tr(copy::PROBLEMS),
                        affected
                    );
                    row = row.child(self.body_text(text).text_color(
                        if affected == 0 && summary.offline == 0 && summary.cue_gap.is_none() {
                            to_gpui_rgb(p.arena_teal_bright())
                        } else {
                            warn
                        },
                    ));
                    card = card.child(row);
                    if let Some(target) = &summary.cue_gap {
                        let text = format!("{}  {target}", self.tr(super::label::GAP));
                        card = card.child(self.body_text(text).text_color(warn));
                    }
                    if affected > 0 {
                        const PAGE: usize = 6;
                        if pending {
                            card =
                                card.child(self.body_text(self.tr(copy::OFFLINE)).text_color(warn));
                        }
                        for error in summary.errors.iter().skip(state.offset).take(PAGE) {
                            let col = error.col;
                            let position = format!(
                                "D{}  L{}  C{:02}  ·  #{:02}",
                                col / DECK_COLUMNS + 1,
                                error.row + 1,
                                col % DECK_COLUMNS + 1,
                                col + 1
                            );
                            card = card.child(
                                h_flex()
                                    .gap(px(7.))
                                    .items_center()
                                    .child(self.body_text(position))
                                    .child(
                                        self.body_text(error.name.clone())
                                            .min_w_0()
                                            .flex_1()
                                            .truncate(),
                                    )
                                    .child(self.body_text(self.tr(error.reason)).text_color(warn)),
                            );
                        }
                        if affected > PAGE {
                            let label = format!(
                                "{}  {}/{}",
                                self.tr(copy::MORE),
                                1 + state.offset / PAGE,
                                affected.div_ceil(PAGE)
                            );
                            card = card.child(h_flex().child(
                                self.keycap("package-errors-next", label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some((_, state)) =
                                            this.show_panel.inventory_mut(pending)
                                        {
                                            state.offset = if state.offset + PAGE < affected {
                                                state.offset + PAGE
                                            } else {
                                                0
                                            };
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ));
                        }
                    }
                }
                None => card = card.child(row),
            }
        }
        card = card.child(self.body_text(self.tr(copy::NOTE)));
        if !pending {
            card = card
                .child(self.body_text(self.tr(copy::ATTACHED)))
                .child(self.body_text(self.tr(copy::PROTECT)));
        }
        card
    }

    pub(in crate::gpui_app) fn choose_package_directory(&mut self, cx: &mut Context<Self>) {
        if self.show_panel.busy() {
            return;
        }
        let generation = self.workspace.arena.project_generation;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr(copy::PICK_DIR).into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = view.update(cx, |this, cx| {
                if generation == this.workspace.arena.project_generation
                    && this.drawer == Some(Drawer::Shows)
                    && !this.show_guard.reviewing()
                    && this.preflight.is_none()
                    && !this.show_panel.busy()
                {
                    this.open_show_file(dir.join("Show.voidshow"), cx);
                }
            });
        })
        .detach();
    }
}
