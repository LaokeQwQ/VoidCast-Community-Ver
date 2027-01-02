//! One review and one commit for a group of up to six sparse pages.
use super::*;
use crate::msg::resolume_import as m;

impl ImportPanel {
    fn switch_migration_tab(&mut self, batch: bool, report: bool, ws: &StudioWorkspace) {
        self.reset_confirmation();
        self.outcome = None;
        let generation = ws.arena.project_generation;
        if !report {
            self.batch = batch;
        } else if !self.reporting(generation)
            || !self.report.as_ref().is_some_and(|r| r.committed)
        {
            // A receipt is current only while still viewing it. The next draft
            // can change the page, files, proxies and FX without changing shows.
            let pages = self.pages(ws);
            self.report = self
                .project
                .as_ref()
                .and_then(|p| p.report(&pages).ok())
                .map(Arc::new);
            self.report_generation = generation;
        }
        self.report_open = report;
    }
}

impl VoidCastStudioView {
    pub(super) fn finish_resolume(&mut self, mut report: MigrationReport) {
        self.workspace.arena.project_generation = crate::workspace::next_project_generation();
        for page in &report.pages {
            let start = (page.target_deck - 1) as u16 * DECK_COLUMNS;
            for layer in STAGE_LAYERS {
                for col in start..start + DECK_COLUMNS {
                    self.gpu.clear_slot_media(layer, col);
                    self.gpu.queue_poster(&self.workspace, (layer, col));
                }
            }
        }
        // Save As only. Neither a linked .voidshow nor the source composition
        // is the destination of the newly assembled workspace.
        self.show_panel = Default::default();
        self.show_guard.detached();
        self.reset_show_transients();
        let panel = &mut self.resolume_import;
        panel.reset_confirmation();
        panel.outcome = None;
        panel.report_generation = self.workspace.arena.project_generation;
        report.committed = true;
        panel.report = Some(Arc::new(report));
        panel.report_open = true;
    }

    fn stage_batch(&mut self, plan: &BatchPlan, cx: &mut Context<Self>) {
        if !self.show_action_allowed(true, cx) {
            return;
        }
        self.show_guard.observe(&self.workspace, true);
        let panel = &mut self.resolume_import;
        if !panel.batch
            || panel.reporting(self.workspace.arena.project_generation)
            || panel.busy
            || panel.checking.is_some()
            || panel.error.is_some()
            || panel.plan(&self.workspace) != *plan
            || plan.pages.is_empty()
        {
            return;
        }
        let Some(project) = &panel.project else {
            return;
        };
        if !show_guard::Confirmation::accept(
            &mut panel.batch_confirm,
            plan.clone(),
            &self.workspace,
        ) {
            cx.notify();
            return;
        }
        match plan.apply(project, &mut self.workspace) {
            Ok(report) => {
                let next = plan.start + plan.pages.len();
                if next < plan.total {
                    panel.start = next;
                }
                self.finish_resolume(report)
            }
            Err(issue) => self.resolume_import.outcome = Some(self.import_problem(issue).into()),
        }
        cx.notify();
    }

