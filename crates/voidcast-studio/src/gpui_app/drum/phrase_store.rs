//! A book exposes only committed gestures. Show edits update the workspace;
//! local edits become visible only after the disk replacement succeeds.
use crate::real_midi::DrumPhrase;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

mod disk;
mod project;
#[cfg(test)]
mod tests;

const SLOTS: usize = 4;
const FILE: &str = "drum-phrases-v1.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gpui_app) enum StoreError {
    Disabled,
    InvalidSlot,
    Unchanged,
    Busy,
    InUse,
    Read,
    Format,
    Conflict,
    Write,
}

impl StoreError {
    pub fn label(self, en: bool) -> &'static str {
        let (zh, english) = match self {
            Self::Disabled => crate::msg::performance::FAVORITES_ARE_OFF_SESSION,
            Self::InvalidSlot => crate::msg::performance::CHOOSE_D,
            Self::Unchanged => crate::msg::performance::NO_CHANGE_FAVORITES,
            Self::Busy => crate::msg::performance::SAVING_FAVORITES,
            Self::InUse => crate::msg::performance::ANOTHER_WINDOW_SAVING_TRY_AGAIN_SHORTLY,
            Self::Read => crate::msg::performance::CANT_READ_FAVORITES_CHECK_FOLDER_REFRESH,
            Self::Format => {
                crate::msg::performance::DAMAGED_INCOMPATIBLE_FAVORITES_FILE_LEFT_INTACT
            }
            Self::Conflict => crate::msg::performance::FAVORITES_CHANGED_REFRESH_TRY_AGAIN,
            Self::Write => crate::msg::performance::NOT_SAVED_CHECK_DISK_SPACE_PERMISSIONS,
        };
        if en {
            english
        } else {
            zh
        }
    }

    fn requires_reload(self) -> bool {
        matches!(self, Self::Read | Self::Format | Self::Conflict)
    }
}

struct Pending {
    slot: usize,
    writer: JoinHandle<Result<disk::Snapshot, StoreError>>,
}

/// Default is intentionally inert (e.g. captures). The caller supplies Studio's
/// profile directory, including its separate Practice root when applicable.
#[derive(Default)]
pub(in crate::gpui_app) struct PhraseBook {
    show: Option<Box<project::Shelf>>,
    path: Option<PathBuf>,
    committed: Arc<disk::Snapshot>,
    pending: Option<Pending>,
    error: Option<StoreError>,
}

impl PhraseBook {
    pub fn load(home: &Path) -> Self {
        let mut book = Self {
            show: None,
            path: Some(home.join(FILE)),
            committed: Arc::default(),
            pending: None,
            error: None,
        };
        let _ = book.reload();
        book
    }

    pub fn get(&self, slot: usize) -> Option<&DrumPhrase> {
        if let Some(show) = &self.show {
            return show.get(slot);
        }
        self.committed.slots.get(slot)?.as_ref()
    }

    pub fn pending(&self) -> Option<usize> {
        self.pending.as_ref().map(|job| job.slot)
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn error(&self) -> Option<StoreError> {
        self.error
    }

    pub fn writable(&self) -> bool {
        self.in_show()
            || (self.path.is_some()
                && !self.busy()
                && !self.error.is_some_and(StoreError::requires_reload))
    }

    pub fn reload(&mut self) -> Result<(), StoreError> {
        if self.busy() {
            return Err(StoreError::Busy);
        }
        let path = self.path.as_deref().ok_or(StoreError::Disabled)?;
        self.accept(disk::read(path))
    }

    // None clears just the selected slot. No automatic retry: the user must
    // see the current book before choosing to replace a changed favorite.
    pub fn submit(&mut self, slot: usize, value: Option<DrumPhrase>) -> Result<(), StoreError> {
        if self.busy() {
            return Err(StoreError::Busy);
        }
        if let Some(error) = self.error.filter(|e| e.requires_reload()) {
            return Err(error);
        }
        let path = self.path.clone().ok_or(StoreError::Disabled)?;
        if slot >= SLOTS {
            return Err(StoreError::InvalidSlot);
        }
        if self.get(slot) == value.as_ref() {
            return Err(StoreError::Unchanged);
        }
        let committed = Arc::clone(&self.committed);
        let writer = thread::Builder::new()
            .name("fx-favorites".into())
            .spawn(move || disk::commit(&path, &committed, slot, value))
            .map_err(|_| {
                self.error = Some(StoreError::Write);
                StoreError::Write
            })?;
        self.error = None;
        self.pending = Some(Pending { slot, writer });
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<usize, StoreError>> {
        if !self.pending.as_ref()?.writer.is_finished() {
            return None;
        }
        let job = self.pending.take()?;
        let result = job.writer.join().unwrap_or(Err(StoreError::Write));
        Some(self.accept(result).map(|()| job.slot))
    }

    fn accept(&mut self, result: Result<disk::Snapshot, StoreError>) -> Result<(), StoreError> {
        self.error = result.as_ref().err().copied();
        self.committed = Arc::new(result?);
        Ok(())
    }
}

impl Drop for PhraseBook {
    fn drop(&mut self) {
        // Normally polled before closing. Don't detach an explicit write on
        // other teardown paths; the writer never waits on a UI callback.
        if let Some(job) = self.pending.take() {
            let _ = job.writer.join();
        }
    }
}
