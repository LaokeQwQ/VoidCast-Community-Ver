//! One set of hit regions for the compact list and the thumbnail grid.
use super::*;
use gpui_component::tooltip::Tooltip;

const GAP: f32 = 4.;
const FOOTER: f32 = 24.;

#[derive(Clone, Copy)]
pub(super) struct Rows {
    pub(super) columns: usize,
    cards: bool,
    thumb: f32,
}

impl Rows {
    pub(super) fn new(width: f32, cards: bool) -> Self {
        if !cards {
            return Self {
                columns: 1,
                cards,
                thumb: 27.,
            };
        }
        // Account for dock padding, seams and the scrollbar before choosing
        // columns. Never enlarge the last row to fill unoccupied cells.
        let room = (width - 28.).max(1.);
        let columns = (((room + GAP) / 120.).floor() as usize).clamp(1, 6);
        let width = (room - GAP * (columns - 1) as f32) / columns as f32;
        let thumb = ((width - 2.) * 9. / 16.).round().clamp(54., 124.);
        Self {
            columns,
            cards,
            thumb,
        }
    }

    pub(super) fn in_height(mut self, room: f32) -> Self {
        if self.cards {
            // Scale only the poster. Names and actions keep their hit area,
            // and oversize content can still scroll in the outer viewport.
            self.thumb = self.thumb.min((room - FOOTER - 2. - GAP).floor().max(32.));
        }
        self
    }

    pub(super) fn height(self) -> f32 {
        if self.cards {
            self.thumb + FOOTER + 2. + GAP
        } else {
            33.
        }
    }

    fn cells(self, row: usize, count: usize) -> std::ops::Range<usize> {
        let start = row * self.columns;
        start..(start + self.columns).min(count)
    }
}

fn visual(kind: FileEntryKind) -> bool {
    matches!(
        kind,
        FileEntryKind::Video | FileEntryKind::Image | FileEntryKind::Hap
    )
}

fn moving(kind: FileEntryKind, extension: &str) -> bool {
    matches!(kind, FileEntryKind::Video | FileEntryKind::Hap)
        || (kind == FileEntryKind::Image && extension.eq_ignore_ascii_case("gif"))
}

#[derive(Clone, Debug)]
pub(in crate::gpui_app) struct ShelfDrag {
    pub(in crate::gpui_app) index: usize,
    pub(in crate::gpui_app) path: PathBuf,
    revision: u64,
    project: u64,
    deck: usize,
    kind: FileEntryKind,
}

impl ShelfDrag {
    fn matches(&self, desk: &VoidCastStudioView, cx: &App) -> bool {
        desk.workspace.arena.browser_tab == ArenaBrowserTab::Files
            && desk.workspace.arena.project_generation == self.project
            && desk.workspace.arena.active_deck == self.deck
            && desk.shelf.revision == self.revision
            && !desk.shelf.loading()
            && desk.context_editable()
            && desk.command_surface.is_none()
            && desk.file_search.read(cx).value().as_ref() == desk.shelf.query.as_str()
            && desk
                .file_browser
                .entries()
                .get(self.index)
                .is_some_and(|entry| entry.kind == self.kind && entry.path == self.path)
    }

    pub(in crate::gpui_app) fn current(&self, desk: &VoidCastStudioView, cx: &App) -> bool {
        visual(self.kind) && desk.media_grid_ready() && self.matches(desk, cx)
    }
}

