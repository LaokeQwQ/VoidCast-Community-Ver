//! User-owned folder shortcuts. Only an explicit add or open may touch
//! the destination. A detached drive must not erase a saved location.
use super::path_bar::{compact, wrapped};
use super::*;
use gpui_component::{input::InputEvent, tooltip::Tooltip};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};

const MAX_FOLDERS: usize = 64;
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Favorite {
    path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
}

impl Favorite {
    fn folder_name(&self) -> &str {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_str()
            .unwrap_or_default()
    }

    fn label(&self) -> &str {
        self.alias.as_deref().unwrap_or_else(|| self.folder_name())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    folders: Vec<Favorite>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Problem {
    Read,
    Write,
    Changed,
    Duplicate,
    Invalid,
    Full,
    Alias,
}

impl Problem {
    fn message(self) -> crate::msg::Text {
        match self {
            Self::Read => crate::msg::desk::PLACES_LOAD_ERROR,
            Self::Write => crate::msg::desk::PLACES_SAVE_ERROR,
            Self::Changed => crate::msg::desk::PLACES_CHANGED,
            Self::Duplicate => crate::msg::desk::PLACES_DUPLICATE,
            Self::Invalid => crate::msg::desk::PLACES_INVALID,
            Self::Full => crate::msg::desk::PLACES_FULL,
            Self::Alias => crate::msg::desk::PLACES_BAD_ALIAS,
        }
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || (cfg!(windows)
            && a.components().count() == b.components().count()
            && a.components()
                .zip(b.components())
                .all(|(l, r)| l.as_os_str().eq_ignore_ascii_case(r.as_os_str())))
}

fn folder_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        && path.to_str().is_some_and(|s| {
            s.len() <= 4096 && crate::resolume::local_reference(&s.replace('\\', "/"))
        })
}

// Unlike folder_path, this may stat ancestors. Only run on the worker,
// never for every shortcut in a document.
fn local_file(path: &Path) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    if !crate::smart_assist::portable::local_mount(path) {
        return false;
    }
    path.is_absolute() && crate::resolume::plain_path(path)
}

fn load(path: &Path) -> Result<Vec<Favorite>, Problem> {
    if !local_file(path) {
        return Err(Problem::Read);
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES => {}
        _ => return Err(Problem::Read),
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| Problem::Read)?;
    if bytes.len() as u64 > MAX_BYTES
        || bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{')
    {
        return Err(Problem::Read);
    }
    let doc: Document = serde_json::from_slice(&bytes).map_err(|_| Problem::Read)?;
    if doc.version != 1 || doc.folders.len() > MAX_FOLDERS {
        return Err(Problem::Read);
    }
    for (i, f) in doc.folders.iter().enumerate() {
        if !folder_path(&f.path)
            || f.alias
                .as_deref()
                .is_some_and(|s| !crate::workspace::valid_column_name(s))
            || doc.folders[..i]
                .iter()
                .any(|prev| same_folder(&prev.path, &f.path))
        {
            return Err(Problem::Read);
        }
    }
    Ok(doc.folders)
}

#[derive(Clone)]
enum Edit {
    Add(PathBuf),
    Rename(usize, String),
    Move(usize, isize),
    Remove(usize),
}

fn apply(folders: &mut Vec<Favorite>, edit: Edit) -> Result<(), Problem> {
    match edit {
        Edit::Add(path) => {
            if folders.iter().any(|f| same_folder(&f.path, &path)) {
                return Err(Problem::Duplicate);
            }
            if folders.len() == MAX_FOLDERS {
                return Err(Problem::Full);
            }
            if !folder_path(&path) || !local_file(&path) || !path.is_dir() {
                return Err(Problem::Invalid);
            }
            folders.push(Favorite { path, alias: None });
        }
        Edit::Rename(i, name) => {
            let alias = name.trim_matches(' ');
            if !alias.is_empty() && !crate::workspace::valid_column_name(alias) {
                return Err(Problem::Alias);
            }
            folders.get_mut(i).ok_or(Problem::Changed)?.alias =
                (!alias.is_empty()).then(|| alias.to_owned());
        }
        Edit::Move(i, delta) => {
            let j = i.checked_add_signed(delta).ok_or(Problem::Changed)?;
            if i >= folders.len() || j >= folders.len() {
                return Err(Problem::Changed);
            }
            folders.swap(i, j);
        }
        Edit::Remove(i) => {
            if i >= folders.len() {
                return Err(Problem::Changed);
            }
            folders.remove(i);
        }
    }
    Ok(())
}

fn save(path: &Path, expected: &[Favorite], edit: Edit) -> Result<Vec<Favorite>, Problem> {
    let mut doc = Document {
        version: 1,
        folders: expected.to_vec(),
    };
    apply(&mut doc.folders, edit)?;
    let dir = path.parent().ok_or(Problem::Write)?;
    let lock_path = path.with_extension("lock");
    if !local_file(&lock_path) {
        return Err(Problem::Write);
    }
    fs::create_dir_all(dir).map_err(|_| Problem::Write)?;
    // Atomic replacement changes the inode. Lock a stable sibling, then
    // check the snapshot so another operator window cannot lose edits.
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|_| Problem::Write)?;
    lock.try_lock().map_err(|_| Problem::Write)?;
    if load(path)? != expected {
        return Err(Problem::Changed);
    }
    let data = serde_json::to_vec_pretty(&doc).map_err(|_| Problem::Write)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(Problem::Write);
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| Problem::Write)?;
    temp.write_all(&data)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| Problem::Write)?;
    temp.persist(path).map_err(|_| Problem::Write)?;
    Ok(doc.folders)
}

