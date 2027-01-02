//! The lock belongs to a *desk generation*, not to an original file path.
//! Holding it excludes a second Studio window, including one in this process.
//! A crash releases it with the marker still empty; closing normally appends
//! one byte. Never infer a crash from a PID, elapsed time or original mtime.
use super::record;
use crate::resolume::{is_link, plain_path};
use crate::show_file::LoadedShow;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use tempfile::NamedTempFile;

const KEEP: usize = 3;
const MAX_COPIES: usize = 16;
const MAX_BYTES: u64 = crate::show_limits::MAX_BYTES + record::OVERHEAD as u64;
const MARKER: &str = "session.lock";
const PREFIX: &str = "desk-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopyInfo {
    serial: u64,
    crc: u32,
    pub title: String,
    pub stamp: u64,
    pub version: u16,
    pub clips: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    dir: PathBuf,
    pub copies: Vec<CopyInfo>,
    pub damaged: bool,
}

#[path = "order.rs"]
mod order;
pub(super) use order::{discover, next_page, Index};

fn invalid() -> io::Error {
    ErrorKind::InvalidData.into()
}

fn local(path: &Path) -> io::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    if !crate::smart_assist::portable::local_mount(path) {
        return Err(invalid());
    }
    if !path.is_absolute() || !plain_path(path) {
        return Err(invalid());
    }
    Ok(())
}

fn regular(path: &Path) -> io::Result<u64> {
    local(path)?;
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() || is_link(&m) {
        return Err(invalid());
    }
    Ok(m.len())
}

fn load(dir: &Path, serial: u64) -> io::Result<(CopyInfo, Vec<u8>)> {
    let path = file(dir, serial);
    if regular(&path)? > MAX_BYTES {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let r = record::decode(&bytes).ok_or_else(invalid)?;
    let (version, clips) = LoadedShow::inspect_recovery(r.data).map_err(|_| invalid())?;
    Ok((
        CopyInfo {
            serial,
            crc: r.crc,
            title: r.title.to_owned(),
            stamp: r.stamp,
            version,
            clips,
        },
        r.data.to_vec(),
    ))
}

fn file(dir: &Path, serial: u64) -> PathBuf {
    dir.join(format!("{serial:016x}.vcr"))
}

fn is_session(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(PREFIX))
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}

struct Lease {
    dir: PathBuf,
    marker: File,
}