    pub(super) fn migration_tabs(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.resolume_import;
        let mut tabs = h_flex().gap(px(6.)).flex_wrap().items_center();
        for (id, title, batch, report) in [
            ("avc-single", m::SINGLE_PAGE, false, false),
            ("avc-multi", m::BATCH, true, false),
            ("avc-report", m::REPORT, false, true),
        ] {
            let active = panel.reporting(self.workspace.arena.project_generation) == report
                && (report || panel.batch == batch);
            tabs = tabs.child(
                self.keycap(id, self.tr(title), active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.resolume_import
                            .switch_migration_tab(batch, report, &this.workspace);
                        cx.notify();
                    })),
            );
        }
        tabs
    }

    pub(super) fn migration_options(&self, project: &Composition, cx: &mut Context<Self>) -> Div {
        let panel = &self.resolume_import;
        let mut bar = h_flex().flex_wrap().items_center().gap(px(6.));
        if project.effect_count > 0 {
            bar = bar.child(
                self.keycap(
                    "avc-map-fx",
                    self.tr(m::APPROX_FX),
                    panel.selection.apply_fx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let panel = &mut this.resolume_import;
                    panel.reset_confirmation();
                    panel.selection.apply_fx = !panel.selection.apply_fx;
                    cx.notify();
                })),
            );
        }
        let pages = panel.pages(&self.workspace);
        let mut can_proxy = false;
        let mut proxies = 0;
        for page in pages.into_iter().filter_map(|s| project.page(s).ok()) {
            for (_, clip) in page.clips() {
                if clip.proxy().is_some() {
                    proxies += 1;
                } else if clip.source.path().is_some_and(super::media::video) {
                    can_proxy = true;
                }
            }
        }
        if can_proxy {
            bar = bar.child(
                self.keycap("avc-proxies", self.tr(m::MAKE_PROXIES), false)
                    .on_click(cx.listener(|this, _, _, cx| this.prompt_resolume_output(false, cx))),
            );
        }
        if proxies > 0 {
            bar = bar.child(
                self.keycap(
                    "avc-originals",
                    format!("{} · {proxies}", self.tr(m::USE_ORIGINALS)),
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let panel = &mut this.resolume_import;
                    panel.reset_confirmation();
                    let pages = panel.pages(&this.workspace);
                    if let Some(project) = panel.project.as_mut() {
                        for selection in pages {
                            let Ok(page) = project.page(selection) else {
                                continue;
                            };
                            let slots: Vec<_> = page.clips().map(|(key, _)| key).collect();
                            for key in slots {
                                if let Some(clip) =
                                    project.decks[selection.deck].clips.get_mut(&key)
                                {
                                    clip.proxy = None;
                                }
                            }
                        }
                    }
                    panel.refresh_tiles();
                    panel.outcome = None;
                    cx.notify();
                })),
            );
        }
        let mut options = v_flex().gap(px(4.)).w_full().child(bar);
        if can_proxy || proxies > 0 {
            options = options.child(self.body_text(self.tr(m::PROXY_NOTE)));
        }
        if let Some(folder) = &panel.proxy_folder {
            options = options.child(self.body_text(folder.display().to_string()).truncate());
        }
        if panel.selection.apply_fx && project.effect_count > 0 {
            options = options.child(self.body_text(self.tr(m::FX_NOTE)));
        }
        options
    }

    pub(super) fn migration_batch(&self, project: &Composition, cx: &mut Context<Self>) -> Div {
        let panel = &self.resolume_import;
        let plan = panel.plan(&self.workspace);
        let p = self.theme.palette;
        let end = plan.start + plan.pages.len();
        let mut content = v_flex()
            .w_full()
            .gap(px(8.))
            .child(self.body_text(self.tr(m::BATCH_NOTE)))
            .child(self.body_text(self.tr(m::RELINK_NOTE)));
        if plan.rows == 0 {
            return content.child(self.body_text(self.import_problem(Issue::TrackRole)));
        }
        if plan.total == 0 {
            return content.child(self.body_text(self.import_problem(Issue::Empty)));
        }
        if plan.available == 0 {
            return content.child(
                self.body_text(self.import_problem(Issue::NoSpace))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        let mut bar = h_flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(self.heading(format!(
                "{} {}–{} / {}  ·  {} {}",
                self.tr(m::BATCH_PAGES),
                plan.start + 1,
                end,
                plan.total,
                self.tr(m::OTHER_PAGES),
                plan.total - plan.pages.len()
            )));
        let at = plan.index_of(&panel.tiles, panel.selection);
        for (id, title, start) in [
            ("avc-first", self.tr(m::FIRST_PAGE), Some(0)),
            (
                "avc-at",
                self.tr(m::FROM_SOURCE),
                (at < plan.total).then_some(at),
            ),
            ("avc-back", "‹", plan.start.checked_sub(1)),
            (
                "avc-forward",
                "›",
                (plan.start + 1 < plan.total).then_some(plan.start + 1),
            ),
            (
                "avc-next-batch",
                self.tr(m::NEXT_BATCH),
                (end < plan.total).then_some(end),
            ),
        ] {
            if let Some(start) = start.filter(|&start| start != plan.start) {
                bar = bar.child(self.keycap(id, title, false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let panel = &mut this.resolume_import;
                        panel.reset_confirmation();
                        panel.start = start;
                        panel.outcome = None;
                        cx.notify();
                    },
                )));
            }
        }
        content = content.child(bar);
        let mut rows = v_flex().gap(px(2.)).w_full();
        let deck_label = self.tr(crate::msg::shared::DECK);
        let mut imported = 0;
        let mut linked = 0;
        for &s in &plan.pages {
            let Ok(page) = project.page(s) else {
                return content.child(self.body_text(self.import_problem(Issue::Selection)));
            };
            let (ready, missing, skipped) = page.counts();
            imported += ready + missing;
            linked += page
                .clips()
                .filter(|(_, c)| c.source.path().is_some() && c.proxy().is_none())
                .count();
            let range = format!(
                "D{}  L{}–{}  C{}–{}",
                page.deck.index + 1,
                page.row + 1,
                (page.row + page.rows).min(page.deck.layers),
                page.col + 1,
                (page.col + DECK_COLUMNS).min(page.deck.columns)
            );
            let target = format!(
                "→  {deck_label} {}{}",
                s.target + 1,
                if s.target >= self.workspace.deck_count() {
                    " +"
                } else {
                    ""
                }
            );
            let status = format!(
                "{} {ready}   {} {missing}   {} {skipped}",
                self.tr(m::LINKED),
                self.tr(m::OFFLINE),
                self.tr(m::SKIPPED)
            );
            rows = rows.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(
                        self.keycap(format!("avc-batch-{}", s.target), range, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let panel = &mut this.resolume_import;
                                panel.reset_confirmation();
                                panel.batch = false;
                                panel.selection = Selection {
                                    target: if s.target < this.workspace.deck_count() {
                                        s.target
                                    } else {
                                        suggested_target(&this.workspace)
                                    },
                                    ..s
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(page.deck.name.clone()),
                    )
                    .child(self.body_text(status))
                    .child(self.heading(target)),
            );
            for (coordinate, clip) in page.clips() {
                if let Source::Shared(path) = &clip.source {
                    rows = rows.child(self.import_match(
                        s.deck,
                        page.deck.index,
                        coordinate,
                        &clip.original,
                        path,
                        cx,
                    ));
                }
            }
        }
        content = content
            .child(rows)
            .child(self.migration_options(project, cx));
        let confirmed = panel
            .batch_confirm
            .as_ref()
            .is_some_and(|confirm| confirm.armed(&plan));
        let mut actions = h_flex().items_center().flex_wrap().gap(px(6.));
        if linked > 0 {
            actions = actions.child(
                self.keycap("avc-check-batch", self.tr(m::CHECK_BATCH), false)
                    .on_click(cx.listener(|this, _, _, cx| this.resolume_media(None, cx))),
            );
        }
        let text = format!(
            "{} · {imported} / {deck_label} {}",
            self.tr(if confirmed {
                m::CONFIRM_IMPORT
            } else {
                m::BATCH
            }),
            plan.pages.len()
        );
        let receipt = (
            "avc-import-batch",
            plan,
            confirmed,
            panel.serial,
            self.workspace.arena.project_generation,
        );
        actions = actions.child(div().flex_1()).child(
            self.keycap("avc-import-batch", text, true).checked_press(
                receipt,
                cx,
                |this, receipt, _, cx| {
                    let panel = &this.resolume_import;
                    if this.drawer == Some(Drawer::Resolume)
                        && panel.serial == receipt.3
                        && this.workspace.arena.project_generation == receipt.4
                        && panel
                            .batch_confirm
                            .as_ref()
                            .is_some_and(|c| c.armed(&receipt.1))
                            == receipt.2
                    {
                        this.stage_batch(&receipt.1, cx);
                    }
                },
            ),
        );
        content
            .child(actions)
            .child(
                self.body_text(self.tr(m::BATCH_CONFIRM))
                    .text_color(to_gpui_rgb(p.arena_amber())),
            )
            .child(self.body_text(self.tr(m::ONLY_VIDEO_IMAGES_ARE_LINKED_AUDIO)))
    }

    pub(super) fn migration_report(&self, report: &MigrationReport, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let deck_label = self.tr(crate::msg::shared::DECK);
        let mut card = v_flex()
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(4.))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                self.heading(format!(
                    "{}  ·  {}  ·  {deck_label} {}",
                    self.tr(m::REPORT),
                    report.composition,
                    report.pages.len()
                ))
                .truncate(),
            )
            .child(
                self.body_text(self.tr(if report.committed {
                    m::NOT_SAVED
                } else {
                    crate::msg::projects::PREVIEW
                }))
                .text_color(to_gpui_rgb(p.arena_amber())),
            )
            .child(self.heading(self.tr(if report.committed {
                m::KEPT
            } else {
                crate::msg::shared::PREVIEW
            })))
            .child(self.body_text(format!(
                "{} {}   ·   {} {}   ·   {} {}   ·   {} {}   ·   {} {}",
                self.tr(if report.committed {
                    m::READY
                } else {
                    m::LINKED
                }),
                report.linked,
                self.tr(m::VERIFIED),
                report.verified,
                self.tr(m::RELINKED),
                report.relinked,
                self.tr(m::OFFLINE_2),
                report.offline,
                self.tr(m::SKIPPED),
                report.skipped
            )));
        for page in &report.pages {
            card = card.child(
                self.body_text(format!(
                    "D{}  ·  {}    L{}  C{}   →   {deck_label} {}    L{}",
                    page.source_deck,
                    page.source_name.chars().take(24).collect::<String>(),
                    page.layer_start,
                    page.column_start,
                    page.target_deck,
                    page.target_layers
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                ))
                .truncate(),
            );
            if let Some((local, absolute)) = report_columns(page.occupied_columns()) {
                card = card.child(
                    self.body_text(format!(
                        "D{}  C{local}    ·    {} {absolute}",
                        page.target_deck,
                        self.tr(m::GLOBAL_COLUMNS),
                    ))
                    .text_size(crate::theme::ui_px(12.)),
                );
            }
        }
        card = card
            .child(self.heading(self.tr(m::APPROXIMATED)))
            .child(self.body_text(format!(
                "FX {}   ·   {} {}   ·   {} {}   ·   {} {}",
                report.fx_instances,
                self.tr(m::WET_LANES),
                report.animated_instances,
                self.tr(m::PROXY_READY),
                report.proxies,
                self.tr(m::OMITTED_FX),
                report.omitted_instances
            )));
        if !report.fx_examples.is_empty() {
            let pairs = report
                .fx_examples
                .iter()
                .map(|(name, n)| format!("{name} × {n}"))
                .collect::<Vec<_>>()
                .join("    ·    ");
            card = card
                .child(self.body_text(pairs))
                .child(self.body_text(self.tr(m::FX_NOTE)));
        }
        if report.proxies > 0 {
            card = card.child(self.body_text(self.tr(m::PROXY_NOTE)));
        }
        card = card
            .child(self.heading(self.tr(m::REVIEW_SOURCE)))
            .child(self.body_text(format!(
                "{} {}   ·   {} {}   ·   {} {}   ·   {} {}   ·   {} {}",
                self.tr(m::OTHER_PAGES),
                report.other_tiles,
                self.tr(m::UNSUPPORTED),
                report.source_unsupported,
                self.tr(m::BLOCKED),
                report.source_blocked,
                self.tr(crate::msg::shared::AMBIGUOUS),
                report.source_ambiguous,
                self.tr(m::FAILED),
                report.source_decode_failures
            )))
            .child(self.body_text(format!(
                "{} {} / {}   ·   {} {}   ·   {} {}   ·   {} {}",
                self.tr(m::UNKNOWN_FX),
                report.source_unmapped_fx,
                report.source_fx,
                self.tr(m::ANIMATION_COUNT),
                report.source_animations,
                report.source_groups,
                self.tr(m::GROUPS),
                report.source_audio,
                self.tr(m::AUDIO_REFS)
            )));
        if !report.unknown_fx_examples.is_empty() {
            card = card.child(self.body_text(report.unknown_fx_examples.join(" · ")));
        }
        card = card.child(self.body_text(format!(
            "{} {} · {} {}",
            self.tr(crate::msg::shared::MISSING),
            report.source_unavailable,
            self.tr(m::SOURCE),
            report.source_decks
        )));
        for issue in report.source_issues.iter().take(6) {
            let label = match issue.reason {
                "ambiguous" => crate::msg::shared::AMBIGUOUS,
                "missing" => crate::msg::shared::MISSING,
                "blocked" => m::BLOCKED,
                "unsupported" => m::UNSUPPORTED,
                _ => m::FAILED,
            };
            card = card.child(
                self.body_text(format!(
                    "D{} L{} C{}   ·   {}   ·   {}   ·   {}",
                    issue.deck,
                    issue.layer,
                    issue.column,
                    self.tr(label),
                    issue.name,
                    issue.source_name
                ))
                .truncate(),
            );
        }
        card.child(self.body_text(self.tr(m::REBUILD_NOTE))).child(
            h_flex()
                .gap(px(6.))
                .flex_wrap()
                .items_center()
                .child(
                    self.keycap("avc-export", self.tr(m::EXPORT_REPORT), false)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.prompt_resolume_output(true, cx)),
                        ),
                )
                .child(
                    self.keycap(
                        "avc-shows",
                        self.tr(crate::msg::desk::SHOW_FILES_CONSOLE),
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_drawer(Some(Drawer::Shows), window, cx)
                    })),
                )
                .child(
                    self.keycap("avc-review", self.tr(m::BACK_TO_DECK), true)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_drawer(None, window, cx)),
                        ),
                ),
        )
    }
}