#[derive(Default, Clone, Copy, Eq, PartialEq)]
enum Phase {
    #[default]
    Loading,
    Ready,
    Picking,
    Saving,
    Retry,
}

#[derive(Default)]
pub(super) struct Places {
    folders: Vec<Favorite>,
    phase: Phase,
    revision: u64,
    managing: bool,
    scroll: gpui::UniformListScrollHandle,
    editor: Option<AliasEditor>,
}

struct AliasEditor {
    index: usize,
    field: Entity<InputState>,
    _subscription: gpui::Subscription,
}

impl Places {
    fn contains(&self, path: &Path) -> bool {
        self.folders.iter().any(|f| same_folder(&f.path, path))
    }
    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Clone, Copy)]
struct Stamp {
    directory: u64,
    project: u64,
    places: u64,
}

impl Stamp {
    fn new(view: &VoidCastStudioView) -> Self {
        Self {
            directory: view.shelf.revision,
            project: view.workspace.arena.project_generation,
            places: view.shelf.places.revision,
        }
    }

    fn current(self, view: &VoidCastStudioView) -> bool {
        self.places == view.shelf.places.revision
            && view.path_menu_current(self.directory, self.project)
    }
}

impl VoidCastStudioView {
    pub(super) fn load_places(&mut self, cx: &mut Context<Self>) {
        self.place_job(None, cx);
    }

