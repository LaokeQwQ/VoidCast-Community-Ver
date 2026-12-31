use super::{DrumPhrase, StoreError, SLOTS};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

const VERSION: u32 = 1;
// Four dense 384-tick gestures, eight pads, three velocities per pad.
const MAX_BYTES: u64 = 256 * 1024;
type Slots = [Option<DrumPhrase>; SLOTS];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    slots: Slots,
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) slots: Slots,
    // Missing and an explicitly emptied book are distinct revisions.
    original: Option<Vec<u8>>,
}

fn local_file(path: &Path) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    if !crate::smart_assist::portable::local_mount(path) {
        return false;
    }
    path.is_absolute() && crate::resolume::plain_path(path)
}

pub(super) fn read(path: &Path) -> Result<Snapshot, StoreError> {
    if !local_file(path) {
        return Err(StoreError::Read);
    }
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Snapshot::default()),
        Ok(m) if m.is_file() => m,
        _ => return Err(StoreError::Read),
    };
    if meta.len() > MAX_BYTES {
        return Err(StoreError::Format);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| StoreError::Read)?;
    // serde also accepts a positional tuple for a struct; only our named
    // object schema is a book, never try to salvage individual entries.
    if bytes.len() as u64 > MAX_BYTES
        || bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    {
        return Err(StoreError::Format);
    }
    let book: Document = serde_json::from_slice(&bytes).map_err(|_| StoreError::Format)?;
    if book.version != VERSION {
        return Err(StoreError::Format);
    }
    Ok(Snapshot {
        slots: book.slots,
        original: Some(bytes),
    })
}

pub(super) fn commit(
    path: &Path,
    expected: &Snapshot,
    slot: usize,
    value: Option<DrumPhrase>,
) -> Result<Snapshot, StoreError> {
    let dir = path.parent().ok_or(StoreError::Write)?;
    let lock_path = path.with_extension("lock");
    if !local_file(&lock_path) {
        return Err(StoreError::Write);
    }
    fs::create_dir_all(dir).map_err(|_| StoreError::Write)?;
    // Lock a stable sibling, not the JSON inode that is replaced on save.
    // Never unlink the lock: a second instance must see the same file.
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|_| StoreError::Write)?;
    lock.try_lock().map_err(|err| match err {
        fs::TryLockError::WouldBlock => StoreError::InUse,
        _ => StoreError::Write,
    })?;

    let mut book = Document {
        version: VERSION,
        slots: expected.slots.clone(),
    };
    *book.slots.get_mut(slot).ok_or(StoreError::InvalidSlot)? = value;
    let bytes = serde_json::to_vec(&book).map_err(|_| StoreError::Write)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(StoreError::Write);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| StoreError::Write)?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|_| StoreError::Write)?;

    // Revalidate even if the window opened on an empty directory. An older
    // instance may never replace another's edits or a newer file format.
    if read(path)?.original != expected.original {
        return Err(StoreError::Conflict);
    }
    if expected.original.is_none() {
        tmp.persist_noclobber(path).map_err(|err| {
            if err.error.kind() == io::ErrorKind::AlreadyExists {
                StoreError::Conflict
            } else {
                StoreError::Write
            }
        })?;
    } else {
        tmp.persist(path).map_err(|_| StoreError::Write)?;
    }
    Ok(Snapshot {
        slots: book.slots,
        original: Some(bytes),
    })
}
