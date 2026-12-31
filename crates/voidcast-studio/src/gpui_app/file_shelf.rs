//! Files: never walk a directory, query drive roots or open a decoder during paint.
//! Read only the current folder and lay out just the visible rows.
mod menu;
mod notices;
pub(super) use notices::Notice;
mod path_bar;

use super::*;
use crate::file_browser::{scan_until, FileEntry, QuickRoot};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Weak,
};

#[derive(Default)]
pub(super) struct Shelf {
    started: bool,
    roots_loading: bool,
    pub(super) roots: Vec<QuickRoot>,
    pub(super) samples: Option<PathBuf>,
    active: Option<Arc<AtomicBool>>,
    running: Vec<Weak<AtomicBool>>,
    names: Vec<String>,
    query: String,
    matches: Vec<usize>,
    revision: u64,
    scroll: gpui::UniformListScrollHandle,
}

type Listing = (Vec<FileEntry>, Vec<String>);

impl Shelf {
    pub(super) fn loading(&self) -> bool {
        self.active.is_some()
    }

    fn cancel(&mut self) {
        if let Some(flag) = self.active.take() {
            flag.store(true, Ordering::Release);
        }
    }

    fn begin(&mut self, browser: &mut LocalFileBrowser) -> Option<Arc<AtomicBool>> {
        // A slow removable disk may be stuck in the OS. Permit one new
        // request without permitting an unlimited backlog of blocked tasks.
        self.running.retain(|w| w.strong_count() != 0);
        if self.running.len() >= 2 {
            return None;
        }
        self.cancel();
        browser.invalidate_selection();
        self.revision = self.revision.wrapping_add(1);
        let flag = Arc::new(AtomicBool::new(false));
        self.running.push(Arc::downgrade(&flag));
        self.active = Some(flag.clone());
        Some(flag)
    }

    fn scan(dir: &Path, flag: &AtomicBool) -> Result<Listing, String> {
        let cancelled = || flag.load(Ordering::Acquire);
        if cancelled() || !crate::resolume::plain_path(dir) {
            return Err("not a plain folder".into());
        }
        let entries = scan_until(dir, cancelled)?;
        let names = entries.iter().map(|e| e.name.to_lowercase()).collect();
        Ok((entries, names))
    }

    fn finish(
        &mut self,
        browser: &mut LocalFileBrowser,
        flag: &Arc<AtomicBool>,
        dir: PathBuf,
        listing: Result<Listing, String>,
    ) -> bool {
        if !self.active.as_ref().is_some_and(|p| Arc::ptr_eq(p, flag)) {
            return false;
        }
        self.active = None;
        self.running
            .retain(|w| !w.ptr_eq(&Arc::downgrade(flag)) && w.strong_count() != 0);
        match listing {
            Ok((entries, names)) => {
                let _ = browser.apply_listing(dir, Ok(entries));
                self.names = names;
            }
            Err(error) => {
                let _ = browser.apply_listing(dir, Err(error));
                // A failed navigation retains the previous rows and their
                // index. A failed refresh invalidates both.
                if browser.entries().is_empty() {
                    self.names.clear();
                }
            }
        }
        self.index();
        true
    }

