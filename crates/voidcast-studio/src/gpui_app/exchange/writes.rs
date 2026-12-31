//! A picker can be cancelled on leaving F7. Once a write starts, leaving F7
//! only detaches its navigation: the receipt and updated catalog must survive.
use super::*;

#[derive(Default)]
pub(super) enum Writes {
    #[default]
    Idle,
    Saving {
        attached: bool,
    },
    Receipt {
        message: String,
        failed: bool,
    },
}

impl Writes {
    pub(super) fn busy(&self) -> bool {
        matches!(self, Self::Saving { .. })
    }

    pub(super) fn begin(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        *self = Self::Saving { attached: true };
        true
    }

    pub(super) fn detach(&mut self) {
        if let Self::Saving { attached } = self {
            *attached = false;
        }
    }

    // No second writer can start until the sole worker's result is consumed.
    fn finish(&mut self, visible: bool, message: &str, failed: bool, pack: bool) -> bool {
        let Self::Saving { attached } = self else {
            return false;
        };
        let active = visible && *attached;
        *self = if !active || (failed && !pack) {
            Self::Receipt {
                message: message.to_owned(),
                failed,
            }
        } else {
            Self::Idle
        };
        active
    }
}

impl Exchange {
    pub(in crate::gpui_app) fn writing(&self) -> bool {
        self.writes.busy()
    }

    pub(super) fn files_busy(&self) -> bool {
        self.importing.busy() || self.writing()
    }
}

pub(super) enum LookChange {
    Save(Look),
    Import(Vec<Look>),
    Favorite(usize),
    Delete(usize),
    Export(usize, PathBuf),
}

impl LookChange {
    fn apply(
        self,
        library: &mut CommunityLibrary,
        en: bool,
    ) -> Result<(Option<usize>, String), String> {
        let t = |zh: &'static str, english: &'static str| if en { english } else { zh };
        let note = match self {
            Self::Save(look) => {
                let index = library.add(look)?;
                return Ok((
                    Some(index),
                    crate::msg::with(crate::msg::exchange::SAVED_LOCALLY_NOT_PUBLISHED, t).into(),
                ));
            }
            Self::Import(items) => {
                let total = items.len();
                let (index, added) = library.import_group(items)?;
                let duplicates = total - added;
                let message = crate::msg::exchange::ADDED_ALREADY_LIBRARY!(en, added = added, duplicates = duplicates);
                return Ok((Some(index), message));
            }
            Self::Favorite(index) => {
                if library.toggle_favorite(index)? {
                    crate::msg::with(crate::msg::exchange::LOOK_ADDED_FAVORITES, t)
                } else {
                    crate::msg::with(crate::msg::exchange::REMOVED_FROM_FAVORITES, t)
                }
            }
            Self::Delete(index) => {
                library.remove(index)?;
                crate::msg::with(crate::msg::exchange::REMOVED_FROM_LIBRARY, t)
            }
            Self::Export(index, path) => {
                if user_files::protected(&path) {
                    return Err(crate::msg::with(crate::msg::exchange::EXPORT_LOOK_OUTSIDE_APPLICATION_FOLDER, t)
                    .into());
                }
                library.export_file(index, path)?;
                crate::msg::with(crate::msg::exchange::GENERATOR_LOOK_EXPORTED, t)
            }
        };
        Ok((None, note.into()))
    }
}

impl VoidCastStudioView {
    pub(super) fn exchange_active(&self) -> bool {
        self.drawer == Some(Drawer::Community)
            && self.workspace.mode == StudioMode::Authoring
            && !self.show_guard.reviewing()
            && self.preflight.is_none()
            && !self.emergency_cut_latched
    }

    pub(super) fn finish_exchange_write(
        &mut self,
        pack: Option<u64>,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = pack.map_or(!self.exchange.packs.open, |rev| {
            self.exchange.packs.complete(rev)
        });
        let failed = result.is_err();
        let message = result.unwrap_or_else(|e| e);
        let visible = current && self.exchange_active();
        let active = self
            .exchange
            .writes
            .finish(visible, &message, failed, pack.is_some());
        if pack.is_some() && current {
            if failed {
                self.exchange.packs.issue(message.clone());
            } else {
                self.exchange.packs.done(message.clone());
            }
        }
        if !active || pack.is_none() || !failed {
            self.flash(message);
        }
        cx.notify();
        active && !failed
    }