// Report JSON remains one-based and absolute. Human readers also need the
// column numbers printed on this deck. Preserve holes, e.g. C1,3 vs C1–3.
fn report_columns(columns: impl Iterator<Item = u16>) -> Option<(String, String)> {
    let mut values = columns.collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    values.first()?;
    let list = |offset: u16| {
        let mut spans = Vec::new();
        let mut remaining = values.as_slice();
        while let Some((&first, rest)) = remaining.split_first() {
            remaining = rest;
            let mut last = first;
            while remaining.first() == Some(&(last + 1)) {
                last += 1;
                remaining = &remaining[1..];
            }
            spans.push(if first == last {
                (first - offset).to_string()
            } else {
                format!("{}–{}", first - offset, last - offset)
            });
        }
        spans.join(",")
    };
    Some((list((values[0] - 1) / DECK_COLUMNS * DECK_COLUMNS), list(0)))
}

#[cfg(test)]
mod report_tests {
    use super::*;

    #[test]
    fn report_tab_keeps_the_open_receipt_but_exports_the_next_draft() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("case.avc");
        std::fs::write(&file, include_str!("../../resolume/fixtures/multi-deck.xml")).unwrap();
        let ws = StudioWorkspace::new();
        let mut panel = ImportPanel::default();
        panel.project = Some(Composition::open(&file, None).unwrap());
        panel.refresh_tiles();
        let mut receipt = panel.project.as_ref().unwrap().report(&[Selection::default()]).unwrap();
        receipt.committed = true;
        let receipt = Arc::new(receipt);
        panel.report = Some(receipt.clone());
        panel.report_open = true;
        panel.report_generation = ws.arena.project_generation;
        panel.switch_migration_tab(false, true, &ws);
        assert!(Arc::ptr_eq(&receipt, panel.report.as_ref().unwrap()));