    fn index(&mut self) {
        self.scroll = gpui::UniformListScrollHandle::new();
        self.revision = self.revision.wrapping_add(1);
        self.matches.clear();
        let query = self.query.trim().to_lowercase();
        if !query.is_empty() {
            self.matches.extend(
                self.names
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| s.contains(&query).then_some(i)),
            );
        }
    }

    fn filter(&mut self, query: &str) -> bool {
        if self.query == query {
            return false;
        }
        self.query = query.to_owned();
        self.index();
        true
    }

    fn original(&self, row: usize) -> Option<usize> {
        if self.query.trim().is_empty() {
            (row < self.names.len()).then_some(row)
        } else {
            self.matches.get(row).copied()
        }
    }

    fn count(&self) -> usize {
        if self.query.trim().is_empty() {
            self.names.len()
        } else {
            self.matches.len()
        }
    }

    pub(super) fn search_visible(&self) -> bool {
        self.names.len() > 12 || !self.query.is_empty()
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl VoidCastStudioView {
    pub(super) fn files_ready(&mut self, cx: &mut Context<Self>) {
        if self.workspace.arena.browser_tab != ArenaBrowserTab::Files
            || self.workspace.mode != StudioMode::Authoring
        {
            return;
        }
        if !self.shelf.started {
            self.shelf.started = true;
            self.refresh_roots(cx);
            self.scan_folder(self.file_browser.current_dir().to_owned(), cx);
        }
        if self.shelf.filter(&self.file_search.read(cx).value()) {
            self.file_browser.invalidate_selection();
        }
    }

    pub(super) fn refresh_roots(&mut self, cx: &mut Context<Self>) {
        if self.shelf.roots_loading {
            return;
        }
        self.shelf.roots_loading = true;
        cx.spawn(async move |this, cx| {
            let (roots, samples) = cx
                .background_executor()
                .spawn(async {
                    let root = crate::workspace::samples_dir();
                    (
                        LocalFileBrowser::quick_roots(),
                        root.is_dir().then_some(root),
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.shelf.roots_loading = false;
                view.shelf.roots = roots;
                view.shelf.samples = samples;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_folder(&mut self, cx: &mut Context<Self>) {
        if self.shelf.loading() {
            self.shelf.cancel();
        } else {
            self.refresh_roots(cx);
            self.scan_folder(self.file_browser.current_dir().to_owned(), cx);
        }
        cx.notify();
    }

    pub(super) fn open_folder(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scan_folder(path, cx) {
            self.file_search
                .update(cx, |field, cx| field.set_value("", window, cx));
            self.focus_handle.focus(window);
        }
        cx.notify();
    }

    fn scan_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let Some(flag) = self.shelf.begin(&mut self.file_browser) else {
            self.flash(self.tr(crate::msg::clips::STILL_READING_FOLDERS_TRY_AGAIN_SHORTLY));
            return false;
        };
        cx.spawn(async move |this, cx| {
            let stop = flag.clone();
            let (dir, rows) = cx
                .background_executor()
                .spawn(async move {
                    let dir = std::path::absolute(&path).unwrap_or(path);
                    let rows = Shelf::scan(&dir, &stop);
                    (dir, rows)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.shelf.finish(&mut view.file_browser, &flag, dir, rows) {
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    pub(super) fn visible_files(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut list = v_flex()
            .w_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()));
        if self.shelf.loading() {
            return list.child(
                self.body_text(self.tr(crate::msg::clips::READING_FOLDER))
                    .p(px(6.)),
            );
        }
        if self.file_browser.last_error().is_some() {
            list = list.child(
                self.body_text(self.tr(crate::msg::clips::FOLDER_UNAVAILABLE_CHECK_PATH_ACCESS_THEN))
                .text_color(to_gpui_rgb(p.arena_amber())),
            );
        }
        let count = self.shelf.count();
        if count == 0 {
            if self.file_browser.last_error().is_none() {
                let msg = if self.file_browser.entries().is_empty() {
                    self.desk_copy().file_empty_hint
                } else {
                    self.tr(crate::msg::clips::NO_MATCHING_NAMES_FOLDER)
                };
                list = list.child(
                    self.body_text(msg)
                        .p(px(8.))
                        .text_size(crate::theme::ui_px(10.)),
                );
            }
            return list;
        }
        let revision = self.shelf.revision;
        // Allocate only the space remaining below the controls. Avoid two
        // wheels moving both the search field and the rows on the first tick.
        let min_rows = count.min(3);
        let scroll = &self.shelf.scroll;
        list.flex_1().min_h(px(min_rows as f32 * 23. + 2.)).child(
            div()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    gpui::uniform_list(
                        SharedString::from(format!("fb-files-{revision}")),
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|row| {
                                    let idx = this.shelf.original(row)?;
                                    let entry = this.file_browser.entries().get(idx)?;
                                    Some(this.file_row(idx, entry, revision, cx))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(scroll.clone())
                    .size_full(),
                )
                .child(gpui_component::scroll::Scrollbar::vertical(scroll)),
        )
    }

    fn file_row(
        &self,
        idx: usize,
        entry: &FileEntry,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;

        let is_dir = entry.kind == FileEntryKind::Dir;
        let icon = match entry.kind {
            FileEntryKind::Dir | FileEntryKind::Project => "icons/folder.svg",
            FileEntryKind::Lyrics => "icons/sparkles.svg",
            FileEntryKind::Image => "icons/image.svg",
            FileEntryKind::Video | FileEntryKind::Hap => "icons/film.svg",
        };
        let kind_col = match entry.kind {
            FileEntryKind::Dir => p.arena_muted(),
            FileEntryKind::Image | FileEntryKind::Project | FileEntryKind::Lyrics => {
                p.arena_teal_bright()
            }
            FileEntryKind::Video | FileEntryKind::Hap => p.arena_amber(),
        };
        let size_str: SharedString = if is_dir {
            "DIR".into()
        } else if entry.kind == FileEntryKind::Lyrics {
            "LRC".into()
        } else {
            format_bytes(entry.size_bytes).into()
        };
        let path = entry.path.clone();
        let media = matches!(
            entry.kind,
            FileEntryKind::Video | FileEntryKind::Image | FileEntryKind::Hap
        );
        let is_even = idx.is_multiple_of(2);
        let view = cx.weak_entity();
        h_flex()
            .id(SharedString::from(format!("fb-entry-{idx}")))
            .w_full()
            .h(px(23.0))
            .pl(px(9.0))
            .pr(px(15.0))
            .bg(to_gpui_rgb(if is_even {
                p.arena_well()
            } else {
                p.arena_panel()
            }))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .justify_between()
            .items_center()
            .cursor_pointer()
            .studio_menu(cx, move |menu, window, cx| {
                let Some(view) = view.upgrade() else {
                    return menu;
                };
                menu::popup(menu, window, cx, &view, idx, revision)
            })
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() > 1
                    || this.shelf.revision != revision
                    || this.shelf.loading()
                    || this.workspace.mode != StudioMode::Authoring
                    || this.workspace.arena.browser_tab != ArenaBrowserTab::Files
                    || this.midi_routing() != MidiRouting::Perform
                    || this.drawer.is_some()
                    || this.workspace.arena.show_shortcuts
                    || this
                        .file_browser
                        .entries()
                        .get(idx)
                        .is_none_or(|e| e.path != path)
                {
                    return;
                }
                this.focus_handle.focus(window);
                if is_dir {
                    this.open_folder(path.clone(), window, cx);
                } else if media {
                    this.open_browser_media(idx, path.clone(), cx);
                } else {
                    this.open_file(&path, cx);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(7.0))
                    .min_w_0()
                    .child(icon_svg(icon, px(11.0), kind_col))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(crate::theme::ui_px(11.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .truncate()
                            .child(entry.name.clone()),
                    ),
            )
            .child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::ui_px(9.0))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .flex_shrink_0()
                    .child(size_str),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn older_directory_result_never_replaces_a_newer_choice_or_a_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        fs::write(path.join("jump.mov"), [1u8; 2]).unwrap();
        let mut browser = LocalFileBrowser::unscanned(path.clone());
        let mut shelf = Shelf::default();
        let old = shelf.begin(&mut browser).unwrap();
        let newer = shelf.begin(&mut browser).unwrap();
        assert!(old.load(Ordering::Acquire));
        assert!(shelf.begin(&mut browser).is_none());
        assert!(!shelf.finish(&mut browser, &old, path.clone(), Ok((vec![], vec![]))));
        assert!(shelf.loading());
        assert!(shelf.finish(
            &mut browser,
            &newer,
            path.clone(),
            Shelf::scan(&path, &newer)
        ));
        assert_eq!(shelf.count(), 1);
        assert_eq!(browser.entries()[0].name, "jump.mov");
        let previous = browser.begin_file_check(0, &path.join("jump.mov")).unwrap();
        let discarded = shelf.begin(&mut browser).unwrap();
        assert!(!browser.finish_file_check(previous));
        shelf.cancel();
        assert!(discarded.load(Ordering::Acquire));
        assert!(!shelf.finish(&mut browser, &discarded, path.clone(), Err("late".into())));
        assert_eq!(shelf.count(), 1);
    }

    #[test]
    fn filtered_row_keeps_its_original_slot_and_error_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        fs::write(path.join("first.png"), [1u8; 2]).unwrap();
        fs::write(path.join("闪烁-Beat.mov"), [2u8; 2]).unwrap();
        let mut browser = LocalFileBrowser::unscanned(path.clone());
        let mut shelf = Shelf::default();
        let read = shelf.begin(&mut browser).unwrap();
        assert!(shelf.finish(&mut browser, &read, path.clone(), Shelf::scan(&path, &read)));
        assert!(shelf.filter("  闪烁-bEaT  "));
        let rev = shelf.revision;
        assert_eq!(shelf.count(), 1);
        assert_eq!(shelf.original(0), Some(1));
        assert_eq!(shelf.original(1), None);
        assert!(!shelf.filter("  闪烁-bEaT  "));
        assert_eq!(shelf.revision, rev);
        let nav = shelf.begin(&mut browser).unwrap();
        shelf.finish(&mut browser, &nav, path.join("missing"), Err("gone".into()));
        assert_eq!(shelf.original(0), Some(1));
        let refresh = shelf.begin(&mut browser).unwrap();
        shelf.finish(&mut browser, &refresh, path, Err("missing".into()));
        assert_eq!(shelf.count(), 0);
        assert!(browser.entries().is_empty());
    }

    #[test]
    fn index_is_reused_between_frames_of_a_large_folder() {
        let mut shelf = Shelf::default();
        shelf
            .names
            .extend((0..50_000).map(|i| format!("visual-{i:05}.mov")));
        assert_eq!(shelf.count(), 50_000);
        assert!(shelf.filter("visual-399"));
        assert_eq!(shelf.count(), 100);
        let rev = shelf.revision;
        for n in 0..1000 {
            assert!(!shelf.filter("visual-399"));
            assert_eq!(shelf.original(n % 100), Some(39900 + n % 100));
        }
        assert_eq!(shelf.revision, rev);
    }
}
