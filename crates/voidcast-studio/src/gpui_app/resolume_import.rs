//! Read-only Resolume migration. Filesystem and XML work stays off the UI thread.
use super::*;
use crate::resolume::{
    BatchPlan, Composition, Issue, MigrationReport, Selection, Source, TileIndex,
};
mod batch;
mod media;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use voidcast_native::media::LocalMediaPlayer;

#[derive(Default)]
pub(super) struct ImportPanel {
    project: Option<Composition>,
    root: Option<PathBuf>,
    selection: Selection,
    busy: bool,
    checking: Option<Arc<AtomicBool>>,
    checked: usize,
    jobs: usize,
    error: Option<String>,
    confirm: Option<show_guard::Confirmation<(Selection, usize)>>,
    batch_confirm: Option<show_guard::Confirmation<BatchPlan>>,
    serial: u64,
    batch: bool,
    start: usize,
    tiles: TileIndex,
    proxy_job: bool,
    proxy_folder: Option<PathBuf>,
    outcome: Option<String>,
    report: Option<Arc<MigrationReport>>,
    report_open: bool,
    report_generation: u64,
}

impl Drop for ImportPanel {
    fn drop(&mut self) {
        if let Some(cancel) = self.checking.take() {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl ImportPanel {
    fn reporting(&self, generation: u64) -> bool {
        self.report_open && self.report_generation == generation && self.report.is_some()
    }

    fn refresh_tiles(&mut self) {
        self.tiles = self
            .project
            .as_ref()
            .map(Composition::tiles)
            .unwrap_or_default();
    }

    fn plan(&self, ws: &StudioWorkspace) -> BatchPlan {
        BatchPlan::new(&self.tiles, ws, self.start, self.selection.apply_fx)
    }

    fn pages(&self, ws: &StudioWorkspace) -> Vec<Selection> {
        if self.batch {
            self.plan(ws).pages
        } else {
            vec![self.selection]
        }
    }

    pub(super) fn reset_confirmation(&mut self) {
        self.confirm = None;
        self.batch_confirm = None;
        self.serial = self.serial.wrapping_add(1);
        self.busy = false;
        if let Some(cancel) = self.checking.take() {
            cancel.store(true, Ordering::Release);
            self.refresh_tiles();
        }
    }

    fn confirmed(&self, count: usize) -> bool {
        self.confirm
            .as_ref()
            .is_some_and(|c| c.armed(&(self.selection, count)))
    }
}

pub(super) fn media_path_label(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.rsplit_once('/') {
        Some((parent, file)) => format!("{file}    ·    {parent}"),
        None => normalized,
    }
}

// Never allocate a deck or treat offline clips and empty FX racks as free.
// Prefer the visible page when it is unused, otherwise suggest an empty one.
fn suggested_target(ws: &StudioWorkspace) -> usize {
    let active = ws.arena.active_deck;
    std::iter::once(active)
        .chain(0..ws.deck_count())
        .find(|&deck| {
            let first = deck as u16 * DECK_COLUMNS;
            ws.arena.imported_names[deck].is_none()
                && (first..first + DECK_COLUMNS).all(|c| {
                    ws.arena.column_names[usize::from(c)].is_none()
                        && STAGE_LAYERS.iter().all(|&l| {
                            ws.clip_matrix.slot(l, c).is_some_and(|s| {
                                !s.active
                                    && !s.persistent
                                    && !s.has_media
                                    && !s.manual_only()
                                    && s.offline_path.is_none()
                                    && s.clip_effects.is_empty()
                            })
                        })
                })
        })
        .unwrap_or(active)
}

fn check_media(path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let mut player = LocalMediaPlayer::open_with_cancel(path, true, cancel)
        .map_err(|e| e.chars().take(350).collect::<String>())?;
    let Some((w, h, pixels)) = player.poll_latest_frame() else {
        return Err("No video frame".into());
    };
    if w == 0 || h == 0 || pixels.len() != w as usize * h as usize * 4 {
        return Err("Incomplete BGRA frame".into());
    }
    Ok(player.metadata().codec.clone())
}

impl VoidCastStudioView {
    pub(super) fn open_resolume(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.load_resolume(path, None, false, cx);
    }

    fn load_resolume(
        &mut self,
        path: PathBuf,
        root: Option<PathBuf>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        if self.resolume_import.busy {
            return;
        }
        let panel = &mut self.resolume_import;
        panel.reset_confirmation();
        panel.error = None;
        panel.outcome = None;
        panel.report_open = false;
        panel.report = None;
        panel.proxy_folder = None;
        panel.start = 0;
        let serial = panel.serial;
        let generation = self.workspace.arena.project_generation;
        panel.busy = true;
        if !refresh {
            panel.project = None;
            panel.root = None;
            panel.batch = false;
        }
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = Composition::open(&path, root.as_deref());
                    (result, root)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                let panel = &mut this.resolume_import;
                if panel.serial != serial {
                    return;
                }
                panel.busy = false;
                if this.workspace.arena.project_generation != generation
                    || this.drawer != Some(Drawer::Resolume)
                {
                    cx.notify();
                    return;
                }
                match result {
                    (Ok(project), root) => {
                        if !refresh
                            || panel.selection.target >= this.workspace.deck_count()
                            || project.page(panel.selection).is_err()
                        {
                            let target = suggested_target(&this.workspace);
                            panel.selection = Selection {
                                target,
                                deck: project.default_deck,
                                ..Selection::default()
                            };
                        }
                        panel.root = root;
                        panel.project = Some(project);
                        panel.refresh_tiles();
                    }
                    (Err(e), _) => panel.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prompt_resolume(&mut self, folder: bool, cx: &mut Context<Self>) {
        if self.resolume_import.busy {
            return;
        }
        self.resolume_import.reset_confirmation();
        let serial = self.resolume_import.serial;
        let generation = self.workspace.arena.project_generation;
        let prompt = if folder {
            self.tr(crate::msg::resolume_import::LOCATE_MEDIA_FOLDER)
        } else {
            self.tr(crate::msg::resolume_import::OPEN_RESOLUME_COMPOSITION)
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = view.update(cx, |this, cx| {
                if this.drawer != Some(Drawer::Resolume)
                    || this.resolume_import.serial != serial
                    || this.workspace.arena.project_generation != generation
                {
                    return;
                }
                if folder {
                    this.relink_resolume(path, cx);
                } else {
                    this.open_resolume(path, cx);
                }
            });
        })
        .detach();
    }

    fn import_problem(&self, issue: Issue) -> &'static str {
        match issue {
            Issue::NoSpace => self.tr(crate::msg::resolume_import::NO_SPACE),
            Issue::TrackRole => self.tr(crate::msg::resolume_import::INCOMPATIBLE_TRACK),
            Issue::Empty => self.tr(crate::msg::resolume_import::NO_LINKED_FILES_HERE_LOCATE_MEDIA),
            Issue::OnAir => self.tr(crate::msg::resolume_import::UNLOCK_AIR_BEFORE_IMPORTING),
            Issue::Take => self.tr(crate::msg::resolume_import::WAIT_TRANSITION_FINISH),
            Issue::Protected => self
                .tr(crate::msg::resolume_import::DESTINATION_CONTAINS_PLAYING_PINNED_CLIPS_CHOOSE),
            Issue::Live => self.tr(crate::msg::resolume_import::TEMPO_MIX_AFFECT_ALL_DECKS_STOP),
            Issue::Selection => self.tr(crate::msg::resolume_import::SELECT_PAGE_AGAIN),
            Issue::Confirm => self.tr(crate::msg::resolume_import::CLICK_AGAIN_REPLACE_DECK),
        }
    }

    fn stage_resolume(&mut self, cx: &mut Context<Self>) {
        if !self.show_action_allowed(true, cx) {
            return;
        }
        self.show_guard.observe(&self.workspace, true);
        let panel = &mut self.resolume_import;
        if panel.busy || panel.checking.is_some() || panel.error.is_some() {
            return;
        }
        let Some(project) = &panel.project else {
            return;
        };
        let Ok(page) = project.page(panel.selection) else {
            return;
        };
        let replacements = match page.replacements(&self.workspace) {
            Ok(n) => n,
            Err(issue) => {
                self.flash(self.import_problem(issue));
                cx.notify();
                return;
            }
        };
        if (replacements > 0
            || self.workspace.arena.imported_names[panel.selection.target].is_some()
            || self.show_guard.dirty()
            || self.show_panel.attached())
            && !show_guard::Confirmation::accept(
                &mut panel.confirm,
                (panel.selection, replacements),
                &self.workspace,
            )
        {
            cx.notify();
            return;
        }
        let Ok(report) = project.report(&[panel.selection]) else {
            return;
        };
        match page.apply(&mut self.workspace, true) {
            Ok(_) => self.finish_resolume(report),
            Err(issue) => self.flash(self.import_problem(issue)),
        }
        cx.notify();
    }

    fn import_option(
        &self,
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        next: Selection,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.keycap(id, title, next == self.resolume_import.selection)
            .on_click(cx.listener(move |this, _, _, cx| {
                let panel = &mut this.resolume_import;
                panel.confirm = None;
                panel.selection = next;
                cx.notify();
            }))
    }

    fn render_import_switch(
        &self,
        text: String,
        next: Option<Selection>,
        id: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        if let Some(next) = next {
            self.import_option(id.to_owned(), text, next, cx)
        } else {
            self.keycap(id.to_owned(), text, false)
                .opacity(0.4)
                .cursor_default()
        }
    }

    fn import_match(
        &self,
        deck: usize,
        index: u16,
        (col, row): (u16, u16),
        raw: &str,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> Div {
        let serial = self.resolume_import.serial;
        let expected = path.to_owned();
        self.shared_link_review(
            format!("avc-match-{deck}-{row}-{col}"),
            format!("D{}  L{}  C{}", index + 1, row + 1, col + 1),
            raw,
            path,
            move |this, cx| {
                let panel = &mut this.resolume_import;
                if serial != panel.serial || panel.busy || panel.checking.is_some() {
                    return;
                }
                let accepted = panel.project.as_mut()
                    .and_then(|project| project.decks.get_mut(deck))
                    .and_then(|deck| deck.clips.get_mut(&(col, row)))
                    .is_some_and(|clip| clip.source.accept_shared(&expected));
                if accepted {
                    panel.reset_confirmation();
                    panel.outcome = None;
                    panel.report = None;
                    panel.refresh_tiles();
                    cx.notify();
                }
            },
            cx,
        )
    }

    pub(super) fn render_resolume_import(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let panel = &self.resolume_import;
        let mut content = v_flex()
            .w_full()
            .p(px(20.))
            .gap(px(12.))
            .text_size(crate::theme::ui_px(13.));
        if panel.busy {
            return content.child(
                self.heading(self.tr(crate::msg::resolume_import::READING_PROJECT_CHECKING_MEDIA)),
            );
        }
        if panel.checking.is_some() {
            return content.child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(self.heading(format!(
                        "{}   {} / {}",
                        if panel.proxy_job {
                            self.tr(crate::msg::resolume_import::PROXY_PROGRESS)
                        } else if panel.batch {
                            self.tr(crate::msg::resolume_import::CHECK_BATCH)
                        } else {
                            self.tr(crate::msg::resolume_import::CHECKING_FIRST_FRAMES)
                        },
                        panel.checked,
                        panel.jobs
                    )))
                    .child(
                        self.keycap("avc-cancel", self.tr(crate::msg::shared::CANCEL), false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.resolume_import.reset_confirmation();
                                cx.notify();
                            })),
                    ),
            );
        }
        let mut tools = h_flex().gap(px(6.)).items_center().flex_wrap().child(
            self.keycap(
                "avc-open",
                self.tr(crate::msg::resolume_import::OPEN_COMPOSITION),
                panel.project.is_none(),
            )
            .on_click(cx.listener(|this, _, _, cx| this.prompt_resolume(false, cx))),
        );
        if panel.project.is_some() {
            tools = tools
                .child(
                    self.keycap(
                        "avc-folder",
                        self.tr(crate::msg::resolume_import::LOCATE_MEDIA),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.prompt_resolume(true, cx))),
                )
                .child(
                    self.keycap(
                        "avc-refresh",
                        self.tr(crate::msg::resolume_import::RELOAD),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(project) = &this.resolume_import.project {
                            this.load_resolume(
                                project.path.clone(),
                                this.resolume_import.root.clone(),
                                true,
                                cx,
                            );
                        }
                    })),
                );
        }
        content = content.child(
            tools
                .child(div().flex_1())
                .child(self.body_text("XML    .avc   .avc6   .avc7")),
        );
        if let Some(error) = &panel.error {
            return content
                .child(
                    self.heading(
                        self.tr(crate::msg::resolume_import::COULD_NOT_READ_PROJECT_FOLDER),
                    ),
                )
                .child(
                    self.body_text(error.clone())
                        .text_color(to_gpui_rgb(p.arena_amber())),
                );
        }
        let Some(project) = &panel.project else {
            return content
                .child(self.heading(
                    self.tr(crate::msg::resolume_import::BRING_CLIPS_FROM_RESOLUME_ARENA_AVENUE),
                ))
                .child(self.body_text(
                    self.tr(crate::msg::resolume_import::OPEN_FILE_INSPECT_ITS_DECKS_SOURCE),
                ))
                .child(self.heading(self.tr(crate::msg::resolume_import::MOVED_ANOTHER_COMPUTER)))
                .child(self.body_text(
                    self.tr(
                        crate::msg::resolume_import::COMPOSITIONS_STORE_PATHS_USE_MEDIA_MANAGER,
                    ),
                ))
                .child(self.body_text(
                    self.tr(
                        crate::msg::resolume_import::CHOOSE_MEDIA_FOLDER_HERE_AMBIGUOUS_MATCHES,
                    ),
                ));
        };
        content = content.child(self.migration_tabs(cx));
        if let Some(outcome) = &panel.outcome {
            content = content.child(
                self.body_text(outcome.clone())
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        if panel.reporting(self.workspace.arena.project_generation) {
            if let Some(report) = &panel.report {
                return content.child(self.migration_report(report, cx));
            }
        }
        let s = panel.selection;
        let Ok(page) = project.page(s) else {
            return content.child(self.body_text(self.import_problem(Issue::Selection)));
        };
        let deck = page.deck;
        let details = [
            project.version.clone(),
            project
                .size
                .map(|(w, h)| format!("{w} × {h}"))
                .unwrap_or_default(),
            project
                .bpm
                .map(|b| format!("{b:.2} BPM"))
                .unwrap_or_default(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("   ·   ");
        content = content.child(
            v_flex()
                .w_full()
                .gap(px(4.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(4.))
                .bg(to_gpui_rgb(p.arena_well()))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            self.heading(project.name.clone())
                                .truncate()
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(self.body_text(details)),
                )
                .child(
                    self.body_text(project.path.display().to_string())
                        .truncate(),
                )
                .when_some(panel.root.as_ref(), |el, root| {
                    el.child(self.body_text(format!("↳ {}", root.display())).truncate())
                }),
        );
        if panel.batch {
            return content.child(self.migration_batch(project, cx));
        }
        let deck_label = self.tr(crate::msg::shared::DECK);
        let mut deck_list = h_flex()
            .gap(px(5.))
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::resolume_import::SOURCE)));
        let offset = s
            .deck
            .saturating_sub(2)
            .min(project.decks.len().saturating_sub(5));
        for (i, d) in project.decks.iter().enumerate().skip(offset).take(5) {
            let text = d.name.chars().take(16).collect::<String>();
            let next = Selection {
                picture_mask: 0,
                deck: i,
                layer_page: 0,
                column_page: 0,
                ..s
            };
            deck_list = deck_list.child(
                self.keycap(
                    format!("avc-deck-{i}"),
                    format!("{:02}   {text}", d.index + 1),
                    s.deck == i,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.resolume_import.reset_confirmation();
                    this.resolume_import.selection = next;
                    cx.notify();
                })),
            );
        }
        if project.decks.len() > 5 {
            deck_list =
                deck_list.child(self.body_text(format!("{}/{}", s.deck + 1, project.decks.len())));
        }
        content = content.child(deck_list);
        let mut row = h_flex().gap(px(6.)).items_center().flex_wrap();
        for (key, start, end, stride) in [
            ("L", page.row, deck.layers, page.rows),
            ("C", page.col, deck.columns, DECK_COLUMNS),
        ] {
            let change = |n: u16| {
                if key == "L" {
                    Selection { layer_page: n, ..s }
                } else {
                    Selection {
                        column_page: n,
                        ..s
                    }
                }
            };
            let prev = (start / stride).checked_sub(1).map(change);
            let next = (start + stride < end).then(|| change(start / stride + 1));
            row = row
                .child(self.render_import_switch("‹".into(), prev, &format!("avc-prev-{key}"), cx))
                .child(
                    div()
                        .text_size(crate::theme::ui_px(12.))
                        .font_family(crate::theme::mono_family())
                        .child(format!(
                            "{key}{:02}–{:02} / {end}",
                            start + 1,
                            (start + stride).min(end)
                        )),
                )
                .child(self.render_import_switch("›".into(), next, &format!("avc-next-{key}"), cx));
        }
        if let Some(name) = self.workspace.deck_name(s.target) {
            row = row.child(
                self.body_text(format!("→  {deck_label} {} · {name}", s.target + 1))
                    .min_w_0()
                    .flex_1()
                    .truncate(),
            );
        }
        let mut targets = h_flex()
            .w_full()
            .gap(px(5.))
            .items_center()
            .flex_wrap()
            .child(self.heading(self.tr(crate::msg::resolume_import::TARGET)));
        for target in 0..self.workspace.deck_count() {
            targets = targets.child(self.import_option(
                format!("avc-target-{target}"),
                format!("{deck_label} {}", target + 1),
                Selection { target, ..s },
                cx,
            ));
        }
        let (ready, missing, skipped) = page.counts();
        let hidden = deck.clips.len() - (ready + missing + skipped);
        let status = format!(
            "{} {ready}    {} {missing}    {} {skipped}    {} {hidden}",
            self.tr(crate::msg::resolume_import::LINKED),
            self.tr(crate::msg::resolume_import::OFFLINE),
            self.tr(crate::msg::resolume_import::SKIPPED),
            self.tr(crate::msg::resolume_import::OTHER_PAGES)
        );
        let verified = page
            .clips()
            .filter(|(_, clip)| matches!(clip.check, Some(Ok(_))))
            .count();
        let linked = page
            .clips()
            .filter(|(_, clip)| clip.source.path().is_some())
            .count();
        let mut summary = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .child(self.heading(status))
            .child(div().flex_1());
        if linked > 0 {
            summary = summary
                .child(self.body_text(format!(
                    "{verified}/{linked} {}",
                    self.tr(crate::msg::resolume_import::VERIFIED)
                )))
                .child(
                    self.keycap(
                        "avc-check",
                        self.tr(crate::msg::resolume_import::TEST_DECODE),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.resolume_media(None, cx))),
                );
        }
        content = content
            .child(row)
            .child(targets)
            .child(summary)
            .child(self.migration_options(project, cx));
        let mut options = h_flex().gap(px(6.)).items_center().flex_wrap();
        if let Some(bpm) = project.bpm.filter(|v| (40.0..=240.).contains(v)) {
            options = options.child(
                self.keycap(
                    "avc-bpm",
                    format!("{}  {bpm:.2} BPM", self.tr(crate::msg::shared::APPLY)),
                    s.apply_bpm,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let panel = &mut this.resolume_import;
                    panel.confirm = None;
                    panel.selection.apply_bpm = !panel.selection.apply_bpm;
                    cx.notify();
                })),
            );
        }
        options = options
            .child(
                self.keycap(
                    "avc-layers",
                    self.tr(crate::msg::resolume_import::APPLY_BLEND_OPACITY),
                    s.apply_layers,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let panel = &mut this.resolume_import;
                    panel.confirm = None;
                    panel.selection.apply_layers = !panel.selection.apply_layers;
                    cx.notify();
                })),
            )
            .child(div().flex_1());
        let state = page.replacements(&self.workspace);
        if let Ok(count) = state {
            let confirming = panel.confirmed(count);
            let action = if confirming && count == 0 {
                format!(
                    "{}  {deck_label} {}",
                    self.tr(crate::msg::resolume_import::CONFIRM_IMPORT),
                    s.target + 1
                )
            } else if confirming {
                format!(
                    "{}  {deck_label} {}  ·  {count}",
                    self.tr(crate::msg::resolume_import::CONFIRM_REPLACE),
                    s.target + 1
                )
            } else {
                format!(
                    "{}  {}  →  {deck_label} {}",
                    self.tr(crate::msg::shared::IMPORT),
                    ready + missing,
                    s.target + 1
                )
            };
            let button = if confirming {
                flat_btn(
                    "avc-stage",
                    action,
                    p.arena_red(),
                    p.destructive_foreground,
                    p.arena_red(),
                )
                .h(px(28.))
                .px(px(10.))
                .rounded(px(7.))
                .text_size(crate::theme::compact_px(12.))
                .hover(move |el| el.border_color(to_gpui_rgb(p.destructive_foreground)))
            } else {
                self.keycap("avc-stage", action, true)
            };
            let receipt = (
                "avc-stage",
                s,
                count,
                confirming,
                self.workspace.arena.project_generation,
                panel.serial,
            );
            options = options.child(button.checked_press(receipt, cx, |this, receipt, _, cx| {
                if this.resolume_import.selection == receipt.1
                    && this.drawer == Some(Drawer::Resolume)
                    && this.resolume_import.serial == receipt.5
                    && !this.resolume_import.batch
                    && !this
                        .resolume_import
                        .reporting(this.workspace.arena.project_generation)
                    && this.resolume_import.confirmed(receipt.2) == receipt.3
                    && this.workspace.arena.project_generation == receipt.4
                {
                    this.stage_resolume(cx);
                }
            }));
        }
        content = content.child(options);
        if self.show_guard.dirty() || self.show_panel.attached() {
            let save_as = if cfg!(target_os = "macos") {
                "⇧⌘S"
            } else {
                "Ctrl+Shift+S"
            };
            let warning = crate::msg::resolume_import::IMPORT_REPLACES_DECK_DETACHES_SHOW_CLOSE!(
                self.locale == Locale::EnUs,
                save_as = save_as
            );
            content = content.child(
                self.body_text(warning)
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        let message = match state {
            Err(issue) => self.import_problem(issue).to_string(),
            Ok(0) if ready == 0 => self
                .tr(crate::msg::resolume_import::ONLY_OFFLINE_REFERENCES_HERE_RECONNECT_SHOW)
                .to_owned(),
            Ok(0) => self
                .tr(crate::msg::resolume_import::NO_AUTOPLAY_ONLY_TARGET_DECK_REPLACED)
                .to_owned(),
            Ok(n) => format!(
                "{} {n} {} · {}",
                self.tr(crate::msg::resolume_import::REPLACES),
                self.tr(crate::msg::resolume_import::SLOTS_INCLUDING_PRESETS),
                self.tr(crate::msg::resolume_import::REWRITES_DECK_MISSING_FILES_KEEP_OFFLINE),
            ),
        };
        content = content.child(self.body_text(message).when(state != Ok(0), |el| {
            el.text_color(to_gpui_rgb(p.arena_amber()))
        }));
        let layers = (page.row..(page.row + page.rows).min(deck.layers))
            .map(|r| {
                let Some(layer) = project.layers.get(&r) else {
                    return format!("L{}", r + 1);
                };
                let mode = layer.blend.map(|m| m.label()).unwrap_or("—");
                format!(
                    "{}  {mode}",
                    layer.name.chars().take(18).collect::<String>()
                )
            })
            .collect::<Vec<_>>()
            .join("    /    ");
        content = content
            .child(self.body_text(layers).truncate())
            .child(self.body_text(format!(
                "{} {} FX  ·  {} {}  ·  {} {}",
                self.tr(crate::msg::resolume_import::PROJECT_CONTAINS),
                project.effect_count,
                project.groups,
                self.tr(crate::msg::resolume_import::GROUPS),
                project.audio_tracks,
                self.tr(crate::msg::resolume_import::AUDIO_REFS)
            )))
            .child(self.body_text(
                self.tr(crate::msg::resolume_import::ONLY_VIDEO_IMAGES_ARE_LINKED_AUDIO),
            ));
        let mut rows = v_flex().w_full().gap(px(2.));
        for ((c, r), clip) in page.clips() {
            let (label, color) = match &clip.source {
                Source::Linked(_) => (
                    self.tr(crate::msg::resolume_import::LINKED),
                    p.arena_teal_bright(),
                ),
                Source::Relinked(_) => (
                    self.tr(crate::msg::resolume_import::RELINKED),
                    p.arena_teal_bright(),
                ),
                Source::Missing => (self.tr(crate::msg::shared::MISSING), p.arena_amber()),
                Source::Ambiguous | Source::Shared(_) => {
                    (self.tr(crate::msg::shared::AMBIGUOUS), p.arena_amber())
                }
                Source::Blocked => (self.tr(crate::msg::resolume_import::BLOCKED), p.arena_red()),
                Source::Unsupported => (
                    self.tr(crate::msg::resolume_import::UNSUPPORTED),
                    p.arena_muted(),
                ),
            };
            let (label, color) = match &clip.check {
                Some(Ok(codec)) => (codec.as_str(), p.arena_teal_bright()),
                Some(Err(_)) => (self.tr(crate::msg::resolume_import::FAILED), p.arena_red()),
                None => (label, color),
            };
            let (label, color) = if clip.proxy().is_some() {
                (
                    self.tr(crate::msg::resolume_import::PROXY_READY),
                    p.arena_teal_bright(),
                )
            } else {
                (label, color)
            };
            let source = clip
                .usable_path()
                .or_else(|| clip.source.path())
                .map(|v| v.display().to_string())
                .unwrap_or_else(|| clip.original.clone());
            rows = rows.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(
                        self.body_text(format!("L{:02}  C{:02}", r + 1, c + 1))
                            .font_family(crate::theme::mono_family())
                            .w(px(84.)),
                    )
                    .child(div().w(px(146.)).truncate().child(clip.name.clone()))
                    .child(
                        self.body_text(media_path_label(&source))
                            .truncate()
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .text_size(crate::theme::ui_px(12.))
                            .text_color(to_gpui_rgb(color))
                            .truncate()
                            .child(label.to_owned()),
                    ),
            );
            if let Source::Shared(path) = &clip.source {
                rows = rows.child(self.import_match(s.deck, deck.index, (c, r), &clip.original, path, cx));
            }
            if let Some(Err(message)) = &clip.proxy {
                rows = rows.child(
                    self.body_text(format!(
                        "{} · {message}",
                        self.tr(crate::msg::resolume_import::PROXY_FAILED)
                    ))
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .p(px(8.)),
                );
            }
            if let Some(Err(message)) = &clip.check {
                rows = rows.child(
                    self.body_text(message.clone())
                        .text_color(to_gpui_rgb(p.arena_amber()))
                        .p(px(8.)),
                );
            }
        }
        content.child(rows)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_prefers_an_unused_deck_and_honors_the_visible_page() {
        let mut ws = StudioWorkspace::new();
        assert_eq!(suggested_target(&ws), 1);
        for _ in 2..6 {
            ws.add_deck().unwrap();
        }
        ws.arena.imported_names[1] = Some("Saved".into());
        ws.clip_matrix.slot_mut(0, 20).unwrap().offline_path = Some("missing.mov".into());
        ws.clip_matrix.slot_mut(4, 39).unwrap().persistent = true;
        assert_eq!(suggested_target(&ws), 4);
        ws.select_deck(5);
        assert_eq!(suggested_target(&ws), 5);
        ws.clip_matrix.slot_mut(3, 54).unwrap().clip_effects =
            vec![crate::fx::new_slot(0).unwrap()];
        assert_eq!(suggested_target(&ws), 4);
        assert_eq!(ws.arena.active_deck, 5);
    }

    #[test]
    #[ignore = "requires an installed Example.avc and DXV-enabled FFmpeg"]
    fn installed_example_first_frames() {
        let path = std::env::var_os("VOIDCAST_RESOLUME_EXAMPLE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from("C:/Program Files/Resolume Arena/default/Example.avc")
            });
        let project = Composition::open(&path, None).unwrap();
        let files = project
            .decks
            .iter()
            .flat_map(|d| d.clips.values())
            .filter_map(|c| c.usable_path())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(files.len(), 32);
        let start = Instant::now();
        for file in files {
            let codec = check_media(file, &AtomicBool::new(false)).unwrap();
            assert!(codec.eq_ignore_ascii_case("dxv"), "{codec}");
        }
        eprintln!(
            "32 DXV first frames via LocalMediaPlayer in {:?}",
            start.elapsed()
        );
    }
}