impl Lease {
    fn create(root: &Path) -> io::Result<Self> {
        local(root)?;
        fs::create_dir_all(root)?;
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(16)
            .tempdir_in(root)?;
        let marker = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.path().join(MARKER))?;
        marker.try_lock()?;
        Ok(Self {
            dir: dir.keep(),
            marker,
        })
    }

    fn acquire(dir: &Path) -> io::Result<Option<Self>> {
        if !is_session(dir) {
            return Err(invalid());
        }
        let path = dir.join(MARKER);
        if regular(&path)? > 1 {
            return Err(invalid());
        }
        let marker = File::options().read(true).write(true).open(path)?;
        match marker.try_lock() {
            Ok(()) => Ok(Some(Self {
                dir: dir.to_owned(),
                marker,
            })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn closed(&self) -> io::Result<bool> {
        if self.marker.metadata()?.len() == 0 {
            return Ok(false);
        }
        let mut value = [0u8];
        (&self.marker).read_exact(&mut value)?;
        if value != [b'X'] {
            return Err(invalid());
        }
        Ok(true)
    }

    fn dismiss(&self) -> io::Result<()> {
        (&self.marker).write_all(b"X")
    }

    fn serials(&self) -> io::Result<Vec<u64>> {
        local(&self.dir)?;
        let mut ids = Vec::new();
        for (index, entry) in fs::read_dir(&self.dir)?.enumerate() {
            if index >= 64 {
                return Err(invalid());
            }
            let path = entry?.path();
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| u64::from_str_radix(s, 16).ok())
            else {
                continue;
            };
            if path == file(&self.dir, id) {
                ids.push(id);
            }
        }
        if ids.len() > MAX_COPIES {
            return Err(invalid());
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    fn inspect(&self) -> io::Result<Entry> {
        let mut entry = Entry {
            dir: self.dir.clone(),
            copies: Vec::new(),
            damaged: false,
        };
        for id in self.serials()? {
            match load(&self.dir, id) {
                Ok((info, _)) => entry.copies.push(info),
                Err(_) => entry.damaged = true,
            }
        }
        Ok(entry)
    }

    // Do not recurse, follow links or unlink an unfamiliar file, even inside
    // our own directory. A cleanup failure cannot resurrect a dismissed desk.
    fn cleanup(self) -> io::Result<()> {
        for id in self.serials()? {
            if load(&self.dir, id).is_ok() {
                fs::remove_file(file(&self.dir, id))?;
            }
        }
        if fs::read_dir(&self.dir)?.count() == 1 {
            fs::remove_file(self.dir.join(MARKER))?;
            drop(self.marker);
            fs::remove_dir(self.dir)?;
        }
        Ok(())
    }

    fn save(&self, title: &str, data: &[u8]) -> io::Result<u64> {
        LoadedShow::inspect_recovery(data).map_err(|_| invalid())?;
        let ids = self.serials()?;
        if ids.len() >= MAX_COPIES {
            return Err(invalid());
        }
        let next = ids
            .first()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(invalid)?;
        let bytes = record::encode(title, data);
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(file(&self.dir, next))
            .map_err(|err| err.error)?;
        let (info, verified) = load(&self.dir, next)?;
        if verified != data || record::decode(&bytes).ok_or_else(invalid)?.crc != info.crc {
            return Err(invalid());
        }
        // Only verified generations count. Never evict a good copy because a
        // corrupt or future-version file happened to sort above it.
        if ids.len() >= KEEP {
            for old in self.inspect()?.copies.into_iter().skip(KEEP) {
                fs::remove_file(file(&self.dir, old.serial))?;
            }
        }
        Ok(info.stamp)
    }
}

fn inspect_dir(dir: &Path) -> io::Result<Option<Entry>> {
    let Some(lease) = Lease::acquire(dir)? else {
        return Ok(None);
    };
    if lease.closed()? {
        lease.cleanup()?;
        return Ok(None);
    }
    let entry = lease.inspect()?;
    if entry.copies.is_empty() {
        if entry.damaged {
            return Err(invalid());
        }
        // A crash (or a cancelled first write) before publishing a record.
        lease.cleanup()?;
        return Ok(None);
    }
    Ok(Some(entry))
}

// Recheck the exact selection while holding the exclusive handle. The menu
// snapshot is never a capability to modify a different revision.
fn selected(row: &Entry) -> io::Result<Lease> {
    let lease = Lease::acquire(&row.dir)?.ok_or(ErrorKind::WouldBlock)?;
    if lease.closed()? || &lease.inspect()? != row {
        return Err(invalid());
    }
    Ok(lease)
}

pub(super) fn discard(row: &Entry) -> io::Result<()> {
    let lease = selected(row)?;
    lease.dismiss()?;
    lease.cleanup()
}

pub(super) fn restore(row: &Entry) -> io::Result<(Session, LoadedShow)> {
    let lease = selected(row)?;
    let expected = row.copies.first().ok_or_else(invalid)?;
    let (checked, data) = load(&row.dir, expected.serial)?;
    if &checked != expected {
        return Err(invalid());
    }
    let show = LoadedShow::from_recovery(&row.dir, data).map_err(|_| invalid())?;
    Ok((
        Session {
            lease: OnceLock::from(lease),
            ..Default::default()
        },
        show,
    ))
}

/// One writer per view, one fresh token per open/save/reset. The token is
/// shared only with its own outstanding writer, never the following project.
#[derive(Default)]
pub(super) struct Session {
    lease: OnceLock<Lease>,
    retired: AtomicBool,
}

impl Session {
    pub(super) fn save(&self, root: &Path, title: &str, data: &[u8]) -> io::Result<u64> {
        if self.retired.load(Ordering::SeqCst) {
            return Err(invalid());
        }
        if self.lease.get().is_none() {
            self.lease
                .set(Lease::create(root)?)
                .map_err(|_| invalid())?;
        }
        let lease = self.lease.get().ok_or_else(invalid)?;
        if self.retired.load(Ordering::SeqCst) {
            return Err(invalid());
        }
        lease.save(title, data)
    }

    // One byte to an already open handle on a deliberate close, never in the
    // animation loop. If the OS rejects it we err on the side of recovery.
    pub(super) fn retire(&self) -> Option<PathBuf> {
        self.retired.store(true, Ordering::SeqCst);
        let lease = self.lease.get()?;
        lease.dismiss().ok()?;
        Some(lease.dir.clone())
    }
}

pub(super) fn cleanup(dirs: Vec<PathBuf>) {
    for dir in dirs {
        if let Ok(Some(lease)) = Lease::acquire(&dir) {
            if lease.closed().unwrap_or(false) {
                let _ = lease.cleanup();
            }
        }
    }
}