    pub(super) fn commit_look(
        &mut self,
        change: LookChange,
        from_pack: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.exchange_active()
            || self.exchange.packs.open != from_pack
            || self.exchange.importing.busy()
            || !self.exchange.writes.begin()
        {
            return;
        }
        let pack = from_pack.then(|| self.exchange.packs.request());
        let project = self.workspace.arena.project_generation;
        let deleted = if let LookChange::Delete(i) = &change {
            Some(*i)
        } else {
            None
        };
        let mut library = self.exchange.library.clone();
        let en = self.prefs.english;
        self.exchange.confirm = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    change
                        .apply(&mut library, en)
                        .map(|(index, message)| (library, index, message))
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                let x = &mut this.exchange;
                if this.workspace.arena.project_generation != project {
                    x.writes.detach();
                }
                let mut target = None;
                let receipt = result.map(|(library, index, message)| {
                    x.library = library;
                    target = index;
                    // Deletion shifts local indices. Preserve a different selection
                    // after navigation, and never carry an old confirmation across.
                    if let Some(i) = deleted {
                        if !matches!(x.tab, Tab::Team | Tab::Create) {
                            x.selected = after_delete(x.selected, i);
                            x.confirm = None;
                            x.zoom = None;
                        }
                    }
                    message
                });
                if this.finish_exchange_write(pack, receipt, cx) {
                    if let Some(i) = target {
                        if from_pack {
                            this.exchange.packs.dismiss();
                        }
                        this.show_local(i, window, cx);
                    }
                }
            });
        })
        .detach();
    }
}

fn after_delete(selected: usize, removed: usize) -> usize {
    match selected.cmp(&removed) {
        std::cmp::Ordering::Greater => selected - 1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Less => selected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_and_reopening_f7_detaches_navigation_not_the_committed_writer() {
        let mut state = Writes::default();
        assert!(state.begin());
        state.detach();
        state.detach();
        assert!(state.busy());
        assert!(!state.begin());
        assert!(!state.finish(true, "read-only", true, true));
        assert!(!state.busy());
        assert!(matches!(&state,Writes::Receipt { message,failed:true } if message=="read-only"));
        assert!(state.begin());
        assert!(state.finish(true, "ok", false, true));
        assert!(matches!(state, Writes::Idle));
    }

    #[test]
    fn closing_a_package_or_switching_project_keeps_the_receipt() {
        let mut state = Writes::default();
        assert!(state.begin());
        assert!(!state.finish(false, "saved", false, true));
        assert!(matches!(&state,Writes::Receipt { message,failed:false } if message=="saved"));
        assert!(state.begin());
        assert!(state.finish(true, "no space", true, false));
        assert!(matches!(&state,Writes::Receipt { message,failed:true } if message=="no space"));
    }

    #[test]
    fn catalog_updates_survive_reopen_and_stale_workers_cannot_replace_later_items() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalog = CommunityLibrary::open(dir.path());
        let mut look = catalog.entries()[0].clone();
        look.name = "F7 save".into();
        let i = LookChange::Save(look.clone())
            .apply(&mut catalog, false)
            .unwrap()
            .0
            .unwrap();
        let mut stale = catalog.clone();
        assert_eq!(
            LookChange::Import(vec![look.clone()])
                .apply(&mut catalog, true)
                .unwrap()
                .0,
            Some(i)
        );
        LookChange::Favorite(i).apply(&mut catalog, true).unwrap();
        assert!(LookChange::Delete(i).apply(&mut stale, true).is_err());
        let catalog = CommunityLibrary::open(dir.path());
        assert_eq!(catalog.entries()[i], look);
        assert!(catalog.is_favorite(i));
        assert_eq!(after_delete(i + 1, i), i);
        assert_eq!(after_delete(i, i), 0);
        assert_eq!(after_delete(i, i + 1), i);
    }

    #[test]
    fn failed_look_export_preserves_existing_file_and_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalog = CommunityLibrary::open(dir.path());
        let before = catalog.entries().to_vec();
        let path = dir.path().join("mine.voidlook.json");
        std::fs::write(&path, b"keep").unwrap();
        assert!(
            LookChange::Export(0, path.clone())
                .apply(&mut catalog, false)
                .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
        assert_eq!(catalog.entries(), before);
    }
}