        panel.switch_migration_tab(false, false, &ws);
        panel.selection.deck = 1;
        panel.selection.target = 1;
        panel.switch_migration_tab(false, true, &ws);
        let draft = panel.report.as_deref().unwrap();
        let json = serde_json::to_value(draft).unwrap();
        assert_eq!(json["committed"], false);
        assert_eq!(json["pages"][0]["source_deck"], 2);
        assert_eq!(json["pages"][0]["target_deck"], 2);
        assert_eq!(draft.offline, 1);
        assert_eq!(draft.skipped, 1);
        assert_eq!(draft.pages[0].slots.len(), 2);
        assert_eq!(
            report_columns(draft.pages[0].occupied_columns()),
            Some(("1".into(), "11".into()))
        );

        panel.switch_migration_tab(false, false, &ws);
        panel.selection.deck = 2; // Wire only: skips do not occupy a destination.
        panel.switch_migration_tab(false, true, &ws);
        let draft = panel.report.as_deref().unwrap();
        assert_eq!(report_columns(draft.pages[0].occupied_columns()), None);
        assert_eq!(draft.other_tiles, 4);

        panel.switch_migration_tab(true, false, &ws);
        let planned = panel.plan(&ws);
        panel.switch_migration_tab(false, true, &ws);
        let draft = panel.report.as_deref().unwrap();
        assert!(!draft.committed);
        assert_eq!(draft.pages.len(), planned.pages.len());
        assert_eq!(draft.other_tiles, planned.total - planned.pages.len());
    }

    #[test]
    fn report_shows_local_and_global_sparse_columns() {
        assert_eq!(
            report_columns([60].into_iter()),
            Some(("10".into(), "60".into()))
        );
        assert_eq!(
            report_columns([60, 53, 51, 53, 59].into_iter()),
            Some(("1,3,9–10".into(), "51,53,59–60".into())),
        );
        assert_eq!(report_columns(std::iter::empty()), None);
    }
}
