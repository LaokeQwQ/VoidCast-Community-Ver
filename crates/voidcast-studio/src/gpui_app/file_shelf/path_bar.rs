//! Keep the destination readable even when the file dock shrinks between frames.
use super::*;
use gpui_component::tooltip::Tooltip;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Prefer complete trailing components, then the end of one unusually long
// folder name. Never split a grapheme or reinterpret the label as a path.
pub(super) fn compact(path: &str, budget: usize) -> String {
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
pub(super) fn wrapped(path: &str, width: usize) -> String {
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

// Reserve an actual path, not just its border. The lesson keeps its
// dedicated text button and coach pin, including the single-pad guard.
pub(super) fn inline_path(width: f32, lesson: bool) -> bool {
    const TOOLBAR: f32 = 10. + 5. * 24. + 54. + 6. * 3.;
    !lesson && width >= TOOLBAR + 48.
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
    pub(super) fn place_name<'a>(&self, name: &'a str) -> &'a str {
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

    pub(super) fn shelf_tool(
        &self,
        id: impl Into<SharedString>,
        icon: &'static str,
        hint: &'static str,
        enabled: bool,
        selected: bool,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let (bg, ink) = if selected {
            (p.arena_teal(), p.arena_active_clip_text())
        } else {
            (p.arena_control(), p.arena_text())
        };
        arena_square_btn(id, 24., bg, p.arena_seam())
            .rounded(px(4.))
            .when(!enabled, |b| b.cursor_default().opacity(0.48))
            .when(enabled, |b| {
                b.hover(move |s| {
                    s.border_color(to_gpui_rgb(p.arena_teal_bright()))
                        .bg(to_gpui_rgb(if selected {
                            bg
                        } else {
                            p.arena_control_hover()
                        }))
                })
            })
            .when(self.command_surface.is_none(), |b| {
                b.tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
            })
            .child(icon_svg(icon, px(15.), ink))
    }

    pub(in crate::gpui_app) fn file_shelf_toolbar(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let lesson = self.coach.active && self.beginner_step == guide::FILES;
        let editable = self.context_editable();
        let project = self.workspace.arena.project_generation;
        let import = if lesson {
            self.file_import_button(true, cx).h(px(24.))
        } else {
            self.shelf_tool(
                "fb-import-files",
                "icons/image.svg",
                self.tr(crate::msg::clips::IMPORT_MEDIA),
                editable,
                true,
            )
            .when(editable, |b| {
                b.on_click(cx.listener(move |desk, _, _, cx| {
                    if desk.import_tool_current(project)
                        && !(desk.coach.active && desk.beginner_step == guide::FILES)
                    {
                        desk.coach.pause();
                        desk.prompt_import_media(false, cx);
                    }
                }))
            })
        };
        let folder = self
            .shelf_tool(
                "fb-import-folder",
                "icons/folder-plus.svg",
                self.tr(crate::msg::clips::IMPORT_FOLDER),
                editable,
                false,
            )
            .when(editable, |b| {
                b.on_click(cx.listener(move |desk, _, _, cx| {
                    if desk.import_tool_current(project) {
                        desk.prompt_import_media(true, cx);
                    }
                }))
            });
        let inline = inline_path(width, lesson);
        let row = h_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(3.))
            .items_center()
            .child(import)
            .child(folder)
            .child(self.places_button(cx))
            .child(if inline {
                self.folder_nav_bar(cx).flex_1()
            } else {
                div().flex_1().min_w_0()
            })
            .child(self.shelf_view_switch(cx));
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(3.))
            .child(row)
            .when(!inline, |bar| bar.child(self.folder_nav_bar(cx).w_full()))
            .children(self.place_manager(cx))
    }

    fn import_tool_current(&self, project: u64) -> bool {
        self.context_editable()
            && self.workspace.arena.browser_tab == ArenaBrowserTab::Files
            && self.workspace.arena.project_generation == project
    }

    fn folder_nav_bar(&self, cx: &mut Context<Self>) -> Div {
        let strings = self.desk_copy();
        let state = self.path_state();
        let revision = self.shelf.revision;
        let project = self.workspace.arena.project_generation;
        let loading = self.shelf.loading();
        let up = self
            .shelf_tool(
                "fb-up",
                "icons/arrow-up.svg",
                strings.file_up_btn,
                state.parents,
                false,
            )
            .when(state.parents, |b| {
                b.on_click(cx.listener(move |desk, _, window, cx| {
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
            });
        let (icon, label) = if loading {
            ("icons/x.svg", self.tr(crate::msg::shared::CANCEL))
        } else {
            ("icons/refresh.svg", strings.file_refresh_btn)
        };
        let refresh = self
            .shelf_tool("fb-refresh", icon, label, state.enabled || loading, loading)
            .when(state.enabled || loading, |b| {
                b.on_click(cx.listener(move |desk, _, _, cx| {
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
                }))
            });
        h_flex()
            .min_w_0()
            .gap(px(3.))
            .items_center()
            .child(up)
            .child(refresh)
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
            .h(px(24.))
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

    pub(super) fn path_menu_current(&self, revision: u64, project: u64) -> bool {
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
    fn toolbar_reserves_readable_space_for_the_path_and_lesson_pin() {
        assert!(!inline_path(245., false));
        assert!(inline_path(258., false));
        assert!(inline_path(286., false));
        assert!(inline_path(320., false));
        assert!(!inline_path(480., true));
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
