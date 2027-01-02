//! Local project library: inspect before replacing a desk, relink without
//! replacing it, snapshot and save on a background worker.
use super::project_bundle::verify;
use super::show_guard::Confirmation;
use super::*;
use crate::resolume::Source;
use crate::show_file::{self, LoadedShow, Reconnect};


#[derive(Default)]
pub(super) struct ShowPanel {
    pub(super) bundle: project_bundle::Panel,
    preview_check: Option<verify::State>,
    current_check: Option<verify::State>,
    current: Option<LoadedShow>,
    pending: Option<LoadedShow>,
    changes: Option<Reconnect>,
    busy: bool,
    status: Option<String>,
    confirm: Option<Confirmation<Action>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    Save,
}

// The shortcut opens a location picker for an untitled show. For an
// attached show it requests confirmation first; the first press is not a save.
#[derive(Clone, Copy)]
enum SaveHint {
    Untitled,
    Attached,
    Confirm,
    Relinked,
}

impl SaveHint {
    const fn text(self, mac: bool) -> (&'static str, &'static str) {
        match (self, mac) {
            (Self::Untitled, true) => crate::msg::projects::NOT_SAVED_YET_PRESS_S_CHOOSE,
            (Self::Untitled, false) => crate::msg::projects::NOT_SAVED_YET_PRESS_CTRL_S,
            (Self::Attached, true) => crate::msg::projects::UNSAVED_CHANGES_S_SAVE_REQUIRES_CONFIRMATION,
            (Self::Attached, false) => crate::msg::projects::UNSAVED_CHANGES_CTRL_S_SAVE_REQUIRES,
            (Self::Confirm, true) => crate::msg::projects::WITHIN_10_S_PRESS_S_AGAIN,
            (Self::Confirm, false) => crate::msg::projects::WITHIN_10_S_PRESS_CTRL_S,
            (Self::Relinked, true) => crate::msg::projects::MEDIA_RELINKED_PRESS_S_CONFIRM_SAVE,
            (Self::Relinked, false) => crate::msg::projects::MEDIA_RELINKED_PRESS_CTRL_S_CONFIRM,
        }
    }

    fn label(self, view: &VoidCastStudioView) -> &'static str {
        let (zh, en) = self.text(cfg!(target_os = "macos"));
        view.t(zh, en)
    }
}

impl ShowPanel {
    pub(super) fn inventory_mut(
        &mut self, pending: bool,
    ) -> Option<(&mut LoadedShow, &mut verify::State)> {
        if pending {
            self.pending.as_mut().zip(self.preview_check.as_mut())
        } else {
            self.current.as_mut().zip(self.current_check.as_mut())
        }
    }

    #[cfg(windows)]
    pub(super) fn source_hash(&self) -> Option<[u8; 32]> {
        self.current.as_ref().map(|show| show.source_hash)
    }

