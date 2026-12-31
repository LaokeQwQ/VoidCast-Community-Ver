//! Keep the destination readable even when the file dock shrinks between frames.
use super::*;
use gpui_component::tooltip::Tooltip;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Prefer complete trailing components, then the end of one unusually long
// folder name. Never split a grapheme or reinterpret the label as a path.
fn compact(path: &str, budget: usize) -> String {
    let mut used = 0;
    let mut tail = path.len();
    let mut component = None;
    for (offset, glyph) in path.grapheme_indices(true).rev() {
        used += glyph.width();
        if used > budget {
            return format!("…{}", &path[component.unwrap_or(tail)..]);
        }
        if used + 2 <= budget {
            tail = offset;
            if matches!(glyph, "/" | "\\") && offset + 1 != path.len() {
                component = Some(offset);
            }
        }
    }
    path.to_owned()
}

// A Windows path often has no spaces. Insert display-only breaks for the
// hover view so even a long folder name stays inside the operator window.
fn wrapped(path: &str, width: usize) -> String {
    let mut text = String::with_capacity(path.len());
    let mut used = 0;
    for glyph in path.graphemes(true) {
        let n = glyph.width();
        if used > 0 && used + n > width {
            text.push('\n');
            used = 0;
        }
        text.push_str(glyph);
        used += n;
    }
    text
}

// Never offer a network share, a relative path or a drive-relative parent
// that the existing local-only file browser would not accept.
fn can_go_up(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    path.is_absolute()
        && path.parent().is_some()
        && !bytes.starts_with(b"\\\\")
        && !bytes.starts_with(b"//")
}

// Budget actual localized names plus flat_btn padding, border and gap.
// A second row of drive letters costs a whole file row on a laptop.
fn shortcuts_fit<'a>(width: f32, em: f32, labels: impl Iterator<Item = &'a str>) -> bool {
    let required = labels.fold(18., |sum, label| {
        sum + 15. + (label.width() as f32 * em * 0.68).ceil()
    });
    width >= required
}

#[derive(Clone, Copy)]
struct PathState {
    enabled: bool,
    parents: bool,
    tooltip: bool,
}

impl PathState {
    fn new(path: &Path, editable: bool, loading: bool, menu_open: bool) -> Self {
        let enabled = editable && !loading;
        Self {
            enabled,
            parents: enabled && can_go_up(path),
            tooltip: !menu_open,
        }
    }
}

