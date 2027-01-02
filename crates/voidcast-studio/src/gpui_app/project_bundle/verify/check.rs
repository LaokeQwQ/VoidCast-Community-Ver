//! Check only the fixed portable layout. Never resolve a filename outside
//! the package, scan an auxiliary folder, decode a frame or load a poster.
use super::super::export::{self, Reference, MANIFEST, PROJECT};
use super::{copy, Progress};
use crate::{
    msg::Text,
    resolume::{allowed_file, is_link, plain_path},
    show_file::{media_reference, LoadedShow},
    workspace::{DECK_COLUMNS, MAX_STAGE_COLUMNS, STAGE_LAYERS},
};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path},
    sync::atomic::Ordering,
};

const LIMIT: u64 = 1024 * 1024;
const MAX_REFS: usize = STAGE_LAYERS.len() * MAX_STAGE_COLUMNS as usize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    show: String,
    files: usize,
    bytes: u64,
    offline: usize,
    reused: usize,
    references: Vec<Reference>,
}

#[derive(Debug)]
pub(super) struct Problem {
    pub row: u16,
    pub col: u16,
    pub reason: Text,
    pub name: String,
}

#[derive(Debug)]
pub(super) struct Summary {
    pub files: usize,
    pub passed: usize,
    pub refs: usize,
    pub offline: usize,
    pub cue_gap: Option<String>,
    pub errors: Vec<Problem>,
    verified: HashSet<String>,
}

impl Summary {
    pub(super) fn isolate(&self, preview: &mut LoadedShow) {
        // Keep deliberate external relinks and pending user decisions intact.
        // A verified file restored on disk may reconnect on a manual recheck.
        preview.update_bundle_links(|raw| self.verified.contains(raw));
    }
}

pub(super) fn candidate(path: &Path) -> bool {
    // A folder named "Media" or a lone Show.voidshow is NOT a package.
    if !path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case(PROJECT))
        || !plain_path(path)
    {
        return false;
    }
    match fs::symlink_metadata(path.with_file_name(MANIFEST)) {
        Ok(_) => true, // including a linked/invalid inventory, to reject it in check()
        Err(err) => err.kind() != io::ErrorKind::NotFound,
    }
}

fn index(value: &str) -> bool {
    value.len() == 3
        && value.bytes().all(|v| v.is_ascii_digit())
        && value
            .parse::<usize>()
            .is_ok_and(|n| (1..=MAX_REFS).contains(&n))
}

// The normal show resolver admits absolute paths. For a package, filter the
// show itself BEFORE resolving anything. No drive, slash alias or traversal.
pub(super) fn safe_reference(raw: &str) -> bool {
    if !media_reference(raw) || raw.contains('\\') {
        return false;
    }
    let mut parts = raw.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("Media"), Some(name), None, None) => name.split_once('.').is_some_and(|(n, ext)| {
            index(n)
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }),
        (Some("Offline"), Some(n), Some(name), None) => index(n) && leaf(name),
        _ => false,
    }
}

fn leaf(raw: &str) -> bool {
    !raw.contains(['/', '\\', ':']) && media_reference(raw) && allowed_file(Path::new(raw))
}

fn regular(path: &Path) -> Result<fs::Metadata, Text> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) || !plain_path(path) {
        return Err(copy::UNSAFE);
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !is_link(&m) => Ok(m),
        Ok(_) => Err(copy::UNSAFE),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(copy::MISSING),
        Err(_) => Err(copy::READ),
    }
}

fn inventory(path: &Path) -> Result<Vec<u8>, Text> {
    let meta = regular(path)?;
    if meta.len() == 0 || meta.len() > LIMIT {
        return Err(copy::MANIFEST);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| copy::MANIFEST)?;
    if bytes.len() as u64 != meta.len() {
        return Err(copy::MANIFEST);
    }
    Ok(bytes)
}