    fn place_job(&mut self, edit: Option<Edit>, cx: &mut Context<Self>) {
        let places = &mut self.shelf.places;
        if edit.is_some() && places.phase != Phase::Ready {
            return;
        }
        let add = matches!(edit, Some(Edit::Add(_)));
        let destination = match &edit {
            Some(Edit::Move(index, offset)) => index.checked_add_signed(*offset),
            _ => None,
        };
        places.bump();
        places.phase = if edit.is_some() {
            Phase::Saving
        } else {
            Phase::Loading
        };
        let expected = places.folders.clone();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let path = studio_dir().join("file-places.json");
                    match edit {
                        Some(edit) => save(&path, &expected, edit),
                        None => load(&path),
                    }
                })
                .await;
            let _ = view.update(cx, |desk, cx| {
                let places = &mut desk.shelf.places;
                places.bump();
                places.phase = Phase::Ready;
                match result {
                    Ok(folders) => {
                        places.folders = folders;
                        places.editor = None;
                        places.managing &= !places.folders.is_empty();
                        if let Some(index) = destination.filter(|_| places.managing) {
                            places
                                .scroll
                                .scroll_to_item(index, gpui::ScrollStrategy::Center);
                        }
                        if add {
                            desk.flash(desk.tr(crate::msg::desk::PLACES_ADDED));
                        }
                    }
                    Err(e) => {
                        if matches!(e, Problem::Read | Problem::Changed) {
                            places.phase = Phase::Retry;
                            places.managing = false;
                            places.editor = None;
                        }
                        desk.flash(desk.tr(e.message()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_place(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.tr(crate::msg::desk::PLACES_PICK).into()),
        });
        self.shelf.places.phase = Phase::Picking;
        self.shelf.places.bump();
        let stamp = Stamp::new(self);
        cx.notify();
        cx.spawn(async move |view, cx| {
            let choice = rx.await;
            let _ = view.update(cx, |desk, cx| {
                desk.shelf.places.phase = Phase::Ready;
                if stamp.current(desk) {
                    if let Ok(Ok(Some(paths))) = choice {
                        if let Some(path) = paths.into_iter().next() {
                            desk.place_job(Some(Edit::Add(path)), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn places_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let stamp = Stamp::new(self);
        let enabled = stamp.current(self)
            && self.shelf.places.editor.is_none()
            && matches!(self.shelf.places.phase, Phase::Ready | Phase::Retry);
        let button = self.shelf_tool(
            "fb-places",
            "icons/star.svg",
            self.tr(crate::msg::clips::PLACES_PATH_BAR),
            enabled,
            self.shelf.places.managing,
        );
        if !enabled {
            return button;
        }
        let owner = cx.weak_entity();
        button.studio_choice(cx, move |menu, _, cx| {
            let Some(view) = owner.upgrade() else {
                return menu;
            };
            let app = view.read(cx);
            if !stamp.current(app) {
                return menu;
            }
            let p = app.theme.palette;
            let shelf = &app.shelf;
            let places = &shelf.places;
            let current = app.file_browser.current_dir();
            let item =
                |icon: &'static str, text: String, hint: String, enabled: bool, action: Command| {
                    let row = context_ui::action(p, icon, text, hint);
                    if !enabled {
                        return row.disabled(true);
                    }
                    let weak = view.downgrade();
                    row.on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |desk, cx| {
                            if stamp.current(desk) {
                                desk.place_command(action.clone(), window, cx);
                            }
                        });
                    })
                };
            let mut menu =
                context_ui::panel(menu, p, app.tr(crate::msg::clips::PLACES_PATH_BAR), "")
                    .min_w(px(266.))
                    .max_w(px(420.))
                    .scrollable(true);
            if places.phase == Phase::Retry {
                menu = menu.item(item(
                    "icons/refresh.svg",
                    app.tr(crate::msg::desk::PLACES_RELOAD).into(),
                    String::new(),
                    true,
                    Command::Reload,
                ));
            } else {
                let pinned = places.contains(current);
                menu = menu
                    .item(item(
                        if pinned {
                            "icons/check.svg"
                        } else {
                            "icons/plus.svg"
                        },
                        app.tr(if pinned {
                            crate::msg::desk::PLACES_PINNED
                        } else {
                            crate::msg::desk::PLACES_ADD_CURRENT
                        })
                        .into(),
                        String::new(),
                        !pinned,
                        Command::Current,
                    ))
                    .item(item(
                        "icons/folder-plus.svg",
                        app.tr(crate::msg::desk::PLACES_PICK).into(),
                        String::new(),
                        true,
                        Command::Pick,
                    ))
                    .item(item(
                        "icons/settings.svg",
                        app.tr(crate::msg::desk::PLACES_MANAGE).into(),
                        places.folders.len().to_string(),
                        !places.folders.is_empty(),
                        Command::Manage,
                    ));
            }
            let location = |icon: &'static str, name: &str, path: &Path, detail: String| {
                let here = same_folder(path, current) && app.file_browser.last_error().is_none();
                item(
                    icon,
                    layer_strip::pad_caption(name, 170., 12.5),
                    if here {
                        app.tr(crate::msg::shared::CURRENT).into()
                    } else {
                        detail
                    },
                    !here,
                    Command::Open(path.to_owned()),
                )
            };
            if !places.folders.is_empty() {
                menu = menu.separator();
                for f in &places.folders {
                    let hint = f
                        .path
                        .parent()
                        .map(|dir| compact(&dir.to_string_lossy(), 14))
                        .unwrap_or_default();
                    menu = menu.item(location("icons/star.svg", f.label(), &f.path, hint));
                }
            }
            let roots = shelf
                .samples
                .iter()
                .map(|path| (app.desk_copy().file_samples_btn, path))
                .chain(
                    shelf
                        .roots
                        .iter()
                        .map(|r| (app.place_name(&r.label), &r.path)),
                )
                .filter(|(_, path)| !places.contains(path));
            let mut first = true;
            for (name, path) in roots {
                if first {
                    menu = menu.separator();
                    first = false;
                }
                menu = menu.item(location("icons/folder.svg", name, path, String::new()));
            }
            menu
        })
    }

    fn place_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Open(path) => {
                if self.shelf.places.contains(&path)
                    || self.shelf.samples.as_ref() == Some(&path)
                    || self.shelf.roots.iter().any(|r| r.path == path)
                {
                    self.shelf.places.managing = false;
                    self.open_folder(path, window, cx);
                }
            }
            Command::Reload => self.load_places(cx),
            Command::Current => self.place_job(
                Some(Edit::Add(self.file_browser.current_dir().to_owned())),
                cx,
            ),
            Command::Pick => self.pick_place(cx),
            Command::Manage => {
                self.shelf.places.managing = true;
                self.shelf.places.bump();
                cx.notify();
            }
        }
    }

    fn start_alias(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.shelf.places.folders.get(index) else {
            return;
        };
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(f.folder_name().to_owned())
                .default_value(f.alias.clone().unwrap_or_default())
        });
        let subscription = cx.subscribe_in(
            &field,
            window,
            |view, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { secondary: false })
                    && view
                        .shelf
                        .places
                        .editor
                        .as_ref()
                        .is_some_and(|e| &e.field == input)
                {
                    view.commit_alias(window, cx);
                }
            },
        );
        self.shelf.places.bump();
        self.shelf.places.editor = Some(AliasEditor {
            index,
            field: field.clone(),
            _subscription: subscription,
        });
        field.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn commit_alias(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.shelf.places.editor.as_ref() else {
            return;
        };
        if !Stamp::new(self).current(self) || self.shelf.places.phase != Phase::Ready {
            return;
        }
        let name = editor.field.read(cx).value().to_string();
        let alias = name.trim_matches(' ');
        if !alias.is_empty() && !crate::workspace::valid_column_name(alias) {
            self.flash(self.tr(crate::msg::desk::PLACES_BAD_ALIAS));
            cx.notify();
            return;
        }
        self.focus_handle.focus(window);
        self.place_job(Some(Edit::Rename(editor.index, name)), cx);
    }

    fn close_place_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let places = &mut self.shelf.places;
        if places.editor.take().is_none() {
            places.managing = false;
        }
        places.bump();
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(in crate::gpui_app) fn place_alias_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = &self.shelf.places.editor else {
            return false;
        };
        if !editor.field.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        if ev.keystroke.key == "escape" {
            self.close_place_panel(window, cx);
            cx.stop_propagation();
        }
        // GPUI owns IME composition, clipboard and Enter in this field.
        true
    }

    pub(super) fn place_manager(&self, cx: &mut Context<Self>) -> Option<Div> {
        let places = &self.shelf.places;
        if !places.managing || places.folders.is_empty() {
            return None;
        }
        let p = self.theme.palette;
        let stamp = Stamp::new(self);
        let ready = stamp.current(self) && places.phase == Phase::Ready;
        let close = self
            .shelf_tool(
                "fb-favorites-close",
                "icons/x.svg",
                self.tr(if places.editor.is_some() {
                    crate::msg::shared::CANCEL
                } else {
                    crate::msg::shared::CLOSE
                }),
                true,
                false,
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                if view.shelf.places.revision == stamp.places {
                    view.close_place_panel(window, cx);
                }
            }));
        let panel = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(2.))
            .p(px(3.))
            .bg(to_gpui_rgb(p.arena_well()))
            .rounded(px(4.));
        let header = h_flex().w_full().min_w_0().items_center().gap(px(3.));
        if let Some(editor) = &places.editor {
            let f = places.folders.get(editor.index)?;
            let save = self
                .shelf_tool(
                    "fb-alias-save",
                    "icons/check.svg",
                    self.tr(crate::msg::shared::SAVE),
                    ready,
                    true,
                )
                .when(ready, |b| {
                    b.on_click(cx.listener(move |desk, _, window, cx| {
                        if stamp.current(desk) {
                            desk.commit_alias(window, cx);
                        }
                    }))
                });
            return Some(
                panel
                    .child(
                        div()
                            .min_w_0()
                            .w_full()
                            .text_size(crate::theme::ui_px(10.))
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(compact(&f.path.to_string_lossy(), 32)),
                    )
                    .child(
                        header
                            .child(
                                Input::new(&editor.field)
                                    .disabled(!ready)
                                    .xsmall()
                                    .flex_1()
                                    .min_w_0(),
                            )
                            .child(save)
                            .child(close),
                    ),
            );
        }
        let len = places.folders.len();
        let list = gpui::uniform_list(
            "fb-favorites-list",
            len,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.map(|index| this.favorite_row(index, cx)).collect()
            }),
        )
        .track_scroll(places.scroll.clone())
        .size_full();
        Some(
            panel
                .child(
                    header
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(crate::theme::ui_px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.tr(crate::msg::desk::PLACES_MANAGE)),
                        )
                        .child(close),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(28. * len.min(4) as f32))
                        .overflow_hidden()
                        .child(list)
                        .child(gpui_component::scroll::Scrollbar::vertical(&places.scroll)),
                ),
        )
    }

    fn favorite_row(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let places = &self.shelf.places;
        let Some(f) = places.folders.get(index) else {
            return div();
        };
        let stamp = Stamp::new(self);
        let ready = stamp.current(self) && places.phase == Phase::Ready && places.editor.is_none();
        let path = f.path.clone();
        let detail = wrapped(&path.to_string_lossy(), 40);
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .h(px(28.))
            .gap(px(2.))
            .items_center()
            .pr(px(10.))
            .child(
                div()
                    .id(("fb-favorite", index))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(crate::theme::ui_px(11.))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(f.label().to_owned())
                    .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
                    .when(ready, |el| {
                        el.cursor_pointer()
                            .hover(move |el| el.text_color(to_gpui_rgb(p.arena_teal_bright())))
                            .on_click(cx.listener(move |desk, _, window, cx| {
                                if stamp.current(desk) {
                                    desk.place_command(Command::Open(path.clone()), window, cx);
                                }
                            }))
                    }),
            );
        for (id, icon, tip, edit, allowed) in [
            (
                "rename",
                "icons/pencil.svg",
                crate::msg::desk::PLACES_ALIAS,
                None,
                true,
            ),
            (
                "up",
                "icons/arrow-up.svg",
                crate::msg::mixer::MOVE_UP,
                Some(Edit::Move(index, -1)),
                index > 0,
            ),
            (
                "down",
                "icons/arrow-down.svg",
                crate::msg::mixer::MOVE_DOWN,
                Some(Edit::Move(index, 1)),
                index + 1 < places.folders.len(),
            ),
            (
                "remove",
                "icons/minus.svg",
                crate::msg::desk::PLACES_REMOVE,
                Some(Edit::Remove(index)),
                true,
            ),
        ] {
            let enabled = ready && allowed;
            row = row.child(
                self.shelf_tool(
                    format!("fb-place-{id}-{index}"),
                    icon,
                    self.tr(tip),
                    enabled,
                    false,
                )
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |view, _, window, cx| {
                        if !stamp.current(view) || !view.shelf.places.managing {
                            return;
                        }
                        if let Some(edit) = edit.clone() {
                            view.place_job(Some(edit), cx);
                        } else {
                            view.start_alias(index, window, cx);
                        }
                    }))
                }),
            );
        }
        row
    }
}

