//! A file picker never applies a preset. Imports end in the same save-as form
//! as a hand-built rack. The bank is written off the UI thread as a transaction.
use super::*;
use std::io::{self, ErrorKind};

pub(super) enum Change {
    Add(Entry),
    Remove(usize),
    Reload,
}

pub(super) fn taken(name: &str, entries: &[Entry]) -> bool {
    let lower = name.trim().to_lowercase();
    entries.iter().any(|e| e.name.to_lowercase() == lower)
}

pub(super) fn unique(base: &str, entries: &[Entry]) -> String {
    if !taken(base, entries) {
        return base.to_owned();
    }
    let mut i = 2;
    loop {
        let name = numbered_preset_name(base, i);
        if !taken(&name, entries) {
            return name;
        }
        i += 1;
    }
}

fn edit(path: PathBuf, expected: &[Entry], change: Change) -> io::Result<Library> {
    let mut bank = Library::open(path);
    if bank.load_error().is_some() {
        return Err(ErrorKind::InvalidData.into());
    }
    // F7 and other instances can have changed the bank since a list was painted.
    // Bank checks once more under its sidecar lock at the actual commit.
    if !matches!(change, Change::Reload) && bank.entries() != expected {
        return Err(ErrorKind::WouldBlock.into());
    }
    match change {
        Change::Reload => (),
        Change::Add(entry) => bank.save_new(entry)?,
        Change::Remove(index) => bank.remove(index)?,
    }
    Ok(bank)
}

fn is_preset(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("voidfx"))
}

fn suggested(name: &str) -> String {
    let clean = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>();
    format!("VoidCast-{}.voidfx", clean.trim())
}

fn export(entry: &Entry, mut path: PathBuf) -> io::Result<()> {
    if path.extension().is_none() {
        path.set_extension("voidfx");
    }
    if !is_preset(&path) {
        return Err(ErrorKind::InvalidInput.into());
    }
    if user_files::protected(&path) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    entry.export(&path)
}