impl Manifest {
    fn validate(&self, show: &LoadedShow) -> Result<(), Text> {
        if self.version != 1 || self.show != PROJECT || self.references.len() > MAX_REFS {
            return Err(copy::MANIFEST);
        }
        let mut slots: HashMap<_, _> = show
            .files()
            .map(|(row, col, path, _)| ((row, col), path))
            .collect();
        if slots.len() != self.references.len() {
            return Err(copy::PROJECT);
        }
        let mut unique = HashMap::new();
        let mut total = 0u64;
        let mut offline = 0;
        for item in &self.references {
            if !(1..=MAX_STAGE_COLUMNS / DECK_COLUMNS).contains(&item.deck)
                || !(1..=DECK_COLUMNS).contains(&item.column)
                || !(1..=STAGE_LAYERS.len() as u16).contains(&item.layer)
                || !leaf(&item.original_name)
                || !safe_reference(&item.path)
            {
                return Err(copy::MANIFEST);
            }
            let col = (item.deck - 1) * DECK_COLUMNS + item.column;
            if item.absolute_column.is_some_and(|n| n != col)
                || slots.remove(&(item.layer - 1, col - 1)) != Some(item.path.as_str())
            {
                return Err(copy::PROJECT);
            }
            match (&item.sha256, item.bytes, item.offline) {
                (None, None, true)
                    if item.path.starts_with("Offline/")
                        && item.path.rsplit('/').next() == Some(item.original_name.as_str()) =>
                {
                    offline += 1
                }
                (Some(hash), Some(size), false)
                    if item.path.starts_with("Media/")
                        && hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                        && Path::new(&item.original_name)
                            .extension()
                            .is_some_and(|ext| {
                                Path::new(&item.path)
                                    .extension()
                                    .is_some_and(|e| ext.eq_ignore_ascii_case(e))
                            }) =>
                {
                    if let Some(previous) = unique.insert(item.path.as_str(), (hash, size)) {
                        if previous != (hash, size) {
                            return Err(copy::MANIFEST);
                        }
                    } else {
                        total = total.checked_add(size).ok_or(copy::MANIFEST)?;
                    }
                }
                _ => return Err(copy::MANIFEST),
            }
        }
        if self.files != unique.len()
            || self.bytes != total
            || self.offline != offline
            || self.reused != self.references.len() - offline - unique.len()
        {
            return Err(copy::MANIFEST);
        }
        Ok(())
    }
}

fn match_file(path: &Path, item: &Reference, task: &Progress) -> Result<(), Text> {
    let before = regular(path)?;
    let size = before.len();
    if size == 0 {
        return Err(copy::EMPTY);
    }
    if Some(size) != item.bytes {
        return Err(copy::SIZE);
    }
    let file = File::open(path).map_err(|_| copy::READ)?;
    let hash = export::stream(file, io::sink(), size, task, true).map_err(|_| copy::READ)?;
    let after = regular(path)?;
    if after.len() != size || before.modified().ok() != after.modified().ok() {
        return Err(copy::READ);
    }
    if Some(&hash) != item.sha256.as_ref() {
        return Err(copy::HASH);
    }
    Ok(())
}

pub(super) fn verify(show: &LoadedShow, task: &Progress) -> Result<Summary, Text> {
    if task.cancelled() {
        return Err(copy::CANCELLED);
    }
    let root = show.path.parent().ok_or(copy::UNSAFE)?;
    if !show
        .path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case(PROJECT))
        || !show.path.is_absolute()
        || !plain_path(root)
    {
        return Err(copy::UNSAFE);
    }
    regular(&show.path)?;
    if !show.bundle_snapshot_matches() {
        return Err(copy::PROJECT);
    }
    let path = root.join(MANIFEST);
    let raw = inventory(&path).map_err(|e| if e == copy::UNSAFE { e } else { copy::MANIFEST })?;
    let manifest: Manifest = serde_json::from_slice(&raw).map_err(|_| copy::MANIFEST)?;
    manifest.validate(show)?;
    let mut summary = Summary {
        files: manifest.files,
        passed: 0,
        refs: manifest.references.len(),
        offline: manifest.offline,
        cue_gap: None,
        errors: Vec::new(),
        verified: HashSet::new(),
    };
    task.total.store(manifest.files, Ordering::Relaxed);
    let mut cache = HashMap::new();
    for item in &manifest.references {
        if task.cancelled() {
            return Err(copy::CANCELLED);
        }
        if item.offline {
            continue;
        } // never open a placeholder
        let status = cache.entry(item.path.as_str()).or_insert_with(|| {
            let outcome = match_file(&root.join(&item.path), item, task);
            if outcome.is_ok() {
                summary.verified.insert(item.path.clone());
                summary.passed += 1;
            }
            task.done.fetch_add(1, Ordering::Relaxed);
            outcome
        });
        if let Err(reason) = *status {
            summary.errors.push(Problem {
                row: item.layer - 1,
                col: (item.deck - 1) * DECK_COLUMNS + item.column - 1,
                reason,
                name: item.original_name.clone(),
            });
        }
    }
    if task.cancelled() {
        return Err(copy::CANCELLED);
    }
    if !show.bundle_snapshot_matches() || inventory(&path)? != raw {
        return Err(copy::PROJECT);
    }
    let mut snapshot = show.clone();
    summary.isolate(&mut snapshot);
    summary.cue_gap = snapshot.bundle_cue_gap().map_err(|_| copy::PROJECT)?;
    Ok(summary)
}