#[derive(Clone)]
enum Command {
    Open(PathBuf),
    Reload,
    Current,
    Pick,
    Manage,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_keep_order_aliases_and_detached_media_across_restarts() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("profile").join("file-places.json");
        let one = home.path().join("DJ 显示");
        let two = home.path().join("Lights");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        assert_eq!(load(&db).unwrap(), Vec::<Favorite>::new());
        let first = save(&db, &[], Edit::Add(one.clone())).unwrap();
        let both = save(&db, &first, Edit::Add(two.clone())).unwrap();
        assert_eq!(
            save(&db, &both, Edit::Add(one.join("."))),
            Err(Problem::Duplicate)
        );

        // No stat, canonicalization or cleanup pass on unrelated edits.
        fs::rename(&one, home.path().join("detached")).unwrap();
        let renamed = save(&db, &both, Edit::Rename(0, "  开场 🪩  ".into())).unwrap();
        let moved = save(&db, &renamed, Edit::Move(0, 1)).unwrap();
        assert_eq!(load(&db).unwrap(), moved);
        assert_eq!(moved[1].label(), "开场 🪩");
        assert_eq!(moved[1].path, one);
        assert_eq!(moved[0].label(), "Lights");
        let reset = save(&db, &moved, Edit::Rename(1, " ".into())).unwrap();
        assert_eq!(reset[1].label(), "DJ 显示");
        let removed = save(&db, &reset, Edit::Remove(0)).unwrap();
        assert_eq!(load(&db).unwrap(), removed);
        assert_eq!(removed, first);
        assert!(two.is_dir());
    }

    #[test]
    fn stale_window_or_bad_format_cannot_replace_the_original() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("file-places.json");
        let first = save(&db, &[], Edit::Add(home.path().to_owned())).unwrap();
        let changed = save(&db, &first, Edit::Rename(0, "Main".into())).unwrap();
        assert_eq!(save(&db, &first, Edit::Remove(0)), Err(Problem::Changed));
        assert_eq!(load(&db).unwrap(), changed);
        for bad in [
            br#"{"version":2,"folders":[]}"#.to_vec(),
            br#"{"version":1,"folders":[{"path":"relative"}]}"#.to_vec(),
            br#"{"version":1,"folders":["#.to_vec(),
            vec![b' '; MAX_BYTES as usize + 1],
        ] {
            fs::write(&db, &bad).unwrap();
            assert_eq!(load(&db), Err(Problem::Read));
            assert_eq!(save(&db, &first, Edit::Remove(0)), Err(Problem::Read));
            assert_eq!(fs::read(&db).unwrap(), bad);
        }
    }

    #[test]
    fn invalid_alias_paths_and_stale_indices_have_no_side_effects() {
        let mut favorites = vec![Favorite {
            path: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            alias: None,
        }];
        let original = favorites.clone();
        for bad in ["Line\nBreak", "Trick\u{202e}", &"a".repeat(33)] {
            assert_eq!(
                apply(&mut favorites, Edit::Rename(0, bad.into())),
                Err(Problem::Alias)
            );
        }
        for edit in [
            Edit::Move(0, -1),
            Edit::Move(0, 1),
            Edit::Remove(1),
            Edit::Rename(1, "X".into()),
        ] {
            assert_eq!(apply(&mut favorites, edit), Err(Problem::Changed));
        }
        for path in [
            "relative",
            "//server/media",
            r"\\server\share",
            r"C:relative",
        ] {
            assert_eq!(
                apply(&mut favorites, Edit::Add(path.into())),
                Err(Problem::Invalid)
            );
        }
        assert_eq!(favorites, original);
        #[cfg(windows)]
        assert!(same_folder(
            Path::new(r"D:\Show\DJ"),
            Path::new("d:/show/dj/")
        ));
    }
}
