//! A deliberate file hand-off. Paths and pending picks belong to this
//! session only and never enter a show, preset, log or preferences.
use super::*;
use crate::smart_assist::memory::vault::{Flight, Issue, Plan, Report, Task};

#[derive(Clone, Copy)]
enum Pick {
    Folder,
    Existing,
    New,
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) expanded: bool,
    generation: u64,
    picking: bool,
    folder: Option<PathBuf>,
    key: Option<PathBuf>,
    pending: Option<Transfer>,
    result: Option<Result<Report, Issue>>,
}

struct Transfer {
    run: Flight,
    show: u64,
    media: Vec<(u16, u16, u64, bool)>,
    key: Option<PathBuf>,
    expires: Instant,
}

fn stamp(ws: &StudioWorkspace) -> impl Iterator<Item = (u16, u16, u64, bool)> + '_ {
    ws.clip_matrix.slots.iter().map(|s| {
        (
            s.layer,
            s.column,
            s.transport.media_epoch,
            s.offline_path.is_some(),
        )
    })
}

impl Panel {
    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.picking = false;
        if let Some(task) = &mut self.pending {
            task.run.cancel();
            task.key = None;
        }
        self.result = None;
    }

    pub(super) fn forget(&mut self) {
        self.changed();
        self.expanded = false;
        self.folder = None;
        self.key = None;
    }

    fn idle(&self) -> bool {
        self.pending.is_none() && !self.picking
    }

    fn accepts(&self, generation: u64) -> bool {
        self.expanded && self.generation == generation && self.picking && self.pending.is_none()
    }

    fn poll(&mut self, ws: &StudioWorkspace, allowed: bool, now: Instant) {
        if !allowed && (self.expanded || self.picking) {
            self.forget();
        }
        let Some(task) = &self.pending else { return };
        if !allowed
            || !self.expanded
            || task.show != ws.arena.project_generation
            || now >= task.expires
            || !stamp(ws).eq(task.media.iter().copied())
        {
            task.run.cancel();
        }
        let Some(result) = task.run.poll() else {
            return;
        };
        if self.expanded && allowed {
            if result == Ok(Report::KeyReady) {
                self.key.clone_from(&task.key);
            }
            self.result = Some(result);
        }
        self.pending = None;
    }
}

impl VoidCastStudioView {
    fn sharing_allowed(&self) -> bool {
        let state = &self.recommendations;
        self.suggestion_allowed()
            && !self.has_outputs()
            && !self.beginner_practice
            && !self.workspace.arena.show_test_card
            && state.enabled
            && !state.failed
            && !state.waiting
            && state.worker.is_some()
    }

    pub(super) fn poll_private_transfer(&mut self, now: Instant) {
        let share = &self.recommendations.share;
        if !share.expanded && share.pending.is_none() {
            return;
        }
        let ok = self.sharing_allowed();
        self.recommendations.share.poll(&self.workspace, ok, now);
    }

    fn finish_memory_pick(&mut self, pick: Pick, generation: u64, path: Option<PathBuf>) {
        if !self.sharing_allowed() || !self.recommendations.share.accepts(generation) {
            return;
        }
        let share = &mut self.recommendations.share;
        share.picking = false;
        let Some(path) = path else { return };
        match pick {
            Pick::Folder => {
                // Always reconfirm the key for a new location.
                share.folder = Some(path);
                share.key = None;
                share.result = None;
            }
            Pick::Existing | Pick::New => {
                let task = if matches!(pick, Pick::New) {
                    Task::Create
                } else {
                    Task::Select
                };
                self.run_private_transfer(path, task);
            }
        }
    }