    pub(super) fn busy(&self) -> bool {
        self.busy
    }
    pub(super) fn recovery_title(&self) -> Option<&str> {
        self.current.as_ref()?.path.file_stem()?.to_str()
    }
    pub(super) fn previewing(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn attached(&self) -> bool {
        self.current.is_some()
    }
    fn format_version(&self) -> u16 {
        self.pending
            .as_ref()
            .or(self.current.as_ref())
            .map_or(show_file::CURRENT_VERSION, LoadedShow::version)
    }

    pub(super) fn reset_confirmation(&mut self) {
        self.confirm = None;
    }
    fn armed(&self, action: Action) -> bool {
        self.confirm.as_ref().is_some_and(|c| c.armed(&action))
    }
}

enum Outcome {
    Preview(LoadedShow, bool),
    Saved(LoadedShow, show_file::EditKey),
    Found(Reconnect),
}

impl VoidCastStudioView {
    fn show_job(
        &mut self,
        work: impl FnOnce() -> Result<Outcome, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.show_panel.busy {
            return;
        }
        self.show_panel.busy = true;
        self.show_panel.confirm = None;
        self.show_panel.status = None;
        self.show_panel.changes = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            let _ = view.update(cx, |this, cx| {
                this.show_panel.busy = false;
                match result {
                    Ok(Outcome::Preview(show, packed)) => {
                        this.show_panel.pending = Some(show);
                        this.show_panel.preview_check = packed.then(verify::State::default);
                        if packed {
                            this.start_inventory_check(true, cx);
                        }
                    }
                    Ok(Outcome::Saved(show, submitted)) => {
                        // Background I/O may finish several edits after the click.
                        this.show_guard.saved(submitted, &this.workspace);
                        if !this.show_guard.dirty() {
                            this.recovery.retire();
                        }
                        let message = if this.show_guard.dirty() {
                            this.tr(crate::msg::projects::SAVED_SUBMITTED_COPY_LATER_EDITS_ARE)
                        } else {
                            this.tr(crate::msg::projects::LAST_SAVE_COMPLETED_VERIFIED)
                        };
                        this.show_panel.status = Some(message.into());
                        this.flash(message);
                        this.show_panel.current_check = None;
                        this.show_panel.current = Some(show);
                    }
                    Ok(Outcome::Found(changes)) => {
                        this.show_panel.changes = Some(changes);
                    }
                    Err(e) => {
                        let message =
                            format!("{} · {e}", this.tr(crate::msg::projects::SHOW_OPERATION_FAILED));
                        this.show_panel.status = Some(message.clone());
                        this.flash(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_show_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.show_panel.busy {
            return;
        }
        self.show_panel.pending = None;
        self.show_panel.preview_check = None;
        self.show_job(
            move || verify::preview(&path, None, false).map(|(show, pack)| Outcome::Preview(show, pack)),
            cx,
        );
    }

    fn prompt_show(&mut self, folder: bool, cx: &mut Context<Self>) {
        if self.show_panel.busy {
            return;
        }
        self.show_panel.reset_confirmation();
        let prompt = if folder {
            self.tr(crate::msg::projects::CHOOSE_MEDIA_FOLDER)
        } else {
            self.tr(crate::msg::projects::OPEN_VOIDCAST_SHOW)
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        self.show_panel.busy = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = rx.await;
            let _ = view.update(cx, |this, cx| {
                this.show_panel.busy = false;
                cx.notify();
                let Ok(Ok(Some(paths))) = result else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                if !folder {
                    this.open_show_file(path, cx);
                } else if let Some(project) = &this.show_panel.pending {
                    let show = project.path.clone();
                    let packed = this.show_panel.preview_check.is_some();
                    this.show_job(
                        move || verify::preview(&show, Some(&path), packed)
                            .map(|(show, pack)| Outcome::Preview(show, pack)),
                        cx,
                    );
                } else {
                    let snapshot = this.workspace.clone();
                    this.show_job(
                        move || Reconnect::scan(&snapshot, &path).map(Outcome::Found),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn save_shortcut(
        &mut self,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.show_action_allowed(false, cx) {
            return;
        }
        if self.drawer != Some(Drawer::Shows) {
            self.show_drawer(Some(Drawer::Shows), window, cx);
        }
        if copy || self.show_panel.current.is_none() || self.show_panel.pending.is_some() {
            self.save_show_as(cx);
        } else {
            self.confirm_show(Action::Save, window, cx);
        }
    }

    fn save_snapshot(
        &mut self,
        path: PathBuf,
        previous: Option<LoadedShow>,
        cx: &mut Context<Self>,
    ) {
        if !self.show_action_allowed(false, cx) {
            return;
        }
        if user_files::protected(&path) {
            if previous.is_some() {
                self.save_show_as(cx);
            } else {
                self.flash(self.tr(crate::msg::projects::SAVE_PROJECT_OUTSIDE_APPLICATION_FOLDER));
                cx.notify();
            }
            return;
        }
        let snapshot = self.workspace.clone();
        self.show_job(
            move || {
                let submitted = show_file::edit_key(&snapshot)?;
                let saved = show_file::save(&snapshot, &path, previous.as_ref())?;
                Ok(Outcome::Saved(saved, submitted))
            },
            cx,
        );
    }

    pub(super) fn export_folder(&self) -> PathBuf {
        user_files::save_folder(self.show_panel.current.as_ref().map(|show| show.path.as_path()))
    }

    fn save_show_as(&mut self, cx: &mut Context<Self>) {
        if !self.show_action_allowed(false, cx) {
            return;
        }
        self.show_panel.reset_confirmation();
        let home = self.export_folder();
        let rx = cx.prompt_for_new_path(&home, Some("VoidCast.voidshow"));
        self.show_panel.busy = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = rx.await;
            let _ = view.update(cx, |this, cx| {
                this.show_panel.busy = false;
                cx.notify();
                let Ok(Ok(Some(mut path))) = result else {
                    return;
                };
                if path.extension().is_none() {
                    path.set_extension("voidshow");
                }
                this.save_snapshot(path, None, cx);
            });
        })
        .detach();
    }

    fn confirm_show(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_action_allowed(action == Action::Open, cx)
            || (action == Action::Open && !self.can_replace_phrase_desk(cx))
        {
            return;
        }
        if action == Action::Open && self.show_panel.preview_check.as_ref().is_some_and(|s| !s.ready()) {
            self.show_panel.reset_confirmation();
            self.flash(self.tr(crate::msg::bundle_verify::LOCK));
            cx.notify();
            return;
        }
        if action == Action::Save && self.show_panel.current_check.is_some() {
            self.flash(self.tr(crate::msg::bundle_verify::PROTECT));
            self.save_show_as(cx);
            return;
        }
        cx.notify();
        self.show_guard.observe(&self.workspace, true);
        if !Confirmation::accept(&mut self.show_panel.confirm, action, &self.workspace) {
            return;
        }
        match action {
            Action::Open => {
                let Some(show) = &self.show_panel.pending else {
                    return;
                };
                if let Err(e) = show.apply(&mut self.workspace, true) {
                    self.flash(e);
                    return;
                }
                let relinked = show
                    .files()
                    .any(|(_, _, _, source)| matches!(source, Source::Relinked(_)));
                if let Some(state) = &self.show_panel.preview_check {
                    state.preserve_offline(show, &mut self.workspace);
                }
                self.show_panel.current_check = self.show_panel.preview_check.take();
                self.show_panel.current = self.show_panel.pending.take();
                if relinked {
                    // The new links are not in the source file yet.
                    self.show_guard.detached();
                } else {
                    self.show_guard.loaded(&self.workspace);
                }
                self.show_panel.changes = None;
                self.reset_show_transients();
                self.show_panel.status = None;
                self.gpu.reset_media();
                self.last_media_error = None;
                self.show_drawer(None, window, cx);
                self.flash(if relinked {
                    SaveHint::Relinked.label(self)
                } else if self.pad_preview_only() {
                    self.tr(crate::msg::projects::SHOW_LOADED_TAP_PADS_PREVIEW_HEADERS)
                } else {
                    self.tr(crate::msg::projects::SHOW_LOADED_TRIGGER_PAD_COLUMN_START)
                });
            }
            Action::Save => {
                let Some(show) = self.show_panel.current.clone() else {
                    return;
                };
                self.save_snapshot(show.path.clone(), Some(show), cx);
            }
        }
    }

    fn apply_show_reconnect(&mut self, cx: &mut Context<Self>) {
        if !self.show_action_allowed(true, cx) {
            return;
        }
        let Some(changes) = self.show_panel.changes.take() else {
            return;
        };
        match changes.apply(&mut self.workspace) {
            Ok(()) => {
                for (l, c, _, _) in changes.changes() {
                    self.gpu.clear_slot_media(*l, *c);
                    self.gpu.queue_poster(&self.workspace, (*l, *c));
                }
                self.last_media_error = None;
                self.show_guard.observe(&self.workspace, true);
                self.show_panel.status = Some(
                    self.tr(crate::msg::projects::PATHS_UPDATED_SAVE_SHOW_KEEP_CHANGES)
                    .into(),
                );
            }
            Err(e) => self.show_panel.status = Some(e),
        }
        self.show_panel.reset_confirmation();
        cx.notify();
    }

    fn show_info(&self, show: &LoadedShow) -> Div {
        let p = self.theme.palette;
        let title = show
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        v_flex()
            .w_full()
            .gap(px(5.))
            .p(px(12.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(self.heading(title).truncate())
            .child(self.body_text(show.path.display().to_string()).truncate())
            .child(self.body_text(format!(
                "{:.2} BPM    ·    {} {}    ·    {} FX    ·    {} {}",
                show.bpm(),
                show.clip_count(),
                self.tr(crate::msg::projects::CLIPS),
                show.fx_count(),
                show.files().count(),
                self.tr(crate::msg::projects::FILE_REFS)
            )))
            .children((0..show.deck_count()).step_by(2).map(|start| {
                h_flex().w_full().gap(px(8.)).children(
                    (start..(start + 2).min(show.deck_count())).map(|i| {
                        let n = i + 1;
                        let name = show.name(i)
                            .map(|s| format!("{n:02}   {s}"))
                            .unwrap_or_else(|| format!("{} {n}", self.tr(crate::msg::shared::DECK)));
                        self.body_text(name).flex_1().min_w_0().truncate()
                    }),
                )
            }))
    }

    // Show both complete paths: a basename alone cannot disambiguate the
    // very files this review is meant to distinguish. No filesystem work.
    pub(super) fn shared_link_review(
        &self,
        id: String,
        coordinates: String,
        original: &str,
        candidate: &std::path::Path,
        accept: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        v_flex()
            .w_full()
            .gap(px(4.))
            .p(px(8.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(self.heading(coordinates))
                    .child(div().flex_1())
                    .child(
                        self.keycap(id, self.tr(crate::msg::projects::USE_FOR_SLOT), false)
                            .on_click(cx.listener(move |this, _, _, cx| accept(this, cx))),
                    ),
            )
            .child(
                self.body_text(self.tr(crate::msg::projects::REVIEW_SHARED_LINK))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            )
            .child(self.body_text(original.to_owned()))
            .child(self.body_text(format!("→  {}", candidate.display())))
    }

    pub(super) fn render_show_library(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let panel = &self.show_panel;
        let mut body = v_flex().w_full().p(px(20.)).gap(px(14.)).text_size(crate::theme::ui_px(13.));
        if panel.bundle.active() {
            body = body.child(self.render_project_bundle(cx));
        }
        if panel.busy {
            return body
                .child(self.heading(self.tr(crate::msg::projects::WORKING_LOCAL_FILES)));
        }
        let locked = self.workspace.mode != StudioMode::Authoring;
        let mut tools = h_flex().gap(px(6.)).flex_wrap().items_center().child(
            self.keycap("show-open", self.tr(crate::msg::projects::OPEN_SHOW), true)
                .on_click(cx.listener(|this, _, _, cx| this.prompt_show(false, cx))),
        );
        if !locked {
            tools = tools.child(
                self.keycap(
                    "show-copy",
                    self.tr(crate::msg::projects::SAVE_CURRENT_AS),
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.save_show_as(cx))),
            );
            if panel.current.is_some() && panel.pending.is_none() && panel.current_check.is_none() {
                let armed = panel.armed(Action::Save);
                tools = tools.child(
                    self.keycap(
                        "show-save",
                        if armed {
                            self.tr(crate::msg::projects::CONFIRM_OVERWRITE)
                        } else {
                            self.tr(crate::msg::shared::SAVE)
                        },
                        armed,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_show(Action::Save, window, cx)
                    })),
                );
            }
        }
        tools = tools.child(
            self.keycap("show-package-folder", self.tr(crate::msg::bundle_verify::OPEN_DIR), false)
                .on_click(cx.listener(|this, _, _, cx| this.choose_package_directory(cx))),
        );
        let save_version = show_file::write_version(&self.workspace);
        let version = if panel.current.is_none() && panel.pending.is_none() {
            save_version
        } else {
            panel.format_version()
        };
        body = body.child(
            tools
                .child(div().flex_1())
                .child(self.body_text(format!(".voidshow   ·   v{version}"))),
        );
        let adds_arrangement = panel.current.as_ref()
            .is_some_and(|show| show.adds_arrangement(&self.workspace));
        if !locked && panel.pending.is_none()
            && (adds_arrangement || (version < save_version && save_version > show_file::CURRENT_VERSION))
        {
            let warning = if adds_arrangement {
                crate::msg::projects::ARRANGEMENT_REQUIRES_V8
            } else {
                crate::msg::projects::CUSTOM_DECKS_LAYER_ORDER_REQUIRE_V8
            };
            body = body.child(self.body_text(self.tr(warning)).text_color(to_gpui_rgb(p.arena_amber())));
        }
        let confirm_save = !locked && panel.armed(Action::Save)
            && panel.current.is_some() && panel.pending.is_none()
            && !show_file::pending_fx(&self.workspace);
        if confirm_save {
            body = body.child(
                self.body_text(SaveHint::Confirm.label(self))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        } else if self.show_guard.dirty() {
            body = body.child(self.body_text(if locked {
                self.tr(crate::msg::projects::UNSAVED_CHANGES_RETURN_STUDIO_SAVE)
            } else if show_file::pending_fx(&self.workspace) {
                self.tr(crate::msg::projects::UNSAVED_PREVIEW_APPLY_CANCEL_PREVIEW_BEFORE)
            } else if panel.pending.is_some() {
                self.tr(crate::msg::projects::LOADING_DISCARDS_UNSAVED_CHANGES_SAVE_COPY)
            } else if panel.current.is_some() {
                SaveHint::Attached.label(self)
            } else {
                SaveHint::Untitled.label(self)
            }).text_color(to_gpui_rgb(p.arena_amber())));
        }
        if self.recovery.enabled && panel.pending.is_none() {
            body = body.child(self.render_recovery(cx));
        }
        if let Some(message) = &panel.status {
            body = body.child(
                self.body_text(message.clone())
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if locked {
            body = body.child(self.heading(self.tr(crate::msg::projects::AIR_LOCKED_INSPECTION_ONLY)));
        }
        if let Some(show) = &panel.pending {
            let missing = show.missing();
            let mut actions = h_flex().items_center().gap(px(6.)).child(
                self.keycap("show-dismiss", self.tr(crate::msg::projects::DISCARD_PREVIEW), false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_panel.pending = None;
                        this.show_panel.preview_check = None;
                        this.show_panel.reset_confirmation();
                        this.show_panel.status = None;
                        cx.notify();
                    })),
            );
            if missing > 0 {
                actions = actions.child(
                    self.keycap("show-folder", self.tr(crate::msg::projects::LOCATE_MEDIA), false)
                        .on_click(cx.listener(|this, _, _, cx| this.prompt_show(true, cx))),
                );
            }
            if let Some(state) = &panel.preview_check {
                body = body.child(self.render_inventory(true, state, cx));
            }
            if !locked && !self.workspace.arena.take_active
                && panel.preview_check.as_ref().is_none_or(verify::State::ready)
            {
                let label = if panel.armed(Action::Open) {
                    if self.show_guard.dirty() {
                        self.tr(crate::msg::projects::DISCARD_EDITS_LOAD)
                    } else {
                        self.tr(crate::msg::projects::CONFIRM_REPLACE_STOP)
                    }
                } else {
                    self.tr(crate::msg::projects::LOAD_SHOW)
                };
                actions = actions.child(div().flex_1()).child(
                    self.keycap("show-apply", label, true).on_click(cx.listener(
                        |this, _, window, cx| this.confirm_show(Action::Open, window, cx),
                    )),
                );
            }
            body=body.child(self.heading(self.tr(crate::msg::projects::PREVIEW)))
                .child(self.show_info(show))
                .child(self.body_text(self.tr(crate::msg::projects::LOADING_STOPS_PROGRAM_REPLACES_ALL_DECKS)))
                .child(actions);
            if missing > 0 {
                body = body.child(self.heading(format!(
                    "{missing} {}",
                    self.tr(crate::msg::projects::OFFLINE_REFERENCES_WILL_RETAIN_THEIR_SLOTS)
                )));
            }
            for (row, col, raw, source) in show.files() {
                if let Source::Shared(path) = source {
                    let expected = path.clone();
                    let old = raw.to_owned();
                    body = body.child(self.shared_link_review(
                        format!("preview-match-{row}-{col}"),
                        format!("D{}  L{}  C{}", col / 10 + 1, row + 1, col % 10 + 1),
                        raw,
                        path,
                        move |this, cx| {
                            let panel = &mut this.show_panel;
                            if !panel.busy && panel.pending.as_mut().is_some_and(|show| {
                                show.accept_shared(row, col, &old, &expected)
                            }) {
                                panel.reset_confirmation();
                                cx.notify();
                            }
                        },
                        cx,
                    ));
                    continue;
                }
                let (state, color) = match source {
                    Source::Linked(_) => (self.tr(crate::msg::projects::LINKED), p.arena_teal_bright()),
                    Source::Relinked(_) => (self.tr(crate::msg::projects::RELINKED), p.arena_teal_bright()),
                    Source::Ambiguous => (self.tr(crate::msg::shared::AMBIGUOUS), p.arena_amber()),
                    _ => (self.tr(crate::msg::shared::OFFLINE), p.arena_amber()),
                };
                let path = source
                    .path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| raw.to_owned());
                body = body.child(
                    h_flex()
                        .gap(px(7.))
                        .items_center()
                        .child(
                            self.body_text(format!(
                                "D{}  L{}  C{:02}",
                                col / 10 + 1,
                                row + 1,
                                col % 10 + 1
                            ))
                            .font_family(crate::theme::mono_family()),
                        )
                        .child(
                            self.body_text(super::resolume_import::media_path_label(&path))
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(self.body_text(state).text_color(to_gpui_rgb(color))),
                );
            }
            return body;
        }
        body = body.child(self.heading(self.tr(crate::msg::projects::CURRENT_WORKSPACE)));
        if let Some(show) = &panel.current {
            body = body
                .child(self.body_text(self.tr(crate::msg::projects::SAVED_VERSION)))
                .child(self.show_info(show));
        } else {
            body = body.child(self.body_text(self.tr(crate::msg::projects::UNSAVED_CHOOSE_SAVE_CURRENT_AS_CREATE)));
        }
        if let Some(state) = &panel.current_check {
            body = body.child(self.render_inventory(false, state, cx));
        }
        if !locked && !panel.bundle.active() {
            body = body.child(self.render_project_bundle(cx));
        }
        let mut clips = 0;
        let mut offline = 0;
        let mut files = 0;
        for slot in &self.workspace.clip_matrix.slots {
            if slot.column < self.workspace.stage_columns() && STAGE_LAYERS.contains(&slot.layer) {
                clips += usize::from(slot.has_media);
                offline += usize::from(slot.offline_path.is_some());
                files += usize::from(slot.media_path.is_some());
            }
        }
        body=body.child(self.heading(format!("{:.2} BPM    ·    {clips} {}    ·    {files} {}    ·    {offline} {}",
            self.workspace.arena.bpm,self.tr(crate::msg::projects::CLIPS),self.tr(crate::msg::projects::FILE_REFS_SHOW_LIBRARY),self.tr(crate::msg::projects::OFFLINE))))
            .child(self.body_text(self.tr(crate::msg::projects::SHOWS_KEEP_ALL_DECK_NAMES_COLORS)))
            .child(self.body_text(self.tr(crate::msg::projects::MEDIA_STAYS_DISK_FILES_UNDER_SHOW)));
        if !locked && files + offline > 0 {
            body=body.child(self.heading(self.tr(crate::msg::projects::RELINK_CURRENT_WORKSPACE)))
              .child(self.body_text(self.tr(crate::msg::projects::CHOOSE_FOLDER_REVIEW_REPLACEMENTS_ONLY_BROKEN)))
              .child(self.keycap("show-scan",self.tr(crate::msg::projects::LOCATE_MEDIA_FOLDER),false)
                  .on_click(cx.listener(|this,_,_,cx|this.prompt_show(true,cx))));
            if let Some(changes) = &panel.changes {
                let count = changes.changes().len();
                body = body.child(self.body_text(format!(
                    "{count} {}   ·   {} {}",
                    self.tr(crate::msg::projects::PATHS_FOUND),
                    changes.unresolved,
                    self.tr(crate::msg::projects::UNRESOLVED)
                )));
                if count > 0 {
                    body = body.child(
                        self.keycap(
                            "show-relink",
                            self.tr(crate::msg::projects::APPLY_NEW_PATHS),
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.apply_show_reconnect(cx))),
                    );
                }
                for (layer, col, raw, path) in changes.held() {
                    let (layer, col) = (*layer, *col);
                    let Some(row) = STAGE_LAYERS.iter().position(|l| *l == layer) else {
                        continue;
                    };
                    let expected = path.clone();
                    let old = raw.clone();
                    body = body.child(self.shared_link_review(
                        format!("workspace-match-{layer}-{col}"),
                        format!("D{}  L{}  C{}", col / 10 + 1, row + 1, col % 10 + 1),
                        raw,
                        path,
                        move |this, cx| {
                            let panel = &mut this.show_panel;
                            if !panel.busy && panel.changes.as_mut().is_some_and(|review| {
                                review.accept_shared(layer, col, &old, &expected)
                            }) {
                                panel.reset_confirmation();
                                cx.notify();
                            }
                        },
                        cx,
                    ));
                }
                for (_, _, old, new) in changes.changes() {
                    body = body.child(
                        v_flex()
                            .p(px(8.))
                            .gap(px(4.))
                            .bg(to_gpui_rgb(p.arena_well()))
                            .child(self.body_text(old.clone()))
                            .child(
                                self.body_text(format!("→  {}", new.display()))
                                    .text_color(to_gpui_rgb(p.arena_teal_bright())),
                            ),
                    );
                }
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_hints_use_native_chords_and_distinguish_confirmation_from_completion() {
        for (mac, save, copy) in [(true, "⌘S", "⇧⌘S"), (false, "Ctrl+S", "Ctrl+Shift+S")] {
            for hint in [SaveHint::Untitled, SaveHint::Attached, SaveHint::Relinked, SaveHint::Confirm] {
                let (zh, en) = hint.text(mac);
                for text in [zh, en] {
                    assert!(text.contains(save));
                    assert_eq!(text.contains(copy), matches!(hint, SaveHint::Attached));
                    assert_eq!(text.contains("10"), matches!(hint, SaveHint::Confirm));
                    assert_eq!(text.contains("Ctrl"), !mac);
                }
            }
        }
    }

    #[test]
    fn show_file_header_tracks_the_preview_then_the_saved_version() {
        let mut panel = ShowPanel::default();
        assert_eq!(panel.format_version(), show_file::CURRENT_VERSION);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.voidshow");
        let ws = crate::workspace::StudioWorkspace::new();
        panel.current = Some(show_file::save(&ws, &path, None).unwrap());

        let mut legacy: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(panel.format_version(), show_file::CURRENT_VERSION);
        legacy["version"] = 3.into();
        for track in legacy.pointer_mut("/track_layout/tracks").unwrap().as_array_mut().unwrap() {
            track.as_object_mut().unwrap().remove("role");
        }
        legacy.as_object_mut().unwrap().remove("clip_controls");
        legacy.as_object_mut().unwrap().remove("clip_effects");
        let preview = dir.path().join("preview.voidshow");
        std::fs::write(&preview, serde_json::to_vec(&legacy).unwrap()).unwrap();
        panel.pending = Some(LoadedShow::open(&preview, None).unwrap());
        assert_eq!(panel.format_version(), 3);
        panel.current = panel.pending.take();
        assert_eq!(panel.format_version(), 3);
        panel.current = Some(show_file::save(&ws, &preview, panel.current.as_ref()).unwrap());
        assert_eq!(panel.format_version(), show_file::CURRENT_VERSION);
    }
}