impl VoidCastStudioView {
    fn place_name<'a>(&self, name: &'a str) -> &'a str {
        match name {
            "Videos" | "Movies" => self.tr(crate::msg::clips::VIDEOS),
            "Desktop" => self.tr(crate::msg::clips::DESKTOP),
            "Workspace" => self.tr(crate::msg::clips::WORKSPACE),
            "Project Assets" => self.tr(crate::msg::clips::ASSETS),
            _ => name,
        }
    }

    fn path_state(&self) -> PathState {
        PathState::new(
            self.file_browser.current_dir(),
            self.context_editable(),
            self.shelf.loading(),
            self.command_surface.is_some(),
        )
    }

    fn unavailable_folder_button(
        &self,
        id: &'static str,
        label: &'static str,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        flat_btn(id, label, p.arena_well(), p.arena_dim(), p.arena_seam())
            .cursor_default()
            .opacity(0.58)
    }

    pub(in crate::gpui_app) fn add_folder_shortcuts(
        &self,
        mut bar: Div,
        compact: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let shelf = &self.shelf;
        bar = bar.flex_nowrap();
        if shelf.loading() {
            return bar.child(
                self.unavailable_folder_button("fb-loading", self.tr(crate::msg::clips::LOADING))
                    .opacity(1.)
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .text_size(crate::theme::ui_px(10.))
                    .h(px(19.)),
            );
        }
        if shelf.samples.is_none() && shelf.roots.is_empty() {
            return bar;
        }
        if !self.context_editable() {
            return bar.child(
                self.unavailable_folder_button("fb-places", self.tr(crate::msg::clips::PLACES))
                    .h(px(19.)),
            );
        }
        let owner = cx.weak_entity();
        let revision = shelf.revision;
        let project = self.workspace.arena.project_generation;
        let labels = [
            self.tr(crate::msg::clips::IMPORT_MEDIA),
            self.tr(crate::msg::clips::IMPORT_FOLDER),
        ];
        let labels = shelf
            .roots
            .iter()
            .take(7)
            .map(|r| self.place_name(&r.label))
            .chain(labels)
            .chain(shelf.samples.as_ref().map(|_| self.desk_copy().file_samples_btn));
        if compact || !shortcuts_fit(width, f32::from(crate::theme::ui_px(10.)), labels) {
            return bar.child(
                flat_btn(
                    "fb-places",
                    self.tr(crate::msg::clips::PLACES_PATH_BAR_2),
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(19.))
                .text_size(crate::theme::ui_px(10.))
                .studio_choice(cx, move |menu, _, cx| {
                    let Some(entity) = owner.upgrade() else {
                        return menu;
                    };
                    let desk = entity.read(cx);
                    if !desk.path_menu_current(revision, project) {
                        return menu;
                    }
                    let shelf = &desk.shelf;
                    let places = shelf
                        .samples
                        .iter()
                        .map(|path| (desk.desk_copy().file_samples_btn.to_owned(), path))
                        .chain(
                            shelf
                                .roots
                                .iter()
                                .take(7)
                                .map(|r| (desk.place_name(&r.label).to_owned(), &r.path)),
                        );
                    let mut menu = context_ui::panel(menu, p, desk.tr(crate::msg::clips::PLACES_PATH_BAR), "");
                    for (label, path) in places {
                        let target = path.clone();
                        let weak = entity.downgrade();
                        let current = desk.file_browser.current_dir() == path;
                        let hint = if current {
                            desk.tr(crate::msg::shared::CURRENT)
                        } else {
                            ""
                        };
                        menu = menu.item(
                            context_ui::action(p, "icons/folder.svg", label, hint)
                                .disabled(current)
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |desk, cx| {
                                        if !current
                                            && desk.path_menu_current(revision, project)
                                            && (desk.shelf.samples.as_ref() == Some(&target)
                                                || desk
                                                    .shelf
                                                    .roots
                                                    .iter()
                                                    .any(|r| r.path == target))
                                        {
                                            desk.open_folder(target.clone(), window, cx);
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                }),
            );
        }

        if let Some(samples) = shelf.samples.clone() {
            bar = bar.child(
                flat_btn(
                    "fb-root-samples",
                    self.desk_copy().file_samples_btn,
                    p.arena_teal(),
                    p.arena_active_clip_text(),
                    p.arena_seam(),
                )
                .h(px(19.))
                .text_size(crate::theme::ui_px(10.))
                .on_click(cx.listener(move |desk, _, window, cx| {
                    if desk.path_menu_current(revision, project)
                        && desk.shelf.samples.as_ref() == Some(&samples)
                    {
                        desk.open_folder(samples.clone(), window, cx);
                    }
                })),
            );
        }
        for (i, rt) in shelf.roots.iter().take(7).enumerate() {
            let path = rt.path.clone();
            bar = bar.child(
                flat_btn(
                    format!("fb-root-{i}"),
                    self.place_name(&rt.label).to_owned(),
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(19.))
                .text_size(crate::theme::ui_px(10.))
                .on_click(cx.listener(move |desk, _, window, cx| {
                    if desk.path_menu_current(revision, project)
                        && desk
                            .shelf
                            .roots
                            .get(i)
                            .is_some_and(|root| root.path == path)
                    {
                        desk.open_folder(path.clone(), window, cx);
                    }
                })),
            );
        }
        bar
    }

    pub(in crate::gpui_app) fn folder_nav_bar(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let strings = self.desk_copy();
        let state = self.path_state();
        let revision = self.shelf.revision;
        let project = self.workspace.arena.project_generation;
        let loading = self.shelf.loading();
        let up = if state.parents {
            flat_btn(
                "fb-up",
                strings.file_up_btn,
                p.arena_control(),
                p.arena_text(),
                p.arena_seam(),
            )
            .on_click(cx.listener(move |desk, _, window, cx| {
                if desk.path_menu_current(revision, project) && desk.path_state().parents {
                    if let Some(parent) = desk
                        .file_browser
                        .current_dir()
                        .parent()
                        .map(Path::to_path_buf)
                    {
                        desk.open_folder(parent, window, cx);
                    }
                }
            }))
        } else {
            self.unavailable_folder_button("fb-up", strings.file_up_btn)
        };
        let label = if loading {
            self.tr(crate::msg::shared::CANCEL)
        } else {
            strings.file_refresh_btn
        };
        let refresh = if state.enabled || loading {
            let ink = if loading {
                p.arena_amber()
            } else {
                p.arena_text()
            };
            flat_btn("fb-refresh", label, p.arena_control(), ink, p.arena_seam()).on_click(
                cx.listener(move |desk, _, _, cx| {
                    // A completed scan between mouse down/up must not turn
                    // Cancel into a fresh scan (or cancel a later request).
                    if desk.workspace.arena.browser_tab == ArenaBrowserTab::Files
                        && desk.workspace.arena.project_generation == project
                        && desk.shelf.revision == revision
                        && desk.shelf.loading() == loading
                        && (loading || desk.context_editable())
                    {
                        desk.refresh_folder(cx);
                    }
                }),
            )
        } else {
            self.unavailable_folder_button("fb-refresh", label)
        };
        h_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(3.))
            .items_center()
            .child(up.h(px(21.)))
            .child(refresh.h(px(21.)))
            .child(self.folder_path_bar(state, cx))
    }

    fn folder_path_bar(&self, state: PathState, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;
        let dir = self.file_browser.current_dir();
        let full = SharedString::from(dir.to_string_lossy().into_owned());
        let shown = full.clone();
        let parents = state.parents;
        let hint = self.tr(crate::msg::clips::RIGHT_CLICK_CHOOSE_PARENT_FOLDER);
        let owner = cx.weak_entity();
        let revision = self.shelf.revision;
        let project = self.workspace.arena.project_generation;
        let em = crate::theme::ui_px(11.);
        div()
            .id("fb-current-folder")
            .flex_1()
            .min_w_0()
            .h(px(21.))
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(7.))
            .overflow_hidden()
            // GPUI retains a visible tooltip until pointer movement unless
            // the builder is removed from this element on the next frame.
            .when(state.tooltip, |bar| {
                bar.tooltip(move |window, cx| {
                    let width = (f32::from(window.viewport_size().width) - 64.).clamp(120., 500.);
                    let text = wrapped(&full, (width / 8.) as usize);
                    Tooltip::element(move |_, _| {
                        v_flex()
                            .max_w(px(width))
                            .child(
                                div()
                                    .font_family(crate::theme::mono_family())
                                    .text_size(px(12.))
                                    .child(text.clone()),
                            )
                            .when(parents, |row| {
                                row.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(to_gpui_rgb(p.arena_muted()))
                                        .child(hint),
                                )
                            })
                    })
                    .build(window, cx)
                })
            })
            .when(parents, |bar| {
                bar.studio_menu(cx, move |menu, _, cx| {
                    let Some(view) = owner.upgrade() else {
                        return menu;
                    };
                    let desk = view.read(cx);
                    if !desk.path_menu_current(revision, project) {
                        return menu;
                    }
                    let current = desk.file_browser.current_dir();
                    let mut menu =
                        context_ui::panel(menu, p, desk.tr(crate::msg::clips::PARENT_FOLDERS), "");
                    for (i, ancestor) in current.ancestors().skip(1).take(7).enumerate() {
                        let target = ancestor.to_owned();
                        let name = compact(&ancestor.to_string_lossy(), 22);
                        let level = crate::msg::clips::UP!(desk.prefs.english, i + 1);
                        let weak = view.downgrade();
                        menu = menu.item(
                            context_ui::action(p, "icons/folder.svg", name, level).on_click(
                                move |_, window, cx| {
                                    let _ = weak.update(cx, |v, cx| {
                                        if v.path_menu_current(revision, project)
                                            && v.file_browser.current_dir().ancestors().nth(i + 1)
                                                == Some(target.as_path())
                                        {
                                            v.open_folder(target.clone(), window, cx);
                                        }
                                    });
                                },
                            ),
                        );
                    }
                    menu
                })
            })
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        // The dock is resizable independently of the main window.
                        let budget = (f32::from(bounds.size.width) / (f32::from(em) * 0.61)).floor()
                            as usize;
                        let mut label = h_flex()
                            .size_full()
                            .items_center()
                            .overflow_hidden()
                            .font_family(crate::theme::mono_family())
                            .text_size(em)
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .whitespace_nowrap()
                            .child(compact(&shown, budget))
                            .into_any_element();
                        label.prepaint_as_root(
                            bounds.origin,
                            bounds.size.map(gpui::AvailableSpace::Definite),
                            window,
                            cx,
                        );
                        label
                    },
                    |_, mut label, window, cx| label.paint(window, cx),
                )
                .size_full(),
            )
    }

    fn path_menu_current(&self, revision: u64, project: u64) -> bool {
        self.context_editable()
            && self.workspace.arena.browser_tab == ArenaBrowserTab::Files
            && self.workspace.arena.project_generation == project
            && self.shelf.revision == revision
            && !self.shelf.loading()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_menu_retires_tooltip_without_waiting_for_a_mouse_move() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let idle = PathState::new(dir, true, false, false);
        assert!(idle.enabled && idle.parents && idle.tooltip);
        let menu = PathState::new(dir, true, false, true);
        assert!(menu.parents && !menu.tooltip);
        let closed = PathState::new(dir, true, false, false);
        assert!(closed.tooltip);
    }

    #[test]
    fn loading_and_root_have_no_dead_parent_action() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (editable, loading) in [(false, false), (true, true)] {
            let state = PathState::new(dir, editable, loading, false);
            assert!(!state.enabled && !state.parents && state.tooltip);
        }
        let root = PathState::new(dir.ancestors().last().unwrap(), true, false, false);
        assert!(root.enabled && !root.parents);
    }

    #[test]
    fn expanded_shortcuts_collapse_before_they_need_a_second_row() {
        let labels = [
            "导入素材…",
            "导入文件夹…",
            "样片库",
            "视频",
            "工作区",
            "桌面",
            "素材",
            "C:",
            "D:",
            "F:",
        ];
        assert!(!shortcuts_fit(450., 12., labels.into_iter()));
        assert!(shortcuts_fit(800., 12., labels.into_iter()));
        assert!(shortcuts_fit(450., 12., labels.into_iter().take(3)));
        let en = [
            "Import media…",
            "Import folder…",
            "Workspace",
            "Videos",
            "Desktop",
        ];
        assert!(shortcuts_fit(490., 10., en.into_iter()));
        assert!(!shortcuts_fit(490., 13., en.into_iter()));
    }

    #[test]
    fn complete_components_win_and_a_wider_dock_restores_the_path() {
        let path = r"D:\older\演出\开场";
        assert_eq!(compact(path, 12), r"…\演出\开场");
        assert_eq!(compact(path, 8), r"…\开场");
        assert_eq!(compact(path, path.width()), path);
        assert_eq!(compact("/long/path/to/drops", 11), "…/to/drops");
    }

    #[test]
    fn long_leaf_keeps_the_distinguishing_end_and_whole_graphemes() {
        let path = "/演出/非常长的目录名-03";
        assert_eq!(compact(path, 9), "…录名-03");
        assert_eq!(compact("/long/abce\u{301}", 4), "…ce\u{301}");
        assert_eq!(compact("/long/ab👋🏿", 4), "…👋🏿");
        assert_eq!(compact(path, 1), "…");
        let text = wrapped(path, 7);
        assert!(text.lines().all(|line| line.width() <= 7));
        assert_eq!(text.replace('\n', ""), path);
    }

    #[test]
    fn roots_and_unc_are_display_only_not_navigation_targets() {
        for root in [r"C:\", "/", r"\\host\share", "//host/share"] {
            assert_eq!(compact(root, 25), root);
            assert!(!can_go_up(Path::new(root)));
        }
        assert_eq!(compact(r"\\host\share\现场", 8), r"…\现场");
        assert!(!can_go_up(Path::new("local/relative")));
        #[cfg(windows)]
        assert!(can_go_up(Path::new(r"C:\演出")));
        #[cfg(unix)]
        assert!(can_go_up(Path::new("/home/music")));
    }
}