struct DragLabel(SharedString, StudioPalette);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(220.))
            .px(px(9.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(to_gpui_rgb(self.1.arena_teal()))
            .text_color(to_gpui_rgb(self.1.arena_active_clip_text()))
            .text_size(px(12.))
            .truncate()
            .child(self.0.clone())
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn shelf_view_switch(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut picker = h_flex()
            .flex_shrink_0()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(5.))
            .bg(to_gpui_rgb(p.arena_well()));
        for (next, id, icon, key) in [
            (
                false,
                "fb-list",
                "icons/list.svg",
                crate::msg::clips::FILE_LIST,
            ),
            (
                true,
                "fb-cards",
                "icons/grid.svg",
                crate::msg::clips::FILE_CARDS,
            ),
        ] {
            let selected = self.prefs.file_library_cards == next;
            let tip = self.tr(key);
            picker = picker.child(
                h_flex()
                    .id(id)
                    .w(px(24.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .child(icon_svg(
                        icon,
                        px(14.),
                        if selected {
                            p.arena_teal_bright()
                        } else {
                            p.arena_muted()
                        },
                    ))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .when(selected, |b| b.bg(to_gpui_rgb(p.arena_control_hover())))
                    .when(!selected, |b| {
                        b.cursor_pointer()
                            .hover(move |el| el.bg(to_gpui_rgb(p.arena_control())))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if !window.is_window_active()
                                    || !view.context_editable()
                                    || view.workspace.arena.browser_tab != ArenaBrowserTab::Files
                                    || view.prefs.file_library_cards == next
                                {
                                    return;
                                }
                                view.prefs.file_library_cards = next;
                                view.shelf.reset_view();
                                view.persist_preferences();
                                cx.notify();
                            }))
                    }),
            );
        }
        picker
    }

    pub(super) fn file_row(
        &self,
        rows: Rows,
        row: usize,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut strip = h_flex()
            .w_full()
            .h(px(rows.height()))
            .items_center()
            .pl(px(4.))
            .pr(px(12.))
            .gap(px(GAP));
        let cells = rows.cells(row, self.shelf.count());
        let fillers = rows.columns - cells.len();
        for cell in cells {
            if let Some(idx) = self.shelf.original(cell) {
                if let Some(entry) = self.file_browser.entries().get(idx) {
                    strip = strip.child(self.file_tile(rows, idx, entry, revision, cx));
                }
            }
        }
        for _ in 0..fillers {
            strip = strip.child(div().flex_1().min_w_0());
        }
        strip
    }

    fn file_tile(
        &self,
        rows: Rows,
        idx: usize,
        entry: &FileEntry,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let cards = rows.cards;
        let extension = entry
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        let kind = entry.kind;
        let media = visual(kind);
        let motion = moving(kind, extension);
        let (icon, accent) = match kind {
            FileEntryKind::Dir => ("icons/folder.svg", p.arena_amber_text()),
            FileEntryKind::Project => ("icons/layers.svg", p.arena_teal_bright()),
            FileEntryKind::Lyrics => ("icons/sparkles.svg", p.arena_teal_bright()),
            FileEntryKind::Audio => ("icons/music.svg", p.arena_teal_bright()),
            FileEntryKind::Image if !motion => ("icons/image.svg", p.arena_teal_bright()),
            FileEntryKind::Image | FileEntryKind::Video | FileEntryKind::Hap => {
                ("icons/film.svg", p.arena_amber_text())
            }
        };
        let playing = self.shelf.preview.playing(idx);
        let frame = self.shelf.preview.frame(idx);
        let detail = if kind == FileEntryKind::Dir {
            self.tr(crate::msg::clips::FOLDER).to_owned()
        } else {
            extension.to_ascii_uppercase()
        };
        let size = format_bytes(entry.size_bytes);
        let mut tip = entry.name.clone();
        if kind != FileEntryKind::Dir {
            tip.push_str("  ·  ");
            tip.push_str(&size);
        }
        if motion && self.prefs.hover_preview && !self.has_outputs() {
            tip.push('\n');
            tip.push_str(self.tr(crate::msg::clips::FILE_HOVER_HINT));
        }
        let title = SharedString::from(entry.name.clone());
        let target = ShelfDrag {
            index: idx,
            revision,
            kind,
            path: entry.path.clone(),
            project: self.workspace.arena.project_generation,
            deck: self.workspace.arena.active_deck,
        };
        let view = cx.weak_entity();
        let mut art = h_flex()
            .relative()
            .h(px(rows.thumb))
            .flex_shrink_0()
            .when(cards, |el| el.w_full())
            .when(!cards, |el| el.w(px(48.)).rounded(px(3.)))
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()));
        if let Some(frame) = frame {
            art = art.child(
                img(ImageSource::Render(frame))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        } else {
            art = art.child(icon_svg(icon, px(if cards { 24. } else { 15. }), accent));
        }
        let badge = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(3.))
            .text_size(crate::theme::compact_px(10.))
            .text_color(to_gpui_rgb(accent))
            .when(cards, |el| {
                el.absolute()
                    .top(px(4.))
                    .left(px(4.))
                    .px(px(4.))
                    .h(px(16.))
                    .rounded(px(3.))
                    .bg(to_gpui_hsla_alpha(p.arena_well(), 0.9))
            })
            .when(media, |el| {
                el.child(icon_svg(
                    if playing { "icons/play.svg" } else { icon },
                    px(10.),
                    accent,
                ))
            })
            .child(detail);
        let mut label = h_flex()
            .min_w_0()
            .flex_1()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .when(cards, |el| el.w_full())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(crate::theme::ui_px(11.))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(title.clone()),
            );
        if cards {
            art = art.child(badge);
        } else {
            label = label.child(badge).when(kind != FileEntryKind::Dir, |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .font_family(crate::theme::mono_family())
                        .text_size(crate::theme::compact_px(10.))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(size),
                )
            });
        }
        let tile = if cards {
            v_flex()
        } else {
            h_flex().items_center()
        };
        tile.id(("fb-entry", idx))
            .relative()
            .min_w_0()
            .flex_1()
            .h(px(rows.height() - if cards { GAP } else { 1. }))
            .rounded(px(if cards { 5. } else { 3. }))
            .overflow_hidden()
            .bg(to_gpui_rgb(if cards || idx.is_multiple_of(2) {
                p.arena_panel()
            } else {
                p.arena_well()
            }))
            .border_1()
            .border_color(to_gpui_rgb(if playing { accent } else { p.arena_seam() }))
            .cursor_pointer()
            .hover(move |el| {
                el.border_color(to_gpui_rgb(accent))
                    .bg(to_gpui_rgb(p.arena_control_hover()))
            })
            .child(art)
            .child(label)
            .when(media, |tile| {
                tile.child(self.shelf.preview.watch(idx, motion))
            })
            .when(media && self.media_grid_ready(), |tile| {
                tile.on_drag(target.clone(), move |_, _, _, cx| {
                    cx.new(|_| DragLabel(title.clone(), p))
                })
            })
            .when(self.surface_hints(), |tile| {
                tile.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .studio_menu(cx, move |menu, window, cx| {
                let Some(view) = view.upgrade() else {
                    return menu;
                };
                menu::popup(menu, window, cx, &view, idx, revision)
            })
            .on_click(cx.listener(move |desk, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() > 1
                    || !window.is_window_active()
                    || cx.has_active_drag()
                    || !target.matches(desk, cx)
                {
                    return;
                }
                desk.focus_handle.focus(window);
                if kind == FileEntryKind::Dir {
                    desk.open_folder(target.path.clone(), window, cx);
                } else if media {
                    desk.open_browser_media(idx, target.path.clone(), cx);
                } else {
                    desk.open_file(&target.path, cx);
                }
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_docks_shrink_posters_not_names_or_the_list() {
        for width in [225., 260., 285., 320., 370., 750., 1440.] {
            let card = Rows::new(width, true);
            for room in [62., 70., 78.5, 90., 105., 115., 135., 190.] {
                let row = card.in_height(room);
                assert!(row.height() <= room && row.thumb >= 32.);
                assert_eq!(card.columns, row.columns);
                assert_eq!(row.height() - row.thumb, 30.);
            }
            assert_eq!(Rows::new(width, false).in_height(40.).height(), 33.);
        }
    }

    #[test]
    fn list_and_cards_partition_the_same_filtered_indices_without_holes() {
        for width in [95., 240., 360., 480., 800., 4096.] {
            for cards in [true, false] {
                let layout = Rows::new(width, cards);
                assert!((1..=6).contains(&layout.columns));
                if !cards {
                    assert_eq!(layout.columns, 1);
                }
                for n in 0usize..40 {
                    let cells =
                        (0..n.div_ceil(layout.columns)).flat_map(|row| layout.cells(row, n));
                    assert!(cells.eq(0..n));
                }
            }
        }
        assert_eq!(Rows::new(320., true).columns, 2);
        assert_eq!(Rows::new(480., true).columns, 3);
    }

    #[test]
    fn only_visual_media_are_drag_sources_and_only_gifs_or_video_animate() {
        for kind in [
            FileEntryKind::Dir,
            FileEntryKind::Audio,
            FileEntryKind::Lyrics,
            FileEntryKind::Project,
        ] {
            assert!(!visual(kind));
            assert!(!moving(kind, "gif"));
        }
        assert!(visual(FileEntryKind::Image));
        assert!(!moving(FileEntryKind::Image, "png"));
        assert!(moving(FileEntryKind::Image, "GiF"));
        assert!(moving(FileEntryKind::Video, "mp4"));
        assert!(moving(FileEntryKind::Hap, "mov"));
    }
}
