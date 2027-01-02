//! Recovery listing is a bounded background job. A file header provides only
//! an ordering hint: rows are never displayed, restored or removed on that
//! basis. Normal pages consume the existing queue, not another directory walk.
use super::{file, inspect_dir, invalid, is_session, local, record, regular, Entry, Lease};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const PAGE_SIZE: usize = 32;
const VISITS: usize = 4096;
const CANDIDATES: usize = 512;
const FULL_CHECKS: usize = 64;
const BODY_BYTES: u64 = 64 * 1024 * 1024;
const CLEANUPS: usize = 4;

#[derive(Default)]
pub(in super::super) struct Index {
    pub entries: Vec<Entry>,
    pub incomplete: bool,
    pub limited: bool,
    pub page: usize,
    pub next: Option<More>,
}

#[derive(Ord, PartialOrd, Eq, PartialEq)]
struct Rank {
    stamp: u64,
    // The envelope timestamp has one-second resolution. Use directory
    // publication time only to break ties, never to supersede a newer show.
    modified: Option<SystemTime>,
    dir: PathBuf,
}

pub(in super::super) struct More {
    root: PathBuf,
    source: Option<Peekable<fs::ReadDir>>,
    waiting: BTreeMap<Rank, u64>,
    page: usize,
    incomplete: bool,
}

impl More {
    fn queue(&mut self, dir: PathBuf, cleanups: &mut usize) -> io::Result<()> {
        let Some(lease) = Lease::acquire(&dir)? else {
            // A window still owns the show; it consumes no page slot.
            return Ok(());
        };
        let ids = if lease.closed()? {
            Vec::new()
        } else {
            lease.serials()?
        };
        if ids.is_empty() {
            if *cleanups < CLEANUPS {
                *cleanups += 1;
                lease.cleanup()?;
            }
            return Ok(());
        }
        let mut newest = None;
        let mut bytes = 0;
        for id in ids {
            let path = file(&dir, id);
            let Ok(len) = regular(&path) else {
                self.incomplete = true;
                continue;
            };
            if len > super::MAX_BYTES {
                self.incomplete = true;
                continue;
            }
            bytes += len;
            let mut header = [0; 16];
            let hint = File::open(path)
                .and_then(|mut f| f.read_exact(&mut header))
                .ok()
                .and_then(|_| record::stamp_hint(&header));
            if let Some(stamp) = hint {
                newest = Some(newest.map_or(stamp, |prior: u64| prior.max(stamp)));
            } else {
                self.incomplete = true;
            }
        }
        let rank = Rank {
            stamp: newest.ok_or_else(invalid)?,
            modified: fs::symlink_metadata(&dir).and_then(|m| m.modified()).ok(),
            dir,
        };
        self.waiting.insert(rank, bytes);
        Ok(())
    }

    fn collect_batch(&mut self) {
        let Some(mut source) = self.source.take() else {
            return;
        };
        let mut cleanups = 0;
        for _ in 0..VISITS {
            let Some(item) = source.next() else { return };
            let Ok(item) = item else {
                self.incomplete = true;
                continue;
            };
            let path = item.path();
            if !is_session(&path) {
                continue;
            }
            match item.file_type() {
                Ok(t) if t.is_dir() && !t.is_symlink() => {}
                Ok(_) => continue,
                Err(_) => {
                    self.incomplete = true;
                    continue;
                }
            }
            if self.queue(path, &mut cleanups).is_err() {
                self.incomplete = true;
            }
            if self.waiting.len() >= CANDIDATES {
                break;
            }
        }
        // Keep the enumeration cursor, not a growing collection of every
        // name. On an unusually large profile, the UI notes the batch limit.
        if source.peek().is_some() {
            self.source = Some(source);
        }
    }

    fn page(mut self) -> Index {
        if self.waiting.is_empty() {
            self.collect_batch();
        }
        self.page += 1;
        let mut page = Index {
            page: self.page,
            limited: self.source.is_some(),
            ..Default::default()
        };
        let mut checks = 0;
        let mut read_bytes = 0;
        while page.entries.len() < PAGE_SIZE {
            let Some((mut rank, bytes)) = self.waiting.pop_last() else {
                break;
            };
            if checks >= FULL_CHECKS || (checks > 0 && read_bytes + bytes > BODY_BYTES) {
                self.waiting.insert(rank, bytes);
                page.limited = true;
                break;
            }
            checks += 1;
            read_bytes += bytes;
            match inspect_dir(&rank.dir) {
                Ok(Some(row)) => {
                    // A damaged head must not promote its older fallback.
                    // Keep only ordering hints between pages; a pending
                    // session may have been claimed by another window.
                    rank.stamp = row.copies[0].stamp;
                    if self
                        .waiting
                        .last_key_value()
                        .is_some_and(|(other, _)| other > &rank)
                    {
                        self.waiting.insert(rank, bytes);
                    } else {
                        page.entries.push(row);
                    }
                }
                Ok(None) => {}
                Err(_) => self.incomplete = true,
            }
        }
        page.incomplete = self.incomplete;
        if self.source.is_some() || !self.waiting.is_empty() {
            page.next = Some(self);
        }
        page
    }
}

pub(in super::super) fn discover(root: &Path) -> io::Result<Index> {
    local(root)?;
    let source = match fs::read_dir(root) {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        other => Some(other?.peekable()),
    };
    Ok(More {
        root: root.to_owned(),
        source,
        waiting: BTreeMap::new(),
        page: 0,
        incomplete: false,
    }
    .page())
}

pub(in super::super) fn next_page(root: &Path, more: More) -> io::Result<Index> {
    local(root)?;
    if more.root != root {
        return Err(invalid());
    }
    Ok(more.page())
}
