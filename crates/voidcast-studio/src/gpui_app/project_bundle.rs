//! Export an independent workspace snapshot. No save marker, playback state,
//! MIDI suspension, project attachment or recent-file entry is changed.
use super::*;
use crate::msg::bundle as label;
use export::{Failure, Progress, Receipt};

mod export;
mod publish;
pub(super) mod verify;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Panel {
    running: Option<Arc<Progress>>,
    receipt: Option<(u64, Result<Receipt, Failure>)>,
}

impl Panel {
    pub(super) fn active(&self) -> bool {
        self.running.is_some()
    }

    fn owns(&self, request: &Arc<Progress>) -> bool {
        self.running
            .as_ref()
            .is_some_and(|task| Arc::ptr_eq(task, request))
    }

    fn release(&mut self, request: &Arc<Progress>) -> bool {
        if !self.owns(request) {
            return false;
        }
        self.running = None;
        true
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(task) = &self.running {
            task.cancel();
        }
    }
}

impl VoidCastStudioView {
    fn choose_bundle_destination(&mut self, cx: &mut Context<Self>) {
        if self.show_panel.bundle.active() || !self.show_action_allowed(false, cx) {
            return;
        }
        self.show_panel.reset_confirmation();
        let generation = self.workspace.arena.project_generation;
        let task = Arc::new(Progress::default());
        self.show_panel.bundle.running = Some(task.clone());
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr(label::PICK).into()),
        });
        cx.notify();
        cx.spawn(async move |view, cx| {
            let choice = rx.await;
            let _ = view.update(cx, |this, cx| {
                if !this.show_panel.bundle.release(&task) {
                    return;
                }
                cx.notify();
                if generation != this.workspace.arena.project_generation || task.cancelled() {
                    return;
                }
                let path = match choice {
                    Ok(Ok(Some(paths))) => paths.into_iter().next(),
                    Ok(Ok(None)) => None,
                    _ => {
                        this.flash(this.tr(label::FOLDER));
                        None
                    }
                };
                if let Some(folder) = path {
                    if this.show_action_allowed(false, cx) {
                        this.start_bundle(folder, task, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn start_bundle(&mut self, folder: PathBuf, task: Arc<Progress>, cx: &mut Context<Self>) {
        let ws = self.workspace.clone();
        let generation = ws.arena.project_generation;
        let panel = &mut self.show_panel.bundle;
        panel.running = Some(task.clone());
        panel.receipt = None;
        let monitor = task.clone();
        // Refresh only while this task is current. A late picker or worker from
        // an old project cannot clear another export or update its UI.
        cx.spawn(async move |view, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let active = view.update(cx, |this, cx| {
                if generation != this.workspace.arena.project_generation
                    || !this.show_panel.bundle.owns(&monitor)
                {
                    monitor.cancel();
                    return false;
                }
                if this.drawer == Some(Drawer::Shows) {
                    cx.notify();
                }
                true
            });
            if !matches!(active, Ok(true)) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |view, cx| {
            let progress = task.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { export::collect(ws, &folder, &progress) })
                .await;
            let _ = view.update(cx, |this, cx| {
                if !this.show_panel.bundle.release(&task) {
                    return;
                }
                cx.notify();
                if generation != this.workspace.arena.project_generation {
                    return;
                }
                let message = match &outcome {
                    Ok(receipt) if receipt.cue_gap.is_some() => label::CHECK_TIMELINE,
                    Ok(receipt) if receipt.offline > 0 => label::PARTIAL,
                    Ok(_) => label::READY,
                    Err(failure) => failure.reason,
                };
                this.show_panel.bundle.receipt = Some((generation, outcome));
                if this.workspace.mode == StudioMode::Authoring {
                    this.flash(this.tr(message));
                }
            });
        })
        .detach();
    }

    pub(super) fn render_project_bundle(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let panel = &self.show_panel.bundle;
        let mut card = v_flex()
            .w_full()
            .gap(px(7.))
            .p(px(12.))
            .bg(to_gpui_rgb(p.arena_well()));
        if let Some(task) = &panel.running {
            let (done, total, bytes) = task.counts();
            let caption = if task.cancelled() {
                label::STOPPING
            } else if task.publishing() {
                label::FINALIZING
            } else {
                label::WORK
            };
            let mut row = h_flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(self.heading(self.tr(caption)))
                .child(self.body_text(format!(
                    "{done} / {total}   ·   {:.1} MiB",
                    bytes as f64 / 1_048_576.
                )));
            if !task.cancelled() && !task.publishing() {
                let cancel = task.clone();
                row = row.child(
                    self.keycap("bundle-cancel", self.tr(label::CANCEL), false)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cancel.cancel();
                            cx.notify();
                        })),
                );
            }
            return card.child(row);
        }
        card = card
            .child(
                h_flex().child(
                    self.keycap("bundle-export", self.tr(label::PACK), false)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_bundle_destination(cx))),
                ),
            )
            .child(self.body_text(self.tr(label::HELP)));
        let Some((generation, result)) = &panel.receipt else {
            return card;
        };
        if *generation != self.workspace.arena.project_generation {
            return card;
        }
        match result {
            Err(error) => {
                let mut message = self.tr(error.reason).to_owned();
                if !error.detail.is_empty() {
                    message.push_str(" · ");
                    message.push_str(&error.detail);
                }
                card.child(
                    self.body_text(message)
                        .text_color(to_gpui_rgb(p.arena_amber())),
                )
            }
            Ok(receipt) => {
                let reveal = receipt.path.clone();
                let inspect = reveal.clone();
                let session = *generation;
                let (status, color) = if receipt.cue_gap.is_some() {
                    (label::CHECK_TIMELINE, p.arena_amber())
                } else if receipt.offline > 0 {
                    (label::PARTIAL, p.arena_amber())
                } else {
                    (label::READY, p.arena_teal_bright())
                };
                let mut card = card.child(self.heading(self.tr(status)).text_color(to_gpui_rgb(color)));
                if let Some(target) = &receipt.cue_gap {
                    card = card.child(self.body_text(format!("{}  {target}", self.tr(label::GAP)))
                        .text_color(to_gpui_rgb(p.arena_amber())));
                }
                card
                    .child(self.body_text(format!(
                        "{} {}    ·    {} {}    ·    {} {}    ·    {:.1} MiB",
                        self.tr(label::UNIQUE),
                        receipt.files,
                        self.tr(label::SHARED),
                        receipt.reused,
                        self.tr(label::OFFLINE),
                        receipt.offline,
                        receipt.bytes as f64 / 1_048_576.
                    )))
                    .child(
                        self.body_text(receipt.path.display().to_string())
                            .truncate(),
                    )
                    .child(self.body_text(self.tr(label::NOTE)))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .flex_wrap()
                            .child(
                                self.keycap("bundle-reveal", self.tr(label::REVEAL), false)
                                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                            )
                            .child(
                                self.keycap("bundle-preview", self.tr(label::OPEN), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.workspace.arena.project_generation == session
                                            && !this.show_panel.bundle.active()
                                            && this.show_action_allowed(false, cx)
                                        {
                                            this.open_show_file(inspect.clone(), cx);
                                        }
                                    })),
                            ),
                    )
            }
        }
    }
}