    fn pick_memory_file(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if !self.sharing_allowed() {
            return;
        }
        let share = &mut self.recommendations.share;
        if !share.expanded || !share.idle() {
            return;
        }
        share.changed();
        share.picking = true;
        let generation = share.generation;
        if matches!(pick, Pick::New) {
            let choice = cx.prompt_for_new_path(&profile::directory(), Some("VoidCast.vckey"));
            cx.spawn(async move |view, cx| {
                let file = choice.await.ok().and_then(Result::ok).flatten();
                let _ = view.update(cx, |this, cx| {
                    this.finish_memory_pick(pick, generation, file);
                    cx.notify();
                });
            })
            .detach();
        } else {
            let folder = matches!(pick, Pick::Folder);
            let prompt = if folder {
                self.tr(crate::msg::companion::CHOOSE_SYNC_FOLDER)
            } else {
                self.tr(crate::msg::companion::CHOOSE_VCKEY_FILE)
            };
            let choice = cx.prompt_for_paths(PathPromptOptions {
                directories: folder,
                files: !folder,
                multiple: false,
                prompt: Some(prompt.into()),
            });
            cx.spawn(async move |view, cx| {
                let path = choice
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|mut v| v.pop());
                let _ = view.update(cx, |this, cx| {
                    this.finish_memory_pick(pick, generation, path);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn run_private_transfer(&mut self, key: PathBuf, task: Task) {
        if !self.sharing_allowed() {
            return;
        }
        let state = &mut self.recommendations;
        let share = &mut state.share;
        if !share.expanded || !share.idle() {
            return;
        }
        let (Some(folder), Some(worker)) = (&share.folder, &state.worker) else {
            return;
        };
        let updating_key = !matches!(task, Task::Share(_));
        if updating_key {
            share.key = None;
        }
        share.result = None;
        let plan = Plan {
            task,
            folder: folder.clone(),
            key: key.clone(),
            profile: profile::directory(),
            protected: user_files::protected,
        };
        match Flight::start(plan, worker) {
            Err(e) => share.result = Some(Err(e)),
            Ok(run) => {
                share.pending = Some(Transfer {
                    run,
                    show: self.workspace.arena.project_generation,
                    media: stamp(&self.workspace).collect(),
                    key: updating_key.then_some(key),
                    expires: Instant::now() + Duration::from_secs(30),
                })
            }
        }
    }

    fn share_once(&mut self, generation: u64) {
        let panel = &self.recommendations.share;
        if !self.sharing_allowed() || !panel.idle() || panel.generation != generation {
            return;
        }
        let Some(key) = &panel.key else {
            return;
        };
        let files = self
            .workspace
            .clip_matrix
            .slots
            .iter()
            .filter(|s| {
                s.has_media
                    && s.offline_path.is_none()
                    && s.effect_clip.is_none()
                    && s.lyrics.is_none()
                    && s.audio_input.is_none()
            })
            .filter_map(|s| {
                let name = s.media_path.as_deref()?;
                Some((material_id(Some(name), None)?, PathBuf::from(name)))
            })
            .collect();
        self.run_private_transfer(key.clone(), Task::Share(files));
    }

    fn memory_notice(&self, report: Result<Report, Issue>) -> String {
        match report {
            Ok(Report::KeyReady) => self.tr(crate::msg::companion::KEY_READY_NOT_SYNCED_YET),
            Ok(Report::Merged {
                plays,
                marks,
                skipped,
            }) => {
                return crate::msg::companion::MERGED_PLAYS_MARKS_UNMATCHED!(self.prefs.english, marks = marks, plays = plays, skipped = skipped);
            }
            Err(Issue::Separate) => self.tr(crate::msg::companion::KEEP_SYNC_FOLDER_SEPARATE_FROM_KEYS),
            Err(Issue::Folder) => self.tr(crate::msg::companion::CHOOSE_WRITABLE_FOLDER_AVAILABLE_OFFLINE),
            Err(Issue::Key) => self.tr(crate::msg::companion::CHOOSE_LOCAL_VCKEY_FILE),
            Err(Issue::Existing) => self.tr(crate::msg::companion::EXISTING_DATA_CHOOSE_ITS_ORIGINAL_KEY),
            Err(Issue::Exists) => self.tr(crate::msg::companion::KEY_FILE_EXISTS_PICK_CHOOSE_ANOTHER),
            Err(Issue::Damaged | Issue::Mismatch) => self.tr(crate::msg::companion::WRONG_KEY_DAMAGED_DATA_NOTHING_OVERWRITTEN),
            Err(Issue::Changed) => self.tr(crate::msg::companion::FILE_CHANGED_WAIT_PROVIDER_RETRY),
            Err(Issue::Full) => self.tr(crate::msg::companion::OVER_256_PREFERENCES_REMOVE_SOME_MARKS),
            Err(Issue::NoData) => self.tr(crate::msg::companion::NO_MATCHING_HISTORY_SHOW),
            Err(Issue::Busy) => self.tr(crate::msg::companion::BUSY_TIMED_OUT_TRY_AGAIN),
            Err(Issue::Local) => self.tr(crate::msg::companion::COULD_NOT_SAVE_LOCALLY_CHECK_STORAGE),
            Err(Issue::Cancelled) => self.tr(crate::msg::companion::SYNC_STOPPED),
        }
        .to_owned()
    }

    pub(super) fn sharing_toggle(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        if !self.sharing_allowed() {
            return None;
        }
        let expanded = self.recommendations.share.expanded;
        let label = if expanded {
            self.tr(crate::msg::companion::CLOSE_SYNC)
        } else {
            self.tr(crate::msg::companion::ENCRYPTED_SYNC)
        };
        Some(
            self.keycap("assist-sync", label, expanded)
                .h(px(19.))
                .px(px(6.))
                .text_size(px(10.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.sharing_allowed() {
                        let panel = &mut this.recommendations.share;
                        if panel.expanded == expanded {
                            panel.changed();
                            panel.expanded = !expanded;
                            cx.notify();
                        }
                    }
                })),
        )
    }

    pub(super) fn sharing_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let panel = &self.recommendations.share;
        if !panel.expanded || !self.sharing_allowed() {
            return None;
        }
        let p = self.theme.palette;
        let small = |id: &'static str, caption: &'static str, pick: Pick| {
            self.keycap(id, caption, false)
                .h(px(21.))
                .px(px(6.))
                .text_size(px(10.))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_memory_file(pick, cx)))
        };
        let mut controls = v_flex()
            .w_full()
            .gap(px(4.))
            .p(px(6.))
            .rounded(px(4.))
            .bg(to_gpui_rgb(p.arena_well()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .child(self.tr(crate::msg::companion::USE_OWN_SYNCED_FOLDER_COPY_KEY));
        if !panel.idle() {
            let mut row = h_flex()
                .gap(px(6.))
                .items_center()
                .child(self.tr(crate::msg::shared::WORKING));
            if panel.pending.is_some() {
                row = row.child(
                    self.keycap("sync-stop", self.tr(crate::msg::shared::CANCEL), false)
                        .h(px(21.))
                        .text_size(px(10.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.recommendations.share.changed();
                            cx.notify();
                        })),
                );
            }
            return Some(controls.child(row));
        }
        let name = |path: &Path| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(to_gpui_rgb(p.arena_muted()))
                .child(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
        };
        let mut dir = h_flex().gap(px(6.)).items_center().w_full().child(small(
            "sync-folder",
            self.tr(crate::msg::companion::SYNC_FOLDER),
            Pick::Folder,
        ));
        if let Some(folder) = &panel.folder {
            dir = dir.child(name(folder));
        }
        controls = controls.child(dir);
        if panel.folder.is_some() {
            let mut key_row = h_flex().gap(px(5.)).items_center().w_full().child(small(
                "sync-load",
                self.tr(crate::msg::companion::OPEN_KEY),
                Pick::Existing,
            ));
            if let Some(key) = &panel.key {
                key_row = key_row.child(name(key));
            } else {
                key_row = key_row.child(small(
                    "sync-create",
                    self.tr(crate::msg::companion::NEW_KEY),
                    Pick::New,
                ));
            }
            controls = controls.child(key_row);
        }
        if panel.key.is_some() {
            let generation = panel.generation;
            controls = controls.child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .w_full()
                    .flex_wrap()
                    .child(
                        self.keycap("sync-now", self.tr(crate::msg::companion::SYNC_ONCE), true)
                            .h(px(22.))
                            .px(px(7.))
                            .text_size(px(10.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.share_once(generation);
                                cx.notify();
                            })),
                    )
                    .child(self.tr(crate::msg::companion::HISTORY_MARKS_ONLY)),
            );
        }
        if let Some(outcome) = panel.result {
            let color = if outcome.is_err() {
                p.arena_amber()
            } else {
                p.arena_teal_bright()
            };
            controls = controls.child(
                div()
                    .text_color(to_gpui_rgb(color))
                    .child(self.memory_notice(outcome)),
            );
        }
        Some(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forgotten_or_stale_picker_cannot_select_a_key_in_a_different_show() {
        let mut p = Panel {
            expanded: true,
            picking: true,
            generation: 12,
            folder: Some("test".into()),
            key: Some("test.vckey".into()),
            ..Default::default()
        };
        assert!(p.accepts(12));
        p.forget();
        assert!(!p.accepts(12));
        assert!(p.folder.is_none() && p.key.is_none());
        p.expanded = true;
        p.picking = true;
        assert!(!p.accepts(12));
        assert!(p.accepts(13));
    }
}