impl VoidCastStudioView {
    fn fx_file_error(&self, error: io::Error, bank: bool) -> &'static str {
        match error.kind() {
            ErrorKind::AlreadyExists => {
                self.tr(crate::msg::effects::ALREADY_EXISTS_CHOOSE_NEW_NAME)
            }
            ErrorKind::StorageFull if bank => self.tr(crate::msg::effects::LIBRARY_FULL_REMOVE_PRESET_FIRST),
            ErrorKind::WouldBlock if bank => self.tr(crate::msg::effects::LIBRARY_CHANGED_REFRESH_TRY_AGAIN),
            ErrorKind::InvalidData if bank => self.tr(crate::msg::effects::CANNOT_READ_LIBRARY_FILE_LEFT_INTACT),
            ErrorKind::InvalidInput => self.tr(crate::msg::effects::CHOOSE_VOIDFX_FILE),
            ErrorKind::InvalidData => {
                self.tr(crate::msg::effects::INVALID_INCOMPATIBLE_PRESET)
            }
            ErrorKind::PermissionDenied => self.tr(crate::msg::effects::ACCESS_DENIED_CHOOSE_ANOTHER_FOLDER),
            _ => self.tr(crate::msg::effects::FILE_UNAVAILABLE_CHECK_FOLDER_FREE_SPACE),
        }
    }

    pub(super) fn shelf_write(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.fx_shelf.io {
            return;
        }
        let message = match &change {
            Change::Add(_) => self.tr(crate::msg::effects::SAVED_MY_PRESETS),
            Change::Remove(_) => self.tr(crate::msg::effects::REMOVED_FROM_MY_PRESETS),
            Change::Reload => self.tr(crate::msg::effects::MY_PRESETS_REFRESHED),
        };
        let new_item = matches!(change, Change::Add(_));
        let page = self.fx_shelf.page;
        let revision = self.fx_shelf.revision;
        self.edit_shelf(change, cx, move |this, result, _| match result {
            Ok(()) => {
                if this.fx_shelf.revision == revision {
                    this.fx_shelf.name = None;
                    if new_item {
                        this.fx_shelf.reset_list();
                        this.fx_shelf.local = true;
                    } else {
                        this.fx_shelf.navigate(page, None);
                    }
                }
                this.flash(message);
            }
            Err(e) => this.flash(this.fx_file_error(e, true)),
        });
    }

    // F7 shares the bank writer and conflict checks. It never owns or closes
    // an FX name form, a comparison, or a live trial.
    pub(in crate::gpui_app) fn save_pack_preset(
        &mut self,
        entry: Entry,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<(), String>, &mut Context<Self>) + 'static,
    ) {
        if self.fx_shelf.busy() {
            let msg = self.tr(crate::msg::shared::FINISH_EDITING_PRESET_FIRST);
            done(self, Err(msg.into()), cx);
            return;
        }
        self.edit_shelf(Change::Add(entry), cx, move |this, result, cx| {
            if result.is_ok() && this.fx_shelf.local {
                this.fx_shelf.navigate(this.fx_shelf.page, None);
            }
            let result = result.map_err(|e| {
                if e.kind() == ErrorKind::AlreadyExists {
                    this.tr(crate::msg::effects::PRESET_NAME_ALREADY_EXISTS_NOTHING_REPLACED)
                    .into()
                } else {
                    this.fx_file_error(e, true).into()
                }
            });
            done(this, result, cx);
        });
    }

    fn edit_shelf(
        &mut self,
        change: Change,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, io::Result<()>, &mut Context<Self>) + 'static,
    ) {
        let expected = self.fx_library.entries().to_vec();
        self.fx_shelf.io = true;
        self.fx_shelf.writing = !matches!(change, Change::Reload);
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { edit(studio_dir().join("fx-library.json"), &expected, change) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.fx_shelf.io = false;
                this.fx_shelf.writing = false;
                let result = result.map(|bank| {
                    this.fx_library = bank;
                    this.fx_shelf.local_cards.take();
                });
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn import_voidfx(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.fx_shelf.busy() || !self.shelf_editable(key) {
            return;
        }
        self.fx_shelf.io = true;
        let revision = self.fx_shelf.revision;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: false,
            prompt: Some(self.tr(crate::msg::effects::CHOOSE_VOIDFX_PRESET).into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = match choice.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    cx.background_executor()
                        .spawn(async move {
                            if !is_preset(&paths[0]) {
                                return Err(io::Error::from(ErrorKind::InvalidInput));
                            }
                            Entry::open(&paths[0]).map(Some)
                        })
                        .await
                }
                Ok(Ok(_)) => Ok(None),
                _ => Err(ErrorKind::Other.into()),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.fx_shelf.io = false;
                cx.notify();
                if this.fx_shelf.revision != revision || !this.shelf_editable(key) {
                    return;
                }
                match result {
                    Ok(Some(entry)) => match entry.rack() {
                        Ok(rack) => {
                            let name = unique(&entry.name, this.fx_library.entries());
                            this.shelf_name(key, None, rack, name, window, cx);
                        }
                        Err(e) => this.flash(this.fx_file_error(e, false)),
                    },
                    Ok(None) => (),
                    Err(e) => this.flash(this.fx_file_error(e, false)),
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn export_voidfx(&mut self, key: Key, card: &Card, cx: &mut Context<Self>) {
        if self.fx_shelf.busy()
            || !self.shelf_editable(key)
            || !card.current(self.fx_library.entries())
        {
            return;
        }
        let Ok(entry) = Entry::create(card.name(self.locale), &card.rack) else {
            return;
        };
        self.fx_shelf.io = true;
        let default = suggested(&entry.name);
        let choice = cx.prompt_for_new_path(&self.export_folder(), Some(&default));
        let revision = self.fx_shelf.revision;
        cx.spawn(async move |view, cx| {
            let result = match choice.await {
                Ok(Ok(Some(path))) => {
                    let still_open = view.update(cx, |this, _| {
                        let current =
                            this.fx_shelf.revision == revision && this.shelf_editable(key);
                        this.fx_shelf.writing = current;
                        current
                    });
                    if matches!(still_open, Ok(true)) {
                        cx.background_executor()
                            .spawn(async move { export(&entry, path).map(Some) })
                            .await
                    } else {
                        Ok(None)
                    }
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(ErrorKind::Other.into()),
            };
            let _ = view.update(cx, |this, cx| {
                this.fx_shelf.io = false;
                this.fx_shelf.writing = false;
                match result {
                    Ok(Some(())) => this.flash(this.tr(crate::msg::effects::EXPORTED_VOIDFX)),
                    Ok(None) => (),
                    Err(e) => this.flash(this.fx_file_error(e, false)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> Entry {
        Entry::create(name, &vec![crate::fx::new_slot(0).unwrap()]).unwrap()
    }

    #[test]
    fn imported_names_are_unique_even_at_the_character_limit() {
        let base = "夜".repeat(48);
        let named = vec![entry(&base), entry("ENCORE")];
        let next = unique(&base, &named);
        assert!(next.ends_with(" 2"));
        assert_eq!(next.chars().count(), 48);
        assert_eq!(unique("encore", &named), "encore 2");
        assert_eq!(Path::new(&suggested("../../Set:2")).components().count(), 1);
    }

    #[test]
    fn export_adds_suffix_without_overwriting_and_import_requires_a_real_preset() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("night");
        export(&entry("A"), path.clone()).unwrap();
        let file = path.with_extension("voidfx");
        assert!(is_preset(&file));
        assert!(is_preset(&path.with_extension("VOIDFX")));
        assert!(!is_preset(&path.with_extension("voidpkg")));
        assert!(export(&entry("B"), file.clone()).is_err());
        assert!(export(&entry("B"), path.with_extension("json")).is_err());
        assert_eq!(Entry::open(&file).unwrap(), entry("A"));
    }

    #[test]
    fn package_install_respects_same_name_and_stale_bank_without_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("fx-library.json");
        let bank = edit(path.clone(), &[], Change::Add(entry("Evening"))).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(
            matches!(edit(path.clone(),bank.entries(),Change::Add(entry("Evening"))),Err(e) if e.kind()==ErrorKind::AlreadyExists)
        );
        assert!(
            matches!(edit(path.clone(),&[],Change::Add(entry("Night"))),Err(e) if e.kind()==ErrorKind::WouldBlock)
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_second_writer_cannot_shift_a_pending_removal_to_a_different_item() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("library.json");
        let first = edit(path.clone(), &[], Change::Add(entry("A"))).unwrap();
        let bank = edit(path.clone(), first.entries(), Change::Add(entry("B"))).unwrap();
        assert!(
            matches!(edit(path.clone(),first.entries(),Change::Remove(0)),Err(e) if e.kind() == ErrorKind::WouldBlock)
        );
        let read = edit(path.clone(), &[], Change::Reload).unwrap();
        assert_eq!(read.entries(), bank.entries());
        let done = edit(path, read.entries(), Change::Remove(1)).unwrap();
        assert_eq!(done.entries(), &[entry("B")]);
    }
}
